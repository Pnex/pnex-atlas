# Quality on Luxembourg and Greece

Date: 2026-12-14.

## Summary

These are the first countries after Belgium and France, and Greece is the first one with another alphabet. The addresses are correct for 99 % of the texts in the two countries. The Greek capitals, the accents and the Latin form of the names cause no error in our examples. The towns are the weak point of Greece: the names of WOF are often not the usual names.

## Data

| | Luxembourg | Greece |
|---|---|---|
| OSM file | 48 MB | 344 MB |
| OA addresses | 179,816 | 1,596,764 (696,225 lines have no house number) |
| Places | 396,379 | 2,093,346 |
| Time of the Build | 44 s | 161 s |

## Method

`cargo run --release -p ingest --example osm_texts` makes texts from the OSM nodes of any country: the towns with their local name and their English name, and the addresses. `tools/quality.py score` accepts an area that is 10 km or less from the node of the town. A text with a name that many towns have is an error if another town comes first.

`tools/quality.py` now keeps the letters of all the alphabets. It also accepts a `neighbourhood` for a city text, because WOF gives this layer to the villages of Luxembourg.

## Results

Correct first answers, in %. Luxembourg uses the OA texts of `quality.py`. Greece and Belgium use the texts of OSM.

| Texts | Luxembourg | Greece | Belgium |
|---|---|---|---|
| Addresses | 98.9 to 100 | 98.8 to 98.9 | 91.2 |
| Streets | 95.7 to 99.6 | not measured | not measured |
| Cities, local name | not measured | 96.3 | 100 |
| Towns, local name | not measured | 82.7 | 98.0 |
| Towns, English name | not measured | 87.0 | 1 text only |
| Villages, local name | not measured | 53.8 | 87.5 |

Pelias has 66.5 % of the same addresses of Belgium, and 97.2 % of the towns. All the texts of Luxembourg together have 96.2 %.

The OA file of Greece gives worse figures (87 to 91 % for the addresses). Its city is the official name of the municipality, for example "ΔΗΜΟΣ ΑΘΗΝΑΙΩΝ". Some of its numbers are the numbers of a parcel. No user writes these texts.

## Causes of the errors

1. **Same name.** Ten towns have the name "Νάουσα" or "Σκάλα". The text does not say which one.
2. **Unusual names in WOF.** "Σπήλι" is "Σπήλι Ρεθύμνης" in WOF. The response is then a bus line that has the word "Σπήλι".
3. **Names that libpostal does not know.** "Athina" gave venues. The rule D71 now gives Athens. The towns of Greece go from 82.1 to 82.7 %, and the villages from 51.9 to 53.8 %. The scores of Belgium change by 0.1 point at most, and the comparison with Pelias gives the same differences as before.
4. **Luxembourg.** The text "Luxembourg" gives the country, not the city. Some villages are not in the address, because their commune merged.

## A fault that we found

A download with an error gave an empty OA file, and `geo ingest` accepted it. It now stops with an error.
