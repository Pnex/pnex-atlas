//! Measures of the Index size experiments (`index::exp`). Set the same `PNEX_ATLAS_INDEX_EXP` as for the Build.
//! Usage:
//!   index_exp size <index dir>              size per Partition, per component and per field (tantivy `space_usage`)
//!   index_exp prefix <index dir> <places>   latency of 1,000 prefix queries (1 to 6 letters), per query method
//!   index_exp place <index dir> <places>    open time, `/v1/place` lookup latency and throughput (16 threads)
//!   index_exp order <index dir>             are the doc ids in `rank` order (`e5`)?

use std::path::Path;
use std::time::{Duration, Instant};

use index::tantivy::collector::TopDocs;
use index::tantivy::query::{EnableScoring, FuzzyTermQuery, Query, RegexQuery, TermQuery};
use index::tantivy::schema::IndexRecordOption;
use index::tantivy::{DocSet, Index, Searcher, TERMINATED, Term};
use model::LicenseFamily;

const PARTITIONS: [(LicenseFamily, &str); 2] = [(LicenseFamily::Odbl, "odbl"), (LicenseFamily::Open, "open")];

fn open(dir: &Path) -> Vec<Searcher> {
    PARTITIONS
        .iter()
        .map(|(_, p)| {
            let index = Index::open_in_dir(dir.join(p)).unwrap();
            index::register(&index);
            index.reader().unwrap().searcher()
        })
        .collect()
}

fn percentiles(mut t: Vec<Duration>) -> String {
    t.sort();
    let p = |q: f64| t[((t.len() - 1) as f64 * q) as usize].as_secs_f64() * 1e6;
    format!("p50 {:.0} µs, p95 {:.0} µs, p99 {:.0} µs, n {}", p(0.5), p(0.95), p(0.99), t.len())
}

/// `n` Places spread over the two Partitions.
/// `LIMIT=n` reads only the first n Places.
fn sample(places: &Path, n: u64, mut f: impl FnMut(&model::Place)) {
    let limit: u64 = std::env::var("LIMIT").ok().map_or(u64::MAX, |s| s.parse().expect("LIMIT is a number"));
    for (family, _) in PARTITIONS {
        let mut i = 0u64;
        places::read(&places::file(places, family), family, |p| {
            if i < limit && i.is_multiple_of(n) {
                f(&p);
            }
            i += 1;
        })
        .unwrap();
    }
}

fn size(dir: &Path) {
    let mib = |b: u64| format!("{:.1}", b as f64 / (1 << 20) as f64);
    for ((_, p), s) in PARTITIONS.iter().zip(open(dir)) {
        let disk: u64 = std::fs::read_dir(dir.join(p)).unwrap().map(|e| e.unwrap().metadata().unwrap().len()).sum();
        let docs = std::fs::metadata(dir.join(p).join(index::exp::DOCS)).map(|m| m.len()).unwrap_or(0);
        let u = s.space_usage().unwrap();
        println!("## {p}: {} MiB on disk ({} MiB docs.bin), {} segments", mib(disk), mib(docs), u.segments().len());
        let mut fields: std::collections::BTreeMap<String, [u64; 5]> = Default::default();
        let mut store = 0;
        for seg in u.segments() {
            for (k, c) in [seg.termdict(), seg.postings(), seg.positions(), seg.fieldnorms(), seg.fast_fields()].into_iter().enumerate() {
                for f in c.fields() {
                    fields.entry(f.field_name().to_owned()).or_default()[k] += f.total().get_bytes();
                }
            }
            store += seg.store().total().get_bytes();
        }
        println!("field\ttermdict\tpostings\tpositions\tfieldnorms\tfast\ttotal (MiB)");
        let mut sum = [0u64; 5];
        let mut rows: Vec<_> = fields.into_iter().collect();
        rows.sort_by_key(|(_, v)| std::cmp::Reverse(v.iter().sum::<u64>()));
        for (name, v) in rows {
            (0..5).for_each(|k| sum[k] += v[k]);
            println!("{name}\t{}\t{}\t{}\t{}\t{}\t{}", mib(v[0]), mib(v[1]), mib(v[2]), mib(v[3]), mib(v[4]), mib(v.iter().sum()));
        }
        println!("ALL\t{}\t{}\t{}\t{}\t{}\t{}", mib(sum[0]), mib(sum[1]), mib(sum[2]), mib(sum[3]), mib(sum[4]), mib(sum.iter().sum()));
        println!("store\t{}", mib(store));
    }
}

/// 1,000 real prefixes: the first word of a Place name that starts with a letter, cut to 1 to 6 letters.
fn prefixes(places: &Path) -> Vec<String> {
    let mut out = Vec::new();
    sample(places, 12_000, |p| {
        let Some(name) = p.name.get("default").and_then(|n| n.first()) else { return };
        let words = analysis::analyze(analysis::Analyzer::Query, name);
        if let Some(w) = words.iter().find(|t| t.text.chars().next().is_some_and(char::is_alphabetic)) {
            let len = 1 + out.len() % 6;
            out.push(w.text.chars().take(len).collect());
        }
    });
    out.truncate(1000);
    out
}

fn prefix(dir: &Path, places: &Path) {
    let prefixes = prefixes(places);
    println!("{} prefixes, first ones: {:?}", prefixes.len(), &prefixes[..12]);
    let searchers = open(dir);
    type Make = fn(&Searcher, &str) -> Option<Box<dyn Query>>;
    let modes: [(&str, Make); 4] = [
        ("ngram: TermQuery on name_default", |s, p| {
            let f = s.schema().get_field("name_default").ok()?;
            Some(Box::new(TermQuery::new(Term::from_field_text(f, p), IndexRecordOption::WithFreqs)))
        }),
        ("fst0: FuzzyTermQuery::new_prefix(distance 0) on phrase_default", |s, p| {
            let f = s.schema().get_field("phrase_default").ok()?;
            Some(Box::new(FuzzyTermQuery::new_prefix(Term::from_field_text(f, p), 0, true)))
        }),
        ("fst1: FuzzyTermQuery::new_prefix(distance 1) on phrase_default", |s, p| {
            let f = s.schema().get_field("phrase_default").ok()?;
            Some(Box::new(FuzzyTermQuery::new_prefix(Term::from_field_text(f, p), 1, true)))
        }),
        ("regex: RegexQuery `<prefix>.*` on phrase_default", |s, p| {
            let f = s.schema().get_field("phrase_default").ok()?;
            Some(Box::new(RegexQuery::from_pattern(&format!("{}.*", regex_escape(p)), f).ok()?))
        }),
    ];
    for (label, make) in modes {
        if make(&searchers[0], "a").is_none() {
            println!("{label}: no field");
            continue;
        }
        let queries: Vec<Vec<Box<dyn Query>>> = prefixes.iter().map(|p| searchers.iter().map(|s| make(s, p).unwrap()).collect()).collect();
        // Top 10 by score, as a collector does; then the first 10 in doc id order (early stop, `e5`).
        let top = |q: &dyn Query, s: &Searcher| s.search(q, &TopDocs::with_limit(10).order_by_score()).unwrap().len();
        let first = |q: &dyn Query, s: &Searcher| {
            let w = q.weight(EnableScoring::disabled_from_searcher(s)).unwrap();
            let mut n = 0;
            for seg in s.segment_readers() {
                let mut d = w.scorer(seg, 1.0).unwrap();
                while d.doc() != TERMINATED && n < 10 {
                    n += 1;
                    d.advance();
                }
            }
            n
        };
        for (how, run) in [("top 10 by score", &top as &dyn Fn(&dyn Query, &Searcher) -> usize), ("first 10 doc ids", &first)] {
            let mut times = Vec::new();
            for pass in 0..2 {
                for qs in &queries {
                    let t = Instant::now();
                    for (q, s) in qs.iter().zip(&searchers) {
                        std::hint::black_box(run(q.as_ref(), s));
                    }
                    if pass == 1 {
                        times.push(t.elapsed());
                    }
                }
            }
            println!("{label}, {how}: {}", percentiles(times));
        }
    }
}

fn regex_escape(s: &str) -> String {
    s.chars().flat_map(|c| if c.is_alphanumeric() { vec![c] } else { vec!['\\', c] }).collect()
}

fn place(dir: &Path, places: &Path) {
    let mut gids = Vec::new();
    sample(places, 3000, |p| gids.push(p.gid.to_string()));
    let t = Instant::now();
    let searchers = open(dir);
    let lookup = |gid: &str| {
        searchers.iter().find_map(|s| index::place::lookup(s, &s.schema(), gid).unwrap()).expect("in the Index")
    };
    std::hint::black_box(lookup(&gids[0]));
    println!("open the 2 Partitions + first lookup: {:.1?} (page cache warm)", t.elapsed());
    let mut times = Vec::new();
    for pass in 0..2 {
        for g in &gids {
            let t = Instant::now();
            std::hint::black_box(lookup(g));
            if pass == 1 {
                times.push(t.elapsed());
            }
        }
    }
    println!("lookup + stored Place, one thread: {}", percentiles(times));
    let t = Instant::now();
    let rounds = 5;
    std::thread::scope(|s| {
        for k in 0..16 {
            let (gids, lookup) = (&gids, &lookup);
            s.spawn(move || {
                for r in 0..rounds {
                    for g in gids.iter().cycle().skip(k * 97 + r).take(gids.len()) {
                        std::hint::black_box(lookup(g));
                    }
                }
            });
        }
    });
    let n = 16 * rounds * gids.len();
    println!("16 threads: {:.0} lookups/s ({n} lookups)", n as f64 / t.elapsed().as_secs_f64());
}

/// The time of each step of `place::stored` with `e4` or `e4r`.
fn parts(dir: &Path, places: &Path) {
    let mut gids = Vec::new();
    sample(places, 3000, |p| gids.push(p.gid.to_string()));
    let searchers = open(dir);
    let s = &searchers[1];
    let schema = s.schema();
    let gid = s.schema().get_field("gid").unwrap();
    let mut t = [Duration::ZERO; 5];
    let mut n = 0;
    for g in gids.iter().filter(|g| !g.starts_with("openstreetmap")) {
        let a = Instant::now();
        let q = TermQuery::new(Term::from_field_text(gid, g), IndexRecordOption::Basic);
        let Some((_, addr)) = s.search(&q, &TopDocs::with_limit(1).order_by_score()).unwrap().into_iter().next() else { continue };
        let b = Instant::now();
        let column = s.segment_reader(addr.segment_ord).fast_fields().u64("doc_ref").unwrap();
        let c = Instant::now();
        let r = column.first(addr.doc_id).unwrap();
        let d = Instant::now();
        let (file, _) = index::exp::docs(s, addr.segment_ord).unwrap();
        let e = Instant::now();
        std::hint::black_box(index::exp::read(&file, r));
        let f = Instant::now();
        for (k, (x, y)) in [(a, b), (b, c), (c, d), (d, e), (e, f)].into_iter().enumerate() {
            t[k] += y - x;
        }
        n += 1;
        let _ = &schema;
    }
    for (k, s) in searchers.iter().enumerate() {
        let r = s.segment_reader(0);
        let t = Instant::now();
        for _ in 0..100 {
            std::hint::black_box((r.fast_fields().f64("lat").unwrap(), r.fast_fields().f64("lon").unwrap()));
        }
        println!("Partition {k}: open of the `lat` and `lon` columns (as `reverse::nearby` does per query): {:.0} µs", t.elapsed().as_secs_f64() * 1e4);
    }
    let names = ["gid query", "fast field open", "doc_ref value", "docs.bin mmap", "decode"];
    for (k, name) in names.iter().enumerate() {
        println!("{name}: {:.1} µs", t[k].as_secs_f64() * 1e6 / n as f64);
    }
}

fn order(dir: &Path) {
    for ((_, p), s) in PARTITIONS.iter().zip(open(dir)) {
        let (mut prev, mut breaks, mut docs) = (u64::MAX, 0u64, 0u64);
        for seg in s.segment_readers() {
            let ff = seg.fast_fields();
            let (pop, popu) = (ff.u64("popularity").unwrap(), ff.u64("population").unwrap());
            for d in 0..seg.max_doc() {
                let rank = pop.first(d).unwrap_or(0) << 32 | popu.first(d).unwrap_or(0);
                if rank > prev {
                    breaks += 1;
                }
                prev = rank;
                docs += 1;
            }
        }
        println!("{p}: {} segments, {docs} docs, {breaks} places where the rank goes up", s.segment_readers().len());
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = Path::new(&args[2]);
    match args[1].as_str() {
        "size" => size(dir),
        "prefix" => prefix(dir, Path::new(&args[3])),
        "place" => place(dir, Path::new(&args[3])),
        "order" => order(dir),
        "parts" => parts(dir, Path::new(&args[3])),
        _ => panic!("see usage"),
    }
}
