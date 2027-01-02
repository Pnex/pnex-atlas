#!/usr/bin/env python3
"""Downloads the Sources of one region into <PNEX_ATLAS_WORK>/sources (docs/architecture/build.md §3.1). A file that exists stays.

usage: fetch.py <region> [osm] [wof] [oa] [libpostal] [basemap] [gtfs]    (default: osm wof oa)
With `libpostal`, the Artifact contains the libpostal model. Without it, the server downloads the model (D94).
`basemap` gives the fonts and the icons of the Basemap, not its Map tiles (docs/architecture/basemap.md §3.1).
OA gives one zip of 79 GB for the world. The script reads its list, then only the parts of the region.
"""
import bz2, concurrent.futures, csv, hashlib, http.client, io, json, os, pathlib, re, shutil, subprocess, sys, tarfile, time, urllib.request, zipfile

GEOFABRIK = "https://download.geofabrik.de"
WOF = "https://data.geocode.earth/wof/dist/sqlite"
OA = "https://v2.openaddresses.io/batch-prod/collection-global.zip"
OA_CATALOGUE = "https://codeload.github.com/openaddresses/openaddresses/tar.gz/refs/heads/master"
NAD = "https://data.transportation.gov/download/fc2s-wawr/application%2Fx-zip-compressed"
BASEMAP = "https://codeload.github.com/protomaps/basemaps-assets/tar.gz/028c18f713baecad011301ff7a69acc39bcc2ae7"
LIBPOSTAL = "https://github.com/openvenues/libpostal/releases/download/v1.0.0"
# The regions, also for `geo`. With `boxes`, the script cuts the extract: Geofabrik has no smaller file. This needs `osmium`.
ROOT = pathlib.Path(__file__).parent.parent
REGIONS = json.load(open(ROOT / "crates/geo/regions.json"))
GTFS = ROOT / "crates/geo/gtfs.json"


def get(url, headers={}):
    for wait in (5, 20, 60, 180, 300, None):
        try:
            return urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": "curl/8", **headers}), timeout=120)
        except OSError as e:
            if wait is None or getattr(e, "code", 500) in (403, 404):
                raise
            time.sleep(wait)


class Hashed:
    """A response that gives the hash of the bytes read."""

    def __init__(self, response, kind):
        self.response, self.hash = response, hashlib.new(kind)

    def read(self, n=-1):
        data = self.response.read(n)
        self.hash.update(data)
        return data


def save(path, write):
    """The final name always holds a complete file."""
    if path.exists():
        return print(f"{path}: already there")
    path.parent.mkdir(parents=True, exist_ok=True)
    part = path.with_name(path.name + ".part")
    for attempt in (1, 2, 3):
        try:
            with open(part, "wb") as f:
                write(f)
            break
        except (OSError, EOFError, ValueError, zipfile.BadZipFile, http.client.HTTPException) as e:
            part.unlink(missing_ok=True)
            if attempt == 3:
                raise
            print(f"{path}: {e}, start again", flush=True)
    part.rename(path)
    print(f"{path}: {path.stat().st_size / 1e6:.0f} MB", flush=True)


def check(name, found, expected):
    if found != expected:
        raise ValueError(f"{name}: the hash is {found}, not {expected}")


def osm(dir, extract):
    def write(f):
        with get(f"{GEOFABRIK}/{extract}-latest.osm.pbf") as r:
            # `latest` is a redirect to the file of one day: its hash is next to it.
            expected = get(r.geturl() + ".md5").read().split()[0].decode()
            r = Hashed(r, "md5")
            shutil.copyfileobj(r, f, 1 << 20)
        check(extract, r.hash.hexdigest(), expected)

    save(dir / f"{extract.split('/')[-1]}.osm.pbf", write)


def cut(dir, extract, boxes):
    out = dir / "osm" / f"{extract.split('/')[-1]}.osm.pbf"
    if out.exists():
        return print(f"{out}: already there")
    osm(dir / "whole", extract)
    out.parent.mkdir(parents=True, exist_ok=True)
    area = [[[[w, s], [e, s], [e, n], [w, n], [w, s]]] for w, s, e, n in boxes]
    (dir / "whole/boxes.json").write_text(json.dumps({"directory": str(dir / "whole"), "extracts": [{"output": "cut.osm.pbf", "multipolygon": area}]}))
    subprocess.run(["osmium", "extract", "--no-progress", "--overwrite", "-s", "smart", "-S", "types=multipolygon,boundary", "-c", dir / "whole/boxes.json", dir / "whole" / out.name], check=True)
    (dir / "whole/cut.osm.pbf").rename(out)
    shutil.rmtree(dir / "whole")


def wof(dir, file):
    def write(f):
        with get(f"{WOF}/{file['name_compressed']}") as r:
            r = Hashed(r, "sha256")
            shutil.copyfileobj(bz2.open(r), f, 1 << 20)
        check(file["name"], r.hash.hexdigest(), file["sha256_compressed"])

    save(dir / file["name"], write)


class Ranges(io.RawIOBase):
    """A file on a server, read by HTTP Range."""

    def __init__(self, url):
        self.url, self.at, self.size = url, 0, None
        self.read_range(0, 0)

    def read_range(self, first, last):
        with get(self.url, {"Range": f"bytes={first}-{last}"}) as r:
            size = int(r.headers["Content-Range"].split("/")[1])
            if self.size not in (None, size):
                raise SystemExit(f"{self.url} changed during the download: start again")
            self.size = size
            return r.read()

    def readable(self):
        return True

    seekable = readable

    def tell(self):
        return self.at

    def seek(self, offset, whence=0):
        self.at = offset + (0, self.at, self.size)[whence]
        return self.at

    def readinto(self, buffer):
        if self.at >= self.size:
            return 0
        data = self.read_range(self.at, min(self.size, self.at + len(buffer)) - 1)
        buffer[: len(data)] = data
        self.at += len(data)
        return len(data)


def oa_path(name):
    """`fr/countrywide-addresses-country.geojson` -> `fr/countrywide.geojson`. None if it is not an address file."""
    m = re.fullmatch(r"(.+?)-addresses-([^/]+)\.geojson", name)
    return m and (m[1], m[2])


def has_license(catalogue, source):
    """`geo ingest` refuses a source with no license text, if a person did not read its terms: do not download it."""
    if f'"{source}"' in (ROOT / "crates/ingest/src/license.rs").read_text():
        return True
    file = catalogue / f"{source}.json"
    layers = json.loads(file.read_text()).get("layers", {}).get("addresses", []) if file.exists() else []
    return any(isinstance(l := layer.get("license"), dict) and (l.get("text") or "").strip() for layer in layers)


def oa(dir, sources, catalogue):
    archive = lambda: zipfile.ZipFile(io.BufferedReader(Ranges(OA), 1 << 23))
    names = {}
    for name in archive().namelist():
        if (path := oa_path(name)) and re.fullmatch(sources, path[0]) and has_license(catalogue, path[0]):
            names.setdefault(path[0], []).append((path[1], name))

    def one(source, files):
        # One source can have more than one layer of addresses, for example one for each language.
        for layer, name in files:
            file = f"{source}.geojson" if len(files) == 1 else f"{source}/{layer}.geojson"
            save(dir / file, lambda f: shutil.copyfileobj(archive().open(name), f, 1 << 20))

    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        for done in [pool.submit(one, *source) for source in names.items()]:
            done.result()
    # An annotation of GitHub: the region then has no address of OA.
    print(f"OA: {len(names)} sources" if names else f"::warning::no OA source matches {sources}")


def nad_row(row):
    """One row of the National Address Database, as OA writes its addresses."""
    said = lambda name: "" if row[name] in ("Not stated", "Unincorporated") else row[name]
    properties = {"number": row["AddNo_Full"], "street": row["StNam_Full"], "unit": row["Unit"], "city": said("Post_City") or said("Inc_Muni") or said("Uninc_Comm"), "postcode": row["Zip_Code"]}
    return {"type": "Feature", "properties": properties, "geometry": {"type": "Point", "coordinates": [float(row["Longitude"]), float(row["Latitude"])]}}


def nad(file, whole, state):
    """One text of 42 GB for the USA, in a zip that only `7z` reads. OA describes this source, but its collection does not have it."""
    if file.exists():
        return print(f"{file}: already there")

    def write(f):
        with get(NAD) as r:
            shutil.copyfileobj(r, f, 1 << 22)
            check("NAD", f.tell(), int(r.headers["Content-Length"]))

    save(whole, write)

    def rows(f):
        count = 0
        with subprocess.Popen(["7z", "e", "-so", whole, "TXT/*.txt"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as p:
            names = next(csv.reader([p.stdout.readline().decode("utf-8-sig")]))
            # A test of the bytes first: `csv` is slow for 42 GB.
            some = f",{state},".encode()
            for line in p.stdout:
                if some not in line:
                    continue
                fields = next(csv.reader([line.decode(errors="replace")]))
                if len(fields) == len(names) and (row := dict(zip(names, fields)))["State"] == state and row["Longitude"] and row["Latitude"]:
                    f.write(json.dumps(nad_row(row), ensure_ascii=False).encode() + b"\n")
                    count += 1
        if p.returncode or not count:
            raise ValueError(f"NAD: {count} addresses for {state}, 7z gives {p.returncode}")
        print(f"NAD: {count} addresses")

    save(file, rows)


def unpack(url, dir, keep=lambda name: name):
    """`dir` appears only when it is complete."""
    if dir.exists():
        return print(f"{dir}: already there")
    part = dir.with_name(dir.name + ".part")
    shutil.rmtree(part, ignore_errors=True)
    for u in url:
        with get(u) as r, tarfile.open(fileobj=r, mode="r|gz") as tar:
            for member in tar:
                if member.isfile() and (name := keep(member.name)):
                    member.name = name
                    tar.extract(member, part, filter="data")
    part.rename(dir)
    print(dir)


def newest_zip(dataset):
    """The newest ZIP file of a dataset on a portal with the software udata (data.public.lu, transport.data.gouv.fr…)."""
    return max((r for r in dataset["resources"] if (r["format"] or "").lower() in ("zip", "gtfs")), key=lambda r: r["last_modified"])["url"]


def gtfs(file, feed):
    """D164: the timetables of the public transport. A feed has the URL of its `file`, or of a `dataset` with a new file each week."""

    def save_zip(f):
        with get(feed.get("file") or newest_zip(json.load(get(feed["dataset"])))) as r:
            shutil.copyfileobj(r, f)
        # `read` of Python gives no error for a connection that stops: a cut file has no list of its files.
        f.flush()
        zipfile.ZipFile(f.name).close()

    save(file, save_zip)


def basemap_path(name):
    """`<repository>-<commit>/sprites/v4/light.png` -> `sprites/light.png`. The fonts keep their path."""
    path = name.partition("/")[2]
    return path if path.startswith("fonts/") else path.replace("sprites/v4/", "sprites/") if path.startswith("sprites/v4/") else ""


def main(region, *what):
    what = what or ("osm", "wof", "oa")
    here = REGIONS[region]
    sources = pathlib.Path(os.environ.get("PNEX_ATLAS_WORK", "work")) / "sources"
    sources.mkdir(parents=True, exist_ok=True)
    if "osm" in what:
        for e in here["osm"]:
            if "boxes" in here:
                cut(sources / region, e, here["boxes"])
            else:
                osm(sources / region / "osm", e)
    if "wof" in what:
        files = {f["name"]: f for f in json.load(get(f"{WOF}/inventory.json"))}
        # shortcut: the territories have no postcodes from the British file (24 GB): write them in a small file if an operator needs them.
        names = [f"whosonfirst-data-{kind}-{c}-latest.db" for c in here["wof"] for kind in ("admin", "postalcode") if (kind, c) != ("postalcode", "gb") or region == "gb"]
        for name in names:
            wof(sources / region / "wof", files[name]) if name in files else print(f"WOF has no {name}")
    if "oa" in what and (here["oa"] or "nad" in here):
        # `<repository>-<branch>/sources/be/…` -> `be/…`
        unpack([OA_CATALOGUE], sources / "openaddresses", lambda n: n.partition("/sources/")[2] or (n.split("/")[1] if n.endswith("/LICENSE") else ""))
        if here["oa"]:
            oa(sources / region / "oa", here["oa"], sources / "openaddresses")
        if "nad" in here:
            nad(sources / region / "oa/us/countrywide.geojson", sources / "nad.zip", here["nad"])
    if "libpostal" in what:
        unpack([f"{LIBPOSTAL}/{f}.tar.gz" for f in ("libpostal_data", "parser", "language_classifier")], sources / "libpostal")
    if "gtfs" in what:
        for feed in json.loads(GTFS.read_text()).get(region, []):
            gtfs(sources / region / "gtfs" / f"{feed['tag']}.zip", feed)
    if "basemap" in what:
        unpack([BASEMAP], sources / "basemap", basemap_path)


if __name__ == "__main__":
    assert oa_path("fr/a-b/x-addresses-city.geojson") == ("fr/a-b/x", "city") and not oa_path("fr/x-buildings-city.geojson")
    test = dict(AddNo_Full="1", StNam_Full="A Road", Unit="", Post_City="Not stated", Inc_Muni="B", Uninc_Comm="C", Zip_Code="02559", Longitude="-70.5", Latitude="41.5")
    assert nad_row(test)["properties"]["city"] == "B" and nad_row(test)["geometry"]["coordinates"] == [-70.5, 41.5]
    assert basemap_path("a-1/sprites/v4/light.png") == "sprites/light.png" and basemap_path("a-1/fonts/Noto Sans/0-255.pbf") == "fonts/Noto Sans/0-255.pbf" and not basemap_path("a-1/README.md")
    assert newest_zip({"resources": [dict(format=f, last_modified=d, url=u) for f, d, u in (("zip", "2026-01", "a"), ("zip", "2026-02", "b"), ("pdf", "2026-03", "c"))]}) == "b"
    if sys.argv[1:] != ["--test"]:
        main(*sys.argv[1:])
