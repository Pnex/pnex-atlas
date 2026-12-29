//! Who's On First SQLite distributions -> Places.
//!
//! Port of `pelias/whosonfirst` (`src/readStream.js`, `src/components/*`, `src/peliasDocGenerators.js`)
//! and of the `pelias/model` post scripts that apply to WOF documents.
//! Difference (D35): two passes, so a parent read after its child is still found.

mod iso639;

use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::path::Path;

use admin::{AdminArea, Polygon};
use geo_types::{Point, Rect, coord};
use model::{Gid, Hierarchy, Layer, LicenseFamily, ParentRef, Place};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Map, Value};

/// The placetypes that Pelias reads, in its order (`src/bundleList.js`), postal codes last.
const PLACETYPES: &[&str] = &[
    "ocean",
    "marinearea",
    "continent",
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
    "postalcode",
];

const POPULATION_FIELDS: &[&str] = &[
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
];

const QUALIFIER_PREFERRED: &[(&str, &str)] =
    &[("US", "county"), ("CA", "county"), ("FR", "county"), ("FR", "region"), ("FR", "macroregion"), ("FR", "macrocounty")];

/// The output of one read: the Places and one line per skipped record.
#[derive(Debug, Default)]
pub struct Output {
    pub places: Vec<Place>,
    pub skipped: Vec<String>,
}

/// One WOF record after the Pelias field extraction (`extractFields.js`).
struct Record {
    id: i64,
    name: Option<String>,
    aliases: Vec<String>,
    langs: Vec<(&'static str, Vec<String>)>,
    /// `wof:lang_x_official`, as ISO 639-1 codes. The countries have it, and some regions.
    official: Vec<&'static str>,
    abbreviation: Option<String>,
    placetype: String,
    lat: Option<f64>,
    lon: Option<f64>,
    bbox: Option<String>,
    population: Option<f64>,
    popularity: Option<f64>,
    hierarchy: Vec<i64>,
    concordances: Map<String, Value>,
}

/// Reads the WOF SQLite files in order. `import_place`: the Pelias `importPlace` WOF ids, empty for all.
pub fn read(dbs: &[impl AsRef<Path>], import_place: &[i64]) -> Result<Output, Box<dyn Error + Send + Sync>> {
    let mut out = Output::default();
    let mut records = Vec::new();
    let successors = placeholder::successors(dbs)?;
    for db in dbs {
        let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        for placetype in PLACETYPES {
            let mut stmt = conn.prepare(&sql(placetype, import_place))?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let id: i64 = row.get(0)?;
                let body: String = row.get(1)?;
                let Ok(Value::Object(mut feature)) = serde_json::from_str::<Value>(&body) else {
                    out.skipped.push(format!("{id}: bad JSON"));
                    continue;
                };
                if let Some(Value::Object(p)) = feature.get_mut("properties") {
                    placeholder::current_ids(p, &successors);
                }
                if let Some(r) = extract(&feature) {
                    records.push(r);
                }
            }
        }
    }

    // Pass 2: the parents are all the admin records, wherever they are in the files.
    let admins: HashMap<i64, &Record> = records.iter().filter(|r| r.placetype != "venue" && r.placetype != "postalcode").map(|r| (r.id, r)).collect();
    for r in &records {
        match to_place(r, &admins) {
            Ok(p) => out.places.push(p),
            Err(e) => out.skipped.push(format!("{}: {e}", r.id)),
        }
    }
    Ok(out)
}

/// Reads the Admin areas with their polygons, as `wof-admin-lookup` `src/pip/readStream.js` does.
pub fn admin_areas(dbs: &[impl AsRef<Path>], import_place: &[i64]) -> Result<Vec<AdminArea>, Box<dyn Error + Send + Sync>> {
    let mut areas = Vec::new();
    let successors = placeholder::successors(dbs)?;
    for placetype in admin::LAYERS {
        for db in dbs {
            let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let mut stmt = conn.prepare(&sql(placetype, import_place))?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let body: String = row.get(1)?;
                if let Ok(Value::Object(mut feature)) = serde_json::from_str::<Value>(&body) {
                    if let Some(Value::Object(p)) = feature.get_mut("properties") {
                        placeholder::current_ids(p, &successors);
                    }
                    areas.extend(admin_area(&feature));
                }
            }
        }
    }
    Ok(areas)
}

fn admin_area(feature: &Map<String, Value>) -> Option<AdminArea> {
    feature.get("id").and_then(Value::as_i64).filter(|&id| id != 0)?;
    let Some(Value::Object(p)) = feature.get("properties") else { return None };
    if !is_active(p) {
        return None;
    }
    let geometry = feature.get("geometry")?;
    let polygons: Vec<Polygon> = match (geometry.get("type")?.as_str()?, geometry.get("coordinates")) {
        ("Polygon", Some(c)) => vec![polygon(c)?],
        ("MultiPolygon", Some(Value::Array(c))) => c.iter().map(polygon).collect::<Option<_>>()?,
        _ => return None,
    };
    let placetype = str_of(p, "wof:placetype").unwrap_or_default().to_owned();
    let first = match p.get("wof:hierarchy") {
        Some(Value::Array(h)) if !h.is_empty() => h[0].as_object(),
        _ => None,
    };
    // filterOutHierarchylessNeighbourhoods.js, filterOutCitylessNeighbourhoods.js
    if placetype == "neighbourhood" && first.is_none_or(|h| !h.contains_key("locality_id") && !h.contains_key("localadmin_id")) {
        return None;
    }
    let id = p.get("wof:id").and_then(Value::as_i64)?;
    let abbr = if matches!(placetype.as_str(), "country" | "dependency") {
        // Quattroshapes and Natural Earth put a dependency in its country: Tokelau has "NZL" (pelias/pelias#995).
        let iso = str_of(p, "iso:country").and_then(|c| isocountry::CountryCode::for_alpha2(c).ok()).map(|c| c.alpha3());
        str_of(p, "wof:country_alpha3").or(iso).or_else(|| ["qs:adm0_a3", "ne:adm0_a3", "wof:shortcode", "wof:abbreviation"].iter().find_map(|k| str_of(p, k)))
    } else {
        str_of(p, "wof:shortcode").or_else(|| str_of(p, "wof:abbreviation"))
    };
    Some(AdminArea {
        id,
        name: default_name(p).unwrap_or_default(),
        abbr: abbr.map(str::to_owned),
        hierarchy: match first {
            Some(h) => h.values().filter_map(Value::as_i64).collect(),
            None => vec![id],
        },
        placetype,
        polygons,
        centroid: (p.get("geom:latitude").and_then(Value::as_f64), p.get("geom:longitude").and_then(Value::as_f64)),
        bbox: str_of(p, "geom:bbox").map(str::to_owned),
    })
}

fn polygon(v: &Value) -> Option<Polygon> {
    v.as_array()?.iter().map(|ring| ring.as_array()?.iter().map(|pt| Some([pt.get(0)?.as_f64()?, pt.get(1)?.as_f64()?])).collect()).collect()
}

/// The names per language that `placeholder` gives to `changeLanguage` (`prototype/wof.js`, MIT): WOF id ->
/// ISO 639-3 code -> the first `name:<lang>_x_preferred`. In the US, `eng` is `wof:label`.
/// shortcut: `isLikelyTransliterated` uses the own population only, not the population of the descendants; compute it if a name differs.
pub fn names(dbs: &[impl AsRef<Path>], import_place: &[i64]) -> Result<HashMap<i64, HashMap<String, String>>, Box<dyn Error + Send + Sync>> {
    // `config/language/alternatives.js` and `blacklist.js` of `placeholder`.
    const ALTERNATIVES: [(&str, &str); 20] = [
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
    const BLACKLIST: [&str; 2] = ["unk", "vol"];
    let mut out = HashMap::new();
    for db in dbs {
        let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        for placetype in PLACETYPES.iter().filter(|p| !matches!(**p, "postalcode" | "empire")) {
            let mut stmt = conn.prepare(&sql(placetype, import_place))?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let (id, body): (i64, String) = (row.get(0)?, row.get(1)?);
                let Ok(Value::Object(f)) = serde_json::from_str::<Value>(&body) else { continue };
                let Some(Value::Object(p)) = f.get("properties") else { continue };
                let has_point = |a: &str, b: &str| to_finite(p.get(a)).or(to_finite(p.get(b))).is_some();
                if !is_active(p) || !has_point("lbl:latitude", "geom:latitude") || !has_point("lbl:longitude", "geom:longitude") {
                    continue;
                }
                let mut names: HashMap<String, String> = HashMap::new();
                if !transliterated(p) {
                    for key in p.keys() {
                        let Some(code) = key.strip_prefix("name:").and_then(|k| k.strip_suffix("_x_preferred")) else { continue };
                        if code.len() != 3 || !code.bytes().all(|b| b.is_ascii_lowercase()) || BLACKLIST.contains(&code) {
                            continue;
                        }
                        let lang = ALTERNATIVES.iter().find(|(a, _)| *a == code).map_or(code, |(_, b)| b);
                        if lang != code && p.contains_key(&format!("name:{lang}_x_preferred")) {
                            continue;
                        }
                        if let Some(first) = str_array(p, key).into_iter().next() {
                            names.insert(lang.to_owned(), first);
                        }
                    }
                }
                if str_of(p, "iso:country") == Some("US")
                    && let Some(label) = str_of(p, "wof:label")
                {
                    names.insert("eng".into(), label.to_owned());
                }
                if !names.is_empty() {
                    out.insert(id, names);
                }
            }
        }
    }
    Ok(out)
}

/// `isLikelyTransliterated` of `placeholder`, without the descendant population.
fn transliterated(p: &Map<String, Value>) -> bool {
    let population = POPULATION_FIELDS.iter().find_map(|f| truthy_number(p.get(*f))).unwrap_or(0.0);
    let megacity = p.get("wof:megacity").and_then(Value::as_f64) == Some(1.0);
    let capital =
        matches!(p.get("wof:capital_of"), Some(Value::Array(a)) if !a.is_empty()) || matches!(p.get("wof:capital_of"), Some(Value::String(s)) if !s.is_empty());
    p.contains_key("name:vol_x_preferred") && population < 2000.0 && !megacity && !capital
}

/// `isActiveRecord.js`.
fn is_active(p: &Map<String, Value>) -> bool {
    let deprecated = p.get("edtf:deprecated").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty());
    let superseded = matches!(p.get("wof:superseded_by"), Some(Value::Array(a)) if !a.is_empty());
    let not_current = p.get("mz:is_current").and_then(Value::as_f64) == Some(0.0);
    !(deprecated || superseded || not_current)
}

/// The WOF ids of the countries and of the dependencies in the files.
pub fn countries(dbs: &[impl AsRef<Path>]) -> Result<Vec<i64>, Box<dyn Error + Send + Sync>> {
    let mut ids = Vec::new();
    for db in dbs {
        let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let mut stmt =
            conn.prepare("SELECT id FROM spr WHERE placetype IN ('country', 'dependency') AND is_deprecated = 0 AND is_superseded = 0 ORDER BY id")?;
        ids.extend(stmt.query_map([], |r| r.get(0))?.collect::<Result<Vec<i64>, _>>()?);
    }
    Ok(ids)
}

/// `sqliteStream.js` `findGeoJSONByPlacetype(AndWOFId)`.
fn sql(placetype: &str, import_place: &[i64]) -> String {
    let mut sql = format!(
        "SELECT geojson.id, geojson.body FROM geojson JOIN spr ON geojson.id = spr.id
         WHERE geojson.id != 1 AND geojson.is_alt != 1 AND spr.is_deprecated = 0 AND spr.is_superseded = 0
         AND NOT TRIM(IFNULL(spr.name, '')) = '' AND NOT (spr.latitude = 0 AND spr.longitude = 0)
         AND spr.placetype = '{placetype}'"
    );
    if !import_place.is_empty() {
        let ids = import_place.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        sql += &format!(
            " AND spr.id IN (SELECT DISTINCT id FROM ancestors WHERE id IN ({ids})
              UNION SELECT DISTINCT id FROM ancestors WHERE ancestor_id IN ({ids})
              UNION SELECT DISTINCT ancestor_id FROM ancestors WHERE id IN ({ids}))"
        );
    }
    sql
}

fn str_of<'a>(p: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    p.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn str_array(p: &Map<String, Value>, key: &str) -> Vec<String> {
    match p.get(key) {
        Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect(),
        _ => Vec::new(),
    }
}

/// lodash `_.toNumber`, for the values that WOF uses.
fn to_number(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) if s.trim().is_empty() => 0.0,
        Some(Value::String(s)) => s.trim().parse().unwrap_or(f64::NAN),
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        _ => f64::NAN,
    }
}

fn to_finite(v: Option<&Value>) -> Option<f64> {
    Some(to_number(v)).filter(|x| x.is_finite())
}

/// JS truthy number, as in `if (properties['lbl:latitude'])`.
fn truthy_number(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Number(n)) => n.as_f64().filter(|x| *x != 0.0),
        Some(Value::String(s)) if !s.is_empty() => s.trim().parse().ok(),
        _ => None,
    }
}

/// Official languages (3 letters, lowercase) plus `eng`.
fn languages(p: &Map<String, Value>) -> Vec<String> {
    let mut langs: Vec<String> = str_array(p, "wof:lang_x_official").into_iter().filter(|l| l.chars().count() == 3).map(|l| l.to_lowercase()).collect();
    if !langs.iter().any(|l| l == "eng") {
        langs.push("eng".into());
    }
    langs
}

/// `getDefaultName.js`.
fn default_name(p: &Map<String, Value>) -> Option<String> {
    let short = || str_of(p, "wof:label").or_else(|| str_of(p, "wof:name")).map(str::to_owned);
    let country = str_of(p, "iso:country").or_else(|| str_of(p, "wof:country"));
    let placetype = str_of(p, "wof:placetype");
    let qualified = QUALIFIER_PREFERRED.iter().any(|&(c, t)| Some(c) == country && Some(t) == placetype);
    if !qualified {
        return short();
    }
    languages(p)
        .iter()
        .find_map(|l| str_array(p, &format!("label:{l}_x_preferred_longname")).into_iter().next().filter(|s| !s.is_empty()))
        .or_else(|| str_of(p, "qs:a2_alt").map(str::to_owned))
        .or_else(short)
}

fn extract(feature: &Map<String, Value>) -> Option<Record> {
    // recordHasIdAndProperties.js
    let id = feature.get("id").and_then(Value::as_i64).filter(|&id| id != 0)?;
    let Some(Value::Object(p)) = feature.get("properties") else { return None };

    if !is_active(p) {
        return None;
    }

    let name = default_name(p);
    // recordHasName.js
    if name.as_deref().is_none_or(|n| n.trim().is_empty()) {
        return None;
    }

    let langs = languages(p);
    let mut aliases: Vec<String> = Vec::new();
    for l in &langs {
        for f in [format!("name:{l}_x_preferred"), format!("label:{l}_x_preferred_longname"), format!("label:{l}_x_preferred")] {
            for a in str_array(p, &f) {
                if !aliases.contains(&a) {
                    aliases.push(a);
                }
            }
        }
    }

    // A French département is also its number: "71" for Saône-et-Loire, "2A" for Corse-du-Sud (pelias/pelias#949).
    if str_of(p, "wof:placetype") == Some("region")
        && let Some(code) = str_of(p, "unlc:subdivision").and_then(|c| c.strip_prefix("FR-"))
        && (2..=3).contains(&code.len())
        && code.starts_with(|c: char| c.is_ascii_digit())
        && !aliases.iter().any(|a| a == code)
    {
        aliases.push(code.to_owned());
    }

    // getMultiLangNames: keys `(name|label):xxx_x_preferred`, in key order, merged per ISO 639-1 code.
    let mut lang_names: Vec<(&'static str, Vec<String>)> = Vec::new();
    for (key, value) in p {
        let Some((prefix, rest)) = key.split_once(':') else { continue };
        let Some(code) = rest.strip_suffix("_x_preferred") else { continue };
        if !matches!(prefix, "name" | "label") || code.len() != 3 || !code.bytes().all(|b| b.is_ascii_lowercase()) {
            continue;
        }
        let Value::Array(values) = value else { continue };
        // Pelias fault kept for parity (D33): `defaultName.indexOf(name)` is a substring test.
        let names: Vec<String> =
            values.iter().filter_map(Value::as_str).filter(|n| name.as_deref().is_none_or(|d| !d.contains(n))).map(str::to_owned).collect();
        let Some(iso1) = iso639::to_iso1(code) else { continue };
        if names.is_empty() {
            continue;
        }
        match lang_names.iter_mut().find(|(k, _)| *k == iso1) {
            Some((_, list)) => names.into_iter().for_each(|n| {
                if !list.contains(&n) {
                    list.push(n)
                }
            }),
            None => lang_names.push((iso1, names)),
        }
    }

    let placetype = str_of(p, "wof:placetype").unwrap_or_default().to_owned();
    let abbreviation = match placetype.as_str() {
        "country" if str_of(p, "wof:country").is_some() => str_of(p, "wof:country"),
        "dependency" => str_of(p, "wof:shortcode").or_else(|| str_of(p, "wof:abbreviation")).or_else(|| str_of(p, "wof:country")),
        _ => str_of(p, "wof:shortcode").or_else(|| str_of(p, "wof:abbreviation")),
    }
    .map(str::to_owned);

    // getHierarchies: only the first one is used (peliasDocGenerators.js), the values in key order.
    let hierarchy = match p.get("wof:hierarchy") {
        Some(Value::Array(h)) if !h.is_empty() => match &h[0] {
            Value::Object(o) => o.values().filter_map(Value::as_i64).collect(),
            _ => Vec::new(),
        },
        _ if !placetype.is_empty() => vec![id],
        _ => Vec::new(),
    };

    Some(Record {
        id,
        name,
        aliases,
        langs: lang_names,
        official: str_array(p, "wof:lang_x_official").iter().filter_map(|l| iso639::to_iso1(l)).collect(),
        abbreviation,
        // getLat/getLon: `lbl:*` if truthy, else `geom:*`.
        lat: truthy_number(p.get("lbl:latitude")).or_else(|| to_finite(p.get("geom:latitude"))),
        lon: truthy_number(p.get("lbl:longitude")).or_else(|| to_finite(p.get("geom:longitude"))),
        bbox: if p.contains_key("lbl:bbox") { str_of(p, "lbl:bbox") } else { str_of(p, "geom:bbox") }
            .map(|b| feature.get("geometry").and_then(|g| antimeridian_bbox(b, g)).unwrap_or_else(|| b.to_owned())),
        population: POPULATION_FIELDS.iter().map(|f| to_number(p.get(*f))).find(|v| *v >= 0.0),
        popularity: truthy_number(p.get("misc:photo_sum")),
        hierarchy,
        concordances: concordances(p),
        placetype,
    })
}

/// The bbox of a geometry across the antimeridian, as "west,south,east+360,north" (pelias/pelias#916). WOF gives the box
/// from -180 to 180 for the Fiji Islands. `None`: the box is correct.
fn antimeridian_bbox(bbox: &str, geometry: &Value) -> Option<String> {
    let v: Vec<f64> = bbox.split(',').map(|x| x.trim().parse().ok()).collect::<Option<_>>()?;
    let [w, s, e, n] = v[..] else { return None };
    if e - w <= 180.0 {
        return None;
    }
    let mut lons = Vec::new();
    fn walk(v: &Value, lons: &mut Vec<f64>) {
        match v.as_array() {
            Some(a) if a.len() >= 2 && a[0].is_number() => lons.extend(a[0].as_f64()),
            Some(a) => a.iter().for_each(|x| walk(x, lons)),
            None => {}
        }
    }
    walk(geometry.get("coordinates")?, &mut lons);
    lons.sort_by(f64::total_cmp);
    let (first, last) = (*lons.first()?, *lons.last()?);
    // The largest gap between two longitudes is outside the box: across 180 when it is not the gap from the last to the first.
    let (i, gap) = lons.windows(2).enumerate().map(|(i, w)| (i, w[1] - w[0])).max_by(|a, b| a.1.total_cmp(&b.1))?;
    if gap <= first + 360.0 - last {
        return None;
    }
    Some(format!("{},{s},{},{n}", lons[i + 1], lons[i] + 360.0))
}

/// `getConcordances`.
fn concordances(p: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    let valid = |v: &Value| match v {
        Value::String(s) => Some(Value::String(s.trim().to_owned())),
        Value::Number(n) if n.as_i64().is_some_and(|i| i >= 1) => Some(v.clone()),
        _ => None,
    };
    if let Some(Value::Object(con)) = p.get("wof:concordances") {
        for (k, v) in con {
            if let Some(v) = valid(v) {
                out.insert(k.trim().to_owned(), v);
            }
        }
    }
    // lodash `_.each(obj, (k, prop))` gives (value, key): the output key is `gn:id`, read from `qs_pg:gn_id`.
    for (key, prop) in [("gn:id", "qs_pg:gn_id"), ("qs:id", "qs_pg:qs_id")] {
        if !out.contains_key(key)
            && let Some(v) = p.get(prop).and_then(valid)
        {
            out.insert(key.to_owned(), v);
        }
    }
    out
}

/// Pelias `setName` / `setNameAlias` on one language. Returns an error where `validate.truthy` throws.
fn set_name(names: &mut BTreeMap<String, Vec<String>>, lang: &str, value: &str, alias: bool) -> Result<(), String> {
    if value.is_empty() {
        return Err(format!("empty name for `{lang}`"));
    }
    let value = model::post::strip_urls(value);
    if value.is_empty() {
        return Ok(());
    }
    let list = names.entry(lang.to_owned()).or_default();
    match (alias, list.is_empty()) {
        (false, false) => list[0] = value,
        _ => list.push(value),
    }
    Ok(())
}

/// `floatify(6)`: round to 6 decimals.
fn round6(v: f64) -> f64 {
    format!("{v:.6}").parse().unwrap_or(v)
}

/// All the letters are Latin letters.
pub(crate) fn is_latin(s: &str) -> bool {
    s.chars().filter(|c| c.is_alphabetic()).all(|c| matches!(c, '\0'..='\u{24f}' | '\u{1e00}'..='\u{1eff}'))
}

fn to_place(r: &Record, admins: &HashMap<i64, &Record>) -> Result<Place, String> {
    let layer: Layer = r.placetype.parse()?;
    let name = r.name.as_deref().unwrap_or_default();

    let mut names = BTreeMap::new();
    set_name(&mut names, "default", name, false)?;
    if layer == Layer::Postalcode {
        let compact: String = name.chars().filter(|c| !c.is_whitespace()).collect();
        if compact != name {
            set_name(&mut names, "default", &compact, true)?;
        }
    } else {
        for a in r.aliases.iter().filter(|a| *a != name) {
            set_name(&mut names, "default", a, true)?;
        }
        for (lang, list) in &r.langs {
            for (i, n) in list.iter().enumerate() {
                set_name(&mut names, lang, n, i > 0)?;
            }
            // D74: the default name of "Αθήνα" is "Athens". The names in another alphabet are aliases, in the languages of the country.
            let official = r.hierarchy.iter().filter_map(|id| admins.get(id)).any(|a| a.official.contains(lang));
            for n in list.iter().filter(|n| official && !is_latin(n)) {
                set_name(&mut names, "default", n, true)?;
            }
        }
    }

    let (lat, lon) = (round6(r.lat.ok_or("no latitude")?), round6(r.lon.ok_or("no longitude")?));
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return Err(format!("invalid centroid {lon},{lat}"));
    }

    let bbox = match &r.bbox {
        Some(s) => {
            let v: Vec<f64> = s.split(',').map(|x| x.trim().parse().unwrap_or(f64::NAN)).collect();
            if v.len() < 4 || v[..4].iter().any(|x| x.is_nan()) {
                return Err(format!("invalid bbox `{s}`"));
            }
            Some(Rect::new(coord! { x: v[0], y: v[1] }, coord! { x: v[2], y: v[3] }))
        }
        None => None,
    };

    let mut parent = Hierarchy::new();
    for pid in &r.hierarchy {
        if let Some(p) = admins.get(pid).filter(|p| p.name.as_deref().is_some_and(|n| !n.is_empty())) {
            add_parent(&mut parent, p);
        }
    }
    if layer == Layer::Postalcode {
        add_parent(&mut parent, r);
    }

    let popularity = r.popularity.map_or(0, |p| p.round() as u32);

    let mut addendum = BTreeMap::new();
    if !r.concordances.is_empty() {
        addendum.insert("concordances".to_owned(), Value::Object(r.concordances.clone()).to_string());
    }

    let mut place = Place {
        gid: Gid { source: "whosonfirst".into(), layer, id: r.id.to_string() },
        name: names,
        address: None,
        center: Point::new(lon, lat),
        bbox,
        parent,
        popularity,
        population: r.population.filter(|p| *p != 0.0).map_or(0, |p| p as u32),
        category: Vec::new(),
        addendum,
        // shortcut: one license for all WOF records; WOF has per-record `wof:license` sources, check before a public Week.
        license: "CC-BY-4.0".into(),
        family: LicenseFamily::Open,
    };
    model::post::apply(&mut place);
    Ok(place)
}

/// `peliasDocGenerators.js` `assignField`: the parent fields and abbreviations per placetype.
fn add_parent(parent: &mut Hierarchy, r: &Record) {
    let name = r.name.clone().unwrap_or_default();
    let abbr = match r.placetype.as_str() {
        "neighbourhood" | "locality" | "borough" | "localadmin" | "county" | "macrocounty" | "macroregion" | "empire" | "continent" | "ocean"
        | "marinearea" => None,
        "postalcode" => Some(name.chars().filter(|c| !c.is_whitespace()).collect::<String>()).filter(|c| *c != name),
        "region" => r.abbreviation.clone(),
        "country" | "dependency" => r.abbreviation.as_deref().and_then(|a| isocountry::CountryCode::for_alpha2(a).ok()).map(|c| c.alpha3().to_owned()),
        _ => return,
    };
    parent.entry(r.placetype.clone()).or_default().push(ParentRef { id: r.id.to_string(), name, abbr, source: None });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feature(props: Value) -> Map<String, Value> {
        let Value::Object(m) = serde_json::json!({ "id": 42, "properties": props }) else { unreachable!() };
        m
    }

    #[test]
    fn inactive_and_nameless_records_are_dropped() {
        for props in [
            serde_json::json!({"wof:name": "X", "edtf:deprecated": "2020"}),
            serde_json::json!({"wof:name": "X", "wof:superseded_by": [1]}),
            serde_json::json!({"wof:name": "X", "mz:is_current": 0}),
            serde_json::json!({"wof:name": "  "}),
        ] {
            assert!(extract(&feature(props)).is_none());
        }
    }

    #[test]
    fn names_in_another_alphabet_are_aliases() {
        let record = |id: i64, placetype: &str, name: &str, more: Value| {
            let mut p = serde_json::json!({ "wof:id": id, "wof:name": name, "wof:placetype": placetype, "geom:latitude": 38.0, "geom:longitude": 23.7,
                "wof:hierarchy": [{ "country_id": 1, "locality_id": 2 }] });
            p.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            extract(&feature(p)).unwrap()
        };
        let country = record(1, "country", "Greece", serde_json::json!({ "wof:lang_x_official": ["ell"] }));
        let town = record(
            2,
            "locality",
            "Athens",
            serde_json::json!({ "name:ell_x_preferred": ["Αθήνα"], "name:rus_x_preferred": ["Афины"], "name:fra_x_preferred": ["Athènes"] }),
        );
        let admins = [(1, &country), (2, &town)].into();
        assert_eq!(to_place(&town, &admins).unwrap().name["default"], ["Athens", "Αθήνα"]);
        assert!(is_latin("Zürich-Höngg 8, Đà Nẵng") && !is_latin("Σπήλι") && !is_latin("दिल्ली"));
    }

    #[test]
    fn bbox_across_the_antimeridian() {
        let fiji = serde_json::json!({ "type": "MultiPolygon", "coordinates": [[[[177.0, -18.0], [179.9, -18.0], [179.9, -16.0], [177.0, -18.0]]],
            [[[-180.0, -17.0], [-178.0, -17.0], [-178.0, -16.0], [-180.0, -17.0]]]] });
        assert_eq!(antimeridian_bbox("-180,-18,180,-16", &fiji).as_deref(), Some("177,-18,182,-16"));
        let wide = serde_json::json!({ "type": "Polygon", "coordinates": [[[-100.0, 0.0], [100.0, 0.0], [0.0, 10.0], [-100.0, 0.0]]] });
        assert_eq!(antimeridian_bbox("-100,0,100,10", &wide), None);
        assert_eq!(antimeridian_bbox("1,1,2,2", &fiji), None);
    }

    #[test]
    fn number_of_a_french_department() {
        let region = |code: &str| {
            let p = serde_json::json!({ "wof:id": 3, "wof:name": "Saône-et-Loire", "wof:placetype": "region", "geom:latitude": 46.6,
                "geom:longitude": 4.5, "unlc:subdivision": code });
            extract(&feature(p)).unwrap().aliases
        };
        assert!(region("FR-71").contains(&"71".to_owned()));
        assert!(region("FR-2A").contains(&"2A".to_owned()));
        assert!(region("FR-971").contains(&"971".to_owned()));
        assert!(!region("FR-ARA").iter().any(|a| a == "ARA"));
        assert!(!region("BE-VBR").iter().any(|a| a == "VBR"));
    }

    #[test]
    fn names_aliases_and_language_trimming() {
        let r = extract(&feature(serde_json::json!({
            "wof:name": "Brussels", "wof:placetype": "locality", "geom:latitude": 50.8, "geom:longitude": 4.3,
            "wof:lang_x_official": ["fre", "dut"],
            "name:fre_x_preferred": ["Bruxelles"], "name:dut_x_preferred": ["Brussel"],
            "name:eng_x_preferred": ["Brussels"], "name:ger_x_preferred": ["Brüssel", "B.russel"],
        })))
        .unwrap();
        let p = to_place(&r, &HashMap::new()).unwrap();
        assert_eq!(p.name["default"], ["Brussels", "Bruxelles", "Brussel"]);
        // fr and nl names are in default: trimmed. en is a substring of the default name: dropped (Pelias fault).
        assert_eq!(p.name.keys().collect::<Vec<_>>(), ["de", "default"]);
        assert_eq!(p.name["de"], ["Brüssel", "B.russel"]);
        // self reference through the synthesized hierarchy is resolved only through `admins`
        assert!(p.parent.is_empty());
    }

    #[test]
    fn postalcode_alias_parent_and_min_popularity() {
        let r = extract(&feature(serde_json::json!({
            "wof:name": "1000 AB", "wof:placetype": "postalcode", "geom:latitude": 50.8, "geom:longitude": 4.3,
        })))
        .unwrap();
        let p = to_place(&r, &HashMap::new()).unwrap();
        assert_eq!(p.name["default"], ["1000 AB", "1000AB"]);
        assert_eq!(p.parent["postalcode"][0].abbr.as_deref(), Some("1000AB"));
        assert_eq!(p.popularity, 9000);
    }

    #[test]
    fn country_abbreviation_is_iso3_and_centroid_rounded() {
        let r = extract(&feature(serde_json::json!({
            "wof:name": "Belgium", "wof:placetype": "country", "wof:country": "BE",
            "lbl:latitude": 50.64111123, "lbl:longitude": 4.6681149, "geom:latitude": 1, "geom:longitude": 1,
        })))
        .unwrap();
        let admins = HashMap::from([(42, &r)]);
        let p = to_place(&r, &admins).unwrap();
        assert_eq!(p.parent["country"][0].abbr.as_deref(), Some("BEL"));
        assert_eq!((p.center.x(), p.center.y()), (4.668115, 50.641111));
    }

    #[test]
    fn concordances_take_qs_pg_fallbacks() {
        let c = concordances(
            feature(serde_json::json!({
                "wof:concordances": {"gn:id": 5, "wd:id": " Q1 ", "bad": 0}, "qs_pg:gn_id": 9, "qs_pg:qs_id": 7,
            }))["properties"]
                .as_object()
                .unwrap(),
        );
        assert_eq!(Value::Object(c), serde_json::json!({"gn:id": 5, "wd:id": "Q1", "qs:id": 7}));
    }
}
