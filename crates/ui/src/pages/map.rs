use dioxus::prelude::*;
use serde_json::Value;

/// MapLibre and its worker import each other by file name: the folder keeps the names.
const MAPLIBRE: Asset = asset!("/assets/maplibre", AssetOptions::folder());

/// The map: the Features of `body` and the asked `point`. A click gives its (lat, lon) to `on_pick`. A click on a
/// pale line gives its property `route` to `on_route`.
#[component]
pub fn Map(
    body: Option<Value>,
    point: Option<(f64, f64)>,
    center: (f64, f64),
    class: &'static str,
    on_pick: EventHandler<(f64, f64)>,
    #[props(default)] on_route: EventHandler<usize>,
) -> Element {
    use_hook(move || {
        spawn(async move {
            let mut ev = document::eval(&format!(
                r#"const m = await import("{MAPLIBRE}/map.js");
                   window.__peliasMap = {{ m, map: m.mount("pelias-map", {}, {}, (lat, lon, route) => dioxus.send([lat, lon, route])) }};
                   await new Promise(() => {{}});"#,
                center.0, center.1
            ));
            while let Ok((lat, lon, route)) = ev.recv::<(f64, f64, Option<usize>)>().await {
                match route {
                    Some(route) => on_route.call(route),
                    None => on_pick.call((lat, lon)),
                }
            }
        });
    });
    use_effect(use_reactive!(|body, point| {
        let (lat, lon) = point.map_or(("null".into(), "null".into()), |(a, o)| {
            (a.to_string(), o.to_string())
        });
        let body = body.map_or("null".into(), |b| b.to_string());
        // shortcut: retries until the map module is loaded; a failed import (no network) leaves the map empty.
        let _ = document::eval(&format!(
            "const go = () => window.__peliasMap ? window.__peliasMap.m.show(window.__peliasMap.map, {body}, {lat}, {lon}) : setTimeout(go, 100); go();"
        ));
    }));
    rsx! {
        document::Stylesheet { href: "{MAPLIBRE}/maplibre-gl.css" }
        div { id: "pelias-map", class: "{class} overflow-hidden {crate::ui::PANEL}" }
    }
}
