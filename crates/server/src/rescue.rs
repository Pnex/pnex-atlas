//! D70: when the first Place of a Pelias query does not have all the words of the text, the Rescue Index finds the
//! Places of the text with typos. They come first only when they have more of the words.

use analysis::Analyzer;
use index::place;
use index::search::{self as q, Geo};
use serde_json::{Map, Value, json};

use crate::{Data, search::strings};

/// The Places that each Partition gives. More Places do not give better answers, and each one costs a read of its document.
const LIMIT: usize = 10;

/// The same, if a filter of the request can remove most of these Places.
const LIMIT_FILTERED: usize = 40;

/// The regions that a search reads for the words of the text, if the memory is small. Each license has its own file of a region.
const LIKELY: usize = 8;

/// The cities of the text, also with a typo, whose regions it reads.
const CITIES: usize = 6;

/// A Place that does not have two words of the text is another place: the commune of Pelias is a better answer.
const TOO_BAD: f32 = 2.0;

/// Puts the Places of the Rescue Index before `places`. Returns the number of these Places, and if they have typos.
/// `admin_only`: libpostal read only Admin areas. A street can be an answer: libpostal reads a street with a typo
/// as a city. A venue, or a street for one word, is an answer only if it has all the words, and no area has them (D183).
pub fn first(data: &Data, clean: &Map<String, Value>, text: &str, prefix: bool, admin_only: bool, places: &mut Vec<Value>) -> (usize, bool) {
    if !places.is_empty() && crate::is_late() {
        return (0, false);
    }
    data.areas.names_ahead(places.iter());
    let pelias_langs = places.first().map(rescue::langs_of);
    let costs = |p: &Value| rescue::costs(text, p, &data.areas, pelias_langs.unwrap_or_else(|| rescue::langs_of(p)), prefix);
    let pelias_words = places.first().map(costs);
    let pelias = pelias_words.as_ref().map_or(f32::MAX, |c| c.iter().sum());
    if pelias == 0.0 || data.rescue.is_empty() {
        return (0, false);
    }
    // D79: Placeholder gives "Culpeper" before "Fairfax", because "Fairfax" is an old name of Culpeper with more people.
    let is_area = |p: &Value| !matches!(crate::dedupe::kind(crate::dedupe::layer(p)), "venue" | "address" | "street");
    // The displayed name is not always the usual name: OSM has "Lianhua" for "Qinting".
    let osm = if admin_only { data.areas.osm_names(text, false) } else { Vec::new() };
    let named =
        |p: &Value| osm.iter().any(|a| p["gid"] == *a.gid) || rescue::costs(text, p, &data.areas, rescue::langs_of(p), prefix).iter().all(|c| *c == 0.0);
    if admin_only && named_first(places, |p| is_area(p) && named(p)) {
        return (0, false);
    }
    // A street with no Place answers with one of its houses.
    let clean = &crate::fallback::with_address_layer(clean);
    let geo = crate::search::geo(clean, 1.0, 1.0, 50.0);
    let filtered = admin_only
        || geo.circle.is_some()
        || ["sources", "layers", "boundary.country", "boundary.gid"].iter().any(|k| clean.contains_key(*k))
        || !strings(clean, "categories").is_empty();
    let size = clean.get("size").and_then(Value::as_u64).unwrap_or(0) as usize;
    let limit = if filtered { LIMIT_FILTERED } else { size.clamp(LIMIT, LIMIT_FILTERED) };
    let query = rescue::Query { text, focus: geo.focus.map(|f| (f.0, f.1)), rect: geo.rect.map(|[s, w, n, e]| [w, s, e, n]), limit };
    let one_word = text.split_whitespace().nth(1).is_none();
    let complete = |words: &[f32]| words.iter().all(|c| *c < 1.0);
    let mut area = pelias_words.as_deref().is_some_and(complete);
    let (mut found, mut minor): (Vec<(f32, f32, Value)>, Vec<(f32, f32, Value)>) = Default::default();
    let all: Vec<_> = data.partitions.iter().zip(&data.rescue).collect();
    // D118: with a small memory, each region is many reads of the disk.
    let regions: Vec<Option<Vec<usize>>> = if storage::touch::is_enabled() {
        let points: Vec<(f64, f64)> = places
            .iter()
            .take(3)
            .filter_map(|p| Some((p["center"][1].as_f64()?, p["center"][0].as_f64()?)))
            .chain(geo.focus.map(|f| (f.0, f.1)))
            .chain(rescue::cities(text, CITIES))
            .collect();
        rescue::likely(&all.iter().map(|(_, r)| &***r).collect::<Vec<_>>(), text, &points, LIKELY).into_iter().map(Some).collect()
    } else {
        vec![None; all.len()]
    };
    let all: Vec<_> = all.into_iter().zip(regions).collect();
    let hits = crate::search::read_all(&all, |((partition, rescue), regions)| {
        rescue.search(&query, regions.as_deref()).into_iter().map(|(score, a)| (score, a, *partition)).collect::<Vec<_>>()
    });
    let hits: Vec<_> = hits.into_iter().flatten().collect();
    let copies = crate::search::read_all(&hits, |(score, a, (reader, schema))| Some((*score, place::stored(&reader.searcher(), schema, *a).ok()?)));
    data.areas.names_ahead(copies.iter().flatten().map(|c| &c.1));
    for (score, p) in copies.into_iter().flatten() {
        let words = costs(&p);
        let layer = crate::dedupe::kind(crate::dedupe::layer(&p));
        let not_admin = layer == "venue" || one_word && matches!(layer, "address" | "street");
        if !allowed(clean, &geo, &p) {
            continue;
        }
        // A word that the Place of Pelias has must not be lost: "Rue X, Chimay" is not a shop of Chimay.
        if pelias_words.iter().flatten().zip(&words).all(|(a, b)| *a == 1.0 || *b < 1.0) {
            let all = complete(&words);
            let hit = (words.iter().sum(), score, p);
            if !admin_only || !not_admin {
                area |= all;
                found.push(hit);
            } else if all {
                minor.push(hit);
            }
        }
    }
    if !area {
        found.append(&mut minor);
    }
    found.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| other_number(text, &a.2).cmp(&other_number(text, &b.2))).then(b.1.total_cmp(&a.1)));
    let best = found.first().map(|f| f.0);
    if let Some(i) = found.iter().position(|f| Some(f.0) == best && is_street_of_venue(text, &f.2, &found[0].2)) {
        found[..=i].rotate_right(1);
    }
    // The street is correct, but the Rescue Index does not give the house of the text, or it gives a house for a street.
    let top = found.first().filter(|f| f.0 < pelias).map(|f| (f.0, &f.2)).or(places.first().map(|p| (pelias, p)));
    if let Some((cost, p)) = top.filter(|t| t.0 < TOO_BAD) {
        let number = crate::search::housenumber(text);
        let other = match &number {
            Some(n) => matches!(crate::dedupe::layer(p), "street" | "address") && !has_number(n, p),
            None => other_number(text, p) || is_venue(p),
        };
        let better = if other { same_street(data, clean, &geo, p, number.as_deref()) } else { Vec::new() };
        // The nearest one, if two have the same cost.
        let better = better.into_iter().map(|p| (costs(&p).iter().sum::<f32>(), p)).min_by(|a, b| a.0.total_cmp(&b.0));
        let better = better.filter(|b| b.0 < cost || number.is_none() && b.0 <= cost && (!is_venue(p) || is_street_of_venue(text, &b.1, p)));
        if let Some((new, p)) = better {
            found.insert(0, (new, 0.0, p));
        }
    }
    let best = found.first().map_or(f32::MAX, |f| f.0);
    if best >= pelias.min(TOO_BAD) {
        return (0, false);
    }
    found.retain(|f| f.0 <= best);
    let n = found.len();
    places.retain(|p| found.iter().all(|f| f.2["gid"] != p["gid"]));
    places.splice(0..0, found.into_iter().map(|f| f.2));
    (n, best > 0.0)
}

fn is_venue(p: &Value) -> bool {
    crate::dedupe::kind(crate::dedupe::layer(p)) == "venue"
}

fn has_number(number: &str, p: &Value) -> bool {
    p["address"]["number"][0].as_str().is_some_and(|n| n.eq_ignore_ascii_case(number))
}

/// An address with a number that is not in the text: the street is a better answer, and no house of it is the correct one.
fn other_number(text: &str, p: &Value) -> bool {
    crate::dedupe::layer(p) == "address" && !text.split(|c: char| !c.is_alphanumeric()).any(|w| has_number(w, p))
}

/// The bus stop "Gent Europalaan" has the name of the street "Europalaan", and a word that is not in the text.
/// A shop is in the answer because its address has the street, but its name is not in the text.
/// The street also comes before a venue with the same name in its town.
fn is_street_of_venue(text: &str, street: &Value, venue: &Value) -> bool {
    use crate::{dedupe::layer, venue::words};
    let town = |p: &Value| p["parent"]["locality"][0]["id"].clone();
    if layer(street) != "street" || !is_venue(venue) || town(street) != town(venue) {
        return false;
    }
    let of = |v: &Value| words(v.as_str().unwrap_or(""));
    // The words after the comma are the town: "WoodCutter Antwerp" is not in "Plentinkaai, Antwerp".
    let subject = words(text.split(',').next().unwrap_or(""));
    let (street, name) = (of(&street["name"]["default"][0]), of(&venue["name"]["default"][0]));
    (street.iter().all(|w| name.contains(w)) || street == of(&venue["address"]["street"][0])) && name.iter().all(|w| street.contains(w) || !subject.contains(w))
}

/// Two houses of one street are not farther than this distance, in km. Their town is not a check: many addresses have no town.
const SAME_STREET: f64 = 5.0;

/// The houses `number` in the street of `p`, the nearest first. With no number, the street. `p` can be a venue with the name of the street.
fn same_street(data: &Data, clean: &Map<String, Value>, geo: &Geo, p: &Value, number: Option<&str>) -> Vec<Value> {
    let (layer, field) = if number.is_some() { ("address", "address_street") } else { ("street", "phrase_default") };
    let layers = strings(clean, "layers");
    if !layers.is_empty() && !layers.iter().any(|l| l == layer) {
        return Vec::new();
    }
    let name = if crate::dedupe::layer(p) == "address" { &p["address"]["street"][0] } else { &p["name"]["default"][0] };
    let (Some(name), Some(lat), Some(lon)) = (name.as_str(), p["center"][1].as_f64(), p["center"][0].as_f64()) else { return Vec::new() };
    let mut only = clean.clone();
    only.insert("layers".into(), json!([layer]));
    let near = Geo { circle: Some((lat, lon, SAME_STREET)), ..geo.clone() };
    let found = crate::search::places(data, &only, &near, |schema| {
        // A bus stop has the name of its town, then the name of the street. A shop has the street in its address.
        let of_venue = [name.split_once(' ').map(|n| n.1), p["address"]["street"][0].as_str()].into_iter().flatten().filter(|_| is_venue(p));
        let names = std::iter::once(name).chain(of_venue);
        let mut must = vec![q::any(names.filter_map(|n| q::phrase(schema, field, Analyzer::Query, n, 0, 1.0)).collect())];
        must.extend(number.map(|n| q::phrase(schema, "address_number", Analyzer::Housenumber, n, 0, 1.0)));
        crate::search::query(must, Vec::new(), crate::search::filters(data, schema, &only))
    });
    let km = |p: &Value| index::search::km(lat, lon, p["center"][1].as_f64().unwrap_or(0.0), p["center"][0].as_f64().unwrap_or(0.0));
    let mut found: Vec<Value> = found.into_iter().map(|f| f.1).filter(|p| allowed(clean, geo, p)).collect();
    found.sort_by(|a, b| km(a).total_cmp(&km(b)));
    found
}

/// Puts the Places with all the words of the text first, in the same order. Returns `false` if there is none.
fn named_first(places: &mut [Value], named: impl Fn(&Value) -> bool) -> bool {
    places.sort_by_cached_key(|p| !named(p));
    places.first().is_some_and(named)
}

/// The text of a structured request. The county, the region and the country are not in it: the Places can have other names for them.
pub fn structured_text(t: &Map<String, Value>) -> String {
    let get = |k: &str| t.get(k).and_then(Value::as_str).filter(|v| !v.is_empty());
    let join = |keys: &[&str]| keys.iter().filter_map(|k| get(k)).collect::<Vec<_>>().join(" ");
    [join(&["query"]), join(&["housenumber", "street"]), join(&["neighbourhood", "borough"]), join(&["postalcode", "city"])]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The filters of `search::filters` and the boundaries, on a stored Place.
fn allowed(clean: &Map<String, Value>, geo: &Geo, p: &Value) -> bool {
    let has = |k: &str, v: &[&str]| {
        let asked = strings(clean, k);
        asked.is_empty() || asked.iter().any(|a| v.iter().any(|v| a.eq_ignore_ascii_case(v)))
    };
    let mut gid = p["gid"].as_str().unwrap_or("").split(':');
    let (source, layer) = (gid.next().unwrap_or(""), gid.next().unwrap_or(""));
    let categories: Vec<&str> = p["category"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let asked = strings(clean, "categories");
    let areas = || p["parent"].as_object().into_iter().flat_map(|o| o.values()).flat_map(|v| v.as_array().into_iter().flatten());
    let countries: Vec<&str> = ["country", "dependency"].iter().filter_map(|pt| p["parent"][*pt][0]["abbr"].as_str()).collect();
    let (lon, lat) = (p["center"][0].as_f64().unwrap_or(0.0), p["center"][1].as_f64().unwrap_or(0.0));
    has("sources", &[source])
        && has("layers", &[layer])
        && (asked.is_empty()
            || asked.iter().any(|a| a.strip_suffix('*').map_or_else(|| categories.contains(&a.as_str()), |key| categories.iter().any(|c| c.starts_with(key)))))
        && has("boundary.country", &countries)
        && clean.get("boundary.gid").is_none_or(|id| areas().any(|a| a["id"] == *id))
        && geo.rect.is_none_or(|[s, w, n, e]| (s..=n).contains(&lat) && (w..=e).contains(&lon))
        && geo.circle.is_none_or(|(a, o, km)| crate::geolib_distance(a, o, lat, lon) <= km * 1000.0)
}

/// The confidence and the match type of a Place with typos. `exact` is for a Place that has the words of the text.
pub fn with_typos(f: &mut Value) {
    f["properties"]["confidence"] = json!(0.8);
    f["properties"]["match_type"] = json!("fallback");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_named_places_first() {
        let sort = |named: &[&str]| {
            let mut p = vec![json!("Culpeper"), json!("Fairfax"), json!("Waterford"), json!("Fairfax County")];
            (named_first(&mut p, |p| named.contains(&p.as_str().unwrap())), p)
        };
        assert_eq!(sort(&["Fairfax", "Fairfax County"]), (true, vec![json!("Fairfax"), json!("Fairfax County"), json!("Culpeper"), json!("Waterford")]));
        assert_eq!(sort(&[]), (false, vec![json!("Culpeper"), json!("Fairfax"), json!("Waterford"), json!("Fairfax County")]));
    }

    #[test]
    fn an_address_that_the_text_does_not_ask() {
        let p = |layer: &str| json!({ "gid": format!("openaddresses:{layer}:1"), "address": { "number": ["8A"], "street": ["Rue X"] } });
        let other = |text: &str, layer: &str| super::other_number(text, &p(layer));
        assert_eq!([other("Rue X, Arlon", "address"), other("8a, Rue X", "address"), other("Rue X", "street")], [true, false, false]);
    }

    #[test]
    fn a_street_and_its_bus_stop() {
        let p = |layer: &str, name: &str| json!({ "gid": format!("openstreetmap:{layer}:1"), "name": { "default": [name] } });
        let first = |text: &str, venue: &str| is_street_of_venue(text, &p("street", "Europalaan"), &p("venue", venue));
        assert!(first("Euroalaan, Ghent", "Gent Europalaan"));
        assert!(first("Euroalaan, Ghent", "Europalaan"));
        assert!(!first("Gent Euroalaan", "Gent Europalaan"));
        assert!(!first("Euroalaan", "Europa"));
        let mut shop = p("venue", "Horta Ghent");
        shop["address"] = json!({ "street": ["Europalaan"] });
        let first = |text: &str| is_street_of_venue(text, &p("street", "Europalaan"), &shop);
        assert!(first("Euroalaan, Ghent"));
        assert!(!first("Horta Euroalaan, Ghent"));
    }

    #[test]
    fn text_of_a_structured_request() {
        let t = json!({ "housenumber": "10", "street": "Rue X", "city": "Arlon", "postalcode": "6700", "country": "BEL", "query": "" });
        assert_eq!(structured_text(t.as_object().unwrap()), "10 Rue X, 6700 Arlon");
    }
}
