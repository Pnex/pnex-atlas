//! Port of the route `server/routes/search.js` (`/parser/search`).

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;
use serde_json::Value;

use crate::doc_store::{Doc, Geom};
use crate::doc_store::DocStore;
use crate::token_index::TokenIndex;
use crate::{Error, Placeholder};

/// One result of `/parser/search`, with the fields and the JSON form of the JS response.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub id: i64,
    /// The name in the requested language if the document has one, else the default name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub abbr: Option<Value>,
    pub placetype: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub population: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub popularity: Option<i64>,
    /// One map per `wof:hierarchy` entry: parent placetype to parent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lineage: Option<Vec<BTreeMap<String, LineageParent>>>,
    pub geom: SearchGeom,
    pub language_defaulted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SearchGeom {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub area: Option<f64>,
    /// `minx,miny,maxx,maxy`, as written in WOF.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bbox: Option<String>,
    pub lat: f64,
    pub lon: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LineageParent {
    pub id: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub abbr: Option<Value>,
    pub language_defaulted: bool,
}

impl From<&Geom> for SearchGeom {
    fn from(g: &Geom) -> Self {
        Self {
            area: g.area,
            bbox: g.bbox.clone(),
            lat: g.lat,
            lon: g.lon,
        }
    }
}

/// The ids of a `wof:hierarchy` value, as the JS uses them as object keys.
fn hierarchy_id(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.parse().ok().filter(|id: &i64| id.to_string() == *s),
        _ => None,
    }
}

impl Placeholder {
    /// `/parser/search?text=&lang=`: the documents that match `text`, the most populated first.
    /// `lang` is used only if it has 3 characters, as in the JS.
    pub fn search(&self, text: &str, lang: Option<&str>) -> Result<Vec<SearchResult>, Error> {
        self.pool.with(|db| self.search_in(db, text, lang))
    }

    /// `/parser/query?text=`: the ids that match `text`, in ascending order.
    pub fn query(&self, text: &str) -> Result<Vec<i64>, Error> {
        self.pool.with(|db| Ok(TokenIndex { db }.query(text)?.ids.into_iter().collect()))
    }

    /// `/parser/findbyid?ids=&lang=`: the documents with these ids, in id order. A document with names in `lang` keeps only
    /// these names.
    pub fn find_by_id(&self, ids: &[i64], lang: Option<&str>) -> Result<Vec<(i64, Value)>, Error> {
        let lang = lang.filter(|l| l.encode_utf16().count() == 3).map(str::to_lowercase);
        let docs = self.pool.with(|db| Ok::<_, Error>(self.store.get_many(db, &self.pool, ids.iter().copied())?))?;
        Ok(docs
            .into_iter()
            .map(|mut d| {
                if let Some((l, names)) = lang.as_ref().and_then(|l| Some((l.clone(), d.names.get(l).filter(|n| n.is_array())?.clone()))) {
                    d.names = serde_json::Map::from_iter([(l, names)]);
                }
                (d.id, serde_json::to_value(&d).expect("JSON of a document"))
            })
            .collect())
    }

    /// The rows of one name are in the full table: "San José" is the name of hundreds of areas, and `query` waited 15 s for their
    /// rows, one after the other. Then the rows of their parents, if the text has two names or more.
    fn names_ahead(&self, db: &rusqlite::Connection, text: &str) -> Result<(), Error> {
        if !self.pool.is_remote() {
            return Ok(());
        }
        let groups = TokenIndex { db }.tokenize(text)?;
        let names: std::collections::BTreeSet<&String> = groups.iter().flatten().collect();
        for name in names {
            let read = |sql: &str| -> rusqlite::Result<Vec<i64>> { db.prepare_cached(sql)?.query_map([name], |r| r.get(0))?.collect() };
            // Before the Week 2027-W03, the index of the names has the `rowid` only, thus each `id` is one more read.
            if !db.prepare_cached("SELECT 1 FROM pragma_index_info( 'tokens_token_idx' ) WHERE name = 'id'")?.exists([])? {
                self.pool.ahead("SELECT id FROM tokens WHERE rowid = ?1", &read("SELECT rowid FROM tokens WHERE token = ?1 LIMIT 5000")?);
            }
            if groups.iter().any(|g| g.len() > 1) {
                let ids = read("SELECT DISTINCT id FROM tokens WHERE token = ?1 ORDER BY id LIMIT 5000")?;
                for sql in [
                    "SELECT count( pid ) FROM lineage WHERE id = ?1",
                    "SELECT count( lang ) FROM tokens INDEXED BY tokens_cover_idx WHERE id = ?1",
                    "SELECT maxZ FROM rtree WHERE id = ?1",
                ] {
                    self.pool.ahead(sql, &ids);
                }
            }
        }
        Ok(())
    }

    fn search_in(&self, db: &rusqlite::Connection, text: &str, lang: Option<&str>) -> Result<Vec<SearchResult>, Error> {
        self.names_ahead(db, text)?;
        let ids = TokenIndex { db }.query(text)?.ids;
        let lang = lang
            .filter(|l| l.encode_utf16().count() == 3)
            .map(str::to_lowercase);
        let lang = lang.as_deref();

        let documents = self.store.get_many(db, &self.pool, ids)?;
        if documents.is_empty() {
            return Ok(Vec::new());
        }

        let parent_ids = documents
            .iter()
            .filter_map(|d| d.lineage.as_ref()?.as_array())
            .flatten()
            .filter_map(Value::as_object)
            .flat_map(|l| l.values().filter_map(hierarchy_id));
        let parents = self.store.get_many(db, &self.pool, parent_ids)?;
        let parents: HashMap<i64, &Doc> = parents
            .iter()
            .map(|d| (d.id, d))
            .collect();

        let mut results: Vec<SearchResult> = documents
            .iter()
            .map(|d| map_result(d, &parents, lang))
            .collect();
        // Stable sort, as V8: the highest population first, then the largest area.
        results.sort_by(|a, b| {
            let key = |r: &SearchResult| (r.population.unwrap_or(0), r.geom.area.unwrap_or(0.0));
            let (ka, kb) = (key(a), key(b));
            kb.0.cmp(&ka.0)
                .then(kb.1.partial_cmp(&ka.1).unwrap_or(std::cmp::Ordering::Equal))
        });
        Ok(results)
    }
}

impl Placeholder {
    /// The points (`lat`, `lon`) of the communes with a name that starts with `text`, in any language, the most
    /// populated first.
    pub fn communes_starting_with(&self, text: &str) -> Result<Vec<(f64, f64)>, Error> {
        const LAYERS: [&str; 4] = ["neighbourhood", "borough", "locality", "localadmin"]; // The communes of Brussels are `neighbourhood` records.
        self.pool.with(|db| {
            let mut ids = Vec::new();
            for t in crate::analysis::normalize(text) {
                ids.extend(TokenIndex { db }.starting_with(&t)?);
            }
            ids.sort_unstable();
            ids.dedup();
            let mut found: Vec<(i64, f64, f64)> = Vec::new();
            match &self.store {
                DocStore::Memory(docs) => found.extend(
                    ids.iter().filter_map(|id| docs.get(id)).filter(|d| LAYERS.contains(&d.placetype.as_str())).map(|d| (d.population.unwrap_or(0), d.geom.lat, d.geom.lon)),
                ),
                // The columns only: the JSON of thousands of documents is slow to read.
                DocStore::Table => {
                    let mut read = db.prepare_cached("SELECT ifnull( population, 0 ), lat, lon, placetype FROM docs WHERE id = ?1")?;
                    for id in ids {
                        let mut rows = read.query([id])?;
                        if let Some(r) = rows.next()?.filter(|r| r.get_ref(3).is_ok_and(|p| p.as_str().is_ok_and(|p| LAYERS.contains(&p)))) {
                            found.push((r.get(0)?, r.get(1)?, r.get(2)?));
                        }
                    }
                }
            }
            found.sort_by_key(|f| std::cmp::Reverse(f.0));
            Ok(found.into_iter().map(|f| (f.1, f.2)).collect())
        })
    }
}

fn map_result(doc: &Doc, parents: &HashMap<i64, &Doc>, lang: Option<&str>) -> SearchResult {
    let (name, language_defaulted) = match doc.name_in(lang) {
        Some(name) => (Some(name.clone()), false),
        None => (doc.name.clone(), true),
    };
    // shortcut: a record without `wof:hierarchy` gives no `lineage`; the JS answers 500 for it, Belgium has none.
    let lineage = doc
        .lineage
        .as_ref()
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .map(|entry| {
                    let mut out = BTreeMap::new();
                    for v in entry.as_object().into_iter().flat_map(|o| o.values()) {
                        let Some(parent) = hierarchy_id(v).and_then(|id| parents.get(&id)) else {
                            continue;
                        };
                        let (name, language_defaulted) = match parent.name_in(lang) {
                            Some(name) => (Some(name.clone()), false),
                            None => (parent.name.clone(), true),
                        };
                        out.insert(
                            parent.placetype.clone(),
                            LineageParent {
                                id: parent.id,
                                name,
                                abbr: parent.abbr.clone(),
                                language_defaulted,
                            },
                        );
                    }
                    out
                })
                .collect()
        });
    SearchResult {
        id: doc.id,
        name,
        abbr: doc.abbr.clone(),
        placetype: doc.placetype.clone(),
        population: doc.population,
        popularity: doc.popularity,
        lineage,
        geom: (&doc.geom).into(),
        language_defaulted,
    }
}
