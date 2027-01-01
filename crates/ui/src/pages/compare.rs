use dioxus::prelude::*;
use dioxus_i18n::t;
use serde_json::Value;

use super::search::Field;
use super::{FeatureTable, PageHeader};
use crate::{api, storage, ui};

/// The same request to two servers, as `pelias/compare` does.
#[component]
pub fn Compare() -> Element {
    // Atlas gives the Pelias API under `/pelias`: the base URL of a Pelias client.
    let a = use_signal(|| format!("{}/pelias", api::origin()));
    let b = use_signal(|| storage::get(storage::KEY_COMPARE_B).unwrap_or_else(|| "http://127.0.0.1:4000".into()));
    let path = use_signal(|| "/v1/reverse?point.lat=50.8466&point.lon=4.3528".to_string());
    let mut result = use_signal(|| None::<(Result<api::Response, String>, Result<api::Response, String>)>);
    let mut busy = use_signal(|| false);

    let send = move |_| {
        storage::set(storage::KEY_COMPARE_B, &b());
        let (a, b, p) = (a(), b(), path());
        spawn(async move {
            busy.set(true);
            let ra = api::get(&a, &p).await;
            let rb = api::get(&b, &p).await;
            result.set(Some((ra, rb)));
            busy.set(false);
        });
    };

    rsx! {
        PageHeader { title: t!("compare-title") }
        div { class: "mb-6 p-4 {ui::PANEL}",
            div { class: "grid gap-4 sm:grid-cols-2",
                Field { label: t!("compare-a"), value: a }
                Field { label: t!("compare-b"), value: b }
            }
            div { class: "mt-4",
                Field { label: t!("compare-request"), value: path }
                p { class: ui::FIELD_HELP, {t!("compare-request-help")} }
            }
            div { class: "mt-4",
                button { class: ui::BTN_PRIMARY, disabled: busy(), onclick: send, {t!("compare-send")} }
            }
        }
        if let Some((ra, rb)) = result() {
            match (&ra, &rb) {
                (Ok(x), Ok(y)) => rsx! {
                    div { class: "mb-4",
                        match verdict(&x.body, &y.body) {
                            Verdict::Same => rsx! { ui::StateMark { state: ui::State::Ok, label: t!("compare-same") } },
                            Verdict::Order => rsx! { ui::StateMark { state: ui::State::Warn, label: t!("compare-features-same") } },
                            Verdict::Different => rsx! { ui::StateMark { state: ui::State::Alarm, label: t!("compare-different") } },
                        }
                    }
                },
                _ => rsx! {},
            }
            div { class: "grid gap-4 lg:grid-cols-2",
                Side { title: t!("compare-a"), result: ra }
                Side { title: t!("compare-b"), result: rb }
            }
        }
    }
}

#[component]
fn Side(title: String, result: Result<api::Response, String>) -> Element {
    rsx! {
        div { class: "min-w-0",
            h2 { class: "mb-2 text-sm font-semibold text-ink",
                "{title}"
                if let Ok(r) = &result {
                    span { class: "ml-2 font-normal text-slate", "HTTP {r.status} · {r.ms:.0} ms" }
                }
            }
            match result {
                Ok(r) => rsx! { FeatureTable { body: r.body } },
                Err(e) => rsx! { ui::StateMark { state: ui::State::Alarm, label: t!("compare-error", error: e) } },
            }
        }
    }
}

#[derive(Debug, PartialEq)]
enum Verdict {
    Same,
    Order,
    Different,
}

/// The response without what changes at each request (time, host of the attribution).
fn stable(v: &Value) -> Value {
    let mut v = v.clone();
    if let Some(g) = v.get_mut("geocoding").and_then(Value::as_object_mut) {
        g.remove("timestamp");
        g.remove("attribution");
    }
    v
}

fn verdict(a: &Value, b: &Value) -> Verdict {
    let (mut a, mut b) = (stable(a), stable(b));
    if a == b {
        return Verdict::Same;
    }
    for v in [&mut a, &mut b] {
        v.as_object_mut().map(|o| o.remove("bbox"));
        if let Some(f) = v.get_mut("features").and_then(Value::as_array_mut) {
            f.sort_by_key(|x| x.to_string());
        }
    }
    if a == b { Verdict::Order } else { Verdict::Different }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn verdicts() {
        let x = json!({"geocoding": {"timestamp": 1}, "features": [{"id": 1}, {"id": 2}]});
        let y = json!({"geocoding": {"timestamp": 2}, "features": [{"id": 2}, {"id": 1}]});
        assert_eq!(verdict(&x, &x), Verdict::Same);
        // Placeholder gives a list at the top level.
        assert_eq!(verdict(&json!([1]), &json!([2])), Verdict::Different);
        assert_eq!(verdict(&x, &y), Verdict::Order);
        assert_eq!(verdict(&x, &json!({"features": []})), Verdict::Different);
    }
}
