//! The Router: the Valhalla API from the Tile extract of an Artifact (`docs/architecture/routing.md`).

use std::collections::BTreeSet;
use std::error::Error;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

use axum::body::Bytes;
use axum::extract::Extension;
use axum::http::{Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};
use storage::Artifact;
use tower_http::cors::{Any, CorsLayer};
use valhalla::proto::{Options, options::Action};
use valhalla::{Actor, Config, ConfigBuilder};

mod along;
mod graphhopper;
mod isochrone;
mod multimodal;
mod optimization;
mod ors;

pub(crate) use along::along;

use crate::live::{Live, Service, parallel};
use crate::tile_cache::TileCache;
use crate::{count, http, metrics};

type Call = fn(&mut Actor, &Options) -> Result<valhalla::Response, valhalla::Error>;

/// The routes, in the order of the error 106 of Valhalla.
const ACTIONS: [(&str, Action, Call); 11] = [
    ("locate", Action::Locate, Actor::locate),
    ("route", Action::Route, Actor::route),
    ("sources_to_targets", Action::SourcesToTargets, Actor::matrix),
    ("optimized_route", Action::OptimizedRoute, Actor::optimized_route),
    ("isochrone", Action::Isochrone, Actor::isochrone),
    ("trace_route", Action::TraceRoute, Actor::trace_route),
    ("trace_attributes", Action::TraceAttributes, Actor::trace_attributes),
    ("transit_available", Action::TransitAvailable, Actor::transit_available),
    ("expansion", Action::Expansion, Actor::expansion),
    ("centroid", Action::Centroid, Actor::centroid),
    ("status", Action::Status, Actor::status),
];

/// `src/exceptions.cc` of Valhalla: code, HTTP status, OSRM response, start of the message. The crate gives only the message.
const ERRORS: &str = include_str!("routing_errors.tsv");

/// The entry with the Tile extract.
pub(crate) const TILES: &str = "tiles/tiles.tar";

/// The Tile extract in service.
pub(crate) struct Routing {
    tiles: PathBuf,
    /// An Actor answers one request at a time, and it uses one core and some 100 MB. So there is one Actor per core: the
    /// free ones, and the number of those that can still open.
    actors: Mutex<(Vec<Actor>, usize)>,
    free: Condvar,
    /// With a limit of the Cache. After the Actors: they read its file.
    cache: Option<TileCache>,
    /// They hold the locks of the local folders: a new Actor opens the Tile extract again.
    artifacts: Vec<Arc<Artifact>>,
    week: String,
}

impl Service for Routing {
    const NAME: &str = "Router";
    const ENTRIES: &[&str] = &[TILES];

    fn load(artifacts: &[Arc<Artifact>]) -> Result<Routing, Box<dyn Error + Send + Sync>> {
        let mut cache = None;
        let tiles = match artifacts {
            zones if storage::is_limited() => cache.insert(zones_on_demand(zones)?).path().to_owned(),
            // One Zone also has edges that go to the others.
            [one] if !one.manifest.entries.contains_key("joints.bin") => one.folder("tiles")?.join("tiles.tar"),
            zones => join_zones(zones)?,
        };
        let weeks: BTreeSet<&str> = artifacts.iter().map(|a| a.manifest.week.as_str()).collect();
        let week = weeks.into_iter().collect::<Vec<_>>().join(",");
        let actor = Actor::new(&config(&tiles))?;
        // D113: an Actor uses 10 to 130 MB during a long route.
        let cores = std::thread::available_parallelism().map_or(4, |n| n.get()).min(storage::in_memory(32 << 20)).max(1);
        Ok(Routing { tiles, actors: Mutex::new((vec![actor], cores - 1)), free: Condvar::new(), cache, artifacts: artifacts.to_vec(), week })
    }

    fn week(&self) -> Option<&str> {
        Some(&self.week)
    }
}

/// The defaults of Valhalla, except for the matrix: with them, it has no answer for some routes that `/route` finds.
fn config(tiles: &Path) -> Config {
    let mut config = ConfigBuilder::default();
    config.mjolnir.tile_extract = tiles.display().to_string();
    config.thor.costmatrix.allow_second_pass = true;
    if storage::is_limited() {
        // An Actor gives back its Tiles after each request: the Cache cannot remove a Tile in use.
        config.mjolnir.max_cache_size = 1;
    }
    // Else each Actor keeps the memory of its longest route: 1.3 GB for 16 cores (D107).
    config.thor.clear_reserved_memory = true;
    // Each side of a search stops at half of this distance, and then the other side stops too, before they meet.
    let limits = &mut config.service_limits;
    // `exclude_tolls` and the others. With `false`, Valhalla says that it ignores them, but it applies them.
    limits.allow_hard_exclusions = true;
    for distance in [
        &mut limits.auto.max_matrix_distance,
        &mut limits.bus.max_matrix_distance,
        &mut limits.taxi.max_matrix_distance,
        &mut limits.truck.max_matrix_distance,
        &mut limits.motorcycle.max_matrix_distance,
        &mut limits.motor_scooter.max_matrix_distance,
        &mut limits.bicycle.max_matrix_distance,
        &mut limits.pedestrian.max_matrix_distance,
    ] {
        *distance *= 2.0;
    }
    // The default is 5,000 km, and Beijing to Paris is 8,200 km. No two points of the Earth have more than 20,040 km between them.
    for distance in [&mut limits.auto.max_distance, &mut limits.bus.max_distance, &mut limits.taxi.max_distance, &mut limits.truck.max_distance] {
        *distance = 20_100_000.0;
    }
    // The 50 points of `/ors` and `/graphhopper`: the other modes have them, and these two have 20.
    (limits.auto.max_locations, limits.truck.max_locations) = (50, 50);
    config.build()
}

type Failure = Box<dyn Error + Send + Sync>;

/// The position and the Joints of each zone in the common file, its size, and a hash of the zones.
fn places(zones: &[Arc<Artifact>]) -> Result<(Vec<(u64, tiles::Joints)>, u64, u64), Failure> {
    let mut hash = std::hash::DefaultHasher::new();
    // The version of `tiles::join`: with another number, the server makes the file again.
    3u8.hash(&mut hash);
    let (mut parts, mut size) = (Vec::new(), tiles::START);
    let joints = parallel(zones, |zone| zone.manifest.entries.contains_key("joints.bin").then(|| zone.bytes("joints.bin")).transpose());
    for (zone, joints) in zones.iter().zip(joints) {
        let joints = match joints? {
            Some(joints) => postcard::from_bytes(&joints)?,
            None if zones.len() == 1 => tiles::Joints::default(),
            None => return Err(format!("the Artifact {} is not a zone: the Router reads one region, or several zones", zone.manifest.sha256).into()),
        };
        let tiles = zone.manifest.entries.get(TILES).ok_or("an Artifact with no Tiles")?;
        zone.manifest.sha256.hash(&mut hash);
        parts.push((size, joints));
        size += tiles.size;
    }
    Ok((parts, size, hash.finish()))
}

/// Deletes the files of other zones in `dir`, except the last complete one: it can be in service until the Swap.
fn delete_others(dir: &Path, name: &str, kind: &str) -> std::io::Result<()> {
    let mut old: Vec<_> = std::fs::read_dir(dir)?.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with(name)).map(|e| e.path()).collect();
    let modified = |path: &PathBuf| path.metadata().and_then(|m| m.modified()).ok();
    // A file of the other kind is from an earlier process, with another configuration.
    let of_kind = |p: &&PathBuf| p.extension().is_some_and(|e| e == "tar") && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(kind));
    let last = old.iter().filter(of_kind).max_by_key(|p| modified(p)).cloned();
    old.retain(|p| Some(p) != last.as_ref());
    old.iter().try_for_each(std::fs::remove_file)
}

/// The Tiles that come when a route needs them (D109).
fn zones_on_demand(zones: &[Arc<Artifact>]) -> Result<TileCache, Failure> {
    let (parts, size, hash) = places(zones)?;
    let dir = zones[0].cache().join(&zones[0].manifest.sha256).join("tiles");
    std::fs::create_dir_all(&dir)?;
    let name = format!("cached-{hash:016x}");
    delete_others(&dir, &name, "cached-")?;
    TileCache::open(&dir, &name, zones, parts, size)
}

/// The Tile extract of the zones (D96), in the folder of the first one. Each zone goes directly to its place in this file.
fn join_zones(zones: &[Arc<Artifact>]) -> Result<PathBuf, Failure> {
    let (parts, size, hash) = places(zones)?;
    let dir = zones[0].cache().join(&zones[0].manifest.sha256).join("tiles");
    std::fs::create_dir_all(&dir)?;
    let name = format!("joined-{hash:016x}");
    let out = dir.join(format!("{name}.tar"));
    if out.exists() {
        return Ok(out);
    }
    delete_others(&dir, &name, "joined-")?;
    let part = dir.join(format!("{name}.part"));
    let copies: Vec<_> = zones.iter().zip(parts.iter().map(|(at, _)| *at)).collect();
    parallel(&copies, |(zone, at)| zone.copy_to(TILES, &part, *at, size)).into_iter().collect::<Result<(), _>>()?;
    tiles::join(&parts, &part)?;
    std::fs::rename(&part, &out)?;
    for (at, _) in &parts {
        std::fs::remove_file(dir.join(format!("{name}.part.{at}.done")))?;
    }
    Ok(out)
}

/// The matrices that one request calculates at the same time: on half of the cores, and `size` bytes for each one fit in the
/// memory (D189).
fn matrix_threads(size: u64) -> usize {
    (std::thread::available_parallelism().map_or(2, |n| n.get()) / 2).min(storage::in_memory(size)).max(1)
}

/// The allocator keeps the memory of the Tiles that arrived and of the search: 100 MB after some routes (D120).
fn give_back_memory() {
    #[cfg(target_env = "gnu")]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        // SAFETY: the function of glibc has no condition, and any thread can call it.
        unsafe { malloc_trim(0) };
    }
}

/// Waits for an idle Actor, or for the right to make one (`Some(None)`). `None`: the time limit of the request is over.
fn take<T>(actors: &Mutex<(Vec<T>, usize)>, free: &Condvar, end: Option<Instant>) -> Option<Option<T>> {
    let mut actors = actors.lock().expect("actors lock");
    while actors.0.is_empty() && actors.1 == 0 {
        actors = match end {
            None => free.wait(actors).expect("actors lock"),
            Some(end) => {
                let left = end.checked_duration_since(Instant::now()).filter(|d| !d.is_zero())?;
                free.wait_timeout(actors, left).expect("actors lock").0
            }
        };
    }
    let idle = actors.0.pop();
    if idle.is_none() {
        actors.1 -= 1;
    }
    Some(idle)
}

impl Routing {
    pub(crate) fn execute(&self, call: Call, options: &Options) -> Result<valhalla::Response, valhalla::Error> {
        if let Some(cache) = &self.cache {
            cache.ahead(options);
        }
        // After the time limit, the client has its `503`: no calculation for nobody.
        let Some(idle) = take(&self.actors, &self.free, storage::deadline()) else { std::panic::resume_unwind(Box::new(storage::touch::ReadFailed)) };
        let actor = idle.map_or_else(|| Actor::new(&config(&self.tiles)), Ok);
        let (actor, response) = match actor {
            // The Actor cleans its state after an error too.
            Ok(mut actor) => {
                let response = call(&mut actor, options);
                (Some(actor), response)
            }
            Err(e) => (None, Err(e)),
        };
        let mut actors = self.actors.lock().expect("actors lock");
        match actor {
            Some(actor) => actors.0.push(actor),
            None => actors.1 += 1,
        }
        self.free.notify_one();
        drop(actors);
        if self.cache.is_some() {
            give_back_memory();
        }
        response
    }
}

impl Routing {
    /// One call of Valhalla with a JSON request and a JSON answer, for the APIs that translate to Valhalla. The error is
    /// the code of Valhalla (`routing_errors.tsv`) and its message.
    pub(crate) fn json(&self, action: Action, call: Call, request: &Value) -> Result<Value, (u32, String)> {
        let failure = |e: valhalla::Error| {
            let message = e.to_string();
            (lookup(&message).0, message)
        };
        let api = Actor::parse_json_api(&request.to_string(), action).map_err(failure)?;
        match self.execute(call, &api.options.unwrap_or_default()).map_err(failure)? {
            valhalla::Response::Json(text) => serde_json::from_str(&text).map_err(|e| (199, e.to_string())),
            _ => Err((199, "Valhalla gave no JSON".to_owned())),
        }
    }
}

/// The full API of Valhalla at the root.
pub(crate) fn router(live: Live<Routing>) -> Router {
    let mut routes = Router::new();
    for (name, action, call) in ACTIONS {
        type Timetables = Option<Live<crate::motis::Transit>>;
        let handler = move |Extension(data): Extension<Arc<Routing>>, Extension(transit): Extension<Timetables>, method: Method, uri: Uri, body: Bytes| async move {
            if method != Method::GET && method != Method::POST {
                return error("Try a POST or GET request instead", false);
            }
            // Without the Transit Service, Valhalla gives its own error.
            if let (Action::Route | Action::Isochrone, Some(transit)) = (action, transit) {
                let fields: Value = serde_json::from_str(&http::json_request(&uri, &body)).unwrap_or_default();
                if fields["costing"] == "multimodal" {
                    let Some(transit) = transit.get() else {
                        return (StatusCode::SERVICE_UNAVAILABLE, [(header::RETRY_AFTER, "1")], "the Transit Service loads its data").into_response();
                    };
                    let answer = if action == Action::Route { multimodal::route } else { isochrone::isochrone };
                    return match answer(&data, &transit, &fields) {
                        Ok(trip) => ([(header::CONTENT_TYPE, "application/json;charset=utf-8")], trip.to_string()).into_response(),
                        Err(message) => error(&message, fields["format"] == "osrm"),
                    };
                }
            }
            answer(&data, action, call, &uri, &body)
        };
        routes = routes.route(&format!("/{name}"), axum::routing::any(handler));
    }
    routes
        .route("/health/live", get(|| async { "ok" }))
        .route("/health/ready", get(|Extension(data): Extension<Arc<Routing>>| async move { Json(json!({ "status": "ready", "artifact": data.week() })) }))
        .route("/metrics", get(|| async { metrics(&[]) }))
        .route("/attribution", get(attribution))
        .nest("/vroom", optimization::routes())
        .nest("/ors", ors::routes())
        .nest("/graphhopper", graphhopper::routes())
        .fallback(not_found)
        .layer(axum::middleware::from_fn_with_state(live, count::<Routing>))
        // Before `count`: a slow client must not hold a slot.
        .layer(axum::middleware::from_fn(http::read_body))
        // A browser asks with `OPTIONS` before it sends JSON to another site.
        .layer(CorsLayer::new().allow_origin(Any).allow_methods(Any).allow_headers(Any))
}

async fn not_found() -> Response {
    let names = ACTIONS.map(|(name, ..)| format!("'/{name}'")).join(" ");
    error(&format!("Try any of: {names}"), false)
}

async fn attribution(Extension(data): Extension<Arc<Routing>>) -> Response {
    data.artifacts[0]
        .bytes("ATTRIBUTION.md")
        .map_or_else(|_| StatusCode::SERVICE_UNAVAILABLE.into_response(), |text| ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], text).into_response())
}

/// Valhalla has no limit for `/locate`, and its answer has all the edges near each place: some GB with a body of 4 MB.
const MAX_LOCATE: usize = 1000;

/// `/expansion` gives each road that a search reads. In Paris, a contour of 10 minutes is 3 MB, and one of 30 minutes is 100 MB (D191).
const MAX_EXPANSION_MINUTES: f32 = 10.0;
const MAX_EXPANSION_KM: f32 = 10.0;
const MAX_EXPANSION_PLACES: usize = 10;
/// The sum of the straight lines from each place to the next one.
const MAX_EXPANSION_METRES: f64 = 20_000.0;

/// The error of Valhalla for an expansion above the limits.
fn too_large(options: &Options) -> Option<String> {
    use valhalla::proto::{contour, lat_lng};
    for contour in &options.contours {
        if matches!(contour.has_time, Some(contour::HasTime::Time(t)) if t > MAX_EXPANSION_MINUTES) {
            return Some(format!("Exceeded max time: {MAX_EXPANSION_MINUTES}"));
        }
        if matches!(contour.has_distance, Some(contour::HasDistance::Distance(d)) if d > MAX_EXPANSION_KM) {
            return Some(format!("Exceeded max distance: {MAX_EXPANSION_KM}"));
        }
    }
    let places: Vec<_> = [&options.locations, &options.sources, &options.targets].into_iter().flatten().collect();
    if places.len() > MAX_EXPANSION_PLACES {
        return Some(format!("Exceeded max locations: {MAX_EXPANSION_PLACES}"));
    }
    let points: Vec<[f64; 2]> = places
        .iter()
        .filter_map(|p| match (p.ll?.has_lat?, p.ll?.has_lng?) {
            (lat_lng::HasLat::Lat(lat), lat_lng::HasLng::Lng(lon)) => Some([lat, lon]),
        })
        .collect();
    let metres: f64 = points.windows(2).map(|w| crate::line::distance(w[0], w[1])).sum();
    (metres > MAX_EXPANSION_METRES).then(|| format!("Path distance exceeds the max distance limit: {MAX_EXPANSION_METRES} meters"))
}

fn answer(data: &Routing, action: Action, call: Call, uri: &Uri, body: &[u8]) -> Response {
    let text = http::json_request(uri, body);
    let format = serde_json::from_str::<Value>(&text).ok().and_then(|v| Some(v.get("format")?.as_str()?.to_owned())).unwrap_or_default();
    if format == "pbf" {
        // shortcut: no Protobuf requests and responses; add them when a client needs them.
        return error("Failed to parse pbf request", false);
    }
    if action == Action::Locate && is_too_many(&text) {
        return error(&format!("Exceeded max locations: {MAX_LOCATE}"), false);
    }
    let (mut warnings, mut limit) = (Vec::new(), None);
    let response = Actor::parse_json_api(&text, action).and_then(|api| {
        warnings = api.info.unwrap_or_default().warnings.into_iter().map(|w| json!({ "code": w.code, "text": w.description })).collect();
        let options = api.options.unwrap_or_default();
        limit = if action == Action::Expansion { too_large(&options) } else { None };
        // `answer` gives the error of the limit, not this empty answer.
        if limit.is_some() { Ok(valhalla::Response::Json(String::new())) } else { data.execute(call, &options) }
    });
    if let Some(message) = limit {
        return error(&message, false);
    }
    match response {
        Ok(valhalla::Response::Json(mut json)) => {
            if !warnings.is_empty() {
                json = with_warnings(&json, &warnings);
            }
            ([(header::CONTENT_TYPE, "application/json;charset=utf-8")], json).into_response()
        }
        Ok(valhalla::Response::Other(gpx)) => {
            ([(header::CONTENT_TYPE, "application/gpx+xml;charset=utf-8"), (header::CONTENT_DISPOSITION, "attachment; filename=route.gpx")], gpx)
                .into_response()
        }
        Ok(valhalla::Response::Pbf(_)) => error("Failed to parse pbf request", false),
        Err(e) => error(&e.to_string(), format == "osrm"),
    }
}

fn is_too_many(text: &str) -> bool {
    serde_json::from_str::<Value>(text).is_ok_and(|v| v["locations"].as_array().is_some_and(|l| l.len() > MAX_LOCATE))
}

/// Adds the warnings of the parser where the serializers of Valhalla write them: the Actor does not give them.
fn with_warnings(json: &str, warnings: &[Value]) -> String {
    let Ok(mut response) = serde_json::from_str::<Value>(json) else { return json.to_owned() };
    let add = |object: &mut Value| {
        if let Some(object) = object.as_object_mut() {
            let list = object.entry("warnings").or_insert_with(|| json!([]));
            if let Some(list) = list.as_array_mut() {
                list.splice(0..0, warnings.iter().cloned());
            }
        }
    };
    if response.get("trip").is_some() {
        add(&mut response["trip"]);
        response.get_mut("alternates").and_then(Value::as_array_mut).into_iter().flatten().for_each(|a| add(&mut a["trip"]));
    } else {
        add(&mut response);
    }
    response.to_string()
}

/// The code, the HTTP status and the OSRM response of a message. Some messages are there two times: the first one is the
/// one of the request check.
fn lookup(message: &str) -> (u32, StatusCode, &'static str) {
    let mut found = (199, StatusCode::INTERNAL_SERVER_ERROR, r#"{"code":"InvalidUrl","message":"URL string is invalid."}"#);
    let mut length = 0;
    for line in ERRORS.lines() {
        let mut fields = line.splitn(4, '\t');
        let (Some(code), Some(status), Some(osrm), Some(start)) = (fields.next(), fields.next(), fields.next(), fields.next()) else { continue };
        if start.len() > length && message.starts_with(start) {
            length = start.len();
            found = (code.parse().unwrap_or(199), status.parse().unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), osrm);
        }
    }
    found
}

fn error(message: &str, osrm: bool) -> Response {
    let (code, status, osrm_body) = lookup(message);
    let message = if code == 199 { format!("Unknown: {message}") } else { message.to_owned() };
    let body = if osrm {
        osrm_body.to_owned()
    } else {
        json!({ "error_code": code, "error": message, "status_code": status.as_u16(), "status": status.canonical_reason() }).to_string()
    };
    (status, [(header::CONTENT_TYPE, "application/json;charset=utf-8")], body).into_response()
}

/// D159: the nearest road for a car, or `null`. A parking or a driveway is not a road, if there is another one.
pub(crate) fn road(data: &Routing, [lat, lon]: [f64; 2]) -> Result<Value, String> {
    let request = json!({ "locations": [{ "lat": lat, "lon": lon }], "costing": "auto", "verbose": true });
    match data.json(Action::Locate, Actor::locate, &request) {
        Ok(answer) => Ok(nearest_road(&answer[0]["edges"])),
        // 171: no road near the position.
        Err((171, _)) => Ok(Value::Null),
        Err((_, e)) => Err(format!("the Router gives an error: {e}")),
    }
}

/// D159: the IANA name of the time zone at the nearest road, or `null`. The Tiles have it (`valhalla_build_timezones`), and a
/// route with a date gives it for each position. The date has no effect on the name.
pub(crate) fn time_zone(data: &Routing, [lat, lon]: [f64; 2]) -> Result<Value, String> {
    let at = json!({ "lat": lat, "lon": lon });
    let request = json!({ "locations": [at, at], "costing": "auto", "directions_type": "none", "date_time": { "type": 1, "value": "2027-01-01T12:00" } });
    match data.json(Action::Route, Actor::route, &request) {
        Ok(answer) => Ok(answer["trip"]["locations"][0]["time_zone_name"].clone()),
        // 171: no road near the position. 442: no path, for example on a private road.
        Err((171 | 442, _)) => Ok(Value::Null),
        Err((_, e)) => Err(format!("the Router gives an error: {e}")),
    }
}

fn nearest_road(edges: &Value) -> Value {
    let class = |e: &Value| e["edge"]["classification"]["classification"].as_str().unwrap_or("").to_owned();
    let far = |e: &Value| e["distance"].as_f64().unwrap_or(f64::MAX);
    let edges = edges.as_array().into_iter().flatten();
    let Some(e) = edges.min_by(|a, b| (class(a) == "service_other").cmp(&(class(b) == "service_other")).then(far(a).total_cmp(&far(b)))) else {
        return Value::Null;
    };
    // No number or 0: OSM has no limit for this road. "unlimited": a road with no limit.
    let limit = match &e["edge_info"]["speed_limit"] {
        Value::String(_) => json!("none"),
        n if n.as_u64() == Some(0) => Value::Null,
        n => n.clone(),
    };
    json!({ "names": e["edge_info"]["names"], "class": class(e), "speed_limit": limit, "distance": far(e).round(), "way_id": e["edge_info"]["way_id"] })
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_wait_for_an_actor_has_an_end() {
        use std::time::{Duration, Instant};
        let (actors, free) = (std::sync::Mutex::new((vec!['a'], 1)), std::sync::Condvar::new());
        let take = |end| super::take(&actors, &free, end);
        assert_eq!((take(None), take(None)), (Some(Some('a')), Some(None)));
        assert_eq!(take(Some(Instant::now() + Duration::from_millis(20))), None);
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(50));
                actors.lock().unwrap().0.push('b');
                free.notify_one();
            });
            assert_eq!(super::take(&actors, &free, Some(Instant::now() + Duration::from_secs(10))), Some(Some('b')));
        });
    }

    #[test]
    fn a_road_and_not_a_parking() {
        let edge = |class: &str, distance: f64, limit: Value| json!({ "distance": distance, "edge_info": { "names": [class], "speed_limit": limit, "way_id": 1 }, "edge": { "classification": { "classification": class } } });
        let road = super::nearest_road(&json!([
            edge("service_other", 3.0, json!(0)),
            edge("primary", 40.0, json!(90)),
            edge("residential", 12.4, json!("unlimited"))
        ]));
        assert_eq!((&road["class"], &road["speed_limit"], &road["distance"]), (&json!("residential"), &json!("none"), &json!(12.0)));
        assert_eq!(super::nearest_road(&json!([edge("service_other", 3.0, json!(0))]))["speed_limit"], Value::Null);
        assert_eq!(super::nearest_road(&json!([])), Value::Null);
    }

    use super::*;
    use axum::extract::Request;

    #[test]
    fn the_places_of_locate_have_a_limit() {
        let ask = |n: usize| json!({ "locations": vec![json!({ "lat": 1, "lon": 2 }); n] }).to_string();
        assert_eq!((is_too_many(&ask(MAX_LOCATE)), is_too_many(&ask(MAX_LOCATE + 1)), is_too_many("[")), (false, true, false));
        assert_eq!(lookup("Exceeded max locations: 1000").0, 150);
    }

    #[test]
    fn an_expansion_has_a_limit() {
        let code = |request: Value| {
            let api = Actor::parse_json_api(&request.to_string(), Action::Expansion).unwrap();
            too_large(&api.options.unwrap()).map(|e| lookup(&e).0)
        };
        let at = |lat: f64| json!({ "lat": lat, "lon": 2.35 });
        let contour = |c: Value| code(json!({ "action": "isochrone", "costing": "auto", "locations": [at(48.85)], "contours": [c] }));
        assert_eq!((contour(json!({ "time": 10 })), contour(json!({ "time": 11 })), contour(json!({ "distance": 11 }))), (None, Some(151), Some(166)));
        let route = |places: Vec<Value>| code(json!({ "action": "route", "costing": "auto", "locations": places }));
        assert_eq!((route(vec![at(48.85), at(48.95)]), route(vec![at(48.85), at(49.85)]), route(vec![at(48.85); 11])), (None, Some(154), Some(150)));
        let matrix = json!({ "action": "sources_to_targets", "costing": "auto", "sources": [at(48.85)], "targets": [at(49.85)] });
        assert_eq!(code(matrix), Some(154));
    }

    #[test]
    fn errors_of_valhalla() {
        assert_eq!(ERRORS.lines().count(), 100);
        assert!(ERRORS.lines().all(|l| l.split('\t').count() == 4));
        assert_eq!(lookup("No path could be found for input").0, 442);
        // The longest start, then the first code.
        assert_eq!(lookup("Path distance exceeds the max distance limit: 200000 meters").0, 154);
        assert_eq!(lookup("Failed to parse location").0, 130);
        let (code, status, _) = lookup("std::bad_alloc");
        assert_eq!((code, status.as_u16()), (199, 500));
        assert_eq!(lookup("Try any of: '/route'").1, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_browser_can_send_json_from_another_site() {
        use tower::ServiceExt;
        let app = router(Live::empty());
        let ask = Request::options("/ors/v2/directions/driving-car").header("origin", "https://a.example").header("access-control-request-method", "POST");
        let res = app.oneshot(ask.header("access-control-request-headers", "content-type").body(axum::body::Body::empty()).unwrap()).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert!(["origin", "methods", "headers"].iter().all(|h| res.headers()[format!("access-control-allow-{h}")] == "*"));
    }

    #[test]
    fn warnings_of_the_parser() {
        let w = [json!({ "code": 204 })];
        assert_eq!(
            with_warnings(r#"{"trip":{},"alternates":[{"trip":{"warnings":[1]}}]}"#, &w),
            r#"{"alternates":[{"trip":{"warnings":[{"code":204},1]}}],"trip":{"warnings":[{"code":204}]}}"#
        );
        assert_eq!(with_warnings(r#"{"features":[]}"#, &w), r#"{"features":[],"warnings":[{"code":204}]}"#);
        // `/locate` gives a list, with no warnings.
        assert_eq!(with_warnings("[]", &w), "[]");
    }

    #[test]
    fn request_as_valhalla() {
        let r = |uri: &str, body: &str| http::json_request(&uri.parse().unwrap(), body.as_bytes());
        assert_eq!(r("/route", ""), "{}");
        assert_eq!(r("/route?json=%7B%22a%22%3A1%7D", "{}"), r#"{"a":1}"#);
        // The JSON has priority over the parameter.
        assert_eq!(r("/route?a=2&b=3", r#"{"a":1}"#), r#"{"a":1,"b":"3"}"#);
        assert_eq!(r("/route?a=2", "{bad"), "{bad");
    }
}
