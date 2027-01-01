//! The Pelias-compatible HTTP routes (`docs/architecture/run.md` §6.1).

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::{Extension, OriginalUri, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use index::tantivy::IndexReader;
use index::tantivy::schema::Schema;
use serde_json::{Map, Value, json};
use targets::TypeMapping;

pub mod areas;
mod basemap;
mod compact;
mod compat;
mod context;
mod contour;
mod dashboard;
pub mod dedupe;
mod delivery;
pub mod fallback;
mod height;
mod http;
mod internal;
mod interpolation;
mod line;
mod live;
#[cfg(feature = "routing")]
mod motis;
mod osm_names;
pub mod pelias_parser;
mod postcode;
mod rescue;
#[cfg(feature = "routing")]
mod routing;
pub mod sanitize;
pub mod search;
mod sorting;
mod static_map;
pub mod targets;
#[cfg(feature = "routing")]
mod tile_cache;
mod venue;
mod vfs;
mod visibility;

pub use live::{GROUP, Group, Live, Locations, Member, READY, READY_FOR, add_credits, area_files, open, serve};

/// The status and the body of a Pelias response.
pub(crate) type Reply = (StatusCode, Json<Value>);

/// One Index per Partition, and the Admin areas.
pub struct Data {
    pub partitions: Vec<(IndexReader, Schema)>,
    pub types: TypeMapping,
    /// D107: the Admin areas of the coarse reverse (`pelias/pip-service`), their names in each language and the OSM names (D81).
    pub areas: areas::Areas,
    /// `pelias/placeholder`: the Admin areas named in a text.
    pub placeholder: placeholder::Placeholder,
    /// `api.defaultParameters`, from `PNEX_ATLAS_DEFAULT_PARAMETERS` (`focus.point.lat=50.85&focus.point.lon=4.35`).
    pub defaults: Vec<(String, String)>,
    /// D70: the Rescue Index of each Partition, or nothing.
    pub rescue: Vec<Arc<::rescue::Rescue>>,
    /// D106: the regions in this data, and the regions that the operator asked for.
    pub regions: (usize, usize),
    /// The Week of the Artifact. Local files have no version.
    pub artifact: Option<String>,
    /// The Attribution file of the Artifact, for `/attribution`.
    pub credits: String,
    /// D126: the large cities. The first search that needs them reads them.
    pub cities: std::sync::OnceLock<Arc<venue::Cities>>,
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
    pub fn open(partitions: Vec<(IndexReader, Schema)>, types: TypeMapping, areas: areas::Areas) -> Data {
        let defaults = std::env::var("PNEX_ATLAS_DEFAULT_PARAMETERS").unwrap_or_default();
        let defaults = defaults.split('&').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.to_owned(), v.to_owned())).collect();
        Data {
            partitions,
            types,
            placeholder: areas.placeholder(),
            areas,
            defaults,
            rescue: Vec::new(),
            regions: (1, 1),
            artifact: None,
            credits: String::new(),
            cities: Default::default(),
        }
    }
}

/// The reader of one Partition.
pub fn reader(index: &index::tantivy::Index) -> index::tantivy::Result<(IndexReader, Schema)> {
    index::register(index);
    // The files of an Artifact never change: no thread must look for a commit.
    Ok((index.reader_builder().reload_policy(index::tantivy::ReloadPolicy::Manual).try_into()?, index.schema()))
}

/// The OpenAPI 3.1 document of the routes below (`docs/architecture/ui.md`).
pub const OPENAPI: &str = include_str!("openapi.json");

/// The routes, as `OPENAPI` lists them. The test `openapi_lists_the_routes` keeps the two in step.
pub const ROUTES: [&str; 16] = [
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
    "/attribution",
    "/",
    "/v1/along",
];

/// `public/attribution.md` of `pelias/api` as HTML, for `/v1/attribution` and `/v1`, with the credits of the Artifact.
async fn attribution(Extension(data): Extension<Arc<Data>>) -> axum::response::Html<String> {
    axum::response::Html(attribution_page(&data.credits))
}

fn attribution_page(credits: &str) -> String {
    let credits = credits.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    include_str!("attribution.html").replace("{credits}", &credits)
}

pub fn router(live: Live<Data>) -> Router {
    // The model loads in a background thread (about 30 ms); `/v1/search` goes to the Parser until it is ready.
    if let Ok(dir) = std::env::var("PNEX_ATLAS_LIBPOSTAL_DATA") {
        std::thread::spawn(move || {
            if let Err(e) = postal::setup(&dir) {
                eprintln!("{e}");
            }
        });
    }
    let routes = Router::new()
        .route(ROUTES[0], get(place))
        .route(ROUTES[1], get(reverse))
        .route(ROUTES[2], get(|| async { "ok" }))
        .route(ROUTES[3], get(|| async { ([(header::CONTENT_TYPE, "application/json")], OPENAPI) }))
        .route(ROUTES[4], get(autocomplete))
        // Pelias reads the parameters of `POST /v1/search` from the query string too.
        .route(ROUTES[5], get(search_route).post(search_route))
        .route(ROUTES[6], get(structured))
        .route(ROUTES[7], get(nearby))
        .route(ROUTES[8], get(|| async { axum::response::Html("status: ok") }))
        .route(ROUTES[9], get(attribution))
        .route(ROUTES[10], get(attribution))
        .route(ROUTES[11], get(ready))
        .route(ROUTES[12], get(|Extension(data): Extension<Arc<Data>>| async move { metrics(&data.partitions) }))
        // The URL in `geocoding.attribution`.
        .route(ROUTES[13], get(attribution))
        .route(
            ROUTES[14],
            get(|OriginalUri(uri): OriginalUri| async move {
                let to = format!("{}/v1", uri.path().trim_end_matches('/'));
                (StatusCode::MOVED_PERMANENTLY, [(header::LOCATION, to.clone())], format!("Moved Permanently. Redirecting to {to}"))
            }),
        )
        .route(ROUTES[15], get(along).post(along).layer(axum::extract::DefaultBodyLimit::max(http::MAX_BODY)))
        .merge(compat::routes())
        .merge(internal::routes())
        .fallback(http::not_found)
        .method_not_allowed_fallback(http::not_found)
        .layer(axum::middleware::from_fn_with_state(live, count::<Data>))
        // Before `count`: a slow client must not hold a slot. A CSV file is larger, and it has its own time limit.
        .layer(axum::middleware::from_fn(|req: axum::extract::Request, next: axum::middleware::Next| async move {
            if req.uri().path().ends_with("/csv") { next.run(req).await } else { http::read_body(req, next).await }
        }))
        .layer(axum::middleware::from_fn(http::headers));
    // The path changes before the match of the route, thus in a Router around the routes. `live::root` puts it under `/pelias`.
    Router::new().fallback_service(routes).layer(axum::middleware::map_request(http::normalize_path))
}

/// Requests and time per route and status, for `/metrics`.
static REQUESTS: std::sync::LazyLock<std::sync::Mutex<std::collections::BTreeMap<(String, u16), (u64, f64)>>> = std::sync::LazyLock::new(Default::default);

/// The requests that execute at the same time. More than the cores: a read of the Object store waits, and uses no core.
static SLOTS: std::sync::LazyLock<Arc<tokio::sync::Semaphore>> = std::sync::LazyLock::new(|| Arc::new(tokio::sync::Semaphore::new(2 * *CLIENT_SLOTS)));

/// D85: the part of `SLOTS` that one client can use. It is more than the cores, so one client alone is not slower.
/// D113: a request can use some MB, so a small memory gives fewer slots.
static CLIENT_SLOTS: std::sync::LazyLock<usize> =
    std::sync::LazyLock::new(|| (2 * std::thread::available_parallelism().map_or(4, |n| n.get())).min(storage::in_memory(4 << 20)).max(1));

/// The slots of each client. They go out of memory when the client has no request.
static CLIENTS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<std::net::IpAddr, Arc<tokio::sync::Semaphore>>>> =
    std::sync::LazyLock::new(Default::default);

fn client_slots(client: std::net::IpAddr) -> Arc<tokio::sync::Semaphore> {
    let mut clients = CLIENTS.lock().expect("clients lock");
    if clients.len() >= 10_000 {
        clients.retain(|_, s| Arc::strong_count(s) > 1);
    }
    clients.entry(client).or_insert_with(|| Arc::new(tokio::sync::Semaphore::new(*CLIENT_SLOTS))).clone()
}

/// The header where the proxy writes the address of the client. Without it, all the clients of a proxy are one client.
static CLIENT_HEADER: std::sync::LazyLock<Option<String>> = std::sync::LazyLock::new(|| std::env::var("PNEX_ATLAS_CLIENT_HEADER").ok());

/// The longest time that a request waits for its turn.
const QUEUE: std::time::Duration = std::time::Duration::from_secs(5);

/// D117: the longest time for the reads of a request. The client is probably no more there, and the others wait for the slot.
const LONGEST: std::time::Duration = std::time::Duration::from_secs(30);

/// D188: after this time, a search with an answer stops. The next steps can only make the answer better, but a read after
/// `LONGEST` loses it.
const ENOUGH: std::time::Duration = std::time::Duration::from_secs(10);

/// If the request of this thread is older than `ENOUGH`.
fn is_late() -> bool {
    storage::deadline().is_some_and(|end| std::time::Instant::now() + (LONGEST - ENOUGH) > end)
}

/// After `LONGEST`, a read that started before its end can continue for 40 s. The client does not wait for it.
const ANSWER: std::time::Duration = std::time::Duration::from_secs(32);

/// D82: the handlers do not `await`, so they execute out of the network threads. Else a probe waits for the slow
/// requests, and Kubernetes stops a correct server.
async fn execute(
    slots: [Arc<tokio::sync::Semaphore>; 2],
    [queue, answer]: [std::time::Duration; 2],
    handler: impl Future<Output = axum::response::Response> + Send + 'static,
) -> axum::response::Response {
    let unavailable = |e: &str| (StatusCode::SERVICE_UNAVAILABLE, [(header::RETRY_AFTER, "1")], Json(json!({ "error": e }))).into_response();
    // The slot of the client first: its waiting requests must not hold the slots of the others.
    let [client, all] = slots;
    let turn = async {
        let slots = (client.acquire_owned().await, all.acquire_owned().await);
        let room = loop {
            match storage::Room::take() {
                Some(room) => break room,
                None => tokio::time::sleep(std::time::Duration::from_millis(20)).await,
            }
        };
        (slots.0, slots.1, room)
    };
    let Ok((Ok(client), Ok(slot), room)) = tokio::time::timeout(queue, turn).await else {
        return unavailable("too many requests at the same time");
    };
    let runtime = tokio::runtime::Handle::current();
    let task = tokio::task::spawn_blocking(move || {
        // The client can close its connection: the slot stays in use until the end of the work.
        let _slots = (client, slot, room);
        // A panic can leave the failure of an earlier request on this thread.
        storage::take_failure();
        storage::touch::release();
        storage::set_deadline(Some(std::time::Instant::now() + LONGEST));
        let res = runtime.block_on(handler);
        storage::set_deadline(None);
        storage::touch::release();
        (res, storage::take_failure())
    });
    // The work continues without the client, and it holds its slots until its end.
    let Ok(done) = tokio::time::timeout(answer, task).await else { return unavailable("the request takes too much time") };
    match done {
        Ok((res, false)) => res,
        Ok((_, true)) => unavailable("a read of the Index failed"),
        Err(e) => match e.try_into_panic() {
            Ok(panic) if panic.is::<storage::touch::ReadFailed>() => unavailable("a read of the Index failed"),
            _ => http::panic(),
        },
    }
}

async fn count<T: live::Service>(State(live): State<Live<T>>, mut req: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    // One request uses one Artifact: a Swap changes only the next requests.
    let Some(data) = live.get() else {
        // D106: the port is open before the data.
        if req.uri().path() == "/health/live" {
            return next.run(req).await;
        }
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::RETRY_AFTER, "1")],
            Json(json!({ "status": "loading", "error": format!("the {} loads its data", T::NAME) })),
        )
            .into_response();
    };
    let artifact = data.week().map(str::to_owned);
    req.extensions_mut().insert(data);
    let route = req.extensions().get::<axum::extract::MatchedPath>().map_or("other", |p| p.as_str()).to_owned();
    let t = std::time::Instant::now();
    let mut res = if http::is_probe(req.uri().path()) {
        next.run(req).await
    } else {
        let slots = [client_slots(http::client(&req, CLIENT_HEADER.as_deref())), SLOTS.clone()];
        execute(slots, [QUEUE, ANSWER], next.run(req)).await
    };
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
fn metrics(partitions: &[(IndexReader, Schema)]) -> impl IntoResponse + use<> {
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
    if !partitions.is_empty() {
        out.push_str("# TYPE geo_index_documents gauge\n");
    }
    for (i, (reader, _)) in partitions.iter().enumerate() {
        let _ = writeln!(out, "geo_index_documents{{partition=\"{i}\"}} {}", reader.searcher().num_docs());
    }
    for (name, n) in [("range_reads", &storage::RANGE_READS), ("bytes", &storage::BYTES)] {
        let n = n.load(std::sync::atomic::Ordering::Relaxed);
        let _ = writeln!(out, "# TYPE geo_s3_{name}_total counter\ngeo_s3_{name}_total {n}");
    }
    out.push_str("# TYPE geo_artifacts_absent gauge\n");
    for (service, n) in live::ABSENT.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        let _ = writeln!(out, "geo_artifacts_absent{{service=\"{service}\"}} {n}");
    }
    if let Some((used, max)) = storage::cache() {
        let _ = writeln!(out, "# TYPE geo_cache_used_bytes gauge\ngeo_cache_used_bytes {used}\n# TYPE geo_cache_max_bytes gauge\ngeo_cache_max_bytes {max}");
    }
    ([(header::CONTENT_TYPE, "text/plain; version=0.0.4")], out)
}

/// `/health/ready` (D106): `503` before all the regions are in service. The search answers without libpostal, so its model
/// changes only the text.
async fn ready(Extension(data): Extension<Arc<Data>>) -> impl IntoResponse {
    let docs: Vec<u64> = data.partitions.iter().map(|(r, _)| r.searcher().num_docs()).collect();
    let libpostal = match (postal::ready(), data.artifact.is_some() || std::env::var_os("PNEX_ATLAS_LIBPOSTAL_DATA").is_some()) {
        (true, _) => "ready",
        (false, true) => "loading",
        (false, false) => "absent",
    };
    let (loaded, total) = data.regions;
    let (code, status) = if loaded == total { (StatusCode::OK, "ready") } else { (StatusCode::SERVICE_UNAVAILABLE, "loading") };
    (
        code,
        Json(
            json!({ "status": status, "regions": { "ready": loaded, "total": total }, "absent_artifacts": live::absent(<Data as live::Service>::NAME), "artifact": data.artifact, "components": { "index": { "status": "ready", "documents": docs }, "admin": { "status": "ready", "areas": data.areas.count() }, "libpostal": { "status": libpostal } } }),
        ),
    )
}

async fn place(Extension(data): Extension<Arc<Data>>, headers: HeaderMap, uri: Uri) -> impl IntoResponse {
    place_chain(&data, &headers, &http::query(&uri))
}

fn place_chain(data: &Data, headers: &HeaderMap, q: &[(String, String)]) -> Reply {
    let s = sanitize::place(q, accept_language(headers), &data.types, &data.defaults());
    let mut features = Vec::new();
    if s.errors.is_empty() {
        let lang = lang_of(&s.clean);
        let part = |id: &Value, k: &str| id[k].as_str().unwrap_or("").to_owned();
        let ids = s.clean["ids"].as_array().into_iter().flatten().map(|id| [part(id, "source"), part(id, "layer"), part(id, "id")].join(":"));
        let (estimates, ids): (Vec<String>, Vec<String>) = ids.partition(|gid| interpolation::street_of(gid).is_some());
        let read = |ids: Vec<String>| {
            let reads: Vec<_> = ids.into_iter().flat_map(|gid| data.partitions.iter().map(move |p| (gid.clone(), p))).collect();
            let found = search::read_all(&reads, |(gid, (reader, schema))| index::place::lookup(&reader.searcher(), schema, gid).ok().flatten());
            let mut copies = found.into_iter().flatten().map(|p| ((), p)).collect();
            search::one_copy(&mut copies);
            copies
        };
        let mut copies = read(ids);
        for (street, number, code) in estimates.iter().filter_map(|gid| interpolation::street_of(gid)) {
            copies.extend(read(vec![street]).into_iter().filter_map(|(_, p)| Some(((), interpolation::place(data, &p, &number, &code)?))));
        }
        for (_, mut p) in copies {
            index::place::change_language(&mut p, &data.areas, &lang);
            let mut f = feature(&p, &s.clean);
            if interpolation::is_estimate(&p) {
                interpolation::mark(&mut f);
            }
            features.push(f);
        }
    }
    envelope(headers, s.clean, s.warnings, s.errors, features)
}

fn accept_language(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::ACCEPT_LANGUAGE).and_then(|h| h.to_str().ok())
}

/// The Feature, with the properties of `geojsonify_place_details.js` that depend on the request: `category` with the
/// parameter `categories`, `population` and `popularity` with `debug`.
pub(crate) fn feature(p: &Value, clean: &Map<String, Value>) -> Value {
    let mut f = index::place::feature(p, &lang_of(clean).iso6393);
    if clean.contains_key("categories") && p["category"].as_array().is_some_and(|c| !c.is_empty()) {
        f["properties"]["category"] = p["category"].clone();
    }
    if clean.get("enableDebug") == Some(&json!(true)) {
        for k in ["population", "popularity"] {
            if p[k].as_u64().is_some_and(|n| n > 0) {
                f["properties"][k] = p[k].clone();
            }
        }
    }
    f
}

/// `geocodeJSON` and `sendJSON`: the response around the Features.
fn envelope(headers: &HeaderMap, mut query: Map<String, Value>, warnings: Vec<String>, errors: Vec<String>, features: Vec<Value>) -> (StatusCode, Json<Value>) {
    // The sanitizers of Pelias delete these keys before the response.
    for key in ["positive_layers", "negative_layers", "positive_sources", "negative_sources"] {
        query.remove(key);
    }
    let mut geocoding = json!({ "version": "0.2", "attribution": format!("{}/pelias/attribution", basemap::origin(headers)), "query": query });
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
async fn reverse(Extension(data): Extension<Arc<Data>>, headers: HeaderMap, uri: Uri) -> impl IntoResponse {
    reverse_chain(&data, &headers, &http::query(&uri), false)
}

/// The `/v1/nearby` chain: the reverse query with `categories`, and no coarse reverse.
async fn nearby(Extension(data): Extension<Arc<Data>>, headers: HeaderMap, uri: Uri) -> impl IntoResponse {
    reverse_chain(&data, &headers, &http::query(&uri), true)
}

fn reverse_chain(data: &Data, headers: &HeaderMap, q: &[(String, String)], nearby: bool) -> Reply {
    let s = sanitize::reverse(q, accept_language(headers), &data.types, &data.defaults(), nearby);
    let mut warnings = s.warnings.clone();
    let mut features = Vec::new();
    if s.errors.is_empty() {
        let f = |k: &str| s.clean.get(k).and_then(Value::as_f64);
        let (lat, lon) = (f("point.lat").unwrap_or(0.0), f("point.lon").unwrap_or(0.0));
        let strings = |k: &str| s.clean.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect::<Vec<_>>());
        // `query/reverse.js` has only `venue`, `address` and `street`. A layer of the operator (D180) is also not coarse
        // (pelias/api#1678).
        let not_coarse = |l: &String| !targets::COARSE.contains(&l.as_str());
        let layers: Vec<String> = match strings("layers") {
            Some(l) if !l.is_empty() => l.into_iter().filter(not_coarse).collect(),
            _ => data.types.layers.iter().filter(|l| not_coarse(l)).cloned().collect(),
        };
        let sources = strings("sources").unwrap_or_default();
        let size = s.clean.get("size").and_then(Value::as_u64).unwrap_or(10) as usize;
        let query_size = s.clean.get("querySize").and_then(Value::as_u64).unwrap_or(20) as usize;
        let mut hits = Vec::new();
        if !layers.is_empty() {
            let searchers: Vec<_> = data.partitions.iter().map(|(reader, _)| reader.searcher()).collect();
            let partitions: Vec<_> = searchers.iter().zip(data.partitions.iter().map(|p| &p.1)).collect();
            let found = search::read_all(&partitions, |&(searcher, schema)| {
                let radius = f("boundary.circle.radius").unwrap_or(1.0);
                let mut filters = Vec::new();
                // `view/boundary_country.js` matches `parent.country_a`. The Admin lookup sets it from the country
                // area, so the ids of the countries with these codes give the same Places.
                if let Some(codes) = strings("boundary.country").filter(|c| !c.is_empty()) {
                    filters.push(index::reverse::parent_country(schema, &data.areas.countries(&codes)));
                }
                if let Some(gid) = s.clean.get("boundary.gid").and_then(Value::as_str) {
                    filters.push(index::reverse::parent_id(schema, gid));
                }
                let categories = search::strings(&s.clean, "categories");
                if !categories.is_empty() {
                    filters.push(index::search::categories(schema, &categories));
                }
                let near = index::reverse::nearby(searcher, schema, lat, lon, radius, &layers, &sources, &filters, query_size).unwrap_or_default();
                near.into_iter().map(|(d, a)| (d, schema, searcher, a)).collect::<Vec<_>>()
            });
            let mut found: Vec<_> = found.into_iter().flatten().collect();
            found.sort_by(|a, b| a.0.total_cmp(&b.0));
            hits = search::first(&found, query_size);
        }
        let mut places: Vec<Value> = hits.into_iter().map(|h| h.1).collect();
        let hits_len = places.len();
        // `coarseReverseShouldExecute`: no Place, and not only non-coarse layers.
        let asked = strings("layers").unwrap_or_default();
        let only_non_coarse = !asked.is_empty() && asked.iter().all(not_coarse);
        if places.is_empty() && !only_non_coarse && !nearby {
            if s.clean.contains_key("boundary.circle.radius") {
                warnings.push("boundary.circle.radius is not applicable for coarse reverse".into());
            }
            places.extend(coarse_reverse(&data.areas, lat, lon, &asked));
        }
        // An area of the coarse reverse contains the point: its distance is 0, not the distance to its centroid
        // (pelias/api#1696).
        let coarse = hits_len;
        let lang = lang_of(&s.clean);
        let kept = dedupe::dedupe(&places, Some(&lang.iso6393), size);
        data.areas.names_ahead(kept.iter().map(|i| &places[*i]));
        for i in kept {
            let mut p = places[i].clone();
            let distance = if i >= coarse {
                0.0
            } else {
                geolib_distance(lat, lon, p["center"][1].as_f64().unwrap_or(0.0), p["center"][0].as_f64().unwrap_or(0.0)) / 1000.0
            };
            index::place::change_language(&mut p, &data.areas, &lang);
            let mut feature = feature(&p, &s.clean);
            feature["properties"]["distance"] = index::place::js_numbers(&json!(distance));
            feature["properties"]["confidence"] = index::place::js_numbers(&json!(confidence(distance)));
            features.push(feature);
        }
    }
    envelope(headers, s.clean, warnings, s.errors, features)
}

/// D157: the Places near a route, with the time that each one adds.
#[cfg(feature = "routing")]
use routing::along;

#[cfg(not(feature = "routing"))]
async fn along() -> impl IntoResponse {
    (StatusCode::NOT_IMPLEMENTED, Json(json!({ "error": "this binary does not have the Router" })))
}

/// The request language that the sanitizers put in `clean.lang`.
pub(crate) fn lang_of(clean: &Map<String, Value>) -> index::place::Lang {
    let l = |k: &str| clean.get("lang").and_then(|v| v[k].as_str()).unwrap_or("").to_owned();
    index::place::Lang { name: l("name"), iso6391: l("iso6391"), iso6393: l("iso6393"), via: l("via") }
}

/// The `/v1/autocomplete` chain of `routes/v1.js`, with the query of `query/autocomplete.js`, simplified:
/// the complete words must be a phrase of the name, and the last word must match the start of a word of the
/// name (edge n-gram) or of an Admin area, with a constant score, and `focus_point_distance_filter`. No Parser yet.
async fn autocomplete(Extension(data): Extension<Arc<Data>>, headers: HeaderMap, uri: Uri) -> impl IntoResponse {
    autocomplete_chain(&data, &headers, &http::query(&uri))
}

fn autocomplete_chain(data: &Data, headers: &HeaderMap, q: &[(String, String)]) -> Reply {
    let s = sanitize::autocomplete(q, accept_language(headers), &data.types, &data.defaults());
    let mut features = Vec::new();
    if s.errors.is_empty() {
        // `_text_pelias_parser`, then `_tokenizer`: the complete words and the last word, which can be a prefix.
        let text = s.clean.get("text").and_then(Value::as_str).unwrap_or("").to_owned();
        let t = s.clean.get("parsed_text").and_then(Value::as_object).cloned().unwrap_or_default();
        let (complete, incomplete) = autocomplete_tokens(&s.clean, &text, &t);
        let admin = t.get("admin").and_then(Value::as_str).unwrap_or("").to_owned();
        let street = t.contains_key("street");
        // D81: an area with an OSM name that starts with the text is as an area with this name in the Index.
        let words = [complete.as_slice(), &incomplete].concat().join(" ");
        let osm = if street { Vec::new() } else { data.areas.osm_names(&words, !incomplete.is_empty()) };
        let mut geo = search::geo(&s.clean, 15.0, 3.0, 50.0);
        // `focus_point_distance_filter`: a short text finds an address or a street only near the focus point.
        const KM: [f64; 8] = [100.0, 200.0, 400.0, 600.0, 900.0, 1200.0, 1600.0, 2000.0];
        let chars = text.chars().count();
        if (1..=8).contains(&chars) {
            geo.near_focus_km = Some(KM[chars - 1]);
        }
        // The views add the fields of the request language (`toMultiFields`), when the Index has them.
        let lang = lang_of(&s.clean).iso6391;
        let find = |complete: &[String], admin: &str, geo: &index::search::Geo| {
            search::places(data, &s.clean, geo, |schema| {
                use analysis::Analyzer;
                use index::search as iq;
                use index::tantivy::query::{ConstScoreQuery, DisjunctionMaxQuery, Query};
                let constant = |q: Option<Box<dyn Query>>| q.map(|q| Box::new(ConstScoreQuery::new(q, 1.0)) as Box<dyn Query>);
                let langs: Vec<&str> = std::iter::once("default")
                    .chain((!lang.is_empty() && schema.get_field(&format!("name_{lang}")).is_ok()).then_some(lang.as_str()))
                    .collect();
                let names = |prefix: &str| -> Vec<String> { langs.iter().map(|l| format!("{prefix}_{l}")).collect() };
                let ngram_fields = |w: &str| -> Vec<Box<dyn Query>> {
                    let mut v: Vec<Box<dyn Query>> =
                        index::PLACETYPES.iter().filter_map(|pt| iq::match_all(schema, &format!("parent_{pt}_ngram"), Analyzer::Admin, w, 1.0)).collect();
                    v.extend(names("name").iter().filter_map(|f| iq::match_all(schema, f, Analyzer::Admin, w, 1.5)));
                    // `peliasAdmin` cuts "1st" or "1aa" into two words, and the name has one word: "AB10 1ST" found no
                    // postcode (pelias/api#1589). The analyzer of the name also matches.
                    if w.chars().any(|c| c.is_ascii_digit()) {
                        v.extend(names("name").iter().filter_map(|f| iq::match_all(schema, f, Analyzer::Query, w, 1.5)));
                    }
                    v
                };
                let gids: Vec<String> = osm.iter().map(|a| a.gid.clone()).collect();
                let known = || constant(iq::terms(schema, "gid", &gids));
                let population = |a: &osm_names::Area| {
                    Some(Box::new(ConstScoreQuery::new(iq::terms(schema, "gid", std::slice::from_ref(&a.gid))?, geo.population_weight * a.missing_score()))
                        as Box<dyn Query>)
                };
                let mut scoring = Vec::new();
                // `phrase_first_tokens_only`: `multi_match` of type `phrase`, the best of the fields.
                if !complete.is_empty() {
                    let mut v: Vec<Box<dyn Query>> =
                        names("phrase").iter().filter_map(|f| iq::phrase(schema, f, Analyzer::Query, &complete.join(" "), 3, 1.0)).collect();
                    v.extend(known());
                    scoring.push((!v.is_empty()).then(|| Box::new(DisjunctionMaxQuery::new(v)) as Box<dyn Query>));
                }
                // `ngrams_last_token_only_multi`: the name only with a street, no complete word or only numbers.
                if !incomplete.is_empty() {
                    let last = incomplete.join(" ");
                    let name_only = street || complete.is_empty() || complete.iter().all(|w| w.chars().all(|c| c.is_ascii_digit()));
                    scoring.push(if name_only {
                        constant(iq::any(names("name").iter().filter_map(|f| iq::match_all(schema, f, Analyzer::Query, &last, 100.0)).chain(known()).collect()))
                    } else {
                        constant(iq::any(ngram_fields(&last).into_iter().chain(known()).collect()))
                    });
                }
                // The index keeps "1ST" as "1", so each postcode "AB10 1…" matches the prefix: the whole text as a phrase
                // gives the exact one first (pelias/api#1589).
                let mut exact: Vec<Box<dyn Query>> = Vec::new();
                if !complete.is_empty() && incomplete.iter().any(|w| w.chars().any(|c| c.is_ascii_digit())) {
                    let all = format!("{} {}", complete.join(" "), incomplete.join(" "));
                    let v: Vec<Box<dyn Query>> = names("phrase").iter().filter_map(|f| iq::phrase(schema, f, Analyzer::Query, &all, 0, 1.0)).collect();
                    if !v.is_empty() {
                        exact.push(Box::new(DisjunctionMaxQuery::new(v)));
                    }
                }
                // `admin_multi_match_first` and `admin_multi_match_last` on the `admin` text of the Parser.
                // D64: the Parser gives the admin text "-" for "Presles-". A word with no token cannot match.
                let words: Vec<&str> = admin.split_whitespace().filter(|w| !iq::tokens(Analyzer::Admin, w).is_empty()).collect();
                // The language field has the kind of the default field: `phrase.<lang>` in the first view, not `name.<lang>`
                // as in Pelias (pelias/api#1497).
                let fields = |suffix: &str, kind: &str| -> Vec<(String, f32)> {
                    let name = names(kind).into_iter().map(|f| (f, 1.5));
                    index::PLACETYPES.iter().map(|pt| (format!("parent_{pt}{suffix}"), 1.0)).chain(name).collect()
                };
                if words.len() >= 2 {
                    scoring.push(search::cross_fields(schema, &fields("", "phrase"), Analyzer::Admin, &words[..words.len() - 1].join(" ")));
                }
                if let Some(last) = words.last() {
                    scoring.push(search::cross_fields(schema, &fields("_ngram", "name"), Analyzer::Admin, last));
                }
                search::query(scoring, osm.iter().filter_map(population).chain(exact).collect(), search::filters(data, schema, &s.clean))
            })
        };
        let mut places = find(&complete, &admin, &geo);
        // D65: as D59, an address can have no commune. Search around the communes whose name starts with the admin text.
        if places.is_empty() && !admin.is_empty() && geo.circle.is_none() && geo.rect.is_none() {
            let mut communes = areas::read_or_fail(data.placeholder.communes_starting_with(&admin));
            communes.truncate(COMMUNES);
            let near = search::read_all(&communes, |&(lat, lon)| {
                find(
                    &complete,
                    "",
                    &index::search::Geo { circle: Some((lat, lon, fallback::NEAR_KM)), focus: Some((lat, lon, 15.0)), near_focus_km: None, ..geo.clone() },
                )
            });
            places.extend(near.into_iter().flatten());
            places.sort_by(|a, b| b.0.total_cmp(&a.0));
            // As D59: the commune has the street, not the number. The same address in the next commune is a wrong answer.
            let number = complete.first().is_some_and(|w| w.starts_with(|c: char| c.is_ascii_digit()));
            let street = if number && complete.len() > 1 { find(&complete[1..], &admin, &geo) } else { Vec::new() };
            if !street.is_empty() {
                places.retain(|(_, p)| fallback::no_commune(p));
                // "Dorpsstraat 88, Glabb": the street of Glabbeek, not the house 88 of a street in another commune.
                if places.is_empty() {
                    places = street;
                }
            }
        }
        // D73, D75: an address with no spaces, or with no street. The Parser cannot find it.
        let compact = compact::addresses(data, &s.clean, &text, &geo, true)
            .or_else(|| postcode::addresses(data, &s.clean, &text, &geo, true))
            .map(|(h, _)| h)
            .filter(|h| !h.is_empty());
        let exact = compact.is_some();
        places = compact.unwrap_or(places);
        venue::minor_last(&mut places, t.get("subject").and_then(Value::as_str).unwrap_or(&text));
        let known =
            !exact && (venue::station_first(data, &s.clean, &text, &geo, &mut places) || venue::full_name_first(data, &s.clean, &text, &geo, &mut places));
        search::accents_first(&text, &mut places);
        search::city_first(&text, &mut places);
        let mut places: Vec<Value> = places.into_iter().map(|p| p.1).collect();
        // The Rescue Index does not know the OSM names: it would put a Place with the WOF name first.
        let osm_first = places.first().and_then(|p| p["gid"].as_str()).is_some_and(|g| osm.iter().any(|a| a.gid == g));
        if !exact && !osm_first && !known {
            rescue::first(data, &s.clean, &text, true, false, &mut places);
        }
        interpolation::first(data, &s.clean, &t, &mut places);
        features = search::features(data, &s.clean, &places, |i, f| {
            if interpolation::is_estimate(&places[i]) {
                interpolation::mark(f);
            }
        });
    }
    envelope(headers, s.clean, s.warnings, s.errors, features)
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
    let mut tokens: Vec<String> =
        words.split(|c: char| c.is_whitespace() || matches!(c, ',' | '\\' | '/')).filter(|w| !w.is_empty()).map(String::from).collect();
    if consumed || tokens.is_empty() {
        return (tokens, Vec::new());
    }
    let last = tokens.pop().unwrap_or_default();
    (tokens, vec![last])
}

/// The `/v1/search` chain of `routes/v1.js`: libpostal, Placeholder (simplified), `address_search_using_ids`, the
/// Fallback query, then the Parser and the `search_pelias_parser` query.
async fn search_route(Extension(data): Extension<Arc<Data>>, headers: HeaderMap, uri: Uri) -> impl IntoResponse {
    search_chain(&data, &headers, &http::query(&uri))
}

/// D123: with a limit of the Cache, the first searches read the parts of the Index that each search uses. For the world
/// this takes one minute or more, so the server does them before it is ready. "marseile" reads the Rescue Indexes.
const FIRST: [&str; 4] = ["10 rue de rivoli paris", "tokyo station", "marseile", "main street springfield"];
const FIRST_TIME: std::time::Duration = std::time::Duration::from_secs(180);

impl Data {
    /// A search that fails or is too long changes nothing: the next requests do its reads.
    fn first_searches(&self) {
        let start = std::time::Instant::now();
        for text in FIRST {
            let query = [("text".to_owned(), text.to_owned())];
            for chain in [search_chain, autocomplete_chain] {
                let Some(left) = FIRST_TIME.checked_sub(start.elapsed()) else { break };
                storage::set_deadline(Some(std::time::Instant::now() + left));
                _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| chain(self, &HeaderMap::new(), &query)));
                storage::touch::release();
            }
            eprintln!("first search \"{text}\": {:.1} s", start.elapsed().as_secs_f32());
        }
        storage::take_failure();
        if let Some(left) = FIRST_TIME.checked_sub(start.elapsed()) {
            storage::set_deadline(Some(std::time::Instant::now() + left));
            _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| venue::cities(self)));
            storage::touch::release();
        }
        storage::set_deadline(None);
        storage::take_failure();
        eprintln!("the first searches took {:.1} s", start.elapsed().as_secs_f32());
    }
}

fn search_chain(data: &Data, headers: &HeaderMap, q: &[(String, String)]) -> Reply {
    let first = search_text(data, headers, q);
    let text = first.1.0["geocoding"]["query"]["text"].as_str().unwrap_or("").to_owned();
    let full = delivery::full_street(&text);
    // The search reads "17 r. Kremerich" as a typing error, and "17 Cité Kremerich" is then as good as the street.
    if (is_late() && first.1.0["features"][0].is_object()) || (full.is_none() && delivery::is_found(&text, &first.1.0["features"][0])) {
        return first;
    }
    // "r." is also "rua": the text with no full word comes second.
    let full = full.map(|t| delivery::shorter(&t).unwrap_or((t, false)));
    for (short, named) in full.into_iter().chain(delivery::shorter(&text)) {
        let q: Vec<_> = q.iter().map(|(k, v)| (k.clone(), if k == "text" { short.clone() } else { v.clone() })).collect();
        let mut second = search_text(data, headers, &q);
        if second.1.0["features"][0]["properties"]["layer"] == "address" && delivery::is_found(&short, &second.1.0["features"][0]) {
            delivery::answer(&mut second.1.0, &text, named);
            return second;
        }
        if delivery::is_found(&text, &first.1.0["features"][0]) {
            break;
        }
    }
    first
}

fn search_text(data: &Data, headers: &HeaderMap, q: &[(String, String)]) -> Reply {
    let mut s = sanitize::search(q, accept_language(headers), &data.types, &data.defaults());
    let mut features = Vec::new();
    if s.errors.is_empty() {
        let text = s.clean.get("text").and_then(Value::as_str).unwrap_or("").to_owned();
        // `libpostalShouldExecute`: libpostal first, except for a request on WOF only.
        let wof_only = search::strings(&s.clean, "sources") == ["whosonfirst"];
        let mut libpostal_text = if wof_only { None } else { search::libpostal(&text) };
        // D71: libpostal does not know all the towns. It reads "Λεωνίδιο" as the name of a venue.
        let unknown = libpostal_text.as_ref().is_none_or(|t| t.keys().all(|k| k == "query"));
        if !wof_only && unknown && data.placeholder.is_name(&text) {
            libpostal_text = Some([("city".to_owned(), json!(text.to_lowercase()))].into_iter().collect());
        }
        // D73: "新潟県胎内市" is two names.
        let areas = if wof_only { None } else { compact::areas(data, &text) };
        let geo = search::geo(&s.clean, 3.0, 2.0, 50.0);
        let compact = if areas.as_ref().is_some_and(|a| a.complete) { None } else { compact::addresses(data, &s.clean, &text, &geo, false) }
            .or_else(|| postcode::addresses(data, &s.clean, &text, &geo, false));
        let exact = compact.is_some();
        // The area of a town that we do not know, not the venues that have its number.
        let areas = areas.filter(|_| !exact);
        if areas.is_some() {
            libpostal_text = Some([("city".to_owned(), json!(text))].into_iter().collect());
        }
        // Placeholder for Admin areas only, else `address_search_using_ids`, then the Fallback query.
        let hits = match &libpostal_text {
            _ if fallback::geodisambiguation(&s.clean, libpostal_text.as_ref()) => {
                Some(fallback::placeholder_places(data, &s.clean, areas.as_ref().map_or(&text, |a| &a.names)))
            }
            Some(t) if fallback::applies(t) => {
                let geo = index::search::Geo { combine: index::search::Combine::FocusProduct, ..geo.clone() };
                fallback::with_ids_applies(t)
                    .then(|| fallback::with_ids(data, &s.clean, t, &geo))
                    .flatten()
                    .or_else(|| fallback::places(data, &s.clean, t, &geo))
            }
            _ => None,
        }
        .filter(|h| !h.is_empty());
        // The street of the text has another name in the answer.
        let mut other_name = false;
        let (hits, parsed_text) = match hits {
            _ if exact => {
                s.clean.insert("parser".into(), json!("libpostal"));
                compact.unwrap_or_default()
            }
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
                let hits = search::places(data, &s.clean, &geo, |schema| pelias_parser::query(data, schema, &s.clean, &t, &text));
                let complete = hits.first().is_some_and(|(_, p)| search::words_found(&text, p) >= 1.0);
                let address = if complete { None } else { fallback::number_and_street(data, &s.clean, &t, &geo) };
                other_name = address.is_some();
                (address.unwrap_or(hits), t)
            }
        };
        let mut hits = hits;
        // Admin areas only, read by libpostal: "Paris" is the commune, not a venue with this name.
        let areas_only = s.clean["parser"] == "libpostal" && fallback::geodisambiguation(&s.clean, Some(&parsed_text));
        let known = if exact {
            false
        } else if !areas_only {
            venue::first(data, &s.clean, &text, parsed_text.contains_key("housenumber"), &geo, &mut hits)
        } else {
            // D172: "BIL, Luxembourg" is not the country, which does not have the word "BIL".
            venue::in_area(data, &s.clean, &text, &geo, &mut hits);
            // "New York City" is another name of the area "New York".
            (!data.placeholder.is_name(&text) || venue::is_small(&text, &hits))
                && (venue::station_first(data, &s.clean, &text, &geo, &mut hits) || venue::famous(data, &s.clean, &text, &geo, &mut hits))
        };
        if !exact && !known {
            venue::large_city_first(data, &s.clean, &text, &geo, &mut hits);
        }
        if sorting::admin_only(&hits) {
            sorting::sort(&mut hits, &s.clean);
        }
        search::accents_first(&text, &mut hits);
        search::city_first(&text, &mut hits);
        let mut places: Vec<Value> = hits.into_iter().map(|h| h.1).collect();
        let admin_only = fallback::geodisambiguation(&s.clean, Some(&parsed_text));
        // "Namur, 5000": the commune is the answer, though it does not have the word "5000" (pelias/pelias#897).
        let area_found = fallback::admin_and_postcode(&parsed_text)
            && places.first().is_some_and(|p| !matches!(dedupe::kind(dedupe::layer(p)), "venue" | "address" | "street"));
        let (rescued, typos) = if exact || known || area_found { (0, false) } else { rescue::first(data, &s.clean, &text, false, admin_only, &mut places) };
        interpolation::first(data, &s.clean, &parsed_text, &mut places);
        features = search::features(data, &s.clean, &places, |i, f| {
            let estimate = interpolation::is_estimate(&places[i]);
            let layer = if estimate { "street" } else { f["properties"]["layer"].as_str().unwrap_or("") };
            let (c, match_type) = search::fallback_confidence(Some(&parsed_text), layer);
            let (c, match_type) = if search::other_street(&parsed_text, &f["properties"]) { (0.8, "fallback") } else { (c, match_type) };
            // D154: only the query of the Parser lets words of the text miss.
            let (c, match_type) = if other_name { (0.8, "fallback") } else { (c, match_type) };
            let found = if s.clean["parser"] == "pelias" && !other_name { search::words_found(&text, &places[i]) } else { 1.0 };
            let (c, match_type) = if found < 1.0 { (c.min(found), "fallback") } else { (c, match_type) };
            f["properties"]["confidence"] = index::place::js_numbers(&json!(c));
            f["properties"]["match_type"] = json!(match_type);
            if typos && i < rescued {
                rescue::with_typos(f);
            }
            if estimate {
                interpolation::mark(f);
            }
        });
        s.clean.insert("parsed_text".into(), Value::Object(parsed_text));
    }
    envelope(headers, s.clean, s.warnings, s.errors, features)
}

/// `s` without the first `part`, in any case. A letter can have another length in lower case: "İ" has 2 bytes, then 3.
fn without(s: &str, part: &str) -> String {
    let part = part.to_lowercase();
    let lower = |c: char| c.to_lowercase();
    for (i, _) in s.char_indices() {
        let mut rest = s[i..].chars();
        let mut letters = rest.by_ref().flat_map(lower);
        if part.chars().all(|p| letters.next() == Some(p)) {
            drop(letters);
            return format!("{}{}", &s[..i], rest.as_str()).trim().to_owned();
        }
    }
    s.trim().to_owned()
}

/// `controller/structured_libpostal.js`: libpostal finds the house number (or a `postcode`) and the unit in
/// `address`; the street is the rest. Without the model, `search::housenumber`.
fn structured_libpostal(address: &str, t: &mut Map<String, Value>) {
    let parse = postal::parse(address).unwrap_or_else(|| search::housenumber(address).map(|h| ("house_number".to_owned(), h)).into_iter().collect());
    let find = |l: &str| parse.iter().find(|(k, _)| k == l).map(|(_, v)| v.clone());
    let mut street = address.to_owned();
    if let Some(h) = find("house_number").or_else(|| find("postcode")) {
        street = without(&street, &h);
        t.insert("housenumber".into(), json!(h));
        if let Some(u) = find("unit") {
            street = without(&street, &u);
            t.insert("unit".into(), json!(u));
        }
    }
    t.insert("street".into(), json!(street));
}

/// The `/v1/search/structured` chain, simplified as `/v1/search`.
async fn structured(Extension(data): Extension<Arc<Data>>, headers: HeaderMap, uri: Uri) -> impl IntoResponse {
    structured_chain(&data, &headers, &http::query(&uri))
}

fn structured_chain(data: &Data, headers: &HeaderMap, q: &[(String, String)]) -> Reply {
    let mut s = sanitize::structured(q, accept_language(headers), &data.types, &data.defaults());
    let mut features = Vec::new();
    if s.errors.is_empty() {
        let mut t = s.clean.get("parsed_text").and_then(Value::as_object).cloned().unwrap_or_default();
        if let Some(address) = t.remove("address").and_then(|v| v.as_str().map(String::from)) {
            structured_libpostal(&address, &mut t);
        }
        let geo = index::search::Geo { combine: index::search::Combine::AvgProduct, ..search::geo(&s.clean, 3.0, 2.0, 50.0) };
        let hits = fallback::structured_places(data, &s.clean, &t, &geo);
        let mut hits = hits;
        if sorting::admin_only(&hits) {
            sorting::sort(&mut hits, &s.clean);
        }
        let mut places: Vec<Value> = hits.into_iter().map(|h| h.1).collect();
        // Not for Admin areas only: the Rescue Index can give a street with the name of the city.
        let (rescued, typos) = if t.contains_key("query") || t.contains_key("street") {
            let mut clean = s.clean.clone();
            if let Some(code) = t.get("country").and_then(Value::as_str).filter(|c| c.len() == 3 && !clean.contains_key("boundary.country")) {
                clean.insert("boundary.country".into(), json!([code]));
            }
            rescue::first(data, &clean, &rescue::structured_text(&t), false, !t.contains_key("query"), &mut places)
        } else {
            (0, false)
        };
        interpolation::first(data, &s.clean, &t, &mut places);
        features = search::features(data, &s.clean, &places, |i, f| {
            let estimate = interpolation::is_estimate(&places[i]);
            let layer = if estimate { "street" } else { f["properties"]["layer"].as_str().unwrap_or("") };
            let (c, match_type) = search::fallback_confidence(Some(&t), layer);
            f["properties"]["confidence"] = index::place::js_numbers(&json!(c));
            f["properties"]["match_type"] = json!(match_type);
            if typos && i < rescued {
                rescue::with_typos(f);
            }
            if estimate {
                interpolation::mark(f);
            }
        });
        s.clean.insert("parsed_text".into(), Value::Object(t));
    }
    envelope(headers, s.clean, s.warnings, s.errors, features)
}

/// `controller/coarse_reverse.js` with the lookup of `pelias/pip-service`: one WOF Place for the most granular
/// asked layer that contains the point.
fn coarse_reverse(areas: &areas::Areas, lat: f64, lon: f64, asked: &[String]) -> Option<Value> {
    const GRANULARITIES: [&str; 14] = [
        "neighbourhood",
        "borough",
        "locality",
        "localadmin",
        "county",
        "macrocounty",
        "region",
        "macroregion",
        "dependency",
        "country",
        "empire",
        "continent",
        "ocean",
        "marinearea",
    ];
    let coarse: Vec<&str> = asked.iter().map(String::as_str).filter(|l| !matches!(*l, "venue" | "address" | "street")).collect();
    let effective: Vec<&str> = if coarse.is_empty() { GRANULARITIES.to_vec() } else { coarse };
    // The PIP service searches the asked layers, or all its layers when the request has none.
    let search: Vec<&str> = if asked.is_empty() { admin::LAYERS.to_vec() } else { asked.iter().map(String::as_str).collect() };
    // `_.dropWhile`: the first asked granularity and the coarser ones.
    let start = GRANULARITIES.iter().position(|g| effective.contains(g))?;
    let applicable = &GRANULARITIES[start..];
    let mut results: Vec<admin::AdminArea> = Vec::new();
    for area in areas.lookup(lon, lat, &search) {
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
    fn the_credits_are_text() {
        let page = super::attribution_page("- `be/a`: <b>A & B</b>");
        assert!(page.contains("- `be/a`: &lt;b&gt;A &amp; B&lt;/b&gt;") && !page.contains("{credits}"));
    }

    #[test]
    fn the_url_of_the_credits_is_a_route() {
        let mut h = axum::http::HeaderMap::new();
        h.insert("host", "map.test".parse().unwrap());
        h.insert("x-forwarded-proto", "https".parse().unwrap());
        let body = super::envelope(&h, Default::default(), vec![], vec![], vec![]).1.0;
        assert_eq!(body["geocoding"]["attribution"], "https://map.test/pelias/attribution");
    }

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
    fn a_late_search_keeps_its_answer() {
        let after = |elapsed: u64| {
            storage::set_deadline(Some(std::time::Instant::now() + LONGEST - std::time::Duration::from_secs(elapsed)));
            let late = is_late();
            storage::set_deadline(None);
            late
        };
        assert!(!after(0) && !after(9) && after(11) && after(40));
        assert!(!is_late());
    }

    #[tokio::test]
    async fn too_many_requests_and_panics() {
        let sem = |n| Arc::new(tokio::sync::Semaphore::new(n));
        let (client, all) = (sem(1), sem(1));
        let slots = || [client.clone(), all.clone()];
        let queue = [20, 200].map(std::time::Duration::from_millis);
        let ok = || async { StatusCode::OK.into_response() };
        let held = client.clone().acquire_owned().await;
        assert_eq!(execute(slots(), queue, ok()).await.status(), StatusCode::SERVICE_UNAVAILABLE);
        // D85: the requests of one client do not stop another client.
        assert_eq!(execute([sem(1), all.clone()], queue, ok()).await.status(), StatusCode::OK);
        drop(held);
        assert_eq!(execute(slots(), queue, async { panic!("a test") }).await.status(), StatusCode::INTERNAL_SERVER_ERROR);
        // The panic gave its slot back.
        assert_eq!(execute(slots(), queue, ok()).await.status(), StatusCode::OK);
        // A read that does not end: the client has its answer.
        let slow = async {
            std::thread::sleep(std::time::Duration::from_millis(600));
            StatusCode::OK.into_response()
        };
        let start = std::time::Instant::now();
        assert_eq!(execute(slots(), queue, slow).await.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(start.elapsed().as_millis() < 500);
        // The work that continues holds its slot.
        assert_eq!(execute(slots(), queue, ok()).await.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[test]
    fn text_without_a_part() {
        assert_eq!(without("Rue X 16A", "16a"), "Rue X");
        assert_eq!(without("12 Rue", "13"), "12 Rue");
        // The lower case of "İ" is longer: the positions in the lower case are not the positions in the text.
        assert_eq!(without("İİİ 5", "5"), "İİİ");
        assert_eq!(without("5 İ🏠İ", "İ🏠İ"), "5");
    }

    #[test]
    fn openapi_lists_the_routes() {
        let spec: Value = serde_json::from_str(OPENAPI).unwrap();
        let mut paths: Vec<&str> = spec["paths"].as_object().unwrap().keys().map(String::as_str).collect();
        let mut routes: Vec<&str> = ROUTES.iter().chain(&compat::ROUTES).chain(&internal::ROUTES).copied().collect();
        paths.sort();
        routes.sort();
        assert_eq!(paths, routes);
    }
}
