//! Port of Pelias Placeholder (`pelias/placeholder` 77ecc33, MIT) to Rust.
//!
//! `Placeholder::build` imports the WOF SQLite files as `cmd/wof_extract_sqlite.js` and
//! `prototype/wof.js` do. `Placeholder::search` gives the same data as the JSON of
//! `/parser/search`: the same ids in the same order, with the same fields.
//! One module per JS file of `lib/` and `prototype/`. The token index stays in an
//! in-memory SQLite database with the SQL of the JS, so the matches are the same.
//! The MIT notice of the JS is in `LICENSE-pelias-placeholder`.

mod analysis;
mod descendant_population_index;
mod diacritics;
mod doc_store;
mod js;
mod permutations;
mod queries;
mod query;
mod result;
mod search;
mod token_index;
mod tokenize;
mod unicode;
mod wof;

use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

pub use search::{LineageParent, SearchGeom, SearchResult};

use doc_store::DocStore;
use token_index::TokenIndex;

pub type Error = rusqlite::Error;

/// The JSON of a document, then its latitude, longitude and area: `serde_json` can change the last bit of a float.
type SavedDoc = (String, f64, f64, Option<f64>);

/// The two files of `write`.
const TOKENS: &str = "tokens.sqlite3";
const DOCS: &str = "docs.bin";

pub struct Placeholder {
    // shortcut: one SQLite connection, so searches wait for each other; use a pool of connections when the server needs parallel searches.
    index: Mutex<TokenIndex>,
    store: DocStore,
}

impl Placeholder {
    /// Import the WOF SQLite files `dbs` (`whosonfirst-data-*.db`).
    /// `import_place` is `imports.whosonfirst.importPlace` of `pelias.json`: if it is not
    /// empty, only these places, their descendants and their ancestors are imported.
    pub fn build(dbs: &[impl AsRef<Path>], import_place: &[i64]) -> Result<Self, Error> {
        let dbs: Vec<&Path> = dbs.iter().map(AsRef::as_ref).collect();
        let index = TokenIndex::open_in_memory()?;
        let mut store = DocStore::default();
        index.db.execute_batch("BEGIN")?;
        wof::extract(&dbs, import_place, |properties| {
            if let Some(record) = wof::record(&properties) {
                insert(&index, &mut store, record);
            }
        })?;
        index.db.execute_batch("COMMIT")?;
        index.populate()?;
        Ok(Self {
            index: Mutex::new(index),
            store,
        })
    }

    /// No document: `add` gives them. A database of `load` cannot grow to more than 1 GB, and this one has no limit.
    pub fn empty() -> Result<Self, Error> {
        let index = TokenIndex::open_in_memory()?;
        // An error of `add` drops the full index: it needs no way back.
        index.db.execute_batch("PRAGMA journal_mode = OFF")?;
        Ok(Self { index: Mutex::new(index), store: DocStore::default() })
    }

    pub fn copy(&self) -> Result<Self, Error> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        self.with_index(|index| copy_db(&index.db, &mut db))?;
        Ok(Self { index: Mutex::new(TokenIndex { db }), store: DocStore { docs: self.store.docs.clone() } })
    }

    /// Writes the files that `read` reads in the folder `dir`. `save` cannot give more than 2 GB of tokens.
    pub fn write(&self, dir: &Path) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let tokens = dir.join(TOKENS);
        let mut db = rusqlite::Connection::open(&tokens)?;
        db.execute_batch("PRAGMA synchronous = OFF; PRAGMA journal_mode = OFF")?;
        self.with_index(|index| copy_db(&index.db, &mut db))?;
        drop(db);
        std::fs::File::open(&tokens)?.sync_all()?;
        let mut docs = std::fs::File::create(dir.join(DOCS))?;
        docs.write_all(&self.docs())?;
        Ok(docs.sync_all()?)
    }

    pub fn read(dir: &Path) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let docs = std::fs::read(dir.join(DOCS))?;
        let from = rusqlite::Connection::open_with_flags(dir.join(TOKENS), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        std::thread::scope(|s| {
            let store = s.spawn(|| read_docs(&docs));
            let mut db = rusqlite::Connection::open_in_memory()?;
            copy_db(&from, &mut db)?;
            Ok(Self { index: Mutex::new(TokenIndex { db }), store: store.join().expect("the parse of the documents")? })
        })
    }

    /// The bytes that `load` reads: the SQLite database of the tokens, and the documents.
    pub fn save(&self) -> Result<[Vec<u8>; 2], Error> {
        let mut index = self.index.lock().unwrap_or_else(|e| e.into_inner());
        Ok([index.db.serialize(rusqlite::MAIN_DB)?.to_vec(), self.docs()])
    }

    fn docs(&self) -> Vec<u8> {
        let mut docs: Vec<SavedDoc> = self
            .store
            .docs
            .values()
            .map(|d| (serde_json::to_string(d).expect("JSON of a document"), d.geom.lat, d.geom.lon, d.geom.area))
            .collect();
        docs.sort_by(|a, b| a.0.cmp(&b.0));
        postcard::to_allocvec(&docs).expect("postcard of the documents")
    }

    pub fn load(tokens: &[u8], docs: &[u8]) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        db.deserialize_read_exact(rusqlite::MAIN_DB, tokens, tokens.len(), false)?;
        Ok(Self { index: Mutex::new(TokenIndex { db }), store: read_docs(docs)? })
    }

    /// Adds the documents of another `save` that are not here, for example the ones of another country.
    pub fn add(&mut self, tokens: &[u8], docs: &[u8]) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let other = Self::load(tokens, docs)?;
        self.with_index(|index| {
            let theirs = other.index.lock().unwrap_or_else(|e| e.into_inner());
            let tx = index.db.unchecked_transaction()?;
            let new = |id: &i64| !self.store.docs.contains_key(id);
            for (read, write) in [
                ("SELECT id, pid FROM lineage", "INSERT INTO lineage VALUES ( ?1, ?2 )"),
                ("SELECT id, lang, tag, token FROM tokens", "INSERT INTO tokens VALUES ( ?1, ?2, ?3, ?4 )"),
                ("SELECT id, minX, maxX, minY, maxY, minZ, maxZ FROM rtree", "INSERT INTO rtree VALUES ( ?1, ?2, ?3, ?4, ?5, ?6, ?7 )"),
            ] {
                let mut read = theirs.db.prepare(read)?;
                let mut write = tx.prepare(write)?;
                let mut fulltext = tx.prepare("INSERT INTO fulltext( rowid, token ) VALUES ( ?1, REPLACE(?2,' ','_') )")?;
                let columns = read.column_count();
                let mut rows = read.query([])?;
                while let Some(row) = rows.next()? {
                    if !new(&row.get(0)?) {
                        continue;
                    }
                    let values = (0..columns).map(|i| row.get(i)).collect::<Result<Vec<rusqlite::types::Value>, _>>()?;
                    let rowid = write.insert(rusqlite::params_from_iter(&values))?;
                    if columns == 4 {
                        fulltext.execute(rusqlite::params![rowid, values[3]])?;
                    }
                }
            }
            tx.commit()
        })?;
        for (id, doc) in other.store.docs {
            self.store.docs.entry(id).or_insert(doc);
        }
        Ok(())
    }

    /// D77: more names for the search, for example the OSM names. The names of the responses do not change.
    pub fn add_names<'a>(&self, names: impl IntoIterator<Item = (i64, &'a str)>) -> Result<(), Error> {
        self.with_index(|index| {
            let tx = index.db.unchecked_transaction()?;
            let mut known = tx.prepare("SELECT 1 FROM tokens WHERE id = ?1 AND token = ?2")?;
            let mut token = tx.prepare("INSERT INTO tokens ( id, lang, tag, token ) VALUES ( ?1, 'und', 'variant', ?2 )")?;
            let mut fulltext = tx.prepare("INSERT INTO fulltext( rowid, token ) VALUES ( ?1, REPLACE(?2,' ','_') )")?;
            for (id, name) in names.into_iter().filter(|(id, _)| self.store.docs.contains_key(id)) {
                for body in analysis::normalize(name) {
                    if !known.exists(rusqlite::params![id, body])? {
                        fulltext.execute(rusqlite::params![token.insert(rusqlite::params![id, body])?, body])?;
                    }
                }
            }
            drop((known, token, fulltext));
            tx.commit()
        })
    }

    /// D77: the population gives the order of the areas with the same name.
    pub fn set_population(&mut self, id: i64, population: u32) {
        if let Some(d) = self.store.docs.get_mut(&id) {
            d.population = Some(population.into());
        }
    }

    /// The gid and the population of a WOF record.
    pub fn gid(&self, id: i64) -> Option<(String, i64)> {
        self.store.docs.get(&id).map(|d| (format!("whosonfirst:{}:{id}", d.placetype), d.population.unwrap_or(0)))
    }

    /// `/parser/tokenize?text=`: the groups of phrases of `text` that are in the index.
    pub fn tokenize(&self, text: &str) -> Result<Vec<Vec<String>>, Error> {
        self.with_index(|index| index.tokenize(text))
    }

    /// The whole text is one name of an area, in any language.
    pub fn is_name(&self, text: &str) -> bool {
        let words = |s: &str| s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).count();
        self.tokenize(text).is_ok_and(|groups| groups.iter().any(|g| matches!(g.as_slice(), [name] if words(name) == words(text))))
    }

    /// The number of documents.
    pub fn len(&self) -> usize {
        self.store.docs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.store.docs.is_empty()
    }

    /// Write the index and the documents to a SQLite file with the tables of the JS
    /// `store.sqlite3`, to compare the import with the JS one.
    #[doc(hidden)]
    pub fn dump(&self, path: &Path) -> Result<(), Error> {
        self.with_index(|index| {
            index
                .db
                .execute("VACUUM INTO ?1", [path.to_string_lossy()])?;
            let out = rusqlite::Connection::open(path)?;
            out.execute_batch("BEGIN; CREATE TABLE docs( id INTEGER PRIMARY KEY, json TEXT );")?;
            for doc in self.store.docs.values() {
                out.execute(
                    "INSERT INTO docs VALUES (?1, ?2)",
                    rusqlite::params![doc.id, serde_json::to_string(doc).unwrap()],
                )?;
            }
            out.execute_batch("COMMIT")
        })
    }

    fn with_index<T>(&self, f: impl FnOnce(&TokenIndex) -> Result<T, Error>) -> Result<T, Error> {
        f(&self.index.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// `insertWofRecord`: save the document, its tokens and its lineage.
fn insert(index: &TokenIndex, store: &mut DocStore, record: wof::Record) {
    let id = record.doc.id;
    // As the JS, a document that SQLite refuses is not stored, but its tokens are.
    let rank = (record.doc.rank.min, record.doc.rank.max);
    if !store.docs.contains_key(&id)
        && index
            .set_rtree(id, record.doc.geom.bbox.as_deref(), rank)
            .is_ok()
    {
        store.docs.insert(id, record.doc);
    }
    index
        .set_tokens(id, &record.tokens)
        .expect("insert tokens in memory");
    index
        .set_lineage(id, &record.parent_ids)
        .expect("insert lineage in memory");
}

fn copy_db(from: &rusqlite::Connection, to: &mut rusqlite::Connection) -> Result<(), Error> {
    rusqlite::backup::Backup::new(from, to)?.run_to_completion(i32::MAX, std::time::Duration::ZERO, None)
}

fn read_docs(docs: &[u8]) -> Result<DocStore, Box<dyn std::error::Error + Send + Sync>> {
        let mut store = DocStore::default();
        let docs: Vec<(&str, f64, f64, Option<f64>)> = postcard::from_bytes(docs)?;
        let parse = |docs: &[(&str, f64, f64, Option<f64>)]| {
            let doc = |(json, lat, lon, area): &(&str, f64, f64, Option<f64>)| {
                let mut doc: doc_store::Doc = serde_json::from_str(json)?;
                (doc.geom.lat, doc.geom.lon, doc.geom.area) = (*lat, *lon, *area);
                Ok((doc.id, doc))
            };
            docs.iter().map(doc).collect::<Result<Vec<_>, serde_json::Error>>()
        };
        // The JSON of the world has 2 GB.
        let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
        let part = docs.len().div_ceil(cores).max(10_000);
        store.docs.reserve(docs.len());
        std::thread::scope(|s| {
            let parts: Vec<_> = docs.chunks(part).map(|docs| s.spawn(move || parse(docs))).collect();
            parts.into_iter().try_for_each(|p| {
                store.docs.extend(p.join().expect("the parse of the documents")?);
                Ok::<_, serde_json::Error>(())
            })
        })?;
    Ok(store)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn placeholder(records: &[Value]) -> Placeholder {
        let index = TokenIndex::open_in_memory().unwrap();
        let mut store = DocStore::default();
        for r in records {
            insert(
                &index,
                &mut store,
                wof::record(r.as_object().unwrap()).unwrap(),
            );
        }
        index.populate().unwrap();
        Placeholder {
            index: Mutex::new(index),
            store,
        }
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
        let [tokens, docs] = placeholder(&b).save().unwrap();
        let mut two = placeholder(&a);
        two.add(&tokens, &docs).unwrap();
        let one = placeholder(&[a.to_vec(), b[1..].to_vec()].concat());
        for text in ["Arlon", "Esch", "1000 Esch", "Europe", "Esch Europe", "es"] {
            assert_eq!(two.search(text, None).unwrap(), one.search(text, None).unwrap(), "{text}");
        }
        assert_eq!(two.search("1000 Esch Europe", None).unwrap()[0].id, 3);
        assert_eq!(two.len(), 3);

        // The same data from an empty index, from its copy and from its files.
        let mut added = Placeholder::empty().unwrap();
        for p in [placeholder(&a), placeholder(&b)] {
            let [tokens, docs] = p.save().unwrap();
            added.add(&tokens, &docs).unwrap();
        }
        let dir = std::env::temp_dir().join(format!("placeholder-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        added.write(&dir).unwrap();
        let read = Placeholder::read(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        for text in ["Arlon", "Esch", "1000 Esch", "Europe", "Esch Europe", "es"] {
            for p in [&added, &added.copy().unwrap(), &read] {
                assert_eq!(p.search(text, None).unwrap(), one.search(text, None).unwrap(), "{text}");
            }
        }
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
    fn same_search_after_save_and_load() {
        let [tokens, docs] = fixture().save().unwrap();
        let ph = Placeholder::load(&tokens, &docs).unwrap();
        // D77: a new name finds the area, and the known names and the unknown ids add nothing.
        assert!(ph.search("布鲁塞尔市", None).unwrap().is_empty());
        ph.add_names([(4, "布鲁塞尔市"), (4, "Brussels"), (99, "布鲁塞尔市")]).unwrap();
        assert_eq!(ids(&ph.search("布鲁塞尔市", None).unwrap()), [4]);
        assert_eq!(ph.search("布鲁塞尔市", None).unwrap()[0].name, Some(json!("Brussels")));
        assert!(ph.is_name("布鲁塞尔市"));
        search_checks(ph);
        let mut ph = Placeholder::load(&tokens, &docs).unwrap();
        ph.set_population(4, 5_000_000);
        ph.set_population(99, 1);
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
