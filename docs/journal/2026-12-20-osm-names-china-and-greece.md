# OSM names in autocomplete: China and Greece (2026-12-20)

## Summary

We built China and Greece again, with the License filter, and we measured the OSM names in autocomplete (D81). In China, the half names of the cities with a correct first answer go from 15.8 to 57.1 %. The half names of the towns go from 3.4 to 59.6 %. In Greece, the towns go from 55.0 to 59.1 %, and from 89.2 to 97.6 % in the first 10.

## Builds

The sources are the files of the Week 2026-W51.

| | Greece | China |
|---|---|---|
| Places | 2.1 million | 3.1 million |
| Artifact | 2.3 GB | 3.4 GB |
| Ingest | 45 s | 151 s |

The License filter refuses the only OA file of China, Wuhan (3,428 addresses), because it has no license text.

## Half names

Each text goes to the server before D81 and to the server with D81, on the same Artifact.

| Text (`tools/quality.py`) | Before, first | After, first | Before, first 10 | After, first 10 |
|---|---|---|---|---|
| China, city | 15.8 % | 57.1 % | 22.9 % | 57.9 % |
| China, town | 3.4 % | 59.6 % | 5.7 % | 73.8 % |
| China, village | 11.7 % | 17.7 % | 20.4 % | 30.0 % |
| Greece, city (54 texts) | 64.8 % | 75.9 % | 100.0 % | 100.0 % |
| Greece, town | 55.0 % | 59.1 % | 89.2 % | 97.6 % |
| Greece, village | 16.3 % | 17.1 % | 38.6 % | 41.3 % |

| Region | Texts | Gained | Lost |
|---|---|---|---|
| China (sample) | 10,470 | 1,250 | 9 |
| Greece | 10,133 | 26 | 2 |

The texts come from OSM, as the names. The test does not measure if OSM has all the names. The lost texts have another area with the same name or the same start. "Χώρ" gives Naxos first: its main town has the name "Χώρα".

## Latency

600 texts of autocomplete, one at a time, in ms.

| Region | Version | p50 | p95 | p99 |
|---|---|---|---|---|
| Greece | before | 3.9 | 22.9 | 45.5 |
| Greece | after | 3.9 | 26.2 | 47.2 |
| China | before | 2.1 | 13.0 | 25.3 |
| China | after | 2.0 | 12.0 | 22.5 |

## Remaining errors

1. China: the full local name of a city is correct first for 63.8 % of the texts, and the English name for 39.3 %. D81 does not change `/v1/search`.
2. The villages stay low in the two countries.
