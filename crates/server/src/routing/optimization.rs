//! The route optimization: the API of `vroom-express` under `/vroom` (`docs/architecture/routing.md` §6.2, D144).
//! Valhalla gives the matrices of the places, then libvroom gives the order of the stops.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::extract::Extension;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Value, json};
use valhalla::Actor;
use valhalla::proto::options::Action;

use super::Routing;
use crate::line::{self, Point};
use crate::live::Live;
use crate::search::read_all_on;

/// The limits of `config.yml` of `vroom-express`, and a smaller one for the places: Valhalla calculates N × N routes.
// shortcut: fixed limits; make them env vars when an operator needs other values.
const MAX_LOCATIONS: usize = 500;
const MAX_VEHICLES: usize = 200;
/// `maxlocations`: the jobs, and two for each shipment. The first solutions of VROOM do not look at the time limit.
const MAX_STOPS: usize = 1000;
const THREADS: u32 = 4;
const EXPLORATION: u32 = 5;
/// The longest search of VROOM: 1000 stops at `x` 5 take up to 113 s (journal `2026-12-29-vroom-vs-vrp.md`).
const MAX_TIMEOUT: Duration = Duration::from_secs(30);
/// Valhalla refuses a matrix of more than 2,500 pairs (`max_matrix_location_pairs`).
const BLOCK: usize = 50;

pub(crate) fn routes() -> Router {
    Router::new().route("/", post(solve)).route("/health", get(|| async { "OK" }))
}

pub(super) async fn solve(
    Extension(data): Extension<Arc<Routing>>,
    geocoder: Option<Extension<Option<Live<crate::Data>>>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let geocoder = geocoder.and_then(|g| g.0);
    // On this thread: `execute` gave it the deadline of the request, and asks it for the reads that failed (D117).
    match optimize(&body, |texts| find(geocoder.as_ref(), &headers, texts), |costing, places| matrix(&data, costing, places), |legs| lines(&data, legs)) {
        Ok(text) => {
            // As `vroom-express`: an input error is 400, the others 500.
            let status = match serde_json::from_str::<Value>(&text).ok().and_then(|v| v["code"].as_u64()) {
                Some(0) => StatusCode::OK,
                Some(2) => StatusCode::BAD_REQUEST,
                _ => StatusCode::INTERNAL_SERVER_ERROR,
            };
            (status, [(header::CONTENT_TYPE, "application/json;charset=utf-8")], text).into_response()
        }
        Err((status, code, message)) => (status, axum::Json(json!({ "code": code, "error": message }))).into_response(),
    }
}

type Failure = (StatusCode, u32, String);

fn input(message: impl Into<String>) -> Failure {
    (StatusCode::BAD_REQUEST, 2, message.into())
}

/// Durations in s and distances in m, from each place to each place.
type Matrix = (Vec<Vec<u32>>, Vec<Vec<u32>>);

/// The costing of the vehicle, and two places `[lon, lat]` with nothing between them.
type Leg = ((String, Value), [[f64; 2]; 2]);

/// Reads the `options` of `vroom-express`, adds the matrices when the problem has none, then solves the problem.
fn optimize(
    body: &[u8],
    find: impl FnOnce(&[String]) -> Result<Vec<Found>, Failure>,
    mut matrix: impl FnMut(&(String, Value), &[[f64; 2]]) -> Result<Matrix, Failure>,
    lines: impl FnOnce(&[Leg]) -> Result<Vec<Vec<Point>>, Failure>,
) -> Result<String, Failure> {
    let mut problem: Value = serde_json::from_slice(body).map_err(|e| input(format!("Invalid JSON object: {e}")))?;
    let options = problem.as_object_mut().ok_or_else(|| input("Invalid JSON object"))?.remove("options").unwrap_or_default();
    let geometry = options["g"].as_bool() == Some(true);
    if options["c"].as_bool() == Some(true) {
        return Err(input("Option c (plan mode) is not available: it needs GLPK, which is GPL-3."));
    }
    if problem["vehicles"].as_array().is_some_and(|v| v.len() > MAX_VEHICLES) {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, 2, format!("Too many vehicles ({MAX_VEHICLES} maximum).")));
    }
    let count = |key: &str| problem[key].as_array().map_or(0, Vec::len);
    if count("jobs") + 2 * count("shipments") > MAX_STOPS {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, 2, format!("Too many stops ({MAX_STOPS} maximum).")));
    }
    replace_addresses(&mut problem, find)?;
    let limit = |key: &str, default: u32, max: u32| options[key].as_u64().map_or(default, |v| v.min(max as u64) as u32);
    let (exploration, threads) = (limit("x", EXPLORATION, 5), limit("t", THREADS, THREADS));
    if problem.get("matrices").is_none() {
        add_matrices(&mut problem, &mut matrix)?;
    }
    // The matrices used a part of the time of the request.
    let mut left = storage::deadline().map_or(MAX_TIMEOUT, |end| end.saturating_duration_since(Instant::now()));
    if geometry {
        // The lines come after the search, in the same time.
        left = left * 3 / 4;
    }
    let timeout = options["l"].as_u64().map_or(MAX_TIMEOUT, Duration::from_secs).min(MAX_TIMEOUT).min(left);
    let settings = vroom::Options { exploration, threads, timeout: Some(timeout) };
    let answer = vroom::solve(&problem.to_string(), &settings);
    if geometry { add_geometry(&problem, &answer, lines) } else { Ok(answer) }
}

/// Option `g`: each route gets its line in `geometry`, a polyline with 5 digits as the one of VROOM.
fn add_geometry(problem: &Value, answer: &str, lines: impl FnOnce(&[Leg]) -> Result<Vec<Vec<Point>>, Failure>) -> Result<String, Failure> {
    let mut answer: Value = serde_json::from_str(answer).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, 1, e.to_string()))?;
    let (mut legs, mut routes) = (Vec::new(), Vec::new());
    for route in answer["routes"].as_array().into_iter().flatten() {
        let vehicle = problem["vehicles"].as_array().into_iter().flatten().find(|v| v["id"] == route["vehicle"]);
        let costing = costing(vehicle.and_then(|v| v["profile"].as_str()).unwrap_or("car"));
        let mut stops: Vec<[f64; 2]> = Vec::new();
        for step in route["steps"].as_array().into_iter().flatten().filter(|s| s["type"] != "break") {
            let at = |i: usize| step["location"][i].as_f64().ok_or_else(|| input("Route geometry request with missing coordinates."));
            stops.push([at(0)?, at(1)?]);
        }
        stops.dedup();
        let first = legs.len();
        // One request for each leg, as the matrix: the vehicle can turn back at a stop, and Valhalla has a limit of places.
        legs.extend(stops.windows(2).map(|w| (costing.clone(), [w[0], w[1]])));
        routes.push((stops.first().map(|s| [s[1], s[0]]), first..legs.len()));
    }
    let lines = lines(&legs)?;
    for (route, (start, legs)) in answer["routes"].as_array_mut().into_iter().flatten().zip(routes) {
        let mut line = lines[legs].concat();
        line.dedup();
        if line.is_empty() {
            line.extend(start);
        }
        route["geometry"] = json!(line::encode(&line, 5));
    }
    Ok(answer.to_string())
}

/// The best Place for an address: position, label and `confidence`.
type Found = Option<([f64; 2], String, f64, bool)>;

/// A Place with a lower `confidence` is not certain: a vehicle must not go there.
const MIN_CONFIDENCE: f64 = 0.8;

/// D158: each `address` (`start_address` and `end_address` of a vehicle) becomes a `location`. If one address is not
/// certain, the problem has no solution.
fn replace_addresses(problem: &mut Value, find: impl FnOnce(&[String]) -> Result<Vec<Found>, Failure>) -> Result<(), Failure> {
    fn each(problem: &mut Value, f: &mut impl FnMut(&mut Value, &str, &str) -> Result<(), Failure>) -> Result<(), Failure> {
        let mut list = |key: &str, f: &mut dyn FnMut(&mut Value) -> Result<(), Failure>| {
            problem.get_mut(key).and_then(Value::as_array_mut).into_iter().flatten().filter(|o| o.is_object()).try_for_each(f)
        };
        list("vehicles", &mut |v| f(v, "start_address", "start").and_then(|_| f(v, "end_address", "end")))?;
        list("jobs", &mut |j| f(j, "address", "location"))?;
        list("shipments", &mut |s| ["pickup", "delivery"].iter().try_for_each(|k| s.get_mut(*k).map_or(Ok(()), |step| f(step, "address", "location"))))
    }
    let mut texts: Vec<String> = Vec::new();
    each(problem, &mut |object, key, location| {
        let Some(address) = object.get(key) else { return Ok(()) };
        let text = address.as_str().filter(|t| !t.trim().is_empty()).ok_or_else(|| input(format!("Invalid {key}: {address}")))?;
        if object.get(location).is_some() {
            return Err(input(format!("Give {key} or {location}, not the two: {text}")));
        }
        texts.push(text.to_owned());
        Ok(())
    })?;
    if texts.is_empty() {
        return Ok(());
    }
    if problem.get("matrices").is_some() {
        return Err(input("An address needs a matrix of the server: remove matrices."));
    }
    texts.sort();
    texts.dedup();
    let found = find(&texts)?;
    let certain = |f: &Found| f.as_ref().filter(|f| f.2 >= MIN_CONFIDENCE && !f.3).map(|f| f.0);
    let wrong: Vec<String> = texts
        .iter()
        .zip(&found)
        .filter(|(_, f)| certain(f).is_none())
        .map(|(text, f)| match f {
            Some((_, label, _, true)) => format!("\"{text}\" (the house number is absent, the best place is \"{label}\")"),
            Some((_, label, confidence, _)) => format!("\"{text}\" (the best place is \"{label}\", confidence {confidence:.2})"),
            None => format!("\"{text}\" (no place)"),
        })
        .collect();
    if !wrong.is_empty() {
        return Err(input(format!("Addresses that are not certain: {}", wrong.join(", "))));
    }
    each(problem, &mut |object, key, location| {
        let text = object.as_object_mut().and_then(|o| o.remove(key));
        if let Some(i) = text.and_then(|t| texts.binary_search_by(|x| x.as_str().cmp(t.as_str().unwrap_or(""))).ok()) {
            object[location] = json!(certain(&found[i]));
        }
        Ok(())
    })
}

/// The search of the Geocoder for each address, on half of the cores.
fn find(geocoder: Option<&Live<crate::Data>>, headers: &HeaderMap, texts: &[String]) -> Result<Vec<Found>, Failure> {
    let live = geocoder.ok_or_else(|| input("An address needs the Geocoder, and this server has only the Router."))?;
    let data = live.get().ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, 3, "the Geocoder loads its data".to_owned()))?;
    let threads = (std::thread::available_parallelism().map_or(2, |n| n.get()) / 2).max(1);
    Ok(read_all_on(threads, texts, |text| {
        let query = [("text".to_owned(), text.clone()), ("size".to_owned(), "1".to_owned())];
        let (_, axum::Json(body)) = crate::search_chain(&data, headers, &query);
        let f = body["features"].get(0)?;
        let position = |i: usize| f["geometry"]["coordinates"][i].as_f64();
        let p = &f["properties"];
        Some((
            [position(0)?, position(1)?],
            p["label"].as_str().unwrap_or("").to_owned(),
            p["confidence"].as_f64().unwrap_or(0.0),
            crate::search::other_number(text, p),
        ))
    }))
}

/// The places of the vehicles, the jobs and the shipments: each one gets the `location_index` of its `location`.
fn add_matrices(problem: &mut Value, matrix: &mut impl FnMut(&(String, Value), &[[f64; 2]]) -> Result<Matrix, Failure>) -> Result<(), Failure> {
    let mut places: Vec<[f64; 2]> = Vec::new();
    let mut index = |object: &mut Value, key: &str, index_key: &str| -> Result<(), Failure> {
        let Some(location) = object.get(key) else { return Ok(()) };
        let point = match location.as_array().map(|a| a.iter().map(Value::as_f64).collect::<Option<Vec<_>>>()) {
            Some(Some(p)) if p.len() == 2 && p[0].abs() <= 180.0 && p[1].abs() <= 90.0 => [p[0], p[1]],
            _ => return Err(input(format!("Invalid {key}: {location}"))),
        };
        let i = places.iter().position(|p| *p == point).unwrap_or_else(|| {
            places.push(point);
            places.len() - 1
        });
        object[index_key] = json!(i);
        Ok(())
    };
    let mut profiles = BTreeMap::new();
    for vehicle in problem.get_mut("vehicles").and_then(Value::as_array_mut).into_iter().flatten() {
        index(vehicle, "start", "start_index")?;
        index(vehicle, "end", "end_index")?;
        profiles.insert(vehicle["profile"].as_str().unwrap_or("car").to_owned(), ());
    }
    for job in problem.get_mut("jobs").and_then(Value::as_array_mut).into_iter().flatten() {
        index(job, "location", "location_index")?;
    }
    for shipment in problem.get_mut("shipments").and_then(Value::as_array_mut).into_iter().flatten() {
        for step in ["pickup", "delivery"] {
            if let Some(step) = shipment.get_mut(step) {
                index(step, "location", "location_index")?;
            }
        }
    }
    if places.len() > MAX_LOCATIONS {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, 2, format!("Too many locations ({MAX_LOCATIONS} maximum).")));
    }
    let mut matrices = serde_json::Map::new();
    // `car` and `driving` are one costing, thus one matrix.
    let mut known: Vec<((String, Value), Value)> = Vec::new();
    for profile in profiles.into_keys() {
        let costing = costing(&profile);
        let found = match known.iter().find(|(c, _)| *c == costing) {
            Some((_, found)) => found.clone(),
            None => {
                let (durations, distances) = matrix(&costing, &places)?;
                let found = json!({ "durations": durations, "distances": distances });
                known.push((costing, found.clone()));
                found
            }
        };
        matrices.insert(profile, found);
    }
    problem["matrices"] = Value::Object(matrices);
    Ok(())
}

/// The VROOM profile as a Valhalla costing and its options. The ORS profiles (`/ors/optimization`) and the names of
/// Valhalla also work.
fn costing(profile: &str) -> (String, Value) {
    let name = match profile {
        "car" | "driving" => "auto",
        "hgv" => "truck",
        "bike" | "cycling" => "bicycle",
        "foot" | "walking" => "pedestrian",
        other => other,
    };
    super::ors::costing(name).unwrap_or_else(|| (name.to_owned(), json!({})))
}

/// The sources and the targets of one block. On a bicycle and on foot, Valhalla does one search from each source for all its
/// targets if there are 5 sources or less: 200 places take 5 s, not more than 30 s. For a car, this search gives incorrect
/// times for a place on a track, and Valhalla does not use it.
fn block(costing: &str, places: usize) -> (usize, usize) {
    if ["bicycle", "pedestrian"].contains(&costing) { (1, places) } else { (BLOCK, BLOCK) }
}

/// The matrix of Valhalla in blocks: an Actor answers one block. They use half of the cores at most, thus the
/// other requests always have an Actor. No block starts after the deadline of the request.
fn matrix(data: &Routing, (costing, options): &(String, Value), places: &[[f64; 2]]) -> Result<Matrix, Failure> {
    let n = places.len();
    let (height, width) = block(costing, n);
    let blocks: Vec<(usize, usize)> = (0..n).step_by(height).flat_map(|s| (0..n).step_by(width).map(move |t| (s, t))).collect();
    let threads = super::matrix_threads(128 << 20);
    let answers = read_all_on(threads, &blocks, |&(s, t)| {
        if storage::deadline().is_some_and(|end| Instant::now() > end) {
            return Err((StatusCode::SERVICE_UNAVAILABLE, 3, "Routing error: the matrix takes too much time".to_owned()));
        }
        let point = |p: &[f64; 2]| json!({ "lon": p[0], "lat": p[1] });
        let mut costing_options = serde_json::Map::new();
        costing_options.insert(costing.clone(), options.clone());
        let request = json!({
            "sources": places[s..(s + height).min(n)].iter().map(point).collect::<Vec<_>>(),
            "targets": places[t..(t + width).min(n)].iter().map(point).collect::<Vec<_>>(),
            "costing": costing,
            "costing_options": costing_options,
            "units": "kilometers",
        });
        data.json(Action::SourcesToTargets, Actor::matrix, &request).map_err(|(_, e)| (StatusCode::INTERNAL_SERVER_ERROR, 3, format!("Routing error: {e}")))
    });
    let mut durations = vec![vec![0; n]; n];
    let mut distances = vec![vec![0; n]; n];
    for (&(s, t), answer) in blocks.iter().zip(answers) {
        fill(&answer?, s, t, &mut durations, &mut distances)?;
    }
    Ok((durations, distances))
}

/// The line of each leg, on half of the cores.
fn lines(data: &Routing, legs: &[Leg]) -> Result<Vec<Vec<Point>>, Failure> {
    let failed = |e: String| (StatusCode::INTERNAL_SERVER_ERROR, 3, format!("Routing error: {e}"));
    let threads = (std::thread::available_parallelism().map_or(2, |n| n.get()) / 2).max(1);
    let answers = read_all_on(threads, legs, |((costing, options), places)| {
        if storage::deadline().is_some_and(|end| Instant::now() > end) {
            return Err((StatusCode::SERVICE_UNAVAILABLE, 3, "Routing error: the lines take too much time".to_owned()));
        }
        let mut costing_options = serde_json::Map::new();
        costing_options.insert(costing.clone(), options.clone());
        let request = json!({
            "locations": places.map(|p| json!({ "lon": p[0], "lat": p[1] })),
            "costing": costing,
            "costing_options": costing_options,
            "directions_type": "none",
        });
        let answer = data.json(Action::Route, Actor::route, &request).map_err(|(_, e)| failed(e))?;
        answer["trip"]["legs"][0]["shape"].as_str().and_then(|s| line::decode(s, 6)).ok_or_else(|| failed("no line".to_owned()))
    });
    answers.into_iter().collect()
}

/// Copies one block of `sources_to_targets` (verbose form: one object per pair) into the full matrix.
fn fill(block: &Value, s: usize, t: usize, durations: &mut [Vec<u32>], distances: &mut [Vec<u32>]) -> Result<(), Failure> {
    let rows = block["sources_to_targets"].as_array().ok_or_else(|| (StatusCode::INTERNAL_SERVER_ERROR, 3, "Routing error: no matrix".to_owned()))?;
    for (i, row) in rows.iter().enumerate() {
        for (j, cell) in row.as_array().into_iter().flatten().enumerate() {
            let (Some(time), Some(km)) = (cell["time"].as_f64(), cell["distance"].as_f64()) else {
                // As `vroom-express` with a router: a place with no route is an error of the routing.
                return Err((StatusCode::INTERNAL_SERVER_ERROR, 3, format!("Unfound route(s) from location [{}] to [{}]", s + i, t + j)));
            };
            durations[s + i][t + j] = time.round() as u32;
            distances[s + i][t + j] = (km * 1000.0).round() as u32;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A matrix of straight lines: 1 s and 10 m per unit of longitude.
    fn line(_: &(String, Value), places: &[[f64; 2]]) -> Result<Matrix, Failure> {
        let d = |a: &[f64; 2], b: &[f64; 2]| ((a[0] - b[0]).abs() * 1000.0).round() as u32;
        let durations = places.iter().map(|a| places.iter().map(|b| d(a, b)).collect()).collect();
        let distances = places.iter().map(|a| places.iter().map(|b| d(a, b) * 10).collect()).collect();
        Ok((durations, distances))
    }

    /// The two places of each leg.
    fn straight(legs: &[Leg]) -> Result<Vec<Vec<Point>>, Failure> {
        Ok(legs.iter().map(|(_, places)| places.map(|p| [p[1], p[0]]).to_vec()).collect())
    }

    #[test]
    fn a_route_gets_its_line() {
        let body =
            |jobs: &str| format!(r#"{{"vehicles":[{{"id":7,"profile":"bike","start":[2.0,48.0],"end":[2.0,48.0]}}],"jobs":[{jobs}],"options":{{"g":true}}}}"#);
        let line_of = |jobs: &str| {
            let mut asked = Vec::new();
            let answer = optimize(body(jobs).as_bytes(), no_address, line, |legs| {
                asked = legs.iter().map(|l| l.0.0.clone()).collect();
                straight(legs)
            });
            let answer: Value = serde_json::from_str(&answer.unwrap()).unwrap();
            (line::decode(answer["routes"][0]["geometry"].as_str().unwrap(), 5).unwrap(), asked)
        };
        let (points, asked) = line_of(r#"{"id":1,"location":[2.001,48.0]},{"id":2,"location":[2.001,48.0]}"#);
        assert_eq!(points, [[48.0, 2.0], [48.0, 2.001], [48.0, 2.0]]);
        assert_eq!(asked, ["bicycle", "bicycle"]);
        // All the stops are at the depot.
        assert_eq!(line_of(r#"{"id":1,"location":[2.0,48.0]}"#), (vec![[48.0, 2.0]], vec![]));
        let own = r#"{"vehicles":[{"id":1,"start_index":0}],"jobs":[{"id":1,"location_index":1}],"matrices":{"car":{"durations":[[0,1],[1,0]]}},"options":{"g":true}}"#;
        assert_eq!(optimize(own.as_bytes(), no_address, line, straight).unwrap_err().0, StatusCode::BAD_REQUEST);
        // An error of VROOM stays the one of VROOM.
        let wrong = optimize(br#"{"vehicles":[],"options":{"g":true}}"#, no_address, line, straight).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&wrong).unwrap()["code"], 2, "{wrong}");
    }

    fn no_address(texts: &[String]) -> Result<Vec<Found>, Failure> {
        panic!("{texts:?}")
    }

    #[test]
    fn addresses_become_locations() {
        let find = |texts: &[String]| {
            let place = |t: &String| match t.as_str() {
                "a" => Some(([2.0, 48.0], "A".to_owned(), 1.0, false)),
                "b" => Some(([2.001, 48.0], "B".to_owned(), 0.8, false)),
                "c" => Some(([3.0, 48.0], "C".to_owned(), 0.6, false)),
                "e" => Some(([3.0, 48.0], "33 E".to_owned(), 0.8, true)),
                _ => None,
            };
            Ok(texts.iter().map(place).collect())
        };
        let body = r#"{"vehicles":[{"id":1,"start_address":"a","end":[2.0,48.0]}],"jobs":[{"id":1,"address":"b"}],"shipments":[{"pickup":{"id":2,"address":"a"},"delivery":{"id":2,"address":"b"}}]}"#;
        let answer: Value = serde_json::from_str(&optimize(body.as_bytes(), find, line, straight).unwrap()).unwrap();
        assert_eq!((&answer["code"], &answer["summary"]["duration"], &answer["summary"]["unassigned"]), (&json!(0), &json!(2), &json!(0)), "{answer}");
        let error = |body: &str| optimize(body.as_bytes(), find, line, straight).unwrap_err();
        let e = error(r#"{"vehicles":[{"id":1,"start_address":"a"}],"jobs":[{"id":1,"address":"c"},{"id":2,"address":"d"}]}"#);
        assert_eq!(e.0, StatusCode::BAD_REQUEST);
        assert!(e.2.contains(r#""c" (the best place is "C", confidence 0.60), "d" (no place)"#) && !e.2.contains("\"a\""), "{}", e.2);
        assert!(error(r#"{"vehicles":[],"jobs":[{"id":1,"address":"a","location":[1,1]}]}"#).2.contains("not the two"));
        assert!(error(r#"{"vehicles":[],"jobs":[{"id":1,"address":"e"}]}"#).2.contains(r#""e" (the house number is absent, the best place is "33 E")"#));
        assert!(error(r#"{"vehicles":[],"jobs":[{"id":1,"address":5}]}"#).2.contains("Invalid address"));
    }

    fn solved(body: &str) -> Value {
        serde_json::from_str(&optimize(body.as_bytes(), no_address, line, straight).unwrap()).unwrap()
    }

    #[test]
    fn locations_get_a_matrix() {
        let answer = solved(
            r#"{"vehicles":[{"id":1,"start":[2.0,48.0],"end":[2.0,48.0]}],
                "jobs":[{"id":10,"location":[2.003,48.0]},{"id":11,"location":[2.001,48.0]}],
                "shipments":[{"pickup":{"id":20,"location":[2.002,48.0]},"delivery":{"id":21,"location":[2.004,48.0]}}],
                "options":{"x":2}}"#,
        );
        assert_eq!(answer["code"], 0, "{answer}");
        assert_eq!(answer["summary"]["unassigned"], 0);
        // Out to 2.004 and back: 8 s and 80 m.
        assert_eq!(answer["summary"]["duration"], 8);
        assert_eq!(answer["summary"]["distance"], 80);
        let ids: Vec<_> = answer["routes"][0]["steps"].as_array().unwrap().iter().filter_map(|s| s["id"].as_u64()).collect();
        // Several orders cost 8: all the stops, and the pickup before its delivery.
        assert_eq!(ids.len(), 4);
        assert!(ids.iter().position(|&i| i == 20) < ids.iter().position(|&i| i == 21), "{ids:?}");
        // The answer keeps the locations of the request.
        assert_eq!(answer["routes"][0]["steps"][0]["location"], json!([2.0, 48.0]));
    }

    #[test]
    fn one_place_has_one_index() {
        let mut problem = json!({"vehicles":[{"id":1,"start":[1.0,1.0],"end":[1.0,1.0],"profile":"bike"}],"jobs":[{"id":1,"location":[1.0,1.0]}]});
        let mut asked = Vec::new();
        add_matrices(&mut problem, &mut |costing: &(String, Value), places: &[[f64; 2]]| {
            asked.push((costing.0.clone(), places.len()));
            line(costing, places)
        })
        .unwrap();
        assert_eq!(asked, [("bicycle".to_owned(), 1)]);
        assert_eq!(problem["jobs"][0]["location_index"], 0);
        assert_eq!(problem["matrices"]["bike"]["durations"], json!([[0]]));
        // No `"shipments": null`: VROOM refuses it.
        assert_eq!(problem.get("shipments"), None);
    }

    #[test]
    fn errors_as_vroom_express() {
        let failure = |body: &str| optimize(body.as_bytes(), no_address, line, straight).unwrap_err();
        assert_eq!(failure("{bad").0, StatusCode::BAD_REQUEST);
        assert_eq!(failure(r#"{"vehicles":[],"options":{"c":true}}"#).1, 2);
        assert_eq!(failure(r#"{"vehicles":[{"id":1,"start":[200,1]}]}"#).0, StatusCode::BAD_REQUEST);
        let many = json!({"vehicles":[{"id":1}],"jobs":(0..=MAX_LOCATIONS).map(|i| json!({"id":i,"location":[i as f64 / 1000.0, 0.0]})).collect::<Vec<_>>()});
        assert_eq!(failure(&many.to_string()).0, StatusCode::PAYLOAD_TOO_LARGE);
        // All the jobs are at one place: the number of places is not the limit.
        let jobs: Vec<_> = (0..=MAX_STOPS).map(|i| json!({"id":i,"location":[0.0, 0.0]})).collect();
        assert_eq!(failure(&json!({"vehicles":[{"id":1}],"jobs":jobs}).to_string()).0, StatusCode::PAYLOAD_TOO_LARGE);
        // A problem with its own matrices goes to VROOM with no change, and its error stays the one of VROOM.
        let answer: Value = serde_json::from_str(
            &optimize(
                br#"{"vehicles":[{"id":1,"start_index":0}],"jobs":[{"id":1,"location_index":3}],"matrices":{"car":{"durations":[[0]]}}}"#,
                no_address,
                line,
                straight,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(answer["code"], 2, "{answer}");
    }

    #[test]
    fn blocks_fill_the_matrix() {
        assert_eq!((super::block("bicycle", 120), super::block("auto", 120)), ((1, 120), (50, 50)));
        let block = json!({"sources_to_targets":[[{"time":12.4,"distance":0.5}],[{"time":null,"distance":null}]]});
        let (mut durations, mut distances) = (vec![vec![0; 52]; 52], vec![vec![0; 52]; 52]);
        let err = fill(&block, 50, 1, &mut durations, &mut distances).unwrap_err();
        assert_eq!((durations[50][1], distances[50][1]), (12, 500));
        assert_eq!(err.1, 3);
        assert!(err.2.contains("[51] to [1]"), "{}", err.2);
    }
}
