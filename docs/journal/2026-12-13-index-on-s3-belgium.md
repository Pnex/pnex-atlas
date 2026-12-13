# The Index on S3: Belgium

Date: 2026-12-13.

## Summary

This record measures the crate `storage` (`storage.md` D11) with the Index of Belgium on S3. The server is ready after the read of 917 MiB, and a thread copies the rest in the background. The 4,000 responses are the same as the responses of a server on the local Index.

## Method

- Machine: laptop, 16 threads, 62 GiB of memory. The machine was not idle.
- S3: `rustfs` 1.0.0-rc.2 in a local container. A TCP relay adds 20 ms to each request. The throughput is the throughput of the machine, so a cloud S3 is slower.
- Index: 2.8 GiB, two Partitions.
- Texts: 2,000 texts of `tools/quality.py` in random order, one request at a time, then the same texts again.

## Results

| Texts | p50 | p95 | p99 | Maximum |
|---|---|---|---|---|
| 1 to 100 | 94 ms | 799 ms | 1,348 ms | 1,348 ms |
| 101 to 500 | 2.9 ms | 92 ms | 652 ms | 1,011 ms |
| 501 to 2,000 | 1.9 ms | 26 ms | 78 ms | 496 ms |
| 1 to 2,000 again | 2.0 ms | 6.6 ms | 17 ms | 243 ms |

- Start on an empty folder: 3.3 s, with 127 Range reads.
- The background copy was complete for all the files but one after 44 s.
- Restart after that: 2.4 s. The server read only the file that was not complete.

## Failure of S3

The relay stopped just after the start. Each search gave `503` in 0.4 s to 0.7 s. Before the correction, a search waited up to 27 s, because each read did its own retries. When the relay came back, the same search gave `200`.

## Limits

- No test on a cloud S3, with many users, or on France.
- The local disk must have space for the full Index.
