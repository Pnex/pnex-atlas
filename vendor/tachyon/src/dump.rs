//! Source: a Photon JSON dump (Nominatim's view of OpenStreetMap, one object per line, sorted by country).
//!
//! The dump is read as a stream and never held in memory: every object becomes a `Place` and is handed on.
//! Of the dozens of translated names an object carries only the ones asked for are kept.
use crate::build::{Kind, Place};
use serde::de::{DeserializeSeed, IgnoredAny, MapAccess, Visitor};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

/// Overflow/promoted `Sec::LangNames` 4-bit code for `--name-langs` beyond 11 custom languages and
/// promoted `--extra-names` entries (`field` = `name`, `primary`, or `name:<xx>`).
pub const PROMOTED_LANG_CODE: u8 = 15;

/// Languages whose `name:xx` is indexed besides the local name and the English one (normalized, excluding built-in en/de/fr/it).
pub static NAME_LANGS: OnceLock<Vec<String>> = OnceLock::new();

/// Normalizes a `--name-langs` list: lowercases, trims, deduplicates in order, and drops built-in display languages
/// (`en`, `de`, `fr`, `it`) which already have dedicated storage slots.
pub fn normalize_name_langs(raw: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for l in raw {
        let code = l.trim().to_ascii_lowercase();
        if code.is_empty() || matches!(code.as_str(), "en" | "de" | "fr" | "it") {
            continue;
        }
        if !out.iter().any(|x| x == &code) {
            out.push(code);
        }
    }
    out
}

/// Maps a language tag (e.g. `"de"`, `"ru"`, `"es"`) to its 4-bit `Sec::LangNames` code (`1..=15`) when enabled.
/// Returns `None` if the language is neither built-in (`de`/`fr`/`it`) nor listed in `langs`.
pub fn lang_code_in(lang: &str, langs: &[String]) -> Option<u8> {
    if lang.eq_ignore_ascii_case("de") {
        return Some(1);
    }
    if lang.eq_ignore_ascii_case("fr") {
        return Some(2);
    }
    if lang.eq_ignore_ascii_case("it") {
        return Some(3);
    }
    langs
        .iter()
        .position(|x| x.eq_ignore_ascii_case(lang))
        .map(|i| if i < 11 { (4 + i) as u8 } else { PROMOTED_LANG_CODE })
}

/// One extra name entry loaded from `--extra-names`.
/// `promoted`: `Some(code)` when the 4-column `field` is `name`, `primary`, or `name:<xx>`, giving it
/// first-class translated/primary ranking weight via `Sec::LangNames`; `None` for ordinary `alt` names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtraName {
    pub promoted: Option<u8>,
    pub value: String,
}

/// Extra names keyed by `(osm_type, osm_id)` loaded from `--extra-names <file>`.
pub type ExtraNamesMap = HashMap<(u8, u64), Vec<ExtraName>>;

/// Extra names keyed by `(osm_type, osm_id)` loaded from `--extra-names <file>`.
pub static EXTRA_NAMES: OnceLock<ExtraNamesMap> = OnceLock::new();
static EXTRA_NAMES_APPLIED: AtomicU64 = AtomicU64::new(0);

/// How many objects received extra names from `EXTRA_NAMES` during this build.
pub fn extra_names_applied() -> u64 {
    EXTRA_NAMES_APPLIED.load(Ordering::Relaxed)
}

/// Appends any configured `--extra-names` entries for `(osm_type, osm_id)` into `names` (and into `lang_names`
/// when promoted via `name`, `primary`, or `name:<xx>`).
pub fn apply_extra_names(osm_type: u8, osm_id: u64, names: &mut Vec<String>, lang_names: &mut Vec<(u8, String)>) {
    let Some(extra) = EXTRA_NAMES.get() else { return };
    if let Some(vals) = extra.get(&(osm_type, osm_id)) {
        EXTRA_NAMES_APPLIED.fetch_add(1, Ordering::Relaxed);
        for item in vals {
            if !names.iter().any(|n| n == &item.value) && names.len() < 16 {
                names.push(item.value.clone());
            }
            if let Some(code) = item.promoted {
                let dup = if code == PROMOTED_LANG_CODE {
                    lang_names.iter().any(|(c, v)| *c == code && v == &item.value)
                } else {
                    lang_names.iter().any(|(c, _)| *c == code)
                };
                if !dup {
                    lang_names.push((code, item.value.clone()));
                }
            }
        }
    }
}

/// Loads a sidecar TSV/CSV file mapping `(osm_type, osm_id)` to extra searchable names (`--extra-names`).
///
/// Accepts 3 columns (`osm_type`, `osm_id`, `value`) or 4 columns (`osm_type`, `osm_id`, `field`, `value`).
/// Blank lines, `#` comments, and an optional header row are skipped. `osm_type` may be `N`/`W`/`R` or
/// `node`/`way`/`relation` (case-insensitive). Returns `(map, total_name_rows)`.
pub fn load_extra_names(path: &Path) -> std::io::Result<(ExtraNamesMap, usize)> {
    let raw = std::fs::read_to_string(path)?;
    parse_extra_names(&raw).map_err(|msg| std::io::Error::new(std::io::ErrorKind::InvalidData, msg))
}

pub fn parse_extra_names(raw: &str) -> Result<(ExtraNamesMap, usize), String> {
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut map: ExtraNamesMap = HashMap::new();
    let custom_langs = NAME_LANGS.get().map(Vec::as_slice).unwrap_or(&[]);
    let mut rows = 0usize;
    let mut delim: Option<char> = None;
    let mut saw_data = false;

    for (idx, line) in raw.lines().enumerate() {
        let line = line.trim_end_matches('\r').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let d = *delim.get_or_insert_with(|| {
            if line.contains('\t') {
                '\t'
            } else if line.contains(',') {
                ','
            } else if line.contains(';') {
                ';'
            } else {
                '\t'
            }
        });
        let cols = split_delimited_line(line, d);
        if cols.len() < 3 || cols.len() > 4 {
            return Err(format!("line {}: expected 3 or 4 columns (osm_type, osm_id, [field,] value), got {}", idx + 1, cols.len()));
        }
        let c0 = cols[0].trim();
        if !saw_data && (c0.eq_ignore_ascii_case("osm_type") || c0.eq_ignore_ascii_case("type")) {
            saw_data = true;
            continue;
        }
        saw_data = true;
        let ot = match c0.to_ascii_lowercase().as_str() {
            "n" | "node" => b'N',
            "w" | "way" => b'W',
            "r" | "relation" => b'R',
            _ => return Err(format!("line {}: unknown osm_type {:?} (expected node/way/relation or N/W/R)", idx + 1, c0)),
        };
        let oid: u64 = cols[1]
            .trim()
            .parse()
            .map_err(|_| format!("line {}: invalid osm_id {:?}", idx + 1, cols[1].trim()))?;
        if oid == 0 {
            return Err(format!("line {}: osm_id must be positive", idx + 1));
        }
        let (field_raw, val_raw) = if cols.len() == 4 { (cols[2].trim(), cols[3].trim()) } else { ("", cols[2].trim()) };
        let promoted = if field_raw.eq_ignore_ascii_case("name") || field_raw.eq_ignore_ascii_case("primary") {
            Some(PROMOTED_LANG_CODE)
        } else {
            field_raw
                .strip_prefix("name:")
                .or_else(|| field_raw.strip_prefix("NAME:"))
                .map(|lang| lang_code_in(lang.trim(), custom_langs).unwrap_or(PROMOTED_LANG_CODE))
        };
        let entry = map.entry((ot, oid)).or_default();
        for part in val_raw.split(';') {
            let v = part.trim();
            if v.is_empty() {
                continue;
            }
            if let Some(existing) = entry.iter_mut().find(|x| x.value == v) {
                if existing.promoted.is_none() && promoted.is_some() {
                    existing.promoted = promoted;
                }
            } else {
                entry.push(ExtraName { promoted, value: v.to_string() });
                rows += 1;
            }
        }
    }
    Ok((map, rows))
}

fn split_delimited_line(line: &str, d: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' && cur.is_empty() {
            in_quotes = true;
        } else if c == d {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out
}

#[allow(clippy::large_enum_variant)] // 99.9999% of events are Place; boxing would add ~100M allocs per planet build
pub enum Event {
    /// when the data was exported
    Header(String),
    /// country code -> names by language ("name", "en", ...)
    Countries(BTreeMap<String, BTreeMap<String, String>>),
    Place(Place),
}

// which keys of a map are kept, decided without copying the key
struct KeySeed(fn(&str) -> u8);
impl<'de> DeserializeSeed<'de> for KeySeed {
    type Value = u8;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<u8, D::Error> {
        struct V(fn(&str) -> u8);
        impl Visitor<'_> for V {
            type Value = u8;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a key")
            }
            fn visit_str<E>(self, v: &str) -> Result<u8, E> {
                Ok((self.0)(v))
            }
        }
        d.deserialize_str(V(self.0))
    }
}
fn picked<'de, A: MapAccess<'de>>(mut map: A, slot: fn(&str) -> u8) -> Result<Vec<(u8, String)>, A::Error> {
    let mut out = Vec::new();
    while let Some(k) = map.next_key_seed(KeySeed(slot))? {
        if k == 0 {
            map.next_value::<IgnoredAny>()?;
        } else if let Text::S(s) = map.next_value::<Text>()? {
            out.push((k, s));
        }
    }
    Ok(out)
}
/// A string, or anything else skipped (not `untagged`, which buffers the value first).
enum Text {
    S(String),
    Other,
}
impl<'de> Deserialize<'de> for Text {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Text, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Text;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("any value")
            }
            fn visit_str<E>(self, v: &str) -> Result<Text, E> {
                Ok(Text::S(v.to_string()))
            }
            fn visit_string<E>(self, v: String) -> Result<Text, E> {
                Ok(Text::S(v))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Text, E> {
                Ok(Text::Other)
            }
            fn visit_i64<E>(self, _: i64) -> Result<Text, E> {
                Ok(Text::Other)
            }
            fn visit_u64<E>(self, _: u64) -> Result<Text, E> {
                Ok(Text::Other)
            }
            fn visit_f64<E>(self, _: f64) -> Result<Text, E> {
                Ok(Text::Other)
            }
            fn visit_unit<E>(self) -> Result<Text, E> {
                Ok(Text::Other)
            }
            fn visit_none<E>(self) -> Result<Text, E> {
                Ok(Text::Other)
            }
            fn visit_some<D: serde::Deserializer<'de>>(self, d: D) -> Result<Text, D::Error> {
                Text::deserialize(d)
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut s: A) -> Result<Text, A::Error> {
                while s.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Text::Other)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Text, A::Error> {
                while m.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Text::Other)
            }
        }
        d.deserialize_any(V)
    }
}

const NAME: u8 = 1;
const NAME_EN: u8 = 2;
const NAME_DE: u8 = 3;
const NAME_FR: u8 = 4;
const NAME_IT: u8 = 5;
// Slots 6..=17 map directly to `Sec::LangNames` codes 4..=15 (`code = slot - 2`) so `--name-langs`
// translations sort ahead of generic `alt_name`/`old_name` (`NAME_OTHER`) and never get truncated.
const NAME_OTHER: u8 = 20;
/// translated name not kept, only counted
const NAME_UNKEPT: u8 = 21;
fn name_slot(k: &str) -> u8 {
    match k {
        "name" => NAME,
        "name:en" => NAME_EN,
        "name:de" => NAME_DE,
        "name:fr" => NAME_FR,
        "name:it" => NAME_IT,
        "alt_name" | "old_name" | "loc_name" | "short_name" | "official_name" | "int_name" | "reg_name" => NAME_OTHER,
        _ => {
            if let Some(l) = k.strip_prefix("name:") {
                if let Some(langs) = NAME_LANGS.get() {
                    if let Some(code) = lang_code_in(l, langs) {
                        return code + 2;
                    }
                }
                if l.ends_with("-Latn") || l.ends_with("_rm") {
                    return NAME_OTHER;
                }
                if (2..=3).contains(&l.len()) && l.bytes().all(|b| b.is_ascii_lowercase()) {
                    return NAME_UNKEPT;
                }
            }
            0
        }
    }
}
const STREET: u8 = 1;
const CITY: u8 = 2;
const COUNTY: u8 = 3;
const STATE: u8 = 4;
const SUBURB: u8 = 5;
const DISTRICT: u8 = 6;
const NEIGHBOURHOOD: u8 = 7;
const QUARTER: u8 = 8;
// Translated address slots: `16 + base * 4 + lang_code` where lang_code is 0=en, 1=de, 2=fr, 3=it
// and base is 0=city, 1=suburb, 2=district, 3=county, 4=state, 5=neighbourhood, 6=quarter.
const ADDR_LANG_BASE: u8 = 16;
fn addr_slot(k: &str) -> u8 {
    match k {
        "street" => STREET,
        "city" => CITY,
        "county" => COUNTY,
        "state" => STATE,
        "suburb" => SUBURB,
        "district" => DISTRICT,
        "neighbourhood" => NEIGHBOURHOOD,
        "quarter" => QUARTER,
        _ => {
            let Some((head, lang)) = k.split_once(':') else { return 0 };
            let lc: u8 = match lang {
                "en" => 0,
                "de" => 1,
                "fr" => 2,
                "it" => 3,
                _ => return 0,
            };
            let base: u8 = match head {
                "city" => 0,
                "suburb" => 1,
                "district" => 2,
                "county" => 3,
                "state" => 4,
                "neighbourhood" => 5,
                "quarter" => 6,
                _ => return 0,
            };
            ADDR_LANG_BASE + base * 4 + lc
        }
    }
}

/// Kept names, and the number of skipped translations.
#[derive(Default)]
struct Names(Vec<(u8, String)>, u8);
impl<'de> Deserialize<'de> for Names {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Names, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Names;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("names")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Names, A::Error> {
                let mut out = Names::default();
                while let Some(k) = map.next_key_seed(KeySeed(name_slot))? {
                    if k == 0 || k == NAME_UNKEPT {
                        out.1 = out.1.saturating_add((k == NAME_UNKEPT) as u8);
                        map.next_value::<IgnoredAny>()?;
                    } else if let Text::S(s) = map.next_value::<Text>()? {
                        out.0.push((k, s));
                    }
                }
                Ok(out)
            }
        }
        d.deserialize_map(V)
    }
}
#[derive(Default)]
struct Address(Vec<(u8, String)>);
impl<'de> Deserialize<'de> for Address {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Address, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Address;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an address")
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Address, A::Error> {
                picked(map, addr_slot).map(Address)
            }
        }
        d.deserialize_map(V)
    }
}
impl Address {
    fn take(&mut self, slot: u8) -> String {
        self.0.iter_mut().find(|x| x.0 == slot).map(|x| std::mem::take(&mut x.1)).unwrap_or_default()
    }
    fn get(&self, slot: u8) -> String {
        self.0.iter().find(|x| x.0 == slot).map(|x| x.1.clone()).unwrap_or_default()
    }
}

/// LineString / MultiLineString coordinates from a Photon dump's `geometry`; Points and Polygons are skipped
/// without allocating.
#[derive(Default)]
struct LineGeom(Vec<Vec<[f64; 2]>>);
impl<'de> Deserialize<'de> for LineGeom {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<LineGeom, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = LineGeom;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a GeoJSON geometry")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<LineGeom, A::Error> {
                let mut kind = 0u8; // 1 = LineString, 2 = MultiLineString
                let mut lines = Vec::new();
                while let Some(k) = map.next_key::<&str>()? {
                    if k == "type" {
                        let t: &str = map.next_value()?;
                        kind = match t {
                            "LineString" => 1,
                            "MultiLineString" => 2,
                            _ => 0,
                        };
                    } else if k == "coordinates" && kind == 1 {
                        if let Ok(pts) = map.next_value::<Vec<[f64; 2]>>() {
                            if pts.len() >= 2 {
                                lines.push(pts);
                            }
                        }
                    } else if k == "coordinates" && kind == 2 {
                        if let Ok(multi) = map.next_value::<Vec<Vec<[f64; 2]>>>() {
                            for pts in multi {
                                if pts.len() >= 2 {
                                    lines.push(pts);
                                }
                            }
                        }
                    } else {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(LineGeom(lines))
            }
        }
        d.deserialize_map(V)
    }
}

/// Douglas-Peucker simplification of a polyline in 1e-5 degree units (`tol_sq` in squared units; 15^2 ≈ 15 m).
fn simplify(pts: &[(i32, i32)], tol_sq: f64, max_pts: usize) -> Vec<(i32, i32)> {
    if pts.len() <= 2 {
        return pts.to_vec();
    }
    let mut keep = vec![false; pts.len()];
    keep[0] = true;
    keep[pts.len() - 1] = true;
    let mut stack = vec![(0usize, pts.len() - 1)];
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (ax, ay) = (pts[a].0 as f64, pts[a].1 as f64);
        let (dx, dy) = (pts[b].0 as f64 - ax, pts[b].1 as f64 - ay);
        let len_sq = dx * dx + dy * dy;
        let (mut best_i, mut best_d) = (0usize, -1.0f64);
        for (i, &(px, py)) in pts.iter().enumerate().take(b).skip(a + 1) {
            let d = if len_sq == 0.0 {
                (px as f64 - ax).hypot(py as f64 - ay).powi(2)
            } else {
                let t = (((px as f64 - ax) * dx + (py as f64 - ay) * dy) / len_sq).clamp(0.0, 1.0);
                let (cx, cy) = (ax + t * dx, ay + t * dy);
                let (ex, ey) = (px as f64 - cx, py as f64 - cy);
                ex * ex + ey * ey
            };
            if d > best_d {
                (best_i, best_d) = (i, d);
            }
        }
        if best_d > tol_sq {
            keep[best_i] = true;
            stack.push((a, best_i));
            stack.push((best_i, b));
        }
    }
    let mut out: Vec<(i32, i32)> = pts.iter().enumerate().filter(|&(i, _)| keep[i]).map(|(_, &p)| p).collect();
    if out.len() > max_pts {
        let step = (out.len() - 1) as f64 / (max_pts - 1) as f64;
        out = (0..max_pts).map(|k| out[(k as f64 * step).round() as usize]).collect();
    }
    out
}

/// `extra` metadata from a Photon dump: only `population` and `wikidata` are read; everything else is skipped.
#[derive(Default)]
struct Extra {
    population: u64,
    wikidata: bool,
}
impl<'de> Deserialize<'de> for Extra {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Extra, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Extra;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("extra")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Extra, A::Error> {
                let mut ex = Extra::default();
                while let Some(k) = map.next_key::<&str>()? {
                    if k == "population" {
                        if let Text::S(s) = map.next_value::<Text>()? {
                            if let Ok(n) = s.trim().replace([',', ' ', '.'], "").parse::<u64>() {
                                ex.population = n;
                            }
                        }
                    } else if k == "wikidata" {
                        if let Text::S(s) = map.next_value::<Text>()? {
                            ex.wikidata = !s.trim().is_empty();
                        }
                    } else {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(ex)
            }
        }
        d.deserialize_map(V)
    }
}

#[derive(Deserialize)]
struct RawPlace {
    object_type: Option<String>,
    object_id: Option<u64>,
    osm_key: String,
    osm_value: String,
    address_type: Option<String>,
    importance: Option<f64>,
    #[serde(default)]
    name: Names,
    housenumber: Option<String>,
    #[serde(default)]
    address: Address,
    postcode: Option<String>,
    country_code: Option<String>,
    centroid: Option<[f64; 2]>,
    bbox: Option<[f64; 4]>,
    #[serde(default)]
    geometry: Option<LineGeom>,
    #[serde(default)]
    extra: Extra,
}
/// One place or a list, read in one pass (not `untagged`, which buffers the whole object first).
enum OneOrMany {
    Many(Vec<RawPlace>),
    One(Box<RawPlace>),
}
impl<'de> Deserialize<'de> for OneOrMany {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<OneOrMany, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = OneOrMany;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a place or a list of places")
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut s: A) -> Result<OneOrMany, A::Error> {
                let mut v = Vec::with_capacity(s.size_hint().unwrap_or(0));
                while let Some(p) = s.next_element()? {
                    v.push(p);
                }
                Ok(OneOrMany::Many(v))
            }
            fn visit_map<A: MapAccess<'de>>(self, m: A) -> Result<OneOrMany, A::Error> {
                RawPlace::deserialize(serde::de::value::MapAccessDeserializer::new(m)).map(|p| OneOrMany::One(Box::new(p)))
            }
        }
        d.deserialize_any(V)
    }
}
#[derive(Deserialize)]
struct PlaceLine {
    content: OneOrMany,
}

const PLACE_VALUES: [&str; 18] = [
    "city",
    "town",
    "village",
    "hamlet",
    "suburb",
    "quarter",
    "neighbourhood",
    "locality",
    "isolated_dwelling",
    "farm",
    "island",
    "islet",
    "municipality",
    "borough",
    "country",
    "state",
    "province",
    "county",
];

fn place(mut p: RawPlace) -> Option<Place> {
    let [lon, lat] = p.centroid?;
    let mut names: Vec<String> = Vec::new();
    let mut name_en = String::new();
    let mut lang_names: Vec<(u8, String)> = Vec::new();
    // the local name first, then every other name
    p.name.0.sort_by_key(|x| x.0);
    // (translations that differ from the local name)
    let local = p.name.0.iter().find(|x| x.0 == NAME).map(|x| x.1.trim());
    let translated = p.name.1 as usize
        + p.name.0.iter().filter(|x| (NAME_EN..=PROMOTED_LANG_CODE + 2).contains(&x.0) && !x.1.trim().is_empty() && Some(x.1.trim()) != local).count();
    for (slot, v) in p.name.0 {
        if slot == NAME_EN {
            name_en = v.clone();
        } else if (NAME_DE..=PROMOTED_LANG_CODE + 2).contains(&slot) {
            let code = slot - 2;
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                let dup = if code == PROMOTED_LANG_CODE {
                    lang_names.iter().any(|(c, x)| *c == code && x == trimmed)
                } else {
                    lang_names.iter().any(|(c, _)| *c == code)
                };
                if !dup {
                    lang_names.push((code, trimmed.to_string()));
                }
            }
        }
        // keep a semicolon-joined primary name whole as display name (as Photon does), and index its parts too
        if slot == NAME && v.contains(';') {
            let full = v.trim();
            if !full.is_empty() && !names.iter().any(|n| n == full) && names.len() < 12 {
                names.push(full.to_string());
            }
        }
        for v in v.split(';') {
            let v = v.trim();
            if !v.is_empty() && !names.iter().any(|n| n == v) && names.len() < 12 {
                names.push(v.to_string());
            }
        }
    }
    let osm_type = p.object_type.as_deref().and_then(|t| t.bytes().next()).unwrap_or(b'N');
    let osm_id = p.object_id.unwrap_or(0);
    apply_extra_names(osm_type, osm_id, &mut names, &mut lang_names);
    let atype = p.address_type.unwrap_or_default();
    let mut street = p.address.take(STREET);
    let housenumber_set = p.housenumber.as_deref().is_some_and(|h| !h.is_empty());
    if street.is_empty() && housenumber_set {
        // an address without a street (blocks in Japan, small villages): its number belongs to its quarter
        street = p.address.get(QUARTER);
        if street.is_empty() {
            street = p.address.get(NEIGHBOURHOOD);
        }
    }
    let mut housenumber = p.housenumber.unwrap_or_default();
    // a Japanese block address: the export's "street" is the block's number and the house number the house in
    // it; the area (quarter, neighbourhood: "元町1丁目") is what people name, so it becomes the street and the
    // number "block-house" ("1368-19")
    if p.country_code.as_deref() == Some("jp") && !housenumber.is_empty() && !street.is_empty() && street.bytes().all(|b| b.is_ascii_digit()) {
        let mut area = p.address.get(NEIGHBOURHOOD);
        if area.is_empty() {
            area = p.address.get(QUARTER);
        }
        if !area.is_empty() {
            housenumber = format!("{street}-{housenumber}");
            street = area;
        }
    }
    let kind = if names.is_empty() {
        if housenumber.is_empty() || street.is_empty() {
            return None;
        }
        Kind::House
    } else if p.osm_key == "highway" && atype == "street" {
        Kind::Street
    } else if (p.osm_key == "place" && PLACE_VALUES.contains(&p.osm_value.as_str()))
        || (p.osm_key == "boundary" && p.osm_value == "administrative")
    {
        Kind::Place
    } else {
        Kind::Poi
    };
    let mut city = p.address.take(CITY);
    if kind == Kind::Place && names.first().is_some_and(|n| n.eq_ignore_ascii_case(&city)) {
        city.clear(); // a town is not "in" itself
    }
    let mut district = p.address.take(SUBURB);
    if district.is_empty() {
        district = p.address.take(DISTRICT);
    }
    let mut adm_langs: Vec<(u8, u8, String)> = Vec::new();
    for lc in 0..4u8 {
        let city_l = p.address.take(ADDR_LANG_BASE + lc);
        if !city_l.is_empty() && !(kind == Kind::Place && city.is_empty()) {
            adm_langs.push((0, lc, city_l));
        }
        let mut dist_l = p.address.take(ADDR_LANG_BASE + 4 + lc);
        if dist_l.is_empty() {
            dist_l = p.address.take(ADDR_LANG_BASE + 8 + lc);
        }
        if !dist_l.is_empty() {
            adm_langs.push((1, lc, dist_l));
        }
        let county_l = p.address.take(ADDR_LANG_BASE + 12 + lc);
        if !county_l.is_empty() {
            adm_langs.push((2, lc, county_l));
        }
        let state_l = p.address.take(ADDR_LANG_BASE + 16 + lc);
        if !state_l.is_empty() {
            adm_langs.push((3, lc, state_l));
        }
        let mut loc_l = p.address.take(ADDR_LANG_BASE + 20 + lc);
        if loc_l.is_empty() {
            loc_l = p.address.take(ADDR_LANG_BASE + 24 + lc);
        }
        if !loc_l.is_empty() {
            adm_langs.push((4, lc, loc_l));
        }
    }
    let lines: Vec<Vec<(i32, i32)>> = if kind == Kind::Street {
        p.geometry
            .map(|g| {
                g.0.into_iter()
                    .take(16)
                    .map(|pts| {
                        let u: Vec<(i32, i32)> = pts.into_iter().map(|[x, y]| ((x * 1e5).round() as i32, (y * 1e5).round() as i32)).collect();
                        simplify(&u, 225.0, 64)
                    })
                    .filter(|l| l.len() >= 2)
                    .collect()
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    Some(Place {
        kind,
        key: p.osm_key,
        value: p.osm_value,
        names,
        name_en,
        housenumber,
        street,
        postcode: p.postcode.unwrap_or_default(),
        city,
        district,
        county: p.address.take(COUNTY),
        state: p.address.take(STATE),
        cc: p.country_code.unwrap_or_default(),
        locality: {
            let l = p.address.take(NEIGHBOURHOOD);
            if l.is_empty() { p.address.take(QUARTER) } else { l }
        },
        lon,
        lat,
        bbox: p.bbox,
        importance: {
            let mut imp = p.importance.unwrap_or(0.05) as f32;
            // gentle build-time tie-breaker from population and wikidata (0 bytes in shard)
            if kind == Kind::Place {
                if p.extra.population > 0 {
                    imp = imp.max(0.05 + 0.015 * (p.extra.population as f32).ln_1p().min(16.0));
                }
                if p.extra.wikidata {
                    imp = imp.max(0.11);
                }
            } else if kind == Kind::Poi {
                // (landmarks whose Wikipedia link sits on another object get no importance from Photon)
                imp = imp.max(crate::build::landmark_importance(translated, p.extra.wikidata));
            }
            imp
        },
        osm_type: p.object_type.as_deref().and_then(|t| t.bytes().next()).unwrap_or(b'N'),
        osm_id: p.object_id.unwrap_or(0),
        atype,
        lang_names,
        adm_langs,
        lines,
        keys: None,
    })
}

fn ready(mut p: Place) -> Event {
    let cc = if p.cc.is_empty() { "xx" } else { p.cc.as_str() };
    p.precompute_keys(crate::text::country_langs(cc));
    Event::Place(p)
}

fn parse_line(line: &[u8], out: &mut Vec<Event>) -> bool {
    let head = &line[..line.len().min(40)];
    if find(head, b"\"Place\"") {
        match serde_json::from_slice::<PlaceLine>(line) {
            Ok(PlaceLine { content: OneOrMany::Many(v) }) => out.extend(v.into_iter().filter_map(place).map(ready)),
            Ok(PlaceLine { content: OneOrMany::One(p) }) => out.extend(place(*p).map(ready)),
            Err(_) => return false,
        }
    } else if find(head, b"NominatimDumpFile") {
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(line) {
            out.push(Event::Header(v["content"]["data_timestamp"].as_str().unwrap_or("").chars().take(10).collect()));
        }
    } else if find(head, b"CountryInfo") {
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(line) else { return false };
        let mut all = BTreeMap::new();
        for c in v["content"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
            let mut names = BTreeMap::new();
            for (k, n) in c["name"].as_object().into_iter().flatten() {
                let lang = k.strip_prefix("name:").unwrap_or(k);
                let wanted = matches!(lang, "name" | "en" | "de" | "fr")
                    || NAME_LANGS.get().is_some_and(|v| v.iter().any(|x| x.eq_ignore_ascii_case(lang)));
                if let (true, Some(n)) = (wanted, n.as_str()) {
                    names.insert(lang.to_string(), n.to_string());
                }
            }
            if let Some(cc) = c["country_code"].as_str() {
                all.insert(cc.to_string(), names);
            }
        }
        out.push(Event::Countries(all));
    }
    true
}

/// Reads a dump as a stream: one thread reads lines, `threads` of them parse, and `each` gets every object in
/// the dump's order. A line that cannot be read is counted and skipped. Returns (lines, unreadable lines).
pub fn read(input: impl Read + Send, threads: usize, mut each: impl FnMut(Event)) -> std::io::Result<(u64, u64)> {
    read_batches(input, threads, |events| events, |events| events.into_iter().for_each(&mut each))
}

/// Like `read`, but each batch's events go through `map` on the thread that parsed them, and `each` gets the results
/// in the dump's order.
pub fn read_batches<T: Send>(
    input: impl Read + Send,
    threads: usize,
    map: impl Fn(Vec<Event>) -> T + Sync,
    each: impl FnMut(T),
) -> std::io::Result<(u64, u64)> {
    run(threads, |feed: &mut Feed| read_blocks(input, feed), map, each)
}

/// Like `read_batches`, for a zstd file of many frames (as `pzstd` writes): the reading threads decompress the
/// frames themselves, so no single thread decompresses or copies the whole dump.
pub fn read_frames<T: Send>(
    data: &[u8],
    threads: usize,
    map: impl Fn(Vec<Event>) -> T + Sync,
    each: impl FnMut(T),
) -> std::io::Result<(u64, u64)> {
    run(
        threads,
        |feed: &mut Feed| {
            let mut off = 0;
            while off < data.len() {
                let rest = &data[off..];
                let len = zstd::zstd_safe::find_frame_compressed_size(rest)
                    .map_err(|_| std::io::Error::other(format!("not a zstd frame at byte {off}")))?;
                let magic = u32::from_le_bytes(rest[..4].try_into().unwrap());
                // (skippable frames, such as pzstd's frame sizes, carry no text)
                if magic & 0xFFFF_FFF0 != 0x184D_2A50 && !feed.send(Job::Frame(rest[..len].to_vec())) {
                    return Ok(());
                }
                off += len;
            }
            Ok(())
        },
        map,
        each,
    )
}

/// Whether a file is zstd made of many frames, so `read_frames` can read it: pzstd starts with a skippable frame.
pub fn is_multi_frame(data: &[u8]) -> bool {
    data.len() >= 4 && u32::from_le_bytes(data[..4].try_into().unwrap()) & 0xFFFF_FFF0 == 0x184D_2A50
}

/// Whether a file starts like zstd.
pub fn is_zstd(head: &[u8]) -> bool {
    head.len() >= 4 && u32::from_le_bytes(head[..4].try_into().unwrap()) == 0xFD2F_B528
}

/// The most text a frame may hold once decompressed, and the longest line: a dump's frames hold a few megabytes
/// and its lines a few kilobytes, so anything far larger is a broken or hostile file, not one to read into memory.
const MAX_FRAME: usize = 64 << 20;
const MAX_LINE: usize = 64 << 20;

/// A piece of the dump for a reading thread: whole lines, or a zstd frame whose ends may cut lines.
pub enum Job {
    Lines(Vec<u8>),
    Frame(Vec<u8>),
}

/// Hands jobs to the reading threads, at most so many ahead of the ones already given to `each`.
pub struct Feed {
    tx: std::sync::mpsc::SyncSender<(u64, Job)>,
    window: std::sync::Arc<(std::sync::Mutex<u64>, std::sync::Condvar)>,
    max_in_flight: u64,
    seq: u64,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
impl Feed {
    /// false: reading has stopped
    fn send(&mut self, job: Job) -> bool {
        use std::sync::atomic::Ordering;
        {
            let (mu, cv) = &*self.window;
            let mut emitted = mu.lock().unwrap();
            while self.seq.saturating_sub(*emitted) >= self.max_in_flight && !self.stop.load(Ordering::Relaxed) {
                emitted = cv.wait(emitted).unwrap();
            }
        }
        if self.stop.load(Ordering::Relaxed) || self.tx.send((self.seq, job)).is_err() {
            return false;
        }
        self.seq += 1;
        true
    }
}

/// Reads a stream in blocks of whole lines.
fn read_blocks(mut rd: impl Read, feed: &mut Feed) -> std::io::Result<()> {
    // (read in blocks and cut at the last line end: reading line by line made this thread the bottleneck)
    const BATCH: usize = 4 << 20;
    let mut carry: Vec<u8> = Vec::new();
    let mut eof = false;
    loop {
        let mut batch: Vec<u8> = Vec::with_capacity(BATCH + (1 << 16));
        batch.append(&mut carry);
        let mut filled = batch.len();
        // a line longer than a batch makes the batch grow until it ends
        while !eof && (filled < BATCH || !batch[..filled].contains(&b'\n')) {
            if filled > BATCH + MAX_LINE {
                return Err(std::io::Error::other(format!("a line of the dump is longer than {} MB", MAX_LINE >> 20)));
            }
            if batch.len() < filled + (1 << 16) {
                batch.resize((filled + (1 << 16)).max(BATCH), 0);
            }
            let n = rd.read(&mut batch[filled..])?;
            if n == 0 {
                eof = true;
            }
            filled += n;
        }
        batch.truncate(filled);
        if !eof {
            let end = batch.iter().rposition(|&b| b == b'\n').expect("a line end") + 1;
            carry.extend_from_slice(&batch[end..]);
            batch.truncate(end);
        }
        if batch.is_empty() || !feed.send(Job::Lines(batch)) {
            return Ok(());
        }
    }
}

/// What a reading thread made of a job: the job's whole lines through `map`, and for a frame the bytes before
/// its first and after its last line end, which belong to lines that cross into the frames next to it.
struct Done<T> {
    head: Vec<u8>,
    /// whether the job has a line end at all (else all its bytes are in `head`)
    ends: bool,
    mapped: T,
    tail: Vec<u8>,
    lines: u64,
    bad: u64,
}

fn parse_lines(text: &[u8], out: &mut Vec<Event>) -> (u64, u64) {
    let (mut lines, mut bad) = (0, 0);
    for line in text.split(|&b| b == b'\n').filter(|l| !l.is_empty()) {
        lines += 1;
        if !parse_line(line, out) {
            bad += 1;
        }
    }
    (lines, bad)
}

/// The reading threads take jobs from `produce`; `each` gets their results in the dump's order. Lines cut by
/// frame ends are joined and read here, in order, so the result does not depend on how the dump was cut.
fn run<T: Send>(
    threads: usize,
    produce: impl FnOnce(&mut Feed) -> std::io::Result<()> + Send,
    map: impl Fn(Vec<Event>) -> T + Sync,
    mut each: impl FnMut(T),
) -> std::io::Result<(u64, u64)> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::sync_channel;
    use std::sync::{Arc, Condvar, Mutex};
    let threads = threads.max(1);
    let window = Arc::new((Mutex::new(0u64), Condvar::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let (to_parse, parse_rx) = sync_channel::<(u64, Job)>(threads * 2);
    let parse_rx = Arc::new(Mutex::new(parse_rx));
    let (to_main, main_rx) = sync_channel::<(u64, Result<Done<T>, String>)>(threads * 2);
    let map = &map;
    // (on any way out of here, a panic included, the reader stops waiting, so the error ends the build instead of
    // leaving it hanging)
    struct Stop(Arc<AtomicBool>, Arc<(Mutex<u64>, Condvar)>);
    impl Drop for Stop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
            let _guard = self.1 .0.lock();
            self.1 .1.notify_all();
        }
    }
    std::thread::scope(|sc| {
        let _stop = Stop(stop.clone(), window.clone());
        let mut feed = Feed { tx: to_parse, window: window.clone(), max_in_flight: (threads * 4) as u64, seq: 0, stop: stop.clone() };
        let reader = sc.spawn(move || produce(&mut feed));
        for _ in 0..threads {
            let rx = parse_rx.clone();
            let tx = to_main.clone();
            let stop = Stop(stop.clone(), window.clone());
            sc.spawn(move || {
                let _stop = stop;
                loop {
                    let next = rx.lock().unwrap().recv();
                    let Ok((seq, job)) = next else { return };
                    let mut out = Vec::new();
                    let done = match job {
                        Job::Lines(text) => {
                            let (lines, bad) = parse_lines(&text, &mut out);
                            Ok(Done { head: Vec::new(), ends: false, mapped: map(out), tail: Vec::new(), lines, bad })
                        }
                        Job::Frame(z) => {
                            // (decompressed through a bounded reader: a small frame may expand to any size)
                            let mut text = Vec::new();
                            let read = zstd::stream::read::Decoder::with_buffer(&z[..])
                                .and_then(|d| d.take(MAX_FRAME as u64 + 1).read_to_end(&mut text));
                            let failed = match read {
                                Err(e) => Some(format!("a zstd frame of the dump: {e}")),
                                Ok(_) if text.len() > MAX_FRAME => {
                                    Some(format!("a zstd frame of the dump holds more than {} MB", MAX_FRAME >> 20))
                                }
                                Ok(_) => None,
                            };
                            if let Some(e) = failed {
                                let _ = tx.send((seq, Err(e)));
                                return;
                            }
                            Ok(match (text.iter().position(|&b| b == b'\n'), text.iter().rposition(|&b| b == b'\n')) {
                                (Some(i), Some(j)) => {
                                    let (lines, bad) = parse_lines(&text[i + 1..=j], &mut out);
                                    Done {
                                        head: text[..=i].to_vec(),
                                        ends: true,
                                        mapped: map(out),
                                        tail: text[j + 1..].to_vec(),
                                        lines,
                                        bad,
                                    }
                                }
                                _ => Done { head: text, ends: false, mapped: map(out), tail: Vec::new(), lines: 0, bad: 0 },
                            })
                        }
                    };
                    if tx.send((seq, done)).is_err() {
                        return;
                    }
                }
            });
        }
        drop(to_main);
        // (only the reading threads hold the queue: once they have all stopped, the reader's send fails instead of
        // waiting for room forever)
        drop(parse_rx);
        let mut waiting: BTreeMap<u64, Done<T>> = BTreeMap::new();
        let (mut next, mut lines, mut bad) = (0u64, 0u64, 0u64);
        // the start of a line that a frame cut
        let mut carry: Vec<u8> = Vec::new();
        let joined = |text: &[u8]| -> (u64, u64, Option<T>) {
            let mut out = Vec::new();
            let (l, b) = parse_lines(text, &mut out);
            (l, b, (l > 0).then(|| map(out)))
        };
        let mut failed = None;
        'read: for (seq, done) in main_rx {
            match done {
                Ok(d) => waiting.insert(seq, d),
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            };
            let mut advanced = false;
            while let Some(d) = waiting.remove(&next) {
                lines += d.lines;
                bad += d.bad;
                carry.extend_from_slice(&d.head);
                if carry.len() > MAX_LINE {
                    failed = Some(format!("a line of the dump is longer than {} MB", MAX_LINE >> 20));
                    break 'read;
                }
                if d.ends {
                    let (l, b, m) = joined(&carry);
                    (lines, bad) = (lines + l, bad + b);
                    m.map(&mut each);
                    carry = d.tail;
                }
                each(d.mapped);
                next += 1;
                advanced = true;
            }
            if advanced {
                let (mu, cv) = &*window;
                *mu.lock().unwrap() = next;
                cv.notify_all();
            }
        }
        if let Some(e) = failed {
            // the reader may be waiting for room: let it go before waiting for it
            drop(_stop);
            let _ = reader.join();
            return Err(std::io::Error::other(e));
        }
        let (l, b, m) = joined(&carry);
        (lines, bad) = (lines + l, bad + b);
        m.map(&mut each);
        reader.join().expect("the reading thread")?;
        Ok((lines, bad))
    })
}

fn find(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_extra_names_tsv_and_csv() {
        let tsv = "\u{feff}# comment line\nosm_type\tosm_id\tfield\tvalue\nrelation\t340850\talt_name\tGerona;Girona Old\nR\t340850\tname\tGerona\nway\t42\told_name\tAlte Gasse\nN\t7\tCustom Node\n";
        let (map, rows) = parse_extra_names(tsv).unwrap();
        assert_eq!(rows, 4);
        assert_eq!(
            map.get(&(b'R', 340850)).unwrap(),
            &vec![
                ExtraName { promoted: Some(PROMOTED_LANG_CODE), value: "Gerona".to_string() },
                ExtraName { promoted: None, value: "Girona Old".to_string() },
            ]
        );
        assert_eq!(
            map.get(&(b'W', 42)).unwrap(),
            &vec![ExtraName { promoted: None, value: "Alte Gasse".to_string() }]
        );
        assert_eq!(
            map.get(&(b'N', 7)).unwrap(),
            &vec![ExtraName { promoted: None, value: "Custom Node".to_string() }]
        );

        let csv = "osm_type,osm_id,value\nrelation,99,\"Name, With Comma\"\n";
        let (map2, rows2) = parse_extra_names(csv).unwrap();
        assert_eq!(rows2, 1);
        assert_eq!(
            map2.get(&(b'R', 99)).unwrap(),
            &vec![ExtraName { promoted: None, value: "Name, With Comma".to_string() }]
        );

        assert!(parse_extra_names("bogus\t1\tName\n").is_err());
        assert!(parse_extra_names("relation\t0\tName\n").is_err());
        assert!(parse_extra_names("relation\t1\n").is_err());
    }
}
