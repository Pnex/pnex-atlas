use dioxus::prelude::*;
use dioxus_i18n::t;
use serde_json::Value;

use super::map::Map;
use crate::{api, ui};

/// The Basemap on a large map, and the URLs that a client of MapLibre needs.
#[component]
pub fn Basemap() -> Element {
    let catalog =
        use_resource(|| async { api::get(&api::origin(), "/basemap/catalog.json").await });
    let origin = api::origin();
    let (styles, relief) = match catalog() {
        Some(Ok(r)) => (names(&r.body), r.body["relief"] == true),
        _ => Default::default(),
    };
    let first = styles
        .iter()
        .find(|s| s.starts_with("light"))
        .or(styles.first())
        .cloned();
    let files = [
        ("basemap-tiles", "tiles.json", true),
        ("basemap-relief", "relief.json", relief),
        ("basemap-catalog", "catalog.json", true),
    ];
    let link = "block break-all font-mono text-xs text-signal hover:underline";
    rsx! {
        h1 { class: "sr-only", {t!("basemap-title")} }
        div { class: "grid gap-4 lg:h-[calc(100vh-2rem)] lg:grid-cols-[23rem_minmax(0,1fr)]",
            div { class: "min-h-0 space-y-4 overflow-y-auto p-4 {ui::PANEL}",
                p { class: "text-sm text-slate", {t!("basemap-intro")} }
                if let Some(Err(e)) = catalog() {
                    ui::StateMark { state: ui::State::Alarm, label: t!("compare-error", error: e) }
                }
                if let Some(style) = first {
                    div {
                        h2 { class: ui::FIELD_LABEL, {t!("basemap-example")} }
                        pre { class: "overflow-x-auto rounded-md border border-line bg-gray-50 p-3 font-mono text-xs text-ink",
                            "new maplibregl.Map({{\n  container: 'map',\n  style: '{origin}/basemap/styles/{style}.json',\n}});"
                        }
                    }
                }
                div {
                    h2 { class: ui::FIELD_LABEL, {t!("basemap-styles")} }
                    for style in styles {
                        a { key: "{style}", class: link, href: "/basemap/styles/{style}.json", target: "_blank", "{origin}/basemap/styles/{style}.json" }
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

fn names(catalog: &Value) -> Vec<String> {
    catalog["styles"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(String::from))
        .collect()
}
