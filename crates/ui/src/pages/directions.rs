use std::collections::HashMap;

use dioxus::prelude::*;
use dioxus_i18n::t;
use serde_json::{Value, json};

use super::along::{Along, points};
use super::map::{ImageButton, Map};
use super::profile::Profile;
use super::suggest::Suggest;
use super::{ToolLayout, enc, transit, truck};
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

/// shortcut: at most 10 stops in the form; the server accepts 20 locations, raise it when a user needs it.
const MAX_STOPS: usize = 10;

/// The new tries of a route when the server is busy.
const TRIES: usize = 3;

/// A route from the Router, for each mode. The Geocoder finds the two addresses, if it is on.
#[component]
pub fn Directions() -> Element {
    let services = use_context::<Services>().get();
    let geocoder = services.is_some_and(|s| s.geocoder);
    let basemap = services.is_some_and(|s| s.basemap);
    let modes: Vec<(&str, &str)> = MODES.into_iter().chain(services.is_some_and(|s| s.transit).then_some((transit::MODE, "directions-transit"))).collect();
    let names: Vec<&str> = modes.iter().map(|m| m.0).collect();
    // The Places along the selected route.
    let near = use_signal(Vec::<Value>::new);
    let mut from = use_signal(String::new);
    let mut to = use_signal(String::new);
    // The stops between the two ends, each one with a number that stays the same.
    let mut stops = use_signal(Vec::<(u32, Signal<String>)>::new);
    let mut next_stop = use_signal(|| 0u32);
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
    let when = use_signal(transit::When::default);
    // The page before or after the journeys.
    let mut page_waits = use_signal(|| false);

    let mut clear = move || {
        asked += 1;
        waits.set(false);
        page_waits.set(false);
        trips.write().clear();
        chosen.set(0);
        error.set(None);
    };
    // A stop with no text is not in the route.
    let texts = move || -> Vec<String> {
        std::iter::once(from()).chain(stops().into_iter().map(|(_, s)| s())).chain([to()]).filter(|t| !t.trim().is_empty()).collect()
    };
    let mut send = move || {
        if from().trim().is_empty() || to().trim().is_empty() {
            return;
        }
        clear();
        waits.set(true);
        let n = asked();
        let names = names.clone();
        spawn(async move {
            let ends = locate_all(texts(), &picked(), geocoder).await;
            if asked() != n {
                return;
            }
            match ends {
                Err(e) => error.set(Some(e)),
                Ok(ends) => {
                    // One after the other: five first long routes at the same time are all too slow.
                    loop {
                        let next = next_mode(*mode.peek(), &names, &trips.peek());
                        let Some(next) = next else { break };
                        // The server works for 30 s on each try: only the selected mode gets new tries.
                        let tries = if next == *mode.peek() { TRIES } else { 0 };
                        let mut trip = if next == transit::MODE { transit::ask(&ends, &when(), None).await } else { route(&ends, next, tries).await };
                        if next == "truck" && trip.as_ref().is_err_and(|e| *e == t!("directions-no-route").to_string()) {
                            trip = truck::near(&ends).await.map_or(trip, Ok);
                        }
                        if asked() != n {
                            return;
                        }
                        trips.write().insert(next, trip);
                    }
                }
            }
        });
    };
    let send = use_callback(move |()| send());
    let page = move |earlier: bool| {
        let Some(Ok(body)) = trips.peek().get(transit::MODE).cloned() else { return };
        let n = asked();
        page_waits.set(true);
        spawn(async move {
            let cursor = body[if earlier { "previousPageCursor" } else { "nextPageCursor" }].as_str().unwrap_or("").to_owned();
            // The ends of these journeys: the user can write another address before the click.
            let ends = [body["from"].clone(), body["to"].clone()];
            let answer = transit::ask(&ends, &when(), Some(&cursor)).await;
            if asked() != n {
                return;
            }
            page_waits.set(false);
            match answer {
                Ok(answer) => {
                    if let Some(Ok(body)) = trips.write().get_mut(transit::MODE) {
                        // The selected journey stays the same.
                        chosen += transit::merge(body, answer, earlier);
                    }
                }
                Err(e) => error.set(Some(e)),
            }
        });
    };
    let mut pick = move |f: Value| {
        let (label, at) = (f["properties"]["label"].as_str(), &f["geometry"]["coordinates"]);
        if let (Some(label), Some(lon), Some(lat)) = (label, at[0].as_f64(), at[1].as_f64()) {
            picked.write().insert(label.to_owned(), json!({ "lat": lat, "lon": lon }));
        }
        send(());
    };
    let mut add_stop = move |at: usize, text: String| {
        let n = next_stop();
        next_stop += 1;
        stops.write().insert(at, (n, Signal::new(text)));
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
                        send(());
                    },
                    div { class: if modes.len() == 6 { "mb-4 grid grid-cols-6 gap-1" } else { "mb-4 grid grid-cols-5 gap-1" }, role: "radiogroup", aria_label: t!("directions-mode"),
                        for (value , key) in modes.iter().copied() {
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
                                        Some(Ok(body)) if value == transit::MODE => rsx! { {duration(transit::fastest(body))} },
                                        Some(Ok(body)) => rsx! { {duration(body["trip"]["summary"]["time"].as_f64().unwrap_or(0.0))} },
                                        _ => rsx! { "–" },
                                    }
                                }
                            }
                        }
                    }
                    if mode() == transit::MODE {
                        transit::WhenField { when, on_change: move |_| send(()) }
                    }
                    div { class: "flex items-center gap-2",
                        div { class: "min-w-0 flex-1 space-y-3",
                            Suggest { id: "directions-from", label: t!("directions-from"), value: from, on: geocoder, on_pick: move |f| pick(f) }
                            for (i , (n , value)) in stops().into_iter().enumerate() {
                                div { key: "{n}", class: "flex items-end gap-1",
                                    div { class: "min-w-0 flex-1",
                                        Suggest { id: "directions-stop-{n}", label: t!("directions-stop", number: i + 1), value, on: geocoder, on_pick: move |f| pick(f) }
                                    }
                                    button {
                                        class: ui::BTN_GHOST,
                                        r#type: "button",
                                        aria_label: t!("directions-stop-remove", number: i + 1),
                                        title: t!("directions-stop-remove", number: i + 1),
                                        onclick: move |_| {
                                            stops.write().retain(|s| s.0 != n);
                                            clear();
                                            send(());
                                        },
                                        icons::X { class: "h-5 w-5" }
                                    }
                                }
                            }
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
                                stops.write().reverse();
                                clear();
                                send(());
                            },
                            icons::Swap { class: "h-5 w-5" }
                        }
                    }
                    if stops().len() < MAX_STOPS {
                        button { class: "mt-2 -ml-3 {ui::BTN_GHOST}", r#type: "button", onclick: move |_| add_stop(stops().len(), String::new()), {t!("directions-stop-add")} }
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
                    if let Some(body) = body.clone().filter(|_| mode() == transit::MODE) {
                        transit::Journeys { body, chosen, waits: page_waits(), on_page: page }
                    }
                    if let Some(body) = body.clone().filter(|_| mode() != transit::MODE) {
                        if !truck::texts(&body).is_empty() {
                            div { class: "space-y-1 border-b border-line px-4 py-3",
                                for text in truck::texts(&body) {
                                    div { key: "{text}", ui::StateMark { state: ui::State::Warn, label: text.clone() } }
                                }
                                p { class: "text-sm text-slate", {t!("directions-truck-why")} }
                            }
                        }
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
                            if let Some(shape) = routes(&body).nth(chosen()).map(shape) {
                                if basemap {
                                    div { class: "border-b border-line p-4",
                                        ImageButton {
                                            lines: vec![shape.clone()],
                                            points: body["trip"]["locations"].as_array().into_iter().flatten().filter_map(|p| Some([p["lon"].as_f64()?, p["lat"].as_f64()?])).collect::<Vec<_>>(),
                                        }
                                    }
                                }
                                if basemap {
                                    Profile { shape: shape.clone(), km: routes(&body).nth(chosen()).and_then(|t| t["summary"]["length"].as_f64()).unwrap_or(0.0) }
                                }
                                if geocoder {
                                    Along {
                                        shape,
                                        mode: mode(),
                                        found: near,
                                        can_add: stops().len() < MAX_STOPS,
                                        on_add: {
                                            let trip = routes(&body).nth(chosen()).cloned().unwrap_or_default();
                                            move |f: Value| {
                                                let at = &f["geometry"]["coordinates"];
                                                let (Some(lon), Some(lat)) = (at[0].as_f64(), at[1].as_f64()) else { return };
                                                let point = json!({ "lat": lat, "lon": lon });
                                                // Two places can have the same label: the second one shows its position.
                                                let label = f["properties"]["label"].as_str().unwrap_or("").to_owned();
                                                let text = if picked.peek().get(&label).is_none_or(|p| *p == point) { label } else { format!("{lat:.6}, {lon:.6}") };
                                                picked.write().insert(text.clone(), point);
                                                // The stops with no text have no leg.
                                                stops.write().retain(|(_, s)| !s().trim().is_empty());
                                                add_stop(leg_at(&trip, f["properties"]["distance_from_start"].as_f64().unwrap_or(0.0)), text);
                                                send(());
                                            }
                                        },
                                    }
                                }
                            }
                        }
                    }
                }
            },
            map: rsx! {
            Map {
                body: body.as_ref().map(|b| if mode() == transit::MODE { transit::features(b, chosen()) } else { features(b, chosen(), &near()) }),
                on_route: move |i| chosen.set(i),
                point: None,
                center: (50.8466, 4.3528),
                class: "h-full",
                on_pick: move |(lat, lon): (f64, f64)| {
                    let point = format!("{lat:.6}, {lon:.6}");
                    if from().is_empty() || !to().is_empty() {
                        from.set(point);
                        to.set(String::new());
                        stops.write().clear();
                        clear();
                    } else {
                        to.set(point);
                        send(());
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
        transit::MODE => rsx! { icons::Train { class } },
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
fn next_mode<T>(selected: &'static str, modes: &[&'static str], trips: &HashMap<&str, T>) -> Option<&'static str> {
    let all = std::iter::once(selected).chain(modes.iter().copied());
    all.into_iter().find(|m| !trips.contains_key(m))
}

/// `50.85, 4.35`.
fn point(text: &str) -> Option<(f64, f64)> {
    let (lat, lon) = text.split_once(',')?;
    let (lat, lon) = (lat.trim().parse().ok()?, lon.trim().parse().ok()?);
    ((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon)).then_some((lat, lon))
}

async fn locate_all(texts: Vec<String>, picked: &HashMap<String, Value>, geocoder: bool) -> Result<Vec<Value>, String> {
    let mut ends = Vec::new();
    for text in &texts {
        ends.push(locate(text, picked, geocoder).await?);
    }
    Ok(ends)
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
    if r.status == 503 {
        return Err(t!("directions-busy").to_string());
    }
    let at = &r.body["features"][0]["geometry"]["coordinates"];
    match (at[0].as_f64(), at[1].as_f64()) {
        (Some(lon), Some(lat)) => Ok(json!({ "lat": lat, "lon": lon })),
        _ => Err(none()),
    }
}

pub(super) async fn route(ends: &[Value], mode: &str, tries: usize) -> Result<Value, String> {
    // Valhalla has no alternatives for a route with stops.
    let alternates = if ends.len() == 2 { 2 } else { 0 };
    let request = json!({ "locations": ends, "costing": mode, "alternates": alternates, "units": "kilometers", "language": i18n::current() });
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

/// The line of all the legs, as one encoded polyline.
fn shape(trip: &Value) -> String {
    let mut lines = legs(trip).filter_map(|l| l["shape"].as_str());
    let first = lines.next().unwrap_or("").to_owned();
    let others: Vec<&str> = lines.collect();
    if others.is_empty() {
        return first;
    }
    encode(&std::iter::once(first.as_str()).chain(others).flat_map(|s| decode(s, 6)).collect::<Vec<_>>())
}

/// The leg that is at `km` from the start: a new stop there gets its number.
fn leg_at(trip: &Value, km: f64) -> usize {
    let mut end = 0.0;
    let after = legs(trip).position(|l| {
        end += l["summary"]["length"].as_f64().unwrap_or(0.0);
        km < end
    });
    after.unwrap_or_else(|| legs(trip).count().saturating_sub(1))
}

/// The lines of the routes, their two ends and the Places along the route, for the map. The routes that are not selected have `other`.
fn features(body: &Value, chosen: usize, near: &[Value]) -> Value {
    let lines = routes(body).enumerate().flat_map(|(i, trip)| legs(trip).map(move |l| (i, l)));
    let lines =
        lines.map(|(i, l)| json!({ "type": "Feature", "geometry": { "type": "LineString", "coordinates": decode(l["shape"].as_str().unwrap_or(""), 6) }, "properties": { "route": i, "other": i != chosen } }));
    // The streets that are closed to the truck.
    let gaps = body["gaps"].as_array().into_iter().flatten();
    let gaps = gaps.map(|g| json!({ "type": "Feature", "geometry": { "type": "LineString", "coordinates": decode(g["shape"].as_str().unwrap_or(""), 6) }, "properties": { "route": chosen, "other": true } }));
    let ends = body["trip"]["locations"].as_array().cloned().unwrap_or_default();
    let last = ends.len().saturating_sub(1);
    // The stops have their number.
    let ends = ends.iter().enumerate().map(|(i, p)| {
        let properties = if i == 0 || i == last { json!({}) } else { json!({ "number": i.to_string() }) };
        json!({ "type": "Feature", "geometry": { "type": "Point", "coordinates": [p["lon"], p["lat"]] }, "properties": properties })
    });
    json!({ "features": lines.chain(gaps).chain(points(near)).chain(ends).collect::<Vec<_>>() })
}

/// The points `[lon, lat]` of an encoded polyline of Valhalla (6 digits) or of VROOM (5 digits).
pub(super) fn decode(shape: &str, digits: i32) -> Vec<[f64; 2]> {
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
    let unit = 10f64.powi(digits);
    let (mut lat, mut lon, mut points) = (0, 0, Vec::new());
    while let (Some(a), Some(o)) = (next(), next()) {
        lat += a;
        lon += o;
        points.push([lon as f64 / unit, lat as f64 / unit]);
    }
    points
}

/// The inverse of `decode`.
pub(super) fn encode(points: &[[f64; 2]]) -> String {
    let (mut last, mut out) = ([0i64; 2], String::new());
    for [lon, lat] in points {
        for (last, value) in last.iter_mut().zip([lat, lon]) {
            let value = (value * 1e6).round() as i64;
            let change = value - *last;
            *last = value;
            let mut n = if change < 0 { !(change << 1) } else { change << 1 };
            while n >= 32 {
                out.push(char::from((32 | (n & 31)) as u8 + 63));
                n >>= 5;
            }
            out.push(char::from(n as u8 + 63));
        }
    }
    out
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
        while let Some(mode) = super::next_mode("truck", &super::MODES.map(|m| m.0), &trips) {
            trips.insert(mode, ());
            order.push(mode);
        }
        assert_eq!(order, ["truck", "auto", "motorcycle", "bicycle", "pedestrian"]);
    }

    #[test]
    fn polyline() {
        let line = [[4.36638, 50.846121], [4.366372, 50.846107], [4.366361, 50.846086]];
        assert_eq!(super::decode("qyk~_BwaoiGZNh@T", 6), line);
        assert_eq!(super::encode(&line), "qyk~_BwaoiGZNh@T");
    }

    #[test]
    fn a_route_with_a_stop() {
        let leg = |line: &[[f64; 2]], km: f64| json!({ "shape": super::encode(line), "summary": { "length": km } });
        let trip = json!({ "legs": [leg(&[[4.0, 50.0], [4.1, 50.0]], 7.0), leg(&[[4.1, 50.0], [4.2, 50.1]], 13.0)], "locations": [{ "lat": 50.0, "lon": 4.0 }, { "lat": 50.0, "lon": 4.1 }, { "lat": 50.1, "lon": 4.2 }] });
        assert_eq!(super::decode(&super::shape(&trip), 6), [[4.0, 50.0], [4.1, 50.0], [4.1, 50.0], [4.2, 50.1]]);
        assert_eq!([3.0, 7.0, 19.0, 99.0].map(|km| super::leg_at(&trip, km)), [0, 1, 1, 1]);
        let map = super::features(&json!({ "trip": trip }), 0, &[]);
        assert_eq!(map["features"].as_array().unwrap().iter().filter(|f| f["properties"]["number"] == "1").count(), 1);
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
