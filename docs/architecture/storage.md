# Storage and cache

| Topic | Doc |
|---|---|
| Lexicon | `overview.md` §2 |
| Artifact format | `distribution.md` §6 |
| Queries that read the Artifact | `run.md` |

## 1. Summary

S3 is the storage backend of pnex-geo. The Bucket keeps the sources, the Places tables and the Artifacts. `geo run` reads the Artifact from S3 and does not need a local copy. A Cache in memory and on disk keeps the Artifact blocks that the queries read. The operator sets the Cache size with env vars, and the server selects a Cache mode from these sizes at start.

## 2. Concepts

- **Object store**: the access layer to S3, from the `object_store` crate. It also reads `file://` paths, for tests and for an Artifact from a torrent.
- **Block**: a fixed-size part of the Artifact, at an aligned offset. The Cache keeps Blocks, not files.
- **Block key**: Artifact sha256 + Block number. A new Artifact gives new keys, so old Blocks never serve a new Artifact.
- **Memory tier**: the Cache part in RAM.
- **Disk tier**: the Cache part in a local folder.
- **Range read**: one S3 `GET` with a `Range` header. It reads one Block or more.
- **Pinned part**: an Artifact part that the server reads at start and keeps in the Cache. Pinned Blocks are never removed.
- **Channel**: a small JSON object in the Bucket (`channels/<name>.json`) that gives the key of one Artifact. `GEO_ARTIFACT` can give a Channel instead of an Artifact.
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

The server reads the Manifest, then it compares the Artifact size with the env vars.

```mermaid
---
config:
  layout: elk
---
flowchart TD
    start[Start] --> manifest[Read Manifest]
    manifest --> forced{GEO_CACHE_MODE set?}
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
- **`disk`**: one full download to `GEO_CACHE_DIR`, then `mmap`. The OS page cache does the memory part. A restart with the same Artifact sha256 does not download again.
- **`blocks`**: the server reads only the Blocks that the queries need. It is the mode for a small machine or a large Artifact. The first query on a cold Block is slower (one Range read per miss).

If the operator forces a mode and the tier is too small, the server stops at start with an error. In `blocks` mode, the Pinned parts must fit in the Memory tier plus the Disk tier. Otherwise, the server stops at start with an error.

### 3.2 Read of a Block in `blocks` mode

```mermaid
sequenceDiagram
    participant Q as Query (blocking thread)
    participant M as Memory tier
    participant D as Disk tier
    participant S as S3
    Q->>M: get(sha256, n)
    alt hit
        M-->>Q: bytes
    else miss
        M->>D: get(sha256, n)
        alt hit
            D-->>M: bytes
        else miss
            D->>S: GET Range n
            S-->>D: bytes
        end
        M-->>Q: bytes
    end
```

- tantivy reads files with a synchronous API. The search executes in `spawn_blocking`, and the Artifact reader waits for the Object store with `Handle::block_on`.
- When two queries need the same missing Block, the Cache makes only one Range read.
- One Range read can read some adjacent Blocks together (`GEO_CACHE_READAHEAD`).
- The Cache removes the Blocks that queries used least recently, except the Pinned Blocks.

### 3.3 Change of dataset version

In Pelias, a new dataset needs a new Elasticsearch index, then a change of the index aliases. In pnex-geo, a new dataset is a new Artifact key. Two ways change the version, and neither needs an alias:

| Way | What the operator changes | Effect |
|---|---|---|
| Rolling update | `GEO_ARTIFACT` (key or prefix of the new Week) in the Kubernetes `ConfigMap` or the env file | new pods start with the new Artifact, then the old pods stop (`deployment.md` §3.2) |
| Channel | the content of `channels/<name>.json` in the Bucket | each Run reads the Channel at an interval and does a Swap |

```mermaid
sequenceDiagram
    participant O as Operator
    participant B as Bucket
    participant R as Run
    O->>B: write channels/prod.json (new key)
    R->>B: read channels/prod.json (each GEO_ARTIFACT_POLL)
    B-->>R: new key
    R->>B: read new Manifest, check format version
    R->>R: load the Components of the new Artifact
    R->>R: Swap: new requests use the new Artifact
    R->>R: old requests finish, then delete old Blocks
```

- During the load, the old Artifact serves all the requests.
- The Swap is atomic for each request. One response always comes from one Artifact.
- If the new Artifact fails (format version, sha256, Component error), the Run keeps the old Artifact and logs the error. `/health/ready` stays `200`.
- Rollback: write the old key in the Channel, or set the old `GEO_ARTIFACT`. The old Artifact is still in the Bucket (D16).
- Promotion: the operator copies `channels/staging.json` to `channels/prod.json` after a check.
- During a Swap, the memory holds the Pinned parts of two Artifacts. If the memory is too small for two, set `GEO_ARTIFACT_POLL=0` and use the rolling update.
- Each response gives the Artifact version in the header `X-Geo-Artifact`.

### 3.4 Write

The `geo` build commands write to the Bucket with multipart uploads. An object key contains its version and never changes after the write (`distribution.md` D16). Thus no Cache entry can become wrong.

## 4. Requirements

1. `geo run` must read an Artifact from `s3://` and from `file://` with the same code.
2. The server must log the Cache mode, the tier sizes and the Pinned size at start.
3. The server must never log the S3 credentials.
4. The server must check the sha256 of the Artifact in `disk` mode before the first query.
5. If the Pinned parts do not fit in the Cache, the server must stop at start with an error.
6. A failed Range read must have retries with backoff. After the last retry, the query must give HTTP `503`, not a wrong result.
7. The server must expose the Cache metrics: hits, misses, Range reads, bytes from S3, used size per tier.
8. The Disk tier must not use more than `GEO_CACHE_DISK`.
9. `geo run` must write to the local disk only in `GEO_CACHE_DIR` (at most `GEO_CACHE_DISK`) and in `GEO_LIBPOSTAL_DIR` (one model). The logs go to stdout only.
10. When the Artifact changes, the server must delete the Blocks and the `disk` mode copy of the old Artifact.
11. A Swap must not give errors or mixed responses. A failed Swap must keep the old Artifact in service.
12. Each response must give the Artifact version in the header `X-Geo-Artifact`.

## 5. Decisions

- **D10 S3 is the storage backend.** The Bucket keeps all the data, and the server reads the Artifact through `object_store`. Any S3-compatible service works.
- **D11 Two-tier Block Cache.** Memory tier and Disk tier with the `foyer` hybrid cache, in front of the Range reads.
- **D12 Cache mode from the env vars.** In `auto`, the server selects `memory`, `disk` or `blocks` at start from the tier sizes and the Artifact size.
- **D13 Pinned parts.** The server loads the hot Index parts at start (term dictionaries, fast fields, admin polygons). Thus a cold start does not give slow queries on these parts. The load is a copy of bytes, never a parse (`run.md` D38).
- **D14 Garage for local S3.** The dev compose uses Garage (S3-compatible, Rust, AGPL-3.0) as the local Bucket.
- **D46 Version change by key, no alias.** A dataset version is an Artifact key. A rolling update with a new `GEO_ARTIFACT`, or a Channel with a Swap in the Run, changes the version. Rollback is the old key.

## 6. Interfaces

### 6.1 Env vars

| Var | Value | Default |
|---|---|---|
| `GEO_ARTIFACT` | an Artifact (`s3://bucket/artifacts/geo-2026-W49.tar`, `file:///data/geo-2026-W49.tar`) or a Channel (`s3://bucket/channels/prod.json`) | required |
| `GEO_ARTIFACT_POLL` | interval of the Channel read (`0` = no Swap) | `5m` |
| `GEO_CACHE_MODE` | `auto`, `memory`, `disk`, `blocks` | `auto` |
| `GEO_CACHE_MEMORY` | size of the Memory tier (`0`, `512MiB`, `16GiB`) | `512MiB` |
| `GEO_CACHE_DISK` | size of the Disk tier (`0` = no Disk tier) | `0` |
| `GEO_CACHE_DIR` | folder of the Disk tier | `/var/cache/geo` |
| `GEO_CACHE_BLOCK` | Block size | `1MiB` |
| `GEO_CACHE_READAHEAD` | number of adjacent Blocks per Range read | `0` |
| `GEO_LIBPOSTAL_DIR` | local folder of the libpostal model. libpostal reads files, so the server copies the `libpostal/` entries of the Artifact to this folder at start. It skips the copy if the folder has the same model version. | `/var/lib/geo/libpostal` |
| `GEO_CACHE_PIN` | comma list: `none`, `terms`, `fast`, `admin`, `all` | `terms,fast,admin` |
| `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` | S3 credentials | none (anonymous read) |
| `AWS_REGION` | S3 region | `us-east-1` |
| `AWS_ENDPOINT_URL` | S3-compatible endpoint (Garage, Scaleway, MinIO, …) | AWS |
| `AWS_ALLOW_HTTP` | `true` for a local endpoint without TLS | `false` |

The libpostal model uses about 1.2 GiB of page cache (memory map) in addition to the Memory tier. Thus a machine needs at least `GEO_CACHE_MEMORY` + 1.2 GiB + the Pinned parts.

Sizes accept the `KiB`, `MiB`, `GiB` and `TiB` units. The `AWS_*` vars are the standard vars that `object_store` reads.

### 6.2 Examples

```sh
# Small VM: 2 GiB RAM, cold Blocks from S3
GEO_ARTIFACT=s3://geo/artifacts/geo-2026-W49.tar GEO_CACHE_MEMORY=1GiB geo run

# Server with a local SSD: one download, then mmap
GEO_ARTIFACT=s3://geo/artifacts/geo-2026-W49.tar GEO_CACHE_DISK=400GiB geo run

# Artifact from the torrent, no S3
GEO_ARTIFACT=file:///srv/geo-2026-W49.tar geo run
```

### 6.3 Bucket layout

| Key | Content | Written by |
|---|---|---|
| `sources/<source>/<version>/…` | copy of the Source files | `fetch-*` Stages |
| `places/<week>/<partition>/part-*.parquet` | Places table | `places` Stage |
| `stages/<stage>/<stage key>/…` | Stage outputs | each Stage (`build.md` D25) |
| `builds/<week>/manifest.json`, `builds/<week>/lock` | Build manifest, Build lock | each `geo` build command |
| `artifacts/geo-<week>.tar` | Artifact of PNeX Pelias | `index-build` Stage |
| `artifacts/valhalla-<week>.tar` | Artifact of PNeX Valhalla | `valhalla-extract` Stage (`routing.md` §6.3) |
| `artifacts/geo-<week>.torrent` | torrent file | `publish` Stage |
| `sources/libpostal/<version>/…` | libpostal model, input of the Artifact | `fetch-libpostal` Stage |
| `latest.json` | last Artifact: key, sha256, magnet | `publish` Stage |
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

## 7. Remaining work

- Choose the Cache of the `blocks` mode (D11). This is the user's choice. Tantivy reads full arrays in one piece, so a search on France asks for 237 MiB on average (journal `2026-12-13-blocks-mode-prototype.md`).
  - `foyer` (D11 today): each query copies these bytes from the Blocks, if the Pinned parts are not in one piece.
  - A sparse local file with `mmap`: no copy, and the same code for the `disk` mode. It needs a local disk. The prototype has a p95 of 26 ms on France with a full Cache, and 3.4 s on the first 100 queries.
- Add the `fieldnorm` files to the Pinned parts (D13). The queries on France used 0.8 GiB of them.
- Measure `blocks` mode on Garage and on a cloud S3, with parallel Range reads. The prototype used a simulated S3. Blocks of 1 MiB gave the best latency.
- Choose the S3 provider for the public Bucket and the cost of the egress. This is the user's choice.
- `doc` out of the Index (journal `2026-12-11-index-size-belgium.md`): `docs.bin` with postcard records in zstd blocks is 615 MiB for Belgium, and the Index is 16 % smaller in all. The file can have its own Cache policy. The user must choose if the Artifact keeps `doc` in the Index or in a separate Component.
- Zero-copy reads with rkyv and mmap: with no compression, `docs.bin` is 10.1 GiB for Belgium, 16 times the zstd file. In exchange, `/v1/place` gives 56 % more requests per second. The user must choose between the disk space and this throughput.
