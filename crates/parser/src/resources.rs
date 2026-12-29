//! Port of `resources/`: the dictionaries, embedded in the binary.
//!
//! `tools/parser_dict.js` writes the files of `resources/` from the JS classifiers after their
//! `setup()`, so the loaders, the blacklists and the English plurals are already applied.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

pub type Index = LazyLock<HashSet<&'static str>>;

macro_rules! index {
    ($name:ident, $file:literal) => {
        pub static $name: Index = LazyLock::new(|| include_str!(concat!("../resources/", $file, ".txt")).lines().collect());
    };
}

index!(STREET_PREFIX, "street_prefix");
index!(STREET_SUFFIX, "street_suffix");
index!(ROAD_TYPE, "road_type");
index!(TOPONYM, "toponym");
index!(COMPOUND_STREET, "compound_street");
index!(DIRECTIONAL, "directional");
index!(STOP_WORD, "stop_word");
index!(PERSON, "person");
index!(GIVEN_NAME, "given_name");
index!(SURNAME, "surname");
index!(PERSONAL_SUFFIX, "personal_suffix");
index!(PERSONAL_TITLE, "personal_title");
index!(CHAIN, "chain");
index!(PLACE, "place");
index!(SUBDIVISION, "subdivision");
index!(WOF_LOCALITY, "wof_locality");
index!(WOF_REGION, "wof_region");
index!(WOF_COUNTRY, "wof_country");

/// The map of the npm package `remove-accents`, grouped by first char, in the order of its regex alternation.
static ACCENTS: LazyLock<HashMap<char, Vec<(&'static str, &'static str)>>> = LazyLock::new(|| {
    let mut map: HashMap<char, Vec<_>> = HashMap::new();
    for row in include_str!("../resources/remove_accents.tsv").lines() {
        let (k, v) = row.split_once('\t').unwrap();
        map.entry(k.chars().next().unwrap()).or_default().push((k, v));
    }
    map
});

/// `removeAccents(string)`: `string.replace(/key1|key2|.../g, matcher)`.
pub fn remove_accents(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    'outer: while let Some(c) = rest.chars().next() {
        if let Some(keys) = ACCENTS.get(&c) {
            for (k, v) in keys {
                if let Some(r) = rest.strip_prefix(k) {
                    out.push_str(v);
                    rest = r;
                    continue 'outer;
                }
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}
