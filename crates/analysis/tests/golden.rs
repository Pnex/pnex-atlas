//! Compares each Analyzer with the golden tokens of the Oracle Elasticsearch.

use analysis::{Analyzer, analyze};

fn check(a: Analyzer) {
    let path = format!("{}/tests/golden/{}.ndjson", env!("CARGO_MANIFEST_DIR"), a.name());
    let data = std::fs::read_to_string(&path).expect("golden file");
    let (mut total, mut bad) = (0, Vec::new());
    for line in data.lines() {
        let (text, want): (String, Vec<(String, u32)>) = serde_json::from_str(line).expect("golden line");
        let mut got: Vec<(String, u32)> = analyze(a, &text).into_iter().map(|t| (t.text, t.position)).collect();
        // Our `custom_street` rules add terms that the Oracle does not have.
        got.retain(|t| want.contains(t) || !analysis::is_custom_street(&t.0));
        total += 1;
        if got != want {
            bad.push(format!("{text:?}\n    ours:   {got:?}\n    oracle: {want:?}"));
        }
    }
    assert!(bad.is_empty(), "{}: {} of {total} differ\n{}", a.name(), bad.len(), bad[..bad.len().min(8)].join("\n"));
}

#[test]
fn query() {
    check(Analyzer::Query);
}

#[test]
fn zip() {
    check(Analyzer::Zip);
}

#[test]
fn unit() {
    check(Analyzer::Unit);
}

#[test]
fn housenumber() {
    check(Analyzer::Housenumber);
}

#[test]
fn phrase() {
    check(Analyzer::Phrase);
}

#[test]
fn street() {
    check(Analyzer::Street);
}

#[test]
fn admin() {
    check(Analyzer::Admin);
}

#[test]
fn index_one_edge_gram() {
    check(Analyzer::IndexOneEdgeGram);
}
