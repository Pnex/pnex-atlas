//! Port of `parser/Parser.js` and `parser/AddressParser.js`.

use crate::classification::Class;
use crate::classifier::{self as c, phrase, word};
use crate::solver::{self as s, sort};
use crate::tokenization::Tokenizer;

const MAX_SOLUTIONS: usize = 10;

/// Execute all the classifiers, in the order of `AddressParser`.
pub fn classify(tok: &mut Tokenizer) {
    // generic word classifiers
    word(tok, c::alpha_numeric);
    c::token_position(tok);

    // word classifiers
    word(tok, c::house_number);
    word(tok, c::postcode);
    word(tok, c::street_prefix);
    word(tok, c::street_suffix);
    word(tok, c::street_proper_name);
    word(tok, c::road_type);
    word(tok, c::toponym);
    word(tok, c::compound_street);
    word(tok, c::directional);
    word(tok, c::ordinal);
    word(tok, c::stop_word);

    // phrase classifiers
    phrase(tok, c::intersection);
    phrase(tok, c::person);
    phrase(tok, c::given_name);
    phrase(tok, c::surname);
    phrase(tok, c::middle_initial);
    phrase(tok, c::personal_suffix);
    phrase(tok, c::personal_title);
    phrase(tok, c::chain);
    word(tok, c::place);
    phrase(tok, c::whos_on_first);
    phrase(tok, c::subdivision);

    // composite classifiers
    for schemes in [c::PERSON, c::STREET_NAME, c::STREET, c::VENUE, c::INTERSECTION, c::SUBDIVISION] {
        c::composite(tok, schemes);
    }

    // classifiers which act on unclassified tokens
    c::central_european_street_name(tok);
}

/// Execute all the solvers, in the order of `AddressParser`, with `scoreAndSort` before each one and at the end.
pub fn solve(tok: &mut Tokenizer) {
    use Class::*;
    let solvers: [&dyn Fn(&mut Tokenizer); 30] = [
        &s::exclusive_cartesian,
        &s::leading_area_declassifier,
        &s::multi_street,
        &s::subset_filter,
        &s::invalid_solution_filter,
        &|t| s::must_not(t, true, Venue, HouseNumber),
        &|t| s::must_not(t, true, Venue, Street),
        &|t| s::must_not(t, true, Venue, Locality),
        &|t| s::must_not(t, true, Venue, Region),
        &|t| s::must_not(t, true, Venue, Country),
        &|t| s::must_not(t, true, Venue, Postcode),
        &|t| s::must_not(t, false, Postcode, HouseNumber),
        &|t| s::must_not(t, false, Postcode, Street),
        &|t| s::must_not(t, false, Locality, HouseNumber),
        &|t| s::must_not(t, false, Locality, Street),
        &|t| s::must_not(t, false, Region, HouseNumber),
        &|t| s::must_not(t, false, Region, Street),
        &|t| s::must_not(t, false, Country, Region),
        &|t| s::must_not(t, false, Country, Locality),
        &|t| s::must_not(t, false, Country, Postcode),
        &|t| s::must_not(t, false, Country, Street),
        &|t| s::must_not(t, false, Country, HouseNumber),
        &|t| s::must_not(t, false, Venue, Unit),
        &|t| s::must_not(t, true, Locality, Region),
        &|t| s::must_not(t, true, Locality, Country),
        &s::house_number_position_penalty,
        &s::postcode_position_penalty,
        &s::token_distance_filter,
        &s::orphaned_unit_type_declassifier,
        &s::subset_filter,
    ];
    for solver in solvers {
        score_and_sort(tok);
        solver(tok);
    }
    score_and_sort(tok);
}

fn score_and_sort(tok: &mut Tokenizer) {
    let mut solution = std::mem::take(&mut tok.solution);
    for s in &mut solution {
        s.compute_score(tok);
        s.pair.sort_by_key(|p| tok.spans[p.span].start);
    }
    // the class of the first pair with an area span: 1 locality, 2 region, 3 country, 0 other
    let rank = |s: &s::Solution| {
        let first = s.pair.iter().find(|p| tok.has(p.span, Class::Area));
        match first.map(|p| tok.cls[p.cls].class) {
            Some(Class::Locality) => 1,
            Some(Class::Region) => 2,
            Some(Class::Country) => 3,
            _ => 0,
        }
    };
    let mut ranked: Vec<(s::Solution, u8)> = solution
        .into_iter()
        .map(|s| {
            let r = rank(&s);
            (s, r)
        })
        .collect();
    // if the scores are equal, a slight penalty for the administrative order (not a total order)
    sort::sort_by(&mut ranked, |(a, ra), (b, rb)| {
        if b.score == a.score {
            for r in 1..=3 {
                if *ra == r {
                    return -1.0;
                }
                if *rb == r {
                    return 1.0;
                }
            }
        }
        b.score - a.score
    });
    ranked.truncate(MAX_SOLUTIONS);
    tok.solution = ranked.into_iter().map(|(s, _)| s).collect();
}
