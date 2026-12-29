//! D75: "1012JS 1" is a full address in the Netherlands. A postcode there is one side of one street, thus people
//! write it with the house number and nothing else. libpostal and the Parser need the name of the street.

use analysis::Analyzer;
use index::search::{self as q, Geo};
use serde_json::{Map, Value, json};

use crate::{Data, search};

/// The addresses of the postcode with this number, with their `parsed_text`. `None`: the text is not a postcode and a
/// number, or no address has them. `typed`: the user can add more digits or letters.
pub fn addresses(data: &Data, clean: &Map<String, Value>, text: &str, geo: &Geo, typed: bool) -> Option<(Vec<(f32, Value)>, Map<String, Value>)> {
    let (zip, numbers) = parse(text)?;
    // The address layer filter of Pelias removes `address` from a text with too few words.
    let clean = &crate::fallback::with_address_layer(clean);
    let layers = search::strings(clean, "layers");
    if !(layers.is_empty() || layers.iter().any(|l| l == "address")) {
        return None;
    }
    let mut clean = clean.clone();
    clean.insert("layers".into(), json!(["address"]));
    // shortcut: 500 addresses of one postcode; the largest towers of flats can have more.
    clean.insert("querySize".into(), json!(500));
    let mut hits = search::places(data, &clean, geo, |schema| {
        let zip = q::phrase(schema, "address_zip", Analyzer::Zip, &zip, 0, 1.0)?;
        Some(q::pruned(vec![zip], 1, Vec::new(), search::filters(data, schema, &clean)))
    });
    let of = |p: &Value| compact(p["address"]["number"][0].as_str().unwrap_or(""));
    // "12" is also the start of "12A", and of "120" only if the user types.
    let has = |p: &Value, number: &str| of(p).strip_prefix(number).is_some_and(|rest| typed || !rest.starts_with(|c: char| c.is_ascii_digit()));
    let number = numbers.into_iter().find(|n| hits.iter().any(|(_, p)| has(p, n)))?;
    hits.retain(|(_, p)| has(p, &number));
    hits.sort_by_cached_key(|(_, p)| (of(p).len(), of(p)));
    let (_, best) = hits.first()?;
    let mut t = Map::from_iter([("postalcode".to_owned(), json!(zip)), ("street".to_owned(), best["address"]["street"][0].clone())]);
    if of(best) == number {
        t.insert("housenumber".into(), best["address"]["number"][0].clone());
    }
    Some((hits, t))
}

/// "12-A" and "12 a" are "12A". "12-1" keeps its hyphen: it is not "121".
fn compact(number: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for c in number.chars() {
        if !c.is_alphanumeric() {
            gap = true;
            continue;
        }
        if gap && c.is_ascii_digit() && out.ends_with(|c: char| c.is_ascii_digit()) {
            out.push('-');
        }
        out.extend(c.to_uppercase());
        gap = false;
    }
    out
}

/// The postcode and the possible numbers of "1012 JS 1", "1, 1012JS" or "1012js 1 a Amsterdam", the longest first.
fn parse(text: &str) -> Option<(String, Vec<String>)> {
    let text = text.to_ascii_uppercase();
    let words: Vec<&str> = text.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !w.is_empty()).collect();
    let digits = |w: &str| w.len() == 4 && !w.starts_with('0') && w.bytes().all(|b| b.is_ascii_digit());
    let letters = |w: &str| w.len() == 2 && w.bytes().all(|b| b.is_ascii_uppercase());
    let (zip, rest) = (0..words.len()).find_map(|i| {
        let w = words[i];
        let one = w.len() == 6 && w.is_ascii() && digits(&w[..4]) && letters(&w[4..]);
        let two = digits(w) && words.get(i + 1).is_some_and(|w| letters(w));
        let n = if one {
            1
        } else if two {
            2
        } else {
            return None;
        };
        // "1012 SW 8 St, Miami" is a street of the USA, not the postcode "1012SW".
        if two && ["NE", "NW", "SE", "SW"].contains(&words[i + 1]) && words.len() > i + 3 {
            return None;
        }
        // The postcode is at one end.
        (i == 0 || i + n == words.len()).then(|| (words[i..i + n].concat(), [&words[..i], &words[i + n..]].concat()))
    })?;
    // "1", "1A", "1 A", "1 HS", "12-3". The words after it are the city, and the postcode is sufficient: "1 Urk".
    rest.first()?.starts_with(|c: char| c.is_ascii_digit()).then(|| {
        let short = 1 + rest[1..].iter().take(2).take_while(|w| w.len() <= 4).count();
        (zip, (1..=short).rev().map(|n| compact(&rest[..n].join(" "))).collect())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn postcode_and_number() {
        let p = |t: &str| parse(t).map(|(z, n)| format!("{z} {}", n[0]));
        for t in ["1012JS 1a", "1012 js, 1 A", "1-a 1012JS", "1A, 1012 JS"] {
            assert_eq!(p(t).as_deref(), Some("1012JS 1A"), "{t}");
        }
        assert_eq!(p("1012 SW 8").as_deref(), Some("1012SW 8"));
        assert_eq!(p("1012JS 12-3").as_deref(), Some("1012JS 12-3"));
        assert_eq!(p("1234 AB 1234").as_deref(), Some("1234AB 1234"));
        assert_eq!(p("9291AM 42-K117 Kollum").as_deref(), Some("9291AM 42K117"));
        assert_eq!(parse("8321 AB 1 Urk").unwrap().1, ["1URK", "1"]);
        for t in ["1012JS", "1012 JS Amsterdam", "Dam 1, 1012JS", "1000 Bruxelles 12", "0123AB 1", "12 rue 1000", "é012JS 1", "1012 SW 8 St, Miami", ""] {
            assert_eq!(p(t), None, "{t}");
        }
    }
}
