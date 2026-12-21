# Compares the HTTP behaviour of the Geocoder (127.0.0.1:4001) with the Oracle (127.0.0.1:4000): the status, the headers
# and the full JSON of requests that use each route, method and parameter, with correct and incorrect values.
# `ORACLE_PORT` gives another port. Start the Oracle after Elasticsearch, else it does not discover its layers.
# Usage: python3 -I tools/compare_http.py [show]. `show` prints the first difference of each request.
import http.client, json, os, sys, urllib.parse
SHOW, ORACLE = sys.argv[1:] == ["show"], int(os.environ.get("ORACLE_PORT", 4000))
HEADERS = ["content-type", "cache-control", "charset", "access-control-allow-origin", "access-control-allow-methods",
           "access-control-allow-headers", "x-robots-tag", "x-powered-by", "location"]
GID = "openstreetmap:venue:way/24273460"
text = ["text=atomium", "text=10 rue de la gare, arlon", "text=Brussels", "text=1000", "text=rue neuve, bruxelles"]
focus = "focus.point.lat=50.85&focus.point.lon=4.35"
common = ["size=1", "size=0", "size=-3", "size=41", "size=abc", "size=1.7", "size=", "lang=fr", "lang=nl-BE", "lang=xx", "lang=", "lang=deu",
          "layers=venue", "layers=address,street", "layers=coarse", "layers=-venue", "layers=foo", "layers=venue,foo", "layers=",
          "sources=osm", "sources=oa,wof", "sources=openstreetmap", "sources=-osm", "sources=gn", "sources=foo", "sources=",
          "sources=wof&layers=venue", "sources=oa&layers=locality", "boundary.country=BE", "boundary.country=BEL", "boundary.country=be,fr",
          "boundary.country=FR", "boundary.country=XX", "boundary.country=ZZZ", "boundary.country=", "boundary.gid=whosonfirst:region:85681713",
          "boundary.gid=foo", "boundary.gid=", "debug=1", "debug=true", "debug=0", "debug=foo", "debug=2", "categories=food", "categories=",
          "private=true", "private=foo", "foo=bar", "key=abc", "api_key=abc", "size=1&size=2", "lang=fr&lang=nl", "size[a]=1", "callback=cb"]
search = ["boundary.rect.min_lat=50.8&boundary.rect.max_lat=50.9&boundary.rect.min_lon=4.3&boundary.rect.max_lon=4.4", "boundary.rect.min_lat=50.8",
          "boundary.rect.min_lat=51&boundary.rect.max_lat=50&boundary.rect.min_lon=4.3&boundary.rect.max_lon=4.4",
          "boundary.circle.lat=50.85&boundary.circle.lon=4.35&boundary.circle.radius=5", "boundary.circle.lat=50.85&boundary.circle.lon=4.35",
          "boundary.circle.radius=5", "boundary.circle.lat=50.85", "boundary.circle.lat=50.85&boundary.circle.lon=4.35&boundary.circle.radius=foo",
          "focus.point.lat=51.2&focus.point.lon=4.4", "focus.point.lat=51.2", "focus.point.lat=foo&focus.point.lon=4.4",
          "focus.point.lat=95&focus.point.lon=4.4", "focus.point.lat=51.2&focus.point.lon=364.4", "focus.viewport.min_lat=50"]
point = "point.lat=50.8949&point.lon=4.3415"
CASES = [("GET", p, {}) for p in ["/", "/v1", "/v1/", "/status", "/status/", "/attribution", "/v1/attribution", "/foo", "/v1/foo", "/V1/Search?text=atomium",
                                  "/v1/search/?text=atomium", "/v1/search", "/v1/search?", "/v1/search?text=", "/v1/search?text=%20", "/v1/search?text=%22",
                                  "/v1/search?text=%E0%A4%A", "/v1/search?text=a&text=b", "/v1/autocomplete", "/v1/reverse", "/v1/nearby", "/v1/place",
                                  "/v1/search/structured", "/v1/search?text=" + "a" * 200, "/v1/search?text=gare+du+nord", "/robots.txt", "/favicon.ico"]]
CASES += [(m, p, {}) for m in ["HEAD", "OPTIONS", "POST", "PUT", "DELETE", "PATCH"] for p in ["/v1/search?text=atomium", "/v1/place?ids=" + GID, "/status", "/foo"]]
CASES += [("GET", f"/v1/{r}?{t}", {}) for r in ["search", "autocomplete"] for t in text]
CASES += [("GET", f"/v1/{r}?text=gare&{c}", {}) for r in ["search", "autocomplete"] for c in common + search]
CASES += [("GET", f"/v1/search/structured?{c}", {}) for c in
          ["address=10 rue de la gare&locality=arlon", "locality=Gent", "region=Antwerpen", "postalcode=1000", "country=BEL", "country=Belgium", "county=Brabant",
           "neighbourhood=Marolles&locality=Bruxelles", "borough=Ixelles", "venue=atomium", "venue=atomium&locality=Bruxelles", "address=", "address=rue neuve",
           "text=gare", "locality=Gent&size=2", "locality=Gent&lang=fr", "locality=Gent&layers=venue", "category=food", "housenumber=10", "unit=3&address=10 rue haute"]]
CASES += [("GET", f"/v1/{r}?{point}&{c}", {}) for r in ["reverse", "nearby"] for c in common + ["boundary.circle.radius=0.1", "boundary.circle.radius=100", "boundary.circle.radius=foo", "text=foo"]]
CASES += [("GET", f"/v1/reverse?{c}", {}) for c in ["point.lat=50.85", "point.lon=4.35", "point.lat=foo&point.lon=4.35", "point.lat=&point.lon=", "point.lat=95&point.lon=4.35",
                                                  "point.lat=50.85&point.lon=364.35", "point.lat=0&point.lon=0", "point.lat=52&point.lon=3&layers=coarse"]]
CASES += [("GET", f"/v1/place?{c}", {}) for c in ["ids=" + GID, "ids=" + GID + "," + GID, "ids=", "ids=foo", "ids=osm:venue:way/24273460", "ids=osm:venue:1", "ids=foo:venue:1",
                                                 "ids=osm:foo:1", "ids=::", "ids=a:b", "id=1", f"ids={GID}&ids={GID}", f"ids={GID}&size=1", f"ids={GID}&lang=nl", f"ids={GID}&debug=1",
                                                 "ids=whosonfirst:region:85681713", "ids=whosonfirst:country:85632997&lang=fr"]]
CASES += [("GET", "/v1/search?text=Brussels", h) for h in [{"Accept-Language": "nl"}, {"Accept-Language": "fr-FR,fr;q=0.9,en;q=0.8"}, {"Accept-Language": "*"},
                                                          {"Accept-Language": "xx"}, {"Origin": "https://example.org"}, {"Accept": "text/html"}]]


def get(port, method, path, headers):
    c = http.client.HTTPConnection("127.0.0.1", port, timeout=60)
    path = path if "%" in path else urllib.parse.quote(path, safe="/?&=,:.+-[]")
    c.request(method, path, headers=headers)
    r = c.getresponse()
    body = r.read().replace(f"127.0.0.1:{port}".encode(), b"HOST")
    try:
        body = json.loads(body)
        body.get("geocoding", {}).pop("timestamp", None)
    except (ValueError, AttributeError):
        body = body.decode("utf-8", "replace")
    return r.status, {h: r.headers.get(h) for h in HEADERS}, body


def diff(a, b, at=""):
    """The differences, as (path, ours, theirs). The order of the keys has no meaning (RFC 8259)."""
    if isinstance(a, dict) and isinstance(b, dict):
        return [d for k in dict.fromkeys([*b, *a]) for d in
                (diff(a[k], b[k], f"{at}.{k}") if k in a and k in b else [(f"{at}.{k}", a.get(k, "(absent)"), b.get(k, "(absent)"))])]
    if isinstance(a, list) and isinstance(b, list) and a and b and isinstance(a[0], dict) and isinstance(b[0], dict):
        # Places at the same distance have no defined order.
        if "reverse" in PATH or "nearby" in PATH:
            a, b = ([*sorted(x, key=lambda f: (f["properties"].get("distance", 0), f["properties"]["gid"]))] for x in (a, b))
        gids = [[f.get("properties", {}).get("gid") for f in x] for x in (a, b)]
        if gids[0] != gids[1]:
            return [(at + " (gids)", *gids)]
        return [d for x, y in zip(a, b) for d in diff(x, y, at + "[]")]
    return [] if a == b and isinstance(a, bool) == isinstance(b, bool) else [(at, a, b)]


same, heads, causes = 0, {}, {}
for method, path, headers in CASES:
    PATH = path
    (s1, h1, b1), (s2, h2, b2) = get(4001, method, path, headers), get(ORACLE, method, path, headers)
    for h in HEADERS:
        if h1[h] != h2[h]:
            heads.setdefault((h, h1[h], h2[h]), []).append(f"{method} {path}")
    found = ([("status", s1, s2)] if s1 != s2 else []) + (diff(b1, b2) if s1 == s2 or type(b1) is type(b2) is dict else [])
    same += not found
    for at, a, b in found:
        causes.setdefault(at, []).append((f"{method} {path} {headers or ''}", a, b))
for at, on in sorted(causes.items(), key=lambda x: -len(x[1])):
    print(f"{at or 'body'}: {len(on)} requests")
    for path, a, b in on[: 1000 if SHOW else 1]:
        print(f"    {path[:120]}\n      ours   {str(a)[:230]!r}\n      theirs {str(b)[:230]!r}")
for (h, a, b), on in heads.items():
    print(f"header {h}: ours {a!r}, theirs {b!r}, on {len(on)} requests, {on[0][:60]}")
print(f"{same} of {len(CASES)} requests have the same status and the same body")
