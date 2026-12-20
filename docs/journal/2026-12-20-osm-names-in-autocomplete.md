# OSM names in autocomplete (2026-12-20)

## Summary

`/v1/autocomplete` did not know the OSM names of the areas (D77). It now uses them (D81), with no new Build. In Japan, the half names of the towns with a correct first answer go from 7.9 to 88.9 %. The half names of the cities go from 73.2 to 95.2 %. The latency does not change.

## Two causes

1. The Index has only the names of WOF. The server now finds the areas with an OSM name that starts with the text, and it adds them to the query. This change alone gave 18.8 % for the towns of Japan.
2. WOF has no population for many of these towns. The museum "愛川町郷土資料館" came before the town "愛川町". The score now uses the population that D77 corrects, as `/v1/search` does.

## Japan

We built the Artifact `2026-W52-jp` from the sources of 2026-12-14: 24.4 million Places, 5.8 GB, 22 minutes. We compared the two versions of the server on this Artifact.

| Text (`tools/quality.py`) | Before, first | After, first | Before, first 10 | After, first 10 |
|---|---|---|---|---|
| City, first half | 73.2 % | 95.2 % | 75.2 % | 97.2 % |
| Town, first half | 7.9 % | 88.9 % | 28.7 % | 93.6 % |

These texts come from OSM, as the names. Thus the test measures if a name gives the correct place. It does not measure if OSM has all the names. A Japanese name has few characters, so many "half" names are the full name.

## Each text, before and after

| Region | Texts | Gained | Lost |
|---|---|---|---|
| Japan | 10,093 | 791 | 11 |
| Belgium | 15,575 | 17 | 2 |
| Virginia | 8,082 | 5 | 0 |

The lost texts are short, or they have another area with the same name. "いすみ" gives "Izumi" before "Isumi", because the search ignores the mark of "ず". "Lib" gives Libramont before Libin.

## Latency

600 texts of autocomplete, one at a time, in ms.

| Region | Version | p50 | p95 | p99 |
|---|---|---|---|---|
| Japan | before | 6.0 | 13.9 | 19.7 |
| Japan | after | 5.8 | 13.3 | 18.5 |
| Belgium | before | 2.8 | 8.6 | 17.1 |
| Belgium | after | 2.7 | 8.7 | 16.9 |

## Remaining errors

1. "Pru" gives Brussels first in Belgium. One of its OSM names probably starts with these letters. We did not find which one.
2. The half names of the villages of Belgium stay at 4.2 %. The text is often too short for a village.
3. China and Greece are not measured: they have no Artifact with the License filter.
