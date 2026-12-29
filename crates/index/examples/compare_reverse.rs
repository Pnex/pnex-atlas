//! Compares `reverse::nearby` with the Elasticsearch query of `query/reverse.js` on the Oracle.
//! Usage: compare_reverse <index dir> <es url> <number of points>. The points are Place centers of the Oracle, moved
//! by up to about 500 m.

use serde_json::{Value, json};

fn es(url: &str, body: &Value) -> Value {
    let out = std::process::Command::new("curl")
        .args(["-s", "-H", "Content-Type: application/json", &format!("{url}/pelias/_search"), "-d", &body.to_string()])
        .output()
        .unwrap()
        .stdout;
    serde_json::from_slice(&out).unwrap()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (dir, url, n) = (std::path::Path::new(&args[1]), &args[2], args[3].parse::<usize>().unwrap());
    let partitions: Vec<_> = ["odbl", "open"]
        .iter()
        .map(|p| {
            let index = index::tantivy::Index::open_in_dir(dir.join(p)).unwrap();
            index::register(&index);
            (index.reader().unwrap().searcher(), index.schema())
        })
        .collect();
    let sample = es(url, &json!({"size": n, "_source": ["center_point"], "query": {"function_score": {"random_score": {"seed": 7, "field": "_seq_no"}}}}));
    let layers: Vec<String> = ["venue", "address", "street"].map(String::from).to_vec();
    let (mut same, mut same_set, mut same_distances, mut total, mut micros, mut took) = (0, 0, 0, 0, 0u128, 0u64);
    for (i, h) in sample["hits"]["hits"].as_array().unwrap().iter().enumerate() {
        // A fixed move per point: 0 to about 500 m.
        let shift = |k: usize| ((i * 7919 + k * 104729) % 1000) as f64 / 1000.0 * 0.009 - 0.0045;
        let (lat, lon) = (h["_source"]["center_point"]["lat"].as_f64().unwrap() + shift(1), h["_source"]["center_point"]["lon"].as_f64().unwrap() + shift(2));
        let size = 20;
        let r = es(
            url,
            &json!({
            "size": size, "track_scores": true, "_source": false,
            "query": {"bool": {"filter": [
                {"geo_distance": {"distance": "1km", "distance_type": "plane", "center_point": {"lat": lat, "lon": lon}}},
                {"terms": {"layer": layers}}]}},
            "sort": [{"_geo_distance": {"center_point": {"lat": lat, "lon": lon}, "order": "asc", "distance_type": "plane"}}]}),
        );
        took += r["took"].as_u64().unwrap();
        let hits_es = r["hits"]["hits"].as_array().unwrap();
        let theirs: Vec<String> = hits_es.iter().map(|h| h["_id"].as_str().unwrap().to_owned()).collect();
        let theirs_m: Vec<i64> = hits_es.iter().map(|h| (h["sort"][0].as_f64().unwrap() * 100.0).round() as i64).collect();
        let t = std::time::Instant::now();
        let mut hits: Vec<(f64, String)> = Vec::new();
        for (searcher, schema) in &partitions {
            for (d, a) in index::reverse::nearby(searcher, schema, lat, lon, 1.0, &layers, &[], &[], size).unwrap() {
                hits.push((d, index::place::stored(searcher, schema, a).unwrap()["gid"].as_str().unwrap().to_owned()));
            }
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        hits.truncate(size);
        micros += t.elapsed().as_micros();
        let ours_m: Vec<i64> = hits.iter().map(|h| (h.0 * 100.0).round() as i64).collect();
        if ours_m.len() == theirs_m.len() && ours_m.iter().zip(&theirs_m).all(|(a, b)| (a - b).abs() <= 1) {
            same_distances += 1;
        } else if std::env::var("SHOW").is_ok() {
            println!("{lat},{lon} distances differ\n  ours   {ours_m:?}\n  theirs {theirs_m:?}");
        }
        let ours: Vec<String> = hits.into_iter().map(|h| h.1).collect();
        total += 1;
        if ours == theirs {
            same += 1;
        } else {
            let (mut a, mut b) = (ours.clone(), theirs.clone());
            a.sort();
            b.sort();
            if a == b {
                same_set += 1;
            }
        }
    }
    println!("{same} of {total} same order, {same_set} same Places in another order");
    println!("{same_distances} of {total} same distances, rank by rank, at 1 cm");
    println!("mean time per query: ours {} µs, Elasticsearch {} ms (`took`)", micros / total as u128, took as f64 / total as f64);
}
