//! Folds the names that `tools/cities.py` gives on the input, for `crates/rescue/src/cities.tsv`.
fn main() {
    for line in std::io::stdin().lines().map(|l| l.expect("a line of text")) {
        let Some((place, names)) = line.rsplit_once('\t') else { continue };
        let mut folded: Vec<String> = Vec::new();
        for name in names.split('|').map(tachyon::text::fold).filter(|n| !n.is_empty()) {
            if !folded.contains(&name) {
                folded.push(name);
            }
        }
        println!("{place}\t{}", folded.join("|"));
    }
}
