//! A route for a truck when an end is on a street with a limit of weight, height or length. The truck starts or stops at
//! the nearest point that it can reach on the route of a car.

use dioxus_i18n::t;
use serde_json::{Value, json};

use super::directions::{decode, encode, route};
use crate::api;

/// The points that the search tries, in metres from an end.
const STEPS: [f64; 12] = [0.0, 50.0, 100.0, 200.0, 300.0, 500.0, 750.0, 1000.0, 1500.0, 2000.0, 3000.0, 5000.0];
/// The matrix is not exact: the route can refuse its best pair.
const PAIRS: usize = 4;

/// The route, with `gaps`: the part that stays at each end (`metres`, `shape`, `start`). `None`: no route here either.
/// shortcut: two ends only, and 800 km at most (the limit of the matrix); search each end alone for a longer route.
pub(super) async fn near(ends: &[Value]) -> Option<Value> {
    let [from, to] = ends else { return None };
    let car = route(ends, "auto", 0).await.ok()?;
    let line = decode(car["trip"]["legs"][0]["shape"].as_str()?, 6);
    let back: Vec<_> = line.iter().rev().copied().collect();
    let (starts, stops) = (candidates(&line), candidates(&back));
    let places = |all: &[Vec<[f64; 2]>]| all.iter().filter_map(|part| part.last()).map(place).collect::<Vec<_>>();
    let (sources, targets) = (places(&starts), places(&stops));
    let request = json!({ "sources": sources, "targets": targets, "costing": "truck", "verbose": false });
    let matrix = api::post(&api::origin(), "/valhalla/sources_to_targets", request.to_string()).await.ok()?.body;
    for (i, j) in pairs(&matrix["sources_to_targets"]["durations"]).into_iter().take(PAIRS) {
        let Ok(mut body) = route(&[sources[i].clone(), targets[j].clone()], "truck", 0).await else { continue };
        let gap = |end: &Value, part: &[[f64; 2]], start: bool| {
            // The car also starts at a distance from the place.
            let first = [end["lon"].as_f64().unwrap_or(part[0][0]), end["lat"].as_f64().unwrap_or(part[0][1])];
            let part: Vec<_> = std::iter::once(first).chain(part.iter().copied()).collect();
            json!({ "start": start, "metres": length(&part).round(), "shape": encode(&part) })
        };
        let gaps = [(i, gap(from, &starts[i], true)), (j, gap(to, &stops[j], false))];
        body["gaps"] = gaps.into_iter().filter(|(step, _)| *step > 0).map(|(_, gap)| gap).collect();
        return Some(body);
    }
    None
}

/// The texts of the gaps of a route.
pub(super) fn texts(body: &Value) -> Vec<String> {
    let gaps = body["gaps"].as_array().into_iter().flatten();
    let text = |g: &Value| {
        let metres = (g["metres"].as_f64().unwrap_or(0.0) / 10.0).round() as u64 * 10;
        if g["start"] == true { t!("directions-truck-start", metres: metres).to_string() } else { t!("directions-truck-end", metres: metres).to_string() }
    };
    gaps.map(text).collect()
}

fn place(p: &[f64; 2]) -> Value {
    json!({ "lon": p[0], "lat": p[1] })
}

/// The pairs of the matrix that have a route, the nearest ones to the two ends first.
fn pairs(durations: &Value) -> Vec<(usize, usize)> {
    let rows = durations.as_array().into_iter().flatten().enumerate();
    let mut all: Vec<_> =
        rows.flat_map(|(i, row)| row.as_array().into_iter().flatten().enumerate().filter(|(_, d)| d.is_number()).map(move |(j, _)| (i, j))).collect();
    all.sort_by(|a, b| (STEPS[a.0] + STEPS[a.1]).total_cmp(&(STEPS[b.0] + STEPS[b.1])));
    all
}

/// The start of the line to each step, in its first half.
fn candidates(line: &[[f64; 2]]) -> Vec<Vec<[f64; 2]>> {
    let half = length(line) / 2.0;
    STEPS.iter().take_while(|s| **s == 0.0 || **s <= half).map(|s| cut(line, *s)).collect()
}

/// The first `metres` of the line.
fn cut(line: &[[f64; 2]], metres: f64) -> Vec<[f64; 2]> {
    let (mut out, mut left) = (line[..line.len().min(1)].to_vec(), metres);
    for pair in line.windows(2) {
        let step = length(pair);
        if left <= 0.0 {
            break;
        }
        let part = if step > left { left / step } else { 1.0 };
        out.push([0, 1].map(|k| pair[0][k] + (pair[1][k] - pair[0][k]) * part));
        left -= step;
    }
    out
}

/// In metres, on a flat ground: the parts are short.
fn length(line: &[[f64; 2]]) -> f64 {
    const DEGREE: f64 = 111_195.0;
    let step = |p: &[[f64; 2]]| ((p[1][0] - p[0][0]) * p[0][1].to_radians().cos()).hypot(p[1][1] - p[0][1]) * DEGREE;
    line.windows(2).map(step).sum()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn the_nearest_pair_is_first() {
        // The start is closed to 100 m, the end is open.
        let durations = json!([[null, null, null], [null, null, null], [null, 80, 70], [90, 80, 70]]);
        assert_eq!(super::pairs(&durations)[..3], [(2, 1), (2, 2), (3, 0)]);
        assert!(super::pairs(&json!(null)).is_empty());
    }

    #[test]
    fn the_steps_stay_in_the_first_half() {
        // 1112 m to the north.
        let line = [[6.0, 49.0], [6.0, 49.005], [6.0, 49.01]];
        let all = super::candidates(&line);
        assert_eq!(all.len(), 6);
        assert_eq!(all[0], [[6.0, 49.0]]);
        assert!((super::length(&all[5]) - 500.0).abs() < 0.1);
        assert_eq!(super::candidates(&[[6.0, 49.0]]).len(), 1);
    }
}
