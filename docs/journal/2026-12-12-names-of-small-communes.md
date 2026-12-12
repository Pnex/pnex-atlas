# The names of small communes (2026-12-12)

## Summary

This record continues `2026-12-12-search-around-the-commune.md`. "Ixelles", "Schaerbeek" and "Ukkel" gave shops and not the commune. Placeholder did not have these names. The correction D62 keeps them. On Belgium, the correct first results go from 88.5 % to 89.1 %. On France, they stay at 95.3 %.

## Cause

- WOF has the names. "Elsene" has the French variant "Ixelles".
- Placeholder drops all the translated names of a record that has a name in Volapük and a population below 2,000. The aim is to drop the names of machine translations.
- "Elsene" has no population in WOF. Pelias reads it as 0, thus it drops "Ixelles".
- The Oracle has the same fault.

## Measure

| Set | Before | After |
|---|---|---|
| Belgium, all | 88.5 % | 89.1 % |
| Belgium, `{s} {c}` | 91.1 % | 93.1 % |
| Belgium, wrong number | 6.9 % | 6.5 % |

On Belgium, 39 texts are gained and 2 are lost. The test counts "Ixelles" as an error, because the response has the name "Elsene". Thus `{c}` stays at 57.8 %.

On France, 3 texts are gained and 2 are lost. "Saint-Côme" now gives "Saint-Côme-et-Maruéjols" first, and "Cambounès" gives "Cambous".

The parity with the Oracle does not change: the number of same first labels is the same as in the previous record for the 5 sets.

## Rejected change

For a street text, the D61 step can give an address when OSM has the street near the commune. The test: the street with no commune first, then the address. On Belgium, 3 texts are gained and 14 are lost. The order does not change.

## Merged communes

WOF does not have the new name of many merged communes.

| Country | Texts with an unknown commune | Errors in these texts | All the errors |
|---|---|---|---|
| France | 152 of 6,477 | 51 | 306 |
| Belgium | 235 of 6,114 | 88 | 705 |

The errors are the ones before D62. The source of these communes is an open choice (`ingestion.md` §7).
