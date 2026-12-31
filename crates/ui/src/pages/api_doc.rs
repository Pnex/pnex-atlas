use dioxus::prelude::*;
use dioxus_i18n::t;
use serde_json::{Value, json};

use super::enc;
use crate::app::{Active, Services};
use crate::{api, icons, ui};

const SPEC: &str = "/pelias/v1/openapi.json";
/// The routes that are not in the OpenAPI document of the Geocoder.
/// The rows of the parameters are: name (`*` = required), type, default, description, example.
const PARAMS: &str = include_str!("api_params.json");

/// One API: its name, its prefix, its documentation, GET requests with an example, POST requests with an example body,
/// and the path prefixes of its routes in the OpenAPI document.
#[derive(PartialEq)]
struct Api {
    name: &'static str,
    prefix: &'static str,
    docs: &'static str,
    gets: &'static [&'static str],
    posts: &'static [(&'static str, &'static str)],
    paths: &'static [&'static str],
}

const GEOCODER: [Api; 5] = [
    Api {
        name: "Pelias",
        prefix: "/pelias",
        docs: "https://github.com/pelias/documentation",
        gets: &[
            "/v1/search?text=brussels",
            "/v1/autocomplete?text=brus",
            "/v1/reverse?point.lat=50.8467&point.lon=4.3525",
            "/v1/search/structured?locality=brussels",
        ],
        posts: &[],
        paths: &["/v1"],
    },
    Api {
        name: "Pelias services",
        prefix: "/pelias",
        docs: "https://github.com/pelias/documentation/blob/master/services.md",
        gets: &[
            "/placeholder/parser/search?text=brussels",
            "/parser/parser/parse?text=rue%20de%20la%20loi%2016%20bruxelles",
            "/libpostal/parse?address=rue%20de%20la%20loi%2016%20bruxelles",
            "/pip/4.3525/50.8467",
            "/interpolation/search/geojson?lat=50.8467&lon=4.3525&number=17&street=rue%20de%20la%20loi",
        ],
        posts: &[],
        paths: &["/placeholder", "/parser", "/pip", "/libpostal", "/interpolation"],
    },
    Api {
        name: "Nominatim",
        prefix: "/nominatim",
        docs: "https://nominatim.org/release-docs/latest/api/Overview/",
        gets: &["/search?q=brussels&format=jsonv2", "/reverse?lat=50.8467&lon=4.3525&format=jsonv2", "/lookup?osm_ids=R54094&format=jsonv2", "/status"],
        posts: &[],
        paths: &["/nominatim"],
    },
    Api {
        name: "Photon",
        prefix: "/photon",
        docs: "https://github.com/komoot/photon",
        gets: &["/api?q=brussels", "/api?q=brussels&osm_tag=place:city", "/structured?city=brussels", "/reverse?lat=50.8467&lon=4.3525", "/status"],
        posts: &[],
        paths: &["/photon"],
    },
    Api {
        name: "Addok",
        prefix: "/addok",
        docs: "https://addok.readthedocs.io/en/latest/api/",
        gets: &["/search?q=paris", "/reverse?lat=48.8566&lon=2.3522", "/health"],
        posts: &[],
        paths: &["/addok"],
    },
];
const ROUTER: [Api; 4] = [
    Api {
        name: "Valhalla",
        prefix: "/valhalla",
        docs: "https://valhalla.github.io/valhalla/api/",
        gets: &[
            r#"/route?json={"locations":[{"lat":50.8467,"lon":4.3525},{"lat":50.8606,"lon":4.3617}],"costing":"auto"}"#,
            r#"/isochrone?json={"locations":[{"lat":50.8467,"lon":4.3525}],"costing":"pedestrian","contours":[{"time":10}]}"#,
            r#"/sources_to_targets?json={"sources":[{"lat":50.8467,"lon":4.3525}],"targets":[{"lat":50.8606,"lon":4.3617}],"costing":"auto"}"#,
            r#"/locate?json={"locations":[{"lat":50.8467,"lon":4.3525}],"costing":"auto"}"#,
            r#"/height?json={"shape":[{"lat":45.8326,"lon":6.8652},{"lat":50.8467,"lon":4.3525}]}"#,
            "/status",
        ],
        posts: &[
            ("/route", r#"{"locations":[{"lat":50.8467,"lon":4.3525},{"lat":50.8606,"lon":4.3617}],"costing":"auto"}"#),
            (
                "/sources_to_targets",
                r#"{"sources":[{"lat":50.8467,"lon":4.3525}],"targets":[{"lat":50.8606,"lon":4.3617},{"lat":50.84,"lon":4.37}],"costing":"auto"}"#,
            ),
        ],
        paths: &[],
    },
    Api {
        name: "GraphHopper",
        prefix: "/graphhopper",
        docs: "https://docs.graphhopper.com/openapi/routing",
        gets: &[
            "/route?point=50.8467,4.3525&point=50.8606,4.3617&profile=car&points_encoded=false",
            "/route?point=50.8467,4.3525&point=50.8606,4.3617&profile=bike&elevation=true",
            "/isochrone?point=50.8467,4.3525&profile=foot&time_limit=600&buckets=2",
            "/matrix?point=50.8467,4.3525&point=50.8606,4.3617&profile=car&out_array=times&out_array=distances",
            "/info",
            "/health",
        ],
        posts: &[
            ("/route", r#"{"points":[[4.3525,50.8467],[4.3617,50.8606]],"profile":"car","points_encoded":false}"#),
            ("/matrix", r#"{"from_points":[[4.3525,50.8467]],"to_points":[[4.3617,50.8606],[4.37,50.84]],"profile":"car","out_arrays":["times","distances"]}"#),
        ],
        paths: &[],
    },
    Api {
        name: "VROOM",
        prefix: "/vroom",
        docs: "https://github.com/VROOM-Project/vroom/blob/master/docs/API.md",
        gets: &["/health"],
        posts: &[(
            "",
            r#"{"vehicles":[{"id":1,"profile":"car","start":[4.3525,50.8467],"end":[4.3525,50.8467]}],"jobs":[{"id":1,"location":[4.3617,50.8606]},{"id":2,"location":[4.37,50.84]},{"id":3,"location":[4.34,50.85]}]}"#,
        )],
        paths: &[],
    },
    Api {
        name: "openrouteservice",
        prefix: "/ors",
        docs: "https://giscience.github.io/openrouteservice/api-reference/",
        gets: &["/v2/directions/driving-car?start=4.3525,50.8467&end=4.3617,50.8606", "/v2/health", "/v2/status"],
        posts: &[
            ("/v2/directions/driving-car", r#"{"coordinates":[[4.3525,50.8467],[4.3617,50.8606]]}"#),
            ("/v2/matrix/driving-car", r#"{"locations":[[4.3525,50.8467],[4.3617,50.8606],[4.37,50.84]]}"#),
            ("/v2/isochrones/foot-walking", r#"{"locations":[[4.3525,50.8467]],"range":[300,600]}"#),
            ("/v2/snap/driving-car", r#"{"locations":[[4.3525,50.8467]],"radius":300}"#),
            (
                "/optimization",
                r#"{"vehicles":[{"id":1,"profile":"driving-car","start":[4.3525,50.8467]}],"jobs":[{"id":1,"location":[4.3617,50.8606]},{"id":2,"location":[4.37,50.84]}]}"#,
            ),
            // The last one: a server with no Relief does not show it.
            ("/v2/directions/cycling-regular/geojson", r#"{"coordinates":[[4.3525,50.8467],[4.3617,50.8606]],"elevation":true}"#),
        ],
        paths: &[],
    },
];
const TRANSIT: [Api; 1] = [Api {
    name: "MOTIS",
    prefix: "/motis",
    docs: "https://github.com/motis-project/motis/blob/master/openapi.yaml",
    gets: &[
        "/api/v6/plan?fromPlace=49.6112,6.1300&toPlace=49.4958,5.9806&maxItineraries=3",
        "/api/v6/plan?fromPlace=49.6112,6.1300&toPlace=49.4958,5.9806&transitModes=BUS&maxTransfers=1&maxItineraries=3",
        "/api/v6/one-to-all?one=49.6000,6.1335&maxTravelTime=30",
        "/api/v6/map/stops?min=49.595,6.140&max=49.605,6.120&grouped=true",
        "/api/v6/stoptimes?center=49.6000,6.1335&radius=300&n=10",
        "/attribution",
    ],
    posts: &[],
    paths: &[],
}];

/// It needs the Router and the Transit Service.
const MULTIMODAL: [Api; 1] = [Api {
    name: "Valhalla multimodal",
    prefix: "/valhalla",
    docs: "https://valhalla.github.io/valhalla/api/turn-by-turn/api-reference/",
    gets: &[
        r#"/route?json={"locations":[{"lat":49.6112,"lon":6.1300},{"lat":49.4958,"lon":5.9806}],"costing":"multimodal","alternates":2}"#,
        r#"/isochrone?json={"locations":[{"lat":49.6000,"lon":6.1335}],"costing":"multimodal","contours":[{"time":15},{"time":30}],"polygons":true}"#,
    ],
    posts: &[("/route", r#"{"locations":[{"lat":49.6112,"lon":6.1300},{"lat":49.4958,"lon":5.9806}],"costing":"multimodal"}"#)],
    paths: &[],
}];

const BASEMAP: [Api; 1] = [Api {
    name: "MapLibre",
    prefix: "/basemap",
    docs: "https://maplibre.org/maplibre-style-spec/",
    gets: &[
        "/catalog.json",
        "/tiles.json",
        "/styles/light-en.json",
        "/styles/light-en/static/6.1306,49.6106,14/600x400.png?marker=6.1306,49.6106",
        "/visibility?lat=45.8326&lon=6.8652&radius=20",
        "/line-of-sight?from=45.8326,6.8652&to=46.2074,6.1559",
    ],
    posts: &[],
    paths: &[],
}];

/// The routes of the whole server, for the operator: the probes of Kubernetes and the metrics of Prometheus.
const ATLAS: Api = Api {
    name: "Atlas",
    prefix: "",
    docs: "https://github.com/Pnex/pnex-atlas/blob/main/docs/architecture/deployment.md",
    gets: &["/context?lat=50.8467&lon=4.3525", "/health/live", "/health/ready", "/metrics"],
    posts: &[],
    paths: &["/context", "/health", "/metrics"],
};

/// The APIs of the Services that are on, one tab per product: a client of the product works with Atlas.
/// The OpenAPI document has the routes of the Geocoder: its download is for the whole page, in the header.
#[component]
pub fn ApiDoc() -> Element {
    let context = use_context::<Services>();
    let services = context.get();
    let geocoder = services.is_some_and(|s| s.geocoder);
    // `None` while the request is in flight, `Some(None)` when the Geocoder still loads its data (no `200`).
    let mut load = use_resource(move || async move {
        // Read in the resource: it starts again when the Services are known.
        if !context.get().is_some_and(|s| s.geocoder) {
            return None;
        }
        // A busy server gives `503`: ask again up to 3 times, as the Directions Tool.
        for _ in 0..3 {
            match api::get(&api::origin(), SPEC).await {
                Ok(r) if r.status == 200 => return Some(r.body),
                Ok(r) if r.status != 503 => return None,
                _ => {}
            }
        }
        None
    });
    let state = load();
    let spec = state.clone().flatten();
    let waiting = geocoder && state.is_some_and(|s| s.is_none());
    let mut tab = use_signal(|| 0usize);
    let apis: Vec<&'static Api> = services
        .map(|a: Active| {
            [
                (a.geocoder, &GEOCODER[..]),
                (a.router, &ROUTER[..]),
                (a.basemap, &BASEMAP[..]),
                (a.transit, &TRANSIT[..]),
                (a.router && a.transit, &MULTIMODAL[..]),
            ]
        })
        .into_iter()
        .flatten()
        .filter(|a| a.0)
        .flat_map(|a| a.1)
        .chain(services.map(|_| &ATLAS))
        .collect();
    let shown = apis.get(tab()).or(apis.first()).copied();
    rsx! {
        div { class: "mb-6 flex flex-wrap items-center gap-x-4 gap-y-3",
            h1 { class: "text-2xl font-semibold text-ink", {t!("api-title")} }
            if let Some(spec) = &spec {
                ui::LabelTag { name: "OpenAPI".to_string(), value: spec["openapi"].as_str().map(String::from) }
                ui::LabelTag { name: t!("api-version"), value: spec["info"]["version"].as_str().map(String::from) }
                div { class: "ml-auto flex shrink-0 gap-2",
                    a { class: ui::BTN_PRIMARY_SM, href: SPEC, download: "pnex-atlas-openapi.json", {t!("api-download")} }
                    a { class: ui::BTN_SECONDARY_SM, href: SPEC, target: "_blank", {t!("api-open")} }
                }
            }
        }
        p { class: "mb-4 max-w-3xl text-sm text-slate", {t!("api-compatible-text")} }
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
        if waiting {
            div { class: "mb-4 flex items-center gap-3",
                ui::StateMark { state: ui::State::Warn, label: t!("api-spec-loading") }
                button { class: ui::BTN_SECONDARY_SM, r#type: "button", onclick: move |_| load.restart(), {t!("api-retry")} }
            }
        }
        if let Some(api) = shown {
            Product { key: "{api.name}", api, spec, waiting }
        }
    }
}

/// The tab of one product: its base URL, its documentation, its requests, the form for its POST requests, and its
/// routes in the OpenAPI document.
#[component]
fn Product(api: &'static Api, spec: Option<Value>, waiting: bool) -> Element {
    let origin = api::origin();
    let prefix = api.prefix;
    // The heights come from the Relief of the Basemap.
    let basemap = use_context::<Services>().get().is_some_and(|s| s.basemap);
    let spec = if api.name == "Atlas" { Some(with_context(spec)) } else { spec };
    rsx! {
        section { class: "mb-6 px-4 py-3 {ui::PANEL}",
            div { class: "mb-2 flex flex-wrap items-center gap-x-3",
                code { class: "break-all font-mono text-sm text-ink", "{origin}{prefix}" }
                a { class: "ml-auto {ui::BTN_GHOST}", href: api.docs, target: "_blank", rel: "noopener", {t!("api-docs")} }
            }
            if api.name == "Atlas" {
                ul { class: "mb-3 max-w-3xl list-disc space-y-1 pl-5 text-sm text-slate",
                    li { {t!("api-atlas-context")} }
                    li { {t!("api-atlas-live")} }
                    li { {t!("api-atlas-ready")} }
                    li { {t!("api-atlas-metrics")} }
                }
            }
            for e in api.gets.iter().filter(|e| basemap || !needs_heights(e)) {
                a { key: "{e}", class: "block break-all font-mono text-xs leading-5 text-signal hover:underline", href: "{prefix}{e}", target: "_blank", "GET {prefix}{e}" }
            }
        }
        if !api.posts.is_empty() {
            Try { prefix, posts: if basemap { api.posts } else { api.posts.split(|p| needs_heights(p.0) || needs_heights(p.1)).next().unwrap_or_default() } }
        }
        if ROUTER.contains(api) || TRANSIT.contains(api) || BASEMAP.contains(api) {
            Routes { spec: params_spec(basemap), paths: std::slice::from_ref(&api.prefix), mount: "" }
        }
        if MULTIMODAL.contains(api) {
            Routes { spec: multimodal_spec(), paths: std::slice::from_ref(&api.prefix), mount: "" }
        }
        if !api.paths.is_empty() {
            match spec {
                Some(spec) => rsx! { Routes { spec, paths: api.paths, mount: if api.name.starts_with("Pelias") { api.prefix } else { "" } } },
                None if waiting => rsx! {},
                None => rsx! {},
            }
        }
    }
}

/// `PARAMS` in the form of the OpenAPI document. `heights`: the server has them.
fn params_spec(heights: bool) -> Value {
    let mut routes: Value = serde_json::from_str(PARAMS).unwrap_or_default();
    let mut paths = serde_json::Map::new();
    for (path, op) in routes.as_object_mut().into_iter().flatten() {
        let mut op = op.take();
        let place = op["in"].take();
        for p in op["parameters"].as_array_mut().into_iter().flatten() {
            let name = p[0].as_str().unwrap_or_default();
            let mut schema = json!({ "type": p[1] });
            if p[2] != "" {
                schema["default"] = p[2].clone();
            }
            *p = json!({ "name": name.trim_end_matches('*'), "required": name.ends_with('*'), "in": place, "schema": schema, "description": p[3], "example": p[4] });
        }
        if heights || !path.ends_with("/height") {
            let method = op["method"].as_str().unwrap_or("post").to_owned();
            paths.insert(path.clone(), json!({ method: op }));
        }
    }
    json!({ "paths": paths })
}

/// One list for the routes of the whole server: `/context` is in `PARAMS`, the others are in the OpenAPI document.
fn with_context(spec: Option<Value>) -> Value {
    let mut spec = spec.unwrap_or_else(|| json!({ "paths": {} }));
    spec["paths"]["/context"] = params_spec(false)["paths"]["/context"].take();
    spec
}

/// The same routes as Valhalla, with other parameters: `/multimodal` is before their path in the table.
fn multimodal_spec() -> Value {
    let paths = params_spec(false)["paths"].take();
    let own = paths.as_object().into_iter().flatten().filter_map(|(path, op)| Some((path.strip_prefix("/multimodal")?.to_owned(), op.clone())));
    json!({ "paths": own.collect::<serde_json::Map<_, _>>() })
}

fn needs_heights(example: &str) -> bool {
    example.starts_with("/height") || example.contains("elevation")
}

/// The JSON text with an indent, or the text as it is if it is not JSON.
fn pretty(text: &str) -> String {
    serde_json::from_str::<Value>(text).ok().and_then(|v| serde_json::to_string_pretty(&v).ok()).unwrap_or_else(|| text.to_string())
}

/// A POST request with a JSON body that the reader can change, and its answer next to it.
#[component]
fn Try(prefix: &'static str, posts: &'static [(&'static str, &'static str)]) -> Element {
    let mut path = use_signal(|| posts[0].0);
    let mut body = use_signal(|| pretty(posts[0].1));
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
            div { class: "flex flex-wrap items-center gap-2",
                h2 { class: "mr-2 text-sm font-semibold text-ink", {t!("api-post")} }
                span { class: "font-mono text-xs font-semibold text-signal", "POST" }
                if posts.len() > 1 {
                    select {
                        class: "w-auto font-mono {ui::INPUT}",
                        aria_label: t!("api-post"),
                        onchange: move |e| {
                            if let Some((p, b)) = posts.iter().find(|(p, _)| *p == e.value()) {
                                path.set(p);
                                body.set(pretty(b));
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
                button { class: "ml-auto {ui::BTN_PRIMARY_SM}", r#type: "submit", disabled: busy(), {t!("api-send")} }
            }
            div { class: "grid gap-3 lg:grid-cols-2",
                textarea {
                    class: "h-[28rem] resize-y font-mono text-xs {ui::INPUT}",
                    spellcheck: false,
                    aria_label: "JSON",
                    value: "{body}",
                    oninput: move |e| body.set(e.value()),
                }
                div { class: "flex h-[28rem] min-w-0 flex-col gap-2",
                    match answer() {
                        None if busy() => rsx! {},
                        None => rsx! {
                            div { class: "flex flex-1 items-center justify-center rounded-md border border-dashed border-line-strong text-sm text-slate", {t!("api-answer")} }
                        },
                        Some(Err(e)) => rsx! { ui::StateMark { state: ui::State::Alarm, label: t!("compare-error", error: e) } },
                        Some(Ok(r)) => rsx! {
                            div { class: "flex gap-2",
                                ui::LabelTag { name: "HTTP".to_string(), value: Some(r.status.to_string()) }
                                ui::LabelTag { name: "ms".to_string(), value: Some(format!("{:.0}", r.ms)) }
                            }
                            pre { class: "min-h-0 flex-1 overflow-auto rounded-md border border-line px-3 py-2 font-mono text-xs text-ink",
                                {serde_json::to_string_pretty(&r.body).unwrap_or_default()}
                            }
                        },
                    }
                }
            }
        }
    }
}

/// True if `path` is `prefix` or under it.
fn under(path: &str, prefixes: &[&str]) -> bool {
    prefixes.iter().any(|p| path == *p || path.starts_with(&format!("{p}/")))
}

/// The routes of the OpenAPI document under the prefixes of one product, readable, with a search.
#[component]
fn Routes(spec: Value, paths: &'static [&'static str], mount: &'static str) -> Element {
    // The geocoding routes first, then the others (serde_json sorts the keys).
    let mut ops: Vec<(String, String, Value)> = spec["paths"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(path, _)| under(path, paths))
        // Each route under the prefix of its product: `/v1/search` is `/pelias/v1/search`.
        .flat_map(|(path, item)| item.as_object().into_iter().flatten().map(move |(m, op)| (format!("{mount}{path}"), m.clone(), op.clone())))
        .collect();
    ops.sort_by_key(|(path, _, op)| (op["tags"][0] != "Geocoding", path.clone()));
    let mut query = use_signal(String::new);
    let q = query().trim().to_lowercase();
    let shown: Vec<_> = ops.into_iter().filter(|(path, method, op)| matches(&q, path, method, op)).collect();
    rsx! {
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
    let required = || params.iter().filter(|p| p["in"] == "query" && p["required"] == true);
    let query: Vec<String> = required().map(|p| format!("{}={}", p["name"].as_str().unwrap_or(""), enc(&example(p)))).collect();
    // No link to a request that fails.
    (!query.is_empty() && required().all(|p| !p["example"].is_null())).then(|| format!("{path}?{}", query.join("&")))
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
        t += &format!(" ({})", d.as_str().map_or_else(|| d.to_string(), str::to_owned));
    }
    t
}

#[cfg(test)]
mod tests {
    use super::{ATLAS, under, with_context};
    use serde_json::json;

    /// Each example of the Router has its route in the table, and the table has each parameter of the example.
    #[test]
    fn the_table_has_the_examples() {
        let spec = super::params_spec(true);
        for api in &super::ROUTER {
            for (path, body) in api.posts {
                let path = format!("{}{}", api.prefix, path.trim_end_matches("/geojson"));
                let found =
                    spec["paths"].as_object().unwrap().iter().find(|(p, _)| **p == path || p.strip_suffix("{profile}").is_some_and(|p| path.starts_with(p)));
                let op = found.unwrap_or_else(|| panic!("{path}")).1.as_object().unwrap().values().next().unwrap();
                let body: serde_json::Value = serde_json::from_str(body).unwrap();
                // GraphHopper: the names of `GET`.
                for key in body.as_object().unwrap().keys().filter(|_| api.prefix != "/graphhopper") {
                    assert!(op["parameters"].as_array().unwrap().iter().any(|p| p["name"] == *key), "{path} {key}");
                }
            }
        }
        let own = super::multimodal_spec();
        assert_eq!(own["paths"].as_object().unwrap().len(), 2);
        let bodies = super::MULTIMODAL[0].gets.iter().map(|e| e.split_once("?json=").unwrap()).chain(super::MULTIMODAL[0].posts.iter().copied());
        for (path, body) in bodies {
            let rows = own["paths"][format!("/valhalla{path}")]["post"]["parameters"].as_array().unwrap();
            for key in serde_json::from_str::<serde_json::Value>(body).unwrap().as_object().unwrap().keys() {
                assert!(rows.iter().any(|r| r["name"] == *key), "{path} {key}");
            }
        }
        // The examples of the other Services: `GET` with the parameters in the URL.
        for api in super::TRANSIT.iter().chain(&super::BASEMAP) {
            for (path, query) in api.gets.iter().filter_map(|e| e.split_once('?')).filter(|(p, _)| !p.contains("/static/")) {
                let rows = spec["paths"][format!("{}{path}", api.prefix)]["get"]["parameters"].as_array().unwrap_or_else(|| panic!("{path}"));
                for (name, _) in query.split('&').filter_map(|p| p.split_once('=')) {
                    assert!(rows.iter().any(|r| r["name"] == name), "{path} {name}");
                }
            }
        }
        let link = |path: &str| super::example_url(path, &spec["paths"][path]["get"]);
        assert_eq!(link("/context").unwrap(), "/context?lat=50.8467&lon=4.3525");
        assert_eq!(link("/motis/api/v6/trip"), None);
        let first = &spec["paths"]["/valhalla/route"]["post"]["parameters"][0];
        assert_eq!((&first["name"], &first["required"], &first["in"]), (&json!("locations"), &json!(true), &json!("body")));
    }

    #[test]
    fn the_routes_of_the_server_are_one_list() {
        let shown = |spec| {
            let spec = with_context(spec);
            spec["paths"].as_object().unwrap().iter().filter(|(p, op)| under(p, ATLAS.paths) && op["get"].is_object()).map(|p| p.0.clone()).collect::<Vec<_>>()
        };
        assert_eq!(shown(Some(json!({ "paths": { "/metrics": { "get": {} }, "/v1/search": { "get": {} } } }))), ["/context", "/metrics"]);
        // The server has no Geocoder, thus no OpenAPI document.
        assert_eq!(shown(None), ["/context"]);
    }

    #[test]
    fn example_url_uses_the_required_parameters() {
        let op = json!({"parameters": [
            {"name": "point.lat", "in": "query", "required": true, "example": 50.8},
            {"name": "lang", "in": "query", "required": false, "example": "fr"},
            {"name": "ids", "in": "query", "required": true, "example": "a:b:c d"}]});
        assert_eq!(super::example_url("/v1/x", &op).unwrap(), "/v1/x?point.lat=50.8&ids=a:b:c%20d");
        assert!(super::matches("reverse lat", "/v1/reverse", "get", &json!({"parameters": [{"name": "point.lat"}]})));
        assert!(!super::matches("country", "/v1/place", "get", &json!({"summary": "Places by gid"})));
        assert!(super::under("/v1/search", &["/v1"]) && super::under("/", &["/"]) && !super::under("/v1/search", &["/"]));
        assert_eq!(super::pretty(r#"{"a":1}"#), "{\n  \"a\": 1\n}");
        assert_eq!(super::schema_type(&json!({"type": "integer", "minimum": 1, "maximum": 40, "default": 10})), "integer 1…40 (10)");
    }
}
