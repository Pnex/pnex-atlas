# Quality and latency of several geocoders on the same texts with known answers (the sets of tools/quality.py).
# Usage:
#   python3 -I tools/compare_engines.py centers <oa dir> > centers.json
#   python3 -I tools/compare_engines.py typos set.jsonl > typos.jsonl
#   python3 -I tools/compare_engines.py score centers.json <engine>=<host:port> set.jsonl... [show <form>]
# The engines do not use the same layers and languages. Thus an answer is correct when its point is near the true point:
# - address: the same house number, 300 m or less from the point,
# - street: 300 m or less from the point, or the same name in the same city or 1 km or less,
# - city: an area with the same name 15 km or less, or an area 2.5 km or less from the median of the addresses of the city,
# - venue: the same name 1 km or less, or half of its words 300 m or less from the point.
# A text of `typos` has one letter less, one letter changed or two letters exchanged in its longest word.
import concurrent.futures, http.client, json, math, pathlib, statistics, sys, threading, time, urllib.parse, zlib
sys.path.insert(0, str(pathlib.Path(__file__).parent))
from quality import km, norm, same_street

AREAS = {"locality", "localadmin", "borough", "county", "macrocounty", "region", "city", "district", "state", "neighbourhood", "sublocality", "place", "town"}
local = threading.local()


def get(host, path):
    for again in (True, False):
        if getattr(local, "host", None) != host:
            local.host, local.c = host, http.client.HTTPConnection(host, timeout=60)
        try:
            local.c.request("GET", path)
            r = local.c.getresponse(); body = json.loads(r.read() or b"{}")
            return None if r.status >= 500 else body
        except (http.client.HTTPException, ConnectionError):
            local.host = None
            if not again: raise


def url(engine, t):
    auto, focus = t.get("route") == "autocomplete", t.get("focus")
    lang = "nl" if "-nl." in t["file"] else "fr"
    if engine in ("pnex", "pelias", "texspace"):
        q = {"text": t["text"], "size": 10}
        if engine != "texspace": q["lang"] = lang
        if focus: q["focus.point.lon"], q["focus.point.lat"] = focus
        path = "/v1/autocomplete" if auto else "/v1/search"
    elif engine == "og":
        q = {"q": t["text"], "limit": 10, "lang": lang}
        if focus: q["focus"] = f"{focus[0]},{focus[1]}"
        path = "/autocomplete" if auto or t["kind"] == "venue" else "/geocode"  # /geocode has no venue
    else:
        q = {"q": t["text"], "limit": 10}
        if lang == "fr": q["lang"] = lang
        if focus: q["lon"], q["lat"] = focus
        path = "/api"
    return path + "?" + urllib.parse.urlencode(q)


def places(engine, body):
    for f in (body.get("features") or [])[:10]:
        p = f["properties"]; a = p.get("address") or {}; c = p.get("context") or {}
        yield {
            "kind": p.get("layer") or p.get("type") or "", "at": f["geometry"]["coordinates"], "name": p.get("name") or "",
            "number": p.get("housenumber") or a.get("housenumber") or "", "street": p.get("street") or a.get("street") or p.get("name") or "",
            "city": [norm(x) for x in (p.get("locality"), p.get("localadmin"), p.get("city"), (c.get("locality") or {}).get("name")) if x],
        }


def correct(t, p, centers):
    d = km(t["at"], p["at"])
    if t["kind"] in ("address", "absent"): return norm(p["number"]) == norm(t["n"]) and d <= 0.3
    if t["kind"] == "street":
        if p["kind"] in AREAS: return False
        return d <= 0.3 or same_street(p["street"], t["s"]) and (d <= 1 or norm(t["c"]) in p["city"])
    if t["kind"] == "city":
        center = centers.get(norm(t["c"]))
        return p["kind"] in AREAS and (norm(p["name"]) == norm(t["c"]) and d <= 15 or bool(center) and km(center, p["at"]) <= 2.5)
    words, found = set(norm(t["v"]).split()), set(norm(p["name"]).split())
    return words == found and d <= 1 or d <= 0.3 and len(words & found) * 2 >= len(words)


def centers(root):
    points = {}
    for f in sorted(pathlib.Path(root).rglob("*.geojson")):
        for line in open(f, "rb"):
            if zlib.crc32(line) % 10: continue
            d = json.loads(line)
            if d["geometry"] and d["properties"]["city"]: points.setdefault(norm(d["properties"]["city"]), []).append(d["geometry"]["coordinates"])
    print(json.dumps({c: [statistics.median(x[0] for x in p), statistics.median(x[1] for x in p)] for c, p in points.items()}))


def typos(path):
    for t in map(json.loads, open(path, encoding="utf-8")):
        word = max(t["text"].replace(",", " ").split(), key=lambda w: (w.isalpha(), len(w)))
        if len(word) < 5 or not word.isalpha(): continue
        h = zlib.crc32(t["text"].encode()); i = 1 + h // 3 % (len(word) - 2)
        new = [word[:i] + word[i + 1:], word[:i] + "xe"[word[i] == "x"] + word[i + 1:], word[:i] + word[i + 1] + word[i] + word[i + 2:]][h % 3]
        if new != word: print(json.dumps({**t, "text": t["text"].replace(word, new, 1)}, ensure_ascii=False))


def score(center_file, engine, host, files, show):
    known = json.load(open(center_file))
    def one(t):
        start = time.perf_counter(); body = get(host, url(engine, t)); ms = (time.perf_counter() - start) * 1000
        if body is None: return None, ms, []
        found = list(places(engine, body))
        return next((i + 1 for i, p in enumerate(found) if correct(t, p, known)), 0), ms, found[:2]
    out = {}
    for f in files:
        tests = [json.loads(l) for l in open(f, encoding="utf-8")]
        with concurrent.futures.ThreadPoolExecutor(8) as ex: r = list(ex.map(one, tests))
        name = pathlib.Path(f).stem
        failed = sum(a[0] is None for a in r); tests, r = [t for a, t in zip(r, tests) if a[0] is not None], [a for a in r if a[0] is not None]
        if failed: print(f"{engine} {name}: {failed} errors 5xx, not in the scores", file=sys.stderr)
        for form in sorted({t["form"] for t in tests}) + ["all"]:
            x = [a[0] for a, t in zip(r, tests) if form in (t["form"], "all")]
            out[f"{name} {form}"] = [len(x), round(100 * sum(v == 1 for v in x) / len(x), 1), round(100 * sum(v > 0 for v in x) / len(x), 1)]
        for (rank, _, found), t in zip(r, tests):
            if show == t["form"] and rank != 1: print(rank, t["text"], t["at"], [(p["name"], p["number"], p["kind"], p["city"], p["at"]) for p in found], file=sys.stderr)
        ms = sorted(one(t)[1] for t in tests[::7])  # one request at a time
        out[f"{name} ms"] = [len(ms)] + [round(ms[int(len(ms) * q)], 2) for q in (0.5, 0.95, 0.99)]
    print(json.dumps({engine: out}, ensure_ascii=False))


if __name__ == "__main__":
    if sys.argv[1] == "centers": centers(sys.argv[2])
    elif sys.argv[1] == "typos": typos(sys.argv[2])
    else:
        args = sys.argv[2:]; show = None
        if "show" in args: show = args[args.index("show") + 1]; args = args[:args.index("show")]
        engine, host = args[1].split("=")
        score(args[0], engine, host, args[2:], show)
