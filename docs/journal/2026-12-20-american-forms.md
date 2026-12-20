# Address forms of the USA (2026-12-20)

## Summary

The test sets did not have the usual address form of the USA: "123 Main St Apt 4, Austin, TX 78701". We measured 15 forms on Virginia and Texas. The addresses are correct for 97.7 to 99.9 % of the texts. The test found a fault on large towns: "Fairfax, VA" gave an address. The correction is D79.

## Test set

We read 2 new sets of OA addresses, with their postcodes. Each address gives three texts. The sets have 12,030 texts for Virginia and 9,712 for Texas. The unit of a text ("Apt 4", "#4", "Suite 200") is not a real unit of the address.

## Scores

Share of texts with a correct first result.

| Form | Virginia | Texas |
|---|---|---|
| `{n} {s}, {c}, {st} {z}` | 99.9 % | 99.7 % |
| `{n} {s}, {c}, {st}` | 99.6 % | 99.0 % |
| `{n} {s} {c} {st} {z}` | 99.3 % | 99.4 % |
| `{n} {s} {c} {st}` | 99.4 % | 99.6 % |
| `{n} {s}, {c}, {st} {z}, USA` | 99.6 % | 99.0 % |
| `{n} {s}, {c}, {full}` | 99.9 % | 99.7 % |
| `{n} {s} Apt 4, {c}, {st} {z}` | 99.6 % | 98.8 % |
| `{n} {s} #4, {c}, {st} {z}` | 99.3 % | 98.6 % |
| `{n} {s}, Suite 200, {c}, {st} {z}` | 99.5 % | 99.0 % |
| `{n} {s}, {z}` | 99.6 % | 99.3 % |
| `{n} {s}, {st} {z}` | 97.7 % | 98.5 % |
| `{s}, {c}, {st}` | 97.7 % | 95.7 % |

`{st}` is "VA" or "TX", and `{full}` is "Virginia" or "Texas".

## Fault on the towns

"Fairfax, VA", "Farmville, VA" and "Harlingen, TX" gave an address first.

1. Placeholder finds the areas by all their names. "Fairfax" is an old name of Culpeper. The area with more people came first.
2. The Rescue Index (D70) compares its Places with the first result only. "Culpeper" does not have the word "Fairfax", thus the addresses of Fairfax came first.

With D79, the areas that have all the words of the text come first.

| Region | Texts | Gained | Lost |
|---|---|---|---|
| Virginia | 20,112 | 27 | 0 |
| Texas | 16,412 | 6 | 0 |
| Belgium | 9,234 | 0 | 0 |

The first version also changed the order of the venues, and Belgium lost 3 texts. The rule is now for the Admin areas only.

## Cities

The test refuses a city more than 15 km from the OA point. Without this limit, the first result has the correct name for 98.7 % of the texts of Virginia and 97.0 % of Texas. Some of these results can be another town with the same name.

## Remaining errors

- "CHESTERFIELD" gives "Chesterfield Court House" first (17 texts).
- "CITY OF EL PASO" is the spelling of the OA file (34 texts).
- "1425 22ND AVE N #4": with a numbered street, libpostal puts the unit in the street.
- "4214 1/2 Marathon Boulevard": the parser reads "2" as the house number.
- "417 F ST, VA 24401", with no city: libpostal puts "va" in the street.
