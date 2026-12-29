use dioxus::prelude::*;
use dioxus_i18n::t;
use serde_json::Value;

use super::{PageHeader, enc};
use crate::app::{Active, Services};
use crate::{api, icons, ui};

const SPEC: &str = "/v1/openapi.json";

/// One API: its name, its prefix, its documentation, GET requests with an example, and POST requests with an example body.
#[derive(PartialEq)]
struct Api {
    name: &'static str,
    prefix: &'static str,
    docs: &'static str,
    gets: &'static [&'static str],
    posts: &'static [(&'static str, &'static str)],
}

const GEOCODER: [Api; 4] = [
    Api {
        name: "Pelias",
        prefix: "/pelias",
        docs: "https://github.com/pelias/documentation",
        gets: &["/v1/search?text=brussels", "/v1/autocomplete?text=brus", "/v1/reverse?point.lat=50.8467&point.lon=4.3525"],
        posts: &[],
    },
    Api {
        name: "Nominatim",
        prefix: "/nominatim",
        docs: "https://nominatim.org/release-docs/latest/api/Overview/",
        gets: &["/search?q=brussels&format=jsonv2", "/reverse?lat=50.8467&lon=4.3525&format=jsonv2", "/lookup?osm_ids=R54094&format=jsonv2", "/status"],
        posts: &[],
    },
    Api {
        name: "Photon",
        prefix: "/photon",
        docs: "https://github.com/komoot/photon",
        gets: &["/api?q=brussels", "/structured?city=brussels", "/reverse?lat=50.8467&lon=4.3525", "/status"],
        posts: &[],
    },
    Api {
        name: "Addok",
        prefix: "/addok",
        docs: "https://addok.readthedocs.io/en/latest/api/",
        gets: &["/search?q=paris", "/reverse?lat=48.8566&lon=2.3522", "/health"],
        posts: &[],
    },
];
const ROUTER: [Api; 3] = [
    Api {
        name: "Valhalla",
        prefix: "/valhalla",
        docs: "https://valhalla.github.io/valhalla/api/",
        gets: &[
            r#"/route?json={"locations":[{"lat":50.8467,"lon":4.3525},{"lat":50.8606,"lon":4.3617}],"costing":"auto"}"#,
            r#"/isochrone?json={"locations":[{"lat":50.8467,"lon":4.3525}],"costing":"pedestrian","contours":[{"time":10}]}"#,
            r#"/sources_to_targets?json={"sources":[{"lat":50.8467,"lon":4.3525}],"targets":[{"lat":50.8606,"lon":4.3617}],"costing":"auto"}"#,
            r#"/locate?json={"locations":[{"lat":50.8467,"lon":4.3525}],"costing":"auto"}"#,
            "/status",
        ],
        posts: &[],
    },
    Api {
        name: "VROOM",
        prefix: "/vroom",
        docs: "https://github.com/VROOM-Project/vroom/blob/master/docs/API.md",
        gets: &["/health"],
        posts: &[(
            "",
            r#"{
  "vehicles": [{ "id": 1, "profile": "car", "start": [4.3525, 50.8467], "end": [4.3525, 50.8467] }],
  "jobs": [
    { "id": 1, "location": [4.3617, 50.8606] },
    { "id": 2, "location": [4.3700, 50.8400] },
    { "id": 3, "location": [4.3400, 50.8500] }
  ]
}"#,
        )],
    },
    Api {
        name: "openrouteservice",
        prefix: "/ors",
        docs: "https://giscience.github.io/openrouteservice/api-reference/",
        gets: &["/v2/directions/driving-car?start=4.3525,50.8467&end=4.3617,50.8606", "/v2/health", "/v2/status"],
        posts: &[
            ("/v2/directions/driving-car", r#"{ "coordinates": [[4.3525, 50.8467], [4.3617, 50.8606]] }"#),
            ("/v2/matrix/driving-car", r#"{ "locations": [[4.3525, 50.8467], [4.3617, 50.8606], [4.3700, 50.8400]] }"#),
            ("/v2/isochrones/foot-walking", r#"{ "locations": [[4.3525, 50.8467]], "range": [300, 600] }"#),
            ("/v2/snap/driving-car", r#"{ "locations": [[4.3525, 50.8467]], "radius": 300 }"#),
            (
                "/optimization",
                r#"{
  "vehicles": [{ "id": 1, "profile": "driving-car", "start": [4.3525, 50.8467] }],
  "jobs": [{ "id": 1, "location": [4.3617, 50.8606] }, { "id": 2, "location": [4.3700, 50.8400] }]
}"#,
            ),
        ],
    },
];
const BASEMAP: [Api; 1] = [Api {
    name: "MapLibre",
    prefix: "/basemap",
    docs: "https://maplibre.org/maplibre-style-spec/",
    gets: &["/catalog.json", "/tiles.json", "/styles/light-en.json"],
    posts: &[],
}];

/// The APIs of the Services that are on, one tab per product: a client of the product works with Atlas.
#[component]
pub fn ApiDoc() -> Element {
    let services = use_context::<Services>().get();
    let mut tab = use_signal(|| 0usize);
    let apis: Vec<&'static Api> = services
        .map(|a: Active| [(a.geocoder, &GEOCODER[..]), (a.router, &ROUTER[..]), (a.basemap, &BASEMAP[..])])
        .into_iter()
        .flatten()
        .filter(|a| a.0)
        .flat_map(|a| a.1)
        .collect();
    let shown = apis.get(tab()).or(apis.first()).copied();
    rsx! {
        PageHeader { title: t!("api-title") }
        p { class: "mb-4 max-w-2xl text-sm text-slate", {t!("api-compatible-text")} }
        div { class: "mb-4 {ui::TAB_BAR}", role: "tablist",
            for (i , a) in apis.iter().enumerate() {
                button {
                    key: "{a.name}",
                    class: if shown == Some(*a) { ui::TAB_ACTIVE } else { ui::TAB },
                    role: "tab",
                    aria_selected: shown == Some(*a),
                    onclick: move |_| tab.set(i),
                    "{a.name}"
                }
            }
        }
        if let Some(api) = shown {
            Product { key: "{api.name}", api }
        }
    }
}

/// The tab of one product: its base URL, its documentation, its requests, and the form for its POST requests.
#[component]
fn Product(api: &'static Api) -> Element {
    let origin = api::origin();
    let prefix = api.prefix;
    rsx! {
        section { class: "mb-6 px-4 py-3 {ui::PANEL}",
            div { class: "mb-2 flex flex-wrap items-center gap-x-3",
                code { class: "break-all font-mono text-sm text-ink", "{origin}{prefix}" }
                a { class: "ml-auto {ui::BTN_GHOST}", href: api.docs, target: "_blank", rel: "noopener", {t!("api-docs")} }
            }
            for e in api.gets.iter() {
                a { key: "{e}", class: "block break-all font-mono text-xs leading-5 text-signal hover:underline", href: "{prefix}{e}", target: "_blank", "GET {prefix}{e}" }
            }
            if api.name == "Valhalla" {
                p { class: "mt-3 max-w-2xl text-sm text-slate", {t!("api-graphhopper")} }
            }
        }
        if !api.posts.is_empty() {
            Try { prefix, posts: api.posts }
        }
        // The OpenAPI document has only the Pelias routes `/v1`.
        if api.name == "Pelias" {
            PeliasSpec {}
        }
    }
}

/// A POST request with a JSON body that the reader can change, and its answer.
#[component]
fn Try(prefix: &'static str, posts: &'static [(&'static str, &'static str)]) -> Element {
    let mut path = use_signal(|| posts[0].0);
    let mut body = use_signal(|| posts[0].1.to_string());
    let mut answer = use_signal(|| None::<Result<api::Response, String>>);
    let mut busy = use_signal(|| false);
    rsx! {
        form {
            class: "mb-6 space-y-3 p-4 {ui::PANEL}",
            onsubmit: move |e| {
                e.prevent_default();
                busy.set(true);
                spawn(async move {
                    answer.set(Some(api::post(&api::origin(), &format!("{prefix}{}", path()), body()).await));
                    busy.set(false);
                });
            },
            h2 { class: "text-sm font-semibold text-ink", {t!("api-post")} }
            div { class: "flex flex-col gap-2 sm:flex-row sm:items-center",
                span { class: "font-mono text-xs font-semibold text-signal", "POST" }
                if posts.len() > 1 {
                    select {
                        class: "font-mono sm:max-w-md {ui::INPUT}",
                        aria_label: t!("api-post"),
                        onchange: move |e| {
                            if let Some((p, b)) = posts.iter().find(|(p, _)| *p == e.value()) {
                                path.set(p);
                                body.set(b.to_string());
                                answer.set(None);
                            }
                        },
                        for (p , _) in posts.iter() {
                            option { key: "{p}", value: *p, selected: path() == *p, "{prefix}{p}" }
                        }
                    }
                } else {
                    code { class: "font-mono text-sm text-ink", "{prefix}{path}" }
                }
                button { class: "sm:ml-auto {ui::BTN_PRIMARY}", r#type: "submit", disabled: busy(), {t!("api-send")} }
            }
            textarea {
                class: "h-56 font-mono text-xs {ui::INPUT}",
                spellcheck: false,
                aria_label: "JSON",
                value: "{body}",
                oninput: move |e| body.set(e.value()),
            }
            match answer() {
                None if busy() => rsx! { ui::StateMark { state: ui::State::Idle, label: "…" } },
                None => rsx! {},
                Some(Err(e)) => rsx! { ui::StateMark { state: ui::State::Alarm, label: t!("compare-error", error: e) } },
                Some(Ok(r)) => rsx! {
                    div { class: "flex gap-2",
                        ui::LabelTag { name: "HTTP".to_string(), value: Some(r.status.to_string()) }
                        ui::LabelTag { name: "ms".to_string(), value: Some(format!("{:.0}", r.ms)) }
                    }
                    pre { class: "max-h-[32rem] overflow-auto rounded-md border border-line px-3 py-2 font-mono text-xs text-ink",
                        {serde_json::to_string_pretty(&r.body).unwrap_or_default()}
                    }
                },
            }
        }
    }
}

/// The OpenAPI document of the Pelias routes, readable, with its download.
#[component]
fn PeliasSpec() -> Element {
    let spec = use_resource(|| async { api::get(&api::origin(), SPEC).await });
    match spec() {
        None => rsx! { ui::StateMark { state: ui::State::Idle, label: "…" } },
        Some(Err(e)) => rsx! { ui::StateMark { state: ui::State::Alarm, label: t!("compare-error", error: e) } },
        Some(Ok(r)) => rsx! { Spec { spec: r.body } },
    }
}

#[component]
fn Spec(spec: Value) -> Element {
    let info = &spec["info"];
    // The geocoding routes first, then the others (serde_json sorts the keys).
    let mut ops: Vec<(String, String, Value)> = spec["paths"]
        .as_object()
        .into_iter()
        .flatten()
        .flat_map(|(path, item)| item.as_object().into_iter().flatten().map(move |(m, op)| (path.clone(), m.clone(), op.clone())))
        .collect();
    ops.sort_by_key(|(path, _, op)| (op["tags"][0] != "Geocoding", path.clone()));
    let mut query = use_signal(String::new);
    let q = query().trim().to_lowercase();
    let shown: Vec<_> = ops.into_iter().filter(|(path, method, op)| matches(&q, path, method, op)).collect();
    rsx! {
        div { class: "mb-6 flex flex-col gap-4 p-4 sm:flex-row sm:items-start sm:justify-between {ui::PANEL}",
            div { class: "min-w-0",
                div { class: "flex flex-wrap items-center gap-2",
                    span { class: "text-base font-semibold text-ink", {info["title"].as_str().unwrap_or("")} }
                    ui::LabelTag { name: "OpenAPI".to_string(), value: spec["openapi"].as_str().map(String::from) }
                    ui::LabelTag { name: t!("api-version"), value: info["version"].as_str().map(String::from) }
                }
                p { class: "mt-2 max-w-2xl text-sm text-slate", Text { text: info["description"].as_str().unwrap_or("").to_string() } }
            }
            div { class: "flex shrink-0 gap-2",
                a { class: ui::BTN_PRIMARY, href: SPEC, download: "pnex-pelias-openapi.json", {t!("api-download")} }
                a { class: ui::BTN_SECONDARY, href: SPEC, target: "_blank", {t!("api-open")} }
            }
        }
        div { class: "mb-4 flex flex-col gap-2 sm:flex-row sm:items-center",
            input {
                class: "sm:max-w-md {ui::INPUT}",
                r#type: "search",
                placeholder: t!("api-search"),
                aria_label: t!("api-search"),
                value: "{query}",
                oninput: move |e| query.set(e.value()),
            }
            span { class: "text-sm text-slate", {t!("api-count", count: shown.len())} }
        }
        if shown.is_empty() {
            div { class: "rounded-lg border border-dashed border-line-strong p-6 text-sm text-slate", {t!("api-none")} }
        }
        div { class: "space-y-3",
            for (path , method , op) in shown {
                Operation { key: "{method} {path}", path, method, op, found: !q.is_empty() }
            }
        }
    }
}

/// True if the words of `q` (lowercase) are all in the path, the method, the texts or the parameters of the route.
/// The examples do not count: the example response of `/v1/place` contains "country".
fn matches(q: &str, path: &str, method: &str, op: &Value) -> bool {
    let mut text = format!("{method} {path} {} {}", op["summary"], op["description"]);
    for p in op["parameters"].as_array().into_iter().flatten() {
        text += &format!(" {} {}", p["name"], p["description"]);
    }
    let text = text.to_lowercase();
    q.split_whitespace().all(|w| text.contains(w))
}

/// A request with the example of each required parameter.
fn example_url(path: &str, op: &Value) -> Option<String> {
    let params = op["parameters"].as_array()?;
    let query: Vec<String> = params
        .iter()
        .filter(|p| p["in"] == "query" && p["required"] == true)
        .map(|p| format!("{}={}", p["name"].as_str().unwrap_or(""), enc(&example(p))))
        .collect();
    (!query.is_empty()).then(|| format!("{path}?{}", query.join("&")))
}

fn example(p: &Value) -> String {
    match &p["example"] {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

#[component]
fn Operation(path: String, method: String, op: Value, found: bool) -> Element {
    let mut open = use_signal(|| false);
    let expanded = open() || found;
    let params = op["parameters"].as_array().cloned().unwrap_or_default();
    let responses = op["responses"].as_object().cloned().unwrap_or_default();
    let try_url = example_url(&path, &op);
    let cell = "px-3 py-2 align-top text-sm text-ink";
    rsx! {
        section { class: ui::PANEL,
            div { class: if expanded { "flex flex-wrap items-center gap-3 border-b border-line px-4 py-3" } else { "flex flex-wrap items-center gap-3 px-4 py-3" },
                button {
                    class: "-ml-1 inline-flex h-7 w-7 items-center justify-center rounded-md text-slate hover:bg-gray-100 hover:text-ink",
                    r#type: "button",
                    aria_expanded: if expanded { "true" } else { "false" },
                    aria_label: "{method} {path}",
                    onclick: move |_| open.toggle(),
                    icons::ChevronRight { class: if expanded { "h-4 w-4 rotate-90 transition-transform" } else { "h-4 w-4 transition-transform" } }
                }
                span { class: "rounded bg-signal-soft px-2 py-0.5 font-mono text-xs font-semibold uppercase text-signal", "{method}" }
                code { class: "font-mono text-sm font-semibold text-ink", "{path}" }
                span { class: "text-sm text-slate", {op["summary"].as_str().unwrap_or("")} }
                if let Some(url) = try_url {
                    a { class: "ml-auto {ui::BTN_GHOST}", href: "{url}", target: "_blank", {t!("api-try")} }
                }
            }
            if expanded {
            div { class: "space-y-4 px-4 py-3",
                if let Some(d) = op["description"].as_str() {
                    p { class: "text-sm text-slate", Text { text: d.to_string() } }
                }
                if !params.is_empty() {
                    div { class: "overflow-x-auto rounded-md border border-line",
                        table { class: "min-w-full divide-y divide-line",
                            thead { class: "bg-gray-50",
                                tr {
                                    for key in ["api-param", "api-in", "api-type", "api-description", "api-example"] {
                                        th { key: "{key}", class: "px-3 py-2 text-left text-xs font-medium text-slate", {t!(key)} }
                                    }
                                }
                            }
                            tbody { class: "divide-y divide-line",
                                for p in params {
                                    tr { key: "{p[\"name\"]}",
                                        td { class: "whitespace-nowrap {cell}",
                                            code { class: "font-mono text-xs", {p["name"].as_str().unwrap_or("")} }
                                            if p["required"] == true {
                                                span { class: "ml-1 text-mark", title: t!("api-required"), "*" }
                                            }
                                        }
                                        td { class: "{cell} text-slate", {p["in"].as_str().unwrap_or("")} }
                                        td { class: "whitespace-nowrap font-mono text-xs {cell}", {schema_type(&p["schema"])} }
                                        td { class: "min-w-64 {cell}", Text { text: p["description"].as_str().unwrap_or("").to_string() } }
                                        td { class: "font-mono text-xs {cell}", {example(&p)} }
                                    }
                                }
                            }
                        }
                    }
                }
                div { class: "flex flex-wrap gap-2",
                    for (code , r) in responses {
                        ui::LabelTag { key: "{code}", name: code.clone(), value: r["description"].as_str().map(|d| d.replace('`', "")) }
                    }
                }
            }
            }
        }
    }
}

/// A text of the document: each part between backticks is code.
#[component]
fn Text(text: String) -> Element {
    rsx! {
        for (i , part) in text.split('`').enumerate() {
            if i % 2 == 1 {
                code { key: "{i}", class: "rounded bg-gray-100 px-1 font-mono text-xs text-ink", "{part}" }
            } else {
                span { key: "{i}", "{part}" }
            }
        }
    }
}

/// `number`, `integer 1…40 (10)`: the type, its bounds and its default.
fn schema_type(s: &Value) -> String {
    let mut t = s["type"].as_str().unwrap_or("").to_string();
    if let (Some(a), Some(b)) = (s.get("minimum"), s.get("maximum")) {
        t += &format!(" {a}…{b}");
    }
    if let Some(d) = s.get("default") {
        t += &format!(" ({d})");
    }
    t
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn example_url_uses_the_required_parameters() {
        let op = json!({"parameters": [
            {"name": "point.lat", "in": "query", "required": true, "example": 50.8},
            {"name": "lang", "in": "query", "required": false, "example": "fr"},
            {"name": "ids", "in": "query", "required": true, "example": "a:b:c d"}]});
        assert_eq!(super::example_url("/v1/x", &op).unwrap(), "/v1/x?point.lat=50.8&ids=a:b:c%20d");
        assert!(super::matches("reverse lat", "/v1/reverse", "get", &json!({"parameters": [{"name": "point.lat"}]})));
        assert!(!super::matches("country", "/v1/place", "get", &json!({"summary": "Places by gid"})));
        assert_eq!(super::schema_type(&json!({"type": "integer", "minimum": 1, "maximum": 40, "default": 10})), "integer 1…40 (10)");
    }
}
