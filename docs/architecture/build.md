# Build pipeline

| Topic | Doc |
|---|---|
| Lexicon | `overview.md` §2 |
| Source parsing | `ingestion.md` |
| Artifact publication | `distribution.md` |
| Figures | `docs/journal/2026-12-03-sources-and-licenses.md` |

## 1. Summary

The weekly Build reads about 170 GB of compressed Sources and takes some hours. Some steps use external tools, for example `osmium` for the OSM planet. This doc gives the Stages of the Build, how a Build continues after a failure and where it executes. Each Stage writes its output to the Bucket with a key from the hash of its inputs. Thus a new Build skips each Stage that has already done the same work.

## 2. Concepts

- **Stage**: one step of the Build with known inputs and one output. A Stage is Rust code in `geo` or one external command.
- **Stage key**: sha256 of the Stage name, the Stage version, the parameters and the input keys. The output goes to `stages/<stage>/<stage key>/`.
- **Shard**: one part of a Stage that can execute alone (one country, one OA source, one OSM block range).
- **Build manifest**: the JSON file of a Build, with the Stage keys and their status.
- **Build machine**: the machine that executes the Build.
- **Group**: some regions with one Index for each Partition. The world has 7 Groups.
- **Toolbox image**: the container image with `geo` and the pinned versions of the external tools.

```mermaid
classDiagram
    class Build
    class Stage
    class Shard
    class StageOutput["Stage output (Bucket)"]
    Build --> Stage : executes in order
    Stage --> Shard : splits into
    Stage --> StageOutput : writes, key = Stage key
    StageOutput --> Stage : input of the next
```

## 3. Operation

### 3.1 Stages

This section is the target. §6 gives the commands that have code today.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    f1[fetch-osm] --> o1[osm-update]
    o1 --> o2[osm-filter]
    f2[fetch-oa] --> oa[oa-parse]
    f3[fetch-wof] --> w[wof-parse]
    f4[fetch-geonames] --> g[gn-parse]
    w --> adm[admin-polygons]
    o2 --> osm[osm-parse]
    adm --> pip[admin-lookup]
    osm --> pip
    oa --> pip
    g --> pip
    pip --> places[places]
    places --> idx[index-build]
    idx --> gate[gate]
    gate --> pub[publish]
```

| Stage | Tool | Input | Output | Shard |
|---|---|---|---|---|
| `fetch-*` | `geo` (HTTP, checksum) | Source URL | copy in `sources/` | file |
| `osm-update` | `osmium apply-changes` | last planet + daily diffs | planet of the Week | — |
| `osm-filter` | `osmium tags-filter` | planet | PBF with only the geocoder tags | — |
| `oa-parse` | `geo` | OA collection | Places of OA | OA source |
| `wof-parse` | `geo` (`rusqlite`) | WOF SQLite | Admin areas + polygons | country |
| `osm-parse` | `geo` (`osmpbf`) | filtered PBF | Places of OSM | PBF blocks |
| `admin-lookup` | `geo` (`admin`) | Places + polygons | Places with Hierarchy | country |
| `places` | `geo` | all Places | Places table, per Partition | Partition |
| `coarse-build` | `geo` | WOF Admin areas | names → ids, lineage (`run.md` D32) | — |
| `parser-dicts` | `geo` | WOF Admin areas | WOF name lists of the Parser | — |
| `interpolation-build` | `geo` (libpostal `expand_address`) | streets + addresses | projected addresses and vertices | country |
| `roads-build` | `geo` | Road segments, junctions, milestones | Road index (`run.md` D36) | Cell range |
| `index-build` | `geo` (tantivy) | Places table | Index per Partition | Partition |
| `gate` | `acceptance-tests` (Node.js) | Index | test report | — |
| `publish` | `geo` | Artifact | S3 objects, torrent | — |
| `valhalla-tiles`, `valhalla-extract`, `routing-gate` | Valhalla tools, `geo` | planet of the Week | Artifact of the Router (`routing.md` §3.1) | — |

- `osm-update` applies the daily diffs to the last planet in the Bucket. It is faster than an 89 GB download each Week. Each 4 weeks, `fetch-osm` gets a full planet again.
- `osm-filter` keeps only the objects with a name, an address, or a highway tag. The Rust parse then reads a much smaller file.
- The gate needs Node.js only for `acceptance-tests`. It executes in the Toolbox image, not in `geo`.

### 3.2 Resume after a failure

```mermaid
stateDiagram-v2
    [*] --> Check: start Stage
    Check --> Done: output exists for Stage key
    Check --> Executing: no output
    Executing --> Write: all Shards OK
    Executing --> Failed: one Shard fails
    Failed --> Check: execute again
    Write --> Done: rename tmp to final key
    Done --> [*]
```

- A Stage writes its output to `tmp/` first. It moves the output to the final key only after all its Shards are OK. Thus a final key always holds a complete output.
- A Shard output also has a key. When a failed Stage executes again, only its failed Shards execute.
- `task build WEEK=2026-W49` starts or continues the Build. Each command skips the Stages that are already done.
- `geo <command> --from <stage>` executes a Stage again with the next Stages of the same command.

### 3.3 Build machine

| Resource | Planet | France | Reason |
|---|---|---|---|
| CPU | 32 cores | 8 cores | parse, Admin lookup and indexing use all the cores |
| RAM | 64 GiB | 16 GiB | Admin polygons, tantivy writer buffer |
| Local NVMe | 1 TB | 100 GB | Node cache, planet, tantivy segments before the merge |
| Build time | to measure (estimate: 8 to 16 h) | to measure | — |

- The Build needs a local disk: tantivy and the Node cache cannot write to S3 directly. The Bucket keeps only the Stage outputs.
- The Build machine is temporary. A weekly timer starts it, `task build` executes, then the machine stops.
- Some machines of GitHub have no route to Geofabrik. The first step of the workflow finds this, then the workflow `retry.yml` starts it again on another machine.
- A hosted CI machine is too small for the planet, but not for one country. The workflow `region.yml` builds each region on its own machine of GitHub. Its input is a list of regions, a folder of Geofabrik (`europe`) or `world`. With `publish`, it does not build a region whose version is already public. If one region fails, the others continue. France takes 3 h 08 min (journal `2026-12-21-zones.md`). The workflow gives the time, the memory and the disk of each step. With `publish`, it publishes the two Artifacts.

**Caution:** Do not start two Builds of the same Week at the same time. The second Build can move a `tmp/` output of the first Build. Each `geo` build command must take a lock object in the Bucket (`builds/<week>/lock`) while it executes.

### 3.4 Groups

A search on the world reads each Index. With one Index for each region and Partition, it reads 492 of them, and this is too slow (journal `2026-12-25-world-on-a-small-disk.md`). With the Groups, it reads 14 (D110).

```mermaid
---
config:
  layout: elk
---
flowchart LR
    r[Artifacts of the regions] --> g[geo group: one machine for each Group]
    g --> a1[Artifacts of the 7 Groups]
    a1 --> w[geo group areas-world]
    w --> a2[Areas of the world in one file]
    a1 --> run[geo run]
    a2 --> run
```

- `crates/geo/groups.json` gives the regions of each Group. A Group has 18 GB to 29 GB of Artifacts, because a machine of GitHub has about 106 GB of free disk.
- `geo group` puts the documents of a region after those of the region before it. Thus the Rescue Index of each region stays correct, with only the number of its first document.
- The Artifact of a Group also has the files of the areas of each region. A server with some Groups makes its own file of the areas from them.
- The Artifact `areas-world` has the areas of the 7 Groups in one SQLite file. The server uses it only if its regions are exactly those in service. Else, the server makes the file.
- If a region changes, build its Group again, then `areas-world`.
- The workflow `groups.yml` does the two steps. Start it after `region.yml`. With only some Groups, it does not publish `areas-world`. Start it with `world` at the end.

## 4. Requirements

1. Each Stage must have a Stage key, and the same inputs must give the same key.
2. A Stage must not write to its final key before all its Shards are OK.
3. A Build must continue from the last complete Stage after a failure.
4. Each external tool must have a pinned version in the Toolbox image. The version is part of the Stage key.
5. The Build manifest must give, for each Stage: key, duration, input size, output size and status.
6. A Build must take the lock of its Week, and it must stop if another Build holds the lock.
7. The Build report must give the Places count per source, per Partition and per `excluded` reason.
8. Each Stage must declare its local disk need. Before a Stage starts, the command must check the free disk and stop if the free disk is smaller than the need.
9. Each Stage must write its local files only in `work/<stage>/` and delete this folder after the upload of its output. At start, a Build must delete the `work/` folders of the old Builds.
10. The Build manifest must give the peak local disk use of each Stage.

## 5. Decisions

- **D25 Stages keyed by input hash.** Output in the Bucket under the Stage key. Resume and cache come from the key, with no workflow engine (no Airflow, no Argo).
- **D26 External tools in the Toolbox image.** `osmium` for planet update and filter, Node.js for the gate. `geo` calls them as processes.
- **D27 Planet update with diffs.** `osm-update` applies the daily diffs to the last planet. A full download occurs every 4 weeks.
- **D28 Temporary Build machine.** A large VM that a timer starts, not a CI machine. The local NVMe is a work area, the Bucket keeps the results. The Build never executes on a Run machine.
- **D40 Disk budget.** Each Stage declares its disk need, writes only in its work folder and deletes it at the end. `geo run` writes only in two bounded folders (`storage.md` §4). This corrects the Pelias temporary files that stay on the disk (analysis journal §3.8).
- **D84 No large loss.** `geo ingest` compares its Places with the last Week of the region in `PNEX_ATLAS_WORK`. If a Source loses more than 10 % of a layer that had 1,000 Places or more, the command stops. The cause is usually an incomplete download. A machine of GitHub has no last Week. There, `tools/release.py` stops if the Artifact is more than 10 % smaller than the last public version. `PNEX_ATLAS_ACCEPT_LOSS=1` accepts the loss.
- **D101 One list of the regions.** `crates/geo/regions.json` has the 246 regions of the world. `tools/fetch.py` and `geo` read it. A region is a country, a state of the USA, or the countries of one Geofabrik file (`gcc`, `my-sg-bn`). Each region gives its Geofabrik files, its WOF files, its OA sources and its WOF ids. Without ids, the region has all the countries of its WOF files.

- **D110 Groups for the world.** The Build puts the regions into 7 Groups, and the areas of the world into one file. One Index for all the world is not possible: a machine of GitHub does not have the disk for it.

## 6. Interfaces

```sh
task build WEEK=2026-W49 REGION=planet        # all the commands, start or continue
geo ingest --week 2026-W49 --region FR         # one command
geo index --week 2026-W49 --from roads-build   # execute again from one Stage
geo fetch --week 2026-W49 --dry-run            # show the Stage keys and what to execute
```

This is the target. The code has a first form, without the Bucket:

| Command | Reads | Writes |
|---|---|---|
| `tools/fetch.py <region>` | Geofabrik, the WOF files of `data.geocode.earth`, the global collection of OA, the libpostal release (optional) | `<PNEX_ATLAS_WORK>/sources/` |
| `geo csv --from <folder> --to <file>` | `<folder>/**/*.csv`, and the Admin areas of `PNEX_ATLAS_ARTIFACT` | `<file>`, a small Artifact (`ingestion.md` §3.3) |
| `geo ingest --week <week> --region <region>` | `<PNEX_ATLAS_WORK>/sources/<region>/osm/*.osm.pbf`, `oa/**/*.geojson`, `wof/*.db`, `csv/*.csv`, `postal-cities/*.tsv`, and `<PNEX_ATLAS_WORK>/sources/openaddresses/` (`licensing.md` §6.1) | `<PNEX_ATLAS_WORK>/<week>-<region>/places/` |
| `geo index --week <week> --region <region>` | `places/`, the WOF files, the OSM files, `<PNEX_ATLAS_WORK>/sources/libpostal/` | `osm-names.bin` and `geo-<week>-<region>.tar` in the same folder. The Stage makes `index/`, then deletes each of its files after the copy into the tar. Thus the disk never has the Index two times |

- `PNEX_ATLAS_WORK` is `work` by default. The regions are in `crates/geo/regions.json` (D101), for example `fr`, `us-tx` (Texas) or `caribbean`. For Cyprus, `oa` is empty, because the OA file has no house number. A region with no `oa/` folder has no OA source, for example India. An empty `oa/` folder is an error. `task build` uses `be` and the Week of today by default.
- The folder `sources/libpostal/` is optional. If it is there, the Artifact contains the model. `tools/fetch.py <region> osm wof oa libpostal` gets it.
- `tools/fetch.py` reads only the parts of the region in the OA collection (79 GB). It checks the hash of each file. It does not get the OA sources with no license text, because `geo ingest` refuses them.
- The addresses of most states of the USA come from the National Address Database (99 million). The OA collection does not have it, thus `tools/fetch.py` downloads it from its owner (8.5 GB) and keeps one state. This needs `7z`. The key `nad` of the region gives the state. Virginia, Texas, Connecticut, Massachusetts, Kentucky and Washington DC keep their OA source. Michigan, Mississippi, Nevada, New Hampshire and Hawaii are not in this database. Eight states are not complete in it, for example California and Florida. They keep the OA sources of their cities too.
- The region `caribbean` needs `osmium`: Geofabrik has no file for these islands, thus the script cuts a larger one.
- A command skips an output that exists. It writes to a `.tmp` name first, so the final name always holds a complete output.
- To make an output again, delete it and the outputs after it. The code does not compare the dates of the files.
- A lock file stops a second Build of the same Week and region.
- `PNEX_ATLAS_PACKED_TILES=1` writes the Tiles of the Router in zstd frames (`distribution.md` D142).
- `PNEX_ATLAS_ACCEPT_LOSS=1` accepts a Places table with a large loss (D84).
- `PNEX_ATLAS_SMALLEST` is the smallest size of a public Artifact, as a part of its last version (default `0.9`). The input `smallest` of `region.yml` gives it. Change it only if a new format makes the files smaller.

The Build manifest is at `builds/<week>/manifest.json` in the Bucket.

```json
{
  "week": "2026-W49",
  "stages": {
    "osm-filter": { "key": "9f2c…", "status": "done", "seconds": 2710, "in_bytes": 95563022336, "out_bytes": 0 }
  }
}
```

Toolbox image: `geo` (with libpostal linked), the libpostal model, `osmium-tool`, Node.js + `pelias/acceptance-tests`. Tag = version of `geo` + date of the tool pins.

## 7. Remaining work

- The regions do not have the territories with almost no inhabitants, for example the French Southern Lands. The journal `2026-12-21-world-preparation.md` lists the regions with a test Build.
- The British territories have no postcodes from WOF. They are in the British file, which has 24 GB.
- `geo fetch` and `geo gate` have no code. `tools/fetch.py` gets the Sources now, without the Stage keys and without the postal cities. The Stage keys, the Build manifest, the disk check and `--from` come with the Bucket (D25).
- `geo index` and `geo publish` keep the folder `places/` (requirement 9). `geo ingest` compares the next Week with `places/` (D84).
- Planet: the OSM steps need about 25 GiB of memory, from the measure on France (journal `2026-12-21-memory-of-osm.md`).
- WOF: the SQLite files of `data.geocode.earth` date from 2025-10-14. Choose between these files and a Stage that reads the `whosonfirst-data` git repositories.
- OA: the global collection (76.8 GB) has all the sources. Compare with the Overture addresses theme, which contains only permissive sources.
- Cloud provider and machine type of the Build machine. This is the user's choice.
- Places table in Parquet partitioned per country (DataFusion), so the weekly Build makes again only the countries that changed.
- The OSM daily diffs: confirm the replication URL and the time to apply 7 days of diffs.
