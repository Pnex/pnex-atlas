# Cache profiles on France, 2026-12-24

This journal gives the measures of the limit `PNEX_ATLAS_CACHE_SIZE` (`storage.md` D108).

## Method

- The machine is a Scaleway VM with 16 cores and 62 GB of memory. The Bucket is in the same region (`fr-par`).
- The Artifact is `fr`, Week 2026-W52. Its Index has 10 GB.
- Three containers with a memory limit of 8 GB got the same 300 requests: 100 searches, 100 reverse requests and 100 autocomplete requests on French addresses. 4 clients sent them, two times.
- The other work of the VM was a merge of two Indexes, on 2 cores and on the same disk. The profiles `disk` and `small` had their requests at the same time. The profile `s3` had them later, alone.

## Results

| Profile | Ready | Search, pass 1 (median, p95) | Search, pass 2 | Autocomplete, pass 2 | Reverse, pass 2 |
|---|---|---|---|---|---|
| `disk` | 26 s | 56 ms, 1.3 s | 6 ms, 40 ms | 4 ms, 22 ms | 1 ms, 23 ms |
| `small`, 3 GiB | 26 s | 155 ms, 3.2 s | 103 ms, 1.1 s | 137 ms, 1.5 s | 1 ms, 338 ms |
| `s3` (`tmpfs`), 3 GiB | 13 s | 96 ms, 1.1 s | 103 ms, 0.7 s | 95 ms, 1.0 s | 1 ms, 258 ms |

- **Answers:** the 296 different requests gave the same results in the three profiles. No request failed.
- **Disk:** `disk` used 13 GB and `small` used 5.8 GB. The limit was always respected.
- **Memory:** the `s3` container used 6 GB. This number has the Cache in it.
- **Network:** `small` read 7.2 GB from S3 for 600 requests. With a limit that is too small, the server reads the same Blocks many times.
- **Restart:** after a normal stop, `small` was ready in 1 s with its Blocks.
- **Swap:** with a limit of 40 MiB, two changes between `jo` and `zw` gave no error in 150 requests. The Cache then had the size of one Artifact.

## Limits

- One machine, one Bucket and one country. The world with a limit is in another measure.
- 4 clients only.
