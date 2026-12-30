# Memory allocator and release profile, 2026-12-30

## Summary

The question was: can the server be faster with no new code? Two settings are sufficient. The image had `MALLOC_ARENA_MAX=2` for a small memory (D113), and the threads waited for each other at each allocation. The release profile had no LTO. D161 changes the two settings.

## Method

- Machine: a laptop with 16 threads. It had other work at the same time, thus the processor time for each request is more reliable than the throughput.
- Data: the Geocoder of Luxembourg on the local disk. Code: commit `4809138`.
- Load: `tools/load/k6.js` with 8 users, 5 s for each route after a first pass of 2 s. The server had 8 threads and `k6` had the 8 others.
- Each value is the mean of two passes, in opposite orders.

## Arenas of glibc

| Route | Requests per second, 2 arenas | 8 arenas | Processor time, 2 arenas | 8 arenas |
|---|---|---|---|---|
| `/v1/reverse` | 634 | 1,053 | 7.4 ms | 3.9 ms |
| `/v1/search` | 444 | 490 | 8.7 ms | 6.8 ms |
| `/v1/place` | 5,795 | 10,295 | 0.66 ms | 0.43 ms |

- The anonymous memory after the load was 76 MB with 2 arenas and 81 MB with 8.
- With 2 processor threads and one pass, `/v1/reverse` went from 332 to 542 requests per second.
- With 64 arenas, the processor time was almost the same as with 8.
- `mimalloc` used a little less processor time than 8 arenas, but about 70 MB more memory. `malloc_trim` (D120) has no effect on it.

## Small memory

The Geocoder and the Router of Luxembourg had a memory limit and no swap. The two settings had their load at the same time, on 4 threads each. Then they changed their threads. The loads were 70 users on routes, then 70 and 1,000 users on all the routes, 6 s each.

| Memory limit | Arenas | `503` with 1,000 users, two passes | Largest anonymous memory after a load |
|---|---|---|---|
| 300 MB | 2 | 1,450 and 665 | 134 MB |
| 300 MB | 8 | 1,465 and 526 | 148 MB |
| 1 GB | 2 | 0 and 0 | 210 MB |
| 1 GB | 8 | 0 and 0 | 232 MB |

The system stopped no process. The loads with 70 users had no `503`. An earlier test of one setting after the other had more `503` with 8 arenas. The test at the same time did not show this difference.

## Release profile

| Measure | Before | `lto = "fat"`, `codegen-units = 1` |
|---|---|---|
| Processor time for each request, 2 arenas | 100 % | 87 % to 95 % |
| Size of `geo`, no Router | 59 MB | 45 MB |
| Compilation with 5 jobs, no Router | 3 min 31 s | 5 min 35 s |
| Largest memory of one process of the compilation | 1.0 GB | 2.9 GB |

## Not measured

- The data of the world with a memory of 1 GB or 2 GB.
- The time of the weekly Build and of the image on the machines of GitHub.
