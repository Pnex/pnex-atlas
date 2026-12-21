# Checks the Nominatim, Photon and Addok routes of the Geocoder (127.0.0.1:4001) with geopy, the Python client of the three
# APIs, and the shape of the responses with one saved response of each public server.
# Usage: python3 tools/compare_clients.py (needs `pip install geopy`; no request goes to a public server)
import json, urllib.error, urllib.request
from geopy.geocoders import BANFrance, Nominatim, Photon
HOST = "127.0.0.1:4001"
failures = 0


def check(name, ok, detail=""):
    global failures
    failures += not ok
    print("ok  " if ok else "FAIL", name, "" if ok else str(detail)[:300])


def get(path, headers={}):
    try:
        r = urllib.request.urlopen(urllib.request.Request(f"http://{HOST}{path}", headers=headers))
        return r.status, r.headers, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.headers, e.read().decode()


def near(a, lat, lon):
    return a is not None and abs(a.latitude - lat) < 0.01 and abs(a.longitude - lon) < 0.01


options = {"scheme": "http", "user_agent": "pnex-atlas-test"}
for name, g in {"nominatim": Nominatim(domain=f"{HOST}/nominatim", **options), "photon": Photon(domain=f"{HOST}/photon", **options),
                "addok": BANFrance(domain=f"{HOST}/addok", **options)}.items():
    a = g.geocode("Atomium, Bruxelles")
    check(f"{name} geocode", near(a, 50.895, 4.3415), a)
    check(f"{name} geocode, no result", g.geocode("zzzzqqqq") is None)
    check(f"{name} geocode, list", len(g.geocode("Gent", exactly_one=False)) > 1)
    r = g.reverse("50.8466, 4.3528")
    check(f"{name} reverse", near(r[0] if isinstance(r, list) else r, 50.8467, 4.353), r)

n = Nominatim(domain=f"{HOST}/nominatim", **options)
check("nominatim structured", near(n.geocode({"street": "10 rue de la loi", "city": "Bruxelles"}), 50.846, 4.365))
p = json.loads(get("/photon/structured?housenumber=10&street=rue%20de%20la%20loi&city=Bruxelles")[2])["features"][0]["properties"]
check("photon structured", p.get("housenumber") == "10", p)
check("nominatim language", n.geocode("Gent", language="fr").address.startswith("Gand"))
box = n.geocode("gare", exactly_one=False, limit=10, viewbox=[(50.8, 4.3), (50.9, 4.4)], bounded=True, country_codes="be")
check("nominatim bounded viewbox", all(50.8 <= p.latitude <= 50.9 and 4.3 <= p.longitude <= 4.4 for p in box))
check("nominatim other country", n.geocode("Gent", country_codes="jp") is None)
for zoom in range(19):
    body = json.loads(get(f"/nominatim/reverse?lat=50.8466&lon=4.3528&zoom={zoom}&format=json")[2])
    check(f"nominatim reverse zoom {zoom}: {body.get('display_name')}", "display_name" in body, body)
first = json.loads(get("/nominatim/search?q=gare&limit=1&format=json")[2])[0]["place_id"]
check("nominatim exclude_place_ids", first not in [p["place_id"] for p in json.loads(get(f"/nominatim/search?q=gare&exclude_place_ids={first}")[2])])

# The properties of the responses of the public servers on 2026-12-13, for the same two requests. The ones that the Index cannot give are in `absent`.
shapes = {
    "/nominatim/search?q=10%20rue%20de%20la%20loi%20bruxelles&format=jsonv2&limit=1": (lambda b: b[0], "place_id licence lat lon category type place_rank importance addresstype name display_name boundingbox"),
    "/nominatim/reverse?lat=50.8466&lon=4.3528&format=jsonv2": (lambda b: b, "place_id licence osm_type osm_id lat lon category type place_rank importance addresstype name display_name address boundingbox"),
    "/photon/reverse?lat=50.8466&lon=4.3528": (lambda b: b["features"][0]["properties"], "osm_type osm_id osm_key osm_value type housenumber street locality state country countrycode"),
    "/addok/reverse?lat=50.8466&lon=4.3528": (lambda b: b["features"][0]["properties"], "label score housenumber id name context type distance street"),
}
for path, (at, keys) in shapes.items():
    properties = at(json.loads(get(path)[2]))
    check(f"properties of {path[:60]}", not set(keys.split()) - set(properties), set(keys.split()) - set(properties))

for path, body in {
    "/nominatim/reverse?format=jsonv2": {"error": {"code": 400, "message": "Parameter 'lon' missing."}},
    "/nominatim/search?format=json": {"error": {"code": 400, "message": "Nothing to search for."}},
    "/photon/api?limit=1": {"message": "q parameter is required when no include categories are specified"},
    "/addok/search": {"title": "Missing parameter", "description": 'The "q" parameter is required.'},
}.items():
    status, headers, text = get(path, {"Origin": "https://example.org"})
    check(f"error of {path}", status == 400 and json.loads(text) == body and headers["access-control-allow-origin"] == "*", text)
for path in ["/nominatim/search?q=gent&json_callback=alert(1)", "/photon/api?q=gare&osm_tag=railway", "/photon/api?q=gare&foo=1", "/nominatim/search?q=a&city=b", "/addok/search?q=a&limit=0",
             "/nominatim/reverse?lat=nan&lon=4&format=json", "/nominatim/search?q=gent&viewbox=1,2", "/photon/reverse?lat=95&lon=4"]:
    check(f"400 on {path}", get(path)[0] == 400, get(path))
check("addok score", json.loads(get("/addok/search?q=rue%20neuve%20brux")[2])["features"][0]["properties"]["score"] > 0.5)
raise SystemExit(f"{failures} failures" if failures else 0)
