//! D63: the venue whose full name starts the text. libpostal and the Parser read "Pont du Moulin, Cohennoz" as a
//! street, and "École maternelle Jean Macé" as a school in Macé.

use analysis::Analyzer;
use index::search::{self as q, Geo};
use index::tantivy::query::{ConstScoreQuery, Query};
use serde_json::{Map, Value, json};
use std::sync::Arc;

use crate::{Data, search};

/// The Admin areas that the words after the name can give.
const AREAS: [&str; 7] = ["neighbourhood", "borough", "locality", "localadmin", "county", "region", "country"];

/// The fields with the names of `names`. An Index of an earlier Build has the first one only.
const PHRASES: [&str; 2] = ["phrase_default", "phrase_en"];

/// The distance in km from the point of a commune to its venues (D78).
const CITY_KM: f64 = 15.0;

pub fn words(text: &str) -> Vec<String> {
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

/// The words after the name are the full name of the commune of this Place, then only words of its larger areas.
/// "Starbucks, Brooklyn" is in the borough Brooklyn, and "Target, Albany, NY" in Albany (pelias/api#1491).
fn in_city(text: &[String], p: &Value) -> bool {
    let parent = |pts: &[&str], key: &str| -> Vec<Vec<String>> { pts.iter().filter_map(|pt| p["parent"][pt][0][key].as_str()).map(words).collect() };
    let cities = parent(&["locality", "localadmin", "borough"], "name");
    const LARGER: [&str; 5] = ["county", "region", "macroregion", "country", "dependency"];
    let larger: Vec<String> = [parent(&LARGER, "name"), parent(&LARGER, "abbr")].concat().concat();
    full_names(text, p).iter().any(|n| cities.iter().any(|c| text[*n..].starts_with(c) && text[*n + c.len()..].iter().all(|w| larger.contains(w))))
}

/// The text starts with the street of this Place, or it is the name of this Admin area: the response is correct as it is.
fn answers(text: &[String], p: &Value) -> bool {
    let street = match layer(p) {
        "street" => &p["name"]["default"][0],
        "address" => &p["address"]["street"][0],
        "venue" => return false,
        _ => return p["name"]["default"][0].as_str().is_some_and(|n| words(n) == text),
    };
    // A street of a village with the name "Metro Station" is not the answer for "metro station Santiago".
    street.as_str().is_some_and(|s| starts(text, s) && !KINDS.iter().any(|k| k.words.iter().any(|w| words(w) == words(s))))
}

/// Puts the venues whose full name starts the text before `hits`. The other words must be in the names of their Admin
/// areas. If the first hit has the street of the text, is the Admin area of the text, or has the house number `number`, only
/// a famous venue can come before it. Returns `true` if a well-known Place is now the first one.
pub fn first(data: &Data, clean: &Map<String, Value>, text: &str, number: bool, geo: &Geo, hits: &mut Vec<(f32, Value)>) -> bool {
    let all = words(text);
    if hits.first().is_some_and(|(_, p)| answers(&all, p) || (number && layer(p) == "address")) {
        return !number && famous(data, clean, text, geo, hits);
    }
    let Some(mut clean) = venues_only(data, clean) else { return false };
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
        let scoring: Vec<_> =
            text.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !words(w).is_empty()).enumerate().map(word).collect::<Option<_>>()?;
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
    let mut stations = stations(data, &clean, text, geo, known);
    if stations.is_empty() {
        stations = kind_in_city(data, &clean, text, geo, &venues);
    }
    let known = !stations.is_empty();
    venues.retain(|(_, p)| !stations.iter().any(|(_, s)| s["gid"] == p["gid"]));
    venues.splice(0..0, stations);
    // The full text can be the name: "First Baptist Church Camelot" is not in the town "Camelot".
    if !known && !venues.iter().any(|(_, p)| in_city(&all, p) || full_names(&all, p).contains(&all.len())) {
        venues.splice(0..0, near_city(data, &clean, text, geo));
    }
    hits.splice(0..0, venues);
    known
}

/// D172: puts the venues of the text before the areas `hits`, when no area has all the words of the text.
pub fn in_area(data: &Data, clean: &Map<String, Value>, text: &str, geo: &Geo, hits: &mut Vec<(f32, Value)>) {
    let all = words(text);
    if !hits.first().is_some_and(|(_, p)| search::words_found(text, p) < 1.0 && is_in_text(&all, p)) {
        return;
    }
    let mut venues = Vec::new();
    first(data, clean, text, false, geo, &mut venues);
    venues.retain(|(_, p)| in_area_of_text(&all, p));
    hits.splice(0..0, venues);
}

/// The text has a name of this area. "NYC, USA" gives "New York": Placeholder knows the word "NYC", and it is not a venue.
fn is_in_text(text: &[String], p: &Value) -> bool {
    names(p).map(words).any(|n| !n.is_empty() && n.iter().all(|w| text.contains(w)))
}

/// The full name of this venue starts the text, and the other words are in the names of its areas.
fn in_area_of_text(text: &[String], p: &Value) -> bool {
    let areas: Vec<String> = AREAS.iter().filter_map(|pt| p["parent"][pt][0]["name"].as_str()).flat_map(words).collect();
    full_names(text, p).iter().any(|n| text[*n..].iter().all(|w| areas.contains(w)))
}

/// The request with the venues only, and with the Places in a layer of the operator. `None` if it asks for other layers.
fn venues_only(data: &Data, clean: &Map<String, Value>) -> Option<Map<String, Value>> {
    let asked = search::strings(clean, "layers");
    let all = if asked.is_empty() { &data.types.layers } else { &asked };
    let venues: Vec<&String> = all.iter().filter(|l| crate::dedupe::kind(l) == "venue").collect();
    let mut clean = clean.clone();
    clean.insert("layers".into(), json!(venues));
    (!venues.is_empty()).then_some(clean)
}

/// The layer, but `venue` for a layer of the operator.
fn layer(p: &Value) -> &str {
    crate::dedupe::kind(crate::dedupe::layer(p))
}

/// The popularity of a monument. Many shops and hotels with a Wikidata tag have less.
const FAMOUS: u64 = 5000;

/// The popularity of a monument that people know with the end of its name: "Sagrada Família" for "Basílica de la Sagrada Família".
const VERY_FAMOUS: u64 = 20_000;

/// A hit has the full name `text`, or the first one is not a town: its name is only near the text.
pub fn is_small(text: &str, hits: &[(f32, Value)]) -> bool {
    let text = words(text);
    let small = |p: &Value| is_small_layer(p) && p["population"].as_u64().unwrap_or(0) < TOWN;
    hits.first().is_none_or(|(_, p)| small(p)) || hits.iter().any(|(_, p)| full_names(&text, p).contains(&text.len()))
}

fn is_small_layer(p: &Value) -> bool {
    matches!(layer(p), "address" | "street" | "neighbourhood" | "borough" | "locality" | "localadmin" | "venue")
}

/// An area with more people is the answer, and it needs no search of the venues.
const TOWN: u64 = 10_000;

/// The areas and the streets of `hits` with the full name `text`.
fn areas_named<'a>(text: &'a [String], hits: &'a [(f32, Value)]) -> impl Iterator<Item = &'a Value> {
    hits.iter().map(|h| &h.1).filter(|p| layer(p) != "venue" && (full_names(text, p).contains(&text.len()) || answers(text, p)))
}

/// The largest population of the small areas with the full name `text`, or the popularity of the neighbourhoods. `None` if one
/// of them is a town or a large area.
fn size_of_name(text: &[String], hits: &[(f32, Value)]) -> Option<u64> {
    areas_named(text, hits)
        .map(|p| {
            let people = p["population"].as_u64().unwrap_or(0);
            match layer(p) {
                "address" | "street" => Some(0),
                "neighbourhood" | "borough" | "macrohood" => Some(popularity(p)),
                // "Sagrada Familia" is also a county of Chile.
                "locality" | "localadmin" | "county" => Some(people).filter(|n| *n < TOWN),
                _ => None,
            }
        })
        .try_fold(0, |max, n| Some(n?.max(max)))
}

/// A monument with the full name `text`. If an area or a street has this name (`area`), it is not a station: this one only takes its name.
fn is_famous(text: &[String], p: &Value, area: bool) -> bool {
    let transport = p["category"].as_array().into_iter().flatten().filter_map(Value::as_str).any(|c| c.starts_with("transport"));
    // Not the neighbourhood: "Central Park" in New York has its name.
    let areas = ["locality", "localadmin"].iter().filter_map(|pt| p["parent"][pt][0]["name"].as_str());
    let end = || popularity(p) >= VERY_FAMOUS && text.len() > 1 && names(p).any(|n| words(n).ends_with(text));
    popularity(p) >= FAMOUS && !(area && transport) && (full_names(text, p).contains(&text.len()) || end()) && !areas.into_iter().any(|a| words(a) == text)
}

/// D124: puts the famous venues with the full name `text` first, the best known one before the others. "Brandenburg Gate" is
/// also a street in Arkansas. A town with more people than the popularity of the venue stays first. A focus point asks for the
/// near Places. Returns `false` if there is no such venue.
pub fn famous(data: &Data, clean: &Map<String, Value>, text: &str, geo: &Geo, hits: &mut Vec<(f32, Value)>) -> bool {
    let Some(mut clean) = venues_only(data, clean).filter(|c| geo.focus.is_none() && search::strings(c, "categories").is_empty()) else { return false };
    let all = words(text);
    let Some(size) = size_of_name(&all, hits) else { return false };
    // The stations with the name are often better known, and the rule drops them.
    clean.insert("querySize".into(), json!(50));
    let mut found = search::places(data, &clean, geo, |schema| {
        // One text score for all: the popularity gives the order.
        let name = q::any(PHRASES.iter().filter_map(|f| q::match_all(schema, f, Analyzer::Query, text, 1.0)).collect())?;
        search::query(vec![Some(Box::new(ConstScoreQuery::new(name, 1.0)))], Vec::new(), search::filters(data, schema, &clean))
    });
    let area = areas_named(&all, hits).next().is_some() || data.placeholder.is_name(text);
    found.retain(|(_, p)| popularity(p) > size && is_famous(&all, p, area));
    // "Big Ben" is also a mountain on an island with no country.
    found.sort_by_key(|(_, p)| (std::cmp::Reverse(popularity(p)), p["parent"]["country"][0]["name"].is_null()));
    let some = !found.is_empty();
    hits.retain(|(_, h)| !found.iter().any(|(_, p)| p["gid"] == h["gid"]));
    hits.splice(0..0, found);
    some
}

fn popularity(p: &Value) -> u64 {
    p["popularity"].as_u64().unwrap_or(0)
}

/// The words for a railway station, before or after its name.
const STATION: [&str; 12] =
    ["railway station", "train station", "station", "hauptbahnhof", "bahnhof", "gare de", "gare d'", "gare", "estación de", "estacion de", "stazione di", "駅"];

const METRO: [&str; 9] = [
    "metro station",
    "métro station",
    "subway station",
    "underground station",
    "tube station",
    "station de métro",
    "station de metro",
    "estación de metro",
    "estacion de metro",
];

/// "Tokyo" for "Tokyo Station" and for "gare de Tokyo", with the category of the station.
fn station_name(text: &str) -> Option<(String, &'static str)> {
    let text = text.trim().to_lowercase();
    let kinds = METRO.iter().map(|w| (w, "transport:metro")).chain(STATION.iter().map(|w| (w, "transport:station")));
    let (name, category) = kinds.into_iter().find_map(|(w, category)| {
        let spaces = !w.ends_with(['\'', '駅']);
        let after = text.strip_suffix(w).filter(|n| !spaces || n.ends_with(' '));
        let name = after.or_else(|| text.strip_prefix(w).filter(|n| !spaces || n.starts_with(' ')))?;
        Some((name, category))
    })?;
    Some((name.trim().to_owned(), category)).filter(|(n, _)| !words(n).is_empty())
}

/// D122: OSM gives the name "Tokyo" to the station, and "Tokyo Station" is the name of some restaurants. The stations whose
/// full name is the text without the word "station", if they are better known than `known`.
fn stations(data: &Data, clean: &Map<String, Value>, text: &str, geo: &Geo, known: u64) -> Vec<(f32, Value)> {
    let Some((name, category)) = station_name(text) else { return Vec::new() };
    let Some(mut clean) = venues_only(data, clean).filter(|c| search::strings(c, "categories").is_empty()) else { return Vec::new() };
    clean.insert("categories".into(), json!([category]));
    let mut found = search::places(data, &clean, geo, |schema| {
        let name = q::any(PHRASES.iter().filter_map(|f| q::match_all(schema, f, Analyzer::Query, &name, 1.0)).collect());
        search::query(vec![name], Vec::new(), search::filters(data, schema, &clean))
    });
    // D136: "Nairobi" is also a station of a park in Florida.
    let city = if found.is_empty() { None } else { town(data, &name, 10 * TOWN) };
    let name = words(&name);
    // "Victoria" is a city of Canada and an old name of Hong Kong, but its station is in London.
    let in_place = |p: &Value| city.as_ref().is_none_or(|c| distance(c.at, p) <= FAR_KM || (c.people < CITY || !c.usual) && cities(data).rank(p) != usize::MAX);
    found.retain(|(_, p)| popularity(p) > known.max(KNOWN) && full_names(&name, p).contains(&name.len()) && in_place(p));
    // D126: "Waterloo" is also a station of Sydney, with a little more popularity than the one of London.
    let best = found.iter().map(|(_, p)| popularity(p)).max().unwrap_or(0);
    let rank = |p: &Value| if geo.focus.is_none() && found.len() > 1 { cities(data).rank(p) } else { usize::MAX };
    let mut ranked: Vec<_> = found.iter().map(|(_, p)| (popularity(p) * 2 < best, rank(p), std::cmp::Reverse(popularity(p)))).zip(found.clone()).collect();
    ranked.sort_by_key(|r| r.0);
    ranked.into_iter().map(|r| r.1).collect()
}

/// A kind of Place that the text gives with a city.
struct Kind {
    words: &'static [&'static str],
    category: &'static str,
    /// The category has other kinds too: the name must have one of the words.
    named: bool,
    km: f64,
}

/// The distance in km from the point of a city to its airport.
const FAR_KM: f64 = 40.0;

const KINDS: [Kind; 7] = [
    Kind {
        words: &[
            "railway station",
            "train station",
            "central station",
            "main station",
            "station",
            "hauptbahnhof",
            "bahnhof",
            "gare",
            "estación",
            "estación de tren",
            "stazione",
            "stazione centrale",
        ],
        category: "transport:station",
        named: false,
        km: CITY_KM,
    },
    Kind { words: &METRO, category: "transport:metro", named: false, km: CITY_KM },
    Kind {
        words: &["airport", "international airport", "aéroport", "aeropuerto", "aeroporto", "flughafen"],
        category: "transport:air:aerodrome",
        named: false,
        km: FAR_KM,
    },
    Kind { words: &["museum", "musée", "museo", "museu"], category: "entertainment", named: true, km: CITY_KM },
    Kind {
        words: &["university", "université", "universidad", "università", "universität", "universidade"], category: "education", named: true, km: CITY_KM
    },
    Kind { words: &["hospital", "hôpital", "ospedale", "krankenhaus"], category: "health", named: true, km: CITY_KM },
    Kind { words: &["stadium", "stade", "estadio", "stadio", "stadion"], category: "entertainment", named: true, km: CITY_KM },
];

/// "paris railway station", "railway station, paris" and "gare de paris": the kind and the city.
fn kind_and_city(text: &str) -> Option<(&'static Kind, String)> {
    let tokens: Vec<&str> = text.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !words(w).is_empty()).collect();
    let kind = |some: &[&str]| {
        let some = words(&some.join(" "));
        KINDS.iter().find(|k| k.words.iter().any(|w| words(w) == some))
    };
    if kind(&tokens).is_some() {
        return None;
    }
    // The longest words first: "railway station" before "station".
    (1..tokens.len()).rev().find_map(|n| {
        let small = |w: &&&str| ["de", "du", "di", "da", "do", "of", "in", "d'"].contains(&w.to_lowercase().as_str());
        let city = |some: &[&str]| Some(some.iter().skip_while(small).copied().collect::<Vec<_>>().join(" ")).filter(|c| !c.is_empty());
        let first = kind(&tokens[..n]).and_then(|k| Some((k, city(&tokens[n..])?)));
        first.or_else(|| kind(&tokens[tokens.len() - n..]).and_then(|k| Some((k, city(&tokens[..tokens.len() - n])?))))
    })
}

/// The words of the name of the main station of a city.
const MAIN: [&str; 9] = ["hauptbahnhof", "hbf", "central", "centrale", "centraal", "centralna", "union", "terminus", "junction"];

fn has_category(p: &Value, category: &str) -> bool {
    p["category"].as_array().into_iter().flatten().any(|c| c == category)
}

/// A metro station or a small station does not have these words.
const ALONE: [&str; 3] = ["hauptbahnhof", "termini", "вокзал"];

/// How much this station is the one of the city: its name is "Central", or it starts with the name of the city, or it has a word
/// for a station. A metro station comes last.
fn main_station(city: &[String], kind: &Kind, p: &Value) -> usize {
    if has_category(p, "transport:metro") {
        return 0;
    }
    1 + names(p)
        .map(|n| {
            let n = words(n);
            let main = |w: &String| MAIN.contains(&w.as_str());
            let station = |w: &String| kind.words.iter().any(|k| words(k)[..] == [w.clone()]);
            let some = n.iter().any(|w| main(w) || station(w));
            // Not "Saint-Denis - Porte de Paris".
            if n.starts_with(city) {
                2 + usize::from(some)
            } else if n.iter().any(|w| ALONE.contains(&w.as_str())) || n.iter().any(main) && n.iter().all(|w| main(w) || station(w)) {
                3
            } else {
                usize::from(some)
            }
        })
        .max()
        .unwrap_or(0)
}

struct Town {
    at: (f64, f64),
    people: u64,
    /// The text is its usual name, not an old one or one of another language.
    usual: bool,
}

/// The largest city with this name, if it has `people` or more.
fn town(data: &Data, name: &str, people: u64) -> Option<Town> {
    if !data.placeholder.is_name(name) {
        return None;
    }
    let found = crate::areas::read_or_fail(data.placeholder.search(name, None));
    let city = found.iter().filter(|c| matches!(c.placetype.as_str(), "locality" | "localadmin")).max_by_key(|c| c.population)?;
    let n = city.population.unwrap_or(0).max(0) as u64;
    (n >= people).then(|| Town {
        at: (city.geom.lat, city.geom.lon),
        people: n,
        usual: city.name.as_ref().and_then(Value::as_str).is_some_and(|n| words(n) == words(name)),
    })
}

fn distance((lat, lon): (f64, f64), p: &Value) -> f64 {
    q::km(lat, lon, p["center"][1].as_f64().unwrap_or(0.0), p["center"][0].as_f64().unwrap_or(0.0))
}

/// D136: the best known Places of the kind in the city of the text. "paris railway station" gave a village of India with the
/// name "Railway Station". Empty if one of `hits` has the full text as its name, and is in the city or is well known: "Gare de Lyon". But
/// "Moscow railway station" is not the one of Saint Petersburg.
fn kind_in_city(data: &Data, clean: &Map<String, Value>, text: &str, geo: &Geo, hits: &[(f32, Value)]) -> Vec<(f32, Value)> {
    if geo.circle.is_some() || geo.rect.is_some() || !search::strings(clean, "categories").is_empty() {
        return Vec::new();
    }
    let Some((kind, city)) = kind_and_city(text) else { return Vec::new() };
    let all = words(text);
    let Some(Town { at, people, .. }) = town(data, &city, TOWN) else { return Vec::new() };
    if hits.iter().any(|(_, p)| full_names(&all, p).contains(&all.len()) && (popularity(p) >= KNOWN && people < CITY || distance(at, p) <= kind.km)) {
        return Vec::new();
    }
    let station = kind.category == "transport:station";
    let mut clean = clean.clone();
    clean.insert("categories".into(), json!([kind.category]));
    let around = Geo { circle: Some((at.0, at.1, kind.km)), focus: None, ..geo.clone() };
    let mut found = search::places(data, &clean, &around, |schema| {
        let named = kind.words.iter().flat_map(|w| PHRASES.iter().filter_map(|f| q::match_all(schema, f, Analyzer::Query, w, 1.0)));
        // One text score for all: the popularity gives the order.
        let main: Box<dyn Query> = if kind.named { q::any(named.collect())? } else { q::terms(schema, "category", &[kind.category.to_owned()])? };
        // The stations with these names must be in the documents that the search keeps.
        let has = |w: &str, score: f32| {
            Some(Box::new(ConstScoreQuery::new(q::any(PHRASES.iter().filter_map(|f| q::match_all(schema, f, Analyzer::Query, w, 1.0)).collect())?, score))
                as Box<dyn Query>)
        };
        let should = if station { has(&city, 4.0).into_iter().chain(MAIN.iter().chain(&ALONE).filter_map(|w| has(w, 2.0))).collect() } else { Vec::new() };
        search::query(vec![Some(Box::new(ConstScoreQuery::new(main, 1.0)))], should, search::filters(data, schema, &clean))
    });
    // An old station can be a museum: "Musée d'Orsay".
    found.retain(|(_, p)| if station { has_category(p, "transport:rail") } else { kind.category == "transport:metro" || popularity(p) >= KNOWN });
    let city = words(&city);
    found.sort_by_cached_key(|(_, p)| std::cmp::Reverse((if station { main_station(&city, kind, p) } else { 0 }, popularity(p))));
    found
}

/// Puts the stations of the text before `hits`. Returns `false` if there is none.
pub fn station_first(data: &Data, clean: &Map<String, Value>, text: &str, geo: &Geo, hits: &mut Vec<(f32, Value)>) -> bool {
    let all = words(text);
    let known = hits.iter().filter(|(_, p)| full_names(&all, p).contains(&all.len())).map(|(_, p)| popularity(p)).max().unwrap_or(0);
    let mut found = stations(data, clean, text, geo, known);
    if found.is_empty()
        && let Some(clean) = venues_only(data, clean)
    {
        found = kind_in_city(data, &clean, text, geo, hits);
    }
    let some = !found.is_empty();
    hits.splice(0..0, found);
    some
}

/// The ids of the cities with one million people or more, the largest first.
pub struct Cities(Vec<String>);

const CITY: u64 = 1_000_000;

impl Cities {
    /// The position of the city of this Place, or the largest number.
    fn rank(&self, p: &Value) -> usize {
        p["parent"]["locality"][0]["id"].as_str().and_then(|id| self.0.iter().position(|c| c == id)).unwrap_or(usize::MAX)
    }
}

/// If a read fails, the list is not complete: the request gets `503`, and the next one reads the list again.
pub fn cities(data: &Data) -> Arc<Cities> {
    if let Some(cities) = data.cities.get() {
        return cities.clone();
    }
    let cities = Arc::new(read_cities(data));
    if storage::take_failure() {
        storage::set_failure();
    } else {
        _ = data.cities.set(cities.clone());
    }
    cities
}

fn read_cities(data: &Data) -> Cities {
    let clean = json!({ "layers": ["locality"], "querySize": 600 });
    // The population gives the order, and nothing else.
    let geo = Geo { population_weight: 1.0, ..Default::default() };
    let filters = |schema: &_| search::filters(data, schema, clean.as_object().expect("an object"));
    let found = search::places(data, clean.as_object().expect("an object"), &geo, |schema| {
        let all = q::terms(schema, "layer", &["locality".to_owned()])?;
        search::query(vec![Some(Box::new(ConstScoreQuery::new(all, 1.0)))], Vec::new(), filters(schema))
    });
    let mut found: Vec<(u64, String)> =
        found.iter().filter_map(|(_, p)| Some((p["population"].as_u64().filter(|n| *n >= CITY)?, p["gid"].as_str()?.rsplit(':').next()?.to_owned()))).collect();
    found.sort_by(|a, b| b.cmp(a));
    Cities(found.into_iter().map(|c| c.1).collect())
}

/// D127: in autocomplete, the text can already be a full name: "tower bridge", or "roma", which is another name of "Rome".
/// Returns `true` if a well-known Place is now the first one.
pub fn full_name_first(data: &Data, clean: &Map<String, Value>, text: &str, geo: &Geo, hits: &mut Vec<(f32, Value)>) -> bool {
    let all = words(text);
    if geo.focus.is_some()
        || geo.circle.is_some()
        || geo.rect.is_some()
        || text.trim().chars().count() < 4
        || hits.first().is_some_and(|(_, p)| is_town(p) && answers(&all, p))
    {
        return false;
    }
    let layers = search::strings(clean, "layers");
    // A town is not the answer for the name of a region: "Victoria".
    let small = areas_named(&all, hits).all(is_small_layer);
    if (layers.is_empty() || layers.iter().any(|l| l == "locality")) && small && data.placeholder.is_name(text) {
        // "Delphi" is also an old name of Delft, but "Roma" in Texas is not the answer.
        let people = areas_named(&all, hits).map(|p| CITY.max(10 * p["population"].as_u64().unwrap_or(0))).max().unwrap_or(10 * TOWN);
        let towns = crate::fallback::placeholder_places(data, clean, text);
        if let Some(town) = towns
            .into_iter()
            .filter(|(_, p)| p["population"].as_u64().is_some_and(|n| n >= people) && layer(p) == "locality")
            .max_by_key(|(_, p)| p["population"].as_u64())
        {
            hits.retain(|(_, p)| p["gid"] != town.1["gid"]);
            hits.insert(0, town);
            return true;
        }
    }
    let known = famous(data, clean, text, geo, hits);
    if !known {
        large_city_first(data, clean, text, geo, hits);
    }
    known
}

fn is_town(p: &Value) -> bool {
    p["population"].as_u64().unwrap_or(0) >= 10 * TOWN
}

const SHOPS: usize = 5;

/// D126: a street has no popularity, and thousands of towns have an "Oxford Street". Without a town in the text and without a
/// focus point, the street of a large city is first: the one with the most venues. "Oxford Street" has more shops in London than
/// in Toronto. A village with the name of the text, as "Wall Street" in Missouri, comes after a street with `SHOPS` venues or more.
pub fn large_city_first(data: &Data, clean: &Map<String, Value>, text: &str, geo: &Geo, hits: &mut Vec<(f32, Value)>) {
    let all = words(text);
    let same = |p: &Value| layer(p) == "street" && full_names(&all, p).contains(&all.len());
    let layers = search::strings(clean, "layers");
    let street = layers.is_empty() || layers.iter().any(|l| l == "street");
    // Such a venue is already the best known Place.
    let known = |p: &Value| layer(p) == "venue" && full_names(&all, p).contains(&all.len());
    if !street
        || geo.focus.is_some()
        || geo.circle.is_some()
        || geo.rect.is_some()
        || hits.first().is_none_or(|(_, p)| known(p))
        || areas_named(&all, hits).next().is_none()
        || size_of_name(&all, hits).is_none()
    {
        return;
    }
    let cities = cities(data);
    if cities.0.is_empty() {
        return;
    }
    let of_layer = |schema: &_, layer: &str, field: &str, ids: &[String]| {
        let mut clean = clean.clone();
        clean.insert("layers".into(), json!([layer]));
        let mut filters = search::filters(data, schema, &clean);
        filters.push(q::terms(schema, "parent_locality_id", ids)?);
        search::query(vec![q::phrase(schema, field, Analyzer::Query, text, 0, 1.0)], Vec::new(), filters)
    };
    let mut wide = clean.clone();
    wide.insert("querySize".into(), json!(100));
    let mut found = search::places(data, &wide, geo, |schema| of_layer(schema, "street", "phrase_default", &cities.0));
    found.retain(|(_, p)| same(p));
    found.sort_by_key(|(_, p)| cities.rank(p));
    let mut ids: Vec<usize> = found.iter().map(|(_, p)| cities.rank(p)).collect();
    ids.dedup();
    // The largest cities only: each count is a search.
    ids.truncate(8);
    let count = |city: usize| -> usize {
        let of_part = |(reader, schema): &(index::tantivy::IndexReader, _)| {
            of_layer(schema, "venue", "address_street", &cities.0[city..=city]).and_then(|q| q.count(&reader.searcher()).ok()).unwrap_or(0)
        };
        search::read_all(&data.partitions, of_part).into_iter().sum()
    };
    let counts: Vec<(usize, usize)> = ids.into_iter().map(|c| (c, count(c))).collect();
    let venues = |p: &Value| counts.iter().find(|c| c.0 == cities.rank(p)).map_or(0, |c| c.1);
    found.sort_by_key(|(_, p)| std::cmp::Reverse(venues(p)));
    if same(&hits[0].1) || found.first().is_some_and(|(_, p)| venues(p) >= SHOPS) {
        hits.splice(0..0, found);
    }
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
        let communes = crate::areas::read_or_fail(data.placeholder.search(&city, None));
        let communes: Vec<_> = communes.iter().filter(|c| matches!(c.placetype.as_str(), "locality" | "localadmin")).take(crate::COMMUNES).collect();
        // All the communes at the same time: one after the other, "Santiago stadium" took 16 s with an empty Cache.
        let near = search::read_all(&communes, |c| {
            let (lat, lon) = (c.geom.lat, c.geom.lon);
            let around = Geo { circle: Some((lat, lon, CITY_KM)), focus: Some((lat, lon, 3.0)), ..geo.clone() };
            let venues = search::places(data, clean, &around, |schema| {
                search::query(vec![q::match_all(schema, "phrase_default", Analyzer::Query, &name, 1.0)], Vec::new(), search::filters(data, schema, clean))
            });
            let exact = venues.into_iter().filter(|(_, p)| full_names(&name_words, p).contains(&name_words.len()));
            exact.map(|v| (distance((lat, lon), &v.1), v)).collect::<Vec<_>>()
        });
        let mut near: Vec<(f64, (f32, Value))> = near.into_iter().flatten().collect();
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
    places.sort_by_key(|(_, p)| layer(p) == "venue" && popularity(p) < KNOWN && !names(p).any(|n| typed(&text, n)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_venue_in_the_area_of_the_text() {
        let area = |name: &str| json!({ "name": { "default": [name] } });
        let text = super::words("BIL, Luxembourg");
        assert!(super::is_in_text(&text, &area("Luxembourg")));
        assert!(!super::is_in_text(&super::words("NYC, USA"), &area("New York")));
        let venue = |country: &str| json!({ "name": { "default": ["BIL"] }, "parent": { "country": [{ "name": country }] } });
        assert!(super::in_area_of_text(&text, &venue("Luxembourg")));
        assert!(!super::in_area_of_text(&text, &venue("France")));
    }

    #[test]
    fn a_kind_of_place_and_a_city() {
        let street = |name: &str| json!({ "gid": "openstreetmap:street:1", "layer": "street", "name": { "default": [name] } });
        assert!(!answers(&words("metro station Santiago"), &street("Metro Station")));
        assert!(answers(&words("metro street Santiago"), &street("Metro Street")));
        let read = |text: &str| kind_and_city(text).map(|(k, city)| (k.category, city));
        for text in ["Paris railway station", "railway station, Paris", "Gare de Paris", "Paris station"] {
            assert_eq!(read(text), Some(("transport:station", "Paris".to_owned())), "{text}");
        }
        let score = |name: &str| main_station(&words("Berlin"), &KINDS[0], &json!({ "name": { "default": [name] } }));
        assert_eq!(
            ["Berlin Hauptbahnhof", "Central Station", "Berlin Ostkreuz", "S-Bahnhof Sonnenallee", "Porte de Berlin", "Московский вокзал"].map(score),
            [4, 4, 3, 2, 1, 4]
        );
        assert_eq!(main_station(&words("Berlin"), &KINDS[0], &json!({ "name": { "default": ["Berlin Central"] }, "category": ["transport:metro"] })), 0);
        for text in ["Santiago metro station", "metro station, Santiago", "estación de metro Santiago", "Santiago subway station"] {
            assert_eq!(read(text), Some(("transport:metro", "Santiago".to_owned())), "{text}");
        }
        assert_eq!(read("new york airport"), Some(("transport:air:aerodrome", "new york".to_owned())));
        assert_eq!(read("musée de Lyon"), Some(("entertainment", "Lyon".to_owned())));
        for text in ["railway station", "Paris", "Gare de", ""] {
            assert_eq!(read(text), None, "{text}");
        }
    }

    #[test]
    fn minor_venues_last() {
        let p = |layer: &str, name: &str, popularity: u64| {
            (1.0, json!({ "gid": format!("openstreetmap:{layer}:1"), "name": { "default": [name] }, "popularity": popularity }))
        };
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
        let name = |t: &str| station_name(t).map(|n| n.0);
        assert_eq!(station_name("Baquedano metro station"), Some(("baquedano".into(), "transport:metro")));
        assert_eq!(station_name("Tokyo Station"), Some(("tokyo".into(), "transport:station")));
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
    fn famous_before_a_small_place() {
        let text = words("Brandenburg Gate");
        let gate = |popularity: u64, category: &str, town: &str| {
            json!({ "name": { "default": ["Brandenburger Tor"], "en": ["Brandenburg Gate"] },
            "popularity": popularity, "category": [category], "parent": { "locality": [{ "name": town }] } })
        };
        assert!(is_famous(&text, &gate(26_000, "entertainment", "Berlin"), true));
        assert!(!is_famous(&text, &gate(1_000, "entertainment", "Berlin"), true));
        assert!(!is_famous(&text, &gate(26_000, "transport:station", "Berlin"), true));
        assert!(is_famous(&text, &gate(26_000, "transport:station", "Berlin"), false));
        assert!(!is_famous(&text, &gate(26_000, "government", "Brandenburg Gate"), true));
        assert!(!is_famous(&words("Brandenburg"), &gate(26_000, "entertainment", "Berlin"), true));
        let area = |layer: &str, name: &str, population: u64| {
            (1.0, json!({ "gid": format!("whosonfirst:{layer}:1"), "layer": layer, "name": { "default": [name] }, "population": population }))
        };
        let size = |hits: &[(f32, Value)]| size_of_name(&words("Colosseum"), hits);
        assert_eq!(size(&[area("locality", "Colosseum", 0), area("locality", "Colosseum", 300), area("locality", "Rome", 2_000_000)]), Some(300));
        assert_eq!(size(&[area("locality", "Colosseum", 20_000)]), None);
        assert_eq!(size(&[area("region", "Colosseum", 0)]), None);
        // The monument itself, a neighbourhood and a county do not stop the rule.
        assert_eq!(size(&[area("venue", "Colosseum", 0), area("neighbourhood", "Colosseum", 26_000), area("county", "Colosseum", 0)]), Some(0));
        assert_eq!(size(&[]), Some(0));
        // The end of the name of a very famous monument only.
        let church = |popularity: u64| json!({ "name": { "default": ["Basílica de la Sagrada Família"] }, "popularity": popularity });
        assert!(is_famous(&words("sagrada familia"), &church(25_000), true) && !is_famous(&words("sagrada familia"), &church(12_000), true));
        assert!(!is_famous(&words("familia"), &church(25_000), true) && !is_famous(&words("basilica de la"), &church(25_000), true));
        let is_small = |hits: &[(f32, Value)]| is_small("Times Square", hits);
        assert!(is_small(&[area("neighbourhood", "Time Square", 46)]) && !is_small(&[area("locality", "New York", 8_000_000)]));
    }

    #[test]
    fn the_largest_city_first() {
        let cities = Cities(vec!["1".into(), "2".into()]);
        let street = |city: &str| json!({ "parent": { "locality": [{ "id": city }] } });
        assert_eq!([cities.rank(&street("1")), cities.rank(&street("2")), cities.rank(&street("3")), cities.rank(&json!({}))], [0, 1, usize::MAX, usize::MAX]);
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
        let albany = words("Target, Albany, NY");
        let target = |borough: &str| json!({ "name": { "default": ["Target"] }, "parent": { "borough": [{ "name": borough }], "region": [{ "name": "New York", "abbr": "NY" }] } });
        assert!(in_city(&albany, &target("Albany")));
        assert!(!in_city(&albany, &target("Colonie")));
        assert!(!in_city(&words("Target, Albany, Texas"), &target("Albany")));
        let address = json!({ "gid": "openaddresses:address:1", "address": { "number": ["10"], "street": ["Pont du Moulin"] } });
        assert!(answers(&text, &address));
        assert!(!answers(&text, &street("Rue du Pont du Moulin")));
    }
}
