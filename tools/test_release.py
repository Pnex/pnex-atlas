#!/usr/bin/env python3
"""The order of a publication (`release.py`), with a false GitHub. usage: test_release.py"""
import contextlib, hashlib, io, json, os, pathlib, tarfile, tempfile

import release

os.environ["GITHUB_REPOSITORY"] = "o/r"
os.environ.pop("PNEX_ATLAS_ACCEPT_LOSS", None)
release.attribution = lambda _: ""


def publish(tag, tags, fail=(), last=1000, copy="{}"):
    """The commands of `gh`, and the text of the error."""
    calls = []

    def gh(*args, **_):
        calls.append(" ".join(a.rpartition("/")[2] if a.startswith("/") else a for a in args if a != "--clobber"))
        if args[:2] == ("release", "view"):
            if "isDraft" in args:
                raise SystemExit("release not found")
            return str(last)
        if args[1] in fail:
            raise SystemExit(f"gh: {fail[args[1]]}")
        return copy

    release.gh, release.public = gh, lambda: set(tags)
    with tempfile.TemporaryDirectory() as dir:
        artifact = pathlib.Path(dir) / f"{tag}.tar"
        body = b"x" * 1024
        manifest = json.dumps({"sha256": hashlib.sha256(body).hexdigest()}).encode()
        head = tarfile.TarInfo("manifest.json")
        head.size = len(manifest)
        artifact.write_bytes(head.tobuf() + manifest.ljust(512, b"\0") + body)
        with contextlib.redirect_stdout(io.StringIO()):
            try:
                release.main(artifact, 1500)
            except SystemExit as e:
                return calls, str(e)
    return calls, None


W = [f"geo-2026-W{n}-lu" for n in (50, 51, 52)]
calls, error = publish(W[2], ["channels", "geo-2026-W52-be", *W[:2]])
at = [next(i for i, c in enumerate(calls) if c.startswith(s)) for s in (f"release create {W[2]} --draft", f"release upload {W[2]} {W[2]}.tar.000", f"release upload {W[2]} {W[2]}.tar.001", f"release upload {W[2]} SHA256SUMS urls.txt geo-lu.json", f"release edit {W[2]} --draft=false", "release upload channels geo-lu.json", f"release delete {W[0]}")]
assert error is None and at == sorted(at) and sum("delete" in c for c in calls) == 1, calls
# An older version changes nothing.
calls, error = publish(W[0], ["channels", *W[1:]])
assert "newer" in error and not calls
# A Release with no Channel after a stop: the next try puts the Channel only.
calls, error = publish(W[2], W)
assert error is None and [c.split()[1] for c in calls] == ["download", "upload"] and "channels geo-lu.json" in calls[1], calls
assert publish(W[2], W, {"download": "no assets match the file pattern"}) == (calls[:1], None)
# Less than 90 % of the last version.
calls, error = publish(W[2], W[:2], last=1_000_000)
assert "Check the Sources" in error and len(calls) == 1
# A Release that disappeared without its tag.
calls, error = publish(W[2], W[:2], {"delete": "release not found"})
assert error is None and calls[-1] == f"api -X DELETE repos/o/r/git/refs/tags/{W[0]}", (error, calls)
print("release.py: correct")
