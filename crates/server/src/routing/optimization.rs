//! The route optimization: the API of `vroom-express` under `/vroom` (`docs/architecture/routing.md` §6.2, D144).
//! Valhalla gives the matrices of the places, then libvroom gives the order of the stops.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::Extension;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Value, json};
use valhalla::Actor;
use valhalla::proto::options::Action;

use super::Routing;

/// The limits of `config.yml` of `vroom-express`, smaller for the places: Valhalla calculates N × N routes.
// shortcut: fixed limits; make them env vars when an operator needs other values.
const MAX_LOCATIONS: usize = 500;
const MAX_VEHICLES: usize = 200;
const THREADS: u32 = 4;
const EXPLORATION: u32 = 5;
/// The longest search of VROOM: 1000 stops at `x` 5 take up to 113 s (journal `2026-12-29-vroom-vs-vrp.md`).
const MAX_TIMEOUT: Duration = Duration::from_secs(30);
/// Valhalla refuses a matrix of more than 2,500 pairs (`max_matrix_location_pairs`).
const BLOCK: usize = 50;

pub(crate) fn routes() -> Router {
    Router::new().route("/", post(solve)).route("/health", get(|| async { "OK" }))
}

async fn solve(Extension(data): Extension<Arc<Routing>>, body: Bytes) -> Response {
    let answer = tokio::task::spawn_blocking(move || optimize(&body, |costing, places| matrix(&data, costing, places))).await;
    match answer {
        Ok(Ok(text)) => {
            // As `vroom-express`: an input error is 400, the others 500.
            let status = match serde_json::from_str::<Value>(&text).ok().and_then(|v| v["code"].as_u64()) {
                Some(0) => StatusCode::OK,
                Some(2) => StatusCode::BAD_REQUEST,
                _ => StatusCode::INTERNAL_SERVER_ERROR,
            };
            (status, [(header::CONTENT_TYPE, "application/json;charset=utf-8")], text).into_response()
        }
        Ok(Err((status, code, message))) => (status, axum::Json(json!({ "code": code, "error": message }))).into_response(),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, axum::Json(json!({ "code": 1, "error": "Internal error" }))).into_response(),
    }
}

type Failure = (StatusCode, u32, String);

fn input(message: impl Into<String>) -> Failure {
    (StatusCode::BAD_REQUEST, 2, message.into())
}

/// Durations in s and distances in m, from each place to each place.
type Matrix = (Vec<Vec<u32>>, Vec<Vec<u32>>);

/// Reads the `options` of `vroom-express`, adds the matrices when the problem has none, then solves the problem.
fn optimize(body: &[u8], mut matrix: impl FnMut(&str, &[[f64; 2]]) -> Result<Matrix, Failure>) -> Result<String, Failure> {
    let mut problem: Value = serde_json::from_slice(body).map_err(|e| input(format!("Invalid JSON object: {e}")))?;
    let options = problem.as_object_mut().ok_or_else(|| input("Invalid JSON object"))?.remove("options").unwrap_or_default();
    if options["g"].as_bool() == Some(true) {
        // shortcut: no geometry; add it with `/route` of Valhalla for each route when a client needs it.
        return Err(input("Option g (geometry) is not available."));
    }
    if options["c"].as_bool() == Some(true) {
        return Err(input("Option c (plan mode) is not available: it needs GLPK, which is GPL-3."));
    }
    if problem["vehicles"].as_array().is_some_and(|v| v.len() > MAX_VEHICLES) {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, 2, format!("Too many vehicles ({MAX_VEHICLES} maximum).")));
    }
    let limit = |key: &str, default: u32, max: u32| options[key].as_u64().map_or(default, |v| v.min(max as u64) as u32);
    let settings = vroom::Options {
        exploration: limit("x", EXPLORATION, 5),
        threads: limit("t", THREADS, THREADS),
        timeout: Some(options["l"].as_u64().map_or(MAX_TIMEOUT, |s| Duration::from_secs(s).min(MAX_TIMEOUT))),
    };
    if problem.get("matrices").is_none() {
        add_matrices(&mut problem, &mut matrix)?;
    }
    Ok(vroom::solve(&problem.to_string(), &settings))
}

/// The places of the vehicles, the jobs and the shipments: each one gets the `location_index` of its `location`.
fn add_matrices(problem: &mut Value, matrix: &mut impl FnMut(&str, &[[f64; 2]]) -> Result<Matrix, Failure>) -> Result<(), Failure> {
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
    for profile in profiles.into_keys() {
        let (durations, distances) = matrix(costing(&profile), &places)?;
        matrices.insert(profile, json!({ "durations": durations, "distances": distances }));
    }
    problem["matrices"] = Value::Object(matrices);
    Ok(())
}

/// The VROOM profile as a Valhalla costing. The names of Valhalla stay the same.
fn costing(profile: &str) -> &str {
    match profile {
        "car" | "driving" => "auto",
        "hgv" => "truck",
        "bike" | "cycling" => "bicycle",
        "foot" | "walking" => "pedestrian",
        other => other,
    }
}

/// The matrix of Valhalla in blocks of 50 × 50 places, in parallel: an Actor answers one block.
fn matrix(data: &Routing, costing: &str, places: &[[f64; 2]]) -> Result<Matrix, Failure> {
    let n = places.len();
    let starts: Vec<usize> = (0..n).step_by(BLOCK).collect();
    let blocks: Vec<(usize, usize)> = starts.iter().flat_map(|&s| starts.iter().map(move |&t| (s, t))).collect();
    let answers: Vec<Result<Value, Failure>> = std::thread::scope(|scope| {
        let threads: Vec<_> = blocks
            .iter()
            .map(|&(s, t)| {
                let point = |p: &[f64; 2]| json!({ "lon": p[0], "lat": p[1] });
                let request = json!({
                    "sources": places[s..(s + BLOCK).min(n)].iter().map(point).collect::<Vec<_>>(),
                    "targets": places[t..(t + BLOCK).min(n)].iter().map(point).collect::<Vec<_>>(),
                    "costing": costing,
                    "units": "kilometers",
                });
                scope.spawn(move || {
                    let routing = |e: valhalla::Error| (StatusCode::INTERNAL_SERVER_ERROR, 3, format!("Routing error: {e}"));
                    let api = Actor::parse_json_api(&request.to_string(), Action::SourcesToTargets).map_err(routing)?;
                    match data.execute(Actor::matrix, &api.options.unwrap_or_default()).map_err(routing)? {
                        valhalla::Response::Json(text) => serde_json::from_str(&text).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, 3, e.to_string())),
                        _ => Err((StatusCode::INTERNAL_SERVER_ERROR, 3, "Routing error: no JSON matrix".to_owned())),
                    }
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap_or_else(|_| Err((StatusCode::INTERNAL_SERVER_ERROR, 1, "Internal error".to_owned())))).collect()
    });
    let mut durations = vec![vec![0; n]; n];
    let mut distances = vec![vec![0; n]; n];
    for (&(s, t), answer) in blocks.iter().zip(answers) {
        fill(&answer?, s, t, &mut durations, &mut distances)?;
    }
    Ok((durations, distances))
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
    fn line(_: &str, places: &[[f64; 2]]) -> Result<Matrix, Failure> {
        let d = |a: &[f64; 2], b: &[f64; 2]| ((a[0] - b[0]).abs() * 1000.0).round() as u32;
        let durations = places.iter().map(|a| places.iter().map(|b| d(a, b)).collect()).collect();
        let distances = places.iter().map(|a| places.iter().map(|b| d(a, b) * 10).collect()).collect();
        Ok((durations, distances))
    }

    fn solved(body: &str) -> Value {
        serde_json::from_str(&optimize(body.as_bytes(), line).unwrap()).unwrap()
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
        add_matrices(&mut problem, &mut |costing: &str, places: &[[f64; 2]]| {
            asked.push((costing.to_owned(), places.len()));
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
        let failure = |body: &str| optimize(body.as_bytes(), line).unwrap_err();
        assert_eq!(failure("{bad").0, StatusCode::BAD_REQUEST);
        assert_eq!(failure(r#"{"vehicles":[],"options":{"g":true}}"#).1, 2);
        assert_eq!(failure(r#"{"vehicles":[{"id":1,"start":[200,1]}]}"#).0, StatusCode::BAD_REQUEST);
        let many = json!({"vehicles":[{"id":1}],"jobs":(0..=MAX_LOCATIONS).map(|i| json!({"id":i,"location":[i as f64 / 1000.0, 0.0]})).collect::<Vec<_>>()});
        assert_eq!(failure(&many.to_string()).0, StatusCode::PAYLOAD_TOO_LARGE);
        // A problem with its own matrices goes to VROOM with no change, and its error stays the one of VROOM.
        let answer: Value = serde_json::from_str(
            &optimize(br#"{"vehicles":[{"id":1,"start_index":0}],"jobs":[{"id":1,"location_index":3}],"matrices":{"car":{"durations":[[0]]}}}"#, line).unwrap(),
        )
        .unwrap();
        assert_eq!(answer["code"], 2, "{answer}");
    }

    #[test]
    fn blocks_fill_the_matrix() {
        let block = json!({"sources_to_targets":[[{"time":12.4,"distance":0.5}],[{"time":null,"distance":null}]]});
        let (mut durations, mut distances) = (vec![vec![0; 52]; 52], vec![vec![0; 52]; 52]);
        let err = fill(&block, 50, 1, &mut durations, &mut distances).unwrap_err();
        assert_eq!((durations[50][1], distances[50][1]), (12, 500));
        assert_eq!(err.1, 3);
        assert!(err.2.contains("[51] to [1]"), "{}", err.2);
    }
}
