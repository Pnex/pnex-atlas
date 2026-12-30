# tantivy 0.27.0, patched for pnex-atlas

This is the source of the crate `tantivy` 0.27.0 from crates.io (`src`, `Cargo.toml` without the examples, tests and benches), with five changes:

- `src/postings/postings_writer.rs` `index_text`: the field length (fieldnorm) does not count a token at the position of the previous token. Lucene does the same with `discountOverlaps` (the default of `BM25Similarity`). The total number of tokens of the field, thus `avgdl`, still counts all the tokens, as Lucene `sumTotalTermFreq`.
- `src/postings/postings_writer.rs` `index_text`: the field length is the one of the longest value of the field, plus 1 if the field has more values. Lucene counts the tokens of all the values, thus a Place with many other names has a lower score (pelias/pelias#862, D170).
- `src/query/bm25.rs` `max_score`: the upper bound of the score is the limit for an infinite term frequency. The previous bound was too low when the term frequency is more than the field length, thus a top-k query could miss the best document. `src/query/term_query/term_scorer.rs` has the new expected values in its tests.
- `src/fieldnorm/packed.rs`: the fieldnorm file has blocks of 512 documents with 0, 1, 2, 4 or 8 bits for each document, not always one byte. The file is about 9 times smaller. The reader also accepts the files of tantivy. The test is in `crates/index/src/lib.rs`.
- `src/termdict/fst_termdict`, `src/fieldnorm`: the readers open the file with `touch::view` and call `touch::touch` before they use its bytes (`docs/architecture/storage.md` D115). Without a small Cache, these calls do nothing.

Upstream pull request for the first two changes: https://github.com/quickwit-oss/tantivy/pull/3356. There, the first change is an option.

To update tantivy, copy the new version, then apply the same changes. Build the Index again after a change of this crate.
