# Writes a WOF SQLite file with the closed communes that no current commune replaces, as current records (D58).
# Usage: python3 -I tools/wof_revive.py <out.db> <whosonfirst-data-admin-*.db>...
# WOF closed the French overseas communes in 2018 and gave them no successor. The other records of these communes have
# a point and no polygon, thus the Admin lookup finds no commune. Give <out.db> to each reader of the WOF files.
# A record is kept when it has a polygon, no `wof:superseded_by`, `mz:is_current` 0, and when no current commune with
# a polygon contains its label point.
import json, os, sqlite3, sys

LAYERS = "('locality', 'localadmin')"

def rings(g):
    return [g["coordinates"]] if g["type"] == "Polygon" else g["coordinates"] if g["type"] == "MultiPolygon" else []

def inside(x, y, g):
    """Ray casting, even-odd over all the rings: a hole is outside."""
    odd = False
    for polygon in rings(g):
        for r in polygon:
            for (x1, y1), (x2, y2) in zip((p[:2] for p in r), (p[:2] for p in r[1:])):
                if (y1 > y) != (y2 > y) and x < (x2 - x1) * (y - y1) / (y2 - y1) + x1: odd = not odd
    return odd

def main(out, files):
    assert not os.path.exists(out), f"{out} exists"
    dbs = [sqlite3.connect(f"file:{f}?mode=ro", uri=True) for f in files]
    closed, grid = [], {}
    for d, db in enumerate(dbs):
        for i, body in db.execute(f"""SELECT s.id, g.body FROM spr s JOIN geojson g ON g.id = s.id AND g.is_alt != 1
                WHERE s.placetype IN {LAYERS} AND s.is_deprecated = 0 AND s.is_superseded = 0"""):
            f = json.loads(body); p = f["properties"]
            if not rings(f["geometry"]): continue
            if p.get("mz:is_current") == 0:
                if not p.get("wof:superseded_by"): closed.append((d, i, f))
                continue
            w, s, e, n = f["bbox"]
            for cx in range(int(w // 0.1), int(e // 0.1) + 1):
                for cy in range(int(s // 0.1), int(n // 0.1) + 1): grid.setdefault((cx, cy), []).append((w, s, e, n, d, i))
    def covered(x, y):
        for w, s, e, n, d, i in grid.get((int(x // 0.1), int(y // 0.1)), []):
            if w <= x <= e and s <= y <= n:
                body, = dbs[d].execute("SELECT body FROM geojson WHERE id = ? AND is_alt != 1", (i,)).fetchone()
                if inside(x, y, json.loads(body)["geometry"]): return True
        return False
    o = sqlite3.connect(out)
    for (sql,) in dbs[0].execute("SELECT sql FROM sqlite_master WHERE type = 'table' AND name IN ('spr', 'geojson', 'ancestors', 'names', 'concordances')"):
        o.execute(sql)
    tables = [t for t, in o.execute("SELECT name FROM sqlite_master WHERE type = 'table'")]
    kept = 0
    for d, i, f in closed:
        p = f["properties"]
        if covered(p.get("lbl:longitude", p["geom:longitude"]), p.get("lbl:latitude", p["geom:latitude"])): continue
        kept += 1
        p["mz:is_current"] = 1; p.pop("edtf:cessation", None)
        for t in tables:
            for row in dbs[d].execute(f"SELECT * FROM {t} WHERE id = ?", (i,)).fetchall():
                o.execute(f"INSERT INTO {t} VALUES ({','.join('?' * len(row))})", row)
        o.execute("UPDATE geojson SET body = ? WHERE id = ? AND is_alt != 1", (json.dumps(f, ensure_ascii=False), i))
        o.execute("UPDATE spr SET is_current = 1, is_ceased = 0 WHERE id = ?", (i,))
    o.execute("CREATE INDEX geojson_by_id ON geojson (id)"); o.execute("CREATE INDEX ancestors_by_id ON ancestors (id)")
    o.commit()
    print(f"{len(closed)} closed records with a polygon, {kept} kept")

if __name__ == "__main__":
    square = {"type": "Polygon", "coordinates": [[[0, 0], [4, 0], [4, 4], [0, 4], [0, 0]], [[1, 1], [2, 1], [2, 2], [1, 2], [1, 1]]]}
    assert inside(3, 3, square) and not inside(1.5, 1.5, square) and not inside(5, 1, square)
    main(sys.argv[1], sys.argv[2:])
