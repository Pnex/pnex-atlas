#!/usr/bin/env python3
"""Publishes the Basemap artifacts of the planet in GitHub Releases, with 6 GB of disk (docs/architecture/basemap.md §3.1).

usage: planet.py world <basemap-<week>-<region>.tar with no Map tiles> [name of a daily file of Protomaps, for example 20261223.pmtiles]
       planet.py relief <week>
For the map, the tar gives the styles, the fonts, the icons and the Week. The tiles go from Protomaps or Mapterhorn to GitHub, one part at a time.
The Manifest is in the first part and contains the hash of all the bytes, thus the first part goes last.
"""
import base64, hashlib, json, pathlib, subprocess, sys, tarfile, tempfile

import release

BUILDS = "https://build-metadata.protomaps.dev/builds.json"
FILES = "https://build.protomaps.com"
MAPTERHORN = "https://download.mapterhorn.com"
MAP = "tiles/map.pmtiles"
RELIEF = "tiles/relief.pmtiles"
BLOCK = 512


def header(name, size):
    info = tarfile.TarInfo(name)
    info.size, info.mode = size, 0o644
    # USTAR stops at 8 GB.
    return info.tobuf(tarfile.GNU_FORMAT)


def up(size):
    return -(-size // BLOCK) * BLOCK


def ranges(url, size, step, file):
    """The bytes of the URL. A download that stops starts again from its range, not from the start of the file."""
    for start in range(0, size, step):
        end = min(start + step, size)
        subprocess.run(["curl", "-sSfL", "--retry", "10", "--retry-all-errors", "--speed-limit", "100000", "--speed-time", "60", "-r", f"{start}-{end - 1}", "-o", file, url], check=True)
        assert file.stat().st_size == end - start, f"{url}: {file.stat().st_size} bytes, not {end - start}"
        with open(file, "rb") as f:
            while data := f.read(1 << 22):
                yield data
    file.unlink()


def read(base):
    """The Week and the entries of an Artifact."""
    with tarfile.open(base) as tar:
        manifest = json.load(tar.extractfile("manifest.json"))
        return manifest["week"], {name: tar.extractfile(name).read() for name in sorted(manifest["entries"])}


def plan(week, small, large, size):
    """The Manifest, its size in the tar, the small entries, the name of the large one and the size of the tar. Same layout as `storage::pack`."""
    assert large not in small and large > max(small), "the tiles must be the last entry, and absent from the tar"
    entries = {name: {"offset": 1 << 63, "size": len(c), "sha256": hashlib.sha256(c).hexdigest()} for name, c in small.items()}
    manifest = {"format": 1, "week": week, "sha256": "0" * 64, "entries": {**entries, large: {"offset": 1 << 63, "size": size, "sha256": "0" * 64}}}
    length = up(len(json.dumps(manifest)) + 20 * len(small))
    at = BLOCK + length
    for name, content in [*small.items(), (large, None)]:
        manifest["entries"][name]["offset"] = at + BLOCK
        at += BLOCK + up(size if content is None else len(content))
    return manifest, length, small, large, at + 2 * BLOCK


def parts(planned, name, url, size, md5, part, dir):
    manifest, length, small, large, total = planned
    whole, tiles, check = hashlib.sha256(), hashlib.sha256(), hashlib.md5()

    def body():
        for n, content in small.items():
            yield header(n, len(content)) + content + bytes(up(len(content)) - len(content))
        yield header(large, size)
        for data in ranges(url, size, part, dir / "range"):
            tiles.update(data)
            check.update(data)
            yield data
        yield bytes(up(size) - size + 2 * BLOCK)

    number, file, free = 0, dir / f"{name}.000", part - BLOCK - length
    assert free > 0, "the Manifest must be in the first part"
    out = open(file, "wb")
    out.seek(BLOCK + length)
    for data in body():
        whole.update(data)
        while data:
            if not free:
                out.close()
                if number:
                    yield number, file
                number, free = number + 1, part
                file = dir / f"{name}.{number:03}"
                out = open(file, "wb")
            out.write(data[:free])
            data, free = data[free:], free - min(free, len(data))
    out.close()
    if number:
        yield number, file
    assert check.digest() == md5, f"{url}: the bytes do not have the MD5 of its project"
    assert (number + 1) * part - free == total
    manifest["sha256"], manifest["entries"][large]["sha256"] = whole.hexdigest(), tiles.hexdigest()
    first = dir / f"{name}.000"
    with open(first, "r+b") as f:
        f.write(header("manifest.json", length) + json.dumps(manifest).encode().ljust(length))
    yield 0, first



def get(url):
    return json.loads(subprocess.run(["curl", "-sSfL", "--retry", "5", url], check=True, stdout=subprocess.PIPE).stdout)


def publish(region, week, small, large, url, size, md5, work):
    print(f"{url}: {size} bytes", flush=True)
    planned, name = plan(week, small, large, size), f"basemap-{week}-{region}.tar"
    release.publish(name, planned[-1], release.PART, small["ATTRIBUTION.md"].decode(), work, lambda dir: parts(planned, name, url, size, md5, release.PART, dir))


def world(base, day=None):
    builds = {b["key"]: b for b in get(BUILDS)}
    build = builds[day or max(builds)]
    publish("world", *read(base), MAP, f"{FILES}/{build['key']}", build["size"], base64.b64decode(build["md5sum"]), pathlib.Path(base).parent)


def relief(week):
    file = next(i for i in get(f"{MAPTERHORN}/download_urls.json")["items"] if i["name"] == "planet.pmtiles")
    publish("relief", week, {"ATTRIBUTION.md": credits(get(f"{MAPTERHORN}/attribution.json"))}, RELIEF, file["url"], file["size"], bytes.fromhex(file["md5sum"]), ".")


def credits(sources):
    lines = [f"- {s['producer']}, {s['name']} ({s['access_year']}). {s['license']}: {s['website']}" for s in sources]
    return "\n".join(["Mapterhorn made the relief from these sources: https://mapterhorn.com/attribution", *lines, ""]).encode()


def test():
    with tempfile.TemporaryDirectory() as dir:
        dir = pathlib.Path(dir)
        content, tiles = {"ATTRIBUTION.md": b"credits", "styles/a.json": b"x" * 700}, bytes(range(256)) * 30
        entries = {n: {"offset": 0, "size": len(c), "sha256": hashlib.sha256(c).hexdigest()} for n, c in content.items()}
        manifest = json.dumps({"format": 1, "week": "2026-W52", "sha256": "", "entries": entries}).encode()
        with open(dir / "base.tar", "wb") as f:
            for n, c in {"manifest.json": manifest, **content}.items():
                f.write(header(n, len(c)) + c + bytes(up(len(c)) - len(c)))
            f.write(bytes(2 * BLOCK))
        (dir / "map").write_bytes(tiles)
        planned = plan(*read(dir / "base.tar"), MAP, len(tiles))
        got = {i: f.read_bytes() for i, f in parts(planned, "a.tar", f"file://{dir}/map", len(tiles), hashlib.md5(tiles).digest(), 3000, dir)}
        tar = b"".join(got[i] for i in sorted(got))
        assert len(tar) == planned[-1] and list(got)[-1] == 0 and all(len(got[i]) == 3000 for i in range(len(got) - 1))
        (dir / "all.tar").write_bytes(tar)
        with tarfile.open(dir / "all.tar") as t:
            m = json.load(t.extractfile("manifest.json"))
            for n, c in {**content, MAP: tiles}.items():
                e = m["entries"][n]
                assert t.extractfile(n).read() == c == tar[e["offset"]:e["offset"] + e["size"]] and e["sha256"] == hashlib.sha256(c).hexdigest(), n
        assert m["sha256"] == hashlib.sha256(tar[BLOCK + planned[1]:]).hexdigest()


if __name__ == "__main__":
    test()
    {"world": world, "relief": relief}[sys.argv[1]](*sys.argv[2:]) if sys.argv[1:] else print("test OK")
