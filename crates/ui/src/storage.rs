//! Browser `localStorage` for the UI preferences. Elsewhere, and in a browser that refuses storage, nothing is kept.

pub const KEY_LOCALE: &str = "pnex.locale";
pub const KEY_THEME: &str = "pnex.theme";
pub const KEY_SIDEBAR_RAIL: &str = "pnex.sidebar_rail";
pub const KEY_COMPARE_B: &str = "pnex-pelias.compare_b";

#[cfg(target_arch = "wasm32")]
fn store() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}

pub fn get(key: &str) -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    return store()?.get_item(key).ok()?;
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = key;
        None
    }
}

pub fn set(key: &str, value: &str) {
    #[cfg(target_arch = "wasm32")]
    if let Some(s) = store() {
        let _ = s.set_item(key, value);
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (key, value);
}
