"""Copies the public Artifacts from GitHub to a Bucket with rclone, with no copy on the local disk.

    python3 tools/mirror.py <remote>:<bucket>/<folder> [<Channel> ...]

With no Channel, it copies the Geocoder of the world, the Zones of the Router and the timetables. It copies only the files that are not
there or that have another size, and it deletes nothing. The Channels come last: a Channel never names a missing file.
"""
import concurrent.futures
import csv
import json
import re
import subprocess
import sys
import tempfile
import urllib.request

REPO = "Pnex/pnex-atlas"
# The Groups have the data of all the regions: a copy of the regions also would double the size.
WORLD = re.compile(r"geo-(group|areas)-|valhalla-zone-\d|transit-")
FILES = f"https://github.com/{REPO}/releases/download"


def get(url, method="GET"):
    """The content of a file, or its size with `HEAD`."""
    for left in (2, 1, 0):
        try:
            with urllib.request.urlopen(urllib.request.Request(url, method=method), timeout=30) as r:
                return r.read().decode() if method == "GET" else int(r.headers["content-length"])
        except OSError:
            if not left:
                raise


def release(tag):
    """The URLs of the files of a Release. The API of GitHub lists 1,000 Releases at most, and it has a limit per hour."""
    return [*get(f"{FILES}/{tag}/urls.txt").split(), f"{FILES}/{tag}/SHA256SUMS", f"{FILES}/{tag}/urls.txt"]


def missing(files, there):
    return {path: size for path, size in files.items() if there.get(path) != size}


def main(to, *names):
    if not names:
        assets = json.loads(get(f"https://api.github.com/repos/{REPO}/releases/tags/channels"))["assets"]
        names = [n for n in (a["name"].removesuffix(".json") for a in assets) if WORLD.match(n)]
    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        channels = dict(zip(names, pool.map(lambda n: json.loads(get(f"{FILES}/channels/{n}.json")), names)))
        tags = {c["artifact"].partition("/")[0] for c in channels.values()}
        urls = [url for part in pool.map(release, tags) for url in part]
        files = dict(zip((url.removeprefix(f"{FILES}/") for url in urls), pool.map(lambda url: get(url, "HEAD"), urls)))

    def there():
        out = subprocess.run(["rclone", "lsjson", "-R", "--files-only", "--no-modtime", "--no-mimetype", to], capture_output=True, text=True)
        # 3: the folder does not exist yet.
        if out.returncode not in (0, 3):
            sys.exit(out.stderr)
        return {f["Path"]: f["Size"] for f in json.loads(out.stdout or "[]")} if out.returncode == 0 else {}

    for _ in range(5):
        todo = missing(files, there())
        print(f"{len(names)} Channels, {len(files)} files, {sum(files.values()) / 1e9:.1f} GB. To copy: {len(todo)} files, {sum(todo.values()) / 1e9:.1f} GB", flush=True)
        if not todo:
            break
        with tempfile.NamedTemporaryFile("w", suffix=".csv", newline="") as f:
            csv.writer(f).writerows((f"{FILES}/{path}", path) for path in sorted(todo))
            f.flush()
            subprocess.run(["rclone", "copyurl", "--urls", f.name, to, "--transfers", "6", "--stats", "60s", "--stats-one-line", "-v"])
    else:
        sys.exit("some files are not complete: start the command again")
    for name, channel in channels.items():
        subprocess.run(["rclone", "rcat", f"{to}/channels/{name}.json"], input=json.dumps(channel).encode(), check=True)
    print(f"done: {len(names)} Channels")


if __name__ == "__main__":
    assert missing({"a": 1, "b": 2, "c": 3}, {"a": 1, "b": 9}) == {"b": 2, "c": 3}
    assert WORLD.match("geo-group-usa-1") and WORLD.match("geo-areas-world") and WORLD.match("transit-fr") and not WORLD.match("geo-fr")
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    if sys.argv[1:] != ["--test"]:
        main(*sys.argv[1:])
