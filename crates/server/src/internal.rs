//! The HTTP interfaces of the services that `pelias/api` calls (D145): `pelias/placeholder`, `pelias/parser`,
//! `pelias/pip-service`, `pelias/libpostal-service` and `pelias/interpolation`. Each service has its prefix, thus its URL in `pelias.json` is
//! `http://<host>/<prefix>`.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Extension, Path};
use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde_json::{Value, json};

use crate::interpolation::Found;
use crate::{Data, http};

/// The routes, as `OPENAPI` lists them.
pub const ROUTES: [&str; 8] = [
    "/placeholder/parser/search",
    "/placeholder/parser/findbyid",
    "/placeholder/parser/query",
    "/placeholder/parser/tokenize",
    "/parser/parser/parse",
    "/pip/{lon}/{lat}",
    "/libpostal/parse",
    "/interpolation/search/geojson",
];

type Query = Vec<(String, String)>;

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    let route = |f: fn(&Data, &Query) -> Response| get(move |Extension(data): Extension<Arc<Data>>, uri: Uri| async move { f(&data, &http::query(&uri)) });
    Router::new()
        .route(ROUTES[0], route(search))
        .route(ROUTES[1], route(find_by_id))
        .route(ROUTES[2], route(query))
        .route(ROUTES[3], route(tokenize))
        .route(ROUTES[4], route(|_, q| parse(q)))
        .route(
            ROUTES[5],
            get(|Extension(data): Extension<Arc<Data>>, Path((lon, lat)): Path<(String, String)>, uri: Uri| async move {
                pip(&data, &lon, &lat, &http::query(&uri))
            }),
        )
        .route(ROUTES[6], route(|_, q| libpostal(q)))
        .route(ROUTES[7], route(interpolation))
}

/// The first value of `key`, as `req.query[key]` for one value.
fn first<'a>(q: &'a Query, key: &str) -> Option<&'a str> {
    q.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn json(status: StatusCode, body: String) -> Response {
    (status, [(header::CONTENT_TYPE, "application/json; charset=utf-8")], body).into_response()
}

fn ok(v: &impl serde::Serialize) -> Response {
    json(StatusCode::OK, serde_json::to_string(v).expect("JSON of a response"))
}

fn failed(e: impl std::fmt::Display) -> Response {
    eprintln!("read of the areas: {e}");
    json(StatusCode::INTERNAL_SERVER_ERROR, "{}".into())
}

/// Pelias sends 140 characters at most: the cost of some of these searches is the square of the number of words, or more.
fn cut(text: &str) -> &str {
    text.char_indices().nth(140).map_or(text, |(i, _)| &text[..i])
}

/// `text` with `mode=live`: the last word can be partial, except after a space.
fn text(q: &Query) -> String {
    let text = cut(first(q, "text").unwrap_or(""));
    match first(q, "mode") {
        Some("live") if text.ends_with(' ') => text.trim().to_owned(),
        Some("live") => format!("{text}{}", placeholder::PARTIAL_TOKEN_SUFFIX),
        _ => text.to_owned(),
    }
}

/// `routes/search.js`. The `placetype` filter is `_util.js` `arrayParam`: `placetype=a,b` or `placetype[]=a`.
fn search(data: &Data, q: &Query) -> Response {
    let types: Vec<&str> = q
        .iter()
        .filter(|(k, _)| k == "placetype" || k == "placetype[]")
        .flat_map(|(k, v)| if k == "placetype" { v.split(',').collect() } else { vec![v.as_str()] })
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .collect();
    match data.placeholder.search(&text(q), first(q, "lang")) {
        Ok(mut results) => {
            if !types.is_empty() {
                results.retain(|r| types.contains(&r.placetype.as_str()));
            }
            ok(&results)
        }
        Err(e) => failed(e),
    }
}

/// `routes/findbyid.js`: an object keyed by id, 404 if no id exists.
fn find_by_id(data: &Data, q: &Query) -> Response {
    // `parseInt`: the leading digits of each part.
    let ids: Vec<i64> = first(q, "ids")
        .unwrap_or("")
        .split(',')
        .filter_map(|id| {
            let id = id.trim();
            let end = id.char_indices().find(|&(i, c)| !(c.is_ascii_digit() || (i == 0 && (c == '-' || c == '+')))).map_or(id.len(), |(i, _)| i);
            id[..end].parse().ok()
        })
        .collect();
    match data.placeholder.find_by_id(&ids, first(q, "lang")) {
        Ok(docs) if docs.is_empty() => json(StatusCode::NOT_FOUND, "{}".into()),
        // The keys of a JS object with integer keys are in numeric order: the `Map` of `serde_json` sorts them as text.
        Ok(docs) => json(StatusCode::OK, format!("{{{}}}", docs.iter().map(|(id, d)| format!("\"{id}\":{d}")).collect::<Vec<_>>().join(","))),
        Err(e) => failed(e),
    }
}

/// `routes/query.js`.
fn query(data: &Data, q: &Query) -> Response {
    data.placeholder.query(&text(q)).map_or_else(failed, |ids| ok(&ids))
}

/// `routes/tokenize.js`.
fn tokenize(data: &Data, q: &Query) -> Response {
    data.placeholder.tokenize(&text(q)).map_or_else(failed, |groups| ok(&groups))
}

/// `server/routes/parse.js` of `pelias/parser`.
// shortcut: no `debug` output (the text table of `DebugOutputBuilder`), add it if a client asks for it.
fn parse(q: &Query) -> Response {
    ok(&parsed(cut(first(q, "text").unwrap_or(""))))
}

fn parsed(text: &str) -> Value {
    let body = parser::input(text);
    let solutions: Vec<Value> = parser::parse(text)
        .iter()
        .map(|s| {
            let pairs: Vec<Value> = s.pairs.iter().map(|p| json!({ "label": p.label, "value": p.body, "start": p.start, "end": p.end })).collect();
            json!({ "score": s.score, "classifications": pairs })
        })
        .collect();
    json!({ "input": { "body": body, "start": 0, "end": body.encode_utf16().count() }, "solutions": solutions })
}

/// `app.js` of `pelias/pip-service` with `localPipResolver.js`: the areas by placetype, in the order of the lookup.
fn pip(data: &Data, lon: &str, lat: &str, q: &Query) -> Response {
    // `_.isFinite(_.toNumber(value))` on a value that is not blank.
    let number = |s: &str| s.trim().parse::<f64>().ok().filter(|n| n.is_finite());
    let (Some(lon), Some(lat)) = (number(lon), number(lat)) else {
        return (StatusCode::BAD_REQUEST, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], "Cannot parse input").into_response();
    };
    let asked: Vec<&str> = first(q, "layers").unwrap_or("").split(',').map(str::trim).filter(|l| !l.is_empty()).collect();
    let layers = if asked.is_empty() { admin::LAYERS } else { &asked[..] };
    let mut out: Vec<(String, Vec<Value>)> = Vec::new();
    for a in data.areas.lookup(lon, lat, layers) {
        let mut parent = json!({ "id": a.id, "name": a.name });
        if let Some(abbr) = &a.abbr {
            parent["abbr"] = json!(abbr);
        }
        parent["centroid"] = json!({ "lat": a.centroid.0, "lon": a.centroid.1 });
        if let Some(bbox) = &a.bbox {
            parent["bounding_box"] = json!(bbox);
        }
        match out.iter_mut().find(|(t, _)| *t == a.placetype) {
            Some((_, list)) => list.push(parent),
            None => out.push((a.placetype, vec![parent])),
        }
    }
    let body = out.iter().map(|(t, list)| format!("{}:{}", json!(t), json!(list))).collect::<Vec<_>>().join(",");
    json(StatusCode::OK, format!("{{{body}}}"))
}

/// `/parse` of `wof-libpostal-server` (the image `pelias/libpostal-service`).
fn libpostal(q: &Query) -> Response {
    let Some(address) = first(q, "address").filter(|a| !a.is_empty()) else {
        return (StatusCode::BAD_REQUEST, "Missing address").into_response();
    };
    match postal::parse(cut(address)) {
        Some(parts) => ok(&parts.iter().map(|(label, value)| json!({ "label": label, "value": value })).collect::<Vec<_>>()),
        None => (StatusCode::SERVICE_UNAVAILABLE, "libpostal is not ready").into_response(),
    }
}

/// `/search/geojson` of `pelias/interpolation`: `{}` if there is no answer.
// shortcut: no `/search/table`, `/extract` and `/street`, which only the demo page uses.
fn interpolation(data: &Data, q: &Query) -> Response {
    let coordinate = |k: &str| first(q, k).and_then(|v| v.trim().parse::<f64>().ok()).filter(|n| n.is_finite());
    let text = |k: &str| first(q, k).map(|v| cut(v.trim())).filter(|v| !v.is_empty());
    let bad = |message: &str| json(StatusCode::BAD_REQUEST, json!({ "message": message }).to_string());
    let Some(lat) = coordinate("lat") else { return bad("invalid latitude") };
    let Some(lon) = coordinate("lon") else { return bad("invalid longitude") };
    let Some(number) = text("number").filter(|n| n.starts_with(|c: char| c.is_ascii_digit())) else { return bad("invalid number") };
    let Some(street) = text("street") else { return bad("invalid street") };
    let mut p = match crate::interpolation::find(data, &serde_json::Map::new(), street, &json!({ "center": [lon, lat] }), None, number) {
        None => return ok(&json!({})),
        Some(Found::Between(lat, lon)) => json!({ "type": "interpolated", "source": "mixed", "number": number, "lat": lat, "lon": lon }),
        Some(Found::House(p)) => {
            let mut gid = p["gid"].as_str().unwrap_or("").splitn(3, ':');
            let source = match gid.next() {
                Some("openaddresses") => "OA",
                Some("openstreetmap") => "OSM",
                s => s.unwrap_or(""),
            };
            json!({ "type": "exact", "source": source, "source_id": gid.nth(1), "number": p["address"]["number"][0], "lat": p["center"][1], "lon": p["center"][0] })
        }
    };
    for k in ["lat", "lon"] {
        p[k] = json!((p[k].as_f64().unwrap_or(0.0) * 1e7).round() / 1e7);
    }
    ok(&json!({ "type": "Feature", "geometry": { "type": "Point", "coordinates": [p["lon"], p["lat"]] }, "properties": p }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(s: &str) -> Query {
        http::query(&format!("/x?{s}").parse().unwrap())
    }

    #[test]
    fn live_mode() {
        assert_eq!(text(&q("text=par&mode=live")), format!("par{}", placeholder::PARTIAL_TOKEN_SUFFIX));
        assert_eq!(text(&q("text=paris%20&mode=live")), "paris");
        assert_eq!(text(&q("text=par")), "par");
    }

    #[test]
    fn parse_gives_the_spans() {
        let r = parsed("30 w 26th st, new york");
        assert_eq!(r["input"], json!({ "body": "30 w 26th st, new york", "start": 0, "end": 22 }));
        let best = &r["solutions"][0]["classifications"];
        assert!(best.as_array().unwrap().iter().any(|c| c["label"] == "housenumber" && c["value"] == "30" && c["start"] == 0 && c["end"] == 2), "{best}");
    }
}
