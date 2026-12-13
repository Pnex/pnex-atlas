# Autocomplete of an address with the start of its commune (2026-12-13)

## Summary

This record continues `2026-12-13-venues-by-full-name.md`, with the same texts. For an address with the start of its commune, the correct first results go from 65.2 % to 90.0 % on Belgium. On France, they go from 85.4 % to 95.5 %. Two corrections do this: D65 searches around the commune, and D66 corrects the parse of the address.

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

- France: p50 3.1 ms, p95 19.1 ms, p99 33.0 ms. Belgium: p50 1.7 ms, p95 4.6 ms, p99 10.1 ms. One request at a time.
- The parity with the Oracle does not change. Same first label: `autocomplete` 199 of 200, `search` 196 of 200, `search/admin` 198 of 200.
- The autocomplete texts of this test are names with no commune after them, thus they do not measure D65.

## Next

- Belgium: 34 addresses with no commune are still wrong, for example in Libramont-Chevigny and in Malmedy. The cause is not analysed.
- "1 La Rocherie" with no comma gives no result: the Parser gives the street "1 La".
- The effect of D65 on a house number that does not exist is not measured.
- `{s}* @` on Belgium: 49.2 %, with 82.3 % in the first 10.
