//! Port of `tokenization/permutate.js`: all the groups of adjacent tokens (phrases), without reordering.

use super::Tokenizer;
use super::span::{Span, SpanId, add_edge};

pub fn permutate(tok: &mut Tokenizer, spans: &[SpanId], window_min: usize, window_max: usize) -> Vec<SpanId> {
    let mut permutations = vec![];
    for &s in spans {
        permutate_rec(tok, None, s, 1, window_min, window_max, &mut permutations);
    }
    permutations
}

fn permutate_rec(
    tok: &mut Tokenizer,
    prev: Option<SpanId>,
    s: SpanId,
    window_cur: usize,
    window_min: usize,
    window_max: usize,
    permutations: &mut Vec<SpanId>,
) {
    if window_cur > window_max {
        return;
    }
    let (prev_body, prev_start, prev_children, prev_first) = match prev {
        Some(p) => {
            let p = &tok.spans[p];
            (p.body.as_str(), p.start, p.child.clone(), p.child_first)
        }
        None => ("", 0, vec![], None),
    };
    let sp = &tok.spans[s];
    let body = if prev_body.is_empty() { sp.body.clone() } else { format!("{prev_body} {}", sp.body) };
    let mut span = Span::new(&body, prev_start);
    span.child = prev_children;
    add_edge(&mut span.child, s);

    let is_first = span.body == sp.body;
    let is_last = sp.next.is_empty();
    span.child_first = if is_first { Some(s) } else { prev_first };
    span.child_last = Some(s);
    if is_first {
        (span.start, span.end) = (sp.start, sp.end);
    } else {
        span.start = span.start.min(sp.start);
        span.end = span.end.max(sp.end);
    }
    let id = tok.add(span);

    if !is_last {
        for next in tok.spans[s].next.clone() {
            permutate_rec(tok, Some(id), next, window_cur + 1, window_min, window_max, permutations);
        }
    }
    if window_min <= window_cur {
        permutations.push(id);
    }
}
