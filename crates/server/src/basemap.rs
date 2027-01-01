//! The Basemap: Map tiles, Styles, Glyphs and Sprites from one Artifact or more (`docs/architecture/basemap.md`).

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::sync::{Arc, LazyLock};

use axum::body::Bytes;
use axum::extract::{Extension, Path, Request};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};
use storage::{Artifact, Pmtiles, pmtiles::MAP};

use crate::live::{Live, Service};
use crate::{count, metrics};

/// The start of the URLs in a Style: the server writes its own URL in its place.
const SCHEME: &str = "basemap://";
/// A Swap can change the Map tiles and the files: a browser reads them again after one hour.
pub(crate) const CACHE: &str = "public, max-age=3600";
/// The largest part of a PMTiles file in one response. A Map tile and a directory are much smaller.
const LARGEST_PART: u64 = 8 << 20;
const VECTOR: &str = "application/x-protobuf";
/// The credit that the layer `landcover` asks for.
const WORLDCOVER: &str = r#"<a href="https://esa-worldcover.org">© ESA WorldCover</a>"#;

/// The URL that the clients use, for example `https://map.example.com`. Without it, the server reads the headers.
static SERVER_URL: LazyLock<Option<String>> =
    LazyLock::new(|| std::env::var("PNEX_ATLAS_SERVER_URL").ok().map(|u| u.trim().trim_end_matches('/').to_owned()).filter(|u| !u.is_empty()));

pub(crate) struct Basemap {
    pub(crate) maps: Vec<Pmtiles>,
    /// The PMTiles files of images, next to vector Map tiles: the heights of the ground (D105).
    pub(crate) relief: Vec<Pmtiles>,
    /// `styles/…`, `fonts/…` and `sprites/…`.
    pub(crate) files: BTreeMap<String, Bytes>,
    credits: String,
    week: String,
    /// The TileJSON without `tiles`.
    pub(crate) tilejson: Value,
}

impl Service for Basemap {
    const NAME: &str = "Basemap";
    const ENTRIES: &[&str] = &[MAP, "styles/", "fonts/", "sprites/"];

    /// If two Artifacts have the same Map tile or the same file, the first one gives it.
    fn load(artifacts: &[Arc<Artifact>]) -> Result<Basemap, Box<dyn Error + Send + Sync>> {
        let (mut maps, mut files, mut weeks, mut credits) = (Vec::new(), BTreeMap::new(), BTreeSet::new(), Vec::new());
        for artifact in artifacts {
            maps.extend(artifact.pmtiles().map_err(|e| format!("{}: {e}", artifact.manifest.week))?);
            for (name, bytes) in artifact.small_files(MAP)? {
                if name == "ATTRIBUTION.md" {
                    credits.push(String::from_utf8(bytes)?);
                } else {
                    files.entry(name).or_insert(Bytes::from(bytes));
                }
            }
            weeks.insert(artifact.manifest.week.as_str());
        }
        credits.dedup();
        let vector = |m: &Pmtiles| m.content_type == VECTOR;
        let (maps, relief) = if maps.iter().any(vector) { maps.into_iter().partition(vector) } else { (maps, Vec::new()) };
        let tilejson = tilejson(&maps)?;
        Ok(Basemap { maps, relief, files, credits: credits.join("\n"), week: weeks.into_iter().collect::<Vec<_>>().join(","), tilejson })
    }

    fn week(&self) -> Option<&str> {
        Some(&self.week)
    }
}

impl Basemap {
    /// The PMTiles files with their names: `map`, `map-2`, …, `relief`.
    fn pmtiles(&self) -> impl Iterator<Item = (String, &Pmtiles)> {
        let named = |name: &'static str, files: &'_ [Pmtiles]| (1..=files.len()).map(move |n| if n == 1 { name.to_owned() } else { format!("{name}-{n}") });
        named("map", &self.maps).zip(&self.maps).chain(named("relief", &self.relief).zip(&self.relief))
    }
}

fn tilejson(maps: &[Pmtiles]) -> Result<Value, Box<dyn Error + Send + Sync>> {
    let first = maps.first().ok_or("the Basemap has no PMTiles file: give one Artifact with Map tiles, or the URL of a .pmtiles file")?;
    if maps.iter().any(|m| (m.content_type, m.encoding) != (first.content_type, first.encoding)) {
        return Err("the PMTiles files do not have the same type of Map tiles".into());
    }
    let layers = first.metadata["vector_layers"].as_array().cloned().unwrap_or_default();
    let mut credits: Vec<&str> = Vec::new();
    for credit in maps.iter().filter_map(|m| m.metadata["attribution"].as_str()).chain(layers.iter().any(|l| l["id"] == "landcover").then_some(WORLDCOVER)) {
        if !credit.is_empty() && !credits.contains(&credit) {
            credits.push(credit);
        }
    }
    let edge = |i: usize, pick: fn(f64, f64) -> f64| maps.iter().map(|m| m.bounds[i]).fold(first.bounds[i], pick);
    Ok(json!({
        "tilejson": "3.0.0",
        "name": "PNeX Atlas Basemap",
        "attribution": credits.join(" "),
        "minzoom": maps.iter().map(|m| m.zooms[0]).min(),
        "maxzoom": maps.iter().map(|m| m.zooms[1]).max(),
        "bounds": [edge(0, f64::min), edge(1, f64::min), edge(2, f64::max), edge(3, f64::max)],
        "vector_layers": layers,
    }))
}

pub(crate) fn router(live: Live<Basemap>) -> Router {
    Router::new()
        .route("/tiles.json", get(tiles_json))
        .route("/catalog.json", get(catalog))
        .route("/{z}/{x}/{y}", get(tile))
        .route("/relief.json", get(relief_json))
        .route("/relief/{z}/{x}/{y}", get(relief_tile))
        .route("/pmtiles/{name}", get(pmtiles).options(preflight))
        .route("/visibility", get(crate::visibility::area))
        .route("/line-of-sight", get(crate::visibility::line))
        .route("/styles/{name}", get(style))
        .route("/styles/{name}/static/{position}/{size}", get(crate::static_map::get).post(crate::static_map::post))
        .route("/fonts/{fonts}/{range}", get(glyphs))
        .route("/sprites/{name}", get(sprite))
        .route("/health/live", get(|| async { "ok" }))
        .route("/health/ready", get(|Extension(data): Extension<Arc<Basemap>>| async move { Json(json!({ "status": "ready", "artifact": data.week })) }))
        .route("/metrics", get(|| async { metrics(&[]) }))
        .route(
            "/attribution",
            get(|Extension(data): Extension<Arc<Basemap>>| async move { ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], data.credits.clone()) }),
        )
        .fallback(|| async { not_found("not found") })
        .layer(axum::middleware::from_fn_with_state(live, count::<Basemap>))
        // Before `count`: a slow client must not hold a slot.
        .layer(axum::middleware::from_fn(crate::http::read_body))
        .layer(axum::middleware::map_response(|mut res: Response| async {
            res.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
            res
        }))
}

fn not_found(text: &str) -> Response {
    (StatusCode::NOT_FOUND, Json(json!({ "error": text }))).into_response()
}

/// The URL of the Basemap for this client. MapLibre refuses a relative URL for the Sprite.
fn base(headers: &HeaderMap, server_url: Option<&str>) -> String {
    let root = server_url.map_or_else(|| origin(headers), str::to_owned);
    format!("{root}/basemap/")
}

/// The URL of the server for this client, behind a proxy too.
pub fn origin(headers: &HeaderMap) -> String {
    let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).map(str::trim);
    let scheme = text("x-forwarded-proto").filter(|s| ["http", "https"].contains(s)).unwrap_or("http");
    // The text goes in a JSON string.
    let host = text("host").filter(|h| h.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_:[]".contains(&b))).unwrap_or("localhost");
    format!("{scheme}://{host}")
}

/// A response that contains the URL of the server: a shared cache must not give it to the clients of another host.
fn with_urls(body: String) -> Response {
    ([(header::CONTENT_TYPE, "application/json"), (header::CACHE_CONTROL, "private, max-age=300")], body).into_response()
}

async fn tiles_json(Extension(data): Extension<Arc<Basemap>>, req: Request) -> Response {
    let mut json = data.tilejson.clone();
    json["tiles"] = json!([format!("{}{{z}}/{{x}}/{{y}}", base(req.headers(), SERVER_URL.as_deref()))]);
    with_urls(json.to_string())
}

/// The TileJSON of a MapLibre source `raster-dem`.
async fn relief_json(Extension(data): Extension<Arc<Basemap>>, headers: HeaderMap) -> Response {
    let Some(first) = data.relief.first() else { return not_found("the Basemap has no relief") };
    let json = json!({
        "tilejson": "3.0.0",
        "name": "PNeX Atlas relief",
        "attribution": first.metadata["attribution"].as_str().unwrap_or(""),
        "minzoom": first.zooms[0],
        "maxzoom": first.zooms[1],
        "bounds": first.bounds,
        "encoding": first.metadata["encoding"].as_str().unwrap_or("terrarium"),
        "tiles": [format!("{}relief/{{z}}/{{x}}/{{y}}", base(&headers, SERVER_URL.as_deref()))],
    });
    with_urls(json.to_string())
}

async fn style(Extension(data): Extension<Arc<Basemap>>, Path(name): Path<String>, headers: HeaderMap) -> Response {
    let Some(text) = data.files.get(&format!("styles/{name}")).and_then(|b| std::str::from_utf8(b).ok()) else { return not_found("unknown style") };
    with_urls(text.replace(SCHEME, &base(&headers, SERVER_URL.as_deref())))
}

/// The names of the Styles, of the fonts and of the Sprites.
async fn catalog(Extension(data): Extension<Arc<Basemap>>) -> Response {
    let names = |folder: &str, end: &str| -> BTreeSet<&str> {
        data.files.keys().filter_map(|f| f.strip_prefix(folder)?.strip_suffix(end)).filter(|n| !n.ends_with("@2x")).collect()
    };
    let fonts: BTreeSet<&str> = data.files.keys().filter_map(|f| Some(f.strip_prefix("fonts/")?.split_once('/')?.0)).collect();
    Json(json!({ "styles": names("styles/", ".json"), "fonts": fonts, "sprites": names("sprites/", ".json"), "relief": !data.relief.is_empty(), "pmtiles": data.pmtiles().map(|f| f.0).collect::<Vec<_>>() }))
        .into_response()
}

async fn tile(Extension(data): Extension<Arc<Basemap>>, Path(at): Path<(String, String, String)>) -> Response {
    tile_of(&data.maps, at)
}

async fn relief_tile(Extension(data): Extension<Arc<Basemap>>, Path(at): Path<(String, String, String)>) -> Response {
    tile_of(&data.relief, at)
}

fn tile_of(maps: &[Pmtiles], (z, x, y): (String, String, String)) -> Response {
    // Some clients add the extension of the format.
    let y = y.split_once('.').map_or(y.as_str(), |(y, _)| y);
    let (Ok(z), Ok(x), Ok(y)) = (z.parse(), x.parse(), y.parse()) else { return not_found("not a Map tile: z/x/y") };
    for map in maps {
        match map.tile(z, x, y) {
            Ok(None) => {}
            Ok(Some(bytes)) => {
                let mut res = ([(header::CONTENT_TYPE, map.content_type), (header::CACHE_CONTROL, CACHE)], bytes).into_response();
                if let Some(encoding) = map.encoding {
                    res.headers_mut().insert(header::CONTENT_ENCODING, HeaderValue::from_static(encoding));
                }
                return res;
            }
            Err(e) => {
                return read_failed(&format!("the Map tile {z}/{x}/{y}"), &e);
            }
        }
    }
    (StatusCode::NO_CONTENT, [(header::CACHE_CONTROL, CACHE)]).into_response()
}

/// One range of a PMTiles file, for a client that reads the file itself (D182). The server never gives the full file: the planet has 137 GB.
async fn pmtiles(Extension(data): Extension<Arc<Basemap>>, Path(name): Path<String>, method: Method, headers: HeaderMap) -> Response {
    let Some((_, map)) = name.strip_suffix(".pmtiles").and_then(|n| data.pmtiles().find(|f| f.0 == n)) else { return not_found("unknown PMTiles file") };
    let size = map.size();
    let etag = format!("\"{}\"", map.version);
    let error = |status: StatusCode, text: &str| (status, [(header::CONTENT_RANGE, format!("bytes */{size}"))], Json(json!({ "error": text }))).into_response();
    let text = |name: header::HeaderName| headers.get(name).and_then(|v| v.to_str().ok());
    let other = |name| text(name).is_some_and(|v| v != "*" && !v.split(',').any(|t| t.trim() == etag));
    let mut res = if other(header::IF_MATCH) || other(header::IF_RANGE) {
        error(StatusCode::PRECONDITION_FAILED, "the file has changed")
    } else if let Some(value) = text(header::RANGE) {
        match range(value, size) {
            None => error(StatusCode::RANGE_NOT_SATISFIABLE, "the range is not in the file: send one range, for example bytes=0-16383"),
            Some(r) => match map.bytes(r.clone()) {
                Ok(bytes) => (StatusCode::PARTIAL_CONTENT, [(header::CONTENT_RANGE, format!("bytes {}-{}/{size}", r.start, r.end - 1))], bytes).into_response(),
                Err(e) => return read_failed(&name, &e),
            },
        }
    } else if method == Method::HEAD {
        [(header::CONTENT_LENGTH, size)].into_response()
    } else {
        error(StatusCode::RANGE_NOT_SATISFIABLE, "send a Range header, for example bytes=0-16383: the server does not give the full file")
    };
    let is_file = res.status().is_success();
    let h = res.headers_mut();
    if is_file {
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/vnd.pmtiles"));
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static(CACHE));
    }
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    h.insert(header::ACCESS_CONTROL_EXPOSE_HEADERS, HeaderValue::from_static("etag, content-range, accept-ranges"));
    if let Ok(etag) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, etag);
    }
    res
}

/// Some browsers ask before they send `Range` to another site.
async fn preflight() -> Response {
    let headers = [(header::ACCESS_CONTROL_ALLOW_METHODS, "GET, HEAD, OPTIONS"), (header::ACCESS_CONTROL_ALLOW_HEADERS, "range, if-match, if-range")];
    (StatusCode::NO_CONTENT, headers).into_response()
}

/// The bytes of a `Range` header with one range, `LARGEST_PART` at most: `206` says which bytes the response has (RFC 9110 §15.3.7).
fn range(header: &str, size: u64) -> Option<std::ops::Range<u64>> {
    let (start, end) = header.trim().strip_prefix("bytes=")?.split_once('-')?;
    let (start, end) = match (start.trim(), end.trim()) {
        ("", last) => (size.saturating_sub(last.parse().ok()?), size),
        (start, "") => (start.parse().ok()?, size),
        (start, end) => (start.parse().ok()?, end.parse::<u64>().ok()?.saturating_add(1).min(size)),
    };
    (start < end).then(|| start..end.min(start + LARGEST_PART))
}

fn read_failed(what: &str, e: &std::io::Error) -> Response {
    eprintln!("read of {what}: {e}");
    (StatusCode::SERVICE_UNAVAILABLE, [(header::RETRY_AFTER, "1")], Json(json!({ "error": "a read of the Map tiles failed" }))).into_response()
}

/// `fonts` is a list with commas: the first font that the Basemap has gives the Glyphs.
async fn glyphs(Extension(data): Extension<Arc<Basemap>>, Path((fonts, range)): Path<(String, String)>) -> Response {
    let reply = |bytes: Bytes| ([(header::CONTENT_TYPE, "application/x-protobuf"), (header::CACHE_CONTROL, CACHE)], bytes).into_response();
    let mut known = false;
    for font in fonts.split(',').map(str::trim) {
        if let Some(bytes) = data.files.get(&format!("fonts/{font}/{range}")) {
            return reply(bytes.clone());
        }
        known |= data.files.contains_key(&format!("fonts/{font}/0-255.pbf"));
    }
    let is_range = range
        .strip_suffix(".pbf")
        .and_then(|r| r.split_once('-'))
        .is_some_and(|(a, b)| matches!((a.parse::<u32>(), b.parse::<u32>()), (Ok(a), Ok(b)) if a % 256 == 0 && b == a + 255));
    // An empty file is a font with no character of this range. With an error, MapLibre does not draw the other texts.
    if known && is_range { reply(Bytes::new()) } else { not_found("unknown font or range") }
}

async fn sprite(Extension(data): Extension<Arc<Basemap>>, Path(name): Path<String>) -> Response {
    let Some(bytes) = data.files.get(&format!("sprites/{name}")) else { return not_found("unknown sprite") };
    let kind = if name.ends_with(".json") { "application/json" } else { "image/png" };
    ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, CACHE)], bytes.clone()).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use storage::{Content, pack, pmtiles::sample};
    use tower::ServiceExt;

    async fn ask(app: &Router, path: &str) -> (StatusCode, HeaderMap, Vec<u8>) {
        let req = Request::get(path).header("host", "map.test:81").header("x-forwarded-proto", "https").body(axum::body::Body::empty()).unwrap();
        let (parts, body) = app.clone().oneshot(req).await.unwrap().into_parts();
        (parts.status, parts.headers, axum::body::to_bytes(body, 1 << 20).await.unwrap().to_vec())
    }

    #[test]
    fn ranges() {
        let large = 3 * LARGEST_PART;
        for (header, size, wanted) in [
            ("bytes=0-9", 100, Some(0..10)),
            ("bytes=90-200", 100, Some(90..100)),
            ("bytes=90-", 100, Some(90..100)),
            ("bytes=-10", 100, Some(90..100)),
            ("bytes=-200", 100, Some(0..100)),
            ("bytes=5-", large, Some(5..5 + LARGEST_PART)),
            ("bytes=0-18446744073709551615", 100, Some(0..100)),
            ("bytes=100-", 100, None),
            ("bytes=9-3", 100, None),
            ("bytes=-0", 100, None),
            ("bytes=0-1,5-6", 100, None),
            ("lines=0-1", 100, None),
        ] {
            assert_eq!(range(header, size), wanted, "{header}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_regions_and_the_files_of_a_third_artifact() {
        let dir = tempfile::tempdir().unwrap();
        let url = |n: &str| format!("file://{}/{n}", dir.path().display());
        let text = |s: &str| Content::Bytes(s.as_bytes().to_vec());
        let metadata = r#"{"attribution":"OSM","vector_layers":[{"id":"landcover"}]}"#;
        // The first region is a PMTiles file with no tar.
        std::fs::write(dir.path().join("be.pmtiles"), sample(&[((0, 0, 0), b"be"), ((3, 4, 2), b"brussels")], metadata)).unwrap();
        pack(
            &dir.path().join("fr.tar"),
            "2026-W52",
            vec![(MAP.into(), Content::Bytes(sample(&[((0, 0, 0), b"fr"), ((4, 8, 5), b"paris")], metadata))), ("ATTRIBUTION.md".into(), text("credits"))],
        )
        .unwrap();
        pack(
            &dir.path().join("files.tar"),
            "mine",
            vec![
                ("styles/light.json".into(), text(r#"{"glyphs":"basemap://fonts/{fontstack}/{range}.pbf","sprite":"basemap://sprites/light"}"#)),
                ("fonts/Noto Sans Regular/0-255.pbf".into(), text("glyphs")),
                ("sprites/light.json".into(), text("{}")),
                ("sprites/light@2x.png".into(), text("png")),
            ],
        )
        .unwrap();
        // The relief: images with no compression.
        let mut relief = sample(&[((1, 1, 0), b"alps")], r#"{"attribution":"Mapterhorn"}"#);
        relief[99] = 4;
        std::fs::write(dir.path().join("relief.pmtiles"), relief).unwrap();
        let open = |list: &[&str], cache: &str| {
            let urls = crate::Locations { basemap: Some(list.iter().map(|n| url(n)).collect::<Vec<_>>().join(" ")), ..Default::default() };
            crate::open(&urls, &dir.path().join(cache), std::time::Duration::ZERO)
        };
        let app = open(&["relief.pmtiles", "be.pmtiles", "fr.tar", "files.tar"], "cache").unwrap();
        while ask(&app, "/health/ready").await.0 != StatusCode::OK {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }

        // The two regions have `0/0/0`: the first one gives it.
        for (path, size) in [("/basemap/0/0/0", "be"), ("/basemap/3/4/2.mvt", "brussels"), ("/basemap/4/8/5", "paris")] {
            let (status, headers, bytes) = ask(&app, path).await;
            assert_eq!(
                (status, &headers["content-encoding"], &headers["access-control-allow-origin"]),
                (StatusCode::OK, &HeaderValue::from_static("gzip"), &HeaderValue::from_static("*"))
            );
            assert!(bytes.starts_with(&[0x1f, 0x8b]) && bytes[bytes.len() - 4..] == (size.len() as u32).to_le_bytes(), "{path}");
        }
        assert_eq!(ask(&app, "/basemap/5/1/1").await.0, StatusCode::NO_CONTENT);
        for path in
            ["/basemap/a/0/0", "/basemap/styles/no.json", "/basemap/fonts/Arial/0-255.pbf", "/basemap/fonts/Noto%20Sans%20Regular/0-9.pbf", "/basemap/x"]
        {
            assert_eq!(ask(&app, path).await.0, StatusCode::NOT_FOUND, "{path}");
        }

        let json = async |path: &str| serde_json::from_slice::<Value>(&ask(&app, path).await.2).unwrap();
        let t = json("/basemap/tiles.json").await;
        assert_eq!((&t["tiles"][0], &t["minzoom"], &t["maxzoom"]), (&json!("https://map.test:81/basemap/{z}/{x}/{y}"), &json!(0), &json!(4)));
        assert_eq!(t["attribution"], format!("OSM {WORLDCOVER}"));
        let s = json("/basemap/styles/light.json").await;
        assert_eq!(
            (&s["glyphs"], &s["sprite"]),
            (&json!("https://map.test:81/basemap/fonts/{fontstack}/{range}.pbf"), &json!("https://map.test:81/basemap/sprites/light"))
        );
        assert_eq!(
            json("/basemap/catalog.json").await,
            json!({ "styles": ["light"], "fonts": ["Noto Sans Regular"], "sprites": ["light"], "relief": true, "pmtiles": ["map", "map-2", "relief"] })
        );
        let r = json("/basemap/relief.json").await;
        assert_eq!(
            (&r["tiles"][0], &r["encoding"], &r["attribution"]),
            (&json!("https://map.test:81/basemap/relief/{z}/{x}/{y}"), &json!("terrarium"), &json!("Mapterhorn"))
        );
        assert_eq!(ask(&app, "/basemap/relief/1/1/0").await.1["content-type"], "image/webp");
        assert_eq!(ask(&app, "/basemap/fonts/Arial,Noto%20Sans%20Regular/0-255.pbf").await.2, b"glyphs");
        let empty = ask(&app, "/basemap/fonts/Noto%20Sans%20Regular/256-511.pbf").await;
        assert_eq!((empty.0, empty.2.len()), (StatusCode::OK, 0));
        assert_eq!(ask(&app, "/basemap/sprites/light@2x.png").await.1["content-type"], "image/png");
        assert_eq!(ask(&app, "/basemap/attribution").await.2, b"credits");
        // The probe of the server gives the state of each Service.
        assert_eq!(json("/health/ready").await["basemap"]["artifact"], "2026-W52,be,mine,relief");

        let part = async |method: &str, name: &str, header: (&str, &str)| {
            let req = Request::builder().method(method).uri(format!("/basemap/pmtiles/{name}")).header(header.0, header.1);
            let res = app.clone().oneshot(req.body(axum::body::Body::empty()).unwrap()).await.unwrap();
            let (parts, body) = res.into_parts();
            (parts.status.as_u16(), parts.headers, axum::body::to_bytes(body, 1 << 20).await.unwrap())
        };
        let file = std::fs::read(dir.path().join("be.pmtiles")).unwrap();
        let (status, headers, bytes) = part("GET", "map.pmtiles", ("range", "bytes=0-16383")).await;
        assert_eq!(
            (status, &headers["content-range"], &bytes[..]),
            (206, &HeaderValue::from_str(&format!("bytes 0-{}/{}", file.len() - 1, file.len())).unwrap(), &file[..])
        );
        let etag = headers["etag"].to_str().unwrap().to_owned();
        assert_eq!(part("GET", "map.pmtiles", ("range", "bytes=7-7")).await.2, [3][..]);
        assert_eq!(part("GET", "map-2.pmtiles", ("range", "bytes=0-6")).await.2, b"PMTiles"[..]);
        assert_ne!(part("GET", "map-2.pmtiles", ("range", "bytes=0-6")).await.1["etag"], etag);
        assert_eq!(part("HEAD", "map.pmtiles", ("accept", "*/*")).await.1["content-length"], file.len().to_string());
        assert_eq!(part("OPTIONS", "map.pmtiles", ("origin", "https://globe.test")).await.0, 204);
        for (name, header, status) in [
            ("map.pmtiles", ("accept", "*/*"), 416),
            ("map.pmtiles", ("range", "bytes=99999999-"), 416),
            ("map.pmtiles", ("if-match", "\"old\""), 412),
            ("map-3.pmtiles", ("range", "bytes=0-6"), 404),
        ] {
            assert_eq!(part("GET", name, header).await.0, status, "{name} {header:?}");
        }

        let no_map = storage::Artifact::open(&url("files.tar"), &dir.path().join("no-map")).unwrap();
        assert!(Basemap::load(&[Arc::new(no_map)]).err().unwrap().to_string().contains("no PMTiles file"));
    }

    #[test]
    fn the_url_of_the_server() {
        let mut h = HeaderMap::new();
        assert_eq!(base(&h, None), "http://localhost/basemap/");
        h.insert("host", HeaderValue::from_static("a\"b"));
        h.insert("x-forwarded-proto", HeaderValue::from_static("javascript"));
        assert_eq!(base(&h, None), "http://localhost/basemap/");
        assert_eq!(base(&h, Some("https://map.example.com/atlas")), "https://map.example.com/atlas/basemap/");
    }
}
