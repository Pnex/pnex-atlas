# Build of Belgium with the `geo` command

Date: 2026-12-14.

## Summary

`task build` now makes the Artifact of Belgium from the Source files, and `geo run` serves it. The first two Builds did not give the same order for the Places with the same score. We made the document order unique. Two Builds of the same data now give the same Index files, byte for byte.

## Build

The machine was on mains power, with other programs in use. The peak memory was 10.8 GB, in `geo ingest`.

| Step | Time | Output |
|---|---|---|
| `geo ingest` | 175 s | 4,796,499 Places in `odbl`, 8,002,060 in `open`, 307 MB |
| `geo index`, Index and Rescue Index | 327 to 358 s | 2.8 GiB |
| `geo index`, Artifact | 67 to 85 s | one tar of about 5 GB, the libpostal model included |

## The order of the Places

The test sends the same 29,002 requests to the Indexes of two Builds (`/v1/search`, `/v1/autocomplete`, `/v1/search/structured`).

| Order of the documents | Different responses |
|---|---|
| Popularity, then population | 9,518 |
| Popularity, then population, then position in the Places table | 0 |

In the first case, the order of equal Places came from the threads of tantivy. For example, OA has the address "Abelenhof 1, Tienen" two times, and each Build gave another one. In most of these responses, only the choice between equal Places was different.

The new order also makes the Index smaller, 2.8 GiB in place of 3.0 GiB. The quality and the times stay the same as in the journal `2026-12-14-engines-on-the-same-texts.md`.

## Limits

- The names of the segment files are random. Thus two Artifacts of the same data have a different `sha256`.
- We did not build France with `geo`.
