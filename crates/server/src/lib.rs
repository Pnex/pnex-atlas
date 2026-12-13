//! The Pelias-compatible HTTP routes (`docs/architecture/run.md` §6.1).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::{Extension, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use index::place::Translations;
use index::tantivy::schema::Schema;
use index::tantivy::IndexReader;
use serde_json::{Map, Value, json};
use targets::TypeMapping;

pub mod dedupe;
pub mod fallback;
pub mod pelias_parser;
pub mod sanitize;
pub mod search;
mod sorting;
pub mod targets;
mod live;
mod venue;

pub use live::{Live, follow};

/// One Index per Partition, and the data of `changeLanguage`.
pub struct Data {
    pub partitions: Vec<(IndexReader, Schema)>,
    pub translations: Translations,
    pub types: TypeMapping,
    /// The Admin areas of the coarse reverse (`pelias/pip-service`).
    pub admin: admin::AdminIndex,
    /// `pelias/placeholder`: the Admin areas named in a text.
    pub placeholder: placeholder::Placeholder,
    /// `api.defaultParameters`, from `DEFAULT_PARAMETERS` (`focus.point.lat=50.85&focus.point.lon=4.35`).
    pub defaults: Vec<(String, String)>,
    /// The Week of the Artifact. Local files have no version.
    pub artifact: Option<String>,
}

impl Drop for Data {
    fn drop(&mut self) {
        self.partitions.iter().for_each(|(reader, _)| index::search::close_columns(&reader.searcher()));
    }
}

impl Data {
    fn defaults(&self) -> Vec<(&str, &str)> {
        self.defaults.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
    }
}

impl Data {
    pub fn open(
        indexes: Vec<index::tantivy::Index>,
        translations: Translations,
        admin: admin::AdminIndex,
        placeholder: placeholder::Placeholder,
    ) -> index::tantivy::Result<Data> {
        let mut partitions = Vec::new();
        for i in indexes {
            index::register(&i);
            partitions.push((i.reader()?, i.schema()));
        }
        let searchers: Vec<_> = partitions.iter().map(|(r, s): &(IndexReader, Schema)| (r.searcher(), s.clone())).collect();
        let types = TypeMapping::discover(&searchers)?;
        let defaults = std::env::var("DEFAULT_PARAMETERS").unwrap_or_default();
        let defaults = defaults.split('&').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.to_owned(), v.to_owned())).collect();
        Ok(Data { partitions, translations, types, admin, placeholder, defaults, artifact: None })
    }
}

/// The OpenAPI 3.1 document of the routes below (`docs/architecture/ui.md`).
pub const OPENAPI: &str = include_str!("openapi.json");

/// The routes, as `OPENAPI` lists them. The test `openapi_lists_the_routes` keeps the two in step.
pub const ROUTES: [&str; 13] = [
    "/v1/place",
    "/v1/reverse",
    "/health/live",
    "/v1/openapi.json",
    "/v1/autocomplete",
    "/v1/search",
    "/v1/search/structured",
    "/v1/nearby",
    "/status",
    "/v1/attribution",
    "/v1",
    "/health/ready",
    "/metrics",
];

/// `public/attribution.md` of `pelias/api` as HTML, for `/v1/attribution` and `/v1`.
/// shortcut: one fixed list of sources; build it from the Artifact manifest when the manifest exists.
const ATTRIBUTION: &str = include_str!("attribution.html");

pub fn router(live: Live) -> Router {
    // The model loads in a background thread (about 30 ms); `/v1/search` goes to the Parser until it is ready.
        if let Ok(dir) = std::env::var("LIBPOSTAL_DATA") {
        std::thread::spawn(move || {
            if let Err(e) = postal::setup(&dir) {
                eprintln!("{e}");
            }
        });
    }
    Router::new()
        .route(ROUTES[0], get(place))
        .route(ROUTES[1], get(reverse))
        .route(ROUTES[2], get(|| async { "ok" }))
        .route(ROUTES[3], get(|| async { ([(header::CONTENT_TYPE, "application/json")], OPENAPI) }))
        .route(ROUTES[4], get(autocomplete))
        // Pelias reads the parameters of `POST /v1/search` from the query string too.
        .route(ROUTES[5], get(search_route).post(search_route))
        .route(ROUTES[6], get(structured))
        .route(ROUTES[7], get(nearby))
        .route(ROUTES[8], get(|| async { "status: ok" }))
        .route(ROUTES[9], get(|| async { axum::response::Html(ATTRIBUTION) }))
        .route(ROUTES[10], get(|| async { axum::response::Html(ATTRIBUTION) }))
        .route(ROUTES[11], get(ready))
        .route(ROUTES[12], get(metrics))
        .layer(axum::middleware::from_fn_with_state(live, count))
        .layer(tower_http::catch_panic::CatchPanicLayer::new())
}

/// Requests and time per route and status, for `/metrics`.
static REQUESTS: std::sync::LazyLock<std::sync::Mutex<std::collections::BTreeMap<(String, u16), (u64, f64)>>> =
    std::sync::LazyLock::new(Default::default);

async fn count(State(live): State<Live>, mut req: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    // One request uses one Artifact: a Swap changes only the next requests.
    let data = live.get();
    let artifact = data.artifact.clone();
    req.extensions_mut().insert(data);
    let route = req.extensions().get::<axum::extract::MatchedPath>().map_or("other", |p| p.as_str()).to_owned();
    let t = std::time::Instant::now();
    let mut res = next.run(req).await;
    // No handler has an `await`, so the reads of this request were on this thread.
    if storage::take_failure() {
        res = (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "error": "a read of the Index failed" }))).into_response();
    }
    if let Some(a) = artifact.and_then(|a| header::HeaderValue::from_str(&a).ok()) {
        res.headers_mut().insert("x-geo-artifact", a);
    }
    let mut m = REQUESTS.lock().expect("metrics lock");
    let e = m.entry((route, res.status().as_u16())).or_default();
    e.0 += 1;
    e.1 += t.elapsed().as_secs_f64();
    res
}

/// Prometheus text.
async fn metrics(Extension(data): Extension<Arc<Data>>) -> impl IntoResponse {
    use std::fmt::Write as _;
    let mut out = String::from("# TYPE geo_requests_total counter\n");
    let m = REQUESTS.lock().expect("metrics lock").clone();
    for ((route, status), (n, _)) in &m {
        let _ = writeln!(out, "geo_requests_total{{route=\"{route}\",status=\"{status}\"}} {n}");
    }
    out.push_str("# TYPE geo_request_seconds_sum counter\n");
    for ((route, status), (_, t)) in &m {
        let _ = writeln!(out, "geo_request_seconds_sum{{route=\"{route}\",status=\"{status}\"}} {t:.6}");
    }
    out.push_str("# TYPE geo_index_documents gauge\n");
    for (i, (reader, _)) in data.partitions.iter().enumerate() {
        let _ = writeln!(out, "geo_index_documents{{partition=\"{i}\"}} {}", reader.searcher().num_docs());
    }
    for (name, n) in [("range_reads", &storage::RANGE_READS), ("bytes", &storage::BYTES)] {
        let n = n.load(std::sync::atomic::Ordering::Relaxed);
        let _ = writeln!(out, "# TYPE geo_s3_{name}_total counter\ngeo_s3_{name}_total {n}");
    }
    ([(header::CONTENT_TYPE, "text/plain; version=0.0.4")], out)
}

/// `/health/ready`. All the Components load before the port opens, so a response means ready.
/// shortcut: no per-Component readiness yet (D39); it comes with the load of the Artifact from S3.
async fn ready(Extension(data): Extension<Arc<Data>>) -> impl IntoResponse {
    let docs: Vec<u64> = data.partitions.iter().map(|(r, _)| r.searcher().num_docs()).collect();
    let libpostal = match (postal::ready(), std::env::var_os("LIBPOSTAL_DATA")) {
        (true, _) => "ready",
        (false, Some(_)) => "loading",
        (false, None) => "absent",
    };
    Json(json!({ "status": "ready", "artifact": data.artifact, "components": { "index": { "status": "ready", "documents": docs }, "admin": { "status": "ready", "areas": data.admin.areas().len() }, "libpostal": { "status": libpostal } } }))
}

/// `sanitizer/_ids.js`: the clean ids, or the errors.
fn sanitize_ids(raw: Option<&str>, types: &TypeMapping, errors: &mut Vec<String>) -> Option<Vec<(String, String, String)>> {
    const LENGTH: &str = "invalid param 'ids': length must be >0";
    let Some(raw) = raw.filter(|s| !s.is_empty()) else {
        errors.push(LENGTH.into());
        return None;
    };
    let mut ids: Vec<&str> = Vec::new();
    for id in raw.split(',') {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if ids.iter().any(|s| s.is_empty()) {
        errors.push(LENGTH.into());
    }
    let format = |id: &str| format!("id `{id} is invalid: must be of the format source:layer:id for ex: 'geonames:venue:4163334'");
    let mut clean = Vec::new();
    for raw_id in ids {
        let parts: Vec<&str> = raw_id.split(':').collect();
        if parts.len() < 3 {
            errors.push(format(raw_id));
            continue;
        }
        let (source, layer, id) = (parts[0].to_lowercase(), parts[1].to_lowercase(), parts[2..].join(":"));
        if source.is_empty() || layer.is_empty() || id.is_empty() {
            errors.push(format(raw_id));
            continue;
        }
        let Some(full) = TypeMapping::get(&types.source_mapping, &source).and_then(|v| v.first()) else {
            let list = TypeMapping::keys(&types.source_mapping).join(", ");
            errors.push(format!("{source} is invalid. It must be one of these values - [{list}]"));
            continue;
        };
        if !types.layers.contains(&layer) {
            errors.push(format!("{layer} is invalid. It must be one of these values - [{}]", types.layers.join(", ")));
            continue;
        }
        clean.push((full.to_string(), layer, id));
    }
    // Pelias sets `clean.ids` only when all the ids are valid.
    (errors.is_empty()).then_some(clean)
}

async fn place(Extension(data): Extension<Arc<Data>>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> impl IntoResponse {
    let mut errors = Vec::new();
    let ids = sanitize_ids(q.get("ids").map(String::as_str), &data.types, &mut errors);
    let mut warnings = Vec::new();
    for k in q.keys().filter(|k| !matches!(k.as_str(), "ids" | "debug" | "private" | "categories" | "lang")) {
        warnings.push(format!("Invalid Parameter: {k}"));
    }
    let header = headers.get(header::ACCEPT_LANGUAGE).and_then(|h| h.to_str().ok());
    let lang = sanitize::request_language(q.get("lang").map(String::as_str), header, &mut warnings);
    let mut features = Vec::new();
    for (source, layer, id) in ids.iter().flatten() {
        let gid = format!("{source}:{layer}:{id}");
        for (reader, schema) in &data.partitions {
            if let Ok(Some(mut p)) = index::place::lookup(&reader.searcher(), schema, &gid) {
                index::place::change_language(&mut p, &data.translations, &lang);
                features.push(index::place::feature(&p));
                break;
            }
        }
    }
    let mut query = Map::new();
    if let Some(ids) = &ids {
        query.insert("ids".into(), ids.iter().map(|(s, l, i)| json!({ "source": s, "layer": l, "id": i })).collect());
    }
    query.insert("private".into(), json!(false));
    query.insert("lang".into(), sanitize::lang_json(&lang));
    envelope(&headers, query, warnings, errors, features)
}

/// `geocodeJSON` and `sendJSON`: the response around the Features.
fn envelope(headers: &HeaderMap, query: Map<String, Value>, warnings: Vec<String>, errors: Vec<String>, features: Vec<Value>) -> (StatusCode, Json<Value>) {
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("localhost");
    let mut geocoding = json!({ "version": "0.2", "attribution": format!("http://{host}/attribution"), "query": query });
    if !warnings.is_empty() {
        geocoding["warnings"] = json!(warnings);
    }
    if !errors.is_empty() {
        // `_.uniq` keeps every error: they are `Error` objects, unique by reference.
        geocoding["errors"] = json!(&errors);
    }
    geocoding["engine"] = json!({ "name": "Pelias", "author": "Mapzen", "version": "1.0" });
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    geocoding["timestamp"] = json!(now);
    let status = if !errors.is_empty() { StatusCode::BAD_REQUEST } else { StatusCode::OK };
    let mut body = json!({ "geocoding": geocoding, "type": "FeatureCollection", "features": features });
    if let Some(b) = extent(&features) {
        body["bbox"] = b;
    }
    (status, Json(body))
}

/// The `/v1/reverse` chain of `routes/v1.js`.
async fn reverse(Extension(data): Extension<Arc<Data>>, headers: HeaderMap, Query(q): Query<Vec<(String, String)>>) -> impl IntoResponse {
    reverse_chain(&data, &headers, &q, false)
}

/// The `/v1/nearby` chain: the reverse query with `categories`, and no coarse reverse.
async fn nearby(Extension(data): Extension<Arc<Data>>, headers: HeaderMap, Query(q): Query<Vec<(String, String)>>) -> impl IntoResponse {
    reverse_chain(&data, &headers, &q, true)
}

fn reverse_chain(data: &Data, headers: &HeaderMap, q: &[(String, String)], nearby: bool) -> (StatusCode, Json<Value>) {
    let header = headers.get(header::ACCEPT_LANGUAGE).and_then(|h| h.to_str().ok());
    let rest: Vec<(String, String)> = q.iter().filter(|(k, _)| !(nearby && k == "categories")).cloned().collect();
    let mut s = sanitize::reverse(&rest, header, &data.types, &data.defaults());
    if nearby {
        sanitize::categories(q.iter().find(|(k, _)| k == "categories").map(|(_, v)| v.as_str()), &mut s);
    }
    let mut warnings = s.warnings.clone();
    let mut features = Vec::new();
    if s.errors.is_empty() {
        let f = |k: &str| s.clean.get(k).and_then(Value::as_f64);
        let (lat, lon) = (f("point.lat").unwrap_or(0.0), f("point.lon").unwrap_or(0.0));
        let strings = |k: &str| s.clean.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect::<Vec<_>>());
        const NON_COARSE: [&str; 3] = ["address", "street", "venue"];
        // `query/reverse.js`: the asked layers that are not coarse, else `venue`, `address` and `street`.
        let layers = match strings("layers") {
            Some(l) if !l.is_empty() => l.into_iter().filter(|l| NON_COARSE.contains(&l.as_str())).collect(),
            _ => vec!["venue".into(), "address".into(), "street".into()],
        };
        let sources = strings("sources").unwrap_or_default();
        let size = s.clean.get("size").and_then(Value::as_u64).unwrap_or(10) as usize;
        let query_size = s.clean.get("querySize").and_then(Value::as_u64).unwrap_or(20) as usize;
        let mut hits = Vec::new();
        if !layers.is_empty() {
            for (reader, schema) in &data.partitions {
                let searcher = reader.searcher();
                let radius = f("boundary.circle.radius").unwrap_or(1.0);
                let mut filters = Vec::new();
                // `view/boundary_country.js` matches `parent.country_a`. The Admin lookup sets it from the country
                // area, so the ids of the countries with these codes give the same Places.
                if let Some(codes) = strings("boundary.country").filter(|c| !c.is_empty()) {
                    let ids: Vec<String> = data
                        .admin
                        .areas()
                        .iter()
                        .filter(|a| a.placetype == "country" && a.abbr.as_ref().is_some_and(|x| codes.iter().any(|c| c.eq_ignore_ascii_case(x))))
                        .map(|a| a.id.to_string())
                        .collect();
                    filters.push(index::reverse::parent_country(schema, &ids));
                }
                if let Some(gid) = s.clean.get("boundary.gid").and_then(Value::as_str) {
                    filters.push(index::reverse::parent_id(schema, gid));
                }
                let categories = search::strings(&s.clean, "categories");
                if !categories.is_empty() {
                    filters.push(index::search::terms(schema, "category", &categories).unwrap_or_else(|| Box::new(index::tantivy::query::EmptyQuery)));
                }
                for (d, a) in index::reverse::nearby(&searcher, schema, lat, lon, radius, &layers, &sources, &filters, query_size).unwrap_or_default() {
                    if let Ok(p) = index::place::stored(&searcher, schema, a) {
                        hits.push((d, p));
                    }
                }
            }
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        hits.truncate(query_size);
        let mut places: Vec<Value> = hits.into_iter().map(|h| h.1).collect();
        // `coarseReverseShouldExecute`: no Place, and not only non-coarse layers.
        let asked = strings("layers").unwrap_or_default();
        let only_non_coarse = !asked.is_empty() && asked.iter().all(|l| NON_COARSE.contains(&l.as_str()));
        if places.is_empty() && !only_non_coarse && !nearby {
            if s.clean.contains_key("boundary.circle.radius") {
                warnings.push("boundary.circle.radius is not applicable for coarse reverse".into());
            }
            places.extend(coarse_reverse(&data.admin, lat, lon, &asked));
        }
        let lang = lang_of(&s.clean);
        for i in dedupe::dedupe(&places, Some(&lang.iso6393), size) {
            let mut p = places[i].clone();
            let distance = geolib_distance(lat, lon, p["center"][1].as_f64().unwrap_or(0.0), p["center"][0].as_f64().unwrap_or(0.0)) / 1000.0;
            index::place::change_language(&mut p, &data.translations, &lang);
            let mut feature = index::place::feature(&p);
            feature["properties"]["distance"] = index::place::js_numbers(&json!(distance));
            feature["properties"]["confidence"] = index::place::js_numbers(&json!(confidence(distance)));
            features.push(feature);
        }
    }
    envelope(headers, s.clean, warnings, s.errors, features)
}

/// The request language that the sanitizers put in `clean.lang`.
pub(crate) fn lang_of(clean: &Map<String, Value>) -> index::place::Lang {
    let l = |k: &str| clean.get("lang").and_then(|v| v[k].as_str()).unwrap_or("").to_owned();
    index::place::Lang { name: l("name"), iso6391: l("iso6391"), iso6393: l("iso6393"), via: l("via") }
}

/// The `/v1/autocomplete` chain of `routes/v1.js`, with the query of `query/autocomplete.js`, simplified:
/// the complete words must be a phrase of the name, and the last word must match the start of a word of the
/// name (edge n-gram) or of an Admin area, with a constant score, and `focus_point_distance_filter`. No Parser yet.
async fn autocomplete(Extension(data): Extension<Arc<Data>>, headers: HeaderMap, Query(q): Query<Vec<(String, String)>>) -> impl IntoResponse {
    let header = headers.get(header::ACCEPT_LANGUAGE).and_then(|h| h.to_str().ok());
    let s = sanitize::autocomplete(&q, header, &data.types, &data.defaults());
    let mut features = Vec::new();
    if s.errors.is_empty() {
        // `_text_pelias_parser`, then `_tokenizer`: the complete words and the last word, which can be a prefix.
        let text = s.clean.get("text").and_then(Value::as_str).unwrap_or("").to_owned();
        let t = s.clean.get("parsed_text").and_then(Value::as_object).cloned().unwrap_or_default();
        let (complete, incomplete) = autocomplete_tokens(&s.clean, &text, &t);
        let admin = t.get("admin").and_then(Value::as_str).unwrap_or("").to_owned();
        let street = t.contains_key("street");
        let mut geo = search::geo(&s.clean, 15.0, 3.0, 50.0);
        // `focus_point_distance_filter`: a short text finds an address or a street only near the focus point.
        const KM: [f64; 8] = [100.0, 200.0, 400.0, 600.0, 900.0, 1200.0, 1600.0, 2000.0];
        let chars = text.chars().count();
        if (1..=8).contains(&chars) {
            geo.near_focus_km = Some(KM[chars - 1]);
        }
        // The views add the fields of the request language (`toMultiFields`), when the Index has them.
        let lang = lang_of(&s.clean).iso6391;
        let find = |complete: &[String], admin: &str, geo: &index::search::Geo| search::places(&data, &s.clean, geo, |schema| {
            use analysis::Analyzer;
            use index::search as iq;
            use index::tantivy::query::{ConstScoreQuery, DisjunctionMaxQuery, Query};
            let constant = |q: Option<Box<dyn Query>>| q.map(|q| Box::new(ConstScoreQuery::new(q, 1.0)) as Box<dyn Query>);
            let langs: Vec<&str> = std::iter::once("default").chain((!lang.is_empty() && schema.get_field(&format!("name_{lang}")).is_ok()).then_some(lang.as_str())).collect();
            let names = |prefix: &str| -> Vec<String> { langs.iter().map(|l| format!("{prefix}_{l}")).collect() };
            let ngram_fields = |w: &str| -> Vec<Box<dyn Query>> {
                let mut v: Vec<Box<dyn Query>> = index::PLACETYPES.iter().filter_map(|pt| iq::match_all(schema, &format!("parent_{pt}_ngram"), Analyzer::Admin, w, 1.0)).collect();
                v.extend(names("name").iter().filter_map(|f| iq::match_all(schema, f, Analyzer::Admin, w, 1.5)));
                v
            };
            let mut scoring = Vec::new();
            // `phrase_first_tokens_only`: `multi_match` of type `phrase`, the best of the fields.
            if !complete.is_empty() {
                let v: Vec<Box<dyn Query>> = names("phrase").iter().filter_map(|f| iq::phrase(schema, f, Analyzer::Query, &complete.join(" "), 3, 1.0)).collect();
                scoring.push((!v.is_empty()).then(|| Box::new(DisjunctionMaxQuery::new(v)) as Box<dyn Query>));
            }
            // `ngrams_last_token_only_multi`: the name only with a street, no complete word or only numbers.
            if !incomplete.is_empty() {
                let last = incomplete.join(" ");
                let name_only = street || complete.is_empty() || complete.iter().all(|w| w.chars().all(|c| c.is_ascii_digit()));
                scoring.push(if name_only {
                    constant(iq::any(names("name").iter().filter_map(|f| iq::match_all(schema, f, Analyzer::Query, &last, 100.0)).collect()))
                } else {
                    constant(iq::any(ngram_fields(&last)))
                });
            }
            // `admin_multi_match_first` and `admin_multi_match_last` on the `admin` text of the Parser.
            // D64: the Parser gives the admin text "-" for "Presles-". A word with no token cannot match.
            let words: Vec<&str> = admin.split_whitespace().filter(|w| !iq::tokens(Analyzer::Admin, w).is_empty()).collect();
            // `add_name_lang_to_multimatch` is `name.<lang>` in both views.
            let fields = |suffix: &str, name: &str| -> Vec<(String, f32)> {
                let lang = names("name").into_iter().skip(1).map(|f| (f, 1.5));
                index::PLACETYPES.iter().map(|pt| (format!("parent_{pt}{suffix}"), 1.0)).chain([(name.to_owned(), 1.5)]).chain(lang).collect()
            };
            if words.len() >= 2 {
                scoring.push(search::cross_fields(schema, &fields("", "phrase_default"), Analyzer::Admin, &words[..words.len() - 1].join(" ")));
            }
            if let Some(last) = words.last() {
                scoring.push(search::cross_fields(schema, &fields("_ngram", "name_default"), Analyzer::Admin, last));
            }
            search::query(scoring, Vec::new(), search::filters(&data, schema, &s.clean))
        });
        let mut places = find(&complete, &admin, &geo);
        // D65: as D59, an address can have no commune. Search around the communes whose name starts with the admin text.
        if places.is_empty() && !admin.is_empty() && geo.circle.is_none() && geo.rect.is_none() {
            for (lat, lon) in data.placeholder.communes_starting_with(&admin).unwrap_or_default().into_iter().take(COMMUNES) {
                places.extend(find(&complete, "", &index::search::Geo { circle: Some((lat, lon, fallback::NEAR_KM)), focus: Some((lat, lon, 15.0)), near_focus_km: None, ..geo.clone() }));
            }
            places.sort_by(|a, b| b.0.total_cmp(&a.0));
            // As D59: the commune has the street, not the number. The same address in the next commune is a wrong answer.
            let number = complete.first().is_some_and(|w| w.starts_with(|c: char| c.is_ascii_digit()));
            if number && complete.len() > 1 && !places.is_empty() && !find(&complete[1..], &admin, &geo).is_empty() {
                places.retain(|(_, p)| fallback::no_commune(p));
            }
        }
        venue::minor_last(&mut places, t.get("subject").and_then(Value::as_str).unwrap_or(&text));
        let places: Vec<Value> = places.into_iter().map(|p| p.1).collect();
        features = search::features(&data, &s.clean, &places, |_, _| {});
    }
    envelope(&headers, s.clean, s.warnings, s.errors, features)
}

/// D65: the number of communes to search around. "Saint" starts the name of thousands of communes.
const COMMUNES: usize = 8;

/// `sanitizer/_tokenizer.js`: the words of `subject` (else the text), split in complete words and the last word.
/// The last word is complete when the Parser used all the text, or when it ends with a digit (no `address` layer
/// filter, `prefix_match_numerals`).
fn autocomplete_tokens(clean: &Map<String, Value>, text: &str, t: &Map<String, Value>) -> (Vec<String>, Vec<String>) {
    let mut words = text;
    let mut consumed = false;
    if let Some(subject) = t.get("subject").and_then(Value::as_str) {
        words = subject;
        consumed = !t.contains_key("street") && !text.ends_with(subject);
    }
    let layers = search::strings(clean, "layers");
    if words.ends_with(|c: char| c.is_ascii_digit()) && (layers.is_empty() || layers.iter().any(|l| l == "address")) {
        consumed = true;
    }
    let mut tokens: Vec<String> = words.split(|c: char| c.is_whitespace() || matches!(c, ',' | '\\' | '/')).filter(|w| !w.is_empty()).map(String::from).collect();
    if consumed || tokens.is_empty() {
        return (tokens, Vec::new());
    }
    let last = tokens.pop().unwrap_or_default();
    (tokens, vec![last])
}

/// The `/v1/search` chain of `routes/v1.js`: libpostal, Placeholder (simplified), `address_search_using_ids`, the
/// Fallback query, then the Parser and the `search_pelias_parser` query.
async fn search_route(Extension(data): Extension<Arc<Data>>, headers: HeaderMap, Query(q): Query<Vec<(String, String)>>) -> impl IntoResponse {
    let header = headers.get(header::ACCEPT_LANGUAGE).and_then(|h| h.to_str().ok());
    let mut s = sanitize::search(&q, header, &data.types, &data.defaults());
    let mut features = Vec::new();
    if s.errors.is_empty() {
        let text = s.clean.get("text").and_then(Value::as_str).unwrap_or("").to_owned();
        // `libpostalShouldExecute`: libpostal first, except for a request on WOF only.
        let wof_only = search::strings(&s.clean, "sources") == ["whosonfirst"];
        let libpostal_text = if wof_only { None } else { search::libpostal(&text) };
        let geo = search::geo(&s.clean, 3.0, 2.0, 50.0);
        // Placeholder for Admin areas only, else `address_search_using_ids`, then the Fallback query.
        let hits = match &libpostal_text {
            _ if fallback::geodisambiguation(&s.clean, libpostal_text.as_ref()) => Some(fallback::placeholder_places(&data, &s.clean, &text)),
            Some(t) if fallback::applies(t) => {
                let geo = index::search::Geo { combine: index::search::Combine::FocusProduct, ..geo.clone() };
                fallback::with_ids_applies(t).then(|| fallback::with_ids(&data, &s.clean, t, &geo)).flatten().or_else(|| fallback::places(&data, &s.clean, t, &geo))
            }
            _ => None,
        }
        .filter(|h| !h.is_empty());
        let (hits, parsed_text) = match hits {
            Some(h) => {
                s.clean.insert("parser".into(), json!("libpostal"));
                (h, libpostal_text.unwrap_or_default())
            }
            None => {
                // `shouldDeferToPeliasParser`: the Parser (`_text_pelias_parser`) and the `search_pelias_parser` query.
                let raw = q.iter().find(|(k, _)| k == "text").map_or("", |(_, v)| v.as_str());
                let text = sanitize::parser_text(raw);
                let t = pelias_parser::parsed_text(&text);
                s.clean.insert("text".into(), json!(text));
                s.clean.insert("parser".into(), json!("pelias"));
                (search::places(&data, &s.clean, &geo, |schema| pelias_parser::query(&data, schema, &s.clean, &t, &text)), t)
            }
        };
        let mut hits = hits;
        // Admin areas only, read by libpostal: "Paris" is the commune, not a venue with this name.
        if s.clean["parser"] != "libpostal" || !fallback::geodisambiguation(&s.clean, Some(&parsed_text)) {
            venue::first(&data, &s.clean, &text, parsed_text.contains_key("housenumber"), &geo, &mut hits);
        }
        if sorting::admin_only(&hits) {
            sorting::sort(&mut hits, &s.clean);
        }
        let places: Vec<Value> = hits.into_iter().map(|h| h.1).collect();
        features = search::features(&data, &s.clean, &places, |_, f| {
            let (c, match_type) = search::fallback_confidence(Some(&parsed_text), f["properties"]["layer"].as_str().unwrap_or(""));
            f["properties"]["confidence"] = index::place::js_numbers(&json!(c));
            f["properties"]["match_type"] = json!(match_type);
        });
        s.clean.insert("parsed_text".into(), Value::Object(parsed_text));
    }
    envelope(&headers, s.clean, s.warnings, s.errors, features)
}

/// `_synthesize_analysis.js`: the structured parameters and their name in `parsed_text`, from the most specific.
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

/// `controller/structured_libpostal.js`: libpostal finds the house number (or a `postcode`) and the unit in
/// `address`; the street is the rest. Without the model, the rules of `search::parse`.
fn structured_libpostal(address: &str, t: &mut Map<String, Value>) {
    let parse = postal::parse(address).unwrap_or_else(|| {
        let p = search::parse(address);
        p.housenumber.map(|h| vec![("house_number".to_owned(), h)]).unwrap_or_default()
    });
    let find = |l: &str| parse.iter().find(|(k, _)| k == l).map(|(_, v)| v.clone());
    let remove = |s: &str, part: &str| {
        let i = s.to_lowercase().find(&part.to_lowercase());
        i.map_or(s.to_owned(), |i| format!("{}{}", &s[..i], &s[i + part.len()..])).trim().to_owned()
    };
    let mut street = address.to_owned();
    if let Some(h) = find("house_number").or_else(|| find("postcode")) {
        street = remove(&street, &h);
        t.insert("housenumber".into(), json!(h));
        if let Some(u) = find("unit") {
            street = remove(&street, &u);
            t.insert("unit".into(), json!(u));
        }
    }
    t.insert("street".into(), json!(street));
}

/// The `/v1/search/structured` chain, simplified as `/v1/search`. The search sanitizers check the common
/// parameters, with the structured parameters joined as `text`.
async fn structured(Extension(data): Extension<Arc<Data>>, headers: HeaderMap, Query(q): Query<Vec<(String, String)>>) -> impl IntoResponse {
    let header = headers.get(header::ACCEPT_LANGUAGE).and_then(|h| h.to_str().ok());
    let mut parsed_text = Map::new();
    let mut fields: Vec<(&str, String)> = Vec::new();
    for (param, name) in STRUCTURED {
        if let Some((_, v)) = q.iter().find(|(k, v)| k == param && !v.trim().is_empty()) {
            let v = v.split_whitespace().collect::<Vec<_>>().join(" ");
            parsed_text.insert(name.into(), json!(v));
            fields.push((param, v));
        }
    }
    let mut rest: Vec<(String, String)> = q.iter().filter(|(k, _)| !STRUCTURED.iter().any(|(p, _)| p == k)).cloned().collect();
    rest.push(("text".into(), fields.iter().map(|f| f.1.as_str()).collect::<Vec<_>>().join(", ")));
    let mut s = sanitize::structured(&rest, header, &data.types, &data.defaults());
    s.clean.remove("text");
    sanitize::structured_parsed_text(&mut parsed_text);
    if fields.is_empty() {
        s.errors.retain(|e| !e.contains("'text'"));
        let names: Vec<&str> = STRUCTURED.iter().map(|f| f.0).collect();
        s.errors.push(format!("at least one of the following fields is required: {}", names.join(", ")));
    } else {
        s.clean.insert("parsed_text".into(), Value::Object(parsed_text));
    }
    let mut features = Vec::new();
    if s.errors.is_empty() {
        let mut t = s.clean.get("parsed_text").and_then(Value::as_object).cloned().unwrap_or_default();
        if let Some(address) = t.remove("address").and_then(|v| v.as_str().map(String::from)) {
            structured_libpostal(&address, &mut t);
        }
        let geo = index::search::Geo { combine: index::search::Combine::AvgProduct, ..search::geo(&s.clean, 3.0, 2.0, 50.0) };
        let hits = fallback::structured_places(&data, &s.clean, &t, &geo);
        let mut hits = hits;
        if sorting::admin_only(&hits) {
            sorting::sort(&mut hits, &s.clean);
        }
        let places: Vec<Value> = hits.into_iter().map(|h| h.1).collect();
        features = search::features(&data, &s.clean, &places, |_, f| {
            let (c, match_type) = search::fallback_confidence(Some(&t), f["properties"]["layer"].as_str().unwrap_or(""));
            f["properties"]["confidence"] = index::place::js_numbers(&json!(c));
            f["properties"]["match_type"] = json!(match_type);
        });
        s.clean.insert("parsed_text".into(), Value::Object(t));
    }
    envelope(&headers, s.clean, s.warnings, s.errors, features)
}

/// `controller/coarse_reverse.js` with the lookup of `pelias/pip-service`: one WOF Place for the most granular
/// asked layer that contains the point.
fn coarse_reverse(admin: &admin::AdminIndex, lat: f64, lon: f64, asked: &[String]) -> Option<Value> {
    const GRANULARITIES: [&str; 14] = [
        "neighbourhood", "borough", "locality", "localadmin", "county", "macrocounty", "region", "macroregion", "dependency",
        "country", "empire", "continent", "ocean", "marinearea",
    ];
    let coarse: Vec<&str> = asked.iter().map(String::as_str).filter(|l| !matches!(*l, "venue" | "address" | "street")).collect();
    let effective: Vec<&str> = if coarse.is_empty() { GRANULARITIES.to_vec() } else { coarse };
    // The PIP service searches the asked layers, or all its layers when the request has none.
    let search: Vec<&str> = if asked.is_empty() { admin::LAYERS.to_vec() } else { asked.iter().map(String::as_str).collect() };
    // `_.dropWhile`: the first asked granularity and the coarser ones.
    let start = GRANULARITIES.iter().position(|g| effective.contains(g))?;
    let applicable = &GRANULARITIES[start..];
    let mut results: Vec<&admin::AdminArea> = Vec::new();
    for area in admin.lookup(lon, lat, &search) {
        // `localPipResolver`: the first area per placetype is `results[layer][0]`.
        if applicable.contains(&area.placetype.as_str()) && !results.iter().any(|r| r.placetype == area.placetype) {
            results.push(area);
        }
    }
    if !results.iter().any(|r| effective.contains(&r.placetype.as_str())) {
        return None;
    }
    let most = GRANULARITIES.iter().find_map(|g| results.iter().find(|r| r.placetype == *g))?;
    let parent: Map<String, Value> =
        results.iter().map(|r| (r.placetype.clone(), json!([{ "id": r.id.to_string(), "name": r.name, "abbr": r.abbr }]))).collect();
    let bbox = most.bbox.as_ref().map(|b| b.split(',').map(sanitize::parse_float).collect::<Vec<_>>());
    Some(json!({
        "gid": format!("whosonfirst:{}:{}", most.placetype, most.id),
        "name": { "default": [most.name] },
        "center": [most.centroid.1, most.centroid.0],
        "bbox": bbox,
        "parent": parent,
    }))
}

/// `geolib` 3.3.14 `getDistance`, in meters, rounded to 1 m.
pub(crate) fn geolib_distance(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let (a, b) = (lat1.to_radians(), lat2.to_radians());
    let cos = b.sin() * a.sin() + b.cos() * a.cos() * (lon1 - lon2).to_radians().cos();
    (cos.clamp(-1.0, 1.0).acos() * 6_378_137.0).round()
}

/// `middleware/confidenceScoreReverse.js`, from the distance in km.
fn confidence(km: f64) -> f64 {
    match km * 1000.0 {
        m if !m.is_finite() || m < 0.0 => 0.0,
        m if m < 1.0 => 1.0,
        m if m < 10.0 => 0.9,
        m if m < 100.0 => 0.8,
        m if m < 250.0 => 0.7,
        m if m < 1000.0 => 0.6,
        _ => 0.5,
    }
}

/// The bbox of all the Features: their bbox, or their point (`geojsonify.js` `computeBBox`).
fn extent(features: &[Value]) -> Option<Value> {
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for f in features {
        let pts: Vec<f64> = match f["bbox"].as_array() {
            Some(a) => a.iter().filter_map(Value::as_f64).collect(),
            None => f["geometry"]["coordinates"].as_array()?.iter().chain(f["geometry"]["coordinates"].as_array()?).filter_map(Value::as_f64).collect(),
        };
        let [w, s, e, n] = pts[..] else { continue };
        b = [b[0].min(w), b[1].min(s), b[2].max(e), b[3].max(n)];
    }
    (b[0] <= b[2]).then(|| index::place::js_numbers(&json!(b)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn autocomplete_tokens() {
        let toks = |text: &str| super::autocomplete_tokens(&Default::default(), text, &super::pelias_parser::parsed_text(text));
        assert_eq!(toks("grand pl"), (vec!["grand".into()], vec!["pl".into()]));
        // The Parser read a street: the house number and the street are the subject, the last word stays a prefix.
        assert_eq!(toks("rue de la loi 16, bru").1, ["loi"]);
        // The Parser gives an admin text with no token: the route must ignore it (D64).
        assert_eq!(super::pelias_parser::parsed_text("Presles-")["admin"], "-");
        assert!(index::search::tokens(analysis::Analyzer::Admin, "-").is_empty());
        // The subject ends with a digit (a postcode here): all the words are complete.
        assert_eq!(toks("1000"), (vec!["1000".into()], Vec::<String>::new()));
    }

    use super::*;

    #[test]
    fn openapi_lists_the_routes() {
        let spec: Value = serde_json::from_str(OPENAPI).unwrap();
        let mut paths: Vec<&str> = spec["paths"].as_object().unwrap().keys().map(String::as_str).collect();
        let mut routes = ROUTES.to_vec();
        paths.sort();
        routes.sort();
        assert_eq!(paths, routes);
    }

    #[test]
    fn ids_errors_as_pelias() {
        let counts = [(("openaddresses", "address"), 2), (("openstreetmap", "venue"), 1)]
            .into_iter()
            .map(|((s, l), n)| ((s.to_owned(), l.to_owned()), n))
            .collect();
        let tm = TypeMapping::from_counts(&counts);
        let mut e = Vec::new();
        let ok = sanitize_ids(Some("OSM:venue:way/1,oa:address:be/x:1,OSM:venue:way/1"), &tm, &mut e).unwrap();
        assert_eq!(ok.len(), 2);
        assert_eq!(ok[1], ("openaddresses".into(), "address".into(), "be/x:1".into()));
        assert!(sanitize_ids(Some("a,,b"), &tm, &mut e).is_none());
        assert_eq!(e[0], "invalid param 'ids': length must be >0");
        assert_eq!(e[1], "id `a is invalid: must be of the format source:layer:id for ex: 'geonames:venue:4163334'");
    }
}
