//! The C library libpostal through FFI, only for the differential tests of the port (feature `c-oracle`).

use std::ffi::{CStr, CString, c_char};
use std::sync::{Mutex, OnceLock};

#[repr(C)]
struct Response {
    num_components: usize,
    components: *mut *mut c_char,
    labels: *mut *mut c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Options {
    language: *mut c_char,
    country: *mut c_char,
}

unsafe extern "C" {
    fn libpostal_setup_datadir(datadir: *mut c_char) -> bool;
    fn libpostal_setup_parser_datadir(datadir: *mut c_char) -> bool;
    fn libpostal_get_address_parser_default_options() -> Options;
    fn libpostal_parse_address(address: *mut c_char, options: Options) -> *mut Response;
    fn libpostal_address_parser_response_destroy(r: *mut Response);
}

/// One C call at a time: the C parser is not known to be thread safe.
static PARSER: OnceLock<Mutex<()>> = OnceLock::new();

/// Loads the C model of `datadir`. Later calls change nothing.
pub fn setup(datadir: &str) -> Result<(), String> {
    // Two loads at the same time crash libpostal.
    static LOADING: Mutex<()> = Mutex::new(());
    let _loading = LOADING.lock().map_err(|e| e.to_string())?;
    if PARSER.get().is_some() {
        return Ok(());
    }
    let dir = CString::new(datadir).map_err(|e| e.to_string())?;
    // SAFETY: the C strings live during the calls; libpostal copies the path.
    let ok = unsafe { libpostal_setup_datadir(dir.as_ptr() as *mut _) && libpostal_setup_parser_datadir(dir.as_ptr() as *mut _) };
    if !ok {
        return Err(format!("libpostal: no model in {datadir}"));
    }
    let _ = PARSER.set(Mutex::new(()));
    Ok(())
}

/// `libpostal_parse_address` of C with the default options. Gives `None` before `setup`.
pub fn parse(text: &str) -> Option<Vec<(String, String)>> {
    let lock = PARSER.get()?.lock().ok()?;
    let text = CString::new(text.replace('\0', " ")).ok()?;
    // SAFETY: `setup` loaded the model; the response is read and then destroyed under the lock.
    unsafe {
        let r = libpostal_parse_address(text.as_ptr() as *mut _, libpostal_get_address_parser_default_options());
        if r.is_null() {
            return Some(Vec::new());
        }
        let s = |p: *mut *mut c_char, i: usize| CStr::from_ptr(*p.add(i)).to_string_lossy().into_owned();
        let out = (0..(*r).num_components).map(|i| (s((*r).labels, i), s((*r).components, i))).collect();
        libpostal_address_parser_response_destroy(r);
        drop(lock);
        Some(out)
    }
}
