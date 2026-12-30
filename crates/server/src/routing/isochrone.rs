//! `costing: multimodal` of `/isochrone`: the area that the vehicles of the Transit Service reach (`docs/architecture/transit.md` §3.4).

use serde_json::{Value, json};

use super::Routing;
use super::multimodal::{Clock, NO_PATH, NOT_AVAILABLE, far, modes, place, speed};
use crate::contour;
use crate::motis::{self, DETOUR, Transit, show_time};

/// The largest time of a contour, in minutes, and the number of contours: the limits of Valhalla.
const MAX_MINUTES: f64 = 120.0;
const MAX_CONTOURS: usize = 4;
/// The largest side of the grid.
const CELLS: f64 = 1000.0;
/// The smallest cell, in metres.
const CELL: f64 = 50.0;
const DEGREE: f64 = 111_195.0;

/// `Err`: a message of Valhalla, or one that starts with it.
pub(super) fn isochrone(routing: &Routing, transit: &Transit, fields: &Value) -> Result<Value, String> {
    let center = match fields["locations"].as_array().map(Vec::as_slice) {
        Some([one]) => place(one).ok_or("Insufficiently specified required parameter 'locations'")?,
        Some([_, _, ..]) => return Err("Exceeded max locations: 1 with multimodal".into()),
        _ => return Err("Insufficiently specified required parameter 'locations'".into()),
    };
    let contours = fields["contours"].as_array().filter(|c| !c.is_empty()).ok_or("Insufficiently specified required parameter 'contours'")?;
    if contours.len() > MAX_CONTOURS {
        return Err(format!("Exceeded max contours: {MAX_CONTOURS}"));
    }
    let mut limits = Vec::new();
    for c in contours {
        let minutes = c["time"].as_f64().filter(|m| *m > 0.0).ok_or_else(|| format!("{NOT_AVAILABLE}: a contour of multimodal needs a time"))?;
        limits.push((minutes, c["color"].as_str().map(str::to_owned)));
    }
    // As Valhalla: the largest one first.
    limits.sort_by(|a, b| b.0.total_cmp(&a.0));
    let max = limits[0].0;
    if max > MAX_MINUTES {
        return Err(format!("Exceeded max time: {MAX_MINUTES}"));
    }
    let clock = Clock::new(routing, fields, |_| center)?;
    let (options, speed) = (&fields["costing_options"], speed(fields));
    let walk = far(fields) / speed;
    let query = [
        ("one", format!("{},{}", center[0], center[1])),
        ("time", show_time(clock.time)),
        ("arriveBy", clock.arrive_by.to_string()),
        ("maxTravelTime", max.ceil().to_string()),
        ("pedestrianSpeed", speed.to_string()),
        ("maxPreTransitTime", walk.to_string()),
        ("maxPostTransitTime", walk.to_string()),
        ("transitModes", modes(&options["transit"])?),
    ]
    .map(|(name, value)| (name.to_owned(), value));
    let found = motis::reachable(transit, routing, &query).map_err(|e| format!("{NO_PATH}: {e}"))?;

    // `[lat, lon, minutes, longest walk in minutes]`: the person can go all the way on foot from the center.
    let mut places = vec![[center[0], center[1], 0.0, max]];
    for p in found["all"].as_array().into_iter().flatten() {
        let [lat, lon] = motis::position(&p["place"]);
        places.push([lat, lon, p["duration"].as_f64().unwrap_or(max), walk / 60.0]);
    }
    let grid = Grid::new(&places, max, speed / DETOUR * 60.0);
    let is_area = fields["polygons"] == true;
    let mut features = Vec::new();
    for (i, (minutes, color)) in limits.iter().enumerate() {
        let polygons = contour::polygons(&grid.values, grid.width, *minutes, |x, y| grid.place(x, y));
        let color = format!("#{}", color.clone().unwrap_or_else(|| default_color(i, limits.len())));
        let geometry = if is_area {
            json!({ "type": "MultiPolygon", "coordinates": polygons })
        } else {
            json!({ "type": "MultiLineString", "coordinates": polygons.concat() })
        };
        features.push(json!({
            "type": "Feature", "geometry": geometry,
            "properties": {
                "contour": minutes, "metric": "time", "color": color, "fill": color, "fillColor": color,
                "opacity": 0.33, "fillOpacity": 0.33, "fill-opacity": 0.33,
            },
        }));
    }
    let mut out = json!({ "type": "FeatureCollection", "features": features });
    if !fields["id"].is_null() {
        out["id"] = fields["id"].clone();
    }
    Ok(out)
}

/// `getIntervalColor` of Valhalla: from red to green.
fn default_color(i: usize, count: usize) -> String {
    let h = i as f64 * 150.0 / count as f64;
    let (c, m) = (0.5, 0.25);
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let rgb = if h < 60.0 {
        [m + c, m + x, m]
    } else if h < 120.0 {
        [m + x, m + c, m]
    } else {
        [m, m + c, m + x]
    };
    rgb.map(|v| format!("{:02x}", (v * 255.0 + 0.5) as u8)).concat()
}

/// The minutes to each position.
struct Grid {
    values: Vec<f64>,
    width: usize,
    south: f64,
    west: f64,
    /// In degrees: latitude, longitude.
    cell: [f64; 2],
}

impl Grid {
    /// shortcut: the walk after a stop is a circle, not the streets; ask the isochrones of the Router from the last stops if a river
    /// or a motorway makes an area false. `pace` is in metres for one minute, in a straight line.
    fn new(places: &[[f64; 4]], max: f64, pace: f64) -> Grid {
        let edge = |i: usize, pick: fn(f64, f64) -> f64| places.iter().map(|p| p[i]).reduce(pick).unwrap_or_default();
        let (south, north, west, east) = (edge(0, f64::min), edge(0, f64::max), edge(1, f64::min), edge(1, f64::max));
        let meridian = DEGREE * ((south + north) / 2.0).to_radians().cos().max(0.05);
        let margin = max * pace;
        let long = ((north - south) * DEGREE).max((east - west) * meridian) + 2.0 * margin;
        let cell = (long / CELLS).max(CELL);
        // Two more cells on each side: the edge of the grid is out of the area.
        let border = (margin / cell).ceil() + 2.0;
        let size = |degrees: f64, metres: f64| (degrees * metres / cell).ceil() as usize + 2 * border as usize + 1;
        let (width, height) = (size(east - west, meridian), size(north - south, DEGREE));
        let step = [cell / DEGREE, cell / meridian];
        let mut grid = Grid { values: vec![f64::MAX; width * height], width, south: south - border * step[0], west: west - border * step[1], cell: step };
        for [lat, lon, minutes, walk] in places {
            // One more cell: the contour is between two positions.
            let radius = (walk.min(max - minutes) * pace / cell).max(0.0) + 1.5;
            let (x, y) = ((lon - grid.west) / step[1], (lat - grid.south) / step[0]);
            for row in (y - radius).ceil() as usize..=(y + radius).floor() as usize {
                for column in (x - radius).ceil() as usize..=(x + radius).floor() as usize {
                    let far = (column as f64 - x).hypot(row as f64 - y);
                    if far <= radius {
                        // A walk that is too long: the contour stops there.
                        let time = far * cell / pace;
                        let value = if time > *walk { max + time - walk } else { minutes + time };
                        let old = &mut grid.values[row * width + column];
                        *old = old.min(value);
                    }
                }
            }
        }
        // A number and not the infinite: the contour is near the last position of the area.
        grid.values.iter_mut().for_each(|v| *v = v.min(max + 2.0 * cell / pace));
        grid
    }

    fn place(&self, x: f64, y: f64) -> [f64; 2] {
        [self.west + x * self.cell[1], self.south + y * self.cell[0]].map(|v| (v * 1e5).round() / 1e5)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_of_valhalla() {
        assert_eq!((default_color(0, 2), default_color(1, 2)), ("bf4040".to_owned(), "9fbf40".to_owned()));
    }

    #[test]
    fn the_area_around_a_stop() {
        // 80 m for one minute. The stop at 10 km is reached after 20 min, and the person walks 5 min at most from it.
        let grid = Grid::new(&[[49.6, 6.1, 0.0, 30.0], [49.69, 6.1, 20.0, 5.0]], 30.0, 80.0);
        let area = |minutes: f64| {
            let found = contour::polygons(&grid.values, grid.width, minutes, |x, y| grid.place(x, y));
            let metres = DEGREE * DEGREE * 49.6f64.to_radians().cos();
            found.iter().map(|p| contour::shoelace(&p[0]) / 2.0 * metres).collect::<Vec<_>>()
        };
        let circle = |minutes: f64| std::f64::consts::PI * (minutes * 80.0).powi(2);
        for (minutes, circles) in [(10.0, vec![10.0]), (23.0, vec![23.0, 3.0]), (30.0, vec![30.0, 5.0])] {
            let found = area(minutes);
            assert_eq!(found.len(), circles.len(), "{minutes}");
            for (a, c) in found.iter().zip(circles) {
                // One cell of 50 m more is 12 % of a circle of 400 m.
                assert!((a / circle(c) - 1.0).abs() < 0.12, "{minutes}: {a} {}", circle(c));
            }
        }
    }
}
