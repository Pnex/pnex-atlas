//! The chain shared by `/v1/search`, `/v1/search/structured` and `/v1/autocomplete` in `routes/v1.js`:
//! query of each Partition, merge by score, `dedupe`, `distance`, `changeLanguage` and the Features.

use index::search::{self, Geo};
use index::tantivy::query::{BooleanQuery, Occur, Query};
use index::tantivy::schema::Schema;
use index::tantivy::{DocAddress, Searcher};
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
    let rect =
        match (f(clean, "boundary.rect.min_lat"), f(clean, "boundary.rect.min_lon"), f(clean, "boundary.rect.max_lat"), f(clean, "boundary.rect.max_lon")) {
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

/// An Artifact from before D157 has only the categories of Pelias. Three Partitions are sufficient: a region has cafes.
pub fn has_osm_tags(data: &Data) -> bool {
    data.partitions.iter().take(3).any(|(reader, schema)| search::has_prefix(&reader.searcher(), schema, "category", "amenity:"))
}

/// The hard filters of `pelias-query`: `sources`, `layers`, `categories`, `boundary.country`, `boundary.gid`.
pub fn filters(data: &Data, schema: &Schema, clean: &Map<String, Value>) -> Vec<Box<dyn Query>> {
    let mut out = Vec::new();
    for (k, field) in [("sources", "source"), ("layers", "layer")] {
        let v = strings(clean, k);
        if !v.is_empty() {
            out.push(search::terms(schema, field, &v).unwrap_or_else(|| Box::new(index::tantivy::query::EmptyQuery)));
        }
    }
    let categories = strings(clean, "categories");
    if !categories.is_empty() {
        out.push(search::categories(schema, &categories));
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

/// The documents that a search keeps after the first `size` ones.
const MORE: usize = 8;

/// How many Partitions one search reads at the same time.
const TOGETHER: usize = 16;

/// `parallel` for the reads of a request: a failed read on another thread also gives the response `503`.
pub(crate) fn read_all<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    read_all_on(64, items, f)
}

pub(crate) fn read_all_on<T: Sync, R: Send>(threads: usize, items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let results = crate::live::parallel_on(threads, items, |i| (f(i), storage::take_failure()));
    if results.iter().any(|r| r.1) {
        storage::set_failure();
    }
    results.into_iter().map(|r| r.0).collect()
}

/// The Places of the best `querySize` documents of all the Partitions, best first, with their score.
pub fn places(data: &Data, clean: &Map<String, Value>, geo: &Geo, build: impl Fn(&Schema) -> Option<Box<dyn Query>> + Sync) -> Vec<(f32, Value)> {
    let size = clean.get("querySize").and_then(Value::as_u64).unwrap_or(20) as usize;
    let searchers: Vec<_> = data.partitions.iter().map(|(reader, _)| reader.searcher()).collect();
    let stats = search::Global::new(&searchers);
    // All the regions at the same time. The first weight asks for these numbers one after the other: with a new word, each one
    // is a read of the Object store.
    if let Some(query) = data.partitions.first().and_then(|(_, schema)| build(schema)) {
        let mut terms = std::collections::BTreeSet::new();
        query.query_terms(&mut |t, _| _ = terms.insert(t.clone()));
        let counts = read_all(&searchers, |s| terms.iter().map(|t| s.doc_freq(t).ok()).collect::<Option<Vec<u64>>>());
        // After a read that failed, the response is a `503`.
        if let Some(counts) = counts.into_iter().collect::<Option<Vec<_>>>() {
            terms.into_iter().enumerate().for_each(|(i, t)| stats.set(t, counts.iter().map(|c| c[i]).sum()));
        }
    }
    let all: Vec<_> = data.partitions.iter().zip(&searchers).collect();
    // `first` reads some more documents, because two regions can have the same Place.
    let floor = search::Floor::new(size + MORE);
    // One region has two Partitions: the second one has less work after the score of the first one.
    let tops = read_all_on(if all.len() > 2 { TOGETHER } else { 1 }, &all, |&(partition, searcher)| {
        let top = build(&partition.1).and_then(|q| search::top(searcher, q.as_ref(), geo, size, &stats, &floor).ok()).unwrap_or_default();
        top.into_iter().map(|(score, a)| (score, &partition.1, searcher, a)).collect::<Vec<_>>()
    });
    let mut found: Vec<_> = tops.into_iter().flatten().collect();
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    first(&found, size)
}

/// The stored Places of the first `size` documents of `found`, with one copy of each Place.
pub(crate) fn first<S: Copy + Send + Sync>(found: &[(S, &Schema, &Searcher, DocAddress)], size: usize) -> Vec<(S, Value)> {
    // Each Place is a read: only the first ones, and some more because two regions can have the same Place.
    let mut hits = Vec::new();
    for some in found.chunks(size + MORE) {
        hits.extend(read_all(some, |(score, schema, searcher, a)| Some((*score, index::place::stored(searcher, schema, *a).ok()?))).into_iter().flatten());
        one_copy(&mut hits);
        if hits.len() >= size {
            break;
        }
    }
    hits.truncate(size);
    hits
}

/// `dedupe`, `distance('focus.point.')`, `changeLanguage` and `geojsonify` on the Places, best first.
pub fn features(data: &Data, clean: &Map<String, Value>, places: &[Value], mut extra: impl FnMut(usize, &mut Value)) -> Vec<Value> {
    let lang = crate::lang_of(clean);
    let size = clean.get("size").and_then(Value::as_u64).unwrap_or(10) as usize;
    let focus = (f(clean, "focus.point.lat"), f(clean, "focus.point.lon"));
    let mut out = Vec::new();
    let kept = crate::dedupe::dedupe(places, Some(&lang.iso6393), size);
    data.areas.names_ahead(kept.iter().map(|i| &places[*i]));
    for i in kept {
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

fn is_housenumber(w: &str) -> bool {
    let digits = w.chars().take_while(char::is_ascii_digit).count();
    digits > 0 && digits <= 5 && w[digits..].chars().all(|c| c.is_alphabetic() || c == '-' || c == '/') && w.len() - digits <= 2
}

/// The house number of "12 Rue X" or of "Rue X 12". shortcut: one rule when the libpostal model is not there.
pub fn housenumber(text: &str) -> Option<String> {
    let words: Vec<&str> = text.split(',').next()?.split_whitespace().collect();
    (words.len() > 1).then(|| [words[0], words[words.len() - 1]].into_iter().find(|w| is_housenumber(w)).map(str::to_owned))?
}

/// `controller/libpostal.js`: the libpostal parse as `parsed_text`.
/// `None` when the model is not loaded, the parse is empty, or a label comes twice (Pelias discards the parse).
/// shortcut: no `RECAST_LABELS` (zoo) and no ISO2 to ISO3 country; add them if a test needs them.
pub fn libpostal(text: &str) -> Option<Map<String, Value>> {
    let text = &*country_letter(text);
    let mut r = postal::parse(text)?;
    if let Some(fixed) = split_at_comma(text, &r, postal::parse) {
        r = fixed;
    }
    if r.is_empty() || r.iter().enumerate().any(|(i, (l, _))| r[..i].iter().any(|(m, _)| m == l)) {
        return None;
    }
    patch(&mut r);
    const MAPPING: [(&str, &str); 13] = [
        ("island", "island"),
        ("category", "category"),
        ("house", "query"),
        ("house_number", "housenumber"),
        ("road", "street"),
        ("suburb", "neighbourhood"),
        ("city_district", "borough"),
        ("city", "city"),
        ("state_district", "county"),
        ("state", "state"),
        ("postcode", "postalcode"),
        ("country", "country"),
        ("unit", "unit"),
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
/// Between hits of almost the same score (5 %), the names with the accents of the text come first: "rue müller" gives
/// "Rue Müller" before "Rue Muller" (pelias/pelias#871). The index folds the accents: only the popularity changes the score.
pub fn accents_first(text: &str, hits: &mut [(f32, Value)]) {
    let text = text.to_lowercase();
    let words: Vec<&str> = text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_ascii()).collect();
    if words.is_empty() {
        return;
    }
    for run in hits.chunk_by_mut(|a, b| (a.0 - b.0).abs() <= 0.05 * a.0.abs().max(b.0.abs())) {
        run.sort_by_cached_key(|h| {
            let name = h.1["name"].to_string().to_lowercase();
            std::cmp::Reverse(words.iter().filter(|w| name.contains(*w)).count())
        });
    }
}

/// D173: many communes have the same address. The one whose commune is in the text comes first, then the ones whose commune
/// starts with the end of the text: "134 Route d'Arlon, Mam" is in "Mamer", and "Mersch" is the commune, not the canton.
pub fn city_first(text: &str, hits: &mut [(f32, Value)]) {
    let words = |s: &str| search::tokens(analysis::Analyzer::Query, s).into_iter().map(|t| t.1).collect::<Vec<_>>();
    let address = |p: &Value| (words(p["address"]["street"][0].as_str().unwrap_or("")), p["address"]["number"].clone());
    let Some(first) = hits.first().map(|h| address(&h.1)).filter(|a| !a.0.is_empty()) else { return };
    let mut rest = words(&country_letter(text));
    let Some(at) = rest.windows(first.0.len()).position(|w| w == first.0) else { return };
    rest.drain(at..at + first.0.len());
    rest.retain(|w| !w.starts_with(|c: char| c.is_ascii_digit()));
    if rest.is_empty() {
        return;
    }
    let typed = rest.join(" ");
    let rank = |p: &Value| {
        let names = ["locality", "localadmin", "borough", "neighbourhood"].iter().filter_map(|pt| p["parent"][pt][0]["name"].as_str()).map(words);
        names.map(|n| if rest.starts_with(&n) { 0 } else { 2 - usize::from(n.join(" ").starts_with(&typed)) }).min().unwrap_or(2)
    };
    let same: Vec<usize> = (0..hits.len()).filter(|i| address(&hits[*i].1) == first).collect();
    let mut sorted: Vec<_> = same.iter().map(|i| hits[*i].clone()).collect();
    sorted.sort_by_cached_key(|h| rank(&h.1));
    same.into_iter().zip(sorted).for_each(|(i, h)| hits[i] = h);
}

/// The text without the letter of the country before a postcode: "L-9663" is "9663". Not "LV-1010": Latvia, Lithuania and
/// Moldova have the letters in their postcodes.
pub fn country_letter(text: &str) -> std::borrow::Cow<'_, str> {
    static CODE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)(^|[\s,])(?:L|B|D|A|F|I|E|P|CH|DK|SE|FI|NO|DE|FR|BE|AT|LU|NL)-(\d{4,5})\b").expect("a valid regex")
    });
    CODE.replace_all(text, "$1$2")
}

/// A venue that is not in the street of the text: "pharmacie, rue de turbigo" and a pharmacy of another street
/// (pelias/api#1570). A venue with no street is not in another street.
pub fn other_street(parsed_text: &Map<String, Value>, props: &Value) -> bool {
    let fold = |s: &str| analysis::analyze(analysis::Analyzer::Query, s).into_iter().map(|t| t.text).collect::<Vec<_>>();
    match (
        props["layer"].as_str().map(crate::dedupe::kind),
        parsed_text.get("query"),
        parsed_text.get("street").and_then(Value::as_str),
        props["street"].as_str(),
    ) {
        (Some("venue"), Some(_), Some(want), Some(got)) => fold(want) != fold(got),
        _ => false,
    }
}

/// D154: the share of the words of the text that the Place has. The query of the Parser lets words miss: "xqzzv 99" gives
/// each address with the number 99. `Query` folds the accents and gives the synonyms, thus "St" finds "Saint".
pub fn words_found(text: &str, place: &Value) -> f64 {
    fn texts<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
        match v {
            Value::String(s) => out.push(s),
            Value::Array(a) => a.iter().for_each(|v| texts(v, out)),
            Value::Object(o) => o.iter().filter(|(k, _)| !matches!(k.as_str(), "id" | "source")).for_each(|(_, v)| texts(v, out)),
            _ => {}
        }
    }
    use analysis::Analyzer::{Admin, Query};
    let mut names = Vec::new();
    ["name", "address", "parent"].iter().for_each(|k| texts(&place[*k], &mut names));
    let known: std::collections::HashSet<String> =
        names.iter().flat_map(|n| search::tokens(Query, n).into_iter().chain(search::tokens(Admin, n))).map(|t| t.1).collect();
    // The synonyms of one word have one position.
    let mut words = std::collections::BTreeMap::new();
    for (position, token) in search::tokens(Query, text) {
        *words.entry(position).or_insert(false) |= known.contains(&token);
    }
    if words.is_empty() { 1.0 } else { words.values().filter(|found| **found).count() as f64 / words.len() as f64 }
}

pub fn fallback_confidence(parsed_text: Option<&Map<String, Value>>, layer: &str) -> (f64, &'static str) {
    const RULES: [(&[&str], &[&str], &[&str]); 10] = [
        (&[], &["query"], &["venue"]),
        (&["query"], &["housenumber", "street"], &["address"]),
        (&["query", "housenumber"], &["street"], &["street"]),
        (&["query", "housenumber", "street"], &["postalcode"], &["postalcode"]),
        (&["query", "housenumber", "street", "postalcode"], &["neighbourhood"], &["neighbourhood"]),
        (&["query", "housenumber", "street", "postalcode", "neighbourhood"], &["borough"], &["borough"]),
        (&["query", "housenumber", "street", "postalcode", "neighbourhood", "borough"], &["city"], &["borough", "locality", "localadmin"]),
        // A dependency, a macroregion and a macrocounty are at the level of the asked part: Tokelau is a dependency, and
        // its confidence was 0.1 (pelias/pelias#895).
        (&["query", "housenumber", "street", "postalcode", "neighbourhood", "borough", "city"], &["county"], &["county", "macrocounty"]),
        (&["query", "housenumber", "street", "postalcode", "neighbourhood", "borough", "city", "county"], &["state"], &["region", "macroregion"]),
        (&["query", "housenumber", "street", "postalcode", "neighbourhood", "borough", "city", "county", "state"], &["country"], &["country", "dependency"]),
    ];
    let Some(t) = parsed_text else { return (0.1, "unknown") };
    // "Paris, Paris" is the borough and the city for libpostal. Two parts with one name ask for one area: the confidence is
    // the best one with each of them alone (pelias/pelias#872).
    const LEVELS: [&str; 6] = ["neighbourhood", "borough", "city", "county", "state", "country"];
    let name = |k: &str| t.get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
    let twins: Vec<&str> = LEVELS.iter().copied().filter(|k| name(k).is_some_and(|v| LEVELS.iter().any(|l| l != k && name(l) == Some(v)))).collect();
    if twins.len() >= 2 {
        let best = twins.iter().map(|keep| {
            let mut u = t.clone();
            u.retain(|k, _| k == keep || !twins.contains(&k.as_str()));
            fallback_confidence(Some(&u), layer)
        });
        return best.max_by(|a, b| a.0.total_cmp(&b.0)).unwrap_or((0.1, "unknown"));
    }
    let set = |k: &&str| t.get(*k).is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty()));
    let fallback = RULES.iter().any(|(not, yes, layers)| !not.iter().any(set) && yes.iter().all(set) && !layers.contains(&layer));
    if !fallback {
        return (1.0, "exact");
    }
    let c = match crate::dedupe::kind(layer) {
        "venue" | "address" | "street" | "postalcode" => 0.8,
        "localadmin" | "locality" | "borough" | "neighbourhood" => 0.6,
        "macrocounty" | "county" => 0.4,
        "region" => 0.3,
        _ => 0.1,
    };
    (c, "fallback")
}

/// True for an address whose house number is not in the text: the Index does not have the number that the client asks for, or
/// the text has none. shortcut: only the digits 0 to 9 of ASCII; add the others when a user has such a file.
pub(crate) fn other_number(text: &str, p: &Value) -> bool {
    let numbers = |t: &str| t.split(|c: char| !c.is_ascii_digit()).filter(|n| !n.is_empty()).map(|n| n.trim_start_matches('0').to_owned()).collect::<Vec<_>>();
    let Some(number) = p["housenumber"].as_str().filter(|_| p["layer"] == "address") else { return false };
    let (asked, found) = (numbers(text), numbers(number));
    let unknown = text.chars().any(|c| c.is_numeric() && !c.is_ascii());
    !unknown && !found.is_empty() && !found.iter().any(|n| asked.contains(n))
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_address_of_the_commune_first() {
        let hit = |number: &str, city: &str| {
            (1.0, serde_json::json!({ "address": { "street": ["Rue du Moulin"], "number": number }, "parent": { "locality": [{ "name": city }] } }))
        };
        let cities = |text: &str| {
            let mut hits = vec![hit("2", "Helperknapp"), hit("3", "Mersch"), hit("2", "Mersch"), hit("2", "Mamer")];
            super::city_first(text, &mut hits);
            hits.iter()
                .map(|h| format!("{} {}", h.1["address"]["number"].as_str().unwrap(), h.1["parent"]["locality"][0]["name"].as_str().unwrap()))
                .collect::<Vec<_>>()
        };
        assert_eq!(cities("2 rue du moulin, L-7535 mersch"), ["2 Mersch", "3 Mersch", "2 Helperknapp", "2 Mamer"]);
        assert_eq!(cities("rue du moulin 2 mam"), ["2 Mamer", "3 Mersch", "2 Helperknapp", "2 Mersch"]);
        assert_eq!(cities("2 rue du moulin"), ["2 Helperknapp", "3 Mersch", "2 Mersch", "2 Mamer"]);
    }

    #[test]
    fn the_letter_of_the_country_before_a_postcode() {
        assert_eq!(super::country_letter("9, Op der Gare, L-9663 Kiischpelt"), "9, Op der Gare, 9663 Kiischpelt");
        assert_eq!(super::country_letter("LV-1010 Riga, B-37, E-123"), "LV-1010 Riga, B-37, E-123");
    }

    #[test]
    fn accents_of_the_text_first() {
        let hit = |score: f32, name: &str| (score, serde_json::json!({ "name": { "default": [name] } }));
        let mut hits = vec![hit(2.05, "Rue Muller"), hit(2.0, "Rue Muller"), hit(2.0, "Rue Müller"), hit(1.0, "Rue Charles Müller")];
        accents_first("rue Müller", &mut hits);
        assert_eq!(hits[0].1["name"]["default"][0], "Rue Müller");
        assert_eq!(hits[3].1["name"]["default"][0], "Rue Charles Müller");
        let mut ascii = vec![hit(2.0, "Rue Müller"), hit(2.0, "Rue Muller")];
        accents_first("rue muller", &mut ascii);
        assert_eq!(ascii[0].1["name"]["default"][0], "Rue Müller");
    }

    #[test]
    fn words_of_the_text_in_the_place() {
        let p = serde_json::json!({ "name": { "default": ["Oerlikonerstrasse 99"] }, "parent": { "locality": ["Zürich"], "locality_id": ["1"] } });
        assert_eq!(words_found("xqzzv 99", &p), 0.5);
        assert_eq!(words_found("99 oerlikonerstrasse, Zurich", &p), 1.0);
        assert_eq!(words_found("", &p), 1.0);
    }

    #[test]
    fn venue_of_another_street() {
        let t = serde_json::json!({ "query": "pharmacie", "street": "rue de turbigo" });
        let t = t.as_object().unwrap();
        let venue = |street: &str| serde_json::json!({ "layer": "venue", "street": street });
        assert!(!other_street(t, &venue("Rue de Turbigo")));
        assert!(other_street(t, &venue("Rue Galilée")));
        assert!(!other_street(t, &serde_json::json!({ "layer": "venue" })));
        assert!(!other_street(t, &serde_json::json!({ "layer": "address", "street": "Rue Galilée" })));
    }

    #[test]
    fn confidence_of_a_city_with_the_name_of_its_area() {
        let t = serde_json::json!({ "borough": "paris", "city": "paris" });
        assert_eq!(fallback_confidence(t.as_object(), "locality"), (1.0, "exact"));
        let t = serde_json::json!({ "borough": "ixelles", "city": "bruxelles" });
        assert_eq!(fallback_confidence(t.as_object(), "locality"), (0.6, "fallback"));
        let t = serde_json::json!({ "city": "namur", "state": "namur" });
        assert_eq!(fallback_confidence(t.as_object(), "locality"), (1.0, "exact"));
        assert_eq!(fallback_confidence(t.as_object(), "region"), (1.0, "exact"));
    }

    #[test]
    fn confidence_of_a_dependency() {
        let t = |k: &str, v: &str| serde_json::json!({ k: v }).as_object().unwrap().clone();
        assert_eq!(super::fallback_confidence(Some(&t("country", "tokelau")), "dependency"), (1.0, "exact"));
        assert_eq!(super::fallback_confidence(Some(&t("state", "x")), "macroregion"), (1.0, "exact"));
        assert_eq!(super::fallback_confidence(Some(&t("country", "x")), "region"), (0.3, "fallback"));
    }
    use super::*;

    #[test]
    fn house_numbers() {
        for (text, number) in [("Rue de la Loi 16, 1000 Bruxelles", Some("16")), ("12b Grote Markt", Some("12b")), ("Atomium", None), ("16", None)] {
            assert_eq!(housenumber(text).as_deref(), number, "{text}");
        }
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
        let mut r =
            vec![("house_number".to_string(), "4/12".to_string()), ("road".to_string(), "main st".to_string()), ("suburb".to_string(), "ne".to_string())];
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

    #[test]
    fn the_house_number_of_the_text() {
        let other = |text: &str, number: &str| super::other_number(text, &serde_json::json!({ "layer": "address", "housenumber": number }));
        assert!(other("Grand-Rue 5 9050 Ettelbruck", "33") && other("Grand-Rue", "33"));
        assert!(!other("Grand-Rue 33", "33") && !other("12bis rue X", "12") && !other("12 rue X", "10-12") && !other("05 rue X", "5"));
        assert!(!super::other_number("Grand-Rue 5", &serde_json::json!({ "layer": "venue", "housenumber": "33" })));
    }
}
