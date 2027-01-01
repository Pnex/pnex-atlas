//! `costing: multimodal` of `/route`: the journeys of the Transit Service in the format of Valhalla (`docs/architecture/transit.md` §3.3).

use std::collections::HashMap;
use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::{Value, json};
use valhalla::Actor;
use valhalla::proto::options::Action;

use super::Routing;
use crate::line::{Point, decode, distance, encode};
use crate::motis::{self, Transit, parse_time, show_time};

/// The phrases of `vendor/valhalla/locales` for the public transport.
static PHRASES: LazyLock<HashMap<String, Language>> =
    LazyLock::new(|| serde_json::from_str(include_str!("transit_phrases.json")).expect("transit_phrases.json is correct"));

const MILE: f64 = 1.609_344;
pub(super) const NO_PATH: &str = "No path could be found for input";
pub(super) const NOT_AVAILABLE: &str = "Failed to parse json request";

#[derive(Deserialize)]
struct Language {
    aliases: Vec<String>,
    #[serde(flatten)]
    phrases: HashMap<String, Phrase>,
}

#[derive(Deserialize)]
struct Phrase {
    phrases: HashMap<String, String>,
    #[serde(default)]
    empty_transit_name_labels: Vec<String>,
    #[serde(default)]
    transit_stop_count_labels: HashMap<String, String>,
}

impl Language {
    fn find(name: &str) -> &'static Language {
        let same = |a: &str| a.eq_ignore_ascii_case(name);
        PHRASES.iter().find(|(n, l)| same(n) || l.aliases.iter().any(|a| same(a))).map_or_else(|| &PHRASES["en-US"], |(_, l)| l)
    }

    fn text(&self, name: &str, phrase: &str, values: &[(&str, &str)]) -> String {
        let text = self.phrases.get(name).and_then(|p| p.phrases.get(phrase)).cloned().unwrap_or_default();
        values.iter().fold(text, |text, (tag, value)| text.replace(tag, value))
    }
}

/// The fields of a request that this module uses.
struct Request<'a> {
    fields: &'a Value,
    ends: [Point; 2],
    language: &'static Language,
    miles: bool,
    /// Without it, there are no Maneuvers.
    maneuvers: bool,
    clock: Clock,
}

/// The `date_time` of a request, in the time zone of its place.
pub(super) struct Clock {
    pub(super) arrive_by: bool,
    /// In seconds from 1970.
    pub(super) time: i64,
    /// shortcut: the seconds from UTC at the time of the request, for all the times; use the zone of each stop if a journey crosses
    /// a zone or a change of the summer time.
    offset: i64,
    zone: Value,
}

impl Clock {
    /// `at` gives the place for a departure (`false`) or an arrival (`true`).
    pub(super) fn new(routing: &Routing, fields: &Value, at: impl Fn(bool) -> Point) -> Result<Clock, String> {
        let date = fields.get("date_time").filter(|d| !d.is_null()).cloned().unwrap_or_else(|| json!({ "type": 0 }));
        let arrive_by = match date["type"].as_u64() {
            Some(0 | 1) => false,
            Some(2) => true,
            _ => return Err("Invalid date_type".into()),
        };
        // Valhalla checks the date, and it knows the time zone of the place.
        let at = at(arrive_by);
        let at = json!({ "lat": at[0], "lon": at[1] });
        let answer = routing
            .json(Action::Route, Actor::route, &json!({ "locations": [at, at], "costing": "pedestrian", "directions_type": "none", "date_time": date }))
            .map_err(|(_, e)| e)?;
        let known = &answer["trip"]["locations"][usize::from(arrive_by)];
        let (time, offset) = instant(known).ok_or("Date and time is invalid.  Format is YYYY-MM-DDTHH:MM")?;
        Ok(Clock { arrive_by, time, offset, zone: known["time_zone_name"].clone() })
    }
}

pub(super) fn place(location: &Value) -> Option<Point> {
    Some([location["lat"].as_f64()?, location["lon"].as_f64()?])
}

/// In m/s.
pub(super) fn speed(fields: &Value) -> f64 {
    fields["costing_options"]["pedestrian"]["walking_speed"].as_f64().unwrap_or(5.1).clamp(0.5, 25.0) / 3.6
}

/// The longest walk to a stop or from it, in metres.
pub(super) fn far(fields: &Value) -> f64 {
    fields["costing_options"]["pedestrian"]["transit_start_end_max_distance"].as_f64().unwrap_or(2415.0).max(0.0)
}

/// `Err`: a message of Valhalla, or one that starts with it.
pub(super) fn route(routing: &Routing, transit: &Transit, fields: &Value) -> Result<Value, String> {
    let request = Request::new(routing, fields)?;
    let options = &fields["costing_options"];
    let (speed, far) = (speed(fields), far(fields));
    let alternates = fields["alternates"].as_u64().unwrap_or(0).min(2) as usize;
    let text = |[lat, lon]: Point| format!("{lat},{lon}");
    let query = [
        ("fromPlace", text(request.ends[0])),
        ("toPlace", text(request.ends[1])),
        ("time", show_time(request.clock.time)),
        ("arriveBy", request.clock.arrive_by.to_string()),
        ("timetableView", "false".into()),
        ("pedestrianSpeed", speed.to_string()),
        ("maxPreTransitTime", (far / speed).to_string()),
        ("maxPostTransitTime", (far / speed).to_string()),
        ("maxDirectTime", motis::MAX_WALK.to_string()),
        ("transitModes", modes(&options["transit"])?),
        // The lines of the walks come below, with their Maneuvers.
        ("detailedLegs", "false".into()),
    ]
    .map(|(name, value)| (name.to_owned(), value));
    let answer = motis::journeys(transit, routing, &query).map_err(|e| format!("{NO_PATH}: {e}"))?;

    let mut trips: Vec<Trip> = Vec::new();
    for journey in ["direct", "itineraries"].iter().filter_map(|k| answer[k].as_array()).flatten() {
        trips.extend(request.trip(routing, journey, speed));
    }
    trips.sort_by_key(|t| if request.clock.arrive_by { (-t.start, t.end) } else { (t.end, -t.start) });
    trips.dedup_by_key(|t| (t.start, t.end));
    let mut trips = trips.iter().map(|t| json!({ "trip": request.show(t) }));
    let mut out = trips.next().ok_or(NO_PATH)?;
    let others: Vec<Value> = trips.take(alternates).collect();
    if !others.is_empty() {
        out["alternates"] = json!(others);
    }
    if !fields["id"].is_null() {
        out["id"] = fields["id"].clone();
    }
    Ok(out)
}

/// `transitModes` of MOTIS. The options of Valhalla are preferences from 0 to 1, and only 0 excludes the vehicles.
pub(super) fn modes(options: &Value) -> Result<String, String> {
    if options.get("filters").is_some() {
        return Err(format!("{NOT_AVAILABLE}: the filters of the transit costing are not available"));
    }
    let off = |name: &str| options[name].as_f64() == Some(0.0);
    let mut modes = vec!["AIRPLANE", "FERRY", "OTHER"];
    if !off("use_bus") {
        modes.extend(["BUS", "COACH"]);
    }
    if !off("use_rail") {
        modes.extend(["RAIL", "TRAM", "FUNICULAR", "AERIAL_LIFT"]);
    }
    Ok(modes.join(","))
}

/// One journey with the numbers of its Legs.
struct Trip {
    start: i64,
    end: i64,
    maneuvers: Vec<Value>,
    line: Vec<Point>,
    /// In the unit of the request.
    length: f64,
}

impl Trip {
    /// Adds the points of a Leg. It gives the index where its first Maneuver starts, and the one of its first point: the line has no hole.
    fn add(&mut self, line: &[Point]) -> (usize, usize) {
        let own = self.line.len();
        self.line.extend(line);
        (own.saturating_sub(1), own)
    }
}

impl Request<'_> {
    fn new<'a>(routing: &Routing, fields: &'a Value) -> Result<Request<'a>, String> {
        if fields["format"].as_str().is_some_and(|f| f != "json") {
            return Err(format!("{NOT_AVAILABLE}: multimodal has only the format json"));
        }
        let ends = match fields["locations"].as_array().map(Vec::as_slice) {
            Some([a, b]) => [place(a), place(b)],
            Some([_, _, _, ..]) => return Err("Exceeded max locations: 2 with multimodal".into()),
            _ => return Err("Insufficient number of locations provided".into()),
        };
        let [Some(from), Some(to)] = ends else { return Err("Insufficiently specified required parameter 'locations'".into()) };
        let clock = Clock::new(routing, fields, |arrive_by| if arrive_by { to } else { from })?;
        Ok(Request {
            fields,
            ends: [from, to],
            language: Language::find(fields["language"].as_str().unwrap_or("en-US")),
            miles: matches!(fields["units"].as_str(), Some("miles" | "mi")),
            maneuvers: fields["directions_type"] != "none",
            clock,
        })
    }

    fn unit(&self, metres: f64) -> f64 {
        metres / 1000.0 / if self.miles { MILE } else { 1.0 }
    }

    /// `2027-01-05T08:00`, in the time of the place.
    fn local(&self, seconds: i64) -> String {
        show_time(seconds + self.clock.offset)[..16].into()
    }

    /// The seconds from UTC, as Valhalla writes them.
    fn zone_offset(&self) -> String {
        let minutes = self.clock.offset.abs() / 60;
        format!("{}{:02}:{:02}", if self.clock.offset < 0 { '-' } else { '+' }, minutes / 60, minutes % 60)
    }

    fn trip(&self, routing: &Routing, journey: &Value, speed: f64) -> Option<Trip> {
        let time = |leg: &Value, name: &str| parse_time(leg[name].as_str()?);
        let start = time(journey, "startTime")?;
        // The wait before the first vehicle is a part of the trip, as in Valhalla.
        let start = if self.clock.arrive_by { start } else { start.min(self.clock.time) };
        let mut trip = Trip { start, end: start, maneuvers: Vec::new(), line: Vec::new(), length: 0.0 };
        let legs = journey["legs"].as_array()?;
        let mut rides = 0;
        for (i, leg) in legs.iter().enumerate() {
            if leg["mode"] == "WALK" {
                self.walk(routing, leg, speed, (i == 0, i + 1 == legs.len()), &mut trip);
            } else {
                self.ride(leg, time(leg, "endTime")?, rides > 0, &mut trip);
                rides += 1;
            }
        }
        // The start of a walk with no vehicle comes from a straight line, and the time of the Router is longer.
        if self.clock.arrive_by && rides == 0 {
            (trip.start, trip.end) = (self.clock.time - (trip.end - trip.start), self.clock.time);
        }
        Some(trip)
    }

    fn walk(&self, routing: &Routing, leg: &Value, speed: f64, (first, last): (bool, bool), trip: &mut Trip) {
        let ends = ["from", "to"].map(|k| motis::position(&leg[k]));
        let mut request = json!({
            "locations": ends.map(|[lat, lon]| json!({ "lat": lat, "lon": lon })), "costing": "pedestrian",
            "costing_options": { "pedestrian": { "walking_speed": speed * 3.6 } }, "units": if self.miles { "miles" } else { "kilometers" },
        });
        for name in ["language", "directions_type"] {
            if let Some(value) = self.fields.get(name) {
                request[name] = value.clone();
            }
        }
        let found = routing.json(Action::Route, Actor::route, &request).ok().and_then(|mut answer| {
            let leg = answer["trip"]["legs"][0].take();
            let line = decode(leg["shape"].as_str()?, 6)?;
            Some((leg["summary"]["time"].as_f64()?, leg["summary"]["length"].as_f64()?, line, leg["maneuvers"].as_array().cloned().unwrap_or_default()))
        });
        if let Some((seconds, length, line, mut maneuvers)) = found {
            // "You have arrived": only one time.
            if !last && maneuvers.len() > 1 {
                maneuvers.pop();
            }
            let (join, own) = trip.add(&line);
            for (i, mut m) in maneuvers.into_iter().enumerate() {
                for name in ["begin_shape_index", "end_shape_index"] {
                    m[name] = json!(m[name].as_u64().unwrap_or(0) as usize + own);
                }
                if i == 0 {
                    m["begin_shape_index"] = json!(join);
                }
                trip.maneuvers.push(m);
            }
            trip.length += length;
            trip.end += seconds.round() as i64;
            return;
        }
        // The Router has no path in the station.
        let (kind, phrase, stop) = match (first, last) {
            (true, _) => (33, "transit_connection_start", &leg["to"]),
            (_, true) => (35, "transit_connection_destination", &leg["from"]),
            _ => (34, "transit_connection_transfer", &leg["to"]),
        };
        let seconds = leg["duration"].as_i64().unwrap_or_default();
        let length = self.unit(leg["distance"].as_f64().unwrap_or_default());
        let (join, _) = trip.add(&ends);
        if self.maneuvers {
            let text = self.language.text(phrase, "1", &[("<TRANSIT_STOP>", stop["name"].as_str().unwrap_or_default())]);
            trip.maneuvers.push(json!({
                "type": kind, "instruction": text, "verbal_pre_transition_instruction": text, "time": seconds, "length": round(length), "cost": seconds,
                "begin_shape_index": join, "end_shape_index": trip.line.len() - 1, "travel_mode": "pedestrian", "travel_type": "foot",
            }));
        }
        trip.length += length;
        trip.end += seconds;
    }

    fn ride(&self, leg: &Value, arrival: i64, transfer: bool, trip: &mut Trip) {
        let middle = leg["intermediateStops"].as_array().into_iter().flatten();
        let stops: Vec<&Value> = std::iter::once(&leg["from"]).chain(middle).chain([&leg["to"]]).collect();
        let line = decode(leg["legGeometry"]["points"].as_str().unwrap_or_default(), 6).unwrap_or_default();
        let length = self.unit(line.windows(2).map(|w| distance(w[0], w[1])).sum());
        let (join, _) = trip.add(&line);
        // With the wait: the times of the Maneuvers have the same sum as the trip.
        // The walk of the Router can be longer than the one of the timetable.
        let seconds = (arrival - trip.end).max(0);
        trip.length += length;
        trip.end = arrival;
        if !self.maneuvers {
            return;
        }
        let (kind, travel_type) = vehicle(leg["mode"].as_str().unwrap_or_default());
        let text = |name: &str| leg[name].as_str().unwrap_or_default();
        let time = |stop: &Value, name: &str| stop[name].as_str().and_then(parse_time).map(|t| self.local(t)).unwrap_or_default();
        let (depart, arrive) = (time(stops[0], "departure"), time(stops[stops.len() - 1], "arrival"));
        let phrase = |name: &str| {
            let labels = &self.language.phrases[if transfer { "transit_transfer" } else { "transit" }];
            let count = stops.len() - 1;
            let name_of_line = [text("routeShortName"), text("routeLongName")].into_iter().find(|n| !n.is_empty());
            let label = labels.transit_stop_count_labels.get(if count == 1 { "one" } else { "other" });
            let values = [
                ("<TRANSIT_NAME>", name_of_line.or(labels.empty_transit_name_labels.get(kind).map(String::as_str)).unwrap_or_default()),
                ("<TRANSIT_STOP_COUNT>", &count.to_string()),
                ("<TRANSIT_STOP_COUNT_LABEL>", label.map_or("", String::as_str)),
                ("<TRANSIT_HEADSIGN>", text("headsign")),
            ];
            self.language.text(name, if text("headsign").is_empty() { "0" } else { "1" }, &values)
        };
        let at = |name: &str, stop: &Value, time: &str| {
            self.language.text(name, "1", &[("<TIME>", time.get(11..).unwrap_or_default()), ("<TRANSIT_STOP>", stop["name"].as_str().unwrap_or_default())])
        };
        let (from, to) = (stops[0], stops[stops.len() - 1]);
        let names = if transfer { ["transit_transfer", "transit_transfer_verbal"] } else { ["transit", "transit_verbal"] };
        let color = |name: &str, default: u32| u32::from_str_radix(text(name), 16).unwrap_or(default);
        let shown: Vec<Value> = stops
            .iter()
            .map(|s| {
                let mut out =
                    json!({ "type": "stop", "onestop_id": s["stopId"], "name": s["name"], "assumed_schedule": false, "lat": s["lat"], "lon": s["lon"] });
                for (name, from) in [("arrival_date_time", "arrival"), ("departure_date_time", "departure")] {
                    if s[from].is_string() {
                        out[name] = json!(time(s, from));
                    }
                }
                out
            })
            .collect();
        let mut info = json!({
            // The default colours of GTFS: black on white.
            "color": color("routeColor", 0xff_ffff), "text_color": color("routeTextColor", 0), "transit_stops": shown,
        });
        for (name, from) in [
            ("onestop_id", "routeId"),
            ("short_name", "routeShortName"),
            ("long_name", "routeLongName"),
            ("headsign", "headsign"),
            ("operator_onestop_id", "agencyId"),
            ("operator_name", "agencyName"),
            ("operator_url", "agencyUrl"),
        ] {
            if !text(from).is_empty() {
                info[name] = json!(text(from));
            }
        }
        trip.maneuvers.push(json!({
            "type": if transfer { 31 } else { 30 }, "instruction": phrase(names[0]), "verbal_pre_transition_instruction": phrase(names[1]),
            "depart_instruction": at("depart", from, &depart), "verbal_depart_instruction": at("depart_verbal", from, &depart),
            "arrive_instruction": at("arrive", to, &arrive), "verbal_arrive_instruction": at("arrive_verbal", to, &arrive),
            "time": seconds, "length": round(length), "cost": seconds, "begin_shape_index": join, "end_shape_index": trip.line.len() - 1,
            "transit_info": info, "travel_mode": "transit", "travel_type": travel_type,
        }));
    }

    /// The `trip` of Valhalla, with one Leg.
    fn show(&self, trip: &Trip) -> Value {
        let side = |i: usize, start: fn(f64, f64) -> f64| trip.line.iter().map(|p| p[i]).reduce(start).unwrap_or_default();
        let time = trip.end - trip.start;
        let summary = json!({
            "has_time_restrictions": false, "has_toll": false, "has_highway": false, "has_ferry": trip.maneuvers.iter().any(|m| m["travel_type"] == "ferry"),
            "min_lat": side(0, f64::min), "min_lon": side(1, f64::min), "max_lat": side(0, f64::max), "max_lon": side(1, f64::max),
            "time": time, "length": round(trip.length), "cost": time,
        });
        let mut leg = json!({ "summary": summary });
        if self.maneuvers {
            leg["maneuvers"] = json!(trip.maneuvers);
        }
        match self.fields["shape_format"].as_str() {
            Some("no_shape") => {}
            Some("polyline5") => leg["shape"] = json!(encode(&trip.line, 5)),
            Some("geojson") => leg["shape"] = json!({ "type": "LineString", "coordinates": trip.line.iter().map(|[lat, lon]| [lon, lat]).collect::<Vec<_>>() }),
            _ => leg["shape"] = json!(encode(&trip.line, 6)),
        }
        let locations: Vec<Value> = [trip.start, trip.end]
            .iter()
            .enumerate()
            .map(|(i, at)| {
                let [lat, lon] = self.ends[i];
                json!({
                    "type": "break", "lat": lat, "lon": lon, "date_time": self.local(*at), "time_zone_offset": self.zone_offset(),
                    "time_zone_name": self.clock.zone, "original_index": i,
                })
            })
            .collect();
        json!({
            "locations": locations, "legs": [leg], "summary": summary, "status_message": "Found route between points", "status": 0,
            "units": if self.miles { "miles" } else { "kilometers" }, "language": self.fields["language"].as_str().unwrap_or("en-US"),
        })
    }
}

fn round(length: f64) -> f64 {
    (length * 1000.0).round() / 1000.0
}

/// The time of a location of Valhalla in seconds from 1970, and its seconds from UTC.
fn instant(location: &Value) -> Option<(i64, i64)> {
    let (local, offset) = (location["date_time"].as_str()?.get(..16)?, location["time_zone_offset"].as_str()?);
    Some((parse_time(&format!("{local}{offset}"))?, parse_time(&format!("{local}Z"))? - parse_time(&format!("{local}{offset}"))?))
}

/// The position in `empty_transit_name_labels`, and the `travel_type`, for a mode of MOTIS.
fn vehicle(mode: &str) -> (usize, &'static str) {
    match mode {
        "TRAM" => (0, "tram"),
        "SUBWAY" => (1, "metro"),
        "HIGHSPEED_RAIL" | "LONG_DISTANCE" | "NIGHT_RAIL" | "REGIONAL_RAIL" | "SUBURBAN" => (2, "rail"),
        "FERRY" => (4, "ferry"),
        "AERIAL_LIFT" => (6, "gondola"),
        "FUNICULAR" => (7, "funicular"),
        _ => (3, "bus"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phrases_of_each_language() {
        for (name, language) in PHRASES.iter() {
            for phrase in ["transit", "transit_verbal", "transit_transfer", "transit_transfer_verbal"] {
                assert!(language.text(phrase, "1", &[]).contains("<TRANSIT_HEADSIGN>"), "{name} {phrase}");
            }
            assert_eq!(language.phrases["transit"].empty_transit_name_labels.len(), 8, "{name}");
            for phrase in ["depart", "depart_verbal", "arrive", "arrive_verbal"] {
                assert!(language.text(phrase, "1", &[]).contains("<TIME>"), "{name} {phrase}");
            }
        }
        assert_eq!(Language::find("fr").text("depart", "1", &[("<TIME>", "08:00"), ("<TRANSIT_STOP>", "Gare")]), "Départ : 08:00 de Gare.");
        assert!(Language::find("xx").text("transit", "0", &[]).starts_with("Take"));
    }

    #[test]
    fn the_time_of_a_place() {
        let at = |offset: &str| instant(&json!({ "date_time": "2027-01-05T08:00", "time_zone_offset": offset }));
        let utc = parse_time("2027-01-05T08:00:00Z").unwrap();
        assert_eq!(at("+01:00"), Some((utc - 3600, 3600)));
        assert_eq!(at("-03:30"), Some((utc + 12_600, -12_600)));
        assert_eq!(instant(&json!({})), None);
    }

    #[test]
    fn the_options_of_the_vehicles() {
        assert!(!modes(&json!({ "use_bus": 0 })).unwrap().contains("BUS"));
        assert!(modes(&json!({ "use_bus": 0.1 })).unwrap().contains("BUS,COACH,RAIL"));
        assert!(modes(&json!({ "filters": {} })).is_err());
    }
}
