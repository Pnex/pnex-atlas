# The world on a disk of 60 GB, 2026-12-25

The Geocoder and the Router of the world were in one server, with a disk of 60 GB and 16 GB of memory. `PNEX_ATLAS_CACHE_SIZE` was 33 GiB. The image came from the Dockerfile of the repository. The VM had 16 cores and was in the same region as the S3.

## Result

The routes and the reverse geocoding work correctly. The first search of each text is too slow.

| Service | Load | Median | p95 | Correct |
|---|---|---|---|---|
| Route, together with reverse | 10 users, 38 per second | 0.13 s | 0.85 s | 2,280 of 2,311 |
| Reverse, together with the routes | 40 users, 73 per second | 0.28 s | 1.8 s | 4,699 of 4,699 |
| Search, new texts | 4 users, 0.9 per second | 3.3 s | 13 s | 80 of 80 |
| Search, same texts again | 2 users, 38 per second | 0.02 s | 0.19 s | 20 of 20 |
| Autocomplete, new texts | 4 users, 0.8 per second | 3.0 s | 19 s | 60 of 60 |

- The other 31 routes gave the status `400`. In the full list of 990 routes, 18 give it, always with "No path could be found for input". The places are random points near large cities. The cause of each one is not examined.
- With 20 users and new texts, 17 of 20 searches had no answer after 60 s.
- The 37 routes of `tools/routing_campaign.py` were correct. The first answer took 0.5 s to 26 s, and the second one 1.3 s or less.
- The disk had 6.7 GB free at the end.

## Start

| Step | Time |
|---|---|
| Router ready | 3 s |
| First search with an answer | 4 s |
| 128 of 246 regions | 4 min |
| All the regions | 13 min |
| Restart, all the regions | 10.5 s |

After 1 minute, the start waits for one step. The server writes the areas of all the regions into one SQLite file of 8.4 GB. This step alone took more than 9 minutes with 8 GB of memory. A larger cache of SQLite (1 GB) did not make it fast.

## Cause of the slow searches

A search reads its words in the 492 Indexes. Each new text needed 60 to 200 reads, and 80 MB to 400 MB of S3.

A test used Blocks of 128 KiB in place of 1 MiB, from an empty Cache each time. The rows give the third and the fourth group of 80 new texts:

| Block | S3 for each search | Median | p95 |
|---|---|---|---|
| 1 MiB | 82 MB to 111 MB | 3.3 s to 3.5 s | 13 s to 19 s |
| 128 KiB | 11 MB to 45 MB | 2.8 s to 3.6 s | 10 s to 13 s |

Smaller Blocks read less from S3, but the search is not much faster. The number of Indexes is the cause. The code keeps 1 MiB.

## Not measured

- One Index for each License (journal `2026-12-24-one-index-for-the-world.md`) with this small Cache.
- A load test of all the services together. A first test filled the disk, because it also had 7 GB of test files. Its results are not in this journal.

## The 7 Groups on GitHub

After this test, the Build puts the regions into 7 Groups (`build.md` D110). The first execution of `groups.yml` did not publish. Each machine of GitHub had 106 GB to 111 GB of free disk at the start:

| Group | Artifact | Time of `geo group` | Smallest free disk | Largest memory |
|---|---|---|---|---|
| `europe-west` | 29.0 GB | 20 min | 67 GB | 12.3 GB |
| `europe-center` | 24.6 GB | 22 min | 75 GB | 12.3 GB |
| `asia-africa-oceania` | 23.5 GB | 14 min | 83 GB | 9.4 GB |
| `usa-1` | 20.4 GB | 13 min | 81 GB | 11.8 GB |
| `america` | 20.0 GB | 17 min | 79 GB | 12.4 GB |
| `europe-east` | 19.3 GB | 15 min | 85 GB | 10.8 GB |
| `usa-2` | 17.7 GB | 15 min | 81 GB | 11.9 GB |

A test on six small regions compared a Group with the separate regions. Of 1,150 responses, 1,141 were equal. In 5 others, the Places were the same. In the last 4, an autocomplete gave some other Places at the end of its list.

The second execution published the 7 Groups and `areas-world`: 163.0 GB. `areas-world` has 8.4 GB, and `geo group` made it in 8 min with 0.6 GB of memory. Six Groups were public after 34 min to 59 min. `europe-center` needed 2 h 57 min. The upload of one part stayed blocked for more than 2 h. `tools/release.py` now stops such an upload after 15 min and starts it again.

## The 7 Groups on the same disk

The same type of machine then served the world with the 7 Groups. The disk had 60 GB, the memory 16 GB, and the limit of the Cache was 33 GiB. The first start took 173 s, against 13 min with the regions.

Then the code changed. The Blocks have 128 KiB. A search reads all the Indexes and all its words at the same time. It reads only the best Places from the store. Measures of searches only, on a warm server:

| Load | Median | p95 | Errors |
|---|---|---|---|
| 4 users, new texts | 0.29 s | 1.6 s | 0 |
| 20 users, 47 per second | 0.3 s | 1.0 s | 0 |

- Just after a start with an empty Cache, some searches need more than 20 s.
- 20 users with autocomplete only: 7 per second, median 1.0 s, p95 9.8 s. The Cache did not have these tables at the start.

## All the services together

Load: 70 users, new requests all the time (20 reverse, 20 search, 20 autocomplete, 10 routes). The server refuses a request that waits for more than 5 s.

- Disk of 60 GB: the server refused about one request in three. It read 32 GB from S3 in 50 s, because the necessary files (about 42 GB) are larger than the Cache.
- Disk of 105 GB, limit of 76 GiB: also too slow. In one group, 48 of 80 searches failed.

The size of the disk is not the only limit. In this second test, the disk made 4,900 reads per second, at 94 MB/s, and it was in use 100 % of the time. The processor was at 2 %. This network disk has a limit of 5,000 reads per second. The world with this load needs a local NVMe disk, or more memory.

## Smaller tables of the field lengths

A test on Belgium (12.8 million Places) measured the `fieldnorm` files. They have one byte for each Place and each of the 38 fields, and most of these bytes are the same. Blocks of 512 documents with only the necessary bits use 10 % to 11 % of the space.

A Group of five small regions (`ad li lu mc mt`) was then built in the two forms. The files went from 17.0 MB to 1.6 MB, and the Artifact from 115 MB to 99 MB. The 1,200 responses were equal: 200 reverse, 250 of each type of search, and 250 autocomplete. The speed of the two forms was the same within the noise of the measure.

## The new Groups on the VM, with all the services

VM of 16 cores and 62 GB, with a network disk of 5,300 reads per second. The Groups are of the Week `2027-W01`, and the Cache limit is 76 GiB. The load is the same: 70 users for 50 s.

| Memory of the container | Hot files | Correct responses | Search, median and p95 |
|---|---|---|---|
| 16 GB | from the disk | most requests failed | more than 5 s |
| 48 GB | from the disk, third minute | 99.9 % | 2.6 s, 11 s |
| 60 GB | loaded by hand | all, except routes with no path | 0.7 s, 3 to 6 s |
| 60 GB | loaded by the server (D112), empty disk at first | all, except routes with no path | 0.6 to 0.8 s, 2.5 to 6 s |

- The `fieldnorm` files of the world now have 1.7 GB.
- With 16 GB, the system read the `fast` files (9.5 GB) from the disk again and again, at 470 MB/s.
- From an empty disk, the Geocoder was ready after 120 s. The 39 GB of hot files were in memory 71 s later.
- With all the services, the server gave about 100 responses per second. The search alone gave 55 per second (median 0.2 s, p95 0.9 s).
- Some searches are still slow: the maximum was 5 s to 39 s.
