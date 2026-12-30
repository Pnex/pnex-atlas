//! The timetables of the public transport: link to nigiri, the engine of MOTIS (`vendor/nigiri`, `routing.md` D164).
use std::ffi::{CStr, CString, c_char, c_double, c_longlong, c_void};
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
// Only for its symbols: nigiri calls `ZSTD_decompress`.
use zstd_sys as _;

unsafe extern "C" {
    fn atlas_transit_build(request: *const c_char) -> *mut c_char;
    fn atlas_transit_open(path: *const c_char, message: *mut *mut c_char) -> *mut c_void;
    fn atlas_transit_close(timetable: *mut c_void);
    fn atlas_transit_near(timetable: *const c_void, lat: c_double, lon: c_double, radius: c_double) -> *mut c_char;
    fn atlas_transit_search(timetable: *const c_void, request: *const c_char, timeout_ms: c_longlong) -> *mut c_char;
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

fn c_string(text: &str) -> Result<CString, String> {
    CString::new(text).map_err(|_| "the text has a NUL byte".into())
}

/// Writes the timetable of the GTFS `files` (tag, path) in `out`, for `days` days from `start` (`2026-12-28`).
/// `time_zone` is for a file that does not give its time zone. The answer has the number of `stops` and `trips`.
pub fn build(files: &[(String, String)], start: &str, days: u32, time_zone: &str, out: &Path) -> Result<Value, String> {
    let files: Vec<Value> = files.iter().map(|(tag, path)| json!({ "tag": tag, "path": path })).collect();
    let request = json!({ "files": files, "start": start, "days": days, "time_zone": time_zone, "out": out.to_str().ok_or("the path is not UTF-8")? });
    // SAFETY: the shim catches every C++ exception.
    answer(unsafe { atlas_transit_build(c_string(&request.to_string())?.as_ptr()) })
}

/// A timetable file, open with `mmap`.
pub struct Timetable(*mut c_void);

// SAFETY: the searches only read the timetable, and each thread has its own state in the shim.
unsafe impl Send for Timetable {}
unsafe impl Sync for Timetable {}

impl Timetable {
    /// **Caution:** the file must come from `build` of the same version: nigiri uses its bytes as they are.
    pub fn open(path: &Path) -> Result<Timetable, String> {
        let mut message = std::ptr::null_mut();
        let path = c_string(path.to_str().ok_or("the path is not UTF-8")?)?;
        // SAFETY: the shim gives a pointer from `new`, or null and a message.
        let timetable = unsafe { atlas_transit_open(path.as_ptr(), &mut message) };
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

    /// The journeys of a `request`. The times are in minutes from 1970, in UTC:
    /// `{time, window, arrive_by, from: [[stop, minutes]], to: [[stop, minutes]], max_transfers, results, modes}`.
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
        let mut trips = String::from("route_id,service_id,trip_id,trip_headsign\n");
        for h in 8..20 {
            trips += &format!("T,S,t{h},B\nR,S,r{h},C\n");
            times += &format!("t{h},{h:02}:00:00,{h:02}:00:00,A,1\nt{h},{h:02}:10:00,{h:02}:10:00,B,2\n");
            times += &format!("r{h},{h:02}:15:00,{h:02}:15:00,B,1\nr{h},{h:02}:35:00,{h:02}:35:00,C,2\n");
        }
        for (name, text) in [
            ("agency.txt", "agency_id,agency_name,agency_url,agency_timezone\nX,Agency,https://example.org,Europe/Luxembourg\n"),
            ("stops.txt", "stop_id,stop_name,stop_lat,stop_lon\nA,Alpha,49.60,6.10\nB,Beta,49.61,6.13\nC,Gamma,49.70,6.20\n"),
            ("routes.txt", "route_id,agency_id,route_short_name,route_long_name,route_type,route_color\nT,X,T1,Tram,0,FF0000\nR,X,RE,Train,2,\n"),
            ("calendar.txt", "service_id,monday,tuesday,wednesday,thursday,friday,saturday,sunday,start_date,end_date\nS,1,1,1,1,1,0,0,20270101,20271231\n"),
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
        let built = build(&files, "2027-01-04", 14, "Europe/Luxembourg", &out).unwrap();
        assert_eq!((built["stops"].as_u64(), built["trips"].as_u64()), (Some(3), Some(24)));

        let t = Timetable::open(&out).unwrap();
        let near = |lat, lon| t.near(lat, lon, 500.0).unwrap()[0]["stop"].as_u64().unwrap();
        let (a, c) = (near(49.601, 6.10), near(49.70, 6.20));
        // Monday 2027-01-04, 08:30 in Luxembourg is 07:30 in UTC.
        let time = |h: i64, m: i64| 20_822 * 24 * 60 + h * 60 + m;
        let request = |time: i64, arrive_by: bool| {
            json!({ "time": time, "window": 60, "arrive_by": arrive_by, "from": [[a, 5]], "to": [[c, 3]],
                    "max_transfers": 6, "results": 1, "modes": 0xffff })
        };
        let found = t.search(&request(time(7, 30), false), Duration::from_secs(5)).unwrap();
        let j = &found["journeys"][0];
        assert_eq!((j["departure"].as_i64(), j["arrival"].as_i64()), (Some(time(7, 55)), Some(time(8, 38))), "{found:#}");
        assert_eq!(j["transfers"], 1);
        let rides: Vec<&Value> = j["legs"].as_array().unwrap().iter().filter_map(|l| l.get("ride")).collect();
        assert_eq!((&rides[0]["route"], &rides[0]["color"], &rides[1]["route"]), (&json!("T1"), &json!("ff0000"), &json!("RE")));
        assert_eq!((&rides[1]["stops"][1]["name"], &rides[1]["agency"]), (&json!("Gamma"), &json!("Agency")));

        let back = t.search(&request(time(9, 0), true), Duration::from_secs(5)).unwrap();
        // The engine makes the range longer before the time: the latest journey is the last one.
        assert_eq!(back["journeys"].as_array().unwrap().last().unwrap()["arrival"].as_i64(), Some(time(8, 38)), "{back:#}");
        // Saturday has no service, and the timetable ends after 14 days.
        let saturday = t.search(&request(time(7, 30) + 5 * 1440, false), Duration::from_secs(5)).unwrap();
        assert!(saturday["journeys"].as_array().unwrap().iter().all(|j| j["departure"].as_i64().unwrap() > time(7, 30) + 6 * 1440));
        assert!(t.search(&request(time(7, 30) + 30 * 1440, false), Duration::from_secs(5)).unwrap_err().contains("date"));
    }

    #[test]
    fn a_wrong_file_is_an_error() {
        assert!(Timetable::open(Path::new("/nothing")).is_err());
        assert!(build(&[("x".into(), "/nothing".into())], "2027-01-04", 7, "Europe/Paris", Path::new("/tmp/x")).is_err());
    }
}
