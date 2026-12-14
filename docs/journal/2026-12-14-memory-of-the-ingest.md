# Memory of the ingest

Date: 2026-12-14.

## Summary

The ingest of France used 28.4 GiB, thus a larger region was not possible on this machine. It now uses 10.4 GiB. Two causes explained most of the memory: the copies of the OSM Nodes, and the row groups that waited for the compression. The Places tables are the same, byte for byte.

## Causes and corrections

1. **OSM Nodes.** The reader kept the positions of the Nodes in 32 bytes, in many lists, and then copied them into one list. It also kept all the ways of the file. The Node cache now has 16 bytes per Node. The cores write to it directly. The reader gives the Places block by block.
2. **Compression.** The writer started a task for each full row group, with no limit. The compression at zstd 19 is slow, thus the groups filled the memory. The writer now has a limit of 8 row groups and 4 batches for each Partition, on 16 cores.

## Measures

The other programs of the machine were in use, so the times are for information only.

| Region | Measure | Before | Node cache | Node cache and limits |
|---|---|---|---|---|
| France | Peak memory of `geo ingest` | 28.4 GiB | 21.0 GiB | 10.4 GiB |
| France | Time | 843 s | 788 s | 922 s |
| France | Peak memory of the OSM reader alone | 13.9 GiB | 2.1 GiB | not measured |
| Belgium | Peak memory of `geo ingest` | 11.1 GiB | 8.8 GiB | 7.5 to 9.0 GiB |
| Belgium | Time | 174 s | 156 s | 156 to 198 s |

## What stays

On Belgium, the program used 4.3 GB at most, and the process had 6.1 GB at that time. The C allocator keeps the difference. The allocator `mimalloc` gave no gain (8.8 GiB, 180 s). The limit of two arenas in glibc made the ingest much slower, so we stopped that test.
