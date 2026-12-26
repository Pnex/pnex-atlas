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

## Not done

- The world with this memory.
- The Rescue Index and the libpostal model are still full copies on the disk, with no limit: about 7 GB for the world. The areas of the world now come by small parts, but only a test with a small database checked this.
