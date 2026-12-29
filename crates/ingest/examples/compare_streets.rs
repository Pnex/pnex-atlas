//! Compares the street Places of a polyline file with the street documents of an Oracle sample.
//! Usage: compare_streets <oracle-sample.ndjson> <extract.0sv> <importPlace, 0 = all> <wof.db>...

use std::collections::{BTreeMap, HashMap};
use std::io::BufReader;

use admin::AdminIndex;
use model::{Layer, Place};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [oracle, file, place, dbs @ ..] = args.as_slice() else { panic!("see usage") };
    let import_place: Vec<i64> = Some(place.parse().expect("importPlace")).filter(|&id| id != 0).into_iter().collect();
    let index = AdminIndex::new(ingest::wof::admin_areas(dbs, &import_place).expect("read WOF"));
    let theirs: HashMap<String, Place> = std::fs::read_to_string(oracle)
        .expect("read oracle")
        .lines()
        .map(|l| Place::from_pelias_json(l).expect("oracle doc"))
        .filter(|p| p.layer() == Layer::Street)
        .map(|p| (p.gid.to_string(), p))
        .collect();
    let mut ours = HashMap::new();
    let input = BufReader::new(std::fs::File::open(file).expect("open 0sv"));
    let stats = ingest::polylines::read(
        input,
        &index,
        |n| format!("polyline:{n}"),
        |p| {
            let gid = p.gid.to_string();
            if theirs.contains_key(&gid) {
                ours.insert(gid, p);
            }
        },
    )
    .expect("read 0sv");
    println!("{stats:?}");
    let mut same = 0;
    let mut diffs: BTreeMap<&str, (u32, String)> = BTreeMap::new();
    for (gid, t) in &theirs {
        let Some(o) = ours.get(gid) else {
            diffs.entry("missing").or_insert((0, gid.clone())).0 += 1;
            continue;
        };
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
        cmp("parent", format!("{:?}", o.parent), format!("{:?}", t.parent));
        if !differs {
            same += 1;
        }
    }
    println!("oracle sample: {}  found: {}  identical: {same}", theirs.len(), ours.len());
    for (field, (n, example)) in &diffs {
        println!("{n:>6} × {field}\n      e.g. {example}");
    }
}
