"""Checks "<city> railway station" and the other kinds of Places (D136): the first result must be a venue near the city.

Usage: python3 tools/city_places.py http://localhost:4001/pelias [threads]
"""
import json
import math
import sys
import time
import urllib.parse
import urllib.request
from concurrent.futures import ThreadPoolExecutor

CITIES = {
    "Paris": (48.86, 2.35), "London": (51.51, -0.13), "Berlin": (52.52, 13.40), "Madrid": (40.42, -3.70), "Rome": (41.90, 12.50),
    "Vienna": (48.21, 16.37), "Cairo": (30.04, 31.24), "Mumbai": (19.08, 72.88), "Delhi": (28.65, 77.22), "Lagos": (6.52, 3.38),
    "Nairobi": (-1.29, 36.82), "Mombasa": (-4.04, 39.67), "Lima": (-12.05, -77.04), "Toronto": (43.65, -79.38), "Chicago": (41.88, -87.63),
    "Houston": (29.76, -95.37), "Dallas": (32.78, -96.80), "Sydney": (-33.87, 151.21), "Melbourne": (-37.81, 144.96), "Beijing": (39.90, 116.40),
    "Shanghai": (31.23, 121.47), "Osaka": (34.69, 135.50), "Seoul": (37.57, 126.98), "Bangkok": (13.76, 100.50), "Jakarta": (-6.20, 106.85),
    "Istanbul": (41.01, 28.98), "Moscow": (55.76, 37.62), "Warsaw": (52.23, 21.01), "Kampala": (0.32, 32.58), "Accra": (5.56, -0.20),
    "Dakar": (14.69, -17.45), "Tunis": (36.81, 10.18), "Casablanca": (33.57, -7.59), "Karachi": (24.86, 67.01), "Dhaka": (23.81, 90.41),
    "Manila": (14.60, 120.98), "Santiago": (-33.45, -70.67), "Lyon": (45.76, 4.84), "Brussels": (50.85, 4.35), "Lille": (50.63, 3.06),
}
TEXTS = {
    "{} railway station": list(CITIES),
    "railway station, {}": ["Paris", "Sydney", "Warsaw", "Nairobi"],
    "gare de {}": ["Paris", "Madrid", "Lille"],
    "{} airport": ["Paris", "Madrid", "Nairobi", "Cairo", "Istanbul", "Sydney", "Lima", "London"],
    "{} museum": ["Paris", "Cairo", "London", "Berlin", "Madrid"],
    "{} university": ["Paris", "Jakarta", "Warsaw", "Cairo"],
    "{} hospital": ["Paris", "Madrid", "Nairobi"],
    "{} metro station": ["Paris", "Santiago", "Madrid", "Delhi"],
}


# A museum or a metro station near the city is not the answer. One of these words must be in the label of the first result.
MAIN = {
    "Paris": ["Gare", "Paris-", "Paris "], "London": ["London", "St Pancras", "King", "Euston", "Paddington", "Victoria", "Waterloo", "Liverpool"], "Berlin": ["Berlin Haupt", "Berlin H"],
    "Madrid": ["Atocha", "Chamart"], "Rome": ["Termini"], "Vienna": ["Wien Haupt", "Wien H"], "Sydney": ["Central"], "Moscow": ["вокзал", "Москва-Пасс"], "Delhi": ["New Delhi", "Delhi J", "Old Delhi"],
    "Lyon": ["Part-Dieu", "Perrache"], "Lille": ["Lille"], "Warsaw": ["Warszawa"], "Nairobi": ["Nairobi"], "Brussels": ["Brux", "Brussel"],
}


def km(a, b):
    (p, x), (q, y) = [tuple(map(math.radians, c)) for c in (a, b)]
    return 12742 * math.asin(math.sqrt(math.sin((q - p) / 2) ** 2 + math.cos(p) * math.cos(q) * math.sin((y - x) / 2) ** 2))


def check(case):
    text, city = case
    url = sys.argv[1] + "/v1/search?" + urllib.parse.urlencode({"text": text.format(city), "size": 1})
    start = time.time()
    try:
        first = json.load(urllib.request.urlopen(url, timeout=40))["features"][0]
    except Exception as e:  # a refused request is a bad result too
        return text.format(city), False, time.time() - start, repr(e)[:60]
    lon, lat = first["geometry"]["coordinates"]
    good = first["properties"]["layer"] == "venue" and km((lat, lon), CITIES[city]) < 60
    label = first["properties"]["label"]
    if ("station" in text or "gare" in text) and "metro" not in text and city in MAIN:
        good = good and any(word in label.split(",")[0] for word in MAIN[city])
    return text.format(city), good, time.time() - start, label


if __name__ == "__main__":
    cases = [(text, city) for text, cities in TEXTS.items() for city in cities]
    with ThreadPoolExecutor(int(sys.argv[2]) if len(sys.argv) > 2 else 3) as pool:
        results = list(pool.map(check, cases))
    for text, good, seconds, label in results:
        print("  " if good else "XX", f"{text:<28}{seconds:5.1f} s  {label}")
    bad = sum(not r[1] for r in results)
    print(f"bad {bad} of {len(results)}, longest {max(r[2] for r in results):.1f} s")
    sys.exit(bad > 0)
