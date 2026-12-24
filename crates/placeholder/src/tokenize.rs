//! Port of `prototype/tokenize.js`.

use crate::analysis;
use crate::permutations;
use crate::token_index::TokenIndex;

impl TokenIndex<'_> {
    /// The groups of phrases of `input` that are in the index, one group per synonym.
    pub(crate) fn tokenize(&self, input: &str) -> rusqlite::Result<Vec<Vec<String>>> {
        let mut queries = Vec::new();
        for synonym in analysis::tokenize(input) {
            let mut matched = Vec::new();
            for phrase in permutations_of(&synonym) {
                if self.has_subject(&phrase)? {
                    matched.push(phrase);
                }
            }
            queries.push(groups(&synonym, matched));
        }
        Ok(query_filter(queries))
    }
}

/// `_permutations`: the distinct phrases, in the order of `permutations.expand`.
fn permutations_of(tokens: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for perm in permutations::expand(tokens) {
        let phrase = perm.join(" ");
        if !out.contains(&phrase) {
            out.push(phrase);
        }
    }
    out
}

/// `_queryFilter`: remove the empty groups, then each group equal to the end of another group.
/// Note: two equal groups remove each other, as in the JS.
fn query_filter(queries: Vec<Vec<String>>) -> Vec<Vec<String>> {
    let queries: Vec<Vec<String>> = queries.into_iter().filter(|q| !q.is_empty()).collect();
    queries
        .iter()
        .enumerate()
        .filter(|(i, query)| {
            !queries.iter().enumerate().any(|(j, other)| {
                j != *i && other[other.len().saturating_sub(query.len())..] == query[..]
            })
        })
        .map(|(_, q)| q.clone())
        .collect()
}

/// `_groups`: from left to right, the longest matched phrase that starts at each token.
fn groups(tokens: &[String], mut phrases: Vec<String>) -> Vec<String> {
    // Stable sort on the JS string length (UTF-16 code units), the longest first.
    phrases.sort_by_key(|p| std::cmp::Reverse(p.encode_utf16().count()));

    let mut index: Vec<(&str, Vec<Vec<&str>>)> = Vec::new();
    for phrase in &phrases {
        let words: Vec<&str> = split_js_spaces(phrase);
        match index.iter_mut().find(|(first, _)| *first == words[0]) {
            Some((_, list)) => list.push(words),
            None => index.push((words[0], vec![words])),
        }
    }

    let mut out = Vec::new();
    let mut t = 0;
    while t < tokens.len() {
        if let Some((_, matches)) = index.iter().find(|(first, _)| *first == tokens[t]) {
            for phrase in matches {
                if tokens.len() - t < phrase.len()
                    || tokens[t..t + phrase.len()]
                        .iter()
                        .zip(phrase)
                        .any(|(a, b)| a != b)
                {
                    continue;
                }
                out.push(phrase.join(" "));
                t += phrase.len() - 1;
                break;
            }
        }
        t += 1;
    }
    out
}

/// JS `phrase.split(/\s+/)` on a phrase made of tokens joined with one space.
fn split_js_spaces(phrase: &str) -> Vec<&str> {
    phrase.split(crate::js::is_js_space).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn groups_as_js() {
        let tokens = s(&["a", "b", "c", "d", "e", "f"]);
        assert_eq!(
            groups(
                &tokens,
                s(&["b c d", "f", "c d e", "a b", "e f", "d", "c", "b"])
            ),
            s(&["a b", "c d e", "f"])
        );
        assert_eq!(
            groups(
                &s(&["new", "york", "city"]),
                s(&["york", "new york", "city"])
            ),
            s(&["new york", "city"])
        );
    }

    #[test]
    fn query_filter_as_js() {
        let q = vec![s(&["a", "b"]), s(&["b"]), vec![], s(&["c"])];
        assert_eq!(query_filter(q), vec![s(&["a", "b"]), s(&["c"])]);
        assert!(query_filter(vec![s(&["a"]), s(&["a"])]).is_empty());
    }
}
