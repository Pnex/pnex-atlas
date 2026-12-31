//! `helper/TypeMapping.js` with `auto_discover` (`type_mapping_discovery.js`, MIT): the sources and
//! layers come from the counts of the Index, sorted as the Elasticsearch `terms` aggregation.

use std::collections::BTreeMap;

use index::tantivy::query::{BooleanQuery, Occur, Query, TermQuery};
use index::tantivy::schema::IndexRecordOption;
use index::tantivy::{Searcher, Term};

/// One target name and its expansion, in the Pelias key order.
pub type Mapping = Vec<(String, Vec<String>)>;

#[derive(Debug, Default, Clone)]
pub struct TypeMapping {
    pub layers_by_source: Mapping,
    /// `type_mapping.layers`: the layers of all the sources, in source order.
    pub layers: Vec<String>,
    pub source_mapping: Mapping,
    pub layer_mapping: Mapping,
}

/// The `layer_aliases` of `pelias-config` (MIT).
pub const COARSE: [&str; 18] = [
    "continent",
    "empire",
    "country",
    "dependency",
    "macroregion",
    "region",
    "locality",
    "localadmin",
    "macrocounty",
    "county",
    "macrohood",
    "borough",
    "neighbourhood",
    "microhood",
    "disputed",
    "postalcode",
    "ocean",
    "marinearea",
];

impl TypeMapping {
    /// From the count of each (source, layer).
    pub fn from_counts(counts: &BTreeMap<(String, String), u64>) -> TypeMapping {
        // `terms` order: doc count descending, then key ascending.
        fn sort(m: BTreeMap<&str, u64>) -> Vec<(&str, u64)> {
            let mut v: Vec<(&str, u64)> = m.into_iter().collect();
            v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
            v
        }
        let mut by_source: BTreeMap<&str, BTreeMap<&str, u64>> = BTreeMap::new();
        for ((s, l), n) in counts.iter().filter(|(_, n)| **n > 0) {
            by_source.entry(s).or_default().insert(l, *n);
        }
        let totals = sort(by_source.iter().map(|(s, ls)| (*s, ls.values().sum())).collect());
        let layers_by_source: Mapping =
            totals.iter().map(|(s, _)| (s.to_string(), sort(by_source[s].clone()).into_iter().map(|(l, _)| l.to_owned()).collect())).collect();
        let mut layers: Vec<String> = Vec::new();
        for l in layers_by_source.iter().flat_map(|(_, ls)| ls) {
            if !layers.contains(l) {
                layers.push(l.clone());
            }
        }
        let aliases = |a: Mapping, standard: Vec<String>| -> Mapping {
            let mut m = a;
            for t in standard {
                if !m.iter().any(|(k, _)| *k == t) {
                    m.push((t.clone(), vec![t]));
                }
            }
            m
        };
        let source_aliases: Mapping = [("osm", "openstreetmap"), ("oa", "openaddresses"), ("gn", "geonames"), ("wof", "whosonfirst")]
            .iter()
            .map(|(k, v)| (k.to_string(), vec![v.to_string()]))
            .collect();
        let source_mapping = aliases(source_aliases, layers_by_source.iter().map(|(s, _)| s.clone()).collect());
        // The Pelias placetypes that the data does not have are valid too, as with no `auto_discover`: Pelias refuses
        // "layers=-empire" in a region with no empire (pelias/pelias#983).
        let all = layers.iter().cloned().chain(["address", "venue", "street"].into_iter().chain(COARSE).map(str::to_owned));
        let layer_mapping = aliases(vec![("coarse".into(), COARSE.iter().map(|s| s.to_string()).collect())], all.collect());
        TypeMapping { layers_by_source, layers, source_mapping, layer_mapping }
    }

    /// Counts each (source, layer) of the Index of the Partitions.
    pub fn count(searchers: &[(Searcher, index::tantivy::schema::Schema)]) -> index::tantivy::Result<BTreeMap<(String, String), u64>> {
        let mut counts = BTreeMap::new();
        for (searcher, schema) in searchers {
            let (source, layer) = (schema.get_field("source")?, schema.get_field("layer")?);
            let terms = |f| -> index::tantivy::Result<Vec<String>> {
                let mut out = Vec::new();
                for seg in searcher.segment_readers() {
                    let inverted = seg.inverted_index(f)?;
                    let mut stream = inverted.terms().stream()?;
                    while stream.advance() {
                        let t = String::from_utf8_lossy(stream.key()).into_owned();
                        if !out.contains(&t) {
                            out.push(t);
                        }
                    }
                }
                Ok(out)
            };
            for s in terms(source)? {
                for l in terms(layer)? {
                    let q: Vec<(Occur, Box<dyn Query>)> = [(source, &s), (layer, &l)]
                        .into_iter()
                        .map(|(f, v)| (Occur::Must, Box::new(TermQuery::new(Term::from_field_text(f, v), IndexRecordOption::Basic)) as Box<dyn Query>))
                        .collect();
                    *counts.entry((s.clone(), l.clone())).or_insert(0) += searcher.search(&BooleanQuery::new(q), &index::tantivy::collector::Count)? as u64;
                }
            }
        }
        Ok(counts)
    }

    pub fn keys(m: &Mapping) -> Vec<&str> {
        m.iter().map(|(k, _)| k.as_str()).collect()
    }

    pub fn get<'a>(m: &'a Mapping, k: &str) -> Option<&'a Vec<String>> {
        m.iter().find(|(key, _)| key == k).map(|(_, v)| v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oracle_order_on_belgium() {
        let c: BTreeMap<(String, String), u64> = [
            ("openaddresses", "address", 7_988_920),
            ("openstreetmap", "address", 4_216_196),
            ("openstreetmap", "venue", 401_232),
            ("openstreetmap", "street", 143_872),
            ("whosonfirst", "locality", 2_000),
            ("whosonfirst", "localadmin", 600),
            ("whosonfirst", "country", 1),
        ]
        .into_iter()
        .map(|(s, l, n)| ((s.to_owned(), l.to_owned()), n))
        .collect();
        let tm = TypeMapping::from_counts(&c);
        assert_eq!(TypeMapping::keys(&tm.source_mapping), ["osm", "oa", "gn", "wof", "openaddresses", "openstreetmap", "whosonfirst"]);
        assert_eq!(tm.layers, ["address", "venue", "street", "locality", "localadmin", "country"]);
        assert_eq!(TypeMapping::keys(&tm.layer_mapping)[..2], ["coarse", "address"]);
    }
}
