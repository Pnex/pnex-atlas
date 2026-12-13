# The first Artifact: Belgium

Date: 2026-12-13.

## Summary

This record measures the first Artifact of PNeX Pelias (`distribution.md` D15). One tar contains the Index, the Admin areas and the libpostal model. The server starts with one link to this tar, and it needs no WOF database. The 10,600 responses are the same as the responses of a server on the local files.

## Method

- Write: the example `pack_artifact` of the crate `server`. Read: the example `serve` with the URL of the tar.
- S3: a small test server on the same machine, with 20 ms of delay for each request and 100 MB/s in all.
- Comparison: the full JSON of each response, without the timestamp and the address of the server.

## Content

| Part | Belgium | France |
|---|---|---|
| Index, two Partitions | 2,906 MiB | 10.3 GiB, not packed |
| libpostal model | 1,794 MiB | the same |
| `admin/areas.bin` | 3.4 MiB | 97 MiB |
| `admin/names.bin` | 0.8 MiB | 12 MiB |
| `placeholder/tokens.sqlite3` | 12 MiB | 100 MiB |
| `placeholder/docs.bin` | 5.7 MiB | 65 MiB |

The WOF databases that the server read before are 113 MiB for Belgium and 2.6 GiB for France.

## Results on Belgium

| Step | Time |
|---|---|
| Write of the tar | 69 s |
| Start from S3 on an empty folder | 44 s to 53 s |
| Start from `file://` on an empty folder | 28 s |
| Start after the full copy | 0.8 s, with no Range read |

| Route | Requests | Different |
|---|---|---|
| search | 2,000 | 0 |
| autocomplete | 2,000 | 0 |
| reverse | 1,500 | 0 |
| coarse reverse | 1,500 | 0 |
| structured | 1,000 | 0 |
| search with `lang` | 2,100 | 0 |
| place | 500 | 0 |

## Correction

Two writes of the same data gave two different hashes, because the table of the names had a random order. The table is now sorted. Three writes of the Admin data give the same hash.

## Limits

- The Artifact of France was not written: the disk of the machine did not have enough space.
- The start waits for the full libpostal model: 1.8 GiB, about 19 s at 100 MB/s.
