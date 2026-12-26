# tachyon 0.2.1, patched for pnex-atlas

This is the library of https://github.com/marselnenaj/tachyon at the revision `02ac570` (`src` without `main.rs`, `Cargo.toml`), with two changes:

- `src/world.rs`: `World` keeps only the cells with data. The full list of the cells takes 259 KB for each `World`, thus 127 MB for the 492 Rescue Indexes of the world.
- `src/format.rs`: `Shard::open` gives the advice `Random` for the `mmap`. Else each small read takes up to 8 MB from some disks.

To update the crate, copy the new version, then apply the same changes.
