# Routing

| Topic | Doc |
|---|---|
| Lexicon | `overview.md` §2 |
| Artifact read and Cache | `storage.md` |
| Stages and Build machine | `build.md` |
| Images and env vars | `deployment.md` |

## 1. Summary

The Router is one of the three Services of PNeX Atlas (D92, D97). It gives the Valhalla API from one Artifact, the Routing artifact. The binary links the Valhalla library through the `valhalla` crate (D49). Thus the routes, the costs and the responses are the same as Valhalla. The Build uses the Valhalla tools as external tools, and the Run uses only the library. The target users are teams that operate Valhalla or GraphHopper today and want one process with one link.

## 2. Concepts

- **Valhalla**: the routing engine in C++ of the Valhalla project (MIT).
- **`valhalla` crate**: the official Rust link to the Valhalla library (`cxx`). It reads Tiles and calculates routes. It does not build Tiles.
- **Valhalla tools**: the Valhalla executables that build the Tiles (`valhalla_build_tiles`, `valhalla_build_extract`). They are in the Build image only.
- **Tile**: one Valhalla graph file for one area and one hierarchy level (0: motorways, 1: main roads, 2: local roads).
- **Tile extract**: one tar file that contains all the Tiles and their index. Valhalla reads it with `mmap`.
- **Routing artifact**: the Artifact of the Router. It contains the Manifest, the Tile extract and the credits (D91).
- **Zone**: one or more Tiles of the level 0 (4° by 4°), with the smaller Tiles in them. One Build makes one Zone (D96).
- **Joint**: a link from a Zone to an edge or a node of another one, with the position of its node.
- **Actor**: the `valhalla::Actor` object. It answers one request at a time (route, matrix, isochrone, map matching) in the process.
- **Routing oracle**: a Valhalla instance of reference on the same OSM data. We compare the Router with it.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    osm[OSM planet of the Week] --> tools[Valhalla tools]
    tools --> extract[Tile extract]
    extract --> artifact[Routing artifact]
    artifact --> bucket[(Bucket)]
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
| `fetch-osm`, `osm-update` | same Stages as the Geocoder (`build.md` §3.1) | — | planet of the Week |
| `valhalla-tiles` (`geo route`) | `valhalla_build_config`, `valhalla_build_timezones`, `valhalla_build_admins`, `valhalla_build_tiles` | planet of the Week | Tiles in `valhalla-tiles/` |
| `valhalla-extract` (`geo route`) | `valhalla_build_extract`, `geo` | Tiles | Routing artifact |
| `routing-gate` (not written) | `geo` | Routing artifact, test requests | comparison report with the Routing oracle |
| `publish` | `geo` | Routing artifact | S3 object, torrent |

- The Geocoder and the Router use the same planet of the Week. The Build downloads it one time.
- `osm-filter` of the Geocoder removes the turn restrictions and the barriers. Thus `geo route` reads the planet of the Week, not the filtered PBF.
- Each Valhalla step changes the Tiles of the step before. Thus `valhalla-tiles` is one Stage with no Shard. A failure starts the Stage again.
- The work folder of the Week contains `valhalla-tiles/`: the Tiles and the side files of Valhalla (`admins.sqlite`, `timezones.sqlite`). `geo route` deletes this folder after the Tile extract (`build.md` D40). The Tiles contain the admin and time zone data, so the Run does not need these files (`overview.md` D41).
- `valhalla_build_timezones` downloads the time zones from GitHub. The Build machine must have access to it.
- `geo route` finds the Valhalla tools in the `PATH`, and it refuses another version than 3.9.3.

### 3.2 Zones

One region can be too large for one machine. Several Builds then each make one Zone, and the server puts the Zones together (D96).

```mermaid
sequenceDiagram
    participant A as Build of Zone A
    participant B as Build of Zone B
    participant R as Router
    A->>A: build the Tiles of A and of its margin
    A->>A: keep the Tiles of A, write the Joints
    B->>B: the same for B
    A-->>R: Routing artifact of A
    B-->>R: Routing artifact of B
    R->>R: write one Tile extract
    R->>R: find the end node of each Joint
```

- The region of a Zone has a name that starts with `zone-`. `sources/<zone>/cells` contains the numbers of its Tiles of the level 0, with a space between them.
- `crates/geo/zones.json` lists the Zones: their Tiles, their Geofabrik files and their regions. `tools/zones.py plan` writes it from the output of the workflow `survey.yml`. The Zones in this file keep their Tiles, and `plan` adds the Zones of the other Tiles. The survey must have all the extracts of this file, or `plan` stops.
- The limit of a Zone is 60 million road nodes. One Tile of the level 0 is the smallest Zone.
- The workflow `zones.yml` builds each Zone on its own machine of GitHub. The machine takes only the Geofabrik files that touch the Zone, then cuts and merges them.
- The workflow downloads each Geofabrik file one time for all the Zones, thus the Zones have data of the same date.
- `tools/zones.py` cuts the PBF of a Zone: its Tiles, a margin of 1°, and the ports of its ferries. The roads of the margin give the edges across the line.
- The PBF of a Zone contains the full borders of its countries. Valhalla takes the usual speeds and the rules of a road from its country.
- An edge gives its end node as a number in a Tile. Another Build can give another number to the same node. Thus the server finds the end node by its position, and corrects the index of the edge that goes back.
- A Tile also has lists of edges of other Tiles: the edges that go through it, and the complex turn restrictions. The server corrects them in the same way.
- If the other Zone is not in service, the edge goes to no Tile. The server removes the access of this edge, because the matrix of Valhalla stops the process if a place is on it. A route stops there, as at the edge of the data.
- If the other Zone does not have the node, for example because its data has another date, the server removes the end of the edge.
- The name of one region (D102) gives its own Routing artifact, which is smaller than its Zones. Several names give the Zones of all these regions, because the Router can put only Zones together.
- A Zone has the number of its first Tile in its name, for example `zone-3106`. A Tile is in one Zone only.
- `tools/zones.py` does not make a Zone for a Tile with no road.
- The server copies each Zone directly to its place in one file, after a space for the index. Thus the Cache holds the Tiles one time. After a stop, the copy of a Zone continues.

### 3.3 Run

```mermaid
sequenceDiagram
    participant R as Run
    participant B as Bucket
    participant D as PNEX_ATLAS_CACHE_DIR
    R->>B: read Routing artifact
    B-->>D: full download of the Tile extract
    R->>D: check sha256
    R->>R: open Actor on the Tile extract (mmap)
    R->>R: /health/ready gives 200
```

- The diagram is for a server with no `PNEX_ATLAS_CACHE_SIZE`: the Cache folder has all the Tiles (D50). With this limit, §3.4 applies.
- `PNEX_ATLAS_CACHE_DIR` can be a Kubernetes `emptyDir` or a temporary volume. With no limit, its size must be at least the Routing artifact size.
- A restart with the same sha256 does not download again (`storage.md` §3.1).
- The OS page cache keeps the hot Tiles in memory. The Run does not need RAM for the full Routing artifact.
- `PNEX_ATLAS_ROUTING_ARTIFACT` starts the Router. The Geocoder can be in the same process (D92). Its Artifact has another folder in the Cache.
- The Actor executes in `spawn_blocking`, because Valhalla is synchronous. The slots of D82 and D85 limit the requests at the same time.
- There is one Actor per core at most, because a route uses one full core. A request takes a free Actor, or waits for it. The Actors read the same file with `mmap`.
- The config of Valhalla has its default values, except for the matrix. A search of the matrix starts from the two ends, and each side stops at half of the distance limit. If one side stops, Valhalla stops the other side too. Thus the default values give no answer for some routes that `/route` finds. The server doubles this limit: 800 km for a car, a taxi, a bus or a truck, and 400 km for the other modes. It also does a second search for the empty cells, and then the response has the warning `400`.
- The server has no distance limit for the routes of a car, a taxi, a bus or a truck. The default of 5,000 km refuses Beijing to Paris.
- The server reads the full body before the request takes a slot, so a slow client does not stop the others.
- A Swap downloads the new Routing artifact, opens a new Actor, then deletes the old file. During a Swap, `PNEX_ATLAS_CACHE_DIR` holds two Routing artifacts.

### 3.4 Tiles on demand

With `PNEX_ATLAS_CACHE_SIZE`, the server copies a Tile only when a route needs it (D109).

```mermaid
---
config:
  layout: elk
---
flowchart TD
    q[Request] --> ahead[Copy the Tiles near the places, in parallel]
    ahead --> v[Valhalla asks for a Tile]
    v --> here{In the Cache?}
    here -- yes --> pin[Pin the Tile until Valhalla releases it]
    here -- no --> s3[Read its Block from S3]
    s3 --> link[Correct its edges to the other Zones]
    link --> pin
    pin --> v
```

- One Block has full Tiles only. The limit and the pins are those of the Index (`storage.md` §3.1).
- At the start, the server reads only the index and the Joints of each Zone.
- The correction of a Tile can read parts of the Tiles of other Zones from S3. The server does not keep these parts.
- The Tiles near a place are those at less than about 9 km. Valhalla asks for the others.
- For a long route, Valhalla uses the Tiles of the local roads near the places only. Thus the server also copies the Tiles of the main roads on the line between the places.
- If a Tile is not available, the request gives `503`. The server never calculates a route with a missing Tile.
- The queries in progress must have space for all their Tiles. Set 4 GiB or more for a continent, and 15 GiB or more for the world.
- The first route in a new area is slow: some seconds, or more than one minute on a slow network. The next ones have the usual speed.

## 4. Requirements

1. The Run must read only the Routing artifact. It must not read a Valhalla config file, `admins.sqlite`, `timezones.sqlite` or a Tile folder.
2. The routes of §6.1 must give the same JSON form as the Routing oracle for the same request.
3. The binary must compile without Valhalla when the `routing` feature is off.
4. With no `PNEX_ATLAS_CACHE_SIZE`, the Run must stop at start with an error if `PNEX_ATLAS_CACHE_DIR` is smaller than the Routing artifact.
5. `geo route` must write its files only in the work folder of the Week.
6. The Valhalla version of the Build image must be the same as the Valhalla version of the `valhalla` crate. The version is part of the Stage key.
7. An error must have the same HTTP status, `error_code` and OSRM body as the Routing oracle.
8. With `PNEX_ATLAS_CACHE_SIZE`, an answer must be the same as with all the Tiles, or it must be `503`.

## 5. Decisions

- **D49 Valhalla through the `valhalla` crate.** The Run links the Valhalla library, as the geocoder links libpostal (D9). The Build uses the Valhalla tools in the Build image (`build.md` D26). A port of Valhalla to Rust is not necessary. `geolith-routing` is refused because its license (FSL-1.1) forbids a competing service.
- **D50 With no limit, the Router has all its Tiles in the Cache folder.** No request then waits for S3.
- **D109 With a limit, the Router copies its Tiles on demand.** The `valhalla` crate is in `vendor/`, with a change of some lines: it asks the server for a Tile before it reads it. The server corrects the edges between the Zones at this time, not at the start.
- **D120 Small memory of the Router.** The link of a Tile to the other zones reads only their nodes and the edges at the border, one time for each Block. The memory limit gives the number of links at the same time. After each route, the process gives its free memory back to the system. The Router of the world must have 1 GB for a service. With 300 MB it does not stop, but it refuses many routes.
- **D189 Small memory of a matrix.** Valhalla keeps one array for each place and each Tile of a search. `vendor/valhalla` now takes the memory of these arrays at their first use. A matrix with 40 places near Paris uses 150 MB, not 490 MB, and it takes half of the time. The places along a route and the optimization calculate fewer matrices at the same time when the memory is small.
- **D121 Reads of the disk for a route.** Valhalla maps the Tiles with no read-ahead, because the read-ahead of a disk can be 8 MB. For a route of more than 2°, the server asks the disk for the nodes and the edges. It does this for the main roads and for the small Tiles. Linux reads only the start of a large range, so the server asks for 128 KB at a time. For a short route, these larger reads remove the useful pages from a small memory.
- **D128 The Tiles of a path in parallel.** When Valhalla knows the path, it reads the local Tiles at each intersection. The patch gives their list to the server first, and the server copies them in parallel. It reads a large Tile with 4 connections..
- **D134 The streets before their use.** A route by bicycle or on foot between two cities reads most of the streets between them. For these modes, the server reads the nodes and the edges of a Tile in one time. It also copies the Tiles around it in parallel. With 2 GB, New York to Philadelphia by bicycle takes 11 s the first time, then 2 s. With 1 GB, these streets do not fit in the memory, and the answer can be `503` from about 150 km.
- **D138 A long bicycle route goes to its end.** Valhalla estimates the rest of a bicycle route at 2 times the average speed. Thus the search went in all directions. For more than 100 km, the estimate now uses the average speed. The answer comes 11 % to 42 % faster when the streets are on the disk: Cologne to Stuttgart takes 11 s, not 19 s. The route stayed the same in 11 tests of 11. It is not proved for all the routes.
- **D144 VROOM for the route optimization.** The Run links `libvroom` (C++, BSD-2) from our fork `Pnex/vroom`, copied in `vendor/vroom`, as Valhalla (D49). The Router gives the API of `vroom-express` under `/vroom` (§6.2), and Valhalla gives the matrix. On the 56 Solomon problems, VROOM gives 2.9 % less distance than `vrp-pragmatic` in 0.5 s, not 10 s (journal `2026-12-29-vroom-vs-vrp.md`).
- **D148 The openrouteservice API in the Router.** The Router gives the ORS routes under `/ors` (§6.3). It translates them to Valhalla and VROOM, and it writes the texts of the steps.
- **D158 Addresses in the route optimization.** An `address` can replace a `location`. If one address has no place, a `confidence` below 0.8, or another house number, the answer is `400` with the list of these addresses. Thus a vehicle never goes to a place that is not certain.
- **D156 The heights come from the Relief of the Basemap.** The server reads one file for the map in 3D and for the heights, and no Build makes a second one. Thus `/valhalla/height` needs the Basemap with a Relief (`basemap.md` D105), and it works with the Router off.
- **D153 The GraphHopper API in the Router.** The Router gives the GraphHopper routes under `/graphhopper` (§6.4). It translates them to the ORS routes of D148.
- **D191 A small limit for `/expansion`.** The answer has each road that a search reads. In Paris, a contour of 10 minutes gives 3 MB, and one of 30 minutes gives 100 MB. A route of 100 km gives 85 MB. Thus a contour has 10 minutes or 10 km at most. A request has 10 places at most, and 20 km of straight lines between them.
- **D96 Several Zones in one Router.** Each Build makes one Zone with its Joints (`joints.bin`). The server puts the Zones together at the load, so a planet does not need one large machine. All the Artifacts of a Router must be Zones, or there is only one Artifact.
- **D91 The Tile extract is one entry of a standard Artifact.** The entry is `tiles/tiles.tar`. The Manifest, the sha256 check, the Channel, the Swap and the torrent of the Geocoder work with no change. A Manifest directly in the Tile extract is not possible: it makes the offsets of `index.bin` incorrect.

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
| `/locate` | `locate`, 1000 places at most |
| `/expansion` | `expansion`, with the limits of D191 |
| `/centroid` | `centroid` |
| `/transit_available` | `transit_available` |
| `/status` | `status` |

- The parameters come from the parameter `json`, else from the body, then from the other parameters of the URL, as in Valhalla.
- Each route is under `/valhalla/`, for example `/valhalla/route`. This prefix gives the full API: a client of Valhalla changes only its base URL.
- `/vroom`, `/ors` and `/graphhopper` are the prefixes of their products (§6.2 to §6.4). No route of the Router is at the root (D92).
- `/valhalla/health/live`, `/valhalla/health/ready`, `/valhalla/metrics` and `/valhalla/attribution` are the same as in the Geocoder.
- `/height` is in §6.5. `/tile` and the format `pbf` do not exist (§7).
- A page of another site can call all the routes, also with a JSON body (CORS).
- The crate gives only the message of an error. `crates/server/src/routing_errors.tsv` is the table of `src/exceptions.cc` that gives the code. Make it again for each new version of Valhalla.

### 6.2 Route optimization (D144)

Same request and response JSON as `vroom-express` (BSD-2), the HTTP server of VROOM. The prefix `/vroom` takes the place of its root: a client of `vroom-express` changes only its base URL.

| Route | `vroom-express` | Content |
|---|---|---|
| `POST /vroom` | `POST /` | problem in the VROOM API (`docs/API.md` of VROOM), answer of `vroom` |
| `GET /vroom/health` | `GET /health` | `200` when the Router is ready |

- The keys `t`, `x` and `l` of `options` are the same as in `vroom-express` with `override: true`. The limits are 4 threads, `x` 5 and 30 s. The matrices are in these 30 s (`storage.md` D117). `x` 5 needs up to 113 s for 1000 stops. Thus the limit of time stops the search.
- `g` adds `geometry` to each route: a polyline with 5 digits, as VROOM. Valhalla gives the line of each leg, on half of the cores. The search then has 3/4 of the time that stays after the matrices. A stop with no `location` gives `400`. By car, the matrix of Valhalla can use a track that its route does not use. The line of this leg is then longer than its `distance` (2 legs of 64 in one test on Luxembourg).
- `c` (plan mode) gives `400`. The plan mode needs GLPK, which is GPL-3, thus the build does not compile it.
- A job, a shipment or a vehicle gives a `location` (`[lon, lat]`). Valhalla gives the matrices of each `profile`, as the router `valhalla` of `vroom-express`. A request with `matrices` uses its own matrices.
- A job or a step of a shipment can give an `address` in place of `location`. A vehicle can give `start_address` and `end_address` (D158). The Geocoder must be in the same process. The answer gives the `location` of each stop.
- `car` is `auto`, `hgv` is `truck`, `bike` is `bicycle` and `foot` is `pedestrian`. The other profiles are names of Valhalla costings.
- Valhalla calculates a matrix of 50 × 50 places at most (`max_matrix_location_pairs`). For a car or a truck, the server thus asks for blocks of 50 × 50. On a bicycle and on foot, it asks for one source and all the targets: Valhalla then does one search for each source. The blocks use half of the cores. The other requests use the other cores. If the matrix is not complete after 30 s, the answer is `503`.
- A problem has 500 places, 200 vehicles and 1000 stops at most. A shipment has two stops. Above these limits, the answer is `413`.
- `crates/vroom` compiles `vendor/vroom` with `cc` and gives `vroom::solve`: one JSON problem in, the JSON answer of `vroom` out.

### 6.3 openrouteservice API (D148)

Same request and response JSON as openrouteservice (ORS) 9, under the prefix `/ors`, as the context path of an ORS server. `crates/server/src/routing/ors.rs` translates each request to calls of Valhalla or VROOM. Atlas copies no ORS code: only its API is the model.

| Route | Valhalla call | Limits |
|---|---|---|
| `/ors/v2/directions/{profile}`, `/json`, `/geojson`, `GET ?start=&end=` | `route` | 50 points |
| `/ors/v2/matrix/{profile}`, `/json` | `locate`, then `sources_to_targets` | 2500 pairs, snap radius 2000 m |
| `/ors/v2/isochrones/{profile}`, `/geojson` | `isochrone`, 4 contours per call | 5 places, 10 values, 3600 s or 100 km by car, 7200 s or 50 km for the others |
| `/ors/v2/snap/{profile}`, `/json`, `/geojson` | `locate` | 5000 places |
| `/ors/optimization` | VROOM (§6.2), as `api.openrouteservice.org` | as §6.2 |
| `/ors/v2/health`, `/ors/v2/status` | none | |

| ORS `profile` | Valhalla `costing` and options |
|---|---|
| `driving-car` | `auto` |
| `driving-hgv` | `truck` |
| `cycling-regular`, `cycling-road`, `cycling-mountain` | `bicycle` with `bicycle_type` `Hybrid`, `Road`, `Mountain` |
| `cycling-electric` | `bicycle`, `Hybrid`, `cycling_speed` 25 |
| `foot-walking`, `foot-hiking` | `pedestrian`, `max_hiking_difficulty` 6 for `foot-hiking` |
| `wheelchair` | `pedestrian` with `type` `wheelchair` |

- The errors have the shape and the codes of ORS: the service base (2000, 3000, 6000, 8000) plus the generic code. A point with no road gives `x010` and the index of the point. A pair with no route gives `2009`.
- If Valhalla has no polygon for a value of an isochrone, the answer omits this value.
- An unknown parameter gives `2012` (directions) or `x011`. An ORS parameter that Atlas does not have gives `x003` with "is not available in PNeX Atlas".
- The texts of the steps are the English texts of ORS. Valhalla gives the maneuvers, and the server writes the texts. Another `language` gives `2003`.
- `options` has `avoid_features` (`highways`, `tollways`, `ferries`, `steps`) and `avoid_polygons`. `steps` is a penalty of 1 h, not an exclusion.
- `elevation` adds the height of the Relief to each point, to the `bbox` and to the polyline (in cm). It also adds `ascent` and `descent`. A change below 5 m does not count, because it is the noise of the Relief. If the server has no Relief, the answer is `2003`.
- `/gpx`, `extra_info`, `attributes`, `alternative_routes`, `skip_segments`, `round_trip`, `reachfactor` and `intersections` are not available.
- The polyline has the precision 5 and the rounding of Java (`Math.round`).

### 6.4 GraphHopper API (D153)

Same request and response JSON as the GraphHopper routing API, under the prefix `/graphhopper`. `crates/server/src/routing/graphhopper.rs` translates each request to a request of the ORS API (§6.3). Thus the limits and the texts of the steps are the same as in §6.3. Atlas copies no GraphHopper code.

| Route | ORS call |
|---|---|
| `GET /graphhopper/route?point=lat,lon&point=…`, `POST /graphhopper/route` | `directions` |
| `GET /graphhopper/isochrone?point=lat,lon` | `isochrones`, with `time_limit` or `distance_limit` and `buckets` (10 at most) |
| `GET /graphhopper/matrix?point=…`, `POST /graphhopper/matrix` | `matrix`, with `points` or `from_points` and `to_points` |
| `/graphhopper/info`, `/graphhopper/health` | none |

| GraphHopper `profile` | ORS `profile` |
|---|---|
| `car` | `driving-car` |
| `truck`, `small_truck` | `driving-hgv` |
| `bike`, `racingbike`, `mtb` | `cycling-regular`, `cycling-road`, `cycling-mountain` |
| `foot`, `hike`, `wheelchair` | `foot-walking`, `foot-hiking`, `wheelchair` |

- A query gives the points as `lat,lon`. A body gives them as `[lon, lat]`, as in GraphHopper.
- `points_encoded`, `instructions`, `calc_points` and `elevation` have the meaning of GraphHopper. `locale` has no effect, because the texts are in English only. `elevation` needs the Relief, as in §6.3. The key `key` is ignored.
- An error gives `400` with `message` and `hints`, as in GraphHopper.
- In a matrix, a pair with no route is `null`, as with `fail_fast=false`. `weights` gives the times.
- `/vrp` (route optimization), `/geocode`, `details` and custom models are not available. For the route optimization, use VROOM (§6.2).

### 6.5 Env vars

Same vars as `storage.md` §6.1. `PNEX_ATLAS_ROUTING_ARTIFACT` gives the Routing artifact (`s3://bucket/artifacts/valhalla-2026-W53-be.tar`), or several Zones with a space between them (§3.2).

### 6.6 Bucket keys

| Key | Content | Written by |
|---|---|---|
| `artifacts/valhalla-<week>-<region>.tar` | Routing artifact | `valhalla-extract` Stage |
| `artifacts/valhalla-<week>-<region>.torrent` | torrent file | `publish` Stage |
| `channels/valhalla-<name>.json` | Channel of the Router | operator or GitOps tool |

### 6.5 Height (D156)

`/valhalla/height` has the request and the response of Valhalla. The code is in `crates/server/src/height.rs`.

| Parameter | Content |
|---|---|
| `shape`, or `encoded_polyline` with `shape_format` | the positions. `/valhalla/route` gives an `encoded_polyline` for the profile of a route |
| `range` | `true` adds the distance from the start to each height |
| `resample_distance` | one position at each distance, 10 m or more |
| `height_precision` | 0, 1 or 2 digits |

- The Relief has WebP images, with the encoding `terrarium` or `mapbox`. The server reads the largest zoom. At the zoom 12, one pixel is 19 m at the equator.
- A position with no image gives `null`, for example on the ocean.
- One request has 100,000 positions and 1,000 images of the Relief at most. Above these limits, the error is `314`.
- With no Relief, the error is `107`. With no Basemap, the route does not exist.

## 7. Remaining work

The measures of Belgium are in the journal `2026-12-21-valhalla-prototype-belgium.md`. `tools/routing_compare.py` compares the server with the Routing oracle. `tools/routing_campaign.py` does difficult routes on the world, and compares a server with a limit and a server with all the Tiles (journal `2026-12-24-router-on-demand.md`).

- Planet: the estimate from France is 2.5 hours on 8 threads, 310 GB of disk and an Artifact of 77 GB (journal `2026-12-21-valhalla-france.md`). Measure the memory of `valhalla_build_tiles`.
- Zones of the world: `zones.json` has the 61 Zones of the world (journal `2026-12-23-zones-of-the-world.md`). All of them are public (Week 2027-W05), and a server gets them with names, for example `lu be` (journal `2026-12-22-zones-online.md`). The workflow `zones.yml` with `world` builds all of them. A server has no route in a Zone that has no file (`storage.md` D140).
- Test Zones of different dates, a border between Europe and Asia, and the line of 180°.
- **First long bicycle route.** With an empty Cache, the server reads 1.4 GB of streets for 210 km, and 3.1 GB for 370 km. The route uses 2/3 of these bytes. On a connection of 100 MB/s, 370 km needs two or three requests, and the others get `503` after 30 s. The streets stay in the Cache, and the next request then takes 12 s. The Directions page tries again without the user. Tiles in zstd frames (`distribution.md` D142) need 1.0 GB, not 2.4 GB, for Cologne to Stuttgart. Then the disk is the limit: the route writes 2.5 GB. On a slow disk (45 MB/s to 70 MB/s), the first request passes in 20 s with 8 GB of memory. With 2 GB, only the second request passes, in 14 s. **Next step:** keep the frames on the disk, and only the Tiles in use in the memory.
- **Route optimization (D144).** The matrix is the slow step. On Luxembourg, 500 places take 14 s on a bicycle and 15 s on foot, with 8 cores. By car, 150 places take 13 s with 4 cores. With 499 places by car, the answer is `503` after 32 s, also with 16 cores (journal `2026-12-29-ponytail-audit.md`). By car, the search from one source is 2 times faster. But it gives half of the correct time for some places on a track. Blocks of 100 places are 1.5 times faster, but use 2 times the memory. The limit stays at 500 places. Correct this search in Valhalla.
- **openrouteservice API (D148).** Compare the answers with an ORS server on the same region. Add the parameters of §6.3 that are not available when a client needs them. Decide `/ors/v2/match` and `/ors/v2/export`: Valhalla has no call that gives the same answer.
- Decide the largest matrix. With 50 by 50 places on 660 km, one request uses a core for 37 seconds.
- `routing-gate`, and `geo publish` for the Routing artifact: it reads only `geo-<week>-<region>.tar` today.
- `/tile` and the format `pbf`: add them if a client needs them.
- Live traffic: Valhalla writes `traffic.tar` in place. This breaks the immutable keys (`distribution.md` D16). Decide if the Router gives live traffic.
