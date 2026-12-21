# Routing graph in two zones on Belgium

Date: 2026-12-21. Source: the Belgium PBF of 0.7 GB. Tool: the image of Valhalla 3.9.3, 8 threads. Question: can two machines each build one zone, and can the two zones make one correct graph?

## Method

1. `osmium extract -s smart` cut the PBF in two. The west part ends at 5° E and the east part starts at 3° E.
2. `valhalla_build_tiles` made the graph of each part. The two Builds used the same admin and time zone databases.
3. A script took the tiles west of 4° E from the west part, and the other tiles from the east part.
4. The same routes went to this graph and to the graph of one full Build. A second full Build was the control.

The line of 4° E is a border of the tiles at the three levels (4°, 1° and 0.25°).

## Result

| Graph | Routes with the same time, length and shape, or the same error |
|---|---|
| Second full Build (control) | 2,652 of 2,652 |
| Two zones, no repair | 2,227 of 2,652. Some routes had an error of 100 km |
| Two zones, after the repair | 2,652 of 2,652 |

- 36 of the 2,652 are requests of the mode `truck` with the same error on the two graphs.
- 1,852 routes go across the line, and 800 stay on one side.
- Each zone took 37 to 48 s. The full Build took 49 s.

## Cause and repair

An edge has the number of its end node. At level 0 (motorways), a tile has a side of 4°. The margin of 1° gave only a part of the next tile, so its nodes had other numbers.

Of the 1,000 edges across the line, 42 had an incorrect number. All were at level 0. The repair finds the node with the same position, access and number of edges in the tile of the other zone. It then writes the number of this node. It found exactly one node for each edge, and took 2.8 s.

## Limits

- One line and one country. The test has no corner of three or four zones.
- The two parts came from one PBF file. Two files of different dates can disagree at the line.
- The zones must follow the grid of 4°. A country is not a zone: it needs all the zones that it touches.
- The test has no ferry and no other very long edge. Such an edge can go farther than the margin.
