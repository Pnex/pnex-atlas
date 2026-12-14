//! OpenAddresses GeoJSON lines -> address Places.
//!
//! Port of `pelias/openaddresses` (`lib/streams/recordStream.js`, `contentHashStream.js`,
//! `isValidCsvRecord.js`, `lib/cleanup.js`, `documentStream.js`, `isUSorCAHouseNumberZero.js`).
//! Not ported: the CSV format, the AU/NZ unit splitting and the AU G-NAF concordance.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use admin::AdminIndex;
use geo_types::Point;
use md5::{Digest, Md5};
use model::{AddressParts, Gid, Layer, LicenseFamily, Place};
use serde_json::Value;

/// The layers that the OA importer loads in the Admin lookup (`import.js`).
pub const ADMIN_LAYERS: &[&str] = &[
    "neighbourhood", "borough", "locality", "localadmin", "county", "macrocounty", "region", "macroregion",
    "dependency", "country", "empire", "continent",
];

/// Counts of one file.
#[derive(Debug, Default, Clone, Copy)]
pub struct Stats {
    pub lines: u64,
    pub places: u64,
    pub invalid: u64,
    pub bad: u64,
    /// Places dropped because a later Place has the same Gid.
    pub duplicates: u64,
}

/// One OA row, the GeoJSON properties that Pelias reads.
struct Row {
    lon: Value,
    lat: Value,
    number: Value,
    street: Value,
    unit: Value,
    postcode: Value,
    city: Value,
}

/// `getIdPrefix`: the path of the file under `dir`, without extension.
pub fn id_prefix(file: &Path, dir: &Path) -> String {
    let rel = file.strip_prefix(dir).unwrap_or(file).to_string_lossy();
    let rel = rel.strip_suffix(".gz").unwrap_or(&rel);
    let rel = rel.strip_suffix(".geojson").or_else(|| rel.strip_suffix(".csv")).unwrap_or(rel);
    rel.trim_matches('/').to_owned()
}

/// Reads one GeoJSON lines file and gives each valid address Place to `emit`.
pub fn read_file(
    file: &Path,
    dir: &Path,
    admin: &AdminIndex,
    mut emit: impl FnMut(Place) + Send,
) -> std::io::Result<Stats> {
    let prefix = id_prefix(file, dir);
    let mut stats = Stats::default();
    let mut error = None;
    // `None`: not a Point feature. `Some(Err(()))`: not valid. `Some(Ok(..))`: the `to_place` result.
    let parse = |line: std::io::Result<String>| -> std::io::Result<Option<Result<Option<Option<Place>>, ()>>> {
        let line = line?;
        let Some(row) = parse_row(&line) else { return Ok(None) };
        if !is_valid(&row) {
            return Ok(Some(Err(())));
        }
        Ok(Some(Ok(to_place(&row, &prefix, admin))))
    };
    crate::par::ordered(BufReader::new(File::open(file)?).lines(), parse, |r| {
        if error.is_some() {
            return;
        }
        let r = match r {
            Ok(r) => r,
            Err(e) => return error = Some(e),
        };
        stats.lines += 1;
        match r {
            None => {}
            Some(Err(())) => stats.invalid += 1,
            Some(Ok(Some(Some(p)))) => {
                stats.places += 1;
                emit(p);
            }
            Some(Ok(Some(None))) => {} // isUSorCAHouseNumberZero
            Some(Ok(None)) => stats.bad += 1,
        }
    });
    match error {
        Some(e) => Err(e),
        None => Ok(stats),
    }
}

/// Reads the files in order and keeps the last Place of each Gid, as Elasticsearch does.
/// A first pass without Admin lookup counts the Gids. The second pass skips all but the last.
/// The US/CA filter of the house number 0 does not change that: all the rows of a Gid have the same number and point.
pub fn read_files(files: &[&Path], dir: &Path, admin: &AdminIndex, mut emit: impl FnMut(Place) + Send) -> std::io::Result<Stats> {
    let key = |p: &Place| u128::from_le_bytes(Md5::digest(p.gid.to_string().as_bytes()).into());
    let mut seen: HashMap<u128, u32> = HashMap::new();
    for f in files {
        let prefix = id_prefix(f, dir);
        let gid = |line: std::io::Result<String>| -> std::io::Result<Option<u128>> {
            let line = line?;
            let Some(row) = parse_row(&line).filter(is_valid) else { return Ok(None) };
            let key = |id: &str| u128::from_le_bytes(Md5::digest(format!("openaddresses:address:{id}").as_bytes()).into());
            Ok(check(&row, &prefix).map(|c| key(&c.id)))
        };
        let mut error = None;
        crate::par::ordered(BufReader::new(File::open(f)?).lines(), gid, |r| match r {
            Ok(Some(k)) => *seen.entry(k).or_default() += 1,
            Ok(None) => {}
            Err(e) => error = error.take().or(Some(e)),
        });
        if let Some(e) = error {
            return Err(e);
        }
    }
    let mut total = Stats::default();
    for f in files {
        let s = read_file(f, dir, admin, |p| {
            let left = seen.get_mut(&key(&p)).expect("counted in the first pass");
            *left -= 1;
            if *left == 0 {
                emit(p);
            } else {
                total.duplicates += 1;
            }
        })?;
        total.lines += s.lines;
        total.places += s.places;
        total.invalid += s.invalid;
        total.bad += s.bad;
    }
    Ok(total)
}

/// `geojsonStream`: only `Point` features.
fn parse_row(line: &str) -> Option<Row> {
    // Only the fields that the importer reads: the other properties are skipped, not built.
    #[derive(serde::Deserialize)]
    struct Feature {
        geometry: Option<Geometry>,
        properties: Option<Props>,
    }
    #[derive(serde::Deserialize)]
    struct Geometry {
        #[serde(rename = "type", default)]
        kind: Value,
        #[serde(default)]
        coordinates: Value,
    }
    #[derive(serde::Deserialize, Default)]
    #[serde(default)]
    struct Props {
        number: Value,
        street: Value,
        unit: Value,
        postcode: Value,
        city: Value,
    }
    let f: Feature = serde_json::from_str(line).ok()?;
    let g = f.geometry?;
    if g.kind.as_str()? != "Point" {
        return None;
    }
    let at = |i: usize| g.coordinates.get(i).cloned().unwrap_or(Value::Null);
    let p = f.properties.unwrap_or_default();
    Some(Row { lon: at(0), lat: at(1), number: p.number, street: p.street, unit: p.unit, postcode: p.postcode, city: p.city })
}

/// JS `String(v)` for the values of OA rows; `None` for `undefined`/`null`.
fn js_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(match n.as_i64() {
            Some(i) => i.to_string(),
            None => n.to_string(),
        }),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// JS `parseFloat` (prefix parse).
fn parse_float(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => {
            let s = s.trim_start();
            let end = s
                .char_indices()
                .take_while(|&(i, c)| c.is_ascii_digit() || c == '.' || ((c == '-' || c == '+') && i == 0) || c == 'e' || c == 'E')
                .map(|(i, c)| i + c.len_utf8())
                .last()
                .unwrap_or(0);
            (1..=end).rev().find_map(|e| s[..e].parse().ok()).unwrap_or(f64::NAN)
        }
        _ => f64::NAN,
    }
}

/// `contentHashStream.js`: md5 of the normalized LON, LAT, STREET, NUMBER, UNIT, 16 hex chars.
fn hash(r: &Row) -> String {
    let float = |v: &Value| {
        // `parseFloat(fl || 0.0)`: a falsy value gives 0.
        let x = if js_truthy(v) { parse_float(v) } else { 0.0 };
        format!("{:.7}", (x * 1e7).floor() / 1e7)
    };
    let string = |v: &Value| {
        let s = if js_truthy(v) { js_string(v).unwrap_or_default() } else { String::new() };
        s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
    };
    let mut h = Md5::new();
    for part in [float(&r.lon), float(&r.lat), string(&r.street), string(&r.number), string(&r.unit)] {
        h.update(part.as_bytes());
    }
    h.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect()
}

fn js_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// `isValidCsvRecord.js`.
fn is_valid(r: &Row) -> bool {
    let present = |v: &Value| matches!(v, Value::Number(_)) || matches!(v, Value::String(s) if !s.is_empty());
    if ![&r.lon, &r.lat, &r.number, &r.street].into_iter().all(present) {
        return false;
    }
    let number = js_string(&r.number).unwrap_or_default().to_uppercase();
    if ["NULL", "UNDEFINED", "UNAVAILABLE"].contains(&number.as_str()) {
        return false;
    }
    let street = js_string(&r.street).unwrap_or_default().to_uppercase();
    let word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
    for bad in ["NULL", "UNDEFINED", "UNAVAILABLE"] {
        for (i, _) in street.match_indices(bad) {
            if !word(street[..i].chars().last()) && !word(street[i + bad.len()..].chars().next()) {
                return false;
            }
        }
    }
    !(parse_float(&r.lon).abs() < 0.0005 && parse_float(&r.lat).abs() < 0.0005)
}

/// `lib/cleanup.js` `streetName` (the analyzer for all locales but `en`).
fn cleanup_street(input: &str) -> String {
    input
        .split(char::is_whitespace)
        .map(remove_leading_zeros)
        .filter(|t| !t.is_empty())
        .map(|t| {
            let (lower, upper) = (t.to_lowercase(), t.to_uppercase());
            if ["NE", "NW", "SE", "SW"].contains(&upper.as_str()) {
                upper
            } else if t == lower || t == upper {
                let mut c = lower.chars();
                c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
            } else {
                t.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `/^(?:0*)([1-9]\d*(st|nd|rd|th))/` -> `$1`: `005th` -> `5th`.
fn remove_leading_zeros(t: &str) -> &str {
    let rest = t.trim_start_matches('0');
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let ordinal = rest.as_bytes().first().is_some_and(|b| (b'1'..=b'9').contains(b))
        && ["st", "nd", "rd", "th"].iter().any(|s| rest[digits..].starts_with(s));
    if ordinal { rest } else { t }
}

/// Some files of the USA have the postcodes as decimal numbers: "19709.0".
fn clean_postcode(s: &str) -> &str {
    s.strip_suffix(".0").filter(|z| !z.is_empty() && z.bytes().all(|b| b.is_ascii_digit())).unwrap_or(s)
}

/// The checks of `to_place` before the Admin lookup. `None`: Pelias drops the record.
struct Checked<'a> {
    id: String,
    number: &'a str,
    street: String,
    postcode: Option<String>,
    lon: f64,
    lat: f64,
}

fn check<'a>(r: &'a Row, prefix: &str) -> Option<Checked<'a>> {
    let id = format!("{prefix}:{}", hash(r));
    let (Value::String(number), Value::String(street)) = (&r.number, &r.street) else { return None };
    let number = number.trim();
    let street = cleanup_street(street).trim().to_owned();
    if number.is_empty() || street.is_empty() {
        return None;
    }
    let postcode = match &r.postcode {
        Value::String(s) if !s.is_empty() => Some(clean_postcode(s.trim()).to_owned()).filter(|s| !s.is_empty()),
        v if js_truthy(v) => return None,
        _ => None,
    };
    let round6 = |x: f64| format!("{x:.6}").parse::<f64>().unwrap_or(f64::NAN);
    let (lon, lat) = (round6(parse_float(&r.lon)), round6(parse_float(&r.lat)));
    if !(-180.0..=180.0).contains(&lon) || !(-90.0..=90.0).contains(&lat) {
        return None;
    }
    Some(Checked { id, number, street, postcode, lon, lat })
}

/// `cleanupStream.js` + `documentStream.js` + Admin lookup + `isUSorCAHouseNumberZero.js` + post scripts.
/// `None`: Pelias drops the record (a setter throws). `Some(None)`: the US/CA zero filter drops it.
fn to_place(r: &Row, prefix: &str, admin: &AdminIndex) -> Option<Option<Place>> {
    let Checked { id, number, street, postcode, lon, lat } = check(r, prefix)?;
    let strip = model::post::strip_urls;
    let one = |s: String| if s.is_empty() { Vec::new() } else { vec![s] };
    let name = strip(&format!("{number} {street}"));
    let mut parent = admin.hierarchy(lon, lat, Layer::Address);
    model::set_source_city(&mut parent, r.city.as_str().unwrap_or(""));

    let zero = number.bytes().all(|b| b == b'0');
    let us_ca = parent.get("country").is_some_and(|c| c.len() == 1 && matches!(c[0].abbr.as_deref(), Some("USA" | "CAN")));
    if zero && us_ca {
        return Some(None);
    }

    let mut place = Place {
        gid: Gid { source: "openaddresses".into(), layer: Layer::Address, id },
        name: if name.is_empty() { Default::default() } else { [("default".to_owned(), vec![name])].into() },
        address: Some(AddressParts {
            number: one(strip(number)),
            street: one(strip(&street)),
            zip: postcode.map(|z| one(strip(&z))).unwrap_or_default(),
            ..Default::default()
        }),
        center: Point::new(lon, lat),
        bbox: None,
        parent,
        popularity: 0,
        population: 0,
        category: Vec::new(),
        addendum: Default::default(),
        // shortcut: no License filter yet (D21); each OA source has its own license. Add it before a public Week.
        license: format!("openaddresses:{prefix}"),
        family: LicenseFamily::Open,
    };
    model::post::apply(&mut place);
    Some(Some(place))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(line: &str) -> Row {
        parse_row(line).unwrap()
    }

    #[test]
    fn id_prefix_from_path() {
        let p = id_prefix(Path::new("/data/oa/be/wal/bosa-region-wallonia-fr.geojson"), Path::new("/data/oa"));
        assert_eq!(p, "be/wal/bosa-region-wallonia-fr");
    }

    #[test]
    fn hash_like_pelias() {
        // Expected value computed with `contentHashStream.js` `hash()` on the same row.
        let r = row(r#"{"type":"Feature","properties":{"number":"475","street":"Chaussée de Mons","unit":"RDC","postcode":"1070"},"geometry":{"type":"Point","coordinates":[4.31653,50.83595]}}"#);
        assert_eq!(hash(&r), "a3cc48cd0243723d", "computed with Node: LAT floors to 50.8359499");
    }

    #[test]
    fn validity_rules() {
        let ok = r#"{"properties":{"number":"1","street":"Rue X"},"geometry":{"type":"Point","coordinates":[4.3,50.8]}}"#;
        assert!(is_valid(&row(ok)));
        assert!(!is_valid(&row(&ok.replace("\"1\"", "\"null\""))));
        assert!(!is_valid(&row(&ok.replace("Rue X", "Rue NULL"))));
        assert!(is_valid(&row(&ok.replace("Rue X", "Rue NULLA"))));
        assert!(!is_valid(&row(&ok.replace("4.3,50.8", "0.0001,0"))));
        assert!(!is_valid(&row(&ok.replace("\"1\"", "\"\""))));
    }

    #[test]
    fn postcodes() {
        assert_eq!(["19709.0", "19709", "1.0.0", "SW1A 1AA", ".0"].map(clean_postcode), ["19709", "19709", "1.0.0", "SW1A 1AA", ".0"]);
    }

    #[test]
    fn street_cleanup() {
        assert_eq!(cleanup_street("RUE  DE LA LOI"), "Rue De La Loi");
        assert_eq!(cleanup_street("rue de McDonald"), "Rue De McDonald");
        assert_eq!(cleanup_street("005th ave ne"), "5th Ave NE");
        assert_eq!(cleanup_street("0050 street"), "0050 Street");
    }
}
