# Transit

## 1. Summary

The Transit Service finds journeys with the public transport: train, tram, metro, bus and boat. It reads the planned timetables from its own Artifact, and gives the API of MOTIS under `/motis`. The Router gives the walks to the stops, if it is in the same process. The operator adds this Service only if it is necessary.

## 2. Concepts

- **GTFS file**: a ZIP file with the stops, the lines and the times of one transport operator or more.
- **Tag**: the short name of a GTFS file, for example `lu`. The id of a stop in the API is `<tag>_<id>`.
- **Timetable**: the file `timetable.bin`. The library nigiri writes it from the GTFS files of one region, and finds journeys in it.
- **Transit artifact**: the Artifact of this Service, for one region. It contains the Timetable, the list of the Tags and the credits.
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

`geo transit` writes the Timetable, then the Artifact `transit-<week>-<region>.tar`. The Timetable starts on the Monday of the Week and has 90 days. The Luxembourg Artifact has 4.9 MB, and the command uses 0.5 s.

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

If the server has no Router, the walk is a straight line with 30 % more length. If a place has the id of a stop, the journey starts at this stop, with no walk.

nigiri makes the time range longer until it has `numItineraries` journeys. Thus the answer can have more journeys. `maxItineraries` keeps the nearest ones to the time of the request. The cursors give the page before and the page after.

With several Artifacts, the Service searches in each one. No journey goes from one Artifact to the other.

## 4. Requirements

1. `PNEX_ATLAS_TRANSIT_ARTIFACT` must start the Service. With no value, the Service must be off.
2. A client of MOTIS must work with only a new base URL, for the routes of §6.
3. An option that changes the journeys and that the Service does not have must give `400`. It must not be silent.
4. A published Artifact must contain only GTFS files with an open license. `/motis/attribution` must give their credits.
5. A date that the Timetable does not have must give `422`, not an empty list.

## 5. Decisions

- **D164 nigiri for the public transport.** The crate `transit` links `nigiri` (C++, MIT), the engine of MOTIS, from a reduced copy in `vendor/nigiri`. The timetables are one more Artifact for each region. Valhalla is refused for this work, because its Tiles contain the timetables: a new timetable then needs a new Build of the Tiles. The first version has only the planned timetables.

## 6. Interfaces

| Route | Content |
|---|---|
| `/motis/api/v6/plan` | journeys between two places. `v1` to `v5` give the same answer. With `v1`, the lines have 7 digits, not 6 |
| `/motis/attribution` | credits of the timetables |
| `/motis/health/live`, `/motis/health/ready`, `/motis/metrics` | as the other Services (`run.md`) |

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
| `maxTransfers`, `maxTravelTime` | number (7 at most), minutes | 7, none |
| `maxPreTransitTime`, `maxPostTransitTime`, `maxDirectTime` | longest walks, in seconds (7200 at most) | 900, 900, 1800 |
| `pedestrianSpeed` | in m/s | 1.42 |
| `detailedLegs` | `false`: the walks are straight lines | `true` |
| `timeout` | in seconds (20 at most) | 20 |

`400` tells that `via`, a bicycle, a car or a wheelchair is not available. The Service ignores the other parameters of MOTIS. `realTime` is always `false`.

| Env var | Content |
|---|---|
| `PNEX_ATLAS_TRANSIT_ARTIFACT` | the same values as `PNEX_ATLAS_ARTIFACT` (`storage.md` §6.1) |

The cargo feature `routing` contains this Service.

## 7. Remaining work

- The Dashboard: a public transport mode in the Directions Tool.
- **More regions.** `gtfs.json` has only Luxembourg. The list of the sources comes from Transitous. Measure the size, the memory and the search on a large country.
- `geo publish` for the Transit artifact, and its Channel.
- Real lines of the vehicles: the line goes from stop to stop today. With the shapes of the GTFS file, the Luxembourg Artifact is 8 times larger.
- The other routes of MOTIS: `stoptimes` (departures of a stop), `trip`, `map/stops`, `one-to-all`.
- `multimodal` in the Valhalla API, with this Timetable.
- Bicycle or car to the first stop, and wheelchairs.
- Delays (GTFS-RT), as an option.
- Compare the journeys with a MOTIS server on the same GTFS files.
