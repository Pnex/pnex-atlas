# tantivy-fst 0.5.0, patched for pnex-atlas

This is the source of the crate `tantivy-fst` 0.5.0 from crates.io (`src`, `Cargo.toml` without the benches and the dev-dependencies), with one change (`docs/architecture/storage.md` D115):

- `src/raw/node.rs`: a node reads its bytes with `touch::touch` before each use. Without a small Cache, these calls do nothing.

The test is `crates/storage/src/lazy.rs`: it compares each kind of query and of column with the direct read.
To update the crate, copy the new version, then apply the same change.
