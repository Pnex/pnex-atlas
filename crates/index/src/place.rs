//! `/v1/place`: look up Places by gid and build the Pelias GeoJSON Feature
//! (`pelias/api` `helper/geojsonify.js` and the `place` middleware chain, MIT).

use serde_json::{Map, Value, json};
use tantivy::collector::TopDocs;
use tantivy::query::TermQuery;
use tantivy::schema::{IndexRecordOption, Schema, Value as _};
use tantivy::{Searcher, TantivyDocument, Term};

/// The stored Place of `gid`, as `stored()` wrote it.
pub fn lookup(searcher: &Searcher, schema: &Schema, gid: &str) -> tantivy::Result<Option<Value>> {
    let field = |n: &str| schema.get_field(n).expect("field of the schema");
    let q = TermQuery::new(Term::from_field_text(field("gid"), gid), IndexRecordOption::Basic);
    let Some((_, address)) = searcher.search(&q, &TopDocs::with_limit(1).order_by_score())?.into_iter().next() else {
        return Ok(None);
    };
    stored(searcher, schema, address).map(Some)
}

/// The stored Place of one document.
pub fn stored(searcher: &Searcher, schema: &Schema, address: tantivy::DocAddress) -> tantivy::Result<Value> {
    if schema.get_field("doc_ref").is_ok() {
        // `exp` `e4`, `e4r`: the Place is in `docs.bin`, next to the Index files.
        let (file, column) = crate::exp::docs(searcher, address.segment_ord)?;
        return Ok(crate::exp::read(&file, column.first(address.doc_id).expect("doc_ref")));
    }
    let doc: TantivyDocument = searcher.doc(address)?;
    let bytes = doc.get_first(schema.get_field("doc").expect("field of the schema")).and_then(|v| v.as_bytes()).expect("stored doc");
    Ok(crate::exp::decode(bytes))
}

/// The countries where the label puts the house number after the street (`localNamingConventions.js`).
const FLIP: [&str; 40] = [
    "AUT", "CHE", "DEU", "SVN", "POL", "AND", "BIH", "BEL", "CZE", "DNK", "ESP", "FIN", "GRC", "HRV", "ISL", "ITA",
    "LIE", "NLD", "NOR", "PRT", "SWE", "SVK", "SMR", "VAT", "BRA", "TWN", "TUR", "ROU", "MDA", "COL", "HUN", "UKR",
    "RUS", "UZB", "TJK", "BLR", "AZE", "GEO", "KGZ", "KAZ",
];

/// `DETAILS_PROPS` order of the Admin areas. `neighbourhood` has no `_a`.
const PARENTS: [&str; 15] = [
    "postalcode", "country", "dependency", "macroregion", "region", "macrocounty", "county", "localadmin", "locality",
    "borough", "neighbourhood", "continent", "empire", "ocean", "marinearea",
];

fn first(v: &Value) -> Option<&str> {
    v.as_array()?.first()?.as_str().filter(|s| !s.is_empty())
}

/// The data of `changeLanguage`: WOF id -> ISO 639-3 code -> name (`ingest::wof::names`).
pub type Translations = std::collections::HashMap<i64, std::collections::HashMap<String, String>>;

/// The request language, as `middleware/requestLanguage.js` gives it.
#[derive(Debug, Clone, PartialEq)]
pub struct Lang {
    pub name: String,
    pub iso6391: String,
    pub iso6393: String,
    /// `default`, `querystring` or `header`.
    pub via: String,
}

impl Lang {
    pub fn defaulted(&self) -> bool {
        self.via == "default"
    }
}

/// `changeLanguage` (`pelias/api`, MIT): the Admin area names in the request language. A WOF Place also gets
/// the name of its own Admin area. When the request gives a language, the Place name in that language replaces
/// `name.default`.
pub fn change_language(p: &mut Value, t: &Translations, lang: &Lang) {
    if !lang.defaulted()
        && let Some(n) = p["name"].get(&lang.iso6391).and_then(|v| v.get(0)).cloned()
    {
        p["name"]["default"] = json!([n]);
    }
    let (layer, wof) = {
        let gid = p["gid"].as_str().unwrap_or("");
        (gid.split(':').nth(1).unwrap_or("").to_owned(), gid.starts_with("whosonfirst:"))
    };
    let mut own = None;
    if let Some(parent) = p["parent"].as_object_mut() {
        for (pt, refs) in parent.iter_mut() {
            for r in refs.as_array_mut().into_iter().flatten() {
                let Some(name) =
                    r["id"].as_str().and_then(|id| id.parse().ok()).and_then(|id: i64| t.get(&id)).and_then(|n| n.get(&lang.iso6393))
                else {
                    continue;
                };
                r["name"] = json!(name);
                if *pt == layer && wof {
                    own = Some(name.clone());
                }
            }
        }
    }
    if let Some(n) = own {
        p["name"]["default"] = json!([n]);
    }
}

/// The GeoJSON Feature of one stored Place, after `change_language`.
pub fn feature(p: &Value) -> Value {
    let gid = p["gid"].as_str().expect("gid");
    let mut parts = gid.splitn(3, ':');
    let (source, layer, id) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let mut props = Map::new();
    props.insert("id".into(), json!(id));
    props.insert("gid".into(), json!(gid));
    props.insert("layer".into(), json!(layer));
    props.insert("source".into(), json!(source));
    props.insert("source_id".into(), json!(id));

    let parent = &p["parent"];
    let pref = |pt: &str, key: &str| parent[pt][0][key].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    let country_a = pref("country", "abbr");
    let alpha3 = country_a.clone().or_else(|| pref("dependency", "abbr"));
    if let Some(a2) = alpha3.as_deref().and_then(country_code) {
        props.insert("country_code".into(), json!(a2));
    }

    let address = &p["address"];
    let (number, street) = (first(&address["number"]), first(&address["street"]));
    if let Some(mut name) = first(&p["name"]["default"]).map(str::to_owned) {
        let flip = parent["country"].as_array().is_some_and(|c| c.iter().any(|r| r["abbr"].as_str().is_some_and(|a| FLIP.contains(&a))));
        if let (true, Some(n), Some(s)) = (flip, number, street)
            && name == format!("{n} {s}")
        {
            name = format!("{s} {n}");
        }
        props.insert("name".into(), json!(name));
    }
    // `mapFields`: the address parts, then the Admin areas. The `zip` replaces the parent `postalcode` name.
    for (key, part) in [("unit", "unit"), ("housenumber", "number"), ("street", "street")] {
        if let Some(v) = first(&address[part]) {
            props.insert(key.into(), json!(v));
        }
    }
    let postalcode = first(&address["zip"]).map(str::to_owned).or_else(|| pref("postalcode", "name"));
    if let Some(v) = &postalcode {
        props.insert("postalcode".into(), json!(v));
    }
    let has_country_gid = pref("country", "name").is_some();
    for pt in PARENTS {
        // `normalizeParentIds`: the gid exists only when the Admin area has a name.
        let name = pref(pt, "name");
        let gid = name.as_ref().and(pref(pt, "id")).map(|id| format!("{}:{pt}:{id}", pref(pt, "source").as_deref().unwrap_or("whosonfirst")));
        if pt == "postalcode" {
            if let Some(g) = gid {
                props.insert("postalcode_gid".into(), json!(g));
            }
            if !props.contains_key("accuracy") {
                let accuracy = if matches!(layer, "venue" | "address") { "point" } else { "centroid" };
                props.insert("accuracy".into(), json!(accuracy));
            }
            continue;
        }
        if pt == "empire" && has_country_gid {
            continue;
        }
        if let Some(n) = name {
            props.insert(pt.into(), json!(n));
        }
        if let Some(g) = gid {
            props.insert(format!("{pt}_gid"), json!(g));
        }
        if pt != "neighbourhood"
            && let Some(a) = pref(pt, "abbr")
        {
            props.insert(format!("{pt}_a"), json!(a));
        }
    }
    let label = label(layer, source, props.get("name").and_then(Value::as_str), parent);
    if !label.is_empty() {
        props.insert("label".into(), json!(label));
    }
    if let Some(ns) = p["addendum"].as_object().filter(|m| !m.is_empty()) {
        let decoded: Map<String, Value> =
            ns.iter().filter_map(|(k, v)| Some((k.clone(), serde_json::from_str(v.as_str()?).ok()?))).collect();
        if !decoded.is_empty() {
            props.insert("addendum".into(), Value::Object(decoded));
        }
    }
    let mut f = json!({ "type": "Feature", "geometry": { "type": "Point", "coordinates": js_numbers(&p["center"]) }, "properties": props });
    if p["bbox"].is_array() {
        f["bbox"] = js_numbers(&p["bbox"]);
    }
    f
}

/// `iso3166.info(code).alpha2`, for an alpha-3 or an alpha-2 code.
pub fn country_code(code: &str) -> Option<&'static str> {
    let c = isocountry::CountryCode::for_alpha3_caseless(code).or_else(|_| isocountry::CountryCode::for_alpha2_caseless(code)).ok()?;
    Some(c.alpha2())
}

/// The first name of the Admin area `pt`: `None` if the Place has no `pt`. In Pelias, `pt_a` exists with `pt`.
fn admin<'a>(parent: &'a Value, pt: &str, key: &str) -> Option<Option<&'a str>> {
    let first = parent[pt].as_array()?.first()?;
    Some(first[key].as_str())
}

/// `getFirstProperty`: the first name of the first Admin area of `fields` that the Place has.
fn first_property<'a>(parent: &'a Value, fields: &[&str]) -> Option<&'a str> {
    fields.iter().find_map(|f| admin(parent, f, "name")).flatten()
}

/// `normalizeString` of `pelias/labels`.
/// shortcut: NFD and no marks instead of the `remove-accents` table, same for Latin letters; port the table if a label differs.
fn normalize(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    let lower = s.to_lowercase();
    let words: Vec<&str> = lower.split([' ', ',', '-']).filter(|w| !w.is_empty()).collect();
    words.join(" ").nfd().filter(|c| !unicode_normalization::char::is_combining_mark(*c)).collect()
}

/// `getUniqueRegionalValue` of `pelias/labels`.
fn unique_regional<'a>(layer: &str, parent: &'a Value) -> Option<&'a str> {
    if admin(parent, "dependency", "name").is_some() {
        return None;
    }
    if layer == "region" {
        return admin(parent, "region", "name").flatten();
    }
    let local = first_property(parent, &["locality", "localadmin"]);
    if let Some(region) = admin(parent, "region", "name") {
        if normalize(local.unwrap_or("")) == normalize(region.unwrap_or("")) {
            return None;
        }
        // `region_a` exists when `region` exists: a null abbreviation gives no part, not the name.
        return admin(parent, "region", "abbr").flatten();
    }
    None
}

/// The `label` of `pelias/labels` (MIT) with the `default` and `FRA` schemas.
/// shortcut: the other country schemas (USA, GBR, CAN, AUS, ITA, KOR, JPN, MCO, SGP) use `default`; port them with their Build.
fn label(layer: &str, source: &str, name: Option<&str>, parent: &Value) -> String {
    let country_a = admin(parent, "country", "abbr").flatten().map(str::to_uppercase);
    let in_usa_can = matches!(country_a.as_deref(), Some("USA" | "CAN"));
    let country = admin(parent, "country", "name").flatten();
    let prefix = if (layer == "region" && matches!(source, "geonames" | "whosonfirst") && in_usa_can)
        || (layer == "country" && country.is_some_and(|c| !c.is_empty()))
    {
        None
    } else {
        name
    };
    let admin_parts: Vec<Option<&str>> = if country_a.as_deref() == Some("FRA") {
        let overseas = admin(parent, "region", "abbr").flatten().is_some_and(|a| ["GF", "GP", "MQ", "RE", "YT"].contains(&a));
        let last = if overseas { &["region", "dependency", "country"][..] } else { &["dependency", "country"][..] };
        vec![first_property(parent, &["locality", "localadmin", "county", "macrocounty"]), first_property(parent, last)]
    } else {
        vec![
            first_property(parent, &["locality", "localadmin"]),
            unique_regional(layer, parent),
            first_property(parent, &["dependency", "country"]),
        ]
    };
    let mut parts: Vec<&str> = std::iter::once(prefix).chain(admin_parts).flatten().filter(|s| !s.is_empty()).collect();
    if parts.len() > 1 && parts[0] == parts[1] {
        parts.remove(1);
    }
    parts.join(", ").trim().to_owned()
}

/// Numbers as JavaScript writes them: an integer value has no `.0` (`4`, not `4.0`).
pub fn js_numbers(v: &Value) -> Value {
    match v {
        Value::Array(a) => Value::Array(a.iter().map(js_numbers).collect()),
        Value::Number(n) => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 9e15 => json!(f as i64),
            _ => v.clone(),
        },
        _ => v.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translated_label_and_js_numbers() {
        let r = |id: &str, name: &str, abbr: Option<&str>| json!([{ "id": id, "name": name, "abbr": abbr, "source": null }]);
        let mut p = json!({
            "gid": "openaddresses:address:x:1", "center": [4.0, 51.5],
            "name": { "default": ["99A 's Hertogendijk"] },
            "address": { "number": ["99A"], "street": ["'s Hertogendijk"] },
            "parent": { "country": r("85632997", "Belgium", Some("BEL")), "region": r("85681715", "Antwerpen", Some("AN")),
                        "locality": r("101748101", "Antwerpen", None) },
        });
        let mut t = Translations::new();
        t.insert(101748101, [("eng".to_owned(), "Antwerp".to_owned())].into());
        let en = Lang { name: "English".into(), iso6391: "en".into(), iso6393: "eng".into(), via: "default".into() };
        change_language(&mut p, &t, &en);
        let f = feature(&p);
        assert_eq!(f["properties"]["name"], "'s Hertogendijk 99A"); // flipped for BEL
        // The region stays in the label because the translated locality name differs from it.
        assert_eq!(f["properties"]["label"], "'s Hertogendijk 99A, Antwerp, AN, Belgium");
        assert_eq!(f["properties"]["locality_gid"], "whosonfirst:locality:101748101");
        assert_eq!(f["geometry"]["coordinates"].to_string(), "[4,51.5]");
    }
}
