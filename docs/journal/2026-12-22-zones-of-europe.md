# Zones of Europe on the machines of GitHub

Date: 2026-12-22. Question: does the method of `routing.md` §3.2 work on real data, with several countries in one Zone? Nothing went public.

## Survey

The first output of `survey.yml` had 53 of the 57 Geofabrik files of Europe and Russia. Andorra, Réunion, Kosovo and Liechtenstein have no ferry, and the script stopped on them. A pipe to `tee` hid the failure. The two faults are corrected.

`tools/zones.py plan` makes 21 Zones with a limit of 60 million road nodes.

| Limit (road nodes) | Zones | Files that the Zones read |
|---|---|---|
| 10 million | 80 | 437 |
| 40 million | 32 | 273 |
| 60 million | 21 | 223 |
| 90 million | 13 | 171 |

## Builds

`zone-3106` has the Tile of 46-50° N, 4-8° E. `zone-3196` has the Tiles of 50-54° N, 4-12° E. The reference has the three Tiles in one Zone.

| Measure | `zone-3106` | `zone-3196` | Reference |
|---|---|---|---|
| Method of the downloads | each Zone | each Zone | one time for all the Zones |
| Total time | 3 h 19 min | 3 h 37 min | 2 h 26 min |
| Downloads and cut | 10,842 s | 11,468 s | 59 min, then 1,848 s for the cut |
| Build | 1,073 s | 1,494 s | 2,471 s |
| PBF of the Zone | 3.8 GB | 6.3 GB | 8.5 GB |
| Artifact | 1.2 GB | 3.7 GB | 4.9 GB |

- With the first method, the 21 Zones download 275 GB for 37 GB of files. The workflow now downloads each file one time.
- The machine of the reference had 60 GB free after it received its 18 files, before the cut. The smallest free disk is not known.
- Switzerland had no route to Geofabrik two times. The workflow `retry.yml` started it again with no person.

## Comparison

One server had the two Zones, and the other server had the reference. They got the same 4,200 requests: 3,960 routes, 80 matrices, 80 isochrones and 80 `locate`. The routes used `auto`, `truck`, `bicycle` and `pedestrian`.

**All the 4,200 responses are the same**, with 44 errors that are also the same. The comparison of a route includes the shape, the length and the time.

- The requests are near the line of 50° N, near the corner of 50° N and 8° E, and near 8° E. Others are between 20 cities and islands. The longest route has 1,208 km.
- 1,189 routes have one end in the Tile of `zone-3106` and the other end out of it.
- The two Zones have 2,562 edges between them. All of them found their end.
- The median time is 19 ms with the two Zones and 18 ms with one file.

## A matrix stopped the server

The first test stopped the process with a segmentation fault. The nearest edge of a place went to a Zone that was not in service. The matrix of Valhalla (`costmatrix.cc`) reads the edge that goes back with no check.

The server now removes the access of these edges. The same requests then had a response. Nine of the 3,960 routes changed, all near a Zone that is not in service. One route of a truck had 100.6 km before, and 55.6 km after.

## California and New York

These two regions have a complete Build with the National Address Database, on a machine of GitHub. Nobody tested their search.

| Region | Geocoder | Router | `fetch` | `ingest` | `index` | `route` |
|---|---|---|---|---|---|---|
| California | 2,703 MB | 1,753 MB | 1,222 s | 369 s | 548 s | 364 s |
| New York | 2,688 MB | 739 MB | 593 s | 383 s | 557 s | 150 s |

## Not tested

- Zones with data of different dates.
- A border between Europe and Asia, and the line of 180°.
- The 19 other Zones of `zones.json`.
