# Quality on the Netherlands

Date: 2026-12-14.

## Summary

98.9 % of the texts with an address, a street or a city have a correct first answer, with no change to the code. One usual form did not work: the postcode with the house number, for example "1012JS 1". Its share went from 2 % or less to 99 % (D75).

## Data

| | Netherlands |
|---|---|
| OSM file | 1.6 GB |
| OA addresses | 9,935,156 |
| Places | 21,430,149 |
| Ingest | 288 s |
| Index and Artifact | 539 s |
| Size of the Artifact | 6.8 GB |

The cities come from the table `NLD.tsv` of Pelias (D72). The laptop was on battery or asleep for a part of the Build, thus the times are not a benchmark.

## Results

| Text | Texts | First | In the first 10 |
|---|---|---|---|
| Address (4 forms) | 2,514 | 99.5 to 100 % | 100 % |
| Street and city (3 forms) | 1,868 | 99.8 to 100 % | 99.8 to 100 % |
| City | 651 | 92.8 % | 94.2 % |
| All | 5,033 | 98.9 % | 99.2 % |
| Venue and city (2 forms) | 1,314 | 81.1 to 82.8 % | 81.6 to 83.4 % |
| Address, last word cut | 1,287 | 98.7 to 99.2 % | 99.9 to 100 % |
| Street, last word cut | 581 | 55.8 % | 89.5 % |
| City, last word cut | 624 | 67.5 % | 76.9 % |

Postcode and number, on 400 addresses. The share is the same for `/v1/search` and `/v1/autocomplete` after D75. We did not measure autocomplete before it.

| Text | Before, first | D75, first | D75, first 10 |
|---|---|---|---|
| "1012JS 1" | 1.8 % | 99.0 % | 100 % |
| "1012 JS 1" | 0.0 % | 99.0 % | 100 % |
| "1012JS, 1" | 0.0 % | 99.0 % | 100 % |
| "1, 1012JS" | 1.8 % | 99.0 % | 100 % |
| "1012JS 1 Amsterdam" | 0.5 % | 99.0 % | 100 % |

## Remaining errors

1. Some cities of OA have the province in their name: "Haren Gn", "Elst Ut". The answer is the correct city, but the tool counts an error.
2. Many venues of OSM have the name of their street, for example the bus stops. The answer is then the street.
3. "Dr Schaepmanstraat" and "Doctor Schaepmanstraat" are the same street. OA and OSM write it differently, and the response has the two.
4. If the postcode does not have the number, the response is not useful: "1012 JS 99999" gives "J.S. Bachstraat".
