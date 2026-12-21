# Memory of the OSM Stages on France

Date: 2026-12-21. Source: the France PBF of 5.1 GB. Machine: the laptop. A temporary program called the functions of the `ingest` crate one after the other. It read `RssAnon` every 4 seconds. Thus a short peak between two reads can be absent.

| Step | Largest anonymous memory |
|---|---|
| WOF areas and `AdminIndex` | 0.4 GiB |
| `osm::streets::write` | 1.8 GiB |
| `osm::read`, 9.1 million Places | 1.6 GiB |

## Result

- The full `geo ingest` of France uses 10.4 GiB. The two OSM steps use less than 2 GiB. Thus the largest part of the memory is not in the OSM lists. The journal `2026-12-14-memory-of-the-ingest.md` gives the known cause: the C allocator keeps memory that the program does not use.
- The planet PBF has 89 GB, 17 times France. If the OSM lists grow with the PBF, they need about 25 GiB for the planet. This is an estimate from one region.
- A machine with 64 GB can then read the planet PBF in one file. The continent extracts and their duplicates at the borders are not necessary for the OSM steps.
