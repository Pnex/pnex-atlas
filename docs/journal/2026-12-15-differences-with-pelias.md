# Differences with Pelias on the first result

Date: 2026-12-15.

## Summary

We read each text whose first label is not the one of Pelias: 46 texts of 790 on Belgium. One was a fault of our code, and it is corrected. In most of the others, our response has the name of the text and Pelias does not, or the two responses are equal in value.

## Method

`tools/compare_text.py <route> 200 show` gives the first three results of the two servers. Claude read them, and no person has checked the classes. No source gives the correct answer for these texts, thus the classes below are a judgement.

## Result

| Route | Different | Main reason |
|---|---|---|
| `search/admin` | 19 of 200 | The text is the name of a hamlet. We give the hamlet. Pelias gives a street or a venue (D71, D77) |
| `autocomplete` | 21 of 200 | A number and the start of a street, for example "31 Av". We give addresses. Pelias often gives nothing (D65 to D67, D70) |
| `search` | 5 of 200 | A venue with the full name of the text (D63), or an address that Pelias does not find |
| `search/structured` | 1 of 190 | "Heerbaan, Dorent": the point of the street is outside the polygon of Dorent in our Build |

## The fault

"Boechout" gave a hamlet near Brussels, not the commune of Antwerp. WOF has the Wikidata id of the commune on the hamlet, 30 km away, and D77 gave the OSM population to this hamlet. An area with a common name 10 km or less from the town now comes before a far area with the id. "Sint-Gillis" also gives the commune of Brussels first again.

The scores of the four Belgian test sets do not change. `search/admin` has the same first label for 182 of 200 texts, not 181.

## What stays open

- "Gastenhoek" and "Klein Hoogveld" are hamlets and streets. libpostal reads a street, thus the hamlet is not in our response. Pelias gives the hamlet first.
- "Heerbaan" in Dorent: find why the point of the street is not the one of the Oracle. The search route finds the street, but with the commune Erpe-Mere. The structured route gives the commune only.
