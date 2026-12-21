# The Build of France with the merged communes (2026-12-21)

## Summary

We made the Artifact `2026-W53` of France. It is the first one with the format of `geo run`. On 6,477 texts, 97.7 % have a correct first result, and the record of 2026-12-12 had 95.3 %. The Build gives a name to 244 merged communes (D87).

## Build

| Measure | Value |
|---|---|
| Places | 37.5 million: 26.2 million `open`, 11.3 million `odbl` |
| Ingest | 760 s |
| Index and Rescue Index | 1,037 s |
| OSM names, with the merged communes | 81 s |
| Pack | 138 s |
| Artifact | 12.9 GB |
| Start of `geo run`, local file | 8 s |

The Build had about 10 cores, with other programs on the machine. The disk had 40 GB free at the start and 26 GB at the lowest point. `geo index` now deletes each Index file after its copy. With the Index two times on the disk, this Build did not have the space.

No layer lost Places compared with `2026-W51` (D84).

## Quality

| Form | First result |
|---|---|
| `{n} {s}, {z} {c}` | 100.0 % |
| `{n} {s} {c}` | 99.4 % |
| `{n} {s}, {c}` | 99.8 % |
| `{s} {n}, {c}` | 99.4 % |
| `{s}, {c}` | 97.2 % |
| `{s} {c}` | 97.6 % |
| `{s}, {z} {c}` | 98.9 % |
| `{c}` | 89.0 % |
| All | 97.7 % |

With a house number that the street does not have, 2.4 % of 3,021 texts give a wrong address.

90 texts have the name of a merged commune, and 89 have a first result near the correct point. The error is "La Haye": the result is another town with this name. "Lamballe-Armor" gives "Lamballe".

## Limit

The gain from 95.3 to 97.7 % comes from all the changes since 2026-12-12. We did not measure the part of D87 alone on France.
