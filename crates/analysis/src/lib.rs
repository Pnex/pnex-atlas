//! The Pelias Analyzers (`pelias/schema` `settings.js`, MIT): text -> tokens with positions,
//! as Elasticsearch gives them (`docs/architecture/run.md` D29).
//!
//! The per-character tables of `lowercase` and `icu_folding` come from the Elasticsearch of the
//! Oracle (`tools/es_char_tables.py`). The tests compare each Analyzer with the golden tokens of
//! the Oracle (`tools/analysis_golden.py`).

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Analyzer {
    Query,
    Zip,
    Unit,
    Housenumber,
    Phrase,
    Street,
    Admin,
    IndexOneEdgeGram,
}

impl Analyzer {
    /// The Elasticsearch name.
    pub fn name(self) -> &'static str {
        match self {
            Analyzer::Query => "peliasQuery",
            Analyzer::Zip => "peliasZip",
            Analyzer::Unit => "peliasUnit",
            Analyzer::Housenumber => "peliasHousenumber",
            Analyzer::Phrase => "peliasPhrase",
            Analyzer::Street => "peliasStreet",
            Analyzer::Admin => "peliasAdmin",
            Analyzer::IndexOneEdgeGram => "peliasIndexOneEdgeGram",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub text: String,
    /// The Lucene position: a removed token leaves a gap.
    pub position: u32,
}

pub fn analyze(analyzer: Analyzer, text: &str) -> Vec<Token> {
    match analyzer {
        Analyzer::Query => {
            let mut t = pelias_tokenizer(&nfkc(&punctuation(text)));
            for f in [lowercase, trim, homoglyphs, icu_folding, remove_ordinals] {
                each(&mut t, f);
            }
            unique_same_position(&mut t);
            t.retain(|t| !t.text.is_empty()); // notnull
            t
        }
        Analyzer::Zip | Analyzer::Unit => {
            let mut t = vec![Token { text: nfkc(&alphanumeric(text)), position: 0 }]; // keyword tokenizer
            for f in [lowercase, trim, icu_folding] {
                each(&mut t, f);
            }
            unique_same_position(&mut t);
            t.retain(|t| !t.text.is_empty());
            t
        }
        // The `*/multiword` synonym filters are empty in Pelias (the `custom_*` files have no rule): not applied.
        // `remove_duplicate_spaces` and `flatten_graph` change nothing on these tokens: not applied.
        Analyzer::Phrase | Analyzer::Street | Analyzer::Admin | Analyzer::IndexOneEdgeGram => {
            let mut t = pelias_tokenizer(&nfkc(&punctuation(text)));
            for f in [lowercase, trim] {
                each(&mut t, f);
            }
            let sets: &[&str] = match analyzer {
                Analyzer::Street => &["custom_street", "personal_titles", "streets", "directionals", "british_american_english"],
                Analyzer::Admin => &["custom_admin", "personal_titles", "place_names"],
                _ => &[
                    "custom_name",
                    "custom_street",
                    "custom_admin",
                    "personal_titles",
                    "place_names",
                    "streets",
                    "directionals",
                    "punctuation",
                    "british_american_english",
                ],
            };
            let mut t = multiplexer(t, sets);
            // Before the folding: "æ" becomes "ae", and these are not homoglyphs.
            each(&mut t, homoglyphs);
            each(&mut t, icu_folding);
            match analyzer {
                Analyzer::Admin => t = word_delimiter(t),
                Analyzer::Street => {
                    each(&mut t, remove_ordinals);
                    each(&mut t, trim);
                }
                Analyzer::IndexOneEdgeGram => {
                    each(&mut t, remove_ordinals);
                    t = edge_ngrams(t, 24);
                }
                _ => each(&mut t, remove_ordinals),
            }
            unique_same_position(&mut t);
            t.retain(|t| !t.text.is_empty());
            t
        }
        Analyzer::Housenumber => {
            // `numeric` char filter, then the standard tokenizer: only digit runs are left.
            let digits: String = text.chars().map(|c| if c.is_ascii_digit() { c } else { ' ' }).collect();
            digits.split(' ').filter(|s| !s.is_empty()).zip(0..).map(|(s, i)| Token { text: s.to_owned(), position: i }).collect()
        }
    }
}

fn each(tokens: &mut [Token], f: fn(&str) -> String) {
    for t in tokens {
        t.text = f(&t.text);
    }
}

/// `punctuation` char filter: the `punctuation.js` blacklist (all but `-` and `&`) is removed.
fn punctuation(s: &str) -> String {
    const BLACKLIST: &str = ".`‘’‛_=?'|\"(){}[]<>*#^$@!~:;+《》—－，。‹›⹂〝〞、：；！·？„“”‟）（【】［］●«»";
    s.chars().filter(|c| !BLACKLIST.contains(*c)).collect()
}

/// `nfkc_normalizer` char filter (ICU NFKC).
fn nfkc(s: &str) -> String {
    s.nfkc().collect()
}

/// `alphanumeric` char filter: `[^a-zA-Z0-9]` -> ``.
fn alphanumeric(s: &str) -> String {
    s.chars().filter(char::is_ascii_alphanumeric).collect()
}

/// `peliasTokenizer`: split on the Java regex `[\s,/\\-]+` (Java `\s` is ASCII only).
fn pelias_tokenizer(s: &str) -> Vec<Token> {
    s.split([' ', '\t', '\n', '\u{0B}', '\u{0C}', '\r', ',', '/', '\\', '-'])
        .filter(|t| !t.is_empty())
        .zip(0..)
        .map(|(t, i)| Token { text: t.to_owned(), position: i })
        .collect()
}

fn table(json: &str) -> HashMap<char, String> {
    let raw: HashMap<String, String> = serde_json::from_str(json).expect("valid table");
    raw.into_iter().map(|(k, v)| (char::from_u32(k.parse().expect("code point")).expect("char"), v)).collect()
}

static LOWERCASE: LazyLock<HashMap<char, String>> = LazyLock::new(|| table(include_str!("data/lowercase.json")));
static FOLDING: LazyLock<HashMap<char, String>> = LazyLock::new(|| table(include_str!("data/icu_folding.json")));

fn map_chars(s: &str, t: &HashMap<char, String>) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match t.get(&c) {
            Some(m) => out.push_str(m),
            None => out.push(c),
        }
    }
    out
}

/// `lowercase` filter: Java `Character.toLowerCase`, one character at a time.
fn lowercase(s: &str) -> String {
    map_chars(s, &LOWERCASE)
}

/// `icu_folding` filter (UTR #30 folding).
fn icu_folding(s: &str) -> String {
    map_chars(s, &FOLDING)
}

/// Not in Pelias: a word with Latin and Cyrillic letters that look the same gets one script (pelias/api#1636). "77а" with a
/// Cyrillic "а" becomes "77a", and "оникiєнка" with a Latin "i" becomes "оникієнка". The script with more letters wins, and
/// a word with digits and no other letter is Latin.
fn homoglyphs(s: &str) -> String {
    const PAIRS: [(char, char); 10] = [('a', 'а'), ('e', 'е'), ('o', 'о'), ('p', 'р'), ('c', 'с'), ('y', 'у'), ('x', 'х'), ('i', 'і'), ('j', 'ј'), ('s', 'ѕ')];
    let latin = |c: char| c.is_ascii_lowercase();
    let cyrillic = |c: char| ('\u{0400}'..='\u{04ff}').contains(&c);
    let (l, c) = s.chars().fold((0, 0), |(l, n), ch| (l + latin(ch) as usize, n + cyrillic(ch) as usize));
    if c == 0 || (l == 0 && !s.chars().any(|ch| ch.is_ascii_digit())) {
        return s.to_owned();
    }
    let to_cyrillic = c > l && s.chars().any(|ch| cyrillic(ch) && !PAIRS.iter().any(|p| p.1 == ch));
    s.chars()
        .map(|ch| match PAIRS.iter().find(|p| if to_cyrillic { p.0 == ch } else { p.1 == ch }) {
            Some(p) if to_cyrillic => p.1,
            Some(p) => p.0,
            None => ch,
        })
        .collect()
}

/// `trim` filter: Java `Character.isWhitespace` at both ends.
fn trim(s: &str) -> String {
    let ws = |c: char| {
        matches!(c, '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | '\u{1C}'..='\u{1F}')
            || (c.is_whitespace() && !matches!(c, '\u{A0}' | '\u{2007}' | '\u{202F}' | '\u{85}'))
    };
    s.trim_matches(ws).to_owned()
}

static ORDINALS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)((^| )((1)st?|(2)nd?|(3)rd?|([4-9])th?)|(([0-9]*)(1[0-9])th?)|(([0-9]*[02-9])((1)st?|(2)nd?|(3)rd?|([04-9])th?))($| ))")
        .expect("valid regex")
});

/// `remove_ordinals` filter (Java `replaceAll`: a group that does not match gives ``).
fn remove_ordinals(s: &str) -> String {
    ORDINALS.replace_all(s, "${2}${4}${5}${6}${7}${9}${10}${12}${14}${15}${16}${17}${18}").into_owned()
}

/// `unique` filter with `only_on_same_position`.
fn unique_same_position(tokens: &mut Vec<Token>) {
    let mut seen: Vec<(u32, String)> = Vec::new();
    tokens.retain(|t| {
        if seen.iter().any(|(p, s)| *p == t.position && *s == t.text) {
            return false;
        }
        seen.push((t.position, t.text.clone()));
        true
    });
}

/// One synonym set: the Lucene `SynonymMap` of the Solr rules `a, b, c` (expand: each term keeps
/// itself and gets all the others, in the rule order, without duplicates).
type Synonyms = HashMap<String, Vec<String>>;

static SYNONYMS: LazyLock<HashMap<String, Synonyms>> = LazyLock::new(|| {
    // `pelias/schema` `synonyms/` (MIT), exported in the `loader.js` order and form.
    let raw: HashMap<String, Vec<String>> = serde_json::from_str(include_str!("data/synonyms.json")).expect("valid synonyms");
    raw.into_iter()
        .map(|(set, rules)| {
            let mut map: Synonyms = HashMap::new();
            for rule in rules {
                // shortcut: no rule of Pelias uses `=>` or more than one word; the golden tests would show a new one.
                // Each term goes through the chain before the synonym filter (char filters, tokenizer, lowercase, trim).
                let terms: Vec<String> = rule
                    .split(',')
                    .filter_map(|term| {
                        let t = pelias_tokenizer(&nfkc(&punctuation(term)));
                        match t.as_slice() {
                            [one] => Some(trim(&lowercase(&one.text))),
                            _ => None,
                        }
                    })
                    .collect();
                for (i, input) in terms.iter().enumerate() {
                    let outputs = map.entry(input.clone()).or_default();
                    for (j, output) in terms.iter().enumerate() {
                        if i != j && !outputs.contains(output) {
                            outputs.push(output.clone());
                        }
                    }
                }
            }
            (set, map)
        })
        .collect()
});

/// A term that the synonyms of `custom_street` add, or its start (edge n-gram): the Oracle does not have these rules
/// (pelias/schema#441, #508).
pub fn is_custom_street(term: &str) -> bool {
    SYNONYMS.get("custom_street").is_some_and(|set| set.values().flatten().any(|t| icu_folding(&remove_ordinals(t)).starts_with(term)))
}

/// `multiplexer` of synonym filters, `preserve_original: false`: each filter gives the token (it keeps the
/// original) and its synonyms, at the same position. The duplicates at one position are removed.
fn multiplexer(tokens: Vec<Token>, sets: &[&str]) -> Vec<Token> {
    let mut out = Vec::new();
    for t in tokens {
        let start = out.len();
        for set in sets {
            let syns = SYNONYMS.get(*set).and_then(|m| m.get(&t.text));
            for text in std::iter::once(&t.text).chain(syns.into_iter().flatten()) {
                if !out[start..].iter().any(|o: &Token| o.text == *text) {
                    out.push(Token { text: text.clone(), position: t.position });
                }
            }
        }
    }
    out
}

/// `edge_ngram` filter (1 to `max` code points). A token without a gram is removed.
fn edge_ngrams(tokens: Vec<Token>, max: usize) -> Vec<Token> {
    let mut out = Vec::new();
    for t in tokens {
        let ends: Vec<usize> = t.text.char_indices().skip(1).map(|(i, _)| i).chain([t.text.len()]).take(max).collect();
        if t.text.is_empty() {
            continue;
        }
        out.extend(ends.into_iter().map(|e| Token { text: t.text[..e].to_owned(), position: t.position }));
    }
    out
}

/// The character types of the Lucene `WordDelimiterIterator`.
const LOWER: u8 = 1;
const UPPER: u8 = 2;
const DIGIT: u8 = 4;
const DELIM: u8 = 8;
const ALPHA: u8 = LOWER | UPPER;

fn char_type(c: char) -> u8 {
    if c.is_lowercase() {
        LOWER
    } else if c.is_uppercase() {
        UPPER
    } else if c.is_numeric() {
        DIGIT
    } else if c.is_alphabetic() || is_mark(c) {
        ALPHA
    } else {
        DELIM
    }
}

/// Unicode marks (Mn, Mc, Me), which Lucene counts as letters.
fn is_mark(c: char) -> bool {
    unicode_normalization::char::is_combining_mark(c)
}

/// `word_delimiter` filter with the default options: split at the delimiters, between letters and
/// digits, and at a lower-to-upper case change. The parts after the first move the later positions.
fn word_delimiter(tokens: Vec<Token>) -> Vec<Token> {
    let (mut out, mut last_in, mut out_pos, mut pending) = (Vec::new(), -1i64, -1i64, 0i64);
    for t in tokens {
        pending += t.position as i64 - last_in;
        last_in = t.position as i64;
        let chars: Vec<(usize, char)> = t.text.char_indices().collect();
        let mut parts: Vec<&str> = Vec::new();
        let mut start: Option<usize> = None;
        let mut last_type = 0;
        for (k, &(i, c)) in chars.iter().enumerate() {
            let ty = char_type(c);
            if ty == DELIM {
                if let Some(s) = start.take() {
                    parts.push(&t.text[s..i]);
                }
            } else {
                let brk = start.is_some() && ty & last_type == 0 && !(last_type & UPPER != 0 && ty & ALPHA != 0);
                if brk {
                    parts.push(&t.text[start.expect("checked")..i]);
                    start = Some(i);
                } else if start.is_none() {
                    start = Some(i);
                }
            }
            last_type = ty;
            if k == chars.len() - 1
                && let Some(s) = start.take()
            {
                parts.push(&t.text[s..]);
            }
        }
        for (k, part) in parts.into_iter().enumerate() {
            out_pos += if k == 0 { pending } else { 1 };
            if k == 0 {
                pending = 0;
            }
            out.push(Token { text: part.to_owned(), position: out_pos as u32 });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(a: Analyzer, s: &str) -> Vec<String> {
        analyze(a, s).into_iter().map(|t| t.text).collect()
    }

    #[test]
    fn query_basics() {
        assert_eq!(texts(Analyzer::Query, "foo-bar baz/42"), ["foo", "bar", "baz", "42"]);
        assert_eq!(texts(Analyzer::Query, "26th Straße"), ["26", "strasse"]);
        assert_eq!(texts(Analyzer::Query, "McDonald's"), ["mcdonalds"]);
    }

    #[test]
    fn mixed_scripts() {
        assert_eq!(homoglyphs("77а"), "77a");
        assert_eq!(homoglyphs("оникiєнка"), "оникієнка");
        assert_eq!(homoglyphs("олега"), "олега");
        assert_eq!(homoglyphs("cafe"), "cafe");
        assert_eq!(homoglyphs("сафе"), "сафе");
        assert_eq!(analyze(Analyzer::Query, "Оникiєнка 77а"), analyze(Analyzer::Query, "Оникієнка 77a"));
    }

    #[test]
    fn custom_street_synonyms() {
        // pelias/schema#441: the ordinal in letters and in digits give one term, at the index.
        for name in ["Eighth Avenue", "8th Avenue"] {
            assert!(texts(Analyzer::Street, name).contains(&"8".to_owned()), "{name}");
        }
        assert!(texts(Analyzer::Street, "Eighth Avenue").contains(&"eighth".to_owned()));
        assert!(texts(Analyzer::Street, "8th Avenue").contains(&"eighth".to_owned()));
        // pelias/schema#508: Estonian street abbreviations.
        assert!(texts(Analyzer::Street, "Pärnu mnt").contains(&"maantee".to_owned()));
        assert!(texts(Analyzer::Street, "Pärnu maantee").contains(&"mnt".to_owned()));
        assert!(texts(Analyzer::Phrase, "Lehtmäe tn").contains(&"tanav".to_owned()));
    }
}
