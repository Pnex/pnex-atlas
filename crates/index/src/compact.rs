//! D73: the compact key of an address in a script with no spaces (Japanese, Chinese). "東京都杉並区高円寺北三丁目26番18号"
//! and "高円寺北3-26-18" have no words. The key is one term: the town or the street, then the numbers.

use model::{Layer, Place, SOURCE_CITY};
use tantivy::Searcher;
use tantivy::schema::Field;
use unicode_normalization::UnicodeNormalization;

pub const FIELD: &str = "compact";

/// Han, Hiragana or Katakana.
pub fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3005}'..='\u{3007}' | '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{323af}')
}

/// The value of a number in kanji, below 1,000: "二十四" is 24, "二四" is 24.
fn kanji_number(s: &[char]) -> Option<u32> {
    let digit = |c: char| "〇一二三四五六七八九".chars().position(|d| d == c).map(|d| d as u32);
    let (mut total, mut current) = (0, None);
    for &c in s {
        match (digit(c), c) {
            (Some(d), _) => current = Some(current.unwrap_or(0) * 10 + d),
            (None, '十') => total += current.take().unwrap_or(1) * 10,
            (None, '百') => total += current.take().unwrap_or(1) * 100,
            _ => return None,
        }
        if current.unwrap_or(0) + total > 999 {
            return None;
        }
    }
    Some(total + current.unwrap_or(0))
}

/// The compact form of a text: no spaces, ASCII digits, and "-" between the numbers.
pub fn text(s: &str) -> String {
    let chars: Vec<char> = s.nfkc().filter(|c| !c.is_whitespace() && !matches!(c, ',' | '、' | '。')).collect();
    // The numbers in kanji, only before a unit: "三田" is a name.
    let mut digits: Vec<char> = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        let n = chars[i..].iter().take_while(|c| "〇一二三四五六七八九十百".contains(**c)).count();
        let unit = chars.get(i + n).is_some_and(|c| matches!(c, '丁' | '番' | '号' | '號' | '条' | '巷' | '弄' | '段'));
        match kanji_number(&chars[i..i + n]).filter(|_| n > 0 && unit) {
            Some(v) => digits.extend(v.to_string().chars()),
            None => digits.extend(&chars[i..i + n]),
        }
        i += n;
        if n == 0 {
            digits.push(chars[i]);
            i += 1;
        }
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = &digits[..];
    while let Some(&c) = rest.first() {
        let number = out.ends_with(|c: char| c.is_ascii_digit() || c == '-');
        let starts = |p: &str| p.chars().eq(rest.iter().copied().take(p.chars().count()));
        // "3丁目26番18号" and "3丁目26番地の18" are "3-26-18".
        if number && let Some(unit) = ["丁目", "番地の", "番地", "番", "号", "號", "の"].iter().find(|u| starts(u)) {
            out.push('-');
            rest = &rest[unit.chars().count()..];
            continue;
        }
        if starts("大字") {
            rest = &rest[2..];
            continue;
        }
        out.push(match c {
            // A long vowel mark after a number is a hyphen.
            'ー' | '‐' | '‑' | '–' | '—' | '―' | '−' if number => '-',
            // Two forms of one name: "旭ケ丘", "旭ヶ丘", "旭が丘".
            'ヶ' | 'が' | 'ガ' => 'ケ',
            'ッ' | 'っ' | 'つ' => 'ツ',
            'ノ' | '之' => 'の',
            '澤' => '沢',
            '龍' => '竜',
            '嶋' => '島',
            '濱' => '浜',
            '臺' => '台',
            c => c,
        });
        rest = &rest[1..];
    }
    let mut key = String::with_capacity(out.len());
    for c in out.chars() {
        if c != '-' || !key.ends_with('-') {
            key.extend(c.to_lowercase());
        }
    }
    key.truncate(key.trim_end_matches('-').len());
    key
}

/// The town or the street, then the house number.
fn local(street: &str, number: &str) -> String {
    text(&format!("{street}{}{number}", if text(street).ends_with(|c: char| c.is_ascii_digit()) { "-" } else { "" }))
}

/// The city in the address of the Source, else its Admin area.
pub fn cities(place: &Place) -> impl Iterator<Item = &str> {
    [SOURCE_CITY, "locality", "localadmin", "county"]
        .iter()
        .filter_map(|pt| place.parent.get(*pt))
        .flatten()
        .map(|r| r.name.as_str())
        .filter(|n| n.contains(is_cjk))
}

/// The terms of one Place: the address alone, and the address after its city.
pub fn keys(place: &Place) -> Vec<String> {
    let Some((street, number)) = place.address.as_ref().and_then(|a| Some((a.street.first()?, a.number.first()?))) else { return Vec::new() };
    if place.layer() != Layer::Address || !street.contains(is_cjk) {
        return Vec::new();
    }
    let local = local(street, number);
    let mut keys: Vec<String> = cities(place).take(1).map(|c| text(c) + &local).collect();
    keys.push(local);
    keys
}

/// The `limit` shortest terms that start with `prefix`: "3-2" comes before "3-10".
/// shortcut: it reads 500 terms only; read more if a town has more numbers and the user does not find them.
pub fn starting_with(searcher: &Searcher, field: Field, prefix: &str, limit: usize) -> tantivy::Result<Vec<String>> {
    let mut out = Vec::new();
    for segment in searcher.segment_readers() {
        let index = segment.inverted_index(field)?;
        let mut terms = index.terms().range().ge(prefix.as_bytes()).into_stream()?;
        for _ in 0..500 {
            if !terms.advance() || !terms.key().starts_with(prefix.as_bytes()) {
                break;
            }
            out.extend(std::str::from_utf8(terms.key()).map(str::to_owned));
        }
    }
    out.sort_by(|a, b| (a.len(), a).cmp(&(b.len(), b)));
    out.truncate(limit);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_key_for_all_the_forms() {
        for s in ["高円寺北3-26-18", "高円寺北３丁目２６−１８", "高円寺北三丁目26番18号", "高円寺北 3丁目 26番地の18", "高円寺北３ー２６ー１８"]
        {
            assert_eq!(text(s), "高円寺北3-26-18", "{s}");
        }
        assert_eq!(text("北二十四条西四丁目2-12"), "北24条西4-2-12");
        assert_eq!(text("旭ヶ丘１丁目"), text("旭ケ丘1"));
        // Names with a numeral or a vowel mark.
        assert_eq!(["三田", "八王子市", "スーパー"].map(text), ["三田", "八王子市", "スーパー"]);
        assert_eq!(text("台北市信義區市府路45號"), "台北市信義區市府路45");
        assert_eq!(text(""), "");
        assert_eq!([local("高円寺北３丁目", "26-18"), local("桂台東", "22-16")], ["高円寺北3-26-18", "桂台東22-16"]);
    }
}
