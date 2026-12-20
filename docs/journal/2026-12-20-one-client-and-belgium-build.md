# One client with many requests, and a Build of Belgium (2026-12-20)

## Summary

We made a new Build of Belgium (`2026-W53`). All its files have a sha256 (D83). On this server, we measured the rule for one client (D85).

## Build of Belgium

The Build took 12 min 30 s, and D84 found no loss. All the 31 entries of the Manifest have a sha256. The Artifact of `2026-W52` has none. On 2,000 requests, 12 responses are different from `2026-W52`. In the examples that we read, the same areas have another order.

## One client

One client sent slow texts on 300 connections for 15 s. Another client sent normal requests, one at a time.

| Normal client | Before D85 | After D85 |
|---|---|---|
| Requests finished in 13 s | 2 | 2,180 |
| p50 | 4,749 ms | 4 ms |
| Maximum | 5,005 ms | 85 ms |

The slow client finished 205 requests before, and 163 after.

## Remaining limits

- Many clients with different addresses can still use all the server.
- The rule does not limit the number of requests in a minute, or the time to send the headers.
