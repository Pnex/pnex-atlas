# Load test after the latency work: Belgium

Date: 2026-12-12.

## Summary

This record gives the latency and the throughput of PNeX Pelias after three changes to the request path. It uses the method of `2026-12-11-load-test-all-routes.md`. The throughput is 1.3 to 3.5 times the throughput of 2026-12-11. The responses of `/v1/search`, `/v1/autocomplete` and `/v1/reverse` did not change: 2,998 of 2,998 responses are the same before and after the `dedupe` change.

## Changes

| Commit | Change |
|---|---|
| `c57b12f` | The Rust port of libpostal (`run.md` D52) replaces the C library. A parse has no lock. |
| `9874995` | The scoring columns (`popularity`, `population`, `layer`) open one time per segment. Before, each query opened them again: about 0.6 ms per segment. |
| `aaaab54` | `dedupe` skips NFKC for ASCII text. It stops at the first equal parent id and at the first equal raw value. |

## Method

- Machine: laptop, 16 threads, 62 GiB of memory. The machine was not idle.
- Requests: the 5,000 random Places of 2026-12-11 (`tools/load/urls.py`, seed 3).
- Server: the example `serve` of the crate `server` at commit `aaaab54`, with `DEFAULT_PARAMETERS` of the Oracle.
- Serial latency: one request at a time, 1,000 requests per route, after one pass to fill the page cache.
- Load: `k6` with 16 virtual users for 30 s per route (`tools/load/k6.js`).

## Results

The serial latency (p50) per route:

| Route | Before | After |
|---|---|---|
| `/v1/search` | 3.7 ms | 1.5 ms |
| `/v1/autocomplete` | 6.8 ms | 2.2 ms |
| `/v1/search/structured` | 4.7 ms | 2.3 ms |
| `/v1/reverse` | 6.7 ms | 3.9 ms |

The latency under load, with 16 users:

| Route | Requests per second | p50 | p95 | p99 | Requests per second on 2026-12-11 |
|---|---|---|---|---|---|
| `/v1/search` | 3,115 | 2.5 ms | 18.8 ms | 48.5 ms | 886 |
| `/v1/autocomplete` | 2,859 | 3.6 ms | 17.4 ms | 29.6 ms | 1,130 |
| `/v1/search/structured` | 4,334 | 3.3 ms | 6.3 ms | 8.8 ms | 1,432 |
| `/v1/place` | 32,521 | 0.4 ms | 0.9 ms | 1.6 ms | 24,303 |
| `/v1/reverse` | 2,303 | 6.2 ms | 11.0 ms | 16.3 ms | 1,114 |

All the requests gave the status 200.

## Notes

- Without a profiler (`perf_event_paranoid` is 4), the measures come from timers in the code.
- The tail of `/v1/search` comes from the `search_pelias_parser` query: 7 % of the texts, 10 ms to 37 ms each. These texts have a locality that the Fallback query does not find, for example a hamlet. A frequent token of `match:main`, such as the house number `2`, matches 90,000 to 190,000 documents. tantivy scores each of them, because it has no block-max pruning for a `must` with `should` clauses.
- Of a `/v1/reverse` request, the `nearby` query takes about 1.9 ms, the stored Places 0.6 ms and `dedupe` 0.5 ms.
