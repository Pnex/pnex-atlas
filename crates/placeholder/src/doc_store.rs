//! Port of `lib/DocStore.js`: the documents, kept as Rust values in memory.
//!
//! The JS keeps each document as JSON in SQLite and decodes it at each search.
//! Only the `rtree` of the documents stays in SQLite (see `TokenIndex::set_rtree`).

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Rank {
    pub(crate) min: i64,
    pub(crate) max: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Geom {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) area: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) bbox: Option<String>,
    pub(crate) lat: f64,
    pub(crate) lon: f64,
}

/// A stored document, with the fields and the JSON form of the JS document.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Doc {
    pub(crate) id: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) abbr: Option<Value>,
    pub(crate) placetype: String,
    pub(crate) rank: Rank,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) population: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) popularity: Option<i64>,
    /// `wof:hierarchy` as it is: an array of objects `{<placetype>_id: id}`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) lineage: Option<Value>,
    pub(crate) geom: Geom,
    /// The `preferred` names, by language.
    pub(crate) names: serde_json::Map<String, Value>,
}

impl Doc {
    /// The first preferred name in `lang`, if there is one (`Array.isArray(names[lang]) && length`).
    pub(crate) fn name_in(&self, lang: Option<&str>) -> Option<&Value> {
        self.names.get(lang?)?.as_array()?.first()
    }
}

#[derive(Default)]
pub(crate) struct DocStore {
    pub(crate) docs: HashMap<i64, Doc>,
}

impl DocStore {
    /// `getMany`: the documents that exist, in id order (the order of `id IN (...)` in SQLite).
    pub(crate) fn get_many(&self, ids: impl IntoIterator<Item = i64>) -> Vec<&Doc> {
        let mut ids: Vec<i64> = ids.into_iter().collect();
        ids.sort_unstable();
        ids.dedup();
        ids.iter().filter_map(|id| self.docs.get(id)).collect()
    }
}
