mod about;
mod along;
mod analysis;
mod api_doc;
mod basemap;
mod batch;
mod compare;
mod directions;
mod map;
mod overview;
mod profile;
mod search;
mod suggest;
mod transit;
mod truck;

pub use about::About;
pub use analysis::Analysis;
pub use api_doc::ApiDoc;
pub use basemap::Basemap;
pub use batch::Batch;
pub use compare::Compare;
pub use directions::Directions;
pub use overview::Overview;
pub use search::Search;

use dioxus::prelude::*;
use dioxus_i18n::t;
use serde_json::Value;

/// Percent-encoding of a query value. `:` and `,` stay, as the Pelias gids and lists use them.
pub fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b':' | b',' | b'/' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The page title, as the header of the PNeX lists.
#[component]
pub fn PageHeader(title: String) -> Element {
    rsx! {
        h1 { class: "mb-6 text-2xl font-semibold text-ink", "{title}" }
    }
}

/// The Features of a Pelias response as a table.
#[component]
pub fn FeatureTable(body: Value) -> Element {
    let features = body["features"].as_array().cloned().unwrap_or_default();
    if features.is_empty() {
        return rsx! {
            div { class: "rounded-lg border border-dashed border-line-strong p-6 text-sm text-slate", {t!("search-empty")} }
        };
    }
    let cell = "px-3 py-2 text-sm text-ink";
    rsx! {
        div { class: "overflow-x-auto {crate::ui::PANEL}",
            table { class: "min-w-full divide-y divide-line",
                thead { class: "bg-gray-50",
                    tr {
                        for key in ["col-label", "col-layer", "col-source", "col-distance", "col-confidence", "col-gid"] {
                            th { key: "{key}", class: "px-3 py-2 text-left text-xs font-medium text-slate", {t!(key)} }
                        }
                    }
                }
                tbody { class: "divide-y divide-line",
                    for (i , f) in features.iter().enumerate() {
                        tr { key: "{i}",
                            td { class: "min-w-48 {cell}", {f["properties"]["label"].as_str().unwrap_or("")} }
                            td { class: cell, {f["properties"]["layer"].as_str().unwrap_or("")} }
                            td { class: cell, {f["properties"]["source"].as_str().unwrap_or("")} }
                            td { class: cell, {f["properties"]["distance"].as_f64().map(|d| d.to_string()).unwrap_or_default()} }
                            td { class: cell, {f["properties"]["confidence"].as_f64().map(|d| d.to_string()).unwrap_or_default()} }
                            td { class: "px-3 py-2 font-mono text-xs text-slate", {f["properties"]["gid"].as_str().unwrap_or("")} }
                        }
                    }
                }
            }
        }
    }
}

/// The JSON of a response, folded.
/// The layout of the map Tools, from the Directions Tool: the form and the results in `panel` on the left, the map on
/// the right. A switch on the map shows the JSON of the response in its place.
#[component]
pub fn ToolLayout(title: String, panel: Element, map: Element, json: Option<Value>) -> Element {
    let mut show_json = use_signal(|| false);
    let seg = |on: bool| {
        if on { "rounded px-3 py-1 text-xs font-semibold bg-ink text-white" } else { "rounded px-3 py-1 text-xs font-medium text-slate hover:text-ink" }
    };
    rsx! {
        h1 { class: "sr-only", "{title}" }
        div { class: "grid gap-4 lg:h-[calc(100vh-2rem)] lg:grid-cols-[23rem_minmax(0,1fr)]",
            div { class: "flex min-h-0 flex-col {crate::ui::PANEL}", {panel} }
            div { class: "relative h-[28rem] lg:h-full",
                // Hidden under the JSON, not removed: the map keeps its view and its style.
                {map}
                if show_json() {
                    pre { class: "absolute inset-0 z-[5] overflow-auto px-4 pt-14 pb-4 font-mono text-xs text-ink {crate::ui::PANEL}",
                        {json.as_ref().map(|b| serde_json::to_string_pretty(b).unwrap_or_default()).unwrap_or_else(|| t!("tool-no-json").to_string())}
                    }
                }
                div { class: "absolute top-3 left-3 z-10 flex gap-0.5 rounded-md border border-line bg-surface p-0.5 shadow-md", role: "tablist",
                    for (on , key) in [(false, "tool-map"), (true, "tool-json")] {
                        button {
                            key: "{key}",
                            class: seg(show_json() == on),
                            role: "tab",
                            aria_selected: show_json() == on,
                            onclick: move |_| show_json.set(on),
                            {t!(key)}
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn encodes_query_values() {
        assert_eq!(super::enc("whosonfirst:locality:1,a b&c"), "whosonfirst:locality:1,a%20b%26c");
    }
}
