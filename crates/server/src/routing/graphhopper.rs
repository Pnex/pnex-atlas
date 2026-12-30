//! The GraphHopper API under `/graphhopper` (`docs/architecture/routing.md` §6.4, D153). Each request becomes a request of
//! the openrouteservice API (`ors.rs`), thus calls of Valhalla. The answer has the JSON of GraphHopper. Atlas copies no code
//! of GraphHopper: only its API is the model.

use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::Extension;
use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde_json::{Map, Value, json};

use super::Routing;
use super::ors::{self, Failure, Relief};
use crate::http;

const COPYRIGHTS: [&str; 2] = ["PNeX Atlas", "OpenStreetMap contributors"];

/// The GraphHopper profiles and their ORS profiles.
const PROFILES: [(&str, &str); 9] = [
    ("car", "driving-car"),
    ("small_truck", "driving-hgv"),
    ("truck", "driving-hgv"),
    ("bike", "cycling-regular"),
    ("racingbike", "cycling-road"),
    ("mtb", "cycling-mountain"),
    ("foot", "foot-walking"),
    ("hike", "foot-hiking"),
    ("wheelchair", "wheelchair"),
];

pub(crate) fn routes() -> Router {
    Router::new()
        .route("/route", get(route_get).post(route_post))
        .route("/isochrone", get(isochrone))
        .route("/matrix", get(matrix_get).post(matrix_post))
        .route("/info", get(info))
        .route("/health", get(|| async { "OK" }))
}

/// One request: the parameters as JSON, from the query (`GET`) or from the body (`POST`).
type Fields = Map<String, Value>;

/// The error of GraphHopper: a message and its hints. GraphHopper gives `400` for an incorrect request and for a point
/// with no road.
fn error(status: StatusCode, message: &str) -> Response {
    let status = if status.is_server_error() { status } else { StatusCode::BAD_REQUEST };
    let body = json!({ "message": message, "hints": [{ "message": message }] });
    (status, [(header::CONTENT_TYPE, "application/json")], body.to_string()).into_response()
}

fn reply(answer: Result<Value, Response>, start: u64) -> Response {
    match answer {
        Ok(mut body) => {
            body["info"] = json!({ "copyrights": COPYRIGHTS, "took": ors::now_ms().saturating_sub(start) });
            ([(header::CONTENT_TYPE, "application/json")], body.to_string()).into_response()
        }
        Err(e) => e,
    }
}

fn from_ors(Failure(status, _, message): Failure) -> Response {
    error(status, &message)
}

fn incorrect(name: &str) -> Response {
    error(StatusCode::BAD_REQUEST, &format!("Parameter '{name}' has an incorrect value"))
}

fn profile(fields: &Fields) -> Result<&'static str, Response> {
    let name = fields.get("profile").and_then(Value::as_str).unwrap_or("car");
    PROFILES.iter().find(|p| p.0 == name).map(|p| p.1).ok_or_else(|| {
        let names: Vec<&str> = PROFILES.iter().map(|p| p.0).collect();
        error(StatusCode::BAD_REQUEST, &format!("The requested profile '{name}' does not exist. Available profiles: [{}]", names.join(", ")))
    })
}

fn flag(fields: &Fields, key: &str, default: bool) -> Result<bool, Response> {
    match fields.get(key) {
        None => Ok(default),
        Some(Value::Bool(b)) => Ok(*b),
        Some(Value::String(s)) if s == "true" || s == "false" => Ok(s == "true"),
        Some(_) => Err(incorrect(key)),
    }
}

fn number(fields: &Fields, key: &str) -> Result<Option<f64>, Response> {
    match fields.get(key) {
        None => Ok(None),
        Some(v) => v.as_f64().or_else(|| v.as_str()?.parse().ok()).filter(|n: &f64| n.is_finite()).map(Some).ok_or_else(|| incorrect(key)),
    }
}

/// The `[lon, lat]` points of a key: `[lon, lat]` arrays in a body, `lat,lon` texts in a query.
fn points(fields: &Fields, key: &str) -> Result<Vec<Value>, Response> {
    let Some(list) = fields.get(key) else { return Ok(Vec::new()) };
    list.as_array()
        .ok_or_else(|| incorrect(key))?
        .iter()
        .map(|p| match p {
            Value::String(s) => match s.split(',').map(|c| c.trim().parse::<f64>().ok()).collect::<Option<Vec<_>>>() {
                Some(c) if c.len() == 2 => Ok(json!([c[1], c[0]])),
                _ => Err(incorrect(key)),
            },
            Value::Array(a) if a.len() >= 2 && a.iter().all(Value::is_number) => Ok(json!([a[0], a[1]])),
            _ => Err(incorrect(key)),
        })
        .collect()
}

/// The parameters of a query. `point`, `from_point`, `to_point` and `out_array` repeat: they become the lists `points`,
/// `from_points`, `to_points` and `out_arrays`, as in a body.
fn query_fields(uri: &Uri) -> Fields {
    let mut fields = Fields::new();
    for (k, v) in http::query(uri) {
        match k.as_str() {
            "point" | "from_point" | "to_point" | "out_array" => {
                let list = fields.entry(format!("{k}s")).or_insert_with(|| json!([]));
                list.as_array_mut().map(|l| l.push(json!(v)));
            }
            _ => {
                fields.insert(k, json!(v));
            }
        }
    }
    fields
}

fn body_fields(body: &[u8]) -> Result<Fields, Response> {
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(fields)) => Ok(fields),
        _ => Err(error(StatusCode::BAD_REQUEST, "Unable to parse JSON request")),
    }
}

// ---------------------------------------------------------------- route

async fn route_get(Extension(data): Extension<Arc<Routing>>, Extension(relief): Extension<Relief>, uri: Uri) -> Response {
    let start = ors::now_ms();
    reply(route(&data, &relief, &query_fields(&uri)), start)
}

async fn route_post(Extension(data): Extension<Arc<Routing>>, Extension(relief): Extension<Relief>, body: Bytes) -> Response {
    let start = ors::now_ms();
    reply(body_fields(&body).and_then(|f| route(&data, &relief, &f)), start)
}

/// The instruction type of ORS as the sign of GraphHopper. The arrival (10) is the end (4) or a via point (5).
fn sign(ors_type: u64, last: bool) -> i64 {
    match ors_type {
        0 => -2,
        1 => 2,
        2 => -3,
        3 => 3,
        4 => -1,
        5 => 1,
        7 => 6,
        9 => -98,
        10 if last => 4,
        10 => 5,
        12 => -7,
        13 => 7,
        // 6 straight, 8 roundabout exit, 11 depart.
        _ => 0,
    }
}

fn route(data: &Routing, relief: &Relief, fields: &Fields) -> Result<Value, Response> {
    let profile = profile(fields)?;
    let coordinates = points(fields, "points")?;
    if coordinates.len() < 2 {
        return Err(error(StatusCode::BAD_REQUEST, "At least 2 points must be specified"));
    }
    let instructions = flag(fields, "instructions", true)?;
    let calc_points = flag(fields, "calc_points", true)?;
    let encoded = flag(fields, "points_encoded", true)?;
    let mut request =
        json!({ "coordinates": coordinates, "instructions": instructions || calc_points, "units": "m", "elevation": flag(fields, "elevation", false)? });
    let locale = fields.get("locale").and_then(Value::as_str).map(str::to_lowercase);
    if let Some(l) = locale.filter(|l| ors::LANGUAGES.contains(&l.as_str())) {
        request["language"] = json!(l);
    }
    let Value::Object(request) = request else { unreachable!() };
    let (answer, _) = ors::route(data, relief, profile, request, "geojson").map_err(from_ors)?;
    let r = &answer["features"][0]["properties"];
    let position = |p: &Value| p.as_array().into_iter().flatten().filter_map(Value::as_f64).collect::<Vec<f64>>();
    let all: Vec<Vec<f64>> = answer["features"][0]["geometry"]["coordinates"].as_array().into_iter().flatten().map(position).collect();
    let line = |list: Vec<Vec<f64>>| if encoded { json!(ors::encode(&list)) } else { json!({ "type": "LineString", "coordinates": list }) };
    let waypoints: Vec<Vec<f64>> = r["way_points"].as_array().into_iter().flatten().filter_map(|i| all.get(i.as_u64()? as usize).cloned()).collect();
    // GraphHopper has no height in the `bbox`.
    let mut bbox = answer["bbox"].as_array().cloned().unwrap_or_default();
    if bbox.len() == 6 {
        bbox.remove(5);
        bbox.remove(2);
    }
    let segments = r["segments"].as_array().cloned().unwrap_or_default();
    let mut path = json!({
        "distance": r["summary"]["distance"].as_f64().unwrap_or(0.0),
        "time": (r["summary"]["duration"].as_f64().unwrap_or(0.0) * 1000.0).round(),
        "weight": r["summary"]["duration"].as_f64().unwrap_or(0.0),
        "transfers": 0,
        "ascend": r["summary"]["ascent"].as_f64().unwrap_or(0.0),
        "descend": r["summary"]["descent"].as_f64().unwrap_or(0.0),
        "points_encoded": encoded,
        "bbox": bbox,
        "legs": [],
        "details": {},
    });
    if calc_points {
        path["points"] = line(all);
        path["snapped_waypoints"] = line(waypoints);
    }
    if instructions {
        let n = segments.len();
        let steps: Vec<Value> = segments
            .iter()
            .enumerate()
            .flat_map(|(i, s)| s["steps"].as_array().cloned().unwrap_or_default().into_iter().map(move |step| (i + 1 == n, step)))
            .map(|(last, s)| {
                let sign = sign(s["type"].as_u64().unwrap_or(6), last);
                let mut i = json!({
                    "distance": s["distance"],
                    "sign": sign,
                    "interval": s["way_points"],
                    "text": s["instruction"],
                    "time": (s["duration"].as_f64().unwrap_or(0.0) * 1000.0).round(),
                    "street_name": s["name"].as_str().filter(|n| *n != "-").unwrap_or(""),
                });
                if let Some(exit) = s.get("exit_number") {
                    i["exit_number"] = exit.clone();
                }
                i
            })
            .collect();
        path["instructions"] = json!(steps);
    }
    Ok(json!({ "hints": {}, "paths": [path] }))
}

// ---------------------------------------------------------------- isochrone

async fn isochrone(Extension(data): Extension<Arc<Routing>>, uri: Uri) -> Response {
    let start = ors::now_ms();
    let fields = query_fields(&uri);
    let answer = || -> Result<Value, Response> {
        let profile = profile(&fields)?;
        let center = points(&fields, "points")?;
        if center.len() != 1 {
            return Err(error(StatusCode::BAD_REQUEST, "Specify exactly one point"));
        }
        let buckets = number(&fields, "buckets")?.unwrap_or(1.0);
        if buckets.fract() != 0.0 || !(1.0..=20.0).contains(&buckets) {
            return Err(incorrect("buckets"));
        }
        let (kind, limit) = match number(&fields, "distance_limit")? {
            Some(d) => ("distance", d),
            None => ("time", number(&fields, "time_limit")?.unwrap_or(600.0)),
        };
        let mut request = json!({ "locations": center, "range": [limit], "range_type": kind, "units": "m" });
        if buckets > 1.0 {
            request["interval"] = json!(limit / buckets);
        }
        if flag(&fields, "reverse_flow", false)? {
            request["location_type"] = json!("destination");
        }
        let (answer, _) = ors::isochrones(&data, profile, &ors::costing(profile).unwrap_or_default(), request.to_string().as_bytes()).map_err(from_ors)?;
        let polygons: Vec<Value> = answer["features"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(bucket, f)| json!({ "type": "Feature", "properties": { "bucket": bucket }, "geometry": f["geometry"] }))
            .collect();
        Ok(json!({ "polygons": polygons }))
    };
    reply(answer(), start)
}

// ---------------------------------------------------------------- matrix

async fn matrix_get(Extension(data): Extension<Arc<Routing>>, uri: Uri) -> Response {
    let start = ors::now_ms();
    reply(matrix(&data, &query_fields(&uri)), start)
}

async fn matrix_post(Extension(data): Extension<Arc<Routing>>, body: Bytes) -> Response {
    let start = ors::now_ms();
    reply(body_fields(&body).and_then(|f| matrix(&data, &f)), start)
}

/// `points`, or `from_points` and `to_points`. `out_arrays` gives `times` (s), `distances` (m) and `weights`.
/// shortcut: an unreachable pair is `null`, as with `fail_fast=false`; add the error of `fail_fast=true` if a client needs it.
fn matrix(data: &Routing, fields: &Fields) -> Result<Value, Response> {
    let profile = profile(fields)?;
    let all = points(fields, "points")?;
    let (from, to) = if all.is_empty() { (points(fields, "from_points")?, points(fields, "to_points")?) } else { (all.clone(), all) };
    if from.is_empty() || to.is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "Specify 'points', or 'from_points' and 'to_points'"));
    }
    let arrays: Vec<String> = match fields.get("out_arrays") {
        None => vec!["times".to_owned()],
        Some(Value::Array(a)) => a.iter().map(|v| v.as_str().map(str::to_owned).ok_or_else(|| incorrect("out_arrays"))).collect::<Result<_, _>>()?,
        Some(_) => return Err(incorrect("out_arrays")),
    };
    if let Some(a) = arrays.iter().find(|a| !["times", "distances", "weights"].contains(&a.as_str())) {
        return Err(error(StatusCode::BAD_REQUEST, &format!("Unknown value '{a}' in 'out_arrays'")));
    }
    let n = from.len();
    let request = json!({
        "locations": from.iter().chain(&to).collect::<Vec<_>>(),
        "sources": (0..n).collect::<Vec<_>>(),
        "destinations": (n..n + to.len()).collect::<Vec<_>>(),
        "metrics": ["duration", "distance"],
        "units": "m",
    });
    let (answer, _) = ors::matrix(data, profile, &ors::costing(profile).unwrap_or_default(), request.to_string().as_bytes()).map_err(from_ors)?;
    let mut out = Map::new();
    for a in arrays {
        // shortcut: the weight is the time, as the default `fastest` weighting of GraphHopper.
        let key = if a == "distances" { "distances" } else { "durations" };
        out.insert(a, answer[key].clone());
    }
    Ok(Value::Object(out))
}

async fn info() -> Response {
    let profiles: Vec<Value> = PROFILES.iter().map(|p| json!({ "name": p.0 })).collect();
    let body = json!({ "bbox": [-180, -90, 180, 90], "profiles": profiles, "version": env!("CARGO_PKG_VERSION"), "features": {} });
    ([(header::CONTENT_TYPE, "application/json")], body.to_string()).into_response()
}

#[cfg(test)]
mod tests {
    #[test]
    fn query_as_graphhopper() {
        let f = super::query_fields(&"/route?point=50.8,4.3&point=50.9,4.4&profile=bike&out_array=times".parse().unwrap());
        assert_eq!(super::points(&f, "points").unwrap(), [serde_json::json!([4.3, 50.8]), serde_json::json!([4.4, 50.9])]);
        assert_eq!(super::profile(&f).unwrap(), "cycling-regular");
        assert_eq!(f["out_arrays"], serde_json::json!(["times"]));
        assert_eq!((super::sign(10, false), super::sign(10, true), super::sign(12, true)), (5, 4, -7));
    }
}
