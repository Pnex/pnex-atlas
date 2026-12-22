# The Zones in one file of the Cache

Date: 2026-12-22. Before, the Cache held each Zone, and then one file with the Tiles of all the Zones. The server now copies each Zone directly to its place in this file.

Valhalla reads `index.bin`, the first entry of the Tile extract, and then uses only its positions. Thus the server writes one index, and the Tiles of a Zone stay at their place.

## Test

The data is the six Zones of Greece of the journal `2026-12-21-zones.md`. One server had these Zones, and the other server had the one file of Greece.

| Measure | Value |
|---|---|
| Size of the six Artifacts | 539 MB |
| Size of the Cache | 539 MB |
| Same responses to `/route` | 3,667 of 3,667, with 966 ferries that go across a line |
| Same matrices, isochrones and `locate` | 300 of 300 |
| Median time | 17.6 ms, and 18.0 ms with one file |

- We stopped the server with `SIGKILL` 0.7 s after its start, during the copy. It continued, and the responses above come from this server.
- One Zone alone also uses its size one time.

A Swap still needs the space of two versions.
