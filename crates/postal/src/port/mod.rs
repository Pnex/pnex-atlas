//! A port of libpostal to Rust (D52), in progress. It reads the published model files of libpostal 1.1 in
//! place, with a memory map. Each part follows one C file, and its tests compare it with the C function.

pub mod bin;
pub mod crf;
pub mod dictionary;
pub mod normalize;
pub mod parser;
pub mod scanner;
pub mod search;
pub mod token;
pub mod trie;
pub mod unicode;

use bin::{Cursor, Graph, open};
use crf::Crf;
use std::path::Path;
use trie::Trie;

/// `address_parser_t` with the CRF model: the files of `<datadir>/address_parser/`.
pub struct Parser {
    pub crf: Crf,
    /// Word frequencies of the training data.
    pub vocab: Trie,
    /// Admin phrases (cities, states…) of the training data, and their types (`address_parser_types_t`).
    pub phrases: Trie,
    pub phrase_types: Vec<u32>,
    pub postal_codes: Trie,
    /// Edges postal code id → admin phrase id.
    pub postal_code_contexts: Graph,
    pub dictionary: dictionary::Dictionary,
}

impl Parser {
    pub fn load(datadir: &Path) -> std::io::Result<Self> {
        let dir = datadir.join("address_parser");
        let crf = Crf::read(&mut Cursor::new(open(&dir.join("address_parser_crf.dat"))?))?;
        let vocab = Trie::read(&mut Cursor::new(open(
            &dir.join("address_parser_vocab.trie"),
        )?))?;
        let mut c = Cursor::new(open(&dir.join("address_parser_phrases.dat"))?);
        let phrases = Trie::read(&mut c)?;
        let n = c.u64()? as usize;
        let phrase_types = (0..n).map(|_| c.u32()).collect::<std::io::Result<_>>()?;
        let mut c = Cursor::new(open(&dir.join("address_parser_postal_codes.dat"))?);
        let postal_codes = Trie::read(&mut c)?;
        let postal_code_contexts = Graph::read(&mut c)?;
        let dictionary = dictionary::Dictionary::load(datadir)?;
        Ok(Parser {
            crf,
            vocab,
            phrases,
            phrase_types,
            postal_codes,
            postal_code_contexts,
            dictionary,
        })
    }
}

#[cfg(all(test, feature = "c-oracle"))]
mod tests {
    use std::ffi::{CString, c_char, c_void};

    unsafe extern "C" {
        fn trie_load(path: *mut c_char) -> *mut c_void;
        fn trie_get(t: *mut c_void, key: *mut c_char) -> u32;
        fn trie_get_data(t: *mut c_void, key: *mut c_char, data: *mut u32) -> bool;
    }

    pub fn datadir() -> Option<std::path::PathBuf> {
        std::env::var("PNEX_ATLAS_LIBPOSTAL_DATA").ok().map(Into::into)
    }

    /// Words, their prefixes and some keys that are absent.
    pub fn words() -> Vec<String> {
        let text = "rue de la loi 16 1000 bruxelles chaussée de waterloo 1180 uccle avenue louise brussel \
            antwerpen gent liège namur 221b baker street london new york ny 10001 berlin hauptstraße 5 \
            boulevard anspach bd st saint sint grote markt kerkstraat steenweg 9000 4000 belgique belgium \
            straße strasse via roma 00100 paris 75001 rue de rivoli apt 4b floor 3 po box 12 \u{e9}cole caf\u{e9}";
        let mut out = Vec::new();
        for w in text.split(' ') {
            for k in 1..=w.len() {
                if w.is_char_boundary(k) {
                    out.push(w[..k].to_string());
                }
            }
            out.push(format!("{w}zzq"));
        }
        out
    }

    #[test]
    fn vocab_trie_as_c() {
        let Some(dir) = datadir() else { return };
        let path = dir.join("address_parser/address_parser_vocab.trie");
        let ours = super::Trie::read(&mut super::Cursor::new(super::open(&path).unwrap())).unwrap();
        let p = CString::new(path.to_str().unwrap()).unwrap();
        // SAFETY: the C trie lives for the test; the keys are NUL-terminated.
        let c = unsafe { trie_load(p.as_ptr() as *mut _) };
        assert!(!c.is_null());
        let (mut found, mut n) = (0, 0);
        for w in words() {
            let k = CString::new(w.clone()).unwrap();
            let mut d = 0u32;
            let (id, has) = unsafe {
                (
                    trie_get(c, k.as_ptr() as *mut _),
                    trie_get_data(c, k.as_ptr() as *mut _, &mut d),
                )
            };
            assert_eq!(ours.get(w.as_bytes()), id, "{w}");
            assert_eq!(ours.data(w.as_bytes()), has.then_some(d), "{w}");
            found += has as usize;
            n += 1;
        }
        assert!(found > n / 4, "{found} of {n}");
    }

    #[test]
    fn loads_the_parser() {
        let Some(dir) = datadir() else { return };
        let p = super::Parser::load(&dir).unwrap();
        assert_eq!(p.crf.classes.len(), 20, "{:?}", p.crf.classes);
        assert!(p.crf.classes.contains(&"house_number".to_string()));
        assert_eq!(
            p.phrases
                .data(b"bruxelles")
                .map(|i| (i as usize) < p.phrase_types.len()),
            Some(true)
        );
        assert!(p.postal_codes.data(b"1000").is_some());
    }
}
