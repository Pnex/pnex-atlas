# Measures of Belgium, from the Sources to the load test

Date: 2026-12-15.

## Summary

We made the Artifact of Belgium again from its Sources, then we measured the Run on it. The Build takes 9 min 22 s. `/v1/search` gives 5,989 requests per second with 16 users. The first label is the same as Pelias for 195 of 200 search texts and 179 of 200 autocomplete texts.

## Method

- Machine: laptop, 16 threads, 62 GiB of memory. It was not idle: the load average was 6 to 18.
- Build: `geo ingest` and `geo index` in an empty folder. A compilation and the tests executed during a part of `geo index`, thus its time is too high.
- Run: `geo run` on the Artifact, after the full copy, with the default parameters of the Oracle.
- Load: `tools/load/k6.js`, 16 users, 30 s per route after a pass of 10 s. The requests are the 5,000 random Places of 2026-12-11.
- The load generator, the server and the Oracle shared the machine. We did not measure Pelias again: its figures are in `2026-12-11-load-test-all-routes.md`.

## Build

| Step | Time | Peak memory |
|---|---|---|
| `geo ingest` | 155 s | 7.0 GiB |
| `geo index`, with the Rescue Index and the Artifact | 407 s | 4.8 GiB |

The Artifact has 4.9 GB, of which the two Indexes are 2.8 GiB.

## Run

| | Value |
|---|---|
| Start with an empty cache | 31.7 s |
| Start after the full copy | 1.9 s |
| Memory at idle | 465 MiB, of which 337 MiB are anonymous |
| Memory after the load test | 3.9 GiB, of which 482 MiB are anonymous |
| Image, first start | 36 s, 550 MiB |

| Route | Requests per second | p50 | p95 | p99 |
|---|---|---|---|---|
| `/v1/search` | 5,989 | 2.0 ms | 4.9 ms | 13.4 ms |
| `/v1/autocomplete` | 3,733 | 3.0 ms | 12.7 ms | 22.6 ms |
| `/v1/search/structured` | 4,518 | 3.1 ms | 6.0 ms | 8.5 ms |
| `/v1/place` | 35,875 | 0.3 ms | 0.8 ms | 1.6 ms |
| `/v1/reverse` | 2,614 | 5.4 ms | 9.9 ms | 15.2 ms |

No request failed.

## Parity with Pelias

| Texts | Same first label | Same 10 first labels |
|---|---|---|
| `search` (200) | 195 | 185 |
| `autocomplete` (200) | 179 | 167 |
| `search/structured` (190) | 189 | 188 |
| `search/admin` (200) | 181 | 144 |
| `search/forms` (300) | 282 | 265 |

The changes D56 to D77 replace some Pelias responses on purpose. We did not read each difference.
