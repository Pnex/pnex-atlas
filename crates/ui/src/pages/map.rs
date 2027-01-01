use dioxus::prelude::*;
use dioxus_i18n::t;
use serde_json::{Value, json};

use crate::{api, ui};

/// MapLibre and its worker import each other by file name: the folder keeps the names.
const MAPLIBRE: Asset = asset!("/assets/maplibre", AssetOptions::folder());
/// `dx` puts no hash in the names of a folder, and a CDN can keep them for hours: a new version must not get the old `map.js`.
/// shortcut: the worker of MapLibre has no version in its URL, add it when an update of MapLibre changes that file.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The map: the Features of `body` and the asked `point`. A click gives its (lat, lon) to `on_pick`. A click on a
/// pale line gives its property `route` to `on_route`.
#[component]
pub fn Map(
    body: Option<Value>,
    point: Option<(f64, f64)>,
    center: (f64, f64),
    class: &'static str,
    on_pick: EventHandler<(f64, f64)>,
    #[props(default)] on_route: EventHandler<usize>,
) -> Element {
    use_hook(move || {
        spawn(async move {
            let mut ev = document::eval(&format!(
                r#"window.__peliasMap = null;
                   const m = await import("{MAPLIBRE}/map.js?v={VERSION}");
                   window.__peliasMap = {{ m, map: m.mount("pelias-map", {}, {}, (lat, lon, route) => dioxus.send([lat, lon, route])) }};
                   await new Promise(() => {{}});"#,
                center.0, center.1
            ));
            while let Ok((lat, lon, route)) = ev.recv::<(f64, f64, Option<usize>)>().await {
                match route {
                    Some(route) => on_route.call(route),
                    None => on_pick.call((lat, lon)),
                }
            }
        });
    });
    use_effect(use_reactive!(|body, point| {
        let (lat, lon) = point.map_or(("null".into(), "null".into()), |(a, o)| (a.to_string(), o.to_string()));
        let body = body.map_or("null".into(), |b| b.to_string());
        // shortcut: retries until the map module is loaded; a failed import (no network) leaves the map empty.
        let _ = document::eval(&format!(
            "const go = () => window.__peliasMap ? window.__peliasMap.m.show(window.__peliasMap.map, {body}, {lat}, {lon}) : setTimeout(go, 100); go();"
        ));
    }));
    rsx! {
        document::Stylesheet { href: "{MAPLIBRE}/maplibre-gl.css?v={VERSION}" }
        div { id: "pelias-map", class: "{class} overflow-hidden {crate::ui::PANEL}" }
    }
}

/// Downloads an image of the map: what the screen shows, or a route with its `lines` (encoded) and its `points` (`[lon, lat]`).
/// Only the Basemap of this server can draw it: without a style, the button is absent.
#[component]
pub fn ImageButton(lines: Vec<String>, points: Vec<[f64; 2]>) -> Element {
    let styles = use_resource(|| async { api::get(&api::origin(), "/basemap/catalog.json").await.is_ok_and(|r| r.body["styles"].get(0).is_some()) });
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    if styles() != Some(true) {
        return rsx! {};
    }
    rsx! {
        button {
            class: "w-full {ui::BTN_SECONDARY}",
            r#type: "button",
            disabled: busy(),
            onclick: move |_| {
                let js = format!(
                    "return await window.__peliasMap.m.image(window.__peliasMap.map, {}, {});",
                    json!(lines), json!(points)
                );
                async move {
                    busy.set(true);
                    let _loading = api::InFlight::start();
                    let found = document::eval(&js).await;
                    error.set(match found {
                        Ok(Value::Null) => None,
                        Ok(e) => Some(e.as_str().unwrap_or("").to_owned()),
                        Err(e) => Some(e.to_string()),
                    });
                    busy.set(false);
                }
            },
            {t!("map-image")}
        }
        if let Some(e) = error() {
            div { class: "mt-2", ui::StateMark { state: ui::State::Alarm, label: t!("compare-error", error: e) } }
        }
    }
}
