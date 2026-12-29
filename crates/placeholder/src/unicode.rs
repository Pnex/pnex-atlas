//! Port of `lib/unicode.js`.

use unicode_normalization::UnicodeNormalization;

use crate::diacritics::DIACRITICS;

fn is_control_code(c: char) -> bool {
    matches!(c, '\u{0}'..='\u{1F}' | '\u{7F}' | '\u{80}'..='\u{9F}')
}

fn is_alternate_space(c: char) -> bool {
    matches!(c, '\u{A0}' | '\u{1680}' | '\u{180E}' | '\u{2000}'..='\u{200B}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}')
}

pub(crate) fn is_combining_mark(c: char) -> bool {
    matches!(
        c,
        '\u{200D}'
            | '\u{0300}'..='\u{036F}'
            | '\u{1AB0}'..='\u{1AFF}'
            | '\u{1DC0}'..='\u{1DFF}'
            | '\u{20D0}'..='\u{20FF}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FE20}'..='\u{FE2F}'
            | '\u{3099}'
            | '\u{309A}'
    )
}

fn is_misc_unsupported_symbol(c: char) -> bool {
    matches!(
        c,
        '\u{2070}'..='\u{2BFF}'
            | '\u{02B0}'..='\u{02FF}'
            | '\u{1400}'..='\u{167F}'
            | '\u{1D100}'..='\u{1D1FF}'
            | '\u{1D400}'..='\u{1D7FF}'
            | '\u{1F300}'..='\u{1F64F}'
            | '\u{1F680}'..='\u{1F6FF}'
            | '\u{1F900}'..='\u{1F9FF}'
    )
}

pub(crate) fn normalize(s: &str) -> String {
    // The JS applies the four replacements one after the other on the NFKC string.
    // No replacement makes a character that a later one removes, so one pass is the same.
    s.nfkc()
        .filter(|&c| !is_control_code(c))
        .map(|c| if is_alternate_space(c) { ' ' } else { c })
        .filter(|&c| !is_misc_unsupported_symbol(c) && !is_combining_mark(c))
        .collect()
}

/// `remove-accents-diacritics` `remove()`: one map look-up per character outside ASCII 0-0x7E.
fn remove_diacritics(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match (c > '\u{7E}').then(|| DIACRITICS.binary_search_by_key(&c, |&(k, _)| k).ok()).flatten() {
            Some(i) => out.push_str(DIACRITICS[i].1),
            None => out.push(c),
        }
    }
    out
}

pub(crate) fn fold(s: &str) -> String {
    let removed = remove_diacritics(s);
    let stripped: String = removed.nfd().filter(|&c| !is_combining_mark(c)).collect();
    stripped.nfkc().collect()
}
