#!/usr/bin/env python3
"""Publishes one Artifact in GitHub Releases (docs/architecture/distribution.md §3.4). It needs `gh` with write access.

usage: release.py <Artifact.tar> [bytes of a part]
The Artifact goes in parts to its Release. Then the Channel changes. Then the versions before the last two disappear.
"""
import datetime, hashlib, json, os, pathlib, re, subprocess, sys, tempfile

# GitHub refuses a file of 2 GiB or more.
PART = 1800 << 20
KEEP = 2
CHANNELS = "channels"


def gh(*args, **options):
    return subprocess.run(["gh", *args], check=True, text=True, stdout=subprocess.PIPE, **options).stdout


def old(tags, tag):
    """The versions of the same Service and region as `tag` that are not in the last two."""
    service, region = re.fullmatch(r"(geo|valhalla)-\d{4}-W\d\d-(.+)", tag).groups()
    same = sorted(t for t in tags if re.fullmatch(rf"{service}-\d{{4}}-W\d\d-{re.escape(region)}", t))
    return same[:-KEEP]


def attribution(artifact):
    """The credits of the data: the license asks for them next to the files."""
    return subprocess.run(["tar", "xOf", artifact, "ATTRIBUTION.md"], check=True, text=True, stdout=subprocess.PIPE).stdout


def main(artifact, part=PART):
    artifact, part = pathlib.Path(artifact), int(part)
    tag, size = artifact.stem, artifact.stat().st_size
    old([], tag)
    assert 0 < part <= PART and size / part <= 990, "a Release has 1,000 files at most, of 2 GiB at most"
    repository = gh("repo", "view", "--json", "nameWithOwner", "-q", ".nameWithOwner").strip()
    download = f"https://github.com/{repository}/releases/download"
    releases = {r["tagName"]: r["isDraft"] for r in json.loads(gh("release", "list", "-L", "1000", "--json", "tagName,isDraft"))}
    if releases.get(tag) is False:
        raise SystemExit(f"{tag} is already public, and a version never changes (D16)")
    channel = re.sub(r"-\d{4}-W\d\d", "", tag) + ".json"
    notes = f"""Data of PNeX Atlas: `{artifact.name}`, {size / 1e9:.2f} GB in parts.

The server gets the last version from this URL: `{download}/{CHANNELS}/{channel}`

Download without the server, with a restart after a stop:

```sh
curl -LO {download}/{tag}/urls.txt && wget -c -i urls.txt
curl -LO {download}/{tag}/SHA256SUMS && sha256sum -c SHA256SUMS
cat {artifact.name}.[0-9]* > {artifact.name}
```

{attribution(artifact)}"""
    # GitHub can give the old Channel for a minute after the new one: the server uses the date (storage.md §3.3).
    date = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    with tempfile.TemporaryDirectory(dir=artifact.parent) as dir:
        dir = pathlib.Path(dir)
        if tag not in releases:
            # Nobody sees a draft: the version appears only when it is complete. A prerelease is never the "Latest" of the code.
            gh("release", "create", tag, "--draft", "--prerelease", "--title", tag, "--notes-file", "-", input=notes)
        sums, urls = [], []
        with open(artifact, "rb") as f:
            for i in range(-(-size // part)):
                # One part at a time on the disk.
                file, hash, left = dir / f"{artifact.name}.{i:03}", hashlib.sha256(), part
                with open(file, "wb") as out:
                    while left and (data := f.read(min(left, 1 << 22))):
                        out.write(data)
                        hash.update(data)
                        left -= len(data)
                gh("release", "upload", tag, str(file), "--clobber")
                file.unlink()
                sums.append(f"{hash.hexdigest()}  {file.name}\n")
                urls.append(f"{download}/{tag}/{file.name}\n")
                print(sums[-1], end="", flush=True)
        for name, text in (("SHA256SUMS", "".join(sums)), ("urls.txt", "".join(urls)), (channel, json.dumps({"artifact": f"{tag}/{artifact.name}#part={part}", "date": date}) + "\n")):
            (dir / name).write_text(text)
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
    main(*sys.argv[1:])
