#!/usr/bin/env python3
"""Compares PNeX Valhalla with the Routing oracle: the same requests, the same responses (docs/architecture/routing.md §4).

usage: routing_compare.py <oracle URL> <PNeX Valhalla URL> <points.jsonl>
Each line of points.jsonl has "at": [lon, lat]. The two servers must read the same Tile extract.
"""
import collections, concurrent.futures, json, random, sys, time, urllib.error, urllib.parse, urllib.request

oracle, ours, points = sys.argv[1:]
random.seed(7)
P = [p["at"] for p in map(json.loads, open(points)) if p.get("at")]
LL = lambda p: {"lat": p[1], "lon": p[0]}
near = lambda a: min(random.sample(P, min(80, len(P))), key=lambda b: abs(b[0] - a[0]) + abs(b[1] - a[1]))
COSTINGS = ["auto", "bicycle", "pedestrian", "truck", "bus", "motor_scooter", "motorcycle", "taxi"]
LANGUAGES = ["en-US", "fr-FR", "nl-NL", "de-DE", "ja-JP"]


def send(base, method, path, body, headers={"Content-Type": "application/json"}):
    t = time.time()
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, body, headers, method=method), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    data = r.read()
    kind = (r.headers.get("Content-Type") or "").lower().replace(" ", "")
    try:
        data = json.loads(data)
    except ValueError:
        pass
    return (r.status, kind, data), (time.time() - t) * 1000


def requests():
    for i in range(400):
        a = random.choice(P)
        d = {"locations": [LL(a), LL(random.choice(P) if i % 2 else near(a))], "costing": COSTINGS[i % 8] if i % 2 == 0 else COSTINGS[i % 4 // 2 * 3], "units": "kilometers", "language": random.choice(LANGUAGES)}
        d |= {"alternates": 2} if i % 7 == 0 else {}
        d |= {"format": ["osrm", "gpx"][i % 2]} if i % 9 == 0 else {}
        d |= {"date_time": {"type": 1, "value": "2026-12-21T08:00"}} if i % 11 == 0 else {}
        yield "route", d
    for i in range(100):
        yield "locate", {"locations": [LL(random.choice(P))], "costing": "auto", "verbose": bool(i % 2)}
    for i in range(60):
        a = random.choice(P)
        yield "sources_to_targets", {"sources": [LL(a), LL(near(a))], "targets": [LL(near(a)) for _ in range(5)], "costing": COSTINGS[i % 3]}
        yield "isochrone", {"locations": [LL(a)], "costing": COSTINGS[i % 3], "contours": [{"time": 5}, {"time": 10}], "polygons": bool(i % 2)}
    for i in range(40):
        a = random.choice(P)
        yield "optimized_route", {"locations": [LL(a)] + [LL(near(a)) for _ in range(4)], "costing": "auto"}
        yield "expansion", {"locations": [LL(a)], "costing": "pedestrian", "action": "isochrone", "contours": [{"time": 3}], "expansion_properties": ["duration"]}


def edges():
    a, b = LL(P[0]), LL(near(P[0]))
    ok = json.dumps({"locations": [a, b], "costing": "auto"})
    q = urllib.parse.quote
    yield "GET", f"/route?json={q(ok)}", None
    yield "GET", f"/route?json={q(ok)}&language=fr-FR&units=miles", None
    yield "POST", "/route?language=fr-FR", ok.encode()
    yield "GET", "/status", None
    yield "GET", "/route", None
    yield "GET", "/nothing", None
    yield "GET", "/", None
    yield "PUT", "/route", ok.encode()
    yield "POST", "/route", b"{bad"
    yield "POST", "/route", b"[]"
    yield "GET", f"/height?json={q(json.dumps({'shape': [a, b]}))}", None
    for path, d in [
        ("route", {"locations": [a], "costing": "auto"}),
        ("route", {"locations": [a], "costing": "auto", "format": "osrm"}),
        ("route", {"locations": [LL([0, 0]), a], "costing": "auto"}),
        ("route", {"locations": [a, b], "costing": "plane"}),
        ("route", {"locations": [a, b]}),
        ("route", {"locations": [a, b], "costing": "auto_shorter", "alternates": 2}),
        ("route", {"locations": [a, b], "costing": "auto_shorter", "format": "osrm"}),
        ("isochrone", {"locations": [a], "costing": "auto_shorter", "contours": [{"time": 5}]}),
        ("sources_to_targets", {"sources": [a], "targets": [b], "costing": "auto_shorter"}),
        ("locate", {"locations": [a], "costing": "auto_shorter"}),
        ("route", {"locations": [{"lat": "x", "lon": 4}, b], "costing": "auto"}),
        ("route", {"locations": [a, b], "costing": "auto", "date_time": {"type": 9}}),
        ("route", {"locations": [a] * 60, "costing": "auto"}),
        ("isochrone", {"locations": [a], "costing": "auto"}),
        ("isochrone", {"locations": [a], "costing": "auto", "contours": [{"time": 500}]}),
        ("trace_route", {"costing": "auto"}),
        ("centroid", {"locations": [a, b], "costing": "auto"}),
        ("transit_available", {"locations": [a]}),
    ]:
        yield "POST", "/" + path, json.dumps(d).encode()


def traces(routes):
    """The shape of a route, as a trace."""
    for i, r in enumerate(routes):
        body = {"encoded_polyline": r["trip"]["legs"][0]["shape"], "costing": "auto", "shape_match": ["map_snap", "edge_walk", "walk_or_snap"][i % 3]}
        yield ["trace_route", "trace_attributes"][i % 2], body


def main():
    todo = [("POST", "/" + a, json.dumps(d).encode()) for a, d in requests()] + list(edges())
    plain = [t for t in todo if t[1] == "/route" and t[2] and b'"costing": "auto"' in t[2] and b"format" not in t[2]][:60]
    trips = [send(oracle, *t)[0][2] for t in plain]
    todo += [("POST", "/" + a, json.dumps(d).encode()) for a, d in traces([t for t in trips if isinstance(t, dict) and "trip" in t])]
    rows, bad = collections.defaultdict(lambda: [0, 0, [], []]), []

    def one(t):
        (x, tx), (y, ty) = send(oracle, *t), send(ours, *t)
        # Some responses of the oracle change between two identical requests.
        return t, x, y, tx, ty, x == y or any(send(oracle, *t)[0] == y for _ in range(3))

    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        for t, x, y, tx, ty, same in pool.map(one, todo):
            row = rows[t[1].split("?")[0]]
            row[0] += 1
            row[1] += same
            row[2].append(tx)
            row[3].append(ty)
            if not same:
                bad.append((t, x, y))
    for path, (n, same, tx, ty) in sorted(rows.items()):
        p = lambda v, q: sorted(v)[int(len(v) * q)]
        print(f"{path}: {same} of {n} the same | p50, p95 in ms: oracle {p(tx, .5):.1f} {p(tx, .95):.1f}, PNeX Valhalla {p(ty, .5):.1f} {p(ty, .95):.1f}")
    for t, x, y in bad[:40]:
        print("\n" + t[0], t[1][:100], (t[2] or b"")[:200], "\n  oracle:", str(x)[:300], "\n  ours:  ", str(y)[:300])
    sys.exit(bool(bad))


main()
