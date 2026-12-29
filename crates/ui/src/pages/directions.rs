use std::collections::HashMap;

use dioxus::prelude::*;
use dioxus_i18n::t;
use serde_json::{Value, json};

use super::along::{Along, points};
use super::map::Map;
use super::profile::Profile;
use super::suggest::Suggest;
use super::{ToolLayout, enc};
use crate::app::Services;
use crate::{api, i18n, icons, ui};

/// The modes of Valhalla, with their texts.
pub(super) const MODES: [(&str, &str); 5] = [
    ("auto", "directions-car"),
    ("motorcycle", "directions-motorcycle"),
    ("truck", "directions-truck"),
    ("bicycle", "directions-bike"),
    ("pedestrian", "directions-walk"),
];

/// The new tries of a route when the server is busy.
const TRIES: usize = 3;

/// A route from the Router, for each mode. The Geocoder finds the two addresses, if it is on.
#[component]
pub fn Directions() -> Element {
    let services = use_context::<Services>().get();
    let geocoder = services.is_some_and(|s| s.geocoder);
    let basemap = services.is_some_and(|s| s.basemap);
    // The Places along the selected route.
    let near = use_signal(Vec::<Value>::new);
    let mut from = use_signal(String::new);
    let mut to = use_signal(String::new);
    let mut mode = use_signal(|| "auto");
    let mut trips = use_signal(HashMap::<&str, Result<Value, String>>::new);
    // The selected route of the mode: 0 is the best one, then the alternatives.
    let mut chosen = use_signal(|| 0usize);
    let mut error = use_signal(|| None::<String>);
    // The points of the selected suggestions: a new search of the same text can give another place first.
    let mut picked = use_signal(HashMap::<String, Value>::new);
    // The number of the last request: an old response must not replace a new one.
    let mut asked = use_signal(|| 0u32);

    let mut waits = use_signal(|| false);

    let mut clear = move || {
        asked += 1;
        waits.set(false);
        trips.write().clear();
        chosen.set(0);
        error.set(None);
    };
    let mut send = move || {
        if from().trim().is_empty() || to().trim().is_empty() {
            return;
        }
        clear();
        waits.set(true);
        let n = asked();
        spawn(async move {
            let ends = async { Ok::<_, String>([locate(&from(), &picked(), geocoder).await?, locate(&to(), &picked(), geocoder).await?]) }.await;
            if asked() != n {
                return;
            }
            match ends {
                Err(e) => error.set(Some(e)),
                Ok(ends) => {
                    // One after the other: five first long routes at the same time are all too slow.
                    loop {
                        let next = next_mode(*mode.peek(), &trips.peek());
                        let Some(next) = next else { break };
                        // The server works for 30 s on each try: only the selected mode gets new tries.
                        let tries = if next == *mode.peek() { TRIES } else { 0 };
                        let trip = route(&ends, next, tries).await;
                        if asked() != n {
                            return;
                        }
                        trips.write().insert(next, trip);
                    }
                }
            }
        });
    };
    let mut pick = move |f: Value| {
        let (label, at) = (f["properties"]["label"].as_str(), &f["geometry"]["coordinates"]);
        if let (Some(label), Some(lon), Some(lat)) = (label, at[0].as_f64(), at[1].as_f64()) {
            picked.write().insert(label.to_owned(), json!({ "lat": lat, "lon": lon }));
        }
        send();
    };
    let trip = trips().get(mode()).cloned();
    let failed = error().or_else(|| trip.clone().and_then(Result::err));
    let body = trip.and_then(Result::ok);
    // The modes do not end at the same time.
    let loads = move |mode| waits() && error().is_none() && !trips().contains_key(mode);
    rsx! {
        ToolLayout {
            title: t!("directions-title"),
            json: body.clone(),
            panel: rsx! {
                form {
                    class: "border-b border-line p-4",
                    onsubmit: move |e| {
                        e.prevent_default();
                        send();
                    },
                    div { class: "mb-4 grid grid-cols-5 gap-1", role: "radiogroup", aria_label: t!("directions-mode"),
                        for (value , key) in MODES {
                            button {
                                key: "{value}",
                                class: if mode() == value { "flex flex-col items-center gap-1 rounded-md bg-signal-soft px-1 py-2 text-signal focus-visible:outline-2 focus-visible:outline-signal" } else { "flex flex-col items-center gap-1 rounded-md px-1 py-2 text-slate hover:bg-gray-50 hover:text-ink focus-visible:outline-2 focus-visible:outline-signal" },
                                r#type: "button",
                                role: "radio",
                                aria_checked: if mode() == value { "true" } else { "false" },
                                aria_label: t!(key),
                                title: t!(key),
                                onclick: move |_| {
                                    mode.set(value);
                                    chosen.set(0);
                                },
                                ModeIcon { mode: value }
                                span { class: "text-xs font-medium whitespace-nowrap",
                                    match trips().get(value) {
                                        Some(Ok(body)) => rsx! { {duration(body["trip"]["summary"]["time"].as_f64().unwrap_or(0.0))} },
                                        _ => rsx! { "–" },
                                    }
                                }
                            }
                        }
                    }
                    div { class: "flex items-center gap-2",
                        div { class: "min-w-0 flex-1 space-y-3",
                            Suggest { id: "directions-from", label: t!("directions-from"), value: from, on: geocoder, on_pick: move |f| pick(f) }
                            Suggest { id: "directions-to", label: t!("directions-to"), value: to, on: geocoder, on_pick: move |f| pick(f) }
                        }
                        button {
                            class: ui::BTN_GHOST,
                            r#type: "button",
                            aria_label: t!("directions-swap"),
                            title: t!("directions-swap"),
                            onclick: move |_| {
                                let old = from();
                                from.set(to());
                                to.set(old);
                                clear();
                                send();
                            },
                            icons::Swap { class: "h-5 w-5" }
                        }
                    }
                    p { class: ui::FIELD_HELP,
                        if geocoder { {t!("directions-help")} } else { {t!("directions-help-points")} }
                    }
                    button {
                        class: "mt-3 w-full {ui::BTN_PRIMARY}",
                        r#type: "submit",
                        disabled: from().trim().is_empty() || to().trim().is_empty(),
                        {t!("directions-send")}
                    }
                }
                div { class: "min-h-0 flex-1 overflow-y-auto", aria_busy: if loads(mode()) { "true" } else { "false" },
                    div { role: "status",
                        if loads(mode()) {
                            div { class: "p-4 text-sm text-slate",
                                {t!("directions-loading")}
                            }
                        }
                    }
                    if let Some(e) = failed {
                        div { class: "p-4", ui::StateMark { state: ui::State::Alarm, label: t!("compare-error", error: e) } }
                    }
                    if let Some(body) = body.clone() {
                        if routes(&body).count() > 1 {
                            div { class: "divide-y divide-line border-b border-line", role: "radiogroup", aria_label: t!("directions-routes"),
                                for (i , trip) in routes(&body).enumerate() {
                                    button {
                                        key: "{i}",
                                        class: if chosen() == i { "flex w-full items-start gap-3 bg-signal-soft px-4 py-2.5 text-left text-sm text-ink focus-visible:outline-2 focus-visible:outline-signal" } else { "flex w-full items-start gap-3 px-4 py-2.5 text-left text-sm text-ink hover:bg-gray-50 focus-visible:outline-2 focus-visible:outline-signal" },
                                        r#type: "button",
                                        role: "radio",
                                        aria_checked: if chosen() == i { "true" } else { "false" },
                                        onclick: move |_| chosen.set(i),
                                        span { class: "flex-1 font-medium", {t!("directions-via", street: main_street(trip))} }
                                        span { class: "shrink-0 text-right",
                                            span { class: "block font-medium", {duration(trip["summary"]["time"].as_f64().unwrap_or(0.0))} }
                                            span { class: "block text-xs text-slate", {distance(trip["summary"]["length"].as_f64().unwrap_or(0.0))} }
                                        }
                                    }
                                }
                            }
                        }
                        Steps {
                            trip: routes(&body).nth(chosen()).cloned().unwrap_or_default(),
                            motor: !matches!(mode(), "bicycle" | "pedestrian"),
                            // The two ends give one leg.
                            if let Some(shape) = routes(&body).nth(chosen()).and_then(|t| t["legs"][0]["shape"].as_str()) {
                                if basemap {
                                    Profile { shape: shape.to_owned(), km: routes(&body).nth(chosen()).and_then(|t| t["summary"]["length"].as_f64()).unwrap_or(0.0) }
                                }
                                if geocoder {
                                    Along { shape: shape.to_owned(), mode: mode(), found: near }
                                }
                            }
                        }
                    }
                }
            },
            map: rsx! {
            Map {
                body: body.as_ref().map(|b| features(b, chosen(), &near())),
                on_route: move |i| chosen.set(i),
                point: None,
                center: (50.8466, 4.3528),
                class: "h-full",
                on_pick: move |(lat, lon): (f64, f64)| {
                    let point = format!("{lat:.6}, {lon:.6}");
                    if from().is_empty() || !to().is_empty() {
                        from.set(point);
                        to.set(String::new());
                        clear();
                    } else {
                        to.set(point);
                        send();
                    }
                },
            }
            },
        }
    }
}

#[component]
pub(super) fn ModeIcon(mode: &'static str) -> Element {
    let class = "h-6 w-6";
    match mode {
        "motorcycle" => rsx! { icons::Motorcycle { class } },
        "truck" => rsx! { icons::Truck { class } },
        "bicycle" => rsx! { icons::Bicycle { class } },
        "pedestrian" => rsx! { icons::Walk { class } },
        _ => rsx! { icons::Car { class } },
    }
}

/// The distance, the time, then `children` and the instructions.
#[component]
fn Steps(trip: Value, motor: bool, children: Element) -> Element {
    let summary = &trip["summary"];
    let number = |key: &str| summary[key].as_f64().unwrap_or(0.0);
    let (km, time) = (number("length"), number("time"));
    let tags = [("has_highway", "directions-highway"), ("has_toll", "directions-toll"), ("has_ferry", "directions-ferry")];
    let maneuvers: Vec<Value> = legs(&trip).flat_map(|l| l["maneuvers"].as_array().cloned().unwrap_or_default()).collect();
    rsx! {
        div { class: "border-b border-line p-4",
            p { class: "text-2xl font-semibold text-ink", {duration(time)} }
            p { class: "text-sm text-slate", {distance(km)} }
            div { class: "mt-2 flex flex-wrap gap-1",
                for (_ , key) in tags.into_iter().filter(|(field, _)| summary[*field] == true && (motor || *field == "has_ferry")) {
                    ui::LabelTag { key: "{key}", name: t!(key), value: None }
                }
            }
        }
        {children}
        ol { class: "divide-y divide-line",
            for (i , m) in maneuvers.iter().enumerate() {
                li { key: "{i}", class: "flex items-start gap-3 px-4 py-2.5 text-sm text-ink",
                    span { class: "w-5 shrink-0 text-center text-base text-signal", aria_hidden: "true", {arrow(m["type"].as_u64().unwrap_or(0))} }
                    span { class: "flex-1", {m["instruction"].as_str().unwrap_or("")} }
                    if let Some(km) = m["length"].as_f64().filter(|km| *km > 0.0) {
                        span { class: "shrink-0 text-slate", "{km:.1} km" }
                    }
                }
            }
        }
    }
}

/// The sign of a maneuver type of Valhalla.
fn arrow(kind: u64) -> &'static str {
    match kind {
        1..=3 => "●",
        4..=6 => "⚑",
        9 | 18 | 20 | 23 | 27 | 37 => "↗",
        10 | 11 => "→",
        12 | 13 => "↶",
        14 | 15 => "←",
        16 | 19 | 21 | 24 | 38 => "↖",
        26 => "↻",
        28 | 29 => "⛴",
        _ => "↑",
    }
}

/// The selected mode, then the others.
fn next_mode<T>(selected: &'static str, trips: &HashMap<&str, T>) -> Option<&'static str> {
    let all = std::iter::once(selected).chain(MODES.map(|m| m.0));
    all.into_iter().find(|m| !trips.contains_key(m))
}

/// `50.85, 4.35`.
fn point(text: &str) -> Option<(f64, f64)> {
    let (lat, lon) = text.split_once(',')?;
    let (lat, lon) = (lat.trim().parse().ok()?, lon.trim().parse().ok()?);
    ((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon)).then_some((lat, lon))
}

async fn locate(text: &str, picked: &HashMap<String, Value>, geocoder: bool) -> Result<Value, String> {
    if let Some(at) = picked.get(text) {
        return Ok(at.clone());
    }
    if let Some((lat, lon)) = point(text) {
        return Ok(json!({ "lat": lat, "lon": lon }));
    }
    let none = || t!("directions-not-found", text: text).to_string();
    if !geocoder {
        return Err(none());
    }
    let r = api::get(&api::origin(), &format!("/pelias/v1/search?size=1&text={}", enc(text.trim()))).await?;
    let at = &r.body["features"][0]["geometry"]["coordinates"];
    match (at[0].as_f64(), at[1].as_f64()) {
        (Some(lon), Some(lat)) => Ok(json!({ "lat": lat, "lon": lon })),
        _ => Err(none()),
    }
}

async fn route(ends: &[Value; 2], mode: &str, tries: usize) -> Result<Value, String> {
    let request = json!({ "locations": ends, "costing": mode, "alternates": 2, "units": "kilometers", "language": i18n::current() });
    let path = format!("/valhalla/route?json={}", enc(&request.to_string()));
    let mut r = api::get(&api::origin(), &path).await?;
    // The server keeps what it read before its time limit, so the next try goes further.
    for _ in 0..tries {
        if r.status != 503 {
            break;
        }
        r = api::get(&api::origin(), &path).await?;
    }
    match r.body["error"].as_str() {
        // 171: no road near an end. 442: no path between the ends.
        Some(_) if matches!(r.body["error_code"].as_u64(), Some(171 | 442)) => Err(t!("directions-no-route").to_string()),
        Some(e) if r.body["error_code"] == 154 && limit_km(e).is_some() => Err(t!("directions-too-long", km: limit_km(e).unwrap_or(0)).to_string()),
        Some(_) if r.status == 503 => Err(t!("directions-busy").to_string()),
        Some(e) => Err(e.to_owned()),
        None => Ok(r.body),
    }
}

/// 154: "Path distance exceeds the max distance limit: 500000 meters".
fn limit_km(error: &str) -> Option<u64> {
    let metres = error.rsplit(": ").next()?.strip_suffix(" meters")?;
    metres.parse::<u64>().ok().map(|m| m / 1000)
}

/// The best route, then the alternatives.
fn routes(body: &Value) -> impl Iterator<Item = &Value> {
    let others = body["alternates"].as_array().into_iter().flatten();
    std::iter::once(&body["trip"]).chain(others.map(|a| &a["trip"]))
}

/// The street with the longest distance: it is the name of a route.
fn main_street(trip: &Value) -> String {
    let mut streets = HashMap::<&str, f64>::new();
    for m in legs(trip).flat_map(|l| l["maneuvers"].as_array().into_iter().flatten()) {
        if let Some(name) = m["street_names"][0].as_str() {
            *streets.entry(name).or_default() += m["length"].as_f64().unwrap_or(0.0);
        }
    }
    let longest = streets.into_iter().max_by(|a, b| a.1.total_cmp(&b.1));
    longest.map_or("–", |(name, _)| name).to_owned()
}

fn legs(trip: &Value) -> impl Iterator<Item = &Value> {
    trip["legs"].as_array().into_iter().flatten()
}

/// The lines of the routes, their two ends and the Places along the route, for the map. The routes that are not selected have `other`.
fn features(body: &Value, chosen: usize, near: &[Value]) -> Value {
    let lines = routes(body).enumerate().flat_map(|(i, trip)| legs(trip).map(move |l| (i, l)));
    let lines =
        lines.map(|(i, l)| json!({ "type": "Feature", "geometry": { "type": "LineString", "coordinates": decode(l["shape"].as_str().unwrap_or("")) }, "properties": { "route": i, "other": i != chosen } }));
    let ends = body["trip"]["locations"].as_array().into_iter().flatten();
    let ends = ends.map(|p| json!({ "type": "Feature", "geometry": { "type": "Point", "coordinates": [p["lon"], p["lat"]] }, "properties": {} }));
    json!({ "features": lines.chain(points(near)).chain(ends).collect::<Vec<_>>() })
}

/// The points `[lon, lat]` of an encoded polyline of Valhalla (6 decimals).
pub(super) fn decode(shape: &str) -> Vec<[f64; 2]> {
    let mut bytes = shape.bytes();
    let mut next = || {
        let (mut value, mut shift) = (0i64, 0);
        loop {
            let b = i64::from(bytes.next()?) - 63;
            value |= (b & 31) << shift;
            shift += 5;
            if b < 32 {
                return Some(if value & 1 == 1 { !(value >> 1) } else { value >> 1 });
            }
        }
    };
    let (mut lat, mut lon, mut points) = (0, 0, Vec::new());
    while let (Some(a), Some(o)) = (next(), next()) {
        lat += a;
        lon += o;
        points.push([lon as f64 / 1e6, lat as f64 / 1e6]);
    }
    points
}

pub(super) fn distance(km: f64) -> String {
    format!("{km:.1} km | {:.1} mi", km / 1.609_344)
}

pub(super) fn duration(seconds: f64) -> String {
    let minutes = (seconds / 60.0).round() as u64;
    if minutes < 60 { format!("{minutes} min") } else { format!("{} h {:02}", minutes / 60, minutes % 60) }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn point_or_address() {
        assert_eq!(super::point("50.85, 4.35"), Some((50.85, 4.35)));
        assert_eq!(super::point("12, rue de la Loi"), None);
        assert_eq!(super::point("95, 4"), None);
    }

    #[test]
    fn the_limit_of_a_mode() {
        let error = "Path distance exceeds the max distance limit: 500000 meters";
        assert_eq!(super::limit_km(error), Some(500));
        assert_eq!(super::limit_km("No path could be found for input"), None);
    }

    #[test]
    fn the_selected_mode_is_first() {
        let mut trips = std::collections::HashMap::new();
        let mut order = Vec::new();
        while let Some(mode) = super::next_mode("truck", &trips) {
            trips.insert(mode, ());
            order.push(mode);
        }
        assert_eq!(order, ["truck", "auto", "motorcycle", "bicycle", "pedestrian"]);
    }

    #[test]
    fn polyline() {
        let line = [[4.36638, 50.846121], [4.366372, 50.846107], [4.366361, 50.846086]];
        assert_eq!(super::decode("qyk~_BwaoiGZNh@T"), line);
    }

    #[test]
    fn routes_and_the_selected_one() {
        let trip = |street: &str| {
            json!({ "legs": [{ "shape": "qyk~_BwaoiGZNh@T", "maneuvers": [
            { "street_names": ["Short Street"], "length": 1.0 },
            { "street_names": [street], "length": 0.7 },
            { "street_names": [street], "length": 0.7 },
        ] }], "locations": [] })
        };
        let body = json!({ "trip": trip("A"), "alternates": [{ "trip": trip("B") }] });
        assert_eq!(super::routes(&body).map(super::main_street).collect::<Vec<_>>(), ["A", "B"]);
        let map = super::features(&body, 1, &[]);
        assert_eq!(map["features"][0]["properties"], json!({ "route": 0, "other": true }));
        assert_eq!(map["features"][1]["properties"], json!({ "route": 1, "other": false }));
        assert_eq!(super::routes(&json!({ "trip": trip("A") })).count(), 1);
    }

    #[test]
    fn distance_in_km_and_miles() {
        assert_eq!(super::distance(12.398), "12.4 km | 7.7 mi");
    }

    #[test]
    fn duration_in_minutes_then_hours() {
        assert_eq!(super::duration(29.0), "0 min");
        assert_eq!(super::duration(3_599.0), "1 h 00");
        assert_eq!(super::duration(7_500.0), "2 h 05");
    }
}
