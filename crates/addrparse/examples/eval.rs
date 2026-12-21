//! Test set with known answers for the address parser (D53), and the score of a parser on it.
//!
//! `cargo run --release -p addrparse --example eval -- make <OA dir> > be.jsonl`: 1 address in 600 of the OA
//! GeoJSON files of the folder, written in the usual formats, with the expected fields.
//! `… -- train <OA dir> <1 in N> > train.jsonl`: the other addresses, with noise, and the label of each word.
//! `PNEX_ATLAS_LIBPOSTAL_DATA=<dir> … -- score be.jsonl [model.safetensors]`: the accuracy per field and per format of
//! libpostal, or of the model of `addrparse`.
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::io::{BufRead, Write};

/// FNV-1a: a stable sample, the same on each machine.
fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ b as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The formats of a Belgian address. `{u}` is the unit, with `bus` (Dutch) or `bte` (French) before it.
const FORMATS: [&str; 9] = [
    "{s} {n}, {z} {c}",
    "{s} {n} {z} {c}",
    "{s} {n}, {c}",
    "{n} {s}, {z} {c}",
    "{s} {n}",
    "{s}, {z} {c}",
    "{z} {c}, {s} {n}",
    "{s} {n} {u}, {z} {c}",
    "{s} {n} {u}",
];

/// The GeoJSON files under `dir`.
fn files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            files(&p, out);
        } else if p.extension().is_some_and(|x| x == "geojson") {
            out.push(p);
        }
    }
}

/// The addresses of the test set: 1 in this number.
const TEST: u64 = 600;

/// The test set (`every` = `None`), or the training set: 1 address in `every` of the other addresses.
fn make(dir: &str, every: Option<u64>) {
    let mut paths = Vec::new();
    files(std::path::Path::new(dir), &mut paths);
    paths.sort();
    let mut seen = HashSet::new();
    let out = std::io::stdout();
    let mut out = std::io::BufWriter::new(out.lock());
    for path in paths {
        let dutch = path.to_string_lossy().ends_with("-nl.geojson");
        for line in std::io::BufReader::new(std::fs::File::open(&path).unwrap()).lines() {
            let line = line.unwrap();
            let Ok(v) = serde_json::from_str::<Value>(line.trim_end_matches(',')) else {
                continue;
            };
            let p = &v["properties"];
            let get = |k: &str| {
                p[k].as_str()
                    .map(str::trim)
                    .filter(|x| !x.is_empty())
                    .map(String::from)
            };
            let (Some(id), Some(s), Some(n), Some(z), Some(c)) = (
                get("id"),
                get("street"),
                get("number"),
                get("postcode"),
                get("city"),
            ) else {
                continue;
            };
            let h = hash(&format!("{}{id}", path.display()));
            let test = h.is_multiple_of(TEST);
            if every.map_or(!test, |e| test || !(h / TEST).is_multiple_of(e)) {
                continue;
            }
            // A box number only: other units (floors, `RDC`) are not the same field.
            let u = get("unit").filter(|u| {
                let d = u
                    .strip_suffix(|c: char| c.is_ascii_alphabetic())
                    .unwrap_or(u);
                (1..=4).contains(&d.len()) && d.bytes().all(|b| b.is_ascii_digit())
            });
            if !seen.insert((s.to_lowercase(), n.clone(), z.clone(), u.clone())) {
                continue;
            }
            let u = u.map(|u| format!("{} {u}", if dutch { "bus" } else { "bte" }));
            let k = (h / TEST / every.unwrap_or(1)) as usize
                % if u.is_some() {
                    FORMATS.len()
                } else {
                    FORMATS.len() - 2
                };
            let f = FORMATS[k];
            let mut text = f
                .replace("{s}", &s)
                .replace("{n}", &n)
                .replace("{z}", &z)
                .replace("{c}", &c)
                .replace("{u}", u.as_deref().unwrap_or(""));
            // Noise of the training set: lower case, no commas.
            let r = h >> 32;
            if every.is_some() && r.is_multiple_of(4) {
                text = text.to_lowercase();
            }
            if every.is_some() && (r >> 4).is_multiple_of(3) {
                text = text.replace(',', "");
            }
            // The label of each word, in the order of the fields in the format.
            let mut fields: Vec<(usize, &str, &String)> = Vec::new();
            let mut expected = BTreeMap::new();
            for (key, label, value) in [
                ("{s}", "road", Some(&s)),
                ("{n}", "house_number", Some(&n)),
                ("{z}", "postcode", Some(&z)),
                ("{c}", "city", Some(&c)),
                ("{u}", "unit", u.as_ref()),
            ] {
                if let Some(v) = value.filter(|_| f.contains(key)) {
                    expected.insert(label, v.clone());
                    fields.push((f.find(key).unwrap(), label, v));
                }
            }
            fields.sort();
            let mut labels: Vec<usize> = fields
                .iter()
                .flat_map(|(_, l, v)| {
                    let k = addrparse::LABELS.iter().position(|x| x == l).unwrap();
                    std::iter::repeat_n(k, addrparse::words(v).len())
                })
                .collect();
            labels.truncate(addrparse::words(&text).len());
            writeln!(
                out,
                "{}",
                json!({ "text": text, "format": f, "expected": expected, "id": id, "labels": labels })
            )
            .unwrap();
        }
    }
}

/// Case, accents of the source and punctuation do not count: the parser output is lower case.
fn norm(s: &str) -> String {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Per format: texts, exact texts, field -> (expected, correct).
type Stats = (u32, u32, BTreeMap<String, (u32, u32)>);

fn score(file: &str, model: Option<&String>) {
    let model = model.map(|m| addrparse::Parser::load(std::path::Path::new(m)).unwrap());
    if model.is_none() {
        postal::setup(&std::env::var("PNEX_ATLAS_LIBPOSTAL_DATA").expect("PNEX_ATLAS_LIBPOSTAL_DATA")).unwrap();
    }
    let t0 = std::time::Instant::now();
    let mut stats: BTreeMap<String, Stats> = BTreeMap::new();
    let mut fails: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for line in std::io::BufReader::new(std::fs::File::open(file).unwrap()).lines() {
        let v: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let text = v["text"].as_str().unwrap();
        let expected: BTreeMap<String, String> =
            serde_json::from_value(v["expected"].clone()).unwrap();
        let got = match &model {
            Some(m) => m.parse(text).unwrap(),
            None => postal::parse(text).unwrap(),
        };
        // A label twice (two parts of the text) is not one correct field.
        let mut got_all: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (l, x) in got {
            got_all.entry(l).or_default().push(norm(&x));
        }
        let got: BTreeMap<String, String> = got_all
            .iter()
            .map(|(l, v)| (l.clone(), v.join(" | ")))
            .collect();
        let st = stats
            .entry(v["format"].as_str().unwrap().to_string())
            .or_default();
        st.0 += 1;
        let mut exact = got.len() == expected.len();
        for (label, value) in &expected {
            let ok = got.get(label) == Some(&norm(value));
            exact &= ok;
            let f = st.2.entry(label.clone()).or_default();
            f.0 += 1;
            f.1 += ok as u32;
        }
        st.1 += exact as u32;
        if !exact {
            let e = fails
                .entry(v["format"].as_str().unwrap().to_string())
                .or_default();
            if e.len() < 3 {
                e.push(format!("{text:?} -> {got:?}"));
            }
        }
    }
    let pct = |a: u32, b: u32| 100.0 * a as f64 / b.max(1) as f64;
    let (mut t, mut x) = (0, 0);
    let mut fields: BTreeMap<String, (u32, u32)> = BTreeMap::new();
    println!(
        "| Format | Texts | Exact | road | house_number | postcode | city | unit |\n|---|---|---|---|---|---|---|---|"
    );
    for (f, (n, e, fs)) in &stats {
        t += n;
        x += e;
        let cell = |l: &str| {
            fs.get(l)
                .map_or("—".to_string(), |&(a, b)| format!("{:.1} %", pct(b, a)))
        };
        println!(
            "| `{f}` | {n} | {:.1} % | {} | {} | {} | {} | {} |",
            pct(*e, *n),
            cell("road"),
            cell("house_number"),
            cell("postcode"),
            cell("city"),
            cell("unit")
        );
        for (l, &(a, b)) in fs {
            let g = fields.entry(l.clone()).or_default();
            g.0 += a;
            g.1 += b;
        }
    }
    let cell = |l: &str| {
        fields
            .get(l)
            .map_or("—".to_string(), |&(a, b)| format!("{:.1} %", pct(b, a)))
    };
    println!(
        "| all | {t} | {:.1} % | {} | {} | {} | {} | {} |",
        pct(x, t),
        cell("road"),
        cell("house_number"),
        cell("postcode"),
        cell("city"),
        cell("unit")
    );
    eprintln!("{:?} per text", t0.elapsed() / t.max(1));
    for (f, v) in fails {
        eprintln!("{f}");
        v.iter().for_each(|s| eprintln!("  {s}"));
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a.get(1).map(String::as_str) {
        Some("make") => make(&a[2], None),
        Some("train") => make(&a[2], Some(a[3].parse().unwrap())),
        Some("score") => score(&a[2], a.get(3)),
        _ => eprintln!(
            "usage: eval make <OA dir> | eval train <OA dir> <1 in N> | eval score <file.jsonl> [model]"
        ),
    }
}
