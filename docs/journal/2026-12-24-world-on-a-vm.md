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
