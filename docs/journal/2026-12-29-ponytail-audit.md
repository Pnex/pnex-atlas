# Ponytail audit of the code and of the docs (2026-12-29)

## Summary

We examined the code of the server that is new since the audit of 2026-12-25. We also examined the docs of `docs/architecture/`, mostly their "Remaining work" sections. The audit found 8 faults in the code, and all of them are corrected. They are in the new routes `/vroom` and `/ors`. The version 0.2.27 does not have these routes, thus no public version has these faults. The assumed load is a public server with many users.

## Method

1. We read the code of the Router routes, the Tile cache, the SQLite VFS and the HTTP layer. We also read most of the Object store reads.
2. We read a part of the changes in the search code, and the tools that publish the data.
3. We compared the docs with the code: sections, decisions, env vars, paths and names of journals.
4. We corrected each fault. Then we started the server with the public Router data of Luxembourg (`2027-W03`) and sent requests to it.

## Faults corrected in the code

| N | Fault | Case | Correction |
|---|---|---|---|
| 1 | One request could fill the memory | `/ors/v2/isochrones` with `range` 3600 and `interval` 0.000001 made a list of 3.6 billion values | The server counts the values before it makes the list. The answer is `400`, code `3012` |
| 2 | The texts "nan" and "inf" were numbers | `"range": ["inf"]` with an `interval` made a list with no end | They get `400` |
| 3 | A read that failed gave an incorrect error, and a request had no time limit | `/vroom` and `/ors` changed to another thread. This thread did not have the limit of 30 s (D117), and its failed reads did not give `503` | The work stays on the thread of the request |
| 4 | One request took all the cores | 500 places in `/vroom` started 100 threads. The other routes waited for a free Actor | The matrix uses half of the cores, and starts no block after 30 s |
| 5 | The number of stops had no limit | Thousands of jobs at one place passed the limit of places. The first solutions of VROOM do not look at the time limit | 1000 stops at most, as `maxlocations` of `vroom-express` |
| 6 | An isochrone could have the value of another one | If Valhalla had no polygon for a small value, the next polygon got this value | Each polygon keeps the value of its contour |
| 7 | The places of an ORS matrix had no limit | One pair of `sources` and `destinations`, with thousands of `locations`: the server searched the road of each one | 2501 places at most |
| 8 | A page of another site could not send JSON to the Router | A browser asks with `OPTIONS` first, and the answer was `404` | The Router answers to this request (CORS) |

The faults 1, 2, 5, 6 and 8 have a test. The faults 3, 4 and 7 have no automatic test, because they need the data of a Router.

## Measures

The server had the corrections. The limit of 4 cores comes from Docker. The computer had other work at the same time, thus the values are not a reference.

| Request | Result |
|---|---|
| Isochrone with `interval` 0.000001 | `400` immediately |
| Isochrone on foot, values 1 s and 300 s | one polygon, with the value 300 |
| Matrix with 3000 places and one pair | `400` immediately |
| `/route` each 0.2 s during `/vroom` with 499 places, 4 cores | 139 routes, all `200`, 1.73 s at most |
| One matrix of 50 × 50 places | 2.5 s to 2.8 s |
| `/vroom`, 50 places, 4 cores | `200` in 2.0 s to 3.2 s |
| `/vroom`, 150 places, 4 cores | `200` in 13.4 s |
| `/vroom`, 250 places | `200` in 30.6 s with 4 cores, in 22.7 s with 16 cores |
| `/vroom`, 499 places | `503` after 32 s with 4 cores and with 16 cores |

VROOM uses 0.2 s to 1.7 s of these times. The matrix of Valhalla uses the rest.

## Faults corrected in the docs

- `roadmap.md` had the phases Oracle, ingest and Run, which are complete. It now has the work in progress.
- `overview.md` and `routing.md` said that the product has two Services. It has three.
- `routing.md` and `distribution.md` said that 40 Zones were not public. The 61 Zones are public.
- `distribution.md` said that one absent file stops the server. D140 corrected this.
- Four docs had tasks that are complete. They are the order of the port (`run.md`), the dry test of large countries (`build.md`), the secrets of the image (`deployment.md`) and the limit of GitHub (`distribution.md`).
- `README.md` did not name `/vroom` and `/ors`.
- `crates/index/Cargo.toml` had a comment about code that does not exist now.

## Open

1. **The limit of 500 places is too high.** On Luxembourg, 499 places never get an answer. Make the matrix faster, or decrease the limit. This is the choice of the user.
2. **The data is public before the legal check.** `licensing.md` and `distribution.md` ask for this check before the first public Week. They have no result of it.
3. **A request that waits for an Actor has no time limit.** After 32 s, the client gets `503`, but the server calculates the route later for nobody. This occurs only when all the Actors are in use.
4. **`instructions_format=html` puts the name of a street in the HTML with no change.** A name from OSM can contain HTML. Compare with ORS before a correction.
5. **`run.md` §7 is a mixture.** It has about 95 lines, and many of them describe work that is complete. Move these lines to the sections of `run.md` that describe the operation, then delete the rest. Another session changes this file now, thus we did not do it.
6. **Six examples are in no doc.** They are `compare_oa`, `compare_osm`, `compare_streets`, `compare_wof`, `check_dump` and `rescue_find` (328 lines). Keep them for the next comparison with the Oracle, or delete them. This is the choice of the user.
7. **Clippy gives 6 warnings** in `placeholder`, `tiles` and `ingest`. They are about style. The CI does not execute Clippy.
8. **Vale gives 3 errors in `CLAUDE.md`** (lines 30, 33 and 42). We did not change this file.

## Not checked

- The Dashboard (`crates/ui`), the training of `addrparse`, the ingest and the ports of Pelias and libpostal. The audit of 2026-12-25 is the last one for them.
- The copies in `vendor/`, and `crates/storage/src/limit.rs`.
- The Router with a limit of the Cache, where the reads of the Object store can fail during `/vroom`.
- The Geocoder with real data. This audit did not change its search code.
