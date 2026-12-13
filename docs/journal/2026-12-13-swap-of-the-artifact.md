# Swap of the Artifact under load

Date: 2026-12-13.

## Summary

This record tests the Channel and the Swap of `storage.md` §3.3. The server changed its Artifact during continuous traffic. All the responses were correct, and each response came from one Artifact.

## Method

- Two Artifacts of Belgium with different content: 20,000 and 60,000 Places per Partition.
- 408 texts. The two Artifacts give different responses for 221 of them.
- 8 users, with no pause. Each response is compared with the response of the Artifact in its header `X-Geo-Artifact`.
- The server reads the Channel each second, from `file://`.

## Results

| Check | Result |
|---|---|
| Requests during the test | 112,546 |
| Status other than `200` | 0 |
| Responses that are not the response of their Artifact | 0 |
| Latency | p50 1.8 ms, p99 6.4 ms, maximum 40 ms |
| Swap, from the write of the Channel | 0.6 s to 1.4 s |
| Channel with an absent Artifact, a cut Artifact or bad JSON | the old Artifact stays in service, with a log line |
| Rollback with the old key | correct |

## Correction

A global table kept the scoring columns of each segment. Thus the `.fast` files of the old Index stayed on the disk after each Swap. For France, these files have 0.6 GiB. Now the server closes them when the last request on the old Artifact is finished. After 10 Swaps, no file of an old Index stays open, and the memory is stable.

## Limits

- The Artifacts are small. The time of a Swap on a full Index is the time of its copy.
- No test of a Swap from S3.
