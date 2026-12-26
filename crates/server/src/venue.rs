//! D63: the venue whose full name starts the text. libpostal and the Parser read "Pont du Moulin, Cohennoz" as a
//! street, and "École maternelle Jean Macé" as a school in Macé.

use analysis::Analyzer;
use index::search::{self as q, Geo};
use index::tantivy::query::{ConstScoreQuery, Query};
use serde_json::{Map, Value, json};

use crate::{Data, search};

/// The Admin areas that the words after the name can give.
const AREAS: [&str; 7] = ["neighbourhood", "borough", "locality", "localadmin", "county", "region", "country"];

/// The fields with the names of `names`. An Index of an earlier Build has the first one only.
const PHRASES: [&str; 2] = ["phrase_default", "phrase_en"];

/// The distance in km from the point of a commune to its venues (D78).
const CITY_KM: f64 = 15.0;

fn words(text: &str) -> Vec<String> {
    q::tokens(Analyzer::Query, text).into_iter().map(|t| t.1).collect()
}

/// All the words of `name` are the first words of the text.
fn starts(text: &[String], name: &str) -> bool {
    let name = words(name);
    !name.is_empty() && text.starts_with(&name)
}

/// The local names of a Place, then its English names: "Eiffel Tower" is a name of "Tour Eiffel" (D122).
fn names(p: &Value) -> impl Iterator<Item = &str> {
    ["default", "en"].into_iter().flat_map(|lang| p["name"][lang].as_array().into_iter().flatten().filter_map(Value::as_str))
}

/// The number of words of each name of this Place that starts the text.
fn full_names(text: &[String], p: &Value) -> Vec<usize> {
    names(p).filter(|n| starts(text, n)).map(|n| words(n).len()).collect()
}

/// The words after the name are the full name of the commune of this Place.
fn in_city(text: &[String], p: &Value) -> bool {
    let cities: Vec<_> = ["locality", "localadmin"].iter().filter_map(|pt| p["parent"][pt][0]["name"].as_str()).map(words).collect();
    full_names(text, p).iter().any(|n| cities.iter().any(|c| text[*n..] == c[..]))
}

/// The text starts with the street of this Place, or it is the name of this Admin area: the response is correct as it is.
fn answers(text: &[String], p: &Value) -> bool {
    let street = match crate::dedupe::layer(p) {
        "street" => &p["name"]["default"][0],
        "address" => &p["address"]["street"][0],
        "venue" => return false,
        _ => return p["name"]["default"][0].as_str().is_some_and(|n| words(n) == text),
    };
    street.as_str().is_some_and(|s| starts(text, s))
}

/// Puts the venues whose full name starts the text before `hits`. The other words must be in the names of their Admin
/// areas. No change if the first hit has the street of the text, is the Admin area of the text, or has the house number `number`.
pub fn first(data: &Data, clean: &Map<String, Value>, text: &str, number: bool, geo: &Geo, hits: &mut Vec<(f32, Value)>) {
    let all = words(text);
    if hits.first().is_some_and(|(_, p)| answers(&all, p) || (number && crate::dedupe::layer(p) == "address")) {
        return;
    }
    let layers = search::strings(clean, "layers");
    if !layers.is_empty() && !layers.iter().any(|l| l == "venue") {
        return;
    }
    let mut clean = clean.clone();
    clean.insert("layers".into(), json!(["venue"]));
    // The exact names are not always the best text scores: read more documents than the response needs.
    clean.insert("querySize".into(), json!(100));
    let mut venues = search::places(data, &clean, geo, |schema| {
        let word = |(i, w): (usize, &str)| -> Option<Box<dyn Query>> {
            // The first word is always in the name.
            let areas = AREAS.iter().filter(|_| i > 0).filter_map(|pt| q::match_all(schema, &format!("parent_{pt}"), Analyzer::Admin, w, 1.0));
            // The Admin areas add nothing to the score: "Gare du Nord" is not better in the department "Nord".
            let areas = areas.map(|a| Box::new(ConstScoreQuery::new(a, 0.0)) as Box<dyn Query>);
            q::any_at(PHRASES.iter().filter_map(|f| q::match_all(schema, f, Analyzer::Query, w, 1.0)).chain(areas).collect())
        };
        let scoring: Vec<_> = text.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !words(w).is_empty()).enumerate().map(word).collect::<Option<_>>()?;
        let required = scoring.len();
        // The rarest word gives the candidates: "de" and "la" are in the commune of millions of addresses.
        Some(q::pruned(scoring, required, Vec::new(), search::filters(data, schema, &clean)))
    });
    venues.retain(|(_, p)| !full_names(&all, p).is_empty());
    // "Église, Saint-Samson": the commune "Saint-Samson" before "Saint-Samson-sur-Rance".
    // D122: the best known Place with the full name first, "Eiffel Tower" in Paris before the one of Las Vegas.
    let near = geo.focus.is_some();
    venues.sort_by_key(|(_, p)| {
        let whole = full_names(&all, p).contains(&all.len());
        (!in_city(&all, p), !whole, std::cmp::Reverse(if whole && !near { popularity(p) } else { 0 }))
    });
    let known = venues.iter().filter(|(_, p)| full_names(&all, p).contains(&all.len())).map(|(_, p)| popularity(p)).max().unwrap_or(0);
    venues.splice(0..0, stations(data, &clean, text, geo, known));
    // The full text can be the name: "First Baptist Church Camelot" is not in the town "Camelot".
    if !venues.iter().any(|(_, p)| in_city(&all, p) || full_names(&all, p).contains(&all.len())) {
        venues.splice(0..0, near_city(data, &clean, text, geo));
    }
    hits.splice(0..0, venues);
}

fn popularity(p: &Value) -> u64 {
    p["popularity"].as_u64().unwrap_or(0)
}

/// The words for a railway station, before or after its name.
const STATION: [&str; 12] =
    ["railway station", "train station", "station", "hauptbahnhof", "bahnhof", "gare de", "gare d'", "gare", "estación de", "estacion de", "stazione di", "駅"];

/// "Tokyo" for "Tokyo Station" and for "gare de Tokyo".
fn station_name(text: &str) -> Option<String> {
    let text = text.trim().to_lowercase();
    let name = STATION.iter().find_map(|w| {
        let spaces = !w.ends_with(['\'', '駅']);
        let after = text.strip_suffix(w).filter(|n| !spaces || n.ends_with(' '));
        after.or_else(|| text.strip_prefix(w).filter(|n| !spaces || n.starts_with(' ')))
    })?;
    Some(name.trim().to_owned()).filter(|n| !words(n).is_empty())
}

/// D122: OSM gives the name "Tokyo" to the station, and "Tokyo Station" is the name of some restaurants. The stations whose
/// full name is the text without the word "station", if they are better known than `known`.
pub fn stations(data: &Data, clean: &Map<String, Value>, text: &str, geo: &Geo, known: u64) -> Vec<(f32, Value)> {
    let Some(name) = station_name(text) else { return Vec::new() };
    let layers = search::strings(clean, "layers");
    if clean.contains_key("categories") || (!layers.is_empty() && !layers.iter().any(|l| l == "venue")) {
        return Vec::new();
    }
    let mut clean = clean.clone();
    clean.insert("layers".into(), json!(["venue"]));
    clean.insert("categories".into(), json!(["transport:station"]));
    let mut found = search::places(data, &clean, geo, |schema| {
        let name = q::any(PHRASES.iter().filter_map(|f| q::match_all(schema, f, Analyzer::Query, &name, 1.0)).collect());
        search::query(vec![name], Vec::new(), search::filters(data, schema, &clean))
    });
    let name = words(&name);
    found.retain(|(_, p)| popularity(p) > known.max(KNOWN) && full_names(&name, p).contains(&name.len()));
    found.sort_by_key(|(_, p)| std::cmp::Reverse(popularity(p)));
    found
}

/// The text as a name and a commune, the longest commune first: "Patrick Springs" before "Springs".
fn splits(text: &str) -> Vec<(String, String)> {
    let tokens: Vec<&str> = text.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !words(w).is_empty()).collect();
    (1..tokens.len()).map(|i| (tokens[..i].join(" "), tokens[i..].join(" "))).collect()
}

/// D78: the venue with the exact name around the commune of the text, the nearest first. The city of the post office is
/// not a parent of a venue out of its limits: "Burgess Creek, Lebanon" is only in "Russell County".
fn near_city(data: &Data, clean: &Map<String, Value>, text: &str, geo: &Geo) -> Vec<(f32, Value)> {
    if geo.circle.is_some() || geo.rect.is_some() {
        return Vec::new();
    }
    for (name, city) in splits(text) {
        if !data.placeholder.is_name(&city) {
            continue;
        }
        let name_words = words(&name);
        let mut near: Vec<(f64, (f32, Value))> = Vec::new();
        let communes = crate::areas::read_or_fail(data.placeholder.search(&city, None));
        for c in communes.iter().filter(|c| matches!(c.placetype.as_str(), "locality" | "localadmin")).take(crate::COMMUNES) {
            let (lat, lon) = (c.geom.lat, c.geom.lon);
            let around = Geo { circle: Some((lat, lon, CITY_KM)), focus: Some((lat, lon, 3.0)), ..geo.clone() };
            let venues = search::places(data, clean, &around, |schema| {
                search::query(vec![q::match_all(schema, "phrase_default", Analyzer::Query, &name, 1.0)], Vec::new(), search::filters(data, schema, clean))
            });
            let exact = venues.into_iter().filter(|(_, p)| full_names(&name_words, p).contains(&name_words.len()));
            near.extend(exact.map(|v| (q::km(lat, lon, v.1["center"][1].as_f64().unwrap_or(0.0), v.1["center"][0].as_f64().unwrap_or(0.0)), v)));
        }
        if !near.is_empty() {
            near.sort_by(|a, b| a.0.total_cmp(&b.0));
            return near.into_iter().map(|n| n.1).collect();
        }
    }
    Vec::new()
}

/// The name, or one language of a name with two languages ("Avenue Louise - Louizalaan"), starts with the typed text.
fn typed(text: &[String], name: &str) -> bool {
    let Some((last, complete)) = text.split_last() else { return false };
    std::iter::once(name).chain(name.split(" - ")).any(|n| {
        let n = words(n);
        n.starts_with(complete) && n.get(complete.len()).is_some_and(|w| w.starts_with(last.as_str()))
    })
}

/// The popularity of a venue with a Wikipedia or a Wikidata tag (`popularity_map.json`).
const KNOWN: u64 = 3000;

/// D67: in autocomplete, a venue that is not known and whose name does not start with the text comes after the other
/// Places. "Avenue Lou" gave the bus stop "Izan Avenue Louise" before the street. "eiffel" still gives "Tour Eiffel".
pub fn minor_last(places: &mut [(f32, Value)], text: &str) {
    let text = words(text);
    places.sort_by_key(|(_, p)| {
        crate::dedupe::layer(p) == "venue"
            && popularity(p) < KNOWN
            && !names(p).any(|n| typed(&text, n))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minor_venues_last() {
        let p = |layer: &str, name: &str, popularity: u64| (1.0, json!({ "gid": format!("openstreetmap:{layer}:1"), "name": { "default": [name] }, "popularity": popularity }));
        let order = |text: &str, mut places: Vec<(f32, Value)>| {
            minor_last(&mut places, text);
            places[0].1["name"]["default"][0].as_str().unwrap().to_owned()
        };
        assert_eq!(order("Avenue Lou", vec![p("venue", "Izan Avenue Louise", 1000), p("street", "Avenue Louise", 0)]), "Avenue Louise");
        assert_eq!(order("louiza", vec![p("venue", "Hotel Louiza", 0), p("venue", "Avenue Louise - Louizalaan", 0)]), "Avenue Louise - Louizalaan");
        assert_eq!(order("eiffel", vec![p("venue", "Tour Eiffel", 9000), p("venue", "Eiffel Café", 0)]), "Tour Eiffel");
    }

    #[test]
    fn names_of_stations() {
        let name = |t: &str| station_name(t);
        assert_eq!(name("Tokyo Station").as_deref(), Some("tokyo"));
        assert_eq!(name("beijing railway station").as_deref(), Some("beijing"));
        assert_eq!(name("Gare de Tokyo").as_deref(), Some("tokyo"));
        assert_eq!(name("gare d'Osaka").as_deref(), Some("osaka"));
        assert_eq!(name("東京駅").as_deref(), Some("東京"));
        assert!(["Playstation", "station", "Garenne", "Tokyo", "駅"].iter().all(|t| name(t).is_none()));
        let tower = json!({ "name": { "default": ["Tour Eiffel"], "en": ["Eiffel Tower"] } });
        assert_eq!(full_names(&words("eiffel tower"), &tower), [2]);
    }

    #[test]
    fn the_longest_commune_first() {
        let s = splits("Mill Creek, PATRICK SPRINGS");
        assert_eq!(s[0], ("Mill".into(), "Creek PATRICK SPRINGS".into()));
        assert_eq!(s[1], ("Mill Creek".into(), "PATRICK SPRINGS".into()));
        assert_eq!(s.len(), 3);
        assert!(splits("Exxon").is_empty() && splits("").is_empty());
    }

    #[test]
    fn names_at_the_start() {
        let text = words("Pont du Moulin, Cohennoz");
        assert!(starts(&text, "Pont du moulin"));
        assert!(!starts(&text, "Moulin"));
        assert!(!starts(&text, "Pont du Moulin Neuf"));
        assert!(!starts(&text, ""));
        let street = |s: &str| json!({ "gid": "openstreetmap:street:1", "layer": "street", "name": { "default": [s] } });
        assert!(answers(&text, &street("Pont du Moulin")));
        let area = |n: &str| json!({ "gid": "whosonfirst:locality:1", "name": { "default": [n] } });
        assert!(answers(&text, &area("Pont du Moulin Cohennoz")));
        assert!(!answers(&text, &area("Pont")));
        let venue = |city: &str| json!({ "name": { "default": ["Pont du Moulin"] }, "parent": { "locality": [{ "name": city }] } });
        assert!(in_city(&text, &venue("Cohennoz")));
        assert!(!in_city(&text, &venue("Cohennoz-le-Haut")));
        let address = json!({ "gid": "openaddresses:address:1", "address": { "number": ["10"], "street": ["Pont du Moulin"] } });
        assert!(answers(&text, &address));
        assert!(!answers(&text, &street("Rue du Pont du Moulin")));
    }
}
