//! Port of the Pelias Parser (`pelias/parser` 5.0.0, MIT) to Rust.
//!
//! The output is the same as the JS `AddressParser`: the same solutions, in the same order,
//! with the same labels, bodies, positions and scores. The modules keep the JS folders:
//! `tokenization`, `classification`, `classifier`, `solver`, `parser` and `resources`.
//! The MIT notice of the JS parser is in `LICENSE-pelias-parser`.

mod classification;
mod classifier;
mod parser;
mod resources;
mod solver;
mod tokenization;

/// One classified span of a solution (a `SolutionPair` in JS).
#[derive(Debug, Clone, PartialEq)]
pub struct Parsed {
    /// The classification label, for example `housenumber`, `street` or `locality`.
    pub label: String,
    /// The span text, as written in the input.
    pub body: String,
    /// Start of the span in the input, in UTF-16 code units (the JS string index).
    pub start: usize,
    /// End of the span (exclusive) in the input, in UTF-16 code units (the JS string index).
    pub end: usize,
}

/// One interpretation of the input text.
#[derive(Debug, Clone, PartialEq)]
pub struct Solution {
    pub score: f64,
    /// The pairs, sorted by `start`.
    pub pairs: Vec<Parsed>,
}

/// All the solutions, best first, as `tokenizer.solution` in JS (10 maximum).
pub fn parse(text: &str) -> Vec<Solution> {
    let mut tokenizer = tokenization::Tokenizer::new(text);
    parser::classify(&mut tokenizer);
    parser::solve(&mut tokenizer);
    tokenizer
        .solution
        .iter()
        .map(|s| Solution {
            score: s.score,
            pairs: s
                .pair
                .iter()
                .map(|p| {
                    let span = &tokenizer.spans[p.span];
                    Parsed {
                        label: tokenizer.cls[p.cls].class.label().to_string(),
                        body: span.body.clone(),
                        start: span.start,
                        end: span.end,
                    }
                })
                .collect(),
        })
        .collect()
}

/// The text of `tokenizer.span`: the input cut to 140 UTF-16 units.
pub fn input(text: &str) -> &str {
    tokenization::truncate(text)
}

/// Port of `Solution.mask(tokenizer)`: one char per UTF-16 code unit of the input
/// (cut to 140 units as the JS `Span`), `V` venue, `N` housenumber, `S` street,
/// `P` postcode, `U` unit, `A` any other label, space for no classification.
pub fn mask(text: &str, solution: &Solution) -> String {
    let len = tokenization::u16_len(tokenization::truncate(text));
    let mut mask = vec![b' '; len];
    let mut i = 0;
    while i < len {
        // the end is inclusive here, as in JS
        if let Some(p) = solution.pairs.iter().find(|p| p.start <= i && p.end >= i) {
            let code = match p.label.as_str() {
                "venue" => b'V',
                "housenumber" => b'N',
                "street" => b'S',
                "postcode" => b'P',
                "unit" | "unit_type" => b'U',
                _ => b'A',
            };
            for m in &mut mask[p.start..p.end.min(len)] {
                *m = code;
            }
            i = p.end;
        }
        i += 1;
    }
    String::from_utf8(mask).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokenization::Tokenizer;

    fn bodies(tok: &Tokenizer, ids: &[usize]) -> Vec<String> {
        ids.iter().map(|&i| tok.spans[i].body.clone()).collect()
    }

    // tokenization/Tokenizer.test.js
    #[test]
    fn tokenizer_split() {
        let tok = Tokenizer::new("100 West 26th Street, NYC, 10010 NY, USA");
        assert_eq!(
            bodies(&tok, &tok.section),
            ["100 West 26th Street", " NYC", " 10010 NY", " USA"]
        );
        assert_eq!(
            bodies(&tok, &tok.spans[tok.section[2]].child),
            ["10010", "NY"]
        );

        let tok = Tokenizer::new("20 Boulevard Saint-Germain, Paris, France");
        let children = &tok.spans[tok.section[0]].child;
        assert_eq!(
            bodies(&tok, children),
            ["20", "Boulevard", "Saint-Germain", "Saint", "Germain"]
        );
        assert_eq!(tok.coverage, 2 + 9 + 13 + 5 + 6);
    }

    // tokenization/permutate.test.js
    #[test]
    fn permutate() {
        let tok = Tokenizer::new("soho new york usa");
        let phrases = bodies(&tok, &tok.spans[tok.section[0]].phrase);
        let expected = [
            "soho new york usa",
            "soho new york",
            "soho new",
            "soho",
            "new york usa",
            "new york",
            "new",
            "york usa",
            "york",
            "usa",
        ];
        assert_eq!(phrases, expected);
    }

    // solver/Solution.test.js
    #[test]
    fn solution_mask() {
        let cases = [
            (
                "Kaschk Bar, Linienstraße 40 10119 Berlin",
                "VVVVVVVVVV  SSSSSSSSSSSS NN PPPPP AAAAAA",
            ),
            (
                "Foo Cafe 10 Main St London 10010 Earth",
                "VVVVVVVV NN SSSSSSS AAAAAA PPPPP      ",
            ),
            (
                "Lot 12/345 Illawarra Road Marrickville NSW 2204",
                "VVVVVV NNN SSSSSSSSSSSSSS AAAAAAAAAAAA AAA PPPP",
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(mask(text, &parse(text)[0]), expected, "{text}");
        }
    }

    /// The positions are JS string indexes: an astral char counts 2 units.
    #[test]
    fn utf16_positions() {
        let s = parse("🍕 1 rue de Rivoli, Paris");
        let p = &s[0].pairs;
        assert_eq!(
            (p[0].label.as_str(), p[0].start, p[0].end),
            ("housenumber", 3, 4)
        );
        assert_eq!(mask("🍕 1 rue de Rivoli, Paris", &s[0]).len(), 25);
    }
}
