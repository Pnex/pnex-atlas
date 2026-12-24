//! Build the Placeholder index from WOF SQLite files, then answer searches.
//!
//! Usage: `placeholder <dump.sqlite3|-> <importPlace ids, comma separated|-> <wof.db>...`
//! It reads one JSON object `{"text": ..., "lang": ...}` per line on stdin and writes
//! one JSON line per search: `{"results": [...]}` or `{"error": "..."}`.
//! The build time, the memory and the mean search time go to stderr.

use std::io::{BufRead, Write};
use std::time::{Duration, Instant};

use placeholder::Placeholder;

fn rss_kib(field: &str) -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    status
        .lines()
        .find(|l| l.starts_with(field))
        .and_then(|l| l.split_whitespace().nth(1)?.parse().ok())
        .unwrap_or(0)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (dump, place, dbs) = (&args[0], &args[1], &args[2..]);
    let import_place: Vec<i64> = if place == "-" {
        Vec::new()
    } else {
        place.split(',').map(|s| s.parse().unwrap()).collect()
    };

    let rss_before = rss_kib("VmRSS:");
    let start = Instant::now();
    let ph = Placeholder::build(dbs, &import_place).expect("build");
    eprintln!(
        "build: {} documents in {:.2} s, RSS +{} MiB (peak {} MiB)",
        ph.count(),
        start.elapsed().as_secs_f64(),
        (rss_kib("VmRSS:") - rss_before) / 1024,
        rss_kib("VmHWM:") / 1024
    );
    if dump != "-" {
        let _ = std::fs::remove_file(dump);
        ph.dump(dump.as_ref()).expect("dump");
    }

    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::new(stdout.lock());
    let (mut n, mut total) = (0u32, Duration::ZERO);
    for line in std::io::stdin().lock().lines() {
        let q: serde_json::Value = serde_json::from_str(&line.unwrap()).expect("JSON line");
        let text = q["text"].as_str().unwrap_or("");
        let t = Instant::now();
        let res = ph.search(text, q["lang"].as_str());
        total += t.elapsed();
        n += 1;
        let line = match res {
            Ok(r) => serde_json::json!({ "results": r }),
            Err(e) => serde_json::json!({ "error": e.to_string() }),
        };
        writeln!(out, "{line}").unwrap();
    }
    if n > 0 {
        eprintln!(
            "search: {n} texts, mean {:.1} µs",
            total.as_secs_f64() * 1e6 / f64::from(n)
        );
    }
}
