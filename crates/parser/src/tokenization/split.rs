//! Port of `tokenization/split.js` and `tokenization/split_funcs.js`.

use super::Tokenizer;
use super::span::{Span, SpanId, add_edge};

const QUOTES: &str = "\"«»‘’‚‛“”„‟‹›⹂「」『』〝〞〟﹁﹂﹃﹄＂＇｢｣";

pub fn fields_func_boundary(c: char) -> bool {
    matches!(c, '\n' | '\t' | ',') || QUOTES.contains(c)
}

/// The JS regex `\s` (WhiteSpace and LineTerminator of ECMAScript), not the Unicode `White_Space`.
pub fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
    )
}

pub fn fields_func_white_space(c: char) -> bool {
    is_js_space(c)
}

pub fn fields_func_hyphen_or_white_space(c: char) -> bool {
    c == '-' || c == '/' || is_js_space(c)
}

/// Split the span into fields. A field equal to an existing child of the span reuses that child.
pub fn split(tok: &mut Tokenizer, id: SpanId, f: fn(char) -> bool) -> Vec<SpanId> {
    let body = tok.spans[id].body.clone();
    let start = tok.spans[id].start;
    let mut fields = vec![];
    let (mut was_field, mut from, mut from_unit, mut unit) = (false, 0, 0, 0);
    for (i, c) in body.char_indices() {
        if f(c) {
            if was_field {
                fields.push((from, i, from_unit));
                was_field = false;
            }
        } else if !was_field {
            (from, from_unit, was_field) = (i, unit, true);
        }
        unit += c.len_utf16();
    }
    if was_field {
        fields.push((from, body.len(), from_unit));
    }

    let spans: Vec<SpanId> = fields
        .into_iter()
        .map(|(a, b, u)| {
            let text = &body[a..b];
            let existing = tok.spans[id].child.iter().copied().find(|&c| tok.spans[c].start == start + u && tok.spans[c].body == text);
            existing.unwrap_or_else(|| tok.add(Span::new(text, start + u)))
        })
        .collect();

    // Span.connectSiblings
    for (i, &s) in spans.iter().enumerate() {
        if i > 0 {
            add_edge(&mut tok.spans[s].prev, spans[i - 1]);
        }
        if let Some(&n) = spans.get(i + 1) {
            add_edge(&mut tok.spans[s].next, n);
        }
    }
    spans
}
