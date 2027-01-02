# Distribution

| Topic | Doc |
|---|---|
| Lexicon | `overview.md` §2 |
| Bucket layout | `storage.md` §6.3 |
| Licenses | `ingestion.md` D21 |

## 1. Summary

Each week, one Build gives one Artifact per Service and one Places table. `geo publish` puts them in the Bucket and makes a torrent. The S3 object is a web seed of the torrent, so the torrent always has one source. Any person can serve the Artifact from S3 or from the downloaded file without a change.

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
    Published --> Latest: latest-region.json updated
    Latest --> Published: next Week published
    Rejected --> [*]
```

## 3. Operation

### 3.1 Weekly Build

`task build` executes the commands, `geo publish` last. See `overview.md` §3.1 and `build.md` §3.1.

### 3.2 Publication

```mermaid
---
config:
  layout: elk
---
flowchart LR
    check[Compare the key in the Bucket] --> places[Places table]
    places --> tar[Artifact]
    tar --> torrent[Torrent]
    torrent --> latest[latest-region.json]
```

- If the key has the same Manifest and the same size, `geo publish` does not send the Artifact again. Thus a person can start it again after a stop.
- If the key has other bytes, `geo publish` stops before the first write (D16).
- A large file goes to S3 in parts. The object appears only when all the parts are there.
- The magnet link has the URL of the torrent file (`xs`). A client that does not know `xs` must find a peer for the metadata, thus the torrent file is the safe choice.

### 3.3 Artifact layout

The Artifact is an uncompressed tar file. The Manifest is the first entry, so a reader gets it with one Range read. The Manifest gives the offset and the size of each other entry. Thus the server reads the Index files inside the tar without extraction. The Artifact also contains the Rescue Index (`rescue/`, `run.md` D70). It can contain the libpostal model (`libpostal/`, about 2 GB). The public files do not (`licensing.md` D94). The Index files are already compressed by tantivy, so a tar compression gives little. The Tiles of the Router can be in small zstd frames (D142).

### 3.4 GitHub Releases

`tools/release.py` publishes one Artifact without a storage cost. The workflows `region.yml`, `zones.yml`, `groups.yml` and `transit.yml` call it. The script compares the bytes that it sends with the `sha256` of the Manifest. If they are different, the version does not become public.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    draft[Draft Release] --> parts[Parts, one at a time]
    parts --> public[Public Release]
    public --> channel[Channel]
    channel --> delete[Delete the old versions]
```

- The Release also has a copy of its Channel. If the script stops before the Channel, start it again: it reads this copy and changes the Channel only. In GitHub, use "Re-run failed jobs". A new start of `region.yml` ignores a region with its two Releases.
- The script refuses a version that is older than the last public one. Otherwise the Channel would go back.
- It also refuses an Artifact with a large loss (`build.md` D84).
- Only one execution of `region.yml`, of `zones.yml` and of `transit.yml` works at the same time. Two executions could put different files in one Release.

- Each Artifact has its Release. The Release `channels` has one file for each Service and region, for example `valhalla-lu.json`. The server reads that URL.
- The Release has the parts `<name>.tar.000`, `<name>.tar.001`, …, then `SHA256SUMS` and `urls.txt`. A person can continue a download after a stop with `wget -c -i urls.txt`.
- The Channel gives the size of a part after the name of the Artifact: `#part=1887436800`. The server calculates the part of each read. A read can go across two parts.

An operator can copy the public files to a private Bucket. The files keep the same names and the same folders, thus the names of the regions also work there:

```sh
# The Groups of the Geocoder (`build.md` §3.4), the Zones of the Router and the timetables: about 268 GB. Give the names of the Channels for less (geo-fr valhalla-fr).
python3 tools/mirror.py <remote>:my-bucket/atlas

PNEX_ATLAS_CHANNELS=s3://my-bucket/atlas/channels PNEX_ATLAS_ARTIFACT="fr be" PNEX_ATLAS_ROUTING_ARTIFACT="fr be" geo run
```

- `<remote>` is a remote of `rclone` 1.76. The data goes through the computer that executes the command, but not to its disk.
- The command copies only the files that are not on the Bucket, and compares their sizes. It deletes nothing. The server compares the `sha256` (D83).
- The command writes the Channels last. For a new Week, start it again.

## 4. Requirements

1. An Artifact key must never change after the write.
2. The `publish` Stage must refuse an Artifact that did not pass the Gate.
3. The torrent must contain the Artifact, and it must have the S3 URL as a Web seed.
4. The Artifact must contain the Attribution file (`licensing.md` §4).
5. `latest-<region>.json` must change only after the Artifact, the Places table and the torrent are in the Bucket.

## 5. Decisions

- **D15 One tar, Manifest first.** One file for S3, for the torrent and for a local disk. The server reads it without extraction.
- **D16 Immutable weekly keys.** The key contains the Week. Only `latest-<region>.json` and the Channels change (`storage.md` D46).
- **D17 Torrent with S3 Web seed.** The Bucket is the permanent seed. D88 replaces the tool `imdl` and the hybrid format.
- **D88 `geo publish` writes a v1 torrent.** The format is small, thus the Build needs no external tool. All the torrent clients read v1. The torrent has no tracker.
- **D18 Gate before publication.** The `acceptance-tests` execute against the new Artifact. A pass rate lower than the last Week stops the publication.

- **D93 GitHub Releases, in parts, two versions.** GitHub has no limit on the total size, but a file must be smaller than 2 GiB. The tar goes in parts of 1,800 MiB, with no other change. A public Release never changes (D16). The last two versions stay.
- **D102 Names for the public files.** The operator writes `fr be lu` or `world`, not URLs. For the Geocoder, `world` is the 7 Groups and `areas-world` (`build.md` D110). `PNEX_ATLAS_CHANNELS` gives the same names for a private copy (§3.4). The list of the regions is in the binary (`build.md` D101).
- **D103 France before the world.** France goes first, from the Build on GitHub to the update of a server. The world starts only if France is good and if the user agrees.
- **D142 Tiles in small zstd frames.** A first long route waits for the bytes of its Tiles. An entry can be in frames of 128 KB, and the size of each frame is at its end. Thus the server reads only the frames that it needs. The files are 2.9 times smaller: 2.4 GB, not 7 GB, for the west of Germany. The versions before 0.2.26 do not read these files. Thus the Build writes them only with `PNEX_ATLAS_PACKED_TILES=1`.

## 6. Interfaces

### 6.1 Manifest

```json
{
  "format": 1,
  "week": "2026-W49",
  "sha256": "…",
  "schema": 1,
  "entries": {
    "index/open/meta.json": { "offset": 4096, "size": 1234 },
    "admin/areas.bin": { "offset": 8192, "size": 3600000 }
  },
  "pins": { "terms": ["…"], "fast": ["…"], "admin": ["admin/areas.bin"] },
  "sources": { "wof": { "version": "…", "sha256": "…" } },
  "places": "places/2026-W49/"
}
```

`format` is 2 if an entry is in frames (D142). Each frame has the checksum of zstd, and a read of a wrong frame is an error. This entry has `stored`, its number of bytes in the tar. Its `size` and its `sha256` are for the bytes before zstd.

`sha256` is the hash of the tar without the Manifest entry. Each entry also has its own `sha256` (D83). The Cache uses it in the Block key (`storage.md` §2).

### 6.2 `latest-<region>.json`

```json
{ "week": "2026-W49", "artifact": "artifacts/geo-2026-W49-be.tar", "sha256": "…", "torrent": "artifacts/geo-2026-W49-be.torrent", "magnet": "magnet:?xt=…" }
```

`sha256` is the one of the Manifest. A Channel reads only `artifact`, but its path starts from the folder that contains `channels/`. Thus `latest-<region>.json` is not a Channel.

### 6.3 `geo publish`

```sh
PNEX_ATLAS_BUCKET=s3://bucket PNEX_ATLAS_PUBLIC_URL=https://geo.example.com geo publish --week 2026-W49 --region be
```

| Var | Value |
|---|---|
| `PNEX_ATLAS_BUCKET` | the Bucket, `s3://…` or `file:///…` |
| `PNEX_ATLAS_PUBLIC_URL` | the URL where a person reads the Bucket, for the Web seed |
| `AWS_*` | `storage.md` §6.1. The key needs `s3:PutObject`, `s3:GetObject`, `s3:AbortMultipartUpload` and `s3:ListBucket`. Without `s3:ListBucket`, AWS gives `403` for a key that does not exist |

## 7. Remaining work

- The names of the tantivy segment files are random, thus the same data gives another `sha256`. Give them a name from their content.
- `geo publish` does not check the Gate, because `geo gate` has no code (requirement 2). Until then, the person who publishes must execute the tests.
- Write the Feed.
- The Manifest has only `format`, `week`, `sha256` and `entries`. Add `schema`, `sources` and `places`. Delete `pins` if the list of D13 stays in the code.
- Files per region: the Geocoder reads several Artifacts (`storage.md` D95), and the Router reads Zones (`routing.md` D96). Names work for the two (D102). The files of all the regions and the 61 Zones are public. If a file is absent, the server serves the others (`storage.md` D140).
- Public files: the user wants no storage cost, one Build each month at the start, and the last two versions only (D93). The first test is a small region, then the planet.
- France, end to end (D103). France is public, and an empty server gets it (journal `2026-12-22-france-online.md`). The change of the version is not tested with France: publish a second version, then use a machine with space for two versions.
- World: a region with a failed Build must keep its last version. Check each region before it is public.
- GitHub Releases: measure the reads of the planet. GitHub can limit the number of requests, and the server sends one for each 8 MiB. The Releases have no torrent.
- The planet does not fit on a machine of GitHub (`build.md` §3.3). Choose the machine that builds it.
- Legal check of the Artifact before the first public Week: see `licensing.md` §7.
