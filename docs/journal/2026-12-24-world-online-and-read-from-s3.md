# 2026-12-24: the world is public, and a server reads it from a private Bucket

## Publication

The 246 regions of `regions.json` have a public file for the Geocoder and for the Router. The full copy to a private Bucket has 307 Channels and 985 files, 258.3 GB in total. The Geocoder has 153.5 GB, and the 61 Zones have 104.9 GB. `tools/mirror.py` made the copy, and the sizes are equal.

## Geocoder: 19 regions together

Image 0.2.3 on a laptop, with an empty Cache. The regions are in Africa, Asia, Oceania, the Americas and Europe.

| Measure | Value |
|---|---|
| Known Places found | 19 of 22 |
| Time to the open port | 161 s, with the download of the libpostal model |
| Median time of a search | 80 ms the first time, 13 ms the second time |
| Memory of the container | 2.1 GiB |
| Local disk | 5.9 GB |

Three Places are not found:

- "Cairo Tower" gives another tower first.
- "1 Queen Street, Auckland" gives another suburb first.
- "Gyeongbokgung, Seoul" gives no result, but "경복궁" is correct.

The next steps are in `run.md` §7.

One read from S3 failed during the background copy. The server continued to answer.

## Router: Zones 244, 839, 1849, 2595 and 1377 together

The port opened after 201 s. The memory of the container was 417 MiB.

| Route | Mode | Length | Time of the route | Answer |
|---|---|---|---|---|
| Cape Town to Stellenbosch | car | 51 km | 0.6 h | 133 ms |
| Cape Town to Stellenbosch | bicycle | 48 km | 2.9 h | 87 ms |
| Cape Town to Stellenbosch | on foot | 45 km | 8.8 h | 37 ms |
| Reykjavik to Akureyri | car | 382 km | 4.5 h | 19 ms |
| Seoul to Busan | car | 394 km | 4.1 h | 43 ms |

A second server had the Zones 477 and 1854. Its port opened after 64 s.

| Route | Mode | Length | Time of the route | Answer |
|---|---|---|---|---|
| Nairobi to Nakuru | car | 157 km | 1.8 h | 52 ms |
| Montevideo to Punta del Este | car | 131 km | 1.8 h | 10 ms |

## Not tested

The world in one server was not tested, because the laptop does not have the disk space.
