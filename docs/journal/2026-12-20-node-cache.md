# Size of the Node cache (2026-12-20)

## Summary

D20 asks for a sparse file with 8 bytes per Node at offset `id × 8`. The code keeps 16 bytes in memory, only for the Nodes that a way or a relation uses. We measured the two sizes on four regions. The sparse file is 4 to 14 times larger. We did not change the code.

## Method

A test program read each PBF file. It counted the Nodes of the ways with a `name` or an `addr:housenumber`. This is near the set that the ingest uses, but it is not the same set. For the sparse file, it counted the 4 KiB pages that contain one or more Nodes.

## Measures

| Region | Nodes | Used Nodes | Sparse file, all Nodes | Sparse file, used Nodes | 16 bytes per used Node |
|---|---|---|---|---|---|
| Belgium | 73.2 M | 32.7 M | 6.8 GB | 4.6 GB | 0.52 GB |
| France (mainland) | 531.1 M | 70.6 M | 28.3 GB | 16.2 GB | 1.13 GB |
| Texas | 96.3 M | 28.3 M | 5.9 GB | 3.7 GB | 0.45 GB |
| Virginia | 56.4 M | 23.5 M | 2.6 GB | 1.7 GB | 0.38 GB |

## Explanation

The ids of a region are spread over all the ids of OSM. A page of 4 KiB has space for 512 Nodes, but it contains only some Nodes of the region. Thus the sparse file is almost empty, but it uses the disk.

The largest id is 14.5 billion. The sparse file of the planet is thus 116 GB at most.

## Not measured

We did not measure the planet. The share of used Nodes is 13 % in France and 45 % in Belgium, thus an estimate for the planet is not reliable. If all the 14.5 billion ids were used, the 16 bytes per Node would take 232 GB. The two sizes are equal if the ingest uses half of the ids.
