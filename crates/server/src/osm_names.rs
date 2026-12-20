//! D81: the OSM names of the WOF areas (D77) in autocomplete. They are not in the Index: it is in the `open` Partition.

use analysis::Analyzer;

/// The normalized names of the areas, sorted.
#[derive(Default)]
pub struct OsmNames(Vec<(String, Area)>);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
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
const LIMIT: usize = 50;

pub fn key(text: &str) -> String {
    index::search::tokens(Analyzer::Query, text).into_iter().map(|t| t.1).collect::<Vec<_>>().join(" ")
}

impl OsmNames {
    pub fn new<N: AsRef<str>>(names: impl IntoIterator<Item = (N, Area)>) -> OsmNames {
        let mut names: Vec<_> = names.into_iter().map(|(name, area)| (key(name.as_ref()), area)).collect();
        names.sort_unstable();
        names.dedup();
        OsmNames(names)
    }

    /// The most populated areas with the name `text`, or a name that starts with it (`prefix`).
    pub fn find(&self, text: &str, prefix: bool) -> Vec<&Area> {
        let text = key(text);
        if text.is_empty() {
            return Vec::new();
        }
        let from = self.0.partition_point(|n| n.0 < text);
        let mut found: Vec<&Area> = self.0[from..].iter().take_while(|n| if prefix { n.0.starts_with(&text) } else { n.0 == text }).map(|n| &n.1).collect();
        found.sort_by_key(|a| (std::cmp::Reverse(a.population), &a.gid));
        // An area can have two names that start with the text: "中泊" and "中泊町".
        found.dedup();
        found.truncate(LIMIT);
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_of_a_name() {
        let area = |gid: &str, population| Area { gid: gid.into(), indexed: 0, population };
        let names = OsmNames::new([("中泊町", area("a", 10)), ("中泊", area("a", 10)), ("中野市", area("b", 40)), ("New Delhi", area("c", 5))]);
        let find = |text: &str, prefix| names.find(text, prefix).iter().map(|a| a.gid.as_str()).collect::<Vec<_>>();
        assert_eq!(find("中", true), ["b", "a"]);
        assert_eq!(find("中泊", false), ["a"]);
        assert_eq!(find("new  DEL", true), ["c"]);
        assert!(find("new del", false).is_empty() && find("", true).is_empty() && find("野", true).is_empty());
    }

    #[test]
    fn the_population_that_the_index_does_not_have() {
        let score = |indexed, population| Area { gid: String::new(), indexed, population }.missing_score();
        assert!((score(0, 1999) - 3.0).abs() < 1e-4, "{}", score(0, 1999));
        assert_eq!((score(5000, 5000), score(9000, 5000)), (0.0, 0.0));
    }
}
