//! The chain shared by `/v1/search`, `/v1/search/structured` and `/v1/autocomplete` in `routes/v1.js`:
//! query of each Partition, merge by score, `dedupe`, `distance`, `changeLanguage` and the Features.

use index::search::{self, Geo};
use index::tantivy::query::{BooleanQuery, Occur, Query};
use index::tantivy::schema::Schema;
use serde_json::{Map, Value, json};

use crate::Data;

fn f(clean: &Map<String, Value>, k: &str) -> Option<f64> {
    clean.get(k).and_then(Value::as_f64)
}

pub fn strings(clean: &Map<String, Value>, k: &str) -> Vec<String> {
    clean.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default()
}

/// The `boundary.rect`, `boundary.circle` and `focus.point` of the clean parameters.
pub fn geo(clean: &Map<String, Value>, focus_weight: f32, population_weight: f32, default_radius_km: f64) -> Geo {
    let rect = match (f(clean, "boundary.rect.min_lat"), f(clean, "boundary.rect.min_lon"), f(clean, "boundary.rect.max_lat"), f(clean, "boundary.rect.max_lon")) {
        (Some(s), Some(w), Some(n), Some(e)) => Some([s, w, n, e]),
        _ => None,
    };
    let circle = match (f(clean, "boundary.circle.lat"), f(clean, "boundary.circle.lon")) {
        (Some(lat), Some(lon)) => Some((lat, lon, f(clean, "boundary.circle.radius").map_or(default_radius_km, f64::round))),
        _ => None,
    };
    let focus = match (f(clean, "focus.point.lat"), f(clean, "focus.point.lon")) {
        (Some(lat), Some(lon)) => Some((lat, lon, focus_weight)),
        _ => None,
    };
    Geo { rect, circle, focus, population_weight, near_focus_km: None, combine: Default::default() }
}

/// The hard filters of `pelias-query`: `sources`, `layers`, `categories`, `boundary.country`, `boundary.gid`.
pub fn filters(data: &Data, schema: &Schema, clean: &Map<String, Value>) -> Vec<Box<dyn Query>> {
    let mut out = Vec::new();
    for (k, field) in [("sources", "source"), ("layers", "layer"), ("categories", "category")] {
        let v = strings(clean, k);
        if !v.is_empty() {
            out.push(search::terms(schema, field, &v).unwrap_or_else(|| Box::new(index::tantivy::query::EmptyQuery)));
        }
    }
    // `view/boundary_country.js` matches `parent.country_a`: the ids of the WOF countries with these codes give the same Places.
    let codes = strings(clean, "boundary.country");
    if !codes.is_empty() {
        out.push(index::reverse::parent_country(schema, &data.areas.countries(&codes)));
    }
    if let Some(gid) = clean.get("boundary.gid").and_then(Value::as_str) {
        out.push(index::reverse::parent_id(schema, gid));
    }
    out
}

/// The scoring clauses (all `must`), the optional clauses (`should`, they add to the score) and the filters, as one
/// query. `None` if a `must` clause has no field.
pub fn query(scoring: Vec<Option<Box<dyn Query>>>, should: Vec<Box<dyn Query>>, filters: Vec<Box<dyn Query>>) -> Option<Box<dyn Query>> {
    let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::new();
    for q in scoring {
        clauses.push((Occur::Must, q?));
    }
    if clauses.is_empty() {
        return None;
    }
    clauses.extend(should.into_iter().map(|q| (Occur::Should, q)));
    // An Elasticsearch `filter` adds nothing to the score.
    clauses.extend(filters.into_iter().map(|q| (Occur::Must, Box::new(index::tantivy::query::ConstScoreQuery::new(q, 0.0)) as Box<dyn Query>)));
    Some(Box::new(BooleanQuery::new(clauses)))
}

/// `multi_match` with `type: cross_fields` and `operator: or`: for each token position, the best of the fields
/// (`dis_max`, the synonyms of the position included), then the sum of the positions.
/// The document frequency is blended as Lucene `BlendedTermQuery` (`index::search::Blended`).
pub fn cross_fields(schema: &Schema, fields: &[(String, f32)], analyzer: analysis::Analyzer, text: &str) -> Option<Box<dyn Query>> {
    use index::tantivy::query::{BoostQuery, DisjunctionMaxQuery, TermQuery};
    use index::tantivy::schema::IndexRecordOption;
    let mut positions: Vec<(usize, Vec<Box<dyn Query>>, Vec<index::tantivy::Term>)> = Vec::new();
    for (p, w) in index::search::tokens(analyzer, text) {
        let (_, v, terms) = match positions.iter_mut().position(|(x, _, _)| *x == p) {
            Some(i) => &mut positions[i],
            None => positions.push_mut((p, Vec::new(), Vec::new())),
        };
        for (field, boost) in fields {
            if let Ok(f) = schema.get_field(field) {
                let term = index::tantivy::Term::from_field_text(f, &w);
                terms.push(term.clone());
                v.push(Box::new(BoostQuery::new(Box::new(TermQuery::new(term, IndexRecordOption::WithFreqs)), *boost)));
            }
        }
    }
    let clauses: Vec<(Occur, Box<dyn Query>)> = positions
        .into_iter()
        .filter(|(_, v, _)| !v.is_empty())
        .map(|(_, v, terms)| (Occur::Should, Box::new(index::search::Blended { query: Box::new(DisjunctionMaxQuery::new(v)), terms }) as Box<dyn Query>))
        .collect();
    (!clauses.is_empty()).then(|| Box::new(BooleanQuery::new(clauses)) as Box<dyn Query>)
}

/// Keeps one copy of each Place. Two regions can have the same Place near their border, and only its own region knows its
/// Admin areas. The copy with a country takes the position of the first copy.
pub fn one_copy<S>(hits: &mut Vec<(S, Value)>) {
    let mut seen: std::collections::HashMap<String, usize> = Default::default();
    let mut kept: Vec<(S, Value)> = Vec::new();
    for (score, p) in hits.drain(..) {
        match seen.entry(p["gid"].as_str().unwrap_or("").to_owned()) {
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(kept.len());
                kept.push((score, p));
            }
            std::collections::hash_map::Entry::Occupied(e) => {
                let first = &mut kept[*e.get()].1;
                if first["parent"]["country"].is_null() && !p["parent"]["country"].is_null() {
                    *first = p;
                }
            }
        }
    }
    *hits = kept;
}

/// How many Partitions one search reads at the same time, when there are many regions.
const WAVE: usize = 16;

/// The Places of the best `querySize` documents of all the Partitions, best first, with their score.
pub fn places(data: &Data, clean: &Map<String, Value>, geo: &Geo, build: impl Fn(&Schema) -> Option<Box<dyn Query>> + Sync) -> Vec<(f32, Value)> {
    let size = clean.get("querySize").and_then(Value::as_u64).unwrap_or(20) as usize;
    let mut hits = Vec::new();
    let searchers: Vec<_> = data.partitions.iter().map(|(reader, _)| reader.searcher()).collect();
    let stats = search::Global::new(&searchers);
    let all: Vec<_> = data.partitions.iter().zip(&searchers).collect();
    // One region has two Partitions: the second one has less work after the score of the first one.
    for some in all.chunks(if all.len() > WAVE { WAVE } else { 1 }) {
        // The documents of these Partitions below the `size`-th score of the previous ones cannot enter: before them
        // in the stable sort below, the previous ones win the ties.
        let floor = (hits.len() >= size).then(|| {
            let mut s: Vec<f32> = hits.iter().map(|h: &(f32, Value)| h.0).collect();
            s.sort_by(|a, b| b.total_cmp(a));
            s[size - 1]
        });
        let found = crate::live::parallel(some, |((_, schema), searcher)| {
            let Some(q) = build(schema) else { return Vec::new() };
            let top = search::top(searcher, q.as_ref(), geo, size, &stats, floor).unwrap_or_default();
            top.into_iter().filter_map(|(score, a)| Some((score, index::place::stored(searcher, schema, a).ok()?))).collect()
        });
        hits.extend(found.into_iter().flatten());
    }
    hits.sort_by(|a, b| b.0.total_cmp(&a.0));
    one_copy(&mut hits);
    hits.truncate(size);
    hits
}

/// `dedupe`, `distance('focus.point.')`, `changeLanguage` and `geojsonify` on the Places, best first.
pub fn features(data: &Data, clean: &Map<String, Value>, places: &[Value], mut extra: impl FnMut(usize, &mut Value)) -> Vec<Value> {
    let lang = crate::lang_of(clean);
    let size = clean.get("size").and_then(Value::as_u64).unwrap_or(10) as usize;
    let focus = (f(clean, "focus.point.lat"), f(clean, "focus.point.lon"));
    let mut out = Vec::new();
    for i in crate::dedupe::dedupe(places, Some(&lang.iso6393), size) {
        let mut p = places[i].clone();
        index::place::change_language(&mut p, &data.areas, &lang);
        let mut feature = crate::feature(&p, clean);
        if let (Some(lat), Some(lon)) = focus {
            let d = crate::geolib_distance(lat, lon, p["center"][1].as_f64().unwrap_or(0.0), p["center"][0].as_f64().unwrap_or(0.0)) / 1000.0;
            feature["properties"]["distance"] = index::place::js_numbers(&json!(d));
        }
        extra(i, &mut feature);
        out.push(feature);
    }
    out
}

/// The parts of a search text. shortcut: a few rules in place of libpostal and the Parser (D9); port them next.
#[derive(Debug, Default, PartialEq)]
pub struct Parsed {
    /// The text before the first comma.
    pub name: String,
    pub housenumber: Option<String>,
    pub street: Option<String>,
    pub postcode: Option<String>,
    /// The words after the first comma, except the postcode.
    pub admin: Vec<String>,
}

fn is_housenumber(w: &str) -> bool {
    let digits = w.chars().take_while(char::is_ascii_digit).count();
    digits > 0 && digits <= 5 && w[digits..].chars().all(|c| c.is_alphabetic() || c == '-' || c == '/') && w.len() - digits <= 2
}

pub fn parse(text: &str) -> Parsed {
    let (head, tail) = text.split_once(',').unwrap_or((text, ""));
    let mut p = Parsed { name: head.trim().to_owned(), ..Parsed::default() };
    let words: Vec<&str> = head.split_whitespace().collect();
    if words.len() > 1 {
        // "12 Rue X" (first) or "Rue X 12" (last, as in Belgium).
        if is_housenumber(words[0]) {
            p.housenumber = Some(words[0].into());
            p.street = Some(words[1..].join(" "));
        } else if is_housenumber(words[words.len() - 1]) {
            p.housenumber = Some(words[words.len() - 1].into());
            p.street = Some(words[..words.len() - 1].join(" "));
        }
    }
    for w in tail.split([' ', ',']).filter(|w| !w.is_empty()) {
        if p.postcode.is_none() && w.len() >= 4 && w.len() <= 5 && w.chars().all(|c| c.is_ascii_digit()) {
            p.postcode = Some(w.into());
        } else {
            p.admin.push(w.into());
        }
    }
    p
}

/// `controller/libpostal.js`: the libpostal parse as `parsed_text`.
/// `None` when the model is not loaded, the parse is empty, or a label comes twice (Pelias discards the parse).
/// shortcut: no `RECAST_LABELS` (zoo) and no ISO2 to ISO3 country; add them if a test needs them.
pub fn libpostal(text: &str) -> Option<Map<String, Value>> {
    let mut r = postal::parse(text)?;
    if let Some(fixed) = split_at_comma(text, &r, postal::parse) {
        r = fixed;
    }
    if r.is_empty() || r.iter().enumerate().any(|(i, (l, _))| r[..i].iter().any(|(m, _)| m == l)) {
        return None;
    }
    patch(&mut r);
    const MAPPING: [(&str, &str); 13] = [
        ("island", "island"), ("category", "category"), ("house", "query"), ("house_number", "housenumber"), ("road", "street"),
        ("suburb", "neighbourhood"), ("city_district", "borough"), ("city", "city"), ("state_district", "county"),
        ("state", "state"), ("postcode", "postalcode"), ("country", "country"), ("unit", "unit"),
    ];
    let mut t = Map::new();
    for (l, v) in &r {
        if let Some((_, k)) = MAPPING.iter().find(|(m, _)| m == l) {
            t.insert((*k).into(), json!(v));
        }
    }
    Some(t)
}

/// D60: libpostal does not read the comma. "2bis Rue Foch, Menton" can give the road "rue foch menton", or the two roads
/// "rue foch" and "menton". When the parse has a road and no correct city, the text before the first comma is the
/// number and the street, and the text after it is the postcode and the city. `None`: keep the parse.
fn split_at_comma(text: &str, r: &[(String, String)], parse: impl Fn(&str) -> Option<Vec<(String, String)>>) -> Option<Vec<(String, String)>> {
    let has = |r: &[(String, String)], l: &str| r.iter().any(|(m, _)| m == l);
    let twice = r.iter().enumerate().any(|(i, (l, _))| has(&r[..i], l));
    if !has(r, "road") || (!twice && ["city", "suburb", "city_district", "postcode", "state", "country"].iter().any(|l| has(r, l))) {
        return None;
    }
    let (head, tail) = text.split_once(',')?;
    let (head, tail) = (parse(head)?, tail.trim().to_lowercase());
    // One number at most, and a tail with one part: else the comma is not between the street and the city.
    if !has(&head, "road") || head.iter().filter(|(l, _)| l == "house_number").count() > 1 || tail.is_empty() || tail.contains(',') {
        return None;
    }
    let (number, street): (Vec<_>, Vec<_>) = head.into_iter().partition(|(l, _)| l == "house_number");
    let mut out = number;
    out.push(("road".into(), street.into_iter().map(|(_, v)| v).collect::<Vec<_>>().join(" ")));
    let digits = |w: &str| (4..=5).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_digit());
    let city = match tail.split_once(' ') {
        Some((zip, city)) if digits(zip) => {
            out.push(("postcode".into(), zip.into()));
            city.trim()
        }
        _ => tail.as_str(),
    };
    // A number after the comma is a house number or a date, not a city.
    if city.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    out.push(("city".into(), city.into()));
    Some(out)
}

/// `patchBuggyResponses` of `controller/libpostal.js`.
fn patch(r: &mut Vec<(String, String)>) {
    if let [(l, v)] = r.as_mut_slice()
        && !v.is_empty()
        && v.chars().all(|c| c.is_ascii_digit())
    {
        *l = "house".into();
        return;
    }
    const DIAGONALS: [&str; 4] = ["ne", "nw", "se", "sw"];
    if r.len() > 1
        && let Some(i) = r.iter().position(|(l, _)| l == "road")
        && i + 1 < r.len()
        && [&r[i].1, &r[i + 1].1].iter().any(|v| v.len() == 2 && DIAGONALS.contains(&v.to_lowercase().as_str()))
    {
        let next = r.remove(i + 1).1;
        r[i].1 = format!("{} {next}", r[i].1);
    }
    if !r.iter().any(|(l, _)| l == "unit")
        && let Some(i) = r.iter().position(|(l, _)| l == "house_number")
        && let [unit, number] = r[i].1.trim().trim_matches('/').split('/').collect::<Vec<_>>().as_slice()
    {
        let (unit, number) = (unit.trim().to_owned(), number.trim().to_owned());
        r[i].1 = number;
        r.push(("unit".into(), unit));
    }
}

/// `middleware/confidenceScoreFallback.js`. It executes for each query type: its test reads `res.meta.queryType`,
/// which the controller never sets (D33). Thus it gives the `confidence` and the `match_type` of all the search results.
pub fn fallback_confidence(parsed_text: Option<&Map<String, Value>>, layer: &str) -> (f64, &'static str) {
    const RULES: [(&[&str], &[&str], &[&str]); 10] = [
        (&[], &["query"], &["venue"]),
        (&["query"], &["housenumber", "street"], &["address"]),
        (&["query", "housenumber"], &["street"], &["street"]),
        (&["query", "housenumber", "street"], &["postalcode"], &["postalcode"]),
        (&["query", "housenumber", "street", "postalcode"], &["neighbourhood"], &["neighbourhood"]),
        (&["query", "housenumber", "street", "postalcode", "neighbourhood"], &["borough"], &["borough"]),
        (&["query", "housenumber", "street", "postalcode", "neighbourhood", "borough"], &["city"], &["borough", "locality", "localadmin"]),
        (&["query", "housenumber", "street", "postalcode", "neighbourhood", "borough", "city"], &["county"], &["county"]),
        (&["query", "housenumber", "street", "postalcode", "neighbourhood", "borough", "city", "county"], &["state"], &["region"]),
        (&["query", "housenumber", "street", "postalcode", "neighbourhood", "borough", "city", "county", "state"], &["country"], &["country"]),
    ];
    let Some(t) = parsed_text else { return (0.1, "unknown") };
    let set = |k: &&str| t.get(*k).is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty()));
    let fallback = RULES.iter().any(|(not, yes, layers)| !not.iter().any(set) && yes.iter().all(set) && !layers.contains(&layer));
    if !fallback {
        return (1.0, "exact");
    }
    let c = match layer {
        "venue" | "address" | "street" | "postalcode" => 0.8,
        "localadmin" | "locality" | "borough" | "neighbourhood" => 0.6,
        "macrocounty" | "county" => 0.4,
        "region" => 0.3,
        _ => 0.1,
    };
    (c, "fallback")
}

#[cfg(test)]
mod tests {
    use super::*;


    #[test]
    fn parse_texts() {
        let p = parse("Rue de la Loi 16, 1000 Bruxelles");
        assert_eq!((p.housenumber.as_deref(), p.street.as_deref(), p.postcode.as_deref()), (Some("16"), Some("Rue de la Loi"), Some("1000")));
        assert_eq!(p.admin, ["Bruxelles"]);
        let p = parse("12b Grote Markt");
        assert_eq!((p.housenumber.as_deref(), p.street.as_deref()), (Some("12b"), Some("Grote Markt")));
        assert_eq!(parse("Atomium").housenumber, None);
    }
}

#[cfg(test)]
mod libpostal_tests {
    #[test]
    fn comma_between_street_and_city() {
        let v = |p: &[(&str, &str)]| p.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        let head = |_: &str| Some(v(&[("house_number", "2bis"), ("road", "rue foch")]));
        let want = v(&[("house_number", "2bis"), ("road", "rue foch"), ("postcode", "06500"), ("city", "menton")]);
        let twice = v(&[("house_number", "2bis"), ("road", "rue foch"), ("house_number", "06500"), ("road", "menton")]);
        assert_eq!(super::split_at_comma("2bis Rue Foch, 06500 Menton", &twice, head), Some(want));
        let one = v(&[("house_number", "2bis"), ("road", "rue foch menton")]);
        assert_eq!(super::split_at_comma("2bis Rue Foch, Menton", &one, head).unwrap().last().unwrap().1, "menton");
        // A correct parse stays. No comma, a number after it, or two commas: no change.
        let ok = v(&[("road", "rue foch"), ("city", "menton")]);
        assert_eq!(super::split_at_comma("Rue Foch, Menton", &ok, head), None);
        for text in ["2bis Rue Foch Menton", "Rue Foch, 2", "Rue Foch, Menton, France"] {
            assert_eq!(super::split_at_comma(text, &one, head), None);
        }
    }

    #[test]
    fn patches() {
        let mut r = vec![("house_number".to_string(), "7".to_string())];
        super::patch(&mut r);
        assert_eq!(r[0].0, "house");
        let mut r = vec![("house_number".to_string(), "4/12".to_string()), ("road".to_string(), "main st".to_string()), ("suburb".to_string(), "ne".to_string())];
        super::patch(&mut r);
        assert_eq!(r, [("house_number", "12"), ("road", "main st ne"), ("unit", "4")].map(|(a, b)| (a.to_string(), b.to_string())));
    }
}

#[cfg(test)]
mod copies {
    use super::*;

    #[test]
    fn the_copy_with_a_country_stays() {
        let p = |gid: &str, country: Value| json!({ "gid": gid, "parent": { "country": country } });
        let mut hits = vec![(3, p("a", Value::Null)), (2, p("b", json!(["BE"]))), (1, p("a", json!(["BE"]))), (0, p("b", Value::Null))];
        one_copy(&mut hits);
        assert_eq!(hits, [(3, p("a", json!(["BE"]))), (2, p("b", json!(["BE"])))]);
    }
}
