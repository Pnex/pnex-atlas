//! The Admin areas of all the regions, in one SQLite file (D107): the tables of `placeholder`, the polygons, the names of
//! `changeLanguage` and the OSM names. The server reads its pages from the disk, thus the data is not in the memory of the process.

use std::collections::HashMap;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use admin::AdminArea;
use placeholder::Pool;
use placeholder::rusqlite::{self, Connection, OptionalExtension, params};

use crate::osm_names::{self, Area};

const NAMES: &str = "SELECT data FROM names WHERE id = ?1";

type Failure = Box<dyn Error + Send + Sync>;

/// The files of one region, as `geo index` writes them.
pub struct Files {
    pub tokens: PathBuf,
    pub docs: PathBuf,
    pub areas: PathBuf,
    pub names: PathBuf,
    pub osm: PathBuf,
}

const TABLES: &str = "
    CREATE TABLE areas( n INTEGER PRIMARY KEY, id INTEGER UNIQUE, placetype TEXT, abbr TEXT COLLATE NOCASE, data BLOB );
    CREATE INDEX areas_abbr ON areas( abbr ) WHERE abbr IS NOT NULL;
    CREATE TABLE polygons( n INTEGER PRIMARY KEY, rings BLOB );
    CREATE VIRTUAL TABLE shapes USING rtree( n, min_x, max_x, min_y, max_y, +area INTEGER, +layer INTEGER, +place INTEGER );
    CREATE TABLE names( id INTEGER PRIMARY KEY, data BLOB );
    CREATE TABLE osm_names( key TEXT, gid TEXT, indexed INTEGER, population INTEGER, PRIMARY KEY( key, gid, indexed, population ) ) WITHOUT ROWID;";

/// The server writes the file one region after the other. The readers see a region when it is complete.
pub struct Writer {
    file: PathBuf,
    db: Option<Connection>,
}

/// The items of a postcard list, one at a time: the list of a large country is too large for the memory.
fn each<'a, T: serde::Deserialize<'a>>(bytes: &'a [u8], mut f: impl FnMut(T) -> Result<(), Failure>) -> Result<(), Failure> {
    let (count, mut rest) = postcard::take_from_bytes::<u64>(bytes)?;
    for _ in 0..count {
        let (item, next) = postcard::take_from_bytes(rest)?;
        f(item)?;
        rest = next;
    }
    Ok(())
}

fn map(file: &Path) -> std::io::Result<memmap2::Mmap> {
    // SAFETY: only this process writes in the Cache folder, and it does not change a complete file.
    unsafe { memmap2::Mmap::map(&std::fs::File::open(file)?) }
}

impl Writer {
    pub fn new(file: &Path) -> Writer {
        Writer { file: file.into(), db: None }
    }

    pub fn add(&mut self, files: &Files) -> Result<(), Failure> {
        let first = self.db.is_none();
        if first {
            // The tokens of the first region are the start of the file: this is much faster than the inserts.
            std::fs::copy(&files.tokens, &self.file)?;
            let db = Connection::open(&self.file)?;
            // A stop of the machine can damage the file. `finish` makes it safe, and a file with no `.done` is not used.
            db.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = OFF; PRAGMA cache_size = -65536; PRAGMA wal_autocheckpoint = 8192; PRAGMA busy_timeout = 60000")?;
            placeholder::create(&db)?;
            db.execute_batch(TABLES)?;
            self.db = Some(db);
        }
        let db = self.db.as_mut().expect("the database of the first region");
        db.execute("ATTACH ?1 AS region", [files.tokens.to_str().ok_or("the path of the cache is not UTF-8")?])?;
        let tx = db.transaction()?;
        placeholder::add(&tx, "region", &map(&files.docs)?, first)?;
        polygons(&tx, &map(&files.areas)?)?;
        {
            let mut write = tx.prepare("INSERT OR IGNORE INTO names VALUES ( ?1, ?2 )")?;
            each(&map(&files.names)?, |(id, names): (i64, HashMap<String, String>)| {
                write.execute(params![id, postcard::to_allocvec(&names)?])?;
                Ok(())
            })?;
        }
        osm(&tx, &map(&files.osm)?)?;
        tx.commit()?;
        Ok(db.execute_batch("DETACH region")?)
    }

    /// The file is complete: the next start uses it.
    pub fn finish(self) -> Result<(), Failure> {
        let db = self.db.ok_or("no region")?;
        // A reader can still use the old pages: then the file stays with its WAL, which is correct too.
        db.query_row("PRAGMA wal_checkpoint( TRUNCATE )", [], |_| Ok(()))?;
        std::fs::File::open(&self.file)?.sync_all()?;
        Ok(std::fs::write(done(&self.file), "")?)
    }
}

/// Puts a complete file in its last form: one file, with no WAL.
pub fn seal(file: &Path) -> Result<(), Failure> {
    let mode: String = Connection::open(file)?.query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0))?;
    if mode != "delete" {
        return Err(format!("{}: the file still has a WAL", file.display()).into());
    }
    Ok(std::fs::remove_file(done(file))?)
}

pub fn done(file: &Path) -> PathBuf {
    file.with_extension("done")
}

/// The areas that are new, with their polygons in the order of the `rbush` of the region.
fn polygons(db: &Connection, bytes: &[u8]) -> Result<(), Failure> {
    let last = |table: &str| db.query_row(&format!("SELECT ifnull( max(n), 0 ) FROM {table}"), [], |r| r.get::<_, i64>(0));
    let (mut area_n, mut n) = (last("areas")?, last("polygons")?);
    let start = n;
    let mut area = db.prepare("INSERT OR IGNORE INTO areas VALUES ( ?1, ?2, ?3, ?4, ?5 )")?;
    let mut polygon = db.prepare("INSERT INTO polygons VALUES ( ?1, ?2 )")?;
    let mut boxes: Vec<Vec<([f64; 4], i64, i64)>> = vec![Vec::new(); admin::LAYERS.len()];
    each(bytes, |mut a: AdminArea| {
        let polygons = std::mem::take(&mut a.polygons);
        if area.execute(params![area_n + 1, a.id, a.placetype, a.abbr, postcard::to_allocvec(&a)?])? == 0 {
            return Ok(());
        }
        area_n += 1;
        let Some(layer) = admin::LAYERS.iter().position(|l| *l == a.placetype) else { return Ok(()) };
        for p in polygons {
            let Some(bbox) = admin::bbox(&p) else { continue };
            n += 1;
            polygon.execute(params![n, postcard::to_allocvec(&p)?])?;
            boxes[layer].push((bbox, n, area_n));
        }
        Ok(())
    })?;
    let mut shape = db.prepare("INSERT INTO shapes VALUES ( ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8 )")?;
    for (layer, boxes) in boxes.iter().enumerate() {
        for (place, i) in admin::search_order(boxes.iter().map(|b| b.0)).into_iter().enumerate() {
            let ([min_x, min_y, max_x, max_y], n, area) = boxes[i];
            shape.execute(params![n, min_x, max_x, min_y, max_y, area, layer as i64, start + place as i64])?;
        }
    }
    Ok(())
}

/// D77 and D81: the OSM names and the population of the areas. The first region that has an area gives them.
fn osm(db: &Connection, bytes: &[u8]) -> Result<(), Failure> {
    let mut read = db.prepare("SELECT placetype, ifnull( population, 0 ) FROM docs WHERE id = ?1 AND osm = 0")?;
    let mut write = db.prepare("UPDATE docs SET osm = 1, population = ifnull( ?2, population ) WHERE id = ?1")?;
    let mut name = db.prepare("INSERT OR IGNORE INTO osm_names VALUES ( ?1, ?2, ?3, ?4 )")?;
    each(bytes, |(id, (names, population)): (i64, (Vec<String>, u32))| {
        let Some((placetype, indexed)) = read.query_row([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))).optional()? else { return Ok(()) };
        let corrected = Some(i64::from(population)).filter(|p| *p > 0);
        write.execute(params![id, corrected])?;
        placeholder::add_names(db, id, &names)?;
        for n in &names {
            name.execute(params![osm_names::key(n), format!("whosonfirst:{placetype}:{id}"), indexed, corrected.unwrap_or(indexed)])?;
        }
        Ok(())
    })
}

/// An error of the disk gives the response `503`, as a read of the Index: an empty result with `200` can stay in a cache.
pub(crate) fn read_or_fail<T: Default, E: std::fmt::Display>(result: Result<T, E>) -> T {
    result.unwrap_or_else(|e| {
        // One line for each request: after the first failure, all its other reads fail too.
        if !storage::take_failure() {
            eprintln!("read of the areas: {e}");
        }
        storage::set_failure();
        T::default()
    })
}

#[derive(Clone)]
pub struct Areas(Arc<Pool>);

impl Areas {
    pub fn open(file: &Path) -> rusqlite::Result<Areas> {
        Ok(Areas(Arc::new(Pool::open(file)?)))
    }

    /// The pages of the file come from the Object store when a query reads them.
    pub fn remote(file: storage::Cached) -> rusqlite::Result<Areas> {
        crate::vfs::with(file, |connect| {
            Ok(Areas(Arc::new(Pool::remote(connect, |n, f| drop(crate::live::parallel(&(0..n).collect::<Vec<_>>(), |i| f(*i))))?)))
        })
    }

    pub fn placeholder(&self) -> placeholder::Placeholder {
        placeholder::Placeholder::open(self.0.clone())
    }

    fn read<T: Default>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> T {
        read_or_fail(self.0.with(|db| f(db)))
    }

    /// Reads the names of the parents of these Places at the same time: `change_language` and the Rescue Index read them one after
    /// the other.
    pub fn names_ahead<'a>(&self, places: impl Iterator<Item = &'a serde_json::Value>) {
        let parents = places.filter_map(|p| p["parent"].as_object()).flat_map(|p| p.values()).filter_map(|v| v.as_array()).flatten();
        let ids: std::collections::BTreeSet<i64> = parents.filter_map(|r| r["id"].as_str()?.parse().ok()).collect();
        self.0.ahead(NAMES, &ids.into_iter().collect::<Vec<_>>());
    }

    pub fn count(&self) -> i64 {
        self.read(|db| db.query_row("SELECT ifnull( max(n), 0 ) FROM areas", [], |r| r.get(0)))
    }

    /// The placetype and the id of the areas with the abbreviation `abbr`, in any case.
    pub fn with_abbr(&self, abbr: &str) -> Vec<(String, i64)> {
        self.read(|db| {
            db.prepare_cached("SELECT placetype, id FROM areas WHERE abbr = ?1 ORDER BY n")?.query_map([abbr], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
        })
    }

    /// The ids of the countries with one of these codes.
    pub fn countries(&self, codes: &[String]) -> Vec<String> {
        // A dependency has its own code and often no country, for example Puerto Rico (pelias/api#1517).
        codes.iter().flat_map(|c| self.with_abbr(c)).filter(|a| a.0 == "country" || a.0 == "dependency").map(|a| a.1.to_string()).collect()
    }

    /// `admin::AdminIndex::lookup`. The areas have no polygons.
    pub fn lookup(&self, lon: f64, lat: f64, layers: &[&str]) -> Vec<AdminArea> {
        self.read(|db| {
            // The R-tree has the boxes in 32 bits, rounded to the outside: `contains` decides.
            let mut near: Vec<(i64, i64, i64, i64)> = db
                .prepare_cached("SELECT layer, place, n, area FROM shapes WHERE min_x <= ?1 AND max_x >= ?1 AND min_y <= ?2 AND max_y >= ?2")?
                .query_map([lon, lat], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<rusqlite::Result<_>>()?;
            near.sort_unstable();
            let mut rings = db.prepare_cached("SELECT rings FROM polygons WHERE n = ?1")?;
            let area = |column: &str, key: i64| {
                let area = |r: &rusqlite::Row| {
                    postcard::from_bytes::<AdminArea>(r.get_ref(0)?.as_blob()?)
                        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Blob, e.into()))
                };
                db.prepare_cached(&format!("SELECT data FROM areas WHERE {column} = ?1"))?.query_row([key], area).optional()
            };
            admin::lookup(layers, |asked| {
                Ok(match asked {
                    admin::Asked::Layer(layer) => {
                        let mut found = Vec::new();
                        for &(_, _, n, a) in near.iter().filter(|c| c.0 == layer as i64) {
                            let hit =
                                rings.query_row([n], |r| Ok(postcard::from_bytes(r.get_ref(0)?.as_blob()?).is_ok_and(|p| admin::contains(&p, lon, lat))))?;
                            if hit {
                                found.extend(area("n", a)?);
                                break;
                            }
                        }
                        found
                    }
                    admin::Asked::Ids(ids) => ids.iter().map(|id| area("id", *id)).collect::<rusqlite::Result<Vec<_>>>()?.into_iter().flatten().collect(),
                })
            })
        })
    }

    /// The most populated areas with the OSM name `text`, or a name that starts with it (`prefix`).
    pub fn osm_names(&self, text: &str, prefix: bool) -> Vec<Area> {
        let text = osm_names::key(text);
        if text.is_empty() {
            return Vec::new();
        }
        self.read(|db| {
            // No text comes after U+10FFFF. An area can have two names that start with the text: "中泊" and "中泊町".
            db.prepare_cached("SELECT DISTINCT gid, indexed, population FROM osm_names WHERE key >= ?1 AND key <= ?2 ORDER BY population DESC, gid LIMIT ?3")?
                .query_map(params![text, if prefix { format!("{text}\u{10FFFF}") } else { text.clone() }, osm_names::LIMIT as i64], |r| {
                    Ok(Area { gid: r.get(0)?, indexed: r.get(1)?, population: r.get(2)? })
                })?
                .collect()
        })
    }
}

impl index::place::Names for Areas {
    fn names_of(&self, id: i64) -> Option<HashMap<String, String>> {
        self.read(|db| db.prepare_cached(NAMES)?.query_row([id], |r| Ok(postcard::from_bytes(r.get_ref(0)?.as_blob()?).ok())).optional()).flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use index::place::Names;

    fn square(x: f64, size: f64) -> admin::Polygon {
        vec![vec![[x, 0.0], [x + size, 0.0], [x + size, size], [x, size], [x, 0.0]]]
    }

    fn area(id: i64, placetype: &str, abbr: Option<&str>, hierarchy: Vec<i64>, polygons: Vec<admin::Polygon>) -> AdminArea {
        AdminArea {
            id,
            name: format!("n{id}"),
            placetype: placetype.into(),
            abbr: abbr.map(Into::into),
            hierarchy,
            polygons,
            centroid: (None, None),
            bbox: None,
        }
    }

    #[test]
    fn two_regions_in_one_file() {
        let dir = tempfile::tempdir().unwrap();
        let world = area(1, "continent", None, vec![1], vec![square(0.0, 100.0)]);
        let a = vec![
            world.clone(),
            area(2, "country", Some("AAA"), vec![1, 2], vec![square(0.0, 9.0)]),
            area(3, "locality", None, vec![1, 2, 3], vec![square(1.0, 2.0), square(5.0, 2.0)]),
        ];
        let b = vec![
            world,
            area(4, "country", Some("BBB"), vec![1, 4], vec![square(20.0, 9.0)]),
            area(5, "neighbourhood", None, vec![1, 4, 5], vec![square(21.0, 1.0)]),
            area(6, "dependency", Some("CCC"), vec![1, 6], vec![square(40.0, 2.0)]),
        ];
        let file = dir.path().join("all");
        let mut writer = Writer::new(&file);
        let mut open = None;
        for (i, areas) in [&a, &b].into_iter().enumerate() {
            let put = |name: &str, bytes: Vec<u8>| {
                let path = dir.path().join(format!("{name}{i}"));
                std::fs::write(&path, bytes).unwrap();
                path
            };
            let [tokens, docs] = placeholder::Placeholder::build(&[] as &[&Path], &[]).unwrap().save().unwrap();
            let names = HashMap::from([(i as i64, HashMap::from([("fra".to_owned(), format!("nom {i}"))]))]);
            let osm: Vec<(i64, (Vec<String>, u32))> = vec![(99, (vec!["unknown".into()], 5))];
            let files = Files {
                tokens: put("tokens", tokens),
                docs: put("docs", docs),
                areas: put("areas", postcard::to_allocvec(areas).unwrap()),
                names: put("names", postcard::to_allocvec(&names).unwrap()),
                osm: put("osm", postcard::to_allocvec(&osm).unwrap()),
            };
            writer.add(&files).unwrap();
            open.get_or_insert_with(|| Areas::open(&file).unwrap());
        }
        // The connections of the first region see the second one.
        let areas = open.unwrap();
        writer.finish().unwrap();
        assert!(done(&file).exists());
        let memory = admin::AdminIndex::new([a, b[1..].to_vec()].concat());
        for (lon, lat) in [(2.0, 1.0), (6.0, 1.0), (4.0, 1.0), (21.5, 0.5), (25.0, 5.0), (50.0, 50.0), (-1.0, 0.0)] {
            for layers in [admin::LAYERS, &["country"], &["neighbourhood"]] {
                assert_eq!(
                    areas.lookup(lon, lat, layers).iter().map(|a| a.id).collect::<Vec<_>>(),
                    memory.lookup(lon, lat, layers).iter().map(|a| a.id).collect::<Vec<_>>(),
                    "{lon} {lat}"
                );
            }
        }
        assert_eq!((areas.count(), areas.countries(&["bbb".into(), "zzz".into(), "ccc".into()])), (6, vec!["4".to_owned(), "6".to_owned()]));
        assert_eq!((areas.names_of(1).unwrap()["fra"].as_str(), areas.names_of(7)), ("nom 1", None));
        assert!(areas.osm_names("unknown", false).is_empty());
    }

    #[test]
    fn the_osm_names_of_the_areas() {
        let dir = tempfile::tempdir().unwrap();
        let db = Connection::open(dir.path().join("a")).unwrap();
        db.execute_batch(TABLES).unwrap();
        for (name, gid, population) in [("中泊町", "a", 10), ("中泊", "a", 10), ("中野市", "b", 40), ("New Delhi", "c", 5)] {
            db.execute("INSERT INTO osm_names VALUES ( ?1, ?2, 0, ?3 )", params![osm_names::key(name), gid, population]).unwrap();
        }
        let areas = Areas::open(&dir.path().join("a")).unwrap();
        let find = |text: &str, prefix| areas.osm_names(text, prefix).into_iter().map(|a| a.gid).collect::<Vec<_>>();
        assert_eq!(find("中", true), ["b", "a"]);
        assert_eq!(find("中泊", false), ["a"]);
        assert_eq!(find("new  DEL", true), ["c"]);
        assert!(find("new del", false).is_empty() && find("", true).is_empty() && find("野", true).is_empty());
    }
}
