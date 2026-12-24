# 2026-12-24: the start of the server

The 19 regions of the journal `2026-12-24-world-online-and-read-from-s3.md`, on the same laptop and from the same private Bucket. The network gives different values at each test.

| Measure | Image 0.2.3 | D106 |
|---|---|---|
| Open port | 161 s | 0.3 s to 0.5 s |
| First search, empty Cache | 161 s | 19 s to 27 s |
| All the regions, empty Cache | 161 s | 72 s to 99 s |
| All the regions, full Cache | not measured | 1.6 s to 3.4 s |
| Known Places found | 19 of 22 | 19 of 22 |

The Router with the Zones 839 and 244 is ready after 75 s with an empty Cache, and after 0.1 s with a full Cache.

The causes of the slow start:

- The download of the libpostal model used one Range read at a time, before all the other work.
- The regions loaded one after the other.
- Each start read the Admin data and the files of `placeholder` from S3 again: 7.8 GB for the world.
- The merge of the `placeholder` databases took 5.6 s, and the server did it again at each step.
- The opening of an Index waited behind the large reads of the other regions, for 12 s.

For the world, the server reads about 51 GB before the last region is in service. This was not measured.
