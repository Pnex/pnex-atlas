# The OSM towns that WOF does not have, in India (2026-12-20)

## Summary

We made a new Build of India (`2026-W53`) with the towns of D86. India gets 739 towns. With its OSM name, a new town is the first result in 83 % of the requests.

## Results

We sent the OSM names to `/v1/search`. A result is correct if it is an area at less than 15 km from the OSM point.

| Text | Sample | First result | First 10 results |
|---|---|---|---|
| New `city`, OSM name | 12 | 83.3 % | 83.3 % |
| New `town`, OSM name | 250 | 83.2 % | 94.0 % |
| New `town`, English name | 88 | 95.5 % | 98.9 % |
| Other `city`, OSM name | 250 | 98.0 % | 98.8 % |
| Other `town`, OSM name | 250 | 86.0 % | 94.0 % |

## Limit

The disk does not have an Artifact of India from before D86. Thus we did not measure the difference.
