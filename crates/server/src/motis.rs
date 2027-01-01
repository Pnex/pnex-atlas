//! D164: the Transit Service, the journeys of the public transport in the API of MOTIS (`docs/architecture/transit.md`).
//! nigiri finds the journeys between the stops, and the Router gives the walks.

use std::collections::{BTreeSet, HashMap};
use std::error::Error;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::{Extension, Path};
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Map, Value, json};
use storage::Artifact;
use transit::Timetable;
use valhalla::Actor;
use valhalla::proto::options::Action;

use crate::line::{Point, distance, encode};
use crate::live::{Live, Service, add_credits};
use crate::routing::Routing;
use crate::{count, http, metrics};

/// The nearest stops of a place that get a walk from the Router.
const MAX_STOPS: usize = 150;
/// In m/s: the default speed of Valhalla.
const WALK: f64 = 5.1 / 3.6;
/// A walk is longer than the straight line. Only for a server with no Router.
pub(crate) const DETOUR: f64 = 1.3;
/// In seconds, for one search. MOTIS has a limit for each server too.
const TIMEOUT: f64 = 20.0;
/// The largest `maxPreTransitTime`, `maxPostTransitTime`, `maxDirectTime` and `searchWindow`, in seconds.
pub(crate) const MAX_WALK: f64 = 7_200.0;
const MAX_WINDOW: f64 = 86_400.0;
/// The limits of MOTIS for one list of departures, and for its radius in metres.
const MAX_STOP_TIMES: i64 = 256;
const MAX_RADIUS: i64 = 1_000;

/// As MOTIS.
const MAX_MAP_STOPS: usize = 2_048;
/// In minutes.
const REACH: f64 = 90.0;
const MAX_REACH: f64 = 240.0;

/// The modes of MOTIS, in the order of the classes of nigiri.
const MODES: [&str; 16] = [
    "AIRPLANE",
    "HIGHSPEED_RAIL",
    "LONG_DISTANCE",
    "COACH",
    "NIGHT_RAIL",
    "RIDE_SHARING",
    "REGIONAL_RAIL",
    "SUBURBAN",
    "SUBWAY",
    "TRAM",
    "BUS",
    "FERRY",
    "ODM",
    "FUNICULAR",
    "AERIAL_LIFT",
    "OTHER",
];

struct Table {
    timetable: Timetable,
    /// The tags of the GTFS files. A stop of MOTIS is `<tag>_<id>`.
    tags: Vec<String>,
}

pub(crate) struct Transit {
    /// shortcut: no journey goes from one Artifact to the other; merge the timetables if an operator needs it.
    tables: Vec<Table>,
    credits: String,
    week: String,
    /// The timetables are files of their local folders.
    _artifacts: Vec<Arc<Artifact>>,
}

impl Service for Transit {
    const NAME: &str = "Transit";
    const ENTRIES: &[&str] = &["timetable/"];

    fn load(artifacts: &[Arc<Artifact>]) -> Result<Transit, Box<dyn Error + Send + Sync>> {
        let (mut tables, mut weeks, mut credits) = (Vec::new(), BTreeSet::new(), String::new());
        for artifact in artifacts {
            let folder = artifact.folder("timetable")?;
            // D165: the Artifacts of 2026-W53 have no real lines.
            let lines = Some(folder.join("lines.bin")).filter(|l| l.exists());
            let timetable = Timetable::open(&folder.join("timetable.bin"), lines.as_deref())?;
            tables.push(Table { timetable, tags: serde_json::from_slice(&artifact.bytes("timetable/sources.json")?)? });
            add_credits(&mut credits, &String::from_utf8(artifact.bytes("ATTRIBUTION.md")?)?);
            weeks.insert(artifact.manifest.week.as_str());
        }
        Ok(Transit { tables, credits, week: weeks.into_iter().collect::<Vec<_>>().join(","), _artifacts: artifacts.to_vec() })
    }

    fn week(&self) -> Option<&str> {
        Some(&self.week)
    }
}

pub(crate) fn router(live: Live<Transit>) -> Router {
    Router::new()
        .route("/api/{version}/plan", get(plan))
        .route("/api/{version}/stoptimes", get(stop_times))
        .route("/api/{version}/trip", get(trip))
        .route("/api/{version}/one-to-all", get(one_to_all))
        .route("/api/{version}/map/stops", get(map_stops))
        .route("/health/live", get(|| async { "ok" }))
        .route("/health/ready", get(|Extension(data): Extension<Arc<Transit>>| async move { Json(json!({ "status": "ready", "artifact": data.week })) }))
        .route("/metrics", get(|| async { metrics(&[]) }))
        .route(
            "/attribution",
            get(|Extension(data): Extension<Arc<Transit>>| async move { ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], data.credits.clone()) }),
        )
        .fallback(|| async { failure(StatusCode::NOT_FOUND, "not found") })
        .layer(axum::middleware::from_fn_with_state(live, count::<Transit>))
        .layer(axum::middleware::map_response(|mut res: Response| async {
            res.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
            res
        }))
}

fn failure(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

async fn plan(
    Extension(data): Extension<Arc<Transit>>,
    Extension(router): Extension<Option<Live<Routing>>>,
    Path(version): Path<String>,
    uri: Uri,
) -> Response {
    let version = match api_version(&version) {
        Ok(version) => version,
        Err((status, message)) => return failure(status, &message),
    };
    let routing = match loaded(router.as_ref()) {
        Ok(routing) => routing,
        Err(response) => return response,
    };
    let fields = http::query(&uri);
    match Plan::new(&fields, version, now()).and_then(|plan| plan.answer(&data, routing.as_deref())) {
        Ok(mut answer) => {
            answer["requestParameters"] = Value::Object(fields.into_iter().map(|(k, v)| (k, Value::String(v))).collect());
            Json(answer).into_response()
        }
        Err((status, message)) => failure(status, &message),
    }
}

/// The answer of `one-to-all`, for the isochrones of Valhalla.
pub(crate) fn reachable(data: &Transit, routing: &Routing, fields: &[(String, String)]) -> Result<Value, String> {
    find_reachable(data, Some(routing), fields, 6, now()).map_err(|(_, message)| message)
}

/// The answer of `plan`, for `multimodal` of Valhalla.
pub(crate) fn journeys(data: &Transit, routing: &Routing, fields: &[(String, String)]) -> Result<Value, String> {
    Plan::new(fields, 6, now()).and_then(|plan| plan.answer(data, Some(routing))).map_err(|(_, message)| message)
}

fn api_version(text: &str) -> Result<u32, Failure> {
    let version = text.strip_prefix('v').and_then(|v| v.parse().ok()).filter(|v| (1..=6).contains(v));
    version.ok_or_else(|| (StatusCode::NOT_FOUND, "the versions of this route are v1 to v6".into()))
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

fn respond(answer: Result<Value, Failure>) -> Response {
    answer.map_or_else(|(status, message)| failure(status, &message), |a| Json(a).into_response())
}

/// The Router, if it is on. `Err`: it loads its data.
fn loaded(router: Option<&Live<Routing>>) -> Result<Option<Arc<Routing>>, Response> {
    let routing = router.and_then(Live::get);
    if router.is_some() && routing.is_none() {
        let error = Json(json!({ "error": "the Router loads its data" }));
        return Err((StatusCode::SERVICE_UNAVAILABLE, [(header::RETRY_AFTER, "1")], error).into_response());
    }
    Ok(routing)
}

async fn one_to_all(
    Extension(data): Extension<Arc<Transit>>,
    Extension(router): Extension<Option<Live<Routing>>>,
    Path(version): Path<String>,
    uri: Uri,
) -> Response {
    match loaded(router.as_ref()) {
        Ok(routing) => respond(api_version(&version).and_then(|v| find_reachable(&data, routing.as_deref(), &http::query(&uri), v, now()))),
        Err(response) => response,
    }
}

/// The stops at `maxTravelTime` minutes or less from a place, or to it.
fn find_reachable(data: &Transit, routing: Option<&Routing>, fields: &[(String, String)], version: u32, now: i64) -> Result<Value, Failure> {
    let internal = |e: String| (StatusCode::INTERNAL_SERVER_ERROR, e);
    let one = value(fields, "one").ok_or_else(|| wrong("one is necessary: lat,lon or the id of a stop"))?;
    let minutes = value(fields, "maxTravelTime").map_or(Some(REACH), |v| v.parse().ok()).filter(|m| (0.0..=MAX_REACH).contains(m));
    let minutes = minutes.ok_or_else(|| wrong(format!("maxTravelTime must be a number of minutes from 0 to {MAX_REACH}")))?;
    // The other parameters are those of `plan`.
    let mut fields: Vec<_> = fields.iter().filter(|f| !["fromPlace", "toPlace", "pageCursor"].contains(&f.0.as_str())).cloned().collect();
    fields.extend(["fromPlace", "toPlace"].map(|name| (name.to_owned(), one.to_owned())));
    let plan = Plan::new(&fields, version, now)?;
    let (place, at) = plan.place(data, &plan.from, "START")?;
    let walks = Walks { routing, speed: plan.speed, detailed: false, known: HashMap::new() };
    let walk = if plan.arrive_by { plan.walks.1 } else { plan.walks.0 };
    let (mut all, mut outside, mut searched) = (Vec::new(), None, false);
    for table in &data.tables {
        let from = plan.stops(table, &walks, &plan.from, at, walk, !plan.arrive_by).map_err(internal)?;
        if from.is_empty() {
            continue;
        }
        let request = json!({
            "at": plan.time, "arrive_by": plan.arrive_by, "from": from, "max_transfers": plan.max_transfers, "max_minutes": minutes as i64, "modes": plan.classes,
        });
        match table.timetable.reach(&request) {
            Ok(found) => {
                searched = true;
                all.extend(found.iter().map(|s| json!({ "place": table.stop(&s["place"]), "duration": s["duration"], "k": s["k"] })));
            }
            Err(e) if e == transit::OUTSIDE => outside = Some(e),
            Err(e) => return Err(internal(e)),
        }
    }
    if let (false, Some(e)) = (searched, outside) {
        return Err((StatusCode::UNPROCESSABLE_ENTITY, e));
    }
    Ok(json!({ "one": place, "all": all }))
}

async fn map_stops(Extension(data): Extension<Arc<Transit>>, Path(version): Path<String>, uri: Uri) -> Response {
    respond(api_version(&version).and_then(|_| find_map_stops(&data, &http::query(&uri))))
}

/// The stops in a part of the map.
fn find_map_stops(data: &Transit, fields: &[(String, String)]) -> Result<Value, Failure> {
    let corner = |name: &str| match value(fields, name).map(end) {
        Some(End::Position(at)) => Ok(at),
        _ => Err(wrong(format!("{name} is necessary: lat,lon"))),
    };
    let (a, b) = (corner("min")?, corner("max")?);
    let modes = classes(value(fields, "modes").unwrap_or("TRANSIT")).ok_or_else(|| wrong("modes has a mode that is not correct"))?;
    let request = json!({
        "south": a[0].min(b[0]), "north": a[0].max(b[0]), "west": a[1].min(b[1]), "east": a[1].max(b[1]),
        "modes": modes, "grouped": value(fields, "grouped") == Some("true"), "max": MAX_MAP_STOPS,
    });
    let too_many = || (StatusCode::UNPROCESSABLE_ENTITY, format!("more than {MAX_MAP_STOPS} stops"));
    let mut out = Vec::new();
    for table in &data.tables {
        let found = table.timetable.in_box(&request);
        let found = found.map_err(|e| if e == transit::TOO_MANY_STOPS { too_many() } else { (StatusCode::INTERNAL_SERVER_ERROR, e) })?;
        out.extend(found.iter().map(|s| {
            let (mut stop, mask) = (table.stop(s), s["modes"].as_u64().unwrap_or_default());
            stop["modes"] = MODES.iter().enumerate().filter(|(i, _)| mask >> i & 1 == 1).map(|(_, m)| *m).collect();
            stop
        }));
    }
    if out.len() > MAX_MAP_STOPS {
        return Err(too_many());
    }
    Ok(Value::Array(out))
}

async fn trip(Extension(data): Extension<Arc<Transit>>, Path(version): Path<String>, uri: Uri) -> Response {
    respond(api_version(&version).and_then(|version| find_trip(&data, &http::query(&uri), version)))
}

/// The value of a parameter that is not empty.
fn value<'a>(fields: &'a [(String, String)], name: &str) -> Option<&'a str> {
    fields.iter().find(|f| f.0 == name).map(|f| f.1.trim()).filter(|v| !v.is_empty())
}

fn find_trip(data: &Transit, fields: &[(String, String)], version: u32) -> Result<Value, Failure> {
    let id = value(fields, "tripId").ok_or_else(|| wrong("tripId is necessary"))?;
    match data.tables.iter().find_map(|t| t.trip(id, version)) {
        Some(found) => found.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e)),
        None => Err((StatusCode::NOT_FOUND, format!("no trip {id}"))),
    }
}

async fn stop_times(Extension(data): Extension<Arc<Transit>>, Path(version): Path<String>, uri: Uri) -> Response {
    respond(api_version(&version).and_then(|_| find_stop_times(&data, &http::query(&uri), now())))
}

/// The next departures or arrivals at a stop, or near a point.
fn find_stop_times(data: &Transit, fields: &[(String, String)], now: i64) -> Result<Value, Failure> {
    let get = |name: &str| value(fields, name);
    let internal = |e: String| (StatusCode::INTERNAL_SERVER_ERROR, e);
    let number = |name: &str, max: i64| match get(name).map(str::parse::<i64>) {
        None => Ok(None),
        Some(Ok(n)) if (0..=max).contains(&n) => Ok(Some(n)),
        Some(_) => Err(wrong(format!("{name} must be a number from 0 to {max}"))),
    };
    let flag = |name: &str| match get(name) {
        None | Some("false") => Ok(false),
        Some("true") => Ok(true),
        Some(_) => Err(wrong(format!("{name} must be true or false"))),
    };
    for name in ["both", "fetchStops", "withScheduledSkippedStops"] {
        if flag(name)? {
            return Err(wrong(format!("this server does not have {name}")));
        }
    }
    let (arrive_by, exact) = (flag("arriveBy")?, flag("exactRadius")?);
    let (count, window, radius) = (number("n", MAX_STOP_TIMES)?, number("window", MAX_WINDOW as i64)?, number("radius", MAX_RADIUS)?);
    if count.is_none() && window.is_none() {
        return Err(wrong("n or window is necessary"));
    }
    let modes = classes(get("mode").unwrap_or("TRANSIT")).ok_or_else(|| wrong("mode has a mode that is not correct"))?;
    let time = get("time").map_or(Some(now), parse_time).ok_or_else(|| wrong("time must be as 2027-01-04T08:30:00Z"))?;
    let side = match get("direction") {
        None if arrive_by => "EARLIER",
        None => "LATER",
        Some(side) => side,
    };
    let (side, time) = match get("pageCursor").map(|c| c.split_once('|')) {
        None => (side, time),
        Some(cursor) => cursor.and_then(|(side, at)| Some((side, i64::from(at.parse::<u32>().ok()?)))).ok_or_else(|| wrong("pageCursor is not correct"))?,
    };
    if !["EARLIER", "LATER"].contains(&side) {
        return Err(wrong("the direction must be EARLIER or LATER"));
    }
    let earlier = side == "EARLIER";

    // The place, with the stops of each table.
    let mut place = None;
    let mut stops: Vec<(&Table, Vec<Value>)> = Vec::new();
    if let Some(id) = get("stopId") {
        if let Some((table, stop)) = data.tables.iter().find_map(|t| Some((t, t.find(id)?))) {
            let stop = stop.map_err(internal)?;
            place = Some((table.stop(&stop), position(&stop)));
            stops.push((table, vec![stop["stop"].clone()]));
        }
    }
    if place.is_none()
        && let Some(End::Position(at)) = get("center").map(end)
    {
        if radius.is_none() {
            return Err(wrong("center needs a radius"));
        }
        place = Some((json!({ "name": "center", "lat": at[0], "lon": at[1], "level": 0, "vertexType": "NORMAL" }), at));
    }
    let Some((place, at)) = place else {
        return Err(if get("stopId").is_some() {
            (StatusCode::NOT_FOUND, "no stop with this id".into())
        } else {
            wrong("stopId is necessary, or center and radius")
        });
    };
    if let Some(radius) = radius {
        for table in &data.tables {
            let near = table.timetable.near(at[0], at[1], radius as f64).map_err(internal)?;
            stops.push((table, near.iter().map(|s| s["stop"].clone()).collect()));
        }
    }

    // In minutes. A departure at 08:00 is not after 08:00:30.
    let minute = if earlier { time.div_euclid(60) } else { time.div_euclid(60) + i64::from(time.rem_euclid(60) > 0) };
    let (count, window) = (count.unwrap_or(0), window.unwrap_or(0) / 60);
    let (mut events, mut outside) = (Vec::new(), None);
    for (table, stops) in stops {
        let request = json!({
            "stops": stops, "exact": exact, "at": minute, "earlier": earlier, "arrive_by": arrive_by,
            "count": count, "window": window, "max": MAX_STOP_TIMES, "modes": modes,
        });
        match table.timetable.stop_times(&request) {
            Ok(found) => events.extend(found.into_iter().map(|e| (table, e))),
            Err(e) if e == transit::OUTSIDE => outside = Some(e),
            Err(e) if e == transit::TOO_MANY => return Err((StatusCode::UNPROCESSABLE_ENTITY, format!("more than {MAX_STOP_TIMES} stop times"))),
            Err(e) => return Err(internal(e)),
        }
    }
    if let (true, Some(e)) = (events.is_empty(), outside) {
        return Err((StatusCode::UNPROCESSABLE_ENTITY, e));
    }
    // Each table gave `count` events: the nearest ones of all stay. The same stop comes two times with `stopId` and `radius`.
    let time = |e: &(&Table, Value)| minutes(&e.1["time"]);
    events.sort_by_key(|e| (if earlier { -time(e) } else { time(e) }, e.0.trip_id(&e.1)));
    events.dedup_by(|a, b| time(a) == time(b) && a.0.trip_id(&a.1) == b.0.trip_id(&b.1));
    if let Some(limit) = (count > 0).then(|| events.get(count as usize - 1).map(time)).flatten() {
        events.retain(|e| (time(e) - minute).abs() <= window || if earlier { time(e) >= limit } else { time(e) <= limit });
    }
    events.sort_by_key(time);
    let cursor = |side: &str, event: Option<&(&Table, Value)>, step: i64| event.map_or(String::new(), |e| format!("{side}|{}", (time(e) + step) * 60));
    Ok(json!({
        "stopTimes": events.iter().filter_map(|(table, e)| table.stop_time(e)).collect::<Vec<_>>(), "place": place,
        "previousPageCursor": cursor("EARLIER", events.first(), -1), "nextPageCursor": cursor("LATER", events.last(), 1),
    }))
}

/// `2027-01-04T08:30:00+01:00`, in seconds from 1970. The query string changes `+` to a space.
pub(crate) fn parse_time(text: &str) -> Option<i64> {
    let (date, clock) = text.split_at_checked(10)?;
    let numbers = |text: &str, by: char| text.split(by).map(|n| n.parse::<u16>().ok().map(i64::from)).collect::<Option<Vec<_>>>();
    let [y, m, d] = numbers(date, '-')?[..] else { return None };
    let clock = clock.strip_prefix(['T', 't', ' '])?;
    let (clock, zone) = clock.split_at(clock.find(['Z', 'z', '+', '-', ' '])?);
    let zone = match zone.split_at(1) {
        ("Z" | "z", "") => 0,
        (sign, zone) => {
            let [h, m] = numbers(zone, ':')?[..] else { return None };
            if sign == "-" { -(h * 60 + m) } else { h * 60 + m }
        }
    };
    let clock = numbers(clock.split('.').next()?, ':')?;
    let (h, min, s) = (*clock.first()?, *clock.get(1)?, clock.get(2).copied().unwrap_or(0));
    // `date` gives the same day only for a day that exists.
    let days = transit::days(y, m, d);
    (y < 10_000 && transit::date(days) == (y, m, d) && h < 24 && min < 60 && s <= 60).then_some(days * 86_400 + h * 3600 + (min - zone) * 60 + s)
}

pub(crate) fn show_time(seconds: i64) -> String {
    let (y, m, d) = transit::date(seconds.div_euclid(86_400));
    let s = seconds.rem_euclid(86_400);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
}

/// The classes of nigiri of `transitModes`, one bit for each.
fn classes(modes: &str) -> Option<u32> {
    let one = |mode: &str| MODES.iter().position(|m| *m == mode).map(|i| 1 << i);
    modes.split(',').filter(|m| !m.is_empty()).try_fold(0, |all, mode| {
        let classes = match mode {
            "TRANSIT" => 0xffff,
            "RAIL" => ["HIGHSPEED_RAIL", "LONG_DISTANCE", "NIGHT_RAIL", "REGIONAL_RAIL", "SUBURBAN", "SUBWAY"].into_iter().filter_map(one).sum(),
            // The old names.
            "REGIONAL_FAST_RAIL" => one("REGIONAL_RAIL")?,
            "METRO" => one("SUBURBAN")?,
            "CABLE_CAR" => one("TRAM")?,
            "AREAL_LIFT" => one("AERIAL_LIFT")?,
            mode => one(mode)?,
        };
        Some(all | classes)
    })
}

enum End {
    Position(Point),
    Stop(String),
}

/// `lat,lon`, `lat,lon,level` or the id of a stop.
fn end(text: &str) -> End {
    let numbers: Option<Vec<f64>> = text.split(',').map(|n| n.trim().parse().ok()).collect();
    match numbers.as_deref() {
        Some([lat, lon] | [lat, lon, _]) if lat.abs() <= 90.0 && lon.abs() <= 180.0 => End::Position([*lat, *lon]),
        _ => End::Stop(text.to_owned()),
    }
}

type Failure = (StatusCode, String);

fn wrong(message: impl Into<String>) -> Failure {
    (StatusCode::BAD_REQUEST, message.into())
}

#[derive(Clone)]
struct Walk {
    seconds: f64,
    metres: f64,
    line: Vec<Point>,
}

struct Plan {
    from: End,
    to: End,
    /// In minutes from 1970, without the end. Equal: the user leaves or arrives at this time.
    range: (i64, i64),
    earlier: bool,
    arrive_by: bool,
    /// In minutes: the time of the direct walk.
    time: i64,
    /// In seconds.
    walks: (f64, f64),
    direct: f64,
    /// In m/s.
    speed: f64,
    max_transfers: u64,
    max_minutes: u64,
    results: u64,
    max_results: usize,
    classes: u32,
    detailed: bool,
    timetable_view: bool,
    timeout: Duration,
    version: u32,
}

impl Plan {
    fn new(fields: &[(String, String)], version: u32, now: i64) -> Result<Plan, Failure> {
        let get = |name: &str| value(fields, name);
        let number = |name: &str, default: f64, max: f64| match get(name) {
            None => Ok(default),
            Some(v) => v.parse::<f64>().ok().filter(|v| *v >= 0.0).map(|v| v.min(max)).ok_or_else(|| wrong(format!("{name} is not a positive number"))),
        };
        let flag = |name: &str, default: bool| match get(name) {
            None => Ok(default),
            Some("true") => Ok(true),
            Some("false") => Ok(false),
            Some(_) => Err(wrong(format!("{name} must be true or false"))),
        };
        let place = |name: &str| get(name).map(end).ok_or_else(|| wrong(format!("{name} is necessary: lat,lon or the id of a stop")));
        // An option that changes the journeys must not be silent.
        for (name, only) in [("preTransitModes", "WALK"), ("postTransitModes", "WALK"), ("directModes", "WALK"), ("pedestrianProfile", "FOOT")] {
            if let Some(v) = get(name).filter(|v| *v != only) {
                return Err(wrong(format!("{name}={v}: this server has only {only}")));
            }
        }
        for name in ["via", "requireBikeTransport", "requireCarTransport"] {
            if get(name).is_some_and(|v| v != "false") {
                return Err(wrong(format!("this server does not have {name}")));
            }
        }
        let time = match get("time") {
            Some(t) => parse_time(t).ok_or_else(|| wrong("time must be as 2027-01-04T08:30:00Z"))?,
            None => now,
        }
        .div_euclid(60);
        let arrive_by = flag("arriveBy", false)?;
        let timetable_view = flag("timetableView", true)?;
        let window = (number("searchWindow", 900.0, MAX_WINDOW)? / 60.0).ceil().max(1.0) as i64;
        let (range, earlier) = match get("pageCursor") {
            Some(cursor) => {
                let cursor = cursor.split_once('|').and_then(|(side, at)| Some((side, i64::from(at.parse::<u32>().ok()?) / 60)));
                match cursor {
                    Some(("LATER", at)) => ((at, at + window), false),
                    Some(("EARLIER", at)) => ((at - window, at), true),
                    _ => return Err(wrong("pageCursor is not correct")),
                }
            }
            None if !timetable_view => ((time, time), false),
            None if arrive_by => ((time + 1 - window, time + 1), true),
            None => ((time, time + window), false),
        };
        Ok(Plan {
            from: place("fromPlace")?,
            to: place("toPlace")?,
            range,
            earlier,
            arrive_by,
            time,
            walks: (number("maxPreTransitTime", 900.0, MAX_WALK)?, number("maxPostTransitTime", 900.0, MAX_WALK)?),
            direct: number("maxDirectTime", 1800.0, MAX_WALK)?,
            // The limits of Valhalla.
            speed: number("pedestrianSpeed", WALK, 7.0)?.max(0.2),
            // The limit of nigiri.
            max_transfers: number("maxTransfers", 7.0, 7.0)? as u64,
            // The limit of nigiri: 5 days.
            max_minutes: number("maxTravelTime", 7200.0, f64::INFINITY)?.min(7200.0) as u64,
            results: number("numItineraries", 5.0, 20.0)? as u64,
            max_results: number("maxItineraries", f64::INFINITY, f64::INFINITY)? as usize,
            classes: classes(get("transitModes").unwrap_or("TRANSIT")).ok_or_else(|| wrong("transitModes has a mode that is not correct"))?,
            detailed: flag("detailedLegs", true)?,
            timetable_view,
            timeout: Duration::from_secs_f64(number("timeout", TIMEOUT, TIMEOUT)?.max(1.0)),
            version,
        })
    }

    /// The `Place` of an end, and its position.
    fn place(&self, data: &Transit, end: &End, name: &str) -> Result<(Value, Point), Failure> {
        match end {
            End::Position([lat, lon]) => Ok((json!({ "name": name, "lat": lat, "lon": lon, "level": 0, "vertexType": "NORMAL" }), [*lat, *lon])),
            End::Stop(id) => {
                let stop = data.tables.iter().find_map(|t| Some(t.find(id)?.map(|s| (t.stop(&s), position(&s)))));
                let stop = stop.transpose().map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
                stop.ok_or_else(|| (StatusCode::NOT_FOUND, format!("no stop {id}, and it is not lat,lon")))
            }
        }
    }

    /// `[stop, minutes]` for the stops of a table where the vehicles start or end.
    fn stops(&self, table: &Table, walks: &Walks, end: &End, at: Point, max: f64, to_stop: bool) -> Result<Vec<Value>, String> {
        match end {
            End::Stop(id) => table.find(id).transpose().map(|s| s.iter().map(|s| json!([s["stop"], 0, true])).collect()),
            End::Position(_) => walks.near(table, at, max, to_stop),
        }
    }

    fn answer(&self, data: &Transit, routing: Option<&Routing>) -> Result<Value, Failure> {
        let internal = |e: String| (StatusCode::INTERNAL_SERVER_ERROR, e);
        let (from, to) = (self.place(data, &self.from, "START")?, self.place(data, &self.to, "END")?);
        let mut walks = Walks { routing, speed: self.speed, detailed: self.detailed, known: HashMap::new() };
        let direct: Vec<Value> =
            walks.get(from.1, to.1, self.direct).filter(|w| w.seconds <= self.direct).iter().map(|w| self.direct(&from.0, &to.0, w)).collect();

        let (mut journeys, mut outside) = (Vec::new(), None);
        // The common range of the tables: the cursors must not skip a journey.
        let mut searched: Option<(i64, i64)> = None;
        for table in &data.tables {
            let near = (
                self.stops(table, &walks, &self.from, from.1, self.walks.0, true).map_err(internal)?,
                self.stops(table, &walks, &self.to, to.1, self.walks.1, false).map_err(internal)?,
            );
            if near.0.is_empty() || near.1.is_empty() {
                continue;
            }
            let request = json!({
                "start": self.range.0, "end": self.range.1, "earlier": self.earlier, "arrive_by": self.arrive_by,
                "from": near.0, "to": near.1, "max_transfers": self.max_transfers, "max_minutes": self.max_minutes, "results": self.results, "modes": self.classes,
            });
            // The tables share the time of the request.
            let left = storage::deadline().map_or(self.timeout, |end| end.saturating_duration_since(std::time::Instant::now()));
            let mut found = match table.timetable.search(&request, self.timeout.min(left)) {
                Ok(found) => found,
                Err(e) if e == "timeout" => return Err((StatusCode::SERVICE_UNAVAILABLE, "the search takes too much time".into())),
                Err(e) if e == transit::OUTSIDE => {
                    outside = Some((StatusCode::UNPROCESSABLE_ENTITY, e));
                    continue;
                }
                Err(e) => return Err(internal(e)),
            };
            let (start, end) = (minutes(&found["from"]), minutes(&found["to"]));
            searched = Some(searched.map_or((start, end), |s| (s.0.max(start), s.1.min(end))));
            if let Value::Array(all) = found["journeys"].take() {
                journeys.extend(all.into_iter().map(|j| (table, j)));
            }
        }
        if let (None, Some(e)) = (searched, outside) {
            return Err(e);
        }
        let mut searched = searched.unwrap_or(self.range);
        self.cut(&mut journeys, &mut searched);
        journeys.sort_by_key(|(_, j)| (minutes(&j["departure"]), minutes(&j["arrival"])));
        let itineraries: Vec<Value> = journeys.iter().map(|(table, j)| self.itinerary(table, j, &from, &to, &mut walks)).collect();
        let (start, end) = searched;
        let cursor = |side: &str, at: i64| if self.timetable_view { format!("{side}|{}", at * 60) } else { String::new() };
        Ok(json!({
            "requestParameters": {}, "debugOutput": {}, "from": from.0, "to": to.0, "direct": direct, "itineraries": itineraries,
            "previousPageCursor": cursor("EARLIER", start), "nextPageCursor": cursor("LATER", end),
        }))
    }

    /// Keeps `maxItineraries` journeys, the nearest ones to the time of the request, and makes the range of the cursors shorter.
    fn cut<T>(&self, journeys: &mut Vec<(T, Value)>, range: &mut (i64, i64)) {
        let time = |j: &(T, Value)| minutes(&j.1[if self.arrive_by { "arrival" } else { "departure" }]);
        journeys.sort_by_key(|j| if self.earlier { -time(j) } else { time(j) });
        let Some(limit) = journeys.get(self.max_results.max(1)).map(time) else { return };
        // The next page starts at the first journey that is out. If all have the same time, they stay.
        if time(&journeys[0]) == limit {
            return;
        }
        journeys.retain(|j| if self.earlier { time(j) > limit } else { time(j) < limit });
        *range = if self.earlier { (limit + 1, range.1) } else { (range.0, limit) };
    }

    fn direct(&self, from: &Value, to: &Value, walk: &Walk) -> Value {
        let (seconds, time) = (walk.seconds.round() as i64, self.time * 60);
        let (start, end) = if self.arrive_by { (time - seconds, time) } else { (time, time + seconds) };
        let mut leg = new_leg(self.version, "WALK", (from.clone(), to.clone()), (start, end), &walk.line);
        leg["distance"] = json!(walk.metres.round());
        json!({ "id": "", "duration": seconds, "startTime": show_time(start), "endTime": show_time(end), "transfers": 0, "legs": [leg] })
    }

    fn itinerary(&self, table: &Table, journey: &Value, from: &(Value, Point), to: &(Value, Point), walks: &mut Walks) -> Value {
        let mut legs = Vec::new();
        for leg in journey["legs"].as_array().into_iter().flatten() {
            let times = (minutes(&leg["departure"]) * 60, minutes(&leg["arrival"]) * 60);
            if let Some(ride) = leg.get("ride") {
                legs.extend(table.ride(ride, times, self.version));
                continue;
            }
            // The place of the request is a station, and the vehicle is at one of its platforms: no walk.
            if leg.get("from").is_none() && from.0.get("stopId").is_some() || leg.get("to").is_none() && to.0.get("stopId").is_some() {
                continue;
            }
            // The two ends of the journey have no stop.
            let side = |name: &str, place: &(Value, Point)| leg.get(name).map_or_else(|| place.clone(), |s| (table.stop(s), position(s)));
            let ((a, start), (b, end)) = (side("from", from), side("to", to));
            if a.get("stopId").is_some() && a["stopId"] == b["stopId"] {
                continue;
            }
            let walk = walks.get(start, end, f64::INFINITY).unwrap_or_else(|| walks.straight(start, end));
            let mut out = new_leg(self.version, "WALK", (a, b), times, &walk.line);
            out["distance"] = json!(walk.metres.round());
            legs.push(out);
        }
        let (start, end) = (minutes(&journey["departure"]) * 60, minutes(&journey["arrival"]) * 60);
        json!({
            "id": "", "duration": end - start, "startTime": show_time(start), "endTime": show_time(end), "transfers": journey["transfers"], "legs": legs,
        })
    }
}

/// The fields of all the legs. The times are in seconds. v1 has 7 digits in its lines, the others 6.
fn new_leg(version: u32, mode: &str, (mut from, mut to): (Value, Value), (start, end): (i64, i64), line: &[Point]) -> Value {
    let (start_time, end_time) = (show_time(start), show_time(end));
    for (place, names, time) in [(&mut from, ["departure", "scheduledDeparture"], &start_time), (&mut to, ["arrival", "scheduledArrival"], &end_time)] {
        names.iter().for_each(|n| place[*n] = json!(time));
    }
    let digits = if version == 1 { 7 } else { 6 };
    json!({
        "mode": mode, "from": from, "to": to, "duration": end - start, "startTime": start_time, "endTime": end_time,
        "scheduledStartTime": start_time, "scheduledEndTime": end_time, "realTime": false, "scheduled": true,
        "legGeometry": { "points": encode(line, digits), "precision": digits, "length": line.len() },
    })
}

fn minutes(value: &Value) -> i64 {
    value.as_i64().unwrap_or_default()
}

pub(crate) fn position(stop: &Value) -> Point {
    ["lat", "lon"].map(|k| stop[k].as_f64().unwrap_or_default())
}

/// The real line of a vehicle. Where the GTFS file has none, it goes from stop to stop.
fn real_line(stops: &[Value]) -> Vec<Point> {
    let mut out = Vec::new();
    for (i, stop) in stops.iter().enumerate() {
        let part = stop["line"].as_str().and_then(|l| crate::line::decode(l, 5)).filter(|l| l.len() > 1);
        // The stop is some metres from the line: only the two ends of the ride go to it.
        if i == 0 || i + 1 == stops.len() || part.is_none() {
            out.push(position(stop));
        }
        out.extend(part.unwrap_or_default());
    }
    out.dedup();
    out
}

impl Table {
    /// The stop of an id of MOTIS. `None`: no file of this table has this tag, or this stop.
    fn find(&self, id: &str) -> Option<Result<Value, String>> {
        self.tagged(id, |source, id| self.timetable.stop(source, id).transpose())
    }

    /// The first answer of `get` for the files that can have `<tag>_<id>`.
    fn tagged<T>(&self, id: &str, get: impl Fn(usize, &str) -> Option<T>) -> Option<T> {
        // A tag can have `_`, and one tag can be the start of the other.
        self.tags.iter().enumerate().find_map(|(source, tag)| get(source, id.strip_prefix(tag.as_str())?.strip_prefix('_')?))
    }

    /// The id of MOTIS for an object of a GTFS file.
    fn id(&self, object: &Value, id: &str) -> String {
        let tag = object["source"].as_u64().and_then(|s| self.tags.get(s as usize)).map_or("", String::as_str);
        format!("{tag}_{id}")
    }

    /// `20270105_08:00_lu_12`, as in MOTIS: the day and the time of the first stop, then the id of the trip.
    fn trip_id(&self, vehicle: &Value) -> String {
        format!("{}_{}", vehicle["trip_start"].as_str().unwrap_or_default(), self.id(vehicle, vehicle["trip_id"].as_str().unwrap_or_default()))
    }

    /// Adds the line and the trip of a vehicle to a `Leg` or a `StopTime` of MOTIS.
    fn vehicle(&self, vehicle: &Value, out: &mut Value) {
        out["tripId"] = json!(self.trip_id(vehicle));
        out["routeId"] = json!(self.id(vehicle, vehicle["route_id"].as_str().unwrap_or_default()));
        out["directionId"] = vehicle["direction"].clone();
        for (name, value) in [
            ("headsign", "headsign"),
            ("agencyId", "agency_id"),
            ("agencyName", "agency"),
            ("agencyUrl", "agency_url"),
            ("routeShortName", "route"),
            ("routeLongName", "route_long"),
            ("tripShortName", "trip"),
            ("displayName", "display"),
        ] {
            out[name] = vehicle[value].clone();
        }
        for (name, value) in [("routeColor", "color"), ("routeTextColor", "text_color")] {
            if vehicle[value].as_str().is_some_and(|c| !c.is_empty()) {
                out[name] = vehicle[value].clone();
            }
        }
        if vehicle["route_type"].is_number() {
            out["routeType"] = vehicle["route_type"].clone();
        }
    }

    /// The `Leg` of a vehicle.
    fn ride(&self, ride: &Value, times: (i64, i64), version: u32) -> Option<Value> {
        let stops = ride["stops"].as_array()?;
        let [first, middle @ .., last] = &stops[..] else { return None };
        let mode = MODES.get(ride["mode"].as_u64()? as usize)?;
        let line = real_line(stops);
        let mut out = new_leg(version, mode, (self.stop(first), self.stop(last)), times, &line);
        out["intermediateStops"] = middle.iter().map(|s| self.stop(s)).collect();
        self.vehicle(ride, &mut out);
        Some(out)
    }

    /// A departure or an arrival: the `StopTime` of MOTIS.
    fn stop_time(&self, event: &Value) -> Option<Value> {
        let mut out = json!({
            "place": self.stop(&event["place"]), "mode": MODES.get(event["mode"].as_u64()? as usize)?,
            "tripFrom": self.stop(&event["first"]), "tripTo": self.stop(&event["last"]),
            "realTime": false, "cancelled": false, "tripCancelled": false, "pickupDropoffType": "NORMAL", "source": "",
            "bikesAllowed": event["bikes"],
            "wheelchairAccessible": if event["wheelchair"] == true { "ACCESSIBLE" } else { "NOT_ACCESSIBLE" },
            "reservation": if event["reservation"] == true { "COMPULSORY" } else { "NONE" },
        });
        self.vehicle(event, &mut out);
        Some(out)
    }

    /// The itinerary of a whole trip. `None`: no file of this table has this trip on this day.
    fn trip(&self, id: &str, version: u32) -> Option<Result<Value, String>> {
        let (day, rest) = id.split_once('_')?;
        let (time, id) = rest.split_once('_')?;
        if day.len() != 8 || !day.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let start = format!("{day}_{time}");
        let found = self.tagged(id, |source, id| self.timetable.trip(source, id, &start).transpose())?;
        found
            .map(|ride| {
                let stops = &ride["stops"];
                let last = stops.as_array().map_or(0, |s| s.len().saturating_sub(1));
                let times = (minutes(&stops[0]["departure"]) * 60, minutes(&stops[last]["arrival"]) * 60);
                let leg = self.ride(&ride, times, version)?;
                Some(json!({ "id": "", "duration": leg["duration"], "startTime": leg["startTime"], "endTime": leg["endTime"], "transfers": 0, "legs": [leg] }))
            })
            .transpose()
    }

    /// A `Place` of MOTIS.
    fn stop(&self, stop: &Value) -> Value {
        let mut out = Map::from_iter([
            ("name".to_owned(), stop["name"].clone()),
            ("stopId".to_owned(), json!(self.id(stop, stop["id"].as_str().unwrap_or_default()))),
            ("lat".to_owned(), stop["lat"].clone()),
            ("lon".to_owned(), stop["lon"].clone()),
            ("level".to_owned(), json!(0)),
            ("vertexType".to_owned(), json!("TRANSIT")),
        ]);
        for (name, scheduled) in [("arrival", "scheduledArrival"), ("departure", "scheduledDeparture")] {
            if let Some(m) = stop[name].as_i64() {
                out.insert(name.into(), json!(show_time(m * 60)));
                out.insert(scheduled.into(), json!(show_time(m * 60)));
            }
        }
        if let Some(zone) = stop.get("tz") {
            out.insert("tz".into(), zone.clone());
        }
        if let Some(track) = stop["track"].as_str().filter(|t| !t.is_empty()) {
            out.insert("track".into(), json!(track));
            out.insert("scheduledTrack".into(), json!(track));
        }
        Value::Object(out)
    }
}

/// The walks of one request.
struct Walks<'a> {
    routing: Option<&'a Routing>,
    speed: f64,
    /// Without it, only the times to the stops come from the Router.
    detailed: bool,
    known: HashMap<[u64; 4], Option<Walk>>,
}

impl Walks<'_> {
    fn request(&self, mut fields: Value) -> Value {
        fields["costing"] = json!("pedestrian");
        fields["costing_options"] = json!({ "pedestrian": { "walking_speed": self.speed * 3.6 } });
        fields
    }

    fn straight(&self, from: Point, to: Point) -> Walk {
        let metres = distance(from, to) * DETOUR;
        Walk { seconds: metres / self.speed, metres, line: vec![from, to] }
    }

    /// `None`: the straight line is already longer than `max` seconds, or the Router has no route.
    fn get(&mut self, from: Point, to: Point, max: f64) -> Option<Walk> {
        if distance(from, to) / self.speed > max {
            return None;
        }
        let Some(routing) = self.routing.filter(|_| self.detailed) else { return Some(self.straight(from, to)) };
        let key = [from[0], from[1], to[0], to[1]].map(f64::to_bits);
        if let Some(walk) = self.known.get(&key) {
            return walk.clone();
        }
        let request = self.request(json!({ "locations": [point(from), point(to)], "directions_type": "none", "units": "kilometers" }));
        let walk = routing.json(Action::Route, Actor::route, &request).ok().and_then(|answer| {
            let trip = &answer["trip"];
            let line = crate::line::decode(trip["legs"][0]["shape"].as_str()?, 6)?;
            Some(Walk { seconds: trip["summary"]["time"].as_f64()?, metres: trip["summary"]["length"].as_f64()? * 1000.0, line })
        });
        self.known.insert(key, walk.clone());
        walk
    }

    /// `[stop, minutes]` for the stops at `max` seconds or less.
    fn near(&self, table: &Table, at: Point, max: f64, to_stop: bool) -> Result<Vec<Value>, String> {
        let mut stops = table.timetable.near(at[0], at[1], max * self.speed)?;
        let far = |s: &Value| s["distance"].as_f64().unwrap_or_default();
        stops.sort_by(|a, b| far(a).total_cmp(&far(b)));
        stops.truncate(MAX_STOPS);
        let seconds: Vec<Option<f64>> = match self.routing {
            Some(routing) if !stops.is_empty() => {
                let (one, all) = (json!([point(at)]), stops.iter().map(|s| point(position(s))).collect::<Value>());
                let (sources, targets) = if to_stop { (one, all) } else { (all, one) };
                // An error is a place far from all the roads: it has no walk, as a stop with no route.
                let request = self.request(json!({ "sources": sources, "targets": targets }));
                let answer = routing.json(Action::SourcesToTargets, Actor::matrix, &request).unwrap_or_default();
                let rows = &answer["sources_to_targets"];
                (0..stops.len()).map(|i| if to_stop { &rows[0][i] } else { &rows[i][0] }["time"].as_f64()).collect()
            }
            _ => stops.iter().map(|s| Some(self.straight(at, position(s)).seconds)).collect(),
        };
        Ok(stops.iter().zip(seconds).filter_map(|(s, t)| Some(json!([s["stop"], (t.filter(|t| *t <= max)? / 60.0).ceil() as i64]))).collect())
    }
}

fn point([lat, lon]: Point) -> Value {
    json!({ "lat": lat, "lon": lon })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        let at = transit::days(2027, 1, 4) * 86_400 + 7 * 3600 + 30 * 60;
        for text in ["2027-01-04T07:30:00Z", "2027-01-04T08:30:00+01:00", "2027-01-04T08:30:00 01:00", "2027-01-04T07:30Z", "2027-01-04T02:00:00.000-05:30"] {
            assert_eq!(parse_time(text), Some(at), "{text}");
        }
        for text in ["", "2027-01-04", "2027-01-04T07:30:00", "2027-02-30T07:30:00Z", "2027-13-01T07:30:00Z", "2027-01-04T25:00:00Z", "é027-01-04T07:30:00Z"] {
            assert_eq!(parse_time(text), None, "{text}");
        }
        assert_eq!(show_time(at), "2027-01-04T07:30:00Z");
    }

    #[test]
    fn the_real_line_of_a_vehicle() {
        let line = |points: &[Point]| encode(points, 5);
        let stops = [
            json!({ "lat": 1.0, "lon": 1.0, "line": line(&[[1.001, 1.0], [1.5, 1.2]]) }),
            json!({ "lat": 1.501, "lon": 1.2, "line": line(&[[1.5, 1.2], [2.0, 2.0]]) }),
            json!({ "lat": 2.001, "lon": 2.0 }),
            json!({ "lat": 3.0, "lon": 3.0 }),
        ];
        assert_eq!(real_line(&stops), [[1.0, 1.0], [1.001, 1.0], [1.5, 1.2], [2.0, 2.0], [2.001, 2.0], [3.0, 3.0]]);
    }

    #[test]
    fn modes() {
        assert_eq!(classes("TRAM,BUS"), Some(1 << 9 | 1 << 10));
        assert_eq!(classes("RAIL"), classes("HIGHSPEED_RAIL,LONG_DISTANCE,NIGHT_RAIL,REGIONAL_RAIL,METRO,SUBWAY"));
        assert_eq!(classes("BIKE"), None);
    }

    /// One tram each hour from 06:00 to 19:00, A to B in 10 min and B to C in 10 min, with no Router.
    #[test]
    fn journeys_in_the_format_of_motis() {
        let dir = tempfile::tempdir().unwrap();
        let mut times = String::from("trip_id,arrival_time,departure_time,stop_id,stop_sequence\n");
        let mut trips = String::from("route_id,service_id,trip_id,trip_headsign\n");
        for h in 6..20 {
            trips += &format!("T,S,t{h},Gamma\n");
            times += &format!("t{h},{h:02}:00:00,{h:02}:00:00,A,1\nt{h},{h:02}:10:00,{h:02}:10:00,B,2\nt{h},{h:02}:20:00,{h:02}:20:00,C,3\n");
        }
        for (name, text) in [
            ("agency.txt", "agency_id,agency_name,agency_url,agency_timezone\nX,Agency,https://example.org,Etc/UTC\n"),
            ("stops.txt", "stop_id,stop_name,stop_lat,stop_lon\nA,Alpha,49.60,6.10\nB,Beta,49.65,6.13\nC,Gamma,49.70,6.20\n"),
            ("routes.txt", "route_id,agency_id,route_short_name,route_type\nT,X,T1,0\n"),
            ("calendar.txt", "service_id,monday,tuesday,wednesday,thursday,friday,saturday,sunday,start_date,end_date\nS,1,1,1,1,1,1,1,20270101,20271231\n"),
            ("trips.txt", &trips),
            ("stop_times.txt", &times),
        ] {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        let file = dir.path().join("timetable.bin");
        transit::build(&[("my_lu".into(), dir.path().to_str().unwrap().into())], "2027-01-04", 7, "Etc/UTC", &file, &dir.path().join("lines.bin")).unwrap();
        let table = Table { timetable: Timetable::open(&file, None).unwrap(), tags: vec!["my_lu".into()] };
        let data = Transit { tables: vec![table], credits: String::new(), week: String::new(), _artifacts: Vec::new() };
        let ask = |q: &str, version: u32| {
            let fields = http::query(&format!("/plan?{q}").parse().unwrap());
            Plan::new(&fields, version, parse_time("2027-01-05T07:30:00Z").unwrap()).and_then(|p| p.answer(&data, None))
        };
        let a = ask("fromPlace=49.601,6.10&toPlace=my_lu_C&numItineraries=1", 6).unwrap();
        let i = &a["itineraries"][0];
        assert_eq!((&i["startTime"], &i["endTime"], &i["transfers"]), (&json!("2027-01-05T07:58:00Z"), &json!("2027-01-05T08:20:00Z"), &json!(0)), "{a:#}");
        let (walk, ride) = (&i["legs"][0], &i["legs"][1]);
        assert_eq!((&walk["mode"], &walk["from"]["name"], &walk["to"]["stopId"]), (&json!("WALK"), &json!("START"), &json!("my_lu_A")));
        assert_eq!((&ride["mode"], &ride["routeShortName"], &ride["headsign"]), (&json!("TRAM"), &json!("T1"), &json!("Gamma")));
        assert_eq!((&ride["tripId"], &ride["intermediateStops"][0]["name"]), (&json!("20270105_08:00_my_lu_t8"), &json!("Beta")));
        assert_eq!((&ride["legGeometry"]["precision"], &ride["legGeometry"]["length"]), (&json!(6), &json!(3)));

        // The trip of the journey, from its first stop to its last one.
        let list = |q: &str| http::query(&format!("/x?{q}").parse().unwrap());
        let trip = find_trip(&data, &list("tripId=20270105_08:00_my_lu_t8"), 6).unwrap();
        assert_eq!((&trip["startTime"], &trip["legs"][0]["to"]["name"], &trip["duration"]), (&json!("2027-01-05T08:00:00Z"), &json!("Gamma"), &json!(1200)));
        // No such day, time, tag or trip.
        for id in ["20281305_08:00_my_lu_t8", "20270105_09:00_my_lu_t8", "20270105_08:00_lu_t8", "20270105_08:00_my_lu_x", "t8", ""] {
            assert_eq!(find_trip(&data, &list(&format!("tripId={id}")), 6).unwrap_err().0.as_u16() / 100, 4, "{id}");
        }

        // The departures: two pages of one have the same trams as one page of two. The last stop has no departure.
        let departures = |q: &str| find_stop_times(&data, &list(q), parse_time("2027-01-05T07:30:00Z").unwrap());
        let times = |a: &Value, side: &str| -> Vec<String> {
            a["stopTimes"].as_array().unwrap().iter().map(|s| s["place"][side].as_str().unwrap()[11..16].to_owned()).collect()
        };
        let two = departures("stopId=my_lu_B&n=2").unwrap();
        assert_eq!(times(&two, "departure"), ["08:10", "09:10"]);
        let first = &two["stopTimes"][0];
        assert_eq!((&first["tripId"], &first["tripTo"]["name"], &first["mode"]), (&json!("20270105_08:00_my_lu_t8"), &json!("Gamma"), &json!("TRAM")));
        let page = |a: &Value, side: &str| departures(&format!("stopId=my_lu_B&n=1&pageCursor={}", a[side].as_str().unwrap().replace('|', "%7C"))).unwrap();
        let one = departures("stopId=my_lu_B&n=1").unwrap();
        let next = page(&one, "nextPageCursor");
        assert_eq!((times(&next, "departure"), times(&page(&next, "previousPageCursor"), "departure")), (vec!["09:10".into()], vec!["08:10".into()]));
        assert_eq!(times(&departures("stopId=my_lu_B&n=2&arriveBy=true").unwrap(), "arrival"), ["06:10", "07:10"]);
        assert_eq!(times(&departures("stopId=my_lu_B&window=7200").unwrap(), "departure"), ["08:10", "09:10"]);
        assert_eq!(times(&departures("center=49.6501,6.13&radius=100&n=1").unwrap(), "departure"), ["08:10"]);
        // After the last tram of the day.
        assert_eq!(times(&departures("stopId=my_lu_B&n=1&time=2027-01-05T19:11:00Z").unwrap(), "departure"), ["06:10"]);
        assert_eq!(departures("stopId=my_lu_C&n=1").unwrap()["stopTimes"], json!([]));
        assert_eq!(departures("stopId=my_lu_B&n=1&mode=BUS").unwrap()["stopTimes"], json!([]));
        for (q, status) in [
            ("n=1", 400),
            ("stopId=my_lu_B", 400),
            ("stopId=my_lu_Z&n=1", 404),
            ("center=49.6,6.1&n=1", 400),
            ("stopId=my_lu_B&n=1&time=2028-01-05T09:20:00Z", 422),
            ("stopId=my_lu_B&n=999", 400),
        ] {
            assert_eq!(departures(q).unwrap_err().0.as_u16(), status, "{q}");
        }

        // The stops from A at 07:58: the tram of 08:00 is at B after 12 min.
        let reach = |q: &str| find_reachable(&data, None, &list(q), 6, 0);
        let minutes = |a: &Value| {
            a["all"].as_array().unwrap().iter().map(|s| (s["place"]["name"].as_str().unwrap().to_owned(), s["duration"].as_i64().unwrap())).collect::<Vec<_>>()
        };
        let near = |name: &str, m: i64| (name.to_owned(), m);
        assert_eq!(minutes(&reach("one=my_lu_A&time=2027-01-05T07:58:00Z").unwrap()), [near("Alpha", 0), near("Beta", 12), near("Gamma", 22)]);
        assert_eq!(minutes(&reach("one=my_lu_A&time=2027-01-05T07:58:00Z&maxTravelTime=15").unwrap()), [near("Alpha", 0), near("Beta", 12)]);
        assert_eq!(minutes(&reach("one=my_lu_C&time=2027-01-05T08:25:00Z&arriveBy=true").unwrap()), [near("Alpha", 25), near("Beta", 15), near("Gamma", 0)]);
        for (q, status) in
            [("time=2027-01-05T08:25:00Z", 400), ("one=my_lu_A&maxTravelTime=999", 400), ("one=my_lu_A&time=2029-01-05T08:25:00Z", 422), ("one=x", 404)]
        {
            assert_eq!(reach(q).unwrap_err().0.as_u16(), status, "{q}");
        }
        let map = find_map_stops(&data, &list("min=49.59,6.2&max=49.66,6.0")).unwrap();
        assert_eq!((map.as_array().unwrap().len(), &map[0]["stopId"], &map[0]["modes"]), (2, &json!("my_lu_A"), &json!(["TRAM"])));
        assert_eq!(find_map_stops(&data, &list("min=49.59,6.2&max=49.66,6.0&modes=BUS")).unwrap(), json!([]));

        // The next page starts after the last journey.
        let cursor = a["nextPageCursor"].as_str().unwrap().replace('|', "%7C");
        let next = ask(&format!("fromPlace=49.601,6.10&toPlace=my_lu_C&numItineraries=1&pageCursor={cursor}"), 1).unwrap();
        assert_eq!(next["itineraries"][0]["startTime"], "2027-01-05T08:58:00Z", "{next:#}");
        assert_eq!(next["itineraries"][0]["legs"][0]["legGeometry"]["precision"], 7);
        let before = ask("fromPlace=my_lu_A&toPlace=my_lu_C&time=2027-01-05T09:20:00Z&arriveBy=true&numItineraries=1", 6).unwrap();
        assert_eq!(before["itineraries"].as_array().unwrap().last().unwrap()["endTime"], "2027-01-05T09:20:00Z");
        // Two pages of one journey have the same trams as one page of two journeys.
        let start = |a: &Value, i: usize| a["itineraries"][i]["startTime"].clone();
        for side in ["", "&time=2027-01-05T12:30:00Z&arriveBy=true"] {
            let q = format!("fromPlace=my_lu_A&toPlace=my_lu_C{side}");
            let two = ask(&format!("{q}&maxItineraries=2"), 6).unwrap();
            let one = ask(&format!("{q}&maxItineraries=1"), 6).unwrap();
            assert_eq!((two["itineraries"].as_array().unwrap().len(), one["itineraries"].as_array().unwrap().len()), (2, 1), "{two:#}");
            let (cursor, first, second) = if side.is_empty() { ("nextPageCursor", 0, 1) } else { ("previousPageCursor", 1, 0) };
            let other = ask(&format!("{q}&maxItineraries=1&pageCursor={}", one[cursor].as_str().unwrap().replace('|', "%7C")), 6).unwrap();
            assert_eq!((start(&one, 0), start(&other, 0)), (start(&two, first), start(&two, second)), "{side}");
        }
        // The tram is not a bus. A walk of 17 minutes needs no timetable.
        assert_eq!(ask("fromPlace=my_lu_A&toPlace=my_lu_C&transitModes=BUS", 6).unwrap()["itineraries"], json!([]));
        assert_eq!(ask("fromPlace=49.60,6.10&toPlace=49.61,6.10", 6).unwrap()["direct"][0]["legs"][0]["mode"], "WALK");
        for (q, status) in [
            ("fromPlace=my_lu_A", 400),
            ("fromPlace=my_lu_Z&toPlace=my_lu_C", 404),
            ("fromPlace=my_lu_A&toPlace=my_lu_C&time=2028-01-05T09:20:00Z", 422),
            ("fromPlace=my_lu_A&toPlace=my_lu_C&directModes=BIKE", 400),
            ("fromPlace=my_lu_A&toPlace=my_lu_C&pageCursor=x", 400),
        ] {
            assert_eq!(ask(q, 6).unwrap_err().0.as_u16(), status, "{q}");
        }
    }
}
