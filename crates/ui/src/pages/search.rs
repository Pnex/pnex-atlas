use dioxus::prelude::*;
use dioxus_i18n::t;
use serde_json::{Value, json};

use super::map::Map;
use super::suggest::Suggest;
use super::{ToolLayout, enc, transit};
use crate::app::Services;
use crate::{api, ui};

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Text,
    Structured,
    Reverse,
    Nearby,
    Place,
    Parse,
}

const MODES: [(Mode, &str); 6] = [
    (Mode::Text, "search-text"),
    (Mode::Structured, "search-structured"),
    (Mode::Reverse, "search-reverse"),
    (Mode::Nearby, "search-nearby"),
    (Mode::Place, "search-place"),
    (Mode::Parse, "search-parse"),
];

/// The fields of `/v1/search/structured` that the Tool asks.
const PARTS: [&str; 5] = ["address", "locality", "region", "postalcode", "country"];

/// A request to the Pelias API or to its internal services, and its result: the role of the Pelias demo pages.
#[component]
pub fn Search() -> Element {
    let mut mode = use_signal(|| Mode::Text);
    let text = use_signal(String::new);
    let ids = use_signal(|| "whosonfirst:locality:101748101".to_string());
    let mut lat = use_signal(|| "50.8466".to_string());
    let mut lon = use_signal(|| "4.3528".to_string());
    let size = use_signal(|| "10".to_string());
    let layers = use_signal(String::new);
    let categories = use_signal(String::new);
    let parts = PARTS.map(|_| use_signal(String::new));
    // The answer of `/libpostal/parse`, next to the answer of Placeholder.
    let mut parsed = use_signal(|| None::<Value>);
    let mut result = use_signal(|| None::<Result<api::Response, String>>);
    let mut busy = use_signal(|| false);
    // The facts of the point of a reverse request, from all the Services.
    let mut context = use_signal(|| None::<Value>);
    // The point of the reverse request, for the departures near it.
    let mut near = use_signal(|| None::<(String, String)>);
    let timetables = use_context::<Services>().get().is_some_and(|s| s.transit);

    // The number of the last request: an old response must not replace a new one.
    let mut asked = use_signal(|| 0u32);
    let mut request = move |path: String| {
        asked += 1;
        let n = asked();
        busy.set(true);
        spawn(async move {
            let response = api::get(&api::origin(), &path).await;
            if asked() == n {
                result.set(Some(response));
                busy.set(false);
            }
        });
    };
    let mut send = move || {
        let optional = |key: &str, value: String| if value.trim().is_empty() { String::new() } else { format!("&{key}={}", enc(value.trim())) };
        let point = || format!("point.lat={}&point.lon={}&size={}", enc(&lat()), enc(&lon()), enc(&size()));
        parsed.set(None);
        context.set(None);
        near.set((mode() == Mode::Reverse).then(|| (lat(), lon())));
        if mode() == Mode::Reverse {
            let path = format!("/context?lat={}&lon={}", enc(&lat()), enc(&lon()));
            let n = asked() + 1;
            spawn(async move {
                let r = api::get(&api::origin(), &path).await;
                if asked() == n {
                    context.set(r.ok().filter(|r| r.status == 200).map(|r| r.body));
                }
            });
        }
        let path = match mode() {
            Mode::Text => format!("/pelias/v1/search?text={}", enc(text().trim())),
            Mode::Structured => {
                let query: String = PARTS.iter().zip(parts).map(|(key, value)| optional(key, value())).collect();
                format!("/pelias/v1/search/structured?{}", query.trim_start_matches('&'))
            }
            Mode::Reverse => format!("/pelias/v1/reverse?{}{}", point(), optional("layers", layers())),
            Mode::Nearby => format!("/pelias/v1/nearby?{}{}{}", point(), optional("layers", layers()), optional("categories", categories())),
            Mode::Place => format!("/pelias/v1/place?ids={}", enc(ids().trim())),
            Mode::Parse => {
                let address = text();
                let n = asked() + 1;
                spawn(async move {
                    let r = api::get(&api::origin(), &format!("/pelias/libpostal/parse?address={}", enc(address.trim()))).await;
                    if asked() == n {
                        parsed.set(r.ok().map(|r| r.body));
                    }
                });
                format!("/pelias/placeholder/parser/search?text={}", enc(text().trim()))
            }
        };
        request(path);
    };

    rsx! {
        ToolLayout {
            title: t!("search-title"),
            json: result().and_then(|r| r.ok()).map(|r| r.body),
            panel: rsx! {
                form {
                    class: "border-b border-line p-4",
                    onsubmit: move |e| {
                        e.prevent_default();
                        send();
                    },
                    label { class: "mb-4 block",
                        span { class: ui::FIELD_LABEL, {t!("search-by")} }
                        select {
                            class: ui::INPUT,
                            onchange: move |e| {
                                if let Some((m, _)) = MODES.iter().find(|(_, key)| *key == e.value()) {
                                    mode.set(*m);
                                    // The answer has the form of the old kind of search.
                                    asked += 1;
                                    busy.set(false);
                                    result.set(None);
                                }
                            },
                            for (m , key) in MODES {
                                option { key: "{key}", value: key, selected: mode() == m, {t!(key)} }
                            }
                        }
                    }
                    if mode() == Mode::Parse {
                        Field { label: t!("search-text-label"), value: text }
                        p { class: ui::FIELD_HELP, {t!("search-parse-help")} }
                    } else if mode() == Mode::Structured {
                        div { class: "grid grid-cols-2 gap-3",
                            for (key , value) in PARTS.iter().zip(parts) {
                                Field { key: "{key}", label: t!(&format!("search-part-{key}")), value }
                            }
                        }
                    } else if mode() == Mode::Nearby {
                        div { class: "grid grid-cols-2 gap-3",
                            Field { label: t!("search-lat"), value: lat }
                            Field { label: t!("search-lon"), value: lon }
                            Field { label: t!("search-layers"), value: layers }
                            Field { label: t!("search-categories"), value: categories }
                        }
                        p { class: ui::FIELD_HELP, {t!("search-nearby-help")} }
                    } else if mode() == Mode::Text {
                        Suggest {
                            id: "search-text",
                            label: t!("search-text-label"),
                            value: text,
                            on: true,
                            on_pick: move |f: Value| request(format!("/pelias/v1/place?ids={}", enc(f["properties"]["gid"].as_str().unwrap_or("")))),
                        }
                    } else if mode() == Mode::Reverse {
                        div { class: "grid grid-cols-2 gap-3",
                            Field { label: t!("search-lat"), value: lat }
                            Field { label: t!("search-lon"), value: lon }
                            Field { label: t!("search-size"), value: size }
                            Field { label: t!("search-layers"), value: layers }
                        }
                        p { class: ui::FIELD_HELP, {t!("search-layers-help")} }
                    } else {
                        Field { label: t!("search-ids"), value: ids }
                    }
                    button { class: "mt-3 w-full {ui::BTN_PRIMARY}", r#type: "submit", disabled: busy(), {t!("search-send")} }
                }
                div { class: "min-h-0 flex-1 overflow-y-auto",
                    if let Some(body) = context().filter(|_| mode() == Mode::Reverse) {
                        Context { body }
                    }
                    if let Some((lat, lon)) = near().filter(|_| timetables && mode() == Mode::Reverse) {
                        transit::Departures { lat, lon }
                    }
                    match result() {
                        None => rsx! {},
                        Some(Err(e)) => rsx! {
                            div { class: "p-4", ui::StateMark { state: ui::State::Alarm, label: t!("compare-error", error: e) } }
                        },
                        Some(Ok(r)) if r.status != 200 => rsx! {
                            div { class: "p-4", ui::StateMark { state: ui::State::Alarm, label: t!("compare-error", error: failure(&r)) } }
                        },
                        Some(Ok(r)) if mode() == Mode::Parse => rsx! {
                            div { class: "p-4", Parsed { parts: parsed().unwrap_or_default(), areas: r.body.clone() } }
                        },
                        Some(Ok(r)) => rsx! {
                            p { class: "px-4 pt-3 text-xs text-slate",
                                {t!("search-results", count: r.body["features"].as_array().map_or(0, |a| a.len()), ms: format!("{:.0}", r.ms))}
                            }
                            Results { body: r.body.clone() }
                        },
                    }
                }
            },
            map: rsx! {
                    Map {
                        class: "h-full",
                        body: result().and_then(|r| r.ok()).map(|r| if mode() == Mode::Parse { areas(&r.body) } else { r.body }),
                        point: if matches!(mode(), Mode::Reverse | Mode::Nearby) { lat().parse().ok().zip(lon().parse().ok()) } else { None },
                        center: (50.8466, 4.3528),
                        on_pick: move |(a, o): (f64, f64)| {
                            lat.set(format!("{a:.6}"));
                            lon.set(format!("{o:.6}"));
                            if mode() != Mode::Nearby {
                                mode.set(Mode::Reverse);
                            }
                            send();
                        },
                    }
            },
        }
    }
}

/// The text of an answer that is not `200`.
fn failure(r: &api::Response) -> String {
    let text = r.body["geocoding"]["errors"][0].as_str().or(r.body["error"].as_str());
    match text {
        _ if r.status == 503 => t!("directions-busy").to_string(),
        Some(text) => text.to_owned(),
        None => format!("HTTP {}", r.status),
    }
}

/// The height, the nearest road and the time zone of a point. The Places are in the results below. A Service that is off has no line.
#[component]
fn Context(body: Value) -> Element {
    let road = &body["road"];
    let name = road["names"][0].as_str().map(String::from).unwrap_or_else(|| t!("context-road-no-name").to_string());
    let limit = match &road["speed_limit"] {
        Value::Number(n) => Some(t!("context-limit", kmh: n.as_u64().unwrap_or(0)).to_string()),
        Value::String(_) => Some(t!("context-no-limit").to_string()),
        _ => None,
    };
    let mut lines = Vec::new();
    if let Some(h) = body["height"].as_f64() {
        lines.push((t!("profile-title").to_string(), format!("{h:.0} m")));
    }
    if road.is_object() {
        let far = format!("{:.0} m", road["distance"].as_f64().unwrap_or(0.0));
        lines.push((t!("context-road").to_string(), [Some(name), limit, Some(far)].into_iter().flatten().collect::<Vec<_>>().join(" · ")));
    }
    if let Some(zone) = body["time_zone"].as_str() {
        lines.push((t!("context-time-zone").to_string(), zone.to_owned()));
    }
    if lines.is_empty() {
        return rsx! {};
    }
    rsx! {
        dl { class: "space-y-1 border-b border-line p-4 text-sm",
            for (label , value) in lines {
                div { key: "{label}", class: "flex justify-between gap-4",
                    dt { class: "shrink-0 text-slate", "{label}" }
                    dd { class: "text-right text-ink", "{value}" }
                }
            }
        }
    }
}

/// The Places of a response as a list: the label, then the layer, the source and the distance.
#[component]
fn Results(body: Value) -> Element {
    let features = body["features"].as_array().cloned().unwrap_or_default();
    if features.is_empty() {
        return rsx! {
            p { class: "p-4 text-sm text-slate", {t!("search-empty")} }
        };
    }
    rsx! {
        ul { class: "divide-y divide-line",
            for (i , f) in features.iter().enumerate() {
                li { key: "{i}", class: "px-4 py-2.5",
                    p { class: "text-sm font-medium text-ink", {f["properties"]["label"].as_str().unwrap_or("")} }
                    p { class: "text-xs text-slate",
                        {
                            let p = &f["properties"];
                            let mut parts: Vec<String> = ["layer", "source"].iter().filter_map(|k| p[*k].as_str().map(String::from)).collect();
                            if let Some(km) = p["distance"].as_f64() {
                                parts.push(format!("{km} km"));
                            }
                            if let Some(c) = p["confidence"].as_f64() {
                                parts.push(format!("{c}"));
                            }
                            parts.join(" · ")
                        }
                    }
                    if f["properties"]["match_type"] == "interpolated" {
                        p { class: "text-xs text-slate", {t!("search-interpolated")} }
                    }
                    p { class: "break-all font-mono text-[11px] text-slate", {f["properties"]["gid"].as_str().unwrap_or("")} }
                }
            }
        }
    }
}

#[component]
pub fn Field(label: String, value: Signal<String>) -> Element {
    let mut value = value;
    rsx! {
        label { class: "block",
            span { class: ui::FIELD_LABEL, "{label}" }
            input {
                class: ui::INPUT,
                value: "{value}",
                oninput: move |e| value.set(e.value()),
            }
        }
    }
}

/// The areas of Placeholder as Features for the map, with their names.
fn areas(body: &Value) -> Value {
    let features: Vec<Value> = body
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let (lat, lon) = (a["geom"]["lat"].as_f64()?, a["geom"]["lon"].as_f64()?);
            let label = format!("{} ({})", a["name"].as_str().unwrap_or(""), a["placetype"].as_str().unwrap_or(""));
            Some(json!({ "type": "Feature", "geometry": { "type": "Point", "coordinates": [lon, lat] }, "properties": { "label": label } }))
        })
        .collect();
    json!({ "features": features })
}

/// The parts of libpostal, then the areas of Placeholder with their parents.
#[component]
fn Parsed(parts: Value, areas: Value) -> Element {
    let cell = "px-3 py-2 text-sm text-ink";
    rsx! {
        h2 { class: "mb-2 text-sm font-semibold text-ink", "libpostal" }
        div { class: "mb-6 flex flex-wrap gap-2",
            for (i , p) in parts.as_array().cloned().unwrap_or_default().into_iter().enumerate() {
                ui::LabelTag { key: "{i}", name: p["label"].as_str().unwrap_or("").to_string(), value: p["value"].as_str().map(String::from) }
            }
        }
        h2 { class: "mb-2 text-sm font-semibold text-ink", "Placeholder" }
        div { class: "overflow-x-auto rounded-md border border-line",
            table { class: "min-w-full divide-y divide-line",
                tbody { class: "divide-y divide-line",
                    for a in areas.as_array().cloned().unwrap_or_default() {
                        tr { key: "{a[\"id\"]}",
                            td { class: "min-w-48 {cell}", {a["name"].as_str().unwrap_or("")} }
                            td { class: cell, {a["placetype"].as_str().unwrap_or("")} }
                            td { class: "{cell} text-slate", {lineage(&a)} }
                            td { class: "px-3 py-2 font-mono text-xs text-slate", "{a[\"id\"]}" }
                        }
                    }
                }
            }
        }
    }
}

/// `Brussels-Capital Region, Belgium`: the parents of the first lineage, the nearest first.
fn lineage(area: &Value) -> String {
    let order = ["neighbourhood", "borough", "locality", "localadmin", "county", "macrocounty", "region", "macroregion", "dependency", "country"];
    let first = &area["lineage"][0];
    let names = order.iter().filter(|k| first[**k]["id"] != area["id"]).filter_map(|k| first[*k]["name"].as_str());
    names.collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn areas_of_placeholder() {
        let area = json!({ "id": 2, "name": "Brussels", "placetype": "locality", "geom": { "lat": 50.8, "lon": 4.3 },
            "lineage": [{ "locality": { "id": 2, "name": "Brussels" }, "region": { "id": 1, "name": "Brussels-Capital Region" }, "country": { "id": 0, "name": "Belgium" } }] });
        assert_eq!(super::lineage(&area), "Brussels-Capital Region, Belgium");
        let map = super::areas(&json!([area]));
        assert_eq!(map["features"][0]["properties"]["label"], "Brussels (locality)");
        assert_eq!(map["features"][0]["geometry"]["coordinates"], json!([4.3, 50.8]));
    }
}
