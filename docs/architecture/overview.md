# Overview

| Topic | Doc |
|---|---|
| Domains | `data-model.md`, `run.md`, `routing.md`, `basemap.md`, `storage.md`, `ingestion.md`, `build.md`, `distribution.md`, `licensing.md`, `deployment.md`, `ui.md` |
| Next steps | `roadmap.md` |
| Pelias repositories | `docs/journal/2026-12-03-pelias-inventory.md` |

## 1. Summary

PNeX Atlas is one product in Rust with three Services: the Geocoder, the Router (D92) and the Basemap (D97). The Geocoder replaces the Pelias stack: about 60 repositories, Node.js services and an Elasticsearch cluster. The Router replaces the Valhalla services, the Valhalla tools and their side files (`routing.md`). The Basemap replaces a tile server (`basemap.md`). The C++ part is a library linked in the binary: Valhalla (D49). libpostal is ported to Rust (D52). One binary does all the work: it ingests the sources, builds the Artifacts and serves the APIs. Each week, one Artifact per Service goes on S3 and in a torrent. The target users are teams that operate Pelias or Valhalla today, and people who want these services without a cluster.

## 2. Concepts

This section is the project lexicon. All the docs use these words with these meanings only.

- **Service**: one function of PNeX Atlas, with its own Artifact and its own API. The operator starts one Service or more.
- **Geocoder**: the Service that finds addresses and places. It gives the Pelias API, and the APIs of Nominatim, Photon and Addok (D69).
- **Router**: the Service that calculates routes, matrices and isochrones. It gives the Valhalla API.
- **Basemap**: the third Service. It gives the background map as vector tiles (`basemap.md` D97).
- **Transit**: the fourth Service. It gives the journeys of the public transport with the API of MOTIS (`transit.md` D164).
- **Source**: one open data input. The sources are Who's On First (WOF), OpenStreetMap (OSM), OpenAddresses (OA) and Geonames.
- **Place**: one geocoder record (an address, a street, a venue or an admin area). See `data-model.md`.
- **Admin area**: a Place from WOF with a polygon (country, region, locality, and the other WOF layers).
- **Layer**: the kind of a Place (`address`, `street`, `venue`, `locality`, …). Same values as Pelias.
- **Gid**: the global identifier of a Place, `source:layer:id`. Same format as Pelias.
- **Places table**: the canonical list of all the Places of one build, in GeoParquet.
- **Partition**: the part of the data for one license family (`odbl` or `open`). See `licensing.md`.
- **Index**: the tantivy search index of one Partition of the Places table.
- **Rescue Index**: the second index of one Partition. It finds the Places of a text with typos (`run.md` D70).
- **Artifact**: one uncompressed tar file of one Service. For the Geocoder, it contains the manifest, the Index and the admin polygons. For the Router, it contains the Tiles (`routing.md`). The server reads it directly.
- **Manifest**: the JSON file at the start of the Artifact. It gives the version, the offset of each part, the hashes and the source versions.
- **Build**: the generation of the files for S3 (`task build`): one Places table, one Artifact and its torrent per Week. It executes as Stages. See `build.md`.
- **Run**: the application in production (`geo run`), started by Kubernetes or Docker. It reads one Artifact per Service and gives their APIs. See `run.md` and `routing.md`.
- **Build machine**, **Run machine**: the machine of a Build, the machine of a Run. They are never the same machine.
- **Bucket**: the S3 bucket that keeps the sources, the Places tables and the Artifacts.
- **Cache**: the memory and disk copy of Artifact blocks in the server. See `storage.md`.
- **Oracle**: a Pelias instance of reference, with its acceptance tests. We compare the Geocoder with it. The Router has its own Oracle (`routing.md`).

```mermaid
---
config:
  layout: elk
---
flowchart LR
    src[Sources] --> ingest
    ingest --> places[Places table]
    places --> index[index Stages]
    index --> artifact[Artifact]
    artifact --> bucket[Bucket]
    bucket --> run[Run]
    bucket --> torrent[Torrent]
    run --> cache[Cache]
    run --> api["/v1 API"]
```

## 3. Operation

### 3.1 One binary, one Taskfile for the Build

The binary `geo` has one command per group of Stages, plus `run`. The `Taskfile.yml` at the root of the repository chains the Build commands and the tests. It also cleans `target/` on a development machine (`task clean`). It does not start or deploy the Run: Kubernetes (Helm chart) or Docker starts the Run (`deployment.md`).

| Task | Commands, in order | Output | Doc |
|---|---|---|---|
| `task build` | `geo fetch` → `geo ingest` → `geo index` → `geo route` → `geo gate` → `geo publish` | the files on S3: Places table, one Artifact per Service, torrents | `build.md` |

| Command | Stages | Doc |
|---|---|---|
| `geo fetch` | `fetch-*`, `osm-update`, `osm-filter` | `build.md` §3.1 |
| `geo ingest` | `*-parse`, `admin-polygons`, `admin-lookup`, `places` | `ingestion.md` |
| `geo index` | `index-build`, `coarse-build`, `parser-dicts`, `interpolation-build`, `roads-build`, Artifact pack | `run.md` §6 |
| `geo route` | `valhalla-tiles`, `valhalla-extract` | `routing.md` §3.1 |
| `geo basemap` | Basemap artifact pack | `basemap.md` §3.1 |
| `geo transit` | timetable, Transit artifact pack | `transit.md` §3.1 |
| `geo gate` | `gate`, `routing-gate` | `distribution.md` D18 |
| `geo publish` | `publish` | `distribution.md` |
| `geo run` | — (the Run) | `run.md`, `routing.md` |

### 3.2 Pelias components and their replacement

| Role | Pelias today | Geocoder |
|---|---|---|
| HTTP API | `api`, `query`, `sorting`, `labels` | crate `server` (axum) |
| Search database | Elasticsearch, `schema`, `dbclient` | tantivy, in the binary (D6) |
| Query parser | `parser`, `libpostal-service` | port of libpostal in the binary, plus a port of `parser` (D9, D52) |
| Coarse geocoder | `placeholder` | crate `placeholder` (D32) |
| Point-in-polygon | `pip-service`, `wof-admin-lookup` | crate `admin` (D8) |
| Interpolation | `interpolation` | projected addresses in the Artifact (`run.md` §3.4). No code yet |
| Importers | `whosonfirst`, `openstreetmap`, `pbf2json`, `openaddresses`, `geonames`, `polylines`, `csv-importer` | crate `ingest` |
| Deployment | `docker` (compose of 6 to 8 services) | one binary, one Artifact (D1) |
| Tests | `acceptance-tests`, `fuzzy-tester`, `compare` | kept as they are, against the Oracle (D2) |

### 3.3 Use from PNeX

PNeX stays generic: it calls each map engine at a URL, and it does not link the code of Atlas. An organization selects a type and a URL in its geo providers. Thus Atlas replaces the other engines with a change of URL. No code of PNeX changes.

| Use in PNeX | Engine to replace | Type of provider | URL on Atlas |
|---|---|---|---|
| Address search, reverse | Photon | `photon` | `<atlas>/photon` |
| Route | GraphHopper | `valhalla` | `<atlas>/valhalla` |
| Background map | Martin | `basemap` | `<atlas>/basemap/styles/<name>.json` |

Atlas does not replace the layers of an organization (zones, networks, parcels). PNeX keeps them in PostGIS and serves them.

### 3.4 Workspace

| Crate | Content |
|---|---|
| `model` | `Place`, `Gid`, `Layer`, address parts, hierarchy |
| `storage` | S3 access, Cache, Artifact reader |
| `admin` | point-in-polygon on WOF polygons |
| `analysis` | the Pelias Analyzers as tantivy filters (D29) |
| `parser` | port of `pelias/parser` (D9) |
| `postal` | Rust port of libpostal: `parse_address` (D52) |
| `addrparse` | the new address parser (D53). The server does not use it yet |
| `placeholder` | Coarse geocoder: port of `pelias/placeholder` (D32) |
| `places` | write and read of the Places table (D5) |
| `ingest` | one module per Source |
| `index` | tantivy schema, build, queries |
| `server` | axum, Pelias-compatible routes. With the feature `routing`: the Valhalla API (D49) |
| `rescue` | Rescue Index: build and search (`run.md` D70) |
| `ui` | the Dashboard (`ui.md`) |
| `transit` | link to nigiri, the timetable engine (`transit.md` D164) |
| `geo` (bin) | the commands of §3.1. `ingest`, `index`, `route`, `publish` and `run` have code (`build.md` §7) |

One crate is in the design and has no code: `roads` (Road index and map matching, D36 and D37).

## 4. Requirements

1. One binary must do the Build and the Run. External tools are permitted only in the Build (`build.md` D26).
2. `geo run` must need only one link per Service and region: the Artifact URL (`PNEX_ATLAS_ARTIFACT`, `PNEX_ATLAS_ROUTING_ARTIFACT`, `PNEX_ATLAS_BASEMAP_ARTIFACT`, `PNEX_ATLAS_TRANSIT_ARTIFACT`). The other env vars are optional (credentials, Cache sizes). No other service, no other file.
3. The API of each Service must give the same JSON form as Pelias (Geocoder) or Valhalla (Router) for the same request. A client of Pelias or Valhalla must work with only a new base URL.
4. The pass rate of `acceptance-tests` must be equal to or higher than the pass rate of the Oracle.
5. `geo` must not create a database file: no SQLite, LevelDB, RocksDB, redb or sled file. The only files that `geo` writes are the files of §6. The Build can read a Source in any format (SQLite, PBF, CSV, Parquet).
6. `cargo deny check bans` must refuse the embedded database crates of §6.2. `rusqlite` stays permitted only to read the WOF Source files.
7. The repository must deliver the Build, the distribution, the tests and the deployment files (`Dockerfile`, Compose file). It must not contain a deploy or promotion task.

## 5. Decisions

- **D1 One binary, one Artifact per Service.** No separate search server, no microservices. The Artifact holds all the data that its Service needs (D92).
- **D2 Pelias-compatible API.** The `/v1/*` routes and the GeoJSON output stay the same. The Pelias test tools become our regression tests.
- **D3 Oracle first, ingest first.** Phase 0 builds the Oracle on Belgium. The ingest Stages come before the Run. Each Source must give the same Places as the Oracle before the next Source starts.
- **D41 No side databases.** Pelias leaves SQLite and LevelDB files on the disks (placeholder, interpolation, pbf2json). In pnex-atlas, all the data that the Run reads is in the Artifact. The other files are Bucket objects in an open format (Parquet, JSON, tar) or temporary files in `work/` that the Build deletes. One exception today: the Artifact contains the names of the Coarse geocoder as a SQLite file, `placeholder/tokens.sqlite3`. The server loads it in memory (`run.md` §7).
- **D42 One link for the Run.** The Artifact contains all that the Run needs, but the libpostal model can be a separate download (D94). Build: any input format. Run: one URL.
- **D48 One repository for the two Services.** D92 replaces the rest: the Geocoder and the Router are no longer two products.
- **D90 The repository is PNeX Atlas.** The repository, the image, the chart and the env vars have the name `pnex-atlas`. The binary stays `geo`, and the Artifacts stay `geo-<week>-<region>.tar`.
- **D92 One product, several Services.** One image, one version and one chart give the Geocoder and the Router. D97 adds the Basemap. The URL of an Artifact starts its Service. A Service with no URL is off. The Artifacts stay separate, so a user downloads only the data of the Services in use. For a large load, start the image two times, with one Service in each. Each API is complete under the prefix of its product (`/pelias/`, `/nominatim/`, `/valhalla/`, `/vroom/`, `/basemap/`…), never at the root. The root has only the routes of the whole server: `/health/live`, `/health/ready` with the state of each Service, and `/metrics`.
- **D162 Atlas is the engine, not the layers.** Atlas gives the addresses, the routes, the map, and what it can calculate from this data. Examples are the isochrones, the visible area and the context of a point. The data of a subject is a layer: the population, the flood zones or the customers of a company. A layer belongs to the platform that uses Atlas, for example PNeX. Thus an operator who wants a geocoder does not download it.
- **D43 One command per group of Stages, one Taskfile.** Each command can execute alone, for a test or a repair. `task build` chains them in order. The Taskfile covers only the Build, the tests, the docs and the cleanup of `target/`. The resume rules stay in each command (`build.md` D25).

## 6. Interfaces

### 6.1 Files that `geo` writes

| File | Where | Format | Life |
|---|---|---|---|
| Artifact | Bucket `artifacts/` | tar. Geocoder: tantivy files, Rescue Index, postcard, SQLite (D41), libpostal files. Router: Tile extract (D91) | permanent, one per Service and per Week |
| Places table | Bucket `places/` | GeoParquet | permanent, one per Week |
| Stage outputs | Bucket `stages/` | Parquet, PBF, JSON | until the Stage key is not used |
| Build manifest, lock | Bucket `builds/` | JSON | permanent / one Build |
| Torrent, `latest-<region>.json` | Bucket `artifacts/`, root | torrent, JSON | permanent |
| Work files (Node cache, tantivy segments before merge) | Build machine `work/<stage>/` | raw files | deleted at the end of the Stage |
| Cache Blocks | Run machine `PNEX_ATLAS_CACHE_DIR` | sparse files, the libpostal model included | until the next Artifact. No size limit yet (`storage.md` §7) |

### 6.2 Banned crates

`deny.toml` refuses `leveldb`, `rusty-leveldb`, `rocksdb`, `redb`, `sled`, `heed` and `lmdb`. The command is `cargo deny --all-features check bans`.

## 7. Remaining work

- Phase plan: `roadmap.md`.
- The CI (`.github/workflows/ci.yml`) executes the tests and `cargo deny` for each push. Add `vale` when the documents have no error.
- Requirement 5: replace the SQLite file of the Artifact, or accept it as an exception. This is the user's choice.
- Name of the binary: `geo` is a work name.
