//! The forms of the Arabic letters. The Glyphs of the Basemap have one image for each form (the blocks "Arabic Presentation
//! Forms" of Unicode), thus the text has the code of the form in place of the code of the letter. ICU does the same in MapLibre.

/// The letter, its isolated form and the number of its forms. The next codes are the final, the initial and the medial form. A
/// letter with 2 forms does not join the next letter.
#[rustfmt::skip]
const FORMS: [(u32, u32, u32); 77] = [
    (0x621, 0xfe80, 1), (0x622, 0xfe81, 2), (0x623, 0xfe83, 2), (0x624, 0xfe85, 2), (0x625, 0xfe87, 2), (0x626, 0xfe89, 4),
    (0x627, 0xfe8d, 2), (0x628, 0xfe8f, 4), (0x629, 0xfe93, 2), (0x62a, 0xfe95, 4), (0x62b, 0xfe99, 4), (0x62c, 0xfe9d, 4),
    (0x62d, 0xfea1, 4), (0x62e, 0xfea5, 4), (0x62f, 0xfea9, 2), (0x630, 0xfeab, 2), (0x631, 0xfead, 2), (0x632, 0xfeaf, 2),
    (0x633, 0xfeb1, 4), (0x634, 0xfeb5, 4), (0x635, 0xfeb9, 4), (0x636, 0xfebd, 4), (0x637, 0xfec1, 4), (0x638, 0xfec5, 4),
    (0x639, 0xfec9, 4), (0x63a, 0xfecd, 4), (0x641, 0xfed1, 4), (0x642, 0xfed5, 4), (0x643, 0xfed9, 4), (0x644, 0xfedd, 4),
    (0x645, 0xfee1, 4), (0x646, 0xfee5, 4), (0x647, 0xfee9, 4), (0x648, 0xfeed, 2), (0x649, 0xfeef, 2), (0x64a, 0xfef1, 4),
    (0x671, 0xfb50, 2), (0x677, 0xfbdd, 1), (0x679, 0xfb66, 4), (0x67a, 0xfb5e, 4), (0x67b, 0xfb52, 4), (0x67e, 0xfb56, 4),
    (0x67f, 0xfb62, 4), (0x680, 0xfb5a, 4), (0x683, 0xfb76, 4), (0x684, 0xfb72, 4), (0x686, 0xfb7a, 4), (0x687, 0xfb7e, 4),
    (0x688, 0xfb88, 2), (0x68c, 0xfb84, 2), (0x68d, 0xfb82, 2), (0x68e, 0xfb86, 2), (0x691, 0xfb8c, 2), (0x698, 0xfb8a, 2),
    (0x6a4, 0xfb6a, 4), (0x6a6, 0xfb6e, 4), (0x6a9, 0xfb8e, 4), (0x6ad, 0xfbd3, 4), (0x6af, 0xfb92, 4), (0x6b1, 0xfb9a, 4),
    (0x6b3, 0xfb96, 4), (0x6ba, 0xfb9e, 2), (0x6bb, 0xfba0, 4), (0x6be, 0xfbaa, 4), (0x6c0, 0xfba4, 2), (0x6c1, 0xfba6, 4),
    (0x6c5, 0xfbe0, 2), (0x6c6, 0xfbd9, 2), (0x6c7, 0xfbd7, 2), (0x6c8, 0xfbdb, 2), (0x6c9, 0xfbe2, 2), (0x6cb, 0xfbde, 2),
    (0x6cc, 0xfbfc, 4), (0x6d0, 0xfbe4, 4), (0x6d2, 0xfbae, 2), (0x6d3, 0xfbb0, 2), (0x6d5, 0xfee9, 2),
];
const LAM: char = '\u{644}';
/// The long line between two letters.
const TATWEEL: char = '\u{640}';

pub fn is_arabic(c: char) -> bool {
    matches!(c as u32, 0x600..=0x6ff | 0x750..=0x77f | 0x8a0..=0x8ff | 0xfb50..=0xfdff | 0xfe70..=0xfefc)
}

/// A vowel sign: the letters on its two sides join.
fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x610..=0x61a | 0x64b..=0x65f | 0x670 | 0x6d6..=0x6dc | 0x6df..=0x6e4 | 0x6e7..=0x6e8 | 0x6ea..=0x6ed)
}

fn forms(c: char) -> Option<(u32, u32)> {
    FORMS.binary_search_by_key(&(c as u32), |f| f.0).ok().map(|i| (FORMS[i].1, FORMS[i].2))
}

/// The text with the form of each letter, in the same order.
pub fn shape(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let joins_next = |c: char| c == TATWEEL || forms(c).is_some_and(|f| f.1 == 4);
    let joins_last = |c: char| c == TATWEEL || forms(c).is_some_and(|f| f.1 >= 2);
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let last = chars[..i].iter().rev().find(|c| !is_mark(**c)).is_some_and(|c| joins_next(*c));
        let next = chars[i + 1..].iter().find(|c| !is_mark(**c)).is_some_and(|c| joins_last(*c));
        // These two letters are always one image.
        let pair = chars.get(i + 1).filter(|_| c == LAM).and_then(|alef| match alef {
            '\u{622}' => Some(0xfef5),
            '\u{623}' => Some(0xfef7),
            '\u{625}' => Some(0xfef9),
            '\u{627}' => Some(0xfefb),
            _ => None,
        });
        let code = match (pair, forms(c)) {
            (Some(pair), _) => pair + u32::from(last),
            (None, Some((first, n))) => first + u32::from(last && n >= 2) + 2 * u32::from(next && n == 4),
            (None, None) => c as u32,
        };
        out.extend(char::from_u32(code));
        i += if pair.is_some() { 2 } else { 1 };
    }
    out
}
