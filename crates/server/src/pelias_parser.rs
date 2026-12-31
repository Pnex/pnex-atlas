//! The `search_pelias_parser` query of `pelias/api` (`query/search_pelias_parser.js`, `query/text_parser_pelias.js`):
//! the last step of `/v1/search`, when libpostal, the ids search and the Fallback query give nothing.

use analysis::Analyzer;
use index::search as q;
use index::tantivy::query::{DisjunctionMaxQuery, Query};
use index::tantivy::schema::Schema;
use serde_json::{Map, Value, json};

use crate::{Data, search};

/// D173: "9, Op der Gare" without the comma. The Parser reads the number alone, and the street as a city. A number of 4 digits
/// can be a postcode, and "3, Heffingen" is a name and a city.
fn number_comma(text: &str) -> std::borrow::Cow<'_, str> {
    static NUMBER: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"^\s*(\d{1,3}[A-Za-z]?)\s*,\s*([^\s,]+\s+[^\s,])").expect("a valid regex"));
    NUMBER.replace(text, "$1 $2")
}

/// `parse` of `sanitizer/_text_pelias_parser.js`: the best solution of the Parser as `parsed_text`, with `subject`
/// (the text to match on the name) and `admin` (the text after the address or the name).
pub fn parsed_text(text: &str) -> Map<String, Value> {
    let text = &*search::country_letter(text);
    let text = &*number_comma(text);
    let solutions = parser::parse(text);
    let empty = parser::Solution { score: 0.0, pairs: Vec::new() };
    let solution = solutions.first().unwrap_or(&empty);
    let mut t: Map<String, Value> = Map::new();
    let get = |t: &Map<String, Value>, k: &str| t.get(k).and_then(Value::as_str).filter(|v| !v.is_empty()).map(String::from);
    for p in &solution.pairs {
        let field = if p.label == "street" && t.contains_key("street") { "cross_street" } else { p.label.as_str() };
        t.insert(field.into(), json!(p.body));
    }
    let no_pair = t.is_empty();
    // The JS strings are UTF-16: the mask has one char per UTF-16 unit, as the span positions.
    let mask: Vec<char> = parser::mask(text, solution).chars().collect();
    let units: Vec<u16> = text.encode_utf16().collect();
    let body: Vec<u16> = units.iter().enumerate().map(|(i, &c)| if mask.get(i) == Some(&'P') { b' ' as u16 } else { c }).collect();
    let first = |cs: &[char]| mask.iter().position(|c| cs.contains(c));
    let last = |c: char| mask.iter().rposition(|x| *x == c);
    let mut cursor = first(&['N', 'S', 'A', 'P']);
    if let Some(v) = last('V') {
        cursor = Some(v + 1);
    }
    let cut = |from: usize, to: usize| String::from_utf16_lossy(&body[from.min(body.len())..to.min(body.len())]);
    let trim = |s: String| s.trim_matches(|c| c == ' ' || c == ',').to_owned();
    let mut prefix = trim(cut(0, cursor.unwrap_or(body.len())));
    let cursor = if mask.iter().any(|c| *c == 'N' || *c == 'S') {
        last('N').max(last('S')).map_or(0, |i| i + 1)
    } else if let Some(a) = mask.iter().position(|c| *c == 'A') {
        a
    } else if let Some(v) = last('V') {
        v + 1
    } else {
        body.len()
    };
    let mut postfix = trim(cut(cursor, body.len()));
    let rejoin = |s: &str| s.split([',', '\n', '\t']).collect::<Vec<_>>().join(", ");
    prefix = rejoin(&prefix);
    postfix = rejoin(&postfix);
    if no_pair && !prefix.is_empty() && postfix.is_empty() {
        let split: Vec<&str> = prefix.split(',').collect();
        if split.len() > 1 {
            postfix = split[1..].join(", ").trim().to_owned();
            prefix = split[0].trim().to_owned();
        }
    }
    let squash = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let (prefix, postfix) = (squash(&prefix), squash(&postfix));
    if !postfix.is_empty() {
        t.insert("admin".into(), json!(postfix));
    }
    let (hn, street, cross) = (get(&t, "housenumber"), get(&t, "street"), get(&t, "cross_street"));
    let subject = match (hn, street, cross) {
        (Some(h), Some(st), _) => format!("{h} {st}"),
        (None, Some(st), Some(c)) => format!("{st} & {c}"),
        (None, Some(st), None) => st,
        _ if !prefix.is_empty() => prefix,
        _ => match ["postcode", "locality", "region", "country"].iter().find_map(|k| get(&t, k).map(|v| (*k, v))) {
            Some(("postcode", v)) => v,
            Some((_, v)) => {
                // The admin text starts with the subject: remove it.
                if let Some(admin) = get(&t, "admin")
                    && admin.encode_utf16().take(v.encode_utf16().count()).eq(v.encode_utf16())
                {
                    let rest: Vec<u16> = admin.encode_utf16().skip(v.encode_utf16().count()).collect();
                    let rest = trim(String::from_utf16_lossy(&rest));
                    if rest.is_empty() {
                        t.remove("admin");
                    } else {
                        t.insert("admin".into(), json!(rest));
                    }
                }
                v
            }
            None => text.to_owned(),
        },
    };
    t.insert("subject".into(), json!(subject));
    t
}

/// `parsed_text` for autocomplete, with the faults of the Parser on an address corrected (D66):
/// - "10 La Duchenerie, Bains-s" gives the street "10 La". When the text starts with a number and has one comma, the
///   text before it is the address, and the text after it is the commune.
/// - "3bis rue Victor Hugo" loses the number.
pub fn address_text(text: &str) -> Map<String, Value> {
    let text = &*search::country_letter(text);
    let text = &*number_comma(text);
    let mut t = parsed_text(text);
    if !text.starts_with(|c: char| c.is_ascii_digit()) {
        return t;
    }
    let subject = t.get("subject").and_then(Value::as_str).unwrap_or("").to_owned();
    if let Some((head, tail)) = text.split_once(',')
        && let (head, tail) = (head.trim(), tail.trim())
        && head.contains(' ')
        && !tail.is_empty()
        && !tail.contains(',')
    {
        if subject != head {
            t.remove("street");
            t.insert("subject".into(), json!(head));
            t.insert("admin".into(), json!(tail));
        }
        // "29 An der Gewan, 9177 Feulen": the commune is "Feulen".
        let admin = t.get("admin").and_then(Value::as_str).unwrap_or("").to_owned();
        if let Some((zip, city)) = admin.split_once(' ').filter(|(zip, _)| zip.len() >= 4 && zip.chars().all(|c| c.is_ascii_digit())) {
            t.insert("postcode".into(), json!(zip));
            t.insert("admin".into(), json!(city.trim()));
        }
        return t;
    }
    if let Some((number, _)) = text.split_once(' ')
        && ["bis", "ter", "quater"].contains(&number.trim_start_matches(|c: char| c.is_ascii_digit()).to_lowercase().as_str())
        && t.contains_key("street")
        && !subject.starts_with(number)
    {
        t.insert("housenumber".into(), json!(number));
        t.insert("subject".into(), json!(format!("{number} {subject}")));
    }
    t
}

/// The `parent` fields of `admin_multi_match` that have an `admin:<placetype>:field` in `search_defaults.js`.
/// shortcut: no `region_a` (the index has no `_a` field); add it with the ids of the abbreviations, as `fallback::admin`.
const ADMIN: [&str; 7] = ["country", "region", "county", "localadmin", "locality", "borough", "neighbourhood"];

/// The query for `parsed_text` (`subject`, `housenumber`, `street`, `cross_street`, `postcode`, `admin`) and the text.
pub fn query(data: &Data, schema: &Schema, clean: &Map<String, Value>, t: &Map<String, Value>, text: &str) -> Option<Box<dyn Query>> {
    let get = |k: &str| t.get(k).and_then(Value::as_str).filter(|v| !v.is_empty());
    let subject = get("subject").unwrap_or(text);
    let cross = get("cross_street").is_some();
    // `match:main` must match. The other views add to the score.
    let main = q::match_positions(schema, "phrase_default", Analyzer::Query, subject)?;
    // Each `should` clause with its boost, for the pruning of `q::pruned`.
    let mut should: Vec<(Box<dyn Query>, f32)> = Vec::new();
    should.extend(q::phrase(schema, "phrase_default", Analyzer::Phrase, subject, 2, 1.0).map(|q| (q, 1.0)));
    let any = |_: usize| 1;
    // `match` with one required clause: the terms add up, each one is a clause.
    should.extend(get("housenumber").map(|v| q::match_terms(schema, "address_number", Analyzer::Housenumber, v, 2.0)).unwrap_or_default());
    if !cross {
        should.extend(get("street").map(|v| q::match_terms(schema, "address_street", Analyzer::Query, v, 5.0)).unwrap_or_default());
        should.extend(get("postcode").map(|v| q::match_terms(schema, "address_zip", Analyzer::Zip, v, 20.0)).unwrap_or_default());
    }
    if let Some(admin) = get("admin") {
        // `multi_match` of type `best_fields`: the best field gives the score.
        let fields: Vec<Box<dyn Query>> =
            ADMIN.iter().filter_map(|pt| q::match_min(schema, &format!("parent_{pt}"), Analyzer::Admin, admin, any, 1.0)).collect();
        if !fields.is_empty() {
            should.push((Box::new(DisjunctionMaxQuery::new(fields)), 1.0));
        }
    }
    let required = q::pelias_main(main.len());
    Some(q::pruned(main, required, should, search::filters(data, schema, clean)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_comma_after_the_number() {
        let t = super::parsed_text("9, Op Der Gare, L-9663 Kiischpelt");
        assert_eq!((&t["housenumber"], &t["street"], &t["admin"]), (&"9".into(), &"Op Der Gare".into(), &"Kiischpelt".into()));
        let t = super::address_text("29, An Der Gewan, L-9177 Feulen");
        assert_eq!((&t["subject"], &t["postcode"], &t["admin"]), (&"29 An Der Gewan".into(), &"9177".into(), &"Feulen".into()));
        assert_eq!(super::number_comma("1000, Bruxelles, Belgique"), "1000, Bruxelles, Belgique");
        assert_eq!(super::number_comma("3, Heffingen, Luxembourg"), "3, Heffingen, Luxembourg");
    }

    #[test]
    fn parsed_texts() {
        let t = super::parsed_text("Rue de la Loi 16, Bruxelles");
        assert_eq!(t["subject"], "16 Rue de la Loi");
        assert_eq!(t["locality"], "Bruxelles");
        assert_eq!(t["admin"], "Bruxelles");
        assert_eq!(super::parsed_text("Atomium")["subject"], "Atomium");
    }

    #[test]
    fn address_texts() {
        let t = super::address_text("3bis Rue des Halles, Tal");
        assert_eq!((&t["subject"], &t["admin"]), (&"3bis Rue des Halles".into(), &"Tal".into()));
        let t = super::address_text("3bis rue Victor Hugo");
        assert_eq!((&t["subject"], &t["housenumber"], &t["street"]), (&"3bis rue Victor Hugo".into(), &"3bis".into(), &"rue Victor Hugo".into()));
        for text in ["Rue des Halles, Tal", "3 Rue des Halles, Tal", "3 Rue des Halles,", "75001, Paris", "8 mai 1945", "3B rue Victor Hugo"] {
            assert_eq!(super::address_text(text), super::parsed_text(text), "{text}");
        }
    }

    #[test]
    fn minimum_should_match() {
        let n: Vec<usize> = (0..=8).map(index::search::pelias_main).collect();
        assert_eq!(n, [0, 1, 1, 2, 3, 4, 5, 6, 6]);
    }
}
