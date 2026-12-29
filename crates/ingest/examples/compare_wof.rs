//! Compares the WOF Places with the WOF documents of the Oracle, field by field.
//! Usage: compare_wof <oracle-wof.ndjson> <importPlace id, 0 = all> <wof.db>...

use std::collections::{BTreeMap, HashMap};

use model::Place;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [oracle, place, dbs @ ..] = args.as_slice() else { panic!("usage: compare_wof <oracle.ndjson> <importPlace> <db>...") };
    let import_place: Vec<i64> = Some(place.parse().expect("importPlace")).filter(|&id| id != 0).into_iter().collect();

    let ours = ingest::wof::read(dbs, &import_place).expect("read WOF");
    let ours: HashMap<String, Place> = ours.places.into_iter().map(|p| (p.gid.to_string(), p)).collect();
    let theirs: HashMap<String, Place> = std::fs::read_to_string(oracle)
        .expect("read oracle")
        .lines()
        .map(|l| Place::from_pelias_json(l).expect("oracle doc"))
        .map(|p| (p.gid.to_string(), p))
        .collect();

    let mut diffs: BTreeMap<&str, (u32, String)> = BTreeMap::new();
    let mut same = 0;
    for (gid, t) in &theirs {
        let Some(o) = ours.get(gid) else {
            note(&mut diffs, "missing in ours", gid, String::new(), String::new());
            continue;
        };
        let before = diffs.values().map(|d| d.0).sum::<u32>();
        // The Oracle keeps the addendum as JSON text with its own key order: compare the values.
        let json = |p: &Place| p.addendum.iter().map(|(k, v)| (k.clone(), serde_json::from_str::<serde_json::Value>(v).unwrap())).collect::<BTreeMap<_, _>>();
        macro_rules! cmp {
            ($name:literal, $a:expr, $b:expr) => {
                if $a != $b {
                    note(&mut diffs, $name, gid, format!("{:?}", $a), format!("{:?}", $b));
                }
            };
        }
        cmp!("name", o.name, t.name);
        cmp!("parent", o.parent, t.parent);
        cmp!("center", o.center, t.center);
        cmp!("bbox", o.bbox, t.bbox);
        cmp!("popularity", o.popularity, t.popularity);
        cmp!("population", o.population, t.population);
        cmp!("addendum", json(o), json(t));
        if diffs.values().map(|d| d.0).sum::<u32>() == before {
            same += 1;
        }
    }
    for gid in ours.keys().filter(|g| !theirs.contains_key(*g)) {
        note(&mut diffs, "extra in ours", gid, String::new(), String::new());
    }
    println!("oracle: {}  ours: {}  identical: {same}", theirs.len(), ours.len());
    for (field, (n, example)) in &diffs {
        println!("{n:>6} × {field}\n      e.g. {example}");
    }
}

fn note(diffs: &mut BTreeMap<&'static str, (u32, String)>, field: &'static str, gid: &str, a: String, b: String) {
    diffs.entry(field).or_insert((0, format!("{gid}\n      ours:   {a}\n      oracle: {b}"))).0 += 1;
}
