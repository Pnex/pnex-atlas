#!/usr/bin/env python3
"""Cuts a PBF into Zones for the Router (docs/architecture/routing.md §3.2, D96).

zones.py <pbf> <sources folder> <name> [<cell> ...]     needs `osmium` in the PATH

Without a cell, it takes all the cells that have a road. The last line of the output is the JSON list of the Zones.

A cell is the number of a Tile of the level 0 of Valhalla: 4° by 4°, 90 in a row from 180° W, from the south. Each cell gives
`zone-<name>-<cell>/cells` and `zone-<name>-<cell>/osm/zone.osm.pbf`: the cell, a margin of 1°, and the ports of its ferries. A ferry can go
farther than the margin: with no road at the port, the Build gives another graph there.
"""
import json, pathlib, shutil, subprocess, sys, tempfile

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


def cells_of(w, s, e, n):
    return [row * 90 + column for row in range(int((s + 90) // 4), int((n + 90) // 4) + 1) for column in range(int((w + 180) // 4), int((e + 180) // 4) + 1)]


def has_road(pbf, cell, tmp):
    w, s = cell % 90 * 4 - 180, cell // 90 * 4 - 90
    subprocess.run(["osmium", "extract", "--no-progress", "--overwrite", "-s", "simple", "-b", f"{w},{s},{w + 4},{s + 4}", "-o", tmp / "cell.osm.pbf", pbf], check=True)
    subprocess.run(["osmium", "tags-filter", "--no-progress", "--overwrite", "-R", "-o", tmp / "roads.osm.pbf", tmp / "cell.osm.pbf", "w/highway,route"], check=True)
    return info(tmp / "roads.osm.pbf", "data.count.ways") != "0"


def info(pbf, name):
    return subprocess.run(["osmium", "fileinfo", "--no-progress", "-e", "-g", name, pbf], check=True, text=True, stdout=subprocess.PIPE).stdout.strip()


def main(pbf, sources, name, cells):
    selected = bool(cells)
    if not selected:
        cells = cells_of(*map(float, info(pbf, "data.bbox").strip("()").split(",")))
    with tempfile.TemporaryDirectory(dir=sources) as tmp:
        tmp = pathlib.Path(tmp)
        osmium = lambda *args: subprocess.run(["osmium", *map(str, args)], check=True)
        osmium("tags-filter", "--no-progress", "-o", tmp / "ferries.osm.pbf", pbf, "w/route=ferry,shuttle_train")
        osmium("export", "--no-progress", "--geometry-types=linestring", "-f", "geojsonseq", "-x", "print_record_separator=false", "-o", tmp / "ferries.json", tmp / "ferries.osm.pbf")
        ferries = [json.loads(line)["geometry"]["coordinates"] for line in open(tmp / "ferries.json")]
        extracts = []
        for cell in cells:
            folder = sources / f"zone-{name}-{cell}"
            (folder / "osm").mkdir(parents=True, exist_ok=True)
            (folder / "cells").write_text(f"{cell}\n")
            extracts.append({"output": f"zone-{name}-{cell}/osm/zone.osm.pbf", "multipolygon": area(cell, ferries)})
        (tmp / "zones.json").write_text(json.dumps({"directory": str(sources), "extracts": extracts}))
        # The full borders of the countries: Valhalla takes the speeds and the rules of a road from its country.
        osmium("extract", "--no-progress", "--overwrite", "-s", "smart", "-S", "types=multipolygon,boundary", "-c", tmp / "zones.json", pbf)
        zones = [f"zone-{name}-{cell}" for cell in cells]
        if not selected:
            for cell, zone in zip(cells, list(zones)):
                if not has_road(sources / zone / "osm/zone.osm.pbf", cell, tmp):
                    shutil.rmtree(sources / zone)
                    zones.remove(zone)
    print(json.dumps(zones))


if __name__ == "__main__":
    # The cell 2931 is 24-28° E, 38-42° N. A ferry from it to 35.35° N, 25.15° E.
    assert box(2931) == (23, 37, 29, 43)
    rings = area(2931, [[(25.0, 37.5), (25.15, 35.35)], [(1.0, 1.0), (2.0, 2.0)]])
    assert [r[0][0] for r in rings] == [[23, 37], [25.0, 35.2], [25.0, 35.3], [25.0, 35.4]] and rings[1][0][2] == [25.3, 35.3]
    assert cells_of(5.7, 49.4, 6.6, 50.2) == [3106, 3196]
    if len(sys.argv) < 4:
        sys.exit(__doc__)
    main(pathlib.Path(sys.argv[1]).resolve(), pathlib.Path(sys.argv[2]).resolve(), sys.argv[3], [int(c) for c in sys.argv[4:]])
