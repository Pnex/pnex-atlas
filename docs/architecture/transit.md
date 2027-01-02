# Transit

## 1. Summary

The Transit Service finds journeys with the public transport: train, tram, metro, bus and boat. It reads the planned timetables from its own Artifact, and gives the API of MOTIS under `/motis`. The Router gives the walks to the stops, if it is in the same process. The operator adds this Service only if it is necessary.

## 2. Concepts

- **GTFS file**: a ZIP file with the stops, the lines and the times of one transport operator or more.
- **Tag**: the short name of a GTFS file, for example `lu`. The id of a stop in the API is `<tag>_<id>`.
- **Timetable**: the file `timetable.bin`. The library nigiri writes it from the GTFS files of one region, and finds journeys in it.
- **Real line**: the points of the street or of the rails that a vehicle follows, from the file `shapes.txt` of a GTFS file.
- **Transit artifact**: the Artifact of this Service, for one region. It contains the Timetable, the Real lines, the list of the Tags and the credits.
- **Leg**: one part of a journey: a walk, or one vehicle.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    gtfs[GTFS files] --> build[geo transit]
    build --> artifact[Transit artifact]
    artifact --> transit[Transit Service]
    router[Router] -- walks --> transit
    transit --> api["/motis API"]
```

## 3. Operation

### 3.1 Build

`crates/geo/gtfs.json` lists the GTFS files with an open license, for each region. `tools/fetch.py <region> gtfs` downloads them to `sources/<region>/gtfs/<tag>.zip`. An operator can put other GTFS files in this folder. The name of the file is its Tag.

`geo transit` writes the Timetable, then the Artifact `transit-<week>-<region>.tar`. The Timetable starts on the Monday of the Week and has 90 days. 
| Region | Files | Stops | Trips | Artifact | `geo transit` | Memory of the server |
|---|---|---|---|---|---|---|
| `lu` | 1 | 2,880 | 31,638 | 5.9 MB | 3 s | not measured alone |
| `fr` | 6 | 121,446 | 486,437 | 161 MB | 45 s, 820 MB of memory | 480 MB |

`fr` has all the trains, and the local lines of Bretagne, Centre-Val de Loire, Nouvelle-Aquitaine and Pays de la Loire. Île-de-France Mobilités has the Licence Mobilités, which is not in the open licenses of Atlas. For the metro and the buses of Paris, the operator adds that file.

`geo transit` also writes the Real lines in `lines.bin` (D165). It cuts each line at the stops, and removes the points that are less than 4 m from the simpler line. The trips with the same part of a line share it. The Real lines of `fr` are 1 GB in the GTFS files, and 10 MB in `lines.bin`. The files of SNCF and Transilien have no Real line: these trains go from stop to stop on the map.

If a GTFS file has no trip in the days of the Timetable, the Build gives a warning. If all the files have none, the Build stops.

The workflow `transit.yml` builds the regions on GitHub. With `publish`, `tools/release.py` publishes them (`distribution.md` §3.4). It refuses an Artifact with a GTFS file that is not in `gtfs.json`. Then `PNEX_ATLAS_TRANSIT_ARTIFACT="fr lu"` or `world` gives the public files. `world` is the list of `gtfs.json`.

A Timetable has the version of its format and a hash. If the server has another version of nigiri, it refuses the file and writes the error in its log. **Caution:** after a new version of nigiri, publish the Timetables again with the new server. If you do not, a server that starts has no Transit Service.

### 3.2 A request

```mermaid
sequenceDiagram
    participant C as Client
    participant T as Transit
    participant R as Router
    C->>T: /motis/api/v6/plan
    T->>T: the 150 nearest stops of each end
    T->>R: matrix on foot, for each end
    R-->>T: time to each stop
    T->>T: nigiri finds the journeys
    T->>R: route on foot, for each walk
    R-->>T: length and line
    T-->>C: journeys
```

If the server has no Router, the walk is a straight line with 30 % more length. If a place has the id of a stop, the journey starts at any platform of its station, with no walk.

nigiri has two algorithms. `pong` goes from one journey to the next one, as in MOTIS. `raptor` tries each departure of the time range. It is slower, and the Service uses it only for a page against the direction of the request. On `fr`, with no Router, 40 long journeys take 60 ms (median) and 170 ms at most. The page before takes 640 ms at most.

If a walk is faster than each vehicle, `pong` stops there. The answer then has no more journeys, and `direct` gives the walk.

nigiri makes the time range longer until it has `numItineraries` journeys. Thus the answer can have more journeys. `maxItineraries` keeps the nearest ones to the time of the request. The cursors give the page before and the page after.

With several Artifacts, the Service searches in each one. No journey goes from one Artifact to the other.

### 3.3 `multimodal` of Valhalla

`/valhalla/route` with `"costing": "multimodal"` gives the same journeys in the format of Valhalla. The Router and the Transit Service must be on. The Tiles contain no timetable.

```mermaid
sequenceDiagram
    participant C as Client
    participant R as Router
    participant T as Timetable
    C->>R: /valhalla/route, multimodal
    R->>R: time zone of the place
    R->>T: search, with the walks of the Router
    T-->>R: journeys
    R->>R: Maneuvers of each walk
    R-->>C: trip with one Leg
```

- `trip` is the journey with the first arrival, or with the last departure for `date_time.type` 2. `alternates` (2 at most) gives the others.
- If a walk is faster than each vehicle, `trip` is this walk.
- The Maneuver of a vehicle has the type 30, or 31 after a transfer. Its `time` contains the wait. `transit_info` gives the line and the stops.
- If the Router has no path in a station, the walk is one Maneuver (33, 34 or 35).
- The phrases come from `vendor/valhalla/locales`, in `transit_phrases.json`. The hours have 24 hours in all the languages.

### 3.4 Isochrones

`/valhalla/isochrone` with `"costing": "multimodal"` gives the areas that a person reaches with the vehicles. nigiri finds the shortest time to each stop in one search. Around each stop, the person walks for the time that stays, 2415 m at most. The walk after a stop is a circle, not the streets. A river or a motorway can thus make a small part of an area false.

The Service puts the times in a grid, and draws each contour in it. A cell has 50 m, or more for a large area: the grid has about 1,000 cells on a side. On `lu`, three contours to 60 minutes take 0.1 s.

## 4. Requirements

1. `PNEX_ATLAS_TRANSIT_ARTIFACT` must start the Service. With no value, the Service must be off.
2. A client of MOTIS must work with only a new base URL, for the routes of §6.
3. An option that changes the journeys and that the Service does not have must give `400`. It must not be silent.
4. A published Artifact must contain only GTFS files with an open license. `/motis/attribution` must give their credits.
5. A date that the Timetable does not have must give `422`, not an empty list.

## 5. Decisions

- **D164 nigiri for the public transport.** The crate `transit` links `nigiri` (C++, MIT), the engine of MOTIS, from a reduced copy in `vendor/nigiri`. The timetables are one more Artifact for each region. Valhalla is refused for this work, because its Tiles contain the timetables: a new timetable then needs a new Build of the Tiles. The first version has only the planned timetables.
- **D165 Real lines in one small file.** The Transit artifact has the Real lines in parts from stop to stop, with a precision of 4 m. The files of nigiri with all the points are refused, because the Artifact of Luxembourg then is 8 times larger. An Artifact with no `lines.bin` stays correct: the line goes from stop to stop.

## 6. Interfaces

| Route | Content |
|---|---|
| `/motis/api/v6/plan` | journeys between two places. `v1` to `v5` give the same answer. With `v1`, the lines have 7 digits, not 6 |
| `/motis/api/v6/stoptimes` | next departures or arrivals of a stop, or near a point |
| `/motis/api/v6/trip` | all the stops of one trip, as a journey with one Leg |
| `/motis/api/v6/one-to-all` | the stops that a person reaches from a place, with the time and the number of vehicles |
| `/motis/api/v6/map/stops` | the stops in a part of the map, with their modes |
| `/motis/attribution` | credits of the timetables |
| `/motis/health/live`, `/motis/health/ready`, `/motis/metrics` | as the other Services (`run.md`) |

`v1` to `v5` of `stoptimes` and `trip` give the same answer too. The id of a trip is `<day>_<time>_<tag>_<id>`, for example `20270105_08:00_lu_12`. The day and the time are those of its first stop, in the GTFS file. A Leg and a departure give this id.

Parameters of `stoptimes`, with the names and the units of MOTIS:

| Parameter | Value | Default |
|---|---|---|
| `stopId` | the id of a stop. The list also has the stops of the same station or with the same name | necessary, or `center` |
| `center`, `radius` | `lat,lon`, and metres (1000 at most) | none |
| `exactRadius` | `true`: only the stop, or the stops in the radius | `false` |
| `n`, `window` | smallest number of departures (256 at most), seconds from `time`. The longer list wins | one is necessary |
| `time`, `arriveBy` | as `plan`. `arriveBy=true` gives the arrivals before `time` | now, `false` |
| `direction` | `LATER` or `EARLIER` | from `arriveBy` |
| `pageCursor`, `mode` | as `pageCursor` and `transitModes` of `plan` | none, `TRANSIT` |

`400` tells that `both`, `fetchStops` or `withScheduledSkippedStops` is not available. A list with more than 256 departures gives `422`.

Parameters of `plan`, with the names and the units of MOTIS:

| Parameter | Value | Default |
|---|---|---|
| `fromPlace`, `toPlace` | `lat,lon`, or the id of a stop | necessary |
| `time` | `2027-01-04T08:30:00Z` | now |
| `arriveBy` | `true`: `time` is the arrival | `false` |
| `numItineraries`, `maxItineraries` | smallest number of journeys (20 at most), largest number | 5, none |
| `searchWindow` | first time range, in seconds | 900 |
| `timetableView` | `false`: the user leaves at `time`, and the answer has only the best journeys | `true` |
| `pageCursor` | `previousPageCursor` or `nextPageCursor` of an answer | none |
| `transitModes` | for example `TRAM,BUS` or `RAIL` | `TRANSIT` |
| `maxTransfers`, `maxTravelTime` | number (7 at most), minutes (7200 at most) | 7, 7200 |
| `maxPreTransitTime`, `maxPostTransitTime`, `maxDirectTime` | longest walks, in seconds (7200 at most) | 900, 900, 1800 |
| `pedestrianSpeed` | in m/s | 1.42 |
| `detailedLegs` | `false`: the walks are straight lines | `true` |
| `timeout` | in seconds (20 at most) | 20 |

`400` tells that `via`, a bicycle, a car or a wheelchair is not available. The Service ignores the other parameters of MOTIS. `realTime` is always `false`.

| Env var | Content |
|---|---|
| `PNEX_ATLAS_TRANSIT_ARTIFACT` | the same values as `PNEX_ATLAS_ARTIFACT` (`storage.md` §6.1) |

Parameters of `one-to-all`: `one` (`lat,lon` or the id of a stop) and `maxTravelTime` in minutes (90 by default, 240 at most). `time`, `arriveBy`, `transitModes`, `maxTransfers`, `pedestrianSpeed`, `maxPreTransitTime` and `maxPostTransitTime` are as in `plan`. `duration` starts at `time`, thus it contains the wait.

Parameters of `map/stops`: `min` and `max` (`lat,lon`, two opposite corners), `modes`, and `grouped=true` for one stop for each station. More than 2,048 stops give `422`.

Fields of `/valhalla/isochrone` with `multimodal`: one place in `locations`, 1 to 4 `contours` with a `time` (120 at most) and a `color`, `polygons`, `id`, and `date_time` and `costing_options` as below. The geometry is a `MultiPolygon` or a `MultiLineString`, because an area has many parts.

Fields of `/valhalla/route` with `multimodal`:

| Field | Value |
|---|---|
| `locations` | 2 places. More places give the error `150` |
| `date_time` | type 0 (now, the default), 1 (departure) or 2 (arrival). Type 3 gives the error `163` |
| `costing_options.pedestrian` | `walking_speed`, and `transit_start_end_max_distance` in metres (default 2415) |
| `costing_options.transit` | `use_bus` or `use_rail` with `0` excludes these vehicles. Another value has no effect. `filters` gives the error `100` |
| `alternates`, `units`, `language`, `directions_type`, `shape_format`, `id` | as in Valhalla |
| `format` | only `json` |

A journey that does not exist gives the error `442`. The Service ignores the other fields.

The cargo feature `routing` contains this Service.

## 7. Remaining work

- **More regions.** `gtfs.json` has Luxembourg and a part of France. The other French regions and the other countries are missing. The list of the sources comes from Transitous.
- The first public Timetables, and a new version each week. The Timetable ends 90 days after its Week.
- `geo publish` for the Transit artifact. Today it is only for the Geocoder.
- Real lines of the trains of SNCF, from the rails of OSM: its GTFS file has none.
- Real lines in the public files: the Week 2026-W53 does not have them.
- The other routes of MOTIS: `map/trips`, `one-to-many`, `geocode`.
- `multimodal` for more than 2 places and for `/sources_to_targets`.
- The streets, not circles, around the last stops of an isochrone.
- The time of each stop in its own time zone, in `multimodal`. Today all the times use the zone of the request.
- Bicycle or car to the first stop, and wheelchairs.
- Delays (GTFS-RT), as an option.
- Compare the journeys with a MOTIS server on the same GTFS files.
