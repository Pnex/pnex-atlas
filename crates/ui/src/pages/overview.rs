use dioxus::prelude::*;
use dioxus_i18n::t;

use super::PageHeader;
use crate::app::{Route, Services};
use crate::ui;

/// The state of the Services and the tools of the dashboard.
#[component]
pub fn Overview() -> Element {
    let services = use_context::<Services>().get();
    let geocoder = services.is_some_and(|s| s.geocoder);
    let router = services.is_some_and(|s| s.router);
    rsx! {
        PageHeader { title: t!("overview-title") }
        p { class: "mb-6 max-w-2xl text-sm text-slate", {t!("overview-intro")} }
        div { class: "mb-6 divide-y divide-line {ui::PANEL}",
            for (name , on) in [(t!("overview-geocoder"), geocoder), (t!("overview-router"), router), (t!("overview-basemap"), services.is_some_and(|s| s.basemap)), (t!("overview-transit"), services.is_some_and(|s| s.transit))] {
                div { key: "{name}", class: "flex items-center justify-between px-4 py-3",
                    span { class: "text-sm font-medium text-ink", "{name}" }
                    match services {
                        None => rsx! { ui::StateMark { state: ui::State::Idle, label: "…" } },
                        Some(_) if on => rsx! { ui::StateMark { state: ui::State::Ok, label: t!("overview-on") } },
                        Some(_) => rsx! { ui::StateMark { state: ui::State::Never, label: t!("overview-off") } },
                    }
                }
            }
        }
        h2 { class: "mb-3 text-lg font-semibold text-ink", {t!("overview-tools")} }
        div { class: "divide-y divide-line {ui::PANEL}",
            if geocoder {
                Tool { to: Route::Search {}, title: t!("nav-search"), text: t!("overview-tool-search"), replaces: "pelias/leaflet-plugin" }
                Tool { to: Route::Batch {}, title: t!("nav-batch"), text: t!("overview-tool-batch"), replaces: "addok-csv" }
                Tool { to: Route::Compare {}, title: t!("nav-compare"), text: t!("overview-tool-compare"), replaces: "pelias/compare" }
            }
            if services.is_some_and(|s| s.basemap) {
                Tool { to: Route::Basemap {}, title: t!("nav-basemap"), text: t!("overview-tool-basemap"), replaces: "maplibre/martin" }
            }
            if router {
                Tool { to: Route::Directions {}, title: t!("nav-directions"), text: t!("overview-tool-directions"), replaces: "valhalla/web-app" }
                Tool { to: Route::Analysis {}, title: t!("nav-analysis"), text: t!("overview-tool-analysis"), replaces: "valhalla/web-app" }
            }
            Tool { to: Route::ApiDoc {}, title: t!("nav-api"), text: t!("overview-tool-api"), replaces: "pelias/api /v1" }
        }
        p { class: "mt-4 text-sm text-slate", {t!("overview-coming")} }
    }
}

#[component]
fn Tool(to: Route, title: String, text: String, replaces: &'static str) -> Element {
    rsx! {
        Link { to, class: "flex flex-col gap-1 px-4 py-3 hover:bg-gray-50 sm:flex-row sm:items-center sm:justify-between",
            div {
                div { class: "text-sm font-medium text-signal", "{title}" }
                div { class: "text-sm text-slate", "{text}" }
            }
            ui::LabelTag { name: t!("overview-replaces"), value: replaces.to_string() }
        }
    }
}
