//! Port of `lib/DocStore.js`: the documents, kept as Rust values in memory.
//!
//! The JS keeps each document as JSON in SQLite and decodes it at each search.
//! Only the `rtree` of the documents stays in SQLite (see `TokenIndex::set_rtree`).

use std::collections::HashMap;

use crate::Pool;
use rusqlite::{Connection, OptionalExtension};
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

/// The documents of `Placeholder::build` are in memory. Those of the server stay in the table `docs` of the database.
pub(crate) enum DocStore {
    Memory(HashMap<i64, Doc>),
    Table,
}

/// The columns replace the JSON: it can change the last bit of a float, and D77 corrects the population.
pub(crate) const TABLE: &str =
    "CREATE TABLE docs( id INTEGER PRIMARY KEY, json TEXT, lat REAL, lon REAL, area REAL, placetype TEXT, population INTEGER, osm INTEGER DEFAULT 0 )";

impl DocStore {
    /// `getMany`: the documents that exist, in id order (the order of `id IN (...)` in SQLite).
    pub(crate) fn get_many(&self, db: &Connection, pool: &Pool, ids: impl IntoIterator<Item = i64>) -> rusqlite::Result<Vec<Doc>> {
        let mut ids: Vec<i64> = ids.into_iter().collect();
        ids.sort_unstable();
        ids.dedup();
        let DocStore::Memory(docs) = self else {
            pool.ahead("SELECT json FROM docs WHERE id = ?1", &ids);
            let mut read = db.prepare_cached("SELECT json, lat, lon, area, population FROM docs WHERE id = ?1")?;
            let mut out = Vec::new();
            for id in ids {
                out.extend(
                    read.query_row([id], |r| {
                        let mut doc: Doc = serde_json::from_str(r.get_ref(0)?.as_str()?)
                            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, e.into()))?;
                        (doc.geom.lat, doc.geom.lon, doc.geom.area, doc.population) = (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?);
                        Ok(doc)
                    })
                    .optional()?,
                );
            }
            return Ok(out);
        };
        Ok(ids.iter().filter_map(|id| docs.get(id)).cloned().collect())
    }
}
