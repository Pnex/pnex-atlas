//! Compares the OA Places with the OA documents of an Oracle sample, field by field.
//! Usage: compare_oa <oracle-sample.ndjson> <oa dir> <file,file,...> <importPlace, 0 = all> <wof.db>...

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::time::Instant;

use admin::AdminIndex;
use model::Place;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [oracle, dir, files, place, dbs @ ..] = args.as_slice() else { panic!("see usage") };
    let import_place: Vec<i64> = Some(place.parse().expect("importPlace")).filter(|&id| id != 0).into_iter().collect();

    let areas = ingest::wof::admin_areas(dbs, &import_place).expect("read WOF");
    let index = AdminIndex::new(areas.into_iter().filter(|a| ingest::oa::ADMIN_LAYERS.contains(&a.placetype.as_str())).collect());

    let theirs: HashMap<String, Place> = std::fs::read_to_string(oracle)
        .expect("read oracle")
        .lines()
        .map(|l| Place::from_pelias_json(l).expect("oracle doc"))
        .filter(|p| p.gid.source == "openaddresses")
        .map(|p| (p.gid.to_string(), p))
        .collect();

    let t = Instant::now();
    let mut gids: HashSet<u64> = HashSet::new();
    // Elasticsearch keeps the last document of a gid: so do we.
    let mut ours: HashMap<String, Place> = HashMap::new();
    let mut emitted = 0u64;
    for f in files.split(',') {
        let path = Path::new(dir).join(f);
        let stats = ingest::oa::read_file(&path, Path::new(dir), "", &index, |o| {
            emitted += 1;
            let gid = o.gid.to_string();
            let mut h = DefaultHasher::new();
            gid.hash(&mut h);
            gids.insert(h.finish());
            if theirs.contains_key(&gid) {
                ours.insert(gid, o);
            }
        })
        .expect("read OA");
        eprintln!("{f}: {stats:?}");
    }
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
        // Pelias does not keep the town of the Source (D70).
        let parent: BTreeMap<_, _> = o.parent.iter().filter(|(pt, _)| *pt != model::SOURCE_CITY).collect();
        cmp("parent", format!("{:?}", parent), format!("{:?}", t.parent));
        cmp(
            "other",
            format!("{:?}", (o.bbox, o.popularity, o.population, &o.category, &o.addendum)),
            format!("{:?}", (t.bbox, t.popularity, t.population, &t.category, &t.addendum)),
        );
        if !differs {
            same += 1;
        }
    }
    let found = ours.len();
    eprintln!("emitted: {emitted}");
    println!("ours: {} distinct gids in {:?}", gids.len(), t.elapsed());
    println!("oracle sample: {}  found in ours: {found}  identical: {same}", theirs.len());
    for (field, (n, example)) in &diffs {
        println!("{n:>6} × {field}\n      e.g. {example}");
    }
}
