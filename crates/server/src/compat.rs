//! The HTTP interfaces of Nominatim, Photon and Addok on the Pelias chains (D69, `docs/architecture/run.md` §6.4).
//! Each request becomes a Pelias request, and each Pelias Feature becomes a place of the other API.

use std::sync::Arc;

use axum::extract::Extension;
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Map, Value, json};

use crate::{Data, Reply, http};

mod batch;
mod tags;

use tags::{Tags, tag};

/// Each API has its prefix: `/search`, `/reverse` and `/status` exist in more than one of them.
pub const ROUTES: [&str; 13] = [
    "/nominatim/search",
    "/nominatim/reverse",
    "/nominatim/lookup",
    "/nominatim/status",
    "/photon/api",
    "/photon/structured",
    "/photon/reverse",
    "/photon/status",
    "/addok/search",
    "/addok/reverse",
    "/addok/health",
    "/addok/search/csv",
    "/addok/reverse/csv",
];

type Query = Vec<(String, String)>;
type Handler = fn(&Data, &HeaderMap, &Query) -> Result<Response, Response>;

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    const HANDLERS: [Handler; 11] = [
        nominatim_search,
        nominatim_reverse,
        nominatim_lookup,
        nominatim_status,
        photon_api,
        photon_structured,
        photon_reverse,
        photon_status,
        addok_search,
        addok_reverse,
        addok_health,
    ];
    let mut router = Router::new();
    for (path, handler) in ROUTES.into_iter().zip(HANDLERS) {
        let method = get(move |Extension(data): Extension<Arc<Data>>, headers: HeaderMap, uri: Uri| async move {
            handler(&data, &headers, &http::query(&uri)).unwrap_or_else(|e| e)
        });
        // The old paths of Nominatim: `/search.php`.
        if path.starts_with("/nominatim/") {
            router = router.route(&format!("{path}.php"), method.clone());
        }
        router = router.route(path, method);
    }
    router.merge(batch::routes([ROUTES[11], ROUTES[12]]))
}

// ---- Common parts ----

fn param<'a>(q: &'a Query, name: &str) -> Option<&'a str> {
    q.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

fn all<'a>(q: &'a Query, name: &'a str) -> impl Iterator<Item = &'a str> {
    q.iter().filter(move |(k, _)| k == name).map(|(_, v)| v.as_str())
}

fn push(q: &mut Query, name: &str, value: impl ToString) {
    q.push((name.into(), value.to_string()));
}

type Chain = fn(&Data, &HeaderMap, &[(String, String)]) -> Reply;

fn reverse(data: &Data, headers: &HeaderMap, q: &[(String, String)]) -> Reply {
    crate::reverse_chain(data, headers, q, false)
}

/// The places near a point. With a category, no area.
fn nearby(data: &Data, headers: &HeaderMap, q: &[(String, String)]) -> Reply {
    crate::reverse_chain(data, headers, q, true)
}

/// The Features of a Pelias chain, or its error messages.
fn features(chain: Chain, data: &Data, headers: &HeaderMap, q: &Query) -> Result<Vec<Value>, String> {
    let (status, Json(mut body)) = chain(data, headers, q);
    if status != StatusCode::OK {
        let errors: Vec<&str> = body["geocoding"]["errors"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        return Err(errors.join(", "));
    }
    Ok(body["features"].as_array_mut().map(std::mem::take).unwrap_or_default())
}

/// One route for a text that the user types and for a full address. Autocomplete first, then search. With a postcode,
/// search first: autocomplete finds few texts with one (journal `2026-12-13-other-geocoder-apis.md`).
fn type_ahead(data: &Data, headers: &HeaderMap, q: &Query) -> Result<Vec<Value>, String> {
    let words: Vec<&str> = param(q, "text").unwrap_or("").split([' ', ',']).filter(|w| !w.is_empty()).collect();
    let postcode = words.len() > 1 && words.iter().any(|w| (4..=5).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_digit()));
    let chains: [Chain; 2] = if postcode { [crate::search_chain, crate::autocomplete_chain] } else { [crate::autocomplete_chain, crate::search_chain] };
    let found = features(chains[0], data, headers, q)?;
    if found.is_empty() { features(chains[1], data, headers, q) } else { Ok(found) }
}

/// The structured chain of Pelias, then the fields as one text when the response does not have the address or the street.
/// Pelias finds no "Bruxelles" in `locality`, because its name is "Brussels" there.
fn structured(data: &Data, headers: &HeaderMap, q: &Query) -> Result<Vec<Value>, String> {
    let has_street = |found: &[Value]| found.iter().any(|f| matches!(text(f, "layer"), Some("address" | "street")));
    let found = features(crate::structured_chain, data, headers, q)?;
    let Some(address) = param(q, "address").filter(|a| !a.is_empty() && !has_street(&found)) else { return Ok(found) };
    const FIELDS: [&str; 6] = ["neighbourhood", "postalcode", "locality", "county", "region", "country"];
    let areas: Vec<&str> = FIELDS.iter().filter_map(|k| param(q, k)).collect();
    let mut p: Query = q.iter().filter(|(k, _)| !FIELDS.contains(&k.as_str()) && k != "address" && k != "venue").cloned().collect();
    push(&mut p, "text", format!("{address}, {}", areas.join(" ")));
    let other = features(crate::search_chain, data, headers, &p)?;
    Ok(if has_street(&other) { other } else { found })
}

/// Adds the filter `layers` with the layers that the Index has. `false`: the Index has none of them, so no result.
fn add_layers(data: &Data, q: &mut Query, layers: &[&str]) -> bool {
    let known: Vec<&str> = layers.iter().copied().filter(|l| data.types.layers.iter().any(|x| x == l)).collect();
    push(q, "layers", known.join(","));
    !known.is_empty()
}

/// Adds the filter `boundary.country`. `false`: no code is correct, so no result.
fn add_countries<'a>(q: &mut Query, codes: impl Iterator<Item = &'a str>) -> bool {
    let known: Vec<&str> = codes.map(str::trim).filter(|c| isocountry::CountryCode::for_alpha2_caseless(c).is_ok()).collect();
    push(q, "boundary.country", known.join(","));
    !known.is_empty()
}

/// `west,south,east,north`, with the corners in any order.
fn rectangle(value: &str) -> Option<[f64; 4]> {
    let v: Vec<f64> = value.split(',').map(|x| x.trim().parse().ok().filter(|x: &f64| x.is_finite())).collect::<Option<_>>()?;
    let [x1, y1, x2, y2] = v[..] else { return None };
    let (w, e, s, n) = (x1.min(x2).max(-180.0), x1.max(x2).min(180.0), y1.min(y2).max(-90.0), y1.max(y2).min(90.0));
    (w < e && s < n).then_some([w, s, e, n])
}

fn add_rectangle(q: &mut Query, [w, s, e, n]: [f64; 4]) {
    for (k, v) in [("min_lon", w), ("min_lat", s), ("max_lon", e), ("max_lat", n)] {
        push(q, &format!("boundary.rect.{k}"), v);
    }
}

fn text<'a>(f: &'a Value, key: &str) -> Option<&'a str> {
    f["properties"][key].as_str()
}

/// `openstreetmap:venue:node/12` is `("node", 12)`. A street and the other sources have no OSM object.
fn osm(f: &Value) -> Option<(&str, u64)> {
    if text(f, "source") != Some("openstreetmap") {
        return None;
    }
    let (kind, id) = text(f, "id")?.split_once('/')?;
    Some((kind, id.parse().ok()?))
}

fn city(f: &Value) -> Option<&str> {
    text(f, "locality").or_else(|| text(f, "localadmin"))
}

fn point(f: &Value) -> (f64, f64) {
    let c = |i: usize| f["geometry"]["coordinates"][i].as_f64().unwrap_or(0.0);
    (c(0), c(1))
}

fn javascript(callback: &str, body: &Value) -> Response {
    ([(header::CONTENT_TYPE, "application/javascript; charset=utf-8")], format!("{callback}({body})")).into_response()
}

// ---- Nominatim: https://nominatim.org/release-docs/latest/api/Overview/ ----

const LICENCE: &str = "Data © OpenStreetMap contributors, ODbL 1.0. http://osm.org/copyright. Other sources: see /pelias/attribution";
const FORMATS: [&str; 4] = ["jsonv2", "json", "geojson", "geocodejson"];

fn nominatim_error(message: &str) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": { "code": 400, "message": message } }))).into_response()
}

fn flag(q: &Query, name: &str, default: bool) -> bool {
    param(q, name).map_or(default, |v| v != "0")
}

fn number(q: &Query, name: &str) -> Result<f64, Response> {
    let v = param(q, name).ok_or_else(|| nominatim_error(&format!("Parameter '{name}' missing.")))?;
    v.trim().parse().ok().filter(|n: &f64| n.is_finite()).ok_or_else(|| nominatim_error(&format!("Parameter '{name}' must be a number.")))
}

fn integer(q: &Query, name: &str, default: i64) -> Result<i64, Response> {
    param(q, name).map_or(Ok(default), |v| v.trim().parse().map_err(|_| nominatim_error(&format!("Parameter '{name}' must be a number."))))
}

struct Output<'a> {
    format: &'a str,
    query: &'a Query,
    addressdetails: bool,
}

impl<'a> Output<'a> {
    /// `default` is the format without the parameter. XML, the default of `/reverse` and `/lookup`, does not exist here.
    fn new(query: &'a Query, default: &'static str, addressdetails: bool) -> Result<Output<'a>, Response> {
        let format = param(query, "format").unwrap_or(default);
        if !FORMATS.contains(&format) {
            return Err(nominatim_error(&format!("Parameter 'format' must be one of: {}", FORMATS.join(", "))));
        }
        if flag(query, "debug", false) {
            return Err(nominatim_error("Debug output is not enabled on this server."));
        }
        Ok(Output { format, query, addressdetails: flag(query, "addressdetails", addressdetails) })
    }

    fn respond(&self, body: Value) -> Result<Response, Response> {
        let Some(callback) = param(self.query, "json_callback") else { return Ok(Json(body).into_response()) };
        let name = |s: &str| !s.starts_with(|c: char| c.is_ascii_digit()) && !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '_');
        if !callback.split('.').all(name) {
            return Err(nominatim_error("Invalid json_callback value"));
        }
        Ok(javascript(callback, &body))
    }

    /// `single`: `/reverse` gives one object, not a list.
    fn places(&self, features: &[Value], single: bool) -> Result<Response, Response> {
        if single && features.is_empty() {
            return self.respond(json!({ "error": "Unable to geocode" }));
        }
        let mut places: Vec<Value> = features.iter().map(|f| self.place(f)).collect();
        self.respond(match self.format {
            "geojson" => json!({ "type": "FeatureCollection", "licence": LICENCE, "features": places }),
            "geocodejson" => {
                let mut geocoding = json!({ "version": "0.1.0", "attribution": LICENCE, "licence": "ODbL" });
                if let Some(q) = param(self.query, "q") {
                    geocoding["query"] = json!(q);
                }
                json!({ "type": "FeatureCollection", "geocoding": geocoding, "features": places })
            }
            _ if single => places.remove(0),
            _ => json!(places),
        })
    }

    fn place(&self, f: &Value) -> Value {
        let layer = text(f, "layer").unwrap_or("");
        let (lon, lat) = point(f);
        let mut p = Map::new();
        p.insert("place_id".into(), json!(place_id(f)));
        if let Some((kind, id)) = osm(f) {
            p.insert("osm_type".into(), json!(kind));
            p.insert("osm_id".into(), json!(id));
        }
        let (class, kind) = tag(f);
        let extra = if flag(self.query, "extratags", false) { Some(f["properties"]["addendum"]["osm"].clone()) } else { None };
        if self.format == "geocodejson" {
            p.insert("osm_key".into(), json!(class));
            p.insert("osm_value".into(), json!(kind));
            p.insert("type".into(), json!(geocodejson_type(layer)));
            if let Some(km) = f["properties"]["distance"].as_f64() {
                p.insert("accuracy".into(), json!((km * 1000.0) as i64));
            }
            p.insert("label".into(), json!(display_name(f)));
            p.insert("name".into(), json!(text(f, "name")));
            if self.addressdetails {
                p.extend(geocodejson_address(f));
                p.insert("country_code".into(), json!(text(f, "country_code").map(str::to_lowercase)));
            }
            p.extend(extra.map(|e| ("extra".to_owned(), e)));
            return json!({ "type": "Feature", "properties": { "geocoding": p }, "geometry": f["geometry"] });
        }
        let (rank, addresstype) = rank(layer);
        p.insert(if self.format == "json" { "class" } else { "category" }.into(), json!(class));
        p.insert("type".into(), json!(kind));
        p.insert("place_rank".into(), json!(rank));
        // Nominatim computes it from Wikipedia. Our confidence has the same range, from 0 to 1.
        p.insert("importance".into(), json!(f["properties"]["confidence"].as_f64().unwrap_or(0.0)));
        // As Nominatim: the key of the tag.
        p.insert("addresstype".into(), json!(if layer == "venue" { class } else { addresstype }));
        // As Nominatim, an address has no name.
        p.insert("name".into(), json!(if layer == "address" { "" } else { text(f, "name").unwrap_or("") }));
        p.insert("display_name".into(), json!(display_name(f)));
        if self.addressdetails {
            p.insert("address".into(), Value::Object(address(f)));
        }
        p.extend(extra.map(|e| ("extratags".to_owned(), e)));
        if flag(self.query, "namedetails", false) {
            p.insert("namedetails".into(), json!({ "name": text(f, "name") }));
        }
        let b: Vec<f64> = f["bbox"].as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
        let [w, s, e, n] = b[..] else { return self.finish(f, p, [lon - 0.00005, lat - 0.00005, lon + 0.00005, lat + 0.00005]) };
        self.finish(f, p, [w, s, e, n])
    }

    fn finish(&self, f: &Value, mut p: Map<String, Value>, [w, s, e, n]: [f64; 4]) -> Value {
        if self.format == "geojson" {
            return json!({ "type": "Feature", "properties": p, "bbox": [w, s, e, n], "geometry": f["geometry"] });
        }
        let (lon, lat) = point(f);
        p.insert("licence".into(), json!(LICENCE));
        // The numbers are strings, and the order of the box is south, north, west, east.
        p.insert("lat".into(), json!(format!("{lat:.7}")));
        p.insert("lon".into(), json!(format!("{lon:.7}")));
        p.insert("boundingbox".into(), json!([s, n, w, e].map(|x| format!("{x:.7}"))));
        Value::Object(p)
    }
}

/// A number for a gid, the same in each Artifact: FNV-1a on the 53 bits that JavaScript keeps.
fn place_id(f: &Value) -> u64 {
    let hash = text(f, "gid").unwrap_or("").bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    hash >> 11
}

/// `place_rank` and `addresstype`.
fn rank(layer: &str) -> (u8, &'static str) {
    match layer {
        "country" | "dependency" => (4, "country"),
        "macroregion" => (6, "region"),
        "region" => (8, "state"),
        "macrocounty" => (10, "state_district"),
        "county" => (12, "county"),
        "localadmin" => (14, "municipality"),
        "locality" => (16, "city"),
        "borough" => (18, "borough"),
        "neighbourhood" => (20, "neighbourhood"),
        "postalcode" => (21, "postcode"),
        "street" => (26, "road"),
        "address" => (30, "place"),
        _ => (30, "amenity"),
    }
}

fn address(f: &Value) -> Map<String, Value> {
    let mut a = Map::new();
    let mut add = |key: &str, value: Option<&str>| {
        if let Some(v) = value {
            a.insert(key.into(), json!(v));
        }
    };
    match text(f, "layer") {
        Some("venue") => add(tag(f).0, text(f, "name")),
        Some("street") => add("road", text(f, "name")),
        _ => {}
    }
    add("house_number", text(f, "housenumber"));
    add("road", text(f, "street"));
    for (key, part) in [
        ("neighbourhood", "neighbourhood"),
        ("borough", "borough"),
        ("county", "county"),
        ("state", "region"),
        ("region", "macroregion"),
        ("postcode", "postalcode"),
        ("country", "country"),
    ] {
        add(key, text(f, part));
    }
    add("city", city(f));
    add("municipality", text(f, "localadmin").filter(|l| Some(*l) != city(f)));
    add("country_code", text(f, "country_code").map(str::to_lowercase).as_deref());
    a
}

/// All the address parts, from the smallest, without the part that repeats the one before.
fn display_name(f: &Value) -> String {
    let name = text(f, "name").filter(|_| text(f, "layer") != Some("address"));
    let parts = [
        name,
        text(f, "housenumber"),
        text(f, "street"),
        text(f, "neighbourhood"),
        text(f, "borough"),
        city(f),
        text(f, "county"),
        text(f, "region"),
        text(f, "postalcode"),
        text(f, "country"),
    ];
    let mut out: Vec<&str> = Vec::new();
    for p in parts.into_iter().flatten() {
        if out.last() != Some(&p) {
            out.push(p);
        }
    }
    out.join(", ")
}

/// The rectangle, the language and the countries of `/search`. `false`: no result is possible.
fn nominatim_filters(data: &Data, q: &Query, out: &mut Query) -> Result<bool, Response> {
    if let Some(l) = param(q, "accept-language") {
        push(out, "lang", l);
    }
    if let Some(v) = param(q, "viewbox").or_else(|| param(q, "viewboxlbrt")).filter(|v| !v.is_empty()) {
        let r = rectangle(v).ok_or_else(|| nominatim_error("Bad format for viewbox parameter."))?;
        if flag(q, "bounded", false) {
            add_rectangle(out, r);
        } else {
            push(out, "focus.point.lat", (r[1] + r[3]) / 2.0);
            push(out, "focus.point.lon", (r[0] + r[2]) / 2.0);
        }
    }
    if let Some(c) = param(q, "countrycodes").filter(|c| !c.is_empty())
        && !add_countries(out, c.split(','))
    {
        return Ok(false);
    }
    let mut layers: Vec<&str> = Vec::new();
    if let Some(t) = param(q, "featureType") {
        layers.extend(match t {
            "country" => &["country", "dependency"][..],
            "state" => &["region", "macroregion"],
            "city" => &["locality", "localadmin"],
            "settlement" => &["region", "county", "locality", "localadmin", "borough", "neighbourhood"],
            _ => &[],
        });
    } else {
        for l in param(q, "layer").unwrap_or("").split(',').map(|l| l.trim().to_lowercase()).filter(|l| !l.is_empty()) {
            match l.as_str() {
                "address" => layers.extend([
                    "address",
                    "street",
                    "country",
                    "dependency",
                    "macroregion",
                    "region",
                    "macrocounty",
                    "county",
                    "localadmin",
                    "locality",
                    "borough",
                    "neighbourhood",
                    "postalcode",
                ]),
                // Pelias puts these OSM objects in `venue`.
                "poi" | "railway" | "natural" | "manmade" => layers.push("venue"),
                _ => return Err(nominatim_error("Parameter 'layer' must be a comma-separated list of: address, poi, railway, manmade, natural")),
            }
        }
    }
    layers.dedup();
    Ok(layers.is_empty() || add_layers(data, out, &layers))
}

fn nominatim_search(data: &Data, headers: &HeaderMap, q: &Query) -> Result<Response, Response> {
    const STRUCTURED: [(&str, &str); 7] = [
        ("amenity", "venue"),
        ("street", "address"),
        ("city", "locality"),
        ("county", "county"),
        ("state", "region"),
        ("postalcode", "postalcode"),
        ("country", "country"),
    ];
    let output = Output::new(q, "jsonv2", false)?;
    if param(q, "include").or_else(|| param(q, "exclude")).is_some() {
        return Err(nominatim_error("The parameters 'include' and 'exclude' are not available on this server."));
    }
    let limit = integer(q, "limit", 10)?.clamp(1, 40) as usize;
    let mut p = tags::shown();
    for (from, to) in STRUCTURED {
        if let Some(v) = param(q, from).filter(|v| !v.is_empty()) {
            push(&mut p, to, v);
        }
    }
    type Find = fn(&Data, &HeaderMap, &Query) -> Result<Vec<Value>, String>;
    let find: Find = match param(q, "q") {
        Some(_) if p.len() > 1 => {
            return Err(nominatim_error(
                "Structured query parameters(amenity, street, city, county, state, postalcode, country) cannot be used together with 'q' parameter.",
            ));
        }
        Some(v) if v.trim().is_empty() => return output.places(&[], false),
        Some(v) => {
            push(&mut p, "text", v);
            |data, headers, p| features(crate::search_chain, data, headers, p)
        }
        None if p.len() == 1 => return Err(nominatim_error("Nothing to search for.")),
        None => structured,
    };
    if !nominatim_filters(data, q, &mut p)? {
        return output.places(&[], false);
    }
    let excluded: Vec<&str> = param(q, "exclude_place_ids").unwrap_or("").split(',').filter(|x| !x.is_empty()).collect();
    push(&mut p, "size", if excluded.is_empty() { limit } else { 40 });
    let mut found = find(data, headers, &p).map_err(|e| nominatim_error(&e))?;
    found.retain(|f| {
        let osm = osm(f).map(|(kind, id)| format!("{}{id}", &kind[..1].to_uppercase()));
        !excluded.iter().any(|x| *x == place_id(f).to_string() || osm.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(x)))
    });
    found.truncate(limit);
    output.places(&found, false)
}

fn nominatim_reverse(data: &Data, headers: &HeaderMap, q: &Query) -> Result<Response, Response> {
    let output = Output::new(q, "xml", true)?;
    let (lon, lat) = (number(q, "lon")?, number(q, "lat")?);
    let mut p = tags::shown();
    push(&mut p, "point.lat", lat);
    push(&mut p, "point.lon", lon);
    push(&mut p, "size", 1);
    // The zoom gives the detail of the address. The larger areas apply when no area of this detail has the point.
    const AREAS: [&str; 10] = ["neighbourhood", "borough", "locality", "localadmin", "county", "macrocounty", "region", "macroregion", "dependency", "country"];
    const STREET: [&str; 11] =
        ["street", "neighbourhood", "borough", "locality", "localadmin", "county", "macrocounty", "region", "macroregion", "dependency", "country"];
    let layers: &[&str] = match integer(q, "zoom", 18)? {
        ..=4 => &AREAS[8..],
        5..=7 => &AREAS[6..],
        8..=9 => &AREAS[4..],
        10..=12 => &AREAS[2..],
        13..=15 => &AREAS,
        // The reverse query uses `street` only, then the areas if there is no street.
        16..=17 => &STREET,
        _ => &[],
    };
    let mut filters = q.clone();
    if !layers.is_empty() {
        filters.retain(|(k, _)| k != "layer");
    }
    if !nominatim_filters(data, &filters, &mut p)? || !layers.is_empty() && !add_layers(data, &mut p, layers) {
        return output.places(&[], true);
    }
    output.places(&features(reverse, data, headers, &p).map_err(|e| nominatim_error(&e))?, true)
}

fn nominatim_lookup(data: &Data, headers: &HeaderMap, q: &Query) -> Result<Response, Response> {
    let output = Output::new(q, "xml", true)?;
    let mut ids: Vec<String> = Vec::new();
    for id in param(q, "osm_ids").unwrap_or("").split(',').map(str::trim) {
        let kind = match id.get(..1) {
            Some("N" | "n") => "node",
            Some("W" | "w") => "way",
            Some("R" | "r") => "relation",
            _ => continue,
        };
        if id.len() > 1 && id[1..].bytes().all(|b| b.is_ascii_digit()) {
            ids.push(format!("{kind}/{}", &id[1..]));
        }
    }
    if ids.len() > 50 {
        return Err(nominatim_error("Too many object IDs."));
    }
    // One OSM object can be an address and a venue.
    let gids: Vec<String> = ids.iter().flat_map(|id| ["venue", "address"].map(|l| format!("openstreetmap:{l}:{id}"))).collect();
    if gids.is_empty() || !data.types.layers.iter().any(|l| l == "venue") || !data.types.layers.iter().any(|l| l == "address") {
        return output.places(&[], false);
    }
    let mut p = tags::shown();
    push(&mut p, "ids", gids.join(","));
    if let Some(l) = param(q, "accept-language") {
        push(&mut p, "lang", l);
    }
    let mut found = features(crate::place_chain, data, headers, &p).map_err(|e| nominatim_error(&e))?;
    found.dedup_by(|b, a| b["properties"]["id"] == a["properties"]["id"]);
    output.places(&found, false)
}

fn nominatim_status(data: &Data, _: &HeaderMap, q: &Query) -> Result<Response, Response> {
    match param(q, "format").unwrap_or("text") {
        "text" => Ok("OK".into_response()),
        "json" => {
            Ok(Json(json!({ "status": 0, "message": "OK", "software_version": env!("CARGO_PKG_VERSION"), "database_version": data.artifact })).into_response())
        }
        _ => Err(nominatim_error("Parameter 'format' must be one of: text, json")),
    }
}

// ---- GeocodeJSON (Photon, Addok and the `geocodejson` format of Nominatim) ----

fn geocodejson_type(layer: &str) -> &'static str {
    match layer {
        "address" | "venue" => "house",
        "street" => "street",
        "neighbourhood" | "postalcode" => "locality",
        "borough" => "district",
        "locality" | "localadmin" => "city",
        "county" | "macrocounty" => "county",
        "region" | "macroregion" => "state",
        "country" | "dependency" => "country",
        _ => "other",
    }
}

fn geocodejson_address(f: &Value) -> Map<String, Value> {
    // A part does not repeat the place: the city "Gent" has no property `city`.
    let own = geocodejson_type(text(f, "layer").unwrap_or(""));
    [
        ("housenumber", text(f, "housenumber")),
        ("street", text(f, "street")),
        ("locality", text(f, "neighbourhood")),
        ("district", text(f, "borough")),
        ("city", city(f)),
        ("county", text(f, "county")),
        ("state", text(f, "region")),
        ("country", text(f, "country")),
        ("postcode", text(f, "postalcode")),
    ]
    .into_iter()
    .filter(|(k, _)| *k != own)
    .filter_map(|(k, v)| Some((k.to_owned(), json!(v?))))
    .collect()
}

// ---- Photon: https://github.com/komoot/photon/blob/master/docs/api-v1.md ----

const PHOTON_PARAMETERS: [&str; 9] = ["lang", "limit", "debug", "dedupe", "geometry", "osm_tag", "layer", "include", "exclude"];
const PHOTON_SEARCH: [&str; 6] = ["lat", "lon", "location_bias_scale", "zoom", "bbox", "suggest_addresses"];
const PHOTON_STRUCTURED: [(&str, &str); 8] = [
    ("countrycode", "country"),
    ("state", "region"),
    ("county", "county"),
    ("city", "locality"),
    ("postcode", "postalcode"),
    ("district", "neighbourhood"),
    ("housenumber", ""),
    ("street", ""),
];

fn photon_error(message: &str) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({ "message": message }))).into_response()
}

fn photon_number(q: &Query, name: &str, range: f64) -> Result<Option<f64>, Response> {
    let Some(v) = param(q, name) else { return Ok(None) };
    v.parse().ok().filter(|n: &f64| n.abs() <= range).map(Some).ok_or_else(|| photon_error(&format!("Invalid value for '{name}' parameter.")))
}

struct Photon {
    query: Query,
    tags: Tags,
    limit: usize,
}

impl Photon {
    fn respond(&self, found: Result<Vec<Value>, String>) -> Result<Response, Response> {
        let mut found = found.map_err(|e| photon_error(&e))?;
        found.retain(|f| self.tags.keep(f));
        found.truncate(self.limit);
        Ok(photon_places(&found))
    }
}

/// The checks and the parameters that all the routes have. `None`: no result is possible.
fn photon_request(data: &Data, q: &Query, more: &[&str], limit: usize) -> Result<Option<Photon>, Response> {
    let allowed: Vec<&str> = PHOTON_PARAMETERS.iter().chain(more).copied().collect();
    if let Some((k, _)) = q.iter().find(|(k, _)| !allowed.contains(&k.as_str())) {
        return Err(photon_error(&format!("Unknown query parameter '{k}'.  Allowed parameters are: [{}]", allowed.join(", "))));
    }
    let tags = Tags::new(q).and_then(|t| t.check(|| crate::search::has_osm_tags(data)).map(|()| t)).map_err(|e| photon_error(&e))?;
    if param(q, "geometry").is_some_and(|v| matches!(v.to_lowercase().as_str(), "1" | "yes" | "true")) {
        return Err(photon_error("Geometry output requested but not available in database."));
    }
    let mut p = Query::new();
    let limit = match param(q, "limit") {
        Some(v) => v.parse::<i64>().map_err(|_| photon_error("Invalid value for 'limit' parameter."))?.clamp(1, 40),
        None => limit as i64,
    } as usize;
    // The Index applies a part of the filter only: the rest applies to the 40 best results.
    push(&mut p, "size", if tags.is_empty() { limit } else { 40 });
    if let Some(l) = param(q, "lang").filter(|l| *l != "default") {
        push(&mut p, "lang", l);
    }
    if let Some(b) = param(q, "bbox") {
        add_rectangle(&mut p, rectangle(b).ok_or_else(|| photon_error("Invalid value for 'bbox' parameter."))?);
    }
    let mut layers: Vec<&str> = Vec::new();
    for l in all(q, "layer") {
        layers.extend(match l {
            "house" => &["address", "venue"][..],
            "street" => &["street"],
            "locality" => &["neighbourhood"],
            "district" => &["borough"],
            "city" => &["locality", "localadmin"],
            "county" => &["county", "macrocounty"],
            "state" => &["region", "macroregion"],
            "country" => &["country", "dependency"],
            "other" => &["venue"],
            _ => return Err(photon_error("Unknown layer type. Available layers: [house, street, locality, district, city, county, state, country, other]")),
        });
    }
    let (categories, only) = tags.narrow();
    push(&mut p, "categories", categories.join(","));
    if layers.is_empty() {
        layers = only;
    }
    Ok((layers.is_empty() || add_layers(data, &mut p, &layers)).then_some(Photon { query: p, tags, limit }))
}

/// The bias of the search routes.
fn photon_focus(q: &Query, p: &mut Query) -> Result<(), Response> {
    match (photon_number(q, "lat", 90.0)?, photon_number(q, "lon", 180.0)?) {
        (Some(lat), Some(lon)) => {
            push(p, "focus.point.lat", lat);
            push(p, "focus.point.lon", lon);
            Ok(())
        }
        (None, None) => Ok(()),
        (lat, _) => Err(photon_error(&format!("Missing parameter '{}'.", if lat.is_some() { "lon" } else { "lat" }))),
    }
}

fn photon_places(features: &[Value]) -> Response {
    let places: Vec<Value> = features
        .iter()
        .map(|f| {
            let layer = text(f, "layer").unwrap_or("");
            let mut p = Map::new();
            if let Some((kind, id)) = osm(f) {
                p.insert("osm_type".into(), json!(kind[..1].to_uppercase()));
                p.insert("osm_id".into(), json!(id));
            }
            let (key, value) = tag(f);
            p.insert("osm_key".into(), json!(key));
            p.insert("osm_value".into(), json!(value));
            p.insert("type".into(), json!(geocodejson_type(layer)));
            if layer != "address" {
                p.insert("name".into(), json!(text(f, "name")));
            }
            p.extend(geocodejson_address(f));
            if let Some(c) = text(f, "country_code") {
                p.insert("countrycode".into(), json!(c));
            }
            // West, north, east, south.
            if f["bbox"].is_array() {
                p.insert("extent".into(), json!([0, 3, 2, 1].map(|i| &f["bbox"][i])));
            }
            json!({ "type": "Feature", "properties": p, "geometry": f["geometry"] })
        })
        .collect();
    Json(json!({ "type": "FeatureCollection", "features": places })).into_response()
}

fn photon_api(data: &Data, headers: &HeaderMap, q: &Query) -> Result<Response, Response> {
    let p = photon_request(data, q, &[&PHOTON_SEARCH[..], &["q", "countrycode"]].concat(), 15)?;
    let text = param(q, "q").map(str::trim).filter(|t| !t.is_empty());
    let text = text.ok_or_else(|| photon_error("q parameter is required when no include categories are specified"))?;
    let Some(mut photon) = p else { return Ok(photon_places(&[])) };
    let p = &mut photon.query;
    push(p, "text", text);
    photon_focus(q, p)?;
    if param(q, "countrycode").is_some() && !add_countries(p, all(q, "countrycode")) {
        return Ok(photon_places(&[]));
    }
    photon.respond(type_ahead(data, headers, &photon.query))
}

fn photon_structured(data: &Data, headers: &HeaderMap, q: &Query) -> Result<Response, Response> {
    let names = PHOTON_STRUCTURED.map(|f| f.0);
    let p = photon_request(data, q, &[&PHOTON_SEARCH[..], &names].concat(), 15)?;
    if !names.iter().any(|n| param(q, n).is_some()) {
        return Err(photon_error(&format!("at least one of the parameters [{}] is required.", names.join(", "))));
    }
    let Some(mut photon) = p else { return Ok(photon_places(&[])) };
    let p = &mut photon.query;
    photon_focus(q, p)?;
    for (from, to) in PHOTON_STRUCTURED.into_iter().filter(|(_, to)| !to.is_empty()) {
        if let Some(v) = param(q, from) {
            push(p, to, v);
        }
    }
    let address: Vec<&str> = ["housenumber", "street"].iter().filter_map(|k| param(q, k)).collect();
    push(p, "address", address.join(" "));
    photon.respond(structured(data, headers, &photon.query))
}

fn photon_reverse(data: &Data, headers: &HeaderMap, q: &Query) -> Result<Response, Response> {
    let p = photon_request(data, q, &["lat", "lon", "radius", "query_string_filter", "distance_sort"], 1)?;
    let coordinate = |name: &str, range| photon_number(q, name, range)?.ok_or_else(|| photon_error(&format!("Missing parameter '{name}'.")));
    let (lat, lon) = (coordinate("lat", 90.0)?, coordinate("lon", 180.0)?);
    if param(q, "query_string_filter").is_some() {
        return Err(photon_error("The filter 'query_string_filter' is not available on this server."));
    }
    let Some(mut photon) = p else { return Ok(photon_places(&[])) };
    let p = &mut photon.query;
    push(p, "point.lat", lat);
    push(p, "point.lon", lon);
    if let Some(r) = param(q, "radius") {
        let r: f64 = r.parse().ok().filter(|r| (0.0..=5000.0).contains(r)).ok_or_else(|| photon_error("Invalid value for 'radius' parameter."))?;
        push(p, "boundary.circle.radius", r);
    }
    let chain = if photon.tags.narrow().0.is_empty() { reverse } else { nearby };
    photon.respond(features(chain, data, headers, &photon.query))
}

fn photon_status(data: &Data, _: &HeaderMap, _: &Query) -> Result<Response, Response> {
    let version = env!("CARGO_PKG_VERSION");
    Ok(Json(json!({ "status": "Ok", "import_date": "", "version": version, "git_commit": data.artifact.as_deref().unwrap_or("unknown") })).into_response())
}

// ---- Addok, the API of the French Base Adresse Nationale: https://github.com/addok/addok/blob/main/docs/api.md ----

fn addok_error(title: &str, description: String) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({ "title": title, "description": description }))).into_response()
}

fn addok_missing(name: &str) -> Response {
    addok_error("Missing parameter", format!("The \"{name}\" parameter is required."))
}

fn addok_invalid(name: &str, reason: &str) -> Response {
    addok_error("Invalid parameter", format!("The \"{name}\" parameter is invalid. {reason}"))
}

fn addok_number(q: &Query, names: &[&str], range: f64) -> Result<Option<f64>, Response> {
    let Some((name, v)) = names.iter().find_map(|n| Some((n, param(q, n)?))) else { return Ok(None) };
    let v: f64 = v.parse().ok().filter(|v: &f64| v.is_finite()).ok_or_else(|| addok_invalid(name, "invalid value"))?;
    if v.abs() > range { Err(addok_invalid(names[0], "out of range")) } else { Ok(Some(v)) }
}

struct Addok<'a> {
    limit: usize,
    point: (Option<f64>, Option<f64>),
    types: Vec<&'a str>,
    postcodes: Vec<&'a str>,
}

impl<'a> Addok<'a> {
    fn new(q: &'a Query, limit: usize) -> Result<Addok<'a>, Response> {
        let limit = match param(q, "limit") {
            Some(v) => v.parse().ok().filter(|n| (1..=100).contains(n)).ok_or_else(|| addok_invalid("limit", "out of range (1..100)"))?,
            None => limit,
        };
        let lon = addok_number(q, &["lon", "lng", "long", "longitude"], 180.0)?;
        let lat = addok_number(q, &["lat", "latitude"], 90.0)?;
        let filter = |name: &'a str| all(q, name).flat_map(|v| v.split(' ')).filter(|v| !v.is_empty()).collect();
        Ok(Addok { limit, point: (lat, lon), types: filter("type"), postcodes: filter("postcode") })
    }

    /// `None`: no result is possible.
    fn request(&self, data: &Data) -> Option<Query> {
        let mut p = Query::new();
        // Pelias has no filter on the postcode: it applies to the 40 best results.
        push(&mut p, "size", if self.postcodes.is_empty() { self.limit.min(40) } else { 40 });
        let mut layers: Vec<&str> = Vec::new();
        for t in &self.types {
            layers.extend(match *t {
                "housenumber" => &["address"][..],
                "street" => &["street"],
                "locality" => &["neighbourhood", "borough"],
                "municipality" | "city" => &["locality", "localadmin"],
                _ => &[],
            });
        }
        (self.types.is_empty() || add_layers(data, &mut p, &layers)).then_some(p)
    }

    /// The results that the filters keep.
    fn kept(&self, mut found: Vec<Value>) -> Vec<Value> {
        found.retain(|f| self.postcodes.is_empty() || text(f, "postalcode").is_some_and(|c| self.postcodes.contains(&c)));
        found.truncate(self.limit);
        found
    }

    fn places(&self, q: &Query, found: Vec<Value>) -> Response {
        let places: Vec<Value> = found.iter().map(|f| addok_place(f, param(q, "q"))).collect();
        let mut body = json!({ "type": "FeatureCollection", "version": "draft", "features": places, "attribution": "PNeX Atlas, see /pelias/attribution", "licence": "ODbL", "limit": self.limit });
        if let Some(text) = param(q, "q") {
            body["query"] = json!(text);
        }
        for (name, values) in [("type", &self.types), ("postcode", &self.postcodes)] {
            if !values.is_empty() {
                body["filters"][name] = json!(values);
            }
        }
        if let (Some(lat), Some(lon)) = self.point {
            body["center"] = json!([lon, lat]);
        }
        Json(body).into_response()
    }
}

/// The share of the words of the text that start a word of the result. The scores of Addok compare the two texts too.
/// The confidence of Pelias is absent in autocomplete, and `1` for all the venues.
fn addok_score(query: &str, f: &Value) -> f64 {
    let words = |t: &str| -> Vec<String> {
        t.split([' ', ',', '-', '\'', '’']).flat_map(|w| index::search::tokens(analysis::Analyzer::Admin, w)).map(|t| t.1).collect()
    };
    let result = words(&display_name(f));
    let query = words(query);
    let found = query.iter().filter(|q| result.iter().any(|r| r.starts_with(q.as_str()))).count();
    found as f64 / query.len().max(1) as f64
}

fn addok_place(f: &Value, query: Option<&str>) -> Value {
    let layer = text(f, "layer").unwrap_or("");
    let kind = match layer {
        "address" | "venue" => "housenumber",
        "street" => "street",
        "neighbourhood" | "borough" | "postalcode" => "locality",
        _ => "municipality",
    };
    // In the BAN, the house number comes first in the name, as in the French addresses.
    let name = match (text(f, "housenumber"), text(f, "street")) {
        (Some(n), Some(s)) if layer == "address" => format!("{n} {s}"),
        _ => text(f, "name").unwrap_or("").to_owned(),
    };
    let end = [text(f, "postalcode"), city(f)].into_iter().flatten().collect::<Vec<_>>().join(" ");
    let label = if end.is_empty() || kind == "municipality" { name.clone() } else { format!("{name} {end}") };
    let mut p = Map::new();
    for (key, value) in
        [("housenumber", text(f, "housenumber")), ("street", text(f, "street")), ("postcode", text(f, "postalcode")), ("city", city(f)), ("id", text(f, "gid"))]
    {
        if let Some(v) = value {
            p.insert(key.into(), json!(v));
        }
    }
    let context: Vec<&str> = [text(f, "county"), text(f, "region")].into_iter().flatten().collect();
    p.insert("label".into(), json!(label));
    p.insert("name".into(), json!(name));
    p.insert("type".into(), json!(kind));
    p.insert("context".into(), json!(context.join(", ")));
    // `/reverse` has no text: the confidence comes from the distance.
    p.insert("score".into(), json!(query.map_or_else(|| f["properties"]["confidence"].as_f64().unwrap_or(0.0), |q| addok_score(q, f))));
    if let Some(km) = f["properties"]["distance"].as_f64() {
        p.insert("distance".into(), json!((km * 1000.0).round() as i64));
    }
    json!({ "type": "Feature", "geometry": f["geometry"], "properties": p })
}

/// The Features for a text. `complete`: the user does not type the text now.
fn addok_find(data: &Data, headers: &HeaderMap, a: &Addok, q: &str, complete: bool) -> Result<Vec<Value>, Response> {
    let Some(mut p) = a.request(data) else { return Ok(Vec::new()) };
    push(&mut p, "text", q);
    if let (Some(lat), Some(lon)) = a.point {
        push(&mut p, "focus.point.lat", lat);
        push(&mut p, "focus.point.lon", lon);
    }
    let found = if complete { features(crate::search_chain, data, headers, &p) } else { type_ahead(data, headers, &p) };
    Ok(a.kept(found.map_err(|e| addok_error("Bad request", e))?))
}

fn addok_search(data: &Data, headers: &HeaderMap, q: &Query) -> Result<Response, Response> {
    let text = param(q, "q").filter(|t| !t.trim().is_empty()).ok_or_else(|| addok_missing("q"))?;
    let a = Addok::new(q, 5)?;
    let complete = param(q, "autocomplete").is_some_and(|v| matches!(v.to_lowercase().as_str(), "0" | "false" | "no" | "off" | "f" | "n"));
    Ok(a.places(q, addok_find(data, headers, &a, text, complete)?))
}

/// The Features near the point.
fn addok_near(data: &Data, headers: &HeaderMap, a: &Addok) -> Result<Vec<Value>, Response> {
    let lon = a.point.1.ok_or_else(|| addok_missing("lon"))?;
    let lat = a.point.0.ok_or_else(|| addok_missing("lat"))?;
    let Some(mut p) = a.request(data) else { return Ok(Vec::new()) };
    // The BAN has no venue.
    if a.types.is_empty() && !add_layers(data, &mut p, &["address", "street"]) {
        return Ok(Vec::new());
    }
    push(&mut p, "point.lat", lat);
    push(&mut p, "point.lon", lon);
    Ok(a.kept(features(reverse, data, headers, &p).map_err(|e| addok_error("Bad request", e))?))
}

fn addok_reverse(data: &Data, headers: &HeaderMap, q: &Query) -> Result<Response, Response> {
    let a = Addok::new(q, 1)?;
    Ok(a.places(q, addok_near(data, headers, &a)?))
}

fn addok_health(_: &Data, _: &HeaderMap, _: &Query) -> Result<Response, Response> {
    Ok(Json(json!({ "status": "HEALTHY" })).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address_feature() -> Value {
        json!({ "type": "Feature", "geometry": { "type": "Point", "coordinates": [4.3654, 50.8463] }, "properties": {
            "id": "node/2345337134", "gid": "openstreetmap:address:node/2345337134", "layer": "address", "source": "openstreetmap",
            "name": "Rue de la Loi 10", "housenumber": "10", "street": "Rue de la Loi", "postalcode": "1000", "confidence": 1,
            "country": "Belgium", "country_code": "BE", "region": "Brussels", "locality": "Brussels", "distance": 0.012 } })
    }

    async fn body(r: Response) -> Value {
        serde_json::from_slice(&axum::body::to_bytes(r.into_body(), usize::MAX).await.unwrap()).unwrap()
    }

    #[tokio::test]
    async fn one_address_in_each_api() {
        let f = [address_feature()];
        let q = vec![("format".to_owned(), "json".to_owned()), ("addressdetails".to_owned(), "1".to_owned())];
        let n = body(Output::new(&q, "jsonv2", false).unwrap().places(&f, false).unwrap()).await;
        assert_eq!((&n[0]["osm_type"], &n[0]["osm_id"], &n[0]["class"]), (&json!("node"), &json!(2345337134_u64), &json!("place")));
        assert_eq!((&n[0]["lat"], &n[0]["boundingbox"][0], &n[0]["boundingbox"][2]), (&json!("50.8463000"), &json!("50.8462500"), &json!("4.3653500")));
        assert_eq!(n[0]["display_name"], "10, Rue de la Loi, Brussels, 1000, Belgium");
        assert_eq!((&n[0]["address"]["road"], &n[0]["address"]["country_code"]), (&json!("Rue de la Loi"), &json!("be")));
        let p = body(photon_places(&f)).await;
        let p = &p["features"][0]["properties"];
        assert_eq!((&p["osm_type"], &p["type"], &p["city"], &p["countrycode"]), (&json!("N"), &json!("house"), &json!("Brussels"), &json!("BE")));
        assert!(p.get("name").is_none());
        let a = addok_place(&f[0], Some("10 rue de la LOI brux"));
        assert_eq!(a["properties"]["score"], 5.0 / 6.0);
        assert_eq!(addok_place(&f[0], Some("10 rue de la loi, Bru"))["properties"]["score"], 1.0);
        assert_eq!(a["properties"]["label"], "10 Rue de la Loi 1000 Brussels");
        assert_eq!((&a["properties"]["type"], &a["properties"]["distance"]), (&json!("housenumber"), &json!(12)));
    }

    #[tokio::test]
    async fn nominatim_options() {
        let q = |s: &str| http::query(&format!("/x?{s}").parse().unwrap());
        assert!(Output::new(&q("format=xml"), "jsonv2", false).is_err());
        let nothing = q("format=jsonv2");
        assert_eq!(body(Output::new(&nothing, "xml", true).unwrap().places(&[], true).unwrap()).await, json!({ "error": "Unable to geocode" }));
        // The callback goes in a script: only names.
        let bad = q("json_callback=alert(1)//");
        assert!(Output::new(&bad, "jsonv2", false).unwrap().places(&[], false).is_err());
        assert_eq!(rectangle("4.4,50.9,4.3,50.8"), Some([4.3, 50.8, 4.4, 50.9]));
        assert_eq!(rectangle("4.4,50.9,4.3"), None);
        assert_eq!(rectangle("nan,50.9,4.3,50"), None);
    }
}
