//! The openrouteservice API under `/ors` (`docs/architecture/routing.md` §6.3, D148). Each request becomes calls of
//! Valhalla, and the answer has the JSON of ORS 9. Atlas copies no code of ORS: only its API is the model.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Extension, Path};
use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Map, Value, json};
use valhalla::Actor;
use valhalla::proto::options::Action;

use super::{Routing, optimization};
use crate::basemap::Basemap;
use crate::live::Live;
use crate::{height, http};

const PROFILES: [&str; 9] =
    ["driving-car", "driving-hgv", "cycling-regular", "cycling-road", "cycling-mountain", "cycling-electric", "foot-walking", "foot-hiking", "wheelchair"];
const ATTRIBUTION: &str = "openrouteservice API of PNeX Atlas | © OpenStreetMap contributors";
/// The limits of the default `ors-config.yml`, smaller where Valhalla has a smaller limit.
const MAX_WAYPOINTS: usize = 50;
const MAX_MATRIX_ROUTES: usize = 2500;
const MATRIX_RADIUS: f64 = 2000.0;
const MAX_SNAP_LOCATIONS: usize = 5000;
const MAX_ISOCHRONE_LOCATIONS: usize = 5;
const MAX_INTERVALS: usize = 10;
/// Valhalla gives 4 contours in one call (`max_contours`).
const CONTOURS: usize = 4;
/// The search radius of Valhalla when ORS has `-1`.
const MAX_RADIUS: f64 = 35000.0;
const MILE_KM: f64 = 1.609344;

/// The ORS profile as a Valhalla costing and its options.
pub(crate) fn costing(profile: &str) -> Option<(String, Value)> {
    let (name, options) = match profile {
        "driving-car" => ("auto", json!({})),
        "driving-hgv" => ("truck", json!({})),
        "cycling-regular" => ("bicycle", json!({ "bicycle_type": "Hybrid" })),
        "cycling-road" => ("bicycle", json!({ "bicycle_type": "Road" })),
        "cycling-mountain" => ("bicycle", json!({ "bicycle_type": "Mountain" })),
        // shortcut: Valhalla has no e-bike; a hybrid bicycle at 25 km/h until a client needs more.
        "cycling-electric" => ("bicycle", json!({ "bicycle_type": "Hybrid", "cycling_speed": 25 })),
        "foot-walking" => ("pedestrian", json!({})),
        // The default of Valhalla (1) refuses the mountain paths.
        "foot-hiking" => ("pedestrian", json!({ "max_hiking_difficulty": 6 })),
        "wheelchair" => ("pedestrian", json!({ "type": "wheelchair" })),
        _ => return None,
    };
    Some((name.to_owned(), options))
}

/// The parameters of a route, by name: at the root, `join` adds the parameter `rest` of `/ors/{*rest}`.
#[derive(serde::Deserialize)]
struct Route {
    profile: String,
    format: Option<String>,
}

pub(crate) fn routes() -> Router {
    let call = |service| move |e, Path(r): Path<Route>, b| answer(service, e, r.profile, r.format, b);
    Router::new()
        .route("/v2/directions/{profile}", get(directions_get).post(|e, h, Path(r): Path<Route>, b| directions(e, h, r.profile, b, r.format)))
        .route("/v2/directions/{profile}/{format}", post(|e, h, Path(r): Path<Route>, b| directions(e, h, r.profile, b, r.format)))
        .route("/v2/matrix/{profile}", post(call(Service::Matrix)))
        .route("/v2/matrix/{profile}/{format}", post(call(Service::Matrix)))
        .route("/v2/isochrones/{profile}", post(call(Service::Isochrones)))
        .route("/v2/isochrones/{profile}/{format}", post(call(Service::Isochrones)))
        .route("/v2/snap/{profile}", post(call(Service::Snap)))
        .route("/v2/snap/{profile}/{format}", post(call(Service::Snap)))
        .route("/v2/health", get(|| async { axum::Json(json!({ "status": "ready" })) }))
        .route("/v2/status", get(status))
        .route("/optimization", post(optimization::solve))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Service {
    Routing,
    Isochrones,
    Matrix,
    Snap,
}

impl Service {
    fn base(self) -> u32 {
        match self {
            Service::Routing => 2000,
            Service::Isochrones => 3000,
            Service::Matrix => 6000,
            Service::Snap => 8000,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Service::Routing => "routing",
            Service::Isochrones => "isochrones",
            Service::Matrix => "matrix",
            Service::Snap => "snap",
        }
    }
}

/// An error of ORS: the HTTP status, the code (base of the service + generic code) and the message.
#[derive(Debug)]
pub(super) struct Failure(pub(super) StatusCode, pub(super) u32, pub(super) String);

/// The generic codes of ORS: 0 JSON, 1 missing, 2 format, 3 value, 4 limit, 7 response format, 9 route, 10 point,
/// 11 unknown parameter (12 for the directions), 12 minimum, 99 unknown.
fn fail(service: Service, generic: u32, message: impl Into<String>) -> Failure {
    let status = match generic {
        7 => StatusCode::NOT_ACCEPTABLE,
        9 | 10 => StatusCode::NOT_FOUND,
        99 => StatusCode::INTERNAL_SERVER_ERROR,
        _ => StatusCode::BAD_REQUEST,
    };
    Failure(status, service.base() + generic, message.into())
}

fn incorrect(service: Service, name: &str) -> Failure {
    fail(service, 3, format!("Parameter '{name}' has incorrect value or format."))
}

fn missing(service: Service, name: &str) -> Failure {
    fail(service, 1, format!("Parameter '{name}' is missing."))
}

fn engine() -> Value {
    json!({ "version": env!("CARGO_PKG_VERSION") })
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn error_response(Failure(status, code, message): Failure) -> Response {
    let body = json!({ "error": { "code": code, "message": message }, "info": { "engine": engine(), "timestamp": now_ms() } });
    (status, [(header::CONTENT_TYPE, "application/json;charset=UTF-8")], body.to_string()).into_response()
}

fn metadata(service: Service, query: Value) -> Value {
    let mut m = Map::new();
    if let Some(id) = query.get("id") {
        m.insert("id".to_owned(), id.clone());
    }
    m.insert("attribution".to_owned(), json!(ATTRIBUTION));
    m.insert("service".to_owned(), json!(service.name()));
    m.insert("timestamp".to_owned(), json!(now_ms()));
    m.insert("query".to_owned(), query);
    m.insert("engine".to_owned(), engine());
    Value::Object(m)
}

/// A JSON answer, or the error of ORS.
pub(super) type Answer = Result<(Value, &'static str), Failure>;

const JSON: &str = "application/json;charset=UTF-8";
const GEOJSON: &str = "application/geo+json;charset=UTF-8";

fn reply(answer: Answer) -> Response {
    match answer {
        Ok((body, kind)) => ([(header::CONTENT_TYPE, kind)], body.to_string()).into_response(),
        Err(e) => error_response(e),
    }
}

async fn status() -> Response {
    let profiles: Map<String, Value> =
        PROFILES.iter().map(|p| (p.to_string(), json!({ "encoder_name": p, "limits": { "maximum_waypoints": MAX_WAYPOINTS } }))).collect();
    let body = json!({ "languages": ["en", "en-us"], "engine": engine(), "profiles": profiles, "services": ["routing", "isochrones", "matrix", "snap"] });
    ([(header::CONTENT_TYPE, JSON)], body.to_string()).into_response()
}

/// The parameters of a request body: an object with known keys. `unavailable` are ORS parameters that Atlas does not have.
fn parameters(service: Service, body: &[u8], known: &[&str], unavailable: &[&str]) -> Result<Map<String, Value>, Failure> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Err(missing(service, "Request body could not be read"));
    }
    let Ok(Value::Object(fields)) = serde_json::from_slice::<Value>(body) else {
        return Err(fail(service, 0, "Unable to parse JSON request."));
    };
    for key in fields.keys() {
        if unavailable.contains(&key.as_str()) {
            return Err(fail(service, 3, format!("Parameter '{key}' is not available in PNeX Atlas.")));
        }
        if !known.contains(&key.as_str()) {
            let unknown = if service == Service::Routing { 12 } else { 11 };
            return Err(fail(service, unknown, format!("Unknown parameter '{key}'.")));
        }
    }
    Ok(fields)
}

/// A number, or a text with a number: ORS accepts both.
fn number(value: &Value) -> Option<f64> {
    // The text "nan" or "inf" is a number for Rust.
    value.as_f64().or_else(|| value.as_str()?.trim().parse().ok()).filter(|n| n.is_finite())
}

fn flag(service: Service, fields: &Map<String, Value>, key: &str, default: bool) -> Result<bool, Failure> {
    match fields.get(key) {
        None => Ok(default),
        Some(Value::Bool(b)) => Ok(*b),
        Some(Value::String(s)) if s == "true" || s == "false" => Ok(s == "true"),
        Some(_) => Err(fail(service, 2, format!("Parameter '{key}' has incorrect value or format."))),
    }
}

fn text<'a>(fields: &'a Map<String, Value>, key: &str, default: &'a str) -> Option<&'a str> {
    fields.get(key).map_or(Some(default), Value::as_str)
}

/// `[[lon, lat], …]`, each one valid.
fn points(service: Service, fields: &Map<String, Value>, key: &str) -> Result<Vec<[f64; 2]>, Failure> {
    let list = fields.get(key).ok_or_else(|| missing(service, key))?.as_array().ok_or_else(|| incorrect(service, key))?;
    list.iter()
        .map(|p| match p.as_array().map(|a| a.iter().map(number).collect::<Option<Vec<_>>>()) {
            Some(Some(c)) if c.len() == 2 && c[0].abs() <= 180.0 && c[1].abs() <= 90.0 => Ok([c[0], c[1]]),
            _ => Err(incorrect(service, key)),
        })
        .collect()
}

/// The factor from km to the `units` of ORS.
fn units(service: Service, fields: &Map<String, Value>, key: &str) -> Result<(f64, &'static str), Failure> {
    match text(fields, key, "m") {
        Some("m") => Ok((1000.0, "m")),
        Some("km") => Ok((1.0, "km")),
        Some("mi") => Ok((1.0 / MILE_KM, "mi")),
        _ => Err(incorrect(service, key)),
    }
}

fn round(x: f64, decimals: i32) -> f64 {
    let f = 10f64.powi(decimals);
    (x * f).round() / f
}

fn position(p: &[f64; 2]) -> Value {
    json!([round(p[0], 6), round(p[1], 6)])
}

/// A coordinate in the messages of ORS: `lon lat`, 7 decimals.
fn coordinate(p: &[f64; 2]) -> String {
    format!("{:.7} {:.7}", p[0], p[1])
}

fn bbox(points: impl IntoIterator<Item = [f64; 2]>) -> Option<[f64; 4]> {
    points.into_iter().fold(None, |b, p| {
        let [a, c, d, e] = b.unwrap_or([p[0], p[1], p[0], p[1]]);
        Some([a.min(p[0]), c.min(p[1]), d.max(p[0]), e.max(p[1])])
    })
}

fn bbox_json(b: Option<[f64; 4]>) -> Value {
    let b = b.unwrap_or_default();
    json!([round(b[0], 6), round(b[1], 6), round(b[2], 6), round(b[3], 6)])
}

/// The polyline of Valhalla (precision 6) as `[lon, lat]` points.
pub(super) fn decode(shape: &str, precision: f64) -> Vec<[f64; 2]> {
    let mut values = Vec::new();
    let (mut value, mut shift) = (0i64, 0);
    for b in shape.bytes() {
        let chunk = i64::from(b) - 63;
        value |= (chunk & 0x1f) << shift;
        shift += 5;
        if chunk < 0x20 {
            values.push(if value & 1 == 1 { !(value >> 1) } else { value >> 1 });
            (value, shift) = (0, 0);
        }
    }
    let (mut lat, mut lon) = (0i64, 0i64);
    values
        .chunks_exact(2)
        .map(|d| {
            lat += d[0];
            lon += d[1];
            [lon as f64 / precision, lat as f64 / precision]
        })
        .collect()
}

/// The encoded polyline of ORS: precision 5, latitude first, then the height in cm if the points have one.
pub(super) fn encode<P: AsRef<[f64]>>(points: &[P]) -> String {
    let mut out = String::new();
    let mut previous = [0i64; 3];
    for p in points {
        let p = p.as_ref();
        let height = p.get(2).copied().unwrap_or_default();
        let now = [(p[1] * 1e5).round() as i64, (p[0] * 1e5).round() as i64, (height * 1e2).round() as i64];
        for k in 0..p.len() {
            let delta = now[k] - previous[k];
            let mut v = if delta < 0 { !(delta << 1) } else { delta << 1 };
            while v >= 0x20 {
                out.push((((v & 0x1f) | 0x20) + 63) as u8 as char);
                v >>= 5;
            }
            out.push((v + 63) as u8 as char);
        }
        previous = now;
    }
    out
}

async fn answer(service: Service, Extension(data): Extension<Arc<Routing>>, profile: String, format: Option<String>, body: Bytes) -> Response {
    // On this thread: `execute` gave it the deadline of the request, and asks it for the reads that failed (D117).
    let answer = || {
        let format = format.as_deref().unwrap_or(if service == Service::Isochrones { "geojson" } else { "json" });
        let costing = costing(&profile).ok_or_else(|| incorrect(service, "profile"))?;
        match (service, format) {
            (Service::Matrix, "json") => matrix(&data, &profile, &costing, &body),
            (Service::Isochrones, "geojson") => isochrones(&data, &profile, &costing, &body),
            (Service::Snap, "json" | "geojson") => snap(&data, &profile, &costing, &body, format == "geojson"),
            _ => Err(fail(service, 7, "This response format is not supported")),
        }
    };
    reply(answer())
}

/// The snapped place of a location, from `/locate` of Valhalla: the point, the distance from the input in m, the name.
struct Snapped {
    point: [f64; 2],
    distance: f64,
    name: Option<String>,
}

fn locate(data: &Routing, costing: &(String, Value), points: &[[f64; 2]], radius: Option<f64>) -> Result<Vec<Option<Snapped>>, (u32, String)> {
    let locations: Vec<Value> = points.iter().map(|p| location(p, radius)).collect();
    let answer = data.json(Action::Locate, Actor::locate, &with_costing(json!({ "locations": locations, "verbose": true }), costing))?;
    Ok(answer
        .as_array()
        .into_iter()
        .flatten()
        .map(|l| {
            let edge = l["edges"].get(0)?;
            Some(Snapped {
                point: [edge["correlated_lon"].as_f64()?, edge["correlated_lat"].as_f64()?],
                distance: edge["distance"].as_f64().unwrap_or(0.0),
                name: edge["edge_info"]["names"].get(0).and_then(Value::as_str).map(str::to_owned),
            })
        })
        .collect())
}

fn location(p: &[f64; 2], radius: Option<f64>) -> Value {
    let mut l = json!({ "lon": p[0], "lat": p[1] });
    if let Some(r) = radius {
        l["search_cutoff"] = json!(r);
    }
    l
}

fn with_costing(mut request: Value, (name, options): &(String, Value)) -> Value {
    request["costing"] = json!(name);
    let mut costing_options = Map::new();
    costing_options.insert(name.clone(), options.clone());
    request["costing_options"] = Value::Object(costing_options);
    request
}

/// The snapped place as ORS gives it in the matrix and the snap answers.
fn snapped_json(s: &Snapped, with_name: bool) -> Value {
    let mut m = Map::new();
    m.insert("location".to_owned(), position(&s.point));
    if let (true, Some(name)) = (with_name, &s.name) {
        m.insert("name".to_owned(), json!(name));
    }
    let distance = round(s.distance, 2);
    if distance != 0.0 {
        m.insert("snapped_distance".to_owned(), json!(distance));
    }
    Value::Object(m)
}

// ---------------------------------------------------------------- directions

const DIRECTIONS: &[&str] = &[
    "coordinates",
    "id",
    "preference",
    "units",
    "language",
    "geometry",
    "instructions",
    "instructions_format",
    "elevation",
    "maneuvers",
    "radiuses",
    "bearings",
    "continue_straight",
    "options",
    "suppress_warnings",
    "optimized",
];
const DIRECTIONS_UNAVAILABLE: &[&str] = &[
    "extra_info",
    "attributes",
    "roundabout_exits",
    "geometry_simplify",
    "skip_segments",
    "alternative_routes",
    "maximum_speed",
    "custom_model",
    "departure",
    "arrival",
    "schedule",
    "schedule_duration",
    "schedule_rows",
    "walking_time",
    "ignore_transfers",
];
pub(super) const LANGUAGES: &[&str] = &[
    "cs", "cs-cz", "da", "dk-da", "de", "de-de", "en", "en-us", "eo", "eo-eo", "es", "es-es", "eu", "eu-es", "fi", "fi-fi", "fr", "fr-fr", "gr", "gr-gr", "he",
    "he-il", "hu", "hu-hu", "id", "id-id", "it", "it-it", "ja", "ja-jp", "lv", "lv-lv", "lt", "lt-lt", "ne", "ne-np", "nl", "nl-nl", "nb", "nb-no", "pl",
    "pl-pl", "pt", "pt-pt", "ro", "ro-ro", "ru", "ru-ru", "tr", "tr-tr", "ua", "ua-ua", "vi", "vi-vn", "zh", "zh-cn",
];

/// The Basemap, for the heights of its Relief.
pub(super) type Relief = Option<Live<Basemap>>;

/// The height of each point in metres. A point with no data has the height of the point before it.
fn heights(relief: &Relief, points: &[[f64; 2]]) -> Result<Vec<f64>, Failure> {
    let s = Service::Routing;
    let none = || fail(s, 3, "Parameter 'elevation' is not available: this server has no Relief.");
    let unavailable = |m: &str| Failure(StatusCode::SERVICE_UNAVAILABLE, s.base() + 99, m.to_owned());
    let data = relief.as_ref().ok_or_else(none)?.get().ok_or_else(|| unavailable("The Basemap loads its data"))?;
    let files = height::files(&data);
    if files.is_empty() {
        return Err(none());
    }
    let points: Vec<_> = points.iter().map(|p| [p[1], p[0]]).collect();
    let found = height::heights(&files, &points, u8::MAX).map_err(|e| match e.kind() {
        std::io::ErrorKind::InvalidInput => fail(s, 4, "The route is too long for the parameter 'elevation'."),
        _ => {
            eprintln!("read of the Relief: {e}");
            unavailable("A read of the Relief failed")
        }
    })?;
    let mut last = found.iter().flatten().next().copied().unwrap_or_default();
    Ok(found
        .into_iter()
        .map(|h| {
            last = h.unwrap_or(last);
            last
        })
        .collect())
}

/// Adds the heights to a route: the third number of each point and of the `bbox`, `ascent` and `descent`.
fn add_heights(built: &mut Built, heights: &[f64]) {
    let (mut up, mut down) = (0.0, 0.0);
    for (i, ends) in built.way_points.windows(2).enumerate() {
        let (u, d) = height::climb(&heights[ends[0]..=ends[1]]);
        (up, down) = (up + u, down + d);
        if let Some(segment) = built.route.get_mut("segments").and_then(|s| s.get_mut(i)) {
            segment["ascent"] = json!(round(u, 1));
            segment["descent"] = json!(round(d, 1));
        }
    }
    built.route["summary"]["ascent"] = json!(round(up, 1));
    built.route["summary"]["descent"] = json!(round(down, 1));
    let points: Vec<[f64; 3]> = built.points.iter().zip(heights).map(|(p, h)| [p[0], p[1], *h]).collect();
    if built.route.get("geometry").is_some() {
        built.route["geometry"] = json!(encode(&points));
    }
    let edge = |pick: fn(f64, f64) -> f64| json!(round(heights.iter().copied().reduce(pick).unwrap_or_default(), 1));
    if let Some(b) = built.bbox.as_array_mut() {
        b.insert(2, edge(f64::min));
        b.push(edge(f64::max));
    }
    built.route["bbox"] = built.bbox.clone();
    built.coordinates = points.iter().map(|p| json!([round(p[0], 6), round(p[1], 6), round(p[2], 1)])).collect();
}

async fn directions(
    Extension(data): Extension<Arc<Routing>>,
    Extension(relief): Extension<Relief>,
    profile: String,
    body: Bytes,
    format: Option<String>,
) -> Response {
    let answer = || {
        let format = format.unwrap_or_else(|| "json".to_owned());
        if !["json", "geojson"].contains(&format.as_str()) {
            // shortcut: no GPX; add it when a client needs it.
            return Err(fail(Service::Routing, 7, "This response format is not supported"));
        }
        let fields = parameters(Service::Routing, &body, DIRECTIONS, DIRECTIONS_UNAVAILABLE)?;
        route(&data, &relief, &profile, fields, &format)
    };
    reply(answer())
}

/// `GET ?start=lon,lat&end=lon,lat`: the defaults, in GeoJSON.
async fn directions_get(Extension(data): Extension<Arc<Routing>>, Path(r): Path<Route>, uri: Uri) -> Response {
    let query = http::query(&uri);
    let point = |name: &str| -> Result<Value, Failure> {
        let (_, v) = query.iter().find(|(k, _)| k == name).ok_or_else(|| missing(Service::Routing, name))?;
        match v.split(',').map(|c| c.trim().parse::<f64>().ok()).collect::<Option<Vec<_>>>() {
            Some(c) if c.len() == 2 => Ok(json!(c)),
            _ => Err(incorrect(Service::Routing, name)),
        }
    };
    let fields = match (point("start"), point("end")) {
        (Ok(a), Ok(b)) => json!({ "coordinates": [a, b] }).as_object().cloned().unwrap_or_default(),
        (Err(e), _) | (_, Err(e)) => return error_response(e),
    };
    reply(route(&data, &None, &r.profile, fields, "geojson"))
}

/// The options of the request that change the Valhalla request.
struct RouteRequest {
    valhalla: Value,
    points: Vec<[f64; 2]>,
    radiuses: Vec<Option<f64>>,
}

fn route_request(profile: &str, fields: &Map<String, Value>) -> Result<RouteRequest, Failure> {
    let s = Service::Routing;
    let (costing_name, mut options) = costing(profile).ok_or_else(|| incorrect(s, "profile"))?;
    let points = points(s, fields, "coordinates")?;
    if points.len() < 2 {
        return Err(incorrect(s, "coordinates"));
    }
    if points.len() > MAX_WAYPOINTS {
        return Err(fail(
            s,
            4,
            format!("Request parameters exceed the server configuration limits. The specified number of waypoints must not be greater than {MAX_WAYPOINTS}."),
        ));
    }
    match text(fields, "preference", "recommended") {
        Some("recommended" | "fastest") => {}
        Some("shortest") => options["shortest"] = json!(true),
        Some("custom") => return Err(fail(s, 3, "Parameter 'preference' is not available in PNeX Atlas.")),
        Some(other) => return Err(fail(s, 2, format!("Parameter '{other}' has incorrect value or format."))),
        None => return Err(incorrect(s, "preference")),
    }
    // shortcut: the texts are English only; add the locale files of other languages when a client needs them.
    match text(fields, "language", "en") {
        Some("en" | "en-us") => {}
        Some(l) if LANGUAGES.contains(&l) => return Err(fail(s, 3, format!("Specified language '{l}' is not supported."))),
        _ => return Err(incorrect(s, "language")),
    }
    let default_radius = if profile == "wheelchair" { 50.0 } else { 350.0 };
    let radiuses: Vec<Option<f64>> = match fields.get("radiuses") {
        None => vec![Some(default_radius); points.len()],
        Some(v) => {
            let list: Vec<Value> = v.as_array().cloned().unwrap_or_else(|| vec![v.clone()]);
            let values = list.iter().map(number).collect::<Option<Vec<_>>>().ok_or_else(|| incorrect(s, "radiuses"))?;
            if values.len() != 1 && values.len() != points.len() {
                return Err(fail(
                    s,
                    3,
                    format!(
                        "Parameter 'radiuses' has incorrect value of '{v}'. The number of specified radiuses must be one or equal to the number of specified waypoints."
                    ),
                ));
            }
            (0..points.len()).map(|i| values[if values.len() == 1 { 0 } else { i }]).map(|r| (r >= 0.0).then_some(r)).collect()
        }
    };
    let continue_straight = flag(s, fields, "continue_straight", false)?;
    let mut locations: Vec<Value> = points.iter().zip(&radiuses).map(|(p, r)| location(p, *r)).collect();
    let n = locations.len();
    for (i, l) in locations.iter_mut().enumerate() {
        l["type"] = json!(if continue_straight && i > 0 && i + 1 < n { "break_through" } else { "break" });
    }
    if let Some(bearings) = fields.get("bearings") {
        let list = bearings.as_array().ok_or_else(|| incorrect(s, "bearings"))?;
        if list.len() != n && list.len() + 1 != n {
            return Err(fail(
                s,
                3,
                format!(
                    "Parameter 'bearings' has incorrect value of '{bearings}'. The number of bearings must be equal to the number of waypoints on the route."
                ),
            ));
        }
        for (l, b) in locations.iter_mut().zip(list) {
            let values = b.as_array().map(|a| a.iter().map(number).collect::<Option<Vec<_>>>());
            match values {
                Some(Some(v)) if v.is_empty() => {}
                Some(Some(v)) if v.len() <= 2 => {
                    l["heading"] = json!(v[0]);
                    l["heading_tolerance"] = json!(v.get(1).copied().unwrap_or(100.0));
                }
                _ => return Err(fail(s, 2, "Parameter 'bearings' has incorrect value or format.")),
            }
        }
    }
    let mut request = json!({ "locations": locations, "units": "kilometers" });
    if let Some(o) = fields.get("options") {
        avoid(profile, o, &mut options, &mut request)?;
    }
    if let Some(id) = fields.get("id") {
        request["id"] = id.clone();
    }
    Ok(RouteRequest { valhalla: with_costing(request, &(costing_name, options)), points, radiuses })
}

/// `options` of ORS: `avoid_features` and `avoid_polygons`.
fn avoid(profile: &str, o: &Value, options: &mut Value, request: &mut Value) -> Result<(), Failure> {
    let s = Service::Routing;
    let o = o.as_object().ok_or_else(|| incorrect(s, "options"))?;
    for key in o.keys() {
        if !["avoid_features", "avoid_polygons"].contains(&key.as_str()) {
            return Err(fail(s, 3, format!("Parameter 'options.{key}' is not available in PNeX Atlas.")));
        }
    }
    let driving = profile.starts_with("driving-");
    for feature in o.get("avoid_features").and_then(Value::as_array).into_iter().flatten() {
        let name = feature.as_str().unwrap_or_default();
        let allowed = match name {
            "highways" | "tollways" => driving,
            "ferries" => true,
            "steps" => !driving,
            "fords" => return Err(fail(s, 3, "Parameter 'avoid_features' with 'fords' is not available in PNeX Atlas.")),
            _ => return Err(fail(s, 3, format!("Unknown parameter value '{feature}' for 'avoid_features'."))),
        };
        if !allowed {
            return Err(fail(s, 3, format!("avoid_features - {name} is not valid with profile - {profile}")));
        }
        match name {
            "highways" => options["use_highways"] = json!(0.0),
            "tollways" => options["exclude_tolls"] = json!(true),
            "ferries" => options["exclude_ferries"] = json!(true),
            // shortcut: a penalty of one hour, not a strict exclusion; Valhalla has no option to exclude the steps.
            _ => options["step_penalty"] = json!(3600),
        }
    }
    if let Some(polygons) = o.get("avoid_polygons") {
        let rings = match (polygons["type"].as_str(), polygons["coordinates"].as_array()) {
            (Some("Polygon"), Some(c)) => c.first().cloned().into_iter().collect::<Vec<_>>(),
            (Some("MultiPolygon"), Some(c)) => c.iter().filter_map(|p| p.get(0).cloned()).collect(),
            _ => return Err(incorrect(s, "avoid_polygons")),
        };
        request["exclude_polygons"] = json!(rings);
    }
    Ok(())
}

pub(super) fn route(data: &Routing, relief: &Relief, profile: &str, fields: Map<String, Value>, format: &str) -> Answer {
    let s = Service::Routing;
    let request = route_request(profile, &fields)?;
    let geometry = flag(s, &fields, "geometry", true)?;
    if !geometry && format != "json" {
        return Err(fail(s, 3, format!("geometry - false is not valid with format - {format}")));
    }
    let elevation = flag(s, &fields, "elevation", false)?;
    let html = match text(&fields, "instructions_format", "text") {
        Some("text") => false,
        Some("html") => true,
        _ => return Err(incorrect(s, "instructions_format")),
    };
    let units = units(s, &fields, "units")?;
    let trip = match data.json(Action::Route, Actor::route, &request.valhalla) {
        Ok(answer) => answer,
        Err(e) => return Err(route_error(data, profile, &request, e)),
    };
    let options = Options {
        instructions: flag(s, &fields, "instructions", true)?,
        maneuvers: flag(s, &fields, "maneuvers", false)?,
        warnings: !flag(s, &fields, "suppress_warnings", false)?,
        geometry,
        html,
        units,
    };
    let mut built = build(&trip["trip"], &options).ok_or_else(|| fail(s, 99, "Unable to compute a route"))?;
    if elevation {
        let heights = heights(relief, &built.points)?;
        add_heights(&mut built, &heights);
    }
    let mut query = Value::Object(fields);
    query["profile"] = json!(profile);
    query["profileName"] = json!(profile);
    query["format"] = json!(format);
    let metadata = metadata(s, query);
    Ok(if format == "json" {
        (json!({ "bbox": built.bbox, "routes": [built.route], "metadata": metadata }), JSON)
    } else {
        let mut properties = Map::new();
        for key in ["segments", "way_points", "summary", "warnings"] {
            if let Some(v) = built.route.get(key) {
                properties.insert(key.to_owned(), v.clone());
            }
        }
        let feature = json!({
            "bbox": built.bbox,
            "type": "Feature",
            "properties": properties,
            "geometry": { "type": "LineString", "coordinates": built.coordinates },
        });
        (json!({ "type": "FeatureCollection", "bbox": built.bbox, "features": [feature], "metadata": metadata }), GEOJSON)
    })
}

/// The errors of Valhalla as ORS gives them: which point has no road, which pair has no route.
fn route_error(data: &Routing, profile: &str, request: &RouteRequest, (code, message): (u32, String)) -> Failure {
    let s = Service::Routing;
    match code {
        171 => {
            let costing = costing(profile).unwrap_or_default();
            let mut texts = Vec::new();
            for (i, (p, r)) in request.points.iter().zip(&request.radiuses).enumerate() {
                if let Ok(found) = locate(data, &costing, &[*p], *r)
                    && found.first().is_none_or(Option::is_none)
                {
                    texts.push(match r {
                        Some(r) => format!("Could not find routable point within a radius of {r:.1} meters of specified coordinate {i}: {}.", coordinate(p)),
                        None => format!(
                            "Could not find routable point within the maximum possible radius of {MAX_RADIUS:.1} meters of specified coordinate {i}: {}.",
                            coordinate(p)
                        ),
                    });
                }
            }
            fail(s, 10, if texts.is_empty() { message } else { texts.join("; ") })
        }
        442 => {
            // The first pair of points with no route.
            let pair = (0..request.points.len() - 1)
                .find(|&i| {
                    let mut one = request.valhalla.clone();
                    one["locations"] = json!([request.valhalla["locations"][i], request.valhalla["locations"][i + 1]]);
                    data.json(Action::Route, Actor::route, &one).is_err()
                })
                .unwrap_or(0);
            let (a, b) = (&request.points[pair], &request.points[pair + 1]);
            fail(
                s,
                9,
                format!("Route could not be found - Unable to find a route between points {pair} ({}) and {} ({}).", coordinate(a), pair + 1, coordinate(b)),
            )
        }
        150 | 154 | 155 | 157 | 158 => fail(s, 4, format!("Request parameters exceed the server configuration limits. {message}")),
        100..=198 => fail(s, 3, message),
        _ => fail(s, 99, message),
    }
}

struct Built {
    route: Value,
    points: Vec<[f64; 2]>,
    /// The points in GeoJSON.
    coordinates: Vec<Value>,
    /// The index in `points` of each place of the request.
    way_points: Vec<usize>,
    bbox: Value,
}

struct Options {
    instructions: bool,
    maneuvers: bool,
    warnings: bool,
    geometry: bool,
    html: bool,
    /// The factor from km and the name of the units.
    units: (f64, &'static str),
}

/// The route of ORS from the trip of Valhalla: one segment per leg, one step per maneuver.
fn build(trip: &Value, o: &Options) -> Option<Built> {
    let decimals = if o.units.1 == "m" { 1 } else { 3 };
    let distance = |km: f64| round(km * o.units.0, decimals);
    let mut points: Vec<[f64; 2]> = Vec::new();
    let mut way_points = vec![0];
    let mut segments = Vec::new();
    for leg in trip["legs"].as_array()? {
        let shape = decode(leg["shape"].as_str()?, 1e6);
        // The legs share their joint: the first point of a leg is the last point of the previous one.
        let offset = points.len().saturating_sub(1);
        points.extend(shape.iter().skip(if points.is_empty() { 0 } else { 1 }));
        way_points.push(points.len() - 1);
        let mut steps = Vec::new();
        let mut previous_name = "-".to_owned();
        let maneuvers = leg["maneuvers"].as_array()?;
        for (k, m) in maneuvers.iter().enumerate() {
            let begin = m["begin_shape_index"].as_u64()? as usize + offset;
            let end = m["end_shape_index"].as_u64()? as usize + offset;
            let kind = if k == 0 { 11 } else { instruction_type(m["type"].as_u64()?) };
            let name = m["street_names"].get(0).and_then(Value::as_str).unwrap_or("-").to_owned();
            let exit = m["roundabout_exit_count"].as_u64();
            let side = match m["type"].as_u64() {
                Some(5) => ", on the right",
                Some(6) => ", on the left",
                _ => "",
            };
            let heading = points.get(begin + 1).map(|next| direction(&points[begin], next)).unwrap_or("north");
            let shown = if kind == 10 { previous_name.as_str() } else { name.as_str() };
            let mut step = Map::new();
            step.insert("distance".to_owned(), json!(distance(m["length"].as_f64().unwrap_or(0.0))));
            step.insert("duration".to_owned(), json!(round(m["time"].as_f64().unwrap_or(0.0), 1)));
            step.insert("type".to_owned(), json!(kind));
            step.insert("instruction".to_owned(), json!(instruction(kind, shown, o.html, heading, exit, side)));
            step.insert("name".to_owned(), json!(if kind == 10 { "-" } else { name.as_str() }));
            if let (7, Some(exit)) = (kind, exit) {
                step.insert("exit_number".to_owned(), json!(exit));
            }
            step.insert("way_points".to_owned(), json!([begin, end]));
            if o.maneuvers {
                let before = if kind == 11 { 0 } else { m["bearing_before"].as_u64().unwrap_or(0) };
                let after = if kind == 10 { 0 } else { m["bearing_after"].as_u64().unwrap_or(0) };
                step.insert("maneuver".to_owned(), json!({ "bearing_before": before, "bearing_after": after, "location": position(points.get(begin)?) }));
            }
            steps.push(Value::Object(step));
            previous_name = name;
        }
        segments.push(json!({
            "distance": distance(leg["summary"]["length"].as_f64()?),
            "duration": round(leg["summary"]["time"].as_f64()?, 1),
            "steps": steps,
        }));
    }
    let total = |key: &str| segments.iter().filter_map(|s| s[key].as_f64()).sum::<f64>();
    let summary = json!({ "distance": round(total("distance"), decimals), "duration": round(total("duration"), 1) });
    let bbox = bbox_json(bbox(points.iter().copied()));
    let mut route = Map::new();
    route.insert("summary".to_owned(), summary);
    if o.instructions {
        route.insert("segments".to_owned(), json!(segments));
    }
    route.insert("bbox".to_owned(), bbox.clone());
    if o.geometry {
        route.insert("geometry".to_owned(), json!(encode(&points)));
        route.insert("way_points".to_owned(), json!(way_points));
    }
    if o.warnings && trip["summary"]["has_toll"].as_bool() == Some(true) {
        route.insert("warnings".to_owned(), json!([{ "code": 2, "message": "There are tollways along the route" }]));
    }
    let coordinates = points.iter().map(position).collect();
    Some(Built { route: Value::Object(route), points, coordinates, way_points, bbox })
}

/// The maneuver type of Valhalla as the instruction type of ORS.
fn instruction_type(valhalla: u64) -> u64 {
    match valhalla {
        1..=3 => 11,
        4..=6 => 10,
        9 | 37 => 5,
        10 => 1,
        11 => 3,
        12 | 13 => 9,
        14 => 2,
        15 => 0,
        16 | 38 => 4,
        18 | 20 | 23 => 13,
        19 | 21 | 24 => 12,
        26 => 7,
        // 27 (roundabout exit) and the others: continue.
        _ => 6,
    }
}

/// The 8 directions of ORS, from the first edge of a step.
fn direction(a: &[f64; 2], b: &[f64; 2]) -> &'static str {
    let (lat1, lat2) = (a[1].to_radians(), b[1].to_radians());
    let dlon = (b[0] - a[0]).to_radians();
    let bearing = (dlon.sin() * lat2.cos()).atan2(lat1.cos() * lat2.sin() - lat1.sin() * lat2.cos() * dlon.cos()).to_degrees().rem_euclid(360.0);
    ["north", "northeast", "east", "southeast", "south", "southwest", "west", "northwest"][((bearing + 22.5) / 45.0) as usize % 8]
}

fn ordinal(n: u64) -> String {
    match n {
        1 => "1st".to_owned(),
        2 => "2nd".to_owned(),
        3 => "3rd".to_owned(),
        4..=10 => format!("{n}th"),
        _ => n.to_string(),
    }
}

/// The names of OSM can have HTML in them.
fn escape(name: &str) -> String {
    name.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The English text of ORS for an instruction type.
fn instruction(kind: u64, name: &str, html: bool, heading: &str, exit: Option<u64>, side: &str) -> String {
    let named = (name != "-" && !name.is_empty()).then(|| if html { format!("<b>{}</b>", escape(name)) } else { name.to_owned() });
    let onto = |action: &str| named.as_ref().map_or_else(|| action.to_owned(), |n| format!("{action} onto {n}"));
    match kind {
        0 => onto("Turn left"),
        1 => onto("Turn right"),
        2 => onto("Turn sharp left"),
        3 => onto("Turn sharp right"),
        4 => onto("Turn slight left"),
        5 => onto("Turn slight right"),
        7 => onto(&format!("Enter the roundabout and take the {} exit", exit.filter(|&e| e > 0).map_or_else(|| "UNKNOWN".to_owned(), ordinal))),
        9 => onto("Make a U-turn"),
        10 => named.map_or_else(|| "Arrive at your destination".to_owned(), |n| format!("Arrive at {n}")) + side,
        11 => named.map_or_else(|| format!("Head {heading}"), |n| format!("Head {heading} on {n}")),
        12 => onto("Keep left"),
        13 => onto("Keep right"),
        _ => onto("Continue straight"),
    }
}

// ---------------------------------------------------------------- matrix

pub(super) fn matrix(data: &Routing, profile: &str, costing: &(String, Value), body: &[u8]) -> Answer {
    let s = Service::Matrix;
    let fields = parameters(s, body, &["locations", "sources", "destinations", "metrics", "units", "resolve_locations", "id", "optimized"], &["options"])?;
    let places = points(s, &fields, "locations")?;
    let too_many = || fail(s, 4, format!("Request parameters exceed the server configuration limits. Only a total of {MAX_MATRIX_ROUTES} routes are allowed."));
    if places.len() < 2 {
        return Err(incorrect(s, "locations"));
    }
    // The largest matrix that uses all its places has one source. `/locate` reads all the places before the check of the pairs.
    if places.len() > MAX_MATRIX_ROUTES + 1 {
        return Err(too_many());
    }
    let indices = |key: &str| -> Result<Vec<usize>, Failure> {
        let Some(list) = fields.get(key) else { return Ok((0..places.len()).collect()) };
        let list = list.as_array().ok_or_else(|| incorrect(s, key))?;
        if list.is_empty() || (list.len() == 1 && list[0] == "all") {
            return Ok((0..places.len()).collect());
        }
        list.iter()
            .map(|v| number(v).filter(|i| i.fract() == 0.0 && *i >= 0.0 && (*i as usize) < places.len()).map(|i| i as usize).ok_or_else(|| incorrect(s, key)))
            .collect()
    };
    let (sources, targets) = (indices("sources")?, indices("destinations")?);
    let metrics: Vec<&str> = match fields.get("metrics") {
        None => vec!["duration"],
        Some(m) => m
            .as_array()
            .and_then(|a| a.iter().map(|v| v.as_str().filter(|v| ["duration", "distance"].contains(v))).collect())
            .ok_or_else(|| incorrect(s, "metrics"))?,
    };
    let units = units(s, &fields, "units")?;
    let names = flag(s, &fields, "resolve_locations", false)?;
    if sources.len() * targets.len() > MAX_MATRIX_ROUTES {
        return Err(too_many());
    }
    let snapped =
        locate(data, costing, &places, Some(MATRIX_RADIUS)).map_err(|(_, e)| fail(s, 99, format!("Unable to compute a distance/duration matrix: {e}")))?;
    let lost = |list: &[usize]| list.iter().filter(|&&i| snapped.get(i).is_none_or(Option::is_none)).copied().collect::<Vec<_>>();
    let (lost_sources, lost_targets) = (lost(&sources), lost(&targets));
    if !lost_sources.is_empty() || !lost_targets.is_empty() {
        let part = |what: &str, ids: &[usize]| {
            if ids.is_empty() {
                return String::new();
            }
            let coordinates: Vec<String> = ids.iter().map(|&i| format!("{},{}", places[i][1], places[i][0])).collect();
            format!("{what} point(s) {} out of bounds: {}. ", ids.iter().map(usize::to_string).collect::<Vec<_>>().join(","), coordinates.join("; "))
        };
        return Err(fail(s, 10, part("Source", &lost_sources) + &part("Destination", &lost_targets)));
    }
    let point = |i: &usize| json!({ "lon": places[*i][0], "lat": places[*i][1], "search_cutoff": MATRIX_RADIUS });
    let request =
        json!({ "sources": sources.iter().map(point).collect::<Vec<_>>(), "targets": targets.iter().map(point).collect::<Vec<_>>(), "units": "kilometers" });
    let answer = data
        .json(Action::SourcesToTargets, Actor::matrix, &with_costing(request, costing))
        .map_err(|(_, e)| fail(s, 99, format!("Unable to compute a distance/duration matrix: {e}")))?;
    let cells = |key: &str, factor: f64| -> Value {
        json!(
            answer["sources_to_targets"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|row| { row.as_array().into_iter().flatten().map(|c| c[key].as_f64().map(|v| round(v * factor, 2))).collect::<Vec<_>>() })
                .collect::<Vec<_>>()
        )
    };
    let entry = |i: &usize| snapped[*i].as_ref().map_or(Value::Null, |p| snapped_json(p, names));
    let mut out = Map::new();
    if metrics.contains(&"duration") {
        out.insert("durations".to_owned(), cells("time", 1.0));
    }
    if metrics.contains(&"distance") {
        out.insert("distances".to_owned(), cells("distance", units.0));
    }
    out.insert("destinations".to_owned(), json!(targets.iter().map(entry).collect::<Vec<_>>()));
    out.insert("sources".to_owned(), json!(sources.iter().map(entry).collect::<Vec<_>>()));
    let mut query = Value::Object(fields);
    query["profile"] = json!(profile);
    query["responseType"] = json!("json");
    out.insert("metadata".to_owned(), metadata(s, query));
    Ok((Value::Object(out), JSON))
}

// ---------------------------------------------------------------- isochrones

/// The values of `range`, or each `interval` up to the first one.
fn ranges(fields: &Map<String, Value>) -> Result<Vec<f64>, Failure> {
    let s = Service::Isochrones;
    let few = |n: f64| {
        let message = || format!("Parameter 'interval' is out of range: Resulting number of {n} isochrones exceeds maximum value of {MAX_INTERVALS}.");
        if n > MAX_INTERVALS as f64 { Err(fail(s, 12, message())) } else { Ok(()) }
    };
    let mut ranges: Vec<f64> = match fields.get("range") {
        None => return Err(missing(s, "range")),
        Some(r) => r.as_array().and_then(|a| a.iter().map(number).collect()).filter(|v: &Vec<f64>| !v.is_empty()).ok_or_else(|| incorrect(s, "range"))?,
    };
    if let Some(interval) = fields.get("interval") {
        let interval = number(interval).filter(|i| *i > 0.0).ok_or_else(|| incorrect(s, "interval"))?;
        let last = ranges[0];
        if interval > last {
            return Err(fail(s, 4, format!("Parameter 'interval={interval}' is out of range. Maximum possible value is {last}.")));
        }
        // Before the list: an interval of 0.000001 would fill the memory.
        few((last / interval).ceil())?;
        ranges = (1..).map(|k| k as f64 * interval).take_while(|v| *v < last).chain([last]).collect();
    }
    ranges.sort_by(f64::total_cmp);
    few(ranges.len() as f64)?;
    Ok(ranges)
}

pub(super) fn isochrones(data: &Routing, profile: &str, costing: &(String, Value), body: &[u8]) -> Answer {
    let s = Service::Isochrones;
    let fields = parameters(
        s,
        body,
        &["locations", "range", "range_type", "interval", "units", "location_type", "attributes", "area_units", "smoothing", "id"],
        &["intersections", "options", "time"],
    )?;
    let centers = points(s, &fields, "locations")?;
    if centers.is_empty() {
        return Err(incorrect(s, "locations"));
    }
    if centers.len() > MAX_ISOCHRONE_LOCATIONS {
        return Err(fail(s, 4, format!("Parameter 'locations={}' is out of range. Maximum possible value is {MAX_ISOCHRONE_LOCATIONS}.", centers.len())));
    }
    let time = match text(&fields, "range_type", "time") {
        Some("time") => true,
        Some("distance") => false,
        _ => return Err(incorrect(s, "range_type")),
    };
    let units = units(s, &fields, "units")?;
    let area_factor = match text(&fields, "area_units", "m") {
        Some("m") => 1.0,
        Some("km") => 1e-6,
        Some("mi") => 1.0 / (MILE_KM * MILE_KM * 1e6),
        _ => return Err(incorrect(s, "area_units")),
    };
    let mut attributes = Vec::new();
    for a in fields.get("attributes").and_then(Value::as_array).into_iter().flatten() {
        match a.as_str() {
            Some("area") => attributes.push("area"),
            Some(other @ ("reachfactor" | "total_pop")) => {
                return Err(fail(s, 3, format!("Parameter 'attributes' with '{other}' is not available in PNeX Atlas.")));
            }
            _ => return Err(incorrect(s, "attributes")),
        }
    }
    let ranges = ranges(&fields)?;
    // The limits of ORS for the cars, and of Valhalla for the others (`max_time_contour` 120 min).
    let driving = profile.starts_with("driving-");
    let max = match (time, driving) {
        (true, true) => 3600.0,
        (true, false) => 7200.0,
        (false, true) => 100_000.0 * units.0 / 1000.0,
        (false, false) => 50_000.0 * units.0 / 1000.0,
    };
    if let Some(v) = ranges.iter().find(|v| **v > max) {
        return Err(fail(s, 4, format!("Parameter 'range={v}' is out of range. Maximum possible value is {max}.")));
    }
    let reverse = match text(&fields, "location_type", "start") {
        Some("start") => false,
        Some("destination") => true,
        _ => return Err(incorrect(s, "location_type")),
    };
    // Minutes or km, as Valhalla.
    let contour = |v: f64| if time { v / 60.0 } else { v / units.0 };
    let mut features = Vec::new();
    for (group, center) in centers.iter().enumerate() {
        for chunk in ranges.chunks(CONTOURS) {
            let contours: Vec<Value> = chunk.iter().map(|v| json!({ if time { "time" } else { "distance" }: contour(*v) })).collect();
            let request = json!({ "locations": [{ "lon": center[0], "lat": center[1] }], "contours": contours, "polygons": true, "reverse": reverse });
            let answer = data.json(Action::Isochrone, Actor::isochrone, &with_costing(request, costing)).map_err(|(code, e)| {
                fail(s, 99, if code == 171 { "Unable to build an isochrone map.".to_owned() } else { format!("Unable to build an isochrone map: {e}") })
            })?;
            for value in chunk {
                let Some(polygon) = of_contour(&answer, contour(*value)) else { continue };
                let mut properties = json!({ "group_index": group, "value": value, "center": position(center) });
                if !attributes.is_empty() {
                    properties["area"] = json!(round(polygon_area(&polygon), 2) * area_factor);
                }
                let coordinates: Vec<Vec<Value>> = polygon.iter().map(|ring| ring.iter().map(position).collect()).collect();
                features.push(json!({ "type": "Feature", "properties": properties, "geometry": { "type": "Polygon", "coordinates": coordinates } }));
            }
        }
    }
    let all = features
        .iter()
        .flat_map(|f| f["geometry"]["coordinates"][0].as_array().cloned().unwrap_or_default())
        .filter_map(|p| Some([p[0].as_f64()?, p[1].as_f64()?]));
    let bbox = bbox_json(bbox(all));
    let mut query = Value::Object(fields);
    query["profile"] = json!(profile);
    Ok((json!({ "type": "FeatureCollection", "bbox": bbox, "features": features, "metadata": metadata(s, query) }), GEOJSON))
}

/// The polygon of this contour. Valhalla omits a contour that is too small, and it writes 2 decimals.
fn of_contour(answer: &Value, contour: f64) -> Option<Vec<Vec<[f64; 2]>>> {
    let features = answer["features"].as_array()?.iter().filter(|f| f["properties"]["contour"].as_f64().is_some_and(|c| (c - contour).abs() < 0.006));
    features.filter_map(|f| largest(&f["geometry"])).max_by(|a, b| ring_area(&a[0]).total_cmp(&ring_area(&b[0])))
}

/// The polygon of a Polygon, or the largest polygon of a MultiPolygon: ORS gives one Polygon per value.
fn largest(geometry: &Value) -> Option<Vec<Vec<[f64; 2]>>> {
    let polygon = |p: &Value| -> Option<Vec<Vec<[f64; 2]>>> {
        p.as_array()?.iter().map(|ring| ring.as_array()?.iter().map(|c| Some([c[0].as_f64()?, c[1].as_f64()?])).collect()).collect()
    };
    match geometry["type"].as_str()? {
        "Polygon" => polygon(&geometry["coordinates"]),
        "MultiPolygon" => geometry["coordinates"].as_array()?.iter().filter_map(polygon).max_by(|a, b| ring_area(&a[0]).total_cmp(&ring_area(&b[0]))),
        _ => None,
    }
}

/// The area of a ring on the sphere of WGS 84, in m².
fn ring_area(ring: &[[f64; 2]]) -> f64 {
    const R: f64 = 6_378_137.0;
    let n = ring.len();
    if n < 3 {
        return 0.0;
    }
    let sum: f64 = (0..n)
        .map(|i| {
            let (a, b, c) = (ring[i], ring[(i + 1) % n], ring[(i + 2) % n]);
            (c[0] - a[0]).to_radians() * b[1].to_radians().sin()
        })
        .sum();
    (sum * R * R / 2.0).abs()
}

fn polygon_area(polygon: &[Vec<[f64; 2]>]) -> f64 {
    polygon.first().map_or(0.0, |outer| ring_area(outer)) - polygon.iter().skip(1).map(|hole| ring_area(hole)).sum::<f64>()
}

// ---------------------------------------------------------------- snap

fn snap(data: &Routing, profile: &str, costing: &(String, Value), body: &[u8], geojson: bool) -> Answer {
    let s = Service::Snap;
    let fields = parameters(s, body, &["locations", "radius", "id"], &[])?;
    let places = points(s, &fields, "locations")?;
    if places.len() > MAX_SNAP_LOCATIONS {
        return Err(fail(s, 4, format!("Parameter 'locations={}' is out of range. Maximum possible value is {MAX_SNAP_LOCATIONS}.", places.len())));
    }
    let radius = match fields.get("radius") {
        None => 350.0,
        Some(r) => number(r).filter(|r| *r >= 0.0).ok_or_else(|| incorrect(s, "radius"))?,
    };
    let snapped = locate(data, costing, &places, Some(radius)).map_err(|(_, e)| fail(s, 99, e))?;
    let mut query = Value::Object(fields);
    query["profile"] = json!(profile);
    query["format"] = json!(if geojson { "geojson" } else { "json" });
    let metadata = metadata(s, query);
    if !geojson {
        let locations: Vec<Value> = snapped.iter().map(|p| p.as_ref().map_or(Value::Null, |p| snapped_json(p, true))).collect();
        return Ok((json!({ "locations": locations, "metadata": metadata }), JSON));
    }
    let features: Vec<Value> = snapped
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            let p = p.as_ref()?;
            let mut properties = snapped_json(p, true);
            let location = properties.as_object_mut()?.remove("location")?;
            properties["source_id"] = json!(i);
            Some(json!({ "type": "Feature", "properties": properties, "geometry": { "type": "Point", "coordinates": location } }))
        })
        .collect();
    let bbox = bbox_json(bbox(snapped.iter().flatten().map(|p| p.point)));
    // As ORS: the GeoJSON of `/snap` has the type of JSON.
    Ok((json!({ "type": "FeatureCollection", "bbox": bbox, "features": features, "metadata": metadata }), JSON))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// At the root, `join` routes `/ors/{*rest}`: the parameter `rest` must not break the parameters of the ORS routes.
    #[tokio::test]
    async fn route_parameters_under_a_wildcard() {
        use tower::ServiceExt;
        let ors = Router::new().nest(
            "/ors",
            Router::new()
                .route("/v2/{profile}", get(|Path(r): Path<Route>| async move { format!("{} {:?}", r.profile, r.format) }))
                .route("/v2/{profile}/{format}", get(|Path(r): Path<Route>| async move { format!("{} {:?}", r.profile, r.format) })),
        );
        let app = Router::new().route("/ors/{*rest}", axum::routing::any_service(ors));
        for (path, expected) in [("/ors/v2/driving-car", "driving-car None"), ("/ors/v2/driving-car/json", "driving-car Some(\"json\")")] {
            let res = app.clone().oneshot(axum::http::Request::get(path).body(axum::body::Body::empty()).unwrap()).await.unwrap();
            assert_eq!(axum::body::to_bytes(res.into_body(), 100).await.unwrap(), expected, "{path}");
        }
    }

    /// 5 points of Heidelberg. 8.682045 × 1e5 is 868204.5: `Math.round` of Java gives 868205, as `f64::round`.
    const POINTS: [[f64; 2]; 5] = [[8.681496, 49.414601], [8.681483, 49.413986], [8.682045, 49.413991], [8.686507, 49.41943], [8.687872, 49.420318]];

    #[test]
    fn polyline_of_ors() {
        assert_eq!(encode(&POINTS), "ghrlHkr~s@xBB?qB_a@{ZqDoG");
        // With a height: 1 m, then 0.5 m less.
        assert_eq!(encode(&[[0.0, 0.0, 1.0], [0.0, 0.0, 0.5]]), "??gE??bB");
        let back = decode("ghrlHkr~s@xBB?qB_a@{ZqDoG", 1e5);
        assert_eq!(back.len(), 5);
        assert!((back[3][0] - 8.68651).abs() < 1e-9 && (back[3][1] - 49.41943).abs() < 1e-9, "{back:?}");
    }

    fn polyline6(points: &[[f64; 2]]) -> String {
        // The same algorithm as `encode`, with precision 6.
        let scaled: Vec<[f64; 2]> = points.iter().map(|p| [p[0] * 10.0, p[1] * 10.0]).collect();
        encode(&scaled)
    }

    #[test]
    fn a_trip_of_valhalla_as_a_route_of_ors() {
        let leg = |points: &[[f64; 2]], names: [&str; 2], length: f64| {
            json!({
                "shape": polyline6(points),
                "summary": { "length": length, "time": 60.04 },
                "maneuvers": [
                    { "type": 2, "street_names": [names[0]], "length": length, "time": 60.04, "begin_shape_index": 0, "end_shape_index": 1, "bearing_after": 180 },
                    { "type": 10, "street_names": [names[1]], "length": 0.0, "time": 0.0, "begin_shape_index": 1, "end_shape_index": points.len() - 1, "bearing_before": 180, "bearing_after": 90 },
                    { "type": 5, "length": 0.0, "time": 0.0, "begin_shape_index": points.len() - 1, "end_shape_index": points.len() - 1, "bearing_before": 90 },
                ],
            })
        };
        let trip = json!({ "legs": [leg(&POINTS[..3], ["Gerhart-Hauptmann-Straße", "Wielandtstraße"], 0.1094), leg(&POINTS[2..], ["Mönchhofstraße", "Werderplatz"], 0.9202)], "summary": { "has_toll": true } });
        let options = Options { instructions: true, maneuvers: true, warnings: true, geometry: true, html: false, units: (1000.0, "m") };
        let built = build(&trip, &options).unwrap();
        let route = &built.route;
        assert_eq!(route["geometry"], "ghrlHkr~s@xBB?qB_a@{ZqDoG");
        assert_eq!(route["way_points"], json!([0, 2, 4]));
        assert_eq!(route["summary"], json!({ "distance": 1029.6, "duration": 120.0 }));
        let steps = &route["segments"][1]["steps"];
        assert_eq!(steps[0]["instruction"], "Head northeast on Mönchhofstraße");
        assert_eq!(steps[0]["way_points"], json!([2, 3]));
        assert_eq!(steps[0]["maneuver"], json!({ "bearing_before": 0, "bearing_after": 180, "location": [8.682045, 49.413991] }));
        assert_eq!(steps[1]["instruction"], "Turn right onto Werderplatz");
        assert_eq!(steps[2]["instruction"], "Arrive at Werderplatz, on the right");
        assert_eq!(steps[2]["name"], "-");
        assert_eq!(steps[2]["way_points"], json!([4, 4]));
        assert_eq!(steps[2]["maneuver"]["bearing_after"], 0);
        assert_eq!(route["warnings"][0]["code"], 2);
        assert_eq!(route["bbox"], json!([8.681483, 49.413986, 8.687872, 49.420318]));
        // 60 m up to the first place, then 20 m down. The changes below 5 m do not count.
        let mut high = build(&trip, &options).unwrap();
        add_heights(&mut high, &[100.0, 98.0, 160.0, 157.0, 140.04]);
        assert_eq!((&high.route["segments"][0]["ascent"], &high.route["segments"][1]["descent"]), (&json!(60.0), &json!(20.0)));
        assert_eq!((&high.route["summary"]["ascent"], &high.route["summary"]["descent"]), (&json!(60.0), &json!(20.0)));
        assert_eq!(high.route["bbox"], json!([8.681483, 49.413986, 98.0, 8.687872, 49.420318, 160.0]));
        assert_eq!(high.coordinates[4][2], 140.0);
        let km = build(&trip, &Options { units: (1.0, "km"), instructions: false, geometry: false, ..options }).unwrap();
        // As ORS: the sum of the rounded segments, 0.109 + 0.92.
        assert_eq!(km.route["summary"]["distance"], 1.029);
        assert!(km.route.get("segments").is_none() && km.route.get("geometry").is_none() && km.route.get("way_points").is_none());
    }

    #[test]
    fn texts_of_ors() {
        assert_eq!(instruction(7, "Rue X", false, "north", Some(2), ""), "Enter the roundabout and take the 2nd exit onto Rue X");
        assert_eq!(instruction(7, "-", false, "north", None, ""), "Enter the roundabout and take the UNKNOWN exit");
        assert_eq!(instruction(11, "-", false, "southwest", None, ""), "Head southwest");
        assert_eq!(instruction(10, "-", false, "north", None, ", on the left"), "Arrive at your destination, on the left");
        assert_eq!(instruction(12, "A 1", true, "north", None, ""), "Keep left onto <b>A 1</b>");
        assert_eq!(instruction(0, "<img src=x> & Co", true, "north", None, ""), "Turn left onto <b>&lt;img src=x&gt; &amp; Co</b>");
        assert_eq!(ordinal(11), "11");
        assert_eq!(direction(&[0.0, 0.0], &[0.0, -1.0]), "south");
        assert_eq!(direction(&[0.0, 0.0], &[1.0, 1.0]), "northeast");
    }

    #[test]
    fn requests_of_ors() {
        let fields = |v: Value| v.as_object().cloned().unwrap();
        let request = route_request(
            "cycling-road",
            &fields(json!({ "coordinates": [[6.1, 49.6], [6.2, 49.7], [6.3, 49.8]], "radiuses": [100, -1, 5], "preference": "shortest",
                "continue_straight": "true", "bearings": [[90, 20], []], "options": { "avoid_features": ["ferries"], "avoid_polygons": { "type": "Polygon", "coordinates": [[[6, 49], [6.1, 49], [6, 49.1], [6, 49]]] } } })),
        )
        .unwrap();
        let v = &request.valhalla;
        assert_eq!(v["costing"], "bicycle");
        assert_eq!(v["costing_options"]["bicycle"], json!({ "bicycle_type": "Road", "shortest": true, "exclude_ferries": true }));
        assert_eq!(v["locations"][0], json!({ "lon": 6.1, "lat": 49.6, "search_cutoff": 100.0, "type": "break", "heading": 90.0, "heading_tolerance": 20.0 }));
        assert_eq!(v["locations"][1]["type"], "break_through");
        assert!(v["locations"][1].get("search_cutoff").is_none());
        assert_eq!(v["exclude_polygons"].as_array().unwrap().len(), 1);
        assert_eq!(request.radiuses, [Some(100.0), None, Some(5.0)]);
        let code = |profile: &str, v: Value| route_request(profile, &fields(v)).err().map(|Failure(_, code, m)| (code, m));
        assert_eq!(code("driving-car", json!({ "coordinates": [[6.1, 49.6]] })).unwrap().0, 2003);
        assert_eq!(
            code("cycling-road", json!({ "coordinates": [[6.1, 49.6], [6.2, 49.7]], "options": { "avoid_features": ["highways"] } })).unwrap().1,
            "avoid_features - highways is not valid with profile - cycling-road"
        );
        assert_eq!(
            code("driving-car", json!({ "coordinates": [[6.1, 49.6], [6.2, 49.7]], "language": "de" })).unwrap().1,
            "Specified language 'de' is not supported."
        );
        assert_eq!(code("driving-car", json!({ "coordinates": [[6.1, 49.6], [6.2, 49.7]], "radiuses": [1, 2, 3] })).unwrap().0, 2003);
        assert_eq!(code("bus", json!({ "coordinates": [[6.1, 49.6], [6.2, 49.7]] })).unwrap().1, "Parameter 'profile' has incorrect value or format.");
        let many: Vec<_> = (0..=MAX_WAYPOINTS).map(|i| json!([6.0 + i as f64 / 100.0, 49.6])).collect();
        assert_eq!(code("driving-car", json!({ "coordinates": many })).unwrap().0, 2004);
        let p = |body: &str| parameters(Service::Matrix, body.as_bytes(), &["locations"], &["options"]).err().map(|Failure(s, c, m)| (s.as_u16(), c, m));
        assert_eq!(p(r#"{"locations":[],"metric":1}"#).unwrap(), (400, 6011, "Unknown parameter 'metric'.".to_owned()));
        assert_eq!(p(r#"{"options":{}}"#).unwrap().1, 6003);
        assert_eq!(p("{bad").unwrap().1, 6000);
        assert_eq!(p("").unwrap().1, 6001);
    }

    #[test]
    fn values_of_an_isochrone() {
        let of = |v: Value| ranges(v.as_object().unwrap()).map_err(|f| f.1);
        assert_eq!(of(json!({ "range": [600, "300"] })).unwrap(), [300.0, 600.0]);
        assert_eq!(of(json!({ "range": [600], "interval": 250 })).unwrap(), [250.0, 500.0, 600.0]);
        assert_eq!(of(json!({ "range": [600], "interval": 60 })).unwrap().len(), 10);
        // They made a list with no end.
        assert_eq!(of(json!({ "range": [3600], "interval": 1e-9 })), Err(3012));
        assert_eq!(of(json!({ "range": ["inf"], "interval": 1 })), Err(3003));
        assert_eq!(of(json!({ "range": ["nan"] })), Err(3003));
    }

    #[test]
    fn a_contour_keeps_its_value() {
        let square = |side: f64| json!({ "type": "Polygon", "coordinates": [[[0.0, 0.0], [side, 0.0], [side, side], [0.0, 0.0]]] });
        // Valhalla gave no polygon for the contour of 1 minute.
        let answer = json!({ "features": [
            { "properties": { "contour": 10.0 }, "geometry": square(2.0) },
            { "properties": { "contour": 3.33 }, "geometry": square(1.0) },
        ] });
        assert!(of_contour(&answer, 1.0).is_none());
        assert_eq!(of_contour(&answer, 200.0 / 60.0).unwrap()[0][1], [1.0, 0.0]);
        assert_eq!(of_contour(&answer, 10.0).unwrap()[0][1], [2.0, 0.0]);
    }

    #[test]
    fn area_of_a_ring() {
        // 0.01° × 0.01° at the equator.
        let ring = [[0.0, 0.0], [0.01, 0.0], [0.01, 0.01], [0.0, 0.01], [0.0, 0.0]];
        let area = ring_area(&ring);
        // R² × Δλ × (sin φ2 − sin φ1) on the sphere of 6378137 m.
        assert!((area - 1_239_195.0).abs() < 50.0, "{area}");
        let polygon = vec![ring.to_vec(), vec![[0.0, 0.0], [0.005, 0.0], [0.005, 0.005], [0.0, 0.005], [0.0, 0.0]]];
        assert!((polygon_area(&polygon) - area * 0.75).abs() < 1000.0);
        let multi = json!({ "type": "MultiPolygon", "coordinates": [[[[0, 0], [0.001, 0], [0, 0.001], [0, 0]]], [ring]] });
        assert_eq!(largest(&multi).unwrap()[0].len(), 5);
    }
}
