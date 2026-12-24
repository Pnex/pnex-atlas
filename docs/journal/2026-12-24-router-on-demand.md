# Router with Tiles on demand, 2026-12-24

This journal gives the measures of the Tiles on demand (`routing.md` D109). The Tiles of the world are 105 GB. The server had 15 GiB for them.

The machine was a PC with 16 cores and a home fibre. The data came from an S3 in Paris.

## World

| Measure | Result |
|---|---|
| First start, empty Cache | 1.1 s |
| Restart | 1.1 s, no read on S3 |
| Cache after all the routes | 12.5 GB |
| Memory after all the routes | 4.2 GB, with the page cache |

`tools/routing_campaign.py` did 37 routes. All of them had an answer. Some examples:

| Route | Length | Time by car | First answer, no Tile in the Cache | Second answer |
|---|---|---|---|---|
| Paris to Lyon | 466 km | 4.0 h | 22.4 s | 0.2 s |
| Paris to Berlin | 1,050 km | 9.6 h | 23.5 s | 0.4 s |
| Beijing to Paris | 10,159 km | 103.5 h | 32.5 s | 0.9 s |
| Shanghai to Lisbon | 13,010 km | 127.5 h | 14.5 s | 0.8 s |
| Hanoi to Paris | 11,356 km | 115.3 h | 13.8 s | 0.8 s |
| Cairo to Cape Town | 10,297 km | 114.2 h | 1.6 s | 0.2 s |
| New York to Los Angeles | 4,496 km | 39.8 h | 78.2 s | 0.4 s |

- The routes were in sequence, except those of Asia, of the other continents and with stops: three at the same time. A route also uses the Tiles of the routes before it.
- Each length is between 1.13 and 1.70 times the straight line.
- No other server of the world was available to compare these routes.

## Same answers as the version 0.2.5

The two servers had the 5 Zones 3105 to 3109, from London to Romania. The reference was the image 0.2.5 with all its Tiles. The full JSON of each random route must be equal: car, truck, bicycle and walk.

| Limit | Routes | Equal | `503` | Other differences |
|---|---|---|---|---|
| 4 GiB | 200 | 200 | 0 | 0 |
| 200 MiB, too small | 60 | 13 | 47 | 0 |

- The first start was 170 s for the version 0.2.5, and 0.3 s with the Tiles on demand.
- With 1 GiB and 6 long routes at the same time, the server read 34 GB from S3 in 7 minutes. The Cache removed Tiles that the next route needed.

## Router and Geocoder below one limit

The Router of the world and the Geocoder of France had 15 GiB together. For 100 seconds, 9 clients sent requests at the same time. The routes were those of the campaign.

| Request | Number | Median | p95 | Longest |
|---|---|---|---|---|
| Route | 639 | 0.49 s | 1.67 s | 4.6 s |
| Search | 8,620 | 0.02 s | 0.06 s | 13.2 s |
| Reverse | 4,001 | 0.02 s | 0.17 s | 8.5 s |

All the responses were `200`. The Cache used 15.9 GB of its 16.1 GB, and the memory was 2.3 GB. Most Tiles of these routes were in the Cache before the test.

## Not measured

- The Router and the Geocoder of the world together below one limit.
- A server in the same region as its S3.
