use dioxus::prelude::*;
use dioxus_i18n::t;
use serde_json::Value;

use super::map::Map;
use super::suggest::Suggest;
use super::{FeatureTable, JsonBlock, PageHeader, enc};
use crate::{api, ui};

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Text,
    Reverse,
    Place,
}

const MODES: [(Mode, &str); 3] = [
    (Mode::Text, "search-text"),
    (Mode::Reverse, "search-reverse"),
    (Mode::Place, "search-place"),
];

/// A request to `/v1/search`, `/v1/reverse` or `/v1/place` and its result: the role of the Pelias demo pages.
#[component]
pub fn Search() -> Element {
    let mut mode = use_signal(|| Mode::Text);
    let text = use_signal(String::new);
    let ids = use_signal(|| "whosonfirst:locality:101748101".to_string());
    let mut lat = use_signal(|| "50.8466".to_string());
    let mut lon = use_signal(|| "4.3528".to_string());
    let size = use_signal(|| "10".to_string());
    let layers = use_signal(String::new);
    let mut result = use_signal(|| None::<Result<api::Response, String>>);
    let mut busy = use_signal(|| false);

    // The number of the last request: an old response must not replace a new one.
    let mut asked = use_signal(|| 0u32);
    let mut request = move |path: String| {
        asked += 1;
        let n = asked();
        busy.set(true);
        spawn(async move {
            let response = api::get(&api::origin(), &path).await;
            if asked() == n {
                result.set(Some(response));
                busy.set(false);
            }
        });
    };
    let mut send = move || {
        let path = match mode() {
            Mode::Text => format!("/v1/search?text={}", enc(text().trim())),
            Mode::Reverse => {
                let mut p = format!(
                    "/v1/reverse?point.lat={}&point.lon={}&size={}",
                    enc(&lat()),
                    enc(&lon()),
                    enc(&size())
                );
                if !layers().trim().is_empty() {
                    p += &format!("&layers={}", enc(layers().trim()));
                }
                p
            }
            Mode::Place => format!("/v1/place?ids={}", enc(ids().trim())),
        };
        request(path);
    };

    rsx! {
        PageHeader { title: t!("search-title") }
        div { class: "mb-4 {ui::TAB_BAR}", role: "tablist",
            for (m , key) in MODES {
                button {
                    key: "{key}",
                    class: if mode() == m { ui::TAB_ACTIVE } else { ui::TAB },
                    role: "tab",
                    aria_selected: mode() == m,
                    onclick: move |_| mode.set(m),
                    {t!(key)}
                }
            }
        }
        form {
            class: "mb-6 p-4 {ui::PANEL}",
            onsubmit: move |e| {
                e.prevent_default();
                send();
            },
            if mode() == Mode::Text {
                Suggest {
                    id: "search-text",
                    label: t!("search-text-label"),
                    value: text,
                    on: true,
                    on_pick: move |f: Value| request(format!("/v1/place?ids={}", enc(f["properties"]["gid"].as_str().unwrap_or("")))),
                }
            } else if mode() == Mode::Reverse {
                div { class: "grid gap-4 sm:grid-cols-4",
                    Field { label: t!("search-lat"), value: lat }
                    Field { label: t!("search-lon"), value: lon }
                    Field { label: t!("search-size"), value: size }
                    Field { label: t!("search-layers"), value: layers }
                }
                p { class: ui::FIELD_HELP, {t!("search-layers-help")} }
            } else {
                Field { label: t!("search-ids"), value: ids }
            }
            div { class: "mt-4",
                button { class: ui::BTN_PRIMARY, r#type: "submit", disabled: busy(), {t!("search-send")} }
            }
        }
        Map {
            class: "mb-6 h-96",
            body: result().and_then(|r| r.ok()).map(|r| r.body),
            point: if mode() == Mode::Reverse { lat().parse().ok().zip(lon().parse().ok()) } else { None },
            center: (50.8466, 4.3528),
            on_pick: move |(a, o): (f64, f64)| {
                lat.set(format!("{a:.6}"));
                lon.set(format!("{o:.6}"));
                mode.set(Mode::Reverse);
                send();
            },
        }
        match result() {
            None => rsx! {},
            Some(Err(e)) => rsx! {
                ui::StateMark { state: ui::State::Alarm, label: t!("compare-error", error: e) }
            },
            Some(Ok(r)) => rsx! {
                p { class: "mb-3 text-sm text-slate",
                    {t!("search-results", count: r.body["features"].as_array().map_or(0, |a| a.len()), ms: format!("{:.0}", r.ms))}
                }
                FeatureTable { body: r.body.clone() }
                JsonBlock { body: r.body }
            },
        }
    }
}

#[component]
pub fn Field(label: String, value: Signal<String>) -> Element {
    let mut value = value;
    rsx! {
        label { class: "block",
            span { class: ui::FIELD_LABEL, "{label}" }
            input {
                class: ui::INPUT,
                value: "{value}",
                oninput: move |e| value.set(e.value()),
            }
        }
    }
}
