# One Index for each License of the world, 2026-12-24

The test put the 492 Indexes of the 246 regions together in 2 Indexes, one for each License. The machine was a VM with a local disk.

| License | Documents | Time | Memory |
|---|---|---|---|
| `odbl` | 252.5 M | 19 min | 8 GB maximum |
| `open` | 358.2 M | 32.5 min | 8 GB maximum |

The 2 Indexes use 135 GB, as the 492 ones. A sort of all the documents by `rank` made the files 25 % to 37 % larger, so the regions stay one after the other.

The measures had 8 clients for 25 seconds, and an empty page cache at the start:

| Measure | 492 Indexes | 2 Indexes |
|---|---|---|
| Search, per second | 2.0 | 6.5 |
| Search, median and p95 | 2.8 s and 11.0 s | 0.4 s and 3.5 s |
| Autocomplete, per second | 2.5 | 2.7 |
| Autocomplete, median | 1.8 s | 0.4 s |

- The p95 of autocomplete with 2 Indexes was 16 s: the reads of a cold disk stay slow.
- 11 of 12 texts gave the same response. The last one changed only the order of results with equal scores.
- The test did not measure 2 Indexes with a limit of the Cache.
