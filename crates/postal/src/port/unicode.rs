//! The general categories of utf8proc (`utf8_is_letter`, `utf8_is_number`…), from the tables of `regex-syntax`.
//! shortcut: `regex-syntax` has a newer Unicode version than utf8proc 1.3 (Unicode 9): see `normalize.rs`.

use std::sync::OnceLock;

/// The sorted code point ranges of a Unicode class such as `\p{L}`.
fn ranges(class: &str) -> Vec<(u32, u32)> {
    use regex_syntax::hir::{Class, HirKind};
    let hir = regex_syntax::parse(class).expect("unicode class");
    match hir.kind() {
        HirKind::Class(Class::Unicode(c)) => c.ranges().iter().map(|r| (r.start() as u32, r.end() as u32)).collect(),
        _ => unreachable!("{class}"),
    }
}

fn contains(set: &[(u32, u32)], c: char) -> bool {
    let c = c as u32;
    set.binary_search_by(|&(a, b)| {
        if b < c {
            std::cmp::Ordering::Less
        } else if a > c {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Equal
        }
    })
    .is_ok()
}

macro_rules! category {
    ($name:ident, $class:expr) => {
        pub fn $name(c: char) -> bool {
            static S: OnceLock<Vec<(u32, u32)>> = OnceLock::new();
            contains(S.get_or_init(|| ranges($class)), c)
        }
    };
}

// `utf8_is_letter`: Lu, Ll, Lt, Lm, Lo.
category!(is_letter, r"\p{L}");
// `utf8_is_number`: Nd, Nl, No.
category!(is_number, r"\p{N}");
// `utf8_is_digit`: Nd.
category!(is_digit, r"\p{Nd}");
// `utf8_is_separator`: Zs, Zl, Zp.
category!(is_separator, r"\p{Z}");
category!(is_dash_punctuation, r"\p{Pd}");
// `utf8_is_punctuation`: Pd, Pe, Pf, Pi, Po, Ps (not Pc).
category!(is_punctuation, r"[\p{Pd}\p{Pe}\p{Pf}\p{Pi}\p{Po}\p{Ps}]");

/// `utf8_is_hyphen`.
pub fn is_hyphen(c: char) -> bool {
    is_dash_punctuation(c) || c == '\u{2212}'
}
