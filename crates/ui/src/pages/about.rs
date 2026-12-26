use dioxus::prelude::*;
use dioxus_i18n::t;

use super::PageHeader;
use crate::app::{REPOSITORY, VERSION};
use crate::ui;

/// What PNeX Atlas is, what it does not do, and where its data comes from.
#[component]
pub fn About() -> Element {
    rsx! {
        PageHeader { title: t!("about-title") }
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
            for (href , key) in [("https://pnex.io", "about-link-pnex"), (REPOSITORY, "about-link-code"), ("/attribution", "about-link-data")] {
                a { key: "{key}", class: ui::BTN_SECONDARY, href, target: "_blank", rel: "noopener", {t!(key)} }
            }
            ui::LabelTag { name: t!("api-version"), value: VERSION.to_string() }
        }
    }
}
