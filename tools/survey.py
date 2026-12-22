#!/usr/bin/env python3
"""Counts the road Nodes in each square of 1° and lists the ferries, from Geofabrik extracts (docs/architecture/routing.md §3.2).

survey.py <output.json> <extract> [<extract> ...]     needs `osmium` in the PATH, for example `survey.py out.json europe/malta`

The output: `{"squares": {"<extract>": {"<square>": <Nodes>}}, "ferries": [[[lon, lat], [lon, lat]], …]}`, with the two ends of each ferry.
A square is a number: 360 in a row from 180° W, from the south.
"""
import collections, json, pathlib, subprocess, sys, tempfile

import fetch


def square_of(lon, lat):
    return min(int(lat + 90), 179) * 360 + min(int(lon + 180), 359)


def lines_of(file):
    """The lines of a `geojsonseq` file. With no line, osmium writes an empty row."""
    return [json.loads(row)["geometry"]["coordinates"] for row in file if row.strip()]


def survey(extract, tmp):
    fetch.osm(tmp, extract)
    pbf = tmp / f"{extract.split('/')[-1]}.osm.pbf"
    osmium = lambda *args: subprocess.run(["osmium", *map(str, args)], check=True)
    osmium("tags-filter", "--no-progress", "--overwrite", "-o", tmp / "roads.osm.pbf", pbf, "w/highway")
    osmium("tags-filter", "--no-progress", "--overwrite", "-o", tmp / "ferries.osm.pbf", pbf, "w/route=ferry,shuttle_train")
    pbf.unlink()
    osmium("export", "--no-progress", "--overwrite", "--geometry-types=linestring", "-f", "geojsonseq", "-x", "print_record_separator=false", "-o", tmp / "ferries.json", tmp / "ferries.osm.pbf")
    lines = lines_of(open(tmp / "ferries.json"))
    squares = collections.Counter()
    with subprocess.Popen(["osmium", "cat", "--no-progress", "-t", "node", "-f", "opl,add_metadata=false", "-o", "-", tmp / "roads.osm.pbf"], stdout=subprocess.PIPE) as p:
        for line in p.stdout:
            # `n<id> T<tags> x<lon> y<lat>`: the tags have no space.
            _, lon, lat = line.rsplit(b" ", 2)
            squares[square_of(float(lon[1:]), float(lat[1:]))] += 1
    if p.returncode:
        raise SystemExit(f"{extract}: osmium gives {p.returncode}")
    return squares, [[l[0], l[-1]] for l in lines]


def main(out, *extracts):
    found = {"squares": {}, "ferries": []}
    for extract in extracts:
        with tempfile.TemporaryDirectory(dir=pathlib.Path(out).resolve().parent) as tmp:
            squares, ferries = survey(extract, pathlib.Path(tmp))
        found["squares"][extract] = dict(sorted(squares.items()))
        found["ferries"] += ferries
        print(f"{extract}: {sum(squares.values())} road Nodes in {len(squares)} squares, {len(ferries)} ferries", flush=True)
    pathlib.Path(out).write_text(json.dumps(found))


if __name__ == "__main__":
    assert square_of(6.1, 49.6) == 139 * 360 + 186 and square_of(180, 90) == 180 * 360 - 1
    assert lines_of(["\n"]) == [] and lines_of(['{"geometry": {"coordinates": [[1, 2]]}}\n']) == [[[1, 2]]]
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    main(*sys.argv[1:])
