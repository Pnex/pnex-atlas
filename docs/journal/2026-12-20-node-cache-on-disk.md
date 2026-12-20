# Node cache on the disk (2026-12-20)

## Summary

The Node cache is now in two files with `mmap` (D80). It keeps 16 bytes for each used Node. The Places tables are the same, byte for byte. The street reader is 1 % slower on Belgium, and 2 to 8 % slower on France.

## Same output

We executed the ingest of Virginia and Belgium again. The files `odbl.parquet`, `open.parquet` and `ATTRIBUTION.md` are the same as the files of the last version.

## Time of the street reader

The program `osm_streets` reads the PBF and uses the Node cache. The table gives the time of each execution. The other programs of the machine were in use.

| Region | Before | After |
|---|---|---|
| Belgium | 4.93 s, 4.82 s | 4.98 s, 4.87 s |
| France (mainland) | 156.0 s, 156.7 s | 159.6 s, 167.7 s |

## Memory

The peak memory of the street reader did not change: 0.43 GB on Belgium and 2.0 GB on France. The machine had free memory, thus the system kept the pages of the files. The gain comes only when the memory is full, because the system can then move these pages to the disk.

## Not measured

We did not execute an ingest with a full memory, and we did not read the planet.
