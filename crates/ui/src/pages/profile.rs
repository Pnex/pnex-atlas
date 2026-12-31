//! The heights along a route, from `/valhalla/height`. It shows nothing if the Basemap has no Relief.

use dioxus::prelude::*;
use dioxus_i18n::t;
use serde_json::json;

use super::directions::decode;
use crate::api;

/// The size of the drawing. The browser stretches it to the width of the panel.
const WIDTH: f64 = 300.0;
const HEIGHT: f64 = 80.0;

/// The zones of the pointer, from the start to the end of the route.
const ZONES: usize = 100;

#[derive(Clone, Debug, PartialEq)]
struct Heights {
    /// The distance from the start in km, the height in metres, and `[lon, lat]`.
    points: Vec<(f64, f64, [f64; 2])>,
    up: f64,
    down: f64,
    low: f64,
    high: f64,
}

impl Heights {
    fn new(points: Vec<(f64, f64, [f64; 2])>) -> Option<Heights> {
        if points.len() < 2 {
            return None;
        }
        let (up, down) = climb(points.iter().map(|p| p.1));
        let low = points.iter().map(|p| p.1).fold(f64::MAX, f64::min);
        let high = points.iter().map(|p| p.1).fold(f64::MIN, f64::max);
        Some(Heights { points, up, down, low, high })
    }

    fn length(&self) -> f64 {
        self.points.last().map_or(0.0, |p| p.0).max(0.001)
    }

    fn x(&self, km: f64) -> f64 {
        km / self.length() * WIDTH
    }

    /// 50 m at least from the bottom to the top: a flat route must not look like a mountain.
    fn y(&self, height: f64) -> f64 {
        let span = (self.high - self.low).max(50.0);
        HEIGHT - 4.0 - (height - self.low) / span * (HEIGHT - 8.0)
    }

    fn line(&self) -> String {
        self.points.iter().map(|(km, h, _)| format!("{:.1},{:.1}", self.x(*km), self.y(*h))).collect::<Vec<_>>().join(" ")
    }

    /// The nearest point to the middle of a zone.
    fn at(&self, zone: usize) -> (f64, f64, [f64; 2]) {
        let km = (zone as f64 + 0.5) / ZONES as f64 * self.length();
        let i = self.points.partition_point(|p| p.0 < km).min(self.points.len() - 1);
        let before = i.saturating_sub(1);
        if km - self.points[before].0 < self.points[i].0 - km { self.points[before] } else { self.points[i] }
    }
}

/// The total ascent and descent. A change below 5 m is the noise of the Relief.
fn climb(heights: impl Iterator<Item = f64>) -> (f64, f64) {
    let (mut up, mut down, mut last) = (0.0, 0.0, None);
    for h in heights {
        let change = h - *last.get_or_insert(h);
        if change.abs() >= 5.0 {
            if change > 0.0 {
                up += change
            } else {
                down -= change
            }
            last = Some(h);
        }
    }
    (up, down)
}

async fn heights(shape: &str, km: f64) -> Option<Heights> {
    let step = (km * 1000.0 / 500.0).max(30.0);
    let request = json!({ "encoded_polyline": shape, "range": true, "resample_distance": step });
    let r = api::post(&api::origin(), "/valhalla/height", request.to_string()).await.ok().filter(|r| r.status == 200)?;
    let line = decode(r.body["encoded_polyline"].as_str()?, 6);
    // A point with no data (`null`) goes out.
    let points = r.body["range_height"].as_array()?.iter().zip(line).filter_map(|(p, at)| Some((p[0].as_f64()? / 1000.0, p[1].as_f64()?, at)));
    Heights::new(points.collect())
}

/// Puts the red point on the map, or removes it.
fn mark(at: Option<[f64; 2]>) {
    let (lat, lon) = at.map_or(("null".into(), "null".into()), |[lon, lat]| (lat.to_string(), lon.to_string()));
    let _ = document::eval(&format!("if (window.__peliasMap) window.__peliasMap.m.mark(window.__peliasMap.map, {lat}, {lon});"));
}

#[component]
pub fn Profile(shape: String, km: f64) -> Element {
    let found = use_resource(use_reactive!(|shape, km| async move { heights(&shape, km).await }));
    let mut zone = use_signal(|| None::<usize>);
    let Some(h) = found().flatten() else { return rsx! {} };
    let line = h.line();
    let shown = zone().map(|z| h.at(z));
    let metres = |m: f64| format!("{m:.0} m");
    let summary = t!("profile-summary", up: metres(h.up), down: metres(h.down), low: metres(h.low), high: metres(h.high));
    let positions: Vec<[f64; 2]> = (0..ZONES).map(|z| h.at(z).2).collect();
    rsx! {
        figure { class: "border-b border-line p-4",
            figcaption { class: "mb-2 flex items-baseline justify-between gap-2 text-sm",
                span { class: "font-medium text-ink", {t!("profile-title")} }
                span { class: "text-xs text-slate",
                    match shown {
                        Some((km, m, _)) => rsx! { "{km:.1} km · {metres(m)}" },
                        None => rsx! { "↗ {metres(h.up)}  ↘ {metres(h.down)}" },
                    }
                }
            }
            div { class: "flex gap-2",
                div { class: "flex h-20 shrink-0 flex-col justify-between text-right text-xs leading-none text-slate", aria_hidden: "true",
                    span { {metres(h.high)} }
                    span { {metres(h.low)} }
                }
                svg {
                    class: "h-20 min-w-0 flex-1 border-b border-line-strong",
                    view_box: "0 0 {WIDTH} {HEIGHT}",
                    preserve_aspect_ratio: "none",
                    role: "img",
                    "aria-label": "{summary}",
                    onpointerleave: move |_| {
                        zone.set(None);
                        mark(None);
                    },
                    polygon { points: "0,{HEIGHT} {line} {WIDTH},{HEIGHT}", fill: "var(--color-signal)", "fill-opacity": "0.12" }
                    polyline {
                        points: "{line}",
                        fill: "none",
                        stroke: "var(--color-signal)",
                        "stroke-width": "2",
                        "stroke-linejoin": "round",
                        "vector-effect": "non-scaling-stroke",
                    }
                    if let Some((km, _, _)) = shown {
                        line {
                            x1: "{h.x(km)}",
                            x2: "{h.x(km)}",
                            y1: "0",
                            y2: "{HEIGHT}",
                            stroke: "var(--color-slate)",
                            "stroke-width": "1",
                            "vector-effect": "non-scaling-stroke",
                        }
                    }
                    for (z , at) in positions.into_iter().enumerate() {
                        rect {
                            key: "{z}",
                            x: "{z as f64 * WIDTH / ZONES as f64}",
                            y: "0",
                            width: "{WIDTH / ZONES as f64}",
                            height: "{HEIGHT}",
                            fill: "transparent",
                            onpointerenter: move |_| {
                                zone.set(Some(z));
                                mark(Some(at));
                            },
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascent_without_the_noise() {
        assert_eq!(climb([100.0, 102.0, 99.0, 120.0, 118.0, 90.0, 91.0].into_iter()), (20.0, 30.0));
    }

    #[test]
    fn the_point_below_the_pointer() {
        let h = Heights::new(vec![(0.0, 10.0, [4.0, 50.0]), (1.0, 20.0, [4.1, 50.0]), (4.0, 30.0, [4.2, 50.0])]).unwrap();
        assert_eq!((h.at(0).0, h.at(30).0, h.at(ZONES - 1).0), (0.0, 1.0, 4.0));
        assert_eq!((h.low, h.high, h.up), (10.0, 30.0, 20.0));
        // A flat route stays low in the drawing.
        assert!(h.y(30.0) > HEIGHT / 2.0);
        assert_eq!(Heights::new(vec![(0.0, 1.0, [0.0, 0.0])]), None);
    }
}
