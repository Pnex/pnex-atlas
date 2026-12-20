# The OSM towns that WOF does not have, in China (2026-12-20)

## Summary

The Build now makes a Place for each OSM town that WOF does not have (D86). China gets 9,374 towns. With its Chinese name, a new city is the first result in 97 % of the requests, not 26 %.

## Method

We compared the Artifacts `2026-W52` and `2026-W53` of China. We sent the OSM names of random towns to `/v1/search`. A result is correct if it is an area at less than 15 km from the OSM point. The table gives the part of the requests with a correct first result. The first column uses `2026-W52` and the server from before D86.

| Text | Before | After |
|---|---|---|
| New `city`, Chinese name | 26.0 % | 96.8 % |
| New `city`, English name | 5.2 % | 72.0 % |
| New `town`, Chinese name | 2.0 % | 80.0 % |
| New `town`, English name | 2.4 % | 50.0 % |
| Other `city`, Chinese name | 91.3 % | 91.2 % |
| Other `city`, English name | 76.8 % | 79.2 % |

The samples have 250 to 300 towns, and the two columns do not always have the same sample.

The test set of China has 2,500 other texts. With the new data only, 370 first results became correct, and 2 became incorrect.

## Faults that we corrected

1. Placeholder has only the WOF areas. It gave a small village for "Pengxi", before the county with 50,000 people or more. The server now adds the OSM towns to the areas of Placeholder.
2. The deduplication removed the city of Xinxiang, because an OSM county with the same English name is 13 km from it. An OSM town is now never a duplicate of a WOF area.

## Remaining limits

- Many Chinese towns have the same English name. The most populated one comes first, thus 9 of 250 other cities are no longer the first result.
- The new towns have no polygon. Their addresses keep the parents of WOF.
