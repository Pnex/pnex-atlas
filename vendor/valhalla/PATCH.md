# valhalla 0.7.8, patched for pnex-atlas

This is the source of the crate `valhalla` 0.7.8 from crates.io, with one change in `src/baldr/graphreader.cc`:

- The function `atlas_set_tile_hooks` gives two functions to the reader of the Tile extract. Valhalla calls `acquire` before it reads a Tile, and `release` after its last use. Thus the file can have holes, and the application copies a Tile when a route needs it (`docs/architecture/routing.md` D109). If `acquire` gives a null pointer, the request fails. With no hooks, nothing changes.

To update valhalla, copy the new version, then apply the same change.
