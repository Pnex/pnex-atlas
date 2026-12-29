# Compares /v1/reverse of the Geocoder (127.0.0.1:4001) with the Oracle (127.0.0.1:4000) on N random points.
# Usage: python3 -I tools/compare_reverse.py <N> [show]
import json, sys, time, urllib.request, urllib.error
N = int(sys.argv[1]); SHOW = len(sys.argv) > 2
def post(url, body):
    return json.load(urllib.request.urlopen(urllib.request.Request(url, json.dumps(body).encode(), {"Content-Type": "application/json"})))
sample = post("http://localhost:9200/pelias/_search", {"size": N, "_source": ["center_point"], "query": {"function_score": {"random_score": {"seed": 11, "field": "_seq_no"}}}})
def get(base, q):
    t = time.perf_counter()
    try: body = urllib.request.urlopen(base + "/v1/reverse?" + q).read()
    except urllib.error.HTTPError as e: body = e.read()
    d = json.loads(body); d["geocoding"].pop("timestamp"); d["geocoding"].pop("attribution")
    return d, time.perf_counter() - t
def key(f): return (f["properties"]["distance"], f["properties"]["gid"])
same = same_sorted = same_dist = 0; times = [0, 0]; fields = {}
cases = []
for i, h in enumerate(sample["hits"]["hits"]):
    lat = h["_source"]["center_point"]["lat"] + ((i * 7919) % 1000) / 1000 * 0.009 - 0.0045
    lon = h["_source"]["center_point"]["lon"] + ((i * 104729) % 1000) / 1000 * 0.009 - 0.0045
    extra = ["", "&size=3", "&layers=address", "&sources=osm", "&size=1&lang=fr", "&layers=venue&size=5"][i % 6]
    cases.append(f"point.lat={lat:.6f}&point.lon={lon:.6f}{extra}")
for i in range(60):
    lat = 49.55 + (i * 0.0331) % 1.9; lon = 2.6 + (i * 0.0617) % 3.7
    extra = ["&layers=locality", "&layers=region,county", "&layers=neighbourhood", "&layers=country", "&layers=localadmin&boundary.circle.radius=2", "&layers=coarse"][i % 6]
    cases.append(f"point.lat={lat:.5f}&point.lon={lon:.5f}{extra}")
cases += ["point.lat=50.85&point.lon=4.35&boundary.country=BEL", "point.lat=50.85&point.lon=4.35&boundary.country=FR",
          "point.lat=50.75&point.lon=2.9&boundary.country=FRA&size=5", "point.lat=50.75&point.lon=2.9&boundary.country=BE,FR&size=5",
          "point.lat=50.85&point.lon=4.35&boundary.gid=whosonfirst:locality:101748101",
          "point.lat=50.85&point.lon=4.35&boundary.gid=whosonfirst:neighbourhood:85797359&size=3",
          "point.lat=50.85&point.lon=4.35&boundary.gid=whosonfirst:country:1&layers=address"]
cases += ["point.lat=51.6&point.lon=2.5", "point.lat=51.4&point.lon=2.9&layers=address,locality", "point.lat=50.0&point.lon=10.0",
          "point.lat=50.85&point.lon=4.35&layers=locality,region", "point.lat=50.85&point.lon=4.35&layers=locality,venue&sources=wof",
          "point.lat=95&point.lon=4", "point.lat=50.85", "point.lat=50.85&point.lon=4.35&boundary.circle.radius=0.05", "point.lat=50.85&point.lon=4.35&boundary.circle.lat=1&foo=2"]
for q in cases:
    a, ta = get("http://127.0.0.1:4001/pelias", q); b, tb = get("http://127.0.0.1:4000", q)
    times[0] += ta; times[1] += tb
    if a == b: same += 1; same_sorted += 1; same_dist += 1; continue
    fa, fb = a["features"], b["features"]
    if [f["properties"]["distance"] for f in fa] == [f["properties"]["distance"] for f in fb]: same_dist += 1
    a2 = json.loads(json.dumps(a)); b2 = json.loads(json.dumps(b))
    a2["features"].sort(key=key); b2["features"].sort(key=key); a2.pop("bbox", None); b2.pop("bbox", None)
    if a2 == b2: same_sorted += 1; continue
    if a["geocoding"] != b["geocoding"]: fields["geocoding"] = fields.get("geocoding", 0) + 1
    if SHOW and a2 != b2:
        print(q); print("  ours  ", [(f["properties"]["gid"], f["properties"]["distance"]) for f in fa][:6]); print("  oracle", [(f["properties"]["gid"], f["properties"]["distance"]) for f in fb][:6])
        if a["geocoding"] != b["geocoding"]: print("  geocoding", a["geocoding"], "\n            ", b["geocoding"])
n = len(cases)
print(f"{same} of {n} same response, {same_sorted} same Features in another order of equal distances, {same_dist} same distances")
print(f"geocoding differs in {fields.get('geocoding', 0)}; mean HTTP time ours {times[0]/n*1000:.1f} ms, Oracle {times[1]/n*1000:.1f} ms")
