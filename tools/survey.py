#!/usr/bin/env python3
"""Counts the road Nodes in each cell of 4° and lists the ferries, from Geofabrik extracts (docs/architecture/routing.md §3.2).

survey.py <output.json> <extract> [<extract> ...]     needs `osmium` in the PATH, for example `survey.py out.json europe/malta`

The output: `{"cells": {"<extract>": {"<cell>": <Nodes>}}, "ferries": [[[lon, lat], [lon, lat]], …]}`, with the two ends of each ferry.
"""
import collections, json, pathlib, subprocess, sys, tempfile

import fetch


def cell_of(lon, lat):
    """The number of the Tile of the level 0 of Valhalla."""
    return min(int((lat + 90) // 4), 44) * 90 + min(int((lon + 180) // 4), 89)


def survey(extract, tmp):
    fetch.osm(tmp, extract)
    pbf = tmp / f"{extract.split('/')[-1]}.osm.pbf"
    osmium = lambda *args: subprocess.run(["osmium", *map(str, args)], check=True)
    osmium("tags-filter", "--no-progress", "--overwrite", "-o", tmp / "roads.osm.pbf", pbf, "w/highway")
    osmium("tags-filter", "--no-progress", "--overwrite", "-o", tmp / "ferries.osm.pbf", pbf, "w/route=ferry,shuttle_train")
    pbf.unlink()
    osmium("export", "--no-progress", "--overwrite", "--geometry-types=linestring", "-f", "geojsonseq", "-x", "print_record_separator=false", "-o", tmp / "ferries.json", tmp / "ferries.osm.pbf")
    lines = [json.loads(line)["geometry"]["coordinates"] for line in open(tmp / "ferries.json")]
    cells = collections.Counter()
    with subprocess.Popen(["osmium", "cat", "--no-progress", "-t", "node", "-f", "opl,add_metadata=false", "-o", "-", tmp / "roads.osm.pbf"], stdout=subprocess.PIPE) as p:
        for line in p.stdout:
            # `n<id> T<tags> x<lon> y<lat>`: the tags have no space.
            _, lon, lat = line.rsplit(b" ", 2)
            cells[cell_of(float(lon[1:]), float(lat[1:]))] += 1
    if p.returncode:
        raise SystemExit(f"{extract}: osmium gives {p.returncode}")
    return cells, [[l[0], l[-1]] for l in lines]


def main(out, *extracts):
    found = {"cells": {}, "ferries": []}
    for extract in extracts:
        with tempfile.TemporaryDirectory(dir=pathlib.Path(out).resolve().parent) as tmp:
            cells, ferries = survey(extract, pathlib.Path(tmp))
        found["cells"][extract] = dict(sorted(cells.items()))
        found["ferries"] += ferries
        print(f"{extract}: {sum(cells.values())} road Nodes in {len(cells)} cells, {len(ferries)} ferries", flush=True)
    pathlib.Path(out).write_text(json.dumps(found))


if __name__ == "__main__":
    assert cell_of(6.1, 49.6) == 3106 and cell_of(180, 90) == 4049
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    main(*sys.argv[1:])
