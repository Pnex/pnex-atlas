# Routing (PNeX Valhalla)

| Topic | Doc |
|---|---|
| Lexicon | `overview.md` §2 |
| Artifact read and Cache | `storage.md` |
| Stages and Build machine | `build.md` |
| Images and env vars | `deployment.md` |

## 1. Summary

PNeX Valhalla is the routing Product of pnex-atlas (D48). It gives the Valhalla API from one Artifact, the Routing artifact. The binary links the Valhalla library through the `valhalla` crate (D49). Thus the routes, the costs and the responses are the same as Valhalla. The Build uses the Valhalla tools as external tools, and the Run uses only the library. The target users are teams that operate Valhalla or GraphHopper today and want one process with one link.

## 2. Concepts

- **Valhalla**: the routing engine in C++ of the Valhalla project (MIT).
- **`valhalla` crate**: the official Rust link to the Valhalla library (`cxx`). It reads Tiles and calculates routes. It does not build Tiles.
- **Valhalla tools**: the Valhalla executables that build the Tiles (`valhalla_build_tiles`, `valhalla_build_extract`). They are in the Build image only.
- **Tile**: one Valhalla graph file for one area and one hierarchy level (0: motorways, 1: main roads, 2: local roads).
- **Tile extract**: one tar file that contains all the Tiles and their index. Valhalla reads it with `mmap`.
- **Routing artifact**: the Artifact of PNeX Valhalla. It is a Tile extract.
- **Actor**: the `valhalla::Actor` object. It answers one request (route, matrix, isochrone, map matching) in the process.
- **Routing oracle**: a Valhalla instance of reference on the same OSM data. We compare PNeX Valhalla with it.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    osm[OSM planet of the Week] --> tools[Valhalla tools]
    tools --> extract[Tile extract]
    extract --> bucket[(Bucket)]
    bucket --> run[Run]
    run --> actor[Actor]
    actor --> api[Valhalla API]
```

## 3. Operation

### 3.1 Build

```mermaid
---
config:
  layout: elk
---
flowchart LR
    f[fetch-osm] --> u[osm-update]
    u --> t[valhalla-tiles]
    t --> x[valhalla-extract]
    x --> g[routing-gate]
    g --> p[publish]
```

| Stage | Tool | Input | Output |
|---|---|---|---|
| `fetch-osm`, `osm-update` | same Stages as PNeX Pelias (`build.md` §3.1) | — | planet of the Week |
| `valhalla-tiles` (`geo route`) | `valhalla_build_admins, `valhalla_build_timezones`, `valhalla_build_tiles` | planet of the Week | Tiles in `work/valhalla-tiles/` |
| `valhalla-extract` | `valhalla_build_extract` | Tiles | Routing artifact |
| `routing-gate` | `geo` | Routing artifact, test requests | comparison report with the Routing oracle |
| `publish` | `geo` | Routing artifact | S3 object, torrent |

- PNeX Pelias and PNeX Valhalla use the same planet of the Week. The Build downloads it one time.
- `osm-filter` of PNeX Pelias removes the turn restrictions and the barriers. Thus `valhalla-tiles` reads the planet of the Week, not the filtered PBF.
- Each Valhalla step changes the Tiles of the step before. Thus `valhalla-tiles` is one Stage with no Shard. A failure starts the Stage again.
- `valhalla-tiles` writes the side files of Valhalla (`ways.bin`, `nodes.bin`, `admins.sqlite`, `timezones.sqlite`) in `work/valhalla-tiles/` only. The Build deletes them at the end of the Stage (`build.md` D40). The Tiles contain the admin and time zone data, so the Run does not need these files (`overview.md` D41).

### 3.2 Run

```mermaid
sequenceDiagram
    participant R as Run
    participant B as Bucket
    participant D as PNEX_ATLAS_CACHE_DIR
    R->>B: read Routing artifact
    B-->>D: full download
    R->>D: check sha256
    R->>R: open Actor on the Tile extract (mmap)
    R->>R: /health/ready gives 200
```

- The Run uses the `disk` Cache mode only (D50). The `memory` mode is the `disk` mode on a `tmpfs` volume.
- `PNEX_ATLAS_CACHE_DIR` can be a Kubernetes `emptyDir` or a temporary volume. Its size must be at least the Routing artifact size.
- A restart with the same sha256 does not download again (`storage.md` §3.1).
- The OS page cache keeps the hot Tiles in memory. The Run does not need RAM for the full Routing artifact.
- The Actor executes in `spawn_blocking`, because Valhalla is synchronous.
- A Swap downloads the new Routing artifact, opens a new Actor, then deletes the old file. During a Swap, `PNEX_ATLAS_CACHE_DIR` holds two Routing artifacts.

## 4. Requirements

1. The Run must read only the Routing artifact. It must not read a Valhalla config file, `admins.sqlite`, `timezones.sqlite` or a Tile folder.
2. The routes of §6.1 must give the same JSON form as the Routing oracle for the same request.
3. The binary must compile without Valhalla when the `routing` feature is off.
4. The Run must stop at start with an error if `PNEX_ATLAS_CACHE_DIR` is smaller than the Routing artifact.
5. The `valhalla-tiles` Stage must write its files only in `work/valhalla-tiles/`.
6. The Valhalla version of the Build image must be the same as the Valhalla version of the `valhalla` crate. The version is part of the Stage key.

## 5. Decisions

- **D49 Valhalla through the `valhalla` crate.** The Run links the Valhalla library, as the geocoder links libpostal (D9). The Build uses the Valhalla tools in the Build image (`build.md` D26). A port of Valhalla to Rust is not necessary. `geolith-routing` is refused because its license (FSL-1.1) forbids a competing service.
- **D50 Routing in `disk` Cache mode only.** The `valhalla` crate reads only a local Tile extract, without HTTP. A route reads hundreds of Tiles in sequence, so a Range read per missing Tile is too slow.

## 6. Interfaces

### 6.1 Routes

Same request and response JSON as Valhalla:

| Route | Actor call |
|---|---|
| `/route` | `route` |
| `/sources_to_targets` | `matrix` |
| `/optimized_route` | `optimized_route` |
| `/isochrone` | `isochrone` |
| `/trace_route` | `trace_route` |
| `/trace_attributes` | `trace_attributes` |
| `/locate` | `locate` |
| `/expansion` | `expansion` |
| `/status` | `status` |

### 6.2 Env vars

Same vars as `storage.md` §6.1. `PNEX_ATLAS_ARTIFACT` gives the Routing artifact (`s3://bucket/artifacts/valhalla-2026-W49.tar`). `PNEX_ATLAS_CACHE_MODE` must be `auto` or `disk`.

### 6.3 Bucket keys

| Key | Content | Written by |
|---|---|---|
| `artifacts/valhalla-<week>.tar` | Routing artifact | `valhalla-extract` Stage |
| `artifacts/valhalla-<week>.torrent` | torrent file | `publish` Stage |
| `channels/valhalla-<name>.json` | Channel of PNeX Valhalla | operator or GitOps tool |

## 7. Remaining work

- Routing oracle: start the Valhalla Docker image on Belgium and record the test requests.
- Prototype on Belgium: `valhalla-tiles`, `valhalla-extract`, then `geo run` with the `routing` feature. Measure the Build time, the start time and the p95 of `/route`.
- Manifest: check if Valhalla accepts a non-Tile entry in the Tile extract. If not, put the Manifest in a separate object next to the Routing artifact.
- Compile time and binary size with the `valhalla` crate (boost, protobuf and cmake in the Build image).
- `/height`: it needs the elevation tiles in the Run. Decide if PNeX Valhalla gives this route.
- Live traffic: Valhalla writes `traffic.tar` in place. This breaks the immutable keys (`distribution.md` D16). Decide if PNeX Valhalla gives live traffic.
- Planet measures: Build time, Routing artifact size, minimum `PNEX_ATLAS_CACHE_DIR` size.
