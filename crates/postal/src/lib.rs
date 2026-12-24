//! The address parser of libpostal, ported to Rust (D52). The model folder is loaded one time per process.

pub mod port;

#[cfg(feature = "c-oracle")]
pub mod c;

use std::sync::{Mutex, OnceLock};

static PARSER: OnceLock<port::Parser> = OnceLock::new();

/// Loads the model of `datadir` (the folder with `address_parser/`). Later calls change nothing.
pub fn setup(datadir: &str) -> Result<(), String> {
    static LOADING: Mutex<()> = Mutex::new(());
    let _one = LOADING.lock().unwrap_or_else(|e| e.into_inner());
    if PARSER.get().is_some() {
        return Ok(());
    }
    let parser = port::Parser::load(std::path::Path::new(datadir))
        .map_err(|e| format!("libpostal: no model in {datadir}: {e}"))?;
    let _ = PARSER.set(parser);
    Ok(())
}

/// The model is loaded.
pub fn ready() -> bool {
    PARSER.get().is_some()
}

/// `libpostal_parse_address` with the default options: the (label, value) pairs in the order of the text.
/// Gives `None` before `setup`.
pub fn parse(text: &str) -> Option<Vec<(String, String)>> {
    Some(PARSER.get()?.parse(text))
}

#[cfg(test)]
mod tests {
    /// Needs the model: `PNEX_ATLAS_LIBPOSTAL_DATA=<folder> cargo test -p postal`.
    #[test]
    fn parses_a_belgian_address() {
        let Ok(dir) = std::env::var("PNEX_ATLAS_LIBPOSTAL_DATA") else {
            return;
        };
        super::setup(&dir).unwrap();
        let p = super::parse("Rue de la Loi 16, 1000 Bruxelles").unwrap();
        assert!(
            p.contains(&("road".into(), "rue de la loi".into())),
            "{p:?}"
        );
        assert!(p.contains(&("house_number".into(), "16".into())), "{p:?}");
        assert!(p.contains(&("postcode".into(), "1000".into())), "{p:?}");
    }
}
