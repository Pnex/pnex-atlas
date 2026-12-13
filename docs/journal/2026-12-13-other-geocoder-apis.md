# The HTTP APIs of the other open source geocoders

This page compares the HTTP interfaces of the geocoders that can replace Pelias, or that Pelias can replace. The sources are the repositories on GitHub and one request of each type to the public servers.

## Geocoders

| Geocoder | Stars | Last change | Interface |
|---|---|---|---|
| Nominatim | 4,592 | 2026-12-13 | its own, copied by other projects |
| Photon | 3,267 | 2026-12-07 | its own, near GeocodeJSON |
| Headway | 3,024 | 2026-12-12 | a map application, not read |
| Gisgraphy | 390 | 2023-12-27 | not read |
| Addok | 388 | 2025-12-23 | its own, near GeocodeJSON, used by the French BAN |
| Airmail | 386 | 2025-08-08 | not read |
| Cairn | not read | not read | `/v1/place` as Pelias, Rust and tantivy |

Cairn is near to our design: one Rust binary and flat files. Its site says that it is alpha. The site gives speed figures. We did not check them.

The repository `hove-io/mimirsbrunn` does not exist now.

## HTTP behaviour

| | Pelias | Nominatim | Photon | Addok |
|---|---|---|---|---|
| Text | `text` | `q` | `q` | `q` |
| Number of results | `size`, 10 | `limit`, 10 | `limit`, 15 | `limit`, 5 |
| Focus | `focus.point.*` | `viewbox` | `lat`, `lon`, `zoom` | `lat`, `lon` |
| Autocomplete | own route | none | same route | same route |
| Output | GeoJSON | JSON list, GeoJSON, GeocodeJSON, XML | GeoJSON | GeoJSON |
| Unknown parameter | warning | ignored | error 400 | ignored |
| No result in reverse | empty list | `{"error": …}` with 200 | empty list | empty list |
| Error body | `geocoding.errors` | `{"error": {"code", "message"}}` | `{"message"}` | `{"title", "description"}` |

`geopy` has a client for the four APIs. `leaflet-control-geocoder` has one for Pelias, Nominatim and Photon.

## Autocomplete or search for one route

Photon and Addok have one route for two uses. We measured the first result on 2,400 Belgian texts, full and cut to 75 % of their length.

| Chain | Full text | Cut text |
|---|---|---|
| autocomplete | 70.6 % | 57.1 % |
| search | 89.7 % | 55.8 % |
| autocomplete, then search if empty | 86.2 % | 67.8 % |
| search, then autocomplete if empty | 89.7 % | 59.0 % |

On the form "street, postcode commune", search first gives 96.5 % and 61.2 %. Autocomplete first gives 93.0 % and 59.8 %. Thus a text with a postcode uses search first.

## Result

`tools/compare_clients.py` gives 54 correct checks of 54. The Pelias routes did not change: 340 of 364 requests have the same response as the Oracle.

The structured request "rue neuve" with the city "Bruxelles" gives "Petit Bruxelles" in Pelias and in `/v1/search/structured`. The new routes use the fields as one text in this case.
