"""Gives the large cities of the world from the areas of Who's On First (CC BY 4.0).

    python3 tools/cities.py areas.sqlite3 | cargo run --release -p rescue --example cities > cities.tsv
    mv cities.tsv crates/rescue/src/cities.tsv

The column `population` can come from OpenStreetMap (ODbL, D77), thus the population comes from the document.
"""
import json
import sqlite3
import sys

# The other languages give four times more text, mostly copies of the English name.
LANGUAGES = "ara ben bul ces dan deu ell eng fas fin fra heb hin hrv hun ind ita jpn kor msa nld nor pol por ron rus slk spa srp swe tha tur ukr urd vie zho".split()

db = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True)
cities = []
for doc, lat, lon in db.execute("SELECT json, lat, lon FROM docs WHERE placetype IN ('locality', 'localadmin', 'borough')"):
    doc = json.loads(doc)
    if (doc.get("population") or 0) < 50_000:
        continue
    names = [doc.get("name")] + [n for lang in LANGUAGES for n in doc["names"].get(lang, [])[:1]]
    names = dict.fromkeys(n.replace("|", " ").replace("\t", " ") for n in names if isinstance(n, str) and n)
    cities.append((-doc["population"], f"{lat:.2f}\t{lon:.2f}\t{'|'.join(names)}"))
for _, line in sorted(cities):
    print(line)
