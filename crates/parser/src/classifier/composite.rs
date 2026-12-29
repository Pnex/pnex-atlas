//! Port of `classifier/CompositeClassifier.js` and `classifier/CentralEuropeanStreetNameClassifier.js`.

use super::scheme::{Element, Scheme};
use crate::classification::{Class, Classification};
use crate::tokenization::{SpanId, Tokenizer, u16_len};

fn matches(tok: &Tokenizer, el: &Element, phrase: SpanId) -> bool {
    let children = &tok.spans[phrase].child;
    let single = (children.len() == 1).then(|| children[0]);
    let has_any = |id: SpanId, list: &[Class]| list.iter().any(|&c| tok.has(id, c));
    // the phrase, or the child of a single-word phrase, has one of the target classifications
    if !has_any(phrase, el.is) && !single.is_some_and(|c| has_any(c, el.is)) {
        return false;
    }
    !has_any(phrase, el.not) && !single.is_some_and(|c| has_any(c, el.not))
}

/// True if the phrase `b` can follow the phrase `a` in a composite.
fn adjacent(tok: &Tokenizer, a: SpanId, b: SpanId) -> bool {
    let (sa, sb) = (&tok.spans[a], &tok.spans[b]);
    let (Some(a_last), Some(b_first)) = (sa.child_last, sb.child_first) else {
        return false;
    };
    if !tok.spans[a_last].next.contains(&b_first) || !tok.spans[b_first].prev.contains(&a_last) {
        return false;
    }
    // no tokens in front of a street that begins with a street prefix, eg. 'A + Ave B'
    !(tok.has(b, Class::Street) && sb.child.first().is_some_and(|&c| tok.has(c, Class::StreetPrefix)))
}

/// The JS computes the full cartesian product of the candidates, then removes the composites
/// with a pair of phrases that are not adjacent. A depth-first walk with the same pair test
/// gives the same composites in the same order.
fn walk(tok: &Tokenizer, candidates: &[Vec<SpanId>], cur: &mut Vec<SpanId>, out: &mut Vec<Vec<SpanId>>) {
    let i = cur.len();
    if i == candidates.len() {
        out.push(cur.clone());
        return;
    }
    for &p in &candidates[i] {
        if i > 0 && !adjacent(tok, cur[i - 1], p) {
            continue;
        }
        cur.push(p);
        walk(tok, candidates, cur, out);
        cur.pop();
    }
}

pub fn composite(tok: &mut Tokenizer, schemes: &[Scheme]) {
    for i in 0..tok.section.len() {
        let sec = tok.section[i];
        // shorter phrases first: this sorts the phrases of the section in place, as in JS
        let mut phrases = std::mem::take(&mut tok.spans[sec].phrase);
        phrases.sort_by_key(|&p| u16_len(&tok.spans[p].norm));
        tok.spans[sec].phrase = phrases.clone();

        for s in schemes {
            let candidates: Vec<Vec<SpanId>> = s.scheme.iter().map(|el| phrases.iter().copied().filter(|&p| matches(tok, el, p)).collect()).collect();
            if candidates.iter().any(Vec::is_empty) {
                continue;
            }
            let mut composites = vec![];
            walk(tok, &candidates, &mut vec![], &mut composites);
            if composites.is_empty() {
                continue;
            }

            let mut super_phrases: Vec<SpanId> = vec![];
            for c in &composites {
                let (start, end) = (tok.spans[c[0]].start, tok.spans[*c.last().unwrap()].end);
                super_phrases.extend(phrases.iter().copied().filter(|&p| tok.spans[p].start == start && tok.spans[p].end == end));
            }
            for p in super_phrases {
                // spread the langs of the children to the parent; JS uses the array of keys as one key
                let mut langs: Vec<String> = vec![];
                for &child in &tok.spans[p].child.clone() {
                    for &c in &tok.spans[child].cls {
                        if let Some(l) = &tok.cls[c].langs {
                            let key = l.join(",");
                            if !langs.contains(&key) {
                                langs.push(key);
                            }
                        }
                    }
                }
                let c = Classification { class: s.class, confidence: s.confidence, langs: Some(langs) };
                tok.classify(p, c);
            }

            // a scheme with one element gives single phrases in JS, without classifications per element
            if s.scheme.len() > 1 {
                for c in &composites {
                    for (i, el) in s.scheme.iter().enumerate() {
                        if let Some((class, confidence)) = el.class {
                            tok.classify_as(c[i], class, confidence);
                        }
                    }
                }
            }
        }
    }
}

/// Classify the first token of a section as a street when the section is '{token} {housenumber}'.
pub fn central_european_street_name(tok: &mut Tokenizer) {
    for i in 0..tok.section.len() {
        let children = &tok.spans[tok.section[i]].child;
        if children.len() < 2 {
            continue;
        }
        let first = children[0];
        let Some(&next) = tok.spans[first].next.first() else {
            continue;
        };
        if !tok.spans[next].next.is_empty() || !tok.has(next, Class::HouseNumber) {
            continue;
        }
        if tok.spans[first].cls.iter().any(|&c| tok.cls[c].class.public()) {
            continue;
        }
        tok.classify_as(first, Class::Street, 0.5);
    }
}
