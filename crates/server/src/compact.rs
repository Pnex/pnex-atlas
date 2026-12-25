//! D73: the addresses in a script with no spaces. libpostal and the Parser need words, and "東京都杉並区高円寺北3-26-18"
//! has none. The end of the text is the compact key of an address, and the start is its city or its region.

use index::place::Names;
use index::compact::{self, is_cjk};
use index::search::Geo;
use index::tantivy::query::{ConstScoreQuery, Query};
use serde_json::{Map, Value};

use crate::{Data, search};

/// The addresses of the text, the best first, with the `parsed_text` of the first one. `None`: the text is not the
/// address of a known town. `typed`: the user can add more digits.
pub fn addresses(data: &Data, clean: &Map<String, Value>, text: &str, geo: &Geo, typed: bool) -> Option<(Vec<(f32, Value)>, Map<String, Value>)> {
    // The address layer filter of Pelias counts the words, and this text has one word only.
    let clean = &crate::fallback::with_address_layer(clean);
    let layers = search::strings(clean, "layers");
    if !text.contains(is_cjk) || !(layers.is_empty() || layers.iter().any(|l| l == "address")) {
        return None;
    }
    let hyphen = text.trim_end().ends_with(['-', '－', 'ー', '−']);
    let text = compact::text(text);
    // Only the number of the text gives a `housenumber`. Without it, `match_type` is `fallback`, not `exact`.
    let answer = |hits: Vec<(f32, Value)>, exact: bool| {
        let part = |k: &str| hits[0].1["address"][k][0].clone();
        let mut t = Map::from_iter([("street".to_owned(), part("street"))]);
        if exact {
            t.insert("housenumber".into(), part("number"));
        }
        (hits, t)
    };
    // An address has 5 numbers at most. Without a limit, "町1町1町1" makes thousands of reads.
    let mut keys = candidates(&text);
    keys.truncate(8);
    if typed && let Some(key) = keys.first().filter(|k| k.len() == text.len()) {
        let hits = find(data, clean, key, geo, if hyphen { Match::Block } else { Match::Start });
        if !hits.is_empty() {
            return Some(answer(hits, false));
        }
    }
    // The address, then the other addresses of the block or of the town.
    for rule in [Match::Full, Match::Block] {
        for key in &keys {
            let hits = find(data, clean, key, geo, rule);
            if !hits.is_empty() {
                return Some(answer(hits, rule == Match::Full && !text[key.len()..].starts_with('-')));
            }
        }
    }
    // "杉並区高円寺北": a town with no number, after the name of its city or its region.
    let hits = if keys.is_empty() { find(data, clean, &text, geo, Match::Town) } else { Vec::new() };
    (!hits.is_empty()).then(|| answer(hits, false))
}

/// The starts of `text` that end with a number, the longest first. After the number, there is only the name of a
/// building and its flat: "3-26-18ビル301". In "26-18-301", 301 is a flat. The full text comes first, because a Chinese
/// number can end with its unit: "154号1栋".
fn candidates(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut end = text.len();
    while let Some(i) = text[..end].rfind(|c: char| c.is_ascii_digit()) {
        out.push(&text[..=i]);
        end = text[..i].rfind(|c: char| !c.is_ascii_digit()).map_or(0, |j| j + text[j..].chars().next().map_or(1, char::len_utf8));
    }
    if out.first().is_some_and(|k| k.len() < text.len()) {
        out.insert(0, text);
    }
    out
}

#[derive(Clone, Copy, PartialEq)]
enum Match {
    /// The key is the end of the text.
    Full,
    /// The key starts with the end of the text: "3-2" gives "3-2" and "3-26-18".
    Start,
    /// As `Start`, but the number is complete: "3-2" gives "3-2-1" and not "3-26".
    Block,
    /// As `Start`, and the text has the city or the region.
    Town,
}

/// The addresses whose key is the end of `text`. The longest end wins.
fn find(data: &Data, clean: &Map<String, Value>, text: &str, geo: &Geo, rule: Match) -> Vec<(f32, Value)> {
    let searchers: Vec<_> = data.partitions.iter().map(|(reader, schema)| (reader.searcher(), schema)).collect();
    for (start, _) in text.char_indices().filter(|(_, c)| is_cjk(*c)) {
        let (before, key) = text.split_at(start);
        // "鎮" is the unit of "藺店鎮", not the start of the street "鎮海路".
        if rule == Match::Town && key.chars().nth(1).is_none() {
            break;
        }
        let keys = search::read_all(&searchers, |(searcher, schema)| {
            // An Artifact of another Week can have no compact keys.
            let Ok(field) = schema.get_field(compact::FIELD) else { return Vec::new() };
            match rule {
                Match::Full if searcher.doc_freq(&index::tantivy::Term::from_field_text(field, key)).unwrap_or(0) > 0 => vec![key.to_owned()],
                Match::Full => Vec::new(),
                Match::Block => compact::starting_with(searcher, field, &format!("{key}-"), 20).unwrap_or_default(),
                Match::Start | Match::Town => compact::starting_with(searcher, field, key, 20).unwrap_or_default(),
            }
        });
        let keys: Vec<String> = keys.into_iter().flatten().collect();
        if keys.is_empty() {
            continue;
        }
        let mut hits = search::places(data, clean, geo, |schema| {
            let keys = index::search::terms(schema, compact::FIELD, &keys).filter(|_| schema.get_field(compact::FIELD).is_ok())?;
            Some(index::search::pruned(vec![Box::new(ConstScoreQuery::new(keys, 1.0)) as Box<dyn Query>], 1, Vec::new(), search::filters(data, schema, clean)))
        });
        hits.retain(|(_, p)| explains(data, p, before));
        let number = |p: &Value| p["address"]["number"][0].as_str().map(|n| (n.len(), n.to_owned()));
        hits.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| number(&a.1).cmp(&number(&b.1))));
        if rule == Match::Town {
            // "横浜市港南区" is a city with no town. "高円寺北" with no city can be the name of any Place.
            let city = |p: &Value| p["parent"]["source_city"][0]["name"].as_str().is_some_and(|c| key.starts_with(&compact::text(c)));
            hits.retain(|(_, p)| !all_names(key, &area_names(data, p), |d| !data.placeholder.is_name(d)) && (!before.is_empty() || city(p)));
        }
        if !hits.is_empty() {
            return hits;
        }
    }
    Vec::new()
}

/// The names of the areas at the start of a text with no spaces, the smallest first: "新潟県胎内市" is "胎内市 新潟県".
pub struct Areas {
    pub names: String,
    /// The areas are all the text. Else the end is a town that Placeholder does not know, or an address.
    pub complete: bool,
}

/// The most areas in one address: a region, a county, a city, a district and a town, with a margin.
const MAX_AREAS: usize = 8;

/// `None`: the text does not start with two names, or it has too many names for an address.
pub fn areas(data: &Data, text: &str) -> Option<Areas> {
    if !text.contains(is_cjk) {
        return None;
    }
    let text = compact::text(text);
    let text = text.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '-' | '〒')).trim_start_matches("日本");
    let mut parts = Vec::new();
    let mut at = 0;
    while at < text.len() {
        // The longest name. One character is not a name: "区".
        let ends = text[at..].char_indices().map(|(i, c)| at + i + c.len_utf8()).skip(1).take(12);
        let Some(end) = ends.filter(|&e| data.placeholder.is_name(&text[at..e])).last() else { break };
        // Each name can cost one search of all the names: "aaaa…市" has 100 names of one or two letters.
        if parts.len() == MAX_AREAS {
            return None;
        }
        parts.push(&text[at..end]);
        at = end;
        if let Some(unit) = text[at..].chars().next().filter(|c| "都道府県縣郡".contains(*c)) {
            at += unit.len_utf8();
        }
    }
    parts.reverse();
    let first = |names: &[&str]| crate::areas::read_or_fail(data.placeholder.search(&names.join(" "), None)).first().map(|r| r.id);
    let mut complete = at == text.len();
    // Placeholder ignores a name that is not in the next area: "久保町" is a town, but not one of "西宮市".
    while parts.len() > 1 && first(&parts) == first(&parts[1..]) {
        parts.remove(0);
        complete = false;
    }
    (parts.len() > 1).then(|| Areas { names: parts.join(" "), complete })
}

/// The names of the areas of this address, in Japanese and in Chinese.
fn area_names(data: &Data, p: &Value) -> Vec<String> {
    let mut names = Vec::new();
    for pt in ["region", "county", "locality", "localadmin", "borough", "source_city"] {
        for area in p["parent"][pt].as_array().into_iter().flatten() {
            names.extend(area["name"].as_str().map(str::to_owned));
            let id = area["id"].as_str().and_then(|id| id.parse::<i64>().ok());
            // The two names can be different for one city: "武漢市" in Japanese, "武汉市" in Chinese.
            if let Some(n) = id.and_then(|id| data.areas.names_of(id)) {
                names.extend(["jpn", "zho"].iter().filter_map(|l| n.get(*l)).cloned());
            }
        }
    }
    names.iter().map(|n| compact::text(n)).filter(|n| n.contains(is_cjk)).collect()
}

/// The text before the key is the city of this address, its region, or a postcode. Else "町3-1" is the end of any town.
fn explains(data: &Data, p: &Value, before: &str) -> bool {
    let before = before.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '-' | '〒')).trim_start_matches("日本");
    // A point near the sea can be out of the polygon of its region.
    let no_unit = before.strip_suffix(['都', '道', '府', '県']).unwrap_or(before);
    let is_region = |n: &str| data.placeholder.is_name(n) && data.placeholder.search(n, None).is_ok_and(|r| r.iter().any(|r| r.placetype == "region"));
    let region = || p["parent"]["region"].is_null() && [before, no_unit].into_iter().any(is_region);
    before.is_empty() || all_names(before, &area_names(data, p), |d| !data.placeholder.is_name(d)) || region()
}

/// `text` is a sequence of the names, each one with its unit ("東京" is "東京都") or only its end ("中央区" of "札幌市中央区").
/// WOF does not have all the districts of the large cities: after a name, a district that is `unknown` is correct (D76).
fn all_names(text: &str, names: &[String], unknown: impl Fn(&str) -> bool) -> bool {
    // The positions that a sequence of names can reach. No recursion: a text with one name 50 times has too many paths.
    let mut reached = vec![false; text.len() + 1];
    reached[0] = true;
    for at in 0..text.len() {
        if !reached[at] {
            continue;
        }
        let rest = &text[at..];
        if at > 0
            && let Some((i, unit)) = rest.char_indices().skip(1).take(4).find(|(_, c)| matches!(c, '区' | '區'))
            && unknown(&rest[..i + unit.len_utf8()])
        {
            reached[at + i + unit.len_utf8()] = true;
        }
        for n in names {
            for end in n.char_indices().map(|(i, _)| &n[i..]).filter(|e| e.chars().count() > 1 && rest.starts_with(e)) {
                let next = at + end.len();
                reached[next] = true;
                if let Some(unit) = text[next..].chars().next().filter(|c| "都道府県縣市区區郡町村".contains(*c)) {
                    reached[next + unit.len_utf8()] = true;
                }
            }
        }
    }
    reached[text.len()]
}

#[cfg(test)]
mod tests {
    use super::all_names;

    #[test]
    fn text_before_the_key() {
        let names = ["東京", "杉並区", "札幌市中央区"].map(String::from);
        for ok in ["東京都杉並区", "杉並区", "東京", "東京都", "中央区", "札幌市中央区"] {
            assert!(all_names(ok, &names, |_| false), "{ok}");
        }
        let keys = super::candidates("新宿2-8-1ビル30階5");
        assert_eq!(keys, ["新宿2-8-1ビル30階5", "新宿2-8-1ビル30", "新宿2-8-1", "新宿2-8", "新宿2"]);
        assert_eq!(super::candidates("文明路154-1栋"), ["文明路154-1栋", "文明路154-1", "文明路154"]);
        assert!(super::candidates("新宿").is_empty() && super::candidates("").is_empty());
        for wrong in ["東京都渋谷区存在しない", "渋谷区", "区"] {
            assert!(!all_names(wrong, &names, |_| false), "{wrong}");
        }
        assert!(!all_names(&("東京".repeat(60) + "x"), &["東京".into(), "東京".into(), "京東京".into()], |_| false));
        // D76: an unknown district, only after a known city.
        let wuhan = ["武汉市".to_owned()];
        let unknown = |d: &str| d == "武昌区";
        assert!(all_names("武汉市武昌区", &wuhan, unknown));
        for wrong in ["武昌区", "武汉市江岸区", "武汉市武昌区x"] {
            assert!(!all_names(wrong, &wuhan, unknown), "{wrong}");
        }
    }
}
