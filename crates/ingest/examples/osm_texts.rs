//! Test texts for `tools/quality.py score`, from the nodes of a PBF. They exist in each country and in its own languages:
//! - each city and town, and one village in N: its name, its English name, and the first half of its name,
//! - one address node in N, if it has a city,
//! - with a list of languages, the name in each language (`name:hi`), for the cities and the towns.
//!
//! Usage: osm_texts <file.osm.pbf> <N> [hi,ta,bn] > texts.jsonl

use std::collections::HashMap;

use osmpbf::{Element, ElementReader};
use serde_json::json;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (pbf, n, langs) = match args.as_slice() {
        [_, pbf, n] => (pbf, n, ""),
        [_, pbf, n, langs] => (pbf, n, langs.as_str()),
        _ => panic!("usage: osm_texts <file.osm.pbf> <N> [hi,ta,bn]"),
    };
    let langs: Vec<&str> = langs.split(',').filter(|l| !l.is_empty()).collect();
    let n: i64 = n.parse().expect("a number");
    let on_node = |id: i64, at: [f64; 2], tags: HashMap<&str, &str>| {
        let tag = |k: &str| tags.get(k).map(|v| v.trim()).filter(|v| !v.is_empty());
        let print = |form: &str, kind: &str, route: &str, text: &str, more: [&str; 3]| {
            println!("{}", json!({"form": form, "kind": kind, "route": route, "text": text, "n": more[0], "s": more[1], "c": more[2], "at": at}));
        };
        let place = match tag("place") {
            Some(p @ ("city" | "town")) => Some(p),
            Some("village") if id % n == 0 => Some("village"),
            _ => None,
        };
        if let (Some(place), Some(name)) = (place, tag("name")) {
            print(&format!("{place}, local name"), "place", "search", name, ["", "", name]);
            if let Some(en) = tag("name:en").filter(|en| *en != name) {
                print(&format!("{place}, English name"), "place", "search", en, ["", "", en]);
            }
            for l in langs.iter().filter(|_| place != "village") {
                if let Some(local) = tag(&format!("name:{l}")).filter(|v| *v != name) {
                    print(&format!("{place}, name:{l}"), "place", "search", local, ["", "", local]);
                }
            }
            let half: String = name.chars().take(name.chars().count().div_ceil(2).max(3)).collect();
            print(&format!("{place}, first half"), "place", "autocomplete", &half, ["", "", name]);
        }
        if let (0, Some(number), Some(street), Some(city)) = (id % n, tag("addr:housenumber"), tag("addr:street"), tag("addr:city")) {
            print("{s} {n}, {c}", "address", "search", &format!("{street} {number}, {city}"), [number, street, city]);
            print("{n} {s}, {c}", "address", "search", &format!("{number} {street}, {city}"), [number, street, city]);
        }
    };
    ElementReader::from_path(pbf)
        .expect("open the PBF")
        .for_each(|e| match e {
            Element::Node(x) => on_node(x.id(), [x.lon(), x.lat()], x.tags().collect()),
            Element::DenseNode(x) => on_node(x.id(), [x.lon(), x.lat()], x.tags().collect()),
            _ => {}
        })
        .expect("read the PBF");
}
