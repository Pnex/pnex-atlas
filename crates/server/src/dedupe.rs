//! `middleware/dedupe.js` and `helper/diffPlaces.js` (`pelias/api`, MIT) on the stored Places.
//! shortcut: no Geonames rules (`isGeonamesConcordanceSame`, `isGeonamesWithSelfParent`); add them with the Geonames Source.

use serde_json::Value;

/// `helper/placeTypes.js`.
const PLACE_TYPES: [&str; 15] = [
    "ocean",
    "marinearea",
    "continent",
    "empire",
    "country",
    "dependency",
    "macroregion",
    "region",
    "macrocounty",
    "county",
    "localadmin",
    "locality",
    "borough",
    "neighbourhood",
    "postalcode",
];

/// `layerPreferences` of `diffPlaces.js`.
const LAYER_PREFERENCES: [&str; 9] = ["country", "locality", "localadmin", "county", "region", "neighbourhood", "macrocounty", "macroregion", "empire"];

/// `canonical_sources` of the default `pelias/config`.
const CANONICAL_SOURCES: [&str; 4] = ["whosonfirst", "openstreetmap", "openaddresses", "geonames"];

/// `getCanonicalLayers()`: the layers of the canonical sources in the default `pelias/config`.
const CANONICAL_LAYERS: [&str; 21] = [
    "continent",
    "empire",
    "country",
    "dependency",
    "macroregion",
    "region",
    "locality",
    "localadmin",
    "macrocounty",
    "county",
    "macrohood",
    "borough",
    "neighbourhood",
    "microhood",
    "disputed",
    "venue",
    "postalcode",
    "ocean",
    "marinearea",
    "address",
    "street",
];

/// `remove-accents` 0.4.2 (MIT, Tyler Sanders): its map, in its order.
static ACCENTS: std::sync::LazyLock<Vec<(String, String)>> =
    std::sync::LazyLock::new(|| serde_json::from_str(include_str!("data/accents.json")).expect("valid accents"));

fn remove_accents(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        // The regular expression of `remove-accents` tries the keys in their order.
        match (!c.is_ascii()).then(|| ACCENTS.iter().find(|(k, _)| rest.starts_with(k.as_str()))).flatten() {
            Some((k, v)) => {
                out.push_str(v);
                rest = &rest[k.len()..];
            }
            None => {
                out.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    out
}

/// `normalizeString`.
fn normalize_string(s: &str) -> String {
    let lower = remove_accents(&crate::sanitize::normalize(s)).to_lowercase();
    // `split(/[ ,-.]+/).join(' ')`: each run of the space and of `,` to `.` becomes one space.
    let mut out = String::with_capacity(lower.len());
    for c in lower.chars() {
        if matches!(c, ' ' | ',' | '-' | '.') {
            if !out.ends_with(' ') {
                out.push(' ');
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// `field.getArrayValue` then `getStringValue` of each value.
fn strings(v: Option<&Value>) -> Vec<String> {
    let s = |v: &Value| match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Array(a) => a.first().map_or(String::new(), |x| x.as_str().unwrap_or("").to_owned()),
        _ => String::new(),
    };
    match v {
        Some(Value::Array(a)) => a.iter().map(s).collect(),
        Some(Value::Null) | None => vec![],
        Some(Value::String(x)) if x.is_empty() => vec![],
        Some(x) => vec![s(x)],
    }
}

/// `isPropertyDifferent`: `None` is a missing property.
fn property_different(a: Option<&Value>, b: Option<&Value>, normalizer: &dyn Fn(&str) -> String) -> bool {
    if a.is_none() && b.is_none() {
        return false;
    }
    let (a, b) = (strings(a), strings(b));
    // Two equal values stay equal after `normalizer`: no normalization for the usual case.
    if a.iter().any(|x| b.contains(x)) {
        return false;
    }
    let bs: Vec<String> = b.iter().map(|x| normalizer(x)).collect();
    !a.iter().any(|x| bs.contains(&normalizer(x)))
}

pub fn layer(p: &Value) -> &str {
    p["gid"].as_str().and_then(|g| g.split(':').nth(1)).unwrap_or("")
}

/// The layer, but `venue` for a layer of the operator (D180).
pub fn kind(layer: &str) -> &str {
    if ["address", "street"].contains(&layer) || crate::targets::COARSE.contains(&layer) { layer } else { "venue" }
}

fn source(p: &Value) -> &str {
    p["gid"].as_str().and_then(|g| g.split(':').next()).unwrap_or("")
}

fn country_a(p: &Value) -> &str {
    p["parent"]["country"][0]["abbr"].as_str().unwrap_or("")
}

/// D177: not as Pelias. A square, a stop or an industrial area is often a venue and a street with one name: the user sees the
/// same label two times. The point of a street is its middle, thus the two are not at one place.
fn is_near(a: &Value, b: &Value) -> bool {
    let at = |p: &Value| Some((p["center"][1].as_f64()?, p["center"][0].as_f64()?));
    at(a).zip(at(b)).is_some_and(|(a, b)| crate::geolib_distance(a.0, a.1, b.0, b.1) <= 300.0)
}

fn layer_different(a: &Value, b: &Value) -> bool {
    let (la, lb) = (layer(a), layer(b));
    if la == lb {
        return false;
    }
    // D168: not as Pelias. The city of Luxembourg is not a copy of the country.
    if la == "country" || lb == "country" {
        return true;
    }
    if matches!((la, lb), ("street", "venue") | ("venue", "street")) {
        return !is_near(a, b);
    }
    let loose = |l: &str| l == "venue" || !CANONICAL_LAYERS.contains(&l);
    !(loose(la) && loose(lb) || LAYER_PREFERENCES.contains(&la) && LAYER_PREFERENCES.contains(&lb))
}

/// The `<placetype>_id` values of the Pelias `parent`.
fn parent_ids(p: &Value, pt: &str) -> Option<Value> {
    p["parent"].get(pt).map(|refs| refs.as_array().map_or(Value::Null, |a| a.iter().map(|r| r["id"].clone()).collect()))
}

fn parent_different(a: &Value, b: &Value) -> bool {
    // A Place with no parent has an empty object: Elasticsearch stores `null`, which is not a plain object.
    let parents = |p: &Value| p["parent"].as_object().is_some_and(|m| m.keys().any(|k| k != "source_city"));
    if !parents(a) || !parents(b) {
        return false;
    }
    let us_state = |p: &Value| country_a(p) == "USA" && layer(p) == "region";
    if (us_state(a) || us_state(b)) && !(us_state(a) && us_state(b)) {
        return true;
    }
    let postal = layer(a) == "postalcode" && layer(b) == "postalcode";
    let rank = |p: &Value| PLACE_TYPES.iter().position(|pt| *pt == layer(p)).map_or(f64::INFINITY, |r| r as f64);
    let (r1, r2) = (rank(a), rank(b));
    let max = if r1 == r2 && r1.is_finite() { r1 - 1.0 } else { r1.min(r2) };
    let (pa, pb) = (&a["parent"], &b["parent"]);
    PLACE_TYPES.iter().enumerate().any(|(r, pt)| {
        if r as f64 > max || postal && !matches!(*pt, "country" | "dependency") {
            return false;
        }
        // No parent of this placetype, or one equal id: not different, without the copy and the normalization of
        // `property_different`.
        match (pa.get(*pt), pb.get(*pt)) {
            (None, None) => return false,
            (Some(Value::Array(x)), Some(Value::Array(y))) if x.iter().any(|r| y.iter().any(|q| r["id"] == q["id"])) => return false,
            _ => {}
        }
        property_different(parent_ids(a, pt).as_ref(), parent_ids(b, pt).as_ref(), &normalize_string)
    })
}

/// `layerDependentNormalization`.
fn layer_normalized(name: &str, layer: &str) -> String {
    let words: &[&str] = match layer {
        "region" => &["state"],
        "county" => &["county"],
        "locality" | "localadmin" => &["city", "town", "township"],
        _ => return name.to_owned(),
    };
    let mut n = name.to_owned();
    for w in words {
        n = strip_word(&n, w);
    }
    n.trim().to_owned()
}

/// `.replace(/^<w>\sof(?!\s?the)\s?(.*)$/i, '$1').replace(/^(.*)\s<w>$/i, '$1')`.
fn strip_word(name: &str, w: &str) -> String {
    let lower = name.to_lowercase();
    let mut n = name.to_owned();
    if lower.len() == name.len() && lower.starts_with(w) {
        let rest = &name[w.len()..];
        let mut chars = rest.chars();
        if chars.next().is_some_and(char::is_whitespace) {
            let after_ws = chars.as_str();
            if after_ws.to_lowercase().starts_with("of") {
                let tail = &after_ws[2..];
                let skip = tail.chars().next().filter(|c| c.is_whitespace()).map_or(0, char::len_utf8);
                if !tail[skip..].to_lowercase().starts_with("the") && !tail.to_lowercase().starts_with("the") {
                    n = tail[skip..].to_owned();
                }
            }
        }
    }
    let lower = n.to_lowercase();
    if lower.len() == n.len() && lower.ends_with(w) && n.len() > w.len() {
        let head = &n[..n.len() - w.len()];
        if head.chars().last().is_some_and(char::is_whitespace) {
            n = head[..head.len() - head.chars().last().map_or(0, char::len_utf8)].to_owned();
        }
    }
    n
}

fn name_different(a: &Value, b: &Value, lang: Option<&str>) -> bool {
    let (Some(n1), Some(n2)) = (a["name"].as_object(), b["name"].as_object()) else { return false };
    let norm = |n: &serde_json::Map<String, Value>, l: &str| -> serde_json::Map<String, Value> {
        n.iter().map(|(k, v)| (k.clone(), strings(Some(v)).iter().map(|x| layer_normalized(x, l)).collect())).collect()
    };
    let (n1, n2) = (norm(n1, layer(a)), norm(n2, layer(b)));
    for (x, y) in [(&n1, &n2), (&n2, &n1)] {
        for (_, values) in y.iter() {
            // `{[lang]: names1.default}` always has the key, even with no value.
            let same = |other: Option<&Value>| !property_different(Some(other.unwrap_or(&Value::Null)), Some(values), &normalize_string);
            if same(x.get("default")) || lang.is_some_and(|l| same(x.get(l))) {
                return false;
            }
        }
    }
    true
}

fn address_different(a: &Value, b: &Value) -> bool {
    let (Some(a1), Some(a2)) = (a["address"].as_object(), b["address"].as_object()) else { return false };
    if property_different(a1.get("number"), a2.get("number"), &normalize_string) || property_different(a1.get("street"), a2.get("street"), &normalize_string) {
        return true;
    }
    if a1.contains_key("zip") && a2.contains_key("zip") {
        let first_word = |s: &str| normalize_string(s).split(' ').next().unwrap_or("").to_owned();
        let usa = country_a(a) == "USA" && country_a(b) == "USA";
        return property_different(a1.get("zip"), a2.get("zip"), if usa { &first_word } else { &normalize_string });
    }
    false
}

/// D86: the Build makes an OSM `locality` only if WOF does not have the town. "Xinxiang" is a county 13 km from its city.
fn osm_town(p: &Value) -> bool {
    source(p) == "openstreetmap" && layer(p) == "locality"
}

/// `isDifferent`.
pub fn is_different(a: &Value, b: &Value, lang: Option<&str>) -> bool {
    osm_town(a) != osm_town(b) && PLACE_TYPES.contains(&layer(a)) && PLACE_TYPES.contains(&layer(b))
        || layer_different(a, b)
        || parent_different(a, b)
        || name_different(a, b, lang)
        || address_different(a, b)
}

/// `isPreferred(existing, candidate)`: true when the candidate replaces the existing Place.
fn is_preferred(existing: &Value, candidate: &Value) -> bool {
    let zip = |p: &Value| p["address"].get("zip").is_some();
    match (zip(existing), zip(candidate)) {
        (false, true) => return true,
        (true, false) => return false,
        _ => {}
    }
    let (se, sc) = (source(existing), source(candidate));
    if !CANONICAL_SOURCES.contains(&sc) && CANONICAL_SOURCES.contains(&se) {
        return true;
    }
    let (le, lc) = (layer(existing), layer(candidate));
    if le != lc {
        for l in LAYER_PREFERENCES {
            if le == l {
                return false;
            }
            if lc == l {
                return true;
            }
        }
    }
    if se != sc {
        return match se {
            "geonames" => sc == "whosonfirst" || sc == "openstreetmap",
            "openstreetmap" => sc == "openaddresses",
            "whosonfirst" => sc == "openstreetmap",
            _ => false,
        };
    }
    false
}

/// `dedupeResults`: the indices of the Places to keep, in the Pelias order, at most `size`.
pub fn dedupe(places: &[Value], lang: Option<&str>, size: usize) -> Vec<usize> {
    let (mut superior, mut inferior): (Vec<usize>, Vec<usize>) = (Vec::new(), Vec::new());
    let add = |set: &mut Vec<usize>, i: usize| {
        if !set.contains(&i) {
            set.push(i);
        }
    };
    for i in 0..places.len() {
        for j in i + 1..places.len() {
            if is_different(&places[i], &places[j], lang) {
                continue;
            }
            let preference = is_preferred(&places[i], &places[j]);
            add(&mut superior, if preference { j } else { i });
            add(&mut inferior, if preference { i } else { j });
        }
        add(&mut superior, i);
    }
    superior.into_iter().filter(|i| !inferior.contains(i)).take(size).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_osm_town_is_not_a_wof_area() {
        let p = |gid: &str| json!({ "gid": gid, "name": { "default": ["Xinxiang"] }, "center": [113.9, 35.3], "parent": {} });
        let (osm, wof) = (p("openstreetmap:locality:node/1"), p("whosonfirst:locality:2"));
        assert!(is_different(&osm, &wof, None) && !is_different(&osm, &osm, None) && !is_different(&wof, &p("whosonfirst:localadmin:3"), None));
    }

    #[test]
    fn a_country_is_not_its_city() {
        let p = |gid: &str| json!({ "gid": gid, "name": { "default": ["Luxembourg"] }, "parent": { "country": [{ "id": "1" }] } });
        let all = [p("whosonfirst:country:1"), p("whosonfirst:locality:2"), p("whosonfirst:localadmin:3")];
        assert_eq!(dedupe(&all, None, 10), [0, 1]);
    }

    #[test]
    fn a_venue_near_the_street_with_its_name_is_a_copy() {
        let p = |gid: &str, name: &str, lon: f64| json!({ "gid": gid, "name": { "default": [name] }, "center": [lon, 49.6], "parent": { "locality": [{ "id": "1" }] } });
        let street = p("openstreetmap:street:way/1", "Place de l'Église", 6.0);
        let (near, far) = (p("openstreetmap:venue:way/2", "Place de l'Eglise", 6.001), p("openstreetmap:venue:way/3", "Place de l'Église", 6.01));
        let other = p("openstreetmap:venue:way/4", "Café de l'Église", 6.0);
        assert_eq!(dedupe(&[street.clone(), near.clone(), other], None, 10), [0, 2]);
        assert_eq!(dedupe(&[street.clone(), far], None, 10), [0, 1]);
        // The best one stays.
        assert_eq!(dedupe(&[near, street], None, 10), [0]);
    }

    #[test]
    fn oa_and_osm_addresses_merge() {
        let osm = json!({"gid": "openstreetmap:address:node/1", "name": {"default": ["Grote Markt 26"]},
            "address": {"number": ["26"], "street": ["Grote Markt"]}, "parent": {"locality": [{"id": "1"}]}});
        let oa = json!({"gid": "openaddresses:address:be/x:1", "name": {"default": ["Grote Markt 26"]},
            "address": {"number": ["26"], "street": ["Grote-Markt"], "zip": ["1000"]}, "parent": {"locality": [{"id": "1"}]}});
        let other = json!({"gid": "openaddresses:address:be/x:2", "name": {"default": ["Grote Markt 27"]},
            "address": {"number": ["27"], "street": ["Grote Markt"]}, "parent": {"locality": [{"id": "1"}]}});
        // The OA Place has a zip: it replaces the OSM Place.
        assert_eq!(dedupe(&[osm, oa, other], Some("eng"), 10), [1, 2]);
        assert_eq!(normalize_string("Église  St-Gilles."), "eglise st gilles ");
        assert_eq!(strip_word("City of London", "city"), "London");
        assert_eq!(strip_word("City of the Dead", "city"), "City of the Dead");
        assert_eq!(strip_word("Kansas City", "city"), "Kansas");
    }

    #[test]
    fn no_parent_is_not_a_different_parent() {
        let osm = json!({"gid": "openstreetmap:address:way/1", "name": {"default": ["12 Rue X"]},
            "address": {"number": ["12"], "street": ["Rue X"], "zip": ["7070"]}, "parent": {"locality": [{"id": "1"}]}});
        let oa = json!({"gid": "openaddresses:address:be/x:1", "name": {"default": ["12 Rue X"]},
            "address": {"number": ["12"], "street": ["Rue X"], "zip": ["7070"]}, "parent": {}});
        assert_eq!(dedupe(&[osm, oa], None, 10), [1]);
    }
}
