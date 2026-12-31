# Ingestion

| Topic | Doc |
|---|---|
| Lexicon | `overview.md` §2 |
| Output | `data-model.md` |
| Bucket layout | `storage.md` §6.3 |
| Stages, tools, resume | `build.md` |
| License rules | `licensing.md` |
| Pelias importer rules | `docs/journal/2026-12-03-pelias-analysis.md` §3 |

## 1. Summary

`geo ingest` reads the Sources and writes the Places table. It replaces the Pelias importers, `pbf2json` and the admin lookup service. All the steps execute in one process and use all the CPU cores. The target is an input and an output in the Bucket, so each Build can execute on any machine. Today they are in the local folder `PNEX_ATLAS_WORK` (`build.md` §6).

## 2. Concepts

- **Fetch**: the copy of a Source version into the Bucket (`sources/`). A Build reads only fetched files.
- **Node cache**: two files with the ids and the coordinates of the OSM Nodes that the ways and the relations use. They give the coordinates of the ways.
- **Admin lookup**: the search of the Admin areas that contain a point. It gives the Hierarchy.
- **Deduplication**: the removal of one Place when two Sources of the same Partition give the same address.
- **License filter**: the step that gives each Place its License family, with the Allowlist (`licensing.md` §3.1).

```mermaid
---
config:
  layout: elk
---
flowchart LR
    wof[WOF] --> lic[License filter]
    osm[OSM] --> lic
    oa[OA] --> lic
    gn[Geonames] --> lic
    wof --> polys[Admin polygons]
    lic --> admin[Admin lookup]
    polys --> admin
    admin --> dedup[Deduplication]
    dedup --> places[Places table, per Partition]
```

## 3. Operation

### 3.1 Order of the Sources

1. **WOF** first: it gives the Admin areas and the polygons. All the other Sources need them for the Admin lookup.
2. **OA**: the largest Source of addresses and the simplest format (GeoJSON lines). The OA files can contain the same Gid more than once. `geo ingest` keeps the last Place of a Gid, as Elasticsearch does in Pelias. A first pass without Admin lookup counts the Gids.
3. **OSM**: venues, addresses and streets. The `france` file of Geofabrik does not contain the overseas regions: fetch their files too. The streets replace the Pelias `polylines` importer. In the target, the same pass also writes the Road segments with their line geometry, the junctions (`highway=motorway_junction`) and the milestones (`highway=milestone`) for the Road index (`run.md` D36). The Pelias tag filter does not keep these objects.
4. **CSV**: the Places of the operator (§3.3).
5. **Geonames**: last. No code yet.

### 3.2 OSM

Today the input is the PBF file of the region. The target is the filtered PBF of the `osm-filter` Stage (`build.md` §3.1). The `osmpbf` crate reads it in parallel.

1. The first passes write the ids of the Nodes that the ways and the relations use. The ingest sorts these ids in the file.
2. The next pass writes the position of each of these Nodes in a second file.
3. The last pass reads the ways and the relations. It finds an id by binary search, then it reads the position.

The two files are the Node cache (D80). They are in the folder of the Week, with no name, and the system deletes them when the ingest closes them. The ingest reads and writes them with `mmap`. If the memory is full, the system keeps their pages on the disk only.

Three rules of the ingest are not in Pelias:
- An `addr:postcode` with a semicolon gives its first postcode (pelias/postal-cities#13).
- A radio antenna (`man_made=mast`, `antenna`, or a communication `tower`) is not a venue, except with a `tourism` or `amenity` tag (pelias/openstreetmap#524).
- WOF has names in the language `und`: old spellings, and some wrong names. Placeholder does not keep such a name if it is the name of another area that does not contain this area (pelias/whosonfirst#553).

**Caution:** Make sure that the disk has 16 bytes free for each Node that the ways use. The first file needs 8 bytes for each reference before the sort. A full disk stops the Build.

### 3.3 CSV of the operator

The operator can add Places of their own, for example depots, shops or sensors. The files have the columns of `pelias/csv-importer`. A file that works with Pelias works here. There are two ways:

- **Small Artifact** (D181). `geo csv` makes an Artifact with only these Places, in some seconds. The server reads it next to the public Artifacts. No Source is necessary.
- **Build of a region.** `geo ingest` also reads the files in `sources/<region>/csv/`.

```sh
export PNEX_ATLAS_ARTIFACT="lu"                 # the Artifacts of the server: they give the Admin areas
geo csv --from my-places/ --to own-1.tar        # all the .csv files of the folder
PNEX_ATLAS_ARTIFACT="lu file:///data/own-1.tar" geo run
```

The text search reads the default name, the other names of `name_json` and the English name. Put a name in another language in `name_json`.

For new Places, write a file with another name, then start the server with this name. The small Artifact does not work alone, because it has no Admin areas.

| Column | Value |
|---|---|
| `lat`, `lon` | Necessary. WGS84 |
| `name`, `name_<lang>`, `name_json`, `name_json_<lang>` | The name, and lists of other names. With no name, the address is the name |
| `source`, `layer`, `id` | The Gid. The defaults are `csv`, `venue` and the number of the row. A new layer is possible, for example `depot` |
| `housenumber`, `street`, `cross_street`, `postcode` | The address |
| `popularity` | A whole number. A larger one comes first |
| `category`, `category_json` | For the parameter `categories` |
| `parent_json` | Admin areas that come before the ones of the Admin lookup |
| `addendum_json_<name>` | JSON that comes back in `addendum` |

A row with an error is in the log with its line, and the other rows stay. A file with no correct row stops the Build. If two rows have the same Gid, the last one stays.

**Caution:** Do not publish an Artifact with private Places. All its readers can get them.

## 4. Requirements

1. `geo ingest` must read only fetched files with a known version.
2. The Manifest must give the version and the sha256 of each Source file.
3. Each Place must go through the License filter.
4. A Build of one country must give the same Gids as the Oracle for the same Sources. A difference must have a written reason.
5. A failed Build must not write to `places/<week>/`.

## 5. Decisions

- **D19 Source order.** WOF, then OA, then OSM, then Geonames and CSV. The Admin lookup needs WOF first.
- **D20 Node cache in a sparse file.** Cancelled: D80 replaces it.
- **D34 Pelias Gids, stable streets.** The Gids follow the Pelias rules (analysis journal §3.6), so a Pelias client keeps its ids. Exception: a street Gid comes from the smallest way id of the street (`openstreetmap:street:way/<id>`), not from a counter. Thus two regions never give one Gid to two streets.
- **D35 Pelias importer rules, known faults corrected.** The tag filter, the names, the address extractor, the OA hash and the WOF fields follow the Pelias importers. The faults of the analysis journal §3.7 are corrected, each with a test.
- **D55 More road classes than Pelias.** The street layer also takes the named ways with `highway=unclassified`, `living_street` or `pedestrian`. France has 25 % more streets with them (journal `2026-12-12-france-corrections.md`).
- **D58 Closed communes with no successor.** WOF closed the French overseas communes in 2018 and gave them no successor with a polygon. `tools/wof_revive.py` writes them as current records in one more WOF file, if no current commune contains their label point. Pelias drops them.
- **D181 Small Artifact of the operator.** `geo csv` writes only the Partition `open` and its Rescue Index. The Admin areas come from the Artifacts of `PNEX_ATLAS_ARTIFACT`. The file of the areas of the world stays correct, because an Artifact with no areas does not count. The search uses the rules of a `venue` for each layer of the operator.
- **D180 Places of the operator in CSV files.** The format is the one of `pelias/csv-importer`, with free sources and free layers. The Places go in the Partition `open`, with the license `LicenseRef-Operator`. The sources `openstreetmap`, `openaddresses` and `whosonfirst` are refused, because their importers own these ids. `/reverse` and `/nearby` also find the free layers, with no parameter or with `layers` (pelias/api#1678). Nominatim and Photon show them as venues.
- **D169 Other names of the streets.** A street Place has the name of the label first. Then it has the names in the other languages (`name:<lang>`) and the usual names (`alt_name`, `loc_name`, `official_name`, `short_name`) of all its ways. "Fräiheetsavenue" gives the Avenue de la Liberté in Luxembourg. Pelias has only the first name (pelias/pelias#178). An `old_name` is not a name of the Place, because another street can have it now. The addresses do not have these names: the Run finds them (`run.md` D171).
- **D170 Length of a field with many names.** The score uses the length of the longest name, plus 1 if the Place has more names. Elasticsearch counts all the names, thus a Place with many names has a lower score (pelias/pelias#862). The change is in `vendor/tantivy/PATCH.md`.
- **D72 City of the post office.** In the USA, the city of an address is the one of its postcode, not the area that contains the point. The tables come from Pelias (`usePostalCities`). The area that contains the point stays as an alias. Delaware: the streets with a city go from 92.3 to 97.7 % at least.
- **D74 Local names of the areas.** The default name of a WOF area is often the English name. Its names in another alphabet are aliases, in the official languages of its country: "Αθήνα" for "Athens". Thus autocomplete finds them. The Latin names do not change, as in Pelias.
- **D77 OSM names of the WOF areas.** WOF does not have the local name of many towns. The Build finds the WOF area of each OSM town, with the Wikidata id or with a common name, 10 km or less from it. If there is none, the Wikidata id is sufficient up to 40 km. It keeps the nearest area of each layer. The server adds the OSM names to the search. If WOF has a population too small for an OSM `city` or `town`, the OSM population gives the order. If OSM has no population, a `city` gets 50,000 and a `town` gets 4,999. From 5,000, Pelias puts a `locality` before each `localadmin`. The displayed names do not change. China: the towns go from 22.6 to 56.2 %.
- **D21 License filter at ingest.** Each OA source has its own license. The License filter executes before the Admin lookup and reads the license in the OA catalogue. Rules: `licensing.md` D22–D24.
- **D80 Node cache with the used Nodes only.** Two files with `mmap`: the sorted ids, and the positions. They take 16 bytes per Node. A sparse file with all the ids takes 4 to 14 times more space.
- **D86 OSM towns that WOF does not have.** The Build makes a `locality` for an OSM `city` or `town` if D77 finds no WOF area for it. An area of any layer with the same name, 10 km or less from it, is also the same town. The Place is in the Partition `odbl`. It has no polygon, thus the addresses do not get it as a parent. China gets 9,374 towns.
- **D87 Merged communes from the OSM boundaries.** WOF has "Bilzen" and "Hoeselt", but not "Bilzen-Hoeselt". The Build reads the `admin_level=8` boundaries of OSM. It looks for a boundary with two or more `localadmin` of WOF and a name that no area has. Each of them gets this name in the file of D77. The addresses do not change, thus the Partition `open` gets no ODbL data.
- **D150 Number and ISO code of the areas.** A French département is also its number: "71" is Saône-et-Loire (`unlc:subdivision`, pelias/pelias#949). The code of a country or a dependency comes from `iso:country` before Natural Earth and Quattroshapes: Tokelau is "TKL", not "NZL" (pelias/pelias#995). The bbox of an area across the antimeridian has a west larger than its east, as RFC 7946 §5.2 says (pelias/pelias#916).
- **D146 Current ids in the WOF hierarchies.** A WOF hierarchy can keep the id of a superseded record. The Build replaces it with the id of its `superseded_by`, for the Places, the Admin lookup and Placeholder. In Brussels, 97 Places and the coarse reverse get the locality again (pelias/wof-admin-lookup#304).

## 6. Interfaces

```sh
geo fetch --week 2026-W49 --region FR    # copy the Source versions into the Bucket
geo ingest --week 2026-W49 --region FR   # write places/2026-W49/
```

| Source | Format | Crate |
|---|---|---|
| WOF | SQLite distributions | `rusqlite` |
| OA | global collection ZIP of GeoJSON lines | `zip`, `serde_json` |
| OSM | PBF | `osmpbf` |
| CSV of the operator | CSV | `csv` |
| Geonames | TSV | `csv` |
| Overture (candidate) | GeoParquet | `parquet` |

## 7. Remaining work

- Open bugs of Pelias in the data: the journal `2026-12-29-pelias-bugs-results.md` gives the bugs that stay open. The fixes D146 and D150 need a new Build of the world.
- Streets from OA: 17 % of the French street texts have no named OSM way with the same spelling, but OA has the addresses. The Run gives an address of the street (`run.md` D61). The user must choose if the Build also makes street Places from the OA addresses.
- Merged communes (D87): the label shows the old commune, for example "Markt 4, Cruyshautem" for "Markt 4, Kruisem". Show the new name only if the user accepts ODbL data in the responses of the Partition `open`.
- Merged communes (D87): where WOF has only the villages of a commune, for example "Rebecq", the Build does not add the name. The regions are Belgium, Germany, France, Luxembourg and the Netherlands. In another country, `admin_level=8` can be a different area.
- Names of the towns in WOF: many Greek names are not the usual name. WOF has "Σπήλι Ρεθύμνης" for "Σπήλι", and the genitive "Ζακύνθου" for "Ζάκυνθος". OSM has the usual names. `/v1/search` finds them after a new Build (D77), but the displayed names stay (journal `2026-12-14-luxembourg-and-greece.md`).
- OSM towns (D86): they have no polygon. An address with the name of one of these towns is not in it for the Run.
- Japan: OA has 48 files. The countrywide file has no data for some towns, for example "西新宿二丁目" in Tokyo. The files of the prefectures have more towns, but only the block, not the house. The user must choose if the Build reads all the files (41 million addresses, not 22).
- New Caledonia: WOF has only points for its communes, also in the closed records. D58 does not correct it, and the Run uses the distance (`run.md` D59).
- Memory: the ingest of France uses 10.4 GiB (journal `2026-12-14-memory-of-the-ingest.md`). The C allocator keeps about half of it.
- WOF: `geo fetch` must get the files of the dependent territories of a country (`re`, `gp`, `mq`, …), then execute the rule of D58.
- WOF: the alias filter by substring and the use of the first hierarchy only stay for parity. Correct them (D35), each with a test, then explain the new differences with the Oracle.
- Postal cities: `geo fetch` must get the tables of `pelias/wof-admin-lookup` for USA, NLD and the US territories. Today, we put them in `<region>/postal-cities/`.
- OA: the CSV format, the AU/NZ unit split and the G-NAF concordance are not ported. The street analyzer `cleanup_v2` for `en` countries is not ported.
- OSM: the Node cache is on the disk (D80), but the ingest keeps other lists in memory. They are the ids of the matching elements, the member ways of the relations and the named ways of the streets. Measure them before a planet Build.
- Time: the Build reads the PBF eleven times. A pass reads only the blocks of its part (nodes, ways, relations) if the PBF is sorted. On Belgium, OSM takes 43 s of 136 s, and OA takes 62 s.
- Deduplication rule inside the `open` Partition (OA, Geonames, WOF). Between Partitions, the server removes the duplicates at query time (`run.md` §3.1).
- Overture addresses and places as Sources: they contain only permissive licenses. Compare their coverage with OA on France.
