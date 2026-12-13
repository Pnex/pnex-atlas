# Autocomplete of an address with the start of its commune (2026-12-13)

## Summary

This record continues `2026-12-13-venues-by-full-name.md`, with the same texts. For an address with the start of its commune, the correct first results go from 65.2 % to 90.0 % on Belgium. On France, they go from 85.4 % to 95.5 %. Two corrections do this: D65 searches around the commune, and D66 corrects the parse of the address. A guard against the wrong numbers then takes 0.4 to 0.7 points. D67 puts the streets before the minor venues.

## Causes

| Errors before | Belgium | France |
|---|---|---|
| All | 276 of 793 | 117 of 801 |
| The address has no commune | 154 | 5 |
| No result, other cause | 95 | 49 |
| Correct, but not first | 19 | 22 |
| Other | 8 | 41 |

- Belgium: WOF has no polygon for many communes, thus the addresses do not have them as a parent. D59 corrected this for `/v1/search` only.
- France: the Parser does not use the comma. "10 La Duchenerie, Bains-s" gave the street "10 La".
- France: "3bis rue Victor Hugo" lost its number. Then the automatic filter removed the `address` layer, also for a text with no commune.

## Scores

Share of texts with a correct first result. The steps are cumulative.

| Step | `{n} {s}, {c}*`, Belgium | `{n} {s}, {c}*`, France | `{n} {s}* @`, France |
|---|---|---|---|
| Before | 65.2 % | 85.4 % | 91.2 % |
| D65 without the Brussels communes, D66 after the layer filter | 82.6 % | 88.6 % | 91.3 % |
| D65 and D66 | 90.0 % | 95.5 % | 95.2 % |

The communes of Brussels are `neighbourhood` records in WOF. The other forms do not change.

## Latency and parity

One request at a time. The last column has the guard and D67, see below.

| Country | p50 | p95 | p99 | p95 and p99 at the end |
|---|---|---|---|---|
| France | 3.1 ms | 19.1 ms | 33.0 ms | 21.6 ms, 38.7 ms |
| Belgium | 1.7 ms | 4.6 ms | 10.1 ms | 6.2 ms, 13.2 ms |

- The parity with the Oracle does not change. Same first label: `autocomplete` 199 of 200, `search` 196 of 200, `search/admin` 198 of 200.
- The autocomplete texts of this test are names with no commune after them, thus they do not measure D65.

## Wrong number

The texts of `tools/quality.py absent`, with the start of the commune. An address with this number is an address of another commune. The share must stay low.

| Step | Belgium | France |
|---|---|---|
| Before D65 | 5.0 % | 10.8 % |
| D65 and D66 | 10.2 % | 14.7 % |
| With the guard | 9.4 % | 11.4 % |

The guard is the rule of D59: if the commune has the street but not the number, only the Places with no commune stay. It costs 0.7 points of correct results on Belgium and 0.4 points on France. `{n} {s}, {c}*` is now 89.3 % and 95.1 %.

## Minor venues last (D67)

| Form | Belgium before | Belgium after | France before | France after |
|---|---|---|---|---|
| `{s}* @` | 49.2 % | 61.6 % | 75.0 % | 75.2 % |
| `{v}* @` | 85.5 % | 85.2 % | 82.1 % | 81.8 % |

Without the popularity limit, a simulation gives 64 % for the streets of Belgium. But then a small venue "Eiffel" can come before "Tour Eiffel".

The same first label as the Oracle goes from 199 to 190 of 200. In the new differences, a street, an address or a venue that starts with the text replaces a minor venue.

## Next

- Belgium: 34 addresses with no commune are still wrong, for example in Libramont-Chevigny and in Malmedy. The cause is not analysed.
- "1 La Rocherie" with no comma gives no result: the Parser gives the street "1 La".
- Wrong number on Belgium: 9.4 %, against 5.0 % before D65. The guard keeps the Places with no commune.
