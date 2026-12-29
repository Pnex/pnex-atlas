//! Link to libvroom (`vendor/vroom`, `routing.md` D144). The problem must give its matrices: this build has no routing engine.
use std::ffi::{CStr, CString, c_char, c_longlong, c_uint};
use std::time::Duration;

unsafe extern "C" {
    fn atlas_vroom_solve(input: *const c_char, exploration: c_uint, threads: c_uint, timeout_ms: c_longlong) -> *mut c_char;
    fn atlas_vroom_free(answer: *mut c_char);
}

/// The options of the `vroom` command: `-x`, `-t` and `-l`.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub exploration: u32,
    pub threads: u32,
    pub timeout: Option<Duration>,
}

impl Default for Options {
    fn default() -> Self {
        Options { exploration: 5, threads: 4, timeout: None }
    }
}

/// Solves a problem in the VROOM API. The answer is the JSON of `vroom`: a solution with `"code": 0`,
/// else `{"code": 1 | 2 | 3, "error": "…"}` (internal, input, routing).
pub fn solve(problem: &str, options: &Options) -> String {
    let Ok(input) = CString::new(problem) else {
        return r#"{"code":2,"error":"The problem has a NUL byte."}"#.to_string();
    };
    let timeout = options.timeout.map_or(-1, |t| t.as_millis().min(i64::MAX as u128) as c_longlong);
    // SAFETY: the shim catches every C++ exception and gives a string from `strdup`, which `atlas_vroom_free` releases.
    unsafe {
        let answer = atlas_vroom_solve(input.as_ptr(), options.exploration, options.threads.max(1), timeout);
        let text = CStr::from_ptr(answer).to_string_lossy().into_owned();
        atlas_vroom_free(answer);
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn solves_a_matrix_problem() {
        let problem = r#"{"vehicles":[{"id":1,"start_index":0,"end_index":0,"capacity":[2]}],
            "jobs":[{"id":10,"location_index":1,"delivery":[1]},{"id":11,"location_index":2,"delivery":[1]}],
            "matrices":{"car":{"durations":[[0,5,9],[5,0,4],[9,4,0]]}}}"#;
        let answer: Value = serde_json::from_str(&solve(problem, &Options::default())).unwrap();
        assert_eq!(answer["code"], 0);
        assert_eq!(answer["summary"]["unassigned"], 0);
        assert_eq!(answer["summary"]["cost"], 18);
    }

    #[test]
    fn gives_the_input_error() {
        let answer: Value = serde_json::from_str(&solve("{\"jobs\":[]}", &Options::default())).unwrap();
        assert_eq!(answer["code"], 2);
        assert!(answer["error"].as_str().unwrap().contains("vehicles"), "{answer}");
    }

    #[test]
    fn a_location_needs_a_matrix() {
        let problem = r#"{"vehicles":[{"id":1,"start":[2.35,48.85]}],"jobs":[{"id":1,"location":[2.3,48.8]}]}"#;
        let answer: Value = serde_json::from_str(&solve(problem, &Options::default())).unwrap();
        assert_ne!(answer["code"], 0, "{answer}");
    }
}
