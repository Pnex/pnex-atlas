# The world on a VM of 16 cores and 62 GB (2026-12-24)

The server read the 246 regions, the 61 Zones, the map and the relief from the Bucket. The VM was in the same Scaleway region: AMD EPYC 9555P, a disk with 400 MB/s to 480 MB/s, 5,460 random reads of 16 kB per second.

## Result

The world does not work correctly yet. All the regions go in service, but the process uses 44 GB of its own memory, and the searches are then too slow.

| Version | Port | First search | 246 regions | Own memory |
|---|---|---|---|---|
| 0.2.5 | 0.2 s | 35.7 s | never: too many open files | 2.4 GB at 10 regions |
| 0.2.5 with a high limit of open files | 0.3 s | 43.7 s | never: exit after 611 s, "database or disk is full" | 20.8 GB at 54 regions |
| With the three corrections | 0.9 s | 35.8 s | 421 s | 47 GB at most, then 44 GB |

The first search is the first answer with a Place for "Cape Town".

## Faults that the VM found

1. **Open files.** Docker starts a process with a limit of 1,024. The world had 3,290 open files. The server now asks for the largest limit that the system permits.
2. **SQLite.** A database of `sqlite3_deserialize` stops at 1 GB, and SQLite cannot give one block of more than 2 GB. The merged `placeholder` tokens of the world have 3.8 GB. The server now fills a usual in-memory database.
3. **Background copies.** They took the reads that the start needed. They now wait for the end of the start. No separate test measured the gain.
4. **A damaged Artifact.** `geo-2026-W52-au` has one file of 1.27 GB that does not have the `sha256` of its Manifest. The Bucket has the same bytes as GitHub, thus the damage is older than the publication. A check of the 308 Artifacts (258 GB) found no other one. `tools/release.py` now does this check before it makes a version public.

## Memory

The process keeps these data in its own memory. The libpostal model is not one of them: it is a memory map.

| Data of the 246 regions | On the disk |
|---|---|
| `placeholder` tokens | 3.8 GB |
| `placeholder` documents (5.3 million) | 2.2 GB |
| Admin polygons | 1.2 GB |
| Names of the areas | 0.3 GB |

After the load, 14 GB stayed for the page cache. The disk then read 430 MB/s to 475 MB/s for minutes with almost no progress. "Eiffel Tower" and "Cape Town" gave no answer in 25 s. "Damrak 1, Amsterdam" took 1.3 s, and one reverse took 7.5 s. The Router was not ready after 676 s.

## Not measured

- The quality per continent, the routes and the load: the server was too slow for these tests.
- The restart with a full Cache.
- The memory of each kind of data, and of the 492 Indexes.

## Second test: the areas on the disk (D107)

The server now writes the areas of all the regions into one SQLite file, and the requests read it. The same VM and the same Bucket gave these figures.

| Measure | Before | After |
|---|---|---|
| Own memory after a start | 44 GB | 0.22 GB |
| Own memory after 270 requests and 63 known places | not measured | 0.49 GB |
| First start, 246 regions, Index already on the disk | 421 s | 234 s to 307 s |
| Restart, empty page cache | not measured | 12.5 s |
| "Damrak 1, Amsterdam", data in the page cache | 1.3 s | 0.04 s |
| "Eiffel Tower", data in the page cache | no answer in 25 s | 0.09 s |

On 19 regions, 272 responses of the new version are the same as those of 0.2.5. The own memory after a start is 0.11 GB, against 2.4 GB for 0.2.5 (after 544 requests).

### Four causes of the slow searches

1. **Statistics.** Each of the 492 Indexes asked the 492 Indexes for the frequency of each word. The server now reads each value one time for each search, and it searches 16 Indexes at the same time.
2. **Read-ahead.** The VM reads 8 MB around each small read. One search read 1.2 GB. The server now asks for random reads, except for the `fast` files. With random reads for these files too, "par" did 152,000 reads and gave no answer in 30 s.
3. **Connections.** Each Artifact made its own client, with its own DNS request and TLS connection. The restart took 32 s, of which 20 s were for the network. With one client for the Bucket, it takes 12.5 s.
4. **Reads of the background copy.** It checks the `sha256` of each file. It now reads the file by Blocks of 1 MB.

### Searches after a restart, with an empty page cache

| Request | Time | Read on the disk |
|---|---|---|
| search "Eiffel Tower" (the first one) | 5.2 s | 715 MB |
| search "Colosseo, Roma" | 2.2 s | 851 MB |
| search "10 Downing Street, London" | 1.8 s | 272 MB |
| autocomplete "par" | 2.1 s | 893 MB |
| autocomplete "Eiffel T" | 1.0 s | 52 MB |
| reverse in Paris | 1.1 s | 25 MB |
| search "Colosseo, Roma" again | 0.13 s | 0 MB |

### Limit of the container memory

The limit includes the page cache. The background copy read 244 MB/s during the tests with 2 GB and 4 GB.

| Limit | Result |
|---|---|
| 512 MB | The server starts. No answer in 12 s for the two searches of the test. |
| 1 GB | 3 s to 11 s for each request, and no answer in 12 s for "Cape Town". |
| 2 GB | 1.7 s to 9 s for each request. |
| 4 GB | 1 s to 6 s the first time, and one request with no answer in 9 s. Then 0.02 s to 2.1 s. |

### Known places

The first result must be near the known position.

| Continent | Search | Reverse |
|---|---|---|
| Europe | 11 of 12 | 12 of 12 |
| North America | 9 of 10 | 10 of 10 |
| South America | 6 of 8 | 8 of 8 |
| Africa | 8 of 10 | 10 of 10 |

Asia and Oceania did not finish in the time of the test. Many incorrect results are a Place with the same name in another country: "Eiffel Tower" gives the one of Paradise, Nevada.

## Third test: the Router and the load

The Router had the 61 Zones, and the container had a limit of 58 GB. Three more changes came from this test.

| Change | Before | After |
|---|---|---|
| The reverse skips a Partition with no Place near the point | 49 requests/s | 440 to 482 requests/s |
| The join of the Zones reads only the edges, in the order of the file, with 16 threads | about 335 s | 147 s |
| Large reads for the `fieldnorm` files too | 2.5 searches/s | 4.2 searches/s |

The join occurs one time, at the first start. With the copy of the 105 GB, the first start of the Router took 486 s. A restart takes 1.5 s.

The 19 known routes are correct. Paris to Berlin took 1.2 s, and New York to Los Angeles took 1.4 s.

| Load, last measure of each route | Requests/s | Median | 95 % |
|---|---|---|---|
| route, 16 clients | 159 | 38 ms | 166 ms |
| reverse, 16 clients | 439 | 26 ms | 107 ms |
| search, 8 clients | 4.2 | 885 ms | 7.7 s |
| autocomplete, 8 clients | 3.6 | 652 ms | 10.5 s |
| search, 1 client | 3.5 | 153 ms | 1.0 s |

- Each request of the load has another text or another point. The disk is the limit: one search of the load made about 1,400 small reads or more, and the disk does 5,460 per second.
- The page cache was not full at the start of the load. The first 20 s gave 0.6 searches/s.
- The first load of the route test, before the changes, gave 371 requests/s with data already in the page cache.
- About 2 % of the routes gave an error. The points are random, and some of them have no road near. The errors were not examined one by one.

The own memory was 0.41 GB after the first searches, 0.74 GB after the searches and the reverse, and 1.6 GB after the routes. Without `clear_reserved_memory`, a load of routes gave 1.95 GB.

### Not measured

- Asia and Oceania in the list of known places.
- The memory of each part of Valhalla.
- A disk with more random reads per second, such as an NVMe disk.
