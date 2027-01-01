//! Routes and shell: the PNeX sidebar (brand, task groups, footer), with no login and no organization.

use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::pages::{About, Analysis, ApiDoc, Basemap, Batch, Compare, Directions, Overview, Search, enc};
use crate::{api, i18n, icons, storage, theme, ui};

pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), "-beta");
pub const REPOSITORY: &str = "https://github.com/Pnex/pnex-atlas";

#[derive(Clone, Debug, PartialEq, Routable)]
#[rustfmt::skip]
pub enum Route {
    #[layout(Shell)]
        #[route("/")]
        Overview {},
        #[route("/search")]
        Search {},
        #[route("/csv")]
        Batch {},
        #[route("/directions")]
        Directions {},
        #[route("/analysis")]
        Analysis {},
        #[route("/map")]
        Basemap {},
        #[route("/compare")]
        Compare {},
        #[route("/api")]
        ApiDoc {},
        // Without this line, an unknown address shows the errors of the router.
        #[redirect("/:..rest", |rest: Vec<String>| { let _ = rest; Route::Overview {} })]
        #[route("/about")]
        About {},
}

/// The Services that are on (D92).
#[derive(Clone, Copy, PartialEq)]
pub struct Active {
    pub geocoder: bool,
    pub router: bool,
    pub basemap: bool,
    pub transit: bool,
}

/// `None` until the server responds.
#[derive(Clone, Copy)]
pub struct Services(Resource<Active>);

impl Services {
    pub fn get(&self) -> Option<Active> {
        *self.0.read()
    }
}

#[component]
fn Shell() -> Element {
    let on = |path: &'static str| async move {
        api::get(&api::origin(), path)
            .await
            // 503: the Service is on, and it loads its data.
            .is_ok_and(|r| [200, 503].contains(&r.status))
    };
    let services = use_resource(move || async move {
        Active {
            geocoder: on("/pelias/health/ready").await,
            router: on("/valhalla/health/ready").await,
            basemap: on("/basemap/health/ready").await,
            transit: on("/motis/health/ready").await,
        }
    });
    use_context_provider(|| Services(services));
    let mut drawer = use_signal(|| false);
    // A large map needs all the screen.
    let wide =
        matches!(use_route::<Route>(), Route::Search {} | Route::Batch {} | Route::Directions {} | Route::Analysis {} | Route::Basemap {} | Route::ApiDoc {});
    // The icon rail of the PNeX front, with the same stored key.
    let mut rail = use_signal(|| storage::get(storage::KEY_SIDEBAR_RAIL).as_deref() == Some("true"));
    let mut set_rail = move |on: bool| {
        rail.set(on);
        storage::set(storage::KEY_SIDEBAR_RAIL, if on { "true" } else { "false" });
    };
    rsx! {
        div { class: "min-h-screen bg-ground text-ink",
            if drawer() {
                div { class: "fixed inset-0 z-50 lg:hidden",
                    div {
                        class: "pnex-backdrop-in fixed inset-0 bg-ink/55 dark:bg-black/60",
                        onclick: move |_| drawer.set(false),
                    }
                    div { class: "pnex-drawer-in fixed inset-y-0 left-0 flex w-72 max-w-[85vw] flex-col bg-rail",
                        div { class: "flex h-16 items-center justify-between px-4",
                            Brand {}
                            button {
                                class: "inline-flex h-10 w-10 items-center justify-center rounded-md text-slate hover:bg-surface hover:text-ink",
                                aria_label: t!("common-close"),
                                onclick: move |_| drawer.set(false),
                                icons::X { class: "h-6 w-6" }
                            }
                        }
                        div { class: "flex-1 min-h-0 overflow-y-auto px-3 py-4",
                            Nav { rail: false, on_expand: |_| {}, on_navigate: move |_| drawer.set(false) }
                        }
                        Footer { rail: false, on_navigate: move |_| drawer.set(false) }
                    }
                }
            }
            div { class: if rail() { "hidden lg:fixed lg:inset-y-0 lg:flex lg:w-16 lg:flex-col lg:bg-rail lg:border-r lg:border-line" } else { "hidden lg:fixed lg:inset-y-0 lg:flex lg:w-64 lg:flex-col lg:bg-rail lg:border-r lg:border-line" },
                if rail() {
                    div { class: "flex flex-col items-center gap-1 px-3 pt-4 pb-2",
                        div { class: "relative flex h-10 w-10 items-center justify-center",
                            HeaderGerbe {}
                            img { src: asset!("/assets/logo-mark.png"), alt: "PNeX", class: "relative h-7 w-7" }
                        }
                        button {
                            class: "inline-flex h-8 w-8 items-center justify-center rounded-md text-slate hover:bg-surface hover:text-ink",
                            r#type: "button",
                            title: t!("shell-sidebar-expand"),
                            aria_label: t!("shell-sidebar-expand"),
                            onclick: move |_| set_rail(false),
                            icons::PanelLeftOpen { class: "h-5 w-5" }
                        }
                    }
                } else {
                    div { class: "relative flex h-16 items-center justify-center px-3",
                        HeaderGerbe {}
                        Brand {}
                        button {
                            class: "absolute right-2 top-2 inline-flex h-8 w-8 items-center justify-center rounded-md text-slate hover:bg-surface hover:text-ink",
                            r#type: "button",
                            title: t!("shell-sidebar-collapse"),
                            aria_label: t!("shell-sidebar-collapse"),
                            onclick: move |_| set_rail(true),
                            icons::PanelLeftClose { class: "h-4 w-4" }
                        }
                    }
                }
                div { class: "flex-1 min-h-0 overflow-y-auto px-3 py-4",
                    Nav { rail: rail(), on_expand: move |_| set_rail(false), on_navigate: |_| {} }
                }
                Footer { rail: rail(), on_navigate: |_| {} }
            }
            div { class: if rail() { "lg:pl-16" } else { "lg:pl-64" },
                div { class: "sticky top-0 z-40 flex h-16 items-center gap-3 border-b border-line bg-surface px-4 lg:hidden",
                    button {
                        class: "inline-flex h-10 w-10 items-center justify-center rounded-md text-slate hover:bg-gray-100 hover:text-ink",
                        aria_label: t!("shell-menu"),
                        onclick: move |_| drawer.set(true),
                        icons::Menu { class: "h-6 w-6" }
                    }
                    Brand {}
                }
                main { class: if wide { "px-4 py-4" } else { "mx-auto max-w-6xl px-4 py-6 sm:px-6 lg:px-8" }, Outlet::<Route> {} }
            }
        }
    }
}

/// The gerbe of PNeX behind the logo while requests are in flight. `assets/tron-gerbe.js` watches `data-pnex-gerbe`.
#[component]
fn HeaderGerbe() -> Element {
    let busy = *crate::api::IN_FLIGHT.read() > 0;
    rsx! {
        div {
            // Above the brand, as in pnex-sales: the beams cross the logo.
            class: "pointer-events-none absolute inset-0 z-[2] overflow-hidden",
            "data-pnex-gerbe": if busy { "on" } else { "off" },
            aria_hidden: "true",
        }
        if busy {
            span { class: "sr-only", role: "status", {t!("common-loading")} }
        }
    }
}

/// The PNeX logo (white variant on the night theme) and the product name.
#[component]
pub fn Brand() -> Element {
    rsx! {
        Link { to: Route::Overview {}, class: "relative flex items-center gap-2",
            img {
                src: asset!("/assets/logo.png"),
                alt: "PNeX",
                class: "h-8 w-auto dark:hidden",
            }
            img {
                src: asset!("/assets/logo-light.png"),
                alt: "PNeX",
                class: "hidden h-8 w-auto dark:block",
            }
            span { class: "text-base font-semibold text-mark", "Atlas" }
        }
    }
}

#[component]
fn Nav(rail: bool, on_expand: EventHandler<()>, on_navigate: EventHandler<()>) -> Element {
    let route = use_route::<Route>();
    let services = use_context::<Services>().get();
    let geocoder = services.is_some_and(|s| s.geocoder);
    let router = services.is_some_and(|s| s.router);
    let basemap = services.is_some_and(|s| s.basemap);
    rsx! {
        nav { class: "space-y-4",
            NavItem {
                to: Route::Overview {},
                label: t!("nav-overview"),
                active: route == Route::Overview {},
                icon: rsx! {
                    icons::Home { class: "h-5 w-5 shrink-0 text-slate" }
                },
                rail,
                on_navigate,
            }
            if rail {
                button {
                    class: "flex w-full items-center justify-center rounded-md py-2 text-slate hover:bg-surface hover:text-ink",
                    r#type: "button",
                    title: t!("nav-group-explore"),
                    aria_label: t!("nav-group-explore"),
                    onclick: move |_| on_expand.call(()),
                    icons::Compass { class: "h-5 w-5 shrink-0" }
                }
            } else {
            div { class: "space-y-0.5",
                div { class: "flex items-center gap-3 px-3 py-2 text-sm font-semibold text-ink",
                    icons::Compass { class: "h-5 w-5 shrink-0 text-slate" }
                    span { {t!("nav-group-explore")} }
                }
                if geocoder {
                    NavItem {
                        to: Route::Search {},
                        label: t!("nav-search"),
                        active: route == Route::Search {},
                        on_navigate,
                    }
                    NavItem {
                        to: Route::Batch {},
                        label: t!("nav-batch"),
                        active: route == Route::Batch {},
                        on_navigate,
                    }
                }
                if router {
                    NavItem {
                        to: Route::Directions {},
                        label: t!("nav-directions"),
                        active: route == Route::Directions {},
                        on_navigate,
                    }
                    NavItem {
                        to: Route::Analysis {},
                        label: t!("nav-analysis"),
                        active: route == Route::Analysis {},
                        on_navigate,
                    }
                }
                if basemap {
                    NavItem {
                        to: Route::Basemap {},
                        label: t!("nav-basemap"),
                        active: route == Route::Basemap {},
                        on_navigate,
                    }
                }
                if geocoder {
                    NavItem {
                        to: Route::Compare {},
                        label: t!("nav-compare"),
                        active: route == Route::Compare {},
                        on_navigate,
                    }
                }
            }
            }
            NavItem {
                to: Route::ApiDoc {},
                label: t!("nav-api"),
                active: route == Route::ApiDoc {},
                icon: rsx! {
                    icons::Book { class: "h-5 w-5 shrink-0 text-slate" }
                },
                rail,
                on_navigate,
            }
        }
    }
}

/// One menu entry. The active child entry carries the cross of the logo, the "you are here" mark.
#[component]
fn NavItem(to: Route, label: String, active: bool, icon: Option<Element>, #[props(default)] rail: bool, on_navigate: EventHandler<()>) -> Element {
    let class = match (active, icon.is_some()) {
        (true, _) if rail => "relative flex w-full items-center justify-center rounded-md py-2 bg-surface text-ink shadow-[0_0_0_1px_var(--color-line)]",
        (false, _) if rail => "relative flex w-full items-center justify-center rounded-md py-2 text-slate hover:bg-surface hover:text-ink",
        (true, true) => {
            "relative flex w-full items-center gap-3 rounded-md py-2 px-3 text-sm font-semibold bg-surface text-ink shadow-[0_0_0_1px_var(--color-line)]"
        }
        (false, true) => "relative flex w-full items-center gap-3 rounded-md py-2 px-3 text-sm text-ink hover:bg-surface",
        (true, false) => {
            "relative flex w-full items-center rounded-md py-1.5 pl-11 pr-3 text-sm font-semibold bg-surface text-ink shadow-[0_0_0_1px_var(--color-line)]"
        }
        (false, false) => "relative flex w-full items-center rounded-md py-1.5 pl-11 pr-3 text-sm text-ink hover:bg-surface",
    };
    rsx! {
        Link {
            to,
            class,
            title: if rail { "{label}" },
            aria_label: if rail { "{label}" },
            aria_current: if active { "page" } else { "false" },
            onclick: move |_| on_navigate.call(()),
            if active && icon.is_none() {
                svg {
                    class: "absolute left-5 top-1/2 h-2.5 w-2.5 -translate-y-1/2",
                    view_box: "0 0 10 10",
                    "aria-hidden": "true",
                    path {
                        d: "M1 1l8 8M9 1L1 9",
                        stroke: "var(--color-mark)",
                        "stroke-width": "2",
                        "stroke-linecap": "round",
                    }
                }
            }
            if let Some(icon) = icon {
                {icon}
            }
            if !rail {
                span { class: "truncate", "{label}" }
            }
        }
    }
}

/// The form of a new issue on GitHub, with the facts that a bug report needs. The user reads and sends it.
fn report_url(page: &str, services: Option<Active>) -> String {
    let on = services.map_or("?".into(), |s| format!("Geocoder {}, Router {}, Basemap {}, Transit {}", s.geocoder, s.router, s.basemap, s.transit));
    let body = format!(
        "**What happens?**\n\n\n**What did you expect?**\n\n\n---\n- Version: {VERSION}\n- Page: {page}\n- Services: {on}\n- Browser: {}\n",
        api::browser()
    );
    format!("{REPOSITORY}/issues/new?body={}", enc(&body))
}

/// The help and the bug report, then theme, language and version.
#[component]
fn Footer(rail: bool, on_navigate: EventHandler<()>) -> Element {
    let route = use_route::<Route>();
    let report = report_url(&route.to_string(), use_context::<Services>().get());
    let about = rsx! {
        NavItem {
            to: Route::About {},
            label: t!("nav-about"),
            active: route == Route::About {},
            icon: rsx! { icons::Help { class: "h-5 w-5 shrink-0 text-slate" } },
            rail,
            on_navigate,
        }
    };
    if rail {
        return rsx! {
            div { class: "space-y-1 border-t border-line px-3 py-4",
                {about}
                a {
                    class: "flex w-full items-center justify-center rounded-md py-2 text-slate hover:bg-surface hover:text-ink",
                    href: report,
                    target: "_blank",
                    rel: "noopener",
                    title: t!("shell-report"),
                    aria_label: t!("shell-report"),
                    icons::Bug { class: "h-5 w-5 shrink-0" }
                }
            }
        };
    }
    let mut pref = use_signal(theme::current);
    let lang = i18n::current();
    let segment = |on: bool| {
        if on {
            "flex-1 rounded px-2 py-1 text-xs font-medium bg-surface text-ink shadow-[0_0_0_1px_var(--color-line)]"
        } else {
            "flex-1 rounded px-2 py-1 text-xs font-medium text-slate hover:text-ink"
        }
    };
    rsx! {
        div { class: "space-y-3 border-t border-line px-3 py-4",
            div { class: "space-y-0.5",
                {about}
                a {
                    class: "flex w-full items-center gap-3 rounded-md px-3 py-2 text-sm text-ink hover:bg-surface",
                    href: report,
                    target: "_blank",
                    rel: "noopener",
                    icons::Bug { class: "h-5 w-5 shrink-0 text-slate" }
                    span { class: "truncate", {t!("shell-report")} }
                }
            }
            div {
                div { class: "mb-1 text-xs text-slate", {t!("theme-label")} }
                div { class: "flex gap-1 rounded-md bg-gray-100 p-0.5", role: "radiogroup",
                    for (value , key) in [("light", "theme-light"), ("dark", "theme-dark"), ("auto", "theme-auto")] {
                        button {
                            key: "{value}",
                            class: segment(pref() == value),
                            role: "radio",
                            aria_checked: if pref() == value { "true" } else { "false" },
                            onclick: move |_| {
                                theme::apply(value);
                                pref.set(theme::normalize(value));
                            },
                            {t!(key)}
                        }
                    }
                }
            }
            label { class: "block",
                span { class: "mb-1 block text-xs text-slate", {t!("language-label")} }
                select {
                    class: ui::INPUT,
                    value: "{lang}",
                    onchange: move |e| i18n::set(&e.value()),
                    option { value: "fr-FR", "Français" }
                    option { value: "en-US", "English" }
                }
            }
            ui::StateMark { state: ui::State::Warn, label: VERSION }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_of_the_server() {
        let version = format!("\nversion = \"{}\"\n", env!("CARGO_PKG_VERSION"));
        assert!(include_str!("../../geo/Cargo.toml").contains(&version), "crates/ui must have the version of crates/geo");
        assert!(include_str!("../../server/Cargo.toml").contains(&version), "crates/ui must have the version of crates/server");
        let spec = format!("\"version\": \"{}\"", env!("CARGO_PKG_VERSION"));
        assert!(include_str!("../../server/src/openapi.json").contains(&spec), "crates/ui must have the version of openapi.json");
    }

    #[test]
    fn report_is_one_parameter() {
        let url = report_url("/search", None);
        assert!(url.starts_with("https://github.com/Pnex/pnex-atlas/issues/new?body=%2A%2A"));
        assert!(url.contains(VERSION) && !url.contains([' ', '&', '#', '\n']));
    }
}
