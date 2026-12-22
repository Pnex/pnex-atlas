# The Zones of the world

Date: 2026-12-23. The workflow `survey.yml` counted the road nodes of the 196 Geofabrik files that are not in Europe or Russia. `tools/zones.py plan` then made the Zones with the two surveys and the limit of 60 million road nodes. No Zone of this plan has a Build yet, except the 21 of Europe and Russia.

| Measure | Europe and Russia | New | World |
|---|---|---|---|
| Zones | 21 | 40 | 61 |
| Road nodes | 902 million | 1,715 million | 2,617 million |
| Size of the Artifacts | 37 GB | 71 GB (estimate) | 108 GB (estimate) |

The estimate uses the 41.5 MB for each million of road nodes in Europe. The roads of other continents can have less data.

- Each of the 253 Geofabrik files is in the plan. Each Tile with a road is in one Zone only, and each region has a Zone.
- The 21 public Zones keep their Tiles and their names. 10 of them get roads from other continents, for example Morocco, Turkmenistan or Japan. They must have a new Build with the new Zones.
- `zone-1588` then has 65 million road nodes, and `zone-2837` has 62 million. This is more than the limit, but a public Zone does not change its Tiles.
- The largest new Zone needs downloads with 384 million road nodes. A machine of GitHub already built `zone-3196`, with 444 million. `zone-839` needs 524 million, which no test did.
- The region `es` contains the Canary Islands, which are in a new Zone. Until this Zone is public, several names with `es` give no roads there.

## Defect of the workflow `retry.yml`

GitHub gave the error 502 for the list of the 198 jobs. The workflow `retry.yml` then did not start the 10 failed jobs again. It now asks for pages of 20 jobs, and tries again after an error.
