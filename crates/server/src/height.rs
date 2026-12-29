//! D156: the route `/height` of Valhalla, with the heights of the Relief of the Basemap (`docs/architecture/routing.md` §6.5).

use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::Extension;
use axum::http::{Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use serde_json::{Map, Value, json};
use storage::Pmtiles;
use tower_http::cors::{Any, CorsLayer};

use crate::basemap::Basemap;
use crate::live::Live;
use crate::{count, http};

pub(crate) const ROUTE: &str = "/valhalla/height";

/// The points of one request, also after `resample_distance`.
const MAX_POINTS: usize = 100_000;

/// The images of the Relief that one request reads. At the zoom 12, a line of 6,000 km has about 1,000 images.
const MAX_IMAGES: usize = 1_000;

/// `skadi.min_resample` of Valhalla, in metres.
const MIN_RESAMPLE: f64 = 10.0;

/// Latitude and longitude.
pub(crate) type Point = [f64; 2];

pub(crate) fn router(live: Live<Basemap>) -> Router {
    let handler = |Extension(data): Extension<Arc<Basemap>>, method: Method, uri: Uri, body: Bytes| async move {
        if method != Method::GET && method != Method::POST {
            return error(StatusCode::METHOD_NOT_ALLOWED, 101, "Try a POST or GET request instead");
        }
        answer(&data, &http::json_request(&uri, &body)).unwrap_or_else(|e| e)
    };
    Router::new()
        .route(ROUTE, axum::routing::any(handler))
        .layer(axum::middleware::from_fn_with_state(live, count::<Basemap>))
        .layer(axum::middleware::from_fn(http::read_body))
        .layer(CorsLayer::new().allow_origin(Any).allow_methods(Any).allow_headers(Any))
}

/// The error of Valhalla.
fn error(status: StatusCode, code: u32, message: &str) -> Response {
    (status, Json(json!({ "error_code": code, "error": message, "status_code": status.as_u16(), "status": status.canonical_reason() }))).into_response()
}

fn wrong(code: u32, message: &str) -> Response {
    error(StatusCode::BAD_REQUEST, code, message)
}

/// A number, or its text: a parameter of the URL is a text.
fn number(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.parse().ok()).filter(|n| n.is_finite())
}

fn answer(data: &Basemap, text: &str) -> Result<Response, Response> {
    let request: Map<String, Value> = serde_json::from_str(text).map_err(|_| wrong(100, "Failed to parse json request"))?;
    let digits = if request.get("shape_format").is_some_and(|f| f == "polyline5") { 5 } else { 6 };
    let encoded = request.get("encoded_polyline").and_then(Value::as_str);
    let mut points = match encoded {
        Some(line) => decode(line, digits).ok_or_else(|| wrong(134, "Failed to parse shape"))?,
        None => match request.get("shape").and_then(Value::as_array) {
            Some(list) => list.iter().map(|p| Some([number(&p["lat"])?, number(&p["lon"])?])).collect::<Option<_>>().unwrap_or_default(),
            None => Vec::new(),
        },
    };
    if points.is_empty() {
        return Err(wrong(312, "Insufficiently specified required parameter 'shape' or 'encoded_polyline'"));
    }
    if points.iter().any(|p| p[0].abs() > 90.0 || p[1].abs() > 180.0) {
        return Err(wrong(134, "Failed to parse shape"));
    }
    let too_many = |n: usize, what: &str| wrong(314, &format!("Too many shape points ({n}{what}). The limit is {MAX_POINTS}"));
    let mut line = encoded.map(str::to_owned);
    if let Some(step) = request.get("resample_distance").and_then(number) {
        if step < MIN_RESAMPLE {
            return Err(wrong(313, &format!("'resample_distance' must be >=  {MIN_RESAMPLE} meters")));
        }
        let expected = (ranges(&points).last().copied().unwrap_or(0.0) / step) as usize;
        if expected >= MAX_POINTS {
            return Err(too_many(expected, " after resampling"));
        }
        points = resample(&points, step);
        line = line.map(|_| encode(&points, digits));
    }
    if points.len() > MAX_POINTS {
        return Err(too_many(points.len(), ""));
    }

    let files = if data.relief.is_empty() { &data.maps } else { &data.relief };
    let files: Vec<&Pmtiles> = files.iter().filter(|m| m.content_type == "image/webp").collect();
    if files.is_empty() {
        return Err(error(StatusCode::NOT_IMPLEMENTED, 107, "Not Implemented: the Basemap has no Relief with WebP images"));
    }
    let heights = heights(&files, &points).map_err(|e| match e.kind() {
        io::ErrorKind::InvalidInput => wrong(314, &e.to_string()),
        _ => {
            eprintln!("read of the Relief: {e}");
            let mut res = error(StatusCode::SERVICE_UNAVAILABLE, 199, "a read of the Relief failed");
            res.headers_mut().insert(header::RETRY_AFTER, header::HeaderValue::from_static("1"));
            res
        }
    })?;

    let precision = request.get("height_precision").and_then(number).filter(|p| [0.0, 1.0, 2.0].contains(p)).unwrap_or(0.0) as i32;
    let round = |h: f64| if precision == 0 { json!(h.round() as i64) } else { json!((h * 10f64.powi(precision)).round() / 10f64.powi(precision)) };
    let heights = heights.into_iter().map(|h| h.map_or(Value::Null, round));
    let mut out = Map::new();
    match line {
        Some(line) => out.insert("encoded_polyline".into(), json!(line)),
        None => out.insert("shape".into(), points.iter().map(|p| json!({ "lat": p[0], "lon": p[1] })).collect()),
    };
    if request.get("range").is_some_and(|r| r == true || r == "true") {
        out.insert("range_height".into(), ranges(&points).iter().zip(heights).map(|(r, h)| json!([round(*r), h])).collect());
    } else {
        out.insert("height".into(), heights.collect());
    }
    if let Some(id) = request.get("id") {
        out.insert("id".into(), id.clone());
    }
    Ok(Json(out).into_response())
}

/// In metres, on the sphere of Valhalla. `geolib_distance` rounds to 1 m: this is too much for the short steps of a road.
fn distance(a: Point, b: Point) -> f64 {
    let half = |i: usize| ((b[i] - a[i]).to_radians() / 2.0).sin().powi(2);
    let h = half(0) + a[0].to_radians().cos() * b[0].to_radians().cos() * half(1);
    2.0 * h.sqrt().min(1.0).asin() * 6_378_160.0
}

/// The distance in metres from the first point to each point, on the line.
fn ranges(points: &[Point]) -> Vec<f64> {
    let mut sum = 0.0;
    let mut out = vec![0.0];
    for w in points.windows(2) {
        sum += distance(w[0], w[1]);
        out.push(sum);
    }
    out
}

/// One point at each `step` metres of the line, then the last point.
fn resample(points: &[Point], step: f64) -> Vec<Point> {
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

/// The height of each point in metres. `None`: the Relief has no data there.
pub(crate) fn heights(files: &[&Pmtiles], points: &[Point]) -> io::Result<Vec<Option<f64>>> {
    let mut found = vec![None; points.len()];
    // The most precise file first. A point that it does not have goes to the next one.
    let mut files = files.to_vec();
    files.sort_by_key(|f| std::cmp::Reverse(f.zooms[1]));
    for file in files {
        let zoom = file.zooms[1];
        let mut images: BTreeMap<(u32, u32), Vec<(usize, [f64; 2])>> = BTreeMap::new();
        for (i, p) in points.iter().enumerate().filter(|(i, _)| found[*i].is_none()) {
            if let Some((image, inside)) = place(zoom, *p) {
                images.entry(image).or_default().push((i, inside));
            }
        }
        if images.len() > MAX_IMAGES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Too many shape points: they are in {} images of the Relief. The limit is {MAX_IMAGES}", images.len()),
            ));
        }
        let mapbox = file.metadata["encoding"] == "mapbox";
        let images: Vec<_> = images.into_iter().collect();
        let read = crate::live::parallel_on(8, &images, |((x, y), inside)| {
            if storage::deadline().is_some_and(|end| std::time::Instant::now() > end) {
                return Err(io::Error::from(io::ErrorKind::TimedOut));
            }
            let Some(bytes) = file.unpacked(zoom, *x, *y)? else { return Ok(Vec::new()) };
            let image = Image::read(&bytes, mapbox)?;
            Ok(inside.iter().map(|(i, at)| (*i, image.height(*at))).collect())
        });
        for part in read {
            part?.into_iter().for_each(|(i, h)| found[i] = Some(h));
        }
    }
    Ok(found)
}

/// The image of a point in the Web Mercator grid, and the position in it from 0 to 1.
fn place(zoom: u8, [lat, lon]: Point) -> Option<((u32, u32), [f64; 2])> {
    // The grid stops there.
    if lat.abs() > 85.051 {
        return None;
    }
    let n = f64::from(1u32.checked_shl(zoom.into())?);
    let x = (lon + 180.0) / 360.0 * n;
    let y = (1.0 - lat.to_radians().tan().asinh() / std::f64::consts::PI) / 2.0 * n;
    let (column, row) = (x.floor().clamp(0.0, n - 1.0), y.floor().clamp(0.0, n - 1.0));
    Some(((column as u32, row as u32), [x - column, y - row]))
}

struct Image {
    size: [usize; 2],
    channels: usize,
    bytes: Vec<u8>,
    mapbox: bool,
}

impl Image {
    fn read(bytes: &[u8], mapbox: bool) -> io::Result<Image> {
        let wrong = |e: image_webp::DecodingError| io::Error::new(io::ErrorKind::InvalidData, e.to_string());
        let mut image = image_webp::WebPDecoder::new(io::Cursor::new(bytes)).map_err(wrong)?;
        let (width, height) = image.dimensions();
        if width == 0 || height == 0 || width > 4096 || height > 4096 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("an image of {width} x {height}")));
        }
        let mut out = vec![0; image.output_buffer_size().ok_or(io::ErrorKind::InvalidData)?];
        image.read_image(&mut out).map_err(wrong)?;
        Ok(Image { size: [width as usize, height as usize], channels: if image.has_alpha() { 4 } else { 3 }, bytes: out, mapbox })
    }

    fn pixel(&self, x: usize, y: usize) -> f64 {
        let at = (y * self.size[0] + x) * self.channels;
        let [r, g, b] = [0, 1, 2].map(|i| f64::from(self.bytes[at + i]));
        if self.mapbox { (r * 65_536.0 + g * 256.0 + b) / 10.0 - 10_000.0 } else { r * 256.0 + g + b / 256.0 - 32_768.0 }
    }

    /// The mean of the 4 nearest pixels, with their distances.
    /// shortcut: at the edge of the image, the pixels of the next image do not count (half a pixel, 10 m at the zoom 12).
    fn height(&self, at: [f64; 2]) -> f64 {
        let [(x, x2, dx), (y, y2, dy)] = [0, 1].map(|k| {
            let last = self.size[k] - 1;
            let p = (at[k] * self.size[k] as f64 - 0.5).clamp(0.0, last as f64);
            (p as usize, (p as usize + 1).min(last), p.fract())
        });
        let row = |y| self.pixel(x, y) * (1.0 - dx) + self.pixel(x2, y) * dx;
        row(y) * (1.0 - dy) + row(y2) * dy
    }
}

/// The encoded polyline of Google, with 5 or 6 digits. `None`: the text is not complete.
fn decode(line: &str, digits: i32) -> Option<Vec<Point>> {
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

fn encode(points: &[Point], digits: i32) -> String {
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

    /// An image where the height is 100 m in the west, and 200 m in the east.
    fn image() -> Vec<u8> {
        let pixel = |h: u32| [((h + 32_768) >> 8) as u8, (h + 32_768) as u8, 0];
        let bytes: Vec<u8> = (0..4).flat_map(|_| [100, 100, 200, 200].map(pixel).concat()).collect();
        let mut out = Vec::new();
        image_webp::WebPEncoder::new(&mut out).encode(&bytes, 4, 4, image_webp::ColorType::Rgb8).unwrap();
        out
    }

    #[test]
    fn heights_of_an_image() {
        let image = Image::read(&image(), false).unwrap();
        assert_eq!([[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]].map(|p| image.height(p)), [100.0, 150.0, 200.0]);
        assert!(Image::read(b"no image", false).is_err());
        assert_eq!(place(1, [10.0, 90.0]).unwrap().0, (1, 0));
        assert_eq!(place(1, [-10.0, 180.0]).unwrap(), ((1, 1), [1.0, place(1, [-10.0, 0.0]).unwrap().1[1]]));
        assert!(place(1, [89.0, 0.0]).is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_route_reads_the_relief() {
        use tower::ServiceExt;
        let dir = tempfile::tempdir().unwrap();
        let mut relief = storage::pmtiles::sample(&[((1, 1, 0), &image())], "{}");
        relief[99] = 4;
        std::fs::write(dir.path().join("relief.pmtiles"), relief).unwrap();
        let urls = crate::Locations { basemap: Some(format!("file://{}/relief.pmtiles", dir.path().display())), ..Default::default() };
        let app = crate::open(&urls, &dir.path().join("cache"), std::time::Duration::ZERO).unwrap();
        let ask = async |method: Method, uri: &str, body: &str| {
            let req = axum::http::Request::builder().method(method).uri(uri).body(axum::body::Body::from(body.to_owned())).unwrap();
            let res = app.clone().oneshot(req).await.unwrap();
            let status = res.status().as_u16();
            (status, serde_json::from_slice::<Value>(&axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap()).unwrap_or_default())
        };
        while ask(Method::GET, "/health/ready", "").await.0 != 200 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let shape = r#"{"range":true,"id":"a","shape":[{"lat":40,"lon":1},{"lat":40,"lon":179},{"lat":-40,"lon":1}]}"#;
        let (status, r) = ask(Method::POST, ROUTE, shape).await;
        let heights: Vec<&Value> = r["range_height"].as_array().unwrap().iter().map(|p| &p[1]).collect();
        // The Relief has no image in the south.
        assert_eq!((status, heights, &r["id"]), (200, vec![&json!(100), &json!(200), &Value::Null], &json!("a")));
        let line = encode(&[[40.0, 90.0]], 6).replace('?', "%3F");
        let (_, r) = ask(Method::GET, &format!("{ROUTE}?json=%7B%22encoded_polyline%22%3A%22{line}%22%7D&height_precision=1"), "").await;
        assert_eq!(r["height"], json!([150.0]), "{r}");
        for (body, code) in [
            ("{}", 312),
            ("no", 100),
            (r#"{"shape":[{"lat":91,"lon":1}]}"#, 134),
            (r#"{"resample_distance":1,"shape":[{"lat":1,"lon":1}]}"#, 313),
            (r#"{"resample_distance":10,"shape":[{"lat":1,"lon":1},{"lat":1,"lon":170}]}"#, 314),
        ] {
            let (status, r) = ask(Method::POST, ROUTE, body).await;
            assert_eq!((status, &r["error_code"]), (400, &json!(code)), "{body}");
        }
    }
}
