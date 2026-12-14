# Why Tachyon builds Belgium in 37 s

Date: 2026-12-14.

## Summary

Tachyon builds Belgium in 37 s from the same OSM and OA files as PNeX Pelias. The files are the same, but the work is not. Tachyon indexes 528,334 entries, and we index 12.8 million Places. This record explains the difference and lists five ideas for our Build. The user decided one point, the compression. The ideas are open.

## Method

- We read the code of Tachyon at commit `02ac570` (`src/osm.rs`, `src/build.rs`, `src/format.rs`).
- The figures of Tachyon come from the output of its build on our machine, with 12 threads.
- Our figures come from the journals `2026-12-03-ingest-benchmark-belgium.md` and `2026-12-11-index-size-belgium.md`. The measures are not from the same day, and the load of the machine was different.

## Output of the Tachyon build

| Item | Value |
|---|---|
| Elapsed time | 37 s |
| CPU time, all threads | 85 s |
| Entries | 528,334 (15,661 places, 48,419 streets, the rest are objects) |
| House numbers, in their street | 5,394,780 |
| Different words | 387,078 |
| File | 83.1 MB, written in 3.1 s |

## Differences

| Topic | Tachyon | PNeX Pelias |
|---|---|---|
| Address | One number in the list of its street. The same number from OSM and OA is there one time. | One document for each address of each Source |
| Admin areas | Each group of areas is there one time. An entry keeps the number of its group. | Each document contains and indexes its full Hierarchy |
| Texts | Each text becomes a number when the build reads it | Full texts in each Place |
| Output | One file | The Places table (zstd 19), then the Index reads this table |
| OSM nodes | It keeps only the necessary nodes, 16 bytes each | All the nodes are in memory. The peak was 10.7 GiB. |

Tachyon does not keep the Pelias gids, the WOF ids and the OA id of each address. It keeps the coordinates in steps of 0.00001 degree, about 1 m. Thus its time and its size are not the cost of the same result.

## Ideas for our Build

| No. | Idea | Expected gain | Risk for the Pelias results |
|---|---|---|---|
| 1 | Write the Places table apart from the Index, with the same compression | Up to 140 s of wait, the measured cost of zstd 19 | None |
| 2 | Give the Places to the Index directly, and do not read the table again | Not measured | None |
| 3 | Keep each group of Admin areas one time | The `parent_*` and raw fields are about a third of the Index (1,190 of 3,691 MiB, before D51) | Medium. The scores on the `parent_*` fields change. |
| 4 | Prepare the best Places of the frequent prefixes | Faster autocomplete, not measured | Low, if the order stays the same |
| 5 | Put the house numbers in their street | The largest gain in time, size and speed, not measured | High. Each address must keep its gid, and a large part of the search changes. |

For the planet, we can also keep only the necessary OSM nodes. This decreases the memory of the Build.

## Decision of the user

The strong compression of the Places table stays. The size is more important than the time of the Build, because the volume is very large. A stronger compression is possible if it is necessary. Thus a lower zstd level is not an option, and the Build time of Tachyon is not a target for this step.

## Open questions

- Which ideas do we take, and in which order? This is the user's choice. The proposal is 1 and 2 first, then 3 with a check of the 364 requests of `tools/compare_http.py`. Idea 5 comes after the measures of the others.
- What gain in speed do the ideas 3 to 5 give? The Pelias queries on the Index take 63 % of the time of a correct text (journal `2026-12-14-engines-on-the-same-texts.md`). We did not measure a change of these queries.
