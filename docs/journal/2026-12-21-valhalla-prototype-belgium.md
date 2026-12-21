# PNeX Valhalla on Belgium (2026-12-21)

## Summary

`geo route` made the Routing artifact of Belgium, and `geo run` gave the Valhalla API from it. On 785 requests, 782 responses are the same as those of Valhalla 3.9.3. The three others are `/height` and the text of the error 404. The latency is the same or lower.

## Setup

- Machine: laptop, 16 threads. The machine was not idle.
- Data: `belgium-latest.osm.pbf` of 2026-12-03, 701 MB.
- Routing oracle: the image `ghcr.io/valhalla/valhalla:3.9.3`, on the Tile extract of the same Artifact.
- Crate `valhalla` 0.7.8, which contains Valhalla 3.9.3.
- Test: `tools/routing_compare.py`, two requests at the same time, on addresses of OA.

## Build

| Measure | Value |
|---|---|
| Time zones, admins | 15 s |
| Tiles, 8 threads | 74 s |
| All of `geo route` | 94 s |
| Artifact | 469 MB |
| Compile of the crate `valhalla` and its dependencies, 6 cores | 109 s |
| Binary `geo` with the feature `routing` | 60.5 MB |

## Responses

| Route | Same responses | Oracle p50, p95 (ms) | PNeX Valhalla p50, p95 (ms) |
|---|---|---|---|
| `/route` | 417 of 417 | 12.3, 39.0 | 9.9, 30.8 |
| `/locate` | 101 of 101 | 1.8, 5.1 | 1.8, 5.1 |
| `/isochrone` | 63 of 63 | 12.7, 93.6 | 10.7, 102.7 |
| `/sources_to_targets` | 61 of 61 | 42.1, 168.0 | 31.4, 156.0 |
| `/optimized_route` | 40 of 40 | 66.5, 99.6 | 63.1, 88.6 |
| `/expansion` | 40 of 40 | 4.2, 8.8 | 3.4, 7.6 |
| `/trace_attributes` | 28 of 28 | 9.1, 78.8 | 11.0, 66.5 |
| `/trace_route` | 29 of 29 | 8.7, 89.6 | 7.2, 73.2 |
| Others and errors | 3 of 6 | — | — |

A few responses of the Routing oracle change between two identical requests (`original_index`). The test accepts one of four responses.

The process used 633 MiB after the test, and the Routing oracle used 616 MiB. Most of it is the page cache of the Tiles.

A Swap during 2,077 requests gave no error.

## What we learned

- The system must have the locale of each language. Without it, French and Dutch texts have "1.5" in place of "1,5".
- The crate gives only the message of an error, and it loses the warnings of the parser. The server adds the code and the warnings.
- A new entry before `index.bin` in the Tile extract makes its offsets incorrect: 661 of 663 requests had an error. Thus the Tile extract stays complete, in an entry of the Artifact (D91).
- The Tiles and the crate must have the same version. The image `latest` had other texts in French.

## Limits

The test has only Belgium, and no load test. It has no public transport data.
