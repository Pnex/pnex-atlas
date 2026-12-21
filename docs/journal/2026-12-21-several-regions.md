# Several regions in one Geocoder

Date: 2026-12-21. Two tests of D95: the same answers as one Artifact, then five small countries from GitHub Releases.

## Belgium and Luxembourg

One server had one Artifact with the two countries. The other server had one Artifact for each country. The two got the same 2,312 requests.

| Requests | Number | Same JSON |
|---|---|---|
| `/v1/search`, addresses of Belgium | 250 | 250 |
| `/v1/search`, addresses of Luxembourg | 250 | 249 |
| `/v1/search/structured`, Luxembourg | 250 | 250 |
| `/v1/autocomplete`, Belgium | 250 | 248 |
| `/v1/autocomplete`, Luxembourg | 250 | 212 |
| Towns and usual words | 162 | 158 |
| `/v1/reverse`, in the two countries | 400 | 400 |
| `/v1/reverse`, near the border | 200 | 182 |
| `/v1/place`, streets near the points above | 300 | 296 |

| Measure | One Artifact | Two Artifacts |
|---|---|---|
| Start, files on the local disk | 0.7 s | 0.8 s |
| Memory (RSS) | 1.18 GB | 1.56 GB |
| Median, p95, p99 | 2.5, 6.4, 15.5 ms | 2.6, 7.7, 15.0 ms |

- Autocomplete: the start of an address, for example "97 Boulevard", has many answers of the same quality. Their order changes. For two texts with the start of a postcode, the two Artifacts gave the correct town and the one Artifact did not. The cause is not known.
- Border: each extract has only a part of the street. The two parts can have a different smallest way id, so they stay two Places. One of them has no country.
- The first test, before the corrections, found two faults. Two regions gave the same Gid to two streets (D34). A street of Belgium came from the file of Luxembourg, with no country.

## Five countries from GitHub

Luxembourg, Liechtenstein, Monaco, Andorra and Malta. Five hosted runners made them at the same time in 5 minutes 20 s. The four new countries use the addresses of OSM only.

| Measure | Value |
|---|---|
| Size of the Artifact | 1 MB (Monaco) to 97 MB (Luxembourg) |
| Start with an empty disk, libpostal model (763 MB) included | 29 s |
| Start with the files on the disk | 2.7 s |
| New version of Monaco: files downloaded again | Monaco only |
| Requests during the change | 4,410, no error |

- GitHub gave the old Channel again for about one minute after the change. The server went back to the old version, then to the new one. The Channel now has a date (`storage.md` §3.3).
- One Build failed: the runner had no network to Geofabrik for 85 seconds. `tools/fetch.py` now tries for 9 minutes.

## One large country on a hosted runner

Belgium took 33 minutes, with 6.0 GB of memory at most and 97 GB of free disk at least. The Artifacts have 4.9 GB (with the libpostal model) and 0.5 GB.
