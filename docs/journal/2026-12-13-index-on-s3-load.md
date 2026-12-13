# The Index on S3 with 16 users: Belgium and France

Date: 2026-12-13.

## Summary

This record measures the crate `storage` (`storage.md` D11) with 16 users at the same time, during and after the copy of the Index. All the responses are the same as the responses of a server on the local Index. With the full copy, the latency and the throughput are the same too. During the copy of France, the first requests take seconds.

## Method

- Machine: laptop, 16 threads, 62 GiB of memory. The client, the two servers and the S3 use the same machine.
- S3: a small test server that reads the local files. It adds 20 ms to each request, and it gives 100 MB/s for all the requests together. It is not a cloud S3.
- Texts: 8,000 texts of `tools/quality.py` in random order on `/v1/search` and `/v1/autocomplete`, then the same texts again. The client sends them with no pause.

## Results

| Country | Texts | p50 | p95 | p99 | Requests per second |
|---|---|---|---|---|---|
| Belgium | 1 to 500 | 4.2 ms | 2,533 ms | 4,118 ms | 30 |
| Belgium | 501 to 2,000 | 2.0 ms | 193 ms | 489 ms | 596 |
| Belgium | 2,001 to 8,000 | 2.9 ms | 9.1 ms | 22 ms | 3,533 |
| Belgium | again | 3.4 ms | 9.8 ms | 20 ms | 3,429 |
| Belgium | local Index | 3.3 ms | 9.7 ms | 21 ms | 3,562 |
| France | 1 to 500 | 978 ms | 7,907 ms | 14,531 ms | 7 |
| France | 501 to 2,000 | 7.0 ms | 1,786 ms | 5,062 ms | 52 |
| France | 2,001 to 8,000 | 3.7 ms | 130 ms | 1,149 ms | 381 |
| France | again | 4.6 ms | 30 ms | 93 ms | 1,683 |
| France | local Index | 4.6 ms | 30 ms | 92 ms | 1,680 |

| Country | Index | Start on an empty folder | Full copy, after the start |
|---|---|---|---|
| Belgium | 2.8 GiB | 13 s | 26 s |
| France | 10.3 GiB | 55 s | 142 s |

- All the 32,000 requests gave `200`. The comparison has 7,394 different texts on Belgium and 7,913 on France.
- During the copy, `/metrics` has a p99 of 1 ms to 172 ms. Thus a slow read does not block the other requests.

## Correction

The background thread wrote each file to the disk with `fsync` before the copy of the next file. Now it copies all the files first. The full copy went from 59 s to 26 s on Belgium, and from 228 s to 142 s on France.

## Analysis

The throughput of S3 is the limit during the copy. The first 500 texts of France needed 5 GiB with the background copy. Thus a new server of France must not receive the full traffic in the first minutes.
