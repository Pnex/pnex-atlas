use dioxus::prelude::*;
use dioxus_i18n::t;
use serde_json::Value;

use super::map::{ImageButton, Map};
use crate::{api, ui};

/// The Basemap on a large map, and the URLs that a client of MapLibre needs.
#[component]
pub fn Basemap() -> Element {
    let catalog = use_resource(|| async { api::get(&api::origin(), "/basemap/catalog.json").await });
    let origin = api::origin();
    let (styles, relief, pmtiles) = match catalog() {
        Some(Ok(r)) => (names(&r.body, "styles"), r.body["relief"] == true, names(&r.body, "pmtiles")),
        _ => Default::default(),
    };
    let mut chosen = use_signal(|| None::<String>);
    // The images come from the map in the page: they wait for its module and for the list of the styles.
    let images = use_resource(move || async move {
        let names = match catalog() {
            Some(Ok(r)) => names(&r.body, "styles"),
            _ => return Value::Null,
        };
        // The images take some seconds: the loading mark of the header shows meanwhile.
        let _busy = api::InFlight::start();
        let js = format!(
            "while (!window.__peliasMap) await new Promise((r) => setTimeout(r, 100));
             return await window.__peliasMap.m.thumbnails(window.__peliasMap.map, {});",
            serde_json::to_string(&names).unwrap_or_default()
        );
        document::eval(&js).await.unwrap_or_default()
    });
    let first = chosen().or_else(|| images().and_then(|i| i["current"].as_str().map(String::from))).or_else(|| styles.first().cloned());
    let files = [("basemap-tiles", "tiles.json", true), ("basemap-relief", "relief.json", relief), ("basemap-catalog", "catalog.json", true)];
    let link = "block break-all font-mono text-xs text-signal hover:underline";
    rsx! {
        h1 { class: "sr-only", {t!("basemap-title")} }
        div { class: "grid gap-4 lg:h-[calc(100vh-2rem)] lg:grid-cols-[23rem_minmax(0,1fr)]",
            div { class: "min-h-0 space-y-4 overflow-y-auto p-4 {ui::PANEL}",
                p { class: "text-sm text-slate", {t!("basemap-intro")} }
                if catalog().is_some_and(|c| c.is_ok_and(|r| r.status == 503)) {
                    ui::StateMark { state: ui::State::Alarm, label: t!("directions-busy") }
                }
                if let Some(Err(e)) = catalog() {
                    ui::StateMark { state: ui::State::Alarm, label: t!("compare-error", error: e) }
                }
                if !styles.is_empty() {
                    div {
                        h2 { class: ui::FIELD_LABEL, {t!("basemap-styles")} }
                        div { class: "grid grid-cols-2 gap-2", role: "radiogroup", aria_label: t!("basemap-styles"),
                            for style in styles {
                                button {
                                    key: "{style}",
                                    class: if first.as_deref() == Some(style.as_str()) { "overflow-hidden rounded-md border-2 border-signal text-left focus-visible:outline-2 focus-visible:outline-signal" } else { "overflow-hidden rounded-md border-2 border-line text-left hover:border-line-strong focus-visible:outline-2 focus-visible:outline-signal" },
                                    r#type: "button",
                                    role: "radio",
                                    aria_checked: if first.as_deref() == Some(style.as_str()) { "true" } else { "false" },
                                    onclick: {
                                        let style = style.clone();
                                        move |_| {
                                            let _ = document::eval(&format!("window.__peliasMap && window.__peliasMap.m.choose(window.__peliasMap.map, {:?});", style));
                                            chosen.set(Some(style.clone()));
                                        }
                                    },
                                    match images().as_ref().and_then(|i| i["images"][style.as_str()].as_str().map(String::from)) {
                                        Some(src) => rsx! { img { class: "block aspect-video w-full object-cover", src, alt: "" } },
                                        None => rsx! { div { class: "aspect-video w-full animate-pulse bg-gray-100 motion-reduce:animate-none" } },
                                    }
                                    span { class: "block px-2 py-1 text-xs font-medium text-ink", "{style}" }
                                }
                            }
                        }
                        if let Some(style) = first.as_ref() {
                            a { class: "mt-2 {link}", href: "/basemap/styles/{style}.json", target: "_blank", "{origin}/basemap/styles/{style}.json" }
                        }
                    }
                }
                if let Some(style) = first.as_ref() {
                    div {
                        h2 { class: ui::FIELD_LABEL, {t!("basemap-example")} }
                        pre { class: "overflow-x-auto rounded-md border border-line bg-gray-50 p-3 font-mono text-xs text-ink",
                            "new maplibregl.Map({{\n  container: 'map',\n  style: '{origin}/basemap/styles/{style}.json',\n}});"
                        }
                    }
                }
                ImageButton { lines: Vec::new(), points: Vec::new() }
                if !pmtiles.is_empty() {
                    div {
                        h2 { class: ui::FIELD_LABEL, {t!("basemap-pmtiles")} }
                        for name in pmtiles {
                            code { key: "{name}", class: "block select-all break-all font-mono text-xs text-ink", "{origin}/basemap/pmtiles/{name}.pmtiles" }
                        }
                        p { class: "mt-1 text-xs text-slate", {t!("basemap-pmtiles-text")} }
                    }
                }
                for (key , file , _) in files.into_iter().filter(|f| f.2) {
                    div { key: "{key}",
                        h2 { class: ui::FIELD_LABEL, {t!(key)} }
                        a { class: link, href: "/basemap/{file}", target: "_blank", "{origin}/basemap/{file}" }
                    }
                }
            }
            Map { body: None, point: None, center: (50.8466, 4.3528), class: "h-[28rem] lg:h-full", on_pick: |_| {} }
        }
    }
}

fn names(catalog: &Value, list: &str) -> Vec<String> {
    catalog[list].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(String::from)).collect()
}
