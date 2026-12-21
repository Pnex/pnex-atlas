//! `scanner.re`: the tokenizer. The rules come from `scanner_rules.rs` (generated). As re2c, the longest
//! match wins, then the first rule: a lazy DFA of all the rules with `MatchKind::All` gives both.

use super::token::{self, Token};
use regex_automata::hybrid::dfa::{Cache, DFA};
use regex_automata::{Anchored, Input, MatchKind};
use std::collections::HashMap;
use std::sync::OnceLock;

#[path = "scanner_rules.rs"]
mod rules;

struct Scanner {
    dfa: DFA,
    kinds: Vec<u16>,
}

fn expand(pat: &str, defs: &HashMap<&str, &str>, memo: &mut HashMap<String, String>) -> String {
    let mut out = String::with_capacity(pat.len());
    let mut rest = pat;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let j = rest[i..].find('}').unwrap() + i;
        let name = &rest[i + 1..j];
        // `\x{..}` is an escape and `{n,m}` a repetition: both stay.
        if rest[..i].ends_with("\\x") || name.starts_with(|c: char| c.is_ascii_digit()) {
            out.push_str(&rest[i..=j]);
        } else {
            if !memo.contains_key(name) {
                let e = expand(defs[name], defs, memo);
                memo.insert(name.to_string(), e);
            }
            out.push_str("(?:");
            out.push_str(&memo[name]);
            out.push(')');
        }
        rest = &rest[j + 1..];
    }
    out.push_str(rest);
    out
}

fn scanner() -> &'static Scanner {
    static S: OnceLock<Scanner> = OnceLock::new();
    S.get_or_init(|| {
        let defs: HashMap<&str, &str> = rules::DEFS.iter().copied().collect();
        let mut memo = HashMap::new();
        let pats: Vec<String> = rules::RULES
            .iter()
            .map(|(p, _)| expand(p, &defs, &mut memo))
            .collect();
        let dfa = DFA::builder()
            .configure(
                DFA::config()
                    .match_kind(MatchKind::All)
                    .cache_capacity(32 << 20),
            )
            .build_many(&pats)
            .expect("libpostal scanner rules");
        Scanner {
            dfa,
            kinds: rules::RULES.iter().map(|r| r.1).collect(),
        }
    })
}

thread_local! {
    static CACHE: std::cell::RefCell<Option<Cache>> = const { std::cell::RefCell::new(None) };
}

/// The longest rule at the start of `s`: (length in bytes, token type).
fn scan(s: &Scanner, cache: &mut Cache, text: &[u8]) -> (usize, u16) {
    let m = s
        .dfa
        .try_search_fwd(cache, &Input::new(text).anchored(Anchored::Yes))
        .expect("lazy DFA");
    match m {
        Some(m) if m.offset() > 0 => (m.offset(), s.kinds[m.pattern().as_usize()]),
        // `any` matches each scalar but NUL: only a NUL byte stops here.
        _ => (0, token::END),
    }
}

/// `tokenize_add_tokens`: the tokens of `text`, without the whitespace (unless `keep_whitespace`) and without
/// the invalid characters. A NUL byte ends the text, as in C.
pub fn tokenize_with(text: &str, keep_whitespace: bool) -> Vec<Token> {
    let s = scanner();
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        let cache = c.get_or_insert_with(|| s.dfa.create_cache());
        let bytes = text.as_bytes();
        let mut out = Vec::new();
        let mut pos = 0;
        while pos < bytes.len() {
            let (len, kind) = scan(s, cache, &bytes[pos..]);
            if kind == token::END || len == 0 {
                break;
            }
            if !((kind == token::WHITESPACE && !keep_whitespace) || kind == token::INVALID_CHAR) {
                out.push(Token {
                    offset: pos,
                    len,
                    kind,
                });
            }
            pos += len;
        }
        out
    })
}

/// `tokenize`.
pub fn tokenize(text: &str) -> Vec<Token> {
    tokenize_with(text, false)
}

#[cfg(all(test, feature = "c-oracle"))]
pub(crate) mod tests {
    use super::Token;
    use std::ffi::{CString, c_char, c_void};

    #[repr(C)]
    struct CToken {
        offset: usize,
        len: usize,
        kind: u16,
    }
    #[repr(C)]
    struct CArray {
        n: usize,
        m: usize,
        a: *mut CToken,
    }
    unsafe extern "C" {
        fn tokenize(input: *const c_char) -> *mut CArray;
        fn free(p: *mut c_void);
    }

    pub fn c_tokenize(text: &str) -> Vec<Token> {
        let t = CString::new(text).unwrap();
        // SAFETY: C returns a token array that the test reads, then frees.
        unsafe {
            let a = tokenize(t.as_ptr());
            let v = (0..(*a).n)
                .map(|i| {
                    let x = &*(*a).a.add(i);
                    Token {
                        offset: x.offset,
                        len: x.len,
                        kind: x.kind,
                    }
                })
                .collect();
            free((*a).a as *mut c_void);
            free(a as *mut c_void);
            v
        }
    }

    pub fn texts() -> Vec<String> {
        let mut v: Vec<String> = [
            "Rue de la Loi 16, 1000 Bruxelles",
            "221B Baker St., London NW1 6XE",
            "St.-Pieters-Leeuw",
            "Chaussée d'Alsemberg 1021/3",
            "U.N. Plaza #4, N.Y. 10017",
            "info@example.be http://www.example.be +32 2 123 45 67",
            "(555) 123-4567 ... — – - --",
            "Grote Markt 1 – 9000 Gent",
            "東京都千代田区丸の内1-1",
            "서울특별시 강남구 테헤란로 152",
            "Москва, ул. Тверская, д. 7",
            "rue l'Écuyer 6a; bte 2",
            "O'Connell St. Upper, Dublin 1",
            "a.b.c. abc. 3rd 1st 12-14 1,5 2.000 ½ ² №5",
            "ש\"ס 12 תל אביב",
            "Plac Defilad 1, 00-901 Warszawa",
            "foo_bar baz-qux 9:30 #12 & co + 3 @ x",
            "\u{feff}zero\u{200b}width\u{a0}space",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        for f in ["corpus.jsonl", "real.jsonl"] {
            let Ok(dir) = std::env::var("PNEX_ATLAS_PORT_CORPUS_DIR") else {
                break;
            };
            let Ok(s) = std::fs::read_to_string(std::path::Path::new(&dir).join(f)) else {
                continue;
            };
            for l in s.lines() {
                if let Ok(j) = serde_json::from_str::<serde_json::Value>(l) {
                    let t = j.as_str().or(j["text"].as_str()).unwrap_or_default();
                    v.push(t.to_string());
                }
            }
        }
        v
    }

    #[test]
    fn tokens_as_c() {
        let mut bad = 0;
        let texts = texts();
        for t in &texts {
            let t = t.replace('\0', " ");
            let (c, ours) = (c_tokenize(&t), super::tokenize(&t));
            if c != ours {
                bad += 1;
                if bad <= 10 {
                    eprintln!("{t:?}\n  c:    {c:?}\n  port: {ours:?}");
                }
            }
        }
        eprintln!(
            "{} texts, {} tokens",
            texts.len(),
            texts
                .iter()
                .map(|t| super::tokenize(t).len())
                .sum::<usize>()
        );
        assert_eq!(bad, 0, "{bad} of {} texts differ", texts.len());
    }
}
