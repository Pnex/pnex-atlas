//! Fluent i18n through `dioxus-i18n`, as in the PNeX front: `fr-FR` and `en-US`, fallback `en-US`.
//! The language comes from the stored choice, then from the browser.

use dioxus_i18n::prelude::*;
use dioxus_i18n::unic_langid::{LanguageIdentifier, langid};

use crate::storage;

pub fn init() -> I18n {
    use_init_i18n(|| {
        I18nConfig::new(resolve())
            .with_locale((langid!("en-US"), include_str!("../locales/en-US.ftl")))
            .with_locale((langid!("fr-FR"), include_str!("../locales/fr-FR.ftl")))
            .with_fallback(langid!("en-US"))
    })
}

fn resolve() -> LanguageIdentifier {
    if let Some(id) = storage::get(storage::KEY_LOCALE).as_deref().and_then(from_tag) {
        return id;
    }
    #[cfg(target_arch = "wasm32")]
    if let Some(id) = web_sys::window().and_then(|w| w.navigator().language()).as_deref().and_then(from_tag) {
        return id;
    }
    langid!("en-US")
}

/// "fr", "fr-BE", "en-GB"…: the supported locale of the language part.
pub fn from_tag(tag: &str) -> Option<LanguageIdentifier> {
    match tag.split(['-', '_']).next().unwrap_or("").to_ascii_lowercase().as_str() {
        "fr" => Some(langid!("fr-FR")),
        "en" => Some(langid!("en-US")),
        _ => None,
    }
}

pub fn current() -> String {
    i18n().language().to_string()
}

/// Changes the language and keeps the choice.
pub fn set(tag: &str) {
    let Some(id) = from_tag(tag) else { return };
    let mut current = i18n();
    if current.language() != id {
        current.set_language(id);
    }
    storage::set(storage::KEY_LOCALE, tag);
    mark();
}

/// Puts the language on `<html>`, for the screen readers and for the labels of the map.
pub fn mark() {
    let _ = dioxus::document::eval(&format!("document.documentElement.lang = '{}'", current()));
}

#[cfg(test)]
mod tests {
    #[test]
    fn tags() {
        assert_eq!(super::from_tag("fr-BE").unwrap().to_string(), "fr-FR");
        assert!(super::from_tag("de").is_none());
    }
}
