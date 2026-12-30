//! D159: `/context`, the facts of one position (`docs/architecture/run.md` §6.7). Each Service gives its part.

use std::sync::Arc;

use axum::extract::Extension;
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use serde_json::{Map, Value, json};
use tower_http::cors::{Any, CorsLayer};

use crate::basemap::Basemap;
use crate::live::{Live, Service};
#[cfg(feature = "routing")]
use crate::routing::Routing;
use crate::{Data, count, height, http, reverse_chain};

pub(crate) const ROUTE: &str = "/context";

const AREAS: [&str; 10] = ["country", "dependency", "macroregion", "region", "macrocounty", "county", "localadmin", "locality", "borough", "neighbourhood"];

/// The Services of this server. `None`: the Service is off, and the answer omits its part.
#[derive(Clone)]
pub(crate) struct Services {
    pub(crate) geocoder: Option<Live<Data>>,
    #[cfg(feature = "routing")]
    pub(crate) router: Option<Live<Routing>>,
    pub(crate) basemap: Option<Live<Basemap>>,
}

pub(crate) fn router(services: Services) -> Router {
    // The slots, the time limit and the metrics of a request come from one Service: the first one that is on.
    let (geocoder, basemap) = (services.geocoder.clone(), services.basemap.clone());
    #[cfg(feature = "routing")]
    let router = services.router.clone();
    let route = Router::new().route(ROUTE, axum::routing::get(context)).layer(Extension(services));
    let route = if let Some(live) = geocoder {
        route.layer(axum::middleware::from_fn_with_state(live, count::<Data>))
    } else if let Some(live) = basemap {
        route.layer(axum::middleware::from_fn_with_state(live, count::<Basemap>))
    } else {
        #[cfg(feature = "routing")]
        let route = match router {
            Some(live) => route.layer(axum::middleware::from_fn_with_state(live, count::<Routing>)),
            None => route,
        };
        route
    };
    route.layer(CorsLayer::new().allow_origin(Any).allow_methods(Any).allow_headers(Any))
}

fn error(status: StatusCode, message: &str) -> Response {
    let mut res = (status, Json(json!({ "error": message }))).into_response();
    if status == StatusCode::SERVICE_UNAVAILABLE {
        res.headers_mut().insert(header::RETRY_AFTER, header::HeaderValue::from_static("1"));
    }
    res
}

/// The data of a Service that is on.
fn data<T: Service>(live: &Option<Live<T>>) -> Result<Option<Arc<T>>, Response> {
    let loads = || error(StatusCode::SERVICE_UNAVAILABLE, &format!("the {} loads its data", T::NAME));
    live.as_ref().map(|l| l.get().ok_or_else(loads)).transpose()
}

/// `lat` and `lon` of the URL.
pub(crate) fn position(q: &[(String, String)]) -> Option<[f64; 2]> {
    let get = |k: &str| q.iter().find(|(n, _)| n == k)?.1.trim().parse::<f64>().ok();
    let p = [get("lat")?, get("lon")?];
    (p[0].abs() <= 90.0 && p[1].abs() <= 180.0).then_some(p)
}

async fn context(Extension(services): Extension<Services>, headers: HeaderMap, uri: Uri) -> Response {
    answer(&services, &headers, &http::query(&uri)).unwrap_or_else(|e| e)
}

fn answer(services: &Services, headers: &HeaderMap, q: &[(String, String)]) -> Result<Response, Response> {
    let at =
        position(q).ok_or_else(|| error(StatusCode::BAD_REQUEST, "lat and lon are necessary: a latitude from -90 to 90 and a longitude from -180 to 180"))?;
    let mut out = Map::from_iter([("lat".to_owned(), json!(at[0])), ("lon".to_owned(), json!(at[1]))]);
    if let Some(data) = data(&services.geocoder)? {
        let lang = q.iter().find(|(k, _)| k == "lang").map(|(_, v)| v.as_str());
        out.insert("areas".into(), areas(&reverse(&data, headers, at, lang, "coarse")));
        out.insert("address".into(), address(&reverse(&data, headers, at, lang, "address,street")));
    }
    if let Some(data) = data(&services.basemap)? {
        let files = height::files(&data);
        if !files.is_empty() {
            let found = height::heights(&files, &[at], u8::MAX).map_err(|e| {
                eprintln!("read of the Relief: {e}");
                error(StatusCode::SERVICE_UNAVAILABLE, "a read of the Relief failed")
            })?;
            out.insert("height".into(), json!(found[0].map(|h| h.round())));
        }
    }
    #[cfg(feature = "routing")]
    if let Some(data) = data(&services.router)? {
        let failed = |e: String| error(StatusCode::SERVICE_UNAVAILABLE, &e);
        out.insert("road".into(), crate::routing::road(&data, at).map_err(failed)?);
        out.insert("time_zone".into(), crate::routing::time_zone(&data, at).map_err(failed)?);
    }
    Ok(Json(out).into_response())
}

/// The nearest Feature of `/v1/reverse` in these layers, or `null`.
fn reverse(data: &Data, headers: &HeaderMap, at: [f64; 2], lang: Option<&str>, layers: &str) -> Value {
    let mut q = vec![("point.lat", at[0].to_string()), ("point.lon", at[1].to_string()), ("size", "1".into()), ("layers", layers.into())];
    q.extend(lang.map(|l| ("lang", l.to_owned())));
    let q: Vec<(String, String)> = q.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
    let (_, Json(mut body)) = reverse_chain(data, headers, &q, false);
    body.pointer_mut("/features/0/properties").map(Value::take).unwrap_or_default()
}

/// From the country to the smallest area.
fn areas(p: &Value) -> Value {
    let area = |k: &&str| {
        let mut area = json!({ "type": k, "name": p[*k].as_str()?, "gid": p[format!("{k}_gid")] });
        if let (true, Some(code)) = (["country", "dependency", "region"].contains(k), p[format!("{k}_a")].as_str()) {
            area["code"] = json!(code);
        }
        Some(area)
    };
    AREAS.iter().filter_map(area).collect()
}

fn address(p: &Value) -> Value {
    if p.is_null() {
        return Value::Null;
    }
    let mut out = Map::new();
    for k in ["label", "layer", "housenumber", "street", "postalcode", "gid"] {
        if let Some(v) = p[k].as_str() {
            out.insert(k.into(), json!(v));
        }
    }
    out.insert("distance".into(), json!(p["distance"].as_f64().map(|km| (km * 1000.0).round())));
    out.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_position() {
        let q = |s: &str| http::query(&format!("/context?{s}").parse().unwrap());
        assert_eq!(position(&q("lat=49.6&lon=6.1")), Some([49.6, 6.1]));
        assert!(["lat=49.6", "lat=x&lon=1", "lat=91&lon=1", "lat=NaN&lon=1"].iter().all(|s| position(&q(s)).is_none()));
    }

    #[test]
    fn the_parts_of_the_geocoder() {
        let p = json!({ "country": "Luxembourg", "country_a": "LUX", "country_gid": "whosonfirst:country:1", "locality": "Ettelbruck", "locality_a": "ET",
            "label": "5 Grand-Rue, Ettelbruck", "distance": 0.012 });
        let areas = areas(&p);
        assert_eq!((&areas[0]["code"], &areas[1]["name"], &areas[1]["code"]), (&json!("LUX"), &json!("Ettelbruck"), &Value::Null));
        assert_eq!(address(&p), json!({ "label": "5 Grand-Rue, Ettelbruck", "distance": 12.0 }));
        assert_eq!(address(&Value::Null), Value::Null);
    }
}
