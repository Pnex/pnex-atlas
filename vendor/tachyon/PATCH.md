# tachyon 0.2.1, patched for pnex-atlas

This is the library of https://github.com/marselnenaj/tachyon at the revision `02ac570` (`src` without `main.rs`, `Cargo.toml`), with these changes:

- `src/world.rs`: `World` keeps only the cells with data. The full list of the cells takes 259 KB for each `World`, thus 127 MB for the 492 Rescue Indexes of the world.
- `src/format.rs`: `Shard::open` gives the advice `Random` for the `mmap`. Else each small read takes up to 8 MB from some disks.
- `src/format.rs`: `Shard::will_need` asks the disk for the bytes of `may_have_word` and of `covers`, with no wait. Else a search waits for thousands of reads, one after the other.
- `src/format.rs`: `Shard::keep_filters` copies these bytes to the memory.
- `src/format.rs` and `src/search.rs`: `will_need_scan`, `will_need_words`, `will_need_adms` and `will_need_entries` ask the disk for large parts before their use. Else each 4 KB is one read.

To update the crate, copy the new version, then apply the same changes.
