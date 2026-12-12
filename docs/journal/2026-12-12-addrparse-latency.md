# addrparse: latency of the parse (2026-12-12)

## Summary

The parse of `addrparse` (`run.md` D53) went from 112 µs to 15 µs per text. libpostal in C takes 9 µs, but with one parse at a time. The accuracy on the Belgian test set stays at 99.9 %. The packed model is 9.2 MB and is in the binary (D54).

## Setup

- Machine: laptop, 16 threads, AVX2 and FMA. One thread.
- Texts: the 13,358 texts of the Belgian test set, 4.4 words on average.
- Measure: the mean time of `Parser::parse`, after one pass to fill the caches.

## Steps

| Step | Parse |
|---|---|
| Forward pass in candle | 480 µs |
| Forward pass in plain Rust, one vector at a time | 112 µs |
| Dot products with 8 sums in parallel (SIMD), buffers made one time | 62 µs |
| Padé approximant of `tanh` in `gelu` (error below 1e-4) | 40 µs |
| W^T made at the load, AVX2 and FMA kernel chosen at the start | 33 µs |
| Outputs by tiles of 32 in registers | 18 µs |
| Table of the parts in int8, n-grams without one string each | 17 µs |
| Two words at a time in the kernel | 15 µs |

## Notes

- `libm` `tanh` took a third of the time: about 1,100 calls per text.
- `matrixmultiply` gave no gain: for 4 rows, the packing of the weights costs as much as the product.
- The table of the parts in int8 changes no label of the test set. The test `fast_scores_as_candle` accepts the int8 error.
- The rest of the time: the features (1.4 µs), the sum of the parts, the attention and the norms.
