//! The `pelias/model` post scripts (`post/*.js`), in their order (`Document.js`).
//! Not ported: `intersections` (no intersection layer), `patch` (no patch files),
//! `seperable_street_names` (only DEU, CHE, AUT, NLD).

use std::collections::BTreeMap;

use crate::{Layer, Place};

// shortcut: `seperable_street_names.js` is not ported; port it before a DEU, CHE, AUT or NLD Build.
pub fn apply(p: &mut Place) {
    alphanumeric_postcodes(p);
    zero_prefixed_house_numbers(p);
    deduplication(p);
    language_field_trimming(&mut p.name);
    if p.layer() == Layer::Postalcode && p.popularity < 9000 {
        p.popularity = 9000;
    }
}

/// Pelias `setName` on one list (name of one language, or one address part): sets the first value.
/// The value goes through `stripURLs`; an empty result changes nothing.
pub fn set_first(list: &mut Vec<String>, value: &str) {
    let value = strip_urls(value);
    if value.is_empty() {
        return;
    }
    match list.first_mut() {
        Some(first) => *first = value,
        None => list.push(value),
    }
}

/// Pelias `setNameAlias` / `setAddressAlias`. On an empty list, Pelias sets the value, then
/// also appends it: `[v, v]` (the deduplication removes the copy later).
pub fn add_alias(list: &mut Vec<String>, value: &str) {
    let value = strip_urls(value);
    if value.is_empty() {
        return;
    }
    if list.is_empty() {
        list.push(value.clone());
    }
    list.push(value);
}

/// `transform.stripURLs`, used by every name and address setter.
pub fn strip_urls(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = ["http://", "https://", "ftp://"].iter().filter_map(|p| rest.find(p)).min() {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        rest = &rest[rest.find(char::is_whitespace).unwrap_or(rest.len())..];
    }
    out.push_str(rest);
    out.trim().to_owned()
}

/// `alphanumeric_postcodes.js`: `1383GN` <-> `1383 GN`, address layer only.
fn alphanumeric_postcodes(p: &mut Place) {
    if p.layer() != Layer::Address {
        return;
    }
    let Some(zip) = p.address.as_mut().map(|a| &mut a.zip).filter(|z| z.len() == 1) else { return };
    let b = zip[0].as_bytes();
    if b.len() < 6 || !b[..4].iter().all(u8::is_ascii_digit) || !b[b.len() - 2..].iter().all(u8::is_ascii_alphabetic) {
        return;
    }
    let middle = &zip[0][4..zip[0].len() - 2];
    if !middle.chars().all(char::is_whitespace) {
        return;
    }
    let (num, alpha) = (&zip[0][..4], &zip[0][zip[0].len() - 2..]);
    let alias = if middle.is_empty() { format!("{num} {alpha}") } else { format!("{num}{alpha}") };
    zip.push(alias);
}

/// `zero_prefixed_house_numbers.js`: `001` -> `1`, also in the address names.
fn zero_prefixed_house_numbers(p: &mut Place) {
    let layer = p.layer();
    let Some(a) = p.address.as_mut().filter(|a| a.number.len() == 1) else { return };
    let houseno = a.number[0].trim().to_owned();
    if houseno.len() < 2 || !houseno.starts_with('0') {
        return;
    }
    let trimmed = houseno.trim_start_matches('0');
    let replacement = if trimmed.is_empty() { "0" } else { trimmed }.to_owned();
    a.number[0] = replacement.clone();
    if layer != Layer::Address || a.street.len() != 1 || a.street[0].is_empty() {
        return;
    }
    for names in p.name.values_mut() {
        for n in names.iter_mut() {
            if let Some(i) = find_word(n, &houseno) {
                n.replace_range(i..i + houseno.len(), &replacement);
            }
        }
    }
}

/// The first match of `/\bword\b/` (JS: ASCII word characters).
fn find_word(s: &str, word: &str) -> Option<usize> {
    let w = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
    let (first, last) = (word.chars().next(), word.chars().last());
    s.match_indices(word).map(|(i, _)| i).find(|&i| {
        let before = s[..i].chars().last();
        let after = s[i + word.len()..].chars().next();
        w(before) != w(first) && w(after) != w(last)
    })
}

/// `deduplication.js`: unique values per field of `name` and `address_parts`, ignoring case and dots.
fn deduplication(p: &mut Place) {
    let dedup = |list: &mut Vec<String>| {
        let mut seen: Vec<String> = Vec::new();
        list.retain(|n| {
            let k = n.to_lowercase().replace('.', "");
            let new = !seen.contains(&k);
            seen.push(k);
            new
        });
    };
    p.name.values_mut().for_each(dedup);
    if let Some(a) = &mut p.address {
        [&mut a.name, &mut a.number, &mut a.street, &mut a.cross_street, &mut a.unit, &mut a.zip].into_iter().for_each(dedup);
    }
}

/// `language_field_trimming.js`: a name in `default` is removed from the other languages.
fn language_field_trimming(names: &mut BTreeMap<String, Vec<String>>) {
    let defaults = names.get("default").cloned().unwrap_or_default();
    if defaults.is_empty() {
        return;
    }
    names.retain(|lang, list| {
        if lang != "default" {
            list.retain(|n| !defaults.contains(n));
        }
        !list.is_empty()
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AddressParts, Gid, LicenseFamily};
    use geo_types::Point;

    fn address(number: &str, street: &str, zip: &str) -> Place {
        Place {
            gid: Gid { source: "openaddresses".into(), layer: Layer::Address, id: "x".into() },
            name: BTreeMap::from([("default".into(), vec![format!("{number} {street}")])]),
            address: Some(AddressParts { number: vec![number.into()], street: vec![street.into()], zip: vec![zip.into()], ..Default::default() }),
            center: Point::new(0.0, 0.0),
            bbox: None,
            parent: Default::default(),
            popularity: 0,
            population: 0,
            category: vec![],
            addendum: Default::default(),
            license: String::new(),
            family: LicenseFamily::Open,
        }
    }

    #[test]
    fn zero_prefix_and_postcode_alias() {
        let mut p = address("007", "Rue 007", "1383GN");
        apply(&mut p);
        let a = p.address.as_ref().unwrap();
        assert_eq!(a.number, ["7"]);
        assert_eq!(a.zip, ["1383GN", "1383 GN"]);
        assert_eq!(p.name["default"], ["7 Rue 007"], "first match only");
    }

    #[test]
    fn word_boundary_like_js() {
        assert_eq!(find_word("1007 x 007", "007"), Some(7));
        assert_eq!(find_word("007b", "007"), None);
        assert_eq!(find_word("a 01-", "01-"), None, "after a non-word char, the next must be a word char");
        assert_eq!(find_word("a 01-b", "01-"), Some(2));
    }

    #[test]
    fn dedup_and_trimming() {
        let mut names =
            BTreeMap::from([("default".to_owned(), vec!["St. Paul".to_owned(), "st paul".to_owned()]), ("fr".to_owned(), vec!["St. Paul".to_owned()])]);
        let mut p = address("1", "a", "1");
        p.name = std::mem::take(&mut names);
        apply(&mut p);
        assert_eq!(p.name.len(), 1);
        assert_eq!(p.name["default"], ["St. Paul"]);
    }
}
