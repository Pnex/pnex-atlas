//! The Dashboard at `/ui` (`docs/architecture/ui.md` D47), from the binary (D166) or from a folder.

use std::path::Path;

use axum::Router;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use tower_http::services::{ServeDir, ServeFile};

/// The path, the `ETag` and the bytes.
type File = (&'static str, &'static str, &'static [u8]);

/// The files that `build.rs` puts in the binary. Empty: this binary has no Dashboard.
const FILES: &[File] = include!(concat!(env!("OUT_DIR"), "/dashboard.rs"));

/// `folder` is `PNEX_ATLAS_UI_DIR`. Not set: the files of the binary. Empty: no Dashboard.
pub(crate) fn router(folder: Option<&str>) -> Option<Router> {
    match folder {
        Some("") => None,
        Some(folder) => Some(from_folder(Path::new(folder))),
        None => (!FILES.is_empty()).then(|| from_files(FILES)),
    }
}

/// The routes of the Dashboard are client-side: an unknown path gets `index.html`, but not an unknown file of `assets`.
fn from_folder(ui: &Path) -> Router {
    let pages = ServeDir::new(ui).fallback(ServeFile::new(ui.join("index.html")));
    Router::new().nest_service("/ui/assets", ServeDir::new(ui.join("assets"))).nest_service("/ui", pages).layer(axum::middleware::map_response(cache))
}

fn from_files(files: &'static [File]) -> Router {
    let answer = move |uri: Uri, headers: HeaderMap| async move { file(files, uri.path(), &headers) };
    Router::new().route("/ui", get(answer)).route("/ui/", get(answer)).route("/ui/{*path}", get(answer)).layer(axum::middleware::map_response(cache))
}

fn file(files: &'static [File], path: &str, headers: &HeaderMap) -> Response {
    let path = path.strip_prefix("/ui").unwrap_or(path).trim_start_matches('/');
    let find = |name: &str| files.iter().find(|f| f.0 == name);
    let page = || if path.starts_with("assets/") { None } else { find("index.html") };
    let Some((name, tag, bytes)) = find(path).or_else(page) else { return StatusCode::NOT_FOUND.into_response() };
    let kind = match name.rsplit('.').next().unwrap_or_default() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript",
        "css" => "text/css",
        "wasm" => "application/wasm",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "json" => "application/json",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    };
    // `dx` puts a hash in the names of its files.
    let keep = if name.contains("-dxh") { "public, max-age=31536000, immutable" } else { "no-cache" };
    let same = headers.get_all(header::IF_NONE_MATCH).iter().filter_map(|v| v.to_str().ok()).any(|v| v.contains(tag));
    let fields = [(header::CONTENT_TYPE, kind), (header::ETAG, tag), (header::CACHE_CONTROL, keep)];
    if same { (StatusCode::NOT_MODIFIED, fields).into_response() } else { (fields, *bytes).into_response() }
}

/// During an update, the old server does not have the files of the new page. A browser or a CDN must not keep its answer.
async fn cache(mut res: Response) -> Response {
    let html = res.headers().get(header::CONTENT_TYPE).is_some_and(|t| t.as_bytes().starts_with(b"text/html"));
    if res.status() == StatusCode::NOT_FOUND {
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    } else if html {
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use tower::ServiceExt;

    /// The status, `cache-control` and `content-type`.
    async fn ask(app: &Router, path: &str, tag: &str) -> (u16, Option<String>, Option<String>) {
        let req = axum::http::Request::get(path).header("if-none-match", tag).body(axum::body::Body::empty()).unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        let text = |name: &str| res.headers().get(name).map(|v| v.to_str().unwrap().to_owned());
        (res.status().as_u16(), text("cache-control"), text("content-type"))
    }

    /// An old server that gives its page for a new script makes the Dashboard white for hours.
    #[tokio::test]
    async fn no_page_for_an_unknown_script() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("assets")).unwrap();
        std::fs::write(dir.path().join("index.html"), "<html>").unwrap();
        std::fs::write(dir.path().join("assets/map.js"), "1").unwrap();
        let folder = router(dir.path().to_str()).unwrap();
        let binary = from_files(&[("assets/a-dxh1.js", "\"1\"", b"1"), ("assets/map.js", "\"2\"", b"1"), ("index.html", "\"3\"", b"<html>")]);
        for app in [&folder, &binary] {
            for (path, status, keep) in
                [("/ui", 200, "no-cache"), ("/ui/", 200, "no-cache"), ("/ui/map", 200, "no-cache"), ("/ui/assets/b.js", 404, "no-store")]
            {
                let got = ask(app, path, "").await;
                assert_eq!((got.0, got.1.as_deref()), (status, Some(keep)), "{path}");
            }
            assert_eq!(ask(app, "/ui/assets/map.js", "").await.2.as_deref(), Some("text/javascript"));
        }
        assert!(ask(&binary, "/ui/assets/a-dxh1.js", "").await.1.unwrap().ends_with("immutable"));
        assert_eq!((ask(&binary, "/ui/assets/map.js", "\"2\"").await.0, ask(&binary, "/ui/assets/map.js", "\"9\"").await.0), (304, 200));
        assert!(router(Some("")).is_none());
    }
}
