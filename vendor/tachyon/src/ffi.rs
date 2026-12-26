//! C-ABI bindings for embedding Tachyon in-process on mobile (iOS/Android) and desktop (macOS/Linux/Windows)
//! apps without running an HTTP server.
//!
//! Build a static or dynamic library with:
//! `cargo rustc --lib --release --features ffi --crate-type staticlib --crate-type cdylib`
//!
//! All returned strings are UTF-8 JSON allocated by Rust and must be freed with [`tachyon_string_free`].
//! Every `extern "C"` entry point catches panics and checks null pointers so callers never observe UB across FFI.

use crate::memo::Memo;
use crate::search::Query;
use crate::world::{Filter, World};
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_double, c_int};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

/// Default expansion cache budget (in MB) for embedded mobile/desktop clients when `expand_cache_mb == 0`.
const DEFAULT_EMBED_MEMO_MB: usize = 8;

/// Thread-safe handle to a directory of `.idx` shards (or a single `.idx` shard file).
pub struct TachyonWorld {
    path: PathBuf,
    memo_mb: usize,
    current: RwLock<Option<Arc<World>>>,
}

fn cstr_opt<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() {
        return None;
    }
    // SAFETY: Caller passes either NULL or a valid NUL-terminated C string.
    unsafe { CStr::from_ptr(p) }.to_str().ok().filter(|s| !s.is_empty())
}

fn to_cstring(s: String) -> *mut c_char {
    // Strip interior NUL bytes if any ever appeared so CString::new cannot fail.
    match CString::new(s) {
        Ok(c) => c.into_raw(),
        Err(e) => {
            let mut bytes = e.into_vec();
            bytes.retain(|&b| b != 0);
            CString::new(bytes).map(CString::into_raw).unwrap_or(std::ptr::null_mut())
        }
    }
}

fn open_dir_or_empty(path: &Path, memo_mb: usize, old: Option<&World>) -> Result<Option<Arc<World>>, String> {
    match World::open_keeping(path, old) {
        Ok(mut w) => {
            w.memo = Memo::new(memo_mb << 20);
            Ok(Some(Arc::new(w)))
        }
        Err(e) if path.is_dir() && e.ends_with(": no shards") => Ok(None),
        Err(e) => Err(e),
    }
}

fn parse_bbox(raw: Option<&str>) -> Option<[f64; 4]> {
    let b = raw?;
    let v: Vec<f64> = b.split(',').filter_map(|x| x.trim().parse::<f64>().ok().filter(|n| n.is_finite())).collect();
    if v.len() == 4 && v[0] <= v[2] && v[1] <= v[3] {
        Some([v[0], v[1], v[2], v[3]])
    } else {
        None
    }
}

fn parse_filter(layer: Option<&str>, osm_tag: Option<&str>) -> Option<Arc<Filter>> {
    let layers: Vec<&str> = layer.map(|s| s.split(',').map(str::trim).filter(|x| !x.is_empty()).collect()).unwrap_or_default();
    let tags: Vec<&str> = osm_tag.map(|s| s.split(',').map(str::trim).filter(|x| !x.is_empty()).collect()).unwrap_or_default();
    if layers.is_empty() && tags.is_empty() {
        return None;
    }
    let f = Filter::parse(&tags, &layers);
    (!f.is_empty()).then(|| Arc::new(f))
}

fn empty_geojson() -> *mut c_char {
    to_cstring(r#"{"features":[],"type":"FeatureCollection"}"#.into())
}

/// Opens a directory of `.idx` shards (which may be empty on first launch before offline packs are downloaded)
/// or a single `.idx` shard file. Pass `expand_cache_mb = 0` for the embedded default (8 MB).
///
/// Returns `NULL` if `path` is null, invalid UTF-8, missing, or contains a corrupted shard.
/// # Safety
/// `path` must be NULL or a valid NUL-terminated UTF-8 C string.
#[no_mangle]
pub unsafe extern "C" fn tachyon_open(path: *const c_char, expand_cache_mb: usize) -> *mut TachyonWorld {
    std::panic::catch_unwind(|| {
        let Some(p) = cstr_opt(path) else { return std::ptr::null_mut() };
        let pb = PathBuf::from(p);
        let memo_mb = if expand_cache_mb == 0 { DEFAULT_EMBED_MEMO_MB } else { expand_cache_mb.min(512) };
        match open_dir_or_empty(&pb, memo_mb, None) {
            Ok(w) => Box::into_raw(Box::new(TachyonWorld { path: pb, memo_mb, current: RwLock::new(w) })),
            Err(_) => std::ptr::null_mut(),
        }
    })
    .unwrap_or(std::ptr::null_mut())
}

/// Hot-reloads the shard directory after offline country/region packs are added, updated, or removed.
/// Unchanged `.idx` files keep their existing `mmap` without re-reading.
///
/// Returns the number of loaded shards (`>= 0`) on success, or `-1` on error.
/// # Safety
/// `world` must be NULL or a live pointer returned by [`tachyon_open`].
#[no_mangle]
pub unsafe extern "C" fn tachyon_reload(world: *mut TachyonWorld) -> c_int {
    std::panic::catch_unwind(|| {
        if world.is_null() {
            return -1;
        }
        // SAFETY: Valid pointer created by `tachyon_open`.
        let tw = unsafe { &*world };
        let prev = tw.current.read().unwrap_or_else(|e| e.into_inner()).clone();
        match open_dir_or_empty(&tw.path, tw.memo_mb, prev.as_deref()) {
            Ok(next) => {
                let count = next.as_ref().map_or(0, |w| w.shards.len()) as c_int;
                *tw.current.write().unwrap_or_else(|e| e.into_inner()) = next;
                count
            }
            Err(_) => -1,
        }
    })
    .unwrap_or(-1)
}

/// Forward geocoding & autocomplete search returning a Photon-compatible GeoJSON string.
///
/// - Pass `NAN` for unused `lon`, `lat`, or `zoom`.
/// - Pass `0` for `limit` to use the default (`10`, clamped to `1..=50`).
/// - Pass `NULL` or `""` for unused `lang`, `bbox` (`"minlon,minlat,maxlon,maxlat"`), `layer`, or `osm_tag`.
/// - Caller must free the returned non-null string with [`tachyon_string_free`].
/// # Safety
/// `world` must be NULL or a live pointer returned by [`tachyon_open`]; non-null string arguments must be valid NUL-terminated C strings.
#[no_mangle]
pub unsafe extern "C" fn tachyon_search(
    world: *const TachyonWorld,
    q: *const c_char,
    lon: c_double,
    lat: c_double,
    zoom: c_double,
    limit: u32,
    lang: *const c_char,
    bbox: *const c_char,
    layer: *const c_char,
    osm_tag: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        if world.is_null() {
            return std::ptr::null_mut();
        }
        let Some(query_str) = cstr_opt(q) else {
            return empty_geojson();
        };
        let trimmed = query_str.trim();
        if trimmed.is_empty() {
            return empty_geojson();
        }
        // SAFETY: Valid pointer created by `tachyon_open`.
        let tw = unsafe { &*world };
        let Some(w) = tw.current.read().unwrap_or_else(|e| e.into_inner()).clone() else {
            return empty_geojson();
        };
        let lim = if limit == 0 { 10 } else { (limit as usize).clamp(1, 50) };
        let (lon_opt, lat_opt) = if lon.is_finite() && lat.is_finite() && (-180.0..=180.0).contains(&lon) && (-90.0..=90.0).contains(&lat) {
            (Some(lon), Some(lat))
        } else {
            (None, None)
        };
        let zoom_opt = zoom.is_finite().then(|| zoom.clamp(0.0, 22.0));
        let filter = parse_filter(cstr_opt(layer), cstr_opt(osm_tag));
        let ask = if filter.is_some() { (lim * 2).max(20) } else { lim };
        let p = Query {
            q: trimmed.chars().take(200).collect(),
            lon: lon_opt,
            lat: lat_opt,
            limit: ask,
            bbox: parse_bbox(cstr_opt(bbox)),
            typos: true,
            zoom: zoom_opt,
            filter: filter.clone(),
            interpolate: false,
        };
        let mut hits = w.search(&p);
        if let Some(flt) = filter.as_deref() {
            hits.retain(|h| w.keeps(flt, h));
            hits.truncate(lim);
        }
        let lang_str = cstr_opt(lang).unwrap_or("");
        to_cstring(w.photon_json(&hits, lang_str))
    })
    .unwrap_or(std::ptr::null_mut())
}

/// Reverse geocoding around `(lon, lat)` returning a Photon-compatible GeoJSON string.
///
/// - Pass `0` for `limit` to use the default (`5`, clamped to `1..=50`).
/// - Pass `NAN` or `<= 0` for `radius_km` to use the default (`1.0`, clamped to `0.001..=50.0`).
/// - Pass `NULL` or `""` for unused `lang`, `layer`, or `osm_tag`.
/// - Caller must free the returned non-null string with [`tachyon_string_free`].
/// # Safety
/// `world` must be NULL or a live pointer returned by [`tachyon_open`]; non-null string arguments must be valid NUL-terminated C strings.
#[no_mangle]
pub unsafe extern "C" fn tachyon_reverse(
    world: *const TachyonWorld,
    lon: c_double,
    lat: c_double,
    limit: u32,
    radius_km: c_double,
    lang: *const c_char,
    layer: *const c_char,
    osm_tag: *const c_char,
) -> *mut c_char {
    std::panic::catch_unwind(|| {
        if world.is_null() {
            return std::ptr::null_mut();
        }
        if !lon.is_finite() || !lat.is_finite() || !(-180.0..=180.0).contains(&lon) || !(-90.0..=90.0).contains(&lat) {
            return empty_geojson();
        }
        // SAFETY: Valid pointer created by `tachyon_open`.
        let tw = unsafe { &*world };
        let Some(w) = tw.current.read().unwrap_or_else(|e| e.into_inner()).clone() else {
            return empty_geojson();
        };
        let lim = if limit == 0 { 5 } else { (limit as usize).clamp(1, 50) };
        let rad = if radius_km.is_finite() && radius_km > 0.0 { radius_km.clamp(0.001, 50.0) } else { 1.0 };
        let filter = parse_filter(cstr_opt(layer), cstr_opt(osm_tag));
        let hits = w.reverse_filtered(lon, lat, lim, rad, filter.as_deref());
        let lang_str = cstr_opt(lang).unwrap_or("");
        to_cstring(w.photon_json(&hits, lang_str))
    })
    .unwrap_or(std::ptr::null_mut())
}

/// Returns a JSON array describing every loaded offline shard (`cc`, `file`, `entries`, `house_numbers`,
/// `bytes`, `format`, `rev`, `built`, `data_date`, `bbox`). Returns `"[]"` when no shards are loaded.
/// Caller must free the returned non-null string with [`tachyon_string_free`].
/// # Safety
/// `world` must be NULL or a live pointer returned by [`tachyon_open`].
#[no_mangle]
pub unsafe extern "C" fn tachyon_info(world: *const TachyonWorld) -> *mut c_char {
    std::panic::catch_unwind(|| {
        if world.is_null() {
            return std::ptr::null_mut();
        }
        // SAFETY: Valid pointer created by `tachyon_open`.
        let tw = unsafe { &*world };
        let guard = tw.current.read().unwrap_or_else(|e| e.into_inner());
        let Some(w) = guard.as_ref() else {
            return to_cstring("[]".into());
        };
        let items: Vec<serde_json::Value> = w
            .shards
            .iter()
            .map(|s| {
                let file = s.ident.0.file_name().and_then(|n| n.to_str()).unwrap_or("");
                serde_json::json!({
                    "cc": s.meta.cc,
                    "file": file,
                    "entries": s.meta.entries,
                    "house_numbers": s.meta.house_numbers,
                    "bytes": s.file_len(),
                    "format": if s.v4 { 4 } else { 3 },
                    "rev": s.meta.rev,
                    "built": s.meta.built,
                    "data_date": s.meta.data_date,
                    "bbox": s.meta.bbox,
                })
            })
            .collect();
        to_cstring(serde_json::to_string(&items).unwrap_or_else(|_| "[]".into()))
    })
    .unwrap_or(std::ptr::null_mut())
}

/// Frees a string returned by `tachyon_search`, `tachyon_reverse`, or `tachyon_info`. Safe with `NULL`.
/// # Safety
/// `s` must be NULL or a pointer previously returned by `tachyon_search`, `tachyon_reverse`, or `tachyon_info` and not yet freed.
#[no_mangle]
pub unsafe extern "C" fn tachyon_string_free(s: *mut c_char) {
    if !s.is_null() {
        // SAFETY: Pointer came from `CString::into_raw` in this module.
        unsafe {
            drop(CString::from_raw(s));
        }
    }
}

/// Closes and frees a handle returned by [`tachyon_open`]. Safe with `NULL`.
/// # Safety
/// `world` must be NULL or a live pointer returned by [`tachyon_open`] with no concurrent calls still using it.
#[no_mangle]
pub unsafe extern "C" fn tachyon_close(world: *mut TachyonWorld) {
    if !world.is_null() {
        // SAFETY: Pointer came from `Box::into_raw` in `tachyon_open`.
        unsafe {
            drop(Box::from_raw(world));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::{BuildOptions, Builder, Kind, Place};
    use crate::text;

    fn take_string(ptr: *mut c_char) -> String {
        assert!(!ptr.is_null(), "expected non-null FFI string");
        let s = unsafe { CStr::from_ptr(ptr) }.to_str().unwrap().to_owned();
        unsafe { tachyon_string_free(ptr) };
        s
    }

    #[test]
    fn ffi_empty_dir_hot_reload_search_reverse_and_null_safety() {
        let dir = std::env::temp_dir().join(format!("tachyon-ffi-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // NULL safety
        unsafe {
            assert!(tachyon_open(std::ptr::null(), 0).is_null());
            assert_eq!(tachyon_reload(std::ptr::null_mut()), -1);
            assert!(tachyon_search(std::ptr::null(), std::ptr::null(), f64::NAN, f64::NAN, f64::NAN, 0, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null()).is_null());
            assert!(tachyon_reverse(std::ptr::null(), 16.37, 48.20, 0, 1.0, std::ptr::null(), std::ptr::null(), std::ptr::null()).is_null());
            assert!(tachyon_info(std::ptr::null()).is_null());
            tachyon_string_free(std::ptr::null_mut());
            tachyon_close(std::ptr::null_mut());
        }

        // Open an empty offline-packs directory (first launch before downloading any country)
        let cdir = CString::new(dir.to_str().unwrap()).unwrap();
        let w = unsafe { tachyon_open(cdir.as_ptr(), 4) };
        assert!(!w.is_null());
        assert_eq!(take_string(unsafe { tachyon_info(w) }), "[]");
        let cq = CString::new("Stephansplatz").unwrap();
        assert_eq!(
            take_string(unsafe { tachyon_search(w, cq.as_ptr(), f64::NAN, f64::NAN, f64::NAN, 5, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null()) }),
            r#"{"features":[],"type":"FeatureCollection"}"#
        );

        // Download / drop a mobile v4 shard into the directory and hot-reload
        let mut b = Builder::new("at", text::DE);
        b.format = 4;
        b.options = BuildOptions::mobile();
        b.add(&Place {
            kind: Kind::Place,
            key: "place".into(),
            value: "city".into(),
            names: vec!["Wien".into()],
            name_en: "Vienna".into(),
            cc: "at".into(),
            lon: 16.3725,
            lat: 48.2083,
            importance: 0.85,
            osm_type: b'R',
            osm_id: 109166,
            ..Default::default()
        });
        b.add(&Place {
            kind: Kind::Street,
            key: "highway".into(),
            value: "pedestrian".into(),
            names: vec!["Stephansplatz".into()],
            postcode: "1010".into(),
            city: "Wien".into(),
            cc: "at".into(),
            lon: 16.3725,
            lat: 48.2085,
            importance: 0.5,
            osm_type: b'W',
            osm_id: 1001,
            ..Default::default()
        });
        b.add(&Place {
            kind: Kind::House,
            key: "place".into(),
            value: "house".into(),
            street: "Stephansplatz".into(),
            housenumber: "3".into(),
            postcode: "1010".into(),
            city: "Wien".into(),
            cc: "at".into(),
            lon: 16.3726,
            lat: 48.2086,
            osm_type: b'N',
            osm_id: 2001,
            ..Default::default()
        });
        b.finish(&dir.join("at.idx"), "2026-12-12").unwrap();

        assert_eq!(unsafe { tachyon_reload(w) }, 1);

        // Info JSON reports the loaded pack
        let info: serde_json::Value = serde_json::from_str(&take_string(unsafe { tachyon_info(w) })).unwrap();
        assert_eq!(info.as_array().unwrap().len(), 1);
        assert_eq!(info[0]["cc"], "at");
        assert_eq!(info[0]["format"], 4);

        // Forward search with house number + English lang
        let q_hnr = CString::new("Stephansplatz 3 Wien").unwrap();
        let lang_en = CString::new("en").unwrap();
        let res = take_string(unsafe { tachyon_search(w, q_hnr.as_ptr(), 16.37, 48.21, 14.0, 5, lang_en.as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null()) });
        assert!(res.contains("\"housenumber\":\"3\""), "expected house 3 in {res}");

        // Reverse geocoding
        let rev = take_string(unsafe { tachyon_reverse(w, 16.3726, 48.2086, 3, 0.5, lang_en.as_ptr(), std::ptr::null(), std::ptr::null()) });
        assert!(rev.contains("Stephansplatz"), "expected Stephansplatz in {rev}");

        unsafe { tachyon_close(w) };
        let _ = std::fs::remove_dir_all(&dir);
    }
}
