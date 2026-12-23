//! The Basemap: Map tiles, Styles, Glyphs and Sprites from one Artifact or more (`docs/architecture/basemap.md`).

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::sync::{Arc, LazyLock};

use axum::body::Bytes;
use axum::extract::{Extension, Path, Request};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};
use storage::{Artifact, Pmtiles, pmtiles::{MAP, RELIEF}};

use crate::live::{Live, Service};
use crate::{count, metrics};

/// The start of the URLs in a Style: the server writes its own URL in its place.
const SCHEME: &str = "basemap://";
/// A Swap can change the Map tiles and the files: a browser reads them again after one hour.
const CACHE: &str = "public, max-age=3600";
/// The credit that the layer `landcover` asks for.
const WORLDCOVER: &str = r#"<a href="https://esa-worldcover.org">© ESA WorldCover</a>"#;

/// The credit of the relief. The page has the credits of all its sources.
const MAPTERHORN: &str = r#"<a href="https://mapterhorn.com/attribution">© Mapterhorn</a>"#;

/// The URL that the clients use, for example `https://map.example.com`. Without it, the server reads the headers.
static SERVER_URL: LazyLock<Option<String>> = LazyLock::new(|| std::env::var("PNEX_ATLAS_SERVER_URL").ok().map(|u| u.trim().trim_end_matches('/').to_owned()).filter(|u| !u.is_empty()));

pub(crate) struct Basemap {
    maps: Vec<Pmtiles>,
    /// The heights of the ground, in the Terrarium format.
    relief: Vec<Pmtiles>,
    /// `styles/…`, `fonts/…` and `sprites/…`.
    files: BTreeMap<String, Bytes>,
    credits: String,
    week: String,
    /// The TileJSON without `tiles`.
    tilejson: Value,
}

impl Service for Basemap {
    const NAME: &str = "Basemap";
    const ENTRIES: &[&str] = &[MAP, RELIEF, "styles/", "fonts/", "sprites/"];

    /// If two Artifacts have the same Map tile or the same file, the first one gives it.
    fn load(artifacts: &[Arc<Artifact>]) -> Result<Basemap, Box<dyn Error + Send + Sync>> {
        let (mut maps, mut relief, mut files, mut weeks, mut credits) = (Vec::new(), Vec::new(), BTreeMap::new(), BTreeSet::new(), Vec::new());
        for artifact in artifacts {
            for (name, list) in [(MAP, &mut maps), (RELIEF, &mut relief)] {
                list.extend(artifact.pmtiles(name).map_err(|e| format!("{}: {e}", artifact.manifest.week))?);
            }
            for (name, bytes) in artifact.small_files(&[MAP, RELIEF])? {
                if name == "ATTRIBUTION.md" {
                    credits.push(String::from_utf8(bytes)?);
                } else {
                    files.entry(name).or_insert(Bytes::from(bytes));
                }
            }
            weeks.insert(artifact.manifest.week.as_str());
        }
        credits.dedup();
        let tilejson = tilejson(&maps)?;
        Ok(Basemap { maps, relief, files, credits: credits.join("\n"), week: weeks.into_iter().collect::<Vec<_>>().join(","), tilejson })
    }

    fn week(&self) -> Option<&str> {
        Some(&self.week)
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
        .route("/relief.json", get(relief_json))
        .route("/relief/{z}/{x}/{y}", get(relief_tile))
        .route("/catalog.json", get(catalog))
        .route("/{z}/{x}/{y}", get(tile))
        .route("/styles/{name}", get(style))
        .route("/fonts/{fonts}/{range}", get(glyphs))
        .route("/sprites/{name}", get(sprite))
        .route("/health/live", get(|| async { "ok" }))
        .route("/health/ready", get(|Extension(data): Extension<Arc<Basemap>>| async move { Json(json!({ "status": "ready", "artifact": data.week })) }))
        .route("/metrics", get(|| async { metrics(&[]) }))
        .route("/attribution", get(|Extension(data): Extension<Arc<Basemap>>| async move { ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], data.credits.clone()) }))
        .fallback(|| async { not_found("not found") })
        .layer(axum::middleware::from_fn_with_state(live, count::<Basemap>))
        .layer(axum::middleware::map_response(|mut res: Response| async {
            res.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
            res
        }))
}

/// D92: the Basemap is complete under its prefix. Alone, it is at the root too: the probes use the same paths for each Service.
pub(crate) fn join(basemap: Router, others: Option<Router>) -> Router {
    Router::new().nest_service("/basemap", basemap.clone()).fallback_service(others.unwrap_or(basemap))
}

fn not_found(text: &str) -> Response {
    (StatusCode::NOT_FOUND, Json(json!({ "error": text }))).into_response()
}

/// The URL of the Basemap for this client. MapLibre refuses a relative URL for the Sprite.
fn base(headers: &HeaderMap, server_url: Option<&str>) -> String {
    let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).map(str::trim);
    let root = server_url.map(str::to_owned).unwrap_or_else(|| {
        let scheme = text("x-forwarded-proto").filter(|s| ["http", "https"].contains(s)).unwrap_or("http");
        // The text goes in a JSON string.
        let host = text("host").filter(|h| h.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_:[]".contains(&b))).unwrap_or("localhost");
        format!("{scheme}://{host}")
    });
    format!("{root}/basemap/")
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

async fn relief_json(Extension(data): Extension<Arc<Basemap>>, headers: HeaderMap) -> Response {
    if data.relief.is_empty() {
        return not_found("the Basemap has no relief");
    }
    with_urls(json!({
        "tilejson": "3.0.0",
        "name": "PNeX Atlas Relief",
        "attribution": MAPTERHORN,
        "minzoom": data.relief.iter().map(|m| m.zooms[0]).min(),
        "maxzoom": data.relief.iter().map(|m| m.zooms[1]).max(),
        "tiles": [format!("{}relief/{{z}}/{{x}}/{{y}}", base(&headers, SERVER_URL.as_deref()))],
    }).to_string())
}

/// The Style with the shadows of the relief under its water, its roads and its names. A Style with its own relief does not change.
fn with_relief(text: &str) -> Option<String> {
    let mut style: Value = serde_json::from_str(text).ok()?;
    let sources = style["sources"].as_object_mut()?;
    if sources.values().any(|s| s["type"] == "raster-dem") {
        return None;
    }
    sources.insert("relief".into(), json!({ "type": "raster-dem", "url": format!("{SCHEME}relief.json"), "encoding": "terrarium", "tileSize": 512 }));
    let layers = style["layers"].as_array_mut()?;
    let at = layers.iter().position(|l| l["source-layer"] == "water").or_else(|| layers.iter().position(|l| l["type"] == "line" || l["type"] == "symbol")).unwrap_or(layers.len());
    layers.insert(at, json!({ "id": "relief", "type": "hillshade", "source": "relief", "paint": { "hillshade-exaggeration": 0.3 } }));
    Some(style.to_string())
}

async fn style(Extension(data): Extension<Arc<Basemap>>, Path(name): Path<String>, headers: HeaderMap) -> Response {
    let Some(text) = data.files.get(&format!("styles/{name}")).and_then(|b| std::str::from_utf8(b).ok()) else { return not_found("unknown style") };
    let relief = if data.relief.is_empty() { None } else { with_relief(text) };
    with_urls(relief.as_deref().unwrap_or(text).replace(SCHEME, &base(&headers, SERVER_URL.as_deref())))
}

/// The names of the Styles, of the fonts and of the Sprites.
async fn catalog(Extension(data): Extension<Arc<Basemap>>) -> Response {
    let names = |folder: &str, end: &str| -> BTreeSet<&str> { data.files.keys().filter_map(|f| f.strip_prefix(folder)?.strip_suffix(end)).filter(|n| !n.ends_with("@2x")).collect() };
    let fonts: BTreeSet<&str> = data.files.keys().filter_map(|f| Some(f.strip_prefix("fonts/")?.split_once('/')?.0)).collect();
    Json(json!({ "styles": names("styles/", ".json"), "fonts": fonts, "sprites": names("sprites/", ".json") })).into_response()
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
                eprintln!("read of the Map tile {z}/{x}/{y}: {e}");
                return (StatusCode::SERVICE_UNAVAILABLE, [(header::RETRY_AFTER, "1")], Json(json!({ "error": "a read of the Map tiles failed" }))).into_response();
            }
        }
    }
    (StatusCode::NO_CONTENT, [(header::CACHE_CONTROL, CACHE)]).into_response()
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
    let is_range = range.strip_suffix(".pbf").and_then(|r| r.split_once('-')).is_some_and(|(a, b)| matches!((a.parse::<u32>(), b.parse::<u32>()), (Ok(a), Ok(b)) if a % 256 == 0 && b == a + 255));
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

    #[tokio::test(flavor = "multi_thread")]
    async fn two_regions_and_the_files_of_a_third_artifact() {
        let dir = tempfile::tempdir().unwrap();
        let url = |n: &str| format!("file://{}/{n}", dir.path().display());
        let text = |s: &str| Content::Bytes(s.as_bytes().to_vec());
        let metadata = r#"{"attribution":"OSM","vector_layers":[{"id":"landcover"}]}"#;
        // The first region is a PMTiles file with no tar.
        std::fs::write(dir.path().join("be.pmtiles"), sample(&[((0, 0, 0), b"be"), ((3, 4, 2), b"brussels")], metadata)).unwrap();
        pack(&dir.path().join("fr.tar"), "2026-W52", vec![
            (MAP.into(), Content::Bytes(sample(&[((0, 0, 0), b"fr"), ((4, 8, 5), b"paris")], metadata))),
            ("ATTRIBUTION.md".into(), text("credits")),
        ]).unwrap();
        pack(&dir.path().join("files.tar"), "mine", vec![
            ("styles/light.json".into(), text(r#"{"glyphs":"basemap://fonts/{fontstack}/{range}.pbf","sprite":"basemap://sprites/light"}"#)),
            ("fonts/Noto Sans Regular/0-255.pbf".into(), text("glyphs")),
            ("sprites/light.json".into(), text("{}")),
            ("sprites/light@2x.png".into(), text("png")),
        ]).unwrap();
        let open = |list: &[&str], cache: &str| {
            let urls = crate::Locations { basemap: Some(list.iter().map(|n| url(n)).collect::<Vec<_>>().join(" ")), ..Default::default() };
            crate::open(&urls, &dir.path().join(cache), std::time::Duration::ZERO)
        };
        let app = open(&["be.pmtiles", "fr.tar", "files.tar"], "cache").unwrap();

        // The two regions have `0/0/0`: the first one gives it.
        for (path, size) in [("/basemap/0/0/0", "be"), ("/basemap/3/4/2.mvt", "brussels"), ("/basemap/4/8/5", "paris")] {
            let (status, headers, bytes) = ask(&app, path).await;
            assert_eq!((status, &headers["content-encoding"], &headers["access-control-allow-origin"]), (StatusCode::OK, &HeaderValue::from_static("gzip"), &HeaderValue::from_static("*")));
            assert!(bytes.starts_with(&[0x1f, 0x8b]) && bytes[bytes.len() - 4..] == (size.len() as u32).to_le_bytes(), "{path}");
        }
        assert_eq!(ask(&app, "/basemap/5/1/1").await.0, StatusCode::NO_CONTENT);
        for path in ["/basemap/a/0/0", "/basemap/styles/no.json", "/basemap/fonts/Arial/0-255.pbf", "/basemap/fonts/Noto%20Sans%20Regular/0-9.pbf", "/basemap/x"] {
            assert_eq!(ask(&app, path).await.0, StatusCode::NOT_FOUND, "{path}");
        }

        let json = async |path: &str| serde_json::from_slice::<Value>(&ask(&app, path).await.2).unwrap();
        let t = json("/basemap/tiles.json").await;
        assert_eq!((&t["tiles"][0], &t["minzoom"], &t["maxzoom"]), (&json!("https://map.test:81/basemap/{z}/{x}/{y}"), &json!(0), &json!(4)));
        assert_eq!(t["attribution"], format!("OSM {WORLDCOVER}"));
        let s = json("/basemap/styles/light.json").await;
        assert_eq!((&s["glyphs"], &s["sprite"]), (&json!("https://map.test:81/basemap/fonts/{fontstack}/{range}.pbf"), &json!("https://map.test:81/basemap/sprites/light")));
        assert_eq!(json("/basemap/catalog.json").await, json!({ "styles": ["light"], "fonts": ["Noto Sans Regular"], "sprites": ["light"] }));
        assert_eq!(ask(&app, "/basemap/fonts/Arial,Noto%20Sans%20Regular/0-255.pbf").await.2, b"glyphs");
        let empty = ask(&app, "/basemap/fonts/Noto%20Sans%20Regular/256-511.pbf").await;
        assert_eq!((empty.0, empty.2.len()), (StatusCode::OK, 0));
        assert_eq!(ask(&app, "/basemap/sprites/light@2x.png").await.1["content-type"], "image/png");
        assert_eq!(ask(&app, "/basemap/attribution").await.2, b"credits");
        // The probes of a server with the Basemap only.
        assert_eq!(json("/health/ready").await["artifact"], "2026-W52,be,mine");

        // The relief is off until an Artifact has it.
        assert_eq!(ask(&app, "/basemap/relief.json").await.0, StatusCode::NOT_FOUND);
        pack(&dir.path().join("relief.tar"), "2026-W52", vec![(RELIEF.into(), Content::Bytes(sample(&[((0, 0, 0), b"heights")], "{}")))]).unwrap();
        pack(&dir.path().join("style.tar"), "mine", vec![("styles/a.json".into(), text(r#"{"sources":{},"layers":[{"id":"earth","type":"fill"},{"id":"w","type":"fill","source-layer":"water"}]}"#))]).unwrap();
        let app = open(&["be.pmtiles", "relief.tar", "style.tar"], "relief").unwrap();
        let json = async |path: &str| serde_json::from_slice::<Value>(&ask(&app, path).await.2).unwrap();
        assert_eq!(json("/basemap/relief.json").await["tiles"][0], "https://map.test:81/basemap/relief/{z}/{x}/{y}");
        assert_ne!(ask(&app, "/basemap/relief/0/0/0").await.2, ask(&app, "/basemap/0/0/0").await.2);
        let s = json("/basemap/styles/a.json").await;
        assert_eq!((&s["sources"]["relief"]["url"], &s["layers"][1]["type"]), (&json!("https://map.test:81/basemap/relief.json"), &json!("hillshade")));
        assert!(with_relief(&s.to_string()).is_none());

        assert!(open(&["files.tar"], "no-map").unwrap_err().to_string().contains("no PMTiles file"));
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
