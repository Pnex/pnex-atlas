//! The phrase query of Elasticsearch (Lucene 9 `PhraseQuery` and `MultiPhraseQuery`) on tantivy: the synonyms of
//! one position are one slot (any of them matches), and a sloppy match counts `1 / (1 + matchLength)`, as
//! `SloppyPhraseMatcher`. The BM25 part is the one of tantivy (`idf` summed over the terms, `(1 + k1)` factor).

use tantivy::fieldnorm::FieldNormReader;
use tantivy::postings::{Postings, SegmentPostings};
use tantivy::query::{Bm25StatisticsProvider, EmptyScorer, EnableScoring, Explanation, Query, Scorer, Weight};
use tantivy::schema::{Field, IndexRecordOption};
use tantivy::{DocId, DocSet, Score, SegmentReader, TERMINATED, TantivyError, Term};

const K1: Score = 1.2;
const B: Score = 0.75;

/// A phrase: one slot per query position, with its offset and its terms (the synonyms of the position).
#[derive(Clone, Debug)]
pub struct Phrase {
    field: Field,
    slots: Vec<(u32, Vec<Term>)>,
    slop: u32,
}

impl Phrase {
    /// `slots`: (offset, terms) in the order of the offsets, all the terms in one field, two slots or more.
    pub fn new(slots: Vec<(u32, Vec<Term>)>, slop: u32) -> Phrase {
        assert!(slots.len() > 1 && slots.iter().all(|(_, t)| !t.is_empty()), "a phrase needs two slots of terms");
        Phrase { field: slots[0].1[0].field(), slots, slop }
    }
}

impl Query for Phrase {
    fn weight(&self, scoring: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        let bm25 = match scoring {
            EnableScoring::Enabled { statistics_provider: s, .. } => Some(bm25(s, self.field, self.slots.iter().flat_map(|(_, t)| t))?),
            EnableScoring::Disabled { .. } => None,
        };
        Ok(Box::new(PhraseWeight { phrase: self.clone(), bm25 }))
    }

    fn query_terms<'a>(&'a self, visitor: &mut dyn FnMut(&'a Term, bool)) {
        self.slots.iter().flat_map(|(_, t)| t).for_each(|t| visitor(t, true));
    }
}

/// The BM25 weight, the average fieldnorm and the tf denominator of each fieldnorm id. Lucene drops the terms that no document has
/// from the idf sum (`MultiPhraseQuery`).
fn bm25<'a>(s: &dyn Bm25StatisticsProvider, field: Field, terms: impl Iterator<Item = &'a Term>) -> tantivy::Result<(Score, Score, [Score; 256])> {
    let n = s.total_num_docs()?;
    let mut idf = 0f64;
    for t in terms {
        let df = s.doc_freq(t)?;
        if df > 0 {
            idf += (1.0 + ((n - df) as f64 + 0.5) / (df as f64 + 0.5)).ln();
        }
    }
    let avg = s.total_num_tokens(field)? as Score / n as Score;
    let norms = std::array::from_fn(|id| K1 * (1.0 - B + B * FieldNormReader::id_to_fieldnorm(id as u8) as Score / avg));
    Ok((idf as Score * (1.0 + K1), avg, norms))
}

struct PhraseWeight {
    phrase: Phrase,
    /// The BM25 weight, the average fieldnorm and the tf denominator of each fieldnorm id.
    bm25: Option<(Score, Score, [Score; 256])>,
}

impl PhraseWeight {
    fn phrase_scorer(&self, reader: &SegmentReader, boost: Score) -> tantivy::Result<Option<PhraseScorer>> {
        let index = reader.inverted_index(self.phrase.field)?;
        let mut slots = Vec::with_capacity(self.phrase.slots.len());
        for (offset, terms) in &self.phrase.slots {
            let mut postings = Vec::new();
            for t in terms {
                postings.extend(index.read_postings(t, IndexRecordOption::WithFreqsAndPositions)?);
            }
            if postings.is_empty() {
                return Ok(None);
            }
            let repeats = self.phrase.slots.iter().filter(|(_, t)| t == terms).count() as u32;
            slots.push(Slot { offset: *offset as i32, postings, positions: Vec::new(), repeats });
        }
        let fieldnorms = match self.bm25 {
            Some(_) => reader.fieldnorms_readers().get_field(self.phrase.field)?,
            None => None,
        }
        .unwrap_or_else(|| FieldNormReader::constant(reader.max_doc(), 1));
        let (weight, norms) = self.bm25.map_or((0.0, [1.0; 256]), |(w, _, n)| (w * boost, n));
        let mut s = PhraseScorer { slots, matcher: Matcher::new(&self.phrase.slots), slop: self.phrase.slop, freq: 0.0, doc: 0, fieldnorms, weight, norms };
        s.doc = s.slots[0].doc();
        s.find();
        Ok(Some(s))
    }
}

impl Weight for PhraseWeight {
    fn scorer(&self, reader: &SegmentReader, boost: Score) -> tantivy::Result<Box<dyn Scorer>> {
        Ok(match self.phrase_scorer(reader, boost)? {
            Some(s) => Box::new(s),
            None => Box::new(EmptyScorer),
        })
    }

    fn explain(&self, reader: &SegmentReader, doc: DocId) -> tantivy::Result<Explanation> {
        let mut s = self.phrase_scorer(reader, 1.0)?.filter(|s| s.doc <= doc);
        match s.as_mut().map(|s| (s.seek(doc), s)) {
            Some((d, s)) if d == doc => {
                let mut e = Explanation::new("Phrase", s.score());
                e.add_const("phraseFreq", s.freq);
                e.add_const("dl", s.fieldnorms.fieldnorm(doc) as Score);
                if let Some((w, avg, _)) = self.bm25 {
                    e.add_const("idf", w / (1.0 + K1));
                    e.add_const("avgdl", avg);
                }
                Ok(e)
            }
            _ => Err(TantivyError::InvalidArgument(format!("document #({doc}) does not match"))),
        }
    }
}

/// The postings of one slot: the union of its terms, with the positions of all of them (sorted, repeated
/// positions kept, as `UnionPostingsEnum`).
struct Slot {
    offset: i32,
    postings: Vec<SegmentPostings>,
    positions: Vec<u32>,
    /// The number of slots with these terms. Each one needs its own position.
    repeats: u32,
}

impl Slot {
    fn doc(&self) -> DocId {
        self.postings.iter().map(|p| p.doc()).min().unwrap_or(TERMINATED)
    }

    fn seek(&mut self, target: DocId) -> DocId {
        for p in &mut self.postings {
            if p.doc() < target {
                p.seek(target);
            }
        }
        self.doc()
    }

    /// `false`: the document does not have the terms as many times as the phrase. "rue rue rue rue" took seconds without this.
    fn enough(&self, doc: DocId) -> bool {
        self.repeats == 1 || self.postings.iter().filter(|p| p.doc() == doc).map(|p| p.term_freq()).sum::<u32>() >= self.repeats
    }

    fn load_positions(&mut self, doc: DocId) {
        self.positions.clear();
        for p in self.postings.iter_mut().filter(|p| p.doc() == doc) {
            p.append_positions_with_offset(0, &mut self.positions);
        }
        if self.postings.len() > 1 {
            self.positions.sort_unstable();
        }
    }
}

struct PhraseScorer {
    slots: Vec<Slot>,
    matcher: Matcher,
    slop: u32,
    freq: f32,
    doc: DocId,
    fieldnorms: FieldNormReader,
    weight: Score,
    norms: [Score; 256],
}

impl PhraseScorer {
    /// From `self.doc`, the first document where all the slots are and the phrase matches.
    fn find(&mut self) {
        let mut doc = self.doc;
        'docs: while doc != TERMINATED {
            for s in &mut self.slots {
                let d = s.seek(doc);
                if d > doc {
                    doc = d;
                    continue 'docs;
                }
                if !s.enough(doc) {
                    doc += 1;
                    continue 'docs;
                }
            }
            for s in &mut self.slots {
                s.load_positions(doc);
            }
            self.freq = self.matcher.freq(&self.slots, self.slop);
            if self.freq > 0.0 {
                break;
            }
            doc += 1;
        }
        self.doc = doc;
    }
}

impl DocSet for PhraseScorer {
    fn advance(&mut self) -> DocId {
        if self.doc != TERMINATED {
            self.doc += 1;
            self.find();
        }
        self.doc
    }

    fn seek(&mut self, target: DocId) -> DocId {
        if self.doc < target {
            self.doc = target;
            self.find();
        }
        self.doc
    }

    fn doc(&self) -> DocId {
        self.doc
    }

    fn size_hint(&self) -> u32 {
        self.slots.iter().map(|s| s.postings.iter().map(|p| p.size_hint()).sum::<u32>()).min().unwrap_or(0)
    }
}

impl Scorer for PhraseScorer {
    fn score(&mut self) -> Score {
        let norm = self.norms[self.fieldnorms.fieldnorm_id(self.doc) as usize];
        self.weight * self.freq / (self.freq + norm)
    }
}

/// The phrase frequency in one document: `ExactPhraseMatcher` for slop 0, else `SloppyPhraseMatcher`.
struct Matcher {
    /// The repeat groups of `SloppyPhraseMatcher`: the slots that share a term, in the order of the offsets.
    groups: Vec<Vec<usize>>,
    /// The group and the index in the group of each slot.
    rpt: Vec<Option<(usize, usize)>>,
    multi_term: bool,
}

impl Matcher {
    fn new(slots: &[(u32, Vec<Term>)]) -> Matcher {
        let repeats = |t: &Term| slots.iter().flat_map(|(_, ts)| ts).filter(|x| *x == t).count() > 1;
        let rpp: Vec<usize> = (0..slots.len()).filter(|&i| slots[i].1.iter().any(repeats)).collect();
        let multi_term = rpp.iter().any(|&i| slots[i].1.len() > 1);
        // The connected slots by a shared repeated term (`unionTermGroups`).
        let mut groups: Vec<Vec<usize>> = Vec::new();
        for &i in &rpp {
            let shares = |g: &Vec<usize>| g.iter().any(|&j| slots[j].1.iter().any(|t| repeats(t) && slots[i].1.contains(t)));
            let (mut hit, rest): (Vec<_>, Vec<_>) = groups.into_iter().partition(shares);
            let mut g: Vec<usize> = hit.drain(..).flatten().collect();
            g.push(i);
            g.sort_unstable();
            groups = rest;
            groups.push(g);
        }
        let mut rpt = vec![None; slots.len()];
        for (gi, g) in groups.iter().enumerate() {
            for (k, &i) in g.iter().enumerate() {
                rpt[i] = Some((gi, k));
            }
        }
        Matcher { groups, rpt, multi_term }
    }

    fn freq(&self, slots: &[Slot], slop: u32) -> f32 {
        if slop == 0 {
            return exact(slots);
        }
        let mut s = Sloppy {
            pps: slots.iter().map(|s| Pp { position: 0, next: 0, offset: s.offset, positions: &s.positions }).collect(),
            pq: Vec::new(),
            end: i32::MIN,
            m: self,
        };
        s.freq(slop as i32)
    }
}

/// `ExactPhraseMatcher`: the lead is the first slot, one match per lead position.
fn exact(slots: &[Slot]) -> f32 {
    let mut up: Vec<usize> = vec![0; slots.len()];
    let mut freq = 0.0;
    let (lead, rest) = slots.split_first().unwrap();
    let mut l = 0;
    // Advances slot `j` to the first position >= `target`; false when the positions end.
    let advance = |up: &mut usize, s: &Slot, target: i64| {
        while *up < s.positions.len() && (s.positions[*up] as i64) < target {
            *up += 1;
        }
        *up < s.positions.len()
    };
    'lead: while l < lead.positions.len() {
        'head: loop {
            let phrase = lead.positions[l] as i64 - lead.offset as i64;
            for (j, s) in rest.iter().enumerate() {
                let expected = phrase + s.offset as i64;
                if !advance(&mut up[j + 1], s, expected) {
                    break 'lead;
                }
                let pos = s.positions[up[j + 1]] as i64;
                if pos != expected {
                    let target = pos - s.offset as i64 + lead.offset as i64;
                    if advance(&mut l, lead, target) {
                        continue 'head;
                    }
                    break 'lead;
                }
            }
            break;
        }
        freq += 1.0;
        l += 1;
    }
    freq
}

/// `PhrasePositions`: `position` is the document position minus the offset.
struct Pp<'a> {
    position: i32,
    next: usize,
    offset: i32,
    positions: &'a [u32],
}

impl Pp<'_> {
    fn next_position(&mut self) -> bool {
        let Some(&p) = self.positions.get(self.next) else { return false };
        self.next += 1;
        self.position = p as i32 - self.offset;
        true
    }

    fn tp_pos(&self) -> i32 {
        self.position + self.offset
    }
}

/// `SloppyPhraseMatcher` on one document. `pq` is the `PhraseQueue`, a port of the Lucene `PriorityQueue` heap:
/// after a collision of repeated terms, Lucene re-queues only some slots, so the heap order changes the result.
struct Sloppy<'a> {
    pps: Vec<Pp<'a>>,
    pq: Vec<usize>,
    end: i32,
    m: &'a Matcher,
}

impl Sloppy<'_> {
    fn less(&self, a: usize, b: usize) -> bool {
        let (x, y) = (&self.pps[a], &self.pps[b]);
        (x.position, x.offset, a) < (y.position, y.offset, b)
    }

    fn add(&mut self, pp: usize) {
        self.pq.push(pp);
        let mut i = self.pq.len() - 1;
        while i > 0 && self.less(pp, self.pq[(i - 1) / 2]) {
            self.pq[i] = self.pq[(i - 1) / 2];
            i = (i - 1) / 2;
        }
        self.pq[i] = pp;
    }

    fn pop(&mut self) -> usize {
        let top = self.pq[0];
        let last = self.pq.pop().unwrap();
        if !self.pq.is_empty() {
            let n = self.pq.len();
            let mut i = 0;
            loop {
                let mut j = 2 * i + 1;
                if j + 1 < n && self.less(self.pq[j + 1], self.pq[j]) {
                    j += 1;
                }
                if j >= n || !self.less(self.pq[j], last) {
                    break;
                }
                self.pq[i] = self.pq[j];
                i = j;
            }
            self.pq[i] = last;
        }
        top
    }

    fn advance_pp(&mut self, pp: usize) -> bool {
        if !self.pps[pp].next_position() {
            return false;
        }
        self.end = self.end.max(self.pps[pp].position);
        true
    }

    /// The index in its group of another slot of the group at the same document position.
    fn collide(&self, pp: usize) -> Option<usize> {
        let (g, _) = self.m.rpt[pp]?;
        let tp = self.pps[pp].tp_pos();
        self.m.groups[g].iter().position(|&o| o != pp && self.pps[o].tp_pos() == tp)
    }

    fn lesser(&self, a: usize, b: usize) -> usize {
        let (x, y) = (&self.pps[a], &self.pps[b]);
        if (x.position, x.offset) < (y.position, y.offset) { a } else { b }
    }

    fn advance_rpts(&mut self, mut pp: usize) -> bool {
        let Some((g, k0)) = self.m.rpt[pp] else { return true };
        let group = &self.m.groups[g];
        let mut bits = vec![false; group.len()];
        while let Some(k) = self.collide(pp) {
            pp = self.lesser(pp, group[k]);
            if !self.advance_pp(pp) {
                return false;
            }
            if k != k0 {
                bits[k] = true;
            }
        }
        // Lucene checks the index in the group of any repeating slot, not only of this group.
        let mut stack = Vec::new();
        while bits.iter().any(|b| *b) {
            let pp2 = self.pop();
            stack.push(pp2);
            if let Some((_, k)) = self.m.rpt[pp2] {
                if k < bits.len() {
                    bits[k] = false;
                }
            }
        }
        for pp2 in stack.into_iter().rev() {
            self.add(pp2);
        }
        true
    }

    fn advance_repeat_groups(&mut self) -> bool {
        for group in &self.m.groups {
            if self.m.multi_term {
                let mut i = 0;
                while i < group.len() {
                    let mut incr = 1;
                    while let Some(k) = self.collide(group[i]) {
                        let pp2 = self.lesser(group[i], group[k]);
                        if !self.advance_pp(pp2) {
                            return false;
                        }
                        if self.m.rpt[pp2].unwrap().1 < i {
                            incr = 0;
                            break;
                        }
                    }
                    i += incr;
                }
            } else {
                for j in 1..group.len() {
                    for _ in 0..j {
                        if !self.pps[group[j]].next_position() {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }

    fn init(&mut self) -> bool {
        for pp in &mut self.pps {
            pp.next_position();
        }
        if !self.advance_repeat_groups() {
            return false;
        }
        for pp in 0..self.pps.len() {
            self.end = self.end.max(self.pps[pp].position);
            self.add(pp);
        }
        true
    }

    /// The sum of `1 / (1 + matchLength)` over the matches (`nextMatch`).
    fn freq(&mut self, slop: i32) -> f32 {
        let mut freq = 0f32;
        let mut positioned = self.init();
        while positioned {
            let mut pp = self.pop();
            let mut len = self.end - self.pps[pp].position;
            let mut next = self.pps[self.pq[0]].position;
            let mut found = false;
            while self.advance_pp(pp) {
                if !self.m.groups.is_empty() && !self.advance_rpts(pp) {
                    break;
                }
                if self.pps[pp].position > next {
                    self.add(pp);
                    if len <= slop {
                        found = true;
                        break;
                    }
                    pp = self.pop();
                    next = self.pps[self.pq[0]].position;
                    len = self.end - self.pps[pp].position;
                } else {
                    len = len.min(self.end - self.pps[pp].position);
                }
            }
            if !found {
                positioned = false;
                found = len <= slop;
            }
            if found {
                freq += 1.0 / (1.0 + len as f32);
            }
        }
        freq
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tantivy::query::PhraseQuery;
    use tantivy::schema::{Schema, TextFieldIndexing, TextOptions};
    use tantivy::tokenizer::{Token, Tokenizer};
    use tantivy::{Index, IndexWriter, TantivyDocument};

    /// Words split on spaces, `a|b` gives `a` and `b` at one position.
    #[derive(Clone)]
    struct Words;

    impl Tokenizer for Words {
        type TokenStream<'a> = crate::Stream;
        fn token_stream<'a>(&'a mut self, text: &'a str) -> crate::Stream {
            let tokens = text
                .split(' ')
                .enumerate()
                .flat_map(|(p, w)| w.split('|').map(move |t| Token { position: p, text: t.to_owned(), ..Default::default() }))
                .collect();
            crate::Stream { tokens, next: 0 }
        }
    }

    const DOCS: [&str; 13] = [
        "28 koning albert ii laan",
        "a b a b",
        "a x a b",
        "a a a",
        "a b c a",
        "b a x x a b",
        "st|sankt pieter st|sankt",
        "st|sankt a st|sankt",
        "sankt|st x st|sankt",
        "a b c d e",
        "e d c b a",
        "a c b a c b",
        "a a b a a",
    ];

    /// `phraseFreq` of Lucene 9.12.2 `MultiPhraseQuery` (`IndexSearcher.explain`) on `DOCS`, for `text~slop`.
    const LUCENE: [(&str, [f32; 13]); 22] = [
        ("28 albert~3", [0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        ("albert 28~3", [0.25, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        ("a b~0", [0.0, 2.0, 1.0, 0.0, 1.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]),
        ("a b~2", [0.0, 2.0, 1.0, 0.0, 1.0, 1.33333, 0.0, 0.0, 0.0, 1.0, 0.333333, 1.33333, 1.33333]),
        ("b a~2", [0.0, 1.0, 0.333333, 0.0, 0.833333, 1.33333, 0.0, 0.0, 0.0, 0.333333, 1.0, 1.0, 1.5]),
        ("a a~2", [0.0, 0.5, 0.5, 2.0, 0.333333, 0.333333, 0.0, 0.0, 0.0, 0.0, 0.0, 0.333333, 2.5]),
        ("a a~1", [0.0, 0.5, 0.5, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 2.5]),
        ("a a~0", [0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 2.0]),
        ("a c a~3", [0.0, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0]),
        ("a b a~4", [0.0, 1.0, 0.333333, 0.0, 0.5, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 1.66667]),
        ("a b c~4", [0.0, 0.0, 0.0, 0.0, 1.25, 0.0, 0.0, 0.0, 0.0, 1.0, 0.2, 1.33333, 0.0]),
        ("c b a~4", [0.0, 0.0, 0.0, 0.0, 0.533333, 0.0, 0.0, 0.0, 0.0, 0.2, 1.0, 1.0, 0.0]),
        ("a x b~3", [0.0, 0.0, 0.833333, 0.0, 0.0, 0.916667, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        ("st|sankt pieter~2", [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.33333, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        ("st|sankt x~2", [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.33333, 0.0, 0.0, 0.0, 0.0]),
        ("st|sankt x~0", [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0]),
        ("st|sankt st|sankt~2", [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.5, 0.5, 0.0, 0.0, 0.0, 0.0]),
        ("st|sankt a st|sankt~0", [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        ("x st|sankt~3", [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0]),
        ("st|sankt a~3", [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.33333, 0.0, 0.0, 0.0, 0.0, 0.0]),
        ("a a b~3", [0.0, 0.833333, 0.5, 0.0, 0.25, 0.333333, 0.0, 0.0, 0.0, 0.0, 0.0, 0.333333, 1.33333]),
        ("a b a a~6", [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.33333]),
    ];

    fn index() -> (Index, Field) {
        let mut b = Schema::builder();
        let f = b.add_text_field(
            "f",
            TextOptions::default()
                .set_indexing_options(TextFieldIndexing::default().set_tokenizer("words").set_index_option(IndexRecordOption::WithFreqsAndPositions)),
        );
        let index = Index::create_in_ram(b.build());
        index.tokenizers().register("words", Words);
        let mut w: IndexWriter = index.writer(15_000_000).unwrap();
        for d in DOCS {
            let mut doc = TantivyDocument::default();
            doc.add_text(f, d);
            w.add_document(doc).unwrap();
        }
        w.commit().unwrap();
        (index, f)
    }

    fn query(f: Field, text: &str) -> Phrase {
        let (words, slop) = text.split_once('~').unwrap();
        let slots = words.split(' ').enumerate().map(|(p, w)| (p as u32, w.split('|').map(|t| Term::from_field_text(f, t)).collect())).collect();
        Phrase::new(slots, slop.parse().unwrap())
    }

    #[test]
    fn freq_as_lucene() {
        let (index, f) = index();
        let searcher = index.reader().unwrap().searcher();
        for (text, want) in LUCENE {
            let w = PhraseWeight { phrase: query(f, text), bm25: None };
            let mut got = [0f32; 13];
            if let Some(mut s) = w.phrase_scorer(searcher.segment_reader(0), 1.0).unwrap() {
                while s.doc() != TERMINATED {
                    got[s.doc() as usize] = s.freq;
                    s.advance();
                }
            }
            for d in 0..DOCS.len() {
                assert!((got[d] - want[d]).abs() < 1e-5, "{text} in {:?}: {} != {}", DOCS[d], got[d], want[d]);
            }
            // `seek` finds the same documents as `advance`.
            if let Some(mut s) = w.phrase_scorer(searcher.segment_reader(0), 1.0).unwrap() {
                let last = want.iter().rposition(|x| *x > 0.0).unwrap() as DocId;
                assert_eq!(s.seek(last), last, "{text}");
            }
        }
    }

    #[test]
    fn field_length_without_synonyms() {
        let (index, f) = index();
        let searcher = index.reader().unwrap().searcher();
        let norms = searcher.segment_reader(0).get_fieldnorms_reader(f).unwrap();
        let d = DOCS.iter().position(|d| *d == "st|sankt a st|sankt").unwrap() as DocId;
        // 5 tokens on 3 positions: `vendor/tantivy/PATCH.md`.
        assert_eq!(norms.fieldnorm(d), 3);
    }

    /// The term frequency is more than the field length: `vendor/tantivy/PATCH.md`.
    #[test]
    fn top_document_with_overlaps() {
        use tantivy::tokenizer::{PreTokenizedString, Token};
        let mut b = tantivy::schema::Schema::builder();
        let f = b.add_text_field("f", tantivy::schema::TEXT);
        let index = tantivy::Index::create_in_ram(b.build());
        let mut w: tantivy::IndexWriter = index.writer_with_num_threads(1, 15_000_000).unwrap();
        for words in [&["a", "a", "b", "b"][..], &["a", "a", "a", "b", "b", "b"]] {
            let tokens = words.iter().map(|t| Token { position: 0, text: t.to_string(), ..Default::default() }).collect();
            let mut d = tantivy::TantivyDocument::default();
            d.add_pre_tokenized_text(f, PreTokenizedString { text: String::new(), tokens });
            w.add_document(d).unwrap();
        }
        for _ in 0..8 {
            w.add_document(tantivy::TantivyDocument::default()).unwrap();
        }
        w.commit().unwrap();
        let q = tantivy::query::BooleanQuery::new_multiterms_query(vec![Term::from_field_text(f, "a"), Term::from_field_text(f, "b")]);
        let top = index.reader().unwrap().searcher().search(&q, &tantivy::collector::TopDocs::with_limit(1).order_by_score()).unwrap();
        assert_eq!(top[0].1, tantivy::DocAddress::new(0, 1));
    }

    #[test]
    fn exact_score_as_tantivy() {
        let (index, f) = index();
        let searcher = index.reader().unwrap().searcher();
        let terms = vec![(0, Term::from_field_text(f, "a")), (1, Term::from_field_text(f, "b"))];
        let ours = query(f, "a b~0");
        let theirs = PhraseQuery::new_with_offset(terms);
        for d in [1, 2, 12] {
            let (a, b) = (
                ours.explain(&searcher, tantivy::DocAddress::new(0, d)).unwrap().value(),
                theirs.explain(&searcher, tantivy::DocAddress::new(0, d)).unwrap().value(),
            );
            assert!((a - b).abs() < 1e-5 * b, "doc {d}: {a} != {b}");
        }
    }
}
