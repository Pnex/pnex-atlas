# Build and quality: France (2026-12-12)

## Summary

This record gives the time and the size of the first Build of France, and its first quality measure. The Build has 36.8 million Places. A test set of 6,477 texts with known answers gives 83.9 % of correct first results. The addresses are correct for 93 % to 96 % of the texts, the streets without a house number for only 67 % to 71 %. Four faults explain most of the errors. Each one has a measured cause and one planned correction.

## Build

| Item | Value |
|---|---|
| Machine | the laptop of `2026-12-03-ingest-benchmark-belgium.md`. Other cargo builds used it, so the times are for information only |
| OSM | `france-261211.osm.pbf`, 5.1 GB |
| OA | 106 files `fr/*/statewide`, 26,118,040 lines, 7.6 GiB. `fr/countrywide` is not used: it is from January and contains the same addresses |
| WOF | `admin-fr`, `postalcode-fr`, `importPlace` 85633147 |

| Step | Time | Peak memory | Output |
|---|---|---|---|
| `ingest_all` | 843 s | 28.4 GiB | 1.1 GiB, `odbl` 10,624,746 Places, `open` 26,222,941 Places |
| `index_places` | 1,693 s | 9.4 GiB | 10.1 GiB, `odbl` 3,596 MiB, `open` 6,719 MiB |
| Start of `serve` | 53 s | 1.2 GiB | |

The memory of the ingest is the limit for a larger region. The Node cache in memory is the first suspect (`ingestion.md` §7).

## Test set

- Source: the OA files. Each line gives `number`, `street`, `postcode`, `city` and a point.
- Sample: 1 line in 4,000 for France and 1 line in 1,300 for Belgium, with a CRC32 of the line. The CRC32 also gives the form of the text.
- An address is correct with the same number and street, 300 m or less from the point. A street is correct with the same name, in the same city or 1 km or less from the point. A city is correct with the same name, 15 km or less from the point.
- Tool: `tools/quality.py make <oa dir> <N>`, then `tools/quality.py score <base url> <file>`.
- No Oracle of France exists. The Oracle of Belgium tells if a fault comes from Pelias or from PNeX Pelias.

## Baseline

Share of texts with a correct first result, then with a correct result in the first 10.

| Form | France | Belgium, PNeX Pelias | Belgium, Oracle |
|---|---|---|---|
| `{n} {s}, {z} {c}` | 95.8 %, 96.2 % | 73.2 %, 73.4 % | 73.8 %, 73.9 % |
| `{n} {s} {c}` | 94.2 %, 95.5 % | 71.4 %, 72.7 % | 72.4 %, 73.7 % |
| `{n} {s}, {c}` | 94.7 %, 95.7 % | 71.5 %, 74.4 % | 72.2 %, 75.0 % |
| `{s} {n}, {c}` | 93.1 %, 94.2 % | 70.8 %, 72.6 % | 71.6 %, 73.3 % |
| `{s}, {c}` | 66.7 %, 67.9 % | 53.7 %, 55.9 % | 53.7 %, 55.9 % |
| `{s} {c}` | 68.9 %, 69.8 % | 50.8 %, 53.3 % | 50.8 %, 53.3 % |
| `{s}, {z} {c}` | 71.4 %, 72.5 % | 50.7 %, 52.3 % | 50.7 %, 52.3 % |
| `{c}` | 85.0 %, 92.2 % | 57.8 %, 76.0 % | 57.8 %, 76.0 % |
| all | 83.9 %, 85.7 % | 62.5 %, 66.4 % | 62.9 %, 66.8 % |

On Belgium, PNeX Pelias has the quality of the Oracle. Thus the faults of the search logic below come from Pelias. Do not compare France with Belgium: the causes of the lower Belgian score are not analysed here.

## Faults

### F1: streets that are not in the Index

- Fact: 260 of the 270 errors of `{s}, {c}` have no correct result in the first 10.
- Cause: the street import keeps the 8 `highway` classes of `pelias/polylines`. `unclassified`, `living_street` and `pedestrian` are not in the list. France has 571,901 named `unclassified` ways.
- Evidence: the test set has 2,391 street texts. For 1,699 of them (71.1 %), a way of the 8 classes has the name, 2 km or less from the point. `unclassified` adds 236 (9.9 %), `living_street` 24, `track` 9, `pedestrian` 7.
- 409 streets (17.1 %) are not a named way of OSM with the same spelling. OA has them.
- Planned correction: add `unclassified`, `living_street` and `pedestrian`.

### F2: the overseas communes have no Admin area

- Fact: none of the 218 overseas addresses has a `locality` or a `localadmin`. 99.9 % of the 6,259 other addresses have one. The score of the overseas texts is 32.6 %.
- Cause: this Build did not read all the WOF files. WOF keeps the overseas communes in other files: `re`, `gp`, `mq`, `gf`, `yt`, `pm`, `bl`, `mf`, `nc`, `pf`. The copies in `admin-fr` are not current, and the import drops them, as in Pelias.
- Planned correction: fetch these files. No change of the rules.

### F3: a city and an arrondissement with the same name

- Fact: "rue des Lilas, Brest" gives 5 streets of other communes before the street of Brest.
- Cause: `address_search_using_ids` accepts each Admin area with the name. Brest is a `locality`, a `localadmin`, a `county` and a `macrocounty`. All the streets get the same score.
- Evidence: the Oracle has the same fault on Belgium. "rue de la Station, Namur" gives Buisson Saint-Guibert, Tamines and Andenne, in the same order on the two servers.
- Planned correction: put the Places of the smallest Admin area first.

### F4: a canton before its commune

- Fact: "Olliergues" gives "Olliergues Canton" (`county`) before "Olliergues" (`locality`). `{c}` has 85.0 % of correct first results and 92.2 % in the first 10.
- Cause: the order of `pelias-sorting`. The share of this fault in the 7.2 points is not measured yet.

## Procedure of the corrections

1. One correction at a time, in the order F2, F1, F3, F4.
2. For each one: score before, change, score after, on the same texts.
3. On Belgium: the score must not decrease, and `tools/compare_text.py` gives the new differences with the Oracle.
4. Keep a correction only if the first result is better on France and not worse on Belgium.
