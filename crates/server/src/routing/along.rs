//! D157: `/v1/along`, the Places near a route with the time that each one adds (`docs/architecture/run.md` §6.6).
//! The Geocoder finds the Places, and the matrix of the Router gives the times.

use std::sync::Arc;
use std::time::Instant;

use axum::body::Bytes;
use axum::extract::Extension;
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use index::tantivy::DocAddress;
use serde_json::{Value, json};
use valhalla::Actor;
use valhalla::proto::options::Action;

use super::Routing;
use crate::line::{Point, decode, ranges, resample};
use crate::live::Live;
use crate::{Data, accept_language, envelope, http, sanitize, search};

/// The Places that get a time: the nearest ones to the route.
const MAX_PLACES: usize = 500;
/// In km. A longer line has too many cells of the Index.
const MAX_LENGTH: f64 = 2_000.0;
/// In seconds.
const DETOUR: f64 = 300.0;
const MAX_DETOUR: f64 = 1_800.0;
/// The parts of the line that `Line::nearest` skips together.
const CHUNK: usize = 64;
/// The width of a matrix, as `BLOCK` of the optimization, with the end of the route.
const TARGETS: usize = 49;

/// `None` in the first level: the two Services are not in one process.
type OtherService = Option<Extension<Option<Live<Routing>>>>;

pub(crate) async fn along(Extension(data): Extension<Arc<Data>>, router: OtherService, headers: HeaderMap, uri: Uri, body: Bytes) -> Response {
    let mut q = http::query(&uri);
    if !body.is_empty() {
        let Ok(Value::Object(fields)) = serde_json::from_slice(&body) else {
            return envelope(&headers, Default::default(), vec![], vec!["the body is not a JSON object".into()], vec![]).into_response();
        };
        q.extend(fields.into_iter().map(|(k, v)| (k, v.as_str().map_or_else(|| v.to_string(), str::to_owned))));
    }
    let Some(live) = router.and_then(|r| r.0) else {
        return (StatusCode::NOT_IMPLEMENTED, axum::Json(json!({ "error": "this server has no Router" }))).into_response();
    };
    let Some(routing) = live.get() else {
        return (StatusCode::SERVICE_UNAVAILABLE, [(header::RETRY_AFTER, "1")], axum::Json(json!({ "error": "the Router loads its data" }))).into_response();
    };
    answer(&data, &routing, &headers, &q)
}

/// The costing, its usual speed in m/s, and the distance in metres between two anchors.
fn mode(costing: &str) -> Option<(f64, f64)> {
    Some(match costing {
        "auto" | "taxi" | "bus" | "truck" | "motorcycle" => (25.0, 10_000.0),
        "motor_scooter" => (12.0, 4_000.0),
        "bicycle" => (6.0, 2_000.0),
        "pedestrian" => (1.4, 500.0),
        _ => return None,
    })
}

/// The largest number of points of the line, as for `/valhalla/height`. The route from Lisbon to Moscow has about 50,000.
const MAX_POINTS: usize = 100_000;

const OWN: [&str; 4] = ["encoded_polyline", "shape_format", "costing", "max_detour_time"];

fn answer(data: &Data, routing: &Routing, headers: &HeaderMap, q: &[(String, String)]) -> Response {
    let get = |k: &str| q.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    let mut errors = Vec::new();
    let digits = if get("shape_format") == Some("polyline5") { 5 } else { 6 };
    let mut points = get("encoded_polyline").and_then(|l| decode(l, digits)).unwrap_or_default();
    if points.len() < 2 || points.iter().any(|p| p[0].abs() > 90.0 || p[1].abs() > 180.0) {
        errors.push("encoded_polyline must be a line with 2 points or more, as /valhalla/route gives it".to_owned());
    }
    if points.len() > MAX_POINTS {
        errors.push(format!("encoded_polyline has {} points, and the limit is {MAX_POINTS}", points.len()));
        points.truncate(1);
    }
    let costing = get("costing").unwrap_or("auto");
    let mode = mode(costing);
    if mode.is_none() {
        errors.push(format!("'{costing}' is an invalid costing"));
    }
    let limit = match get("max_detour_time").map(str::parse::<f64>) {
        None => DETOUR,
        Some(Ok(t)) if t > 0.0 && t <= MAX_DETOUR => t,
        Some(_) => {
            errors.push(format!("max_detour_time must be a number of seconds from 1 to {MAX_DETOUR}"));
            DETOUR
        }
    };
    let line = Line::new(points);
    let length = line.at.last().copied().unwrap_or(0.0);
    if length > MAX_LENGTH * 1000.0 {
        errors.push(format!("the line has {:.0} km, and the limit is {MAX_LENGTH} km", length / 1000.0));
    }

    // The sanitizers of `/v1/nearby`: the first point takes the place of its point.
    let mut known: Vec<(String, String)> = q.iter().filter(|(k, _)| !OWN.contains(&k.as_str()) && !k.starts_with("point.")).cloned().collect();
    let first = line.points.first().copied().unwrap_or_default();
    known.extend([("point.lat".to_owned(), first[0].to_string()), ("point.lon".to_owned(), first[1].to_string())]);
    let mut s = sanitize::reverse(&known, accept_language(headers), &data.types, &data.defaults(), true);
    s.clean.retain(|k, _| !k.starts_with("point.") && !k.starts_with("boundary.circle."));
    s.clean.insert("costing".into(), json!(costing));
    s.clean.insert("max_detour_time".into(), json!(limit));
    let categories = search::strings(&s.clean, "categories");
    if categories.is_empty() {
        errors.push("categories is necessary, for example categories=amenity:fuel".into());
    }
    s.errors.extend(errors);
    let (Some((speed, step)), true) = (mode, s.errors.is_empty()) else {
        return envelope(headers, s.clean, s.warnings, s.errors, vec![]).into_response();
    };

    // The Place is at half of the detour at most.
    let radius = (limit / 2.0 * speed).max(200.0);
    let mut near = places(data, &s.clean, &categories, &line, radius);
    if near.is_empty() && categories.iter().any(|c| c.contains(':')) && !search::has_osm_tags(data) {
        s.warnings.push("the data has no OSM tag as a category (amenity:fuel): use a category of Pelias (food, health), or newer data".into());
    }
    near.sort_by(|a, b| a.off.total_cmp(&b.off));
    if near.len() > MAX_PLACES {
        s.warnings.push(format!("{} places are near the line: only the {MAX_PLACES} nearest ones have a time", near.len()));
        near.truncate(MAX_PLACES);
    }
    let mut found = match detours(routing, costing, &line, step, near) {
        Ok(found) => found,
        Err(message) => return envelope(headers, s.clean, s.warnings, vec![message], vec![]).into_response(),
    };
    found.retain(|(_, d)| d.time <= limit);
    found.sort_by(|a, b| a.1.time.total_cmp(&b.1.time).then(a.0.along.total_cmp(&b.0.along)));

    let size = s.clean.get("querySize").and_then(Value::as_u64).unwrap_or(20) as usize;
    let searchers: Vec<_> = data.partitions.iter().map(|(reader, _)| reader.searcher()).collect();
    let documents: Vec<_> = found.iter().enumerate().map(|(i, (n, _))| (i, &data.partitions[n.partition].1, &searchers[n.partition], n.address)).collect();
    let (index, stored): (Vec<usize>, Vec<Value>) = search::first(&documents, size).into_iter().unzip();
    let features = search::features(data, &s.clean, &stored, |i, f| {
        let (near, detour) = &found[index[i]];
        let km = |m: f64| index::place::js_numbers(&json!((m / 10.0).round() / 100.0));
        f["properties"]["detour_time"] = json!(detour.time.round() as u64);
        f["properties"]["detour_distance"] = km(detour.distance);
        f["properties"]["distance_from_start"] = km(near.along);
    });
    envelope(headers, s.clean, s.warnings, s.errors, features).into_response()
}

/// The points of the route, with the distance of each one from the start.
struct Line {
    points: Vec<Point>,
    at: Vec<f64>,
}

impl Line {
    fn new(points: Vec<Point>) -> Line {
        let at = ranges(&points);
        Line { points, at }
    }

    /// The point at `m` metres from the start, and the direction of the line there, in degrees from the north.
    fn point(&self, m: f64) -> (Point, f64) {
        let i = self.at.partition_point(|a| *a <= m).clamp(1, self.points.len() - 1);
        let (a, b) = (self.points[i - 1], self.points[i]);
        let long = self.at[i] - self.at[i - 1];
        let part = if long > 0.0 { ((m - self.at[i - 1]) / long).clamp(0.0, 1.0) } else { 0.0 };
        let (north, east) = (b[0] - a[0], (b[1] - a[1]) * a[0].to_radians().cos());
        ([0, 1].map(|k| a[k] + part * (b[k] - a[k])), east.atan2(north).to_degrees().rem_euclid(360.0))
    }

    /// The distance of `p` from the line and the position of its nearest point, in metres. `None`: more than `max`.
    fn nearest(&self, p: Point, max: f64, boxes: &[[f64; 4]]) -> Option<(f64, f64)> {
        const DEGREE: f64 = 111_320.0;
        let scale = p[0].to_radians().cos().max(0.01);
        let (dy, dx) = (max / DEGREE, max / DEGREE / scale);
        let mut best = (max, None);
        for (n, b) in boxes.iter().enumerate() {
            if p[0] < b[0] - dy || p[0] > b[2] + dy || p[1] < b[1] - dx || p[1] > b[3] + dx {
                continue;
            }
            for i in n * CHUNK..((n + 1) * CHUNK).min(self.points.len() - 1) {
                // On a plane around `p`: the error is small at some km.
                let flat = |q: Point| [(q[1] - p[1]) * scale * DEGREE, (q[0] - p[0]) * DEGREE];
                let (a, b) = (flat(self.points[i]), flat(self.points[i + 1]));
                let d = [b[0] - a[0], b[1] - a[1]];
                let long = d[0] * d[0] + d[1] * d[1];
                let part = if long > 0.0 { (-(a[0] * d[0] + a[1] * d[1]) / long).clamp(0.0, 1.0) } else { 0.0 };
                let off = (a[0] + part * d[0]).hypot(a[1] + part * d[1]);
                if off <= best.0 {
                    best = (off, Some(self.at[i] + part * (self.at[i + 1] - self.at[i])));
                }
            }
        }
        best.1.map(|along| (best.0, along))
    }

    /// South, west, north and east of each `CHUNK` segments.
    fn boxes(&self) -> Vec<[f64; 4]> {
        let part = |i: usize| &self.points[i..(i + CHUNK + 1).min(self.points.len())];
        let edges = |points: &[Point]| {
            points.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])])
        };
        (0..self.points.len() - 1).step_by(CHUNK).map(|i| edges(part(i))).collect()
    }
}

struct Near {
    partition: usize,
    address: DocAddress,
    point: Point,
    /// The distance from the line, and the position on the line, in metres.
    off: f64,
    along: f64,
}

/// The Places of the Index at `radius` metres or less from the line.
fn places(data: &Data, clean: &serde_json::Map<String, Value>, categories: &[String], line: &Line, radius: f64) -> Vec<Near> {
    let cells = index::reverse::cells_near(resample(&line.points, 5_000.0).into_iter(), (radius + 2_500.0) / 1000.0);
    let boxes = line.boxes();
    let (layers, sources) = (search::strings(clean, "layers"), search::strings(clean, "sources"));
    let partitions: Vec<_> = data.partitions.iter().enumerate().collect();
    let found = search::read_all(&partitions, |(n, (reader, schema))| {
        let mut filters = Vec::new();
        let codes = search::strings(clean, "boundary.country");
        if !codes.is_empty() {
            filters.push(index::reverse::parent_country(schema, &data.areas.countries(&codes)));
        }
        filters.push(index::search::categories(schema, categories));
        let near = index::reverse::along(&reader.searcher(), schema, &cells, &layers, &sources, &filters).unwrap_or_default();
        near.into_iter()
            .take_while(|_| {
                let late = storage::deadline().is_some_and(|end| Instant::now() > end);
                if late {
                    storage::set_failure();
                }
                !late
            })
            .filter_map(|(point, address)| line.nearest(point, radius, &boxes).map(|(off, along)| Near { partition: *n, address, point, off, along }))
            .collect::<Vec<_>>()
    });
    found.into_iter().flatten().collect()
}

struct Detour {
    /// In seconds.
    time: f64,
    /// In metres.
    distance: f64,
}

/// The route leaves the line at an anchor before the Place, and comes back at an anchor after it. The detour is the
/// difference with the route between the two anchors. A Place with no route goes out of the list.
fn detours(routing: &Routing, costing: &str, line: &Line, step: f64, mut near: Vec<Near>) -> Result<Vec<(Near, Detour)>, String> {
    let end = line.at.last().copied().unwrap_or(0.0);
    let part = |n: &Near| (n.along / step) as usize;
    near.sort_by_key(part);
    let groups: Vec<&[Near]> = near.chunk_by(|a, b| part(a) == part(b)).flat_map(|g| g.chunks(TARGETS)).collect();
    let threads = super::matrix_threads(64 << 20);
    let times = search::read_all_on(threads, &groups, |group| {
        if storage::deadline().is_some_and(|end| Instant::now() > end) {
            storage::set_failure();
            return Ok::<_, String>(Vec::new());
        }
        let first = part(&group[0]) as f64 * step;
        // The direction, else the anchor can go to the other side of a motorway, or to a bridge.
        let anchor = |m: f64| {
            let (p, heading) = line.point(m);
            json!({ "lat": p[0], "lon": p[1], "heading": heading.round() as u64 % 360, "heading_tolerance": 45 })
        };
        let (a, b) = (anchor((first - step).max(0.0)), anchor((first + 2.0 * step).min(end)));
        let places: Vec<Value> = group.iter().map(|n| json!({ "lat": n.point[0], "lon": n.point[1] })).collect();
        let ask = |sources: Value, targets: Value| {
            let request = json!({ "sources": sources, "targets": targets, "costing": costing, "units": "kilometers" });
            routing.json(Action::SourcesToTargets, Actor::matrix, &request).map_err(|(_, e)| format!("the Router gives an error: {e}"))
        };
        let go = ask(json!([a]), places.iter().chain([&b]).cloned().collect())?;
        let back = ask(Value::Array(places), json!([b]))?;
        Ok(differences(&go, &back, group.len()))
    });
    let mut all = Vec::with_capacity(near.len());
    for t in times {
        all.extend(t?);
    }
    Ok(near.into_iter().zip(all).filter_map(|(n, d)| Some((n, d?))).collect())
}

/// `go`: one row, from the first anchor to each Place, then to the last anchor. `back`: one row for each Place.
fn differences(go: &Value, back: &Value, places: usize) -> Vec<Option<Detour>> {
    let cell = |answer: &Value, i: usize, j: usize| {
        let c = &answer["sources_to_targets"][i][j];
        Some((c["time"].as_f64()?, c["distance"].as_f64()? * 1000.0))
    };
    let direct = cell(go, 0, places);
    let of = |i: usize| {
        let (out, back, direct) = (cell(go, 0, i)?, cell(back, i, 0)?, direct?);
        Some(Detour { time: (out.0 + back.0 - direct.0).max(0.0), distance: (out.1 + back.1 - direct.1).max(0.0) })
    };
    (0..places).map(of).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line::distance;

    #[test]
    fn the_nearest_point_of_a_line() {
        // 200 points to the east, then to the north.
        let mut points: Vec<Point> = (0..=100).map(|i| [48.0, 2.0 + f64::from(i) / 1000.0]).collect();
        points.extend((1..=100).map(|i| [48.0 + f64::from(i) / 1000.0, 2.1]));
        let line = Line::new(points);
        let boxes = line.boxes();
        assert_eq!(boxes.len(), 4);
        let (off, along) = line.nearest([48.001, 2.0505], 1_000.0, &boxes).unwrap();
        assert!((off - 111.3).abs() < 1.0 && (along - distance([48.0, 2.0], [48.0, 2.0505])).abs() < 5.0, "{off} {along}");
        // Above the last point, and too far.
        assert_eq!(line.nearest([48.1005, 2.1], 1_000.0, &boxes).unwrap().1, *line.at.last().unwrap());
        assert!(line.nearest([48.05, 2.05], 1_000.0, &boxes).is_none());
        let (p, heading) = line.point(along);
        assert!((p[1] - 2.0505).abs() < 1e-4 && (heading - 90.0).abs() < 0.1);
        assert_eq!(line.point(1e9).0, [48.1, 2.1]);
        assert_eq!(line.point(1e9).1, 0.0);
    }

    #[test]
    fn a_detour_is_a_difference() {
        let c = |t: f64| json!({ "time": t, "distance": t / 100.0 });
        let go = json!({ "sources_to_targets": [[c(100.0), { "time": null, "distance": null }, c(50.0), c(300.0)]] });
        let back = json!({ "sources_to_targets": [[c(260.0)], [c(1.0)], [c(249.0)]] });
        let d = differences(&go, &back, 3);
        assert_eq!(d.iter().map(|d| d.as_ref().map(|d| (d.time, d.distance.round()))).collect::<Vec<_>>(), [Some((60.0, 600.0)), None, Some((0.0, 0.0))]);
    }
}
