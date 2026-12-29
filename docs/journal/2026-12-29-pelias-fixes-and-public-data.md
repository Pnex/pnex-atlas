# The Pelias fixes and the public data (2026-12-29)

This test checks that the fixes of `2026-12-29-pelias-bugs-results.md` can go into a new Build of the world. The fixes change the ingest, the Index and the query. Thus an old server must read the new data, and a new server must read the old data.

## Method

- **New data**: `geo ingest` and `geo index` of main (commit `679bac5`), Week `2026-W52`, on this computer. The regions are `lu` (sources of W51) and `mk` (sources of today, with Cyrillic).
- **Old data**: the public Artifacts `geo-2027-W03-lu` and `geo-2027-W03-mk`.
- **Servers**: `geo run` of main and of the tag `v0.2.27`.
- **Queries**: 26 for `lu`, 32 for `mk` (search, autocomplete, reverse, structured). The `mk` list has words with Latin and Cyrillic letters, for example "Cкопје" with a Latin "C".
- **Comparison**: the label and the confidence of the first 10 results.

## Results

| Server | Comparison | `lu` | `mk` |
|---|---|---|---|
| main | new data, old data | 26 of 26 same | 32 of 32 same |
| 0.2.27 | new data, old data | 26 of 26 same | 32 of 32 same |
| old data | main, 0.2.27 | 25 of 26 same | 22 of 32 same |

Thus the data does not change the results, with each server. Each difference comes from the server:
- **Homoglyphs**: "Cкопје" and "Oхрид" give no result with 0.2.27. Main gives Skopje and Ohrid.
- **Coarse reverse**: main gives the confidence 1, and 0.2.27 gives 0.5 or 0.6 (D147).
- **Source city**: with main, a venue with no WOF locality shows the city of OSM, for example "Битола, Bitola, TL". The OSM spelling stays, for example "Cкoпje" with Latin letters.
- **Order**: one change of order in "Аеродром Скопје".

## Size of the Artifacts

`tools/release.py` stops if an Artifact is more than 10 % smaller than the last public one (D84). The libpostal model is not part of the comparison.

| Region | Public W03 | New | Ratio |
|---|---|---|---|
| `lu` | 82,984,960 | 82,809,558 | 0.998 |
| `mk` | 20,781,056 | 20,543,658 | 0.989 |

The local `geo ingest` of `lu` compared its Places with W51, and it did not stop.

## Limits

The `lu` sources are from W51, so they are older than the sources of W03. The test does not use the Router or the Basemap. The synonyms of `custom_street` did not occur in these queries.
