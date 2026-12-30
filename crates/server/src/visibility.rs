//! D160: what a person can see from a point (`docs/architecture/basemap.md` §6.2): `/basemap/visibility` gives the area, and
//! `/basemap/line-of-sight` tells if two points see each other. The Relief has no buildings and no trees.

use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;

use axum::Json;
use axum::extract::Extension;
use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;
use storage::Pmtiles;

use crate::basemap::Basemap;
use crate::context::position;
use crate::height::{files, heights};
use crate::http;
use crate::line::{Point, bearing, destination, distance};

/// The directions of the area, one for each half degree.
const DIRECTIONS: usize = 720;
/// The steps from the center to the edge of the area.
const STEPS: usize = 400;
/// In km.
const RADIUS: f64 = 10.0;
const MAX_RADIUS: f64 = 50.0;
const MAX_LINE: f64 = 300.0;
/// The eyes of a person, in metres above the ground.
const EYES: f64 = 1.7;

/// The drop of the ground below a flat line, in metres. The air bends the light: 13 % of the curve of the Earth.
fn drop(d: f64) -> f64 {
    d * d / (2.0 * 6_371_000.0) * (1.0 - 0.13)
}

fn wrong(message: &str) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": message }))).into_response()
}

fn number(q: &[(String, String)], name: &str, default: f64, range: [f64; 2]) -> Result<f64, Response> {
    let Some((_, text)) = q.iter().find(|(k, _)| k == name) else { return Ok(default) };
    let n = text.trim().parse::<f64>().ok().filter(|n| *n >= range[0] && *n <= range[1]);
    n.ok_or_else(|| wrong(&format!("{name} must be a number from {} to {}", range[0], range[1])))
}

/// The heights at a zoom with images that are not more precise than `step` metres. The sea has no data: its height is 0.
fn ground(files: &[&Pmtiles], points: &[Point], step: f64) -> Result<Vec<f64>, Response> {
    let zoom = (156_543.0 / 2.0 * points[0][0].to_radians().cos().max(0.01) / step).log2().ceil().clamp(0.0, 30.0) as u8;
    let found = heights(files, points, zoom).map_err(|e| match e.kind() {
        io::ErrorKind::InvalidInput => wrong(&e.to_string()),
        _ => {
            eprintln!("read of the Relief: {e}");
            (StatusCode::SERVICE_UNAVAILABLE, [(header::RETRY_AFTER, "1")], Json(json!({ "error": "a read of the Relief failed" }))).into_response()
        }
    })?;
    Ok(found.into_iter().map(|h| h.unwrap_or(0.0)).collect())
}

fn relief(data: &Basemap) -> Result<Vec<&Pmtiles>, Response> {
    let files = files(data);
    if files.is_empty() {
        return Err((StatusCode::NOT_IMPLEMENTED, Json(json!({ "error": "the Basemap has no Relief" }))).into_response());
    }
    Ok(files)
}

pub(crate) async fn area(Extension(data): Extension<Arc<Basemap>>, uri: Uri) -> Response {
    visible_area(&data, &http::query(&uri)).unwrap_or_else(|e| e)
}

fn visible_area(data: &Basemap, q: &[(String, String)]) -> Result<Response, Response> {
    let center = position(q).ok_or_else(|| wrong("lat and lon are necessary: a latitude from -90 to 90 and a longitude from -180 to 180"))?;
    let radius = number(q, "radius", RADIUS, [0.1, MAX_RADIUS])?;
    let eyes = number(q, "height", EYES, [0.0, 1_000.0])?;
    let target = number(q, "target_height", 0.0, [0.0, 1_000.0])?;
    let step = radius * 1000.0 / STEPS as f64;
    let angle = |a: usize| a as f64 * 360.0 / DIRECTIONS as f64;
    // The center, then the middle of each cell.
    let mut points = vec![center];
    for a in 0..DIRECTIONS {
        points.extend((0..STEPS).map(|r| destination(center, angle(a) + 180.0 / DIRECTIONS as f64, (r as f64 + 0.5) * step)));
    }
    let files = relief(data)?;
    // The images of a large area cut the summits: the place of the person needs the precise ones.
    let place = ground(&files, &[center], 1.0)?[0];
    let ground = ground(&files, &points, step)?;
    let above = place.max(ground[0]) + eyes;
    let mut seen = Vec::with_capacity(DIRECTIONS * STEPS);
    for direction in ground[1..].chunks(STEPS) {
        seen.extend(sweep(direction, above, target, step));
    }
    let share = area_share(&seen);
    let corner = |(a, r): (usize, usize)| {
        let [lat, lon] = destination(center, angle(a), r as f64 * step);
        [lon, lat].map(|v| (v * 1e5).round() / 1e5)
    };
    Ok(Json(json!({
        "type": "Feature",
        "geometry": { "type": "MultiPolygon", "coordinates": polygons(&seen, corner) },
        "properties": { "ground": place.round(), "height": eyes, "target_height": target, "radius": radius, "visible": (share * 1000.0).round() / 1000.0 },
    }))
    .into_response())
}

/// For each cell of one direction: true if nothing before it is higher than the line from the eyes to the target.
fn sweep(ground: &[f64], eyes: f64, target: f64, step: f64) -> Vec<bool> {
    let mut highest = f64::MIN;
    let of = |(r, h): (usize, &f64)| {
        let d = (r as f64 + 0.5) * step;
        let slope = |h: f64| (h - drop(d) - eyes) / d;
        let seen = slope(h + target) >= highest;
        highest = highest.max(slope(*h));
        // The place of the person: the polygons need a full center.
        seen || r == 0
    };
    ground.iter().enumerate().map(of).collect()
}

/// The part of the circle that is visible, from 0 to 1. A far cell is larger.
fn area_share(seen: &[bool]) -> f64 {
    let weight = |i: usize| (i % STEPS) as f64 + 0.5;
    let sum: f64 = seen.iter().enumerate().filter(|(_, s)| **s).map(|(i, _)| weight(i)).sum();
    sum / (0..seen.len()).map(weight).sum::<f64>()
}

/// The coordinates of the GeoJSON `MultiPolygon` around the visible cells. A corner is `(direction, step)`.
fn polygons(seen: &[bool], corner: impl Fn((usize, usize)) -> [f64; 2]) -> Vec<Vec<Vec<[f64; 2]>>> {
    let n = seen.len() / STEPS;
    let visible = |a: usize, r: usize| r < STEPS && seen[(a % n) * STEPS + r];
    // The edges between a visible cell and another one, with the visible cell on the left: the outer rings turn
    // counterclockwise, as GeoJSON asks. From a corner, each edge keeps its cell.
    let mut edges: BTreeMap<(usize, usize), Vec<((usize, usize), usize)>> = BTreeMap::new();
    for a in 0..n {
        for r in (0..STEPS).filter(|r| visible(a, *r)) {
            let (next, cell) = ((a + 1) % n, a * STEPS + r);
            let mut add = |from, to| edges.entry(from).or_default().push((to, cell));
            if !visible(a + 1, r) {
                add((next, r), (next, r + 1));
            }
            if !visible(a, r + 1) {
                add((next, r + 1), (a, r + 1));
            }
            if !visible(a + n - 1, r) {
                add((a, r + 1), (a, r));
            }
            if r > 0 && !visible(a, r - 1) {
                add((a, r), (next, r));
            }
        }
    }
    let (mut outer, mut holes) = (Vec::new(), Vec::new());
    while let Some(start) = edges.keys().next().copied() {
        let (mut ring, mut at, mut cell) = (vec![start], start, None);
        let first = edges[&start][0].1;
        while let Some(list) = edges.get_mut(&at) {
            // Two visible cells that touch at a corner only stay in two rings.
            let i = list.iter().position(|e| Some(e.1) == cell).unwrap_or(0);
            let (to, c) = list.swap_remove(i);
            if list.is_empty() {
                edges.remove(&at);
            }
            (at, cell) = (to, Some(c));
            // No corner in the middle of a line to the center.
            if ring.len() > 1 && ring[ring.len() - 1].0 == at.0 && ring[ring.len() - 2].0 == at.0 {
                ring.pop();
            }
            ring.push(at);
            if at == start {
                break;
            }
        }
        let points: Vec<[f64; 2]> = ring.into_iter().map(&corner).collect();
        let size = shoelace(&points);
        if size > 0.0 {
            outer.push((size, vec![points]));
        } else if size < 0.0 {
            // The middle of a visible cell next to the hole: it is in the polygon of the hole.
            let (a, r) = (first / STEPS, first % STEPS);
            let [p, q] = [corner((a, r)), corner(((a + 1) % n, r + 1))];
            holes.push(([(p[0] + q[0]) / 2.0, (p[1] + q[1]) / 2.0], points));
        }
    }
    outer.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (inside, hole) in holes {
        // The smallest polygon around it: a visible island can be in a hole.
        if let Some((_, polygon)) = outer.iter_mut().find(|(_, p)| contains(&p[0], inside)) {
            polygon.push(hole);
        }
    }
    outer.into_iter().map(|(_, polygon)| polygon).collect()
}

/// Positive for a ring that turns counterclockwise.
fn shoelace(ring: &[[f64; 2]]) -> f64 {
    let o = ring[0];
    ring.windows(2).map(|w| (w[0][0] - o[0]) * (w[1][1] - o[1]) - (w[1][0] - o[0]) * (w[0][1] - o[1])).sum()
}

fn contains(ring: &[[f64; 2]], p: [f64; 2]) -> bool {
    let crosses = |w: &&[[f64; 2]]| (w[0][1] > p[1]) != (w[1][1] > p[1]) && p[0] < (w[1][0] - w[0][0]) * (p[1] - w[0][1]) / (w[1][1] - w[0][1]) + w[0][0];
    ring.windows(2).filter(crosses).count() % 2 == 1
}

pub(crate) async fn line(Extension(data): Extension<Arc<Basemap>>, uri: Uri) -> Response {
    line_of_sight(&data, &http::query(&uri)).unwrap_or_else(|e| e)
}

fn line_of_sight(data: &Basemap, q: &[(String, String)]) -> Result<Response, Response> {
    let end = |name: &str| {
        let text = &q.iter().find(|(k, _)| k == name)?.1;
        let (lat, lon) = text.split_once(',')?;
        position(&[("lat".into(), lat.into()), ("lon".into(), lon.into())])
    };
    let (from, to) = end("from").zip(end("to")).ok_or_else(|| wrong("from and to are necessary: a latitude and a longitude, for example from=45.83,6.86"))?;
    let eyes = number(q, "from_height", EYES, [0.0, 1_000.0])?;
    let target = number(q, "to_height", EYES, [0.0, 1_000.0])?;
    let long = distance(from, to);
    if long > MAX_LINE * 1000.0 {
        return Err(wrong(&format!("the distance is {:.0} km, and the limit is {MAX_LINE} km", long / 1000.0)));
    }
    let steps = (long / 20.0).ceil().clamp(1.0, 2_000.0);
    let direction = bearing(from, to);
    let points: Vec<Point> = (0..=steps as usize).map(|i| destination(from, direction, long * i as f64 / steps)).collect();
    let ground = ground(&relief(data)?, &points, long / steps)?;
    let obstacle = obstacle(&ground, eyes, target, long).map(|(i, above)| {
        json!({ "lat": points[i][0], "lon": points[i][1], "distance": (long * i as f64 / steps).round(), "ground": ground[i].round(), "above_line": (above * 10.0).round() / 10.0 })
    });
    Ok(Json(json!({ "visible": obstacle.is_none(), "distance": long.round(), "from": { "ground": ground[0].round(), "height": eyes },
        "to": { "ground": ground[ground.len() - 1].round(), "height": target }, "obstacle": obstacle }))
    .into_response())
}

/// The point that hides the line most, and its height above the line. The two ends hide nothing.
fn obstacle(ground: &[f64], eyes: f64, target: f64, long: f64) -> Option<(usize, f64)> {
    let last = ground.len() - 1;
    let (start, end) = (ground[0] + eyes, ground[last] + target - drop(long));
    let above = |i: usize| {
        let part = i as f64 / last as f64;
        ground[i] - drop(long * part) - (start + part * (end - start))
    };
    (1..last).map(|i| (i, above(i))).filter(|(_, m)| *m > 0.0).max_by(|a, b| a.1.total_cmp(&b.1))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::f64::consts::PI;

    use super::*;

    #[test]
    fn a_hill_hides_the_ground_behind_it() {
        let mut ground = vec![0.0; 100];
        ground[20] = 50.0;
        ground[60] = 500.0;
        let seen = sweep(&ground, 2.0, 0.0, 100.0);
        assert!(seen[..=20].iter().all(|s| *s) && seen[60]);
        assert!(!seen[21] && !seen[59] && !seen[61]);
        // The curve of the Earth: from 2 m above the sea, the horizon is at about 5.4 km.
        let horizon = sweep(&vec![0.0; 200], 2.0, 0.0, 100.0).iter().position(|s| !s).unwrap();
        assert!((50..58).contains(&horizon), "{horizon}");
    }

    #[test]
    fn a_line_between_two_points() {
        assert_eq!(obstacle(&[0.0, 0.0, 0.0], 2.0, 2.0, 1_000.0), None);
        let (i, above) = obstacle(&[0.0, 5.0, 12.0, 0.0, 0.0], 2.0, 2.0, 1_000.0).unwrap();
        assert!(i == 2 && (above - 10.0).abs() < 0.1);
        assert_eq!(obstacle(&[5.0], 2.0, 2.0, 0.0), None);
        // 20 km above the sea: the water hides the line.
        assert!(obstacle(&vec![0.0; 1_000], 2.0, 2.0, 20_000.0).is_some());
    }

    /// On a plane: the direction is an angle from the north.
    fn plane((a, r): (usize, usize)) -> [f64; 2] {
        let angle = a as f64 / 8.0 * 2.0 * PI;
        [r as f64 * angle.sin(), r as f64 * angle.cos()]
    }

    #[test]
    fn polygons_with_holes_and_islands() {
        let mut seen = vec![false; 8 * STEPS];
        let mut set = |a: usize, r: std::ops::Range<usize>, v: bool| seen[a * STEPS + r.start..a * STEPS + r.end].fill(v);
        (0..8).for_each(|a| set(a, 0..10, true));
        // A hole, an island far away, and a cell that touches the edge at a corner only.
        set(7, 4..6, false);
        set(0, 4..6, false);
        set(3, 20..22, true);
        let found = polygons(&seen, plane);
        assert_eq!(found.iter().map(Vec::len).collect::<Vec<_>>(), [1, 2]);
        let size = |ring: &Vec<[f64; 2]>| shoelace(ring) / 2.0;
        // The sum of the areas is the area of the visible cells.
        let cell = |r: f64| ((r + 1.0).powi(2) - r * r) * (2.0 * PI / 8.0).sin() / 2.0;
        let expected: f64 = seen.iter().enumerate().filter(|(_, s)| **s).map(|(i, _)| cell((i % STEPS) as f64)).sum();
        let sum: f64 = found.iter().flatten().map(size).sum();
        assert!((sum - expected).abs() < 1e-6, "{sum} {expected}");
        assert!(size(&found[1][0]) > 0.0 && size(&found[1][1]) < 0.0);
        assert!(found.iter().flatten().all(|ring| ring.first() == ring.last()));
    }

    #[test]
    fn cells_that_touch_at_a_corner() {
        let mut seen = vec![false; 8 * STEPS];
        (0..8).for_each(|a| seen[a * STEPS] = true);
        seen[2 * STEPS + 5] = true;
        seen[3 * STEPS + 6] = true;
        let mut ids: HashMap<usize, usize> = HashMap::new();
        polygons(&seen, plane).iter().for_each(|p| *ids.entry(p.len()).or_default() += 1);
        assert_eq!(ids, HashMap::from([(1, 3)]));
    }
}
