# tantivy-columnar 0.27.0, patched for pnex-atlas

This is the source of the crate `tantivy-columnar` 0.27.0 from crates.io (`src`, `Cargo.toml` without the benches and the dev-dependencies), with one change (`docs/architecture/storage.md` D115):

- `src/dynamic_column.rs` opens a numeric column with `touch::view`, and the readers in `src/column_values/u64_based` and `src/column_index/optional_index` call `touch::touch` before they use its bytes. `blockwise_linear.rs` keeps the position of one block of 16, not all the blocks in memory. The columns of the other types are read in full, as before. Without a small Cache, these calls do nothing.

The test is `crates/storage/src/lazy.rs`: it compares each kind of query and of column with the direct read.
To update the crate, copy the new version, then apply the same change.
