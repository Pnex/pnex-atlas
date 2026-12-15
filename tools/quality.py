# Quality of /v1/search and /v1/autocomplete on texts with known answers, made from the OA files.
# Usage:
#   python3 -I tools/quality.py make <oa dir> <1 address in N> > set.jsonl
#   python3 -I tools/quality.py absent <oa dir> set.jsonl > absent.jsonl
#   python3 -I tools/quality.py more <base url> set.jsonl > more.jsonl
#   python3 -I tools/quality.py score <base url> set.jsonl [show <form>]
# One text per address, in the form that a stable hash of the line gives. An answer is correct when the Feature is:
# - address forms: an address with the same number and street, 300 m or less from the OA point,
# - street forms: a street or an address with the same street, in the same city (or 1 km or less from the OA point),
# - city: a Place of an Admin layer with the name of the city, 15 km or less from the OA point,
#   (the label of a Japanese city is in English, thus its name does not count),
# - place forms, from `cargo run -p ingest --example osm_texts`: a Place of an Admin layer, 10 km or less from the OSM
#   node. The label can have another language, thus its name does not count,
# - venue forms: a venue with the same name, in the same city (or 1 km or less from its point).
# `more` makes venue texts and autocomplete texts from the same addresses. The venue is the nearest one to the address:
# its name comes from /v1/reverse, the city from OA. In a form, `*` cuts the last word in half, as a user who types,
# and `@` gives a focus point 1 km or less from the address.
# `absent` changes the house number of each address text to one that the street of the city does not have. There, an
# address with this number and street is a wrong answer, thus the share "First" must be near 0.
# It gives the share of texts whose first Feature is correct, the share with a correct Feature in the first 10,
# and the mean reciprocal rank.
import concurrent.futures, json, math, pathlib, re, sys, unicodedata, urllib.parse, urllib.request, zlib

FORMS = [
    ("address", "{n} {s}, {z} {c}"), ("address", "{n} {s} {c}"), ("address", "{n} {s}, {c}"), ("address", "{s} {n}, {c}"),
    ("street", "{s}, {c}"), ("street", "{s} {c}"), ("street", "{s}, {z} {c}"), ("city", "{c}"),
]
MORE = [
    ("venue", "{v}, {c}"), ("venue", "{v} {c}"), ("venue", "{v} @"),
    ("venue", "{v}* @"), ("address", "{n} {s}* @"), ("address", "{n} {s}, {c}*"), ("street", "{s}* @"), ("city", "{c}*"),
]
# Japanese: no spaces, from the largest area to the smallest. `{r}` is the region, `{x}` the street and the number as
# people write them: "高円寺北3-26-18" for "高円寺北３丁目" and "26-18".
CJK = [
    ("address", "{r}{c}{s}{n}"), ("address", "{r}{c}{x}"), ("address", "{c}{x}"), ("address", "{x}"),
    ("address", "{r}{c}{x}*"), ("address", "{c}{x} ビル 301"), ("street", "{r}{c}{s}"), ("city", "{r}{c}"),
]

def is_cjk(s): return re.search(r"[\u3040-\u30ff\u3400-\u9fff]", s) is not None

def norm(s):
    s = unicodedata.normalize("NFKD", (s or "").lower().replace("œ", "oe"))
    s = "".join(c for c in s if not unicodedata.combining(c))
    return " ".join(re.sub(r"[\W_]+", " ", s).split()).replace("saint ", "st ").replace("sainte ", "ste ")

# The short forms of the words of a street, as the analyzer of Pelias has them: "DR" is "Drive", "N" is "North".
SHORT = {}
for kind in ("streets", "directionals"):
    for i, line in enumerate(json.load(open(pathlib.Path(__file__).parent.parent / "crates/analysis/src/data/synonyms.json", encoding="utf-8"))[kind]):
        for w in line.split(","): SHORT.setdefault(norm(w), set()).add((kind, i))

def same_words(a, b):
    a, b = norm(a).split(), norm(b).split()
    return len(a) == len(b) and all(x == y or SHORT.get(x, set()) & SHORT.get(y, set()) for x, y in zip(a, b))

def same_street(a, b):
    """OSM writes the two languages of a street in one name: "Place du Conseil - Raadsplein"."""
    return any(same_words(x, b) for x in [a or ""] + (a or "").split(" - "))

def km(a, b):
    (lo1, la1), (lo2, la2) = a, b
    x = math.radians(lo2 - lo1) * math.cos(math.radians((la1 + la2) / 2))
    return 6371 * math.hypot(x, math.radians(la2 - la1))

def make(root, n):
    for f in sorted(pathlib.Path(root).rglob("*.geojson")):
        for line in open(f, "rb"):
            h = zlib.crc32(line)
            if h % n: continue
            d = json.loads(line); p = d["properties"]
            if not (p["number"] and p["street"] and p["city"] and d["geometry"]): continue
            forms = CJK if is_cjk(p["street"]) else FORMS
            kind, form = forms[h // n % len(forms)]
            x = re.sub(r"([一二三四五六七八九])丁目$", lambda m: str("一二三四五六七八九".index(m[1]) + 1) + "-", unicodedata.normalize("NFKC", p["street"]))
            x = re.sub(r"丁目$", "-", x) + p["number"]
            text = form.rstrip("*").format(n=p["number"], s=p["street"], z=p["postcode"], c=p["city"], r=p["region"], x=x)
            if "*" in form: text = text[:-1]
            route = {"route": "autocomplete"} if "*" in form else {}
            print(json.dumps({**route, "form": form, "kind": kind, "text": " ".join(text.split()), "n": p["number"], "s": p["street"],
                              "c": p["city"], "at": d["geometry"]["coordinates"], "file": str(f.relative_to(root))}, ensure_ascii=False))

def venue(base, t):
    lon, lat = t["at"]
    u = f"{base}/v1/reverse?" + urllib.parse.urlencode({"point.lat": lat, "point.lon": lon, "layers": "venue", "size": 1})
    f = json.load(urllib.request.urlopen(u, timeout=60))["features"]
    return f and {"v": f[0]["properties"]["name"], "at": f[0]["geometry"]["coordinates"]}

def more(base, path):
    for t in map(json.loads, open(path, encoding="utf-8")):
        kind, form = MORE[zlib.crc32(t["text"].encode()) % len(MORE)]
        if kind == "venue":
            v = venue(base, t)
            if not v: continue
            t.update(v)
        text = " ".join(form.rstrip("@ *").format(n=t["n"], s=t["s"], c=t["c"], v=t.get("v")).split())
        if "*" in form:
            last = len(text.split()[-1])
            text = text[:len(text) - last + max(3, (last + 1) // 2)]
        focus = [round(x, 2) for x in t["at"]] if "@" in form else None
        route = "autocomplete" if "*" in form else "search"
        print(json.dumps({**t, "form": form, "kind": kind, "text": text, "route": route, "focus": focus}, ensure_ascii=False))

def numbers(args):
    f, keys = args
    out = {}
    for line in open(f, "rb"):
        p = json.loads(line)["properties"]
        k = (norm(p["street"]), norm(p["city"]))
        if k in keys: out.setdefault(k, set()).add(norm(p["number"]))
    return out

def absent(root, path):
    tests = [t for t in map(json.loads, open(path, encoding="utf-8")) if t["kind"] == "address" and t["n"].isdigit()]
    keys = {(norm(t["s"]), norm(t["c"])) for t in tests}
    known = {}
    with concurrent.futures.ProcessPoolExecutor(6) as ex:
        for part in ex.map(numbers, [(f, keys) for f in sorted(pathlib.Path(root).rglob("*.geojson"))]):
            for k, v in part.items(): known.setdefault(k, set()).update(v)
    for t in tests:
        used = known[norm(t["s"]), norm(t["c"])]
        free = [n for n in range(1, max((int(x) for x in used if x.isdigit() and len(x) < 6), default=0) + 20) if str(n) not in used]
        n = str(free[zlib.crc32(t["text"].encode()) % len(free)])
        z = re.search(r", (\d+) ", t["text"]) if "{z}" in t["form"] else None
        print(json.dumps({**t, "kind": "absent", "n": n, "text": t["form"].format(n=n, s=t["s"], z=z and z[1], c=t["c"])}, ensure_ascii=False))

def correct(t, f):
    p, d = f["properties"], km(t["at"], f["geometry"]["coordinates"])
    if t["kind"] == "city":
        return p["layer"] in ("locality", "localadmin", "neighbourhood", "borough", "county", "macrocounty", "region") and (is_cjk(t["c"]) or norm(p["name"]) == norm(t["c"])) and d <= 15
    if t["kind"] == "place":
        return p["layer"] in ("locality", "localadmin", "neighbourhood", "borough", "county", "macrocounty", "region") and d <= 10
    if t["kind"] == "venue":
        return p["layer"] == "venue" and norm(p["name"]) == norm(t["v"]) and (d <= 1 or norm(t["c"]) in (norm(p.get("locality")), norm(p.get("localadmin"))))
    if t["kind"] == "absent": return p["layer"] == "address" and norm(p.get("housenumber")) == norm(t["n"]) and same_street(p.get("street"), t["s"])
    if t["kind"] == "address" and (p["layer"] != "address" or norm(p.get("housenumber")) != norm(t["n"]) or d > 0.3): return False
    if p["layer"] not in ("street", "address") or not same_street(p.get("street") or p["name"], t["s"]): return False
    return t["kind"] == "address" or d <= 1 or norm(t["c"]) in (norm(p.get("locality")), norm(p.get("localadmin")))

def rank(base, t):
    q = {"text": t["text"]}
    if t.get("focus"): q["focus.point.lon"], q["focus.point.lat"] = t["focus"]
    u = f"{base}/v1/{t.get('route', 'search')}?" + urllib.parse.urlencode(q)
    try: d = json.load(urllib.request.urlopen(u, timeout=60))
    except urllib.error.HTTPError as e: d = json.load(e)
    fs = d.get("features", [])
    return next((i + 1 for i, f in enumerate(fs[:10]) if correct(t, f)), 0), [f["properties"]["label"] for f in fs[:3]], d["geocoding"]["query"].get("parsed_text")

def order(t):
    forms = [f for _, f in FORMS + MORE + CJK]
    return (forms.index(t["form"]), "") if t["form"] in forms else (len(forms), t["form"])

if __name__ == "__main__":
    if sys.argv[1] == "make":
        make(sys.argv[2], int(sys.argv[3]))
        sys.exit()
    if sys.argv[1] == "absent":
        absent(sys.argv[2], sys.argv[3])
        sys.exit()
    if sys.argv[1] == "more":
        more(sys.argv[2], sys.argv[3])
        sys.exit()
    tests = [json.loads(l) for l in open(sys.argv[3], encoding="utf-8")]
    show = sys.argv[5] if sys.argv[4:5] == ["show"] else None
    with concurrent.futures.ThreadPoolExecutor(8) as ex:
        ranks = list(ex.map(lambda t: rank(sys.argv[2], t), tests))
    print("| Form | Texts | First | In the first 10 | MRR |\n|---|---|---|---|---|")
    for form in list(dict.fromkeys(t["form"] for t in sorted(tests, key=order))) + ["all"]:
        r = [x[0] for t, x in zip(tests, ranks) if form in (t["form"], "all")]
        if r: print(f"| `{form}` | {len(r)} | {sum(x == 1 for x in r) / len(r):.1%} | {sum(x > 0 for x in r) / len(r):.1%} | {sum(1 / x for x in r if x) / len(r):.3f} |")
    if show:
        for t, (r, labels, parsed) in zip(tests, ranks):
            if t["form"] == show and r != 1: print(r, t["text"], parsed, labels)
