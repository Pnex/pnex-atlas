//! The HTTP layer of `pelias/api`: `app.js`, `middleware/{headers,cors,robots,options,404,500}.js`, the path rules of
//! Express and the query string of `qs` (D68).

use axum::Json;
use axum::extract::Request;
use axum::http::{HeaderValue, Method, StatusCode, Uri, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::json;

/// Express reads `/V1/Search/` as `/v1/search`.
pub async fn normalize_path(mut req: Request) -> Request {
    let path = req.uri().path();
    let trimmed = path.strip_suffix('/').filter(|p| !p.is_empty()).unwrap_or(path).to_ascii_lowercase();
    if trimmed != path {
        let target = req.uri().query().map_or(trimmed.clone(), |q| format!("{trimmed}?{q}"));
        if let Ok(uri) = target.parse() {
            *req.uri_mut() = uri;
        }
    }
    req
}

/// The state of the server. These routes read no Index.
pub fn is_probe(path: &str) -> bool {
    path.starts_with("/health/") || ["/metrics", "/nominatim/status", "/nominatim/status.php", "/photon/status", "/addok/health"].contains(&path)
}

/// The headers of each response, and the response to `OPTIONS` (CORS preflight).
pub async fn headers(req: Request, next: Next) -> Response {
    let path = req.uri().path();
    let probe = is_probe(path);
    let mut res = if req.method() == Method::OPTIONS { "OK".into_response() } else { next.run(req).await };
    // Pelias gives `public` to its errors too. A cache must not keep a failure of the server, or the state of a probe.
    let cache = if probe || res.status().is_server_error() { "no-store" } else { "public" };
    let h = res.headers_mut();
    if h.get(header::CONTENT_TYPE).is_some_and(|v| v == "application/json") {
        h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"));
    }
    for (name, value) in [
        ("charset", "utf8"),
        ("cache-control", cache),
        ("server", concat!("Pelias/", env!("CARGO_PKG_VERSION"))),
        ("x-powered-by", "pelias"),
        ("access-control-allow-origin", "*"),
        ("access-control-allow-methods", "GET, OPTIONS"),
        ("access-control-allow-headers", "X-Requested-With,content-type"),
        ("x-robots-tag", "none"),
        // Not in Pelias: without it, a shared cache gives one language to all the clients (RFC 9110, 12.5.5).
        ("vary", "Accept-Language"),
    ] {
        h.insert(name, HeaderValue::from_static(value));
    }
    res
}

/// `middleware/404.js`. Pelias gives it for a method that the route does not have too.
pub async fn not_found() -> impl IntoResponse {
    (StatusCode::NOT_FOUND, Json(json!({ "error": "not found: invalid path" })))
}

/// `middleware/500.js`, for a panic in a handler.
pub fn panic() -> Response {
    (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "internal server error" }))).into_response()
}

/// The parameters of the query string, decoded as `qs` does: a value with incorrect UTF-8 or `%` stays as it is.
pub fn query(uri: &Uri) -> Vec<(String, String)> {
    let raw = uri.query().unwrap_or("");
    raw.split('&').filter(|p| !p.is_empty()).map(|p| p.split_once('=').unwrap_or((p, ""))).map(|(k, v)| (decode(k), decode(v))).filter(|(k, _)| !k.is_empty()).collect()
}

fn decode(s: &str) -> String {
    let s = s.replace('+', " ");
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = |j: usize| b.get(j).and_then(|c| (*c as char).to_digit(16));
            let (Some(h), Some(l)) = (hex(i + 1), hex(i + 2)) else { return s };
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or(s)
}

#[cfg(test)]
mod tests {
    #[test]
    fn query_as_qs() {
        let q = |s: &str| super::query(&format!("/v1/search?{s}").parse().unwrap());
        let p = |k: &str, v: &str| (k.to_owned(), v.to_owned());
        assert_eq!(q("text=gare+du%20nord&&size&size%5Ba%5D=1"), [p("text", "gare du nord"), p("size", ""), p("size[a]", "1")]);
        // Incorrect percent-encoding, then incorrect UTF-8.
        assert_eq!(q("text=%E0%A4%A&lang=%ff+a"), [p("text", "%E0%A4%A"), p("lang", "%ff a")]);
    }
}
