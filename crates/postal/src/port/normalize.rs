//! `normalize.c` for the address parser: `normalize_string_latin` with `COMPOSE | LOWERCASE |
//! SIMPLE_LATIN_ASCII`. utf8proc 1.3 gives the Unicode data in C.
//! shortcut: the Unicode data here is the data of the Rust standard library and of `unicode-normalization`
//! (a newer Unicode version): code points added after Unicode 9 can differ. Upgrade with a table from utf8proc.

use super::token::{self, Token};
use std::collections::HashMap;
use std::sync::OnceLock;
use unicode_normalization::UnicodeNormalization;

#[path = "translit_rules.rs"]
mod rules;

/// `transliterate("html-escape", ..)`: the named entities, and `&#N;` for N in 0..=65535.
fn html_escape(s: &str) -> String {
    static NAMED: OnceLock<HashMap<&str, &str>> = OnceLock::new();
    let named = NAMED.get_or_init(|| rules::HTML_ESCAPE.iter().copied().collect());
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.find(';').filter(|&e| e <= 32);
        let key = end.map(|e| &rest[..=e]);
        let numeric = key.and_then(|k| {
            let d = k.strip_prefix("&#")?.strip_suffix(';')?;
            let ok = !d.is_empty()
                && d.len() <= 5
                && d.bytes().all(|b| b.is_ascii_digit())
                && (d == "0" || !d.starts_with('0'));
            ok.then(|| d.parse::<u32>().ok())
                .flatten()
                .filter(|&n| n <= 0xFFFF)
        });
        match (key, numeric) {
            // A NUL byte ends a C string.
            (Some(_), Some(0)) => return out,
            // shortcut: C writes the bytes of a surrogate (invalid UTF-8); here the reference stays.
            (Some(k), Some(n)) if char::from_u32(n).is_some() => {
                out.push(char::from_u32(n).unwrap());
                rest = &rest[k.len()..];
            }
            (Some(k), None) if named.contains_key(k) => {
                out.push_str(named[k]);
                rest = &rest[k.len()..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// `transliterate("latin-ascii-simple", ..)`: `html-escape`, then one punctuation character for another.
pub fn latin_ascii_simple(s: &str) -> String {
    static MAP: OnceLock<HashMap<char, &str>> = OnceLock::new();
    let map = MAP.get_or_init(|| {
        rules::LATIN_ASCII_SIMPLE
            .iter()
            .map(|(k, v)| (k.chars().next().unwrap(), *v))
            .collect()
    });
    let mut out = String::with_capacity(s.len());
    for c in html_escape(s).chars() {
        match map.get(&c) {
            Some(v) => out.push_str(v),
            None => out.push(c),
        }
    }
    out
}

/// `utf8proc_tolower`: the simple lowercase mapping (one code point).
pub fn lower_char(c: char) -> char {
    let mut l = c.to_lowercase();
    match (l.next(), l.next()) {
        (Some(x), None) => x,
        // U+0130 has a full mapping of two code points; its simple mapping is U+0069.
        _ if c == '\u{130}' => 'i',
        _ => c,
    }
}

/// `utf8_lower`: decompose, lowercase each code point, compose.
pub fn utf8_lower(s: &str) -> String {
    s.nfd().map(lower_char).nfc().collect()
}

/// The `ignorable` property of utf8proc: `Default_Ignorable_Code_Point` of Unicode 9.
fn ignorable(c: char) -> bool {
    matches!(c as u32,
        0xAD | 0x34F | 0x61C | 0x115F..=0x1160 | 0x17B4..=0x17B5 | 0x180B..=0x180E | 0x200B..=0x200F
        | 0x202A..=0x202E | 0x2060..=0x206F | 0x3164 | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0 | 0xFFF0..=0xFFF8
        | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF)
}

/// `utf8proc_map` with `NULLTERM | STABLE | IGNORE | NLF2LF | STRIPCC | COMPOSE`.
fn utf8proc_nfc(s: &str) -> String {
    let d: Vec<char> = s.chars().filter(|&c| !ignorable(c)).nfd().collect();
    let mut out = Vec::with_capacity(d.len());
    let mut i = 0;
    while i < d.len() {
        let c = d[i];
        if c == '\r' && d.get(i + 1) == Some(&'\n') {
            i += 1;
        }
        match c {
            '\n' | '\r' | '\u{85}' | '\u{b}' | '\u{c}' => out.push('\n'),
            '\t' => out.push(' '),
            c if (c as u32) < 0x20 || (0x7F..0xA0).contains(&(c as u32)) => {}
            c => out.push(c),
        }
        i += 1;
    }
    out.into_iter().nfc().collect()
}

/// `address_parser_normalize_string`.
pub fn normalize_string(s: &str) -> String {
    let s = s.split('\0').next().unwrap_or("");
    utf8proc_nfc(&utf8_lower(&latin_ascii_simple(s)))
}

/// The options of `normalize_token` that the address parser uses.
pub mod token_options {
    pub const DELETE_FINAL_PERIOD: u64 = 1 << 2;
    pub const DELETE_ACRONYM_PERIODS: u64 = 1 << 3;
    pub const SPLIT_ALPHA_FROM_NUMERIC: u64 = 1 << 6;
    pub const REPLACE_DIGITS: u64 = 1 << 7;
    /// `ADDRESS_PARSER_NORMALIZE_TOKEN_OPTIONS`.
    pub const PARSER: u64 = DELETE_FINAL_PERIOD | DELETE_ACRONYM_PERIODS | REPLACE_DIGITS;
    /// `ADDRESS_PARSER_NORMALIZE_ADMIN_TOKEN_OPTIONS`.
    pub const ADMIN: u64 = DELETE_FINAL_PERIOD | DELETE_ACRONYM_PERIODS;
}

/// `add_normalized_token` for the options of `token_options` (no hyphen and no apostrophe options).
pub fn normalize_token(out: &mut String, text: &str, t: Token, options: u64) {
    use super::unicode::{is_hyphen, is_letter, is_number};
    use token_options::*;
    let s = &text[t.offset..t.offset + t.len];
    let len = t.len;
    let (mut last_letter, mut last_number, mut split) = (false, false, false);
    let mut append_if_not_numeric: Option<&str> = None;
    for (idx, ch) in s.char_indices() {
        let (letter, number) = (is_letter(ch), is_number(ch));
        let full_stop = ch == '.';
        let mut append = true;
        if (is_hyphen(ch) || full_stop)
            && t.kind == token::NUMERIC
            && options & SPLIT_ALPHA_FROM_NUMERIC != 0
            && last_letter
        {
            append_if_not_numeric = Some(if full_stop { "." } else { "-" });
            continue;
        }
        if !number && let Some(a) = append_if_not_numeric.take() {
            out.push_str(a);
        }
        if number && options & REPLACE_DIGITS != 0 {
            out.push('D');
            append = false;
        }
        if options & SPLIT_ALPHA_FROM_NUMERIC != 0
            && t.kind == token::NUMERIC
            && ((last_letter && number) || (last_number && letter))
            && !split
        {
            out.push(' ');
            split = true;
        }
        if full_stop {
            if options & DELETE_FINAL_PERIOD != 0 && idx == len - 1 {
                break;
            }
            if t.kind == token::ACRONYM && options & DELETE_ACRONYM_PERIODS != 0 {
                append = false;
            }
        }
        if append {
            out.push(ch);
        }
        last_letter = letter;
        last_number = number;
    }
}

#[cfg(all(test, feature = "c-oracle"))]
mod tests {
    use std::ffi::{CStr, CString, c_char, c_void};

    unsafe extern "C" {
        fn normalize_string_latin(s: *mut c_char, len: usize, options: u64) -> *mut c_char;
        fn transliterate(name: *mut c_char, s: *mut c_char, len: usize) -> *mut c_char;
        fn free(p: *mut c_void);
        fn cstring_array_new() -> *mut c_void;
        fn cstring_array_destroy(a: *mut c_void);
        fn cstring_array_get_string(a: *mut c_void, i: u32) -> *mut c_char;
        fn normalize_token(a: *mut c_void, s: *mut c_char, t: CToken, options: u64);
    }
    #[repr(C)]
    struct CToken {
        offset: usize,
        len: usize,
        kind: u16,
    }
    // LIBPOSTAL_NORMALIZE_STRING_COMPOSE | LOWERCASE | SIMPLE_LATIN_ASCII
    const OPTIONS: u64 = (1 << 7) | (1 << 4) | (1 << 8);

    fn setup() -> bool {
        let Ok(dir) = std::env::var("PNEX_ATLAS_LIBPOSTAL_DATA") else {
            return false;
        };
        crate::c::setup(&dir).is_ok()
    }

    fn take(p: *mut c_char) -> Option<String> {
        if p.is_null() {
            return None;
        }
        // SAFETY: C returns a malloc'd NUL-terminated string.
        let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
        unsafe { free(p as *mut c_void) };
        Some(s)
    }

    pub fn c_normalize(s: &str) -> Option<String> {
        let c = CString::new(s).unwrap();
        take(unsafe { normalize_string_latin(c.as_ptr() as *mut _, s.len(), OPTIONS) })
    }

    fn cases() -> Vec<String> {
        let mut v: Vec<String> = [
            "Rue de l&apos;Église &amp; Fils &#233;t&#xe9; &#0233; &#65; &&amp; &amp &copy;&reg;",
            "ÉCOLE Straße İstanbul ǅemal ΣΊΣΥΦΟΣ “quotes” ‘single’ – — … «guillemets» ½",
            "line\r\nbreak\rcr\ttab\u{b}vt\u{c}ff\u{85}nel\u{1}ctl\u{9f}c1 soft\u{ad}hyphen zw\u{200b}sp",
            "e\u{301} a\u{308}\u{323} 한국어 ﬁ ＡＢＣ １２３",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        v.extend(crate::port::scanner::tests::texts());
        v
    }

    #[test]
    fn transliteration_as_c() {
        if !setup() {
            return;
        }
        let name = CString::new("latin-ascii-simple").unwrap();
        let mut bad = 0;
        for t in cases() {
            let t = t.replace('\0', " ");
            let c = CString::new(t.clone()).unwrap();
            let want = take(unsafe {
                transliterate(name.as_ptr() as *mut _, c.as_ptr() as *mut _, t.len())
            });
            if want.as_deref() != Some(super::latin_ascii_simple(&t).as_str()) {
                bad += 1;
                if bad <= 10 {
                    eprintln!(
                        "{t:?}\n  c:    {want:?}\n  port: {:?}",
                        super::latin_ascii_simple(&t)
                    );
                }
            }
        }
        assert_eq!(bad, 0);
    }

    #[test]
    fn normalize_as_c() {
        if !setup() {
            return;
        }
        let (mut bad, mut n) = (0, 0);
        for t in cases() {
            let t = t.replace('\0', " ");
            let want = c_normalize(&t).unwrap_or_else(|| t.clone());
            n += 1;
            if want != super::normalize_string(&t) {
                bad += 1;
                if bad <= 10 {
                    eprintln!(
                        "{t:?}\n  c:    {want:?}\n  port: {:?}",
                        super::normalize_string(&t)
                    );
                }
            }
        }
        eprintln!("{n} texts");
        assert_eq!(bad, 0);
    }

    #[test]
    fn tokens_normalized_as_c() {
        if !setup() {
            return;
        }
        use super::token_options::*;
        let (mut bad, mut n) = (0, 0);
        for t in cases() {
            let norm = super::normalize_string(&t.replace('\0', " "));
            let cs = CString::new(norm.clone()).unwrap();
            for tok in crate::port::scanner::tokenize(&norm) {
                for opt in [PARSER, ADMIN, ADMIN | SPLIT_ALPHA_FROM_NUMERIC] {
                    // SAFETY: a C string array for one token, read then destroyed.
                    let want = unsafe {
                        let a = cstring_array_new();
                        normalize_token(
                            a,
                            cs.as_ptr() as *mut _,
                            CToken {
                                offset: tok.offset,
                                len: tok.len,
                                kind: tok.kind,
                            },
                            opt,
                        );
                        let s = CStr::from_ptr(cstring_array_get_string(a, 0))
                            .to_string_lossy()
                            .into_owned();
                        cstring_array_destroy(a);
                        s
                    };
                    let mut ours = String::new();
                    super::normalize_token(&mut ours, &norm, tok, opt);
                    n += 1;
                    if want != ours {
                        bad += 1;
                        if bad <= 10 {
                            eprintln!(
                                "{:?} {tok:?} {opt}\n  c:    {want:?}\n  port: {ours:?}",
                                &norm[tok.offset..tok.offset + tok.len]
                            );
                        }
                    }
                }
            }
        }
        eprintln!("{n} normalized tokens");
        assert_eq!(bad, 0);
    }
}
