# Prototype of the `blocks` mode: Belgium and France

Date: 2026-12-13.

## Summary

This record measures how the queries read the Index files, and what a Run costs when the Index stays on S3. The design of `storage.md` (D11) copies each read from a Block Cache. Tantivy reads full arrays in one piece, so a search on France asks for 237 MiB on average. A prototype with a sparse local file and `mmap` needs no copy. It gives the same responses as the local Index, but the first queries are slow.

## Method

- Machine: laptop, 16 threads, 62 GiB of memory. The machine was not idle.
- Index files: 2.8 GiB for Belgium, 10.3 GiB for France.
- Texts: the address texts and the venue texts of `tools/quality.py`, in random order, on `/v1/search` and `/v1/autocomplete`. Nearly all the texts are different. Real traffic repeats more texts.
- Bytes per query: a tantivy `Directory` that writes each read to a log, 200 texts per route and country.
- Latency: 2,000 texts, one request at a time, on an empty Cache. A second pass sends the same texts again.
- S3 is simulated: 20 ms per Range read, then 100 MB/s. No test used a real S3.
- The code of the two tools is not in the repository.

## Bytes that a query asks for

| Country | Route | p50 | p95 | Mean of `fieldnorm` |
|---|---|---|---|---|
| Belgium | search | 52 MiB | 262 MiB | 81 MiB |
| Belgium | autocomplete | 15 MiB | 131 MiB | 30 MiB |
| France | search | 175 MiB | 756 MiB | 209 MiB |
| France | autocomplete | 53 MiB | 652 MiB | 142 MiB |

A `fieldnorm` array has one byte per document. Tantivy asks for the full array of each field of the query. The largest array has 25 MiB on France.

## Prototype

The prototype makes a local file with the full size and no content. Before a read, it copies the missing Blocks from S3 into this file. Then it gives the `mmap` of the file. The page cache of the OS does the work of the Memory tier.

At start, it loads the full `fast`, `term` and `fieldnorm` files. With the bytes that tantivy reads at open, this is 1.2 GiB on Belgium and 3.7 GiB on France. The queries used only 0.8 GiB of the 1.3 GiB of `fieldnorm` on France.

| Country | Block | Texts 1 to 100, p50 / p95 | Texts 101 to 500, p50 / p95 | Texts 501 to 2,000, p50 / p95 | Second pass, p50 / p95 | Local disk |
|---|---|---|---|---|---|---|
| Belgium | 64 KiB | 370 / 1,343 ms | 149 / 529 ms | 44 / 305 ms | 1.4 / 4.8 ms | 1.5 GiB |
| Belgium | 256 KiB | 257 / 1,331 ms | 60 / 521 ms | 3.9 / 222 ms | 1.4 / 4.5 ms | 2.0 GiB |
| Belgium | 1 MiB | 220 / 1,751 ms | 3.4 / 426 ms | 1.8 / 60 ms | 1.4 / 4.4 ms | 2.4 GiB |
| France | 64 KiB | 527 / 2,001 ms | 283 / 1,012 ms | 127 / 684 ms | 2.5 / 24 ms | 4.5 GiB |
| France | 256 KiB | 555 / 2,583 ms | 189 / 1,119 ms | 53 / 494 ms | 2.8 / 33 ms | 5.8 GiB |
| France | 1 MiB | 615 / 3,356 ms | 109 / 1,026 ms | 7.0 / 361 ms | 2.9 / 26 ms | 7.5 GiB |

The responses of the 12,000 requests of the first passes are the same as the responses of a server on the local Index. The second passes are also the same.

## Analysis

- Blocks of 1 MiB are the best after the first 100 texts. They use more local disk: 7.5 GiB of the 10.3 GiB of France after 2,000 texts.
- One query makes 15 Range reads on average at the start on France, one after the other. Parallel Range reads can decrease this time. This is not measured.
- A small disk does not help much on France. The parts that the server loads at start and the Blocks of 2,000 texts use 73 % of the Index.

## Limits

- The prototype never deletes a Block. Thus it does not respect `GEO_CACHE_DISK`.
- It holds one lock per file during a Range read. The latency with many users is not measured.
- The second pass still reads up to 10 MiB from S3. The cause is not known.
- The start time (12 s to 59 s) includes the load of the WOF databases.
