# Fewer Indexes on an empty Cache, 2026-12-28

The question was: does one large file for the world make the searches faster than the 7 Groups? The test compared 7 regions (`at be ch cz dk lu pt`, 14 Indexes) with one Group of the same regions (2 Indexes, 8.8 GB). The server had 1 GB of memory, 2 cores and a Cache limit of 1 GB. It read the Bucket through a home connection. Each form had two executions, with 30 searches and 10 autocompletes.

| Measure | 14 Indexes | 2 Indexes |
|---|---|---|
| First search, median | 0.61 s and 0.49 s | 0.83 s and 0.89 s |
| First search, p95 | 2.28 s and 1.33 s | 2.45 s and 2.98 s |
| First autocomplete, median | 0.33 s and 0.26 s | 0.25 s and 0.45 s |
| Bytes of the 30 searches | 301 MB | 267 MB |
| Same searches again, median | 0.04 s | 0.01 s and 0.02 s |

- The 40 responses were the same.
- With 2 Indexes, the first searches were not faster. A possible cause is that the server reads different Indexes at the same time.
- `geo group` took 8 min for the 7 regions, on a slow disk.
- The world has 133 GB of Geocoder files in the 7 Groups. A machine of GitHub has about 106 GB of free disk, thus one file needs a new method.

Decision of the user: one file, or no change. The world thus stays in 7 Groups. The test did not measure the world itself.
