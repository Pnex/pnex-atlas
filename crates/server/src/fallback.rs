//! `FallbackQuery` of `pelias-query` with `trimByGranularity` of `pelias/api`: one clause per layer. All the clauses
//! execute in one query, and the most granular layer of the `querySize` best documents wins.

use analysis::Analyzer;
use index::search::{self as q, Geo};
use index::tantivy::query::{BooleanQuery, BoostQuery, ConstScoreQuery, Occur, Query};
use index::tantivy::schema::Schema;
use serde_json::{Map, Value, json};

use crate::{Data, search};

/// The layers of `trimByGranularity`, most granular first.
const LAYERS: [&str; 14] = [
    "venue",
    "address",
    "street",
    "neighbourhood",
    "borough",
    "postalcode",
    "locality",
    "localadmin",
    "county",
    "macrocounty",
    "region",
    "macroregion",
    "dependency",
    "country",
];

/// The `parsed_text` key of each Admin input, and the `parent` fields of its `addSec*` clause.
const SECONDARY: [(&str, &[&str]); 6] = [
    ("neighbourhood", &["neighbourhood"]),
    ("borough", &["borough"]),
    ("city", &["locality", "localadmin"]),
    ("county", &["county", "macrocounty"]),
    ("state", &["region", "macroregion"]),
    ("country", &["country", "dependency"]),
];

/// `getQuery` of `query/search.js`: the Fallback query executes with a street, or a postcode alone or with Admin areas.
pub fn applies(t: &Map<String, Value>) -> bool {
    let set = |k: &str| t.contains_key(k);
    let admin = ["neighbourhood", "borough", "city", "county", "state", "country"];
    set("street") || (set("postalcode") && !["query", "category", "housenumber"].iter().any(|k| set(k))) || (set("postalcode") && admin.iter().any(|k| set(k)))
}

/// libpostal read Admin areas and a postcode, and nothing else: "Namur, 5000" asks for the commune, not for a venue
/// with the name "Namur" (pelias/pelias#897).
pub fn admin_and_postcode(t: &Map<String, Value>) -> bool {
    const ADMIN: [&str; 6] = ["neighbourhood", "borough", "city", "county", "state", "country"];
    t.contains_key("postalcode") && t.keys().any(|k| ADMIN.contains(&k.as_str())) && t.keys().all(|k| k == "postalcode" || ADMIN.contains(&k.as_str()))
}

/// `placeholderGeodisambiguationShouldExecute`: libpostal found only Admin areas (`isAdminOnlyAnalysis`), or the
/// request asks for WOF only, and the layers are not only `venue`, `address` or `street`, with no `categories`.
pub fn geodisambiguation(clean: &Map<String, Value>, t: Option<&Map<String, Value>>) -> bool {
    let layers = search::strings(clean, "layers");
    let sources = search::strings(clean, "sources");
    let only_non_admin = !layers.is_empty() && layers.iter().all(|l| matches!(l.as_str(), "venue" | "address" | "street"));
    let parts = ["unit", "housenumber", "street", "query", "category", "postalcode"];
    let admin_only = t.is_some_and(|t| parts.iter().all(|k| t.get(*k).and_then(Value::as_str).is_none_or(str::is_empty)));
    !only_non_admin
        && search::strings(clean, "categories").is_empty()
        && (sources == ["whosonfirst"] || admin_only && (sources.is_empty() || sources.iter().any(|s| s == "whosonfirst")))
}

/// `controller/placeholder.js` for `placeholderGeodisambiguation`: the Places of the Admin areas that Placeholder
/// finds in the text: the WOF documents of the Index, with the name, the parents, the population and the popularity
/// of Placeholder, as the documents of `synthesizeDocs`.
pub fn placeholder_places(data: &Data, clean: &Map<String, Value>, text: &str) -> Vec<(f32, Value)> {
    let mut places = synthesize(data, clean, placeholder(data, clean, text, false));
    places.extend(osm_towns(data, clean, text));
    places
}

/// D86: the OSM towns with the name of the text. Placeholder has only the WOF areas, and it gives a hamlet for "Pengxi".
fn osm_towns(data: &Data, clean: &Map<String, Value>, text: &str) -> Vec<(f32, Value)> {
    // "Pengxi, China"
    let name = text.split(',').next().unwrap_or(text);
    let mut towns = search::places(data, clean, &search::geo(clean, 1.0, 1.0, 50.0), |schema| {
        let mut filters = search::filters(data, schema, clean);
        filters.push(q::terms(schema, "source", &["openstreetmap".into()])?);
        filters.push(q::terms(schema, "layer", &["locality".into()])?);
        search::query(vec![q::phrase(schema, "phrase_default", Analyzer::Query, name, 0, 1.0)], Vec::new(), filters)
    });
    let key = crate::osm_names::key(name);
    towns.retain(|(_, p)| {
        let named = p["name"]["default"].as_array().into_iter().flatten().filter_map(Value::as_str).any(|n| crate::osm_names::key(n) == key);
        named && rescue::costs(text, p, &data.areas, rescue::langs_of(p), false).iter().all(|c| *c == 0.0)
    });
    // As the Places of Placeholder: the population gives the order.
    towns.iter_mut().for_each(|t| t.0 = f32::NAN);
    towns
}

/// `synthesizeDocs` on the results of Placeholder.
fn synthesize(data: &Data, clean: &Map<String, Value>, results: Vec<placeholder::SearchResult>) -> Vec<(f32, Value)> {
    let mut out = Vec::new();
    let found = search::read_all(&results, |r| {
        let gid = format!("whosonfirst:{}:{}", r.placetype, r.id);
        data.partitions.iter().find_map(|(reader, schema)| index::place::lookup(&reader.searcher(), schema, &gid).ok().flatten())
    });
    for (r, p) in results.into_iter().zip(found) {
        if let Some(mut p) = p {
            // `synthesizeDocs` sets one name, the Placeholder name: the other names must not make two areas duplicates.
            if let Some(name) = r.name.clone() {
                p["name"] = json!({ "default": [name] });
            }
            // `synthesizeDocs`: the parents of the Placeholder lineages (with their `abbr`), and no `addendum`.
            p["parent"] = lineage_parents(&r, &search::strings(clean, "boundary.country"));
            if let Some(o) = p.as_object_mut() {
                o.remove("addendum");
            }
            // `synthesizeDocs` takes the population and the popularity of Placeholder, for `pelias-sorting`.
            p["population"] = json!(r.population.filter(|n| *n >= 0));
            p["popularity"] = json!(r.popularity.filter(|n| *n >= 0));
            // No `_score`: `pelias-sorting` reads NaN.
            out.push((f32::NAN, p));
        }
    }
    out
}

/// `synthesizeDocs`: `doc.addParent` for each supported placetype with a name and an id, in each lineage of the
/// countries of `boundary.country`.
fn lineage_parents(r: &placeholder::SearchResult, countries: &[String]) -> Value {
    const SUPPORTED: [&str; 15] = [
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
        "ocean",
        "marinearea",
    ];
    let text = |v: &Option<Value>| v.as_ref().and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_owned);
    let mut parent = Map::new();
    for l in r.lineage.iter().flatten() {
        let abbr = |pt: &str| l.get(pt).and_then(|p| text(&p.abbr));
        if !countries.is_empty() && !abbr("country").is_some_and(|a| countries.contains(&a)) {
            continue;
        }
        for (pt, p) in l.iter().filter(|(pt, _)| SUPPORTED.contains(&pt.as_str())) {
            if let Some(name) = text(&p.name) {
                let refs = parent.entry(pt.clone()).or_insert_with(|| json!([]));
                refs.as_array_mut().expect("array").push(json!({ "id": p.id.to_string(), "name": name, "abbr": text(&p.abbr) }));
            }
        }
    }
    Value::Object(parent)
}

/// The Placeholder results that the controller keeps: a name, the asked layers (not with a street), and the
/// `boundary.*` filters (`geometricFiltersApply`).
fn placeholder(data: &Data, clean: &Map<String, Value>, text: &str, street: bool) -> Vec<placeholder::SearchResult> {
    let lang = crate::lang_of(clean).iso6393;
    let results = crate::areas::read_or_fail(data.placeholder.search(text, Some(lang.as_str()).filter(|l| !l.is_empty())));
    let layers = search::strings(clean, "layers");
    let countries = search::strings(clean, "boundary.country");
    let gid = clean.get("boundary.gid").and_then(Value::as_str).and_then(|g| g.parse::<i64>().ok());
    let f = |k: &str| clean.get(k).and_then(Value::as_f64);
    let lineage = |r: &placeholder::SearchResult, ok: &dyn Fn(&placeholder::LineageParent, &str) -> bool| {
        r.lineage.as_ref().is_none_or(|ls| ls.iter().any(|l| l.iter().any(|(pt, p)| ok(p, pt))))
    };
    results
        .into_iter()
        .filter(|r| r.name.as_ref().and_then(Value::as_str).is_some_and(|n| !n.trim().is_empty()))
        .filter(|r| street || layers.is_empty() || layers.contains(&r.placetype))
        .filter(|r| {
            countries.is_empty()
                || lineage(r, &|p, pt| {
                    (pt == "country" || pt == "dependency") && p.abbr.as_ref().and_then(Value::as_str).is_some_and(|a| countries.iter().any(|c| c == a))
                })
        })
        .filter(|r| match (f("boundary.rect.min_lat"), f("boundary.rect.min_lon"), f("boundary.rect.max_lat"), f("boundary.rect.max_lon")) {
            (Some(s), Some(w), Some(n), Some(e)) => (s..=n).contains(&r.geom.lat) && (w..=e).contains(&r.geom.lon),
            _ => true,
        })
        .filter(|r| match (f("boundary.circle.lat"), f("boundary.circle.lon"), f("boundary.circle.radius")) {
            (Some(lat), Some(lon), Some(km)) => index::search::km(lat, lon, r.geom.lat, r.geom.lon) <= km,
            _ => true,
        })
        .filter(|r| gid.is_none_or(|g| lineage(r, &|p, _| p.id == g)))
        .collect()
}

/// The Places of the most granular layer that matches. `None` if no clause matches.
pub fn places(data: &Data, clean: &Map<String, Value>, t: &Map<String, Value>, geo: &Geo) -> Option<Vec<(f32, Value)>> {
    let levels: Vec<Vec<&str>> = LAYERS.iter().map(|l| vec![*l]).collect();
    trim(data, clean, t, geo, &LAYERS, &levels)
}

/// `StructuredFallbackQuery` with `trimByGranularityStructured`: its layer order, a house number without a street,
/// and `locality` also as a `borough` when the request has no borough.
pub fn structured_places(data: &Data, clean: &Map<String, Value>, t: &Map<String, Value>, geo: &Geo) -> Vec<(f32, Value)> {
    let mut clauses = vec!["venue", "address", "housenumber", "street", "postalcode_structured", "neighbourhood", "borough", "locality"];
    let mut levels = vec![vec!["venue"], vec!["address"], vec!["street"], vec!["postalcode"], vec!["neighbourhood"]];
    // An explicit borough makes `borough` and `locality` two levels.
    if t.contains_key("borough") {
        levels.extend([vec!["borough"], vec!["locality"]]);
    } else {
        clauses.push("locality_as_borough");
        levels.push(vec!["borough", "locality"]);
    }
    clauses.extend(["localadmin", "county", "macrocounty", "region", "macroregion", "country", "dependency"]);
    levels.extend([vec!["localadmin"], vec!["county"], vec!["macrocounty"], vec!["region"], vec!["macroregion"], vec!["country"], vec!["dependency"]]);
    // Without a street, the house number clause (`fallback.housenumber`) is in no level.
    if !t.contains_key("street") {
        levels.retain(|l| l != &["address"]);
    }
    trim(data, clean, t, geo, &clauses, &levels).unwrap_or_default()
}

/// All the `clauses` in one query, then the documents of the first level (layers of the documents) in the
/// `querySize` best ones, or all of them if no level has one. `None` if no document matches.
fn trim(data: &Data, clean: &Map<String, Value>, t: &Map<String, Value>, geo: &Geo, clauses: &[&str], levels: &[Vec<&str>]) -> Option<Vec<(f32, Value)>> {
    let hits = search::places(data, clean, geo, |schema| q::any(clauses.iter().filter_map(|l| clause(data, schema, clean, t, l)).collect()));
    if hits.is_empty() {
        return None;
    }
    let in_level = |level: &Vec<&str>, p: &Value| level.contains(&crate::dedupe::layer(p));
    let level = levels.iter().find(|level| hits.iter().any(|(_, p)| in_level(level, p)));
    Some(match level {
        Some(level) => hits.into_iter().filter(|(_, p)| in_level(level, p)).collect(),
        None => hits,
    })
}

/// `boost:address` and `boost:street` of `search_defaults.js`.
fn boost(layer: &str) -> f32 {
    match layer {
        "address" | "housenumber" => 10.0,
        "street" => 5.0,
        _ => 1.0,
    }
}

/// `searchWithIdsShouldExecute`: a street, and no venue name or category.
pub fn with_ids_applies(t: &Map<String, Value>) -> bool {
    t.contains_key("street") && !t.contains_key("query") && !t.contains_key("category")
}

/// `address_layer_filter` removes the `address` layer from a text with no digit, to make the query faster. This is the
/// request without its `layers`, if the caller did not choose them.
pub(crate) fn with_address_layer(clean: &Map<String, Value>) -> Map<String, Value> {
    let mut c = clean.clone();
    if search::strings(clean, "positive_layers").is_empty() && !search::strings(clean, "negative_layers").iter().any(|l| l == "address") {
        c.remove("layers");
    }
    c
}

/// The distance in km from the point of a commune to its addresses (D59). On Belgium, 12 km finds 0.8 points more
/// addresses, and gives 1.6 points more addresses of another commune for a number that does not exist.
pub(crate) const NEAR_KM: f64 = 6.0;

pub(crate) fn no_commune(p: &Value) -> bool {
    p["parent"]["locality"].is_null() && p["parent"]["localadmin"].is_null()
}

/// `address_search_using_ids`: the address, else the street, with a parent among the Admin areas that Placeholder
/// finds in the Admin parts of the text (`placeholderIdsLookup`), in the first granularity band with an id.
pub fn with_ids(data: &Data, clean: &Map<String, Value>, t: &Map<String, Value>, geo: &Geo) -> Option<Vec<(f32, Value)>> {
    ids(data, clean, t, geo, true)
}

/// `other_names`: search the number again with the main name of the street. The second search must not do it: two streets can
/// each have the name of the other one, and the search has no end.
fn ids(data: &Data, clean: &Map<String, Value>, t: &Map<String, Value>, geo: &Geo, other_names: bool) -> Option<Vec<(f32, Value)>> {
    const CITY: [&str; 4] = ["neighbourhood", "borough", "locality", "localadmin"];
    const BAND: [&str; 8] = ["neighbourhood", "borough", "locality", "localadmin", "region", "macroregion", "dependency", "country"];
    // `PlaceHolder.js`: with a street, the text is the Admin parts.
    let admin: Vec<&str> = SECONDARY.iter().filter_map(|(k, _)| t.get(*k).and_then(Value::as_str)).collect();
    let found = if admin.is_empty() { Vec::new() } else { placeholder(data, clean, &admin.join(" "), true) };
    let named: Vec<(String, i64)> = found.iter().map(|r| (r.placetype.clone(), r.id)).collect();
    let has = |pts: &[&str]| named.iter().any(|(pt, _)| pts.contains(&pt.as_str()));
    // The band of `locality` also takes `macrocounty`. No id: no filter, as Pelias when Placeholder finds nothing.
    let band: Option<Vec<&str>> = if has(&BAND) {
        Some(BAND.iter().copied().chain(["macrocounty"]).collect())
    } else if has(&["county", "macrocounty"]) {
        Some(vec!["county", "macrocounty"])
    } else {
        None
    };
    // `createStreetShould` and the address clauses in one query, then `trimByGranularity`.
    // `on_street`: the addresses of the street, with any number (D61).
    let no_layers = with_address_layer(clean);
    let hits_in = |band: &Option<Vec<&str>>, zip: Option<&str>, on_street: bool, geo: &Geo| {
        search::places(data, clean, geo, |schema| {
            let mut filters = search::filters(data, schema, if on_street { &no_layers } else { clean });
            if let Some(band) = band {
                let ids = named.iter().filter(|(pt, _)| band.contains(&pt.as_str()));
                filters.push(q::any(ids.filter_map(|(pt, id)| q::terms(schema, &format!("parent_{pt}_id"), &[id.to_string()])).collect())?);
            }
            let get = |k: &str| t.get(k).and_then(Value::as_str);
            let phrase = |field: &str, analyzer, v: &str, slop| q::phrase(schema, field, analyzer, v, slop, 1.0);
            if let Some(z) = zip {
                filters.push(phrase("address_zip", Analyzer::Zip, z, 0)?);
            }
            let street = || phrase("address_street", Analyzer::Query, get("street")?, 4);
            let in_layer = |layer: &str, c: Option<Box<dyn Query>>| -> Option<Box<dyn Query>> {
                let c = BooleanQuery::new(vec![
                    (Occur::Must, c?),
                    (Occur::Must, Box::new(ConstScoreQuery::new(q::terms(schema, "layer", &[layer.to_owned()])?, 0.0))),
                ]);
                Some(Box::new(BoostQuery::new(Box::new(c), boost(layer))))
            };
            if on_street {
                return search::query(vec![in_layer("address", street())], Vec::new(), filters);
            }
            let mut clauses: Vec<Box<dyn Query>> = in_layer("street", street()).into_iter().collect();
            // `createUnitAndAddressShould` or `createAddressShould`, and `createPostcodeAndAddressShould`: one
            // `should` each, so their scores add up.
            if let Some(number) = get("housenumber") {
                let address = |first: Option<Option<Box<dyn Query>>>| -> Option<Box<dyn Query>> {
                    let mut c = vec![(Occur::Must, phrase("address_number", Analyzer::Housenumber, number, 0)?), (Occur::Must, street()?)];
                    if let Some(first) = first {
                        c.push((Occur::Must, first?));
                    }
                    c.extend(phrase("phrase_default", Analyzer::Query, number, 0).map(|q| (Occur::Should, q)));
                    in_layer("address", Some(Box::new(BooleanQuery::new(c))))
                };
                clauses.extend(get("postalcode").and_then(|z| address(Some(phrase("address_zip", Analyzer::Zip, z, 0)))));
                clauses.extend(address(get("unit").map(|u| phrase("address_unit", Analyzer::Unit, u, 0))));
            }
            search::query(vec![q::any(clauses)], Vec::new(), filters)
        })
    };
    let has_layer = |hits: &[(f32, Value)], l: &str| hits.iter().any(|(_, p)| crate::dedupe::layer(p) == l);
    // D56: "Brest" is a commune and an arrondissement, and all their Places have the same score. The commune alone
    // gives the response if it has the address (or the street, without a house number).
    let wanted = if t.contains_key("housenumber") { "address" } else { "street" };
    let zip = t.get("postalcode").and_then(Value::as_str);
    // The steps when the commune does not have the address or the street. The first one with a result wins.
    let beyond_ids = |hits: &[(f32, Value)]| -> Option<Vec<(f32, Value)>> {
        let some = |v: Vec<(f32, Value)>| (!v.is_empty()).then_some(v);
        // D59: WOF has no polygon for some communes, thus no Place has them as a parent. Search around their point.
        let near = |on_street: bool| {
            let mut near: Vec<(f32, Value)> = Vec::new();
            if geo.circle.is_none() && geo.rect.is_none() {
                // The largest first. Each one is a full search, and Placeholder gives up to 100 of them.
                let communes: Vec<_> =
                    found.iter().filter(|r| CITY.contains(&r.placetype.as_str())).take(crate::COMMUNES).map(|r| (r.geom.lat, r.geom.lon)).collect();
                near.extend(
                    search::read_all(&communes, |&(lat, lon)| {
                        hits_in(&None, None, on_street, &Geo { circle: Some((lat, lon, NEAR_KM)), focus: Some((lat, lon, 3.0)), ..geo.clone() })
                    })
                    .into_iter()
                    .flatten(),
                );
            }
            near.sort_by(|a, b| b.0.total_cmp(&a.0));
            near
        };
        // D61: OSM does not have the street, but an address of the commune has it.
        let on_street = wanted == "street";
        if on_street && let Some(v) = some(hits_in(&Some(CITY.to_vec()), None, true, geo)) {
            return Some(v);
        }
        // The city has the street, not the number: the same address in the next commune is a wrong answer. Keep only
        // the Places with no commune, or with the postcode of the text.
        let street_known = has_layer(hits, "street");
        let same_zip = |p: &Value| zip.is_some_and(|z| p["address"]["zip"][0] == z);
        let mut v = near(false);
        v.retain(|(_, p)| crate::dedupe::layer(p) == wanted && (!street_known || same_zip(p) || no_commune(p)));
        // The point of a large commune can be far from the address. The postcode is enough to find it.
        some(v)
            .or_else(|| some(hits_in(&None, Some(zip?), on_street, geo)).filter(|v| has_layer(v, "address")))
            .or_else(|| on_street.then(|| some(near(true))).flatten())
    };
    // The addresses of Brussels have a region and no commune, but WOF has six small areas of other communes with this
    // name. The response also has the Places with no commune in the region of the same name, near the largest commune.
    let of_region = || {
        let Some(city) = found.iter().find(|r| CITY.contains(&r.placetype.as_str())) else { return Vec::new() };
        if !has(&["region"]) || geo.circle.is_some() || geo.rect.is_some() {
            return Vec::new();
        }
        let at = (city.geom.lat, city.geom.lon);
        let around = Geo { circle: Some((at.0, at.1, NEAR_KM)), ..geo.clone() };
        let mut hits = hits_in(&Some(vec!["region"]), None, false, &around);
        hits.retain(|(_, p)| crate::dedupe::layer(p) == wanted && no_commune(p));
        hits
    };
    let hits = (has(&CITY) && named.iter().any(|(pt, _)| !CITY.contains(&pt.as_str())))
        .then(|| {
            let (region, city) = (of_region(), hits_in(&Some(CITY.to_vec()), None, false, geo));
            // A street with no number can match a part of the name only: "Rue du Fort de Dave" for "Rue de Dave".
            let (first, last) = if wanted == "address" { (region, city) } else { (city, region) };
            first.into_iter().chain(last).collect::<Vec<_>>()
        })
        .filter(|hits| has_layer(hits, wanted))
        .unwrap_or_else(|| hits_in(&band, None, false, geo));
    let hits = if has_layer(&hits, wanted) || !has(&CITY) { hits } else { beyond_ids(&hits).unwrap_or(hits) };
    let Some(level) = ["address", "street"].into_iter().find(|l| has_layer(&hits, l)) else {
        // No address and no street: the Places of `placeholderIdsLookup` stay the response, and the Fallback query
        // does not execute (`searchFallbackShouldExecute` needs no response data).
        return (!found.is_empty()).then(|| synthesize(data, clean, found));
    };
    let mut hits: Vec<_> = hits.into_iter().filter(|(_, p)| crate::dedupe::layer(p) == level).collect();
    if other_names
        && level != wanted
        && wanted == "address"
        && let Some(v) = by_main_name(data, clean, t, geo, &hits)
    {
        return Some(v);
    }
    if let Some(city) = found.iter().find(|r| CITY.contains(&r.placetype.as_str())).filter(|_| geo.focus.is_none()) {
        // The point of the `localadmin` of Auckland is 15 km from the centre. The one of its `locality` is in the centre.
        let near = |r: &&placeholder::SearchResult| r.placetype == "locality" && index::search::km(city.geom.lat, city.geom.lon, r.geom.lat, r.geom.lon) < 50.0;
        let city = found.iter().find(near).unwrap_or(city);
        nearest_first(&mut hits, city.geom.lat, city.geom.lon);
    }
    Some(hits)
}

/// D171: the addresses have only the main name of their street. The text has another one ("10 Fräiheetsavenue"): search
/// the number with the main name, near this street.
fn by_main_name(data: &Data, clean: &Map<String, Value>, t: &Map<String, Value>, geo: &Geo, streets: &[(f32, Value)]) -> Option<Vec<(f32, Value)>> {
    const NEAR_STREET_KM: f64 = 3.0;
    let street = t.get("street")?.as_str()?;
    let words = |s: &str| index::search::tokens(Analyzer::Query, s);
    streets.iter().take(3).find_map(|(_, p)| {
        let names = p["address"]["street"].as_array().filter(|n| n.len() > 1)?;
        let main = names[0].as_str().filter(|n| words(n) != words(street))?;
        let (lon, lat) = (p["center"][0].as_f64()?, p["center"][1].as_f64()?);
        let mut t: Map<String, Value> = t.iter().filter(|(k, _)| matches!(k.as_str(), "housenumber" | "unit")).map(|(k, v)| (k.clone(), v.clone())).collect();
        t.insert("street".into(), json!(main));
        let mut geo = geo.clone();
        if geo.circle.is_none() && geo.rect.is_none() {
            geo.circle = Some((lat, lon, NEAR_STREET_KM));
        }
        let mut hits = ids(data, clean, &t, &geo, false)?;
        let km = |p: &Value| Some(index::search::km(lat, lon, p["center"][1].as_f64()?, p["center"][0].as_f64()?));
        hits.retain(|(_, p)| crate::dedupe::layer(p) == "address" && km(p).is_some_and(|km| km < NEAR_STREET_KM));
        (!hits.is_empty()).then_some(hits)
    })
}

/// The address of a text that libpostal does not read (D171).
pub fn number_and_street(data: &Data, clean: &Map<String, Value>, parsed: &Map<String, Value>, geo: &Geo) -> Option<Vec<(f32, Value)>> {
    let mut hits = with_ids(data, clean, &address_parts(parsed)?, geo)?;
    hits.retain(|(_, p)| crate::dedupe::layer(p) == "address");
    (!hits.is_empty()).then_some(hits)
}

/// The Parser gives the text before the city: its number, and the other words are the street.
fn address_parts(parsed: &Map<String, Value>) -> Option<Map<String, Value>> {
    let subject = parsed.get("subject")?.as_str()?;
    let number = search::housenumber(subject)?;
    let street: Vec<&str> = subject.split_whitespace().filter(|w| *w != number).collect();
    if street.is_empty() {
        return None;
    }
    let mut t = Map::from_iter([("housenumber".to_owned(), json!(number)), ("street".to_owned(), json!(street.join(" ")))]);
    t.extend(parsed.get("admin").map(|a| ("city".to_owned(), a.clone())));
    Some(t)
}

/// D141: London has many "10 High Street", all with the same score. The nearest to the centre of the city comes first.
/// shortcut: only among the `querySize` best documents; add the distance to the search if the centre is not one of them.
fn nearest_first(hits: &mut [(f32, Value)], lat: f64, lon: f64) {
    let km = |p: &Value| index::search::km(lat, lon, p["center"][1].as_f64().unwrap_or(0.0), p["center"][0].as_f64().unwrap_or(0.0));
    for same in hits.chunk_by_mut(|a, b| a.0 == b.0) {
        same.sort_by(|a, b| km(&a.1).total_cmp(&km(&b.1)));
    }
}

/// The clause of one layer: its primary match, the secondary Admin matches, and the filters of the request.
fn clause(data: &Data, schema: &Schema, clean: &Map<String, Value>, t: &Map<String, Value>, layer: &str) -> Option<Box<dyn Query>> {
    let get = |k: &str| t.get(k).and_then(Value::as_str);
    let phrase = |field: &str, analyzer, v: &str, slop| q::phrase(schema, field, analyzer, v, slop, 1.0);
    let mut must: Vec<Option<Box<dyn Query>>> = Vec::new();
    let mut should: Vec<Box<dyn Query>> = Vec::new();
    // The first Admin input that the clause adds as a secondary match (`addSec*`).
    let from = match layer {
        "venue" => {
            must.push(phrase("phrase_default", Analyzer::Query, get("query")?, 0));
            // Not in Pelias: the street and the postcode of the venue add to its score (pelias/api#1570, pelias/query#136).
            should.extend(get("street").and_then(|v| phrase("address_street", Analyzer::Query, v, 4)));
            should.extend(get("postalcode").and_then(|v| phrase("address_zip", Analyzer::Zip, v, 0)));
            0
        }
        "address" => {
            must.push(phrase("address_number", Analyzer::Housenumber, get("housenumber")?, 0));
            must.push(phrase("address_street", Analyzer::Query, get("street")?, 4));
            if let Some(unit) = get("unit") {
                must.push(phrase("address_unit", Analyzer::Unit, unit, 0));
            }
            should.extend(phrase("phrase_default", Analyzer::Query, get("housenumber")?, 0));
            0
        }
        "housenumber" if get("street").is_none() => {
            must.push(phrase("address_number", Analyzer::Housenumber, get("housenumber")?, 0));
            0
        }
        "street" => {
            must.push(phrase("address_street", Analyzer::Query, get("street")?, 4));
            0
        }
        "postalcode" | "postalcode_structured" => {
            let z = get("postalcode")?;
            let mut any: Vec<_> = phrase("parent_postalcode", Analyzer::Admin, z, 0).into_iter().collect();
            if layer == "postalcode_structured" {
                any.extend(phrase("address_zip", Analyzer::Zip, z, 0));
            }
            must.push(q::any(any));
            2
        }
        "locality_as_borough" => {
            must.push(admin(data, schema, get("city")?, &["borough"]));
            3
        }
        _ => {
            let i = SECONDARY.iter().position(|(_, pts)| pts.contains(&layer))?;
            must.push(admin(data, schema, get(SECONDARY[i].0)?, &[layer]));
            i + 1
        }
    };
    if matches!(layer, "address" | "street" | "housenumber")
        && let Some(z) = get("postalcode")
    {
        should.extend(phrase("address_zip", Analyzer::Zip, z, 0));
    }
    for (k, pts) in &SECONDARY[from..] {
        if let Some(v) = get(k) {
            must.push(admin(data, schema, v, pts));
        }
    }
    let mut filters = search::filters(data, schema, clean);
    let layer = match layer {
        "housenumber" => "address",
        "postalcode_structured" => "postalcode",
        "locality_as_borough" => "borough",
        l => l,
    };
    let b = boost(layer);
    filters.push(q::terms(schema, "layer", &[layer.to_owned()])?);
    Some(Box::new(BoostQuery::new(search::query(must, should, filters)?, b)))
}

/// A phrase on `parent_<placetype>` for one of `pts`, or `parent_<placetype>_a` (`addSecondary` and `addPrimary`).
/// The index has no `_a` field: the ids of the Admin areas with this abbreviation replace it.
fn admin(data: &Data, schema: &Schema, value: &str, pts: &[&str]) -> Option<Box<dyn Query>> {
    let mut any: Vec<Box<dyn Query>> = pts.iter().filter_map(|pt| q::phrase(schema, &format!("parent_{pt}"), Analyzer::Admin, value, 0, 1.0)).collect();
    for (placetype, id) in data.areas.with_abbr(value.trim()) {
        if pts.contains(&placetype.as_str()) {
            any.extend(q::terms(schema, &format!("parent_{placetype}_id"), &[id.to_string()]));
        }
    }
    q::any(any)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    #[test]
    fn a_number_and_a_street_that_libpostal_does_not_read() {
        let parts = |v: Value| super::address_parts(v.as_object().unwrap()).map(Value::Object);
        let want = json!({ "housenumber": "10", "street": "Um Bierg", "city": "Luxembourg" });
        assert_eq!(parts(json!({ "subject": "10 Um Bierg", "admin": "Luxembourg" })), Some(want));
        assert_eq!(parts(json!({ "subject": "Um Bierg", "admin": "Luxembourg" })), None);
        assert_eq!(parts(json!({ "subject": "10 10" })), None);
    }

    #[test]
    fn admin_and_postcode() {
        let t = |v: serde_json::Value| super::admin_and_postcode(v.as_object().unwrap());
        assert!(t(json!({"city": "namur", "postalcode": "5000"})));
        assert!(!t(json!({"city": "namur"})));
        assert!(!t(json!({"road": "x", "city": "namur", "postalcode": "5000"})));
        assert!(!t(json!({"query": "bar", "postalcode": "5000"})));
    }

    #[test]
    fn address_layer_comes_back_only_if_automatic() {
        let has = |v: serde_json::Value| super::with_address_layer(v.as_object().unwrap()).contains_key("layers");
        assert!(!has(json!({"layers": ["street"]})));
        assert!(has(json!({"layers": ["street"], "positive_layers": ["street"]})));
        assert!(has(json!({"layers": ["street"], "negative_layers": ["address"]})));
    }

    #[test]
    fn the_nearest_of_the_same_addresses() {
        let at = |score: f32, lon: f64| (score, json!({ "center": [lon, 51.5] }));
        let mut hits = vec![at(9.0, 3.0), at(5.0, 0.4), at(5.0, -0.1), at(5.0, -0.4), at(1.0, -0.12)];
        super::nearest_first(&mut hits, 51.5, -0.12);
        assert_eq!(hits.iter().map(|h| h.1["center"][0].as_f64().unwrap()).collect::<Vec<_>>(), [3.0, -0.1, -0.4, 0.4, -0.12]);
    }

    #[test]
    fn query_types() {
        let t = |v: Value| v.as_object().unwrap().clone();
        use serde_json::Value;
        assert!(super::applies(&t(json!({"street": "rue de la loi", "housenumber": "16"}))));
        assert!(super::applies(&t(json!({"postalcode": "1000", "city": "bruxelles"}))));
        assert!(!super::applies(&t(json!({"query": "atomium"}))));
        assert!(!super::applies(&t(json!({"city": "gent"}))));
        let none = serde_json::Map::new();
        assert!(super::geodisambiguation(&none, Some(&t(json!({"city": "gent"})))));
        assert!(!super::geodisambiguation(&none, Some(&t(json!({"query": "atomium", "city": "gent"})))));
        assert!(!super::geodisambiguation(&none, Some(&t(json!({"postalcode": "9000", "city": "gent"})))));
        assert!(!super::geodisambiguation(&t(json!({"layers": ["address"]})), Some(&t(json!({"city": "gent"})))));
        assert!(super::geodisambiguation(&t(json!({"sources": ["whosonfirst"]})), None));
    }
}
