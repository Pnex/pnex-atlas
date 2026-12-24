use dioxus::prelude::*;
use serde_json::Value;

use super::enc;
use crate::{api, ui};

/// A text field with the suggestions of `/v1/autocomplete` below it (the combobox pattern of WAI-ARIA). `on_pick` gets the
/// Feature that the user selects. A `datalist` hides the suggestions that do not contain the text as typed.
#[component]
pub fn Suggest(
    id: String,
    label: String,
    value: Signal<String>,
    /// False: a field with no suggestions.
    on: bool,
    on_pick: EventHandler<Value>,
) -> Element {
    let mut value = value;
    let mut found = use_signal(Vec::<Value>::new);
    let mut active = use_signal(|| None::<usize>);
    // A response after the end of the typing must not open the list.
    let mut typing = use_signal(|| false);
    let suggest = move |text: String| async move {
        let features = if !on || text.trim().chars().count() < 2 {
            Vec::new()
        } else {
            let path = format!("/pelias/v1/autocomplete?size=8&text={}", enc(&text));
            let Ok(r) = api::get(&api::origin(), &path).await else {
                return;
            };
            r.body["features"].as_array().cloned().unwrap_or_default()
        };
        // An old response must not replace the suggestions of the current text.
        if value() == text && typing() {
            active.set(None);
            found.set(features);
        }
    };
    let mut pick = move |f: Value| {
        typing.set(false);
        value.set(name(&f).to_owned());
        found.set(Vec::new());
        active.set(None);
        on_pick.call(f);
    };
    let open = !found().is_empty();
    rsx! {
        div { class: "relative",
            label { class: ui::FIELD_LABEL, r#for: "{id}", "{label}" }
            input {
                id: "{id}",
                class: ui::INPUT,
                value: "{value}",
                autocomplete: "off",
                role: "combobox",
                aria_autocomplete: "list",
                aria_expanded: open,
                aria_controls: "{id}-list",
                aria_activedescendant: active().map(|i| format!("{id}-{i}")),
                oninput: move |e| {
                    typing.set(true);
                    value.set(e.value());
                    spawn(suggest(e.value()));
                },
                onblur: move |_| {
                    typing.set(false);
                    found.set(Vec::new());
                },
                onkeydown: move |e| {
                    if e.key() == Key::Enter {
                        typing.set(false);
                    }
                    let n = found().len();
                    if n == 0 {
                        return;
                    }
                    match e.key() {
                        Key::ArrowDown => active.set(Some(active().map_or(0, |i| (i + 1) % n))),
                        Key::ArrowUp => active.set(Some(active().map_or(n - 1, |i| (i + n - 1) % n))),
                        Key::Escape => found.set(Vec::new()),
                        Key::Enter => {
                            match active() {
                                Some(i) => pick(found()[i].clone()),
                                // The form sends the text as typed.
                                None => return found.set(Vec::new()),
                            }
                        }
                        _ => return,
                    }
                    e.prevent_default();
                },
            }
            if open {
                ul {
                    id: "{id}-list",
                    role: "listbox",
                    class: "absolute z-20 mt-1 w-full overflow-hidden rounded-md border border-line-strong bg-surface shadow-lg",
                    for (i , f) in found().into_iter().enumerate() {
                        li {
                            key: "{i}",
                            id: "{id}-{i}",
                            role: "option",
                            aria_selected: active() == Some(i),
                            class: if active() == Some(i) { "flex cursor-pointer justify-between gap-4 bg-signal-soft px-3 py-2 text-sm text-ink" } else { "flex cursor-pointer justify-between gap-4 px-3 py-2 text-sm text-ink hover:bg-gray-50" },
                            // Before `onblur`, which closes the list.
                            onmousedown: move |e| {
                                e.prevent_default();
                                pick(f.clone());
                            },
                            span { {name(&f)} }
                            span { class: "shrink-0 text-xs text-slate", {f["properties"]["layer"].as_str().unwrap_or("")} }
                        }
                    }
                }
            }
        }
    }
}

fn name(f: &Value) -> &str {
    f["properties"]["label"].as_str().unwrap_or("")
}
