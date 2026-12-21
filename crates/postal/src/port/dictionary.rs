//! `address_dictionary.c`: the dictionary of address phrases (`address_expansions/address_dictionary.dat`).

use super::bin::{Cursor, open};
use super::search::{Phrase, search_prefix, search_suffix, search_tokens_from};
use super::token::Token;
use super::trie::Trie;
use std::path::Path;

const SIGNATURE: u32 = 0xBABA_BABA;

/// `address_expansion_t`.
#[derive(Clone, Debug)]
pub struct Expansion {
    pub canonical_index: i32,
    pub language: String,
    pub dictionary_ids: Vec<u16>,
    pub address_components: u32,
    pub separable: bool,
}

/// `address_expansion_value_t`: the components of a phrase (bitset) and its expansions.
#[derive(Clone, Debug)]
pub struct Value {
    pub components: u32,
    pub expansions: Vec<Expansion>,
}

pub struct Dictionary {
    pub canonical: Vec<String>,
    pub values: Vec<Value>,
    pub trie: Trie,
}

impl Dictionary {
    pub fn load(datadir: &Path) -> std::io::Result<Self> {
        let mut c = Cursor::new(open(
            &datadir.join("address_expansions/address_dictionary.dat"),
        )?);
        c.signature(SIGNATURE, "address dictionary signature")?;
        let n = c.u32()? as usize;
        let canonical = c
            .bytes(n)?
            .split(|&b| b == 0)
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .collect();
        let n = c.u32()?;
        let mut values = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let components = c.u32()?;
            let m = c.u32()?;
            let mut expansions = Vec::with_capacity(m as usize);
            for _ in 0..m {
                let canonical_index = c.u32()? as i32;
                let l = c.u32()? as usize;
                let lang = c.bytes(l)?;
                let language =
                    String::from_utf8_lossy(lang.split(|&b| b == 0).next().unwrap_or(&[]))
                        .into_owned();
                let k = c.u32()?;
                let dictionary_ids = (0..k)
                    .map(|_| c.bytes(2).map(|b| u16::from_be_bytes([b[0], b[1]])))
                    .collect::<std::io::Result<_>>()?;
                let address_components = c.u32()?;
                let separable = c.u8()? != 0;
                expansions.push(Expansion {
                    canonical_index,
                    language,
                    dictionary_ids,
                    address_components,
                    separable,
                });
            }
            values.push(Value {
                components,
                expansions,
            });
        }
        let trie = Trie::read(&mut c)?;
        Ok(Dictionary {
            canonical,
            values,
            trie,
        })
    }

    /// `search_address_dictionaries_tokens_with_phrases` with no language (from the root).
    pub fn search_tokens(&self, s: &[u8], tokens: &[Token]) -> Vec<Phrase> {
        search_tokens_from(&self.trie, s, tokens, self.trie.root())
    }

    /// `search_address_dictionaries_prefix` with no language.
    pub fn search_prefix(&self, word: &[u8]) -> Phrase {
        search_prefix(&self.trie, word, self.trie.root())
    }

    /// `search_address_dictionaries_suffix` with no language.
    pub fn search_suffix(&self, word: &[u8]) -> Phrase {
        search_suffix(&self.trie, word, self.trie.root())
    }
}

#[cfg(all(test, feature = "c-oracle"))]
mod tests {
    use crate::port::normalize::{normalize_string, token_options};
    use crate::port::search::Phrase;
    use std::ffi::{CString, c_char, c_void};

    #[repr(C)]
    struct CToken {
        offset: usize,
        len: usize,
        kind: u16,
    }
    #[repr(C)]
    struct CArray<T> {
        n: usize,
        m: usize,
        a: *mut T,
    }
    unsafe extern "C" {
        fn search_address_dictionaries_tokens_with_phrases(
            s: *mut c_char,
            t: *mut CArray<CToken>,
            lang: *mut c_char,
            out: *mut *mut CArray<Phrase>,
        ) -> bool;
        fn search_address_dictionaries_prefix(
            s: *mut c_char,
            len: usize,
            lang: *mut c_char,
        ) -> Phrase;
        fn search_address_dictionaries_suffix(
            s: *mut c_char,
            len: usize,
            lang: *mut c_char,
        ) -> Phrase;
        fn free(p: *mut c_void);
    }

    #[test]
    fn dictionary_as_c() {
        let Ok(dir) = std::env::var("PNEX_ATLAS_LIBPOSTAL_DATA") else {
            return;
        };
        crate::c::setup(&dir).unwrap();
        let dict = super::Dictionary::load(std::path::Path::new(&dir)).unwrap();
        let (mut bad, mut n, mut found) = (0, 0, 0);
        let mut report = |what: &str,
                          text: &str,
                          a: &dyn std::fmt::Debug,
                          b: &dyn std::fmt::Debug,
                          same: bool| {
            n += 1;
            if !same {
                bad += 1;
                if bad <= 10 {
                    eprintln!("{what} {text:?}\n  c:    {b:?}\n  port: {a:?}");
                }
            }
        };
        for text in crate::port::scanner::tests::texts() {
            let text = text.replace('\0', " ");
            // Tokens: the normalized tokens of the parser.
            let (buf, toks) =
                crate::port::search::tests::admin_tokens(&text, token_options::PARSER);
            let ours = dict.search_tokens(&buf, &toks);
            let mut ct: Vec<CToken> = toks
                .iter()
                .map(|t| CToken {
                    offset: t.offset,
                    len: t.len,
                    kind: t.kind,
                })
                .collect();
            let mut arr = CArray {
                n: ct.len(),
                m: ct.len(),
                a: ct.as_mut_ptr(),
            };
            let mut s = buf.clone();
            s.push(0);
            let mut out: *mut CArray<Phrase> = std::ptr::null_mut();
            // SAFETY: C reads the tokens and the text; the test frees the phrase array.
            let theirs: Vec<Phrase> = unsafe {
                search_address_dictionaries_tokens_with_phrases(
                    s.as_mut_ptr() as *mut _,
                    &mut arr,
                    std::ptr::null_mut(),
                    &mut out,
                );
                if out.is_null() {
                    Vec::new()
                } else {
                    let v = (0..(*out).n).map(|i| *(*out).a.add(i)).collect();
                    free((*out).a as *mut c_void);
                    free(out as *mut c_void);
                    v
                }
            };
            found += ours.len();
            report("tokens", &text, &ours, &theirs, ours == theirs);
            // Prefixes and suffixes: each token of the normalized text.
            let norm = normalize_string(&text);
            for t in crate::port::scanner::tokenize(&norm) {
                let w = &norm.as_bytes()[t.offset..t.offset + t.len];
                let cw = CString::new(w).unwrap();
                let (p, q) = unsafe {
                    (
                        search_address_dictionaries_prefix(
                            cw.as_ptr() as *mut _,
                            w.len(),
                            std::ptr::null_mut(),
                        ),
                        search_address_dictionaries_suffix(
                            cw.as_ptr() as *mut _,
                            w.len(),
                            std::ptr::null_mut(),
                        ),
                    )
                };
                let (a, b) = (dict.search_prefix(w), dict.search_suffix(w));
                found += (a.len > 0) as usize + (b.len > 0) as usize;
                report("prefix", std::str::from_utf8(w).unwrap(), &a, &p, a == p);
                report("suffix", std::str::from_utf8(w).unwrap(), &b, &q, b == q);
            }
        }
        eprintln!("{n} searches, {found} phrases");
        assert_eq!(bad, 0);
    }
}
