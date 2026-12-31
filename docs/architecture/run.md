# Run of the Geocoder

| Topic | Doc |
|---|---|
| Lexicon | `overview.md` §2 |
| Artifact read and Cache | `storage.md` |
| Place fields | `data-model.md` |
| Pelias behaviour, with code references | `docs/journal/2026-12-03-pelias-analysis.md` |

## 1. Summary

This doc is about the Run of the Geocoder. The Run of the Router is in `routing.md`. `geo run` gives the Pelias `/v1/*` API from one Artifact. The Pelias API calls six other parts: `elasticsearch libpostal parser placeholder pip-service interpolation`. `geo run` does all their work in one process. The output must stay the same as Pelias (D2), so the Pelias clients and test tools work without change. The reference for each behaviour is the Pelias code, recorded in the analysis journal. One extension, the Road reverse, corrects a Pelias fault on motorways (§3.5).

## 2. Concepts

- **Analyzer**: the chain that turns a text into tokens. Each Index field has an index Analyzer and a search Analyzer, as in `pelias/schema`.
- **Parsed query**: the result of the Parser (house number, street, postcode, locality, region, country, subject, admin).
- **Parser**: the Rust port of `pelias/parser`.
- **libpostal**: the library of address parsing and expansion (C, MIT). The crate `postal` is the Rust port of its parser (D52).
- **Coarse geocoder**: the Rust port of `pelias/placeholder`. It finds Admin areas from their names and their lineage.
- **Fallback clause**: one part of the search query for one layer (`fallback.venue`, `fallback.address`, …). Pelias names these clauses to know which layer matched.
- **Sub-query**: one tantivy query for one Fallback clause.
- **Cell**: an S2 cell that contains the `center` of a Place. The Index keeps the cells of some levels as terms.
- **Fast field**: a tantivy column value per Place (`lat`, `lon`, `popularity`, `population`, `layer`, `source`).
- **Score**: the Pelias `function_score`: text relevance, then popularity, population and focus decay with the Pelias constants.
- **Component**: one part of the Artifact or of the process that a route needs: Index, admin polygons, Coarse geocoder, libpostal, Road index.
- **Road segment**: one part of an OSM highway way, with its geometry, its class (`motorway`, `trunk`, …), its `ref`, its name and its direction. Road segments are in a separate Index, the Road index.
- **Rescue Index**: the second index of one Partition, in the format of Tachyon (`overview.md` §2). It answers when the Pelias query fails.
- **Trace**: two or more points of one vehicle, in time order, with an optional time per point.
- **Map matching**: the selection of the Road segment that the Trace follows.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    req[HTTP request] --> san[Sanitizers]
    san --> parser[Parser]
    parser --> coarse[Coarse geocoder]
    parser --> sub[Sub-queries]
    coarse --> sub
    sub --> index[Index per Partition]
    index --> post[Post-processing]
    post --> geojson[GeoJSON]
```

## 3. Operation

### 3.1 Search

```mermaid
---
config:
  layout: elk
---
flowchart TD
    san[Sanitizers] --> parse[Parser]
    parse --> adm{Admin only?}
    adm -- yes --> coarse[Coarse geocoder result]
    adm -- no --> street{Street and admin?}
    street -- yes --> ids[Coarse geocoder ids, then address sub-queries with parent id filter]
    street -- no --> fb[Fallback sub-queries]
    coarse --> post[Post-processing]
    ids --> post
    fb --> trim[Trim by granularity]
    trim --> post
```

- The order of the steps and their conditions come from `api/routes/v1.js:214-243`. As in Pelias, libpostal parses the text first. The Parser is the second chance (D9).
- Each Fallback clause is one Sub-query with a `layer` filter. The trim keeps the results of the most precise layer that has results (D30).
- The server searches the Index of each Partition and merges the results by Score. Two results of different Partitions can be the same address: less than 10 m apart, same house number, same street. Then the server keeps only the result with the higher Score.
- Post-processing follows the Pelias order (analysis journal §5.1). The sort applies to admin results only.

### 3.2 Autocomplete

- The Parser splits the text. All the tokens are complete except the last token, with the Pelias rules (`api/sanitizer/_tokenizer.js`).
- The complete tokens match `phrase.*` with slop 3. The last token matches the edge n-gram field `name.*` as a constant score (boost 100).
- A distance filter applies if a focus point is set and the name has 8 chars or fewer. The limit goes from 100 km (1 char) to 2000 km (8 chars).
- The features have no `confidence`, as in Pelias.

### 3.3 Reverse

- Fine reverse: the server converts the point and the radius (default 1 km, 5 km maximum) into Cells. It reads the venue, address and street Places of these Cells and sorts them by plane distance.
- Coarse reverse: the Admin lookup in the `admin` crate gives the most precise Admin area and its Hierarchy (D8).
- The confidence comes from the distance:

| Distance | Confidence |
|---|---|
| < 1 m | 1.0 |
| < 10 m | 0.9 |
| < 100 m | 0.8 |
| < 250 m | 0.7 |
| < 1 km | 0.6 |
| other | 0.5 |


### 3.4 Interpolation

This section is the target. It has no code yet.

The server interpolates the house number on a street result when the Parsed query has a house number and a street. The Build stores the address points projected on the street and the interpolated vertices (`build.md` §3.1). The rules are those of `pelias/interpolation`: exact, else close, else interpolated on a great circle. Two Pelias faults must not occur:
- A street with aliases must get its interpolated number. Pelias sends one `street` per alias, and the service refuses them (pelias/api#1729).
- The `gid` of an interpolated result must work in `/v1/place` (pelias/pelias#537).

### 3.5 Road reverse

This section is the target. It has no code yet.

**The fault.** The Pelias reverse sorts the Places by distance to the point. Pelias stores a street as one point, not as a line. Thus a vehicle on a motorway is often nearer to a house than to the point of the motorway. Thus Pelias gives an address near the motorway, not the motorway.

**The correction.** The Road reverse compares the point with the road lines, not only with the Places. A Trace gives the direction of the vehicle, and the direction separates a motorway from a parallel road.

```mermaid
---
config:
  layout: elk
---
flowchart TD
    in[Point or Trace] --> cand[Road segments of the Cells near the points]
    cand --> one{One point only?}
    one -- yes --> dist[Score: distance to the line]
    one -- no --> mm[Map matching: distance, bearing, speed, continuity]
    dist --> best[Best Road segment]
    mm --> best
    best --> cls{Motorway or trunk, near enough?}
    cls -- yes --> road[Result: road, ref, direction, last and next junction, milestone]
    cls -- no --> fine[Fine reverse §3.3]
```

- **Candidates**: the Road segments in the Cells around each point, 50 m by default.
- **One point**: the score is the distance from the point to the line of the segment. If a motorway or trunk segment is the nearest line, the result is the road, not the nearest address.
- **Two points or more**: each pair of points gives a bearing and a speed. A segment gets a better score when its bearing matches the bearing of the Trace, and when the vehicle direction is permitted (`oneway`). The speed helps too: 110 km/h does not fit a residential street. With more than 3 points, a Viterbi pass on a hidden Markov model selects the best path (Newson & Krumm, 2009). The continuity between segments is then part of the score.
- **Result on a motorway**: the road (`ref` A6, name) and the direction (`destination` tags). Also the last and the next junction (`highway=motorway_junction`) and the nearest milestone (`highway=milestone`). The response also gives the nearest address in a separate field. Thus the client keeps the old information.
- **Result off a motorway**: the fine reverse of §3.3, but the address must be on the matched street when a Trace is given.

### 3.6 Start and readiness

**The Pelias fault.** At each start, Pelias services build their data in memory. pip-service reads and simplifies all the WOF polygons, and a planet start takes many minutes. During that time, the API gives errors, and a restart of one service blocks the others.

**The rule in `geo run`: no parse and no build at start.** The Build writes each part in its final form: the Index, the admin polygons with their R-tree already built, the Coarse geocoder `fst`. At start, the server only reads bytes. Each Component is ready on its own.

**The code today is between the two (D106).** The HTTP port opens first, and the server reads the data after. At the first start with some Artifacts, the server writes the Admin data and `placeholder` of all the regions into one SQLite file (D107).

```mermaid
stateDiagram-v2
    [*] --> Live: HTTP port open
    Live --> Partial: first region in service
    Partial --> Ready: all the regions in service
    Live --> Failed: all the Artifacts are absent
    Partial --> Failed: region error
    Failed --> [*]: the process stops
```

| State | `/health/live` | `/health/ready` | Other routes |
|---|---|---|---|
| Live | `200` | `503` | `503` with `Retry-After` |
| Partial (Geocoder only) | `200` | `503`, with the number of regions in service | the regions in service |
| Ready | `200` | `200` | all the regions |

- The server reads 16 regions at the same time. A region is in service when its Pinned parts, its Rescue Index and its Admin data are on the local disk. The server copies the rest of its Index after that.
- The server puts the new regions in service when their number doubles, and one last time at the end.
- The server writes the areas of all the regions into one SQLite file of the Cache (`server::areas`). This file has the tokens and the documents of `placeholder`, the polygons with their R-tree, and the names. The requests read this file. The process keeps none of these data in its memory. The next start with the same Artifacts uses the same file. If one Artifact changes, the server writes the full file again. For the world, the Build gives this file (`build.md` §3.4).
- **Degraded mode.** The libpostal model loads in its own thread. Before the end, the search uses only the Parser, and the results can be less good. `/health/ready` gives `200` in this mode, with `libpostal` at `loading`.
- The Router needs all its Tiles, thus it has no Partial state.
- A read that fails starts again three times. If a Channel or an Artifact still does not open, the server serves the others (`storage.md` D140). It does the same if the data of a region has an error.

### 3.7 Load of one request

- A request reads all the Partitions at the same time. After the merge, it reads the stored Places of the best results only.
- If one read of the Index or of the Admin data fails, the response is `503`. The server never gives an incomplete list with `200`.
- These limits are not in Pelias. They stop a small request with a very large cost:

| Input | Limit | Response above it |
|---|---|---|
| Query string of the Geocoder | 8,192 bytes | `414` |
| Different `ids` of `/v1/place` | 100 | `400` |
| Each field of `/v1/search/structured` | 140 characters, as `text` | the server ignores the end |
| Towns to search around, if a town does not have the address | 8 | the server ignores the smaller towns |

### 3.8 Rescue

The Pelias queries do not accept a typo, and they do not know a commune that is not in WOF. The Rescue Index finds these Places. `/v1/search`, `/v1/autocomplete`, `/v1/search/structured` and the other APIs (D69) use it.

```mermaid
---
config:
  layout: elk
---
flowchart TD
    pelias[Places of the Pelias queries] --> all{First Place has all the words?}
    all -- yes --> keep[Keep the Pelias response]
    all -- no --> rescue[Rescue Index of each Partition]
    rescue --> filter[Filters of the request]
    filter --> better{More words than the first Place?}
    better -- no --> keep
    better -- yes --> first[Rescue Places, then Pelias Places]
```

- A word of the text costs 0 if the Place has it, and 1 if the Place does not have it. A word with a typo costs 0.3. A typo is one letter, or two letters in a word of 8 letters or more. A number must be exact. A word of one or two letters costs nothing. The name of a county does not count, because a town near it can have the same name.
- The Place with the lowest total cost is the best. A rescue Place must not lose a word that the first Pelias Place has, and its cost must be less than 2.
- If libpostal reads only Admin areas in the text, a venue cannot be a rescue Place.
- If a street has house numbers but no Place, one of its houses is the result.
- A Place with a typo has the `match_type` `fallback` and the `confidence` 0.8, because `exact` is not true.
- Each Partition gives 10 Places, because the read of each document takes time. It gives 40 if a filter of the request can remove most of them.
- `/v1/search/structured` uses the Rescue Index if the request has a venue or a street. The text contains the venue, the address, the postcode and the city. The country is a filter.
- `/v1/reverse` does not use the Rescue Index.

`geo index` writes one file per country and Partition from the Index: `rescue/<partition>/<country>.idx`. Each entry has the address of its document in the Index, thus the two must come from the same Build.

## 4. Requirements

1. Each route of §6 must accept the Pelias parameters and give the Pelias JSON form, with the same error and warning texts.
2. The `acceptance-tests` pass rate must be equal to or higher than the pass rate of the Oracle.
3. The Analyzers must give the same tokens as the Pelias analyzers for the test cases of `schema/integration/analyzer_*.js`.
4. The Parser must give the same `solution[0]` as `pelias/parser` for the test fixtures of `parser/test/`.
5. Each response must contain the attribution of the Partitions in its results (`licensing.md` §3.2).
6. A route must give `503` with the name of its Service when this Service has no data. `/health/ready` must give the state of each Component and the Artifact version.
7. At start, the server must not parse or build data. It must only read bytes and open files.
8. In the `disk` profile with the Artifact already on the local disk, `/health/ready` must give `200` in less than 2 min for the planet. Measure it at each Week.
9. A `/v1/reverse` request without the Road reverse parameters must give the Pelias response.
10. For a Trace on a motorway next to a parallel road, the Road reverse must select the motorway. A test set of real Traces must prove it.

## 5. Decisions

- **D6 tantivy in the binary.** tantivy (MIT) is a library, so we control the score, the tokenizers and the Fast fields. Rejected: Meilisearch (fixed ranking rules, cannot copy the Pelias score), Quickwit (made for logs), Elasticsearch.
- **D7 Reverse with Cells.** The Index keeps S2 Cells as terms. Reverse and geo filters use them, with no R-tree in memory.
- **D8 Admin lookup with the WOF Hierarchy.** The `admin` crate reads the WOF polygons (simplified at 0.0003°, outer ring) from a FlatGeobuf file in the Artifact. The R-tree is the packed Hilbert R-tree of FlatGeobuf, built by the Build (D38). Today the file is in postcard, and the server builds the R-tree at start (§7). The first hit gives all the ids of its `Hierarchy[0]`. A `neighbourhood` hit is not trusted: the search continues to the next layer. When two polygons of one layer contain the point, the first in the `rbush` 2.0.2 order wins, as in `polygon-lookup` (port in `admin`). The polygons are a Pinned part (`storage.md` D13).
- **D9 libpostal in the process, plus the Parser.** The binary calls libpostal in the same process, with no separate service. Search calls libpostal first and the Parser second, as in Pelias. Autocomplete uses the Parser only. Interpolation uses `expand_address`. D52 replaced the FFI with a Rust port.
- **D29 Pelias Analyzers in tantivy.** Custom tantivy filters copy the `pelias/schema` chain: punctuation and NFKC before the tokenizer, folding, ordinals, edge n-gram 1-24, synonyms at the same position. The synonyms apply at index time only. The synonym files come from `pelias/schema` (MIT).
- **D30 Sub-query per Fallback clause.** tantivy has no named queries. Each Fallback clause is one Sub-query, so the trim by granularity knows the layer of each result.
- **D31 Score in our code.** A tantivy collector computes the Pelias `function_score` with the constants of `api/query/*_defaults.js` (`log1p` = log10(1 + x), max boost 20, focus scale 50 km, decay 0.5).
- **D32 Coarse geocoder port.** The Artifact contains an `fst` map from names to WOF ids and the lineage list. Today it contains the SQLite database of `placeholder` (§7). The query follows the placeholder rules: windows of 1 to 6 words, right-to-left reduction on the lineage, bbox fallback.
- **D33 Parity first.** The first versions keep the Pelias output faults that change a response (for example `confidenceScoreFallback` always active). A correction comes later, as a separate change with its own test.
- **D36 Road index with line geometry.** The Build writes the OSM highway segments, their junctions and their milestones in a Road index, in the `odbl` Partition. The Cells of each segment are terms, as in D7. Thus the Road reverse reads only the Cells near the points, through the same Cache.
- **D37 Road reverse as an extension of `/v1/reverse`.** New optional parameters (`trace`, `heading`, `speed`). Without them, `/v1/reverse` stays the Pelias reverse (D33). Map matching in Rust in the `roads` crate: distance and bearing score for 2 or 3 points, Viterbi for more.
- **D38 Data in final form, no build at start.** The Build writes each Component ready to read: Index, FlatGeobuf admin polygons with their packed R-tree, `fst` of the Coarse geocoder. The FlatGeobuf R-tree also works with Range reads, so the admin polygons can stay on S3 behind the Cache. This corrects the long start of pip-service.
- **D39 Readiness per Component.** The HTTP port opens first. Each Service waits only for its own data. A slow Service does not block the others (§3.6).
- **D111 Packed field lengths.** The `fieldnorm` files have 0, 1, 2, 4 or 8 bits for each document, not always one byte. They are about 9 times smaller with the same scores: about 2.5 GB for the 7 Groups, not 23 GB. The server also reads the older files (`vendor/tantivy/PATCH.md`).
- **D51 Compact Index storage.** The `doc` field is in postcard with the docstore in zstd. The doc ids follow `rank` (popularity, then population). The raw fields have no fieldnorms. The edge n-grams stay. Result on Belgium: −21 %, same parity (journal `2026-12-11-index-size-belgium.md`).
- **D52 Port libpostal to Rust.** The C library has had no new version for 9 years. The crate `postal` gives `parse_address` in Rust, with the same results on the published model files. It replaces the FFI of D9. It is temporary: the parser of D53 replaces it. `expand_address` is not ported.
- **D53 A new address parser, not libpostal.** A current machine learning model, trained on current open data, replaces libpostal: its code, its model of 2017 and its file formats. It must execute on CPU only, with no GPU. It must be more accurate than libpostal on a test set with known answers. The parse does not need the same result as Pelias. libpostal is set aside: its model is too old, and a current model is more accurate on Belgium (99.9 % against 93.9 %). The new parser is slower than the C library: 15 µs against 9 µs per parse. It needs no lock. The port of D52 stays only until the new parser replaces it in the server.
- **D54 The parser model in the binary.** The packed model of `addrparse` (9.2 MB) is in the binary, with `include_bytes!`. It loads in 8 ms. The Artifact and the Run machine have no model folder for the parser. The server does not use this parser yet: the Artifact still contains the libpostal model, 1.8 GiB (§7).
- **D56 The commune before its arrondissement.** With a street, `address_search_using_ids` first searches only in the `neighbourhood`, `borough`, `locality` and `localadmin` areas with the name. If they do not have the address or the street, the Pelias areas apply. Pelias searches in all the areas at the same time: "rue des Lilas, Brest" gave 5 streets of other communes first. The addresses of Brussels have a region but no commune. Thus, if a region has the name of the city, the response also has its Places with no commune. They must be 6 km or less from the city.
- **D57 The small communes before the counties.** In a response with only Admin areas, `macrocounty` and `county` come after `locality` and `localadmin`. Pelias puts a French canton before its commune.
- **D59 The address around its commune.** WOF has no polygon for some communes, thus their addresses do not have them as a parent. If the commune does not have the address, the search continues 6 km or less from its point. Then it uses the postcode of the text. If the commune has the street but not the number, the Place must have no commune or the same postcode. Pelias gives the city only.
- **D60 The comma between the street and the city.** libpostal does not read the comma, and can put the city in the road. If its parse has a road and no correct city, the text before the comma is the number and the street. The text after it is the postcode and the city. Pelias discards the parse.
- **D61 An address for a street that OSM does not have.** If no street has the name, the response gives the addresses of this street in the commune. This step ignores the automatic `_address_layer_filter`, but not the `layers` of the caller. Pelias gives the city only.
- **D62 The names of a small commune in the languages of its country.** Placeholder drops all the translated names of a record with a population below 2,000. A record with no population counts as 0. The names in the official languages of the country stay in the search: "Ixelles" finds "Elsene". The displayed names do not change. Pelias gives shops with "Ixelles" in their name.
- **D63 The venue with the full name.** The full name of a venue can be the start of the text. These venues come first, unless the first result has the street or the Admin area of the text. The other words must be in the names of their Admin areas. The commune with the exact name comes first. Pelias reads "Pont du Moulin, Cohennoz" as a street, and gives the commune only.
- **D64 A text that ends with a hyphen.** For "Presles-", the Parser gives the Admin text "-". Autocomplete ignores the words with no token. Pelias gives no result until the user types the next letter.
- **D65 Autocomplete around the communes.** An address can have no commune, as in D59. If the Admin text gives no result, the search continues 6 km or less from the communes whose name starts with this text. It uses the 8 most populated communes. If the commune has the street but not the number, the response has only the Places with no commune, as in D59. Pelias gives no result.
- **D66 The address before the comma in autocomplete.** This rule applies to a text that starts with a number and has one comma. The commune is the text after the comma. A number such as "3bis" stays a house number. The Parser of Pelias gives the street "10 La" for "10 La Duchenerie, Bains-s".
- **D67 The minor venues last in autocomplete.** A venue with a popularity below 3,000 whose name does not start with the text comes after the other Places. "Avenue Lou" gave the bus stop "Izan Avenue Louise" before the street. A venue with a Wikipedia or a Wikidata tag keeps its place: "eiffel" gives "Tour Eiffel". Pelias keeps the order of the score.
- **D68 Pelias first, then the standard.** The HTTP layer is the same as Pelias: paths, methods, status codes, headers and errors. Where Pelias has a fault, the best Internet standard applies, if it does not break a Pelias client. `Vary: Accept-Language` is new (RFC 9110): without it, a shared cache gives one language to all the clients. `Cache-Control` is `no-store` for the 5xx errors, `/health/*` and `/metrics`. Pelias gives `public` for its errors.
- **D69 The APIs of Nominatim, Photon and Addok.** A layer in front of the Pelias chains gives these three HTTP interfaces, for the clients that exist. Each API has its prefix, because `/search`, `/reverse` and `/status` exist in more than one. The results are the results of the Geocoder, not of the other geocoder. A filter that the Index cannot apply gives an error, not results without the filter.
- **D145 The routes of the internal services.** The server also gives the HTTP routes of `placeholder`, `parser`, `pip-service` and `libpostal-service`, each with its prefix (§6.5). A Pelias install can use them as the URL of these services, with no other service.
- **D70 Rescue Index.** Tachyon (MIT, linked in the binary) finds the Places that the Pelias queries do not find: typos, and towns that only the Source knows. It changes a response only when the first Pelias Place does not have all the words of the text. Our Index stays the base, because it gives the Pelias results. The journal `2026-12-14-engines-on-the-same-texts.md` has the figures.
- **D71 The name of an area is an area.** libpostal does not know all the towns: it reads "Athina" as the name of a venue. If it finds no other part, and Placeholder has the whole text as one name, the text is a city. Pelias gives the venues that have this word.
- **D73 Compact key for the scripts with no spaces.** A Japanese address has no words, thus the Pelias queries do not find it. The Index keeps one more term for each address: "杉並区高円寺北3-26-18" (module `index::compact`). The server changes the text to the same form, and it searches the longest end that is a key. The start of the text must be the city, the region or the postcode. If the number is not known, the response gives the other addresses of the block with `match_type` `fallback`.
- **D75 Dutch postcode and number.** In the Netherlands, "1012JS 1" is a full address. Pelias needs the name of the street. The server finds a postcode of 4 digits and 2 letters with a number, and it gives the addresses that have the two (module `server::postcode`). A city after the number is permitted, and it is not checked. If no address has them, the Pelias rules apply.
- **D76 Unknown district.** WOF does not have all the districts of the large cities. In an address with no spaces, the server accepts an unknown district ("武昌区") after a known city ("武汉市"). If the text has the district only, the server cannot check the city, and it refuses the address.
- **D78 The venue around the commune of the text.** People write the city of the post office. It is often not a parent of a venue out of the city: OSM has "Burgess Creek" in "Russell County", not in "Lebanon". If D63 finds no venue in the commune, the search continues 15 km or less from its point, as in D59. The name must be exact, and the nearest venue comes first. If the full text is the name of a venue, this step does not execute. Pelias gives an address such as "Burgess Ln, Lebanon".
- **D122 The best known Place with the full name.** The Index has the local name and the English name of each Place. If the text is the full name of some venues, the best known one comes first: "Eiffel Tower" gives Paris, not Las Vegas. A focus point keeps the order of the score. The name of a station in OSM is often only its city. Thus "Tokyo Station" and "gare de Tokyo" also search the stations with the name "Tokyo". Such a station comes first if it is better known than the venues.
- **D123 First searches before the ready state.** The first searches of a new server with a Cache limit are slow. They read the parts of the Index that all the searches use. Thus the server does some searches itself before `/health/ready` gives `200`. They stop after 3 minutes. Without this rule, the first user waited 20 s to 40 s.
- **D124 A famous Place before a small area with its name.** "Brandenburg Gate" is also a street in Arkansas, and "Colosseum" is also a village in Australia. Pelias gives the street or the village. The Geocoder puts a venue first if its full name is the text and its popularity is 5,000 or more. This popularity must also be larger than the population of the area. A town of 10,000 people or more stays first. A station does not count. A focus point stops this rule.
- **D125 The town before its borough.** Pelias puts a borough before a town of less than 500,000 people: "Lyon" gave its 7th arrondissement. If the response has a borough and its own `locality`, the `locality` comes first.
- **D126 The large city first for a street and a station.** A street has no popularity, and thousands of towns have an "Oxford Street". If the text has no town and no focus point, the Geocoder searches the street in the cities of 1,000,000 people or more. The city where the most venues have this street in their address comes first. Stations of a similar popularity follow the size of their city: "Waterloo Station" gives London, not Sydney.
- **D127 A full name in autocomplete.** The text can already be a full name: "tower bridge". Then D122, D124 and D126 also apply to `/v1/autocomplete`.
- **D135 A circle reads only its cells.** A search around a point read the position of each Place with the word: "paris airport" read 5.5 GB of disk. Now the search first keeps the Places in the cells of the circle. This rule applies to a circle of 50 km or less.
- **D136 A kind of place in a city.** "Nairobi railway station" gave a village in India with the name "Railway Station". If the text is a kind of place and a city, the Geocoder gives the best known Places of this kind around the city. The kinds are station, metro station, airport, museum, university, hospital and stadium. For a station, the main station comes first and the metro stations last. The Build gives them the category `transport:metro`. A station with only the name of a large city must be 40 km or less from it. `tools/city_places.py` checks 40 cities.
- **D137 2 GB of memory for the world.** With 1 GB, the system reads the same files from the disk again for each search. With 2 GB, the next search of the same words takes 0.2 s. With 4 GB, the searches are not faster (Scaleway, 2026-12-27). Thus the Helm chart sets a limit of 2 GB. With 1 GB the server operates, but it is slower.
- **D141 The address nearest to the centre.** A large city can have the same address many times: "10 High Street, London". Pelias gives them in no useful order. If their scores are equal and the request has no focus point, the nearest one to the centre of the city comes first.
- **D79 The area with the words of the text first.** Placeholder also finds an area by an old name or a second name. It gives "Culpeper" first for "Fairfax, VA", because Culpeper had this name and has more people. If the text has only Admin areas, the areas with all the words of the text come first, and the Rescue Index does not execute. The OSM name of an area (D77) has the same effect as its displayed name: OSM has "Lianhua" for "Qinting". Before this rule, the response was an address of Fairfax.
- **D81 OSM names in autocomplete.** The server keeps a sorted list of the OSM names of the areas (D77). An area with an OSM name that starts with the text matches, as an area with this name in the Index. At most 50 areas match, the most populated first. The score uses the population that D77 corrects. The displayed names do not change. Japan: the half names of the towns go from 7.9 to 88.9 %.
- **D82 Limited requests, free probes.** The requests execute out of the network threads, at most four for each core. The others wait 5 s at most, then they get `503` with `Retry-After`. `/health/*`, `/metrics` and the status routes do not wait. Before this rule, `/health/live` took 8 s with 300 clients, and Kubernetes stops a server that does this.
- **D113 Work that fits in the memory.** The server reads its memory limit at start. The downloads in progress use at most 1/8 of it. A small memory also gives fewer requests at the same time (D82) and fewer Actors of the Router. Thus an overload gives `503`, and the system does not stop the process.
- **D161 Eight memory arenas and one optimized program.** The image sets `MALLOC_ARENA_MAX=8`. With 2, the threads waited for each other at each allocation: `/v1/reverse` used 1.9 times more processor time. The release profile compiles all the crates as one unit (`lto = "fat"`, `codegen-units = 1`). The compilation is slower (journal `2026-12-30-allocator-and-lto.md`).
- **D85 Half of the server for one client.** One client uses at most half of the requests of D82, thus two for each core. Its other requests wait, and they do not stop the other clients. The client is the address of the connection, or the last address in the header `PNEX_ATLAS_CLIENT_HEADER`. A /64 network is one IPv6 client. This rule does not limit the number of requests in a minute.
- **D86 OSM towns in the search.** Placeholder has only the WOF areas. For a text with only Admin areas, the server adds the OSM towns with this name to the areas of Placeholder. Then the population gives the order. An OSM town is never a duplicate of a WOF area. The Build makes these towns (`ingestion.md` D86).
- **D106 Answers before the end of the load.** The regions go in service one after the other, and the search works without libpostal until its model is here (§3.6). A load balancer sends requests only after the last region.
- **D151 The street of a venue.** In "pharmacie, rue de turbigo, paris", the street and the postcode add to the score of a venue (pelias/query#136). A venue in another street gets the confidence 0.8 and `match_type` `fallback` (pelias/api#1570). "Paris, Paris" has two parts with one name. Its confidence is the best one with each part alone (pelias/pelias#872). The `layers` parameter accepts all the Pelias layers. This includes the layers that the data does not have (pelias/pelias#983).
- **D154 A lower confidence when words miss.** The query of the Parser finds a Place that has only a part of the words. For "xqzzv 99", Pelias gives an address with the number 99 and the `confidence` 1. Atlas gives the same Places in the same order. But the `confidence` is at most the share of the words that the Place has (0.5 here), and `match_type` is `fallback`.
- **D155 Batch in CSV files, as Addok.** `/addok/search/csv` and `/addok/reverse/csv` read a CSV file and add the result to each row, as the plugin `addok-csv`. One file uses at most half of the cores. A file has 10 MB at most. If the house number is absent from the data, the row gets the street, not another house. If the server cannot do all the rows in 25 s, the answer is `413` with the number of rows that it did.
- **D173 The commune of the text and the letter of the country.** Many communes have the same street and number. The Place whose commune is in the text comes first: "Mersch" is also a canton with other communes. Then come the Places whose commune starts with the end of the text ("134 Route d'Arlon, Mam"). The letter of the country before a postcode is removed: "L-9663" is "9663". The Parser gets the text without the comma after the number ("9, Op der Gare").
- **D172 The venue in the area of the text.** libpostal reads "BIL, Luxembourg" as Admin areas only, and the response was the country. If the text has the name of the first area and other words, the venues with this full name come first. The other words must be in the names of their Admin areas. "NYC, USA" stays the city, because its name "New York" is not in the text. Pelias gives the area only.
- **D171 A house number with another name of the street.** The addresses have only the main name of their street, thus "10 Fräiheetsavenue" matched no address. The search finds the street by its other name (`ingestion.md` D169). Then it searches the number with the main name, 3 km or less from this street. If libpostal does not read the text, the Parser gives the number, and the words before the city are the street. The `confidence` is then 0.8.
- **D168 A country is not a copy of its city.** Pelias merges the Places with one name if a level contains the other. Thus "Luxembourg" gave the country and hid the city. Atlas keeps the two. The other levels merge as in Pelias (pelias/api#1557).
- **D159 The context of a point.** `/context` gives the facts of one position from all the Services that are on (§6.7). It is a route of Atlas with no product prefix, because no standard exists for it. A Service that is off has no part in the answer.
- **D157 The places along a route.** `/v1/along` gives the Places of a category near a line, with the time that each one adds (§6.6). It has the form of `/v1/nearby`, because Pelias has no such route. The OSM tag is also a category, for example `amenity:fuel`. The categories of Pelias do not separate a fuel station from a bank.
- **D149 A commune with its postcode.** "Namur, 5000" gives the commune Namur. The Rescue Index does not put venues or addresses before it, though the commune does not have the word "5000" (pelias/pelias#897).
- **D147 Distance 0 in the coarse reverse.** The area of a coarse reverse contains the point, thus its `distance` is 0 and its `confidence` is 1. Pelias gives the distance to the centroid of the area (pelias/api#1696).
- **D107 The world in 150 MB of memory, with a disk.** The process must not keep the data in its own memory. It reads them from the disk or from the Object store, and the OS page cache does the rest. This is the target. §7 gives the memory of today.

## 6. Interfaces

### 6.1 Routes

| Route | Pelias equivalent |
|---|---|
| `GET /v1/search`, `POST /v1/search` | same |
| `GET /v1/search/structured` | same |
| `GET /v1/autocomplete` | same |
| `GET /v1/reverse` | same, plus the Road reverse parameters (§6.2) |
| `GET /v1/nearby` | same |
| `GET /v1/place?ids=` | same |
| `GET /v1`, `/v1/attribution`, `/attribution` | same, with our credits |
| `GET /`, `/status` | same |
| `GET /health/live`, `GET /health/ready` | new: process alive, state of each Component, Artifact version |
| `GET /metrics` | new: Prometheus, see `storage.md` §6.4 |
| `GET /v1/openapi.json` | new: the OpenAPI 3.1 document of the routes that exist (`crates/server/src/openapi.json`) |

The paths ignore the case and one `/` at the end. An unknown path or method gives 404. `OPTIONS` gives 200 on all the paths.

| Parameter | Rule |
|---|---|
| `size` | 1 to 40, default 10. The Sub-queries get `max(20, 2 × size)`. |
| `layers`, `sources` | comma list, `-x` = exclusion, aliases `osm`, `oa`, `gn`, `wof`, `coarse` |
| `text` | NFKC, control chars and quotes removed, 140 graphemes maximum |
| `boundary.country` | ISO2 or ISO3 |
| other | `focus.point.*`, `boundary.rect.*`, `boundary.circle.*`, `boundary.gid`, `categories`, `lang` |
| `debug` | `1` adds `popularity` and `population` to the Features. The levels 2 and 3 give an error. The list `geocoding.debug` of Pelias is absent. |

### 6.2 Road reverse parameters

These parameters have no code yet.

| Parameter | Value |
|---|---|
| `point.lat`, `point.lon` | the last position (Pelias parameters) |
| `trace` | previous positions, oldest first: `lat,lon[,unix_time];lat,lon[,unix_time];…`, 20 points maximum |
| `heading` | optional, degrees from north, if the client has no Trace |
| `speed` | optional, km/h |
| `road.radius` | candidate distance in m, default 50, maximum 200 |

```http
GET /v1/reverse?point.lat=48.7012&point.lon=2.3521&trace=48.6995,2.3489,1733220000;48.7004,2.3505,1733220002
```

A road result has more properties: `road_ref road_class direction junction_before junction_after milestone match_confidence nearest_address`. `nearest_address` is the Pelias fine reverse result.

### 6.3 Index schema

| Field | Index Analyzer | Search Analyzer | Use |
|---|---|---|---|
| `gid` | raw, no fieldnorms | — | `/v1/place`, unique key |
| `name_<lang>` | `peliasIndexOneEdgeGram` | `peliasQuery` | autocomplete |
| `phrase_<lang>` | `peliasPhrase` | `peliasQuery` | search |
| `address_number` | `peliasHousenumber` | same | |
| `address_street` | `peliasStreet` | `peliasQuery` | |
| `address_zip`, `address_unit` | `peliasZip`, `peliasUnit` | same | |
| `parent_<placetype>` | `peliasAdmin` | same | admin match |
| `parent_<placetype>_ngram` | `peliasIndexOneEdgeGram` | `peliasAdmin` | autocomplete |
| `parent_<placetype>_id` | raw, no fieldnorms | — | `boundary.gid`, coarse ids filter |
| `cell` | raw u64, multi-value, no fieldnorms | — | geo filters, reverse |
| `lat`, `lon` | f64 Fast field | — | distance |
| `popularity`, `population` | u64 Fast field | — | Score |
| `rank` | u64 Fast field: popularity, then population, then the position in the Places table | — | doc id order (D51). Each Place has a different value, thus two Builds of the same table give the same order. |
| `layer`, `source`, `category` | raw Fast field, no fieldnorms | — | filters |
| `doc` | stored bytes, postcard, docstore zstd | — | the full Place for the output |

`<lang>` is `default` or `en`, the default request language. The views of `/v1/autocomplete` add the fields of the request language, as `toMultiFields`. An Index from before version 0.2.11 has only `default`, and the server reads it too.

Road index: `way_id`, `class`, `ref`, `name`, `oneway`, `max_speed`, `cell` (multi-value, all the Cells that the line crosses), `geometry` (stored, encoded polyline), `junctions` and `milestones` (stored).

### 6.4 Other APIs

The code is in `crates/server/src/compat.rs`. The test `tools/compare_clients.py` uses the client `geopy`.

| Prefix | Routes | API |
|---|---|---|
| `/pelias` | all the Pelias routes of this section, `/status` too (D92) | Pelias |
| `/nominatim` | `/search`, `/reverse`, `/lookup`, `/status` (also with `.php`) | Nominatim |
| `/photon` | `/api`, `/structured`, `/reverse`, `/status` | Photon |
| `/addok` | `/search`, `/reverse`, `/search/csv`, `/reverse/csv`, `/health` | Addok, the API of the French BAN |

The layer is not the same as the other geocoders in these points:

| API | Difference |
|---|---|
| All | 40 results maximum. With no language in the request, the names of the areas are in English. |
| Nominatim, Photon | A venue has its main OSM tag. If the data does not have the tag, it is `amenity=yes`. The tag of the other layers comes from the layer: a street is `highway=road`, and a city, a town or a village is `place=city`. The streets and the WOF areas have no `osm_id`. |
| Nominatim | No `xml`, thus `/reverse` and `/lookup` need `format`. No `/details`, no polygons. `include` and `exclude` give an error. `importance` is the Pelias `confidence`. |
| Photon | `osm_tag`, `include` and `exclude` see all the main tags of a place, not only the first one. The Index applies one tag or one list of tags. The rest filters the 40 best results. A tag that the data cannot have, for example `place:village`, gives an error. `query_string_filter` gives an error. The radius is 5 km maximum. |
| Addok | `postcode` filters the 40 best results. `citycode` has no effect, and the results have no INSEE code. A CSV file has no `result_citycode`. |

`/photon/api` and `/addok/search` accept a full address, or a text that the user still types. They use autocomplete first. If it finds no place, they use search. If the text has a postcode, they use search first. `/nominatim/search` does not use autocomplete.

### 6.5 Internal services (D145)

The code is in `crates/server/src/internal.rs`. In `pelias.json`, the URL of each service is `http://<host>/pelias/<prefix>`, for example `http://<host>/pelias/placeholder`.

| Prefix | Routes | Pelias service |
|---|---|---|
| `/placeholder` | `/parser/search`, `/parser/findbyid`, `/parser/query`, `/parser/tokenize` | `pelias/placeholder` |
| `/parser` | `/parser/parse` | `pelias/parser` |
| `/pip` | `/{lon}/{lat}` | `pelias/pip-service` |
| `/libpostal` | `/parse` | `pelias/libpostal-service` |

The routes have these differences from Pelias:

- The keys of a JSON object are in alphabetical order. The keys of `/parser/findbyid` are in id order, and the keys of `/pip` are in the order of the lookup, as in Pelias.
- `/parser/parse` ignores `debug`.
- `/libpostal/parse` gives `503` before the model is loaded.
- The `/demo` pages do not exist.

### 6.6 Places along a route (D157)

`/pelias/v1/along` needs the Geocoder and the Router in the same process. The code is in `crates/server/src/routing/along.rs`. The parameters are in the URL, or in a JSON body with the same names for a long line.

| Parameter | Content |
|---|---|
| `encoded_polyline`, `shape_format` | the line, as `/valhalla/route` gives it. 2,000 km at most |
| `categories` | an OSM tag (`amenity:fuel`), all the tags of a key (`tourism:*`), or a category of Pelias (`food`). It is necessary |
| `costing` | a Valhalla costing, `auto` by default |
| `max_detour_time` | the longest additional time, in seconds: 300 by default, 1,800 at most |
| `size`, `layers`, `sources`, `boundary.country`, `lang` | same as `/v1/nearby` |

Each Feature has `detour_time` (seconds), `detour_distance` and `distance_from_start` (km). The smallest detour comes first.

```mermaid
sequenceDiagram
    participant C as Client
    participant G as Geocoder
    participant V as Router
    C->>G: line and category
    G->>G: Places near the line, from their cells
    G->>V: matrix: anchor before, Places, anchor after
    V-->>G: times
    G-->>C: Places with their detour
```

- An anchor is a point on the line, each 10 km for a car. The detour is the time through the Place, minus the time between the two anchors.
- An anchor has the direction of the line. Thus it does not go to the other side of a motorway.
- Only the 500 nearest Places to the line get a time. If there are more, the response has a warning.
- The OSM tags are in the Artifacts of a Build after 0.3.0. An older Artifact has only the categories of Pelias. The response then has a warning. The filters of Photon give an error.
- A Place with no name in OSM is not in the Index, thus it is not in the response.

### 6.7 Context of a point (D159)

`GET /context?lat=49.6106&lon=6.13&lang=en`. The code is in `crates/server/src/context.rs`.

| Part | Service | Content |
|---|---|---|
| `areas` | Geocoder | the Admin areas, from the country to the smallest one: `type`, `name`, `gid`, `code` |
| `address` | Geocoder | the nearest address or street, with its `distance` in meters |
| `height` | Basemap with a Relief | the height of the ground in meters |
| `road` | Router | the nearest road for a car: `names`, `class`, `speed_limit`, `distance` in meters, `way_id` |
| `time_zone` | Router | the IANA name of the time zone at the nearest road |

- A part is absent if its Service is off. It is `null` if the Service has no data at this position.
- `speed_limit` is in km/h. It is `null` if OSM has no limit for the road, and `"none"` if the road has no limit.
- A parking or a driveway is not a road, if there is another one near.
- The Tiles of the Router have the time zones. Two zones with the same time can have one name: Luxembourg gives `Europe/Brussels`. There is no time zone at sea.
- If a Service still loads its data, the answer is `503`.

## 7. Remaining work

- Internal services (D145): `interpolation` has no routes, because the Geocoder has no interpolation (§3.4). `/libpostal/expand` needs a port of `expand_address`. `pelias/spatial` is not used by the API, thus it has no routes.

- **Open bugs of Pelias.** The journal `2026-12-29-pelias-bugs-results.md` gives the bugs that are fixed and the bugs that stay open. The user must choose for api#1677: the OSM centre of a city is ODbL data. Test the bugs of the other countries when their Artifacts are available.
- **Memory of the world (D107).** The process uses 220 MB after a start, 740 MB after a load of searches and 1.6 GB after a load of routes (journal `2026-12-24-world-on-a-vm.md`). The target is 150 MB. Find what the 492 Indexes and Valhalla keep.
- **The slowest searches of the world.** With 70 users, about one search in 20 takes more than 3 s, and some take 20 s to 40 s (journal `2026-12-25-world-on-a-small-disk.md`). Find what these requests read. Then measure a machine with 32 GB of memory.
- **First search of a word.** These values are for the world of the Week 2027-W03 on GitHub, on 2026-12-29. The server had 2 GB of memory and an empty Cache. The median is 2.3 s and the longest search takes 8.8 s. "Santiago" takes 3.1 s. The next search of the same words takes 0.2 s. The longest ones are addresses with common words: "1600 Pennsylvania Avenue Washington".
- **First long route.** With an empty Cache, a first route of 2300 km or more takes 7 s to 30 s. The limit is 30 s, thus with many users it can get `503`. The next one takes 2 s to 5 s.
- Rescue Index (D70): the server copies it in full at start (0.7 GB for France). Measure the planet.
- Find the venues and the towns that the user still types as well as Tachyon does. The figures are in the journal `2026-12-14-engines-on-the-same-texts.md`.
- Choose the other ideas to take from the other geocoders. This is the user's choice. The list is in the journal `2026-12-14-how-other-geocoders-work.md`.
- Other APIs (D69): decide if `xml` and the INSEE code are necessary.

- The Artifact has the Admin data in a first form: the areas in postcard, and the database of `placeholder` in SQLite. The server writes them into one file at the first start. This is not the final form of D8, D32 and D38. The full start takes 0.8 s on Belgium after the copy. Measure it on the planet before a change of form.
- Confirm which Pelias service took 30 min to start in production (pip-service is the most probable: it parses all the WOF polygons at start). Add its start case to the tests of §3.6.

- Analyzers (crate `analysis`): `peliasQuery`, `peliasZip`, `peliasUnit`, `peliasHousenumber`, `peliasPhrase`, `peliasStreet`, `peliasAdmin` and `peliasIndexOneEdgeGram` give the same tokens and positions as the Oracle on the golden texts (`tools/analysis_golden.py`). The synonym sets come from `pelias/schema` (`src/data/synonyms.json`). The set `custom_street` adds the ordinals 1 to 20 in letters (pelias/schema#441) and the Estonian street abbreviations (pelias/schema#508). These synonyms apply at the index, thus they need a new Build. A word with Latin and Cyrillic letters that look the same gets one script: "77а" with a Cyrillic "а" becomes "77a" (pelias/api#1636). If two results have almost the same score, the name with the accents of the text comes first. Thus "rue müller" gives "Rue Müller" before "Rue Muller" (pelias/pelias#871). The `lowercase` and `icu_folding` tables come from the Oracle Elasticsearch (`tools/es_char_tables.py`). Extract them again when the Elasticsearch version of the Oracle changes.
- Index (crate `index`): the schema of §6.3. The `cell` field keeps the S2 Cells of levels 10, 12, 14 and 16 (D7). `geo index` builds the Index of each Partition from the Places table. Each Partition has one segment. The full Belgium Index takes 258 s and 3.6 GiB (journal `2026-12-03-load-test-place-reverse.md`).
- `/v1/reverse` (`index::reverse::nearby`, `server::dedupe`): the sanitizers, the query on the `cell` field, the `boundary.country` and `boundary.gid` filters, the coarse reverse, `distance`, `confidenceScoreReverse` and `dedupe`, then the chain of `/v1/place`. The coarse reverse uses `admin::AdminIndex::lookup`, as `pelias/pip-service` does. On 300 points, the 20 nearest Places have the same distances as in Elasticsearch, rank by rank, at 1 cm (`compare_reverse`). On 276 requests, 226 responses are the same as the Oracle, and 238 if the order of Places at the same distance is ignored (`tools/compare_reverse.py`). The 65 coarse requests give the same Places, but D147 changes their `distance`. In the other responses, two Places are at the same distance and the Oracle keeps another one. Elasticsearch orders them by document number, and our Index does not have this order. Under load, the Geocoder gives 1,950 reverse requests per second, against 221 for the Oracle (journal `2026-12-03-load-test-place-reverse.md`). `boundary.country` filters on `parent_country_id` and `parent_dependency_id`. These are the ids of the WOF countries and dependencies with the asked codes. Pelias does not include the dependencies, for example Puerto Rico (pelias/api#1517).
- `/v1/place` (module `index::place`): on the full Belgium Index, the Feature is the same as the Oracle for 4,256 of 4,256 sample Places, `label` and `changeLanguage` included (`compare_place`). The names per language are read from the WOF database at each execution. Put them in the Artifact with the Coarse geocoder (D32).
- HTTP server (crate `server`, axum): all the routes of §6.1. The example `serve` opens the Index of each Partition. On the test requests (valid ids, repeated ids, each `ids` error), the response is the same as the Oracle, except `timestamp` and `attribution`. The source and layer lists come from the counts of the Index, as `type_mapping_discovery.js` does (`server::targets`). Put the counts in the Artifact manifest. The `lang` parameter and the `Accept-Language` header follow `locale` 0.1.0 and `iso-639-3` 1.2.0. `/v1/place` gives the same response as the Oracle for `lang=fr`, `nl`, `de` and an invalid code. It also does for an `Accept-Language` header. The JSON keys are in alphabetical order, not in the Pelias order.
- `/v1/search` (`server::search`, `server::fallback`, `index::search`): libpostal parses the text first. With Admin areas only, Placeholder gives the Places. With a street, `address_search_using_ids` executes with the WOF ids that Placeholder finds in the Admin parts. If it finds no address and no street, the steps of D59 and D61 execute. Then the Places of Placeholder are the response, as in Pelias. Then the Fallback query executes. As in Pelias, all the clauses of a query execute together, with `boost:address` 10 and `boost:street` 5. Then `trimByGranularity` keeps the most granular layer of the `querySize` best documents. `dedupe` does not compare the parents of a Place with no parent, as the `null` parent of Elasticsearch. Without results, the `search_pelias_parser` query executes (`server::pelias_parser`). Its `minimum_should_match` lets one word in 4 miss. The Parser (crate `parser`) gives its `parsed_text`, as `_text_pelias_parser`. `confidence` follows `confidenceScoreFallback`, which always executes in Pelias (D33).
- `/v1/search/structured` follows `structured_libpostal`, then `StructuredFallbackQuery` with the order of `trimByGranularityStructured`. Its sanitizers apply `_iso2_to_iso3` and `_city_name_standardizer`, and not `_address_layer_filter`. On 190 requests, the `query` echo is the same as the Oracle. The index has no `parent.<placetype>_a` field: the WOF ids of the Admin areas with this abbreviation replace it.
- Placeholder (crate `placeholder`): a port of `pelias/placeholder`. It builds its index in memory from the WOF databases in 2.1 s, with 46 MiB. On 8,686 texts, it gives the same JSON as the Oracle Placeholder (`tools/placeholder_compare.py`), in 95 µs against 2.8 ms. A response with only Admin areas follows the order of `pelias-sorting` (`server::sorting`), except D57 and D125. A pool of one SQLite connection per core executes the queries. For a file on the Object store, the pool has 16 connections (`storage.md` D139).
- `PNEX_ATLAS_DEFAULT_PARAMETERS` gives `api.defaultParameters` in the form of a query string. The Oracle sets the focus point on Brussels: `focus.point.lat=50.85&focus.point.lon=4.35`.
- `label` (module `index::label`): all the country schemas of `pelias/labels`, also the labels in Japanese and in Korean. The test uses the 148 labels of the Pelias tests. A GBR label ends with the nation, for example "London, England", and not with "United Kingdom" (pelias/labels#46).
- Parity of the text routes on 200 random Places (`tools/compare_text.py`), with the focus point of the Oracle. The table gives the same first result (gid), the same first label, and the same 10 first labels in the same order.

  | Route | First gid | First label | Same top-10 labels |
  |---|---|---|---|
  | `/v1/search` | 162 | 195 | 185 |
  | `/v1/search/structured` (190) | 155 | 189 | 188 |
  | `/v1/autocomplete` | 136 | 179 | 167 |
  | `search/admin`: Admin areas | 171 | 182 | 145 |
  | `search/forms` (300): address with postcode, postcode, street and locality, lower case | 207 | 282 | 265 |

  The figures are from 2026-12-15. Before D56 to D77, the first label was the same for 190 to 200 of the texts on each route. The journal `2026-12-15-differences-with-pelias.md` explains the differences of the first four lines. By label, 81 % to 99 % of the Oracle top 10 is in the top 10 of the Geocoder. A same label with another gid is a duplicate of one address, for example two units of one OA address. Elasticsearch keeps the first one in the import order, and the Index does not keep this order. The other differences are equal scores and the `interpolate` middleware of the Oracle (§3.4). This middleware changes a street into an address with the house number of the text.
- Score: the BM25 statistics are the sums of all the Partitions (`index::search::Global`), as one Elasticsearch index with `dfs_query_then_fetch`. The filters (`layer`, `source`, the parent ids) add nothing to the score. The functions join the text score as in the query of Pelias (`index::search::Combine`):
  - `search_pelias_parser` and autocomplete: the sum of the text score, the focus, the popularity and the population.
  - Fallback query and `address_search_using_ids`: the text score multiplied by the focus function.
  - Structured query: the text score multiplied by the mean of the three functions by weight, 20 at most.
- Phrase: `index::phrase::Phrase` gives the frequency of the Lucene `SloppyPhraseMatcher`, 1/(1 + distance) for each match. The synonyms of one position are one slot, as the Lucene `MultiPhraseQuery`. On 278 (clause, document) pairs of the Oracle, the frequency is the same 273 times (`tools/compare_phrase.py`). The 5 other pairs are one query where Elasticsearch `_explain` finds no match.
- `minimum_should_match` (`index::search::match_min`): with 2 required clauses or more, the candidates come from the `n - required + 1` clauses with the lowest document frequency, and the other clauses go to each candidate. The score is the same as the tantivy `BooleanQuery`.
- Top documents (`index::search::top`): each text score has a highest final score. It uses the largest popularity and population of the segment, and a distance of 0. A document whose text score cannot reach the current `querySize`-th final score does not get the functions (`Weight::for_each_pruning`). The order is the order of `TopDocs`.
- MaxScore (`index::search::pruned`): the `search_pelias_parser` query has one clause per term, each with a highest score (`boost * (1 + K1) * idf`). The clauses with the lowest highest scores, together not above the threshold, cannot make a document enter alone. The candidates come from the other clauses. The scores and the order are the same as without the pruning.
- Partitions: the `querySize`-th final score of the previous Partitions is the floor of the next one (`top` argument `floor`).
- On `search/forms`, the first two changes take the p95 latency from 223 ms to 45 ms, and the maximum from 919 ms to 141 ms. The parity does not change.
- `cross_fields` (`server::search::cross_fields`): the terms of one position in all the fields share one document frequency, as Lucene `BlendedTermQuery` (`index::search::Blended`). The smallest token count of the fields with the term caps it, for example `name.en`.
- Field length: as Elasticsearch (`discountOverlaps`), the length of a field does not count the tokens at the same position, for example the synonyms of `address_street`. The crate `tantivy` is patched for this (`vendor/tantivy/PATCH.md`). On the 278 pairs, the phrase score is the same as the Oracle to 1.1 %. The remaining difference is the number of documents of the idf (`Global` counts all the documents, Elasticsearch counts the documents with the field).
- Autocomplete: add `max_character_count_layer_filter` if a configuration sets `api.autocomplete.exclude_address_length` (the Oracle does not).
- `/v1/nearby` gives the same response as the Oracle on the test request. `/v1/attribution` and `/v1` give a fixed list of sources: build it from the Artifact manifest. `/health/ready` has no state per Component yet (D39). `/metrics` gives the requests per route and the documents per Partition: add the Cache metrics of `storage.md` §6.4 with the Cache.
- `/v1/search` sanitizers (`server::sanitize`): all the sanitizers of `sanitizer/search.js` except `geonames_warnings`, and the request language. On 60 test requests, 57 give the same `query` fields, errors and warnings as the Oracle (`compare_search_sanitize`). In the other 3, the text is empty or repeated. There, the Oracle gives the text error two times, because the Pelias parser stage executes the text sanitizer again. The Geocoder gives it one time (D68, pelias/api#1621). `boundary.country` uses the ISO table of `isocountry`, not the table of `helper/iso3166.js`.
- libpostal (crate `postal`): the Rust port of the parser (D52). `geo run` takes the model from the Artifact. In the tests and in the example `serve`, `PNEX_ATLAS_LIBPOSTAL_DATA` names the model folder. The model loads in 30 ms, with a memory map. It uses 20 MiB of RAM and 1.2 GiB of page cache. A parse takes 9 µs to 21 µs, as in the C library, with no lock. With the feature `c-oracle`, the build links `libpostal.a` from `PNEX_ATLAS_LIBPOSTAL_DIR`. The tests compare the port with it.
- Parser (crate `parser`): a port of `pelias/parser` 5.0.0. On 5,518 texts, it gives the same solutions as the JS Parser (`tools/parser_compare.py`), 5 times faster. On the 337 texts where the Oracle uses the Parser, the `parsed_text` is the same 333 times. In the 4 other cases, libpostal and the Fallback query of the Geocoder find a result. Autocomplete uses it as its text sanitizer, before `_address_layer_filter`, as in Pelias. Then `_tokenizer` and the views `admin_multi_match_first` and `admin_multi_match_last` use its `parsed_text`.
- libpostal in Rust (D52). `postal::parse` gives the same result as `parse_address` of the C library on 13,444 texts. The example `port_parse` and the test `parse_as_c` compare the two. D53 will replace it.
- New parser (D53), in this order:
  1. Test set: 13,358 Belgian addresses with known answers. libpostal gives all the fields correct for 93.9 % of them (journal `2026-12-12-parser-test-set-belgium.md`, example `eval`).
  2. The crate `addrparse` is the new parser: a small transformer on CPU, trained in Rust with `candle` on the BOSA OA addresses. It gives all the fields correct for 99.9 % of the test set (journal `2026-12-12-addrparse-belgium.md`). The binary contains the packed model: 9.2 MB, the table of the parts in int8 (D54). Latency: 15 µs per parse, against 9 µs for libpostal in C (journal `2026-12-12-addrparse-latency.md`).
  3. Train the other forms of a query: a place alone, a venue name, a country. The model knows 5 labels only, and the server reads more labels of libpostal.
  4. Replace the crate `postal`. Remove the libpostal model from the Artifact and the port of D52.
  5. The user must choose the scope of the training data: the world, Europe or the countries of the Artifact.
  6. Interpolation: Pelias uses `expand_address` for the street forms. Choose what replaces it.
- **Sizing charts.** An operator knows the latency that is necessary, the number of users in one second, and the limit of requests in front of the server. For these values, the charts must give the resources and the topology. Do these steps in this order:
  1. Use one VM with 16 cores and 64 GB for the server, and a second small VM for the load generator (`tools/load`). The figures of the laptop are not a reference. The user approves the cost first.
  2. Limit the container to 1, 2, 4, 8 and 16 cores. Then limit its memory to 1, 2, 4, 16 and 64 GB. Use the Cache limits of `deployment.md` §3.5. Test the world and one country.
  3. For each size, increase the requests in one second until the p95 latency or the `503` responses are too many. Record the p50, the p95, the memory, the processor and the reads of S3.
  4. Measure search, autocomplete, reverse and routes separately, with an empty Cache and with a full Cache.
  5. Measure the number of requests of one user, for example for one address in autocomplete. The charts use it to change users into requests.
  6. Do the test again with 1, 2 and 4 pods, to see if the capacity follows the number of pods.
  7. Put the charts in `deployment.md`, and the measures in a journal.
- **Benchmark of the world against Pelias, Tachyon, Photon and Nominatim.** Do it after the sizing charts. Before the user makes the VM, read the disk, the memory and the import that each engine needs in its documentation.
  - One engine at a time is on the VM, with the settings that its authors recommend, the same texts and the same load.
  - Measure the latency, the memory, the disk, the time of the installation, and the number of correct first results.
  - The journal must also give the cases where Atlas is slower or less correct.
- Measure p95 latency in each Cache profile (`storage.md` §3.1), with `tools/load` (`k6`). On the local disk, after the full copy, the p95 is 5 ms to 13 ms on the text routes (journal `2026-12-15-belgium-measures.md`).
- Interpolation size: Pelias uses about 176 GB for the planet, and its temporary files filled the production disk (analysis journal §7). Measure our size on France. Do not copy the address points into a second store: the address Places are already in the Index.
- Road reverse: collect a test set of real Traces (motorway next to a service road, interchange, tunnel, bridge over a street). The user has field cases from Pelias in production.
- Road reverse: which road classes go in the Road index (`motorway`, `trunk`, `primary` at least) and the size of the index for the planet.
- Index size, Belgium (journal `2026-12-11-index-size-belgium.md`): the store is 35 % of the Index, the edge n-grams 30 % and the fieldnorms 19 %. D51 takes the changes with no cost.
  - Without the edge n-grams (`e2`): −30 %, but a prefix query on the term dictionary is 57 times slower at p50 and 137 times at p95. The user must choose between the two. Measure the autocomplete parity of each option after the port of autocomplete.
  - The sorted doc ids (D51) permit an early stop only for an order by importance, not for the Pelias order.
- Open choice: on Belgium, only 6 of the 847 `acceptance-tests` pass on the Oracle (`docs/journal/2026-12-11-acceptance-tests-belgium.md`). Requirement 2 needs a test set of real Belgian queries, or a country with more tests.
- The Fallback clauses on the Admin layers find a city when the street is unknown. A text with no street and no Admin area still needs all its words: the Parser query of Pelias does not.
- Quality (journals `2026-12-12-search-around-the-commune.md` and `2026-12-12-names-of-small-communes.md`): 95.3 % of correct first results on France, 89.1 % on Belgium. The next steps:
  - Venues (journal `2026-12-13-venues-by-full-name.md`): 87 % to 89 % on France with the commune. "Gare de Lyon Part-Dieu" is still wrong, because OSM has the name "Lyon Part-Dieu".
  - Autocomplete (journal `2026-12-13-autocomplete-address-and-commune.md`): 90 % to 95 % for an address with the start of its commune. The start of a street name with a focus point gives 62 % on Belgium and 75 % on France. Many of these texts are too short to have one correct answer.
  - The autocomplete text "10 rue de riv" gives Lille before Paris when there is no focus point.
  - A house number that does not exist can give an address of another commune: 2.3 % of the texts on France, 6.5 % on Belgium.
  - The `search_pelias_parser` query is the slow step: 49 ms at p99 on France, 312 ms at most. The slow texts have no street that libpostal knows.
  - The start of `serve` takes 53 s on France.
- Backlog (not designed): typo pre-filter with 64-bit letter masks. Word bloom filter per Partition. A new request of the same `session` replaces the old one. libpostal loaded only when `/v1/search` is on.
