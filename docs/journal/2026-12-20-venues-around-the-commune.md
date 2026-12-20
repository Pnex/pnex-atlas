# Venues around the commune (2026-12-20)

## Summary

This record continues `2026-12-13-venues-by-full-name.md`. The correction D78 gives 6 to 11 points more for a venue with its commune on Virginia, Texas and Belgium. The address texts do not change.

## Cause

We put the errors of Virginia in classes. The two largest classes were an address in place of the venue, and a venue with the same name in another place.

- The text has the city of the post office: "Burgess Creek, LEBANON". OSM has no city and no postcode for most of these venues. The parent is the county only.
- D63 needs the city in the names of the Admin areas of the venue, thus it found nothing.
- The response was then an address with a near name, for example "155 Burgess Ln, Lebanon".

## Correction

If D63 finds no venue in the commune, the search continues around the point of the commune. The name must be exact, and the nearest venue comes first.

## Radius

We compared the radius on Virginia. Texas and Belgium had no part in this choice.

| Radius | `{v}, {c}` | `{v} {c}` |
|---|---|---|
| No D78 | 77.3 % | 81.6 % |
| 6 km | 84.3 % | 83.8 % |
| 15 km | 88.2 % | 87.2 % |
| 25 km | 88.6 % | 87.8 % |

We keep 15 km. A larger radius gives 0.4 to 0.6 points more, with more risk of a venue of another commune.

## Scores

Share of texts with a correct first result.

| Region | `{v}, {c}` before | after | `{v} {c}` before | after | Texts gained | Texts lost |
|---|---|---|---|---|---|---|
| Virginia | 77.3 % | 88.2 % | 81.6 % | 87.2 % | 83 | 4 |
| Texas | 79.2 % | 86.6 % | 79.3 % | 85.8 % | 55 | 0 |
| Belgium | 82.6 % | 88.8 % | 81.0 % | 86.7 % | 67 | 1 |

The texts lost have a venue with the same name nearer to the point of the commune, for example "Rocky Run, Fairfax".

The first version also changed "First Baptist Church Camelot", because Camelot is a town. The step does not execute if the full text is the name of a venue.

## Latency

Texas, 795 venue texts, one request at a time. A Build executed at the same time.

| | p50 | p95 | p99 |
|---|---|---|---|
| Before | 4.5 ms | 13.1 ms | 26.0 ms |
| After | 6.0 ms | 17.7 ms | 30.2 ms |

## Next

- A venue with no commune in the text: many names are not unique, for example "Exxon" or "Dollar General". Without a focus point, the text does not say which one.
- The label of a venue shows the county, not the city of the post office.
