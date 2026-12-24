//! The score of one phrase clause for one document, with the BM25 statistics of all the Partitions (`Global`).
//! Usage: compare_phrase <index dir>... < cases.jsonl > scores.jsonl (`tools/compare_phrase.py` writes the cases).
//! A case: `{"field": "phrase_default", "analyzer": "peliasQuery", "text": "...", "slop": 3, "gid": "..."}`.

use std::io::BufRead;

use analysis::Analyzer;
use index::tantivy::collector::TopDocs;
use index::tantivy::query::{EnableScoring, Query, TermQuery};
use index::tantivy::schema::IndexRecordOption;
use index::tantivy::{Index, Term};
use serde_json::{Value, json};

const ANALYZERS: [Analyzer; 7] = [Analyzer::Query, Analyzer::Zip, Analyzer::Unit, Analyzer::Housenumber, Analyzer::Phrase, Analyzer::Street, Analyzer::Admin];

fn main() {
    let searchers: Vec<_> = std::env::args()
        .skip(1)
        .map(|d| {
            let index = Index::open_in_dir(d).unwrap();
            index::register(&index);
            index.reader().unwrap().searcher()
        })
        .collect();
    let global = index::search::Global::new(&searchers);
    let schema = searchers[0].schema().clone();
    for line in std::io::stdin().lock().lines() {
        let c: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let analyzer = ANALYZERS.into_iter().find(|a| a.name() == c["analyzer"]).expect("analyzer");
        let q = index::search::phrase(&schema, c["field"].as_str().unwrap(), analyzer, c["text"].as_str().unwrap(), c["slop"].as_u64().unwrap() as u32, 1.0);
        let gid = TermQuery::new(Term::from_field_text(schema.get_field("gid").unwrap(), c["gid"].as_str().unwrap()), IndexRecordOption::Basic);
        let mut out = json!({"error": "no doc"});
        for s in &searchers {
            if let (Some(q), Some((_, a))) = (&q, s.search(&gid, &TopDocs::with_limit(1).order_by_score()).unwrap().first()) {
                let w = q.weight(EnableScoring::enabled_from_statistics_provider(&global, s)).unwrap();
                out = match w.explain(s.segment_reader(a.segment_ord), a.doc_id) {
                    Ok(e) => serde_json::from_str(&e.to_pretty_json()).unwrap(),
                    Err(e) => json!({"error": e.to_string()}),
                };
            }
        }
        println!("{out}");
    }
}
