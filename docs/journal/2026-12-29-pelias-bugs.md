# Open bugs of Pelias, 2026-12-29

This inventory lists the open issues with the label `bug` in the GitHub organisation `pelias`. On 2026-12-29, there are 140 of them, in 685 open issues. The list comes from `gh search issues --owner pelias --state open --label bug`. The issues with no label are not in this inventory.

Each bug that can occur in Atlas is in a table below, in the domain of its fix. Nobody tested them on Atlas yet. Atlas is a port of Pelias, thus most of them can occur. For each bug, do these steps:

1. Write a test with the text or the data of the issue.
2. If the test fails on Atlas, fix the cause. If the fix changes the parity with the Oracle, record the difference in `run.md` §7.
3. If the test passes, keep the test.

## Search and ranking (`run.md`)

| Issue | Problem |
|---|---|
| `api#1677` | The position of a city is not its centre. |
| `api#1648` | Geonames Places are missing when the request also asks `osm`. |
| `api#1636` | Cyrillic letters are not normalised. |
| `api#1570` | `confidence` is wrong with street names. |
| `api#1558` | A contracted street name is found by autocomplete, not by search. |
| `api#1557`, `api#1460`, `api#1424` | Deduplication between layers fails for transit stops, venues and streets. |
| `api#1459` | `address_search_using_ids` fails when a county name is like a locality name. |
| `api#1497` | Wrong field in the view `admin_multi_match_first`. |
| `api#1491` | Weights of the `fallback.venue` query. |
| `api#1517` | `boundary.country` does not include the dependent territories. |
| `api#1584` | A text that starts with `/` gives `400`. |
| `api#1448` | Regressions between the addressit parser and the Pelias parser. |
| `pelias#939` | The street is not found when the text has the city. |
| `pelias#929` | No result for "singapore botanic gardens". |
| `pelias#897` | Regression on the search of a locality. |
| `pelias#895` | `confidence` is always 0.1 for the source `wof`. |
| `pelias#883` | Bad results for water features. |
| `pelias#874` | "Boulevard Long … champ": the word "Long" breaks the street. |
| `pelias#873` | A French address gives Places of other countries. |
| `pelias#872` | A city and a region with the same name. |
| `pelias#871` | Order of the results with diacritics (`u` and `ü`). |
| `pelias#862` | A Place with many alternative names gets a lower score. |
| `pelias#860` | The word "Lot" in an address. |
| `pelias#330`, `pelias#164` | "New York, NY" gives the State, not the city. |
| `pelias#178` | A street with more than one name. |
| `pelias#484` | The search Analyzers do not apply the synonyms correctly. |
| `pelias#949` | A French département is not found by its code of 2 digits. |
| `pelias#908`, `pelias#880` | Search and autocomplete give different results for one text. |
| `pelias#618` | Unit numbers of the addresses. |
| `pelias#916` | GeoJSON `bbox` across the antimeridian. |
| `pelias#982`, `pelias#956` | The first request is slow. A server with too much load gives different responses. |
| `query#142` | The query does not read the `name.*` fields when the text has a street. |
| `query#136` | Score of the venues in `StructuredFallbackQuery`. |
| `schema#508`, `schema#441`, `schema#411` | Synonyms: Estonian street abbreviations, ordinal numbers in letters and in digits, synonyms in one direction at query time. |
| `docker#393` | A filter on the locality is dangerous in Belgium. |

## Autocomplete (`run.md`)

| Issue | Problem |
|---|---|
| `api#1589` | The postcode is wrong. |
| `api#1544` | The sanitizer removes the space at the end of the text. |
| `pelias#983` | Results with no relation to the text. |
| `pelias#931`, `parser#169` | A name with `’` (`U+2019`) is not found. |
| `pelias#936` | No locality for OA addresses. |
| `pelias#913`, `pelias#875` | The postcode of a full address is not used, also when the text has only its first characters. |
| `pelias#894` | Autocomplete of a country. |
| `parser#194` | A Polish address fails with some orders of the words. |

## Reverse (`run.md`)

| Issue | Problem |
|---|---|
| `api#1696` | `distance` of the coarse reverse. |
| `api#1678` | Reverse does not work on custom layers. |
| `api#1500` | The results are not in the order of `confidence` and `distance`. |

## Interpolation (`run.md` §3.4)

| Issue | Problem |
|---|---|
| `api#1729` | No interpolation for a street with alias names: `street` is an array and gets `400`. |
| `api#1673` | Interpolated addresses are in the response with `layers=-address`. |
| `pelias#537` | The `gid` of an interpolated address does not work on `/v1/place`. |

## Parser and Placeholder (`run.md`)

| Issue | Problem |
|---|---|
| `api#1660` | The libpostal label `state`. |
| `parser#196` | Unnecessary classification in `classifier/scheme/street.js`. |
| `parser#189` | Other orders of street and house number. |
| `parser#182`, `parser#181`, `parser#162`, `parser#139`, `parser#112` | Test cases of Belgium, Slovakia, Austria, Berlin and Indiana. |
| `parser#177` | Addresses on "Bowery" in New York. |
| `parser#152` | The suffix `-burg` in the Netherlands and in Germany. |
| `parser#151` | `venue_classification`. |
| `parser#136` | `Lang` and `Lange` at the start of a street name. |
| `parser#135`, `parser#134` | UK postcodes and Dutch postcodes with a space. |
| `placeholder#252` | Bad tokenization gives wrong Places. |
| `placeholder#215` | Parent not found: `continent_id` 102191581. |
| `labels#46` | Label of the United Kingdom. |

## Ingestion and data (`ingestion.md`)

| Issue | Problem |
|---|---|
| `pelias#995` | Wrong country code for Tokelau. |
| `pelias#924` | Gustavia has no region and no country. |
| `pelias#932`, `wof-admin-lookup#320`, `wof-admin-lookup#304` | Wrong WOF hierarchy, wrong Admin lookup, missing locality. |
| `documentation#275` | Åland Islands. |
| `whosonfirst#553` | Language tag `UND`. |
| `whosonfirst#551` | Postcode aliases are made in more than one place. |
| `model#125` | Arrays in arrays in `name_aliases`. |
| `pbf2json#96` | The centroid of some OSM relations is wrong. |
| `openstreetmap#524` | Broadcast antennas and TV towers are venues. |
| `postal-cities#13` | OSM postcodes separated by `;`. |
| `openaddresses#480` | Normalisation of the street names. |
| `polygon-lookup#55` | A point on the edge of a polygon. |
| `spatial#9` | Invalid geometries. |
| `docker#297` | Limit of the bits of an OSM id. |

## Not applicable to Atlas

These bugs are in parts that Atlas does not have. These parts are Elasticsearch, the Node.js services, the Docker images and the import scripts. Also, the SDKs, the Leaflet plugin, the compare page and Terraform.

`api#1621` (Atlas gives the warning one time, `run.md` §7), `api#1591`, `api#1501`, `api#1421`, `compare#58`, `compare#56`, `config#133`, `csv-importer#109`, `csv-importer#107`, `csv-importer#104`, `dbclient#127`, `dbclient#124`, `docker#373`, `docker#352`, `docker#304`, `docker#217`, `docker#203`, `docker-baseimage#25`, `docker-valhalla-baseimage#3`, `docker-valhalla-baseimage#1`, `geonames#387`, `geonames#238`, `geonames#26`, `interpolation#290`, `leaflet-plugin#185`, `libpostal-service#9`, `openaddresses#532`, `openaddresses#528`, `openaddresses#527`, `openstreetmap#609`, `openstreetmap#575`, `pbf2json#108`, `pelias#968`, `pelias#935`, `pelias#896`, `pelias#879`, `pelias#819`, `pelias#739`, `placeholder#227`, `polygon-lookup#54`, `polylines#283`, `polylines#266`, `scripts-batch-search#2`, `terraform-elasticsearch#12`, `whosonfirst#535`, `whosonfirst#528`, `whosonfirst#506`, `wof#12`, `wof-admin-lookup#334`.
