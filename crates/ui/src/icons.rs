//! The few line icons of the shell (24 px grid, stroke 2, as the PNeX icons).

use dioxus::prelude::*;

#[component]
fn Icon(class: String, d: &'static str) -> Element {
    rsx! {
        svg {
            class,
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "2",
            "stroke-linecap": "round",
            "stroke-linejoin": "round",
            "aria-hidden": "true",
            path { d }
        }
    }
}

#[component]
pub fn Home(class: String) -> Element {
    rsx! { Icon { class, d: "M3 10.5 12 3l9 7.5V20a1 1 0 0 1-1 1h-5v-6h-6v6H4a1 1 0 0 1-1-1z" } }
}

#[component]
pub fn Compass(class: String) -> Element {
    rsx! { Icon { class, d: "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zm3.5-12.5-2 5-5 2 2-5z" } }
}

#[component]
pub fn Menu(class: String) -> Element {
    rsx! { Icon { class, d: "M4 6h16M4 12h16M4 18h16" } }
}

#[component]
pub fn X(class: String) -> Element {
    rsx! { Icon { class, d: "M18 6 6 18M6 6l12 12" } }
}

#[component]
pub fn Book(class: String) -> Element {
    rsx! { Icon { class, d: "M4 19.5A2.5 2.5 0 0 1 6.5 17H20V3H6.5A2.5 2.5 0 0 0 4 5.5zM4 19.5A2.5 2.5 0 0 0 6.5 22H20v-5" } }
}

#[component]
pub fn ChevronRight(class: String) -> Element {
    rsx! { Icon { class, d: "m9 18 6-6-6-6" } }
}

#[component]
pub fn Car(class: String) -> Element {
    rsx! { Icon { class, d: "M5 17H3v-5l2-5h11l3 5h2v5h-2M9 17h6M3 12h17M5 17a2 2 0 1 0 4 0 2 2 0 1 0-4 0M15 17a2 2 0 1 0 4 0 2 2 0 1 0-4 0" } }
}

#[component]
pub fn Motorcycle(class: String) -> Element {
    rsx! { Icon { class, d: "M8 16h5l3-5M5 13l3-3h8l3 3M14 6h3l2 7M2 16a3 3 0 1 0 6 0 3 3 0 1 0-6 0M16 16a3 3 0 1 0 6 0 3 3 0 1 0-6 0" } }
}

#[component]
pub fn Truck(class: String) -> Element {
    rsx! { Icon { class, d: "M5 17H2V6h12v11H9M14 10h4l4 4v3h-2M16 17h-2M5 17a2 2 0 1 0 4 0 2 2 0 1 0-4 0M16 17a2 2 0 1 0 4 0 2 2 0 1 0-4 0" } }
}

#[component]
pub fn Bicycle(class: String) -> Element {
    rsx! { Icon { class, d: "M6 15l4-8h5l3 8M10 7l4 8H6M9 7h2M2 15a4 4 0 1 0 8 0 4 4 0 1 0-8 0M14 15a4 4 0 1 0 8 0 4 4 0 1 0-8 0" } }
}

#[component]
pub fn Walk(class: String) -> Element {
    rsx! { Icon { class, d: "M12 8l-2 6 4 3 1 5M10 14l-1 4-3 4M12 8l-4 2-1 4M12 8l3 3 3 1M11 4a2 2 0 1 0 4 0 2 2 0 1 0-4 0" } }
}

#[component]
pub fn Swap(class: String) -> Element {
    rsx! { Icon { class, d: "M7 4v16l-3-3M7 20l3-3M17 20V4l-3 3M17 4l3 3" } }
}

#[component]
pub fn PanelLeftClose(class: String) -> Element {
    rsx! { Icon { class, d: "M3 3h18v18H3zM9 3v18M16 15l-3-3 3-3" } }
}

#[component]
pub fn PanelLeftOpen(class: String) -> Element {
    rsx! { Icon { class, d: "M3 3h18v18H3zM9 3v18M14 9l3 3-3 3" } }
}

#[component]
pub fn Help(class: String) -> Element {
    rsx! { Icon { class, d: "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM9.5 9a2.5 2.5 0 1 1 3.5 2.3c-.7.3-1 .8-1 1.7M12 16.5v.01" } }
}

#[component]
pub fn Bug(class: String) -> Element {
    rsx! { Icon { class, d: "M8 9a4 4 0 0 1 8 0v6a4 4 0 0 1-8 0zM8 9h8M12 9v10M9 5 7 3M15 5l2-2M8 12H3M21 12h-5M8 16l-4 3M16 16l4 3" } }
}

#[component]
pub fn Train(class: String) -> Element {
    rsx! { Icon { class, d: "M8 3h8a3 3 0 0 1 3 3v8a3 3 0 0 1-3 3H8a3 3 0 0 1-3-3V6a3 3 0 0 1 3-3zM5 11h14M8 17l-2 4M16 17l2 4M9 14v.01M15 14v.01" } }
}
