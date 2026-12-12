# addrparse: first model on Belgium (2026-12-12)

## Summary

The first model of the crate `addrparse` (`run.md` D53) gives all the fields correct for 99.9 % of the Belgian test set. libpostal gives 93.9 %. The model is slower than libpostal in C: 112 µs against 9 µs per parse.

## Model

- Words: the runs of characters between spaces, commas and semicolons. One label per word: `road`, `house_number`, `postcode`, `city`, `unit`.
- Word vector: the sum of the embeddings of hashed parts. The parts are the word, its character n-grams (2 to 4), its shape, its position and the commas near it. Table: 131,072 rows of 64 values.
- Context: two layers of self-attention, 4 heads, dimension 64.
- File: 34 MB of safetensors (f32).
- Parse: a forward pass in plain Rust (`addrparse::Parser`). The test `fast_scores_as_candle` compares it with the candle model.

## Training

- Data: 753,862 texts from the BOSA OA files, with `eval train <OA folder> 10`. The addresses of the test set are not in it. A quarter of the texts are in lower case, and a third have no commas.
- Tool: `cargo run --release -p addrparse --example train -- train.jsonl model.safetensors 2`.
- AdamW, learning rate 0.003 with a linear decay, batches of 128 texts, 2 epochs.
- Time: 15 min 37 s on the laptop (16 threads).
- A step takes only the rows of its batch from the table of the parts. A lazy Adam updates these rows. With the full table in candle, a step takes 12 times longer.
- The `LayerNorm` of `candle_nn` gives no gradient. With it, the model did not learn (53.9 % exact). The model has its own normalization.

## Results

| | libpostal | addrparse, 20,000 texts | addrparse, 753,862 texts |
|---|---|---|---|
| Exact | 93.9 % | 98.6 % | 99.9 % |
| `road` | 95.1 % | 98.9 % | 99.9 % |
| `house_number` | 98.2 % | 99.6 % | 100.0 % |
| `postcode` | 97.3 % | 99.8 % | 100.0 % |
| `city` | 94.1 % | 98.8 % | 100.0 % |
| `unit` | 99.7 % | 97.4 % | 100.0 % |
| Parse | 9 µs | 116 µs | 112 µs |

The errors that remain are mostly in the source: OA street names with a comma, for example `Molkereiweg,Neundorf`.

## Limits

- The test set and the training set use the same 9 formats. libpostal did not see them. Real queries have other forms: typing errors, abbreviations, a place alone, a venue name.
- The model knows 5 labels. The server also reads `house`, `suburb`, `state` and `country` from libpostal.
