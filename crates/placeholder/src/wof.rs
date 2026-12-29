//! Port of `prototype/wof.js` (the import of one WOF record) and of the extract step
//! `cmd/wof_extract_sqlite.js` (which records of the WOF SQLite files go to the import).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::doc_store::{Doc, Geom, Rank};
use crate::{analysis, descendant_population_index, js};

const LOW_POPULATION_THRESHOLD: i64 = 2000;

/// `cmd/placetype.filter`: the placetypes of the extract.
pub(crate) const LAYERS: &[&str] = &[
    "ocean",
    "continent",
    "marinearea",
    "empire",
    "country",
    "dependency",
    "disputed",
    "macroregion",
    "region",
    "macrocounty",
    "county",
    "localadmin",
    "locality",
    "borough",
    "macrohood",
    "neighbourhood",
];

const LANG_PREFS: &[&str] = &["eng", "und"];
const TAG_PREFS: &[&str] = &["preferred", "abbr", "label", "variant", "colloquial"];

/// `config/language/alternatives.js`: ISO 639-2/B to 639-2/T.
const LANGUAGE_ALTERNATIVES: &[(&str, &str)] = &[
    ("tib", "bod"),
    ("cze", "ces"),
    ("wel", "cym"),
    ("ger", "deu"),
    ("gre", "ell"),
    ("baq", "eus"),
    ("per", "fas"),
    ("fre", "fra"),
    ("arm", "hye"),
    ("ice", "isl"),
    ("geo", "kat"),
    ("mac", "mkd"),
    ("mao", "mri"),
    ("may", "msa"),
    ("bur", "mya"),
    ("dut", "nld"),
    ("rum", "ron"),
    ("slo", "slk"),
    ("alb", "sqi"),
    ("chi", "zho"),
];

/// `config/language/blacklist.js`.
// "und" (undetermined) holds wrong names, for example "Lancaster" in Lancashire (pelias/whosonfirst#553).
const LANGUAGE_BLACKLIST: &[&str] = &["und", "unk", "vol"];

const PLACETYPE_RANK: &[&str] = &[
    "venue",
    "address",
    "building",
    "campus",
    "microhood",
    "neighbourhood",
    "macrohood",
    "borough",
    "postalcode",
    "locality",
    "metro area",
    "localadmin",
    "county",
    "macrocounty",
    "region",
    "macroregion",
    "marinearea",
    "disputed",
    "dependency",
    "country",
    "empire",
    "continent",
    "ocean",
    "planet",
];

/// See `lib/descendantPopulationIndex.js`.
const DESCENDANT_POPULATION_PROPERTY: &str = "placeholder:max_descendant_population";

/// The `wof:lang_x_official` of the country of the record. `extract` adds it (D62).
const OFFICIAL_LANGUAGES_PROPERTY: &str = "placeholder:official_languages";

#[derive(Debug, Clone)]
pub(crate) struct Token {
    pub(crate) lang: String,
    pub(crate) tag: &'static str,
    pub(crate) body: String,
}

/// What `insertWofRecord` saves for one record.
pub(crate) struct Record {
    pub(crate) doc: Doc,
    pub(crate) tokens: Vec<Token>,
    pub(crate) parent_ids: Vec<i64>,
}

/// WOF id -> the first id of its `superseded_by`, for the superseded records of all the files.
pub fn successors(dbs: &[impl AsRef<Path>]) -> rusqlite::Result<HashMap<i64, i64>> {
    let mut out = HashMap::new();
    for db in dbs {
        let db = descendant_population_index::open_readonly(db.as_ref())?;
        let mut stmt = db.prepare("SELECT id, CAST(superseded_by AS TEXT) FROM spr WHERE is_superseded = 1")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?)))?;
        for row in rows {
            let (id, by) = row?;
            if let Some(next) = by.and_then(|b| b.split(',').next()?.trim().parse().ok()) {
                out.insert(id, next);
            }
        }
    }
    Ok(out)
}

/// Replaces each superseded id of `wof:hierarchy` and `wof:parent_id` by its current id. WOF keeps old ids in the
/// hierarchies: in Brussels, 98 records have the old locality 101751573, and lose their locality
/// (pelias/wof-admin-lookup#304, pelias/pelias#932).
pub fn current_ids(properties: &mut Map<String, Value>, successors: &HashMap<i64, i64>) {
    let current = |mut id: i64| {
        // A chain of successors is short: the limit stops a loop in the data.
        for _ in 0..8 {
            match successors.get(&id) {
                Some(&next) if next != id => id = next,
                _ => break,
            }
        }
        id
    };
    let fix = |v: &mut Value| {
        if let Some(id) = v.as_i64() {
            *v = json!(current(id));
        }
    };
    if let Some(Value::Array(h)) = properties.get_mut("wof:hierarchy") {
        h.iter_mut().filter_map(Value::as_object_mut).for_each(|o| o.values_mut().for_each(fix));
    }
    if let Some(v) = properties.get_mut("wof:parent_id") {
        fix(v);
    }
}

/// The WOF records of the extract, as `cmd/wof_extract_sqlite.js` streams them, with the
/// descendant population property. `import_place` is `imports.whosonfirst.importPlace`.
// shortcut: the extract also removes the properties that `cmd/jq.filter` does not keep; `wof.js` reads none of them, so this port keeps them all.
pub(crate) fn extract(dbs: &[&Path], import_place: &[i64], mut each: impl FnMut(Map<String, Value>)) -> rusqlite::Result<()> {
    let descendant_population = descendant_population_index::build(dbs, LAYERS)?;
    let official_languages = official_languages(dbs)?;
    let successors = successors(dbs)?;
    let mut sql = format!(
        "SELECT geojson.id, geojson.body
         FROM geojson
         JOIN spr ON geojson.id = spr.id
         WHERE geojson.id != 1
         AND geojson.is_alt != 1
         AND spr.is_deprecated = 0
         AND spr.is_superseded = 0
         AND NOT TRIM( IFNULL(spr.name, '') ) = ''
         AND NOT (
           spr.latitude = 0 AND
           spr.longitude = 0
         )
         AND spr.placetype IN ('{}')",
        LAYERS.join("','")
    );
    if !import_place.is_empty() {
        let ids = import_place.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        sql += &format!(
            " AND spr.id IN (
                SELECT DISTINCT id FROM ancestors WHERE id IN ({ids})
                UNION SELECT DISTINCT id FROM ancestors WHERE ancestor_id IN ({ids})
                UNION SELECT DISTINCT ancestor_id FROM ancestors WHERE id IN ({ids}))"
        );
    }
    for db_path in dbs {
        let db = descendant_population_index::open_readonly(db_path)?;
        let mut stmt = db.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let body: String = row.get(1)?;
            let Ok(Value::Object(mut feature)) = serde_json::from_str::<Value>(&body) else {
                continue;
            };
            let Some(Value::Object(mut properties)) = feature.remove("properties") else {
                continue;
            };
            current_ids(&mut properties, &successors);
            let id = properties.get("wof:id").and_then(js::parse_int);
            if let Some(population) = id.and_then(|id| descendant_population.get(&id)) {
                properties.insert(DESCENDANT_POPULATION_PROPERTY.into(), json!(population));
            }
            let country = properties.get("wof:hierarchy").and_then(|h| h.get(0)?.get("country_id")?.as_i64());
            if let Some(languages) = country.and_then(|c| official_languages.get(&c)) {
                properties.insert(OFFICIAL_LANGUAGES_PROPERTY.into(), languages.clone());
            }
            each(properties);
        }
    }
    Ok(())
}

/// The `wof:lang_x_official` of each country: only the country records have it.
fn official_languages(dbs: &[&Path]) -> rusqlite::Result<HashMap<i64, Value>> {
    let mut out = HashMap::new();
    for db_path in dbs {
        let db = descendant_population_index::open_readonly(db_path)?;
        let mut stmt = db.prepare(
            "SELECT s.id, json_extract(g.body, '$.properties.\"wof:lang_x_official\"')
             FROM spr s JOIN geojson g ON g.id = s.id AND g.is_alt != 1
             WHERE s.placetype = 'country'",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let languages = row.get::<_, Option<String>>(1)?.and_then(|v| serde_json::from_str(&v).ok());
            if let Some(v) = languages {
                out.insert(row.get(0)?, v);
            }
        }
    }
    Ok(out)
}

/// `insertWofRecord` without the writes: `None` if the record is not valid.
// shortcut: `pelias-blacklist-stream` exclusions are not applied; the Oracle has no blacklist file, add them when a Product needs one.
pub(crate) fn record(wof: &Map<String, Value>) -> Option<Record> {
    let id = wof.get("wof:id").and_then(js::parse_int)?;
    if !is_valid_wof_record(id, wof) {
        return None;
    }
    let get = |k: &str| wof.get(k);
    let placetype = js::to_js_string(get("wof:placetype"));

    let population = Some(js::to_integer(get_population(wof))).filter(|&p| p != 0);
    let mut doc = Doc {
        id,
        name: get_default_name(wof).cloned(),
        abbr: get_abbreviation(wof),
        rank: get_rank(&placetype),
        placetype: placetype.clone(),
        population,
        popularity: Some(js::to_integer(get("qs:photo_sum"))).filter(|&p| p != 0),
        lineage: get("wof:hierarchy").cloned(),
        geom: Geom {
            area: Some(js::to_finite(get("geom:area"))).filter(|&a| a != 0.0),
            bbox: valid_bounding_box(get("lbl:bbox")).or_else(|| valid_bounding_box(get("geom:bbox"))),
            lat: js::to_finite(js::or(get("lbl:latitude"), get("geom:latitude"))),
            lon: js::to_finite(js::or(get("lbl:longitude"), get("geom:longitude"))),
        },
        names: Map::new(),
    };

    // (lang, tag, body) before the normalization.
    let mut raw: Vec<(String, &'static str, Option<&Value>)> = Vec::new();

    // The 'empire' placetype gets no tokens, so that search does not find it.
    if placetype != "empire" {
        raw.push(("und".into(), "label", get("wof:label")));
        raw.push(("und".into(), "label", get("wof:name")));
        raw.push(("und".into(), "abbr", js::or(get("wof:shortcode"), get("wof:abbreviation"))));

        if placetype == "country" || placetype == "dependency" {
            let iso = get("iso:country");
            if js::truthy(iso) && iso != Some(&json!("XX")) {
                for k in ["ne:iso_a2", "ne:iso_a3", "iso:country", "wof:country_alpha3"] {
                    raw.push(("und".into(), "abbr", get(k)));
                }
            }
        }

        // D62: a record with no population counts as a small one. Its names in the languages of the country stay
        // in the search, for example "Ixelles" for "Elsene".
        let transliterated = is_likely_transliterated(wof, population);
        let official = get(OFFICIAL_LANGUAGES_PROPERTY).and_then(Value::as_array);
        for (attr, value) in wof {
            let Some((code, tag)) = name_attribute(attr) else {
                continue;
            };
            if transliterated && !official.is_some_and(|l| l.iter().any(|l| l == code)) {
                continue;
            }
            let lang = LANGUAGE_ALTERNATIVES.iter().find(|(b, _)| *b == code).map_or(code, |(_, t)| *t);
            if LANGUAGE_BLACKLIST.contains(&code) {
                continue;
            }
            // Skip the 639-2/B code if the record also has the 639-2/T code.
            if lang != code && js::truthy(wof.get(&format!("name:{lang}_x_{tag}"))) {
                continue;
            }
            // shortcut: only an array is iterated; JS `for in` on a string gives its characters, WOF names are arrays.
            if let Some(names) = value.as_array() {
                for name in names {
                    raw.push((lang.to_string(), tag, Some(name)));
                }
            }
            if tag == "preferred" && !transliterated {
                doc.names.insert(lang.to_string(), value.clone());
            }
        }
    }

    // In the USA, 'wof:label' replaces 'name:eng_x_preferred'.
    if get("iso:country") == Some(&json!("US")) && js::truthy(get("wof:label")) {
        doc.names.insert("eng".into(), json!([get("wof:label")]));
    }

    // --- graph ---
    let mut parent_ids = Vec::new();
    let mut parent_id = None;
    if let Some(v) = get("wof:parent_id") {
        parent_id = js::parse_int(v);
        if let Some(pid) = parent_id.filter(|&p| p != id && p > 0) {
            parent_ids.push(pid);
        }
    }
    if let Some(Value::Array(hierarchy)) = get("wof:hierarchy") {
        for h in hierarchy {
            let Value::Object(h) = h else { continue };
            for v in h.values() {
                let Some(pid) = js::parse_int(v) else {
                    continue;
                };
                if pid == id || pid <= 0 || Some(pid) == parent_id {
                    continue;
                }
                parent_ids.push(pid);
            }
        }
    }
    let mut seen = HashSet::new();
    parent_ids.retain(|p| seen.insert(*p));

    Some(Record { doc, tokens: dedup_tokens(normalize_tokens(raw)), parent_ids })
}

fn name_attribute(attr: &str) -> Option<(&str, &'static str)> {
    let rest = attr.strip_prefix("name:")?;
    let (code, tag) = rest.split_once("_x_")?;
    if code.len() != 3 || !code.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    ["preferred", "colloquial", "variant"].into_iter().find(|t| *t == tag).map(|t| (code, t))
}

fn normalize_tokens(raw: Vec<(String, &'static str, Option<&Value>)>) -> Vec<Token> {
    let mut tokens = Vec::new();
    for (lang, tag, body) in raw {
        let Some(Value::String(body)) = body else {
            continue;
        };
        for norm in analysis::normalize(body) {
            tokens.push(Token { lang: lang.clone(), tag, body: norm });
        }
    }
    tokens
}

/// Sort the tokens (eng, und, then the other languages), then keep the first token
/// of each language and body. A body in eng or und hides the same body in other languages.
/// Note: the JS comparator returns +1 for two other languages, so V8 can reorder them.
/// That changes only which tag stays for one language and body; no query reads the tag.
fn dedup_tokens(mut tokens: Vec<Token>) -> Vec<Token> {
    let rank = |t: &Token| {
        let lang = LANG_PREFS.iter().position(|l| *l == t.lang).unwrap_or(LANG_PREFS.len());
        let tag = if lang < LANG_PREFS.len() { TAG_PREFS.iter().position(|g| *g == t.tag).unwrap_or(TAG_PREFS.len()) } else { 0 };
        (lang, tag)
    };
    tokens.sort_by_key(rank);
    let mut seen: HashSet<String> = HashSet::new();
    tokens.retain(|t| {
        if seen.contains(&format!("eng:{}", t.body)) || seen.contains(&format!("und:{}", t.body)) {
            return false;
        }
        seen.insert(format!("{}:{}", t.lang, t.body))
    });
    tokens
}

fn is_valid_wof_record(id: i64, wof: &Map<String, Value>) -> bool {
    if id <= 0 {
        return false;
    }
    let deprecated = js::to_js_string(wof.get("edtf:deprecated"));
    let deprecated = js::js_trim(&deprecated);
    if !deprecated.is_empty() && deprecated != "uuuu" {
        return false;
    }
    if wof.get("wof:superseded_by").and_then(Value::as_array).is_some_and(|a| !a.is_empty()) {
        return false;
    }
    // -1 (undetermined) counts as current.
    if matches!(wof.get("mz:is_current"), Some(v) if v == &json!("0") || v.as_f64() == Some(0.0)) {
        return false;
    }
    let finite = |k: &str| js::is_finite_number(wof.get(k));
    (finite("lbl:latitude") || finite("geom:latitude")) && (finite("lbl:longitude") || finite("geom:longitude"))
}

/// The first truthy population property, `mz:population` first.
pub(crate) fn get_population(wof: &Map<String, Value>) -> Option<&Value> {
    [
        "mz:population",
        "wof:population",
        "wk:population",
        "gn:population",
        "gn:pop",
        "qs:pop",
        "qs:gn_pop",
        "zs:pop10",
        "meso:pop",
        "statoids:population",
        "ne:pop_est",
    ]
    .into_iter()
    .map(|k| wof.get(k))
    .find(|v| js::truthy(*v))
    .flatten()
}

/// Skip the `name:*` fields when they likely come from machine transliteration.
/// See: https://github.com/whosonfirst-data/whosonfirst-data/issues/799
fn is_likely_transliterated(wof: &Map<String, Value>, population_self: Option<i64>) -> bool {
    let obscure_language = wof.contains_key("name:vol_x_preferred");
    let low_population =
        population_self.unwrap_or(0) < LOW_POPULATION_THRESHOLD && js::to_integer(wof.get(DESCENDANT_POPULATION_PROPERTY)) < LOW_POPULATION_THRESHOLD;
    let mega_city = wof.get("wof:megacity").and_then(Value::as_f64) == Some(1.0);
    let capital_city = match wof.get("wof:capital_of") {
        None | Some(Value::Null) => false,
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
        Some(Value::String(s)) => !s.is_empty(),
        // lodash `_.isEmpty` is true for numbers and booleans.
        Some(_) => false,
    };
    obscure_language && low_population && !mega_city && !capital_city
}

fn get_abbreviation(wof: &Map<String, Value>) -> Option<Value> {
    let placetype = wof.get("wof:placetype").and_then(Value::as_str);
    if matches!(placetype, Some("country" | "dependency")) {
        // Natural Earth puts a dependency in its country: Tokelau has `ne:iso_a3` "NZL", and `iso:country` "TK"
        // (pelias/pelias#995). The ISO code of the record comes before Natural Earth.
        let iso = wof.get("iso:country").and_then(Value::as_str).and_then(|c| isocountry::CountryCode::for_alpha2(c).ok()).map(|c| json!(c.alpha3()));
        js::or(wof.get("wof:country_alpha3"), iso.as_ref()).or_else(|| wof.get("ne:iso_a3")).cloned()
    } else {
        js::or(wof.get("wof:shortcode"), wof.get("wof:abbreviation")).filter(|v| js::truthy(Some(v))).cloned()
    }
}

fn get_rank(placetype: &str) -> Rank {
    let rank = PLACETYPE_RANK.iter().position(|p| *p == placetype.to_lowercase().trim()).map_or(-1, |r| r as i64);
    Rank { min: rank, max: rank + 1 }
}

/// The bbox string as it is, if it has 4 numbers and min <= max (`validBoundingBox`).
fn valid_bounding_box(bbox: Option<&Value>) -> Option<String> {
    let bbox = bbox?.as_str()?;
    let floats: Vec<f64> = bbox.split(',').map(js::parse_float).collect::<Option<_>>()?;
    let [x1, y1, x2, y2] = floats[..] else {
        return None;
    };
    (x1 <= x2 && y1 <= y2).then(|| bbox.to_string())
}

/// `getDefaultName` of `pelias-whosonfirst` 9.2.0.
fn get_default_name(wof: &Map<String, Value>) -> Option<&Value> {
    const QUALIFIER_PREFERRED: &[(&str, &str)] =
        &[("US", "county"), ("CA", "county"), ("FR", "county"), ("FR", "region"), ("FR", "macroregion"), ("FR", "macrocounty")];
    let shortname = || js::or(wof.get("wof:label"), wof.get("wof:name"));
    let country = js::or(wof.get("iso:country"), wof.get("wof:country")).and_then(Value::as_str);
    let placetype = wof.get("wof:placetype").and_then(Value::as_str);
    let qualifier_preferred = QUALIFIER_PREFERRED.iter().any(|(c, p)| Some(*c) == country && Some(*p) == placetype);
    if !qualifier_preferred {
        return shortname();
    }
    let mut langs: Vec<String> = wof
        .get("wof:lang_x_official")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).filter(|l| l.chars().count() == 3).map(str::to_lowercase).collect())
        .unwrap_or_default();
    if !langs.iter().any(|l| l == "eng") {
        langs.push("eng".into());
    }
    for lang in langs {
        let longname = wof.get(&format!("label:{lang}_x_preferred_longname")).and_then(Value::as_array).and_then(|a| a.first());
        if js::truthy(longname) {
            return longname;
        }
    }
    if js::truthy(wof.get("qs:a2_alt")) {
        return wof.get("qs:a2_alt");
    }
    shortname()
}

#[cfg(test)]
mod tests {
    use serde_json::{Map, Value, json};
    use std::collections::HashMap;

    #[test]
    fn abbreviation_of_a_dependency() {
        let abbr = |v: Value| super::get_abbreviation(v.as_object().unwrap());
        let tokelau = json!({"wof:placetype": "dependency", "iso:country": "TK", "ne:iso_a3": "NZL"});
        assert_eq!(abbr(tokelau), Some(json!("TKL")));
        assert_eq!(abbr(json!({"wof:placetype": "country", "wof:country_alpha3": "BEL", "iso:country": "BE"})), Some(json!("BEL")));
        assert_eq!(abbr(json!({"wof:placetype": "country", "iso:country": "XX", "ne:iso_a3": "KOS"})), Some(json!("KOS")));
    }

    #[test]
    fn current_ids_follow_the_successors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wof.db");
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE spr (id INTEGER PRIMARY KEY, superseded_by TEXT, is_superseded INTEGER);
             INSERT INTO spr VALUES (1, '2', 1), (2, '3,9', 1), (3, '', 0), (5, '5', 1), (6, NULL, 1);",
        )
        .unwrap();
        let successors = super::successors(&[&path]).unwrap();
        assert_eq!(successors, HashMap::from([(1, 2), (2, 3), (5, 5)]));
        let Value::Object(mut p) = json!({"wof:hierarchy": [{"locality_id": 1, "country_id": 4}, {"region_id": 5}], "wof:parent_id": 2}) else {
            unreachable!()
        };
        super::current_ids(&mut p, &successors);
        let want: Map<String, Value> =
            json!({"wof:hierarchy": [{"locality_id": 3, "country_id": 4}, {"region_id": 5}], "wof:parent_id": 3}).as_object().unwrap().clone();
        assert_eq!(p, want);
    }
}
