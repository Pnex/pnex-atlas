use dioxus::prelude::*;
use dioxus_i18n::t;
use serde_json::{Value, json};

use super::map::Map;
use super::{JsonBlock, PageHeader, enc};
use crate::app::Services;
use crate::{api, i18n, ui};

const COSTINGS: [(&str, &str); 4] = [
    ("auto", "directions-car"),
    ("bicycle", "directions-bike"),
    ("pedestrian", "directions-walk"),
    ("truck", "directions-truck"),
];

/// A route from the Router. The Geocoder finds the two addresses, if it is on.
#[component]
pub fn Directions() -> Element {
    let geocoder = use_context::<Services>().get().is_some_and(|s| s.geocoder);
    let mut from = use_signal(String::new);
    let mut to = use_signal(String::new);
    let mut costing = use_signal(|| "auto".to_string());
    let mut result = use_signal(|| None::<Result<Value, String>>);
    let mut busy = use_signal(|| false);

    let send = move || {
        spawn(async move {
            busy.set(true);
            result.set(Some(route(&from(), &to(), &costing(), geocoder).await));
            busy.set(false);
        });
    };
    let trip = result().and_then(|r| r.ok());
    rsx! {
        PageHeader { title: t!("directions-title") }
        form {
            class: "mb-6 p-4 {ui::PANEL}",
            onsubmit: move |e| {
                e.prevent_default();
                send();
            },
            div { class: "grid gap-4 sm:grid-cols-3",
                Address { id: "directions-from", label: t!("directions-from"), value: from, geocoder }
                Address { id: "directions-to", label: t!("directions-to"), value: to, geocoder }
                label { class: "block",
                    span { class: ui::FIELD_LABEL, {t!("directions-mode")} }
                    select {
                        class: ui::INPUT,
                        value: "{costing}",
                        onchange: move |e| costing.set(e.value()),
                        for (value , key) in COSTINGS {
                            option { key: "{value}", value, {t!(key)} }
                        }
                    }
                }
            }
            p { class: ui::FIELD_HELP,
                if geocoder { {t!("directions-help")} } else { {t!("directions-help-points")} }
            }
            div { class: "mt-4",
                button {
                    class: ui::BTN_PRIMARY,
                    r#type: "submit",
                    disabled: busy() || from().trim().is_empty() || to().trim().is_empty(),
                    {t!("directions-send")}
                }
            }
        }
        Map {
            body: trip.as_ref().map(features),
            point: None,
            center: (50.8466, 4.3528),
            on_pick: move |(lat, lon): (f64, f64)| {
                let point = format!("{lat:.6}, {lon:.6}");
                if from().is_empty() || !to().is_empty() {
                    from.set(point);
                    to.set(String::new());
                    result.set(None);
                } else {
                    to.set(point);
                    send();
                }
            },
        }
        match result() {
            None => rsx! {},
            Some(Err(e)) => rsx! {
                ui::StateMark { state: ui::State::Alarm, label: t!("compare-error", error: e) }
            },
            Some(Ok(body)) => rsx! {
                Steps { body: body.clone() }
                JsonBlock { body }
            },
        }
    }
}

/// An address with the suggestions of `/v1/autocomplete`.
#[component]
fn Address(id: String, label: String, value: Signal<String>, geocoder: bool) -> Element {
    let mut value = value;
    let mut labels = use_signal(Vec::<String>::new);
    let suggest = move |text: String| async move {
        if !geocoder || text.trim().chars().count() < 3 || point(&text).is_some() {
            return labels.set(Vec::new());
        }
        let Ok(r) = api::get(
            &api::origin(),
            &format!("/pelias/v1/autocomplete?size=6&text={}", enc(&text)),
        )
        .await
        else {
            return;
        };
        // An old response must not replace the suggestions of the current text.
        if value() == text {
            let found = r.body["features"].as_array().into_iter().flatten();
            labels.set(
                found
                    .filter_map(|f| f["properties"]["label"].as_str().map(str::to_owned))
                    .collect(),
            );
        }
    };
    rsx! {
        label { class: "block",
            span { class: ui::FIELD_LABEL, "{label}" }
            input {
                class: ui::INPUT,
                value: "{value}",
                list: "{id}",
                autocomplete: "off",
                oninput: move |e| {
                    value.set(e.value());
                    spawn(suggest(e.value()));
                },
            }
            datalist { id: "{id}",
                for l in labels() {
                    option { key: "{l}", value: "{l}" }
                }
            }
        }
    }
}

/// The distance, the time and the instructions.
#[component]
fn Steps(body: Value) -> Element {
    let summary = &body["trip"]["summary"];
    let (km, time) = (
        summary["length"].as_f64().unwrap_or(0.0),
        summary["time"].as_f64().unwrap_or(0.0),
    );
    let maneuvers: Vec<Value> = legs(&body)
        .flat_map(|l| l["maneuvers"].as_array().cloned().unwrap_or_default())
        .collect();
    rsx! {
        p { class: "mb-3 text-lg font-semibold text-ink", "{km:.1} km, {duration(time)}" }
        ol { class: "divide-y divide-line {ui::PANEL}",
            for (i , m) in maneuvers.iter().enumerate() {
                li { key: "{i}", class: "flex justify-between gap-4 px-4 py-2 text-sm text-ink",
                    span { {m["instruction"].as_str().unwrap_or("")} }
                    if let Some(km) = m["length"].as_f64().filter(|km| *km > 0.0) {
                        span { class: "shrink-0 text-slate", "{km:.1} km" }
                    }
                }
            }
        }
    }
}

/// `50.85, 4.35`.
fn point(text: &str) -> Option<(f64, f64)> {
    let (lat, lon) = text.split_once(',')?;
    let (lat, lon) = (lat.trim().parse().ok()?, lon.trim().parse().ok()?);
    ((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon)).then_some((lat, lon))
}

async fn locate(text: &str, geocoder: bool) -> Result<Value, String> {
    if let Some((lat, lon)) = point(text) {
        return Ok(json!({ "lat": lat, "lon": lon }));
    }
    let none = || t!("directions-not-found", text: text).to_string();
    if !geocoder {
        return Err(none());
    }
    let r = api::get(
        &api::origin(),
        &format!("/pelias/v1/search?size=1&text={}", enc(text.trim())),
    )
    .await?;
    let at = &r.body["features"][0]["geometry"]["coordinates"];
    match (at[0].as_f64(), at[1].as_f64()) {
        (Some(lon), Some(lat)) => Ok(json!({ "lat": lat, "lon": lon })),
        _ => Err(none()),
    }
}

async fn route(from: &str, to: &str, costing: &str, geocoder: bool) -> Result<Value, String> {
    let locations = [locate(from, geocoder).await?, locate(to, geocoder).await?];
    let request = json!({ "locations": locations, "costing": costing, "units": "kilometers", "language": i18n::current() });
    let r = api::get(
        &api::origin(),
        &format!("/valhalla/route?json={}", enc(&request.to_string())),
    )
    .await?;
    match r.body["error"].as_str() {
        Some(e) => Err(e.to_owned()),
        None => Ok(r.body),
    }
}

fn legs(body: &Value) -> impl Iterator<Item = &Value> {
    body["trip"]["legs"].as_array().into_iter().flatten()
}

/// The lines of the route and its two ends, for the map.
fn features(body: &Value) -> Value {
    let lines =
        legs(body).map(|l| json!({ "type": "Feature", "geometry": { "type": "LineString", "coordinates": decode(l["shape"].as_str().unwrap_or("")) }, "properties": {} }));
    let ends = body["trip"]["locations"].as_array().into_iter().flatten();
    let ends = ends.map(|p| json!({ "type": "Feature", "geometry": { "type": "Point", "coordinates": [p["lon"], p["lat"]] }, "properties": {} }));
    json!({ "features": lines.chain(ends).collect::<Vec<_>>() })
}

/// The points `[lon, lat]` of an encoded polyline of Valhalla (6 decimals).
fn decode(shape: &str) -> Vec<[f64; 2]> {
    let mut bytes = shape.bytes();
    let mut next = || {
        let (mut value, mut shift) = (0i64, 0);
        loop {
            let b = i64::from(bytes.next()?) - 63;
            value |= (b & 31) << shift;
            shift += 5;
            if b < 32 {
                return Some(if value & 1 == 1 {
                    !(value >> 1)
                } else {
                    value >> 1
                });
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

fn duration(seconds: f64) -> String {
    let minutes = (seconds / 60.0).round() as u64;
    if minutes < 60 {
        format!("{minutes} min")
    } else {
        format!("{} h {:02}", minutes / 60, minutes % 60)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn point_or_address() {
        assert_eq!(super::point("50.85, 4.35"), Some((50.85, 4.35)));
        assert_eq!(super::point("12, rue de la Loi"), None);
        assert_eq!(super::point("95, 4"), None);
    }

    #[test]
    fn polyline() {
        let line = [
            [4.36638, 50.846121],
            [4.366372, 50.846107],
            [4.366361, 50.846086],
        ];
        assert_eq!(super::decode("qyk~_BwaoiGZNh@T"), line);
    }

    #[test]
    fn duration_in_minutes_then_hours() {
        assert_eq!(super::duration(29.0), "0 min");
        assert_eq!(super::duration(3_599.0), "1 h 00");
        assert_eq!(super::duration(7_500.0), "2 h 05");
    }
}
