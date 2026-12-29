//! Port of `lib/permutations.js`.

const GROUP_MIN: usize = 1;
const GROUP_MAX: usize = 6;

/// All the groups of adjacent tokens (no reordering), the larger groups first.
pub(crate) fn expand(tokens: &[String]) -> Vec<&[String]> {
    let mut groups = Vec::new();
    for i in 0..tokens.len() {
        for j in (i + GROUP_MIN..=i + GROUP_MAX).rev() {
            if j <= tokens.len() {
                groups.push(&tokens[i..j]);
            }
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    #[test]
    fn expand_as_js() {
        let t: Vec<String> = ["soho", "new", "york", "usa"].map(String::from).to_vec();
        let got: Vec<String> = super::expand(&t).iter().map(|g| g.join(" ")).collect();
        assert_eq!(got, ["soho new york usa", "soho new york", "soho new", "soho", "new york usa", "new york", "new", "york usa", "york", "usa"]);
    }
}
