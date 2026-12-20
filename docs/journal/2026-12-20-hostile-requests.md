# Hostile requests (2026-12-20)

## Summary

We sent hostile requests to all the routes of the Belgium server. We also sent slow requests from 300 clients. We found and corrected three faults. A repeated word used a core for 8 s. A letter stopped a request with `500`. `/health/live` waited for the other requests.

## Method

`tools/fuzz.py` sends texts from six test sets with changes: cut texts, repeated words, control characters and emoji. It also sends incorrect UTF-8, numbers out of range, and parameters of other routes. Eight clients send requests for 45 s. Two executions before the last correction gave 223,453 requests.

## Faults

1. **Repeated word.** The phrase query read the positions of "rue" in each document, one time for each "rue" of the text. Now it first compares the number of occurrences: a document with one "rue" cannot have a phrase with two.
2. **Letter with another length.** `/v1/search/structured` removed the house number from `address` with a position in the text in lower case. "İ" has 2 bytes, and 3 bytes in lower case. The request gave `500`.
3. **Probes.** The requests executed on the network threads. With slow requests on all the threads, the probes waited (D82).

## Results

| Text of `/v1/search` | Before | After |
|---|---|---|
| "rue", 2 times | 85 ms | 46 ms |
| "rue", 34 times | 3,084 ms | 98 ms |
| "30 A", then "rue" 33 times | 6,389 ms | 583 ms |
| "1", 70 times | 439 ms | 116 ms |

| 300 clients with slow texts, 12 s | Before | After |
|---|---|---|
| `/health/live`, p50 | 8,045 ms | 1 ms |
| `/health/live`, maximum | 11,915 ms | 473 ms |

The correction of the phrase query changes no response: 9,500 requests gave the same bytes before and after. D82 adds about 0.05 ms to each request.

## Remaining limits

- A client that sends many slow texts uses the slots of the other clients. The server has no limit for each client: the Ingress must have one.
- The server has no limit on the time to send the headers of a request. The Ingress must have one too.
