//! `token_types.h` and `libpostal_token_t`.

pub const END: u16 = 0;
pub const WORD: u16 = 1;
pub const ABBREVIATION: u16 = 2;
pub const IDEOGRAPHIC_CHAR: u16 = 3;
pub const HANGUL_SYLLABLE: u16 = 4;
pub const ACRONYM: u16 = 5;
pub const PHRASE: u16 = 10;
pub const EMAIL: u16 = 20;
pub const URL: u16 = 21;
pub const US_PHONE: u16 = 22;
pub const INTL_PHONE: u16 = 23;
pub const NUMERIC: u16 = 50;
pub const ORDINAL: u16 = 51;
pub const ROMAN_NUMERAL: u16 = 52;
pub const IDEOGRAPHIC_NUMBER: u16 = 53;
pub const PERIOD: u16 = 100;
pub const EXCLAMATION: u16 = 101;
pub const QUESTION_MARK: u16 = 102;
pub const COMMA: u16 = 103;
pub const COLON: u16 = 104;
pub const SEMICOLON: u16 = 105;
pub const PLUS: u16 = 106;
pub const AMPERSAND: u16 = 107;
pub const AT_SIGN: u16 = 108;
pub const POUND: u16 = 109;
pub const ELLIPSIS: u16 = 110;
pub const DASH: u16 = 111;
pub const BREAKING_DASH: u16 = 112;
pub const HYPHEN: u16 = 113;
pub const PUNCT_OPEN: u16 = 114;
pub const PUNCT_CLOSE: u16 = 115;
pub const DOUBLE_QUOTE: u16 = 119;
pub const SINGLE_QUOTE: u16 = 120;
pub const OPEN_QUOTE: u16 = 121;
pub const CLOSE_QUOTE: u16 = 122;
pub const SLASH: u16 = 124;
pub const BACKSLASH: u16 = 125;
pub const GREATER_THAN: u16 = 126;
pub const LESS_THAN: u16 = 127;
pub const OTHER: u16 = 200;
pub const WHITESPACE: u16 = 300;
pub const NEWLINE: u16 = 301;
pub const INVALID_CHAR: u16 = 500;

/// A token: a byte range of the text and its type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub offset: usize,
    pub len: usize,
    pub kind: u16,
}

pub fn is_word(t: u16) -> bool {
    matches!(t, WORD | ABBREVIATION | ACRONYM | IDEOGRAPHIC_CHAR | HANGUL_SYLLABLE)
}
pub fn is_ideographic(t: u16) -> bool {
    matches!(t, IDEOGRAPHIC_CHAR | HANGUL_SYLLABLE | IDEOGRAPHIC_NUMBER)
}
pub fn is_numeric(t: u16) -> bool {
    matches!(t, NUMERIC | IDEOGRAPHIC_NUMBER)
}
pub fn is_punctuation(t: u16) -> bool {
    (PERIOD..OTHER).contains(&t)
}
pub fn is_special_punctuation(t: u16) -> bool {
    matches!(t, AMPERSAND | PLUS | POUND)
}
pub fn is_special(t: u16) -> bool {
    matches!(t, EMAIL | URL | US_PHONE | INTL_PHONE)
}
