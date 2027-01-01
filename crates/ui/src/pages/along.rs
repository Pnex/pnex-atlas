//! The Places along the selected route, with the time that each one adds (`/pelias/v1/along`).

use dioxus::prelude::*;
use dioxus_i18n::t;
use serde_json::{Value, json};

use super::directions::duration;
use crate::{api, ui};

/// The categories with the OSM tags, and with the categories of Pelias for an Artifact that has no tags.
const TAGS: [(&str, &str); 6] = [
    ("amenity:fuel", "along-fuel"),
    ("amenity:charging_station", "along-charging"),
    ("amenity:restaurant,amenity:fast_food", "along-food"),
    ("shop:supermarket", "along-supermarket"),
    ("tourism:hotel", "along-hotel"),
    ("amenity:pharmacy", "along-pharmacy"),
];
const PELIAS: [(&str, &str); 4] = [("food", "along-food"), ("retail", "along-shops"), ("accommodation", "along-hotel"), ("health", "along-health")];

async fn ask(shape: &str, mode: &str, categories: &str) -> Result<Value, String> {
    let request = json!({ "encoded_polyline": shape, "costing": mode, "categories": categories, "size": 20 });
    let mut r = api::post(&api::origin(), "/pelias/v1/along", request.to_string()).await?;
    // The server keeps what it read before its time limit, so the next try goes further.
    for _ in 0..3 {
        if r.status != 503 {
            break;
        }
        r = api::post(&api::origin(), "/pelias/v1/along", request.to_string()).await?;
    }
    match r.body["geocoding"]["errors"][0].as_str().or(r.body["error"].as_str()) {
        Some(_) if r.status == 503 => Err(t!("directions-busy").to_string()),
        Some(e) => Err(e.to_owned()),
        None => Ok(r.body),
    }
}

/// `None`: this server has no `/v1/along`. `Some(false)`: its data has no OSM tag. The line has some metres, thus the
/// answer is fast.
async fn has_tags() -> Option<bool> {
    let body = ask("_kbvvA_ilcLSS", "auto", TAGS[0].0).await.ok()?;
    let warnings = body["geocoding"]["warnings"].as_array();
    Some(!warnings.is_some_and(|w| w.iter().filter_map(Value::as_str).any(|w| w.contains("OSM tag"))))
}

/// `found` gets the Features, for the map. `on_add` gets the one that becomes a stop.
#[component]
pub fn Along(shape: String, mode: &'static str, found: Signal<Vec<Value>>, can_add: bool, on_add: EventHandler<Value>) -> Element {
    let mut found = found;
    let tags = use_resource(has_tags);
    let mut chosen = use_signal(|| None::<&'static str>);
    let mut state = use_signal(|| None::<Result<(), String>>);
    let mut asked = use_signal(|| 0u32);
    // Another route: the Places of the old one go out.
    use_effect(use_reactive!(|shape, mode| {
        let _ = (shape, mode);
        *asked.write_unchecked() += 1;
        chosen.set(None);
        state.set(None);
        found.set(Vec::new());
    }));
    use_drop(move || found.set(Vec::new()));
    let categories = match tags() {
        Some(Some(true)) => &TAGS[..],
        Some(Some(false)) => &PELIAS[..],
        _ => return rsx! {},
    };
    rsx! {
        section { class: "border-b border-line py-4",
            h2 { class: "mb-2 px-4 text-sm font-medium text-ink", {t!("along-title")} }
            div { class: "flex flex-wrap gap-1.5 px-4",
                for (value , key) in categories.iter().copied() {
                    button {
                        key: "{value}",
                        class: if chosen() == Some(value) { "rounded-full bg-signal-soft px-3 py-1 text-xs font-medium text-signal focus-visible:outline-2 focus-visible:outline-signal" } else { "rounded-full border border-line-strong px-3 py-1 text-xs font-medium text-slate hover:text-ink focus-visible:outline-2 focus-visible:outline-signal" },
                        r#type: "button",
                        aria_pressed: if chosen() == Some(value) { "true" } else { "false" },
                        onclick: {
                            let shape = shape.clone();
                            move |_| {
                                asked += 1;
                                let n = asked();
                                found.set(Vec::new());
                                state.set(None);
                                if chosen() == Some(value) {
                                    chosen.set(None);
                                    return;
                                }
                                chosen.set(Some(value));
                                let shape = shape.clone();
                                spawn(async move {
                                    let answer = ask(&shape, mode, value).await;
                                    if asked() == n {
                                        state.set(Some(answer.map(|b| found.set(b["features"].as_array().cloned().unwrap_or_default()))));
                                    }
                                });
                            }
                        },
                        {t!(key)}
                    }
                }
            }
            div { role: "status",
                match state() {
                    None if chosen().is_some() => rsx! { p { class: "px-4 pt-3 text-sm text-slate", {t!("along-loading")} } },
                    None => rsx! {},
                    Some(Err(e)) => rsx! {
                        div { class: "px-4 pt-3", ui::StateMark { state: ui::State::Alarm, label: t!("compare-error", error: e) } }
                    },
                    Some(Ok(())) if found().is_empty() => rsx! { p { class: "px-4 pt-3 text-sm text-slate", {t!("along-empty")} } },
                    Some(Ok(())) => rsx! {},
                }
            }
            if !found().is_empty() {
                ul { class: "mt-3 max-h-72 divide-y divide-line overflow-y-auto border-t border-line",
                    for (i , f) in found().iter().enumerate() {
                        li { key: "{i}", class: "flex items-start gap-3 px-4 py-2 text-sm text-ink",
                            span { class: "min-w-0 flex-1",
                                span { class: "block font-medium", {f["properties"]["name"].as_str().unwrap_or("")} }
                                span { class: "block text-xs text-slate",
                                    {t!("along-from-start", km: format!("{:.1}", f["properties"]["distance_from_start"].as_f64().unwrap_or(0.0)))}
                                }
                            }
                            span { class: "shrink-0 font-medium", {detour(f)} }
                            if can_add {
                                button {
                                    class: "shrink-0 {ui::BTN_GHOST}",
                                    r#type: "button",
                                    aria_label: t!("along-add", name: f["properties"]["name"].as_str().unwrap_or("")),
                                    title: t!("along-add", name: f["properties"]["name"].as_str().unwrap_or("")),
                                    onclick: {
                                        let f = f.clone();
                                        move |_| on_add.call(f.clone())
                                    },
                                    "+"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// `+ 3 min`.
fn detour(f: &Value) -> String {
    format!("+ {}", duration(f["properties"]["detour_time"].as_f64().unwrap_or(0.0)))
}

/// The Places as points of the map, with their detour in the label.
pub(super) fn points(found: &[Value]) -> impl Iterator<Item = Value> {
    found.iter().map(|f| {
        let label = format!("{} ({})", f["properties"]["name"].as_str().unwrap_or(""), detour(f));
        json!({ "type": "Feature", "geometry": f["geometry"], "properties": { "label": label } })
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn a_place_on_the_map() {
        let f = json!({ "geometry": { "type": "Point", "coordinates": [6.1, 49.6] }, "properties": { "name": "Total", "detour_time": 130 } });
        assert_eq!(super::points(&[f]).next().unwrap()["properties"]["label"], "Total (+ 2 min)");
    }
}
