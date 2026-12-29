//! Compares `place::feature` with the `/v1/place` of the Oracle API.
//! Usage: compare_place <places dir> <index dir> <oracle url> <every n-th Place> <importPlace> <wof.db>... `LIMIT=n` reads only the first n Places.

use model::LicenseFamily;
use serde_json::Value;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (places, out, url) = (std::path::Path::new(&args[1]), std::path::Path::new(&args[2]), &args[3]);
    let every: u64 = args[4].parse().unwrap();
    let translations = ingest::wof::names(&args[6..], &[args[5].parse().unwrap()]).unwrap();
    let limit: u64 = std::env::var("LIMIT").ok().map_or(u64::MAX, |s| s.parse().unwrap());
    let en = index::place::Lang { name: "English".into(), iso6391: "en".into(), iso6393: "eng".into(), via: "default".into() };
    let (mut total, mut same, mut missing) = (0, 0, 0);
    let mut diffs = std::collections::BTreeMap::new();
    for (family, name) in [(LicenseFamily::Odbl, "odbl"), (LicenseFamily::Open, "open")] {
        let index = index::tantivy::Index::open_in_dir(out.join(name)).unwrap();
        index::register(&index);
        let searcher = index.reader().unwrap().searcher();
        let schema = index.schema();
        let mut gids = Vec::new();
        let mut n = 0u64;
        places::read(&places::file(places, family), family, |p| {
            if n < limit && n.is_multiple_of(every) {
                gids.push(p.gid.to_string());
            }
            n += 1;
        })
        .unwrap();
        for gid in gids {
            let mut stored = index::place::lookup(&searcher, &schema, &gid).unwrap().expect("in the Index");
            index::place::change_language(&mut stored, &translations, &en);
            let ours = index::place::feature(&stored, &en.iso6393);
            let body = std::process::Command::new("curl")
                .args(["-s", "--get", &format!("{url}/v1/place"), "--data-urlencode", &format!("ids={gid}")])
                .output()
                .unwrap()
                .stdout;
            let r: Value = serde_json::from_slice(&body).unwrap();
            total += 1;
            let Some(theirs) = r["features"].get(0) else {
                missing += 1;
                continue;
            };
            let (a, b) = (ours, theirs.clone());
            if a == b {
                same += 1;
            } else {
                let keys: Vec<&String> = b["properties"]
                    .as_object()
                    .unwrap()
                    .iter()
                    .chain(a["properties"].as_object().unwrap())
                    .filter(|(k, _)| a["properties"][k.as_str()] != b["properties"][k.as_str()])
                    .map(|(k, _)| k)
                    .collect();
                if keys.iter().any(|k| *k == "label") && std::env::var("SHOW").is_ok() {
                    println!("{} | {}", a["properties"]["label"], b["properties"]["label"]);
                }
                *diffs.entry(format!("{keys:?}")).or_insert(0) += 1;
            }
        }
    }
    println!("differences by field: {diffs:?}");
    println!("{same} of {total} same, {missing} not in the Oracle");
}
