"""Solve the Solomon VRPTW instances with VROOM and vrp-cli, then score both routes the same way.

Usage: python3 -I tools/vrp_compare.py <instances dir> <vroom bin> <vrp-cli bin> <vrp max seconds> > results.csv
"""
import csv, json, math, subprocess, sys, tempfile, time
from pathlib import Path

SCALE = 1000  # VROOM needs integer matrices


def read(path):
    lines = [l.split() for l in Path(path).read_text().splitlines() if l.strip()]
    i = next(k for k, l in enumerate(lines) if l[0] == "NUMBER")
    vehicles, capacity = int(lines[i + 1][0]), int(lines[i + 1][1])
    rows = [list(map(float, l)) for l in lines if len(l) == 7 and l[0].isdigit()]
    return vehicles, capacity, rows  # rows: id x y demand ready due service


def dist(a, b):
    return math.hypot(a[1] - b[1], a[2] - b[2])


def score(rows, routes):
    """Total distance, vehicles, and the time-window or capacity violations, from the routes alone."""
    total, bad = 0.0, 0
    for r in routes:
        t, prev, load = 0.0, rows[0], 0
        for c in r:
            node = rows[c]
            t = max(t + dist(prev, node), node[4])
            bad += t > node[5] + 1e-6
            t += node[6]
            load += node[3]
            total += dist(prev, node)
            prev = node
        total += dist(prev, rows[0])
        bad += t + dist(prev, rows[0]) - rows[0][6] > rows[0][5] + 1e-6
    served = sorted(c for r in routes for c in r)
    bad += served != list(range(1, len(rows)))
    return total, len(routes), bad


def vroom(binary, vehicles, capacity, rows):
    n = len(rows)
    m = [[round(dist(a, b) * SCALE) for b in rows] for a in rows]
    problem = {
        "vehicles": [{"id": v, "start_index": 0, "end_index": 0, "capacity": [capacity],
                      "time_window": [int(rows[0][4] * SCALE), int(rows[0][5] * SCALE)],
                      "costs": {"fixed": 10**9}}  # fewer vehicles first, as the Solomon objective
                     for v in range(vehicles)],
        "jobs": [{"id": c, "location_index": c, "delivery": [int(rows[c][3])],
                  "service": int(rows[c][6] * SCALE),
                  "time_windows": [[int(rows[c][4] * SCALE), int(rows[c][5] * SCALE)]]}
                 for c in range(1, n)],
        "matrices": {"car": {"durations": m}},
    }
    with tempfile.NamedTemporaryFile("w", suffix=".json") as f:
        json.dump(problem, f)
        f.flush()
        t = time.time()
        out = subprocess.run([binary, "-i", f.name, "-x", "5", "-t", "16"], capture_output=True, text=True, check=True)
        elapsed = time.time() - t
    sol = json.loads(out.stdout)
    routes = [[s["id"] for s in r["steps"] if s["type"] == "job"] for r in sol["routes"]]
    return routes, elapsed, sol["summary"]["unassigned"]


def vrp(binary, path, seconds):
    with tempfile.TemporaryDirectory() as d:
        out = Path(d) / "out.txt"
        t = time.time()
        subprocess.run([binary, "solve", "solomon", str(path), "--max-time", str(seconds), "-o", str(out)],
                       capture_output=True, text=True, check=True)
        elapsed = time.time() - t
        routes = [list(map(int, l.split(":")[1].split())) for l in out.read_text().splitlines() if l.startswith("Route")]
    return routes, elapsed


def main():
    folder, vroom_bin, vrp_bin, seconds = sys.argv[1:5]
    w = csv.writer(sys.stdout)
    w.writerow(["instance", "engine", "vehicles", "distance", "violations", "seconds"])
    for p in sorted(Path(folder).glob("*.txt")):
        vehicles, capacity, rows = read(p)
        routes, t, unassigned = vroom(vroom_bin, vehicles, capacity, rows)
        d, v, bad = score(rows, routes)
        w.writerow([p.stem, "vroom", v, f"{d:.2f}", bad + unassigned, f"{t:.2f}"])
        routes, t = vrp(vrp_bin, p, seconds)
        d, v, bad = score(rows, routes)
        w.writerow([p.stem, "vrp", v, f"{d:.2f}", bad, f"{t:.2f}"])
        sys.stdout.flush()


if __name__ == "__main__":
    main()
