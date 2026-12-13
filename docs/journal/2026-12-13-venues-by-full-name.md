# Venues by their full name (2026-12-13)

## Summary

This record continues `2026-12-12-names-of-small-communes.md`. `tools/quality.py` now has venue texts and autocomplete texts. The first measure gave 56 % to 62 % of correct first results for a venue with its commune on France. The correction D63 gives 87 % to 89 %. The address texts do not change. A fault in the order of the clauses made some queries slow, and its correction makes autocomplete faster.

## Test set

- Tool: `tools/quality.py more <base url> set.jsonl` makes one text from each address of the first test set.
- The venue is the nearest one to the address. Its name comes from `/v1/reverse`, and its commune comes from OA.
- A venue is correct with the same name, in the same commune or 1 km or less from its point.
- In a form, `*` cuts the last word in half, and `@` gives a focus point near the address.
- The set has 6,402 texts for France and 6,062 for Belgium.
- Limit: many names are not unique, for example "Cimetière" or "Mairie". A bus stop can also have the name of its street. A score of 100 % is not possible.

## Baseline

Share of texts with a correct first result, then with a correct result in the first 10.

| Form | France | Belgium, PNeX Pelias | Belgium, Oracle |
|---|---|---|---|
| `{v}, {c}` | 62.3 %, 68.1 % | 58.5 %, 67.8 % | 59.0 %, 71.1 % |
| `{v} {c}` | 56.0 %, 62.6 % | 55.5 %, 68.3 % | 56.6 %, 69.1 % |
| `{v} @` | 47.3 %, 61.2 % | 62.4 %, 77.3 % | 62.9 %, 77.7 % |
| `{v}* @` | 81.4 %, 95.2 % | 84.8 %, 94.1 % | 84.6 %, 94.1 % |
| `{n} {s}* @` | 91.2 %, 91.8 % | 98.1 %, 98.5 % | 98.2 %, 98.5 % |
| `{n} {s}, {c}*` | 85.4 %, 88.1 % | 65.2 %, 67.6 % | 64.6 %, 67.3 % |
| `{s}* @` | 75.0 %, 79.0 % | 49.2 %, 82.3 % | 49.2 %, 82.3 % |
| `{c}*` | 46.2 %, 77.1 % | 45.3 %, 51.8 % | 34.1 %, 49.6 % |

The server of France needs `LIBPOSTAL_DATA`. Without it, the server starts, uses the Parser only, and gives 84.5 % on the address texts in place of 95.3 %.

## Cause

- libpostal reads the name of a venue as a street. "Pont du Moulin, Cohennoz" gave the commune only.
- A street that contains the name came first. "Montgomery, Bernières-sur-Mer" gave "Rue du Maréchal Montgomery".
- The Parser reads a part of the name as a commune. "École maternelle Jean Macé" gave a school in another commune.
- The Oracle has the same faults.

## Scores after D63

| Form | France before | France after | Belgium before | Belgium after |
|---|---|---|---|---|
| `{v}, {c}` | 62.3 % | 86.6 % | 58.5 % | 80.2 % |
| `{v} {c}` | 56.0 % | 89.2 % | 55.5 % | 80.1 % |
| `{v} @` | 47.3 % | 74.0 % | 62.4 % | 88.2 % |
| Address texts, all | 95.3 % | 95.3 % | 89.4 % | 89.4 % |
| Wrong number | 2.3 % | 2.3 % | not measured | 6.6 % |

On the 6,477 address texts of France, no text is gained and no text is lost.

Three rules are necessary:

- The words of the Admin areas add nothing to the score. With them, "Gare du Nord" gave Denain, in the department "Nord", before Paris.
- The commune with the exact name comes first. This rule gives 1.2 points on the texts with a commune.
- An Admin area with the full text as its name stays first. Without this rule, the bus stop "Gastenhoek" came before the `locality`.

## Latency

France, one request at a time.

| Texts | p50 | p95 | p99 | Maximum |
|---|---|---|---|---|
| Addresses, before | 1.5 ms | 5.7 ms | 28 ms | 218 ms |
| Addresses, after | 1.3 ms | 5.1 ms | 30 ms | 218 ms |
| Venues, before | 5.6 ms | 52 ms | 97 ms | 181 ms |
| Venues, after | 7.0 ms | 56 ms | 103 ms | 187 ms |
| Autocomplete, before | 3.1 ms | 18.5 ms | 50 ms | 107 ms |
| Autocomplete, after | 3.0 ms | 18.4 ms | 36 ms | 91 ms |

The first version of D63 had a p95 of 100 ms on the venues. `MinShould` starts from the word with the lowest document frequency. In a clause with no score, it did not read the frequencies and started from the first word. Autocomplete had the same fault.

## Parity with the Oracle

Same first label: `search` 196 of 200, `search/structured` 190 of 190, `autocomplete` 200 of 200, `search/admin` 198 of 200, `search/forms` 288 of 300. The new differences of `search` and of `search/admin` give a venue with the full name of the text first.

## Postcode rule of D59

The rule "the same postcode" read a field that does not exist, thus it was never true. The correction changes none of the 12,591 address texts: the next step of D59 already searches with the postcode.

## Hyphen at the end of an autocomplete text

44 texts `{c}*` on France and 21 on Belgium gave no result, for example "Presles-" and "Saint-". The Oracle has the same fault. With D64, they give results.

| Form | France before | France after | Belgium before | Belgium after |
|---|---|---|---|---|
| `{c}*` | 46.2 % | 47.5 % | 45.3 % | 45.8 % |
| `{v}* @` | 81.4 % | 82.1 % | 84.8 % | 85.5 % |

The other forms do not change. The same first label as the Oracle goes from 200 to 199 of 200.

## Next

- `{c}*`: 46.2 % on France. Of the 454 errors, 289 give another `locality` first. Many of them have the same start: "Len" gives "Lens", and the test wants "Lent". This is a limit of the test.
- `{n} {s}, {c}*` on Belgium: 65.2 %, against 85.4 % on France.
- `{s}* @` on Belgium: 49.2 %, with 82.3 % in the first 10.
- "Gare de Lyon Part-Dieu": the station has the name "Lyon Part-Dieu" in OSM, thus D63 does not find it.
