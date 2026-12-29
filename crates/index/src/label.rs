//! The `label` of a Feature: `pelias/labels` (MIT), with all its country schemas.

use serde_json::{Map, Value};

/// What the label reads: the properties of the Feature (`layer`, `source`, `name`, `street`, `housenumber`,
/// `postalcode`), and the stored `name` and `parent` of the Place. `lang` is the ISO 639-3 code of the request.
pub(crate) fn label(props: &Map<String, Value>, names: &Value, parent: &Value, lang: &str) -> String {
    let prop = |k: &str| props.get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
    let (layer, name) = (prop("layer").unwrap_or(""), prop("name"));
    let country_a = first(parent, "country", "abbr").flatten().map(str::to_uppercase);
    let country_a = country_a.as_deref().unwrap_or("");
    let get = |fields: &[&str]| first_property(parent, fields);
    let country = get(&["dependency", "country"]);
    let local = get(&["locality", "localadmin"]);

    let admin: Vec<Option<&str>> = match country_a {
        "JPN" if lang == "jpn" => return japanese(props, names, parent),
        "KOR" if lang == "kor" => {
            let mut parts = vec![get(&["country"]), get(&["region"]), get(&["county"])];
            if layer == "address" {
                parts.extend([prop("street").or_else(|| get(&["neighbourhood"])), prop("housenumber")]);
            } else {
                parts.push(name);
            }
            let mut parts: Vec<&str> = parts.into_iter().flatten().filter(|s| !s.is_empty()).collect();
            if let [.., a, b] = parts[..]
                && a == b
            {
                parts.pop();
            }
            return parts.join(" ").trim().to_owned();
        }
        "JPN" => {
            // `builders/JPN.js`: an Admin area whose name is the same without "-shi" or "prefecture" is not repeated.
            let mut parts: Vec<&str> = Vec::new();
            for field in ["neighbourhood", "borough", "locality", "county", "region", "postalcode", "country"] {
                let value = if field == "postalcode" { prop(field) } else { get(&[field]) };
                if let Some(v) = value.filter(|v| !v.is_empty() && !parts.iter().any(|p| same_japanese_area(p, v))) {
                    parts.push(v);
                }
            }
            let mut out: Vec<&str> = Vec::new();
            for p in name.into_iter().chain(parts) {
                if !out.contains(&p) {
                    out.push(p);
                }
            }
            return out.join(", ").trim().to_owned();
        }
        // The nation is the last part: "London, England", not "..., England, United Kingdom" (pelias/labels#46).
        "GBR" => match get(&["dependency"]) {
            Some(dependency) => vec![local, get(&["macroregion"]), Some(dependency)],
            None => vec![local, get(&["macroregion"]).or(country)],
        },
        "USA" => {
            let nyc = first(parent, "region", "abbr").flatten() == Some("NY") && first(parent, "locality", "abbr").flatten() == Some("NYC");
            let local = get(&["locality", "localadmin", "county"]);
            let borough = get(&["borough"]);
            let last = if layer == "dependency" && first(parent, "dependency", "name").is_some() {
                get(&["dependency"])
            } else if layer == "country" && first(parent, "country", "name").is_some() {
                get(&["country"])
            } else {
                match first(parent, "dependency", "abbr") {
                    Some(abbr) => abbr,
                    None => get(&["dependency"]).or(first(parent, "country", "abbr").flatten()),
                }
            };
            let local_nyc;
            let (borough, local) = if nyc {
                local_nyc = new_york(layer, local, borough, get(&["neighbourhood"]));
                (if local_nyc.is_some() { None } else { borough }, local_nyc.as_deref())
            } else {
                (borough, local)
            };
            return default(layer, prop("source"), name, parent, true, vec![borough, local, regional(layer, parent), last]);
        }
        "AUS" => vec![local, regional(layer, parent), country],
        "CAN" => vec![get(&["locality"]), regional(layer, parent), get(&["country"])],
        "KOR" => vec![get(&["locality", "localadmin", "region"]), get(&["country"])],
        "FRA" => {
            let overseas = first(parent, "region", "abbr").flatten().is_some_and(|a| ["GF", "GP", "MQ", "RE", "YT"].contains(&a));
            let last = if overseas { &["region", "dependency", "country"][..] } else { &["dependency", "country"][..] };
            vec![get(&["locality", "localadmin", "county", "macrocounty"]), get(last)]
        }
        "MCO" => vec![get(&["neighbourhood"]), get(&["country"])],
        "ITA" => vec![local, regional(layer, parent), get(&["country"])],
        "SGP" => vec![get(&["microhood", "neighbourhood"]), get(&["country"])],
        _ => vec![local, unique_regional(layer, parent), country],
    };
    default(layer, prop("source"), name, parent, country_a == "CAN", admin)
}

/// `defaultBuilder`.
fn default(layer: &str, source: Option<&str>, name: Option<&str>, parent: &Value, usa_can: bool, admin: Vec<Option<&str>>) -> String {
    let wof = matches!(source, Some("geonames" | "whosonfirst"));
    let no_name = (layer == "region" && wof && usa_can) || (layer == "country" && first(parent, "country", "name").is_some());
    let name = name.filter(|_| !no_name);
    let mut parts: Vec<&str> = std::iter::once(name).chain(admin).flatten().filter(|s| !s.is_empty()).collect();
    if parts.len() > 1 && parts[0] == parts[1] {
        parts.remove(1);
    }
    parts.join(", ").trim().to_owned()
}

/// `getNYCLocalValue`: the borough is the city of an address, but the neighbourhood in Queens.
fn new_york(layer: &str, local: Option<&str>, borough: Option<&str>, neighbourhood: Option<&str>) -> Option<String> {
    let value = match borough {
        Some(b) if layer != "neighbourhood" && b.starts_with("Queens") && neighbourhood.is_some() => neighbourhood,
        Some(b) if b.starts_with("Manhattan") && layer == "neighbourhood" => return Some(format!("{b}, {}", local.unwrap_or("undefined"))),
        Some(b) if b.starts_with("Manhattan") => local,
        _ => borough.or(local),
    };
    value.map(str::to_owned)
}

/// `builders/JPN-JPN.js`: from the largest area to the smallest, with no separator.
fn japanese(props: &Map<String, Value>, names: &Value, parent: &Value) -> String {
    let prop = |k: &str| props.get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
    let name = prop("name").unwrap_or("");
    let mut out = prop("postalcode").map(|z| format!("〒{z}")).unwrap_or_default();
    out.push(' ');
    for field in ["region", "county", "locality", "borough", "neighbourhood"] {
        out.push_str(first_property(parent, &[field]).unwrap_or(""));
    }
    // OA gives the district in the field of the street.
    out.push_str(prop("street").filter(|s| name.contains(s)).unwrap_or(""));
    if let Some(number) = prop("housenumber") {
        match block(number) {
            Some((a, b)) => out.push_str(&format!("{a}番{b}号")),
            None => out.push_str(number),
        }
    }
    out.push(' ');
    if prop("layer") == Some("venue") {
        out.push_str(names["ja"][0].as_str().unwrap_or(name));
    }
    out.trim().to_owned()
}

/// `/(\d+)-(\d+)/`: the first match.
fn block(number: &str) -> Option<(&str, &str)> {
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    number.match_indices('-').find_map(|(i, _)| {
        let (a, b) = (&number[..i], &number[i + 1..]);
        let start = i - a.bytes().rev().take_while(u8::is_ascii_digit).count();
        (start < i && digits(b) > 0).then(|| (&number[start..i], &b[..digits(b)]))
    })
}

/// `normalizeJapaneseAdmin`.
fn same_japanese_area(a: &str, b: &str) -> bool {
    let normal = |s: &str| {
        let s = s.to_lowercase();
        let s = s.strip_suffix("-shi").unwrap_or(&s);
        s.strip_suffix(" prefecture").unwrap_or(s).to_owned()
    };
    normal(a) == normal(b)
}

/// The first Admin area `pt`: `None` if the Place has no `pt`. In Pelias, `pt_a` exists with `pt`, also with no value.
fn first<'a>(parent: &'a Value, pt: &str, key: &str) -> Option<Option<&'a str>> {
    Some(parent[pt].as_array()?.first()?.get(key)?.as_str())
}

/// `getFirstProperty`: the first name of the first Admin area of `fields` that the Place has.
fn first_property<'a>(parent: &'a Value, fields: &[&str]) -> Option<&'a str> {
    fields.iter().find_map(|f| first(parent, f, "name")).flatten()
}

/// `normalizeString`.
/// shortcut: NFD and no marks instead of the `remove-accents` table, same for Latin letters; port the table if a label differs.
fn normalize(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    let lower = s.to_lowercase();
    let words: Vec<&str> = lower.split([' ', ',', '-']).filter(|w| !w.is_empty()).collect();
    words.join(" ").nfd().filter(|c| !unicode_normalization::char::is_combining_mark(*c)).collect()
}

/// `getRegionalValue`.
fn regional<'a>(layer: &str, parent: &'a Value) -> Option<&'a str> {
    if first(parent, "dependency", "name").is_some() {
        return None;
    }
    let name = first(parent, "region", "name").flatten();
    if layer == "region" && name.is_some() {
        return name;
    }
    // A null abbreviation gives no part, not the name.
    first(parent, "region", "abbr").unwrap_or(name)
}

/// `getUniqueRegionalValue`.
fn unique_regional<'a>(layer: &str, parent: &'a Value) -> Option<&'a str> {
    if layer != "region"
        && let Some(region) = first(parent, "region", "name")
        && normalize(first_property(parent, &["locality", "localadmin"]).unwrap_or("")) == normalize(region.unwrap_or(""))
    {
        return None;
    }
    regional(layer, parent)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// The documents and the labels of the tests of `pelias/labels`: `[document, language, label]` in each line.
    #[test]
    fn like_pelias() {
        let mut errors = Vec::new();
        for line in include_str!("../tests/data/labels.jsonl").lines() {
            let case: Value = serde_json::from_str(line).unwrap();
            let (record, lang) = (case[0].as_object().unwrap(), case[1].as_str().unwrap_or("eng").to_lowercase());
            let one = |v: &Value| if v.is_array() { v[0].clone() } else { v.clone() };
            let (mut props, mut parent) = (Map::new(), json!({}));
            for (k, v) in record {
                let pt = k.strip_suffix("_a").unwrap_or(k);
                if k == "name" {
                    props.insert("name".into(), one(&v["default"]));
                } else if ["layer", "source", "street", "housenumber", "postalcode"].contains(&k.as_str()) {
                    props.insert(k.clone(), one(v));
                } else {
                    if parent[pt].is_null() {
                        parent[pt] = json!([{}]);
                    }
                    parent[pt][0][if pt == k { "name" } else { "abbr" }] = one(v);
                }
            }
            let names = json!({ "ja": record["name"].get("ja").map_or(json!([]), |v| json!([one(v)])) });
            let label = label(&props, &names, &parent, &lang);
            // pelias/labels#46: the nation is the last part of a GBR label, not the United Kingdom.
            let want = case[2].as_str().unwrap_or("");
            let gbr = record.get("country_a").is_some_and(|c| c[0] == "GBR") && record.contains_key("macroregion") && !record.contains_key("dependency");
            let want = if gbr { want.strip_suffix(", United Kingdom").unwrap_or(want) } else { want };
            if label != want {
                errors.push(format!("{label:?}\n  {line}"));
            }
        }
        assert!(errors.is_empty(), "{} errors\n{}", errors.len(), errors.join("\n"));
    }
}
