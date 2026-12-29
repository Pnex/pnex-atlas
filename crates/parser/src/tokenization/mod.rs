//! Port of `tokenization/`.

mod normalizer;
mod permutate;
mod span;
mod split;

pub use normalizer::normalize;
pub use span::{ClsId, Span, SpanId, drop_last_unit, truncate, u16_len};

use crate::classification::{Class, Classification};
use crate::solver::Solution;

/// The empty span of `new Span()`: the solver uses it for the empty pairs.
pub const EMPTY: SpanId = 0;

/// Port of `tokenization/Tokenizer.js`. It owns the arena of the spans and of the classifications.
pub struct Tokenizer {
    pub spans: Vec<Span>,
    pub cls: Vec<Classification>,
    /// The whole input (`tokenizer.span`).
    pub span: SpanId,
    pub section: Vec<SpanId>,
    pub coverage: usize,
    pub solution: Vec<Solution>,
}

impl Tokenizer {
    pub fn new(s: &str) -> Tokenizer {
        let mut tok = Tokenizer { spans: vec![Span::new("", 0)], cls: vec![], span: 1, section: vec![], coverage: 0, solution: vec![] };
        tok.span = tok.add(Span::new(s, 0));
        let root = tok.span;
        tok.section = split::split(&mut tok, root, split::fields_func_boundary);
        for i in 0..tok.section.len() {
            let sec = tok.section[i];
            for f in [split::fields_func_white_space as fn(char) -> bool, split::fields_func_hyphen_or_white_space] {
                let children = split::split(&mut tok, sec, f);
                for c in children {
                    span::add_edge(&mut tok.spans[sec].child, c);
                }
            }
        }
        tok.compute_coverage();
        for i in 0..tok.section.len() {
            let sec = tok.section[i];
            let children = tok.spans[sec].child.clone();
            let phrases = permutate::permutate(&mut tok, &children, 0, 10);
            for p in phrases {
                span::add_edge(&mut tok.spans[sec].phrase, p);
            }
        }
        tok
    }

    fn compute_coverage(&mut self) {
        self.coverage = 0;
        for &s in &self.section {
            let mut cur = self.spans[s].child.first().copied();
            while let Some(c) = cur {
                self.coverage += self.spans[c].end - self.spans[c].start;
                cur = self.spans[c].next.first().copied();
            }
        }
    }

    pub fn add(&mut self, span: Span) -> SpanId {
        self.spans.push(span);
        self.spans.len() - 1
    }

    pub fn get(&self, span: SpanId, class: Class) -> Option<&Classification> {
        self.spans[span].cls.iter().map(|&c| &self.cls[c]).find(|c| c.class == class)
    }

    pub fn has(&self, span: SpanId, class: Class) -> bool {
        self.get(span, class).is_some()
    }

    /// `Span.classify`: a duplicate classification never reduces the confidence.
    pub fn classify(&mut self, span: SpanId, c: Classification) {
        let pos = self.spans[span].cls.iter().position(|&id| self.cls[id].class == c.class);
        if let Some(pos) = pos {
            if self.cls[self.spans[span].cls[pos]].confidence >= c.confidence {
                return;
            }
            self.cls.push(c);
            self.spans[span].cls[pos] = self.cls.len() - 1;
        } else {
            self.cls.push(c);
            self.spans[span].cls.push(self.cls.len() - 1);
        }
    }

    pub fn classify_as(&mut self, span: SpanId, class: Class, confidence: f64) {
        self.classify(span, Classification::new(class, confidence));
    }
}
