//! The timetables of the public transport: link to nigiri, the engine of MOTIS (`vendor/nigiri`, `transit.md` D164).
use std::ffi::{CStr, CString, c_char, c_double, c_longlong, c_uint, c_void};
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
// Only for its symbols: nigiri calls `ZSTD_decompress`.
use zstd_sys as _;

unsafe extern "C" {
    fn atlas_transit_build(request: *const c_char) -> *mut c_char;
    fn atlas_transit_open(path: *const c_char, lines: *const c_char, message: *mut *mut c_char) -> *mut c_void;
    fn atlas_transit_close(timetable: *mut c_void);
    fn atlas_transit_near(timetable: *const c_void, lat: c_double, lon: c_double, radius: c_double) -> *mut c_char;
    fn atlas_transit_stop(timetable: *const c_void, source: c_uint, id: *const c_char) -> *mut c_char;
    fn atlas_transit_trip(timetable: *const c_void, source: c_uint, id: *const c_char, start: *const c_char) -> *mut c_char;
    fn atlas_transit_stop_times(timetable: *const c_void, request: *const c_char) -> *mut c_char;
    fn atlas_transit_search(timetable: *const c_void, request: *const c_char, timeout_ms: c_longlong) -> *mut c_char;
    fn atlas_transit_box(timetable: *const c_void, request: *const c_char) -> *mut c_char;
    fn atlas_transit_reach(timetable: *const c_void, request: *const c_char) -> *mut c_char;
    fn atlas_transit_free(answer: *mut c_char);
}

/// Reads and releases an answer of the shim. `{"error": …}` is an error.
fn answer(text: *mut c_char) -> Result<Value, String> {
    // SAFETY: the shim gives a string from `strdup`, which `atlas_transit_free` releases.
    let value: Value = unsafe {
        let value = serde_json::from_slice(CStr::from_ptr(text).to_bytes());
        atlas_transit_free(text);
        value.map_err(|e| e.to_string())?
    };
    match value["error"].as_str() {
        Some(e) => Err(e.to_owned()),
        None => Ok(value),
    }
}

/// The error of a search at a date that the timetable does not have.
pub const OUTSIDE: &str = "the timetable does not have this date";

/// The error of `stop_times` for more than `max` events.
pub const TOO_MANY: &str = "too many stop times";

/// The error of `in_box` for more than `max` stops.
pub const TOO_MANY_STOPS: &str = "too many stops";

/// The number of days from 1970-01-01 to a date.
pub fn days(year: i64, month: i64, day: i64) -> i64 {
    // The year starts in March: the leap day is the last one.
    let (y, m) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    y * 365 + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + (153 * m + 2) / 5 + day - 719_469
}

/// The year, the month and the day of a number of days from 1970-01-01.
pub fn date(days: i64) -> (i64, i64, i64) {
    let mut year = 1970 + days.div_euclid(366);
    while self::days(year + 1, 1, 1) <= days {
        year += 1;
    }
    let month = (1..=12).rev().find(|&m| self::days(year, m, 1) <= days).unwrap_or(1);
    (year, month, days - self::days(year, month, 1) + 1)
}

fn c_string(text: &str) -> Result<CString, String> {
    CString::new(text).map_err(|_| "the text has a NUL byte".into())
}

/// Writes the timetable of the GTFS `files` (tag, path) in `out`, for `days` days from `start` (`2026-12-28`).
/// The real lines of the vehicles go in `lines`.
/// `time_zone` is for a file that does not give its time zone. The answer has the number of `stops` and `trips`,
/// and for each file the number of `active` trips: those with a day in the timetable.
pub fn build(files: &[(String, String)], start: &str, days: u32, time_zone: &str, out: &Path, lines: &Path) -> Result<Value, String> {
    let files: Vec<Value> = files.iter().map(|(tag, path)| json!({ "tag": tag, "path": path })).collect();
    let request = json!({ "files": files, "start": start, "days": days, "time_zone": time_zone, "out": out.to_str().ok_or("the path is not UTF-8")?,
        "lines": lines.to_str().ok_or("the path is not UTF-8")? });
    // SAFETY: the shim catches every C++ exception.
    answer(unsafe { atlas_transit_build(c_string(&request.to_string())?.as_ptr()) })
}

/// A timetable file, open with `mmap`.
pub struct Timetable(*mut c_void);

// SAFETY: the searches only read the timetable, and each thread has its own state in the shim.
unsafe impl Send for Timetable {}
unsafe impl Sync for Timetable {}

impl Timetable {
    /// nigiri uses the bytes of the file as they are. It refuses a file of another version, or a damaged file.
    /// Without `lines`, a stop of a ride has no `line`.
    pub fn open(path: &Path, lines: Option<&Path>) -> Result<Timetable, String> {
        let mut message = std::ptr::null_mut();
        let lines = lines.map(|l| c_string(l.to_str().ok_or("the path is not UTF-8")?)).transpose()?;
        let path = c_string(path.to_str().ok_or("the path is not UTF-8")?)?;
        // SAFETY: the shim gives a pointer from `new`, or null and a message.
        let timetable = unsafe { atlas_transit_open(path.as_ptr(), lines.as_ref().map_or(std::ptr::null(), |l| l.as_ptr()), &mut message) };
        if timetable.is_null() {
            return Err(answer(message).err().unwrap_or_default());
        }
        Ok(Timetable(timetable))
    }

    /// The stops at `radius` metres or less from a point.
    pub fn near(&self, lat: f64, lon: f64, radius: f64) -> Result<Vec<Value>, String> {
        // SAFETY: `self` keeps the timetable open.
        let found = answer(unsafe { atlas_transit_near(self.0, lat, lon, radius) })?;
        Ok(match found {
            Value::Array(stops) => stops,
            _ => Vec::new(),
        })
    }

    /// The stop `id` of the GTFS file number `source`.
    pub fn stop(&self, source: usize, id: &str) -> Result<Option<Value>, String> {
        let id = c_string(id)?;
        // SAFETY: `self` keeps the timetable open.
        let found = answer(unsafe { atlas_transit_stop(self.0, source as c_uint, id.as_ptr()) })?;
        Ok(Some(found).filter(|s| !s.is_null()))
    }

    /// The trip `id` of the GTFS file number `source` that starts at `start` (`20270105_08:00`, as in the GTFS file).
    pub fn trip(&self, source: usize, id: &str, start: &str) -> Result<Option<Value>, String> {
        let (id, start) = (c_string(id)?, c_string(start)?);
        // SAFETY: `self` keeps the timetable open.
        let found = answer(unsafe { atlas_transit_trip(self.0, source as c_uint, id.as_ptr(), start.as_ptr()) })?;
        Ok(Some(found).filter(|t| !t.is_null()))
    }

    /// The departures of some stops, or the arrivals, from the nearest one to the minute `at`:
    /// `{stops, exact, at, earlier, arrive_by, count, window, max, modes}`.
    pub fn stop_times(&self, request: &Value) -> Result<Vec<Value>, String> {
        let request = c_string(&request.to_string())?;
        // SAFETY: `self` keeps the timetable open.
        match answer(unsafe { atlas_transit_stop_times(self.0, request.as_ptr()) })? {
            Value::Array(events) => Ok(events),
            _ => Ok(Vec::new()),
        }
    }

    /// The stops in a box, with their `modes`: `{south, west, north, east, modes, grouped, max}`.
    pub fn in_box(&self, request: &Value) -> Result<Vec<Value>, String> {
        let request = c_string(&request.to_string())?;
        // SAFETY: `self` keeps the timetable open.
        match answer(unsafe { atlas_transit_box(self.0, request.as_ptr()) })? {
            Value::Array(stops) => Ok(stops),
            _ => Ok(Vec::new()),
        }
    }

    /// `{place, duration, k}` for each stop that a person reaches with a departure at the minute `at`, or from which the person
    /// arrives at this minute: `{at, arrive_by, from: [[stop, minutes]], max_transfers, max_minutes, modes}`.
    pub fn reach(&self, request: &Value) -> Result<Vec<Value>, String> {
        let request = c_string(&request.to_string())?;
        // SAFETY: `self` keeps the timetable open.
        match answer(unsafe { atlas_transit_reach(self.0, request.as_ptr()) })? {
            Value::Array(stops) => Ok(stops),
            _ => Ok(Vec::new()),
        }
    }

    /// The journeys of a `request`. The times are in minutes from 1970, in UTC:
    /// `{start, end, earlier, arrive_by, from: [[stop, minutes]], to: [[stop, minutes]], max_transfers, max_minutes, results, modes}`.
    /// `[stop, minutes, true]` is for all the stops of the station.
    /// The departures are in the range from `start` to `end`, or the arrivals with `arrive_by`. If they are less than `results`,
    /// the range becomes longer: before `start` with `earlier`, else after `end`. With `start` = `end`, the user waits at the start.
    pub fn search(&self, request: &Value, timeout: Duration) -> Result<Value, String> {
        let request = c_string(&request.to_string())?;
        // SAFETY: `self` keeps the timetable open.
        answer(unsafe { atlas_transit_search(self.0, request.as_ptr(), timeout.as_millis().min(3_600_000) as c_longlong) })
    }
}

impl Drop for Timetable {
    fn drop(&mut self) {
        // SAFETY: the pointer comes from `atlas_transit_open`, and nobody uses it after.
        unsafe { atlas_transit_close(self.0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two lines: A to B (tram, each hour from 08:00, 10 min), then B to C (train, each hour from 08:15, 20 min).
    fn network(dir: &Path) {
        let mut times = String::from("trip_id,arrival_time,departure_time,stop_id,stop_sequence\n");
        let mut trips = String::from("route_id,service_id,trip_id,trip_headsign,shape_id\n");
        for h in 8..20 {
            trips += &format!("T,S,t{h},B,\nR,S,r{h},C,L\n");
            times += &format!("t{h},{h:02}:00:00,{h:02}:00:00,A,1\nt{h},{h:02}:10:00,{h:02}:10:00,B,2\n");
            times += &format!("r{h},{h:02}:15:00,{h:02}:15:00,B,1\nr{h},{h:02}:35:00,{h:02}:35:00,C,2\n");
        }
        for (name, text) in [
            ("agency.txt", "agency_id,agency_name,agency_url,agency_timezone\nX,Agency,https://example.org,Europe/Luxembourg\n"),
            ("stops.txt", "stop_id,stop_name,stop_lat,stop_lon\nA,Alpha,49.60,6.10\nB,Beta,49.61,6.13\nC,Gamma,49.70,6.20\n"),
            ("routes.txt", "route_id,agency_id,route_short_name,route_long_name,route_type,route_color\nT,X,T1,Tram,0,FF0000\nR,X,RE,Train,2,\n"),
            ("calendar.txt", "service_id,monday,tuesday,wednesday,thursday,friday,saturday,sunday,start_date,end_date\nS,1,1,1,1,1,0,0,20270101,20271231\n"),
            // The second point is on the straight line between the first and the third.
            ("shapes.txt", "shape_id,shape_pt_lat,shape_pt_lon,shape_pt_sequence\nL,49.61,6.13,1\nL,49.63,6.13,2\nL,49.65,6.13,3\nL,49.70,6.20,4\n"),
            ("trips.txt", &trips),
            ("stop_times.txt", &times),
        ] {
            std::fs::write(dir.join(name), text).unwrap();
        }
    }

    #[test]
    fn a_journey_with_a_transfer() {
        let dir = tempfile::tempdir().unwrap();
        network(dir.path());
        let out = dir.path().join("timetable.bin");
        let files = [("test".to_owned(), dir.path().to_str().unwrap().to_owned())];
        let built = build(&files, "2027-01-04", 14, "Europe/Luxembourg", &out, &dir.path().join("lines.bin")).unwrap();
        assert_eq!((built["stops"].as_u64(), built["trips"].as_u64()), (Some(3), Some(24)));
        assert_eq!(built["active"], json!([24]));
        // The calendar of the file is over.
        let old = build(&files, "2029-01-01", 14, "Europe/Luxembourg", &dir.path().join("old.bin"), &dir.path().join("old-lines.bin")).unwrap();
        assert_eq!(old["active"], json!([0]));

        let t = Timetable::open(&out, Some(&dir.path().join("lines.bin"))).unwrap();
        let near = |lat, lon| t.near(lat, lon, 500.0).unwrap()[0]["stop"].as_u64().unwrap();
        let (a, c) = (near(49.601, 6.10), near(49.70, 6.20));
        // Monday 2027-01-04, 08:30 in Luxembourg is 07:30 in UTC.
        assert_eq!(t.stop(0, "C").unwrap().unwrap()["name"], "Gamma");
        assert!(t.stop(0, "D").unwrap().is_none() && t.stop(7, "C").unwrap().is_none());
        let time = |h: i64, m: i64| days(2027, 1, 4) * 24 * 60 + h * 60 + m;
        let request = |time: i64, arrive_by: bool| {
            let (start, end) = if arrive_by { (time - 60, time) } else { (time, time + 60) };
            json!({ "start": start, "end": end, "earlier": arrive_by, "arrive_by": arrive_by, "from": [[a, 5]], "to": [[c, 3]],
                    "max_transfers": 6, "max_minutes": 7200, "results": 1, "modes": 0xffff })
        };
        let found = t.search(&request(time(7, 30), false), Duration::from_secs(5)).unwrap();
        let j = &found["journeys"][0];
        assert_eq!((j["departure"].as_i64(), j["arrival"].as_i64()), (Some(time(7, 55)), Some(time(8, 38))), "{found:#}");
        assert_eq!(j["transfers"], 1);
        let rides: Vec<&Value> = j["legs"].as_array().unwrap().iter().filter_map(|l| l.get("ride")).collect();
        assert_eq!((&rides[0]["route"], &rides[0]["color"], &rides[1]["route"]), (&json!("T1"), &json!("ff0000"), &json!("RE")));
        assert_eq!((&rides[1]["stops"][1]["name"], &rides[1]["agency"]), (&json!("Gamma"), &json!("Agency")));
        assert_eq!(rides[0]["stops"][0]["tz"], "Europe/Luxembourg");
        // The real line: three points for the train, none for the tram.
        assert_eq!((&rides[1]["stops"][0]["line"], rides[1]["stops"][1].get("line")), (&json!("omxmHogld@_yF?owHotL"), None));
        assert!(rides[0]["stops"].as_array().unwrap().iter().all(|s| s.get("line").is_none()));

        let back = t.search(&request(time(9, 0), true), Duration::from_secs(5)).unwrap();
        // The engine makes the range longer before the time: the latest journey is the last one.
        assert_eq!(back["journeys"].as_array().unwrap().last().unwrap()["arrival"].as_i64(), Some(time(8, 38)), "{back:#}");
        // Saturday has no service, and the timetable ends after 14 days.
        let saturday = t.search(&request(time(7, 30) + 5 * 1440, false), Duration::from_secs(5)).unwrap();
        assert!(saturday["journeys"].as_array().unwrap().iter().all(|j| j["departure"].as_i64().unwrap() > time(7, 30) + 6 * 1440));
        assert!(t.search(&request(time(7, 30) + 30 * 1440, false), Duration::from_secs(5)).unwrap_err() == OUTSIDE);
    }

    #[test]
    fn dates() {
        for (n, d) in [(0, (1970, 1, 1)), (-1, (1969, 12, 31)), (11_016, (2000, 2, 29)), (20_822, (2027, 1, 4)), (20_818, (2026, 12, 31))] {
            assert_eq!((days(d.0, d.1, d.2), date(n)), (n, d));
        }
    }

    #[test]
    fn a_wrong_file_is_an_error() {
        assert!(Timetable::open(Path::new("/nothing"), None).is_err());
        // A file of another version of nigiri, or a damaged one: the first 8 bytes are the version, the next 8 the hash of the content.
        let dir = tempfile::tempdir().unwrap();
        network(dir.path());
        let file = dir.path().join("timetable.bin");
        build(&[("x".into(), dir.path().to_str().unwrap().into())], "2027-01-04", 7, "Europe/Luxembourg", &file, &dir.path().join("lines.bin")).unwrap();
        let good = std::fs::read(&file).unwrap();
        assert!(Timetable::open(&file, None).is_ok());
        for (byte, message) in [(0, "version"), (good.len() / 2, "checksum")] {
            let mut bad = good.clone();
            bad[byte] ^= 1;
            std::fs::write(&file, bad).unwrap();
            assert!(Timetable::open(&file, None).err().unwrap().contains(message), "{message}");
        }
        assert!(build(&[("x".into(), "/nothing".into())], "2027-01-04", 7, "Europe/Paris", &dir.path().join("x"), &dir.path().join("y")).is_err());
    }
}
