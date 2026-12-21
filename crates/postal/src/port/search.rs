//! `trie_search.c`: the phrases of a trie in a sequence of tokens. The code follows the C line by line, with
//! the same state machine, so that the phrases are the same.

use super::token::{self, Token};
use super::trie::{Node, Trie};

/// `phrase_t`: `len` tokens from `start`, and the data of the trie key.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Phrase {
    pub start: u32,
    pub len: u32,
    pub data: u32,
}

/// `strncmp(a, b, n) == 0` on NUL-terminated byte strings.
fn strneq(a: &[u8], b: &[u8], n: usize) -> bool {
    for k in 0..n {
        let (x, y) = (
            a.get(k).copied().unwrap_or(0),
            b.get(k).copied().unwrap_or(0),
        );
        if x != y {
            return false;
        }
        if x == 0 {
            return true;
        }
    }
    true
}

/// The byte at `i` of the text, 0 out of it (as the NUL at the end of a C string).
fn at(s: &[u8], i: isize) -> &[u8] {
    if i < 0 || i as usize >= s.len() {
        &[]
    } else {
        &s[i as usize..]
    }
}

/// `trie_node_search_tail_tokens`.
fn search_tail_tokens(
    t: &Trie,
    node: Node,
    s: &[u8],
    tokens: &[Token],
    tail_index: usize,
    token_index: usize,
) -> isize {
    let (tail, _) = t.data_node(node);
    let all = t.tail();
    let mut tp = tail as usize + tail_index;
    let c = |p: usize| all.get(p).copied().unwrap_or(0);
    if c(tp) == 0 {
        return token_index as isize - 1;
    }
    for i in token_index..tokens.len() {
        let tok = tokens[i];
        if c(tp) == 0 {
            return i as isize - 1;
        }
        if tok.kind == token::WHITESPACE && c(tp) == b' ' {
            continue;
        }
        if c(tp) == b' ' {
            tp += 1;
        }
        if strneq(&all[tp.min(all.len())..], &s[tok.offset..], tok.len) {
            tp += tok.len;
            if i == tokens.len() - 1 && c(tp) == 0 {
                return i as isize;
            }
        } else {
            return -1;
        }
    }
    -1
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Begin,
    Partial,
    Match,
    NoMatch,
}

/// `trie_search_tokens_with_phrases`: `s` is the text of the token offsets (the NUL-separated strings of a
/// `cstring_array` in the address parser).
pub fn search_tokens(t: &Trie, s: &[u8], tokens: &[Token]) -> Vec<Phrase> {
    search_tokens_from(t, s, tokens, t.root())
}

/// `trie_search_tokens_from_index`.
pub fn search_tokens_from(t: &Trie, s: &[u8], tokens: &[Token], start: u32) -> Vec<Phrase> {
    let mut phrases = Vec::new();
    if tokens.is_empty() {
        return phrases;
    }
    let (mut node_id, mut last_node_id) = (start, start);
    let mut node = t.node(node_id);
    let mut last_node = node;
    let mut data = 0u32;
    let (mut phrase_start, mut last_match_index): (isize, isize) = (0, -1);
    let (mut state, mut last_state) = (State::Begin, State::Begin);
    let n = tokens.len() as isize;
    let mut i: isize = 0;
    // `for (...; i < n; i++, last_state = state)`; a `continue` goes to the step.
    'tokens: while i < n {
        'body: {
            let tok = tokens[i as usize];
            let mut check_continuation = true;
            if tok.kind != token::WHITESPACE {
                let mut ptr = tok.offset as isize;
                let mut j = 0usize;
                while j < tok.len {
                    let mut offset = j + 1;
                    if j > 0 || last_node.base >= 0 {
                        node_id = t.transition(node, s[ptr as usize]);
                        node = t.node(node_id);
                    } else {
                        // The tail is on the node of the space: go back one character.
                        ptr -= 1;
                        offset = j;
                    }
                    if node.check != last_node_id as i32 && last_node.base >= 0 {
                        node_id = start;
                        last_node_id = start;
                        node = t.node(node_id);
                        last_node = node;
                        break;
                    } else if node.base < 0 {
                        let (tail, d) = t.data_node(node);
                        let ptr_len = tok.len - offset;
                        if matches!(last_state, State::NoMatch | State::Begin) {
                            phrase_start = i;
                        }
                        if strneq(
                            &t.tail()[(tail as usize).min(t.tail().len())..],
                            at(s, ptr + 1),
                            ptr_len,
                        ) {
                            let r = search_tail_tokens(t, node, s, tokens, ptr_len, i as usize + 1);
                            node_id = start;
                            node = t.node(node_id);
                            check_continuation = false;
                            if r != -1 {
                                last_match_index = r;
                                i = r;
                                last_state = State::Match;
                                data = d;
                            }
                        } else {
                            node_id = start;
                            node = t.node(node_id);
                        }
                        break;
                    }
                    j += 1;
                    ptr += 1;
                    last_node = node;
                    last_node_id = node_id;
                }
            } else {
                check_continuation = false;
                if matches!(state, State::Begin | State::NoMatch) {
                    break 'body;
                }
            }

            if node.check <= 0 || node_id == start {
                state = State::NoMatch;
                if last_match_index != -1 {
                    phrases.push(Phrase {
                        start: phrase_start as u32,
                        len: (last_match_index - phrase_start + 1) as u32,
                        data,
                    });
                    i = last_match_index;
                    last_match_index = -1;
                    phrase_start = 0;
                    node_id = start;
                    last_node_id = start;
                    node = t.node(start);
                    last_node = node;
                    break 'body;
                } else if last_state == State::Partial {
                    i = phrase_start;
                    last_match_index = -1;
                    phrase_start = 0;
                    node_id = start;
                    last_node_id = start;
                    node = t.node(start);
                    last_node = node;
                    break 'body;
                } else {
                    phrase_start = 0;
                }
                node_id = start;
                last_node_id = start;
                node = t.node(start);
                last_node = node;
            } else {
                state = State::Partial;
                if node.base >= 0 && matches!(last_state, State::NoMatch | State::Begin) {
                    phrase_start = i;
                }
                let terminal = t.transition_node(node, 0);
                if terminal.check == node_id as i32 {
                    state = State::Match;
                    data = t.data_node(terminal).1;
                    last_match_index = i;
                }
                if i == n - 1 {
                    if last_match_index == -1 {
                        break 'tokens;
                    }
                    phrases.push(Phrase {
                        start: phrase_start as u32,
                        len: (last_match_index - phrase_start + 1) as u32,
                        data,
                    });
                    i = last_match_index;
                    last_match_index = -1;
                    phrase_start = 0;
                    node_id = start;
                    last_node_id = start;
                    node = t.node(start);
                    last_node = node;
                    state = State::NoMatch;
                    break 'body;
                }
                if check_continuation {
                    let cont_id = t.transition(node, b' ');
                    let cont = t.node(cont_id);
                    if tok.kind == token::IDEOGRAPHIC_CHAR && cont.check != node_id as i32 {
                        last_node_id = node_id;
                        last_node = node;
                    } else if cont.check != node_id as i32 && last_match_index != -1 {
                        phrases.push(Phrase {
                            start: phrase_start as u32,
                            len: (last_match_index - phrase_start + 1) as u32,
                            data,
                        });
                        i = last_match_index;
                        last_match_index = -1;
                        phrase_start = 0;
                        node_id = start;
                        last_node_id = start;
                        node = t.node(start);
                        last_node = node;
                        state = State::Begin;
                    } else if cont.check != node_id as i32 {
                        state = State::NoMatch;
                        phrase_start = 0;
                        node_id = start;
                        last_node_id = start;
                        node = t.node(start);
                        last_node = node;
                    } else {
                        last_node = cont;
                        node = cont;
                        last_node_id = cont_id;
                        node_id = cont_id;
                    }
                }
            }
        }
        i += 1;
        last_state = state;
    }
    if last_match_index != -1 {
        phrases.push(Phrase {
            start: phrase_start as u32,
            len: (last_match_index - phrase_start + 1) as u32,
            data,
        });
    }
    phrases
}

/// `token_phrase_memberships`: for each token, the index of its phrase, or -1. As in C, the values are pushed
/// in order: phrases that overlap make the array longer.
pub fn memberships(phrases: &[Phrase], n: usize) -> Vec<i64> {
    let mut out = Vec::with_capacity(n);
    let mut i = 0i64;
    for (j, p) in phrases.iter().enumerate() {
        while i < p.start as i64 {
            out.push(-1);
            i += 1;
        }
        i = p.start as i64;
        while i < (p.start + p.len) as i64 {
            out.push(j as i64);
            i += 1;
        }
    }
    while i < n as i64 {
        out.push(-1);
        i += 1;
    }
    out
}

/// `utf8proc_iterate` on a NUL-terminated string (0 after the end): (length, code point), or (-1, -1).
pub(crate) fn iterate(b: &[u8], i: usize) -> (isize, i32) {
    let get = |k: usize| b.get(k).copied().unwrap_or(0);
    let c = get(i);
    let (n, init) = match c {
        0x00..=0x7F => return (1, c as i32),
        0xC2..=0xDF => (2, (c & 0x1F) as u32),
        0xE0..=0xEF => (3, (c & 0x0F) as u32),
        0xF0..=0xF4 => (4, (c & 0x07) as u32),
        _ => return (-1, -1),
    };
    let mut cp = init;
    for k in 1..n {
        let x = get(i + k);
        if x & 0xC0 != 0x80 {
            return (-1, -1);
        }
        cp = (cp << 6) | (x & 0x3F) as u32;
    }
    let min = [0, 0, 0x80, 0x800, 0x10000][n];
    if cp < min || cp > 0x10FFFF || (0xD800..0xE000).contains(&cp) {
        return (-1, -1);
    }
    (n as isize, cp as i32)
}

fn ch(cp: i32) -> char {
    char::from_u32(cp as u32).unwrap_or('\0')
}

fn is_separator(c: char) -> bool {
    super::unicode::is_separator(c)
}

/// `trie_search_suffixes_from_index_get_suffix_char`: the longest key `\x03` + reversed suffix of `word`.
pub fn search_suffix(t: &Trie, word: &[u8], start: u32) -> Phrase {
    if word.is_empty() {
        return Phrase::default();
    }
    let n = t.node(start);
    let id = t.transition(n, 0x03);
    if t.node(id).check != start as i32 {
        return Phrase::default();
    }
    suffixes_from(t, word, id)
}

/// `trie_search_suffixes_from_index`.
#[allow(unused_assignments)]
fn suffixes_from(t: &Trie, w: &[u8], start: u32) -> Phrase {
    let len = w.len();
    let (mut last_node_id, mut node_id) = (start, start);
    let mut node = t.node(start);
    let (mut value, mut phrase_start, mut phrase_len) = (0u32, 0u32, 0u32);
    let mut index = len as isize;
    let mut in_tail = false;
    let all = t.tail();
    let mut cur_tail = usize::MAX; // position in the tail array; MAX: the empty string
    let tc = |p: usize| {
        if p == usize::MAX {
            0
        } else {
            all.get(p).copied().unwrap_or(0)
        }
    };
    let mut tail_remaining = 0usize;
    let mut tail_value = 0u32;
    while index > 0 {
        // utf8proc_iterate_reversed
        let mut p = index as usize;
        loop {
            p -= 1;
            if w[p] & 0xC0 != 0x80 || p == 0 {
                break;
            }
        }
        let (char_len, cp) = iterate(&w[..index as usize], p);
        if char_len <= 0 || cp < 0 {
            return Phrase::default();
        }
        index -= char_len;
        let cpos = index as usize;
        let char_len = char_len as usize;
        if in_tail
            && tail_remaining >= char_len
            && (0..char_len).all(|k| tc(cur_tail + k) == w[cpos + k])
        {
            tail_remaining -= char_len;
            cur_tail += char_len;
            phrase_start = index as u32;
            if tail_remaining == 0 {
                phrase_len = (len as isize - index) as u32;
                value = tail_value;
                break;
            }
            continue;
        } else if in_tail {
            break;
        }
        let mut i = 0;
        while i < char_len {
            node_id = t.transition(node, w[cpos + i]);
            node = t.node(node_id);
            if node.check != last_node_id as i32 {
                index = 0;
                break;
            } else if node.base < 0 {
                let (tail, d) = t.data_node(node);
                tail_value = d;
                cur_tail = tail as usize;
                tail_remaining = all[cur_tail.min(all.len())..]
                    .iter()
                    .position(|&b| b == 0)
                    .unwrap_or(0);
                in_tail = true;
                let rem = char_len - i - 1;
                if rem > 0 && (0..rem).all(|k| w[cpos + i + 1 + k] == tc(cur_tail + k)) {
                    tail_remaining -= rem;
                    cur_tail += rem;
                } else if rem > 0 {
                    index = 0;
                    break;
                }
                if tail_remaining == 0 {
                    phrase_start = index as u32;
                    phrase_len = (len as isize - index) as u32;
                    value = tail_value;
                    index = 0;
                }
                break;
            } else if i == char_len - 1 {
                let term = t.transition_node(node, 0);
                if term.check == node_id as i32 {
                    value = t.data_node(term).1;
                    phrase_start = index as u32;
                    phrase_len = (len as isize - index) as u32;
                }
            }
            i += 1;
            last_node_id = node_id;
        }
    }
    Phrase {
        start: phrase_start,
        len: phrase_len,
        data: value,
    }
}

/// `trie_search_prefixes_from_index_get_prefix_char`: the longest key `\x02` + prefix of `word`.
pub fn search_prefix(t: &Trie, word: &[u8], start: u32) -> Phrase {
    let n = t.node(start);
    let id = t.transition(n, 0x02);
    if t.node(id).check != start as i32 {
        return Phrase::default();
    }
    prefixes_from(t, word, id)
}

/// `trie_search_prefixes_from_index`. `w` is NUL-terminated after its end.
#[allow(unused_assignments)]
fn prefixes_from(t: &Trie, w: &[u8], start: u32) -> Phrase {
    use super::unicode::{is_hyphen, is_punctuation};
    let len = w.len();
    let (mut node_id, mut last_node_id) = (start, start);
    let mut node = t.node(start);
    let mut last_node = node;
    let (mut value, mut phrase_start, mut phrase_len) = (0u32, 0u32, 0u32);
    let mut ptr = 0usize;
    let mut idx = 0usize;
    let mut first_char = true;
    let mut phrase_at_hyphen = false;
    let all = t.tail();
    let byte = |k: usize| w.get(k).copied().unwrap_or(0);
    while idx < len {
        let (char_len, cp) = iterate(w, ptr);
        if char_len <= 0 || cp < 0 {
            break;
        }
        let char_len = char_len as usize;
        let c = ch(cp);
        let hyphen = is_hyphen(c);
        let space = is_separator(c);
        let mut cptr = ptr;
        let (mut skip_char, mut break_out) = (false, false);
        let mut i = 0;
        while i < char_len {
            node_id = t.transition(last_node, byte(cptr));
            node = t.node(node_id);
            if node.check != last_node_id as i32 {
                if hyphen || (space && byte(ptr) != b' ') {
                    node_id = t.transition(last_node, b' ');
                    node = t.node(node_id);
                }
                if hyphen && node.check != last_node_id as i32 {
                    if phrase_len > 0 && phrase_len as usize == idx {
                        phrase_at_hyphen = true;
                    }
                    ptr += char_len;
                    idx += char_len;
                    node_id = last_node_id;
                    node = t.node(node_id);
                    skip_char = true;
                    break;
                } else if node.check != last_node_id as i32 {
                    break_out = true;
                    break;
                }
                break;
            }
            if first_char {
                phrase_start = idx as u32;
                first_char = false;
            }
            if node.base < 0 {
                let (tail, d) = t.data_node(node);
                let ct = (tail as usize).min(all.len());
                let tail_s = &all[ct..];
                let cur_len = tail_s.iter().position(|&b| b == 0).unwrap_or(tail_s.len());
                let mut match_len = i + 1;
                let offset = i + 1;
                let mut tail_pos = 0;
                if char_len > 1 {
                    if strneq(&w[(ptr + offset).min(len)..], tail_s, char_len - offset) {
                        match_len += char_len - offset;
                        tail_pos = char_len - offset;
                    } else {
                        return Phrase::default();
                    }
                }
                let tml = common_prefix_len(
                    &w[(ptr + char_len).min(len)..],
                    &tail_s[tail_pos.min(tail_s.len())..],
                    cur_len.saturating_sub(tail_pos),
                );
                match_len += tml;
                if tml == cur_len.wrapping_sub(tail_pos) {
                    if phrase_at_hyphen {
                        let (cl, cp2) = iterate(w, ptr + char_len);
                        if cl > 0 && cp2 >= 0 {
                            let c2 = ch(cp2);
                            if cp2 != 0
                                && !is_hyphen(c2)
                                && !is_separator(c2)
                                && !is_punctuation(c2)
                            {
                                return Phrase {
                                    start: phrase_start,
                                    len: phrase_len,
                                    data: value,
                                };
                            }
                        }
                    }
                    if first_char {
                        phrase_start = idx as u32;
                    }
                    phrase_len = (idx + match_len) as u32 - phrase_start;
                    return Phrase {
                        start: phrase_start,
                        len: phrase_len,
                        data: d,
                    };
                } else {
                    return Phrase::default();
                }
            } else if node.check == last_node_id as i32 {
                let term = t.transition_node(node, 0);
                if term.check == node_id as i32 && term.base < 0 {
                    phrase_len = (idx + char_len) as u32 - phrase_start;
                    value = t.data_node(term).1;
                }
            }
            last_node = node;
            last_node_id = node_id;
            cptr += 1;
            i += 1;
        }
        if break_out {
            break;
        } else if skip_char {
            continue;
        }
        idx += char_len;
        ptr += char_len;
    }
    if phrase_len == 0 {
        return Phrase::default();
    }
    Phrase {
        start: phrase_start,
        len: phrase_len,
        data: value,
    }
}

/// `utf8_common_prefix_len`: the bytes of the common prefix in whole characters, up to `len`.
fn common_prefix_len(a: &[u8], b: &[u8], len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let (mut i, mut j, mut n) = (0, 0, 0);
    loop {
        let ((l1, c1), (l2, c2)) = (iterate(a, i), iterate(b, j));
        if l1 <= 0 || l2 <= 0 || c1 <= 0 || c2 <= 0 || c1 != c2 {
            return n;
        }
        i += l1 as usize;
        j += l2 as usize;
        n += l1 as usize;
        if n >= len {
            return n;
        }
    }
}

#[cfg(all(test, feature = "c-oracle"))]
pub(crate) mod tests {
    use super::{Phrase, Token};
    use crate::port::normalize::{normalize_string, normalize_token, token_options};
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
        fn trie_load(path: *mut c_char) -> *mut c_void;
        fn trie_search_tokens_with_phrases(
            t: *mut c_void,
            s: *mut c_char,
            tokens: *mut CArray<CToken>,
            out: *mut *mut CArray<Phrase>,
        ) -> bool;
        fn free(p: *mut c_void);
    }

    /// The text of the normalized tokens (NUL-separated) and their tokens, as `address_parser_context_fill`.
    pub fn admin_tokens(text: &str, options: u64) -> (Vec<u8>, Vec<Token>) {
        let norm = normalize_string(text);
        let mut buf = String::new();
        let mut toks = Vec::new();
        for t in crate::port::scanner::tokenize(&norm) {
            use crate::port::token::*;
            if matches!(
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
            ) {
                continue;
            }
            let off = buf.len();
            normalize_token(&mut buf, &norm, t, options);
            toks.push(Token {
                offset: off,
                len: buf.len() - off,
                kind: t.kind,
            });
            buf.push('\0');
        }
        (buf.into_bytes(), toks)
    }

    fn c_search(trie: *mut c_void, buf: &[u8], toks: &[Token]) -> Vec<Phrase> {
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
        let mut s = buf.to_vec();
        s.push(0);
        let mut out: *mut CArray<Phrase> = std::ptr::null_mut();
        // SAFETY: C reads the tokens and the text, and allocates the phrase array that the test frees.
        unsafe {
            trie_search_tokens_with_phrases(
                trie,
                s.as_mut_ptr() as *mut c_char,
                &mut arr,
                &mut out,
            );
            if out.is_null() {
                return Vec::new();
            }
            let v = (0..(*out).n).map(|i| *(*out).a.add(i)).collect();
            free((*out).a as *mut c_void);
            free(out as *mut c_void);
            v
        }
    }

    #[test]
    fn phrases_as_c() {
        let Ok(dir) = std::env::var("PNEX_ATLAS_LIBPOSTAL_DATA") else {
            return;
        };
        let p = crate::port::Parser::load(std::path::Path::new(&dir)).unwrap();
        let load = |f: &str| {
            let c = CString::new(format!("{dir}/address_parser/{f}")).unwrap();
            unsafe { trie_load(c.as_ptr() as *mut c_char) }
        };
        let (c_phrases, c_postal) = (
            load("address_parser_phrases.dat"),
            load("address_parser_postal_codes.dat"),
        );
        let (mut bad, mut n, mut found) = (0, 0, 0);
        for text in crate::port::scanner::tests::texts() {
            let (buf, toks) = admin_tokens(&text.replace('\0', " "), token_options::ADMIN);
            for (ours, c) in [(&p.phrases, c_phrases), (&p.postal_codes, c_postal)] {
                let (a, b) = (
                    super::search_tokens(ours, &buf, &toks),
                    c_search(c, &buf, &toks),
                );
                n += 1;
                found += a.len();
                if a != b {
                    bad += 1;
                    if bad <= 10 {
                        eprintln!("{text:?}\n  c:    {b:?}\n  port: {a:?}");
                    }
                }
            }
        }
        eprintln!("{n} searches, {found} phrases");
        assert_eq!(bad, 0);
    }
}
