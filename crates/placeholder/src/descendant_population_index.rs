//! Port of `lib/descendantPopulationIndex.js`: for each WOF id, the highest population
//! among its WOF descendants.

use std::collections::HashMap;
use std::path::Path;

use rusqlite::{Connection, OpenFlags};
use serde_json::{Map, Value};

use crate::js;
use crate::wof;

pub(crate) fn open_readonly(path: &Path) -> rusqlite::Result<Connection> {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
}

pub(crate) fn build(dbs: &[&Path], layers: &[&str]) -> rusqlite::Result<HashMap<i64, i64>> {
    // Pass 1: the population of each record of `layers`.
    let mut id_to_population = HashMap::new();
    for db_path in dbs {
        let db = open_readonly(db_path)?;
        let sql = format!(
            "SELECT geojson.id, geojson.body
             FROM geojson
             JOIN spr ON geojson.id = spr.id
             WHERE geojson.id != 1
               AND geojson.is_alt != 1
               AND spr.is_deprecated = 0
               AND spr.is_superseded = 0
               AND spr.placetype IN ('{}')",
            layers.join("','")
        );
        let mut stmt = db.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let body: String = row.get(1)?;
            let Ok(Value::Object(mut feature)) = serde_json::from_str::<Value>(&body) else {
                continue;
            };
            let Some(Value::Object(properties)) = feature.remove("properties") else {
                continue;
            };
            if let Some(population) = population_of(&properties) {
                id_to_population.insert(id, population);
            }
        }
    }

    // Pass 2: roll each population up to every ancestor, keep the highest.
    let mut descendant_population: HashMap<i64, i64> = HashMap::new();
    for db_path in dbs {
        let db = open_readonly(db_path)?;
        let mut stmt = db.prepare("SELECT id, ancestor_id FROM ancestors")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let Some(&population) = id_to_population.get(&id) else {
                continue;
            };
            let existing = descendant_population.entry(row.get(1)?).or_insert(0);
            if population > *existing {
                *existing = population;
            }
        }
    }
    Ok(descendant_population)
}

/// `parseInt(wof.getPopulation(properties), 10)`, if it is finite and > 0.
fn population_of(properties: &Map<String, Value>) -> Option<i64> {
    wof::get_population(properties).and_then(js::parse_int).filter(|&p| p > 0)
}
