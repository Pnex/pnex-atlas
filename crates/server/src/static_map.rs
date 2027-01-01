//! D163: an image of the map from one URL, with the routes of TileServer GL (`docs/architecture/basemap.md` §6.3).

use std::collections::HashMap;
use std::io;
use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Extension, Path};
use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use render::{Drawing, Files, MAX_ZOOM, Marker, Style, View};
use serde_json::{Value, json};

use crate::basemap::Basemap;
use crate::{http, line};

/// The largest side in pixels of the map, and the largest image in pixels: 32 MB of memory.
const MAX_SIDE: u32 = 2048;
const MAX_PIXELS: f32 = 8_000_000.0;
/// The largest number of points of all the paths.
const MAX_POINTS: usize = 100_000;
const MAX_MARKERS: usize = 1000;
/// The largest number of layers of a style from a request. The Styles of Atlas have about 70.
const MAX_LAYERS: usize = 300;

/// The style of a `POST` request: `style` replaces the Style of the URL, and `layers` changes its layers (D176).
#[derive(Default)]
struct Own {
    style: Option<Value>,
    layers: Vec<Value>,
}

/// The credits of the Map tiles with no HTML: their licenses ask for them on each image.
fn credit(html: &str) -> String {
    let mut text = String::new();
    for part in html.split('<') {
        text.push_str(part.split_once('>').map_or(part, |(_, after)| after));
    }
    let text = text.replace("&copy;", "©").replace("&amp;", "&");
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() { "© OpenStreetMap".into() } else { text }
}

fn wrong(message: impl Into<String>) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": message.into() }))).into_response()
}

pub(crate) async fn get(Extension(data): Extension<Arc<Basemap>>, Path(path): Path<(String, String, String)>, uri: Uri) -> Response {
    draw(&data, &path, &http::query(&uri), Own::default()).unwrap_or_else(|e| e)
}

/// The same parameters in a JSON object, for the paths that are too long for a URL.
pub(crate) async fn post(Extension(data): Extension<Arc<Basemap>>, Path(path): Path<(String, String, String)>, body: Bytes) -> Response {
    let Ok(Value::Object(mut body)) = serde_json::from_slice(&body) else { return wrong("the body must be a JSON object") };
    let layers = match body.remove("layers") {
        None => Vec::new(),
        Some(Value::Array(layers)) => layers,
        Some(_) => return wrong("`layers` must be a list"),
    };
    let own = Own { style: body.remove("style"), layers };
    let mut q = Vec::new();
    for (k, v) in body {
        for v in if let Value::Array(list) = v { list } else { vec![v] } {
            q.push((k.clone(), v.as_str().map_or_else(|| v.to_string(), str::to_owned)));
        }
    }
    draw(&data, &path, &q, own).unwrap_or_else(|e| e)
}

fn draw(data: &Basemap, (style, position, size): &(String, String, String), q: &[(String, String)], own: Own) -> Result<Response, Response> {
    let text = data.files.get(&format!("styles/{style}.json"));
    let text = text.ok_or_else(|| (StatusCode::NOT_FOUND, Json(json!({ "error": "unknown style" }))).into_response())?;
    let (width, height, ratio) = image_size(size)?;
    let get = |k: &str| q.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    let first_is_lat = get("latlng").is_some_and(|v| v == "1" || v == "true");
    let paths = q.iter().filter(|(k, _)| k == "path").map(|(_, v)| path(v, &get, first_is_lat)).collect::<Result<Vec<_>, _>>()?;
    let markers = q.iter().filter(|(k, _)| k == "marker").map(|(_, v)| marker(v, first_is_lat)).collect::<Result<Vec<_>, _>>()?;
    if paths.iter().map(|p| p.points.len()).sum::<usize>() > MAX_POINTS || markers.len() > MAX_MARKERS {
        return Err(wrong(format!("the limit is {MAX_POINTS} points in the paths and {MAX_MARKERS} markers")));
    }
    let padding = number(get("padding"), 0.1, "padding", [0.0, 10.0])?;
    // A free space of 10 % of the content on each side.
    let padding = padding / (1.0 + 2.0 * padding);
    let max_zoom = number(get("maxzoom"), MAX_ZOOM + 1.0, "maxzoom", [0.0, MAX_ZOOM + 1.0])?;
    let fit = |points: &mut dyn Iterator<Item = [f64; 2]>| View::fit(points, width, height, ratio, padding, zoom(max_zoom));
    let numbers: Option<Vec<f64>> =
        position.split('@').next().unwrap_or("").split(',').map(|n| n.trim().parse().ok().filter(|n: &f64| n.is_finite())).collect();
    let view = match numbers.as_deref() {
        _ if position == "auto" => fit(&mut paths.iter().flat_map(|p| p.points.iter().copied()).chain(markers.iter().map(|m| m.at)))
            .ok_or_else(|| wrong("`auto` needs a path or a marker"))?,
        Some([lon, lat, z]) if is_place([*lon, *lat]) && (0.0..=MAX_ZOOM + 1.0).contains(z) => {
            if position.split_once('@').is_some_and(|(_, turn)| turn.split(',').any(|n| n.trim().parse::<f64>() != Ok(0.0))) {
                return Err(wrong("a bearing or a pitch is not possible: the north is always at the top"));
            }
            View { center: [*lon, *lat], zoom: zoom(*z), width, height, ratio }
        }
        Some([west, south, east, north]) if is_place([*west, *south]) && is_place([*east, *north]) => {
            fit(&mut [[*west, *south], [*east, *north]].into_iter()).expect("two points")
        }
        _ => return Err(wrong("the position must be lon,lat,zoom or west,south,east,north or auto")),
    };
    let failed = |status: StatusCode, message: &str, e: &dyn std::fmt::Display| {
        eprintln!("static map: {e}");
        (status, Json(json!({ "error": message }))).into_response()
    };
    let is_own = own.style.is_some() || !own.layers.is_empty();
    let style = own.style.map_or_else(|| serde_json::from_slice(text).map_err(|e| e.to_string()), Ok);
    let style = style.and_then(|mut s| {
        render::change(&mut s, own.layers)?;
        if is_own && s["layers"].as_array().is_some_and(|l| l.len() > MAX_LAYERS) {
            return Err(format!("the limit is {MAX_LAYERS} layers"));
        }
        Style::new(&s)
    });
    let style = style.map_err(|e| if is_own { wrong(e) } else { failed(StatusCode::INTERNAL_SERVER_ERROR, "the style has an error", &e) })?;
    let tile = |(z, x, y): &(u8, u32, u32)| {
        for map in &data.maps {
            if let Some(tile) = map.unpacked(*z, *x, *y)? {
                return Ok(Some(tile));
            }
        }
        Ok(None)
    };
    let tiles = |list: &[_]| crate::live::parallel_on(8, list, tile).into_iter().collect();
    let zooms = |pick: fn(u8, u8) -> u8, i: usize| data.maps.iter().map(|m| m.zooms[i]).reduce(pick).unwrap_or(0);
    let files =
        Files { tiles: &tiles, zooms: [zooms(u8::min, 0), zooms(u8::max, 1)], file: &|name| data.files.get(name).map(|b| &b[..]), end: storage::deadline() };
    let png = render::png(&style, &view, &files, &paths, &markers, &credit(data.tilejson["attribution"].as_str().unwrap_or(""))).map_err(|e: io::Error| {
        if e.kind() == io::ErrorKind::InvalidInput {
            return wrong(e.to_string());
        }
        let mut res = failed(
            StatusCode::SERVICE_UNAVAILABLE,
            if e.kind() == io::ErrorKind::TimedOut { "the image takes too much time" } else { "a read of the Map tiles failed" },
            &e,
        );
        res.headers_mut().insert(header::RETRY_AFTER, header::HeaderValue::from_static("1"));
        res
    })?;
    Ok(([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, crate::basemap::CACHE)], png).into_response())
}

/// The zoom of MapLibre. TileServer GL counts with Map tiles of 256 pixels, thus its number is larger by 1.
fn zoom(z: f64) -> f64 {
    (z - 1.0).max(0.0)
}

fn is_place([lon, lat]: [f64; 2]) -> bool {
    lon.abs() <= 180.0 && lat.abs() <= 90.0
}

/// `<width>x<height>[@2x].png`.
fn image_size(text: &str) -> Result<(u32, u32, f32), Response> {
    let size = text.strip_suffix(".png").ok_or_else(|| wrong("the format must be png"))?;
    let (size, ratio) = match size.split_once('@') {
        None => (size, Some(1.0)),
        Some((size, r)) => (size, r.strip_suffix('x').and_then(|r| r.parse::<f32>().ok()).filter(|r| [1.0, 2.0, 3.0].contains(r))),
    };
    let side = |n: &str| n.parse::<u32>().ok().filter(|n| (1..=MAX_SIDE).contains(n));
    let found = size.split_once('x').and_then(|(w, h)| Some((side(w)?, side(h)?, ratio?)));
    found.filter(|(w, h, r)| *w as f32 * *h as f32 * r * r <= MAX_PIXELS).ok_or_else(|| {
        wrong(format!("the size must be <width>x<height>.png or <width>x<height>@2x.png, with sides of 1 to {MAX_SIDE} and 8 million pixels at most"))
    })
}

fn number(text: Option<&str>, default: f64, name: &str, range: [f64; 2]) -> Result<f64, Response> {
    let Some(text) = text else { return Ok(default) };
    let n = text.trim().parse::<f64>().ok().filter(|n| *n >= range[0] && *n <= range[1]);
    n.ok_or_else(|| wrong(format!("{name} must be a number from {} to {}", range[0], range[1])))
}

fn color(text: &str) -> Result<[f32; 4], Response> {
    render::color(text).ok_or_else(|| wrong(format!("{text:?} is not a color of CSS")))
}

fn point(text: &str, first_is_lat: bool) -> Result<[f64; 2], Response> {
    let point = text.split_once(',').and_then(|(a, b)| Some([a.trim().parse().ok()?, b.trim().parse().ok()?]));
    let point = point.map(|[a, b]: [f64; 2]| if first_is_lat { [b, a] } else { [a, b] });
    point.filter(|p| is_place(*p)).ok_or_else(|| wrong(format!("{text:?} is not a position: {}", if first_is_lat { "lat,lon" } else { "lon,lat" })))
}

/// `stroke:red|width:3|fill:blue|<lon>,<lat>|<lon>,<lat>…`, or `enc:<polyline>` in place of the positions. `enc6:` is for the
/// lines of Valhalla, with 6 digits.
fn path<'a>(text: &'a str, get: &impl Fn(&str) -> Option<&'a str>, first_is_lat: bool) -> Result<Drawing, Response> {
    let mut options: HashMap<&str, &str> = HashMap::new();
    let mut rest = text;
    let points = loop {
        if let Some((digits, encoded)) = rest.strip_prefix("enc:").map(|l| (5, l)).or_else(|| rest.strip_prefix("enc6:").map(|l| (6, l))) {
            let points = line::decode(encoded, digits).ok_or_else(|| wrong("the encoded polyline is not correct"))?;
            break points.into_iter().map(|[lat, lon]| [lon, lat]).collect();
        }
        match rest.split_once('|').and_then(|(option, after)| Some((option.split_once(':')?, after))) {
            Some(((k, v), after)) => {
                options.insert(k, v);
                rest = after;
            }
            None => break rest.split('|').map(|p| point(p, first_is_lat)).collect::<Result<Vec<_>, _>>()?,
        }
    };
    let option = |k: &str| options.get(k).copied().or_else(|| get(k));
    let width = number(option("width"), 1.0, "width", [0.0, 100.0])? as f32;
    Ok(Drawing {
        points,
        fill: option("fill").map(color).transpose()?,
        stroke: Some(color(option("stroke").unwrap_or("rgba(0,64,255,0.7)"))?),
        width,
        border: option("border").map(color).transpose()?,
        border_width: number(option("borderwidth"), f64::from(width) * 0.1, "borderwidth", [0.0, 100.0])? as f32,
    })
}

/// `<lon>,<lat>|color:red|scale:2`. TileServer GL has the name of an image after the position: this server draws a pin in its place.
fn marker(text: &str, first_is_lat: bool) -> Result<Marker, Response> {
    let mut parts = text.split('|');
    let mut marker = Marker { at: point(parts.next().unwrap_or(""), first_is_lat)?, color: [0.88, 0.24, 0.16, 1.0], scale: 1.0 };
    for (k, v) in parts.filter_map(|p| p.split_once(':')) {
        match k {
            "color" => marker.color = color(v)?,
            "scale" => marker.scale = number(Some(v), 1.0, "scale", [0.1, 10.0])? as f32,
            _ => {}
        }
    }
    Ok(marker)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gives_the_credits() {
        let html = r#"<a href="https://protomaps.com">Protomaps</a> &copy; <a href="https://x">OpenStreetMap</a> <a href="y">© ESA WorldCover</a>"#;
        assert_eq!(credit(html), "Protomaps © OpenStreetMap © ESA WorldCover");
        assert_eq!(credit(""), "© OpenStreetMap");
    }

    #[test]
    fn reads_the_parameters_of_tileserver() {
        let none = |_: &str| None;
        let p = path("stroke:yellow|width:2|fill:rgba(0,0,255,0.5)|5.9,45.8|5.9,47.8|10.5,47.8", &none, false).ok().unwrap();
        assert_eq!((p.points.len(), p.points[1], p.width, p.stroke, p.fill), (3, [5.9, 47.8], 2.0, Some([1.0, 1.0, 0.0, 1.0]), Some([0.0, 0.0, 1.0, 0.5])));
        // The options of the request are for the paths with no option.
        let p = path("enc:_p~iF~ps|U_ulLnnqC_mqNvxq`@", &|k| (k == "width").then_some("4"), false).ok().unwrap();
        assert_eq!((p.points[0], p.points.len(), p.width), ([-120.2, 38.5], 3, 4.0));
        assert_eq!(path("48.8,2.3|48.9,2.4", &none, true).ok().unwrap().points[0], [2.3, 48.8]);
        for bad in ["", "a,b", "500,2|3,4", "stroke:no|1,2|3,4", "enc:_p~iF"] {
            assert_eq!(path(bad, &none, false).err().unwrap().status(), 400, "{bad}");
        }
        let m = marker("2.3,48.8|icon.png|scale:2|color:#00ff00", false).ok().unwrap();
        assert_eq!((m.at, m.scale, m.color), ([2.3, 48.8], 2.0, [0.0, 1.0, 0.0, 1.0]));
        assert_eq!(image_size("600x400@2x.png").ok(), Some((600, 400, 2.0)));
        for bad in ["600x400.jpg", "0x4.png", "4096x4.png", "2048x2048@2x.png", "6x4@9x.png", "x.png"] {
            assert!(image_size(bad).is_err(), "{bad}");
        }
    }
}
