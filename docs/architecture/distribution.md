# Distribution

| Topic | Doc |
|---|---|
| Lexicon | `overview.md` §2 |
| Bucket layout | `storage.md` §6.3 |
| Licenses | `ingestion.md` D21 |

## 1. Summary

Each week, one Build gives one Artifact per Product and one Places table. `geo publish` puts them in the Bucket and makes a torrent. The S3 object is a web seed of the torrent, so the torrent always has one source. Any person can serve the Artifact from S3 or from the downloaded file without a change.

## 2. Concepts

- **Week**: the ISO week of the Build (`2026-W49`). It is the version of the Artifact.
- **Web seed**: an HTTP URL that a torrent client can use as a peer (BEP 19). Here it is the public URL of the S3 object.
- **Feed**: an RSS file with one item per Artifact. A torrent client can download each new Artifact from it.
- **Gate**: the tests that must pass before the publication.

```mermaid
stateDiagram-v2
    [*] --> Built: index Stages
    Built --> Rejected: Gate fails
    Built --> Published: Gate passes, publish Stage
    Published --> Latest: latest.json updated
    Latest --> Published: next Week published
    Rejected --> [*]
```

## 3. Operation

### 3.1 Weekly Build

`task build` executes the commands, `geo publish` last. See `overview.md` §3.1 and `build.md` §3.1.

### 3.2 Artifact layout

The Artifact is an uncompressed tar file. The Manifest is the first entry, so a reader gets it with one Range read. The Manifest gives the offset and the size of each other entry. Thus the server reads the Index files inside the tar without extraction. The Artifact also contains the Rescue Index (`rescue/`, `run.md` D70) and the libpostal model (`libpostal/`, about 2 GB), so the Run needs no other download (`overview.md` D42). The Index files are already compressed by tantivy, so a tar compression gives little.

## 4. Requirements

1. An Artifact key must never change after the write.
2. The `publish` Stage must refuse an Artifact that did not pass the Gate.
3. The torrent must contain the Artifact, and it must have the S3 URL as a Web seed.
4. The Artifact must contain the Attribution file and one license file per Partition (`licensing.md` §4).
5. `latest.json` must change only after the Artifact, the Places table and the torrent are in the Bucket.

## 5. Decisions

- **D15 One tar, Manifest first.** One file for S3, for the torrent and for a local disk. The server reads it without extraction.
- **D16 Immutable weekly keys.** The key contains the Week. Only `latest.json` and the Channels change (`storage.md` D46).
- **D17 Torrent with S3 Web seed.** A hybrid v1/v2 torrent, made with `imdl` (intermodal, Rust). The Bucket is the permanent seed.
- **D18 Gate before publication.** The `acceptance-tests` execute against the new Artifact. A pass rate lower than the last Week stops the publication.

## 6. Interfaces

### 6.1 Manifest

```json
{
  "format": 1,
  "week": "2026-W49",
  "sha256": "…",
  "schema": 1,
  "entries": {
    "index/meta.json": { "offset": 4096, "size": 1234 },
    "admin/polygons.bin": { "offset": 8192, "size": 512000000 }
  },
  "pins": { "terms": ["…"], "fast": ["…"], "admin": ["admin/polygons.bin"] },
  "sources": { "wof": { "version": "…", "sha256": "…" } },
  "places": "places/2026-W49/"
}
```

`sha256` is the hash of the tar without the Manifest entry. The Cache uses it in the Block key (`storage.md` §2).

### 6.2 `latest.json`

```json
{ "week": "2026-W49", "artifact": "artifacts/geo-2026-W49.tar", "sha256": "…", "magnet": "magnet:?xt=…" }
```

## 7. Remaining work

- The names of the tantivy segment files are random, thus the same data gives another `sha256`. Give them a name from their content.
- `geo index` writes the tar (journal `2026-12-14-build-with-geo.md`). Write the `publish` Stage, with the upload, the torrent and `latest.json`.
- The Manifest has only `format`, `week`, `sha256` and `entries`. Add `schema`, `sources` and `places`. Delete `pins` if the list of D13 stays in the code.
- Add the Attribution file and the license files to the tar (requirement 4). They must be in the tar before the first publication.

- Files per region (continent or country), so a user downloads less. Decide if this is necessary after the size measure of the planet. Option: one Artifact per country, each file with a hotcache (Quickwit method). Each cold open of a file on S3 costs about 5 requests, so do not make many small files.
- Public Bucket: provider, egress cost, and if the Web seed is enough without other seeders.
- Legal check of the Artifact before the first public Week: see `licensing.md` §7.
