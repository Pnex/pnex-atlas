# 2026-12-26: the server with 200 MB and 300 MB of memory

The system stopped version 0.2.8 when its memory was small. With 1 GB and the world, one user was sufficient. With 300 MB and Monaco, the start was sufficient.

## Causes

- The downloads kept up to 128 MB in memory: 16 reads of 8 MB at the same time, for each size of machine.
- glibc kept free memory for each thread, up to 64 MB each. On the VM, 26 such regions had 1.0 GB.

D113 corrects the two causes.

## Measures

Geocoder only, on a PC, with `mix` = reverse, search and autocomplete. Each load is 15 s long. The files come from GitHub, and the Cache starts empty.

| Region | Memory limit | Cache limit | Users | `200` | `503` | Largest process memory |
|---|---|---|---|---|---|---|
| Monaco | 300 MB | none | 1000 | 10,534 | 0 | 120 MB |
| Belgium | 300 MB | 3 GB | 70 | 669 | 0 | 135 MB |
| Belgium | 300 MB | 3 GB | 1000 | 1,194 | 2,157 | 142 MB |
| Belgium | 300 MB | 500 MB | 1000 | 188 | 2,850 | 155 MB |
| Belgium | 200 MB | 3 GB | 70 | 82 | 136 | 126 MB |
| Belgium | 200 MB | 3 GB | 1000 | 314 | 2,780 | 135 MB |

The system stopped no process, and `/health/live` answered in 1 ms after each load. There was no other error.

## The Router with 200 MB

Version 0.2.9 with the Geocoder and the Router of Belgium stopped at the first route with 200 MB. In 1.2 s, the process memory went from 83 MB to 185 MB. The Router alone kept only 34 MB. The other bytes were downloads of Tiles: the limit of D113 counted a Block of some MB as 1 MB, and it did not count the bytes that waited for the links between the zones. The count is now correct. The writes also wait for the disk (D114).

The full image, Cache limit of 3 GB, 15 s for each load:

| Memory limit | Load | `200` | `503` | Largest process memory |
|---|---|---|---|---|
| 200 MB | route, 1 user | 66 | 0 | 131 MB |
| 200 MB | route, 70 users | 350 | 0 | 117 MB |
| 200 MB | all the services, 70 users | 126 | 112 | 149 MB |
| 200 MB | all the services, 1000 users | 243 | 2,798 | 165 MB |
| 300 MB | route, 70 users | 940 | 0 | 152 MB |
| 300 MB | all the services, 1000 users | 528 | 2,587 | 209 MB |

The system stopped no process. With 150 MB, an earlier version of this correction stopped at the first routes. The last version has no test with 150 MB.

## A small Cache

The hot files of Belgium have 972 MB. With a Cache limit of 500 MB, the server now reads the dictionaries and the columns by small parts (D115). The Artifact is on GitHub Releases.

- 750 requests (reverse, search, autocomplete) gave the same answers as a server with all the hot files in memory. There was no `503` with 4 clients.
- With 4 clients and a full Cache, the median is 0.2 s and the p95 is 1.0 s. With all the hot files in memory, they are 0.08 s and 0.3 s.
- The slowest search took 25 s at first: it read 600 Blocks one after the other. With the read of the next Blocks before their use, and no read of the positions for a query with no position, the slowest one takes 6 s.

| Memory limit | Cache limit | Users | `200` in 15 s | `503` | Largest process memory |
|---|---|---|---|---|---|
| 300 MB | 500 MB | 1 | 17 | 0 | 93 MB |
| 300 MB | 500 MB | 70 | 247 | 14 | 115 MB |
| 300 MB | 500 MB | 1000 | 263 | 2,789 | 141 MB |
| 200 MB | 500 MB | 70 | 222 | 26 | 111 MB |
| 200 MB | 500 MB | 1000 | 239 | 2,817 | 132 MB |

The system stopped no process.

## The world with 300 MB

The world 2027-W01 on GitHub, with a Cache limit of 3 GB. The files used 11 GB of the disk at the most.

- At first, the process used 191 MB with no request. The 492 Rescue Indexes each had a list of all the cells of the map: 127 MB in total. With the patch of `vendor/tachyon`, the process uses 66 MB.
- At first, 70 users stopped the server. With the reservation of the memory (D116), 1000 users did not stop it. The process used 138 MB at the most.
- Seven searches in five countries gave the expected Place, except `Sydney Oper`, which gave a Place in Paris. The first time took 2 to 47 s. The second time took 0.1 to 1 s.
- Under load, GitHub refused many reads (`403`), thus nearly all the answers were `503`. This load says nothing about the speed. Do not use GitHub Releases as the store of a server with many users.

## A store that fails

Belgium with 200 MB of memory, a Cache limit of 500 MB, and a local store with the S3 API:

| Load, 10 to 15 s | `200` | `503` | Other |
|---|---|---|---|
| 70 users | 368 | 38 | 0 |
| 1000 users | 454 | 2,712 | 0 |
| 70 users, the store refuses all the reads | 1 | 137 | 1 with no answer after 30 s |

After the return of the store, 750 of 750 answers were correct.

## The world from S3 on a VM

A VM with 16 cores near the Bucket, the world 2027-W01, a Cache limit of 10 GB, no Router. The disk gives about 14,000 reads each second at the most.

The first tests gave nearly only `503`. The system read up to 8 MB from the disk for each page of 4 KB in the libpostal model and in the Rescue Indexes. Each search for typos also read all the Rescue Indexes. The advice `Random` and D118 correct these two faults.

After the corrections, with 20 to 1000 users:

| Memory | Load | `200` | `503` | No answer after 30 s |
|---|---|---|---|---|
| 300 MB | 20 users, 20 s | 16 | 63 | 2 |
| 300 MB | 1000 users, 15 s | 8 | 2,988 | 4 |
| 1 GB | 20 users, 30 different requests, 15 s | 108 | 0 | 0 |
| 1 GB | 20 users, reverse only, 12 s | 199 | 0 | 0 |
| 1 GB | 20 users, search only, 12 s | 27 | 0 | 6 |
| 2 GB | 70 users, 15 s | 139 | 0 | 15 |
| 2 GB | 1000 users, 15 s | 97 | 2,764 | 36 |

No test stopped the server. The server reads its memory limit only at its start: do not change the limit of a container during a test.

Each text search still reads the columns and the field lengths of all the Partitions. This is now the largest cost.

Quality of 80 searches with a typo, first Place near the expected city: 71 with all the Rescue Indexes (2 requests failed), 63 with D118. The loss is mostly for a city name alone: 19 of 24, then 13 of 24.

## A selection for each region

D118 first selected Groups, and a Group has up to 115 regions. Now it selects regions, and a list of 10,650 cities gives the region of a city name with a typo. The 128 KB that the server read before their use pushed out useful pages, thus this read is no more there.

The world from the Bucket, on the computer of the developer, with 1 GB of memory and a Cache limit of 3 GB:

| Test | Before | After |
|---|---|---|
| 80 searches with a typo, first Place near the expected city | 63 (71 with all the regions) | 72 |
| 20 users, 30 text searches again and again, 12 to 15 s, second time | 34 with `200` | 162 with `200` |
| The median time of this test | 6.3 s | 0.4 s |

The first time of a search stays slow: up to 30 s here, because each read waits for the Bucket over the internet. Belgium with 200 MB gave the same 750 answers as before.

## The Router of the world

The Router alone, with the Tiles from the Bucket over the internet and a Cache limit of 3 GB.

- At first, one route in Paris stopped the server with 300 MB, one time in five. A download had up to three copies in memory. The link to the other zones read their full Tiles.
- After the corrections, this route used 195 MB at the most, and 8 of 8 tries were correct. A cold route from Paris to Berlin still stopped the server with 300 MB.
- With 512 MB, seven long routes did not stop it. The process used 365 MB at the most. After the download, Madrid to Istanbul took 1.2 s.
- With 512 MB, 1000 users did not stop it: 2,988 answers were `503`. The load says nothing about the speed, because nearly all the Tiles came over the internet.
- A long route with no Tile in the Cache gets `503` after 30 s (D117). The Tiles that arrived stay in the Cache, thus a later try gives the route. Paris to Shanghai gave no route in three tries.

## The Geocoder and the Router of the world together

The same conditions, with the final code. The searches are 30 different requests. The mixed load also has routes.

| Services | Memory limit | Largest memory of the process | 1000 users |
|---|---|---|---|
| Geocoder and Router | 1 GB | 521 MB | no stop, 2,898 answers `503` |
| Geocoder | 300 MB | 201 MB | no stop, 2,983 answers `503` |

- The first start of the Geocoder took 217 s, because its files came over the internet. A start with these files on the disk took 5 s.
- With 1 GB, 20 users got 111 correct answers in the second pass, with a median of 0.65 s. Six requests got no answer in 30 s.
- With 300 MB, 20 users got `503` for one third of the searches. This memory is safe, but it is not sufficient for a service.
- After the load with 1 GB, a cold route in Paris took 6.6 s, and the second one took 0.1 s.

## The world on a VM near the Bucket

A VM with 16 cores and a network disk of 580 MB/s, in the region of the Bucket. A new server with the Geocoder and the Router was ready after 50 to 66 s.

Four causes made the routes slow with 1 GB:

- Each request read all the Tiles around its places: about 150 MB for a route of 5 km.
- One access to a Tile read up to 8 MB of the disk, the read-ahead of this disk. The disk was full at 619 MB/s.
- The links to the other zones used 1.6 times more network than the Tiles. The metrics did not count these reads.
- The background read of the main roads used all the reads of the server. A user waited for it.

| Router alone, 1 GB | Before | After |
|---|---|---|
| 30 routes again and again, 20 users, in 12 s | 90 | 405 |
| Paris to Berlin, empty Cache | 23 s | 12 s |
| Madrid to Istanbul, empty Cache | `503`, then 14 s | 13 s |

The value "before" of the two long routes is the code with no read-ahead. The 97 routes of the comparison had the same bytes as the old code, except the requests that got no answer in time.

| Services | Memory limit | Largest memory of the process | 1000 users |
|---|---|---|---|
| Geocoder and Router | 1 GB | 636 MB | no stop |
| Router | 512 MB | 275 MB | no stop |
| Router | 300 MB | 175 MB | no stop, but no long route in two tries |

With the two Services, 1 GB and a Cache limit of 3 GB, 20 users got 472 repeated routes in 15 s, with a median of 0.13 s. For repeated searches and routes, the median was 0.21 s, and 5 % of the requests took more than 27 s.

## Not done

- Paris to Shanghai with an empty Cache: two tries of three to five gave `503`.
- The speed of different routes of the full world: each one reads some tens of MB from the Bucket.
- The Rescue Index and the libpostal model are still full copies on the disk, with no limit: about 7 GB for the world.
