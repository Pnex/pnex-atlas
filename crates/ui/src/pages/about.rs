use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::app::{Brand, REPOSITORY, Services, VERSION};
use crate::ui;

/// What PNeX Atlas is, what it does not do, and where its data comes from.
#[component]
pub fn About() -> Element {
    // Each Service has the credits of its own data.
    let credits = use_context::<Services>().get().map(|a| {
        [(a.geocoder, "Geocoder", "/pelias"), (a.router, "Router", "/valhalla"), (a.basemap, "Basemap", "/basemap"), (a.transit, "Transit", "/motis")]
    });
    rsx! {
        h1 { class: "mb-6 flex flex-wrap items-center gap-x-3 gap-y-2 text-2xl font-semibold text-ink",
            {t!("about-title")}
            Brand {}
            ui::LabelTag { name: t!("api-version"), value: VERSION.to_string() }
        }
        div { class: "max-w-3xl divide-y divide-line {ui::PANEL}",
            for (title , text) in [
                ("about-what", "about-what-text"),
                ("about-alone", "about-alone-text"),
                ("about-does", "about-does-text"),
                ("about-not", "about-not-text"),
                ("about-beta", "about-beta-text"),
                ("about-data", "about-data-text"),
            ] {
                section { key: "{title}", class: "px-4 py-3",
                    h2 { class: "text-sm font-semibold text-ink", {t!(title)} }
                    p { class: "mt-1 text-sm text-slate", {t!(text)} }
                }
            }
        }
        div { class: "mt-4 flex flex-wrap items-center gap-2",
            for (href , key) in [("https://pnex.io", "about-link-pnex"), (REPOSITORY, "about-link-code")] {
                a { key: "{key}", class: ui::BTN_SECONDARY, href, target: "_blank", rel: "noopener", {t!(key)} }
            }
            for (_ , name , prefix) in credits.into_iter().flatten().filter(|c| c.0) {
                a { key: "{name}", class: ui::BTN_SECONDARY, href: "{prefix}/attribution", target: "_blank", rel: "noopener", {t!("about-link-data")} ": {name}" }
            }
        }
    }
}
