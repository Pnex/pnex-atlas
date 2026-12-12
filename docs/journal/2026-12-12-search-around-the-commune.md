# Search around the commune, and the final Index of France (2026-12-12)

## Summary

This record continues `2026-12-12-france-corrections.md`. The correct first results go from 90.0 % to 95.3 % on France, and from 67.4 % to 88.5 % on Belgium. The Oracle of Belgium has 67.2 %. One cause explains most of the Belgian errors: the commune has no polygon in WOF, thus its addresses do not have it as a parent.

## Index of France, v3

v3 has the corrections D55 and D58 and the 5 overseas OSM files.

| Step | Time | Output |
|---|---|---|
| `ingest_all` | about 20 min | `odbl` 11,283,456 Places, `open` 26,226,715 Places |
| `index_places` | 1,774 s | `odbl` 3,790 MiB, `open` 6,734 MiB |

Other builds used the machine.

## The decrease of v2

`{s} {n}, {c}` went from 93.1 % to 92.5 % in v2. The cause is the overseas WOF files, which give the communes as points. The search knows the commune, finds no address in it, and gives the commune only. Before, it did not know the commune and found the address with the text.

Evidence: three small overseas Indexes with the same addresses, 218 texts, correct first results.

| Form | No overseas WOF file | Points (v2) | Polygons (D58) |
|---|---|---|---|
| `{s} {n}, {c}` (28) | 20 | 13 | 24 |
| `{n} {s}, {z} {c}` (33) | 9 | 6 | 32 |
| all (218) | 78 | 61 | 142 |

v3 has the polygons. The same form has 94.1 %, before the corrections below.

## Changes of the test

- `tools/quality.py` accepts one language of a street with two languages: "Place du Conseil - Raadsplein". All the scores of this record use this rule, thus the Belgian baseline is 67.4 % and not 64.8 %.
- `tools/quality.py absent` makes texts with a house number that the street of the city does not have. An address with this number is an address of another commune. The share must stay low.
- For a street text, an address of the street is a correct answer. This rule did not change.

## Scores

Correct first results. The corrections are cumulative. The Belgian Index does not have D55.

| Step | France | Belgium | Wrong number, France | Wrong number, Belgium |
|---|---|---|---|---|
| Baseline | 90.0 % | 67.4 % | 2.0 % | 4.8 % |
| D59: around the commune | 91.1 % | 84.8 % | 2.8 % | 7.2 % |
| D60: the comma | 91.2 % | 84.9 % | 2.4 % | 6.9 % |
| D61: an address of the street | 95.3 % | 88.5 % | 2.4 % | 6.9 % |

| Form | France before | France after | Belgium before | Belgium after |
|---|---|---|---|---|
| `{n} {s}, {z} {c}` | 98.6 % | 99.3 % | 73.2 % | 97.9 % |
| `{n} {s} {c}` | 95.8 % | 97.9 % | 72.0 % | 92.6 % |
| `{n} {s}, {c}` | 96.3 % | 98.0 % | 72.7 % | 91.9 % |
| `{s} {n}, {c}` | 94.1 % | 96.3 % | 71.2 % | 92.6 % |
| `{s}, {c}` | 80.9 % | 92.7 % | 65.6 % | 91.5 % |
| `{s} {c}` | 81.1 % | 93.4 % | 63.9 % | 91.1 % |
| `{s}, {z} {c}` | 84.0 % | 95.4 % | 63.0 % | 94.0 % |
| `{c}` | 89.0 % | 89.0 % | 57.8 % | 57.8 % |

The overseas texts go from 78.9 % to 91.3 %.

- Radius of D59, on Belgium and before the new street rule: 3 km gives 75.1 % of correct results and 6.1 % of wrong numbers. 6 km gives 77.6 % and 7.0 %. 12 km gives 78.4 % and 8.6 %. The choice is 6 km.
- D60 loses 10 texts on France for 18 gained. It loses 14 texts on Belgium for 20 gained. Many of them have a commune with a new name that WOF does not have, for example "Lamballe-Armor".
- Most of the new wrong numbers of the sample are on a street that continues in the next commune. "Avenue de la Toison d'Or" is in Saint-Gilles and in Ixelles.

## Latency

One text in 7 of the test set, one request at a time.

| Index | p50 | p95 | p99 | Maximum |
|---|---|---|---|---|
| France, before | 2.2 ms | 11.2 ms | 139 ms | 795 ms |
| France, after | 2.1 ms | 8.3 ms | 49 ms | 311 ms |
| Belgium, before | 1.9 ms | 14.5 ms | 32 ms | 135 ms |
| Belgium, D59 and D60 | 1.3 ms | 4.0 ms | 14 ms | 41 ms |

The `search_pelias_parser` query is the slow step. D59 and D60 find a result before it.

## Parity with the Oracle

Same first label, from `tools/compare_text.py`: `search` 199 of 200, `search/structured` 190 of 190, `autocomplete` 200 of 200, `search/admin` 200 of 200, `search/forms` 292 of 300.

## Next

- `{c}` on Belgium: 57.8 %. A part of the errors is the test: "Gent" gives "Ghent" first.
- Communes with a new name that WOF does not have.
- The slow texts with no street that libpostal knows, for example "Zone Industrielle Saint Christophe".
