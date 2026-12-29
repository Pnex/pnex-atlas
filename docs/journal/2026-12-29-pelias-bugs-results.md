# Open Pelias bugs on Atlas: results (2026-12-29)

This journal gives the result of the tests and the fixes for the bugs of `2026-12-29-pelias-bugs.md`. The tests used the Oracle (Pelias Belgium) and Atlas `geo run` with the public Artifacts of 2027-W03 (`be`, `fr`, `cr`, `tk`, `caribbean`, `fi`, `us-ny`, `gb`).

## Fixed on main

| Issue | Fix | Commit |
|---|---|---|
| api#1621 | One sanitizer error for each fault | bcad624 |
| pelias#931, parser#169 | The typographic apostrophe is `'` | bcad624 |
| api#1696 | The coarse reverse gives the distance 0 (D147) | bcad624 |
| api#1589 | The whole postcode as a phrase in autocomplete | bcad624 |
| api#1517 | `boundary.country` accepts a dependency | bcad624 |
| pelias#916 (part) | The current ids in the WOF hierarchies (D146) | 65f1a1f |
| api#1491 | "starbucks, brooklyn": a borough is a city | 65f1a1f |
| schema#441, schema#508 | Ordinals in letters, Estonian street words | 65f1a1f |
| api#1660 (part), pelias#897 | The layers of the caller, a commune with its postcode (D149) | 2de62a3 |
| pelias#949 | A French département is also its number (D150) | c618256 |
| pelias#995 | Tokelau is TKL, not NZL (D150) | c618256 |
| pelias#895 | A dependency has the confidence of its level | c618256 |
| labels#46 | A GBR label ends with the nation | 44ba3a7 |
| pelias#916 | The bbox across the antimeridian | 44ba3a7 |
| postal-cities#13 | The first postcode of "75001;75002" | 0b17988 |
| openstreetmap#524 | A radio antenna is not a venue | 0b17988 |
| whosonfirst#553 | No WOF names in the language `und` | 0b17988 |
| api#1636 | One script for a Latin and Cyrillic word | ff2e796 |
| pelias#871 | The accents of the text first | ff2e796 |
| pelias#936 | The city of the address file in La Réunion | 7f3f56a |
| api#1497 | `phrase.<lang>` in the first admin view | 59bb5fc |
| parser#152 | "Charlottenburg" is not a street | 5efd8cf |
| api#1570, query#136 | The street of a venue (D151) | 143105f |
| pelias#872 | "Paris, Paris" has the confidence 1 | 1f3fd4b |
| pelias#983 | `layers=-empire` is valid | 1f3fd4b |

The fixes in the ingest and in the analyzers need a new Build. These are D146, D150, the synonyms, the homoglyphs, the postcodes, the antennas and the `und` names. The other fixes work with the Artifacts of 2027-W03.

## Correct on Atlas with no change

| Domain | Issues |
|---|---|
| API | api#1584, api#1544, api#1673, api#1460, api#1558, api#1424, api#1500, api#1448 |
| Parser | parser#177, parser#134, parser#135, parser#194, parser#136, parser#182, parser#189, parser#162, parser#139 |
| Other | pelias#330, pelias#164, pelias#929, pelias#860, pelias#883, pelias#484, pelias#894, pelias#913, placeholder#252, docker#393, docker#297, model#125 |

## Not changed

- api#1660: a new name for `state` breaks the Pelias clients (D68).
- pelias#924, documentation#275: Gustavia and Åland are dependencies with no country. This is correct for the Pelias team.
- whosonfirst#551, parser#196: no fault in the responses.
- api#1729, pelias#537: Atlas has no interpolation yet. They are requirements of `run.md` §3.4.

## Open

- api#1677: the centre of a big city is the WOF label point. The OSM `place` node is better, but it is ODbL data, and the WOF Places are in the Partition `open`. The user must choose.
- Data limits: "Ixelles, 1050" (WOF has only the neighbourhood Elsene), wof-admin-lookup#320 (WOF polygons in Hanoi), placeholder#215.
- To test with the data of other countries: api#1459 (USA, Pennsylvania), pelias#939 (Brazil), api#1648 (Geonames), pelias#908 and pelias#880.
- Not fixed yet, in the Run: pelias#862, query#142, api#1557, pelias#178, pelias#618, api#1678, pelias#982, pelias#956.
- Not fixed yet, in the Parser: parser#151, parser#181, parser#112.
- Not fixed yet, in the data: pbf2json#96, polygon-lookup#55, spatial#9, openaddresses#480.
