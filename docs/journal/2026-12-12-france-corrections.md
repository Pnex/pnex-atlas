# Corrections of the France faults (2026-12-12)

## Summary

This record gives the measures of the corrections of the faults F1 to F4 of `2026-12-12-france-build-and-quality.md`. The texts and the rules of the score are the same. The correct first results go from 83.9 % to 88.3 % on France, and from 62.5 % to 64.8 % on Belgium. The overseas correction has a measure on a small Index only. A full Build with all the corrections is not measured yet.

## Scores

Share of texts with a correct first result. The corrections are cumulative.

| Step | Index of France | France, all | Belgium, all |
|---|---|---|---|
| Baseline | v1 | 83.9 % | 62.5 % |
| F3: commune before arrondissement (D56) | v1 | 84.4 % | 63.3 % |
| F4: commune before canton (D57) | v1 | 84.7 % | 63.3 % |
| F1: more road classes (D55), plus the overseas WOF files | v2 | 88.3 % | 64.8 % |

The Oracle of Belgium has 62.9 %. Each Belgian measure of F1 uses a new Index of Belgium with the same code.

| Form, France | Baseline | After F3, F4 and F1 |
|---|---|---|
| `{n} {s}, {z} {c}` | 95.8 % | 95.6 % |
| `{n} {s} {c}` | 94.2 % | 94.3 % |
| `{n} {s}, {c}` | 94.7 % | 95.0 % |
| `{s} {n}, {c}` | 93.1 % | 92.5 % |
| `{s}, {c}` | 66.7 % | 79.2 % |
| `{s} {c}` | 68.9 % | 78.9 % |
| `{s}, {z} {c}` | 71.4 % | 82.3 % |
| `{c}` | 85.0 % | 88.1 % |

Two address forms decrease: `{s} {n}, {c}` by 0.6 points and `{n} {s}, {z} {c}` by 0.2 points. The cause is not analysed.

## F1: streets

France has 1,863,565 streets in v2 and 1,488,190 in v1, 25 % more.

The cost is a larger difference with the Oracle on Belgium, from `tools/compare_text.py`:

| Set | Same first label before | Same first label after |
|---|---|---|
| `search` | 200 of 200 | 199 of 200 |
| `search/structured` | 189 of 190 | 189 of 190 |
| `search/admin` | 200 of 200 | 196 of 200 |
| `search/forms` | 298 of 300 | 294 of 300 |

Two of the new differences are worse: "Gastenhoek" and "Klein Hoogveld" give a street, and the Oracle gives the `locality`.

## F2: overseas

The planned correction of the first record was not sufficient. With the overseas WOF files, the 218 overseas addresses still have no commune, and their score is 27.5 %.

- Cause: these files give the communes as points. The polygons are in `admin-fr`, but WOF closed these records in 2018 and gave them no successor.
- Correction: `tools/wof_revive.py` (D58). Of 1,413 closed communes with a polygon, it keeps 128. All of them are overseas.
- Second cause: the `france` file of Geofabrik does not contain the overseas regions. The Build now reads 5 more files: Guadeloupe, Guyane, Martinique, Mayotte and Réunion.

Measure on a small Index: the overseas OA files and the OSM file of Réunion only, 218 texts.

| Form | Without D58 | With D58 |
|---|---|---|
| `{n} {s}, {z} {c}` | 18.2 % | 97.0 % |
| `{n} {s} {c}` | 39.3 % | 85.7 % |
| `{n} {s}, {c}` | 48.1 % | 85.2 % |
| `{s} {n}, {c}` | 42.9 % | 85.7 % |
| `{s}, {c}` | 4.5 % | 18.2 % |
| `{s} {c}` | 7.7 % | 23.1 % |
| `{s}, {z} {c}` | 14.3 % | 33.3 % |
| `{c}` | 45.5 % | 66.7 % |
| all | 28.9 % | 65.1 % |

This Index has fewer Places than France, thus the score of the full Index can be different.

## Next

- Measure the full Index of France with D58 and the 5 overseas OSM files.
- Find the cause of the decrease of `{s} {n}, {c}`.
