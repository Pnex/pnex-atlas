//! Compares the OSM venue and address Places with the OSM documents of an Oracle sample.
//! Usage: compare_osm <oracle-sample.ndjson> <file.osm.pbf> <importPlace, 0 = all> <wof.db>...

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::Instant;

use admin::AdminIndex;
use model::{Layer, Place};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [oracle, pbf, place, dbs @ ..] = args.as_slice() else { panic!("see usage") };
    let import_place: Vec<i64> = Some(place.parse().expect("importPlace")).filter(|&id| id != 0).into_iter().collect();
    let index = AdminIndex::new(ingest::wof::admin_areas(dbs, &import_place).expect("read WOF"));

    let theirs: HashMap<String, Place> = std::fs::read_to_string(oracle)
        .expect("read oracle")
        .lines()
        .map(|l| Place::from_pelias_json(l).expect("oracle doc"))
        .filter(|p| p.gid.source == "openstreetmap" && p.layer() != Layer::Street)
        .map(|p| (p.gid.to_string(), p))
        .collect();

    let t = Instant::now();
    let mut ours: HashMap<String, Place> = HashMap::new();
    let mut count: BTreeMap<String, u64> = BTreeMap::new();
    let stats = ingest::osm::read(Path::new(pbf), &std::env::temp_dir(), &index, |o| {
        *count.entry(o.layer().to_string()).or_default() += 1;
        let gid = o.gid.to_string();
        if theirs.contains_key(&gid) {
            ours.insert(gid, o);
        }
    })
    .expect("read PBF");
    eprintln!("{stats:?} in {:?}", t.elapsed());
    println!("ours per layer: {count:?}");

    let mut same = 0;
    let mut diffs: BTreeMap<&str, (u32, String)> = BTreeMap::new();
    for (gid, t) in &theirs {
        let Some(o) = ours.get(gid) else {
            diffs.entry("missing").or_insert((0, gid.clone())).0 += 1;
            continue;
        };
        let json = |p: &Place| p.addendum.iter().map(|(k, v)| (k.clone(), serde_json::from_str::<serde_json::Value>(v).unwrap())).collect::<BTreeMap<_, _>>();
        let mut differs = false;
        let mut cmp = |field: &'static str, a: String, b: String| {
            if a != b {
                differs = true;
                diffs.entry(field).or_insert((0, format!("{gid}\n      ours:   {a}\n      oracle: {b}"))).0 += 1;
            }
        };
        cmp("name", format!("{:?}", o.name), format!("{:?}", t.name));
        cmp("address", format!("{:?}", o.address), format!("{:?}", t.address));
        cmp("center", format!("{:?}", o.center), format!("{:?}", t.center));
        cmp("bbox", format!("{:?}", o.bbox), format!("{:?}", t.bbox));
        // Pelias does not keep the town of the Source (D70).
        let parent: BTreeMap<_, _> = o.parent.iter().filter(|(pt, _)| *pt != model::SOURCE_CITY).collect();
        cmp("parent", format!("{:?}", parent), format!("{:?}", t.parent));
        cmp("category", format!("{:?}", o.category), format!("{:?}", t.category));
        cmp("popularity", format!("{:?}", o.popularity), format!("{:?}", t.popularity));
        cmp("addendum", format!("{:?}", json(o)), format!("{:?}", json(t)));
        if !differs {
            same += 1;
        }
    }
    println!("oracle sample: {}  found in ours: {}  identical: {same}", theirs.len(), ours.len());
    for (field, (n, example)) in &diffs {
        println!("{n:>6} × {field}\n      e.g. {example}");
    }
}
