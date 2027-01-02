//! The public transport mode of the Directions Tool, and the departures of the Search Tool: the API of MOTIS (`docs/architecture/ui.md`, `transit.md` D164).

use dioxus::prelude::*;
use dioxus_i18n::t;
use serde_json::{Value, json};

use super::directions::{decode, distance, duration};
use super::enc;
use crate::{api, i18n, ui};

/// The name of the mode.
pub(super) const MODE: &str = "transit";

/// The journeys of one page.
const PAGE: u32 = 5;

/// `(local time, zone)` -> the UTC time. The offset of the zone at this time comes from the browser.
const TO_UTC: &str = r#"
const parts = (at) => Object.fromEntries(new Intl.DateTimeFormat('en-GB', { timeZone: zone, hourCycle: 'h23', year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit' }).formatToParts(new Date(at)).map((p) => [p.type, p.value]));
const wanted = Date.parse(when + 'Z');
let at = wanted;
// The second turn is for a time near a change of the clock.
for (let i = 0; i < 2; i++) { const p = parts(at); at += wanted - Date.parse(`${p.year}-${p.month}-${p.day}T${p.hour}:${p.minute}Z`); }
return new Date(at).toISOString().slice(0, 19) + 'Z';"#;

/// Adds the local times to the journeys: `start` and `end`, and `day` to the journeys of another day than today.
const LOCAL: &str = r#"
const clock = (at, zone) => new Intl.DateTimeFormat(lang, { timeZone: zone, hourCycle: 'h23', hour: '2-digit', minute: '2-digit' }).format(new Date(at));
const day = (at, zone) => new Intl.DateTimeFormat(lang, { timeZone: zone, weekday: 'short', day: 'numeric', month: 'short' }).format(new Date(at));
for (const i of list) {
  // A walk has the zone of the stop before it, or of the first stop.
  let last = (i.legs.flatMap((l) => [l.from, l.to]).find((p) => p.tz) || {}).tz || zone;
  const first = last;
  for (const l of i.legs) {
    l.start = clock(l.startTime, l.from.tz || last);
    last = l.to.tz || l.from.tz || last;
    l.end = clock(l.endTime, last);
  }
  i.start = clock(i.startTime, first);
  i.end = clock(i.endTime, last);
  if (day(i.startTime, first) !== day(Date.now(), first)) i.day = day(i.startTime, first);
}
return list;"#;

/// The time of the request.
#[derive(Clone, PartialEq, Default)]
pub(super) struct When {
    /// `depart` or `arrive`. Empty: now.
    pub kind: String,
    /// `2027-01-05T17:00`, in the zone of the start.
    pub at: String,
}

/// The journeys between two points `{lat, lon}`. `cursor` asks for the page before or after.
pub(super) async fn ask(ends: &[Value], when: &When, cursor: Option<&str>) -> Result<Value, String> {
    let [from, to] = ends else { return Err(t!("transit-no-stops").to_string()) };
    let place = |p: &Value| format!("{},{}", p["lat"], p["lon"]);
    let mut path = format!("/motis/api/v6/plan?fromPlace={}&toPlace={}&numItineraries={PAGE}&maxItineraries={PAGE}", place(from), place(to));
    if !when.kind.is_empty() && when.at.is_empty() {
        return Err(t!("transit-wrong-time").to_string());
    }
    let context = api::get(&api::origin(), &format!("/context?lat={}&lon={}", from["lat"], from["lon"])).await;
    // Without the zone, the journeys would be at another time than the one of the user.
    if !when.kind.is_empty() && context.as_ref().is_ok_and(|r| r.status == 503) {
        return Err(t!("directions-busy").to_string());
    }
    // No road near the start: the zone of the browser.
    let zone = context.ok().and_then(|r| r.body["time_zone"].as_str().map(str::to_owned));
    if !when.kind.is_empty() {
        let js = format!("const when = {}, zone = {} ?? Intl.DateTimeFormat().resolvedOptions().timeZone;{TO_UTC}", json!(when.at), json!(zone));
        let utc: String = document::eval(&js).join().await.map_err(|_| t!("transit-wrong-time").to_string())?;
        path += &format!("&time={}&arriveBy={}", enc(&utc), when.kind == "arrive");
    }
    if let Some(cursor) = cursor {
        path += &format!("&pageCursor={}", enc(cursor));
    }
    let r = api::get(&api::origin(), &path).await?;
    let mut body = r.body;
    match r.status {
        200 => {}
        // The timetable does not have this date.
        422 => return Err(t!("transit-no-date").to_string()),
        503 => return Err(t!("directions-busy").to_string()),
        _ => return Err(body["error"].as_str().unwrap_or("?").to_owned()),
    }
    if cursor.is_none() && journeys(&body).next().is_none() {
        return Err(t!("transit-none").to_string());
    }
    let js = format!("const list = {}, zone = {}, lang = {};{LOCAL}", body["itineraries"], json!(zone), json!(i18n::current()));
    body["itineraries"] = document::eval(&js).join().await.map_err(|e| e.to_string())?;
    Ok(body)
}

pub(super) fn journeys(body: &Value) -> impl Iterator<Item = &Value> {
    body["itineraries"].as_array().into_iter().flatten()
}

fn legs(journey: &Value) -> impl Iterator<Item = &Value> {
    journey["legs"].as_array().into_iter().flatten()
}

/// The time of the fastest journey, for the button of the mode.
pub(super) fn fastest(body: &Value) -> f64 {
    journeys(body).filter_map(|j| j["duration"].as_f64()).reduce(f64::min).unwrap_or(0.0)
}

/// Adds a page to the journeys. The result has the number of the new journeys before the old ones.
pub(super) fn merge(body: &mut Value, mut page: Value, earlier: bool) -> usize {
    let cursor = if earlier { "previousPageCursor" } else { "nextPageCursor" };
    body[cursor] = page[cursor].take();
    let (Value::Array(new), Some(old)) = (page["itineraries"].take(), body["itineraries"].as_array_mut()) else { return 0 };
    let (at, count) = if earlier { (0, new.len()) } else { (old.len(), 0) };
    old.splice(at..at, new);
    count
}

/// The lines of the selected journey in the colours of its vehicles, and its two ends, for the map.
pub(super) fn features(body: &Value, chosen: usize) -> Value {
    let Some(journey) = journeys(body).nth(chosen) else { return json!({ "features": [] }) };
    let lines = legs(journey).map(|l| {
        json!({ "type": "Feature", "geometry": { "type": "LineString", "coordinates": decode(l["legGeometry"]["points"].as_str().unwrap_or(""), 6) }, "properties": { "route": chosen, "other": false, "color": colour(l) } })
    });
    let point = |p: &Value| json!({ "type": "Feature", "geometry": { "type": "Point", "coordinates": [p["lon"], p["lat"]] }, "properties": {} });
    json!({ "features": lines.chain([point(&body["from"]), point(&body["to"])]).collect::<Vec<_>>() })
}

/// The colour of a line of the network, or a colour for a walk and for a line with no colour. It goes in a style: only `#` and hexadecimal digits.
fn colour(leg: &Value) -> String {
    match leg["routeColor"].as_str().filter(|c| c.len() == 6 && c.bytes().all(|b| b.is_ascii_hexdigit())) {
        Some(c) => format!("#{c}"),
        None if leg["mode"] == "WALK" => "#64748b".into(),
        None => "#0e7c9c".into(),
    }
}

/// Black or white, the one that is easier to read on `colour`. Some networks give a text colour that is hard to read.
fn text_colour(colour: &str) -> &'static str {
    let part = |i: usize| colour.get(i..i + 2).and_then(|c| u32::from_str_radix(c, 16).ok()).unwrap_or(0);
    if part(1) * 299 + part(3) * 587 + part(5) * 114 > 150_000 { "#000000" } else { "#ffffff" }
}

fn mode_name(mode: &str) -> String {
    match mode {
        "TRAM" => t!("transit-tram"),
        "SUBWAY" => t!("transit-subway"),
        "BUS" => t!("transit-bus"),
        "COACH" => t!("transit-coach"),
        "FERRY" => t!("transit-ferry"),
        "AIRPLANE" => t!("transit-airplane"),
        "FUNICULAR" | "AERIAL_LIFT" => t!("transit-lift"),
        "HIGHSPEED_RAIL" | "LONG_DISTANCE" | "NIGHT_RAIL" | "REGIONAL_RAIL" | "SUBURBAN" => t!("transit-train"),
        _ => t!("transit-other"),
    }
    .to_string()
}

/// `T1` in the colour of the line.
#[component]
fn Line(leg: Value) -> Element {
    let back = colour(&leg);
    let mode = mode_name(leg["mode"].as_str().unwrap_or(""));
    let name = leg["routeShortName"].as_str().filter(|n| !n.is_empty()).map_or_else(|| mode.clone(), str::to_owned);
    rsx! {
        span {
            class: "inline-block max-w-32 truncate rounded px-1.5 py-0.5 align-middle text-xs font-semibold",
            style: "background-color: {back}; color: {text_colour(&back)}",
            title: "{mode} {name}",
            "{name}"
        }
    }
}

/// The time of the journey: now, a departure or an arrival.
#[component]
pub(super) fn WhenField(when: Signal<When>, on_change: EventHandler<()>) -> Element {
    rsx! {
        div { class: "mb-4 space-y-2",
            select {
                class: ui::INPUT,
                aria_label: t!("transit-when"),
                value: "{when().kind}",
                onchange: move |e| async move {
                    let kind = e.value();
                    if !kind.is_empty() && when.peek().at.is_empty() {
                        let js = "const d = new Date(); d.setMinutes(d.getMinutes() - d.getTimezoneOffset()); return d.toISOString().slice(0, 16);";
                        when.write().at = document::eval(js).join().await.unwrap_or_default();
                    }
                    when.write().kind = kind;
                    on_change.call(());
                },
                option { value: "", {t!("transit-now")} }
                option { value: "depart", {t!("transit-depart")} }
                option { value: "arrive", {t!("transit-arrive")} }
            }
            if !when().kind.is_empty() {
                input {
                    class: ui::INPUT,
                    r#type: "datetime-local",
                    aria_label: t!("transit-time"),
                    value: "{when().at}",
                    onchange: move |e| {
                        when.write().at = e.value();
                        on_change.call(());
                    },
                }
            }
        }
    }
}

/// The list of the journeys, then the steps of the selected one.
#[component]
pub(super) fn Journeys(body: Value, chosen: Signal<usize>, waits: bool, on_page: EventHandler<bool>) -> Element {
    let selected = journeys(&body).nth(chosen()).cloned();
    rsx! {
        div { class: "border-b border-line",
            button { class: "m-1 {ui::BTN_GHOST}", r#type: "button", disabled: waits, onclick: move |_| on_page.call(true), {t!("transit-earlier")} }
            div { class: "divide-y divide-line border-y border-line", role: "radiogroup", aria_label: t!("directions-routes"),
                for (i , j) in journeys(&body).enumerate() {
                    button {
                        key: "{i}",
                        class: if chosen() == i { "flex w-full items-start gap-3 bg-signal-soft px-4 py-2.5 text-left text-sm text-ink focus-visible:outline-2 focus-visible:outline-signal" } else { "flex w-full items-start gap-3 px-4 py-2.5 text-left text-sm text-ink hover:bg-gray-50 focus-visible:outline-2 focus-visible:outline-signal" },
                        r#type: "button",
                        role: "radio",
                        aria_checked: if chosen() == i { "true" } else { "false" },
                        onclick: move |_| chosen.set(i),
                        span { class: "min-w-0 flex-1",
                            span { class: "block font-medium", {format!("{} – {}", j["start"].as_str().unwrap_or("?"), j["end"].as_str().unwrap_or("?"))} }
                            if let Some(day) = j["day"].as_str() {
                                span { class: "block text-xs text-slate", "{day}" }
                            }
                            span { class: "mt-1 flex flex-wrap gap-1",
                                for (n , leg) in legs(j).filter(|l| l["mode"] != "WALK").enumerate() {
                                    Line { key: "{n}", leg: leg.clone() }
                                }
                            }
                        }
                        span { class: "shrink-0 text-right",
                            span { class: "block font-medium", {duration(j["duration"].as_f64().unwrap_or(0.0))} }
                            span { class: "block text-xs text-slate", {t!("transit-transfers", count: j["transfers"].as_i64().unwrap_or(0))} }
                        }
                    }
                }
            }
            button { class: "m-1 {ui::BTN_GHOST}", r#type: "button", disabled: waits, onclick: move |_| on_page.call(false), {t!("transit-later")} }
        }
        if let Some(journey) = selected {
            ol { class: "divide-y divide-line",
                for (i , leg) in legs(&journey).enumerate() {
                    Step { key: "{chosen()}-{i}", leg: leg.clone() }
                }
            }
        }
        a { class: "block p-4 text-xs text-slate underline", href: "/motis/attribution", target: "_blank", {t!("transit-credits")} }
    }
}

/// One walk or one vehicle.
#[component]
fn Step(leg: Value) -> Element {
    let text = |v: &Value| v.as_str().unwrap_or("").to_owned();
    let time = duration(leg["duration"].as_f64().unwrap_or(0.0));
    let track = |place: &Value| place["track"].as_str().map(|n| t!("transit-track", number: n).to_string());
    rsx! {
        li { class: "flex items-start gap-3 px-4 py-2.5 text-sm text-ink",
            span { class: "w-12 shrink-0 tabular-nums text-slate",
                span { class: "block", {text(&leg["start"])} }
                if leg["mode"] != "WALK" {
                    span { class: "mt-7 block", {text(&leg["end"])} }
                }
            }
            if leg["mode"] == "WALK" {
                span { class: "min-w-0 flex-1",
                    if leg["to"]["stopId"].is_string() { {t!("transit-walk-to", place: text(&leg["to"]["name"]))} } else { {t!("transit-walk-end")} }
                    span { class: "block text-xs text-slate", {format!("{time}, {}", distance(leg["distance"].as_f64().unwrap_or(0.0) / 1000.0))} }
                }
            } else {
                span { class: "min-w-0 flex-1",
                    span { class: "block font-medium",
                        {text(&leg["from"]["name"])}
                        if let Some(track) = track(&leg["from"]) {
                            span { class: "font-normal text-slate", " {track}" }
                        }
                    }
                    span { class: "my-1 block text-xs text-slate",
                        Line { leg: leg.clone() }
                        {format!(" {} · {time} · ", text(&leg["headsign"]))}
                        {t!("transit-stops", count: leg["intermediateStops"].as_array().map_or(0, Vec::len) as i64 + 1)}
                    }
                    span { class: "block font-medium",
                        {text(&leg["to"]["name"])}
                        if let Some(track) = track(&leg["to"]) {
                            span { class: "font-normal text-slate", " {track}" }
                        }
                    }
                }
            }
        }
    }
}

/// Adds `clock`, the local time, to a list of stops with a time.
const CLOCKS: &str = r#"
for (const p of list) p.clock = new Intl.DateTimeFormat(lang, { timeZone: p.tz || 'UTC', hourCycle: 'h23', hour: '2-digit', minute: '2-digit' }).format(new Date(p.departure || p.arrival));
return list;"#;

async fn clocks(list: Vec<Value>) -> Vec<Value> {
    let js = format!("const list = {}, lang = {};{CLOCKS}", json!(list), json!(i18n::current()));
    document::eval(&js).join().await.unwrap_or_default()
}

/// The next departures at 300 metres or less from a point.
async fn departures(lat: String, lon: String) -> Vec<Value> {
    let path = format!("/motis/api/v6/stoptimes?center={},{}&radius=300&n=8", enc(&lat), enc(&lon));
    let Some(mut body) = api::get(&api::origin(), &path).await.ok().filter(|r| r.status == 200).map(|r| r.body) else { return Vec::new() };
    let Value::Array(mut list) = body["stopTimes"].take() else { return Vec::new() };
    let places = clocks(list.iter().map(|s| s["place"].clone()).collect()).await;
    for (stop_time, place) in list.iter_mut().zip(places) {
        stop_time["place"] = place;
    }
    list
}

/// Where the vehicle goes. Some networks give a number and not a name.
fn direction(stop_time: &Value) -> &str {
    let headsign = stop_time["headsign"].as_str().unwrap_or("");
    if headsign.chars().any(char::is_alphabetic) { headsign } else { stop_time["tripTo"]["name"].as_str().unwrap_or("") }
}

/// The stops of a trip from the stop `from`.
async fn next_stops(trip: String, from: Value) -> Vec<Value> {
    let Ok(r) = api::get(&api::origin(), &format!("/motis/api/v6/trip?tripId={}", enc(&trip))).await else { return Vec::new() };
    let leg = &r.body["legs"][0];
    let stops = std::iter::once(&leg["from"]).chain(leg["intermediateStops"].as_array().into_iter().flatten()).chain([&leg["to"]]);
    // A line can pass two times at one stop.
    let after = stops.skip_while(|s| s["stopId"] != from["stopId"] || s["departure"] != from["departure"]).skip(1);
    clocks(after.filter(|s| s.is_object()).cloned().collect()).await
}

/// The next departures near a point. A click on one of them shows its next stops.
#[component]
pub(super) fn Departures(lat: String, lon: String) -> Element {
    let mut open = use_signal(|| None::<String>);
    let list = use_resource(use_reactive!(|lat, lon| async move { departures(lat, lon).await }));
    let list = list().unwrap_or_default();
    if list.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "border-b border-line",
            h2 { class: "px-4 pt-3 pb-1 text-sm font-semibold text-ink", {t!("transit-departures")} }
            ul { class: "divide-y divide-line",
                for s in list {
                    {
                        let id = s["tripId"].as_str().unwrap_or("").to_owned();
                        // One trip can stop two times near the point.
                        let row = format!("{id}{}", s["place"]["stopId"]);
                        let shown = open().as_ref() == Some(&row);
                        rsx! {
                            li { key: "{row}",
                                button {
                                    class: "flex w-full items-start gap-3 px-4 py-2 text-left text-sm text-ink hover:bg-gray-50 focus-visible:outline-2 focus-visible:outline-signal",
                                    r#type: "button",
                                    aria_expanded: if shown { "true" } else { "false" },
                                    onclick: {
                                        let row = row.clone();
                                        move |_| open.set((!shown).then(|| row.clone()))
                                    },
                                    span { class: "shrink-0 tabular-nums text-slate", {s["place"]["clock"].as_str().unwrap_or("?")} }
                                    span { class: "min-w-0 flex-1",
                                        Line { leg: s.clone() }
                                        " {direction(&s)}"
                                        span { class: "block text-xs text-slate",
                                            {s["place"]["name"].as_str().unwrap_or("")}
                                            if let Some(track) = s["place"]["track"].as_str() {
                                                {format!(" · {}", t!("transit-track", number: track))}
                                            }
                                        }
                                    }
                                }
                                if shown {
                                    NextStops { trip: id.clone(), from: s["place"].clone() }
                                }
                            }
                        }
                    }
                }
            }
            a { class: "block px-4 py-2 text-xs text-slate underline", href: "/motis/attribution", target: "_blank", {t!("transit-credits")} }
        }
    }
}

#[component]
fn NextStops(trip: String, from: Value) -> Element {
    let stops = use_resource(use_reactive!(|trip, from| async move { next_stops(trip, from).await }));
    rsx! {
        ol { class: "pb-2 pl-10 pr-4 text-xs text-ink",
            for (i , s) in stops().unwrap_or_default().into_iter().enumerate() {
                li { key: "{i}", class: "flex gap-3 py-0.5",
                    span { class: "shrink-0 tabular-nums text-slate", {s["clock"].as_str().unwrap_or("?")} }
                    span { class: "min-w-0 flex-1", {s["name"].as_str().unwrap_or("")} }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn pages() {
        let page = |names: &[&str], before: &str, after: &str| json!({ "itineraries": names, "previousPageCursor": before, "nextPageCursor": after });
        let mut body = page(&["c", "d"], "B", "D");
        assert_eq!(super::merge(&mut body, page(&["e"], "D2", "E"), false), 0);
        assert_eq!(super::merge(&mut body, page(&["a", "b"], "A", "C"), true), 2);
        assert_eq!(body, page(&["a", "b", "c", "d", "e"], "A", "E"));
    }

    #[test]
    fn a_number_is_not_a_direction() {
        assert_eq!(super::direction(&json!({ "headsign": "866208", "tripTo": { "name": "Langon" } })), "Langon");
        assert_eq!(super::direction(&json!({ "headsign": "Gare 2", "tripTo": { "name": "Langon" } })), "Gare 2");
    }

    #[test]
    fn colours() {
        assert_eq!(super::colour(&json!({ "routeColor": "ff0000", "mode": "TRAM" })), "#ff0000");
        assert_eq!(super::colour(&json!({ "routeColor": "red;}", "mode": "TRAM" })), "#0e7c9c");
        assert_eq!(super::colour(&json!({ "mode": "WALK" })), "#64748b");
        assert_eq!((super::text_colour("#ffe000"), super::text_colour("#0e7c9c")), ("#000000", "#ffffff"));
    }

    #[test]
    fn the_map_of_the_selected_journey() {
        let journey =
            |colour: &str| json!({ "duration": 60, "legs": [{ "mode": "BUS", "routeColor": colour, "legGeometry": { "points": "qyk~_BwaoiGZNh@T" } }] });
        let body = json!({ "itineraries": [journey("111111"), journey("222222")], "from": { "lat": 1, "lon": 2 }, "to": { "lat": 3, "lon": 4 } });
        let map = super::features(&body, 1);
        assert_eq!((map["features"].as_array().unwrap().len(), &map["features"][0]["properties"]["color"]), (3, &json!("#222222")));
        assert_eq!(super::features(&body, 9)["features"], json!([]));
    }
}
