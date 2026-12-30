//! The calculations on a map: the isochrones, the matrix and the route optimization (VROOM) of the Router, and what one can
//! see from a point (the Relief of the Basemap).

use dioxus::prelude::*;
use dioxus_i18n::t;
use serde_json::{Value, json};

use super::directions::{MODES, ModeIcon, decode, distance, duration};
use super::map::Map;
use super::suggest::Suggest;
use super::{ToolLayout, enc, transit};
use crate::app::Services;
use crate::{api, ui};

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Isochrone,
    Matrix,
    Optimization,
    Visibility,
    Sight,
}

impl Tool {
    /// The Basemap gives it, not the Router.
    fn is_view(self) -> bool {
        matches!(self, Tool::Visibility | Tool::Sight)
    }

    /// One click is sufficient.
    fn has_one_place(self) -> bool {
        matches!(self, Tool::Isochrone | Tool::Visibility)
    }
}

const TOOLS: [(Tool, &str); 5] = [
    (Tool::Isochrone, "analysis-isochrone"),
    (Tool::Matrix, "analysis-matrix"),
    (Tool::Optimization, "analysis-optimization"),
    (Tool::Visibility, "analysis-visibility"),
    (Tool::Sight, "analysis-sight"),
];

/// shortcut: at most 25 places on the map; the server accepts more (`routing.md` §6.2), raise it when a user needs it.
const MAX_PLACES: usize = 25;

/// One result: the response of the server, and the Features for the map.
#[derive(Clone, PartialEq)]
struct Answer {
    body: Value,
    map: Value,
}

#[component]
pub fn Analysis() -> Element {
    let context = use_context::<Services>();
    let geocoder = context.get().is_some_and(|s| s.geocoder);
    let has_transit = context.get().is_some_and(|s| s.transit);
    let when = use_signal(transit::When::default);
    let relief = use_resource(move || async move { context.get().is_some_and(|s| s.basemap) && has_relief().await });
    let mut address = use_signal(String::new);
    let mut tool = use_signal(|| Tool::Isochrone);
    let mut mode = use_signal(|| "auto");
    // `(lat, lon)`. For the optimization, the first place is the depot of the vehicle.
    let mut places = use_signal(Vec::<(f64, f64)>::new);
    let minutes = use_signal(|| "10, 20, 30".to_string());
    let height = use_signal(|| "1.7".to_string());
    let radius = use_signal(|| "10".to_string());
    let mut answer = use_signal(|| None::<Result<Answer, String>>);
    let mut busy = use_signal(|| false);
    let mut asked = use_signal(|| 0u32);

    let mut send = move || {
        if places().is_empty() {
            return;
        }
        asked += 1;
        let n = asked();
        busy.set(true);
        spawn(async move {
            let result = match tool() {
                Tool::Isochrone => isochrone(places()[0], mode(), &minutes(), &when()).await,
                Tool::Matrix => matrix(&places(), mode()).await,
                Tool::Optimization => optimization(&places(), mode()).await,
                Tool::Visibility => visibility(places()[0], &height(), &radius()).await,
                Tool::Sight => sight(&places(), &height()).await,
            };
            if asked() == n {
                answer.set(Some(result));
                busy.set(false);
            }
        });
    };
    let mut reset = move || {
        asked += 1;
        busy.set(false);
        answer.set(None);
    };
    let mut add = move |p: (f64, f64)| {
        if tool().has_one_place() {
            places.set(vec![p]);
            send();
        } else if tool() == Tool::Sight {
            // The third click starts again.
            if places().len() >= 2 {
                places.write().clear();
            }
            places.write().push(p);
            reset();
            if places().len() == 2 {
                send();
            }
        } else if places().len() < MAX_PLACES {
            places.write().push(p);
            reset();
        }
    };
    let with_transit = has_transit && tool() == Tool::Isochrone;
    let modes: Vec<(&str, &str)> = MODES.into_iter().chain(with_transit.then_some((transit::MODE, "directions-transit"))).collect();
    let needed = if tool().has_one_place() { 1 } else { 2 };
    let ready = places().len() >= needed && !busy();
    let shown = answer().and_then(Result::ok);
    let map = shown.as_ref().map(|a| a.map.clone()).unwrap_or_else(|| markers(&places(), tool()));
    rsx! {
        ToolLayout {
            title: t!("analysis-title"),
            json: shown.as_ref().map(|a| a.body.clone()),
            panel: rsx! {
                div { class: "px-4 pt-2 {ui::TAB_BAR}", role: "tablist",
                    for (t , key) in TOOLS.into_iter().filter(|(t, _)| !t.is_view() || relief() == Some(true)) {
                        button {
                            key: "{key}",
                            class: if tool() == t { ui::TAB_ACTIVE } else { ui::TAB },
                            role: "tab",
                            aria_selected: tool() == t,
                            onclick: move |_| {
                                tool.set(t);
                                if t != Tool::Isochrone && mode() == transit::MODE {
                                    mode.set("auto");
                                }
                                if t.has_one_place() {
                                    places.write().truncate(1);
                                } else if t == Tool::Sight {
                                    places.write().truncate(2);
                                }
                                reset();
                            },
                            {t!(key)}
                        }
                    }
                }
                form {
                    class: "border-b border-line p-4",
                    onsubmit: move |e| {
                        e.prevent_default();
                        send();
                    },
                    if !tool().is_view() {
                    div { class: if modes.len() == 6 { "mb-4 grid grid-cols-6 gap-1" } else { "mb-4 grid grid-cols-5 gap-1" }, role: "radiogroup", aria_label: t!("directions-mode"),
                        for (value , key) in modes.clone() {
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
                                    reset();
                                },
                                ModeIcon { mode: value }
                            }
                        }
                    }
                    }
                    if with_transit && mode() == transit::MODE {
                        transit::WhenField { when, on_change: move |_| send() }
                    }
                    if tool() == Tool::Isochrone {
                        super::search::Field { label: t!("analysis-minutes"), value: minutes }
                    }
                    if tool().is_view() {
                        div { class: "mb-3 grid grid-cols-2 gap-3",
                            super::search::Field { label: t!("analysis-height"), value: height }
                            if tool() == Tool::Visibility {
                                super::search::Field { label: t!("analysis-radius"), value: radius }
                            }
                        }
                    }
                    if geocoder {
                        Suggest {
                            id: "analysis-address",
                            label: t!("analysis-address"),
                            value: address,
                            on: true,
                            on_pick: move |f: Value| {
                                let at = &f["geometry"]["coordinates"];
                                if let (Some(lon), Some(lat)) = (at[0].as_f64(), at[1].as_f64()) {
                                    add((lat, lon));
                                }
                                address.set(String::new());
                            },
                        }
                    }
                    p { class: ui::FIELD_HELP,
                        {
                            match tool() {
                                Tool::Isochrone => t!("analysis-isochrone-help"),
                                Tool::Matrix => t!("analysis-matrix-help", max: MAX_PLACES),
                                Tool::Optimization => t!("analysis-optimization-help", max: MAX_PLACES),
                                Tool::Visibility => t!("analysis-visibility-help"),
                                Tool::Sight => t!("analysis-sight-help"),
                            }
                        }
                    }
                    div { class: "mt-3 flex gap-2",
                        button { class: "flex-1 {ui::BTN_PRIMARY}", r#type: "submit", disabled: !ready, {t!("directions-send")} }
                        button {
                            class: ui::BTN_SECONDARY,
                            r#type: "button",
                            disabled: places().is_empty(),
                            onclick: move |_| {
                                places.write().clear();
                                reset();
                            },
                            {t!("analysis-clear")}
                        }
                    }
                }
                div { class: "min-h-0 flex-1 overflow-y-auto", aria_busy: if busy() { "true" } else { "false" },
                    if busy() {
                        div { class: "p-4 text-sm text-slate", role: "status",
                            {t!("analysis-loading")}
                        }
                    }
                    match answer() {
                        Some(Err(e)) => rsx! {
                            div { class: "p-4", ui::StateMark { state: ui::State::Alarm, label: t!("compare-error", error: e) } }
                        },
                        Some(Ok(a)) => rsx! {
                            match tool() {
                                Tool::Isochrone => rsx! { Contours { body: a.body.clone() } },
                                Tool::Matrix => rsx! { Table { body: a.body.clone() } },
                                Tool::Optimization => rsx! { Tour { body: a.body.clone() } },
                                Tool::Visibility => rsx! {
                                    div { class: "space-y-1 border-b border-line p-4",
                                        p { class: "text-2xl font-semibold text-ink", {format!("{:.0} %", a.body["properties"]["visible"].as_f64().unwrap_or(0.0) * 100.0)} }
                                        p { class: "text-sm text-slate", {t!("analysis-visible-share")} }
                                        p { class: "text-sm text-slate", {t!("analysis-ground", height: a.body["properties"]["ground"].as_f64().unwrap_or(0.0))} }
                                    }
                                },
                                Tool::Sight => rsx! { Sight { body: a.body.clone() } },
                            }
                        },
                        None => rsx! {},
                    }
                }
            },
            map: rsx! {
            Map {
                body: Some(map),
                point: None,
                center: (50.8466, 4.3528),
                class: "h-full",
                on_pick: move |p: (f64, f64)| add(p),
            }
            },
        }
    }
}

/// The places as numbered points; the depot of the optimization is "0".
fn markers(places: &[(f64, f64)], tool: Tool) -> Value {
    let first = usize::from(tool != Tool::Optimization);
    let features: Vec<Value> = places
        .iter()
        .enumerate()
        .map(|(i, (lat, lon))| json!({ "type": "Feature", "geometry": { "type": "Point", "coordinates": [lon, lat] }, "properties": { "number": (i + first).to_string() } }))
        .collect();
    json!({ "features": features })
}

fn location((lat, lon): (f64, f64)) -> Value {
    json!({ "lat": lat, "lon": lon })
}

/// A GET request of Valhalla with its JSON. An error of Valhalla is the text of the error.
async fn valhalla(action: &str, request: Value) -> Result<Value, String> {
    let r = api::get(&api::origin(), &format!("/valhalla/{action}?json={}", enc(&request.to_string()))).await?;
    match r.body["error"].as_str() {
        Some(_) if r.status == 503 => Err(t!("directions-busy").to_string()),
        Some(e) => Err(e.to_owned()),
        None => Ok(r.body),
    }
}

/// `10, 20, 30`: the minutes of the contours, at most 4 (the limit of Valhalla).
fn contours(text: &str) -> Option<Vec<f64>> {
    let values: Vec<f64> = text.split(',').map(|v| v.trim().parse().ok().filter(|m: &f64| *m > 0.0 && *m <= 120.0)).collect::<Option<_>>()?;
    (1..=4).contains(&values.len()).then_some(values)
}

/// True if the Basemap gives the heights.
async fn has_relief() -> bool {
    api::get(&api::origin(), r#"/valhalla/height?json={"shape":[{"lat":0,"lon":0}]}"#).await.is_ok_and(|r| r.status == 200)
}

async fn basemap(path: String) -> Result<Value, String> {
    let r = api::get(&api::origin(), &path).await?;
    match r.body["error"].as_str() {
        Some(_) if r.status == 503 => Err(t!("directions-busy").to_string()),
        Some(e) => Err(e.to_owned()),
        None => Ok(r.body),
    }
}

/// The user can write `1,7`.
fn decimal(text: &str) -> String {
    enc(&text.trim().replace(',', "."))
}

async fn visibility(center: (f64, f64), height: &str, radius: &str) -> Result<Answer, String> {
    let body = basemap(format!("/basemap/visibility?lat={}&lon={}&height={}&radius={}", center.0, center.1, decimal(height), decimal(radius))).await?;
    let mut features = vec![body.clone()];
    features.extend(markers(&[center], Tool::Visibility)["features"].as_array().cloned().unwrap_or_default());
    Ok(Answer { body, map: json!({ "features": features }) })
}

async fn sight(places: &[(f64, f64)], height: &str) -> Result<Answer, String> {
    let (a, b, h) = (places[0], places[1], decimal(height));
    let body = basemap(format!("/basemap/line-of-sight?from={},{}&to={},{}&from_height={h}&to_height={h}", a.0, a.1, b.0, b.1)).await?;
    let mut features = vec![json!({ "type": "Feature", "geometry": { "type": "LineString", "coordinates": [[a.1, a.0], [b.1, b.0]] }, "properties": {} })];
    if let (Some(lat), Some(lon)) = (body["obstacle"]["lat"].as_f64(), body["obstacle"]["lon"].as_f64()) {
        let label = t!("analysis-obstacle").to_string();
        features.push(json!({ "type": "Feature", "geometry": { "type": "Point", "coordinates": [lon, lat] }, "properties": { "label": label } }));
    }
    features.extend(markers(places, Tool::Sight)["features"].as_array().cloned().unwrap_or_default());
    Ok(Answer { body, map: json!({ "features": features }) })
}

async fn isochrone(center: (f64, f64), mode: &str, minutes: &str, when: &transit::When) -> Result<Answer, String> {
    let minutes = contours(minutes).ok_or_else(|| t!("analysis-minutes-error").to_string())?;
    let mut request = json!({
        "locations": [location(center)],
        "costing": if mode == transit::MODE { "multimodal" } else { mode },
        "contours": minutes.iter().map(|m| json!({ "time": m })).collect::<Vec<_>>(),
        "polygons": true,
    });
    if mode == transit::MODE && !when.kind.is_empty() {
        request["date_time"] = json!({ "type": if when.kind == "arrive" { 2 } else { 1 }, "value": when.at });
    }
    let body = valhalla("isochrone", request).await?;
    let mut features = body["features"].as_array().cloned().unwrap_or_default();
    for f in &mut features {
        f["properties"]["label"] = json!(format!("{:.0} min", f["properties"]["contour"].as_f64().unwrap_or(0.0)));
    }
    features.extend(markers(&[center], Tool::Isochrone)["features"].as_array().cloned().unwrap_or_default());
    Ok(Answer { body, map: json!({ "features": features }) })
}

async fn matrix(places: &[(f64, f64)], mode: &str) -> Result<Answer, String> {
    let all: Vec<Value> = places.iter().copied().map(location).collect();
    let body = valhalla("sources_to_targets", json!({ "sources": all, "targets": all, "costing": mode, "units": "kilometers" })).await?;
    Ok(Answer { body, map: markers(places, Tool::Matrix) })
}

/// The depot is the start and the end of one vehicle, the other places are the jobs. Then `/valhalla/route` gives the
/// line of the tour in the order of VROOM.
async fn optimization(places: &[(f64, f64)], mode: &str) -> Result<Answer, String> {
    let at = |(lat, lon): (f64, f64)| json!([lon, lat]);
    let jobs: Vec<Value> = places[1..].iter().enumerate().map(|(i, p)| json!({ "id": i + 1, "location": at(*p) })).collect();
    let problem = json!({ "vehicles": [{ "id": 1, "profile": mode, "start": at(places[0]), "end": at(places[0]) }], "jobs": jobs });
    let r = api::post(&api::origin(), "/vroom", problem.to_string()).await?;
    if r.body["code"] != 0 {
        return Err(r.body["error"].as_str().unwrap_or("VROOM").to_owned());
    }
    let order: Vec<Value> = r.body["routes"][0]["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| Some(location((s["location"][1].as_f64()?, s["location"][0].as_f64()?))))
        .collect();
    // The lines first: the numbered points stay above them.
    let mut features = Vec::new();
    if order.len() >= 2 {
        let trip = valhalla("route", json!({ "locations": order, "costing": mode })).await?;
        for leg in trip["trip"]["legs"].as_array().into_iter().flatten() {
            features.push(json!({ "type": "Feature", "geometry": { "type": "LineString", "coordinates": decode(leg["shape"].as_str().unwrap_or("")) }, "properties": {} }));
        }
    }
    features.extend(markers(places, Tool::Optimization)["features"].as_array().cloned().unwrap_or_default());
    Ok(Answer { body: r.body, map: json!({ "features": features }) })
}

/// If the two points see each other, else what hides the line.
#[component]
fn Sight(body: Value) -> Element {
    let km = |v: &Value| format!("{:.1}", v.as_f64().unwrap_or(0.0) / 1000.0);
    let obstacle = &body["obstacle"];
    rsx! {
        div { class: "space-y-2 border-b border-line p-4",
            if body["visible"] == true {
                ui::StateMark { state: ui::State::Ok, label: t!("analysis-sight-yes") }
            } else {
                ui::StateMark { state: ui::State::Alarm, label: t!("analysis-sight-no") }
                p { class: "text-sm text-slate",
                    {t!("analysis-obstacle-at", km: km(&obstacle["distance"]), ground: obstacle["ground"].as_f64().unwrap_or(0.0), above: format!("{:.0}", obstacle["above_line"].as_f64().unwrap_or(0.0).ceil()))}
                }
            }
            p { class: "text-sm text-slate", {t!("analysis-sight-distance", km: km(&body["distance"]))} }
        }
    }
}

/// The contours and their area on the map.
#[component]
fn Contours(body: Value) -> Element {
    rsx! {
        ul { class: "divide-y divide-line border-b border-line",
            for (i , f) in body["features"].as_array().cloned().unwrap_or_default().into_iter().enumerate() {
                li { key: "{i}", class: "flex items-center gap-3 px-4 py-2.5 text-sm text-ink",
                    span { class: "h-3 w-3 shrink-0 rounded-sm", style: "background: {f[\"properties\"][\"fill\"].as_str().unwrap_or(\"#0e7c9c\")}" }
                    {t!("analysis-contour", minutes: format!("{:.0}", f["properties"]["contour"].as_f64().unwrap_or(0.0)))}
                }
            }
        }
    }
}

/// The time and the distance from each place (row) to each place (column).
#[component]
fn Table(body: Value) -> Element {
    let rows = body["sources_to_targets"].as_array().cloned().unwrap_or_default();
    let n = rows.len();
    let cell = "px-2 py-1.5 text-right text-xs text-ink whitespace-nowrap";
    rsx! {
        div { class: "overflow-x-auto border-b border-line p-4",
            table { class: "min-w-full divide-y divide-line",
                thead {
                    tr {
                        th { class: "px-2 py-1.5" }
                        for j in 1..=n {
                            th { key: "{j}", class: "px-2 py-1.5 text-right text-xs font-medium text-slate", "{j}" }
                        }
                    }
                }
                tbody { class: "divide-y divide-line",
                    for (i , row) in rows.iter().enumerate() {
                        tr { key: "{i}",
                            th { class: "px-2 py-1.5 text-left text-xs font-medium text-slate", "{i + 1}" }
                            for (j , c) in row.as_array().cloned().unwrap_or_default().into_iter().enumerate() {
                                td { key: "{j}", class: cell,
                                    match (c["time"].as_f64(), c["distance"].as_f64()) {
                                        (Some(s), Some(km)) => rsx! {
                                            span { class: "block font-medium", {duration(s)} }
                                            span { class: "block text-slate", "{km:.1} km" }
                                        },
                                        _ => rsx! { "–" },
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The order of the stops of the tour, with the time of arrival.
#[component]
fn Tour(body: Value) -> Element {
    let summary = &body["summary"];
    let steps = body["routes"][0]["steps"].as_array().cloned().unwrap_or_default();
    let unassigned = body["unassigned"].as_array().map_or(0, Vec::len);
    rsx! {
        div { class: "border-b border-line p-4",
            p { class: "text-2xl font-semibold text-ink", {duration(summary["duration"].as_f64().unwrap_or(0.0))} }
            p { class: "text-sm text-slate", {distance(summary["distance"].as_f64().unwrap_or(0.0) / 1000.0)} }
            if unassigned > 0 {
                div { class: "mt-2", ui::StateMark { state: ui::State::Warn, label: t!("analysis-unassigned", count: unassigned) } }
            }
        }
        ol { class: "divide-y divide-line",
            for (i , s) in steps.iter().enumerate() {
                li { key: "{i}", class: "flex items-center gap-3 px-4 py-2.5 text-sm text-ink",
                    span { class: "w-6 shrink-0 text-center font-semibold text-signal",
                        {s["id"].as_u64().map_or("0".to_string(), |id| id.to_string())}
                    }
                    span { class: "flex-1",
                        match s["type"].as_str() {
                            Some("job") => t!("analysis-stop", id: s["id"].as_u64().unwrap_or(0)),
                            Some("start") => t!("analysis-start"),
                            _ => t!("analysis-end"),
                        }
                    }
                    span { class: "shrink-0 text-slate", {duration(s["arrival"].as_f64().unwrap_or(0.0))} }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Tool;

    #[test]
    fn minutes_of_the_contours() {
        assert_eq!(super::contours("10, 20,30"), Some(vec![10.0, 20.0, 30.0]));
        assert_eq!(super::contours("10, 0"), None);
        assert_eq!(super::contours("1,2,3,4,5"), None);
        assert_eq!(super::contours("ten"), None);
    }

    #[test]
    fn numbers_of_the_places() {
        let places = [(50.8, 4.3), (50.9, 4.4)];
        assert_eq!(super::markers(&places, Tool::Matrix)["features"][0]["properties"]["number"], "1");
        assert_eq!(super::markers(&places, Tool::Optimization)["features"][0]["properties"]["number"], "0");
        assert_eq!(super::markers(&places, Tool::Matrix)["features"][1]["geometry"]["coordinates"], serde_json::json!([4.4, 50.9]));
    }
}
