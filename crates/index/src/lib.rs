//! The Index: the tantivy search index of one Partition of the Places table
//! (`docs/architecture/run.md` §6.3, D6, D29).

use std::path::Path;

use analysis::Analyzer;
use model::Place;
use tantivy::schema::{FAST, Field, IndexRecordOption, STORED, Schema, TextFieldIndexing, TextOptions};
use tantivy::tokenizer::{Token, TokenStream, Tokenizer};
use tantivy::{Index, IndexSettings, IndexSortByField, IndexWriter, Order, TantivyDocument};

pub mod compact;
mod label;
pub mod phrase;
pub mod place;
pub mod reverse;
pub mod search;
mod stored;

pub use tantivy;

/// The `parent.*` placetypes of the Pelias schema.
pub const PLACETYPES: [&str; 16] = [
    "continent",
    "ocean",
    "empire",
    "country",
    "dependency",
    "marinearea",
    "macroregion",
    "region",
    "macrocounty",
    "county",
    "macrohood",
    "borough",
    "locality",
    "localadmin",
    "neighbourhood",
    "postalcode",
];

/// One Pelias Analyzer as a tantivy tokenizer, registered under its Elasticsearch name.
#[derive(Clone)]
pub struct Pelias(pub Analyzer);

pub struct Stream {
    tokens: Vec<Token>,
    next: usize,
}

impl Tokenizer for Pelias {
    type TokenStream<'a> = Stream;
    fn token_stream<'a>(&'a mut self, text: &'a str) -> Stream {
        // shortcut: offsets are the whole text, no highlight uses them; compute them if a route needs them.
        let tokens = analysis::analyze(self.0, text)
            .into_iter()
            .map(|t| Token { offset_from: 0, offset_to: text.len(), position: t.position as usize, text: t.text, position_length: 1 })
            .collect();
        Stream { tokens, next: 0 }
    }
}

impl TokenStream for Stream {
    fn advance(&mut self) -> bool {
        self.next += 1;
        self.next <= self.tokens.len()
    }
    fn token(&self) -> &Token {
        &self.tokens[self.next - 1]
    }
    fn token_mut(&mut self) -> &mut Token {
        &mut self.tokens[self.next - 1]
    }
}

const ANALYZERS: [Analyzer; 8] =
    [Analyzer::Query, Analyzer::Zip, Analyzer::Unit, Analyzer::Housenumber, Analyzer::Phrase, Analyzer::Street, Analyzer::Admin, Analyzer::IndexOneEdgeGram];

/// Registers the Pelias Analyzers on an Index. Call it after each create or open.
pub fn register(index: &Index) {
    for a in ANALYZERS {
        index.tokenizers().register(a.name(), Pelias(a));
    }
}

fn text(analyzer: Analyzer) -> TextOptions {
    TextOptions::default()
        .set_indexing_options(TextFieldIndexing::default().set_tokenizer(analyzer.name()).set_index_option(IndexRecordOption::WithFreqsAndPositions))
}

/// A raw field, with no fieldnorms: the score never reads a raw field (D51).
fn raw() -> TextOptions {
    TextOptions::default()
        .set_indexing_options(TextFieldIndexing::default().set_tokenizer("raw").set_index_option(IndexRecordOption::Basic).set_fieldnorms(false))
}

/// The schema of §6.3 for the languages `langs` (`default` first).
pub fn schema(langs: &[&str]) -> Schema {
    let mut b = Schema::builder();
    b.add_text_field("gid", raw());
    for lang in langs {
        b.add_text_field(&format!("name_{lang}"), text(Analyzer::IndexOneEdgeGram));
        b.add_text_field(&format!("phrase_{lang}"), text(Analyzer::Phrase));
    }
    b.add_text_field("address_number", text(Analyzer::Housenumber));
    b.add_text_field("address_street", text(Analyzer::Street));
    b.add_text_field("address_zip", text(Analyzer::Zip));
    b.add_text_field("address_unit", text(Analyzer::Unit));
    for pt in PLACETYPES {
        b.add_text_field(&format!("parent_{pt}"), text(Analyzer::Admin));
        b.add_text_field(&format!("parent_{pt}_ngram"), text(Analyzer::IndexOneEdgeGram));
        b.add_text_field(&format!("parent_{pt}_id"), raw());
    }
    b.add_f64_field("lat", FAST);
    b.add_f64_field("lon", FAST);
    b.add_u64_field("popularity", FAST);
    b.add_u64_field("population", FAST);
    for f in ["layer", "source", "category"] {
        b.add_text_field(f, raw() | FAST);
    }
    b.add_bytes_field("doc", STORED);
    b.add_text_field(compact::FIELD, raw());
    // D51: the doc ids follow `rank`, the most important Place first.
    b.add_u64_field("rank", FAST);
    // D7: the S2 Cells of the center, one per level of `reverse::LEVELS`.
    b.add_u64_field("cell", tantivy::schema::NumericOptions::default().set_indexed());
    b.build()
}

/// The order of the doc ids: popularity, then population, then the order of the Places table (`number`). It is different
/// for each Place. Else the Places with the same score have another order in each Build: it depends on the threads.
fn rank(popularity: u32, population: u32, number: u64) -> u64 {
    // The first bits of a positive `f32` keep the order: 20 bits (precision 1/4096), 14 bits (1/64), then 30 bits.
    let bits = |v: u32, shift: u32| u64::from((v as f32).to_bits() >> shift);
    const MAX: u64 = (1 << 30) - 1;
    bits(popularity, 11) << 44 | bits(population, 17) << 30 | (MAX - number.min(MAX))
}

/// The Index document of one Place. `number` is its position in the Places table.
pub fn document(schema: &Schema, place: &Place, number: u64) -> TantivyDocument {
    let f = |name: &str| -> Field { schema.get_field(name).expect("field of the schema") };
    let mut d = TantivyDocument::new();
    d.add_text(f("gid"), place.gid.to_string());
    for (lang, names) in &place.name {
        if let Ok(phrase) = schema.get_field(&format!("phrase_{lang}")) {
            let name = schema.get_field(&format!("name_{lang}")).ok();
            for n in names {
                if let Some(name) = name {
                    d.add_text(name, n);
                }
                d.add_text(phrase, n);
            }
        }
    }
    if let Some(a) = &place.address {
        for (field, values) in [("address_number", &a.number), ("address_street", &a.street), ("address_zip", &a.zip), ("address_unit", &a.unit)] {
            for v in values {
                d.add_text(f(field), v);
            }
        }
    }
    for (pt, refs) in &place.parent {
        let (Ok(name), Ok(id)) = (schema.get_field(&format!("parent_{pt}")), schema.get_field(&format!("parent_{pt}_id"))) else {
            continue;
        };
        let ngram = schema.get_field(&format!("parent_{pt}_ngram")).ok();
        for r in refs {
            d.add_text(name, &r.name);
            if let Some(ngram) = ngram {
                d.add_text(ngram, &r.name);
            }
            d.add_text(id, &r.id);
        }
    }
    for key in compact::keys(place) {
        d.add_text(f(compact::FIELD), key);
    }
    d.add_f64(f("lat"), place.center.y());
    d.add_f64(f("lon"), place.center.x());
    d.add_u64(f("popularity"), place.popularity.into());
    d.add_u64(f("population"), place.population.into());
    d.add_text(f("layer"), place.layer().as_str());
    d.add_text(f("source"), &place.gid.source);
    for c in &place.category {
        d.add_text(f("category"), c);
    }
    for c in reverse::cells(place.center.y(), place.center.x()) {
        d.add_u64(f("cell"), c);
    }
    if let Ok(doc) = schema.get_field("doc") {
        d.add_bytes(doc, &stored(place));
    }
    d.add_u64(f("rank"), rank(place.popularity, place.population, number));
    d
}

/// The stored form of a Place: postcard (D51). `stored::Bin::json` gives the JSON with the field names of the Places table.
fn stored(p: &Place) -> Vec<u8> {
    stored::encode(&stored::Bin::new(p))
}

/// Creates the Index in `dir` and returns its writer. `dir` must be empty.
pub fn create(dir: &Path, langs: &[&str]) -> tantivy::Result<(Index, IndexWriter)> {
    // D51: docstore zstd, doc ids sorted by `rank`.
    let settings = IndexSettings {
        docstore_compression: tantivy::store::Compressor::Zstd(tantivy::store::ZstdCompressor::default()),
        sort_by_field: Some(IndexSortByField { field: "rank".into(), order: Order::Desc }),
        ..IndexSettings::default()
    };
    let index = Index::builder().schema(schema(langs)).settings(settings).create_in_dir(dir)?;
    register(&index);
    // 1 GiB in all, split over the indexing threads of tantivy.
    let writer = index.writer(1 << 30)?;
    Ok((index, writer))
}

/// Merges all the segments into one, after the last commit: a query then reads one term dictionary per field.
pub fn merge(index: &Index, writer: IndexWriter) -> tantivy::Result<()> {
    // The background merges change the segments: wait for them, then merge with a new writer.
    writer.wait_merging_threads()?;
    let mut writer: IndexWriter = index.writer(1 << 30)?;
    let ids = index.searchable_segment_ids()?;
    if ids.len() > 1 {
        writer.merge(&ids).wait()?;
    }
    writer.wait_merging_threads()
}

/// Writes one Index in `dir` with the documents of `indexes`, one Index after the other. It gives the number of the first
/// document of each one. Each Index has one segment or less, and all of them have the same schema.
pub fn concat(indexes: &[Index], dir: &Path) -> tantivy::Result<Vec<u32>> {
    let (mut segments, mut first, mut docs) = (Vec::new(), Vec::new(), 0);
    for index in indexes {
        register(index);
        let own = index.searchable_segments()?;
        if own.len() > 1 {
            return Err(tantivy::TantivyError::InvalidArgument("an Index has more than one segment".into()));
        }
        first.push(docs);
        docs += own.iter().map(|s| s.meta().num_docs()).sum::<u32>();
        segments.extend(own);
    }
    // Not in the order of `rank`: a sort mixes the regions, and the files become 30 % larger. The Rescue Index also needs this order.
    let settings = IndexSettings {
        sort_by_field: None,
        ..segments.first().ok_or_else(|| tantivy::TantivyError::InvalidArgument("no document".into()))?.index().settings().clone()
    };
    let all = segments.iter().map(|_| None).collect();
    let merged = tantivy::indexer::merge_filtered_segments(&segments, settings, all, tantivy::directory::MmapDirectory::open(dir)?)?;
    if merged.searchable_segment_metas()?.iter().map(|m| m.max_doc()).sum::<u32>() != docs {
        return Err(tantivy::TantivyError::InternalError("the new Index does not have all the documents".into()));
    }
    Ok(first)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tantivy::collector::TopDocs;
    use tantivy::query::TermQuery;
    use tantivy::{Term, schema::Value};

    fn place(gid: &str, name: &str, street: &str) -> Place {
        let mut p = Place::from_pelias_json(&format!(
            r#"{{"_id":"{gid}","_source":{{"source":"openstreetmap","layer":"{}","source_id":"{}","name":{{"default":"{name}"}},"center_point":{{"lon":4.35,"lat":50.85}}}}}}"#,
            gid.split(':').nth(1).unwrap(),
            gid.split(':').nth(2).unwrap()
        ))
        .unwrap();
        p.address = Some(model::AddressParts { street: vec![street.into()], number: vec!["12a".into()], ..Default::default() });
        p
    }

    /// `vendor/tantivy/PATCH.md`: the blocks of 512 documents have 1, 2, 4, 16 or 256 different lengths.
    #[test]
    fn packed_field_lengths() {
        let mut b = Schema::builder();
        let field = b.add_text_field("t", tantivy::schema::TEXT);
        let index = tantivy::Index::create_in_ram(b.build());
        let mut writer: tantivy::IndexWriter = index.writer_with_num_threads(1, 15_000_000).unwrap();
        let length = |i: usize| i * 7 % [1, 2, 3, 13, 40, 5][i / 512];
        let docs = 5 * 512 + 3;
        for i in 0..docs {
            let mut d = tantivy::TantivyDocument::new();
            d.add_text(field, "a ".repeat(length(i)));
            writer.add_document(d).unwrap();
        }
        writer.commit().unwrap();
        let searcher = index.reader().unwrap().searcher();
        let lengths = searcher.segment_reader(0).get_fieldnorms_reader(field).unwrap();
        assert_eq!(lengths.num_docs() as usize, docs);
        assert!((0..docs).all(|i| lengths.fieldnorm(i as u32) as usize == length(i)));
    }

    /// `vendor/tantivy/PATCH.md`: the other names add 1 to the length.
    #[test]
    fn the_longest_value_gives_the_field_length() {
        let mut b = Schema::builder();
        let field = b.add_text_field("t", tantivy::schema::TEXT);
        let index = tantivy::Index::create_in_ram(b.build());
        let mut writer: tantivy::IndexWriter = index.writer_with_num_threads(1, 15_000_000).unwrap();
        let mut d = tantivy::TantivyDocument::new();
        for v in ["avenue de la liberte", "fraiheetsavenue", "freedom avenue"] {
            d.add_text(field, v);
        }
        writer.add_document(d).unwrap();
        writer.commit().unwrap();
        let searcher = index.reader().unwrap().searcher();
        assert_eq!(searcher.segment_reader(0).get_fieldnorms_reader(field).unwrap().fieldnorm(0), 5);
    }

    #[test]
    fn rank_is_a_total_order() {
        let places = [(u32::MAX, u32::MAX, 5), (9000, 12, 1), (9000, 0, 0), (1, 900, 7), (0, 2_000_000, 2), (0, 1000, 3), (0, 0, 0), (0, 0, 1)];
        let ranks: Vec<u64> = places.iter().map(|p| rank(p.0, p.1, p.2)).collect();
        assert!(ranks.windows(2).all(|w| w[0] > w[1]), "{ranks:?}");
    }

    #[test]
    fn the_documents_of_two_indexes_stay_in_sequence() {
        let dir = tempfile::tempdir().unwrap();
        let part = |name: &str, gids: &[&str]| {
            let folder = dir.path().join(name);
            std::fs::create_dir(&folder).unwrap();
            let (index, mut w) = create(&folder, &["default"]).unwrap();
            for (i, gid) in gids.iter().enumerate() {
                w.add_document(document(&index.schema(), &place(gid, "Café", "Rue Haute"), i as u64)).unwrap();
            }
            w.commit().unwrap();
            merge(&index, w).unwrap();
            index
        };
        let parts = [part("a", &["openstreetmap:venue:1", "openstreetmap:venue:2"]), part("none", &[]), part("b", &["openstreetmap:venue:3"])];
        let out = dir.path().join("all");
        std::fs::create_dir(&out).unwrap();
        assert_eq!(concat(&parts, &out).unwrap(), [0, 2, 2]);
        let all = Index::open_in_dir(&out).unwrap();
        register(&all);
        let gids = |index: &Index| -> Vec<String> {
            let searcher = index.reader().unwrap().searcher();
            let gid = |a| place::stored(&searcher, &index.schema(), a).unwrap()["gid"].as_str().unwrap().to_owned();
            searcher
                .segment_readers()
                .iter()
                .enumerate()
                .flat_map(|(s, r)| (0..r.max_doc()).map(move |d| tantivy::DocAddress::new(s as u32, d)))
                .map(gid)
                .collect()
        };
        assert_eq!(gids(&all), parts.iter().flat_map(gids).collect::<Vec<_>>());
        assert_eq!(all.searchable_segment_ids().unwrap().len(), 1);
    }

    #[test]
    fn index_and_find() {
        let index = Index::create_in_ram(schema(&["default"]));
        register(&index);
        let s = index.schema();
        let mut w: IndexWriter = index.writer(15_000_000).unwrap();
        w.add_document(document(&s, &place("openstreetmap:venue:1", "Grand Café", "Sint-Pieterstraat"), 0)).unwrap();
        w.add_document(document(&s, &place("openstreetmap:venue:2", "Église Saint-Gilles", "St. Paul Street"), 1)).unwrap();
        w.commit().unwrap();
        let searcher = index.reader().unwrap().searcher();
        let find = |field: &str, term: &str| -> Vec<String> {
            let q = TermQuery::new(Term::from_field_text(s.get_field(field).unwrap(), term), IndexRecordOption::Basic);
            let mut gids: Vec<String> = searcher
                .search(&q, &TopDocs::with_limit(10).order_by_score())
                .unwrap()
                .into_iter()
                .map(|(_, a)| {
                    let d: TantivyDocument = searcher.doc(a).unwrap();
                    let doc = d.get_first(s.get_field("doc").unwrap()).unwrap().as_bytes().unwrap().to_vec();
                    stored::decode(&doc)["gid"].as_str().unwrap().to_owned()
                })
                .collect();
            gids.sort();
            gids
        };
        assert_eq!(find("name_default", "caf"), ["openstreetmap:venue:1"]); // edge n-gram + folding
        assert_eq!(find("phrase_default", "eglise"), ["openstreetmap:venue:2"]);
        assert_eq!(find("address_street", "sankt"), ["openstreetmap:venue:2"]); // synonym at index time
        assert_eq!(find("address_number", "12"), ["openstreetmap:venue:1", "openstreetmap:venue:2"]);
        assert_eq!(find("layer", "venue").len(), 2);
    }

    #[test]
    fn function_score_modes() {
        use crate::search::{Combine, Floor, Geo, Global, top};
        let index = Index::create_in_ram(schema(&["default"]));
        register(&index);
        let s = index.schema();
        let mut w: IndexWriter = index.writer(15_000_000).unwrap();
        w.add_document(document(&s, &place("openstreetmap:venue:1", "Grand Café", "Sint-Pieterstraat"), 0)).unwrap();
        w.commit().unwrap();
        let searchers = [index.reader().unwrap().searcher()];
        let q = TermQuery::new(Term::from_field_text(s.get_field("phrase_default").unwrap(), "grand"), IndexRecordOption::WithFreqs);
        let score = |geo: Geo| top(&searchers[0], &q, &geo, 1, &Global::new(&searchers), &Floor::new(1)).unwrap()[0].0;
        let bm25 = score(Geo { population_weight: 2.0, ..Default::default() }) - 3.0 * 2f32.log10();
        // The Place is on the focus point: the decay is 1. Popularity and population are absent: `missing: 1`.
        let focus = |combine| Geo { focus: Some((50.85, 4.35, 3.0)), population_weight: 2.0, combine, ..Default::default() };
        assert!((score(focus(Combine::FocusProduct)) - bm25 * 3.0).abs() < 1e-4);
        assert!((score(focus(Combine::AvgProduct)) - bm25 * (3.0 + 3.0 * 2f32.log10()) / 6.0).abs() < 1e-4);
    }
}
