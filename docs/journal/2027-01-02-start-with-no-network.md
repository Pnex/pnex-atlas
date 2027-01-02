# Start with no network (2027-01-02)

## Summary

We started the Geocoder, the Router and the Basemap of Vermont with no network (`docker run --network none`). Local files (`file://`) work with no change. With names (`us-vt`) and a full Cache, the version 0.6.6 stopped. D192 (`storage.md`) corrects it.

## Measures

The server was on a laptop, with the public files of the Week 2027-W05. Each test asked for two searches, one autocomplete, one reverse, the credits and one route of 90 km.

| Start | Version | Result |
|---|---|---|
| `file://`, empty Cache, no libpostal model | 0.6.6 | Ready in less than 1 s, all the answers correct |
| `file://`, empty Cache, `PNEX_ATLAS_LIBPOSTAL_DATA` | 0.6.6 | The same |
| Names, full Cache | 0.6.6 | The process stops after about 35 s |
| Names, full Cache | D192 | Ready in 59 s, all the answers correct |
| Names, `PNEX_ATLAS_CACHE_SIZE=1GB` | D192 | Ready in 52 s, all the answers correct. The Cache had the Blocks that these requests need |

The time before the ready state is the time of the tries on the network.

## Network accesses at a start

| Access | With no network |
|---|---|
| Channel of each name | The Cache gives the last one |
| Manifest of each Artifact | The Cache gives the last one |
| Small entries: credits, lists of the regions, metadata of the Index, `joints.bin` | The Cache gives them |
| List of the Tiles of the Router, with a limit of the Cache | The Cache gives it |
| libpostal model | The Cache has it after the first start. Else the search uses only the Parser, and the server tries again |

## Not tested

- The world, and a region in several Zones.
- The Map tiles: only the ready state of the Basemap.
- A network that does not answer and gives no error. Each try then waits for its time limit, thus the start takes longer.
