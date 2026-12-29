#!/usr/bin/env python3
"""Dump the Oracle Elasticsearch index to NDJSON on stdout, one hit per line (overview.md D3).

Usage: python3 -I tools/oracle_dump.py [http://localhost:9200/pelias [source]] | zstd -o dump.ndjson.zst
With a source (e.g. whosonfirst), only the documents of that source.
"""
import json
import sys
import urllib.request

url = sys.argv[1] if len(sys.argv) > 1 else "http://localhost:9200/pelias"
base = url.rsplit("/", 1)[0]
source = sys.argv[2] if len(sys.argv) > 2 else None
query = {"term": {"source": source}} if source else {"match_all": {}}


def post(path, body):
    req = urllib.request.Request(base + path, json.dumps(body).encode(), {"content-type": "application/json"})
    with urllib.request.urlopen(req, timeout=300) as r:
        return json.load(r)


page = post(f"/{url.rsplit('/', 1)[1]}/_search?scroll=5m", {"size": 5000, "sort": ["_doc"], "query": query})
total, count = page["hits"]["total"]["value"], 0
out = sys.stdout
while page["hits"]["hits"]:
    for hit in page["hits"]["hits"]:
        out.write(json.dumps({"_id": hit["_id"], "_source": hit["_source"]}, ensure_ascii=False) + "\n")
    count += len(page["hits"]["hits"])
    print(f"{count}/{total}", file=sys.stderr)
    page = post("/_search/scroll", {"scroll": "5m", "scroll_id": page["_scroll_id"]})
post_del = urllib.request.Request(base + "/_search/scroll", json.dumps({"scroll_id": page["_scroll_id"]}).encode(),
                                  {"content-type": "application/json"}, method="DELETE")
urllib.request.urlopen(post_del).close()
# ES reports total as a lower bound above 10000 unless track_total_hits; the count is the truth.
print(f"done: {count} documents", file=sys.stderr)
