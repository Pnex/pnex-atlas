# Europe online

Date: 2026-12-23. The workflow `region.yml` published the two Artifacts of 44 regions of Europe for the Week `2026-W52`. With the 6 regions that were already public, the 50 regions of Europe in `regions.json` are public.

## Build

- The largest Builds were the United Kingdom (102 min) and Italy (91 min). At most 8 regions had a Build at the same time.
- 7 of the 42 regions of the large group had no route to Geofabrik at first. The workflow `retry.yml` did not start them again, because Cyprus had a different error. It now starts them again if one region or more had no route.
- The OA file of Cyprus has 80,934 lines and no house number. Cyprus now has no OA source, and its addresses come from OSM.

## Test with the public image 0.2.3

One server for each country read the public Artifacts by the name of the region. The test asked for 4 known places and one route in each country. A place passed if the first result was near the known point (0.3 to 1.5 km).

| Country | Places | Route |
|---|---|---|
| Belgium | 4 of 4 | Brussels to Antwerp, 47 km |
| Portugal | 4 of 4 | Lisbon to Porto, 315 km |
| Greece | 4 of 4 | Athens to Thessaloniki, 503 km |
| Czechia | 4 of 4 | Prague to Brno, 207 km |
| Poland | 4 of 4 | Warsaw to Krakow, 295 km |
| Cyprus | 3 of 4 | Nicosia to Limassol, 85 km |

- The place that did not pass is the airport of Larnaca. The server found it at 1.7 km from the known point, and the limit was 1.5 km.
- Just after the start, the first search of Belgium took 7.7 s.
- This test is small. It does not give the quality of the addresses in a country. The other regions had no test.
