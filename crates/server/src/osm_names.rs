//! D81: the OSM names of the WOF areas (D77) in autocomplete. They are not in the Index: it is in the `open` Partition.

use analysis::Analyzer;

#[derive(Debug, Clone, PartialEq)]
pub struct Area {
    pub gid: String,
    /// The population of WOF, which is in the Index, and the one that D77 corrects.
    pub indexed: i64,
    pub population: i64,
}

impl Area {
    /// What the population of D77 adds to the score of the Index, for a population weight of 1.
    pub fn missing_score(&self) -> f32 {
        let score = |n: i64| ((1 + n.max(1)) as f32).log10();
        (score(self.population) - score(self.indexed)).max(0.0)
    }
}

/// The areas of one text. "A" starts the name of thousands of areas.
pub const LIMIT: usize = 50;

pub fn key(text: &str) -> String {
    index::search::tokens(Analyzer::Query, text).into_iter().map(|t| t.1).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_population_that_the_index_does_not_have() {
        let score = |indexed, population| Area { gid: String::new(), indexed, population }.missing_score();
        assert!((score(0, 1999) - 3.0).abs() < 1e-4, "{}", score(0, 1999));
        assert_eq!((score(5000, 5000), score(9000, 5000)), (0.0, 0.0));
    }
}
