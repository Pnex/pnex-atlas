# OSM cities that WOF does not have (2026-12-20)

## Summary

We counted the towns of OSM that the Build does not attach to a WOF area (D77). The problem is in China: 1,313 of 3,181 `city` nodes have no WOF area. India has a smaller problem. The other regions have almost none.

## Method

We used the code of D77 (`osm/names.rs`) on the place nodes of nine regions. A town is "not attached" if D77 finds no area for it. Germany and the Netherlands are not in this test: their OSM files are not on the disk.

## Results

| Region | `city`, not attached | `town`, not attached |
|---|---|---|
| China | 1,313 of 3,181 (41.3 %) | 8,247 of 32,325 (25.5 %) |
| India | 20 of 502 (4.0 %) | 985 of 4,219 (23.3 %) |
| Japan | 1 of 817 (0.1 %) | 37 of 745 (5.0 %) |
| Belgium | 0 of 15 | 27 of 358 (7.5 %) |
| Greece | 0 of 54 | 6 of 369 (1.6 %) |
| Texas | 0 of 54 | 2 of 433 (0.5 %) |
| Virginia | 0 of 34 | 0 of 136 |
| Delaware | 0 of 5 | 0 of 14 |
| Luxembourg | 0 of 1 | 0 of 15 |

Many of these towns have a WOF area with another name at less than 2 km: 1,142 of the 1,313 cities of China. In Belgium, 22 of the 27 towns are in WOF in another layer, for example Merksem.

Then we sent the OSM name to `/v1/search` on the server of China, for 400 towns of each group. The table gives the part with an area at less than 15 km in the first 10 results.

| China | Attached | Not attached |
|---|---|---|
| `city` | 94.8 % | 25.2 % |
| `town` | 92.8 % | 3.8 % |

## Limits

- We did not send the towns of India to a server.
- The files of China and India contain some towns of the countries around them, for example Birganj in Nepal.
