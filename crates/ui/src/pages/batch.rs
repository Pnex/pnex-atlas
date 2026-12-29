//! A CSV file of addresses or of positions, with one result for each row (`/addok/search/csv`, `/addok/reverse/csv`).

use dioxus::prelude::*;
use dioxus_i18n::t;
use serde_json::{Value, json};

use super::ToolLayout;
use super::map::Map;
use crate::{api, ui};

/// The rows in the list, and the points on the map. The file has all of them.
const LIST: usize = 100;
const POINTS: usize = 5_000;

/// The browser reads and sends the file: its bytes stay as they are, in UTF-8 or in the encoding of Excel.
const SCRIPT: &str = r#"
const [path, columns] = await dioxus.recv();
const file = document.getElementById("csv-file").files[0];
if (!file) return { status: 0, text: "" };
const start = new Uint8Array(await file.arrayBuffer());
let encoding = "utf-8";
try { new TextDecoder("utf-8", { fatal: true }).decode(start); } catch { encoding = "windows-1252"; }
if (!path) return { status: 200, text: new TextDecoder(encoding).decode(start).split(/\r?\n/)[0] };
const form = new FormData();
form.append("data", file);
if (encoding !== "utf-8") form.append("encoding", encoding);
for (const c of columns) form.append("columns", c);
try {
  const r = await fetch(path, { method: "POST", body: form });
  const blob = await r.blob();
  URL.revokeObjectURL(window.__atlasCsv);
  window.__atlasCsv = URL.createObjectURL(blob);
  return { status: r.status, url: window.__atlasCsv, name: file.name.replace(/\.[^.]*$/, "") + ".geocoded.csv", text: new TextDecoder(encoding).decode(await blob.arrayBuffer()) };
} catch (e) {
  return { status: 0, text: String(e) };
}
"#;

/// With no `path`: the first line of the file.
async fn send(path: &str, columns: &[String]) -> Value {
    let _busy = api::InFlight::start();
    let script = document::eval(SCRIPT);
    if script.send(json!([path, columns])).is_err() {
        return Value::Null;
    }
    script.await.unwrap_or_default()
}

/// The first row and the others. The delimiter is the most frequent one of the first line, as on the server.
fn table(text: &str) -> (Vec<String>, Vec<Vec<String>>) {
    let first = text.lines().next().unwrap_or("");
    let delimiter = [b';', b',', b'\t', b'|'].into_iter().rev().max_by_key(|d| first.bytes().filter(|b| b == d).count()).unwrap_or(b',');
    let mut rows = csv::ReaderBuilder::new().delimiter(delimiter).flexible(true).has_headers(false).from_reader(text.as_bytes());
    let mut rows = rows.records().filter_map(Result::ok).map(|r| r.iter().map(|c| c.trim_start_matches('\u{feff}').to_owned()).collect());
    (rows.next().unwrap_or_default(), rows.collect())
}

/// The columns that look like a part of an address, or all of them.
fn guess(header: &[String]) -> Vec<String> {
    const WORDS: [&str; 17] = [
        "adress", "address", "rue", "voie", "street", "numero", "numéro", "number", "postal", "postcode", "zip", "ville", "city", "town", "commune", "pays",
        "country",
    ];
    let is_part = |h: &&String| {
        let h = h.to_lowercase();
        h == "cp" || WORDS.iter().any(|w| h.contains(w))
    };
    let found: Vec<String> = header.iter().filter(is_part).cloned().collect();
    if found.is_empty() { header.to_vec() } else { found }
}

/// One row of the answer: the label of its result, and its point.
#[derive(Clone, Debug, PartialEq)]
struct Row {
    asked: String,
    label: String,
    at: Option<[f64; 2]>,
}

fn rows(text: &str, asked: &[String], reverse: bool) -> Vec<Row> {
    let (header, rows) = table(text);
    let column = |name: &str| header.iter().position(|h| h == name);
    let position = if reverse { ["result_longitude", "result_latitude"] } else { ["longitude", "latitude"] }.map(column);
    let label = column("result_label");
    let asked: Vec<usize> = asked.iter().filter_map(|a| column(a)).collect();
    let cell = |row: &Vec<String>, i: Option<usize>| i.and_then(|i| row.get(i)).cloned().unwrap_or_default();
    let of = |row: &Vec<String>| {
        let label = cell(row, label);
        // A row with no result can keep a position of the file.
        let at = position.map(|i| cell(row, i).parse::<f64>().ok());
        Row {
            asked: asked.iter().map(|i| cell(row, Some(*i))).collect::<Vec<_>>().join(" "),
            at: at[0].zip(at[1]).filter(|_| !label.is_empty()).map(|(x, y)| [x, y]),
            label,
        }
    };
    rows.iter().map(of).collect()
}

#[derive(Clone, PartialEq)]
struct Done {
    rows: Vec<Row>,
    url: String,
    name: String,
}

#[component]
pub fn Batch() -> Element {
    let mut reverse = use_signal(|| false);
    let mut header = use_signal(Vec::<String>::new);
    let mut columns = use_signal(Vec::<String>::new);
    let mut busy = use_signal(|| false);
    let mut done = use_signal(|| None::<Result<Done, String>>);
    let shown = done().and_then(Result::ok);
    let map = shown.as_ref().map(|d| {
        let points = d
            .rows
            .iter()
            .filter_map(|r| Some(json!({ "type": "Feature", "geometry": { "type": "Point", "coordinates": r.at? }, "properties": { "label": r.label } })));
        json!({ "features": points.take(POINTS).collect::<Vec<_>>() })
    });
    rsx! {
        ToolLayout {
            title: t!("batch-title"),
            json: None,
            panel: rsx! {
                form {
                    class: "space-y-4 border-b border-line p-4",
                    onsubmit: move |e| {
                        e.prevent_default();
                        busy.set(true);
                        done.set(None);
                        spawn(async move {
                            let path = if reverse() { "/addok/reverse/csv" } else { "/addok/search/csv" };
                            // `columns` is for the addresses only. The position of a row has its own columns.
                            let asked = if reverse() { Vec::new() } else { columns() };
                            let r = send(path, &asked).await;
                            let text = r["text"].as_str().unwrap_or("");
                            let get = |k: &str| r[k].as_str().unwrap_or("").to_owned();
                            done.set(Some(if r["status"] == 200 {
                                Ok(Done { rows: rows(text, &asked, reverse()), url: get("url"), name: get("name") })
                            } else {
                                Err(reason(text))
                            }));
                            busy.set(false);
                        });
                    },
                    label { class: "block",
                        span { class: ui::FIELD_LABEL, {t!("batch-kind")} }
                        select {
                            class: ui::INPUT,
                            disabled: busy(),
                            onchange: move |e| {
                                reverse.set(e.value() == "reverse");
                                done.set(None);
                            },
                            option { value: "search", selected: !reverse(), {t!("batch-search")} }
                            option { value: "reverse", selected: reverse(), {t!("batch-reverse")} }
                        }
                    }
                    label { class: "block",
                        span { class: ui::FIELD_LABEL, {t!("batch-file")} }
                        input {
                            id: "csv-file",
                            class: ui::INPUT,
                            r#type: "file",
                            accept: ".csv,.txt,.tsv,text/csv",
                            disabled: busy(),
                            onchange: move |_| {
                                done.set(None);
                                spawn(async move {
                                    let names = table(send("", &[]).await["text"].as_str().unwrap_or("")).0;
                                    columns.set(guess(&names));
                                    header.set(names);
                                });
                            },
                        }
                        span { class: "block {ui::FIELD_HELP}", if reverse() { {t!("batch-reverse-help")} } else { {t!("batch-search-help")} } }
                    }
                    if !reverse() && !header().is_empty() {
                        fieldset {
                            legend { class: ui::FIELD_LABEL, {t!("batch-columns")} }
                            div { class: "max-h-48 space-y-1 overflow-y-auto",
                                for (i , name) in header().into_iter().enumerate() {
                                    label { key: "{i}", class: "flex items-center gap-2 text-sm text-ink",
                                        input {
                                            r#type: "checkbox",
                                            disabled: busy(),
                                            checked: columns().contains(&name),
                                            onchange: {
                                                let name = name.clone();
                                                move |e: FormEvent| {
                                                    // In the order of the file: it is the order of the words of the address.
                                                    let on = |h: &String| if *h == name { e.checked() } else { columns.peek().contains(h) };
                                                    let next: Vec<String> = header().into_iter().filter(on).collect();
                                                    columns.set(next);
                                                }
                                            },
                                        }
                                        span { class: "min-w-0 truncate", "{name}" }
                                    }
                                }
                            }
                        }
                    }
                    button {
                        class: "w-full {ui::BTN_PRIMARY}",
                        r#type: "submit",
                        disabled: busy() || header().is_empty() || (!reverse() && columns().is_empty()),
                        {t!("batch-send")}
                    }
                }
                div { class: "min-h-0 flex-1 overflow-y-auto", aria_busy: if busy() { "true" } else { "false" },
                    div { role: "status",
                        if busy() {
                            p { class: "p-4 text-sm text-slate", {t!("batch-loading")} }
                        }
                        if let Some(Err(e)) = done() {
                            div { class: "p-4", ui::StateMark { state: ui::State::Alarm, label: t!("compare-error", error: e) } }
                        }
                        if let Some(d) = &shown {
                            div { class: "space-y-3 border-b border-line p-4",
                                p { class: "text-sm text-ink",
                                    {t!("batch-found", found: d.rows.iter().filter(|r| !r.label.is_empty()).count(), total: d.rows.len())}
                                }
                                a { class: "w-full {ui::BTN_SECONDARY}", href: "{d.url}", download: "{d.name}", {t!("batch-download")} }
                            }
                        }
                    }
                    if let Some(d) = &shown {
                        ul { class: "divide-y divide-line",
                            for (i , r) in d.rows.iter().take(LIST).enumerate() {
                                li { key: "{i}", class: "px-4 py-2 text-sm",
                                    if r.label.is_empty() {
                                        span { class: "block text-alarm", {t!("search-empty")} }
                                    } else {
                                        span { class: "block text-ink", "{r.label}" }
                                    }
                                    span { class: "block text-xs text-slate", "{r.asked}" }
                                }
                            }
                        }
                        if d.rows.len() > LIST {
                            p { class: "p-4 text-xs text-slate", {t!("batch-more", max: LIST)} }
                        }
                    }
                }
            },
            map: rsx! {
                Map { class: "h-full", body: map, point: None, center: (50.8466, 4.3528), on_pick: move |_| {} }
            },
        }
    }
}

/// The text of an error of Addok.
fn reason(text: &str) -> String {
    let body: Value = serde_json::from_str(text).unwrap_or_default();
    let found = ["description", "title", "error"].iter().find_map(|k| body[*k].as_str().map(String::from));
    found.unwrap_or_else(|| text.chars().take(200).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_of_an_address() {
        let names = |s: &str| table(s).0;
        assert_eq!(guess(&names("\u{feff}id;Adresse;CP;Ville;email")), ["Adresse", "CP", "Ville"]);
        assert_eq!(guess(&names("a,b")), ["a", "b"]);
    }

    #[test]
    fn rows_of_the_answer() {
        let text = "id;rue;latitude;longitude;result_label\r\n1;\"10; rue A\";48.8;2.3;10 Rue A, Paris\r\n2;x;1;2;\r\n";
        let r = rows(text, &["rue".into()], false);
        assert_eq!(r[0], Row { asked: "10; rue A".into(), label: "10 Rue A, Paris".into(), at: Some([2.3, 48.8]) });
        assert_eq!((r[1].at, r.len()), (None, 2));
    }

    #[test]
    fn errors() {
        assert_eq!(reason(r#"{"title":"Too many rows","description":"Send smaller files."}"#), "Send smaller files.");
        assert_eq!(reason("busy"), "busy");
    }
}
