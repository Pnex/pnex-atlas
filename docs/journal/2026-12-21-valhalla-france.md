# PNeX Valhalla on France (2026-12-21)

## Summary

`geo route` made the Routing artifact of France in 519 s. The responses are the same as those of Valhalla 3.9.3, except `/height` and the text of the error 404. Under load, the two servers have about the same speed.

## Setup

- Machine: laptop, 16 threads. Other programs used it, so the times change by 20 to 40 % between two tests.
- Data: OSM of France and five overseas departments, 5.2 GB of PBF.
- The work folder and the Cache were in memory (`tmpfs`), because the disk had only 21 GB free.
- Routing oracle: `ghcr.io/valhalla/valhalla:3.9.3` with 16 workers, on the same Tile extract.

## Build, 8 threads

| Measure | Value |
|---|---|
| Admins | 48 s |
| Tiles | 456 s |
| All of `geo route` | 519 s |
| Artifact | 4.5 GB |
| Largest size of the work folder | 18.3 GB |
| Memory of the process, without the page cache | 15.3 GiB |

## Run

- The start takes 3 s, with the copy of the Artifact in memory.
- `tools/routing_compare.py`: 782 of 785 responses are the same.

Load test with k6 on `/route`, 10 s for each line:

| Trips | Clients | Oracle (requests/s, p95) | PNeX Valhalla (requests/s, p95) |
|---|---|---|---|
| near, some km | 16 | 1,163, 30 ms | 1,381, 28 ms |
| near, some km | 48 | 1,011, 94 ms | 1,341, 83 ms |
| across France | 16 | 176, 179 ms | 187, 179 ms |
| across France | 48 | 186, 617 ms | 154, 639 ms |

The server gave no 5xx under load. The other errors are the 400 of points with no route.

## One Actor per core

The first version opened up to 32 Actors for one client. The server now has one Actor per core at most. After the same load, the process had 1.8 GiB of memory, and the first version had 2.7 GiB. The speed did not change more than the noise.

## Estimate for the planet

The planet PBF has 89 GB, 17 times France. If each measure grows with the PBF, `geo route` needs about 2.5 hours on 8 threads and 310 GB of disk, for an Artifact of 77 GB. We did not measure it. The memory of `valhalla_build_tiles` for the planet is not known.
