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

## Not done

- The world with this memory.
- A Cache limit that is smaller than the open columns of the Index. On the VM, the world with 5 GiB gave only `503`: the open columns keep their Blocks.
