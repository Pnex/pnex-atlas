mod about;
mod api_doc;
mod basemap;
mod compare;
mod directions;
mod map;
mod overview;
mod search;
mod suggest;

pub use about::About;
pub use api_doc::ApiDoc;
pub use basemap::Basemap;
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
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'~'
            | b':'
            | b','
            | b'/' => (b as char).to_string(),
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
#[component]
pub fn JsonBlock(body: Value) -> Element {
    let text = serde_json::to_string_pretty(&body).unwrap_or_default();
    rsx! {
        details { class: "mt-4 {crate::ui::PANEL}",
            summary { class: "cursor-pointer px-4 py-3 text-sm font-medium text-ink", {t!("search-json")} }
            pre { class: "max-h-[32rem] overflow-auto border-t border-line px-4 py-3 font-mono text-xs text-ink", "{text}" }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn encodes_query_values() {
        assert_eq!(
            super::enc("whosonfirst:locality:1,a b&c"),
            "whosonfirst:locality:1,a%20b%26c"
        );
    }
}
