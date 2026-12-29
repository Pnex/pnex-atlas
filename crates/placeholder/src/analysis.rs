//! Port of `lib/analysis.js`.
//!
//! The JS regular expressions have no `u` flag: `\b` and the `i` flag are ASCII only,
//! `\d` is ASCII, `.` stops at a line terminator, and `\s` is the JS white space.

use std::sync::LazyLock;

use regex::Regex;

use crate::js::{is_js_space, js_trim};
use crate::unicode;

/// The suffix that marks the last token as incomplete (`'\x26'` in JS, an ampersand).
pub const PARTIAL_TOKEN_SUFFIX: char = '&';

/// JS `.` without the `s` flag.
const DOT: &str = r"[^\n\r\x{2028}\x{2029}]";

static CONTRACTIONS: LazyLock<[(Regex, &str); 4]> = LazyLock::new(|| {
    [
        ("sainte", "ste"),
        ("saint", "st"),
        ("mount", "mt"),
        ("fort", "ft"),
    ]
    .map(|(word, short)| (Regex::new(&format!(r"(?i-u:\b{word}\b)")).unwrap(), short))
});
static DESIGNATION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i-u:county|city|township)").unwrap());
static COUNTY_PREFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"^(?i-u:county)\s(?:(?i-u:of)\s)?({DOT}*)$")).unwrap());
static COUNTY_SUFFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"^({DOT}*)\s(?i-u:county)$")).unwrap());
static CHARTER_TOWNSHIP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"^({DOT}*\s)(?i-u:charter)\s((?i-u:township))$")).unwrap()
});

fn is_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// `input.replace(/(\s+([-֊־‐‑﹣]|[\(\[])).*$/, '')`.
fn remove_disambiguation(input: &str) -> &str {
    let is_dash = |c: char| {
        matches!(
            c,
            '-' | '\u{58A}' | '\u{5BE}' | '\u{2010}' | '\u{2011}' | '\u{FE63}' | '(' | '['
        )
    };
    let mut chars = input.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if !is_js_space(c) {
            continue;
        }
        let rest = &input[i..];
        let after_spaces = rest.trim_start_matches(is_js_space);
        let mut tail = after_spaces.chars();
        if tail.next().is_some_and(is_dash) && !tail.as_str().contains(is_line_terminator) {
            return &input[..i];
        }
        // Skip the rest of this space run: a match there would start at the same dash.
        while chars.peek().is_some_and(|&(_, c)| is_js_space(c)) {
            chars.next();
        }
    }
    input
}

/// `/^city\sof(?!\s?the)\s?(.*)$/gi` replaced with `$1`.
fn city_of(s: &str) -> String {
    let unchanged = || s.to_string();
    if !s.get(..4).is_some_and(|h| h.eq_ignore_ascii_case("city")) {
        return unchanged();
    }
    let mut rest = s[4..].chars();
    if !rest.next().is_some_and(is_js_space) {
        return unchanged();
    }
    let rest = rest.as_str();
    let Some(after_of) = rest
        .get(..2)
        .filter(|h| h.eq_ignore_ascii_case("of"))
        .map(|_| &rest[2..])
    else {
        return unchanged();
    };
    let starts_the = |t: &str| t.get(..3).is_some_and(|h| h.eq_ignore_ascii_case("the"));
    let mut it = after_of.chars();
    let after_space = match it.next() {
        Some(c) if is_js_space(c) => it.as_str(),
        _ => after_of,
    };
    if starts_the(after_of) || (after_space.len() != after_of.len() && starts_the(after_space)) {
        return unchanged();
    }
    if after_space.contains(is_line_terminator) {
        return unchanged();
    }
    after_space.to_string()
}

/// JS `.replace(/\s{2,}/g, ' ').trim()`.
fn collapse_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut run = String::new();
    for c in s.chars() {
        if is_js_space(c) {
            run.push(c);
            continue;
        }
        flush_run(&mut out, &mut run);
        out.push(c);
    }
    flush_run(&mut out, &mut run);
    js_trim(&out).to_string()
}

fn flush_run(out: &mut String, run: &mut String) {
    if run.chars().nth(1).is_some() {
        out.push(' ');
    } else {
        out.push_str(run);
    }
    run.clear();
}

pub(crate) fn normalize(input: &str) -> Vec<String> {
    let input = unicode::normalize(input);
    let input = js_trim(&input);
    if input.is_empty() || input == "-1" {
        return Vec::new();
    }

    let input: String = input.chars().filter(|&c| c != '.').collect();
    let input = replace_runs(&input, |c| c == '"' || c == ',', " ");
    let input = remove_disambiguation(&input).to_string();

    if !input.is_empty() && input.bytes().all(|b| b.is_ascii_digit()) {
        return Vec::new();
    }

    let mut input = input;
    for (re, short) in CONTRACTIONS.iter() {
        input = re.replace_all(&input, *short).into_owned();
    }

    let mut synonyms = vec![input.clone()];
    let is_apostrophe = |c: char| matches!(c, '\'' | '\u{2018}' | '\u{2019}');
    let is_apostrophe_or_hyphen = |c: char| is_apostrophe(c) || c == '-';

    if input.contains(is_apostrophe_or_hyphen) {
        let joined: Vec<String> = synonyms
            .iter()
            .map(|s| s.replace(is_apostrophe_or_hyphen, ""))
            .collect();
        let split: Vec<String> = synonyms
            .iter()
            .map(|s| replace_runs(&remove_apostrophe_s(s), is_apostrophe_or_hyphen, " "))
            .collect();
        synonyms = joined.into_iter().chain(split).collect();
    }

    if input.contains(['&', 'ß', 'œ', '\u{306}']) {
        for s in &mut synonyms {
            *s = s
                .replace(" & ", " and ")
                .replace('ß', "ss")
                .replace("œ\u{306}", "oe");
        }
    }

    if input.contains(['ü', 'ö', 'ä', 'Ä', 'Ü', 'Ö']) {
        let extra: Vec<String> = synonyms
            .iter()
            .map(|s| {
                s.replace('ü', "ue")
                    .replace('ö', "oe")
                    .replace('ä', "ae")
                    .replace('Ä', "Ae")
                    .replace('Ü', "Ue")
                    .replace('Ö', "Oe")
            })
            .collect();
        synonyms.extend(extra);
    }

    if DESIGNATION.is_match(&input) {
        let extra: Vec<String> = synonyms
            .iter()
            .map(|s| {
                let s = COUNTY_PREFIX.replace(s, "${1}");
                let s = COUNTY_SUFFIX.replace(&s, "${1}");
                let s = city_of(&s);
                CHARTER_TOWNSHIP.replace(&s, "${1}${2}").into_owned()
            })
            .collect();
        synonyms.extend(extra);
    }

    let mut out: Vec<String> = Vec::new();
    for s in synonyms {
        let s = unicode::fold(&collapse_spaces(&s)).to_lowercase();
        if !s.is_empty() && !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

/// JS `.replace(/(['‘’]s)/g, '')`.
fn remove_apostrophe_s(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}') && chars.peek() == Some(&'s') {
            chars.next();
            continue;
        }
        out.push(c);
    }
    out
}

/// JS `.replace(/[class]+/g, with)`.
fn replace_runs(s: &str, class: impl Fn(char) -> bool, with: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_run = false;
    for c in s.chars() {
        if class(c) {
            if !in_run {
                out.push_str(with);
            }
            in_run = true;
        } else {
            out.push(c);
            in_run = false;
        }
    }
    out
}

/// Languages which write the address from major to minor (`REGEX_MAJOR_TO_MINOR`).
fn is_major_to_minor(c: char) -> bool {
    matches!(
        c,
        '\u{0591}'..='\u{07FF}'
            | '\u{1100}'..='\u{11FF}'
            | '\u{3130}'..='\u{318F}'
            | '\u{A960}'..='\u{A97F}'
            | '\u{AC00}'..='\u{D7AF}'
            | '\u{D7B0}'..='\u{D7FF}'
            | '\u{0400}'..='\u{04FF}'
    )
}

/// JS `s.split(/\s+/g)`: empty pieces stay at the two ends.
fn split_spaces(s: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut in_run = false;
    for c in s.chars() {
        if is_js_space(c) {
            if !in_run {
                out.push(String::new());
            }
            in_run = true;
        } else {
            out.last_mut().unwrap().push(c);
            in_run = false;
        }
    }
    out
}

pub(crate) fn tokenize(input: &str) -> Vec<Vec<String>> {
    normalize(input)
        .into_iter()
        .map(|synonym| {
            let mut words = split_spaces(&synonym);
            if synonym.contains(is_major_to_minor) {
                words.reverse();
            }
            words
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(input: &str) -> Vec<String> {
        normalize(input)
    }

    #[test]
    fn normalize_as_js() {
        let cases: &[(&str, &[&str])] = &[
            ("Schöneberg", &["schoneberg", "schoeneberg"]),
            ("St. George's", &["st georges", "st george"]),
            ("St. George’s", &["st georges", "st george"]),
            ("Straße", &["strasse"]),
            ("Jǿ œ̆", &["jo oe"]),
            ("orilẹ́ede manamari", &["orileede manamari"]),
            ("z︠h︡ovkva", &["zhovkva"]),
            ("Żółkiew", &["zolkiew"]),
            ("Trinidad & Tobago", &["trinidad and tobago"]),
            ("İnceyol", &["inceyol"]),
            ("SainT token sAiNt value saInt", &["st token st value st"]),
            ("Foo-Sainte-Bar", &["foostebar", "foo ste bar"]),
            ("Foo-Fort-Bar", &["fooftbar", "foo ft bar"]),
            ("County", &["county"]),
            ("County of Durham", &["county of durham", "durham"]),
            ("Two Words County", &["two words county", "two words"]),
            ("City of London", &["city of london", "london"]),
            ("City London", &["city london"]),
            ("City of the Sun", &["city of the sun"]),
            (
                "Two Words Charter Township",
                &["two words charter township", "two words township"],
            ),
            ("St Kilda (Vic.)", &["st kilda"]),
            ("Mónaco - Monaco", &["monaco"]),
            ("Monako [peyi]", &["monako"]),
            ("Cocos- [Keeling] eilande", &["cocos"]),
            ("1", &[]),
            ("22nd", &["22nd"]),
            ("-1", &[]),
            ("1 --1", &[]),
            ("1 [foo]", &[]),
        ];
        for (input, expected) in cases {
            assert_eq!(n(input), *expected, "{input}");
        }
    }

    #[test]
    fn tokenize_as_js() {
        let w = |v: &[&[&str]]| {
            v.iter()
                .map(|g| g.iter().map(|s| s.to_string()).collect())
                .collect::<Vec<Vec<String>>>()
        };
        assert_eq!(tokenize("Foo  Bar"), w(&[&["foo", "bar"]]));
        assert_eq!(tokenize("Foo,,Bar"), w(&[&["foo", "bar"]]));
        assert_eq!(tokenize("Foo'’’Bar"), w(&[&["foobar"], &["foo", "bar"]]));
        assert_eq!(tokenize("Foo\"\"Bar"), w(&[&["foo", "bar"]]));
        assert_eq!(tokenize("West L.A."), w(&[&["west", "la"]]));
        assert_eq!(
            tokenize("Sendai-shi"),
            w(&[&["sendaishi"], &["sendai", "shi"]])
        );
        assert!("г.Москва".contains(is_major_to_minor));
        assert!(!"Orléans Nîmes Besançon".contains(is_major_to_minor));
    }
}
