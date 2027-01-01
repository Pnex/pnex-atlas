//! Text queries on the Index: the leaf queries of `pelias-query` and the Pelias score
//! (`docs/architecture/run.md` §3.1, D31). The routes build their clauses with these functions.

use std::collections::HashMap;
use std::ops::Bound;
use std::sync::{Arc, Mutex, OnceLock};

use analysis::Analyzer;
use tantivy::query::{
    Bm25StatisticsProvider, BooleanQuery, BoostQuery, EmptyQuery, EnableScoring, Explanation, InvertedIndexRangeQuery, Occur, Query, Scorer, TermQuery, Weight,
};
use tantivy::schema::{Field, IndexRecordOption, Schema};
use tantivy::{DocAddress, DocId, DocSet, Score, Searcher, SegmentReader, TERMINATED, Term};

/// The tokens of `text` after `analyzer`, with their positions.
pub fn tokens(analyzer: Analyzer, text: &str) -> Vec<(usize, String)> {
    analysis::analyze(analyzer, text).into_iter().map(|t| (t.position as usize, t.text)).collect()
}

fn term(schema: &Schema, field: &str, text: &str) -> Option<Term> {
    Some(Term::from_field_text(schema.get_field(field).ok()?, text))
}

/// All the token positions must match (`match` with `operator: and`). The synonyms of one position are one clause,
/// as the `SynonymQuery` of Elasticsearch: one of them is enough.
pub fn match_all(schema: &Schema, field: &str, analyzer: Analyzer, text: &str, boost: f32) -> Option<Box<dyn Query>> {
    match_min(schema, field, analyzer, text, |n| n, boost)
}

/// `match_phrase` with `slop`: one term, or the phrase of Elasticsearch (`phrase::Phrase`), where the synonyms of
/// one position are one slot.
pub fn phrase(schema: &Schema, field: &str, analyzer: Analyzer, text: &str, slop: u32, boost: f32) -> Option<Box<dyn Query>> {
    let mut slots: Vec<(u32, Vec<Term>)> = Vec::new();
    for (p, w) in tokens(analyzer, text) {
        let t = term(schema, field, &w)?;
        match slots.iter_mut().find(|(q, _)| *q as usize == p) {
            Some((_, v)) => v.push(t),
            None => slots.push((p as u32, vec![t])),
        }
    }
    let q: Box<dyn Query> = match slots.len() {
        0 => return None,
        // shortcut: synonyms at the only position keep the first one, Elasticsearch builds a `SynonymQuery`
        // (idf of the max doc freq, sum of the freqs); port it if a single-word phrase of synonyms ranks wrong.
        1 => Box::new(TermQuery::new(slots.swap_remove(0).1.swap_remove(0), IndexRecordOption::WithFreqs)),
        _ => Box::new(crate::phrase::Phrase::new(slots, slop)),
    };
    Some(Box::new(BoostQuery::new(q, boost)))
}

/// The Elasticsearch `match` query: one clause per token position (the synonyms of a position are one clause), and
/// `required(n)` of the n clauses must match (`minimum_should_match`).
pub fn match_min(schema: &Schema, field: &str, analyzer: Analyzer, text: &str, required: fn(usize) -> usize, boost: f32) -> Option<Box<dyn Query>> {
    let clauses = match_positions(schema, field, analyzer, text)?;
    let required = required(clauses.len()).max(1);
    Some(Box::new(BoostQuery::new(min_should(clauses, required), boost)))
}

/// The clauses of `match_min`: one per token position, the synonyms of a position in one clause.
pub fn match_positions(schema: &Schema, field: &str, analyzer: Analyzer, text: &str) -> Option<Vec<Box<dyn Query>>> {
    let mut positions: Vec<(usize, Vec<Box<dyn Query>>)> = Vec::new();
    for (p, w) in tokens(analyzer, text) {
        let q: Box<dyn Query> = Box::new(TermQuery::new(term(schema, field, &w)?, IndexRecordOption::WithFreqs));
        match positions.iter_mut().find(|(x, _)| *x == p) {
            Some((_, v)) => v.push(q),
            None => positions.push((p, vec![q])),
        }
    }
    let clauses: Vec<Box<dyn Query>> = positions.into_iter().filter_map(|(_, v)| any(v)).collect();
    (!clauses.is_empty()).then_some(clauses)
}

/// The terms of `text` as separate clauses, each with `boost`: the score of `match_min` with one required clause,
/// with the boost on each term. `pruned` gives each term its own bound.
pub fn match_terms(schema: &Schema, field: &str, analyzer: Analyzer, text: &str, boost: Score) -> Vec<(Box<dyn Query>, Score)> {
    tokens(analyzer, text)
        .into_iter()
        .filter_map(|(_, w)| term(schema, field, &w))
        .map(|t| (Box::new(BoostQuery::new(Box::new(TermQuery::new(t, IndexRecordOption::WithFreqs)), boost)) as Box<dyn Query>, boost))
        .collect()
}

fn min_should(clauses: Vec<Box<dyn Query>>, required: usize) -> Box<dyn Query> {
    if required > 1 {
        seek_each(clauses, required)
    } else {
        Box::new(BooleanQuery::with_minimum_required_clauses(clauses.into_iter().map(|q| (Occur::Should, q)).collect(), required))
    }
}

fn seek_each(clauses: Vec<Box<dyn Query>>, required: usize) -> Box<dyn Query> {
    let terms = clauses
        .iter()
        .map(|q| {
            let mut t = Vec::new();
            q.query_terms(&mut |x, _| t.push(x.clone()));
            t
        })
        .collect();
    Box::new(MinShould { clauses, terms, required })
}

/// `any` for a clause that does not give the candidates. The union of tantivy reads a window of 4,096 documents at each
/// `seek`. Here, each query goes to the candidate only.
pub fn any_at(queries: Vec<Box<dyn Query>>) -> Option<Box<dyn Query>> {
    (!queries.is_empty()).then(|| seek_each(queries, 1))
}

/// `required` of the `clauses` must match, and the score is the sum of the clauses that match, as a `BooleanQuery`
/// with `minimum_number_should_match`. A match has one of the `n - required + 1` clauses with the lowest document
/// frequency: the candidates come from them, and the other clauses `seek` to each candidate.
#[derive(Debug)]
struct MinShould {
    clauses: Vec<Box<dyn Query>>,
    terms: Vec<Vec<Term>>,
    required: usize,
}

impl Clone for MinShould {
    fn clone(&self) -> Self {
        MinShould { clauses: self.clauses.iter().map(|q| q.box_clone()).collect(), terms: self.terms.clone(), required: self.required }
    }
}

impl Query for MinShould {
    fn weight(&self, scoring: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        // A `ConstScoreQuery` turns the score off, but the order of the clauses still needs the frequencies.
        let stats: Option<&dyn Bm25StatisticsProvider> = match scoring {
            EnableScoring::Enabled { statistics_provider, .. } => Some(statistics_provider),
            EnableScoring::Disabled { searcher_opt, .. } => searcher_opt.map(|s| s as &dyn Bm25StatisticsProvider),
        };
        let mut df: Vec<(u64, usize)> = Vec::new();
        for (i, terms) in self.terms.iter().enumerate() {
            let mut n = 0;
            if let Some(stats) = stats {
                for t in terms {
                    n += stats.doc_freq(t)?;
                }
            }
            df.push((n, i));
        }
        df.sort();
        let rare = df.iter().take(self.clauses.len() + 1 - self.required).map(|(_, i)| *i).collect();
        let weights = self.clauses.iter().map(|q| q.weight(scoring)).collect::<tantivy::Result<_>>()?;
        Ok(Box::new(MinShouldWeight { weights, rare, required: self.required }))
    }

    fn query_terms<'a>(&'a self, visitor: &mut dyn FnMut(&'a Term, bool)) {
        for q in &self.clauses {
            q.query_terms(visitor);
        }
    }
}

struct MinShouldWeight {
    weights: Vec<Box<dyn Weight>>,
    rare: Vec<usize>,
    required: usize,
}

impl MinShouldWeight {
    fn min_should_scorer(&self, reader: &SegmentReader, boost: Score) -> tantivy::Result<MinShouldScorer> {
        let scorers = self.weights.iter().map(|w| w.scorer(reader, boost)).collect::<tantivy::Result<_>>()?;
        let mut s = MinShouldScorer { scorers, rare: self.rare.clone(), required: self.required, doc: 0, score: 0.0 };
        s.find(0);
        Ok(s)
    }
}

impl Weight for MinShouldWeight {
    fn scorer(&self, reader: &SegmentReader, boost: Score) -> tantivy::Result<Box<dyn Scorer>> {
        Ok(Box::new(self.min_should_scorer(reader, boost)?))
    }

    fn explain(&self, reader: &SegmentReader, doc: DocId) -> tantivy::Result<Explanation> {
        let mut s = self.min_should_scorer(reader, 1.0)?;
        if s.seek(doc) != doc {
            return Err(tantivy::TantivyError::InvalidArgument(format!("document #({doc}) does not match")));
        }
        let mut e = Explanation::new("sum of the clauses that match", s.score);
        for (w, sc) in self.weights.iter().zip(&s.scorers) {
            if sc.doc() == doc {
                e.add_detail(w.explain(reader, doc)?);
            }
        }
        Ok(e)
    }
}

struct MinShouldScorer {
    scorers: Vec<Box<dyn Scorer>>,
    rare: Vec<usize>,
    required: usize,
    doc: DocId,
    score: Score,
}

impl MinShouldScorer {
    /// The first document from `target` where `required` clauses match.
    fn find(&mut self, mut target: DocId) {
        loop {
            let mut candidate = TERMINATED;
            for &i in &self.rare {
                let s = &mut self.scorers[i];
                if s.doc() < target {
                    s.seek(target);
                }
                candidate = candidate.min(s.doc());
            }
            if candidate == TERMINATED {
                self.doc = TERMINATED;
                return;
            }
            let (mut count, mut score) = (0, 0.0);
            for s in &mut self.scorers {
                if s.doc() < candidate {
                    s.seek(candidate);
                }
                if s.doc() == candidate {
                    count += 1;
                    score += s.score();
                }
            }
            if count >= self.required {
                self.doc = candidate;
                self.score = score;
                return;
            }
            target = candidate + 1;
        }
    }
}

impl DocSet for MinShouldScorer {
    fn advance(&mut self) -> DocId {
        if self.doc != TERMINATED {
            self.find(self.doc + 1);
        }
        self.doc
    }

    fn seek(&mut self, target: DocId) -> DocId {
        if self.doc != TERMINATED && self.doc < target {
            self.find(target);
        }
        self.doc
    }

    fn doc(&self) -> DocId {
        self.doc
    }

    fn size_hint(&self) -> u32 {
        self.rare.iter().map(|&i| self.scorers[i].size_hint()).sum()
    }
}

impl Scorer for MinShouldScorer {
    fn score(&mut self) -> Score {
        self.score
    }
}

/// The query of `match_min(main)` as `must`, the `should` clauses and the filters (`server::search::query`), with
/// the same scores, and a MaxScore pruning for `top`: a document is read only if it can still enter the top.
/// `should` gives each clause with its boost. Its score must be a sum of BM25 scores of its terms, a phrase of them
/// or the best of such clauses: then it is at most `boost * (1 + K1) * sum of the idf of its terms`.
pub fn pruned(main: Vec<Box<dyn Query>>, required: usize, should: Vec<(Box<dyn Query>, Score)>, filters: Vec<Box<dyn Query>>) -> Box<dyn Query> {
    Box::new(Pruned { main, required: required.max(1), should, filters })
}

struct Pruned {
    main: Vec<Box<dyn Query>>,
    required: usize,
    should: Vec<(Box<dyn Query>, Score)>,
    filters: Vec<Box<dyn Query>>,
}

impl Clone for Pruned {
    fn clone(&self) -> Self {
        Pruned {
            main: self.main.iter().map(|q| q.box_clone()).collect(),
            required: self.required,
            should: self.should.iter().map(|(q, b)| (q.box_clone(), *b)).collect(),
            filters: self.filters.iter().map(|q| q.box_clone()).collect(),
        }
    }
}

impl std::fmt::Debug for Pruned {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pruned({} main, {} required, {} should, {} filters)", self.main.len(), self.required, self.should.len(), self.filters.len())
    }
}

impl Pruned {
    /// The same query without the pruning.
    fn plain(&self) -> BooleanQuery {
        let main = min_should(self.main.iter().map(|q| q.box_clone()).collect(), self.required);
        let mut clauses = vec![(Occur::Must, Box::new(BoostQuery::new(main, 1.0)) as Box<dyn Query>)];
        clauses.extend(self.should.iter().map(|(q, _)| (Occur::Should, q.box_clone())));
        clauses.extend(self.filters.iter().map(|q| (Occur::Must, Box::new(tantivy::query::ConstScoreQuery::new(q.box_clone(), 0.0)) as Box<dyn Query>)));
        BooleanQuery::new(clauses)
    }
}

/// The highest score of a clause: `boost * (1 + K1) * idf` for each of its terms (the BM25 tf factor is below 1).
fn upper_bound(q: &dyn Query, boost: Score, scoring: EnableScoring<'_>) -> tantivy::Result<Score> {
    let EnableScoring::Enabled { statistics_provider: s, .. } = scoring else { return Ok(Score::INFINITY) };
    let n = s.total_num_docs()?;
    let mut terms = Vec::new();
    q.query_terms(&mut |t, _| terms.push(t.clone()));
    let mut idf = 0f64;
    for t in &terms {
        let df = s.doc_freq(t)?.min(n);
        idf += (1.0 + ((n - df) as f64 + 0.5) / (df as f64 + 0.5)).ln();
    }
    // A margin for the rounding of the f32 scores.
    Ok((boost as f64 * 2.2 * idf * 1.001 + 1e-6) as Score)
}

impl Query for Pruned {
    fn weight(&self, scoring: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        let mut parts = Vec::new();
        for q in &self.main {
            parts.push((q.weight(scoring)?, upper_bound(q.as_ref(), 1.0, scoring)?, true));
        }
        for (q, b) in &self.should {
            parts.push((q.weight(scoring)?, upper_bound(q.as_ref(), *b, scoring)?, false));
        }
        let filters = self.filters.iter().map(|q| q.weight(scoring)).collect::<tantivy::Result<_>>()?;
        Ok(Box::new(PrunedWeight { plain: self.plain().weight(scoring)?, parts, filters, required: self.required }))
    }

    fn query_terms<'a>(&'a self, visitor: &mut dyn FnMut(&'a Term, bool)) {
        for q in self.main.iter().chain(self.should.iter().map(|(q, _)| q)).chain(&self.filters) {
            q.query_terms(visitor);
        }
    }
}

struct PrunedWeight {
    plain: Box<dyn Weight>,
    /// The scorer weight of each clause, its highest score, and whether it is a clause of `main`.
    parts: Vec<(Box<dyn Weight>, Score, bool)>,
    filters: Vec<Box<dyn Weight>>,
    required: usize,
}

impl Weight for PrunedWeight {
    fn scorer(&self, reader: &SegmentReader, boost: Score) -> tantivy::Result<Box<dyn Scorer>> {
        self.plain.scorer(reader, boost)
    }

    fn explain(&self, reader: &SegmentReader, doc: DocId) -> tantivy::Result<Explanation> {
        self.plain.explain(reader, doc)
    }

    /// MaxScore: the clauses with the lowest highest scores whose sum is at most `threshold` cannot make a document
    /// enter alone. The candidates come from the other clauses, or from the `main` clauses that a match must have,
    /// whichever is smaller. The documents come in order, as in a plain scorer.
    fn for_each_pruning(&self, mut threshold: Score, reader: &SegmentReader, callback: &mut dyn FnMut(DocId, Score) -> Score) -> tantivy::Result<()> {
        let mut scorers: Vec<Box<dyn Scorer>> = self.parts.iter().map(|(w, _, _)| w.scorer(reader, 1.0)).collect::<tantivy::Result<_>>()?;
        let mut filters: Vec<Box<dyn Scorer>> = self.filters.iter().map(|w| w.scorer(reader, 1.0)).collect::<tantivy::Result<_>>()?;
        let ub: Vec<Score> = self.parts.iter().map(|p| p.1).collect();
        let mut by_ub: Vec<usize> = (0..ub.len()).collect();
        by_ub.sort_by(|&a, &b| ub[a].total_cmp(&ub[b]));
        // A match has `required` of the `main` clauses: one of the `n - required + 1` smallest ones.
        let mut main: Vec<usize> = (0..ub.len()).filter(|&i| self.parts[i].2).collect();
        main.sort_by_key(|&i| scorers[i].size_hint());
        main.truncate(main.len() + 1 - self.required.min(main.len()));
        let cost = |set: &[usize], scorers: &[Box<dyn Scorer>]| set.iter().map(|&i| scorers[i].size_hint() as u64).sum::<u64>();
        let mut driver: Vec<usize> = Vec::new();
        let mut driver_for = Score::NAN;
        let mut target: DocId = 0;
        loop {
            if driver_for.to_bits() != threshold.to_bits() {
                let (mut sum, mut k) = (0.0, 0);
                while k < by_ub.len() && sum + ub[by_ub[k]] <= threshold {
                    sum += ub[by_ub[k]];
                    k += 1;
                }
                let essential = &by_ub[k..];
                if essential.is_empty() {
                    return Ok(());
                }
                driver = if cost(essential, &scorers) < cost(&main, &scorers) { essential.to_vec() } else { main.clone() };
                driver_for = threshold;
            }
            let mut doc = TERMINATED;
            for &i in &driver {
                if scorers[i].doc() < target {
                    scorers[i].seek(target);
                }
                doc = doc.min(scorers[i].doc());
            }
            if doc == TERMINATED {
                return Ok(());
            }
            target = doc + 1;
            if !filters.iter_mut().all(|f| (if f.doc() < doc { f.seek(doc) } else { f.doc() }) == doc) {
                continue;
            }
            // The score as `plain`: the sum of the `main` clauses, then the sum of the `should` clauses.
            let (mut count, mut main_score, mut should_score) = (0, 0.0, 0.0);
            for (i, s) in scorers.iter_mut().enumerate() {
                if s.doc() < doc {
                    s.seek(doc);
                }
                if s.doc() == doc {
                    if self.parts[i].2 {
                        count += 1;
                        main_score += s.score();
                    } else {
                        should_score += s.score();
                    }
                }
            }
            if count < self.required {
                continue;
            }
            let score = main_score + should_score;
            if score > threshold {
                threshold = callback(doc, score);
            }
        }
    }
}

/// `minimum_should_match: '1<-1 3<-25%'` of `match:main`: all of 1 clause, one less for 2 or 3, 25 % less above.
pub fn pelias_main(n: usize) -> usize {
    match n {
        0 | 1 => n,
        2 | 3 => n - 1,
        _ => n - n / 4,
    }
}

/// One of the queries must match (`multi_match` of type `best_fields` or `cross_fields`, simplified).
pub fn any(queries: Vec<Box<dyn Query>>) -> Option<Box<dyn Query>> {
    if queries.is_empty() {
        return None;
    }
    Some(Box::new(BooleanQuery::new(queries.into_iter().map(|q| (Occur::Should, q)).collect())))
}

/// The raw `values` of `field`, one must match (`terms`).
pub fn terms(schema: &Schema, field: &str, values: &[String]) -> Option<Box<dyn Query>> {
    any(values.iter().filter_map(|v| Some(Box::new(TermQuery::new(term(schema, field, v)?, IndexRecordOption::Basic)) as Box<dyn Query>)).collect())
}

/// The Places with one of the `values` in `category`. `amenity:*` is each category that starts with `amenity:` (D157).
pub fn categories(schema: &Schema, values: &[String]) -> Box<dyn Query> {
    let one = |v: &String| -> Option<Box<dyn Query>> {
        let Some(key) = v.strip_suffix(":*") else { return terms(schema, "category", std::slice::from_ref(v)) };
        // `;` is the character after `:`.
        let (from, to) = (term(schema, "category", &format!("{key}:"))?, term(schema, "category", &format!("{key};"))?);
        Some(Box::new(InvertedIndexRangeQuery::new(Bound::Included(from), Bound::Excluded(to))))
    };
    any(values.iter().filter_map(one).collect()).unwrap_or_else(|| Box::new(EmptyQuery))
}

/// True if a term of the field starts with `prefix`.
pub fn has_prefix(searcher: &tantivy::Searcher, schema: &Schema, field: &str, prefix: &str) -> bool {
    let Ok(field) = schema.get_field(field) else { return false };
    searcher.segment_readers().iter().any(|segment| {
        let found = segment
            .inverted_index(field)
            .and_then(|i| Ok(i.terms().range().ge(prefix).into_stream()?.next().is_some_and(|(term, _)| term.starts_with(prefix.as_bytes()))));
        found.unwrap_or(false)
    })
}

/// The geographic filters and the score functions of a query.
#[derive(Debug, Clone, Default)]
pub struct Geo {
    /// `min_lat`, `min_lon`, `max_lat`, `max_lon`.
    pub rect: Option<[f64; 4]>,
    /// `lat`, `lon`, radius in km.
    pub circle: Option<(f64, f64, f64)>,
    /// `focus.point`: `lat`, `lon`, weight of the `exp` decay (scale 50 km, decay 0.5).
    pub focus: Option<(f64, f64, f32)>,
    /// Weight of `population` (`log1p`, max boost 20). `popularity` has weight 1.
    pub population_weight: f32,
    /// `focus_point_distance_filter`: the maximum distance in km of an `address` or a `street` from the focus point.
    pub near_focus_km: Option<f64>,
    /// How the functions join the text score.
    pub combine: Combine,
}

/// The `function_score` of the Pelias query.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Combine {
    /// One `should` clause per function, with `boost_mode: replace`: the sum (`search_pelias_parser`, autocomplete).
    #[default]
    Sum,
    /// `FallbackQuery` and `AddressesUsingIdsQuery`: only the focus function, `boost_mode: multiply`.
    FocusProduct,
    /// `StructuredFallbackQuery`: the focus, popularity and population functions, `score_mode: avg` by weight,
    /// `boost_mode: multiply`, `max_boost: 20`.
    AvgProduct,
}

/// Distance in km on a sphere, as Elasticsearch `arc`.
pub fn km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let a = ((p2 - p1) / 2.0).sin().powi(2) + p1.cos() * p2.cos() * ((lon2 - lon1).to_radians() / 2.0).sin().powi(2);
    2.0 * 6_371.0088 * a.sqrt().asin()
}

/// Reads that wait for the Object store, at the same time and before their use. It ignores an error, also the panic of a read that
/// fails (`touch::ReadFailed`): the caller reads the same bytes again and gets the error.
pub(crate) fn ahead<T: Sync>(jobs: &[T], read: impl Fn(&T) + Sync) {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let deadline = touch::deadline();
    std::thread::scope(|scope| {
        for _ in 0..jobs.len().min(16) {
            scope.spawn(|| {
                touch::set_deadline(deadline);
                while let Some(job) = jobs.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read(job)));
                }
            });
        }
    });
}

/// Reads the postings of all the terms at the same time. The scorers open them one after the other, and each one can wait
/// for the Object store.
fn prefetch(searcher: &Searcher, query: &dyn Query) {
    let mut terms: HashMap<&Term, bool> = HashMap::new();
    query.query_terms(&mut |t, positions| *terms.entry(t).or_default() |= positions);
    let jobs: Vec<_> = searcher.segment_readers().iter().flat_map(|s| terms.iter().map(move |(t, p)| (s, *t, *p))).collect();
    ahead(&jobs, |(segment, term, positions)| {
        let option = if *positions { IndexRecordOption::WithFreqsAndPositions } else { IndexRecordOption::WithFreqs };
        _ = segment.inverted_index(term.field()).and_then(|i| Ok(i.read_postings(term, option)?));
    });
}

/// The top `size` documents of `query` with the Pelias score: the BM25 score of the clauses, plus the
/// `focus`, `popularity` and `population` functions (each a `should` clause with `boost_mode: replace`).
/// A document out of `rect` or `circle` gets `-inf` and the caller drops it.
/// `stats` gives the BM25 statistics, as `Global` for all the Partitions.
/// `floor`: a document enters only with a final score that is not below the `size`-th score of the Partitions together.
pub fn top(
    searcher: &Searcher,
    query: &dyn Query,
    geo: &Geo,
    size: usize,
    stats: &dyn Bm25StatisticsProvider,
    floor: &Floor,
) -> tantivy::Result<Vec<(f32, DocAddress)>> {
    // The order of `TopDocs`: the best score first, then the lowest document. A document only enters with a score
    // above the current `size`-th one, and its text score must reach the bound of `max_score` for that.
    // D135: with a circle, only the Places in its cells. Without this, "paris" around a small town read the position of each
    // "Paris" of the world: 5 GB of the disk.
    let near;
    let query = match crate::reverse::in_cells(searcher, geo.circle)? {
        None => query,
        Some(None) => return Ok(Vec::new()),
        Some(Some(cells)) => {
            near = BooleanQuery::new(vec![(Occur::Must, query.box_clone()), (Occur::Must, Box::new(tantivy::query::ConstScoreQuery::new(cells, 0.0)))]);
            &near as &dyn Query
        }
    };
    prefetch(searcher, query);
    let weight = query.weight(EnableScoring::enabled_from_statistics_provider(stats, searcher))?;
    let (mut found, mut best): (Vec<(f32, DocAddress)>, std::collections::BinaryHeap<std::cmp::Reverse<Ordered>>) = Default::default();
    for (ord, segment) in searcher.segment_readers().iter().enumerate() {
        let (tweak, max_score) = tweaker(segment, geo);
        // The lowest text score that can still give a final score above `kth`, less a margin for the rounding.
        let threshold = |kth: Option<f32>| {
            kth.map_or(f32::NEG_INFINITY, |k| {
                let t = min_text_score(&max_score, k);
                t - 1e-3 * t.abs().max(1.0)
            })
        };
        // The score to pass: the `size`-th one, else the floor.
        let kth = |best: &std::collections::BinaryHeap<std::cmp::Reverse<Ordered>>| {
            let own = if best.len() == size { best.peek().map(|r| r.0.0) } else { None };
            own.into_iter().chain(floor.get()).reduce(f32::max)
        };
        let start = threshold(kth(&best));
        weight.for_each_pruning(start, segment, &mut |doc, score| {
            let f = tweak(doc, score);
            if f.is_finite() && floor.get().is_none_or(|m| f >= m) && (best.len() < size || best.peek().is_some_and(|r| f > r.0.0)) {
                found.push((f, DocAddress::new(ord as u32, doc)));
                best.push(std::cmp::Reverse(Ordered(f)));
                if best.len() > size {
                    best.pop();
                }
                floor.add(f);
            }
            threshold(kth(&best))
        })?;
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    found.truncate(size);
    Ok(found)
}

/// The `size` best scores that the threads of one search found in all the Partitions (D119). A thread then does not read the
/// blocks that cannot have a better score.
pub struct Floor {
    size: usize,
    best: Mutex<std::collections::BinaryHeap<std::cmp::Reverse<Ordered>>>,
    /// The bits of the `size`-th score, `-inf` before `size` scores.
    score: std::sync::atomic::AtomicU32,
}

impl Floor {
    pub fn new(size: usize) -> Self {
        Floor { size, best: Default::default(), score: f32::NEG_INFINITY.to_bits().into() }
    }

    fn get(&self) -> Option<f32> {
        Some(f32::from_bits(self.score.load(std::sync::atomic::Ordering::Relaxed))).filter(|s| s.is_finite())
    }

    fn add(&self, score: f32) {
        let mut best = self.best.lock().unwrap_or_else(|e| e.into_inner());
        best.push(std::cmp::Reverse(Ordered(score)));
        if best.len() > self.size {
            best.pop();
        }
        if best.len() == self.size
            && let Some(last) = best.peek()
        {
            self.score.store(last.0.0.to_bits(), std::sync::atomic::Ordering::Relaxed);
        }
    }
}

#[derive(PartialEq)]
struct Ordered(f32);

impl Eq for Ordered {}

impl PartialOrd for Ordered {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Ordered {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

/// The highest final score of a document with the text score `s`: the functions at their highest value in the
/// segment (the largest popularity and population, a distance of 0).
struct MaxScore {
    combine: Combine,
    add: f32,
    times: f32,
}

/// The lowest text score whose final score can be above `kth`.
fn min_text_score(m: &MaxScore, kth: f32) -> f32 {
    match m.combine {
        Combine::Sum => kth - m.add,
        Combine::FocusProduct | Combine::AvgProduct if m.times > 0.0 => kth / m.times,
        _ => f32::NEG_INFINITY,
    }
}

type U64s = Option<std::sync::Arc<dyn tantivy::columnar::ColumnValues<u64>>>;
type F64s = Option<std::sync::Arc<dyn tantivy::columnar::ColumnValues<f64>>>;

/// The fast field columns of `tweaker` in one segment. To open them takes about 0.6 ms a segment (the column
/// directory and the `layer` dictionary), so they open one time per segment.
struct Columns {
    pop: U64s,
    popu: U64s,
    lat: F64s,
    lon: F64s,
    /// The `layer` column and the term ords of `address` and `street` in it.
    layers: Option<(tantivy::columnar::Column<u64>, Vec<u64>)>,
}

static COLUMNS: std::sync::LazyLock<std::sync::RwLock<std::collections::HashMap<tantivy::index::SegmentId, std::sync::Arc<Columns>>>> =
    std::sync::LazyLock::new(Default::default);

/// Closes the columns of an Index that is no more in service. Else its files stay on the disk after each Swap.
pub fn close_columns(searcher: &tantivy::Searcher) {
    let mut open = COLUMNS.write().unwrap();
    for s in searcher.segment_readers() {
        open.remove(&s.segment_id());
    }
}

fn columns(segment: &SegmentReader) -> std::sync::Arc<Columns> {
    if let Some(c) = COLUMNS.read().unwrap().get(&segment.segment_id()) {
        return c.clone();
    }
    let ff = segment.fast_fields();
    let col = |n: &str| ff.u64(n).ok().map(|c| c.first_or_default_col(0));
    let c = std::sync::Arc::new(Columns {
        pop: col("popularity"),
        popu: col("population"),
        lat: ff.f64("lat").ok().map(|c| c.first_or_default_col(0.0)),
        lon: ff.f64("lon").ok().map(|c| c.first_or_default_col(0.0)),
        layers: ff.str("layer").ok().flatten().map(|c| {
            let ords: Vec<u64> = ["address", "street"].iter().filter_map(|l| c.dictionary().term_ord(l).ok().flatten()).collect();
            (c.into_parts().1, ords)
        }),
    });
    // After a read that failed, the next request opens the columns again.
    if c.pop.is_some() && c.popu.is_some() && c.lat.is_some() && c.lon.is_some() && c.layers.is_some() {
        COLUMNS.write().unwrap().insert(segment.segment_id(), c.clone());
    }
    c
}

/// The final score of a document of `segment` from its text score, and its highest value.
fn tweaker(segment: &SegmentReader, g: &Geo) -> (impl Fn(DocId, Score) -> Score, MaxScore) {
    let c = columns(segment);
    let max_log1p = |c: &U64s| ((1 + c.as_ref().map_or(0, |c| c.max_value()).max(1)) as f32).log10();
    let (l1, l2) = (max_log1p(&c.pop), max_log1p(&c.popu));
    let w = g.focus.map_or(0.0, |f| f.2);
    let max_score = match g.combine {
        Combine::Sum => MaxScore { combine: Combine::Sum, add: l1.min(20.0) + (g.population_weight * l2).min(20.0) + w, times: 1.0 },
        Combine::FocusProduct => MaxScore { combine: Combine::FocusProduct, add: 0.0, times: if g.focus.is_some() { w } else { 1.0 } },
        Combine::AvgProduct => {
            MaxScore { combine: Combine::AvgProduct, add: 0.0, times: ((l1 + g.population_weight * l2 + w) / (1.0 + g.population_weight + w)).min(20.0) }
        }
    };
    let g = g.clone();
    let tweak = move |doc: tantivy::DocId, score: tantivy::Score| {
        // The two largest columns: only a query with a position reads them.
        let place = || (c.lat.as_ref().map_or(0.0, |c| c.get_val(doc)), c.lon.as_ref().map_or(0.0, |c| c.get_val(doc)));
        if let Some([s, w, n, e]) = g.rect
            && let (y, x) = place()
            && !(y >= s && y <= n && x >= w && x <= e)
        {
            return f32::NEG_INFINITY;
        }
        if let Some((cy, cx, r)) = g.circle
            && let (y, x) = place()
            && km(cy, cx, y, x) > r
        {
            return f32::NEG_INFINITY;
        }
        if let (Some((fy, fx, _)), Some(max), Some((column, ords))) = (g.focus, g.near_focus_km, &c.layers)
            && column.first(doc).is_some_and(|o| ords.contains(&o))
            && let (y, x) = place()
            && km(fy, fx, y, x) > max
        {
            return f32::NEG_INFINITY;
        }
        // `field_value_factor` with `missing: 1`: the Index keeps 0 for an absent value.
        let log1p = |c: &U64s| ((1 + c.as_ref().map_or(0, |c| c.get_val(doc)).max(1)) as f32).log10();
        let decay = g.focus.map(|(fy, fx, w)| {
            let (y, x) = place();
            (w, 0.5f32.powf((km(fy, fx, y, x) / 50.0) as f32))
        });
        match g.combine {
            Combine::Sum => {
                let mut s = score + log1p(&c.pop).min(20.0) + (g.population_weight * log1p(&c.popu)).min(20.0);
                if let Some((w, d)) = decay {
                    s += w * d;
                }
                s
            }
            Combine::FocusProduct => score * decay.map_or(1.0, |(w, d)| w * d),
            Combine::AvgProduct => {
                let (mut sum, mut weights) = (log1p(&c.pop) + g.population_weight * log1p(&c.popu), 1.0 + g.population_weight);
                if let Some((w, d)) = decay {
                    sum += w * d;
                    weights += w;
                }
                score * (sum / weights).min(20.0)
            }
        }
    };
    (tweak, max_score)
}

/// The BM25 statistics of all the Partitions together, as one Elasticsearch index with `dfs_query_then_fetch`.
/// The Partitions have the same schema, so a `Field` and a `Term` mean the same thing in each.
/// shortcut: tantivy divides by all the documents, Elasticsearch by the documents with the field; a field that
/// only some documents have (`address_street`) gets other idf and average length, measure before a fix.
/// Each value is read one time from all the Partitions: the weight of each of the N Partitions asks for it, and N * N
/// reads take 40 s for the world.
pub struct Global<'a> {
    searchers: &'a [Searcher],
    docs: OnceLock<u64>,
    tokens: Mutex<HashMap<Field, Arc<OnceLock<u64>>>>,
    terms: Mutex<HashMap<Term, Arc<OnceLock<u64>>>>,
}

impl<'a> Global<'a> {
    pub fn new(searchers: &'a [Searcher]) -> Self {
        Global { searchers, docs: OnceLock::new(), tokens: Default::default(), terms: Default::default() }
    }

    /// The document frequency of a term that the caller read from all the Partitions.
    pub fn set(&self, term: Term, count: u64) {
        _ = self.terms.lock().unwrap_or_else(|e| e.into_inner()).entry(term).or_default().set(count);
    }

    fn sum(&self, one: &OnceLock<u64>, read: impl Fn(&Searcher) -> tantivy::Result<u64>) -> tantivy::Result<u64> {
        if let Some(n) = one.get() {
            return Ok(*n);
        }
        let n = self.searchers.iter().map(read).sum::<tantivy::Result<u64>>()?;
        Ok(*one.get_or_init(|| n))
    }
}

impl Bm25StatisticsProvider for Global<'_> {
    fn total_num_tokens(&self, field: Field) -> tantivy::Result<u64> {
        let one = self.tokens.lock().unwrap_or_else(|e| e.into_inner()).entry(field).or_default().clone();
        self.sum(&one, |s| s.total_num_tokens(field))
    }

    fn total_num_docs(&self) -> tantivy::Result<u64> {
        self.sum(&self.docs, |s| Bm25StatisticsProvider::total_num_docs(s))
    }

    fn doc_freq(&self, term: &Term) -> tantivy::Result<u64> {
        let one = self.terms.lock().unwrap_or_else(|e| e.into_inner()).entry(term.clone()).or_default().clone();
        self.sum(&one, |s| s.doc_freq(term))
    }
}

/// The Lucene `BlendedTermQuery` of Elasticsearch `cross_fields` (`blend`): the `terms` of one position, in all the
/// fields, share one document frequency, the highest one, at most the smallest token count of the fields where a term
/// is. `query` scores with it.
/// shortcut: no `+1` tie bias between the terms of lower frequencies; add it if a tie orders two results wrongly.
#[derive(Debug)]
pub struct Blended {
    pub query: Box<dyn Query>,
    pub terms: Vec<Term>,
}

impl Clone for Blended {
    fn clone(&self) -> Self {
        Blended { query: self.query.box_clone(), terms: self.terms.clone() }
    }
}

impl Query for Blended {
    fn weight(&self, scoring: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        let EnableScoring::Enabled { searcher, statistics_provider } = scoring else {
            return self.query.weight(scoring);
        };
        let (mut max, mut min_tokens) = (0, u64::MAX);
        for t in &self.terms {
            let df = statistics_provider.doc_freq(t)?;
            if df > 0 {
                max = max.max(df);
                min_tokens = min_tokens.min(statistics_provider.total_num_tokens(t.field())?);
            }
        }
        let df = max.min(min_tokens).min(statistics_provider.total_num_docs()?);
        let stats = BlendedStats { inner: statistics_provider, terms: &self.terms, df };
        self.query.weight(EnableScoring::enabled_from_statistics_provider(&stats, searcher))
    }

    fn query_terms<'a>(&'a self, visitor: &mut dyn FnMut(&'a Term, bool)) {
        self.query.query_terms(visitor);
    }
}

struct BlendedStats<'a> {
    inner: &'a dyn Bm25StatisticsProvider,
    terms: &'a [Term],
    df: u64,
}

impl Bm25StatisticsProvider for BlendedStats<'_> {
    fn total_num_tokens(&self, field: Field) -> tantivy::Result<u64> {
        self.inner.total_num_tokens(field)
    }

    fn total_num_docs(&self) -> tantivy::Result<u64> {
        self.inner.total_num_docs()
    }

    fn doc_freq(&self, term: &Term) -> tantivy::Result<u64> {
        let df = self.inner.doc_freq(term)?;
        Ok(if df > 0 && self.terms.contains(term) { self.df } else { df })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn min_should_as_boolean_query() {
        use tantivy::collector::TopDocs;
        use tantivy::schema::TEXT;
        let mut b = Schema::builder();
        let f = b.add_text_field("t", TEXT);
        let index = tantivy::Index::create_in_ram(b.build());
        let mut w: tantivy::IndexWriter = index.writer(15_000_000).unwrap();
        for d in ["a b c", "a b", "a c", "b c d", "a", "d", "a b c d", "c c d", "b d"] {
            w.add_document(tantivy::doc!(f => d)).unwrap();
        }
        w.commit().unwrap();
        let searcher = index.reader().unwrap().searcher();
        let clause = |t: &str| Box::new(TermQuery::new(Term::from_field_text(f, t), IndexRecordOption::WithFreqs)) as Box<dyn Query>;
        let words = ["a", "b", "c", "d"];
        for required in 1..=4 {
            let ours = MinShould {
                clauses: words.iter().map(|t| clause(t)).collect(),
                terms: words.iter().map(|t| vec![Term::from_field_text(f, t)]).collect(),
                required,
            };
            let theirs = BooleanQuery::with_minimum_required_clauses(words.iter().map(|t| (Occur::Should, clause(t))).collect(), required);
            let top = |q: &dyn Query| searcher.search(q, &TopDocs::with_limit(20).order_by_score()).unwrap();
            let (a, b) = (top(&ours), top(&theirs));
            assert_eq!(a.len(), b.len(), "required {required}");
            // `count` turns the score off.
            assert_eq!(ours.count(&searcher).unwrap(), theirs.count(&searcher).unwrap(), "required {required}");
            for (x, y) in a.iter().zip(&b) {
                assert!((x.0 - y.0).abs() < 1e-5, "required {required}: {a:?} != {b:?}");
            }
        }
    }

    /// `TopDocs` collects with `for_each_pruning`: the pruned query gives the documents and scores of the plain one.
    #[test]
    fn pruned_as_plain() {
        use tantivy::collector::TopDocs;
        use tantivy::schema::TEXT;
        let mut b = Schema::builder();
        let (f, g) = (b.add_text_field("t", TEXT), b.add_text_field("u", TEXT));
        let index = tantivy::Index::create_in_ram(b.build());
        let mut w: tantivy::IndexWriter = index.writer(15_000_000).unwrap();
        let words = ["a", "b", "c", "d", "e"];
        // A frequent word, rare words and repetitions, in a fixed pseudo-random order.
        let mut r = 7u64;
        for _ in 0..3000 {
            let mut doc = vec!["a"];
            for _ in 0..4 {
                r = r.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let x = (r >> 33) % 100;
                doc.push(if x < 40 {
                    "b"
                } else if x < 55 {
                    "c"
                } else if x < 58 {
                    "d"
                } else if x < 59 {
                    "e"
                } else {
                    "z"
                });
            }
            let other = if r % 3 == 0 { "y" } else { "x" };
            w.add_document(tantivy::doc!(f => doc.join(" "), g => format!("{other} {}", doc[2]))).unwrap();
        }
        w.commit().unwrap();
        let searcher = index.reader().unwrap().searcher();
        let t = |field, s: &str| Box::new(TermQuery::new(Term::from_field_text(field, s), IndexRecordOption::WithFreqs)) as Box<dyn Query>;
        for required in 1..=3 {
            for k in [1, 5, 20, 200] {
                let main = || words[..4].iter().map(|x| t(f, x)).collect::<Vec<_>>();
                let should = || {
                    vec![(Box::new(BoostQuery::new(t(g, "e"), 5.0)) as Box<dyn Query>, 5.0), (Box::new(BoostQuery::new(t(g, "b"), 2.0)) as Box<dyn Query>, 2.0)]
                };
                let q = Pruned { main: main(), required, should: should(), filters: vec![t(g, "x")] };
                let (a, b) = (
                    searcher.search(&q, &TopDocs::with_limit(k).order_by_score()).unwrap(),
                    searcher.search(&q.plain(), &TopDocs::with_limit(k).order_by_score()).unwrap(),
                );
                assert_eq!(a.len(), b.len(), "required {required}, k {k}");
                for (x, y) in a.iter().zip(&b) {
                    assert!(x.1 == y.1 && (x.0 - y.0).abs() < 1e-5, "required {required}, k {k}: {a:?} != {b:?}");
                }
            }
        }
    }

    /// The Partitions of a search share their best scores: the first documents are those of a search with no floor.
    #[test]
    fn a_shared_floor_keeps_the_best_documents() {
        use tantivy::schema::{FAST, TEXT};
        let mut b = Schema::builder();
        let (f, pop) = (b.add_text_field("t", TEXT), b.add_u64_field("popularity", FAST));
        let schema = b.build();
        let mut r = 7u64;
        let mut random = |n: u64| {
            r = r.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (r >> 33) % n
        };
        let searchers: Vec<Searcher> = (0..4)
            .map(|_| {
                let index = tantivy::Index::create_in_ram(schema.clone());
                let mut w: tantivy::IndexWriter = index.writer_with_num_threads(1, 15_000_000).unwrap();
                for _ in 0..2000 {
                    let text = format!("a {}", "b ".repeat(random(4) as usize) + &"z ".repeat(random(9) as usize));
                    w.add_document(tantivy::doc!(f => text, pop => random(1000))).unwrap();
                }
                w.commit().unwrap();
                index.reader().unwrap().searcher()
            })
            .collect();
        let q = TermQuery::new(Term::from_field_text(f, "b"), IndexRecordOption::WithFreqs);
        let stats = Global::new(&searchers);
        for size in [1, 10, 50] {
            let all = |shared: bool| {
                let floor = Floor::new(size);
                let one = |s: &Searcher| {
                    let own = Floor::new(size);
                    top(s, &q, &Geo::default(), size, &stats, if shared { &floor } else { &own }).unwrap()
                };
                let tops: Vec<_> = std::thread::scope(|scope| {
                    searchers.iter().map(|s| scope.spawn(|| one(s))).collect::<Vec<_>>().into_iter().map(|t| t.join().unwrap()).collect()
                });
                let mut found: Vec<_> = tops.into_iter().enumerate().flat_map(|(i, t)| t.into_iter().map(move |(s, a)| (s, i, a))).collect();
                found.sort_by(|a, b| b.0.total_cmp(&a.0));
                found.truncate(size);
                found
            };
            assert_eq!(all(true), all(false), "size {size}");
        }
    }

    #[test]
    fn distance_and_phrase() {
        assert!((km(50.8466, 4.3528, 51.2194, 4.4025) - 41.6).abs() < 0.5); // Brussels - Antwerp
        let schema = crate::schema(&["default"]);
        assert!(phrase(&schema, "phrase_default", Analyzer::Query, "Grand Place", 3, 1.0).is_some());
        assert!(phrase(&schema, "nope", Analyzer::Query, "Grand Place", 3, 1.0).is_none());
        assert!(match_all(&schema, "phrase_default", Analyzer::Query, " ", 1.0).is_none());
        // "ka" and its synonyms at one position: one clause, so one required match.
        assert!(tokens(Analyzer::Admin, "ka").len() > 1);
        let q = match_min(&schema, "phrase_default", Analyzer::Admin, "ka", |n| n, 1.0).unwrap();
        assert!(format!("{q:?}").contains("minimum_number_should_match: 1"), "{q:?}");
    }
}

#[cfg(test)]
mod single_position {
    use super::*;

    #[test]
    fn synonyms_at_one_position_give_no_phrase_panic() {
        let schema = crate::schema(&["default"]);
        // "dr" gives "doktor" and "dr" at position 0 with the Admin synonyms.
        assert!(tokens(Analyzer::Admin, "dr").len() > 1);
        assert!(phrase(&schema, "parent_locality", Analyzer::Admin, "dr", 0, 1.0).is_some());
    }
}
