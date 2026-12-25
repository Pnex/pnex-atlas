#!/usr/bin/env python3
"""The Zones of the Router (docs/architecture/routing.md §3.2, D96).

zones.py plan <road Nodes of a Zone> <survey.json> …     adds the cells with no Zone to crates/geo/zones.json, from the output of tools/survey.py
zones.py cut <zone> <sources folder>                     downloads the extracts that are not in <sources folder>/extracts and cuts them; needs `osmium` in the PATH

A cell is the number of a Tile of the level 0 of Valhalla: 4° by 4°, 90 in a row from 180° W, from the south. A Zone is a group of cells that are
near each other. Its PBF has the cells, a margin of 1°, and the ports of its ferries: a ferry can go farther than the margin, and with no road at
the port, the Build gives another graph there.
"""
import collections, json, pathlib, subprocess, sys, tempfile

import fetch, survey

FILE = fetch.ROOT / "crates/geo/zones.json"
MARGIN = 1
STEP = 10  # squares in 1°, for the ports


def box(cell):
    west, south = cell % 90 * 4 - 180, cell // 90 * 4 - 90
    return max(west - MARGIN, -180), max(south - MARGIN, -90), min(west + 4 + MARGIN, 180), min(south + 4 + MARGIN, 90)


def cell_of(square):
    return square // 360 // 4 * 90 + square % 360 // 4


def inside(boxes, x, y):
    return any(w <= x <= e and s <= y <= n for w, s, e, n in boxes)


def groups(weights, limit):
    """Cuts the map in two parts of near equal weight, again and again, until each part is small or has one cell."""
    if sum(weights.values()) <= limit or len(weights) == 1:
        return [sorted(weights)]
    spans = [(max(k(c) for c in weights) - min(k(c) for c in weights), i) for i, k in enumerate((lambda c: c % 90, lambda c: c // 90))]
    key = (lambda c: (c % 90, c)) if max(spans)[1] == 0 else (lambda c: (c // 90, c))
    # Only full rows or full columns, thus a Zone is near a rectangle.
    lines = collections.Counter()
    for c, w in weights.items():
        lines[key(c)[0]] += w
    half, left, best = sum(weights.values()) / 2, 0, None
    for line in sorted(lines)[:-1]:
        left += lines[line]
        if best is None or abs(left - half) < best[0]:
            best = (abs(left - half), line)
    low = {c: w for c, w in weights.items() if key(c)[0] <= best[1]}
    return groups(low, limit) + groups({c: w for c, w in weights.items() if c not in low}, limit)


def plan(found, regions, limit, kept=()):
    """`kept` has the cells of the Zones that exist. A public Zone keeps its cells: else a server gets the same Tile from two Zones."""
    squares = {extract: {int(s): n for s, n in of.items()} for extract, of in found["squares"].items()}
    weights = collections.Counter()
    for of in squares.values():
        for s, n in of.items():
            weights[cell_of(s)] += n
    zones = {}
    rest = {c: w for c, w in weights.items() if not any(c in cells for cells in kept)}
    for cells in [*kept, *(groups(rest, limit) if rest else [])]:
        boxes = [box(c) for c in cells]
        near = {b * 360 + a for w, s, e, n in boxes for b in range(s + 90, n + 90) for a in range(w + 180, e + 180)}
        for a, b in found["ferries"]:
            if inside(boxes, *a) or inside(boxes, *b):
                near |= {survey.square_of(*a), survey.square_of(*b)}
        mine = {e for e, of in squares.items() if any(cell_of(s) in set(cells) for s in of)}
        zones[f"zone-{cells[0]}"] = {
            "cells": cells,
            "extracts": sorted(e for e, of in squares.items() if not near.isdisjoint(of)),
            "regions": sorted(k for k, r in regions.items() if mine & set(r["osm"])),
        }
    return dict(sorted(zones.items()))


def area(cells, ferries):
    """The rectangles of a Zone, with the squares of 0.1° around the points of its ferries. They do not overlap."""
    boxes = [box(c) for c in cells]
    squares = {(b, a) for w, s, e, n in boxes for b in range(s * STEP, n * STEP) for a in range(w * STEP, e * STEP)}
    for line in ferries:
        if any(inside(boxes, x, y) for x, y in line):
            for x, y in line:
                i, j = int(x * STEP // 1), int(y * STEP // 1)
                squares |= {(b, a) for a in range(i - 1, i + 2) for b in range(j - 1, j + 2) if -180 * STEP <= a < 180 * STEP}
    runs = []
    for b, a in sorted(squares):
        if runs and runs[-1][0] == b and runs[-1][2] == a:
            runs[-1][2] = a + 1
        else:
            runs.append([b, a, a + 1])
    # The same run on the next row makes one rectangle.
    open_, done = {}, []
    for b, a, c in runs:
        r = open_.get((a, c))
        if r and r[3] == b:
            r[3] = b + 1
        else:
            open_[(a, c)] = r = [a, b, c, b + 1]
            done.append(r)
    return [[[[w, s], [e, s], [e, n], [w, n], [w, s]]] for w, s, e, n in ([v / STEP for v in r] for r in done)]


def cut(name, sources):
    zone = json.loads(FILE.read_text())[name]
    folder = sources / name
    (folder / "osm").mkdir(parents=True, exist_ok=True)
    osmium = lambda *args: subprocess.run(["osmium", *map(str, args)], check=True)
    with tempfile.TemporaryDirectory(dir=sources) as tmp:
        tmp = pathlib.Path(tmp)
        ferries, files = [], []
        for i, extract in enumerate(zone["extracts"]):
            # The workflow puts the files there, thus Geofabrik gives each file one time for all the Zones.
            fetch.osm(sources / "extracts" / extract, extract)
            files.append(next((sources / "extracts" / extract).glob("*.osm.pbf")))
            osmium("tags-filter", "--no-progress", "--overwrite", "-o", tmp / "ferries.osm.pbf", files[-1], "w/route=ferry,shuttle_train")
            osmium("export", "--no-progress", "--overwrite", "--geometry-types=linestring", "-f", "geojsonseq", "-x", "print_record_separator=false", "-o", tmp / "ferries.json", tmp / "ferries.osm.pbf")
            ferries += survey.lines_of(open(tmp / "ferries.json"))
        polygon = area(zone["cells"], ferries)
        for i, file in enumerate(files):
            (tmp / "cut.json").write_text(json.dumps({"directory": str(tmp), "extracts": [{"output": f"{i}.osm.pbf", "multipolygon": polygon}]}))
            # The full borders of the countries: Valhalla takes the speeds and the rules of a road from its country.
            osmium("extract", "--no-progress", "-s", "smart", "-S", "types=multipolygon,boundary", "-c", tmp / "cut.json", file)
            file.unlink()
        # `merge` keeps one copy of the same version. Geofabrik can change the day between two downloads: `time-filter` keeps the last version.
        osmium("merge", "--no-progress", "--overwrite", "-o", tmp / "all.osm.pbf", *(tmp / f"{i}.osm.pbf" for i in range(len(files))))
        osmium("time-filter", "--no-progress", "--overwrite", "-o", folder / "osm/zone.osm.pbf", tmp / "all.osm.pbf")
    (folder / "cells").write_text(" ".join(map(str, zone["cells"])) + "\n")


if __name__ == "__main__":
    # The cell 2931 is 24-28° E, 38-42° N. A ferry from it to 35.35° N, 25.15° E.
    assert box(2931) == (23, 37, 29, 43) and cell_of(survey.square_of(24.5, 38.5)) == 2931
    rings = area([2931], [[(25.0, 37.5), (25.15, 35.35)], [(1.0, 1.0), (2.0, 2.0)]])
    assert [r[0][0] for r in rings] == [[25.0, 35.2], [23.0, 37.0]] and rings[0][0][2] == [25.3, 35.5]
    # Two cells side by side give one rectangle.
    assert len(area([2931, 2932], [])) == 1
    assert groups({1: 5, 2: 5, 3: 1, 91: 1}, 6) == [[1, 91], [2, 3]] and groups({1: 9}, 6) == [[1]]
    square = lambda x, y: str(survey.square_of(x, y))
    test = plan({"squares": {"a": {square(24.5, 38.5): 9}, "b": {square(23.5, 38.5): 9}, "c": {square(25, 35): 9}, "d": {square(50, 50): 9}}, "ferries": [[[24.5, 38.5], [25, 35]]]}, {"r": {"osm": ["a"]}, "s": {"osm": ["b"]}}, 9)
    assert test["zone-2931"] == {"cells": [2931], "extracts": ["a", "b", "c"], "regions": ["r"]}
    more = plan({"squares": {"a": {square(24.5, 38.5): 9, square(29, 38.5): 9}}, "ferries": []}, {"r": {"osm": ["a"]}}, 99, [[2931]])
    assert [z["cells"] for z in more.values()] == [[2931], [2932]]
    match sys.argv[1:]:
        case ["plan", limit, *files] if files:
            parts = [json.load(open(f)) for f in files]
            found = {"squares": {e: s for p in parts for e, s in p["squares"].items()}, "ferries": [f for p in parts for f in p["ferries"]]}
            if absent := {e for z in json.loads(FILE.read_text()).values() for e in z["extracts"]} - found["squares"].keys():
                sys.exit(f"the survey must have all the extracts, else the Zones lose them. Absent: {', '.join(sorted(absent)[:9])}")
            zones = plan(found, fetch.REGIONS, int(limit), [z["cells"] for z in json.loads(FILE.read_text()).values()])
            FILE.write_text("{\n" + ",\n".join(f"  {json.dumps(k)}: {json.dumps(v)}" for k, v in zones.items()) + "\n}\n")
            print(f"{len(zones)} Zones, {sum(len(z['extracts']) for z in zones.values())} downloads")
        case ["--test"]:
            pass
        case ["cut", name, sources]:
            cut(name, pathlib.Path(sources).resolve())
        case _:
            sys.exit(__doc__)
