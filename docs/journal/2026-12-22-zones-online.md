# The Zones of Europe and Russia are online

Date: 2026-12-22. The workflow `zones.yml` built and published the 21 Zones of the Week 2026-W52 in 1 hour 53 minutes. Their total size is 37 GB.

11 of the 57 downloads failed at first, because their machines had no route to Geofabrik. The workflow `retry.yml` started them again, and the fourth attempt was complete.

## An empty server with the names `lu be`

| Measure | Value |
|---|---|
| Zones | `zone-3105`, `zone-3106`, `zone-3196` |
| Size of the Cache | 6.6 GB, which is the size of the Artifacts |
| Time to `/health/ready`, with one `SIGKILL` at 2.5 GB | 270 s |
| Edges between the Zones | 7,284, and all have an end |
| Routes between places in the two countries | 300 of 300 have a response |
| Median time of a route | 51 ms |

## Empty cells in the matrix

The matrix gave no answer from Luxembourg to Ghent, but `/route` gives 275 km. The Zones are not the cause: for Greece, one file and six Zones gave the same 1,500 cells, with the same 293 empty cells.

The cause is the distance limit of Valhalla (`routing.md` §3.3). We compared the settings on 1,000 cells in Belgium and Luxembourg:

| Limit for a car | Second search | Empty cells |
|---|---|---|
| 400 km (default) | no (default) | 16 |
| 400 km | yes | 1, and Luxembourg to Ghent stays empty |
| 800 km | no | 10 |
| 800 km | yes | 0 |

- The usual time of a response did not change. The largest matrix (50 by 50 places) on 380 km takes 9.6 s, and 8.1 s before.
- 29 cells got a better value. Before, the time was up to 25 % longer than the time of `/route`. Now the difference is 2 % at most.
- We tested the car, the truck, the bus, the motorcycle, the scooter, the bicycle and the pedestrian. For the truck and the scooter, 15 cells stay empty, and `/route` also finds no route for them.
- The limit is also the limit of a request. With 50 by 50 places on 660 km, one request now takes 37 s. Before, the server refused it.
