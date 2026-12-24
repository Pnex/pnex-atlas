#!/usr/bin/env python3
"""Difficult routes on a server with the Router of the world: many countries, all the continents, stops.

    routing_campaign.py <port>                              each route two times: no Tile in the Cache, then all of them
    routing_campaign.py <port> --reference <port> -n 150    random routes on two servers: the full answers must be equal
"""
import argparse
import collections
import concurrent.futures
import json
import math
import random
import time
import urllib.error
import urllib.parse
import urllib.request

CITIES = {
    "paris": (48.8566, 2.3522), "lyon": (45.764, 4.8357), "brussels": (50.8503, 4.3517), "berlin": (52.52, 13.405),
    "warsaw": (52.2297, 21.0122), "moscow": (55.7558, 37.6173), "beijing": (39.9042, 116.4074), "shanghai": (31.2304, 121.4737),
    "urumqi": (43.8256, 87.6168), "almaty": (43.222, 76.8512), "ulaanbaatar": (47.8864, 106.9057), "istanbul": (41.0082, 28.9784),
    "tehran": (35.6892, 51.389), "delhi": (28.6139, 77.209), "bangkok": (13.7563, 100.5018), "singapore": (1.3521, 103.8198),
    "lisbon": (38.7223, -9.1393), "hanoi": (21.0285, 105.8542), "north-cape": (71.1695, 25.7831), "cairo": (30.0444, 31.2357),
    "cape-town": (-33.9249, 18.4241), "nairobi": (-1.2921, 36.8219), "new-york": (40.7128, -74.006), "los-angeles": (34.0522, -118.2437),
    "mexico": (19.4326, -99.1332), "panama": (8.9824, -79.5199), "anchorage": (61.2181, -149.9003), "buenos-aires": (-34.6037, -58.3816),
    "lima": (-12.0464, -77.0428), "bogota": (4.711, -74.0721), "london": (51.5074, -0.1278), "rome": (41.9028, 12.4964),
    "athens": (37.9838, 23.7275), "geneva": (46.2044, 6.1432), "milan": (45.4642, 9.19), "kehl": (48.5728, 7.8152),
    "strasbourg": (48.5734, 7.7521),
}
ROUTES = """strasbourg kehl
paris lyon
paris brussels
geneva milan
paris berlin
paris warsaw
lisbon warsaw
london rome
paris athens
lisbon north-cape
beijing shanghai
paris moscow
moscow almaty
urumqi almaty
ulaanbaatar beijing
urumqi paris
beijing paris
paris beijing
shanghai lisbon
paris istanbul
istanbul tehran
paris tehran
delhi paris
bangkok singapore
hanoi bangkok
hanoi paris
new-york los-angeles
los-angeles mexico
anchorage panama
lima buenos-aires
bogota buenos-aires
cairo nairobi
nairobi cape-town
cairo cape-town
paris geneva milan rome
paris brussels berlin warsaw moscow
beijing urumqi almaty moscow paris"""
# Towns near the limits of the Zones in Europe.
BORDERS = [(51.2, 4.4), (50.85, 4.35), (52.37, 4.9), (51.5, -0.12), (50.63, 3.06), (49.6, 6.13), (48.57, 7.75), (47.56, 7.59), (46.2, 6.14),
           (47.37, 8.54), (45.46, 9.19), (48.14, 11.58), (47.27, 11.4), (46.05, 14.5), (45.8, 15.98), (48.2, 16.37), (50.08, 14.43),
           (48.15, 17.1), (47.5, 19.04), (49.2, 16.6), (45.65, 13.77), (47.05, 15.44), (48.72, 21.26), (46.77, 23.6), (50.94, 6.96), (47.14, 9.52)]


def ask(port, points, costing="auto"):
    """The status, the body and the time in seconds."""
    query = {"locations": [{"lat": lat, "lon": lon} for lat, lon in points], "costing": costing}
    url = f"http://127.0.0.1:{port}/valhalla/route?json=" + urllib.parse.quote(json.dumps(query))
    start = time.time()
    try:
        with urllib.request.urlopen(url, timeout=600) as r:
            status, body = r.status, json.load(r)
    except urllib.error.HTTPError as e:
        status, body = e.code, e.read().decode()
    except (OSError, ValueError) as e:
        status, body = 0, repr(e)
    return status, body, time.time() - start


def km(a, b):
    """The distance between two points, in a straight line."""
    (y1, x1), (y2, x2) = (map(math.radians, p) for p in (a, b))
    return 12742 * math.asin(math.sqrt(math.sin((y2 - y1) / 2) ** 2 + math.cos(y1) * math.cos(y2) * math.sin((x2 - x1) / 2) ** 2))


def known(port):
    failed = 0
    for route in ROUTES.splitlines():
        points = [CITIES[c] for c in route.split()]
        status, body, first = ask(port, points)
        status2, body2, second = ask(port, points)
        text = f"{route:38} first {first:5.1f} s, second {second:4.1f} s  "
        if status != 200:
            failed += 1
            print(f"{text}FAILED {status} {str(body)[:120]}", flush=True)
            continue
        summary = body["trip"]["summary"]
        ratio = summary["length"] / sum(map(km, points, points[1:]))
        # A route is not shorter than the straight line. The longest correct ones go around a mountain or a sea.
        wrong = "" if status2 == 200 and body == body2 and 0.99 < ratio < 2.5 else "  WRONG"
        failed += bool(wrong)
        print(f"{text}{summary['length']:6.0f} km {summary['time'] / 3600:6.1f} h, {ratio:.2f} x the straight line{wrong}", flush=True)
    return failed


def compare(port, reference, count):
    jobs = []
    for _ in range(count):
        costing = random.choices(["auto", "truck", "bicycle", "pedestrian"], [6, 2, 2, 1])[0]
        a, far = random.choice(BORDERS), costing in ("auto", "truck")
        b, d = (random.choice(BORDERS), 0.25) if far else (a, 0.12)
        jobs.append(([tuple(round(v + random.uniform(-d, d), 5) for v in p) for p in (a, b)], costing))
    with concurrent.futures.ThreadPoolExecutor(6) as pool:
        results = list(pool.map(lambda j: (ask(port, *j), ask(reference, *j)), jobs))
    ends = collections.Counter("equal" if a[:2] == b[:2] else f"status {a[0]}, reference {b[0]}" for a, b in results)
    times = sorted(a[2] for a, _ in results)
    print(dict(ends), f"p50 {times[count // 2]:.2f} s, p95 {times[count * 95 // 100]:.2f} s, longest {times[-1]:.1f} s,",
          sum(a[0] == 200 for a, _ in results), "with a route")
    return count - ends["equal"]


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("port", type=int)
    p.add_argument("--reference", type=int, help="the port of a server with all its Tiles")
    p.add_argument("-n", type=int, default=150)
    p.add_argument("--seed", type=int, default=7)
    a = p.parse_args()
    random.seed(a.seed)
    raise SystemExit(min(1, compare(a.port, a.reference, a.n) if a.reference else known(a.port)))
