//! `address_parser.c`: `address_parser_parse`, its context (`address_parser_context_fill`) and its features
//! (`address_parser_features`). The features are byte strings, as in C.

use super::Parser;
use super::search::{Phrase, memberships, search_tokens};
use super::token::{self, Token};
use super::unicode::is_hyphen;

/// The state features and the features of the previous tag of one token.
pub type Features = (Vec<Vec<u8>>, Vec<Vec<u8>>);

const UNKNOWN_WORD: &[u8] = b"UNKNOWN";
const UNKNOWN_NUMERIC: &[u8] = b"UNKNOWN_NUMERIC";
const RARE_WORD_THRESHOLD: u32 = 50;

// `LIBPOSTAL_ADDRESS_*`
const ANY: u32 = 1 << 0;
const NAME: u32 = 1 << 1;
const HOUSE_NUMBER: u32 = 1 << 2;
const STREET: u32 = 1 << 3;
const UNIT: u32 = 1 << 4;
const LEVEL: u32 = 1 << 5;
const STAIRCASE: u32 = 1 << 6;
const ENTRANCE: u32 = 1 << 7;
const CATEGORY: u32 = 1 << 8;
const NEAR: u32 = 1 << 9;
const POSTAL_CODE: u32 = 1 << 14;
const PO_BOX: u32 = 1 << 15;
const DICTIONARY_TOPONYM: u16 = 100;

// `ADDRESS_COMPONENT_*` (bitset of the admin phrase types) and `ADDRESS_PARSER_BOUNDARY_*` (an enum).
const COMPONENTS: [(u32, &str); 9] = [
    (1 << 3, "suburb"),
    (1 << 5, "city"),
    (1 << 4, "city_district"),
    (1 << 7, "island"),
    (1 << 8, "state_district"),
    (1 << 9, "state"),
    (1 << 11, "country_region"),
    (1 << 13, "country"),
    (1 << 14, "world_region"),
];
const SUBURB: u32 = 1;
const CITY_DISTRICT: u32 = 2;
const CITY: u32 = 3;
const STATE_DISTRICT: u32 = 4;
const ISLAND: u32 = 5;
const STATE: u32 = 6;
const COUNTRY_REGION: u32 = 7;
const COUNTRY: u32 = 8;
const WORLD_REGION: u32 = 9;

/// `feature_array_add`: the parts joined with `|`; a part (but the last) loses a final `|`.
fn feat(parts: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for (k, p) in parts.iter().enumerate() {
        if k + 1 < parts.len() {
            let p = if p.last() == Some(&b'|') {
                &p[..p.len() - 1]
            } else {
                p
            };
            out.extend_from_slice(p);
            out.push(b'|');
        } else {
            out.extend_from_slice(p);
        }
    }
    out
}

/// The strings of a `cstring_array`: each normalized token.
struct Strings {
    buf: Vec<u8>,
    tokens: Vec<Token>,
}

impl Strings {
    fn get(&self, i: usize) -> &[u8] {
        let t = self.tokens[i];
        &self.buf[t.offset..t.offset + t.len]
    }
    /// `cstring_array_get_phrase`: the strings of the phrase, joined with a space.
    fn phrase(&self, p: Phrase) -> Vec<u8> {
        let mut out = Vec::new();
        for k in p.start..p.start + p.len {
            if (k as usize) < self.tokens.len() {
                out.extend_from_slice(self.get(k as usize));
            }
            if k + 1 < p.start + p.len {
                out.push(b' ');
            }
        }
        out
    }
}

/// `address_parser_context_t` after `address_parser_context_fill`.
struct Context {
    /// The text of the tokens (the normalized string) and the tokens.
    text: String,
    tokens: Vec<Token>,
    normalized: Strings,
    admin: Strings,
    address_phrases: Vec<Phrase>,
    address_memberships: Vec<i64>,
    prefix_phrases: Vec<Phrase>,
    suffix_phrases: Vec<Phrase>,
    component_phrases: Vec<Phrase>,
    component_memberships: Vec<i64>,
    postal_code_phrases: Vec<Phrase>,
    postal_code_memberships: Vec<i64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PhraseType {
    Null,
    Dictionary,
    Component,
    Prefix,
    Suffix,
}

fn phrase_at(phrases: &[Phrase], m: &[i64], i: usize) -> Phrase {
    match m.get(i) {
        Some(&j) if j >= 0 => phrases[j as usize],
        _ => Phrase::default(),
    }
}

fn is_numeric_kind(k: u16) -> bool {
    k == token::NUMERIC || k == token::IDEOGRAPHIC_NUMBER
}

/// `add_ngrams`: the n-grams of characters of `s`; `_` marks a side that is not the end of the word.
fn ngrams(s: &[u8], n: usize, prefix: bool, suffix: bool) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let len = s.len();
    let mut lengths: Vec<usize> = Vec::with_capacity(n);
    let (mut gram_len, mut gram_offset, mut idx) = (0usize, 0usize, 0usize);
    let mut beginning = true;
    while idx < len {
        let (cl, cp) = super::search::iterate(s, idx);
        if cl <= 0 || cp == 0 {
            break;
        }
        let cl = cl as usize;
        if lengths.len() < n {
            lengths.push(cl);
            gram_len += cl;
        }
        if lengths.len() == n && (!out.is_empty() || idx + cl < len) {
            let mut g = Vec::new();
            if beginning {
                beginning = false;
            } else {
                if prefix {
                    g.push(b'_');
                }
                gram_len -= lengths[0];
                gram_offset += lengths[0];
                gram_len += cl;
                lengths.remove(0);
                lengths.push(cl);
            }
            g.extend_from_slice(&s[gram_offset..(gram_offset + gram_len).min(len)]);
            if idx + cl < len && suffix {
                g.push(b'_');
            }
            out.push(g);
        }
        idx += cl;
    }
    out
}

/// `string_next_hyphen_index`.
fn next_hyphen(s: &[u8]) -> Option<usize> {
    let mut idx = 0;
    while idx < s.len() {
        let (cl, cp) = super::search::iterate(s, idx);
        if cl <= 0 || cp == 0 {
            break;
        }
        if is_hyphen(char::from_u32(cp as u32).unwrap_or('\0')) {
            return Some(idx);
        }
        idx += cl as usize;
    }
    None
}

/// The byte range `[a, a + n)` of `w`, cut at a NUL, empty out of `w` (C reads past the string there).
fn bytes_at(w: &[u8], a: isize, n: usize) -> Vec<u8> {
    if a < 0 || a as usize > w.len() {
        return Vec::new();
    }
    w[a as usize..(a as usize + n).min(w.len())].to_vec()
}

impl Parser {
    fn vocab_freq(&self, w: &[u8]) -> u32 {
        self.vocab.data(w).unwrap_or(0)
    }

    fn components(&self, data: u32) -> u32 {
        self.dictionary
            .values
            .get(data as usize)
            .map_or(0, |v| v.components)
    }

    /// `is_valid_dictionary_phrase`.
    fn valid_dictionary_phrase(&self, p: Phrase) -> bool {
        let Some(v) = self.dictionary.values.get(p.data as usize) else {
            return false;
        };
        let kinds = STREET
            | HOUSE_NUMBER
            | NAME
            | CATEGORY
            | NEAR
            | UNIT
            | LEVEL
            | ENTRANCE
            | STAIRCASE
            | POSTAL_CODE
            | PO_BOX;
        v.components & kinds != 0
            && v.expansions
                .iter()
                .any(|e| !e.dictionary_ids.contains(&DICTIONARY_TOPONYM))
    }

    /// `address_parser_context_fill`. `strings` are the tokens of the normalized text.
    fn context(&self, text: String, tokens: Vec<Token>) -> Context {
        use super::normalize::{normalize_token, token_options};
        let fill = |options| {
            let mut buf = String::new();
            let mut toks = Vec::with_capacity(tokens.len());
            for &t in &tokens {
                let off = buf.len();
                normalize_token(&mut buf, &text, t, options);
                toks.push(Token {
                    offset: off,
                    len: buf.len() - off,
                    kind: t.kind,
                });
                buf.push('\0');
            }
            Strings {
                buf: buf.into_bytes(),
                tokens: toks,
            }
        };
        let normalized = fill(token_options::PARSER);
        let admin = fill(token_options::ADMIN);
        let n = tokens.len();
        let address_phrases = self
            .dictionary
            .search_tokens(&normalized.buf, &normalized.tokens);
        let address_memberships = memberships(&address_phrases, n);
        let words = |t: &Token| &text.as_bytes()[t.offset..t.offset + t.len];
        let prefix_phrases = tokens
            .iter()
            .map(|t| self.dictionary.search_prefix(words(t)))
            .collect();
        let suffix_phrases = tokens
            .iter()
            .map(|t| self.dictionary.search_suffix(words(t)))
            .collect();
        let component_phrases = search_tokens(&self.phrases, &admin.buf, &admin.tokens);
        let mut component_memberships = memberships(&component_phrases, n);
        for p in &component_phrases {
            // `is_valid_component_phrase`: a phrase of digits only is not an admin phrase.
            let digits = (p.start..p.start + p.len).all(|k| {
                let s = admin.get(k as usize);
                std::str::from_utf8(s).is_ok_and(|s| s.chars().all(super::unicode::is_digit))
            });
            if digits {
                for j in p.start..p.start + p.len {
                    if let Some(m) = component_memberships.get_mut(j as usize) {
                        *m = -1;
                    }
                }
            }
        }
        let postal_code_phrases = search_tokens(&self.postal_codes, &admin.buf, &admin.tokens);
        let postal_code_memberships = memberships(&postal_code_phrases, n);
        Context {
            text,
            tokens,
            normalized,
            admin,
            address_phrases,
            address_memberships,
            prefix_phrases,
            suffix_phrases,
            component_phrases,
            component_memberships,
            postal_code_phrases,
            postal_code_memberships,
        }
    }

    /// `word_or_phrase_at_index`.
    fn word_or_phrase(&self, c: &Context, i: usize) -> (Vec<u8>, PhraseType, Phrase) {
        let phrase = phrase_at(&c.address_phrases, &c.address_memberships, i);
        let component = phrase_at(&c.component_phrases, &c.component_memberships, i);
        if phrase.len > 0 && self.valid_dictionary_phrase(phrase) && component.len <= phrase.len {
            return (c.normalized.phrase(phrase), PhraseType::Dictionary, phrase);
        }
        if component.len > 0 {
            return (c.admin.phrase(component), PhraseType::Component, component);
        }
        let word = c.normalized.get(i).to_vec();
        let (pre, suf) = (c.prefix_phrases[i], c.suffix_phrases[i]);
        if suf.len > 0 && self.components(suf.data) & STREET != 0 {
            return (word, PhraseType::Suffix, suf);
        }
        if pre.len > 0 && self.components(pre.data) != ANY {
            return (word, PhraseType::Prefix, pre);
        }
        (word, PhraseType::Null, Phrase::default())
    }

    /// `address_parser_features` for the token `idx`: the state features and the features of the previous tag.
    fn features(&self, c: &Context, idx: usize) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
        let mut f: Vec<Vec<u8>> = Vec::new();
        let mut prev_tag: Vec<Vec<u8>> = Vec::new();
        let n = c.tokens.len();
        let tok = c.tokens[idx];
        let mut last_index = idx as isize - 1;
        let mut next_index = idx as isize + 1;
        let word_pre_norm = &c.text.as_bytes()[tok.offset..tok.offset + tok.len];
        let mut word: Vec<u8> = c.normalized.get(idx).to_vec();
        let phrase = phrase_at(&c.address_phrases, &c.address_memberships, idx);
        let mut component_phrase = match c.component_memberships.get(idx) {
            Some(&j) if j >= 0 => c.component_phrases[j as usize],
            _ => Phrase::default(),
        };
        let mut phrase_string: Option<Vec<u8>> = None;
        let mut component_phrase_string: Option<Vec<u8>> = None;
        let mut add_word_feature = true;

        let add_phrase_features =
            |f: &mut Vec<Vec<u8>>, types: u32, component: u32, kind: &str, s: &[u8]| {
                if types == component {
                    f.push(feat(&[b"unambiguous phrase type", kind.as_bytes()]));
                    f.push(feat(&[
                        b"unambiguous phrase type+phrase",
                        kind.as_bytes(),
                        s,
                    ]));
                } else if types & component != 0 {
                    f.push(feat(&[b"phrase type+phrase", kind.as_bytes(), s]));
                }
            };

        if phrase.len > 0 && phrase.len >= component_phrase.len {
            last_index = phrase.start as isize - 1;
            next_index = (phrase.start + phrase.len) as isize;
            if self.valid_dictionary_phrase(phrase) {
                let types = self.components(phrase.data);
                let s = c.normalized.phrase(phrase);
                add_word_feature = false;
                for (bit, kind) in [
                    (STREET, "street"),
                    (NAME, "name"),
                    (CATEGORY, "category"),
                    (UNIT, "unit"),
                    (PO_BOX, "po_box"),
                    (LEVEL, "level"),
                    (ENTRANCE, "entrance"),
                    (STAIRCASE, "staircase"),
                    (HOUSE_NUMBER, "house_number"),
                    (POSTAL_CODE, "postal_code"),
                ] {
                    add_phrase_features(&mut f, types, bit, kind, &s);
                }
                phrase_string = Some(s);
            }
        }

        if component_phrase.len > 0 && component_phrase.len >= phrase.len {
            component_phrase = c.component_phrases[c.component_memberships[idx] as usize];
            let s = c.admin.phrase(component_phrase);
            let Some(&v) = self.phrase_types.get(component_phrase.data as usize) else {
                return (f, prev_tag);
            };
            let (types, most_common) = (v & 0xFFFF, v >> 16);
            if last_index >= component_phrase.start as isize - 1 {
                last_index = component_phrase.start as isize - 1;
            }
            if next_index < (component_phrase.start + component_phrase.len) as isize {
                next_index = (component_phrase.start + component_phrase.len) as isize;
            }
            if types > 0 {
                f.push(feat(&[b"phrase", &s]));
                add_word_feature = false;
                for (bit, kind) in COMPONENTS {
                    add_phrase_features(&mut f, types, bit, kind, &s);
                }
            }
            // As in C: a bitset compared with an enum value.
            if types != most_common {
                let kind = match most_common {
                    CITY => Some("commonly city"),
                    COUNTRY => Some("commonly country"),
                    SUBURB => Some("commonly suburb"),
                    CITY_DISTRICT => Some("commonly city_district"),
                    STATE => Some("commonly state"),
                    COUNTRY_REGION => Some("commonly country_region"),
                    STATE_DISTRICT => Some("commonly state_district"),
                    ISLAND => Some("commonly island"),
                    _ => None,
                };
                if let Some(k) = kind {
                    f.push(feat(&[k.as_bytes(), &s]));
                }
            }
            component_phrase_string = Some(s);
        }

        if let Some(&pi) = c.postal_code_memberships.get(idx).filter(|&&j| j >= 0) {
            let pc = c.postal_code_phrases[pi as usize];
            if last_index >= pc.start as isize - 1 {
                last_index = pc.start as isize - 1;
            }
            if next_index < (pc.start + pc.len) as isize {
                next_index = (pc.start + pc.len) as isize;
            }
            let context_at = |k: isize| match c.component_memberships.get(k as usize) {
                Some(&j) if j >= 0 => self
                    .postal_code_contexts
                    .has_edge(pc.data, c.component_phrases[j as usize].data),
                _ => false,
            };
            let mut have_admin = last_index >= 0 && context_at(last_index);
            if !have_admin && next_index < n as isize {
                have_admin = context_at(next_index);
            }
            if have_admin {
                f.push(b"postcode have context".to_vec());
                f.push(feat(&[b"postcode have context", &word]));
            } else {
                f.push(feat(&[b"postcode no context", &word]));
            }
        }

        let word_freq = self.vocab_freq(&word);
        let is_word = token::is_word(tok.kind);
        let mut is_unknown_word = false;
        let (mut prefix_len, mut suffix_len) = (0usize, 0usize);

        if add_word_feature {
            f.push(b"bias".to_vec());
            let (pre, suf) = (c.prefix_phrases[idx], c.suffix_phrases[idx]);
            if pre.len > 0 && self.components(pre.data) != ANY {
                prefix_len = pre.len as usize;
                f.push(feat(&[b"prefix", &bytes_at(word_pre_norm, 0, prefix_len)]));
            }
            if suf.len > 0 && self.components(suf.data) & STREET != 0 {
                suffix_len = suf.len as usize;
                f.push(feat(&[
                    b"suffix",
                    &bytes_at(
                        word_pre_norm,
                        word_pre_norm.len() as isize - suffix_len as isize,
                        suffix_len,
                    ),
                ]));
            }
            if word_freq <= RARE_WORD_THRESHOLD && is_word {
                let mut offset = 0usize;
                let (mut first, mut last, mut hyphenated) = (true, true, false);
                loop {
                    let rest = &word[offset.min(word.len())..];
                    let nh = next_hyphen(rest);
                    let mut sub: &[u8] = &word;
                    if let Some(h) = nh {
                        hyphenated = true;
                        sub = &rest[..h];
                        last = false;
                    } else if hyphenated {
                        sub = rest;
                        last = true;
                    }
                    let add_prefix = first && prefix_len < sub.len();
                    let add_suffix = last && suffix_len < sub.len();
                    let mut sub_freq = word_freq;
                    if hyphenated {
                        sub_freq = self.vocab_freq(sub);
                        if sub_freq > 0 {
                            f.push(feat(&[b"sub_word", sub]));
                        }
                    }
                    if sub_freq <= RARE_WORD_THRESHOLD {
                        for ng in 3..=6usize {
                            let (p, s) = (
                                if add_prefix { prefix_len } else { 0 },
                                if add_suffix { suffix_len } else { 0 },
                            );
                            // `add_ngram_features`
                            let len = sub.len();
                            if len == 0 || ng < len {
                                let body = &sub[p.min(len)..len.saturating_sub(s).max(p.min(len))];
                                let num = ng.to_string();
                                for g in ngrams(body, ng, p == 0, s == 0) {
                                    let pre: &[u8] = if hyphenated { b"sub_word" } else { b"word" };
                                    f.push(feat(&[pre, b"ngrams", num.as_bytes(), &g]));
                                }
                            }
                        }
                    }
                    offset += nh.map_or(0, |h| h + 1);
                    first = false;
                    if nh.is_none() {
                        break;
                    }
                }
            }
            if word_freq > 0 {
                f.push(feat(&[b"word", &word]));
            } else {
                word = if !is_numeric_kind(tok.kind) {
                    UNKNOWN_WORD.to_vec()
                } else {
                    UNKNOWN_NUMERIC.to_vec()
                };
                if is_word {
                    is_unknown_word = true;
                }
            }
            if idx == 0 && !is_unknown_word {
                f.push(feat(&[b"first word", &word]));
            }
        } else if let Some(s) = &component_phrase_string {
            word = s.clone();
        } else if let Some(s) = &phrase_string {
            word = s.clone();
        }

        if last_index == idx as isize - 1 {
            prev_tag.push(feat(&[b"word", &word]));
        }

        let plain = |t: PhraseType| {
            matches!(
                t,
                PhraseType::Null | PhraseType::Suffix | PhraseType::Prefix
            )
        };
        if last_index >= 0 {
            let (mut pw, t, _) = self.word_or_phrase(c, last_index as usize);
            if plain(t) && self.vocab_freq(&pw) == 0 {
                pw = if !token::is_numeric(c.tokens[last_index as usize].kind) {
                    UNKNOWN_WORD.to_vec()
                } else {
                    UNKNOWN_NUMERIC.to_vec()
                };
            }
            f.push(feat(&[b"prev word", &pw]));
            if last_index == idx as isize - 1 {
                prev_tag.push(feat(&[b"prev word", &pw]));
            }
            f.push(feat(&[b"prev word+word", &pw, &word]));
        }

        if next_index < n as isize {
            let (mut nw, t, _) = self.word_or_phrase(c, next_index as usize);
            if plain(t) && self.vocab_freq(&nw) == 0 {
                nw = if !token::is_numeric(c.tokens[next_index as usize].kind) {
                    UNKNOWN_WORD.to_vec()
                } else {
                    UNKNOWN_NUMERIC.to_vec()
                };
            }
            f.push(feat(&[b"next word", &nw]));
            f.push(feat(&[b"word+next word", &word, &nw]));

            if idx == 0 && add_word_feature && is_unknown_word {
                self.long_context(c, &mut f);
            }
        }
        (f, prev_tag)
    }

    /// The long-context features of an unknown first word: the next numbers and phrases at its right.
    fn long_context(&self, c: &Context, f: &mut Vec<Vec<u8>>) {
        let (mut seen_number, mut seen_phrase) = (false, false);
        for r in 1..c.tokens.len() {
            let rt = c.tokens[r];
            let (rw, t, rp) = self.word_or_phrase(c, r);
            if t == PhraseType::Component {
                continue;
            }
            if rp.len > 0 {
                let comps = self.components(rp.data);
                let rel: &[u8] = if seen_number {
                    b"after number"
                } else {
                    b"before number"
                };
                seen_phrase = true;
                let pre_len = c.tokens[r].len as isize;
                let affix: Option<(&[u8], Vec<u8>)> = match t {
                    PhraseType::Suffix => Some((
                        b"suffix",
                        bytes_at(&rw, pre_len - rp.len as isize, rp.len as usize),
                    )),
                    PhraseType::Prefix => Some((b"prefix", bytes_at(&rw, 0, rp.len as usize))),
                    _ => None,
                };
                if comps & STREET != 0 && comps & NAME == 0 {
                    f.push(feat(&[b"first word unknown+street phrase right", rel]));
                    f.push(feat(&[b"first word unknown+street phrase right", rel, &rw]));
                    if let Some((k, a)) = &affix {
                        f.push(feat(&[b"first word unknown+street affix right", rel, k, a]));
                    }
                    break;
                } else if comps & NAME != 0 && comps & STREET == 0 {
                    f.push(feat(&[b"first word unknown+venue phrase right", rel]));
                    f.push(feat(&[b"first word unknown+venue phrase right", rel, &rw]));
                    if let Some((k, a)) = &affix {
                        f.push(feat(&[b"first word unknown+venue affix right", rel, k, a]));
                    }
                } else if comps & (NAME | STREET) != 0 {
                    if seen_number {
                        f.push(b"first word unknown+number+ambiguous phrase right".to_vec());
                        f.push(feat(&[
                            b"first word unknown+number+ambiguous phrase right",
                            &rw,
                        ]));
                        if let Some((k, a)) = &affix {
                            f.push(feat(&[
                                b"first word unknown+number+ambiguous affix right",
                                k,
                                a,
                            ]));
                        }
                        break;
                    } else {
                        continue;
                    }
                }
                if seen_number {
                    break;
                }
            }
            if token::is_numeric(rt.kind) {
                seen_number = true;
                let rel: &[u8] = if seen_phrase {
                    b"after phrase"
                } else {
                    b"before phrase"
                };
                f.push(feat(&[b"first word unknown+number right", rel]));
                f.push(feat(&[b"first word unknown+number right", rel, &rw]));
                if seen_phrase {
                    break;
                }
            }
        }
    }

    /// The tokens of the parser: the tokens of the normalized text without the separators and the ignorable
    /// tokens.
    fn parser_tokens(normalized: &str) -> Vec<Token> {
        use token::*;
        super::scanner::tokenize(normalized)
            .into_iter()
            .filter(|t| {
                !matches!(
                    t.kind,
                    COMMA
                        | NEWLINE
                        | HYPHEN
                        | DASH
                        | BREAKING_DASH
                        | SEMICOLON
                        | PUNCT_OPEN
                        | PUNCT_CLOSE
                        | INVALID_CHAR
                        | PERIOD
                        | COLON
                )
            })
            .collect()
    }

    /// The features of each token (for the differential test with the features that C prints).
    pub fn all_features(&self, address: &str) -> Vec<Features> {
        let text = super::normalize::normalize_string(address);
        let tokens = Self::parser_tokens(&text);
        let c = self.context(text, tokens);
        (0..c.tokens.len())
            .map(|i| {
                let (f, p) = self.features(&c, i);
                // The first token has no previous tag: C does not print these features.
                (f, if i == 0 { Vec::new() } else { p })
            })
            .collect()
    }

    /// `libpostal_parse_address` with the default options: the (label, value) pairs in the order of the text.
    pub fn parse(&self, address: &str) -> Vec<(String, String)> {
        let text = super::normalize::normalize_string(address);
        let tokens = Self::parser_tokens(&text);
        let c = self.context(text, tokens);
        let n = c.tokens.len();

        // The whole text is one known admin phrase, or one postal code: no sequence prediction.
        let (only, postal) = if c.component_phrases.len() == 1 {
            (c.component_phrases[0], false)
        } else if c.postal_code_phrases.len() == 1 {
            (c.postal_code_phrases[0], true)
        } else {
            (Phrase::default(), false)
        };
        if only.start == 0 && only.len as usize == n && only.len > 0 {
            let label = if postal {
                Some("postcode")
            } else {
                match self.phrase_types.get(only.data as usize).map(|v| v >> 16) {
                    Some(CITY) => Some("city"),
                    Some(STATE) => Some("state"),
                    Some(COUNTRY) => Some("country"),
                    Some(STATE_DISTRICT) => Some("state_district"),
                    Some(COUNTRY_REGION) => Some("country_region"),
                    Some(SUBURB) => Some("suburb"),
                    Some(CITY_DISTRICT) => Some("city_district"),
                    Some(WORLD_REGION) => Some("world_region"),
                    _ => None,
                }
            };
            if let Some(l) = label {
                return vec![(l.to_string(), c.text.clone())];
            }
        }

        let features: Vec<_> = (0..n).map(|i| self.features(&c, i)).collect();
        let labels = self.crf.predict(&features);
        let mut out: Vec<(String, String)> = Vec::new();
        for i in 0..n {
            let t = c.tokens[i];
            let s = &c.text[t.offset..t.offset + t.len];
            let label = &self.crf.classes[labels[i]];
            match out.last_mut() {
                Some((l, v)) if l == label => {
                    let p = c.tokens[i - 1];
                    if t.offset > p.offset + p.len {
                        v.push(' ');
                    }
                    v.push_str(s);
                }
                _ => out.push((label.clone(), s.to_string())),
            }
        }
        out
    }
}

#[cfg(all(test, feature = "c-oracle"))]
mod tests {
    #[test]
    fn parse_as_c() {
        let Ok(dir) = std::env::var("PNEX_ATLAS_LIBPOSTAL_DATA") else {
            return;
        };
        crate::c::setup(&dir).unwrap();
        let parser = super::Parser::load(std::path::Path::new(&dir)).unwrap();
        let (mut n, mut bad) = (0, 0);
        for text in crate::port::scanner::tests::texts() {
            let text = text.replace('\0', " ");
            let (ours, theirs) = (parser.parse(&text), crate::c::parse(&text).unwrap());
            n += 1;
            if ours != theirs {
                bad += 1;
                if bad <= 10 {
                    eprintln!("{text:?}\n  c:    {theirs:?}\n  port: {ours:?}");
                }
            }
        }
        eprintln!("{n} texts");
        assert_eq!(bad, 0);
    }
}
