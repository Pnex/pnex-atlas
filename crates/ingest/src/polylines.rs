//! Street Places from a polyline file (`0sv`): port of `pelias/polylines` (`stream/*.js`).
//!
//! One line is `{polyline, precision 6}\0{name}\0{name}...`. The longest name wins. The centroid
//! is the point at half the length of the line, with the `@turf/along` arithmetic.

use std::collections::BTreeMap;
use std::io::{self, BufRead};

use admin::AdminIndex;
use geo_types::{Point, Rect, coord};
use model::post::{set_first, strip_urls};
use model::{AddressParts, Gid, Layer, LicenseFamily, Place};

#[derive(Debug, Default, Clone, Copy)]
pub struct Stats {
    pub lines: u64,
    pub places: u64,
}

/// Reads a `0sv` stream and gives each street Place to `emit`. `id` gives the id of a line, from its number.
pub fn read(input: impl BufRead, admin: &AdminIndex, id: impl Fn(usize) -> String, mut emit: impl FnMut(Place)) -> io::Result<Stats> {
    let mut stats = Stats::default();
    for (n, line) in input.split(b'\n').enumerate() {
        let line = line?;
        stats.lines += 1;
        let line = String::from_utf8_lossy(line.strip_suffix(b"\r").unwrap_or(&line)).into_owned();
        let cols: Vec<&str> = line.split('\0').filter(|c| !c.is_empty()).collect();
        let [poly, names @ ..] = cols.as_slice() else { continue };
        if names.is_empty() {
            continue;
        }
        let Some(coords) = decode(poly) else { continue };
        let Some(name) = select_name(names) else { continue };
        // shortcut: `unwrap.js` (coordinates past the poles or the antimeridian) is not ported; valid OSM data never has them.
        let Some(mut p) = to_place(id(n), &name, &coords) else { continue };
        p.parent = admin.hierarchy(p.center.x(), p.center.y(), Layer::Street);
        model::post::apply(&mut p);
        stats.places += 1;
        emit(p);
    }
    Ok(stats)
}

fn to_place(id: String, name: &str, coords: &[[f64; 2]]) -> Option<Place> {
    let [lon, lat] = along(coords, length(coords) / 2.0);
    let (lon, lat) = (round6(lon), round6(lat));
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return None;
    }
    let (mut w, mut s, mut e, mut n) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for c in coords {
        (w, e, s, n) = (w.min(c[0]), e.max(c[0]), s.min(c[1]), n.max(c[1]));
    }
    let mut names = BTreeMap::new();
    set_first(names.entry("default".to_owned()).or_insert_with(Vec::new), name);
    let mut address = AddressParts::default();
    set_first(&mut address.street, name);
    Some(Place {
        gid: Gid { source: "openstreetmap".into(), layer: Layer::Street, id },
        name: names,
        address: Some(address),
        center: Point::new(lon, lat),
        bbox: Some(Rect::new(coord! { x: w, y: s }, coord! { x: e, y: n })),
        parent: Default::default(),
        popularity: 0,
        population: 0,
        category: Vec::new(),
        addendum: Default::default(),
        license: "ODbL-1.0".into(),
        family: LicenseFamily::Odbl,
    })
}

fn round6(x: f64) -> f64 {
    format!("{x:.6}").parse().unwrap_or(x)
}

/// `selectName`: URLs removed, then the longest name (JS length: UTF-16 units; the first on a tie).
fn select_name(names: &[&str]) -> Option<String> {
    let mut best: Option<String> = None;
    for n in names.iter().map(|n| strip_urls(n)) {
        if best.as_ref().is_none_or(|b| n.encode_utf16().count() > b.encode_utf16().count()) {
            best = Some(n);
        }
    }
    best.filter(|b| !b.is_empty())
}

/// `@mapbox/polyline` `toGeoJSON(str, 6)`: `[lon, lat]` points. `None` on a truncated string.
fn decode(s: &str) -> Option<Vec<[f64; 2]>> {
    let b = s.as_bytes();
    let mut i = 0;
    let next = |i: &mut usize| -> Option<i64> {
        let (mut result, mut shift) = (0i64, 0u32);
        loop {
            let byte = i64::from(*b.get(*i)?) - 63;
            *i += 1;
            result += (byte & 0x1f) << shift;
            shift += 5;
            if byte < 0x20 {
                break;
            }
        }
        Some(if result & 1 == 1 { (-result - 1) / 2 } else { result / 2 })
    };
    let (mut lat, mut lon) = (0i64, 0i64);
    let mut out = Vec::new();
    while i < b.len() {
        lat += next(&mut i)?;
        lon += next(&mut i)?;
        out.push([lon as f64 / 1e6, lat as f64 / 1e6]);
    }
    Some(out)
}

/// turf `degreesToRadians` / `radiansToDegrees` (with their modulo).
fn rad(d: f64) -> f64 {
    (d % 360.0) * std::f64::consts::PI / 180.0
}

fn deg(r: f64) -> f64 {
    (r % (2.0 * std::f64::consts::PI)) * 180.0 / std::f64::consts::PI
}

/// turf `earthRadius / 1000`: distances are in kilometres.
const EARTH_KM: f64 = 6371008.8 / 1000.0;

/// `@turf/distance` (haversine).
fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    let (d_lat, d_lon) = (rad(b[1] - a[1]), rad(b[0] - a[0]));
    let (lat1, lat2) = (rad(a[1]), rad(b[1]));
    let h = (d_lat / 2.0).sin().powi(2) + (d_lon / 2.0).sin().powi(2) * lat1.cos() * lat2.cos();
    2.0 * h.sqrt().atan2((1.0 - h).sqrt()) * EARTH_KM
}

fn length(c: &[[f64; 2]]) -> f64 {
    c.windows(2).map(|w| distance(w[0], w[1])).sum()
}

fn bearing(a: [f64; 2], b: [f64; 2]) -> f64 {
    let (lon1, lon2, lat1, lat2) = (rad(a[0]), rad(b[0]), rad(a[1]), rad(b[1]));
    let x = (lon2 - lon1).sin() * lat2.cos();
    let y = lat1.cos() * lat2.sin() - lat1.sin() * lat2.cos() * (lon2 - lon1).cos();
    deg(x.atan2(y))
}

fn destination(o: [f64; 2], dist: f64, bearing: f64) -> [f64; 2] {
    let (lon1, lat1, br) = (rad(o[0]), rad(o[1]), rad(bearing));
    let r = dist / EARTH_KM;
    let lat2 = (lat1.sin() * r.cos() + lat1.cos() * r.sin() * br.cos()).asin();
    let lon2 = lon1 + (br.sin() * r.sin() * lat1.cos()).atan2(r.cos() - lat1.sin() * lat2.sin());
    [deg(lon2), deg(lat2)]
}

/// `@turf/along`: it walks past the distance, then goes back from the next point.
fn along(c: &[[f64; 2]], dist: f64) -> [f64; 2] {
    let mut travelled = 0.0;
    for i in 0..c.len() {
        if dist >= travelled && i == c.len() - 1 {
            break;
        } else if travelled >= dist {
            let overshot = dist - travelled;
            if overshot == 0.0 {
                return c[i];
            }
            return destination(c[i], overshot, bearing(c[i], c[i - 1]) - 180.0);
        } else {
            travelled += distance(c[i], c[i + 1]);
        }
    }
    c[c.len() - 1]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_the_mapbox_example() {
        // `_p~iF~ps|U_ulLnnqC_mqNvxq`@` is [38.5,-120.2],[40.7,-120.95],[43.252,-126.453] at precision 5.
        let c = decode("_p~iF~ps|U_ulLnnqC_mqNvxq`@").unwrap();
        let five: Vec<[f64; 2]> = c.iter().map(|p| [p[0] * 10.0, p[1] * 10.0]).collect();
        assert!((five[2][0] + 126.453).abs() < 1e-9 && (five[2][1] - 43.252).abs() < 1e-9, "{five:?}");
        assert!(decode("_p~iF").is_none());
    }

    #[test]
    fn centroid_is_half_way() {
        let c = [[0.0, 0.0], [0.0, 1.0], [0.0, 3.0]];
        let [lon, lat] = along(&c, length(&c) / 2.0);
        assert!(lon.abs() < 1e-9 && (lat - 1.5).abs() < 1e-9, "{lon} {lat}");
    }

    #[test]
    fn longest_name_first_on_tie() {
        assert_eq!(select_name(&["ab", "Rue", "Xyz"]).as_deref(), Some("Rue"));
        assert_eq!(select_name(&["http://x.y"]), None);
    }
}
