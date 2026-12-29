//! Parse each line of stdin (a JSON string) and print one JSON line per text:
//! `{"solutions": [{"score", "pairs": [[label, body, start, end]], "mask"}]}`.
//! The mean parse time goes to stderr. `tools/parser_node.js` prints the same for the JS parser.
//! Usage: cargo run --release -p parser --example parse_lines < corpus.jsonl > out.jsonl
use std::io::{BufRead, Write};
use std::time::{Duration, Instant};

use serde_json::json;

fn main() {
    // load the dictionaries before the timing
    parser::parse("warm up, 1 main street, paris");
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    let (mut total, mut n) = (Duration::ZERO, 0u32);
    for line in std::io::stdin().lock().lines() {
        let text: String = serde_json::from_str(&line.unwrap()).unwrap();
        let t = Instant::now();
        let solutions = parser::parse(&text);
        total += t.elapsed();
        n += 1;
        let solutions: Vec<_> = solutions
            .iter()
            .map(|s| {
                let pairs: Vec<_> = s.pairs.iter().map(|p| json!([p.label, p.body, p.start, p.end])).collect();
                json!({"score": s.score, "pairs": pairs, "mask": parser::mask(&text, s)})
            })
            .collect();
        writeln!(out, "{}", json!({ "solutions": solutions })).unwrap();
    }
    eprintln!("rust: {n} texts, mean parse time {:.1} µs", total.as_secs_f64() * 1e6 / n.max(1) as f64);
}
