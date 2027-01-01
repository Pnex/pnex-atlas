# valhalla 0.7.8, patched for pnex-atlas

This is the source of the crate `valhalla` 0.7.8 from crates.io, with five changes:

- In `src/baldr/graphreader.cc`, the function `atlas_set_tile_hooks` gives two functions to the reader of the Tile extract. Valhalla calls `acquire` before it reads a Tile, and `release` after its last use. Thus the file can have holes, and the application copies a Tile when a route needs it (`docs/architecture/routing.md` D109). If `acquire` gives a null pointer, the request fails. With no hooks, nothing changes.
- In `valhalla/midgard/sequence.h`, `tar` maps its file with `POSIX_MADV_RANDOM`. The read-ahead of a disk can be 8 MB, and each access then read 8 MB.
- In `src/thor/triplegbuilder.cc`, the function `TilesOfPath` gives the Tiles that the leg of a route will read to the function `ahead` of the application. Without it, Valhalla waits for them one after the other.
- In `src/thor/bidirectional_astar.cc`, `Init` estimates the rest of a bicycle route of more than 100 km at the average speed (`docs/architecture/routing.md` D138). Valhalla uses 2 times this speed.
- In `valhalla/thor/edgestatus.h`, the arrays of `EdgeStatus` come from `mmap`. The system gives the memory of a page at its first use. With `new`, one matrix with 40 places near Paris used 490 MB.

To update valhalla, copy the new version, then apply the same changes.
