#!/usr/bin/env python3
"""Publishes one Artifact in GitHub Releases (docs/architecture/distribution.md §3.4). It needs `gh` with write access.

usage: release.py <Artifact.tar> [bytes of a part]
The Artifact goes in parts to its Release. Then the Channel changes. Then the versions before the last two disappear.
"""
import datetime, hashlib, json, os, pathlib, re, subprocess, sys, tempfile, time

# GitHub refuses a file of 2 GiB or more.
PART = 1800 << 20
KEEP = 2
CHANNELS = "channels"
# Usually one minute for a part. Some uploads stop with no error, and a new one works.
UPLOAD = 400


def again(error, create):
    """The seconds before the next try, or None. A workflow has 1,000 API calls per hour for all its machines."""
    if "rate limit" in error.lower():
        return 300
    # After an error of the server, the Release can exist: a second `create` would make a second draft.
    return 30 if not create and re.search(r"HTTP 5\d\d|timeout|connection reset|EOF", error) else None


def gh(*args, **options):
    for left in reversed(range(15)):
        try:
            done = subprocess.run(["gh", *args], text=True, capture_output=True, timeout=UPLOAD if args[1] == "upload" else None, **options)
        except subprocess.TimeoutExpired as e:
            done = subprocess.CompletedProcess(args, 1, "", f"timeout after {e.timeout} s")
        if done.returncode == 0:
            return done.stdout
        wait = again(done.stderr, args[:2] == ("release", "create"))
        if wait is None or not left:
            raise SystemExit(f"gh {' '.join(args[:3])}: {done.stderr}")
        print(f"gh {' '.join(args[:3])}: {done.stderr.strip()}, next try in {wait} s", file=sys.stderr, flush=True)
        time.sleep(wait)


def public():
    """The tags of all the public Releases. A draft has no tag. This is not an API call, thus it has no limit."""
    refs = subprocess.run(["git", "ls-remote", "--tags", "--refs", "origin"], check=True, text=True, stdout=subprocess.PIPE, cwd=pathlib.Path(__file__).parent).stdout
    return {line.split("refs/tags/")[1] for line in refs.splitlines()}


def draft(tag):
    """The files and their hashes in the draft of an earlier try that stopped, or None."""
    try:
        return {a["name"]: a.get("digest") for a in json.loads(gh("release", "view", tag, "--json", "assets"))["assets"] if a["state"] == "uploaded"}
    except SystemExit as e:
        if "not found" in str(e):
            return None
        raise


def old(tags, tag):
    """The versions of the same Service and region as `tag` that are not in the last two."""
    service, region = re.fullmatch(r"(geo|valhalla|basemap)-\d{4}-W\d\d-(.+)", tag).groups()
    same = sorted(t for t in tags if re.fullmatch(rf"{service}-\d{{4}}-W\d\d-{re.escape(region)}", t))
    return same[:-KEEP]


def attribution(artifact):
    """The credits of the data: the license asks for them next to the files."""
    return subprocess.run(["tar", "xOf", artifact, "ATTRIBUTION.md"], check=True, text=True, stdout=subprocess.PIPE).stdout


def cut(artifact, part, dir):
    """The parts of the Artifact with their numbers. One part at a time on the disk."""
    with open(artifact, "rb") as f:
        for i in range(-(-artifact.stat().st_size // part)):
            file, left = dir / f"{artifact.name}.{i:03}", part
            with open(file, "wb") as out:
                while left and (data := f.read(min(left, 1 << 22))):
                    out.write(data)
                    left -= len(data)
            yield i, file


def main(artifact, part=PART):
    artifact, part = pathlib.Path(artifact), int(part)
    publish(artifact.name, artifact.stat().st_size, part, attribution(artifact), artifact.parent, lambda dir: cut(artifact, part, dir))


def publish(name, size, part, credits, work, parts):
    """`parts` gives the number and the file of each part, in any order. The version is public only after the last one."""
    tag = name.removesuffix(".tar")
    old([], tag)
    assert 0 < part <= PART and size / part <= 990, "a Release has 1,000 files at most, of 2 GiB at most"
    repository = os.environ.get("GITHUB_REPOSITORY") or gh("repo", "view", "--json", "nameWithOwner", "-q", ".nameWithOwner").strip()
    download = f"https://github.com/{repository}/releases/download"
    releases = public()
    if tag in releases:
        raise SystemExit(f"{tag} is already public, and a version never changes (D16)")
    channel = re.sub(r"-\d{4}-W\d\d", "", tag) + ".json"
    notes = f"""Data of PNeX Atlas: `{name}`, {size / 1e9:.2f} GB in parts.

The server gets the last version from this URL: `{download}/{CHANNELS}/{channel}`

Download without the server, with a restart after a stop:

```sh
curl -LO {download}/{tag}/urls.txt && wget -c -i urls.txt
curl -LO {download}/{tag}/SHA256SUMS && sha256sum -c SHA256SUMS
cat {name}.[0-9]* > {name}
```

{credits}"""
    # GitHub can give the old Channel for a minute after the new one: the server uses the date (storage.md §3.3).
    date = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    with tempfile.TemporaryDirectory(dir=work) as dir:
        dir = pathlib.Path(dir)
        there = draft(tag)
        if there is None:
            # Nobody sees a draft: the version appears only when it is complete. A prerelease is never the "Latest" of the code.
            gh("release", "create", tag, "--draft", "--prerelease", "--title", tag, "--notes-file", "-", input=notes)
        sums = {}
        for i, file in parts(dir):
            with open(file, "rb") as f:
                hash = hashlib.file_digest(f, "sha256").hexdigest()
            sums[i] = f"{hash}  {file.name}\n"
            if not there or there.get(file.name) != f"sha256:{hash}":
                gh("release", "upload", tag, str(file), "--clobber")
            file.unlink()
            print(sums[i], end="", flush=True)
        assert sorted(sums) == list(range(-(-size // part))), "a part is absent"
        urls = [f"{download}/{tag}/{name}.{i:03}\n" for i in sorted(sums)]
        for file, text in (("SHA256SUMS", "".join(sums[i] for i in sorted(sums))), ("urls.txt", "".join(urls)), (channel, json.dumps({"artifact": f"{tag}/{name}#part={part}", "date": date}) + "\n")):
            (dir / file).write_text(text)
        gh("release", "upload", tag, str(dir / "SHA256SUMS"), str(dir / "urls.txt"), "--clobber")
        gh("release", "edit", tag, "--draft=false")
        if CHANNELS not in releases:
            gh("release", "create", CHANNELS, "--prerelease", "--title", "Channels", "--notes", "Each file gives the last version of the data of one region. PNeX Atlas reads it.")
        gh("release", "upload", CHANNELS, str(dir / channel), "--clobber")
    for t in old([*releases, tag], tag):
        gh("release", "delete", t, "--yes", "--cleanup-tag")
        print(f"{t}: deleted")
    print(f"{download}/{CHANNELS}/{channel}")


if __name__ == "__main__":
    assert old(["geo-2026-W50-lu", "geo-2027-W01-lu", "geo-2026-W53-lu", "valhalla-2026-W01-lu", "geo-2026-W01-be", "v0.1.0"], "geo-2027-W01-lu") == ["geo-2026-W50-lu"]
    assert again("HTTP 403: API rate limit exceeded", True) == 300 and again("HTTP 502: Server Error", False) == 30
    assert again("HTTP 502: Server Error", True) is None and again("HTTP 404: Not Found", False) is None
    main(*sys.argv[1:])
