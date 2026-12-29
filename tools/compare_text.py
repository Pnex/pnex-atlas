# Compares a text route of the Geocoder (127.0.0.1:4001) with the Oracle (127.0.0.1:4000) on N random Places.
# Usage: python3 -I tools/compare_text.py <route: autocomplete | search | search/admin | search/structured> <N> [show | show10]
# The text is the name of the Place (cut for autocomplete), then its locality for search.
# search/admin: /v1/search on N random WOF Admin areas, with the name only (the Placeholder path).
# search/forms: /v1/search with other forms of text: address with postcode, postcode, street and locality, lower case.
# It counts the same first gid, the same first label (duplicates of one address, such as the OA units, have
# other gids), the mean share of the Oracle top 10 found in our top 10 (by gid, then by label), and the requests
# with the same top-10 labels in the same order. `show` prints the first label differences, `show10` the top 10 ones.
import json, sys, time, urllib.parse, urllib.request, urllib.error
ROUTE, N = sys.argv[1], int(sys.argv[2])
SHOW, SHOW10 = sys.argv[3:] == ["show"], sys.argv[3:] == ["show10"]
ADMIN, FORMS = ROUTE == "search/admin", ROUTE == "search/forms"
if ADMIN or FORMS: ROUTE = "search"
random = {"function_score": {"random_score": {"seed": 5, "field": "_seq_no"}}}
if ADMIN: random["function_score"]["query"] = {"term": {"source": "whosonfirst"}}
def post(url, body):
    return json.load(urllib.request.urlopen(urllib.request.Request(url, json.dumps(body).encode(), {"Content-Type": "application/json"})))
hits = post("http://localhost:9200/pelias/_search", {"size": N, "_source": ["name.default", "parent.locality", "address_parts", "layer"],
            "query": random})["hits"]["hits"]
def get(base, params):
    t = time.perf_counter()
    try: body = urllib.request.urlopen(base + "/v1/" + ROUTE + "?" + urllib.parse.urlencode(params)).read()
    except urllib.error.HTTPError as e: body = e.read()
    return json.loads(body), time.perf_counter() - t
first = label = overlap = loverlap = same10 = total = 0; times = [0.0, 0.0]
for i, h in enumerate(hits):
    s = h["_source"]; name = s.get("name", {}).get("default")
    name = name[0] if isinstance(name, list) else name
    if not name: continue
    loc = (s.get("parent", {}).get("locality") or [None])[0]
    if ROUTE == "autocomplete":
        params = {"text": name[: max(3, len(name) * (1 + i % 3) // 3)]}
    elif ADMIN:
        params = {"text": name}
    elif FORMS:
        a = s.get("address_parts") or {}
        num, street, zip_ = a.get("number"), a.get("street"), a.get("zip")
        form = i % 5
        if form == 0 and street and num: text = f"{street} {num}, {zip_ or ''} {loc or ''}"
        elif form == 1 and zip_: text = zip_
        elif form == 2 and street: text = f"{street}, {loc or ''}"
        elif form == 3: text = f"{name} {loc or ''}".lower()
        else: text = f"{num + ' ' if num else ''}{street or name} {zip_ or ''}"
        params = {"text": " ".join(text.replace(" ,", ",").split()).strip(", ")}
    elif ROUTE == "search":
        params = {"text": name + (", " + loc if loc else "")}
    else:
        a = s.get("address_parts") or {}
        if not a.get("street"): continue
        params = {"address": " ".join(filter(None, [a.get("number"), a.get("street")])), "locality": loc or "", "country": "BEL"}
    a, ta = get("http://127.0.0.1:4001/pelias", params); b, tb = get("http://127.0.0.1:4000", params)
    times[0] += ta; times[1] += tb
    ours = [f["properties"]["gid"] for f in a.get("features", [])]
    theirs = [f["properties"]["gid"] for f in b.get("features", [])]
    total += 1
    lab1 = lambda d: [f["properties"]["label"] for f in d.get("features", [])[:1]]
    if ours[:1] == theirs[:1]: first += 1
    if lab1(a) == lab1(b): label += 1
    elif SHOW:
        lab = lambda d: [(f["properties"]["layer"], f["properties"]["label"][:40]) for f in d.get("features", [])[:3]]
        print(params, a.get("geocoding", {}).get("query", {}).get("parsed_text"), "\n  ours  ", lab(a), "\n  theirs", lab(b))
    overlap += len(set(ours[:10]) & set(theirs[:10])) / max(1, len(theirs[:10])) if theirs else (1 if not ours else 0)
    # By label: two duplicates of one address (other gid, same label) count as the same result.
    la, lb = [f["properties"]["label"] for f in a.get("features", [])[:10]], [f["properties"]["label"] for f in b.get("features", [])[:10]]
    loverlap += len(set(la) & set(lb)) / max(1, len(set(lb))) if lb else (1 if not la else 0)
    same10 += la == lb
    if SHOW10 and la != lb:
        print(params, "\n  ours  ", la, "\n  theirs", lb)
print(f"{sys.argv[1]}: {first} of {total} same first result, {label} same first label, mean top-10 overlap {overlap / max(1, total):.2f}, by label {loverlap / max(1, total):.2f}, same top-10 labels {same10}")
print(f"mean HTTP time ours {times[0] / max(1, total) * 1000:.1f} ms, Oracle {times[1] / max(1, total) * 1000:.1f} ms")
