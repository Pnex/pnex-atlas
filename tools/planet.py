#!/usr/bin/env python3
"""Publishes the Basemap artifact of the planet in GitHub Releases, with 6 GB of disk (docs/architecture/basemap.md §3.1).

usage: planet.py <basemap-<week>-<region>.tar with no Map tiles> [name of a daily file of Protomaps, for example 20261223.pmtiles]
The tar gives the styles, the fonts, the icons and the Week. The Map tiles go from Protomaps to GitHub, one part at a time.
The Manifest is in the first part and contains the hash of all the bytes, thus the first part goes last.
"""
import base64, hashlib, json, pathlib, subprocess, sys, tarfile, tempfile

import release

BUILDS = "https://build-metadata.protomaps.dev/builds.json"
FILES = "https://build.protomaps.com"
MAP = "tiles/map.pmtiles"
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


def plan(base, size):
    """The Manifest, its size in the tar, the content of the small entries and the size of the tar. Same layout as `storage::pack`."""
    with tarfile.open(base) as tar:
        manifest = json.load(tar.extractfile("manifest.json"))
        small = {name: tar.extractfile(name).read() for name in sorted(manifest["entries"])}
    assert MAP not in small and MAP > max(small), "the Map tiles must be the last entry, and absent from the tar"
    manifest["sha256"] = "0" * 64
    manifest["entries"][MAP] = {"offset": 1 << 63, "size": size, "sha256": "0" * 64}
    length = up(len(json.dumps(manifest)) + 20 * len(small))
    at = BLOCK + length
    for name, content in [*small.items(), (MAP, None)]:
        manifest["entries"][name]["offset"] = at + BLOCK
        at += BLOCK + up(size if content is None else len(content))
    return manifest, length, small, at + 2 * BLOCK


def parts(planned, name, url, size, md5, part, dir):
    manifest, length, small, total = planned
    whole, tiles, check = hashlib.sha256(), hashlib.sha256(), hashlib.md5()

    def body():
        for n, content in small.items():
            yield header(n, len(content)) + content + bytes(up(len(content)) - len(content))
        yield header(MAP, size)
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
    assert check.digest() == md5, f"{url}: the bytes do not have the MD5 of Protomaps"
    assert (number + 1) * part - free == total
    manifest["sha256"], manifest["entries"][MAP]["sha256"] = whole.hexdigest(), tiles.hexdigest()
    first = dir / f"{name}.000"
    with open(first, "r+b") as f:
        f.write(header("manifest.json", length) + json.dumps(manifest).encode().ljust(length))
    yield 0, first



def main(base, day=None):
    base = pathlib.Path(base)
    builds = {b["key"]: b for b in json.loads(subprocess.run(["curl", "-sSfL", "--retry", "5", BUILDS], check=True, stdout=subprocess.PIPE).stdout)}
    build = builds[day or max(builds)]
    print(f"{build['key']}: {build['size']} bytes", flush=True)
    planned = plan(base, build["size"])
    name = f"basemap-{planned[0]['week']}-world.tar"
    release.publish(name, planned[3], release.PART, release.attribution(base), base.parent, lambda dir: parts(planned, name, f"{FILES}/{build['key']}", build["size"], base64.b64decode(build["md5sum"]), release.PART, dir))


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
        planned = plan(dir / "base.tar", len(tiles))
        got = {i: f.read_bytes() for i, f in parts(planned, "a.tar", f"file://{dir}/map", len(tiles), hashlib.md5(tiles).digest(), 3000, dir)}
        tar = b"".join(got[i] for i in sorted(got))
        assert len(tar) == planned[3] and list(got)[-1] == 0 and all(len(got[i]) == 3000 for i in range(len(got) - 1))
        (dir / "all.tar").write_bytes(tar)
        with tarfile.open(dir / "all.tar") as t:
            m = json.load(t.extractfile("manifest.json"))
            for n, c in {**content, MAP: tiles}.items():
                e = m["entries"][n]
                assert t.extractfile(n).read() == c == tar[e["offset"]:e["offset"] + e["size"]] and e["sha256"] == hashlib.sha256(c).hexdigest(), n
        assert m["sha256"] == hashlib.sha256(tar[BLOCK + planned[1]:]).hexdigest()


if __name__ == "__main__":
    test()
    main(*sys.argv[1:]) if sys.argv[1:] else print("test OK")
