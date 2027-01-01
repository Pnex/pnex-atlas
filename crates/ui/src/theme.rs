//! Colour theme, as in the PNeX front (`state/theme.rs`): light, dark or automatic becomes `data-theme` on `<html>`,
//! which switches the variables of `style/dark.css`. Automatic follows the system and keeps listening to it.

use crate::storage;

pub fn normalize(pref: &str) -> &'static str {
    match pref.to_ascii_lowercase().as_str() {
        "light" => "light",
        "dark" => "dark",
        _ => "auto",
    }
}

/// Applies a preference now and keeps it for the next visit.
pub fn apply(pref: &str) {
    let pref = normalize(pref);
    storage::set(storage::KEY_THEME, pref);
    let js = format!(
        "(function(p){{var m=window.__pnexMq||(window.__pnexMq=window.matchMedia('(prefers-color-scheme: dark)'));\
         var f=function(){{document.documentElement.setAttribute('data-theme',\
         p==='dark'||(p==='auto'&&m.matches)?'dark':'light');}};\
         if(window.__pnexTheme){{m.removeEventListener('change',window.__pnexTheme);}}\
         window.__pnexTheme=p==='auto'?f:null;if(p==='auto'){{m.addEventListener('change',f);}}f();}})('{pref}')"
    );
    let _ = dioxus::document::eval(&js);
}

pub fn current() -> &'static str {
    normalize(&storage::get(storage::KEY_THEME).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    #[test]
    fn normalizes() {
        assert_eq!(super::normalize("Dark"), "dark");
        assert_eq!(super::normalize(""), "auto");
    }
}
