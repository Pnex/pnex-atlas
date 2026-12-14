# Five geocoders on the same texts, and the Rescue Index

Date: 2026-12-14.

## Summary

We compared PNeX Pelias, Pelias, Tachyon, open-geocode and texspace on 20,352 texts of Belgium with known answers. Tachyon was the best on quality, speed and size. It finds 98 % of the texts with one typo, and Pelias and PNeX Pelias found 14 %. We added Tachyon to PNeX Pelias as the Rescue Index (D70). PNeX Pelias now finds 96 % of these texts, and 99 % of the correct texts.

## Method

- Data: `belgium-latest.osm.pbf` and the 4 BOSA files of OA, the same for PNeX Pelias, Tachyon and open-geocode. Pelias is the Oracle. `texspace` uses its own data files (week of the download), because it has no simple build.
- Texts: the sets of `tools/quality.py` (complete texts, texts that the user still types, venues, house numbers that do not exist). `tools/compare_engines.py typos` makes a set with one typo in the longest word of each text.
- An answer is correct when its point is near the true point and the house number is the same. The head of `tools/compare_engines.py` has the rules. They are the same for all the engines.
- 318 of these texts have a wrong point in the OA files (a point in Spain). The first table contains them for all the engines except Tachyon. The other tables do not contain them.
- Times: one request at a time, local disk, files in memory. The times of the first table come from a loaded machine. The times of the next tables come from one execution, with the machine on mains power.

## Result of the five engines

The table gives the correct first answers, in %. For the house numbers that do not exist, a low figure is better. It is the share of the answers with this number, 300 m or less from the point of the text.

| Texts | PNeX Pelias before | Pelias | Tachyon | open-geocode | texspace |
|---|---|---|---|---|---|
| Complete and correct | 94.6 | 71.8 | 98.8 | 96.9 | 87.3 |
| One typo | 13.7 | 14.5 | 97.7 | 92.8 | 76.9 |
| Venues, and texts not complete | 82.6 | 67.9 | 88.8 | 44.1 | 42.4 |
| House number that does not exist | 2.1 | 18.9 | 1.1 | 21.3 | 62.6 |
| Time p50 / p95, ms | 1.1 / 3.3 | 12.6 / 25 | 0.3 / 1.0 | 2.8 / 65 | 60 / 257 |
| Files, Belgium | 3.0 GB | 3.0 GiB | 83 MB | 284 MB | 136 MB |

- `texspace`: one text in eight. It also searches the files of the other countries. We did not have all these files, thus 2 to 3 % of the texts gave an error. These texts are not in the scores. Its figures are not fully comparable.
- open-geocode has its venues only in `/autocomplete`. The 44.1 % comes from a test on the other route, and we did not measure it again.
- Tachyon built Belgium in 37 s and open-geocode in 76 s. PNeX Pelias needs about 6 min.

## The Rescue Index in PNeX Pelias

The Rescue Index of Belgium has 125 MB, and its build takes 24 to 33 s.

| Texts | Before | With the Rescue Index | Tachyon |
|---|---|---|---|
| Complete and correct | 96.0 | 98.8 | 98.8 |
| One typo | 13.4 | 95.8 | 97.7 |
| Venues, and texts not complete | 83.4 | 85.8 | 88.8 |
| House number that does not exist | 2.1 | 2.2 | 1.1 |
| Time p50 / p95 of the correct texts, ms | 1.1 / 3.6 | 1.3 / 3.7 | 0.3 / 0.7 |
| Time p50 / p95 of the texts with a typo, ms | 1.3 / 5.8 | 2.0 / 7.8 | 0.5 / 1.2 |
| Correct texts with 16 users, requests per second | 4,587 | 4,273 | not measured |
| Texts with a typo with 16 users, requests per second | 3,644 | 2,457 | not measured |

`/v1/search/structured`, with the address and the city in two fields:

| Texts | Pelias | Before | With the Rescue Index |
|---|---|---|---|
| Correct | 54.0 | 55.4 | 99.3 |
| One typo | 0.0 | 0.0 | 97.2 |
| House number that does not exist | 12.6 | 0.7 | 1.0 |
| Time p50 / p95 of the correct texts, ms | 7.8 / 14.8 | 1.2 / 2.6 | 1.5 / 3.9 |

France has 36.8 million Places. The test uses one text in two. The Rescue Index has 721 MB, 7 % of the Index. Its build takes 175 s and 6.2 GB of memory. The France Index of this test does not have the source city.

| Texts | Before | With the Rescue Index |
|---|---|---|
| Complete and correct | 96.4 | 98.0 |
| One typo | 14.5 | 90.3 |
| Venues, and texts not complete | 82.6 | 84.8 |
| House number that does not exist | 1.0 | 1.0 |
| Time p50 / p95 of the correct texts, ms | 1.6 / 5.8 | 1.6 / 5.5 |
| Time p50 / p95 of the texts with a typo, ms | 1.8 / 34 | 4.0 / 34 |

On the Index with the same sources as the Oracle, `tools/compare_http.py` gives 334 of 364 same responses. Without the Rescue Index, it gives 340. In the six other requests, Pelias finds no Place, or an area in place of the address or the venue. For example, it answers "Petit Bruxelles" in Hainaut for the venue "atomium" in "Bruxelles".

## Where the time of a request goes

We measured each step of `/v1/search` in a copy of the code, before the last change of the Rescue Index. The table gives the share of the total time.

| Step | Correct texts | Texts with a typo |
|---|---|---|
| Pelias queries on the Index | 63 % | 37 % |
| Rescue Index | 16 % | 44 % |
| Features of the response | 11 % | 10 % |
| libpostal | 4 % | 2 % |
| Venue by its full name | 4 % | 6 % |
| Parameters and envelope | 3 % | 1 % |

Tachyon took only 0.6 ms of the 3.2 ms of the Rescue Index step, on average. The other part was the read and the comparison of up to 80 full documents. With 10 Places for each Partition in place of 40, the scores on Belgium are the same. The share of the typo step in the table is thus lower now.

## What we learned

- The town of the Source is important. WOF has no area for some communes (Uccle, Flémalle, Pajottegem), and Pelias drops the `city` of OA. The source city gives a correct town to these addresses.
- Tachyon is faster and smaller than our Index. A street has its house numbers inside it, and each group of areas is there one time. It cannot replace our Index: it does not give the Pelias results, filters and scores.

## Limits

- The addresses of the texts come from the same OA files as the data. The figures compare the engines. They do not give the quality on the texts of real users.
- The typos are artificial, with one for each text.
- We did not measure the Rescue Index of the planet.
- The sets have no real text of a user with more than one typo.
