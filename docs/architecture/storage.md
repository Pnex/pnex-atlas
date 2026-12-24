# Storage and cache

| Topic | Doc |
|---|---|
| Lexicon | `overview.md` §2 |
| Artifact format | `distribution.md` §6 |
| Queries that read the Artifact | `run.md` |

## 1. Summary

S3 is the storage backend of pnex-atlas. The Bucket keeps the sources, the Places tables and the Artifacts. `geo run` reads the Artifact from S3 and does not need a local copy. A sparse local file keeps the Artifact blocks that the queries read, and a thread copies the rest in the background. The operator sets the Cache size with env vars, and the server selects a Cache mode from these sizes at start.

## 2. Concepts

- **Object store**: the access layer to S3, from the `object_store` crate. It also reads `file://` paths, for tests and for an Artifact from a torrent.
- **Block**: a fixed-size part of the Artifact, at an aligned offset. The Cache keeps Blocks, not files.
- **Block key**: Artifact sha256 + Block number. A new Artifact gives new keys, so old Blocks never serve a new Artifact.
- **Memory tier**: the Cache part in RAM.
- **Disk tier**: the Cache part in a local folder.
- **Range read**: one S3 `GET` with a `Range` header. It reads one Block or more.
- **Sparse file**: a local file with the size of the remote file. It uses disk space only for the Blocks that it has.
- **Pinned part**: an Artifact part that the server reads at start and keeps in the Cache. Pinned Blocks are never removed.
- **Channel**: a small JSON object in the Bucket (`channels/<name>.json`) that gives the key of one Artifact. `PNEX_ATLAS_ARTIFACT` can give a Channel instead of an Artifact.
- **Swap**: the change from one Artifact to the next in a Run, without a restart.
- **Cache mode**: how the server reads the Artifact (`memory`, `disk` or `blocks`). See §3.1.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    query[Query] --> dir[Artifact reader]
    dir --> mem[Memory tier]
    mem -- miss --> disk[Disk tier]
    disk -- miss --> store[Object store]
    store --> s3[(S3 Bucket)]
    store --> file[(Local file)]
```

## 3. Operation

### 3.1 Selection of the Cache mode

This section is the target (D12). Today the server has only the read of §3.2: it copies the full Artifact into `PNEX_ATLAS_CACHE_DIR`.

The server reads the Manifest, then it compares the Artifact size with the env vars.

```mermaid
---
config:
  layout: elk
---
flowchart TD
    start[Start] --> manifest[Read Manifest]
    manifest --> forced{PNEX_ATLAS_CACHE_MODE set?}
    forced -- yes --> use[Use that mode]
    forced -- auto --> m{Memory tier >= Artifact?}
    m -- yes --> memory[memory: load all in RAM]
    m -- no --> d{Disk tier >= Artifact?}
    d -- yes --> disk[disk: download, check sha256, mmap]
    d -- no --> blocks[blocks: Range reads + Cache]
    memory --> pin[Load Pinned parts]
    disk --> pin
    blocks --> pin
    pin --> ready[Ready]
```

- **`memory`**: one full read of the Artifact. The fastest mode. It needs RAM for the full Artifact.
- **`disk`**: one full download to `PNEX_ATLAS_CACHE_DIR`, then `mmap`. The OS page cache does the memory part. A restart with the same Artifact sha256 does not download again.
- **`blocks`**: the server reads the Blocks that the queries need, and it copies the rest in the background (§3.2). It is the mode for a small machine or a large Artifact. The first query on a cold Block is slower (one Range read per miss).

If the operator forces a mode and the tier is too small, the server stops at start with an error. In `blocks` mode, the Pinned parts must fit in the Memory tier plus the Disk tier. Otherwise, the server stops at start with an error.

### 3.2 Read of a Block

```mermaid
sequenceDiagram
    participant Q as Query
    participant L as Sparse file
    participant S as S3
    participant F as Background copy
    Q->>L: read a range
    alt all the Blocks are in the file
        L-->>Q: mmap of the range
    else some Blocks are missing
        L->>S: parallel Range reads
        S-->>L: bytes
        L-->>Q: mmap of the range
    end
    F->>S: Range reads of the other Blocks
    S-->>L: bytes
```

- tantivy reads full arrays in one piece. The `mmap` gives them with no copy, and the OS page cache keeps them in memory.
- The `mmap` of the files is for random reads (`MADV_RANDOM`), except the `fast` and `fieldnorm` files. Otherwise, the system reads up to 8 MB around each small read.
- The Artifacts of one Bucket or of one server use the same client. Thus the server makes the DNS request and the TLS connection one time.
- The server is ready when the Pinned parts are in the local file. Then a thread copies the rest of the Index.
- When two queries need the same missing Block, the server makes only one Range read.
- A Range read has 8 Blocks maximum. The server makes 16 Range reads at the same time maximum.
- The local folder has the `sha256` of the Artifact as its name. At start, the server deletes the folders of the other Artifacts that no process uses.
- A file with all its Blocks and the correct `sha256` gets a `.done` file next to it. After a restart, the server reads this file from the local disk only. During the copy, an `.at` file gives the position every 256 MiB. After a stop, the next process continues from there.
- Only one process can use a local folder. A second process stops at start with an error.
- If a Range read fails after its retries, the request gives HTTP `503`. The other reads of this request fail immediately.

### 3.3 Change of dataset version

In Pelias, a new dataset needs a new Elasticsearch index, then a change of the index aliases. In pnex-atlas, a new dataset is a new Artifact key. Two ways change the version, and neither needs an alias:

| Way | What the operator changes | Effect |
|---|---|---|
| Rolling update | `PNEX_ATLAS_ARTIFACT` (key or prefix of the new Week) in the Kubernetes `ConfigMap` or the env file | new pods start with the new Artifact, then the old pods stop (`deployment.md` §3.2) |
| Channel | the content of `channels/<name>.json` in the Bucket | each Run reads the Channel at an interval and does a Swap |

```mermaid
sequenceDiagram
    participant O as Operator
    participant B as Bucket
    participant R as Run
    O->>B: write channels/prod.json (new key)
    R->>B: read channels/prod.json (each PNEX_ATLAS_ARTIFACT_POLL)
    B-->>R: new key
    R->>B: read new Manifest, check format version
    R->>R: copy the full Index, load the Components
    R->>R: Swap: new requests use the new Artifact
    R->>R: old requests finish, then delete old Blocks
```

- A Channel contains the key of the Artifact, from the folder that contains `channels/`: `{"artifact": "artifacts/geo-2026-W49.tar"}`.
- A Channel can have a `date` (`2026-12-21T13:51:30Z`). If the date is before the last one, the server ignores the Channel. GitHub can give the old file again for a minute after a change. A rollback needs a new date.
- During the load, the old Artifact serves all the requests. The Swap waits for the full copy of the new Index, so the first requests on it are not slow. Thus the local disk must have space for two Artifacts.
- The server deletes the local folder of the old Artifact at the next read of the Channel.
- The Swap keeps the libpostal model of the start.
- The Swap is atomic for each request. One response always comes from one Artifact.
- If the new Artifact fails (format version, sha256, Component error), the Run keeps the old Artifact and logs the error. It tries again later (D83). `/health/ready` stays `200`.
- Rollback: write the old key in the Channel, or set the old `PNEX_ATLAS_ARTIFACT`. The old Artifact is still in the Bucket (D16).
- Promotion: the operator copies `channels/staging.json` to `channels/prod.json` after a check.
- During a Swap, the memory holds the Pinned parts of two Artifacts. If the memory is too small for two, set `PNEX_ATLAS_ARTIFACT_POLL=0` and use the rolling update.
- Each response gives the Artifact version in the header `X-Geo-Artifact`.

### 3.4 Several regions

`PNEX_ATLAS_ARTIFACT` can give several URLs, with a space between them (D95). The Geocoder then answers as if one Artifact had all these regions.

- The Partitions of all the Artifacts go in one list. The score uses the statistics of all of them, so the order of the results does not depend on the number of Artifacts.
- The server puts together the Admin areas, the names and the Placeholder data at the load. If two Artifacts have the same area, for example the continent, the first one gives it.
- Two regions can have the same Place near their border. The server keeps one copy, the one with a country.
- A name can replace a URL (D102): `fr be lu`. It gives the public file of the region (`distribution.md` §3.4). A country in the region of its neighbours gives that region: `qa` gives `gcc`. `us` gives all the states, and `world` gives all the regions. For the Router, several names give Zones (`routing.md` §3.2).
- Each URL can be a Channel. If one Channel changes, the server copies this Artifact only, then does one Swap.
- The Router puts Zones together in another way (`routing.md` §3.2).

### 3.4 Write

The `geo` build commands write to the Bucket with multipart uploads. An object key contains its version and never changes after the write (`distribution.md` D16). Thus no Cache entry can become wrong.

## 4. Requirements

1. `geo run` must read an Artifact from `s3://` and from `file://` with the same code.
2. The server must log the Cache mode, the tier sizes and the Pinned size at start.
3. The server must never log the S3 credentials or the password of a URL.
4. The server must check the `sha256` of each entry before a Swap, and before it keeps a file for the next start.
5. If the Pinned parts do not fit in the Cache, the server must stop at start with an error.
6. A failed Range read must have retries with backoff. After the last retry, the query must give HTTP `503`, not a wrong result.
7. The server must expose the Cache metrics: hits, misses, Range reads, bytes from S3, used size per tier.
8. The Disk tier must not use more than `PNEX_ATLAS_CACHE_DISK`.
9. `geo run` must write to the local disk only in `PNEX_ATLAS_CACHE_DIR` (at most `PNEX_ATLAS_CACHE_DISK`). The logs go to stdout only.
10. When the Artifact changes, the server must delete the Blocks and the `disk` mode copy of the old Artifact.
11. A Swap must not give errors or mixed responses. A failed Swap must keep the old Artifact in service.
12. Each response must give the Artifact version in the header `X-Geo-Artifact`.

## 5. Decisions

- **D10 S3 is the storage backend.** The Bucket keeps all the data, and the server reads the Artifact through `object_store`. Any S3-compatible service works.
- **D11 Sparse local file with `mmap`.** The server copies the missing Blocks into a sparse file, then it reads the file with `mmap`. A thread copies the rest. This replaces `foyer`: a search on France asks for 237 MiB on average, and a Block Cache copies these bytes for each query.
- **D12 Cache mode from the env vars.** In `auto`, the server selects `memory`, `disk` or `blocks` at start from the tier sizes and the Artifact size.
- **D13 Pinned parts.** The server loads the hot Index parts at start (term dictionaries, fast fields, `fieldnorm` arrays, admin polygons). Thus a cold start does not give slow queries on these parts. The load is a copy of bytes, never a parse (`run.md` D38).
- **D14 Garage for local S3.** The dev compose uses Garage (S3-compatible, Rust, AGPL-3.0) as the local Bucket.
- **D95 Several Artifacts in one Geocoder.** The operator selects the regions, and each region has its own Build. The server reads all their Partitions and puts the small Components together at the load.
- **D46 Version change by key, no alias.** A dataset version is an Artifact key. A rolling update with a new `PNEX_ATLAS_ARTIFACT`, or a Channel with a Swap in the Run, changes the version. Rollback is the old key.
- **D83 One hash per entry.** The Manifest has the `sha256` of each entry. The server compares it with the bytes before a Swap, and at the end of the background copy. If they are different, it does not use the Artifact, or it copies the file again. A load that fails starts again after a time that doubles, 1 h at most. Before this rule, the server used a damaged Index with no error.

## 6. Interfaces

### 6.1 Env vars

Each variable of pnex-atlas starts with `PNEX_ATLAS_`. Only the standard `AWS_*` variables keep their names.

| Var | Value | Default |
|---|---|---|
| `PNEX_ATLAS_ARTIFACT` | an Artifact (`s3://bucket/artifacts/geo-2026-W49.tar`, `file:///data/geo-2026-W49.tar`) or a Channel (`s3://bucket/channels/prod.json`). An `https://` URL is also possible, and `#part=<bytes>` is for an Artifact in parts (`distribution.md` D93). Several URLs or names (`fr be`) with a space between them give several regions (§3.4). It starts the Geocoder | none: the Geocoder is off |
| `PNEX_ATLAS_ROUTING_ARTIFACT` | the same for the Router (`routing.md`), for example `s3://bucket/artifacts/valhalla-2026-W53-be.tar`. One of the vars of the Services is necessary (D92) | none: the Router is off |
| `PNEX_ATLAS_BASEMAP_ARTIFACT` | the same for the Basemap, or a `.pmtiles` file (`basemap.md` §3.3) | none: the Basemap is off |
| `PNEX_ATLAS_CHANNELS` | folder of the Channels for the names of the regions, for example `s3://my-bucket/atlas/channels` (`distribution.md` §3.4) | the public files on GitHub |
| `PNEX_ATLAS_SERVER_URL` | URL of the server for the clients, in the Styles of the Basemap (`basemap.md` §3.4) | from the headers of the request |
| `PNEX_ATLAS_ARTIFACT_POLL` | seconds between two reads of the Channel (`0` = no Swap) | `300` |
| `PNEX_ATLAS_CACHE_MODE` (no code yet) | `auto`, `memory`, `disk`, `blocks` | `auto` |
| `PNEX_ATLAS_CACHE_MEMORY` (no code yet) | size of the Memory tier (`0`, `512MiB`, `16GiB`) | `512MiB` |
| `PNEX_ATLAS_CACHE_DISK` (no code yet) | size of the Disk tier (`0` = no Disk tier) | `0` |
| `PNEX_ATLAS_CACHE_DIR` | folder of the Disk tier. The libpostal model is also there | `/var/cache/geo` |
| `PNEX_ATLAS_LIBPOSTAL_DATA` | folder of the libpostal model, for a server with no access to GitHub. The server uses it if the Artifact has no model (D94) | none: a download of 763 MB to the Cache, one time |
| `PNEX_ATLAS_CACHE_PIN` (no code yet) | comma list: `none`, `terms`, `fast`, `admin`, `all` | `terms,fast,admin` |
| `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` | S3 credentials | none (anonymous read) |
| `AWS_REGION` | S3 region | `us-east-1` |
| `AWS_ENDPOINT_URL` | S3-compatible endpoint (Garage, Scaleway, MinIO, …) | AWS |
| `AWS_ALLOW_HTTP` | `true` for a local endpoint without TLS | `false` |

The libpostal model uses about 1.2 GiB of page cache (memory map) in addition to the Memory tier. Thus the target is `PNEX_ATLAS_CACHE_MEMORY` + 1.2 GiB + the Pinned parts.

A source can be private. This applies to the three Services:

| Source | What the operator gives |
|---|---|
| Private Bucket (`s3://…`) | the `AWS_*` vars. All the `s3://` URLs of one server use the same key |
| `https://` with a user and a password | `https://<user>:<password>@host/planet.pmtiles` (HTTP Basic) |

In the user and the password, write the special characters as in a URL, for example `%23` for `#`. The server refuses `http://`. It does not send a Bearer token or another header.

**Caution:** Put a URL that contains a password in a `Secret` or in an env file. Otherwise a person who can read the configuration gets the password.

The clients of the server do not need this password: the server reads the source for them.

Sizes accept the `KiB`, `MiB`, `GiB` and `TiB` units. The `AWS_*` vars are the standard vars that `object_store` reads.

`geo run` also reads `PNEX_ATLAS_ADDR`, the address of the HTTP port (default `127.0.0.1:4001`), and `PNEX_ATLAS_UI_DIR`, the folder of the Dashboard. In a container, set `PNEX_ATLAS_ADDR` to `0.0.0.0:4001`.

`PNEX_ATLAS_CLIENT_HEADER` is the header where the proxy writes the address of the client, for example `X-Forwarded-For` (`run.md` D85). Set it only behind a proxy that adds this address. Otherwise a client can choose its address. Behind a proxy without this var, all the clients are one client.

### 6.2 Examples

```sh
# Artifact from S3, with a copy in a local folder
PNEX_ATLAS_ARTIFACT=s3://geo/artifacts/geo-2026-W49.tar PNEX_ATLAS_CACHE_DIR=/srv/geo geo run

# Channel: the server changes to the new Artifact without a restart
PNEX_ATLAS_ARTIFACT=s3://geo/channels/prod.json PNEX_ATLAS_CACHE_DIR=/srv/geo geo run

# Public files of France, Belgium and Luxembourg
PNEX_ATLAS_ARTIFACT="fr be lu" PNEX_ATLAS_CACHE_DIR=/srv/geo geo run

# Artifact from the torrent, no S3
PNEX_ATLAS_ARTIFACT=file:///srv/geo-2026-W49.tar geo run
```

### 6.3 Bucket layout

| Key | Content | Written by |
|---|---|---|
| `sources/<source>/<version>/…` | copy of the Source files | `fetch-*` Stages |
| `places/<week>-<region>/` | Places table: one Parquet file per Partition, and the Attribution file | `publish` Stage |
| `stages/<stage>/<stage key>/…` | Stage outputs | each Stage (`build.md` D25) |
| `builds/<week>/manifest.json`, `builds/<week>/lock` | Build manifest, Build lock | each `geo` build command |
| `artifacts/geo-<week>-<region>.tar` | Artifact of the Geocoder | `publish` Stage |
| `artifacts/valhalla-<week>-<region>.tar` | Artifact of the Router | `valhalla-extract` Stage (`routing.md` §6.3) |
| `artifacts/basemap-<week>-<region>.tar` | Artifact of the Basemap | operator |
| `artifacts/geo-<week>-<region>.torrent` | torrent file | `publish` Stage |
| `sources/libpostal/<version>/…` | libpostal model, input of the Artifact | `fetch-libpostal` Stage |
| `latest-<region>.json` | last Artifact: key, sha256, torrent, magnet | `publish` Stage |
| `channels/<name>.json` | Channel: key of the Artifact in service (`prod`, `staging`, …) | operator or GitOps tool |

`<week>` is the ISO week, for example `2026-W49`.

### 6.4 Metrics

| Metric | Type |
|---|---|
| `geo_cache_hits_total{tier}` | counter |
| `geo_cache_misses_total{tier}` | counter |
| `geo_s3_range_reads_total` | counter |
| `geo_s3_bytes_total` | counter |
| `geo_cache_used_bytes{tier}` | gauge |
| `geo_cache_mode{mode}` | gauge (1 for the active mode) |

The code has only `geo_s3_range_reads_total` and `geo_s3_bytes_total`.

## 7. Remaining work

- **Mode with no local disk (user decision of 2026-12-24).** All the Services must be able to work from S3 with no Cache folder and no volume. It is an option, and it can be slow. The Basemap already works this way. The Geocoder needs a Block Cache in memory with a limit. The Router needs another access to the Tiles than one local file (`routing.md` D50). The libpostal model also needs a place.
- Load the libpostal model of the new Artifact in a Swap, if a Week changes the model.
- A `file://` Artifact is copied to `PNEX_ATLAS_CACHE_DIR`, as an `s3://` Artifact. Read it in place, so the machine does not need the space two times.
- The code has only the read of §3.2. `PNEX_ATLAS_CACHE_MODE`, `PNEX_ATLAS_CACHE_MEMORY`, `PNEX_ATLAS_CACHE_DISK` and `PNEX_ATLAS_CACHE_PIN` have no code.
- Choose if the modes of D12 stay. This is the user's choice. The read of §3.2 gives the result of the `disk` mode, with an earlier start. With `PNEX_ATLAS_CACHE_DIR` in a `tmpfs`, it gives the result of the `memory` mode.
- A disk smaller than the Index: the server has no removal of Blocks, so the local disk must have space for the full Index. If the disk is full, the requests that need a missing Block give `503`.
- `/health/ready` gives `200` when the Pinned parts are here, before the end of the copy (`run.md` D106). In the test of France, the p95 was 8 s at first with 16 users (journal `2026-12-13-index-on-s3-load.md`). Measure it again with a cloud S3.
- Private sources: a Bearer token, a header with a key, and a different key for each Bucket (§6.1).
- Measure on a cloud S3. The measures used a local S3 with 20 ms of added delay and 100 MB/s.
- Choose the S3 provider for the public Bucket and the cost of the egress. This is the user's choice.
- `doc` out of the Index (journal `2026-12-11-index-size-belgium.md`): `docs.bin` with postcard records in zstd blocks is 615 MiB for Belgium, and the Index is 16 % smaller in all. The file can have its own Cache policy. The user must choose if the Artifact keeps `doc` in the Index or in a separate Component.
- Zero-copy reads with rkyv and mmap: with no compression, `docs.bin` is 10.1 GiB for Belgium, 16 times the zstd file. In exchange, `/v1/place` gives 56 % more requests per second. The user must choose between the disk space and this throughput.
