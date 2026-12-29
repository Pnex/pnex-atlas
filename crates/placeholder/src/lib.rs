//! Port of Pelias Placeholder (`pelias/placeholder` 77ecc33, MIT) to Rust.
//!
//! `Placeholder::build` imports the WOF SQLite files as `cmd/wof_extract_sqlite.js` and
//! `prototype/wof.js` do. `Placeholder::search` gives the same data as the JSON of
//! `/parser/search`: the same ids in the same order, with the same fields.
//! One module per JS file of `lib/` and `prototype/`. The token index is a SQLite
//! database with the SQL of the JS, so the matches are the same.
//! The MIT notice of the JS is in `LICENSE-pelias-placeholder`.

mod analysis;
mod descendant_population_index;
mod diacritics;
mod doc_store;
mod js;
mod permutations;
mod pool;
mod queries;
mod query;
mod result;
mod search;
mod token_index;
mod tokenize;
mod unicode;
mod wof;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

pub use analysis::PARTIAL_TOKEN_SUFFIX;
pub use pool::Pool;
pub use rusqlite;
pub use search::{LineageParent, SearchGeom, SearchResult};

use doc_store::DocStore;
use token_index::TokenIndex;

pub type Error = rusqlite::Error;

/// The JSON of a document, then its latitude, longitude and area: `serde_json` can change the last bit of a float.
type SavedDoc = (String, f64, f64, Option<f64>);

pub struct Placeholder {
    pool: Arc<Pool>,
    store: DocStore,
}

impl Placeholder {
    /// Import the WOF SQLite files `dbs` (`whosonfirst-data-*.db`).
    /// `import_place` is `imports.whosonfirst.importPlace` of `pelias.json`: if it is not
    /// empty, only these places, their descendants and their ancestors are imported.
    pub fn build(dbs: &[impl AsRef<Path>], import_place: &[i64]) -> Result<Self, Error> {
        let dbs: Vec<&Path> = dbs.iter().map(AsRef::as_ref).collect();
        let db = TokenIndex::open_in_memory()?;
        let mut docs = HashMap::new();
        db.execute_batch("BEGIN")?;
        wof::extract(&dbs, import_place, |properties| {
            if let Some(record) = wof::record(&properties) {
                insert(&TokenIndex { db: &db }, &mut docs, record);
            }
        })?;
        db.execute_batch("COMMIT")?;
        TokenIndex { db: &db }.populate()?;
        Ok(Self { pool: Pool::one(db).into(), store: DocStore::Memory(docs) })
    }

    /// The data of `add`.
    pub fn open(pool: Arc<Pool>) -> Self {
        Self { pool, store: DocStore::Table }
    }

    /// The bytes that `add` reads: the SQLite database of the tokens, and the documents. For the result of `build`.
    pub fn save(&self) -> Result<[Vec<u8>; 2], Error> {
        let tokens = self.pool.with(|db| Ok::<_, Error>(db.serialize(rusqlite::MAIN_DB)?.to_vec()))?;
        let mut docs: Vec<SavedDoc> =
            self.documents().map(|d| (serde_json::to_string(d).expect("JSON of a document"), d.geom.lat, d.geom.lon, d.geom.area)).collect();
        docs.sort_by(|a, b| a.0.cmp(&b.0));
        Ok([tokens, postcard::to_allocvec(&docs).expect("postcard of the documents")])
    }

    fn documents(&self) -> impl Iterator<Item = &doc_store::Doc> {
        let DocStore::Memory(docs) = &self.store else { unreachable!("only `build` makes files") };
        docs.values()
    }

    /// `/parser/tokenize?text=`: the groups of phrases of `text` that are in the index.
    pub fn tokenize(&self, text: &str) -> Result<Vec<Vec<String>>, Error> {
        self.pool.with(|db| TokenIndex { db }.tokenize(text))
    }

    /// The whole text is one name of an area, in any language.
    pub fn is_name(&self, text: &str) -> bool {
        let words = |s: &str| s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).count();
        self.tokenize(text).is_ok_and(|groups| groups.iter().any(|g| matches!(g.as_slice(), [name] if words(name) == words(text))))
    }

    /// The number of documents of `build`.
    #[doc(hidden)]
    pub fn count(&self) -> usize {
        self.documents().count()
    }

    /// Write the index and the documents to a SQLite file with the tables of the JS
    /// `store.sqlite3`, to compare the import with the JS one.
    #[doc(hidden)]
    pub fn dump(&self, path: &Path) -> Result<(), Error> {
        self.pool.with(|db| {
            db
                .execute("VACUUM INTO ?1", [path.to_string_lossy()])?;
            let out = rusqlite::Connection::open(path)?;
            out.execute_batch("BEGIN; CREATE TABLE docs( id INTEGER PRIMARY KEY, json TEXT );")?;
            for doc in self.documents() {
                out.execute(
                    "INSERT INTO docs VALUES (?1, ?2)",
                    rusqlite::params![doc.id, serde_json::to_string(doc).unwrap()],
                )?;
            }
            out.execute_batch("COMMIT")
        })
    }
}

/// `insertWofRecord`: save the document, its tokens and its lineage.
fn insert(index: &TokenIndex, docs: &mut HashMap<i64, doc_store::Doc>, record: wof::Record) {
    let id = record.doc.id;
    // As the JS, a document that SQLite refuses is not stored, but its tokens are.
    let rank = (record.doc.rank.min, record.doc.rank.max);
    if !docs.contains_key(&id)
        && index
            .set_rtree(id, record.doc.geom.bbox.as_deref(), rank)
            .is_ok()
    {
        docs.insert(id, record.doc);
    }
    index
        .set_tokens(id, &record.tokens)
        .expect("insert tokens in memory");
    index
        .set_lineage(id, &record.parent_ids)
        .expect("insert lineage in memory");
}

type Failure = Box<dyn std::error::Error + Send + Sync>;

/// Makes the tables of the documents in a database that has the tables of the tokens.
pub fn create(db: &rusqlite::Connection) -> Result<(), Error> {
    db.execute_batch(doc_store::TABLE)
}

/// Adds the files of a `save` to the database `db` of `create`, for example those of another country. A document that is
/// already there does not change. `first`: `db` is a copy of the file `tokens`. The caller makes the transaction.
pub fn add(db: &rusqlite::Connection, other: &str, docs: &[u8], first: bool) -> Result<(), Failure> {
    if !first {
        let last: i64 = db.query_row("SELECT ifnull( max(rowid), 0 ) FROM tokens", [], |r| r.get(0))?;
        for table in ["lineage", "tokens", "rtree"] {
            db.execute(&format!("INSERT INTO main.{table} SELECT * FROM {other}.{table} AS t WHERE NOT EXISTS ( SELECT 1 FROM docs WHERE docs.id = t.id )"), [])?;
        }
        db.execute("INSERT INTO main.fulltext( rowid, token ) SELECT rowid, REPLACE(token,' ','_') FROM main.tokens WHERE rowid > ?1", [last])?;
    }
    let mut write = db.prepare("INSERT OR IGNORE INTO docs( id, json, lat, lon, area, placetype, population ) VALUES ( ?1, ?2, ?3, ?4, ?5, ?6, ?7 )")?;
    #[derive(serde::Deserialize)]
    struct Columns<'a> {
        id: i64,
        #[serde(borrow)]
        placetype: std::borrow::Cow<'a, str>,
        population: Option<i64>,
    }
    // One document at a time: those of the world have 2 GB.
    let (count, mut rest) = postcard::take_from_bytes::<u64>(docs)?;
    for _ in 0..count {
        let ((json, lat, lon, area), next) = postcard::take_from_bytes::<(&str, f64, f64, Option<f64>)>(rest)?;
        let c: Columns = serde_json::from_str(json)?;
        write.execute(rusqlite::params![c.id, json, lat, lon, area, c.placetype, c.population])?;
        rest = next;
    }
    Ok(())
}

/// D77: more names for the search, for example the OSM names. The names of the responses do not change.
pub fn add_names(db: &rusqlite::Connection, id: i64, names: &[String]) -> Result<(), Error> {
    let mut known = db.prepare_cached("SELECT 1 FROM tokens WHERE id = ?1 AND token = ?2")?;
    let mut token = db.prepare_cached("INSERT INTO tokens ( id, lang, tag, token ) VALUES ( ?1, 'und', 'variant', ?2 )")?;
    let mut fulltext = db.prepare_cached("INSERT INTO fulltext( rowid, token ) VALUES ( ?1, REPLACE(?2,' ','_') )")?;
    for body in names.iter().flat_map(|n| analysis::normalize(n)) {
        if !known.exists(rusqlite::params![id, body])? {
            fulltext.execute(rusqlite::params![token.insert(rusqlite::params![id, body])?, body])?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn placeholder(records: &[Value]) -> Placeholder {
        let db = TokenIndex::open_in_memory().unwrap();
        let mut docs = HashMap::new();
        for r in records {
            insert(
                &TokenIndex { db: &db },
                &mut docs,
                wof::record(r.as_object().unwrap()).unwrap(),
            );
        }
        TokenIndex { db: &db }.populate().unwrap();
        Placeholder { pool: Pool::one(db).into(), store: DocStore::Memory(docs) }
    }

    /// The database file of the server with the data of `parts`.
    fn on_disk(parts: &[Placeholder]) -> (tempfile::TempDir, rusqlite::Connection, Placeholder) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("all");
        let mut db = None;
        for (i, p) in parts.iter().enumerate() {
            let ([tokens, docs], other) = (p.save().unwrap(), dir.path().join(format!("{i}")));
            std::fs::write(&other, tokens).unwrap();
            if i == 0 {
                std::fs::copy(&other, &file).unwrap();
            }
            let db = db.get_or_insert_with(|| {
                let db = rusqlite::Connection::open(&file).unwrap();
                create(&db).unwrap();
                db
            });
            db.execute("ATTACH ?1 AS other", [other.to_str().unwrap()]).unwrap();
            add(db, "other", &docs, i == 0).unwrap();
            db.execute("DETACH other", []).unwrap();
        }
        let pool = Pool::open(&file).unwrap();
        (dir, db.unwrap(), Placeholder::open(pool.into()))
    }

    fn place(
        id: i64,
        placetype: &str,
        name: &str,
        population: i64,
        hierarchy: Value,
        names: Value,
    ) -> Value {
        let mut p = json!({
            "wof:id": id, "wof:name": name, "wof:placetype": placetype, "mz:population": population,
            "wof:hierarchy": hierarchy, "geom:latitude": 50.8, "geom:longitude": 4.3, "geom:bbox": "4.2,50.7,4.5,50.9",
        });
        p.as_object_mut()
            .unwrap()
            .extend(names.as_object().unwrap().clone());
        p
    }

    #[test]
    fn the_documents_of_two_countries() {
        let world = place(1, "continent", "Europe", 0, json!([{ "continent_id": 1 }]), json!({}));
        let town = |id: i64, name: &str| place(id, "locality", name, 100, json!([{ "continent_id": 1, "locality_id": id }]), json!({}));
        let (a, b) = ([world.clone(), town(2, "Arlon")], [world.clone(), town(3, "1000 Esch")]);
        let (_dir, _db, two) = on_disk(&[placeholder(&a), placeholder(&b)]);
        let one = placeholder(&[a.to_vec(), b[1..].to_vec()].concat());
        for text in ["Arlon", "Esch", "1000 Esch", "Europe", "Esch Europe", "es"] {
            assert_eq!(two.search(text, None).unwrap(), one.search(text, None).unwrap(), "{text}");
            assert_eq!(two.communes_starting_with(text).unwrap(), one.communes_starting_with(text).unwrap(), "{text}");
        }
        assert_eq!(two.search("1000 Esch Europe", None).unwrap()[0].id, 3);
    }

    fn fixture() -> Placeholder {
        let be = json!([{"country_id": 1}]);
        let bxl = json!([{"country_id": 1, "region_id": 2}]);
        placeholder(&[
            place(
                1,
                "country",
                "Belgium",
                11_000_000,
                be,
                json!({"name:fra_x_preferred": ["Belgique"], "wof:country_alpha3": "BEL", "iso:country": "BE"}),
            ),
            place(
                2,
                "region",
                "Brussels",
                1_200_000,
                bxl,
                json!({"name:nld_x_preferred": ["Brussel"], "wof:shortcode": "BU"}),
            ),
            place(
                3,
                "locality",
                "Ixelles",
                80_000,
                json!([{"country_id": 1, "region_id": 2, "locality_id": 3}]),
                json!({"name:nld_x_preferred": ["Elsene"]}),
            ),
            place(
                4,
                "locality",
                "Brussels",
                180_000,
                json!([{"country_id": 1, "region_id": 2, "locality_id": 4}]),
                json!({}),
            ),
        ])
    }

    fn ids(r: &[SearchResult]) -> Vec<i64> {
        r.iter().map(|x| x.id).collect()
    }

    #[test]
    fn search_as_js() {
        search_checks(fixture());
    }

    #[test]
    fn same_search_on_the_disk() {
        let (_dir, db, ph) = on_disk(&[fixture()]);
        // D77: a new name finds the area, and the known names add nothing.
        assert!(ph.search("布鲁塞尔市", None).unwrap().is_empty());
        add_names(&db, 4, &["布鲁塞尔市".into(), "Brussels".into()]).unwrap();
        assert_eq!(ids(&ph.search("布鲁塞尔市", None).unwrap()), [4]);
        assert_eq!(ph.search("布鲁塞尔市", None).unwrap()[0].name, Some(json!("Brussels")));
        assert!(ph.is_name("布鲁塞尔市"));
        search_checks(ph);
        let (_dir, db, ph) = on_disk(&[fixture()]);
        db.execute("UPDATE docs SET population = 5000000 WHERE id = 4", []).unwrap();
        assert_eq!(ids(&ph.search("brussels", None).unwrap()), [4, 2]);
    }

    fn search_checks(ph: Placeholder) {
        // The most populated first.
        assert_eq!(ids(&ph.search("brussels", None).unwrap()), [2, 4]);
        // A child of a matched parent.
        assert_eq!(ids(&ph.search("elsene brussel", None).unwrap()), [3]);
        assert_eq!(ids(&ph.search("ixelles belgium", None).unwrap()), [3]);
        assert_eq!(
            ph.tokenize("Ixelles, Belgique").unwrap(),
            [["ixelles", "belgique"]]
        );
        assert!(ph.search("nowhere", None).unwrap().is_empty());
        assert!(ph.is_name("Ixelles") && !ph.is_name("Ixelles, Belgique") && !ph.is_name("hotel Ixelles") && !ph.is_name(""));

        let r = &ph.search("elsene", Some("NLD")).unwrap()[0];
        assert_eq!(
            (r.name.clone(), r.language_defaulted),
            (Some(json!("Elsene")), false)
        );
        let parents = &r.lineage.as_ref().unwrap()[0];
        assert_eq!(parents["region"].name, Some(json!("Brussel")));
        assert_eq!(parents["country"].abbr, Some(json!("BEL")));
        assert!(parents["country"].language_defaulted);
    }

    #[test]
    fn import_as_js() {
        let r = |v: Value| wof::record(v.as_object().unwrap());
        let base = json!({"wof:id": 5, "wof:placetype": "locality", "geom:latitude": "1", "geom:longitude": 1});
        assert!(r(base.clone()).is_some());
        let with = |k: &str, v: Value| {
            let mut b = base.clone();
            b[k] = v;
            b
        };
        assert!(r(with("mz:is_current", json!("0"))).is_none());
        assert!(r(with("edtf:deprecated", json!("2019-01-01"))).is_none());
        assert!(r(with("edtf:deprecated", json!("uuuu"))).is_some());
        assert!(r(with("wof:superseded_by", json!([9]))).is_none());
        assert!(r(with("geom:latitude", json!("x"))).is_none());
        assert_eq!(
            r(with("geom:bbox", json!("2,2,1,1")))
                .unwrap()
                .doc
                .geom
                .bbox,
            None
        );
        assert_eq!(
            r(with("geom:bbox", json!("1,1,1,1")))
                .unwrap()
                .doc
                .geom
                .bbox
                .as_deref(),
            Some("1,1,1,1")
        );
        assert_eq!(
            r(with("mz:population", json!("999")))
                .unwrap()
                .doc
                .population,
            Some(999)
        );
        // A record with an obscure language and a low population keeps no `name:*` token.
        let rec = r(with("name:vol_x_preferred", json!(["Volapük"]))).unwrap();
        assert!(rec.tokens.is_empty() && rec.doc.names.is_empty());
        // D62: except in the official languages of its country.
        let mut ixelles = with("name:vol_x_preferred", json!(["Volapük"]));
        ixelles["name:fra_x_variant"] = json!(["Ixelles"]);
        ixelles["name:swe_x_variant"] = json!(["Iksel"]);
        ixelles["placeholder:official_languages"] = json!(["nld", "fra"]);
        let rec = r(ixelles).unwrap();
        assert_eq!(rec.tokens.iter().map(|t| t.body.as_str()).collect::<Vec<_>>(), ["ixelles"]);
        // The 639-2/B code becomes the 639-2/T code.
        let rec = r(with("name:dut_x_preferred", json!(["Gent"]))).unwrap();
        assert_eq!(
            (
                rec.tokens[0].lang.as_str(),
                rec.doc.names.contains_key("nld")
            ),
            ("nld", true)
        );
    }
}
