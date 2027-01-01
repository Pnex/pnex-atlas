#!/usr/bin/env python3
"""Publishes one Artifact in GitHub Releases (docs/architecture/distribution.md §3.4). It needs `gh` with write access.

usage: release.py <Artifact.tar> [bytes of a part]
The Artifact goes in parts to its Release. Then the Channel changes. Then the versions before the last two disappear.
"""
import datetime, hashlib, json, os, pathlib, re, subprocess, sys, tempfile, time

# GitHub refuses a file of 2 GiB or more.
PART = 1800 << 20
KEEP = 2
# D84 on GitHub: a machine has no earlier Week to compare the layers with. A smaller Artifact is a Source that disappeared.
SMALLEST = float(os.environ.get("PNEX_ATLAS_SMALLEST", "0.9"))
# A part needs 1 min to 3 min. One upload stayed blocked for more than 2 hours.
TIMEOUT = 900
CHANNELS = "channels"


def again(error, create):
    """The seconds before the next try, or None. A workflow has 1,000 API calls per hour for all its machines."""
    if "rate limit" in error.lower():
        return 300
    # After an error of the server, the Release can exist: a second `create` would make a second draft.
    network = r"HTTP (408|5\d\d)|time(d )?out|connection re(set|fused)|error connecting|broken pipe|unreachable|EOF"
    return 30 if not create and re.search(network, error, re.I) else None


def gh(*args, **options):
    for left in reversed(range(15)):
        try:
            done = subprocess.run(["gh", *args], text=True, capture_output=True, timeout=TIMEOUT, **options)
        except subprocess.TimeoutExpired:
            done = subprocess.CompletedProcess(args, 1, "", f"timeout after {TIMEOUT} s")
        if done.returncode == 0:
            return done.stdout
        wait = again(done.stderr, args[:2] == ("release", "create"))
        if wait is None or not left:
            raise SystemExit(f"gh {' '.join(args[:3])}: {done.stderr}")
        print(f"gh {' '.join(args[:3])}: {done.stderr.strip()}, next try in {wait} s", file=sys.stderr, flush=True)
        time.sleep(wait)


def public():
    """The tags of all the public Releases. A draft has no tag. This is not an API call, thus it has no limit."""
    for left in reversed(range(5)):
        try:
            refs = subprocess.run(["git", "ls-remote", "--tags", "--refs", "origin"], check=True, text=True, stdout=subprocess.PIPE, cwd=pathlib.Path(__file__).parent).stdout
            break
        except subprocess.CalledProcessError:
            if not left:
                raise
            time.sleep(30)
    return {line.split("refs/tags/")[1] for line in refs.splitlines()}


def is_draft(tag):
    """An earlier try that stopped can leave a draft."""
    try:
        return bool(gh("release", "view", tag, "--json", "isDraft"))
    except SystemExit as e:
        if "not found" in str(e):
            return False
        raise


def old(tags, tag):
    """The versions of the same Service and region as `tag` that are not in the last two."""
    service, region = re.fullmatch(r"(geo|valhalla|transit)-\d{4}-W\d\d-(.+)", tag).groups()
    same = sorted(t for t in tags if re.fullmatch(rf"{service}-\d{{4}}-W\d\d-{re.escape(region)}", t))
    return same[:-KEEP]


def delete(tag, repository):
    try:
        gh("release", "delete", tag, "--yes", "--cleanup-tag")
    except SystemExit as e:
        # An earlier try deleted the Release, not its tag.
        if "not found" not in str(e):
            raise
        if tag in public():
            gh("api", "-X", "DELETE", f"repos/{repository}/git/refs/tags/{tag}")
    print(f"{tag}: deleted")


def attribution(artifact):
    """The credits of the data: the license asks for them next to the files."""
    text = subprocess.run(["tar", "xOf", artifact, "ATTRIBUTION.md"], check=True, text=True, stdout=subprocess.PIPE).stdout
    # `geo transit` writes this for a GTFS file that is not in gtfs.json: its license is not known.
    if "that the operator of this server added" in text:
        raise SystemExit(f"{artifact} has a file with no known license, it must not be public:\n{text}")
    return text


class Check:
    """The hash of the bytes that go to GitHub, to compare with the Manifest: the disk of a machine damaged one file of 1 GB."""

    def __init__(self, artifact):
        with open(artifact, "rb") as f:
            size = int(f.read(512)[124:135], 8)
            self.sha256 = json.loads(f.read(size))["sha256"]
        # The hash of the Manifest is the hash of all that is after it, and an entry of a tar fills blocks of 512 bytes.
        self.skip, self.hash = 512 + -(-size // 512) * 512, hashlib.sha256()

    def update(self, data):
        self.hash.update(memoryview(data)[self.skip:])
        self.skip = max(0, self.skip - len(data))

    def end(self):
        if self.hash.hexdigest() != self.sha256:
            raise SystemExit("the Artifact does not have the sha256 of its Manifest: it is damaged, build it again")


def main(artifact, part=PART):
    artifact, part = pathlib.Path(artifact), int(part)
    tag = artifact.stem
    old([], tag)
    repository = os.environ.get("GITHUB_REPOSITORY") or gh("repo", "view", "--json", "nameWithOwner", "-q", ".nameWithOwner").strip()
    download = f"https://github.com/{repository}/releases/download"
    releases = public()
    series = lambda t: re.sub(r"-\d{4}-W\d\d", "", t)
    channel = series(tag) + ".json"
    same = sorted(t for t in releases if series(t) == series(tag))
    if same and same[-1] > tag:
        raise SystemExit(f"{same[-1]} is public and newer than {tag}: the Channel must not go back")
    if tag in releases:
        # A version never changes (D16). An earlier try can have stopped before the Channel: its Release has a copy.
        print(f"{tag} is already public")
        try:
            text = gh("release", "download", tag, "--pattern", channel, "--output", "-")
        except SystemExit as e:
            if "no assets match" in str(e):
                return
            raise
        with tempfile.TemporaryDirectory() as dir:
            (file := pathlib.Path(dir) / channel).write_text(text)
            gh("release", "upload", CHANNELS, str(file), "--clobber")
        return
    size = artifact.stat().st_size
    assert 0 < part <= PART and size / part <= 990, "a Release has 1,000 files at most, of 2 GiB at most"
    if same and "PNEX_ATLAS_ACCEPT_LOSS" not in os.environ:
        last = int(gh("release", "view", same[-1], "--json", "assets", "-q", "[.assets[].size] | add"))
        if size < last * SMALLEST:
            raise SystemExit(f"{artifact.name} has {size} bytes, and {same[-1]} has {last}. Check the Sources. If the loss is correct, set PNEX_ATLAS_ACCEPT_LOSS=1")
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
        if is_draft(tag):
            # Its parts can have another size: one that stays would damage the file of `cat`.
            gh("release", "delete", tag, "--yes")
        for left in reversed(range(4)):
            try:
                # Nobody sees a draft: the version appears only when it is complete. A prerelease is never the "Latest" of the code.
                gh("release", "create", tag, "--draft", "--prerelease", "--title", tag, "--notes-file", "-", input=notes)
                break
            except SystemExit as e:
                if again(str(e), False) is None or not left:
                    raise
                time.sleep(30)
                # The error can come after the work.
                if is_draft(tag):
                    break
        sums, urls, check = [], [], Check(artifact)
        with open(artifact, "rb") as f:
            for i in range(-(-size // part)):
                # One part at a time on the disk.
                file, hash, left = dir / f"{artifact.name}.{i:03}", hashlib.sha256(), part
                with open(file, "wb") as out:
                    while left and (data := f.read(min(left, 1 << 22))):
                        out.write(data)
                        hash.update(data)
                        check.update(data)
                        left -= len(data)
                gh("release", "upload", tag, str(file), "--clobber")
                file.unlink()
                sums.append(f"{hash.hexdigest()}  {file.name}\n")
                urls.append(f"{download}/{tag}/{file.name}\n")
                print(sums[-1], end="", flush=True)
        check.end()
        for name, text in (("SHA256SUMS", "".join(sums)), ("urls.txt", "".join(urls)), (channel, json.dumps({"artifact": f"{tag}/{artifact.name}#part={part}", "date": date}) + "\n")):
            (dir / name).write_text(text)
        gh("release", "upload", tag, str(dir / "SHA256SUMS"), str(dir / "urls.txt"), str(dir / channel), "--clobber")
        gh("release", "edit", tag, "--draft=false")
        if CHANNELS not in releases:
            gh("release", "create", CHANNELS, "--prerelease", "--title", "Channels", "--notes", "Each file gives the last version of the data of one region. PNeX Atlas reads it.")
        gh("release", "upload", CHANNELS, str(dir / channel), "--clobber")
    for t in old([*releases, tag], tag):
        delete(t, repository)
    print(f"{download}/{CHANNELS}/{channel}")


if __name__ == "__main__":
    assert old(["geo-2026-W50-lu", "geo-2027-W01-lu", "geo-2026-W53-lu", "valhalla-2026-W01-lu", "geo-2026-W01-be", "v0.1.0"], "geo-2027-W01-lu") == ["geo-2026-W50-lu"]
    assert old(["transit-2026-W50-fr", "transit-2026-W51-fr", "transit-2026-W52-fr", "geo-2026-W40-fr"], "transit-2026-W52-fr") == ["transit-2026-W50-fr"]
    assert again("HTTP 403: API rate limit exceeded", True) == 300 and again("HTTP 502: Server Error", False) == 30
    assert again("HTTP 408: Upload body timed out due to inactivity", False) == 30
    for error in ("dial tcp: connection refused", "write: broken pipe", "read: connection timed out", "Client.Timeout exceeded", "error connecting to api.github.com", "network is unreachable"):
        assert again(error, False) == 30, error
    assert again("HTTP 502: Server Error", True) is None and again("HTTP 404: Not Found", False) is None
    if sys.argv[1:] != ["--test"]:
        main(*sys.argv[1:])
