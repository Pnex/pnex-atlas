//! The lines of the requests: encoded polylines, distances and positions.

/// Latitude and longitude.
pub(crate) type Point = [f64; 2];

/// In metres, on the sphere of Valhalla. `geolib_distance` rounds to 1 m: this is too much for the short steps of a road.
pub(crate) fn distance(a: Point, b: Point) -> f64 {
    let half = |i: usize| ((b[i] - a[i]).to_radians() / 2.0).sin().powi(2);
    let h = half(0) + a[0].to_radians().cos() * b[0].to_radians().cos() * half(1);
    2.0 * h.sqrt().min(1.0).asin() * 6_378_160.0
}

/// The direction from `a` to `b`, in degrees from the north.
pub(crate) fn bearing(a: Point, b: Point) -> f64 {
    let ([la, oa], [lb, ob]) = (a.map(f64::to_radians), b.map(f64::to_radians));
    let y = (ob - oa).sin() * lb.cos();
    y.atan2(la.cos() * lb.sin() - la.sin() * lb.cos() * (ob - oa).cos()).to_degrees()
}

/// The point at `m` metres from `a` in the direction `bearing`. The longitude can go past 180: the lines stay in one piece.
pub(crate) fn destination(a: Point, bearing: f64, m: f64) -> Point {
    let ([lat, lon], b, d) = (a.map(f64::to_radians), bearing.to_radians(), m / 6_378_160.0);
    let sin = lat.sin() * d.cos() + lat.cos() * d.sin() * b.cos();
    let east = (b.sin() * d.sin() * lat.cos()).atan2(d.cos() - lat.sin() * sin);
    [sin.asin().to_degrees(), (lon + east).to_degrees()]
}

/// The distance in metres from the first point to each point, on the line.
pub(crate) fn ranges(points: &[Point]) -> Vec<f64> {
    let mut sum = 0.0;
    let mut out = vec![0.0];
    for w in points.windows(2) {
        sum += distance(w[0], w[1]);
        out.push(sum);
    }
    out
}

/// One point at each `step` metres of the line, then the last point.
pub(crate) fn resample(points: &[Point], step: f64) -> Vec<Point> {
    let (at, mut out, mut next) = (ranges(points), Vec::new(), 0.0);
    for (i, w) in points.windows(2).enumerate() {
        while next < at[i + 1] {
            let part = (next - at[i]) / (at[i + 1] - at[i]);
            out.push([0, 1].map(|k| w[0][k] + part * (w[1][k] - w[0][k])));
            next += step;
        }
    }
    out.extend(points.last());
    out
}

/// The encoded polyline of Google, with 5 or 6 digits. `None`: the text is not complete.
pub(crate) fn decode(line: &str, digits: i32) -> Option<Vec<Point>> {
    let (mut bytes, mut last, mut out) = (line.bytes().peekable(), [0i64; 2], Vec::new());
    while bytes.peek().is_some() {
        for value in &mut last {
            let (mut n, mut shift) = (0i64, 0);
            loop {
                let b = i64::from(bytes.next()?.checked_sub(63)?);
                n |= (b & 0x1f) << shift;
                shift += 5;
                if b < 0x20 {
                    break;
                }
                if shift > 35 {
                    return None;
                }
            }
            *value += if n & 1 == 1 { !(n >> 1) } else { n >> 1 };
        }
        out.push(last.map(|v| v as f64 / 10f64.powi(digits)));
    }
    Some(out)
}

pub(crate) fn encode(points: &[Point], digits: i32) -> String {
    let (mut last, mut out) = ([0i64; 2], String::new());
    for p in points {
        for k in [0, 1] {
            let v = (p[k] * 10f64.powi(digits)).round() as i64;
            let d = v - last[k];
            last[k] = v;
            let mut n = if d < 0 { !(d << 1) } else { d << 1 };
            while n >= 0x20 {
                out.push(((0x20 | (n & 0x1f)) as u8 + 63) as char);
                n >>= 5;
            }
            out.push((n as u8 + 63) as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines() {
        // The example of the documentation of Google.
        let points = decode("_p~iF~ps|U_ulLnnqC_mqNvxq`@", 5).unwrap();
        assert_eq!(points, [[38.5, -120.2], [40.7, -120.95], [43.252, -126.453]]);
        assert_eq!(encode(&points, 5), "_p~iF~ps|U_ulLnnqC_mqNvxq`@");
        assert!(decode("_p~iF", 5).is_none() && decode("~~~~~~~~~~~~", 5).is_none() && decode(" ", 5).is_none());
        let far = [[0.0, 0.0], [0.0, 0.001], [0.0, 0.003]];
        let r = resample(&far, 100.0);
        // 334 m: a point at 0, 100, 200 and 300 m, then the end.
        assert_eq!((r.len(), r[0], r[4]), (5, far[0], far[2]));
        assert!(ranges(&r).windows(2).take(3).all(|w| (w[1] - w[0] - 100.0).abs() < 0.5));
        assert_eq!(resample(&far[..1], 100.0), far[..1]);
    }

    #[test]
    fn a_direction_and_its_end() {
        let (a, b) = ([49.6, 6.1], [50.1, 5.2]);
        let end = destination(a, bearing(a, b), distance(a, b));
        assert!((end[0] - b[0]).abs() < 1e-9 && (end[1] - b[1]).abs() < 1e-9);
        assert!(destination([0.0, 179.9], 90.0, 50_000.0)[1] > 180.0);
    }
}
