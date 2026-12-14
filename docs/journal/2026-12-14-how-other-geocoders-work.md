# How the other open source geocoders work

Date: 2026-12-14.

## Summary

This record explains the design of ten open source geocoders. We read their code and their documents. We did not start them, so each figure below comes from its project. Three new Rust projects are near to our goals: `texspace`, Tachyon and open-geocode. The two that give their number of records use 7 to 10 times less disk than us for each one.

## Method

- `graphify` made one graph of the code for each repository. The graphs are in `~/.graphify/repos/<owner>/<name>/graphify-out/`. They contain the code, not the meaning of the documents.
- Commits: cairn `c7425aa`, tachyon `02ac570`, open-geocode `3db2850`, texspace `d67b437`, airmail `b15e48e`, headway `76a654e`, photon `bca194d`, Nominatim `29c18d6`, addok `d928b9e`, gisgraphy `afb10ea`.

## The ten projects

| Project | Language, storage | How it finds a place |
|---|---|---|
| texspace | Rust, its own files, read from S3 or from the disk | It finds the area of each part of the text, then it keeps the places where the areas meet |
| Tachyon | Rust, one `mmap` file per country | It starts from the rarest word, and it reads the most important places first |
| open-geocode | Rust, tantivy and its own sections in one file | Its own parser gives some readings of the text. It tries the most probable reading first |
| Cairn | Rust, tantivy and tiles | One text query on the names, then boosts |
| Airmail | Rust, tantivy on S3 | One query with all the groups of words of the text |
| Photon | Java, OpenSearch | One query on n-grams, names and house numbers, with no parser |
| Nominatim | Python, PostgreSQL | It makes some searches with a penalty each, and it stops when the next ones are too bad |
| Addok | Python, Redis | It crosses the lists of the rare words, then it removes one word if there is no result |
| Gisgraphy | Java, Solr | Not read in detail |
| Headway | a full map application | It uses Pelias |

## Cairn

- Cairn uses `axum`, tantivy and one `tar`, as we do. One person writes it. It is alpha.
- Its tantivy schema has the name, the prefixes of the name, the phonetic codes and the trigrams. It has no field for the street, the house number or the city.
- `/v1/autocomplete`, `/search` and `/reverse` accept some Pelias parameters. `/v1/search` has its own parameters.
- It reads a local folder. It does not read S3.
- Its speed test has only city names and postcodes, with no address. Its Pelias had no Admin lookup.
- Its "99 % recall" counts each response that is not empty. It does not check that the place is correct.

Thus its figures do not show that it is better than Pelias on addresses.

## Size for each record

| Project | Data | Size | Bytes for each record |
|---|---|---|---|
| texspace | planet, 632.6 million | 18 GB | 28 |
| open-geocode | planet, 630.9 million | 26.3 GB | 42 |
| PNeX Pelias | France, 36.8 million | 10.1 GiB | 295 |

The contents are not equal: our Index keeps the full Pelias document and the prefixes of each language. Tachyon uses 9.5 GiB for the OSM planet, but it does not give the number of its records.

Why their files are smaller:

1. **The areas are stored one time.** In Tachyon, a place has the number of its group (city, county, region, country). We write the parent names again for each Place. On Belgium, the parent fields were about a third of the first Index.
2. **A house number is a small part of its street.** Tachyon uses 3 to 4 bytes for it. For us, each address is a full document.
3. **The records follow the map** (texspace and open-geocode). Neighbours are near in the file, so the differences are small.
4. **The coordinates are integers.** We use `f64`.

## Reads from S3

| Project | Design |
|---|---|
| texspace | Each block has 16 KB to 32 KB. One small root gives the position of each block. The project says 2 to 3 steps for a cold query |
| Airmail | tantivy, with blocks of 2 MiB. It starts all the parts of the query at the same time, to load them |
| PNeX Pelias | tantivy, with a local file. One search on France asks for 237 MiB on average |

A tantivy index reads full lists, and the lists of common words are large. We think that this is the main cause of our slow start on France. The design of texspace avoids these reads, but it needs a new search engine.

## Quality

MESSY STREETS is a public test with 959 addresses from the web. The figure is the share of first results in the correct cell of about 0.6 km.

| Geocoder | Share | Source |
|---|---|---|
| Google | 88.3 % | paper |
| texspace | 82.8 % | its authors |
| open-geocode | 78.0 % | its authors |
| Pelias | 67.8 % | paper |
| Photon | 62.8 % | paper |
| Nominatim | 55.6 % | paper |

The data are not the same: the new projects add OpenAddresses and other sources. Their authors measured their own results.

## Ideas for PNeX Pelias

| Idea | From | Expected effect | Effort |
|---|---|---|---|
| Put MESSY STREETS in our tests | open-geocode, texspace | A public comparison with the others | small |
| Store each group of areas one time | Tachyon | A smaller Index, fewer bytes from S3 | medium |
| Keep the house numbers in the street | Tachyon, texspace | A much smaller Index | large |
| Wikipedia importance for the order of the names | Nominatim, Tachyon | Better first result for a name | medium |
| Typo search only for a word with no exact match | texspace, Tachyon | Typos with no cost for the other texts | medium |
| A second reading of the text, if the first one fails | open-geocode, Nominatim | Fewer errors of the parser | medium |
| A time limit for each search | open-geocode | No very slow request | small |

The typo search and the second reading change the results of Pelias. Thus they must stay an improvement that applies only when Pelias finds nothing.

## Not checked

- We did not start these servers, and we did not measure them on our texts.
- The projects texspace and Tachyon are some weeks old. One person makes most of the changes in each one.
- texspace does not give the number of bytes for one query.
