#!/usr/bin/env python3
"""Cuts a PBF into Zones for the Router (docs/architecture/routing.md §3.2, D96).

zones.py <pbf> <sources folder> <cell> [<cell> ...]     needs `osmium` in the PATH

A cell is the number of a Tile of the level 0 of Valhalla: 4° by 4°, 90 in a row from 180° W, from the south. Each cell gives
`zone-<cell>/cells` and `zone-<cell>/osm/zone.osm.pbf`: the cell, a margin of 1°, and the ports of its ferries. A ferry can go
farther than the margin: with no road at the port, the Build gives another graph there.
"""
import json, pathlib, subprocess, sys, tempfile

MARGIN = 1
STEP = 10  # squares in 1°


def box(cell):
    west, south = cell % 90 * 4 - 180, cell // 90 * 4 - 90
    return max(west - MARGIN, -180), max(south - MARGIN, -90), min(west + 4 + MARGIN, 180), min(south + 4 + MARGIN, 90)


def area(cell, ferries):
    """The rings of a Zone: its box, then the squares around the points of its ferries, joined in each row."""
    w, s, e, n = box(cell)
    squares = set()
    for line in ferries:
        if any(w <= x <= e and s <= y <= n for x, y in line):
            for x, y in line:
                i, j = int(x * STEP // 1), int(y * STEP // 1)
                squares |= {(b, a) for a in range(i - 1, i + 2) for b in range(j - 1, j + 2)}
    # The rings must not overlap.
    squares = sorted((b, a) for b, a in squares if not (w * STEP <= a < e * STEP and s * STEP <= b < n * STEP) and -180 * STEP <= a < 180 * STEP)
    runs = []
    for b, a in squares:
        if runs and runs[-1][0] == b and runs[-1][2] == a:
            runs[-1][2] = a + 1
        else:
            runs.append([b, a, a + 1])
    rings = [(w, s, e, n)] + [(a / STEP, b / STEP, c / STEP, (b + 1) / STEP) for b, a, c in runs]
    return [[[[w, s], [e, s], [e, n], [w, n], [w, s]]] for w, s, e, n in rings]


def main(pbf, sources, cells):
    with tempfile.TemporaryDirectory(dir=sources) as tmp:
        tmp = pathlib.Path(tmp)
        osmium = lambda *args: subprocess.run(["osmium", *map(str, args)], check=True)
        osmium("tags-filter", "--no-progress", "-o", tmp / "ferries.osm.pbf", pbf, "w/route=ferry,shuttle_train")
        osmium("export", "--no-progress", "--geometry-types=linestring", "-f", "geojsonseq", "-x", "print_record_separator=false", "-o", tmp / "ferries.json", tmp / "ferries.osm.pbf")
        ferries = [json.loads(line)["geometry"]["coordinates"] for line in open(tmp / "ferries.json")]
        extracts = []
        for cell in cells:
            folder = sources / f"zone-{cell}"
            (folder / "osm").mkdir(parents=True, exist_ok=True)
            (folder / "cells").write_text(f"{cell}\n")
            extracts.append({"output": f"zone-{cell}/osm/zone.osm.pbf", "multipolygon": area(cell, ferries)})
        (tmp / "zones.json").write_text(json.dumps({"directory": str(sources), "extracts": extracts}))
        # The full borders of the countries: Valhalla takes the speeds and the rules of a road from its country.
        osmium("extract", "--no-progress", "--overwrite", "-s", "smart", "-S", "types=multipolygon,boundary", "-c", tmp / "zones.json", pbf)


if __name__ == "__main__":
    # The cell 2931 is 24-28° E, 38-42° N. A ferry from it to 35.35° N, 25.15° E.
    assert box(2931) == (23, 37, 29, 43)
    rings = area(2931, [[(25.0, 37.5), (25.15, 35.35)], [(1.0, 1.0), (2.0, 2.0)]])
    assert [r[0][0] for r in rings] == [[23, 37], [25.0, 35.2], [25.0, 35.3], [25.0, 35.4]] and rings[1][0][2] == [25.3, 35.3]
    if len(sys.argv) < 4:
        sys.exit(__doc__)
    main(pathlib.Path(sys.argv[1]).resolve(), pathlib.Path(sys.argv[2]).resolve(), [int(c) for c in sys.argv[3:]])
