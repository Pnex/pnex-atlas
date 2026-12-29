//! Port of `solver/`: the solvers, filters and penalties that `parser/AddressParser.js` registers.

pub mod sort;

use crate::classification::Class;
use crate::tokenization::{ClsId, EMPTY, SpanId, Tokenizer};

/// `SolutionPair`: a span and one of its classifications.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pair {
    pub span: SpanId,
    pub cls: ClsId,
}

#[derive(Debug, Clone, Default)]
pub struct Solution {
    pub pair: Vec<Pair>,
    pub score: f64,
    pub penalty: f64,
}

impl Solution {
    fn new(pair: Vec<Pair>) -> Solution {
        Solution { pair, ..Default::default() }
    }

    /// `copy()`: the score and the penalty go back to 0.
    fn copy(&self) -> Solution {
        Solution::new(self.pair.clone())
    }

    /// True if each pair of `other` has a pair of `self` with the same class that covers it.
    fn covers_same_classification(&self, tok: &Tokenizer, other: &Solution) -> bool {
        other.pair.iter().all(|p| self.pair.iter().any(|pp| class(tok, pp) == class(tok, p) && tok.spans[pp.span].covers(&tok.spans[p.span])))
    }

    pub fn compute_score(&mut self, tok: &Tokenizer) {
        let (mut coverage, mut confidence) = (0.0, 0.0);
        for p in &self.pair {
            let span = &tok.spans[p.span];
            // the children do not count the delimiters such as spaces
            let range =
                if span.child.is_empty() { span.end - span.start } else { span.child.iter().map(|&c| tok.spans[c].end - tok.spans[c].start).sum() } as f64;
            coverage += range;
            confidence += tok.cls[p.cls].confidence * range;
        }
        self.score = (confidence / coverage) * (coverage / tok.coverage as f64) * (1.0 - self.penalty);
    }
}

fn class(tok: &Tokenizer, p: &Pair) -> Class {
    tok.cls[p.cls].class
}

fn pairs_of(tok: &Tokenizer, s: &Solution, c: Class) -> Vec<Pair> {
    s.pair.iter().copied().filter(|p| class(tok, p) == c).collect()
}

/// `HashMapSolver.generateHashMap`: the pairs of each label, in order of first appearance.
fn generate_hash_map(tok: &Tokenizer, include_private: bool, include_empty: bool) -> Vec<(Class, Vec<Pair>)> {
    const MAX_PAIRS_PER_LABEL: usize = 8;
    let mut map: Vec<(Class, Vec<Pair>)> = vec![];
    for &sec in &tok.section {
        // multi-word phrases, then single-word spans
        for &span in tok.spans[sec].phrase.iter().chain(&tok.spans[sec].child) {
            for &cls in &tok.spans[span].cls {
                let c = tok.cls[cls].class;
                if !include_private && !c.public() {
                    continue;
                }
                let pos = match map.iter().position(|(k, _)| *k == c) {
                    Some(pos) => pos,
                    None => {
                        let empty = if include_empty { vec![Pair { span: EMPTY, cls }] } else { vec![] };
                        map.push((c, empty));
                        map.len() - 1
                    }
                };
                if map[pos].1.len() < MAX_PAIRS_PER_LABEL {
                    map[pos].1.push(Pair { span, cls });
                }
            }
        }
    }
    map
}

/// `ExclusiveCartesianSolver`: all the combinations of non-overlapping pairs, one pair (or none) per label.
pub fn exclusive_cartesian(tok: &mut Tokenizer) {
    const MAX_RECURSION: usize = 10;
    const MAX_SOLUTIONS: usize = 50000;
    let mut args: Vec<Vec<Pair>> = generate_hash_map(tok, false, true).into_iter().map(|(_, v)| v).collect();
    args.reverse();
    if args.is_empty() {
        return;
    }
    fn helper(tok: &Tokenizer, args: &[Vec<Pair>], path: &mut Vec<Pair>, i: usize, r: &mut Vec<Vec<Pair>>) {
        for &p in &args[i] {
            // JS goes on after MAX_SOLUTIONS, but adds nothing more
            if r.len() >= MAX_SOLUTIONS {
                return;
            }
            let pushed = !tok.spans[p.span].body.is_empty();
            if pushed {
                path.push(p);
            }
            if i == args.len() - 1 {
                if !path.is_empty() {
                    r.push(path.clone());
                }
            } else if i < MAX_RECURSION {
                helper(tok, args, path, i + 1, r);
            }
            if pushed {
                path.pop();
            }
        }
    }
    let mut r = vec![];
    helper(tok, &args, &mut vec![], 0, &mut r);
    r.reverse();
    // no pair may intersect another pair
    r.retain(|s| !s.iter().enumerate().any(|(i, p1)| s[i + 1..].iter().any(|p2| tok.spans[p1.span].intersects(&tok.spans[p2.span]))));
    tok.solution.extend(r.into_iter().map(Solution::new));
}

/// `LeadingAreaDeclassifier`: admin areas must come after the less granular components.
pub fn leading_area_declassifier(tok: &mut Tokenizer) {
    let is_admin = |c: Class| matches!(c, Class::Locality | Class::Region | Class::Country);
    let mut solution = std::mem::take(&mut tok.solution);
    for s in &mut solution {
        let last = s.pair.iter().rfind(|p| !is_admin(class(tok, p)) && class(tok, p) != Class::Postcode).map_or(0, |p| tok.spans[p.span].end);
        s.pair.retain(|p| !(is_admin(class(tok, p)) && tok.spans[p.span].end < last));
    }
    // the scores are the ones before the change, as in JS
    sort::sort_by(&mut solution, |a, b| b.score - a.score);
    for s in &mut solution {
        s.pair.sort_by_key(|p| tok.spans[p.span].start);
    }
    tok.solution = solution;
}

/// `MultiStreetSolver`: add the intersection solutions (with two street pairs).
pub fn multi_street(tok: &mut Tokenizer) {
    const MORE_GRANULAR_THAN_STREET: [Class; 4] = [Class::HouseNumber, Class::Unit, Class::UnitType, Class::Venue];
    let map = generate_hash_map(tok, true, false);
    let get = |c: Class| map.iter().find(|(k, _)| *k == c).map_or(&[][..], |(_, v)| v.as_slice());
    let (multi, street) = (get(Class::MultiStreet), get(Class::Street));
    if multi.is_empty() || street.len() < 2 {
        return;
    }
    // only one multistreet parse, for simplicity
    let multi = &tok.spans[multi[0].span];
    let streets: Vec<Pair> = street.iter().copied().filter(|s| tok.spans[s.span].intersects(multi)).collect();
    if streets.len() < 2 {
        return;
    }

    let mut candidates: Vec<Solution> = vec![];
    let mut keys: Vec<String> = vec![];
    for solution in &tok.solution {
        let has = |p: &Pair| class(tok, p) == Class::Street && tok.spans[p.span].intersects(multi);
        if !solution.pair.iter().any(has) {
            continue;
        }
        // remove the pairs before the street, and the pairs more granular than a street
        let street = solution.pair.iter().find(|p| class(tok, p) == Class::Street).unwrap();
        let start = tok.spans[street.span].start;
        let mut truncated = solution.copy();
        truncated.pair.retain(|p| tok.spans[p.span].start >= start && !MORE_GRANULAR_THAN_STREET.contains(&class(tok, p)));
        // _.uniqBy on a content hash
        let key = truncated.pair.iter().map(|p| format!("{}:{}", class(tok, p).label(), tok.spans[p.span].norm)).collect::<Vec<_>>().join("_");
        if !keys.contains(&key) {
            keys.push(key);
            candidates.push(truncated);
        }
    }

    for truncated in &candidates {
        for street in &streets {
            if truncated.pair.iter().all(|p| !tok.spans[p.span].intersects(&tok.spans[street.span])) {
                let mut intersection = truncated.copy();
                intersection.pair.push(*street);
                tok.solution.push(intersection);
            }
        }
    }
}

/// `SubsetFilter`: remove the solutions that are a subset of another solution.
pub fn subset_filter(tok: &mut Tokenizer) {
    let mut solution = std::mem::take(&mut tok.solution);
    let mut i = 0;
    while i < solution.len() {
        let si = &solution[i];
        // a solution with a higher score after `si` is also removed (if the list is not sorted)
        let keep: Vec<bool> = solution.iter().enumerate().map(|(j, s)| j <= i || !(si.score < s.score || si.covers_same_classification(tok, s))).collect();
        let mut k = keep.into_iter();
        solution.retain(|_| k.next().unwrap());
        i += 1;
    }
    tok.solution = solution;
}

/// `InvalidSolutionFilter`: remove the solutions that have exactly one of these sets of classes.
pub fn invalid_solution_filter(tok: &mut Tokenizer) {
    use Class::*;
    const PATTERNS: [&[Class]; 13] = [
        &[HouseNumber, Locality],
        &[HouseNumber, Locality, Region],
        &[HouseNumber, Locality, Country],
        &[HouseNumber, Locality, Region, Country],
        &[HouseNumber, Region],
        &[HouseNumber, Region, Country],
        &[HouseNumber, Country],
        &[HouseNumber, Postcode],
        &[HouseNumber, Postcode, Locality],
        &[HouseNumber, Postcode, Region],
        &[HouseNumber, Postcode, Country],
        &[Venue, HouseNumber],
        &[Venue, Postcode],
    ];
    let sorted = |v: &mut Vec<&'static str>| v.sort();
    let patterns: Vec<Vec<&str>> = PATTERNS
        .iter()
        .map(|p| {
            let mut v: Vec<&str> = p.iter().map(|c| c.name()).collect();
            sorted(&mut v);
            v
        })
        .collect();
    let solution = std::mem::take(&mut tok.solution);
    tok.solution = solution
        .into_iter()
        .filter(|s| {
            let mut names: Vec<&str> = s.pair.iter().map(|p| class(tok, p).name()).collect();
            sorted(&mut names);
            !patterns.contains(&names)
        })
        .collect();
}

/// `MustNotFollowFilter` (`follow`) and `MustNotPreceedFilter` (`!follow`): remove the `object`
/// pairs of a solution when a `subject` pair comes before (follow) or after (preceed) them.
pub fn must_not(tok: &mut Tokenizer, follow: bool, object: Class, subject: Class) {
    let mut solution = std::mem::take(&mut tok.solution);
    solution.retain_mut(|s| {
        let objects = pairs_of(tok, s, object);
        let subjects = pairs_of(tok, s, subject);
        if let (Some(o), false) = (objects.first(), subjects.is_empty()) {
            let o_end = tok.spans[o.span].end;
            let hit = subjects.iter().any(|p| {
                let start = tok.spans[p.span].start;
                if follow { start < o_end } else { start > o_end }
            });
            if hit {
                s.pair.retain(|p| class(tok, p) != object);
                return !s.pair.is_empty();
            }
        }
        true
    });
    tok.solution = solution;
}

/// `HouseNumberPositionPenalty`: a penalty when the housenumber is on the wrong side of the street
/// for the language of the street.
pub fn house_number_position_penalty(tok: &mut Tokenizer) {
    const BASE_PENALTY: f64 = 0.05;
    let number_last = |lang: &str| match lang {
        "de" | "sl" | "pl" | "bs" | "hr" | "nl" | "cs" | "da" | "fi" | "el" | "is" | "it" | "nb" | "pt" | "sv" | "sk" | "tr" | "ro" | "hu" => {
            Some(BASE_PENALTY)
        }
        // Guatemala and Honduras do not flip their house numbers
        "es" => Some(BASE_PENALTY / 2.0),
        _ => None,
    };
    let number_first = |lang: &str| match lang {
        "en" => Some(BASE_PENALTY),
        // Switzerland and Andorra have some french streets
        "fr" => Some(BASE_PENALTY / 2.0),
        _ => None,
    };
    let mut solution = std::mem::take(&mut tok.solution);
    for s in &mut solution {
        let hn = s.pair.iter().find(|p| class(tok, p) == Class::HouseNumber);
        let street = s.pair.iter().find(|p| class(tok, p) == Class::Street);
        let (Some(hn), Some(street)) = (hn, street) else {
            continue;
        };
        let Some(langs) = &tok.cls[street.cls].langs else {
            continue;
        };
        // no support for multi-lang entries
        if langs.len() != 1 || langs[0] == "all" {
            continue;
        }
        let (hn_start, street_start) = (tok.spans[hn.span].start, tok.spans[street.span].start);
        if let (Some(p), true) = (number_last(&langs[0]), hn_start < street_start) {
            s.penalty += p;
        } else if let (Some(p), true) = (number_first(&langs[0]), street_start < hn_start) {
            s.penalty += p;
        }
    }
    tok.solution = solution;
}

/// `PostcodePositionPenalty`: a penalty for a postcode with one street and no housenumber,
/// eg. 'rua godinho de faria 1200'.
pub fn postcode_position_penalty(tok: &mut Tokenizer) {
    let mut solution = std::mem::take(&mut tok.solution);
    for s in &mut solution {
        let has = |c: Class| s.pair.iter().any(|p| class(tok, p) == c);
        let streets = s.pair.iter().filter(|p| class(tok, p) == Class::Street).count();
        if has(Class::Postcode) && !has(Class::HouseNumber) && streets == 1 {
            s.penalty += 0.1;
        }
    }
    tok.solution = solution;
}

/// `TokenDistanceFilter`: the housenumber must be near the street.
pub fn token_distance_filter(tok: &mut Tokenizer) {
    const MAX_DISTANCE: i64 = 2;
    let mut solution = std::mem::take(&mut tok.solution);
    solution.retain_mut(|s| {
        let hn = pairs_of(tok, s, Class::HouseNumber);
        let street = pairs_of(tok, s, Class::Street);
        // a housenumber with no street: a postcode can be more relevant
        if !hn.is_empty() && street.is_empty() {
            s.pair.retain(|p| class(tok, p) != Class::HouseNumber);
            return !s.pair.is_empty();
        }
        if let (Some(h), Some(st)) = (hn.first(), street.first()) {
            return tok.spans[st.span].distance(&tok.spans[h.span]) <= MAX_DISTANCE;
        }
        true
    });
    tok.solution = solution;
}

/// `OrphanedUnitTypeDeclassifier`: a unit type needs a unit.
pub fn orphaned_unit_type_declassifier(tok: &mut Tokenizer) {
    let mut solution = std::mem::take(&mut tok.solution);
    solution.retain_mut(|s| {
        let has = |c: Class| s.pair.iter().any(|p| class(tok, p) == c);
        if has(Class::UnitType) && !has(Class::Unit) {
            s.pair.retain(|p| class(tok, p) != Class::UnitType);
            return !s.pair.is_empty();
        }
        true
    });
    tok.solution = solution;
}
