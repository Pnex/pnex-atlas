//! The Pelias sanitizers of the `/v1` routes (`pelias/api` `sanitizer/*.js`, MIT).
//! Not ported yet: `geonames_warnings` (it needs `parsed_text`).

use serde_json::{Map, Value, json};
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

use crate::targets::{Mapping, TypeMapping};

#[derive(Debug, Default)]
pub struct Sanitized {
    pub clean: Map<String, Value>,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

/// The parameter groups of `search.js` that `api.defaultParameters` can fill.
const GROUPS: [&[&str]; 10] = [
    &["text"],
    &["size"],
    &["sources"],
    &["layers"],
    &["focus.point.lon", "focus.point.lat"],
    &["boundary.rect.min_lon", "boundary.rect.max_lon", "boundary.rect.min_lat", "boundary.rect.max_lat"],
    &["boundary.circle.lon", "boundary.circle.lat"],
    &["boundary.circle.radius"],
    &["boundary.country"],
    &["boundary.gid"],
];

/// The `expected()` names of the search sanitizers: any other parameter gives a warning.
const EXPECTED: [&str; 19] = [
    "debug",
    "text",
    "size",
    "layers",
    "sources",
    "private",
    "focus.point.lat",
    "focus.point.lon",
    "boundary.circle.lon",
    "boundary.circle.lat",
    "boundary.circle.radius",
    "boundary.rect.min_lat",
    "boundary.rect.max_lat",
    "boundary.rect.min_lon",
    "boundary.rect.max_lon",
    "boundary.country",
    "categories",
    "lang",
    "boundary.gid",
];

/// `sanitizer/_synthesize_analysis.js`: the structured parameters and their name in `parsed_text`.
const STRUCTURED: [(&str, &str); 9] = [
    ("venue", "query"),
    ("address", "address"),
    ("neighbourhood", "neighbourhood"),
    ("borough", "borough"),
    ("locality", "city"),
    ("county", "county"),
    ("region", "state"),
    ("postalcode", "postalcode"),
    ("country", "country"),
];

/// `sanitizer/search.js` on the query parameters, in their order. `defaults` is `api.defaultParameters`.
pub fn search(query: &[(String, String)], accept_language: Option<&str>, tm: &TypeMapping, defaults: &[(&str, &str)]) -> Sanitized {
    sanitize(query, accept_language, tm, defaults, Route::Search)
}

/// `sanitizer/structured_geocoding.js`: as `search`, with the structured parameters in place of `text`, and without
/// `_address_layer_filter`.
pub fn structured(query: &[(String, String)], accept_language: Option<&str>, tm: &TypeMapping, defaults: &[(&str, &str)]) -> Sanitized {
    sanitize(query, accept_language, tm, defaults, Route::Structured)
}

#[derive(PartialEq)]
enum Route {
    Search,
    Autocomplete,
    Structured,
}

/// `sanitizer/autocomplete.js`: as `search`, but `_text_pelias_parser` sanitizes the text and sets `parsed_text`
/// before `_address_layer_filter`.
pub fn autocomplete(query: &[(String, String)], accept_language: Option<&str>, tm: &TypeMapping, defaults: &[(&str, &str)]) -> Sanitized {
    sanitize(query, accept_language, tm, defaults, Route::Autocomplete)
}

fn sanitize(query: &[(String, String)], accept_language: Option<&str>, tm: &TypeMapping, defaults: &[(&str, &str)], route: Route) -> Sanitized {
    let mut s = Sanitized::default();
    let raw = if route == Route::Structured {
        let fields: Vec<[&str; 1]> = STRUCTURED[1..].iter().map(|f| [f.0]).collect();
        let groups: Vec<&[&str]> = fields.iter().map(|f| &f[..]).chain(GROUPS[1..].iter().copied()).collect();
        collect(query, &groups, defaults, &mut s)
    } else {
        collect(query, &GROUPS, defaults, &mut s)
    };
    let get = |k: &str| raw.get(k);

    debug(get("debug"), &mut s);
    match route {
        Route::Search => text(get("text"), &mut s),
        Route::Autocomplete => text_pelias_parser(get("text"), &mut s),
        Route::Structured => synthesize_analysis(&raw, &mut s),
    }
    size(get("size"), &mut s);
    targets("layers", get("layers"), &tm.layer_mapping, &mut s);
    targets("sources", get("sources"), &tm.source_mapping, &mut s);
    if route != Route::Structured {
        address_layer_filter(tm, &mut s);
    }
    sources_and_layers(tm, &mut s);
    s.clean.insert("private".into(), json!(get("private").is_some_and(|v| v == "true" || v == "1")));
    if let Err(e) = geo_search(&raw, &mut s.clean) {
        s.errors.push(e);
    }
    boundary_country(get("boundary.country"), &mut s);
    categories(get("categories"), &mut s);
    boundary_gid(get("boundary.gid"), &mut s);
    for (k, _) in &raw.0 {
        let expected = match route {
            Route::Structured => k != "text" && EXPECTED.contains(&k.as_str()) || STRUCTURED.iter().any(|(f, _)| f == k),
            _ => EXPECTED.contains(&k.as_str()),
        };
        if !expected {
            s.warnings.push(format!("Invalid Parameter: {k}"));
        }
    }
    // `middleware/requestLanguage.js` executes after the sanitizers.
    let lang = request_language(get("lang"), accept_language, &mut s.warnings);
    s.clean.insert("lang".into(), lang_json(&lang));
    // `middleware/sizeCalculator.js`.
    if let Some(n) = s.clean.get("size").and_then(Value::as_i64) {
        s.clean.insert("querySize".into(), json!(20.max(n * 2)));
    }
    // `defer_to_pelias_parser`: it executes when there is no result, also after an error. Pelias then gives its errors
    // two times (pelias/api#1621): keep one of each.
    if route == Route::Search && !s.errors.is_empty() {
        debug(get("debug"), &mut s);
        text_pelias_parser(get("text"), &mut s);
        s.errors = unique(std::mem::take(&mut s.errors).into_iter());
    }
    // `positive_layers` and the other keys stay until the response: `fallback::with_address_layer` reads them to keep
    // the layers of the caller. `envelope` removes them.
    s
}

/// `sanitizer/place.js`, then `requestLanguage`.
pub fn place(query: &[(String, String)], accept_language: Option<&str>, tm: &TypeMapping, defaults: &[(&str, &str)]) -> Sanitized {
    let mut s = Sanitized::default();
    let raw = collect(query, &[&["gid"], &["categories"]], defaults, &mut s);
    debug(raw.get("debug"), &mut s);
    ids(raw.get("ids"), tm, &mut s);
    s.clean.insert("private".into(), json!(raw.get("private").is_some_and(|v| v == "true" || v == "1")));
    if let Some(c) = raw.get("categories") {
        s.clean.insert("categories".into(), json!([]));
        if !c.is_empty() {
            s.warnings.push("Categories filtering not supported on this endpoint, showing results from all categories.".into());
        }
    }
    for (k, _) in &raw.0 {
        if !["debug", "ids", "private", "categories", "lang"].contains(&k.as_str()) {
            s.warnings.push(format!("Invalid Parameter: {k}"));
        }
    }
    let lang = request_language(raw.get("lang"), accept_language, &mut s.warnings);
    s.clean.insert("lang".into(), lang_json(&lang));
    s
}

/// The first copy of each value, in the same order.
fn unique<T: Clone + Eq + std::hash::Hash>(values: impl Iterator<Item = T>) -> Vec<T> {
    let mut seen = std::collections::HashSet::new();
    values.filter(|v| seen.insert(v.clone())).collect()
}

/// `sanitizer/_ids.js`.
fn ids(raw: Option<&str>, types: &TypeMapping, s: &mut Sanitized) {
    const LENGTH: &str = "invalid param 'ids': length must be >0";
    let Some(raw) = raw.filter(|v| !v.is_empty()) else {
        s.errors.push(LENGTH.into());
        return;
    };
    let ids = unique(raw.split(','));
    // Not in Pelias: each id is a read in each Partition. `/nominatim/lookup` needs 100.
    if ids.len() > 100 {
        s.errors.push("invalid param 'ids': length must be <=100".into());
        return;
    }
    if ids.iter().any(|id| id.is_empty()) {
        s.errors.push(LENGTH.into());
    }
    let format = |id: &str| format!("id `{id} is invalid: must be of the format source:layer:id for ex: 'geonames:venue:4163334'");
    let mut clean = Vec::new();
    for raw_id in &ids {
        let parts: Vec<&str> = raw_id.split(':').collect();
        if parts.len() < 3 {
            s.errors.push(format(raw_id));
            continue;
        }
        let (source, layer, id) = (parts[0].to_lowercase(), parts[1].to_lowercase(), parts[2..].join(":"));
        if source.is_empty() || layer.is_empty() || id.is_empty() {
            s.errors.push(format(raw_id));
            continue;
        }
        let Some(full) = TypeMapping::get(&types.source_mapping, &source).and_then(|v| v.first()) else {
            let list = TypeMapping::keys(&types.source_mapping).join(", ");
            s.errors.push(format!("{source} is invalid. It must be one of these values - [{list}]"));
            continue;
        };
        if !types.layers.contains(&layer) {
            s.errors.push(format!("{layer} is invalid. It must be one of these values - [{}]", types.layers.join(", ")));
            continue;
        }
        clean.push(json!({ "source": full, "layer": layer, "id": id }));
    }
    // Pelias sets `clean.ids` only when all the ids are valid.
    if clean.len() == ids.len() {
        s.clean.insert("ids".into(), json!(clean));
    }
}

/// `sanitizer/_debug.js` with `exposeInternalDebugTools` off: the levels 2 and 3 are errors.
fn debug(raw: Option<&str>, s: &mut Sanitized) {
    let Some(raw) = raw.map(str::to_lowercase) else { return };
    s.clean.insert("enableDebug".into(), json!(false));
    s.clean.insert("exposeInternalDebugTools".into(), json!(false));
    let level = match js_number(&raw) {
        n if !n.is_nan() => n,
        _ => match raw.as_str() {
            "false" => 0.0,
            "true" => 1.0,
            "elastic" => 2.0,
            "explain" => 3.0,
            _ => {
                s.errors.push(format!("Unknown debug value: {raw}"));
                return;
            }
        },
    };
    if level >= 2.0 {
        s.errors.push(format!("Debug level not enabled: {raw}"));
    } else if level >= 1.0 {
        s.clean.insert("enableDebug".into(), json!(true));
    }
}

/// `_synthesize_analysis`, `_iso2_to_iso3` and `_city_name_standardizer`.
fn synthesize_analysis(raw: &Raw, s: &mut Sanitized) {
    let mut t = Map::new();
    for (param, name) in STRUCTURED {
        // Not in Pelias: the limit of `text`, because the cost of a phrase is the square of its words.
        let v = parser_text(raw.get(param).unwrap_or("")).split_whitespace().collect::<Vec<_>>().join(" ");
        if !v.is_empty() {
            t.insert(name.into(), json!(v));
        }
    }
    if t.is_empty() {
        let names: Vec<&str> = STRUCTURED.iter().map(|f| f.0).collect();
        s.errors.push(format!("at least one of the following fields is required: {}", names.join(", ")));
    }
    structured_parsed_text(&mut t);
    s.clean.insert("parsed_text".into(), Value::Object(t));
}

/// `_default_parameters` and `_single_scalar_parameters`: one value per key, in the order of the query.
fn collect(query: &[(String, String)], groups: &[&[&str]], defaults: &[(&str, &str)], s: &mut Sanitized) -> Raw {
    // `qs` keeps the first position of a key; a repeated key is an array.
    let mut raw: Vec<(String, Vec<String>)> = Vec::new();
    let (mut arrays, mut objects) = (Vec::new(), Vec::new());
    for (k, v) in query {
        // `size[]` and `size[0]` are arrays, `size[a]` is an object.
        let (key, child) = match k.split_once('[') {
            Some((base, rest)) if !base.is_empty() && rest.contains(']') => (base, rest.split(']').next()),
            _ => (k.as_str(), None),
        };
        match child {
            Some(c) if c.chars().all(|c| c.is_ascii_digit()) => arrays.push(key),
            Some(_) => objects.push(key),
            None => {}
        }
        match raw.iter_mut().find(|(name, _)| name == key) {
            Some((_, vs)) => vs.push(v.clone()),
            None => raw.push((key.to_owned(), vec![v.clone()])),
        }
    }
    for &group in groups {
        if group.iter().all(|p| !raw.iter().any(|(k, _)| k == p)) && group.iter().all(|p| defaults.iter().any(|(k, _)| k == p)) {
            for p in group {
                let v = defaults.iter().find(|(k, _)| k == p).map(|(_, v)| v.to_string()).unwrap_or_default();
                raw.push((p.to_string(), vec![v]));
            }
        }
    }
    raw.retain(|(k, vs)| {
        if objects.contains(&k.as_str()) {
            s.errors.push(format!("'{k}' parameter must be a scalar"));
            return false;
        }
        let array = vs.len() > 1 || arrays.contains(&k.as_str());
        if array {
            s.errors.push(format!("'{k}' parameter can only have one value"));
        }
        !array
    });
    Raw(raw)
}

/// The parameter groups of `reverse.js` that `api.defaultParameters` can fill.
const REVERSE_GROUPS: [&[&str]; 7] =
    [&["size"], &["sources"], &["layers"], &["point.lon", "point.lat"], &["boundary.circle.radius"], &["boundary.country"], &["categories"]];

/// The same groups of `nearby.js`.
const NEARBY_GROUPS: [&[&str]; 7] =
    [&["size"], &["sources"], &["layers"], &["point.lon", "point.lat"], &["boundary.circle.radius"], &["boundary.country"], &["boundary.gid"]];

/// The `expected()` names of the reverse sanitizers. `nearby.js` has `categories` in place of `boundary.gid`.
const REVERSE_EXPECTED: [&str; 13] = [
    "debug",
    "layers",
    "sources",
    "size",
    "private",
    "point.lat",
    "point.lon",
    "boundary.circle.lon",
    "boundary.circle.lat",
    "boundary.circle.radius",
    "boundary.country",
    "lang",
    "boundary.gid",
];

/// `sanitizer/reverse.js` or `sanitizer/nearby.js`, then `requestLanguage` and `sizeCalculator`.
pub fn reverse(query: &[(String, String)], accept_language: Option<&str>, tm: &TypeMapping, defaults: &[(&str, &str)], nearby: bool) -> Sanitized {
    let mut s = Sanitized::default();
    let mut raw = collect(query, if nearby { &NEARBY_GROUPS } else { &REVERSE_GROUPS }, defaults, &mut s);
    debug(raw.get("debug"), &mut s);
    targets("layers", raw.get("layers"), &tm.layer_mapping, &mut s);
    targets("sources", raw.get("sources"), &tm.source_mapping, &mut s);
    sources_and_layers(tm, &mut s);
    geonames_deprecation(&mut s);
    size(raw.get("size"), &mut s);
    s.clean.insert("private".into(), json!(raw.get("private").is_some_and(|v| v == "true" || v == "1")));
    if let Err(e) = geo_reverse(&mut raw, &mut s) {
        s.errors.push(e);
    }
    boundary_country(raw.get("boundary.country"), &mut s);
    if nearby {
        categories(raw.get("categories"), &mut s);
    } else {
        boundary_gid(raw.get("boundary.gid"), &mut s);
        // As `/v1/place`: the property `category`, with no filter. The other APIs read the OSM tag there.
        if raw.get("categories").is_some() {
            s.clean.insert("categories".into(), json!([]));
        }
    }
    for (k, _) in &raw.0 {
        let expected = match k.as_str() {
            "categories" => nearby,
            "boundary.gid" => !nearby,
            k => REVERSE_EXPECTED.contains(&k),
        };
        if !expected {
            s.warnings.push(format!("Invalid Parameter: {k}"));
        }
    }
    let lang = request_language(raw.get("lang"), accept_language, &mut s.warnings);
    s.clean.insert("lang".into(), lang_json(&lang));
    if let Some(n) = s.clean.get("size").and_then(Value::as_i64) {
        s.clean.insert("querySize".into(), json!((if nearby { 20 } else { 2 }).max(n * 2)));
    }
    for key in ["positive_layers", "negative_layers", "positive_sources", "negative_sources"] {
        s.clean.remove(key);
    }
    s
}

/// `sanitizer/_geonames_deprecation.js`.
fn geonames_deprecation(s: &mut Sanitized) {
    const MESSAGE: &str = "coarse /reverse does not support geonames. See https://github.com/pelias/pelias/issues/675 for more info";
    let layers = list(s, "layers").unwrap_or_default();
    if layers.is_empty() || layers.iter().any(|l| matches!(l.as_str(), "address" | "street" | "venue")) {
        return;
    }
    let sources = list(s, "sources").unwrap_or_default();
    if sources == ["geonames"] || sources == ["gn"] {
        s.errors.push(MESSAGE.into());
    } else if sources.iter().any(|x| x == "geonames" || x == "gn") {
        let kept: Vec<String> = sources.into_iter().filter(|x| x != "geonames" && x != "gn").collect();
        s.clean.insert("sources".into(), json!(kept));
        s.warnings.push(MESSAGE.into());
    }
}

/// `sanitizer/_geo_reverse.js`.
fn geo_reverse(raw: &mut Raw, s: &mut Sanitized) -> Result<(), String> {
    if raw.get("boundary.circle.lat").is_some() || raw.get("boundary.circle.lon").is_some() {
        s.warnings.push("boundary.circle.lat/boundary.circle.lon are currently unsupported".into());
    }
    point(raw, "point", &mut s.clean, true)?;
    for d in ["lat", "lon"] {
        let v = s.clean[&format!("point.{d}")].as_f64().unwrap_or(f64::NAN);
        raw.set(&format!("boundary.circle.{d}"), js(v));
    }
    if raw.get("boundary.circle.radius").is_some() {
        coord(raw, "boundary.circle.radius", &mut s.clean)?;
        point(raw, "boundary.circle", &mut s.clean, true)?;
    } else {
        point(raw, "boundary.circle", &mut s.clean, false)?;
    }
    if let Some(r) = s.clean.get("boundary.circle.radius").and_then(Value::as_f64) {
        s.clean.insert("boundary.circle.radius".into(), index::place::js_numbers(&json!(r.clamp(0.00001, 5.0))));
    }
    Ok(())
}

/// `helper/unicode.js` `normalize`.
pub fn normalize(s: &str) -> String {
    // NFKC and the other maps change no ASCII character: only the control characters go. `dedupe` calls it
    // thousands of times a request.
    if s.is_ascii() {
        return s.chars().filter(|c| !c.is_ascii_control()).collect();
    }
    normalize_unicode(s)
}

fn normalize_unicode(s: &str) -> String {
    let unsupported = |c: char| {
        let u = c as u32;
        matches!(u, 0x2070..=0x2BFF | 0x02B0..=0x02FF | 0x1400..=0x167F | 0x1D100..=0x1D1FF | 0x1D400..=0x1D7FF
            | 0x1F1E6..=0x1F1FF | 0x1F300..=0x1F5FF | 0x1F600..=0x1F64F | 0x1F680..=0x1F6FF | 0x1F780..=0x1F7FF | 0x1F900..=0x1F9FF)
    };
    let mark = |c: char| {
        let u = c as u32;
        matches!(u, 0x200D | 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F | 0x3099 | 0x309A)
    };
    let space = |c: char| matches!(c as u32, 0x00A0 | 0x1680 | 0x180E | 0x2000..=0x200B | 0x202F | 0x205F | 0x3000 | 0xFEFF);
    s.nfkc()
        .filter(|c| !matches!(*c as u32, 0x00..=0x1F | 0x7F | 0x80..=0x9F))
        .map(|c| if space(c) { ' ' } else { c })
        // The Parser splits the fields at `’` and not at `'` (pelias/parser#169): one apostrophe for all.
        .map(|c| if matches!(c, '\u{2018}' | '\u{2019}' | '\u{02BC}') { '\'' } else { c })
        .filter(|c| !unsupported(*c) && !mark(*c))
        .collect()
}

/// D179: an address on two lines, or in two cells. `normalize` removes these characters, and "Rue X\n6246" became "Rue X6246".
fn one_line(text: &str) -> String {
    let lines = text.lines().map(|l| l.trim().trim_end_matches(',').trim_end()).filter(|l| !l.is_empty());
    if text.contains(['\n', '\r', '\t']) { lines.collect::<Vec<_>>().join(", ").replace(['\r', '\t'], " ") } else { text.to_owned() }
}

/// `sanitizer/_text.js`.
fn text(raw: Option<&str>, s: &mut Sanitized) {
    const QUOTES: &str = "\"'«»‘’‚‛“”„‟‹›⹂「」『』〝〞〟﹁﹂﹃﹄＂＇｢｣";
    let t = normalize(&one_line(raw.unwrap_or("")));
    let t = t.trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}').trim_matches(|c| QUOTES.contains(c));
    if t.is_empty() {
        s.errors.push("invalid param 'text': text length, must be >0".into());
        return;
    }
    let mut t = t.to_owned();
    if t.encode_utf16().count() > 140 && t.graphemes(true).count() > 140 {
        s.warnings.push("param 'text' truncated to 140 characters".into());
        t = t.graphemes(true).take(140).collect();
    }
    s.clean.insert("text".into(), json!(t));
}

/// `sanitizer/_text_pelias_parser.js`.
fn text_pelias_parser(raw: Option<&str>, s: &mut Sanitized) {
    const TRUNCATED: &str = "param 'text' truncated to 140 characters";
    let normalized = normalize(&one_line(raw.unwrap_or("")));
    let t = parser_text(raw.unwrap_or(""));
    if t.is_empty() {
        s.errors.push("invalid param 'text': text length, must be >0".into());
        return;
    }
    // `geocodeJSON` keeps one of each warning.
    if t.len() < normalized.trim().len() && !s.warnings.iter().any(|w| w == TRUNCATED) {
        s.warnings.push(TRUNCATED.into());
    }
    s.clean.insert("parser".into(), json!("pelias"));
    s.clean.insert("parsed_text".into(), Value::Object(crate::pelias_parser::address_text(&t)));
    s.clean.insert("text".into(), json!(t));
}

/// The text of `_text_pelias_parser.js` (sanitizer `defer_to_pelias_parser`): normalized, trimmed and cut to 140
/// characters as in `text`, but the quotes stay.
pub fn parser_text(raw: &str) -> String {
    let t = normalize(&one_line(raw));
    let t = t.trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}');
    if t.encode_utf16().count() > 140 && t.graphemes(true).count() > 140 { t.graphemes(true).take(140).collect() } else { t.to_owned() }
}

/// JavaScript `parseInt(s, 10)`.
fn parse_int(s: &str) -> Option<i64> {
    let t = s.trim_start();
    let (sign, digits) = match t.strip_prefix('-') {
        Some(r) => (-1, r),
        None => (1, t.strip_prefix('+').unwrap_or(t)),
    };
    let end = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
    digits[..end].parse::<i64>().ok().map(|n| sign * n)
}

/// `sanitizer/_size.js` with the defaults 1, 40 and 10.
fn size(raw: Option<&str>, s: &mut Sanitized) {
    let n = match raw.and_then(parse_int) {
        None => 10,
        Some(n) if n > 40 => {
            s.warnings.push("out-of-range integer 'size', using MAX_SIZE".into());
            40
        }
        Some(n) if n < 1 => {
            s.warnings.push("out-of-range integer 'size', using MIN_SIZE".into());
            1
        }
        Some(n) => n,
    };
    s.clean.insert("size".into(), json!(n));
}

const UNDEFINED: &str = "\u{0}undefined";

/// `sanitizer/_targets.js`.
fn targets(param: &str, raw: Option<&str>, map: &Mapping, s: &mut Sanitized) {
    let Some(raw) = raw else { return };
    let valid = TypeMapping::keys(map).join(",");
    let raw: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if raw.is_empty() {
        s.errors.push(format!("{param} parameter cannot be an empty string. Valid options: {valid}"));
        return;
    }
    let targets = unique(raw.split(',').map(str::to_lowercase));
    let positive: Vec<&str> = targets.iter().filter(|t| !t.starts_with('-')).map(String::as_str).collect();
    let negative: Vec<&str> = targets.iter().filter_map(|t| t.strip_prefix('-')).collect();
    let before = s.errors.len();
    for t in positive.iter().chain(&negative) {
        if TypeMapping::get(map, t).is_none() {
            s.errors.push(format!("'{t}' is an invalid {param} parameter. Valid options: {valid}"));
        }
    }
    let expand = |ts: &[&str]| {
        let mut out: Vec<String> = Vec::new();
        for t in ts {
            // An unknown target expands to `undefined` in JavaScript: it stays in the lists as `UNDEFINED`.
            for e in TypeMapping::get(map, t).cloned().unwrap_or_else(|| vec![UNDEFINED.to_owned()]) {
                if !out.contains(&e) {
                    out.push(e);
                }
            }
        }
        out
    };
    let (pos, neg) = (expand(&positive), expand(&negative));
    let all = expand(&TypeMapping::keys(map));
    let start = if positive.is_empty() { all } else { pos.clone() };
    let fin: Vec<String> = start.into_iter().filter(|t| !neg.contains(t)).collect();
    if fin.is_empty() {
        s.errors.push(format!(
            "{param} contains positive and negative options in a combination that results in an empty list. Please chose a different combination"
        ));
    }
    s.clean.insert(format!("positive_{param}"), json!(pos));
    s.clean.insert(format!("negative_{param}"), json!(neg));
    if s.errors.len() == before {
        s.clean.insert(param.into(), json!(fin));
    }
}

fn list(s: &Sanitized, key: &str) -> Option<Vec<String>> {
    s.clean.get(key)?.as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
}

/// `_iso2_to_iso3` and `_city_name_standardizer` on the `parsed_text` of `/v1/search/structured`.
/// shortcut: the ISO table of `isocountry`, as `boundary_country`.
fn structured_parsed_text(t: &mut Map<String, Value>) {
    if let Some(c) = t.get("country").and_then(Value::as_str)
        && c.len() == 2
        && let Ok(code) = isocountry::CountryCode::for_alpha2_caseless(c)
    {
        t.insert("country".into(), json!(code.alpha3()));
    }
    if let Some(city) = t.get("city").and_then(Value::as_str).filter(|c| !c.is_empty()) {
        let city = city.to_lowercase();
        static PERIODS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"\b(mt|ft)\.").expect("regex"));
        static MOUNT_FORT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"\b(mt|ft)\b").expect("regex"));
        static SPACES: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"\s+").expect("regex"));
        let periods = PERIODS.replace_all(&city, "$1 ").into_owned();
        let mount_fort = MOUNT_FORT.replace_all(&periods, |c: &regex::Captures| if &c[1] == "mt" { "mount" } else { "fort" }).into_owned();
        // `replace(/\s+/, ' ')` has no `g` flag: only the first run of white space.
        let city = SPACES.replacen(&mount_fort, 1, " ").trim_end().to_owned();
        t.insert("city".into(), json!(city));
    }
}

/// `sanitizer/_address_layer_filter.js`. The input is the `subject` of `parsed_text` (autocomplete), else the text.
fn address_layer_filter(tm: &TypeMapping, s: &mut Sanitized) {
    const WARNING: &str = "performance optimization: excluding 'address' layer";
    if list(s, "positive_layers").is_some_and(|l| !l.is_empty()) {
        return;
    }
    let Some(text) = s.clean.get("text").and_then(Value::as_str).filter(|t| !t.is_empty()) else { return };
    let t = s.clean.get("parsed_text").and_then(Value::as_object);
    let get = |k: &str| t.and_then(|t| t.get(k)).and_then(Value::as_str);
    let input = match (get("subject"), get("housenumber"), get("street")) {
        (Some(subject), _, _) => subject.to_owned(),
        (None, Some(number), Some(street)) => format!("{number} {street}"),
        _ => text.to_owned(),
    };
    let words = input.split(char::is_whitespace).filter(|w| !w.is_empty()).count();
    // The numerals of the street (`6 Ru`) do not count.
    let rest = get("street").map_or(input.clone(), |street| input.replacen(street, "", 1));
    let numeral = rest.chars().any(|c| c.is_ascii_digit());
    if words >= 2 && numeral {
        return;
    }
    match list(s, "sources").filter(|l| !l.is_empty()) {
        None => {
            let layers = list(s, "layers").filter(|l| !l.is_empty()).unwrap_or_else(|| tm.layers.clone());
            s.clean.insert("layers".into(), json!(layers.into_iter().filter(|l| l != "address").collect::<Vec<_>>()));
            s.warnings.push(WARNING.into());
        }
        Some(sources) => {
            let mut source_layers: Vec<String> = Vec::new();
            for l in sources.iter().filter_map(|src| TypeMapping::get(&tm.layers_by_source, src)).flatten() {
                if !source_layers.contains(l) {
                    source_layers.push(l.clone());
                }
            }
            if source_layers.len() < 2 || !source_layers.iter().any(|l| l == "address") {
                return;
            }
            let possible: Vec<String> = source_layers.into_iter().filter(|l| l != "address").collect();
            let layers = match list(s, "layers").filter(|l| l.len() > 1) {
                Some(l) => l.into_iter().filter(|x| possible.contains(x)).collect(),
                None => possible,
            };
            s.clean.insert("layers".into(), json!(layers));
            s.warnings.push(WARNING.into());
        }
    }
}

/// `sanitizer/_sources_and_layers.js`.
fn sources_and_layers(tm: &TypeMapping, s: &mut Sanitized) {
    let (Some(layers), Some(sources)) = (list(s, "layers"), list(s, "sources")) else { return };
    let mut errors = Vec::new();
    let mut any = false;
    for source in &sources {
        let for_source = TypeMapping::get(&tm.layers_by_source, source);
        for layer in &layers {
            if for_source.is_some_and(|l| l.contains(layer)) {
                any = true;
            } else {
                errors.push(format!(
                    "You have specified both the `sources` and `layers` parameters in a combination that will return no results: the {source} source has nothing in the {layer} layer"
                ));
            }
        }
    }
    if !any {
        s.errors.extend(errors);
    }
}

/// The query parameters after `single_scalar_parameters`: one value per key.
struct Raw(Vec<(String, Vec<String>)>);

impl Raw {
    fn set(&mut self, k: &str, v: String) {
        match self.0.iter_mut().find(|(key, _)| key == k) {
            Some((_, vs)) => *vs = vec![v],
            None => self.0.push((k.to_owned(), vec![v])),
        }
    }
    fn get(&self, k: &str) -> Option<&str> {
        self.0.iter().find(|(key, _)| key == k).map(|(_, v)| v[0].as_str())
    }
}

/// JavaScript `parseFloat`: the longest number at the start, after the white space.
pub fn parse_float(s: &str) -> f64 {
    let t = s.trim_start();
    let b = t.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    if t[i..].starts_with("Infinity") {
        return if t.starts_with('-') { f64::NEG_INFINITY } else { f64::INFINITY };
    }
    let digits = |i: &mut usize| {
        let start = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i > start
    };
    let mut ok = digits(&mut i);
    if i < b.len() && b[i] == b'.' {
        let mut j = i + 1;
        if digits(&mut j) || ok {
            ok = true;
            i = j;
        }
    }
    if !ok {
        return f64::NAN;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut j = i + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            j += 1;
        }
        if digits(&mut j) {
            i = j;
        }
    }
    t[..i].parse().unwrap_or(f64::NAN)
}

/// A JavaScript number in a message: `50` and not `50.0`.
fn js(n: f64) -> String {
    if n.is_nan() { "NaN".into() } else { format!("{n}") }
}

/// `sanitizer/_groups.js`: all the keys, none of them, or an error.
fn group(raw: &Raw, keys: &[String], required: bool) -> Result<bool, String> {
    let n = keys.iter().filter(|k| raw.get(k).is_some()).count();
    if n == keys.len() {
        return Ok(true);
    }
    if n == 0 && !required {
        return Ok(false);
    }
    let adjective = if keys.len() > 2 { "all" } else { "both" };
    Err(format!("parameters {} and {} must {adjective} be specified", keys[..keys.len() - 1].join(", "), keys[keys.len() - 1]))
}

fn coord(raw: &Raw, key: &str, clean: &mut Map<String, Value>) -> Result<f64, String> {
    let v = parse_float(raw.get(key).unwrap_or(""));
    if !v.is_finite() {
        return Err(format!("missing param '{key}'"));
    }
    clean.insert(key.into(), index::place::js_numbers(&json!(v)));
    Ok(v)
}

/// `sanitizer/wrap.js`.
fn wrap(lat: f64, lon: f64) -> (f64, f64) {
    let quadrant = ((lat.abs() / 90.0).floor() as i64) % 4;
    let pole = if lat > 0.0 { 90.0 } else { -90.0 };
    let offset = lat % 90.0;
    let (lat2, mut lon2) = match quadrant {
        0 => (offset, lon),
        1 => (pole - offset, lon + 180.0),
        2 => (-offset, lon + 180.0),
        _ => (-pole + offset, lon),
    };
    if lon2 > 180.0 || lon2 <= -180.0 {
        lon2 -= ((lon2 + 180.0) / 360.0).floor() * 360.0;
    }
    (lat2, lon2)
}

fn point(raw: &Raw, prefix: &str, clean: &mut Map<String, Value>, required: bool) -> Result<(), String> {
    let keys = [format!("{prefix}.lat"), format!("{prefix}.lon")];
    if !group(raw, &keys, required)? {
        return Ok(());
    }
    let (lat, lon) = wrap(coord(raw, &keys[0], clean)?, coord(raw, &keys[1], clean)?);
    clean.insert(keys[0].clone(), index::place::js_numbers(&json!(lat)));
    clean.insert(keys[1].clone(), index::place::js_numbers(&json!(lon)));
    Ok(())
}

/// `sanitizer/_geo_search.js` (`_geo_common.js`): the first error stops it.
fn geo_search(raw: &Raw, clean: &mut Map<String, Value>) -> Result<(), String> {
    point(raw, "focus.point", clean, false)?;
    let p = "boundary.rect";
    let keys: Vec<String> = ["min_lat", "max_lat", "min_lon", "max_lon"].iter().map(|k| format!("{p}.{k}")).collect();
    if group(raw, &keys, false)? {
        let v = |k: &str| parse_float(raw.get(&format!("{p}.{k}")).unwrap_or(""));
        for d in ["lat", "lon"] {
            let (max, min) = (v(&format!("max_{d}")), v(&format!("min_{d}")));
            if max <= min {
                return Err(format!("{p}.min_{d} ({}) must be less than {p}.max_{d} ({})", js(min), js(max)));
            }
        }
        for (d, range) in [("lat", 90.0), ("lon", 180.0)] {
            for m in ["min", "max"] {
                let x = v(&format!("{m}_{d}"));
                if x.abs() > range {
                    return Err(format!("{p}.{m}_{d} value {} is outside range -{range},{range}", js(x)));
                }
            }
        }
        for k in &keys {
            coord(raw, k, clean)?;
        }
    }
    if raw.get("boundary.circle.radius").is_some() {
        coord(raw, "boundary.circle.radius", clean)?;
        point(raw, "boundary.circle", clean, true)
    } else {
        point(raw, "boundary.circle", clean, false)
    }
}

/// `sanitizer/_boundary_country.js`.
fn boundary_country(raw: Option<&str>, s: &mut Sanitized) {
    let Some(raw) = raw else { return };
    if raw.is_empty() {
        s.errors.push("boundary.country is not a string".into());
        return;
    }
    // shortcut: the ISO table of `isocountry`, not the 249 codes of `helper/iso3166.js`; compare them if a code differs.
    let iso3 = |c: &str| isocountry::CountryCode::for_alpha2_caseless(c).or_else(|_| isocountry::CountryCode::for_alpha3_caseless(c)).ok().map(|c| c.alpha3());
    let countries = unique(raw.split(',').filter(|c| !c.is_empty()));
    let invalid: Vec<&&str> = countries.iter().filter(|c| iso3(c).is_none()).collect();
    if countries.is_empty() {
        s.errors.push("boundary.country is empty".into());
    } else if !invalid.is_empty() {
        s.errors.extend(invalid.iter().map(|c| format!("{c} is not a valid ISO2/ISO3 country code")));
    } else {
        s.clean.insert("boundary.country".into(), json!(unique(countries.iter().filter_map(|c| iso3(c)))));
    }
}

/// `sanitizer/_categories.js` with all the categories valid.
fn categories(raw: Option<&str>, s: &mut Sanitized) {
    let Some(raw) = raw else { return };
    let cats = unique(raw.split(',').map(|c| c.to_lowercase().trim().to_owned()).filter(|c| !c.is_empty()));
    if cats.is_empty() {
        s.warnings.push("Categories parameter left blank, showing results from all categories.".into());
    }
    s.clean.insert("categories".into(), json!(cats));
}

/// `sanitizer/_boundary_gid.js`: `clean` keeps the id part.
fn boundary_gid(raw: Option<&str>, s: &mut Sanitized) {
    let Some(raw) = raw else { return };
    if raw.is_empty() {
        s.errors.push("boundary.gid is not a string".into());
        return;
    }
    let fields: Vec<&str> = raw.split(':').filter(|x| !x.is_empty()).collect();
    if (3..5).contains(&fields.len()) {
        s.clean.insert("boundary.gid".into(), json!(fields[2..].join(":")));
    } else {
        s.errors.push(format!("{raw} does not follow source:layer:id format"));
    }
}

/// The languages with an ISO 639-1 code (`iso-639-3` 1.2.0, MIT, Titus Wormer): [639-1, name, 639-3].
static LANGUAGES: std::sync::LazyLock<Vec<(String, String, String)>> =
    std::sync::LazyLock::new(|| serde_json::from_str(include_str!("data/languages.json")).expect("valid languages"));

/// The best language of a `locale` 0.1.0 list (`Accept-Language` form): the first one, by `q` score, whose
/// language part has an ISO 639-1 code.
fn best_locale(list: &str) -> Option<&'static (String, String, String)> {
    let mut locales: Vec<(String, f64)> = list
        .split(',')
        .map(|item| {
            let (locale, q) = item.split_once(';').map_or((item, None), |(l, q)| (l, Some(q)));
            // `Locale`: the first run of ASCII letters is the language.
            let language = locale.trim().split(|c: char| !c.is_ascii_alphabetic()).find(|s| !s.is_empty()).unwrap_or("").to_lowercase();
            // `+q[2..] or 0`: a bad number gives 0.
            let score = q.map_or(1.0, |q| q.get(2..).map(js_number).filter(|v| !v.is_nan()).unwrap_or(0.0));
            (language, score)
        })
        .collect();
    locales.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    locales.iter().find_map(|(l, _)| LANGUAGES.iter().find(|(c, _, _)| c == l))
}

/// JavaScript unary `+` on a string: the whole string, trimmed, is a number, or `NaN`.
fn js_number(s: &str) -> f64 {
    let t = s.trim();
    if t.is_empty() {
        return 0.0;
    }
    match parse_float(t) {
        v if v.is_nan() => f64::NAN,
        // `parseFloat` stops at the first bad character; `+` needs the whole string.
        v if t.parse::<f64>().is_ok() || t.trim_start_matches(['+', '-']) == "Infinity" => v,
        _ => f64::NAN,
    }
}

/// `middleware/requestLanguage.js`: the `lang` parameter, then the `Accept-Language` header, then English.
pub fn request_language(lang: Option<&str>, header: Option<&str>, warnings: &mut Vec<String>) -> index::place::Lang {
    let found = |l: &(String, String, String), via: &str| index::place::Lang { name: l.1.clone(), iso6391: l.0.clone(), iso6393: l.2.clone(), via: via.into() };
    for (value, via, warning) in
        [(lang, "querystring", "invalid language provided via querystring"), (header, "header", "invalid language provided via header")]
    {
        let Some(v) = value.filter(|v| !v.is_empty()) else { continue };
        match best_locale(v) {
            Some(l) => return found(l, via),
            None => warnings.push(warning.into()),
        }
    }
    let en = LANGUAGES.iter().find(|(c, _, _)| c == "en").expect("English");
    found(en, "default")
}

/// The `lang` object of `geocoding.query`.
pub fn lang_json(l: &index::place::Lang) -> Value {
    json!({ "name": l.name, "iso6391": l.iso6391, "iso6393": l.iso6393, "via": l.via, "defaulted": l.defaulted() })
}

#[cfg(test)]
mod address_filter_tests {
    use std::collections::BTreeMap;

    use crate::targets::TypeMapping;

    #[test]
    fn street_numerals_do_not_count() {
        let c: BTreeMap<(String, String), u64> =
            [("openaddresses", "address"), ("openstreetmap", "street")].into_iter().map(|(s, l)| ((s.to_owned(), l.to_owned()), 1)).collect();
        let tm = TypeMapping::from_counts(&c);
        let layers = |text: &str, autocomplete: bool| {
            let q = [("text".to_owned(), text.to_owned())];
            let s = if autocomplete { super::autocomplete(&q, None, &tm, &[]) } else { super::search(&q, None, &tm, &[]) };
            s.clean.get("layers").cloned()
        };
        // The Parser reads "6 Ru" as a street: no house number, so no address.
        assert_eq!(layers("6 Ru", true), Some(serde_json::json!(["street"])));
        assert_eq!(layers("6 Ru", false), None);
        assert_eq!(layers("6 Rue Neuve", true), None);
    }

    #[test]
    fn structured_parsed_text() {
        let mut t = serde_json::json!({"country": "be", "city": "Mt.  Saint  Ft Guibert "}).as_object().unwrap().clone();
        super::structured_parsed_text(&mut t);
        assert_eq!(t["country"], "BEL");
        // Only the first run of white space, as `replace(/\s+/, ' ')`.
        assert_eq!(t["city"], "mount saint  fort guibert");
    }
}

#[cfg(test)]
mod tests {
    use crate::targets::TypeMapping;

    fn pairs(q: &str) -> Vec<(String, String)> {
        q.split('&').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.to_owned(), v.to_owned())).collect()
    }

    fn types() -> TypeMapping {
        let counts = [(("openaddresses", "address"), 2), (("openstreetmap", "venue"), 1)];
        TypeMapping::from_counts(&counts.into_iter().map(|((s, l), n)| ((s.to_owned(), l.to_owned()), n)).collect())
    }

    #[test]
    fn ids_errors_as_pelias() {
        let ids = |q: &str| super::place(&pairs(q), None, &types(), &[]);
        let ok = ids("ids=OSM:venue:way/1,oa:address:be/x:1,OSM:venue:way/1");
        assert_eq!(ok.clean["ids"].as_array().unwrap().len(), 2);
        assert_eq!(ok.clean["ids"][1], serde_json::json!({ "source": "openaddresses", "layer": "address", "id": "be/x:1" }));
        let many = (0..101).map(|n| format!("osm:venue:{n}")).collect::<Vec<_>>().join(",");
        assert_eq!(ids(&format!("ids={many}")).errors, ["invalid param 'ids': length must be <=100"]);
        let country = super::search(&pairs("text=gare&boundary.country=fr,FR,fra,be"), None, &types(), &[]);
        assert_eq!(country.clean["boundary.country"], serde_json::json!(["FRA", "BEL"]));
        let long = super::structured(&pairs(&format!("address={}", "a".repeat(500))), None, &types(), &[]);
        assert_eq!(long.clean["parsed_text"]["address"].as_str().unwrap().len(), 140);
        let bad = ids("ids=a,,b");
        assert!(!bad.clean.contains_key("ids"));
        assert_eq!(bad.errors[0], "invalid param 'ids': length must be >0");
        assert_eq!(bad.errors[1], "id `a is invalid: must be of the format source:layer:id for ex: 'geonames:venue:4163334'");
    }

    #[test]
    fn errors_as_pelias() {
        let search = |q: &str| super::search(&pairs(q), None, &types(), &[]);
        // The Parser step reads `debug` and `text` a second time after an error: one of each error stays.
        assert_eq!(search("text=gare&debug=2").errors, ["Debug level not enabled: 2"]);
        assert_eq!(search("text=gare&debug=foo").errors, ["Unknown debug value: foo"]);
        assert_eq!(search("text=").errors, ["invalid param 'text': text length, must be >0"]);
        // The layers of the caller stay for the steps that add the `address` layer again.
        assert!(crate::fallback::with_address_layer(&search("text=Namur&layers=venue").clean).contains_key("layers"));
        assert!(!crate::fallback::with_address_layer(&search("text=Namur").clean).contains_key("layers"));
        assert_eq!(search("text=gare&size[a]=1").errors, ["'size' parameter must be a scalar"]);
        assert_eq!(search("text=gare&size[]=1").errors, ["'size' parameter can only have one value"]);
        assert_eq!(search("text=\"").clean["text"], "\"");
        assert_eq!(search("text=1 Rue X,\r\n\r\n6246\tBech\n").clean["text"], "1 Rue X, 6246 Bech");
        assert_eq!(search("text=gare&debug=1").clean["enableDebug"], true);
        let nearby = super::reverse(&pairs("point.lat=1&point.lon=1&size=1&boundary.gid=x"), None, &types(), &[], true);
        assert_eq!((nearby.clean["querySize"].as_i64(), nearby.warnings), (Some(20), vec!["Invalid Parameter: boundary.gid".to_owned()]));
        let structured = super::structured(&pairs("text=gare"), None, &types(), &[]);
        assert_eq!((structured.errors.len(), structured.warnings), (1, vec!["Invalid Parameter: text".to_owned()]));
    }

    #[test]
    fn typographic_apostrophe() {
        assert_eq!(super::normalize("Rue de l\u{2019}\u{e9}glise"), "Rue de l'\u{e9}glise");
        assert_eq!(super::normalize("St. George\u{2018}s"), "St. George's");
    }

    #[test]
    fn ascii_normalize_as_unicode() {
        let all: String = (0u8..128).map(char::from).collect();
        for t in [all.as_str(), "Rue de la Loi 16", "a\tb\u{7f}c", ""] {
            assert_eq!(super::normalize(t), super::normalize_unicode(t));
        }
    }
}
