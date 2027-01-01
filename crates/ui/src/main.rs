//! The dashboard of PNeX Atlas (`docs/architecture/ui.md`): one place for the tools that the classic Pelias stack
//! spreads over its services. Dioxus 0.7, client-side rendering, served by the server at `/ui`.
//! The shell, the tokens and the primitives come from the PNeX front (pnex-rust).

mod api;
mod app;
mod i18n;
mod icons;
mod pages;
mod storage;
mod theme;
mod ui;

use dioxus::prelude::*;

fn main() {
    dioxus::launch(App);
}

#[component]
fn App() -> Element {
    i18n::init();
    use_effect(|| theme::apply(theme::current()));
    use_effect(i18n::mark);
    rsx! {
        // In the static `<head>`: the browser has the styles before the first paint, else the icons show at full size.
        document::Stylesheet { href: asset!("/assets/tailwind.css", AssetOptions::css().with_static_head(true)) }
        document::Link { rel: "icon", href: asset!("/assets/logo.svg") }
        // The gerbe of PNeX (WebGL2) behind the logo, on each `[data-pnex-gerbe="on"]`.
        document::Script { src: asset!("/assets/tron-gerbe.js") }
        Router::<app::Route> {}
    }
}
