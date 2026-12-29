//! Port of `classifier/`: the classifiers that `parser/AddressParser.js` registers.
//! A word classifier sees the children of each section, a phrase classifier sees the phrases
//! of each section, a section classifier sees each section.

mod composite;
mod scheme;

pub use composite::{central_european_street_name, composite};
pub use scheme::{INTERSECTION, PERSON, STREET, STREET_NAME, SUBDIVISION, VENUE};

use std::sync::LazyLock;

use regex::Regex;

use crate::classification::{Class, Classification};
use crate::resources::{self, Index};
use crate::tokenization::{SpanId, Tokenizer, drop_last_unit, normalize, u16_len};

/// Call `each(tok, span, position in section)` for every child of every section.
pub fn word(tok: &mut Tokenizer, each: fn(&mut Tokenizer, SpanId, usize)) {
    for i in 0..tok.section.len() {
        let children = tok.spans[tok.section[i]].child.clone();
        for (j, c) in children.into_iter().enumerate() {
            each(tok, c, j);
        }
    }
}

/// Call `each(tok, span)` for every phrase of every section.
pub fn phrase(tok: &mut Tokenizer, each: fn(&mut Tokenizer, SpanId)) {
    for i in 0..tok.section.len() {
        let phrases = tok.spans[tok.section[i]].phrase.clone();
        for p in phrases {
            each(tok, p);
        }
    }
}

pub fn alpha_numeric(tok: &mut Tokenizer, id: SpanId, _: usize) {
    const PUNCTUATION: &str = "@&/\\#,+()$~%.!^'\";:*?[]<>{}";
    let span = &tok.spans[id];
    let norm = &span.norm;
    if !norm.is_empty() && norm.bytes().all(|b| b.is_ascii_digit()) {
        tok.classify_as(id, Class::Numeric, 1.0);
    } else if span.numerals {
        tok.classify_as(id, Class::AlphaNumeric, 1.0);
    } else if !norm.is_empty() && norm.chars().all(|c| PUNCTUATION.contains(c)) {
        tok.classify_as(id, Class::Punctuation, 1.0);
    } else {
        let single = u16_len(norm) == 1;
        tok.classify_as(id, Class::Alpha, 1.0);
        if single {
            tok.classify_as(id, Class::SingleAlpha, 1.0);
        }
    }
}

pub fn token_position(tok: &mut Tokenizer) {
    let (Some(&first), Some(&last)) = (tok.section.first(), tok.section.last()) else {
        return;
    };
    for c in tok.spans[first].child.clone() {
        if tok.spans[c].prev.is_empty() {
            tok.classify_as(c, Class::StartToken, 1.0);
        }
    }
    for c in tok.spans[last].child.clone() {
        if tok.spans[c].next.is_empty() {
            tok.classify_as(c, Class::EndToken, 1.0);
            if u16_len(&tok.spans[c].norm) == 1 {
                tok.classify_as(c, Class::EndTokenSingleCharacter, 1.0);
            }
        }
    }
}

pub fn house_number(tok: &mut Tokenizer, id: SpanId, _: usize) {
    // Ѐ-ӿ is a-z in the Cyrillic alphabet
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^[0-9]{1,5}[a-zA-Z\x{0400}-\x{04FF}]?$",
            r"|^([0-9]{1,5})-([0-9]{1,5})[a-zA-Z\x{0400}-\x{04FF}]?$",
            r"|^([0-9]{1,5})[a-zA-Z\x{0400}-\x{04FF}]?/([0-9]{1,5})$",
            r"|^([0-9]{1,5})([nsewNSEW])([0-9]{1,5})[a-zA-Z]?$",
            r"|^([nsewNSEW])([0-9]{1,5})([nsewNSEW][0-9]{1,5})?$",
        ))
        .unwrap()
    });
    let span = &tok.spans[id];
    if !span.numerals || !RE.is_match(&span.body) {
        return;
    }
    // a housenumber must not follow a unit type
    if span.prev.first().is_some_and(|&p| tok.has(p, Class::UnitType)) {
        return;
    }
    let digits = span.norm.bytes().take_while(u8::is_ascii_digit).count();
    let confidence = match digits {
        5.. => 0.2,
        4 => 0.9,
        _ => 1.0,
    };
    tok.classify_as(id, Class::HouseNumber, confidence);
}

/// The `zip` patterns of the 15 countries of `PostcodeClassifier` (chromium-i18n), lowercase:
/// `norm` is lowercase, so a case-sensitive match on lowercase patterns equals the JS `/i` match.
pub fn postcode(tok: &mut Tokenizer, id: SpanId, _: usize) {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^(?:[0-9]{5}(?:[ \-][0-9]{4})?", // US
            r"|gir ?0aa|(?:(?:ab|al|b|ba|bb|bd|bf|bh|bl|bn|br|bs|bt|bx|ca|cb|cf|ch|cm|co|cr|ct|cv|cw|da|dd|de|dg|dh|dl|dn|dt|dy|e|ec|eh|en|ex|fk|fy|g|gl|gy|gu|ha|hd|hg|hp|hr|hs|hu|hx|ig|im|ip|iv|je|ka|kt|kw|ky|l|la|ld|le|ll|ln|ls|lu|m|me|mk|ml|n|ne|ng|nn|np|nr|nw|ol|ox|pa|pe|ph|pl|po|pr|rg|rh|rm|s|sa|se|sg|sk|sl|sm|sn|so|sp|sr|ss|st|sw|sy|ta|td|tf|tn|tq|tr|ts|tw|ub|w|wa|wc|wd|wf|wn|wr|ws|wv|yo|ze)(?:[0-9][0-9a-z]? ?[0-9][abd-hjln-uw-z]{2}))|bfpo ?[0-9]{1,4}", // GB
            r"|[0-9]{2} ?[0-9]{3}", // FR
            r"|[0-9]{4}-[0-9]{3}",  // PT
            r"|[0-9]{4}",           // AU, NZ
            r"|[0-9]{3}-?[0-9]{4}", // JP
            r"|[0-9]{6}",           // IN, RU
            r"|[0-9]{5}-?[0-9]{3}", // BR
            r"|[0-9]{2}-[0-9]{3}",  // PL
            r")$"
        ))
        .unwrap()
    });
    // NL: [1-9][0-9]{3} ?(?!SA|SD|SS)[A-Z]{2}, the regex crate has no lookahead
    static NL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[1-9][0-9]{3} ?([a-z]{2})$").unwrap());
    let span = &tok.spans[id];
    if !span.numerals {
        return;
    }
    // no postcode in the start position, unless it is the only token of its section
    if tok.has(id, Class::StartToken) && (!span.prev.is_empty() || !span.next.is_empty()) {
        return;
    }
    let norm = &span.norm;
    let nl = || NL.captures(norm).is_some_and(|c| !matches!(&c[1], "sa" | "sd" | "ss"));
    if RE.is_match(norm) || nl() {
        tok.classify_as(id, Class::Postcode, 1.0);
    }
}

/// Shared by the street prefix and suffix classifiers.
fn street_affix(tok: &mut Tokenizer, id: SpanId, index: &Index, class: Class) {
    let span = &tok.spans[id];
    let norm_len = u16_len(&span.norm);
    if index.contains(span.norm.as_str()) {
        // single letter streets are uncommon
        tok.classify_as(id, class, if norm_len < 2 { 0.2 } else { 1.0 });
        return;
    }
    // abbreviations with a period such as 'str.'
    if span.final_period && drop_last_unit(&span.norm).is_some_and(|n| index.contains(n)) {
        tok.classify_as(id, class, if norm_len < 3 { 0.2 } else { 1.0 });
    }
}

pub fn street_prefix(tok: &mut Tokenizer, id: SpanId, _: usize) {
    if !tok.spans[id].numerals {
        street_affix(tok, id, &resources::STREET_PREFIX, Class::StreetPrefix);
    }
}

pub fn street_suffix(tok: &mut Tokenizer, id: SpanId, pos: usize) {
    // a street suffix is not the first token of its section
    if !tok.spans[id].numerals && pos > 0 {
        street_affix(tok, id, &resources::STREET_SUFFIX, Class::StreetSuffix);
    }
}

pub fn street_proper_name(tok: &mut Tokenizer, id: SpanId, _: usize) {
    let span = &tok.spans[id];
    if !span.numerals && matches!(span.norm.as_str(), "broadway" | "esplanade") {
        tok.classify_as(id, Class::StreetProperName, 0.7);
    }
}

/// Shared by the classifiers that look up `norm` in one index, with a low confidence for one char.
fn lookup(tok: &mut Tokenizer, id: SpanId, index: &Index, class: Class, confidence: f64) {
    let span = &tok.spans[id];
    if !span.numerals && index.contains(span.norm.as_str()) {
        let short = u16_len(&span.norm) < 2;
        tok.classify_as(id, class, if short { 0.2 } else { confidence });
    }
}

pub fn road_type(tok: &mut Tokenizer, id: SpanId, _: usize) {
    lookup(tok, id, &resources::ROAD_TYPE, Class::RoadType, 1.0);
}

pub fn stop_word(tok: &mut Tokenizer, id: SpanId, _: usize) {
    lookup(tok, id, &resources::STOP_WORD, Class::StopWord, 0.75);
}

pub fn toponym(tok: &mut Tokenizer, id: SpanId, _: usize) {
    let span = &tok.spans[id];
    if !span.numerals && resources::TOPONYM.contains(span.norm.as_str()) {
        let langs = Some(vec!["en".to_string()]);
        tok.classify(id, Classification { class: Class::Toponym, confidence: 1.0, langs });
    }
}

/// Germanic compound words such as 'Grolmanstraße', which end with the suffix '-straße'.
pub fn compound_street(tok: &mut Tokenizer, id: SpanId, _: usize) {
    let span = &tok.spans[id];
    // JS compares `norm.substring(body.length - token.length)` with a token of a shorter length
    // than `body`: it can only match when `norm` and `body` have the same length.
    if span.numerals || u16_len(&span.norm) != u16_len(&span.body) {
        return;
    }
    let hit = span.norm.char_indices().skip(1).map(|(i, _)| &span.norm[i..]).find(|s| resources::COMPOUND_STREET.contains(*s));
    if let Some(suffix) = hit {
        // "-burg" also ends the names of towns: "Charlottenburg" is not the street of "Grolmanstrasse 51, Charlottenburg"
        // (pelias/parser#152). With a lower confidence, the other street wins.
        tok.classify_as(id, Class::Street, if suffix == "burg" { 0.9 } else { 1.0 });
    }
}

pub fn directional(tok: &mut Tokenizer, id: SpanId, _: usize) {
    let span = &tok.spans[id];
    if span.numerals {
        return;
    }
    let index = &resources::DIRECTIONAL;
    let abbr = || span.norm.ends_with('.') && drop_last_unit(&span.norm).is_some_and(|n| index.contains(n));
    if index.contains(span.norm.as_str()) || abbr() {
        tok.classify_as(id, Class::Directional, 1.0);
    }
}

pub fn ordinal(tok: &mut Tokenizer, id: SpanId, _: usize) {
    // the JS regex is `^${ord}$` without a group: '^' and '$' bind to the first and last alternatives only
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(r"^((1)st?|(2)nd?|(3)rd?|([4-9])th?)", r"|(0*([0-9]*)(1[0-9])th?)", r"|(0*([0-9]*[02-9])((1)st?|(2)nd?|(3)rd?|([04-9])th?))$",))
            .unwrap()
    });
    let span = &tok.spans[id];
    if span.numerals && RE.is_match(&span.norm) {
        tok.classify_as(id, Class::Ordinal, 1.0);
    }
}

pub fn intersection(tok: &mut Tokenizer, id: SpanId) {
    let span = &tok.spans[id];
    if span.numerals {
        return;
    }
    // a token must come before and after
    let first = &tok.spans[span.child_first.unwrap_or(id)];
    if first.prev.is_empty() || first.next.is_empty() {
        return;
    }
    if matches!(span.norm.as_str(), "&" | "and" | "und" | "@" | "at" | "con" | "an der ecke von") {
        tok.classify_as(id, Class::Intersection, 1.0);
        for c in tok.spans[id].child.clone() {
            tok.classify_as(c, Class::Intersection, 1.0);
        }
    }
}

/// Shared by the phrase classifiers that look up `norm` in one index.
fn phrase_lookup(tok: &mut Tokenizer, id: SpanId, index: &Index, class: Class) {
    let span = &tok.spans[id];
    if !span.numerals && index.contains(span.norm.as_str()) {
        tok.classify_as(id, class, 1.0);
    }
}

pub fn person(tok: &mut Tokenizer, id: SpanId) {
    phrase_lookup(tok, id, &resources::PERSON, Class::Person);
}

pub fn given_name(tok: &mut Tokenizer, id: SpanId) {
    phrase_lookup(tok, id, &resources::GIVEN_NAME, Class::GivenName);
}

pub fn surname(tok: &mut Tokenizer, id: SpanId) {
    phrase_lookup(tok, id, &resources::SURNAME, Class::Surname);
}

pub fn subdivision(tok: &mut Tokenizer, id: SpanId) {
    phrase_lookup(tok, id, &resources::SUBDIVISION, Class::Subdivision);
}

pub fn middle_initial(tok: &mut Tokenizer, id: SpanId) {
    let b = tok.spans[id].body.as_bytes();
    if matches!(b, [c] | [c, b'.'] if c.is_ascii_alphabetic()) {
        tok.classify_as(id, Class::MiddleInitial, 1.0);
    }
}

/// Shared by the personal suffix and title classifiers: `norm.replace(/\.$/, '')`.
fn personal(tok: &mut Tokenizer, id: SpanId, index: &Index, class: Class) {
    let span = &tok.spans[id];
    if !span.numerals && index.contains(span.norm.strip_suffix('.').unwrap_or(&span.norm)) {
        tok.classify_as(id, class, 1.0);
    }
}

pub fn personal_suffix(tok: &mut Tokenizer, id: SpanId) {
    personal(tok, id, &resources::PERSONAL_SUFFIX, Class::PersonalSuffix);
}

pub fn personal_title(tok: &mut Tokenizer, id: SpanId) {
    personal(tok, id, &resources::PERSONAL_TITLE, Class::PersonalTitle);
}

pub fn chain(tok: &mut Tokenizer, id: SpanId) {
    if resources::CHAIN.contains(tok.spans[id].norm.as_str()) {
        tok.classify_as(id, Class::Chain, 1.0);
    }
}

/// A word classifier in JS, though `AddressParser` lists it with the phrase classifiers.
pub fn place(tok: &mut Tokenizer, id: SpanId, _: usize) {
    let span = &tok.spans[id];
    if span.numerals {
        return;
    }
    // not after an intersection
    let first = &tok.spans[span.child_first.unwrap_or(id)];
    if first.prev.first().is_some_and(|&p| tok.has(p, Class::Intersection)) {
        return;
    }
    if resources::PLACE.contains(span.norm.as_str()) {
        tok.classify_as(id, Class::Place, 1.0);
    }
}

pub fn whos_on_first(tok: &mut Tokenizer, id: SpanId) {
    let span = &tok.spans[id];
    let mut confidence = 1.0;
    // not after an intersection, and a penalty after a stop word
    let first = &tok.spans[span.child_first.unwrap_or(id)];
    if let Some(&prev) = first.prev.first() {
        if tok.has(prev, Class::Intersection) {
            return;
        } else if tok.has(prev, Class::StopWord) {
            confidence /= 2.0;
        }
    }
    // not before a street suffix or a place
    let last = &tok.spans[span.child_last.unwrap_or(id)];
    if last.next.first().is_some_and(|&n| tok.has(n, Class::StreetSuffix) || tok.has(n, Class::Place)) {
        return;
    }
    let normalized = normalize(&span.norm);
    let stop_word = tok.has(id, Class::StopWord) || span.child.first().is_some_and(|&c| tok.has(c, Class::StopWord));
    // from most granular to least granular
    let placetypes = [(&resources::WOF_LOCALITY, Class::Locality), (&resources::WOF_REGION, Class::Region), (&resources::WOF_COUNTRY, Class::Country)];
    for (index, class) in placetypes {
        if index.contains(normalized.as_str()) && !stop_word {
            tok.classify_as(id, Class::Area, confidence);
            tok.classify_as(id, class, confidence);
        }
    }
}
