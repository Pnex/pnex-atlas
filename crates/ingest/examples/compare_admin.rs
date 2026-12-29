//! Compares our Admin lookup with the `parent` of the Oracle documents (OA, OSM).
//! Usage: compare_admin <oracle.ndjson> <importPlace id, 0 = all> <wof.db>...

use std::collections::BTreeMap;
use std::time::Instant;

use admin::AdminIndex;
use model::Place;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [oracle, place, dbs @ ..] = args.as_slice() else { panic!("usage: compare_admin <oracle.ndjson> <importPlace> <db>...") };
    let import_place: Vec<i64> = Some(place.parse().expect("importPlace")).filter(|&id| id != 0).into_iter().collect();

    let t = Instant::now();
    let index = AdminIndex::new(ingest::wof::admin_areas(dbs, &import_place).expect("read WOF"));
    eprintln!("{} admin areas loaded in {:?}", index.len(), t.elapsed());

    let docs: Vec<Place> = std::fs::read_to_string(oracle).expect("read oracle").lines().map(|l| Place::from_pelias_json(l).expect("oracle doc")).collect();
    let t = Instant::now();
    let ours: Vec<_> = docs.iter().map(|d| index.hierarchy(d.center.x(), d.center.y(), d.layer())).collect();
    eprintln!("{} lookups in {:?}", docs.len(), t.elapsed());

    let mut diffs: BTreeMap<String, (u32, String)> = BTreeMap::new();
    let mut same = 0;
    let mut overlaps: BTreeMap<(String, usize), u32> = BTreeMap::new();
    for (d, o) in docs.iter().zip(&ours) {
        if *o == d.parent {
            same += 1;
            continue;
        }
        let pts: Vec<&String> = o.keys().chain(d.parent.keys()).collect();
        for pt in pts.into_iter().collect::<std::collections::BTreeSet<_>>() {
            let (a, b) = (o.get(pt), d.parent.get(pt));
            if a != b {
                let n = index.hits(pt, d.center.x(), d.center.y()).len();
                *overlaps.entry((pt.clone(), n)).or_default() += 1;
                let e = diffs.entry(pt.clone()).or_insert((0, format!("{} at {:?}\n      ours:   {a:?}\n      oracle: {b:?}", d.gid, d.center.x_y())));
                e.0 += 1;
            }
        }
    }
    println!("docs: {}  identical parent: {same}", docs.len());
    for ((pt, n), count) in &overlaps {
        println!("{count:>6} × {pt} differs where {n} polygon(s) of the layer contain the point");
    }
    for (pt, (n, example)) in &diffs {
        println!("{n:>6} × {pt}\n      e.g. {example}");
    }
}
