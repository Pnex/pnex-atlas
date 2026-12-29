//! The JS and lodash value rules that the import uses on WOF properties.
//! WOF encodes some numbers as strings, so each rule must give the JS result for both.

use serde_json::Value;

/// JS truthiness (`if (v)`, `a || b`).
pub(crate) fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// The first truthy value of `a || b`.
pub(crate) fn or<'a>(a: Option<&'a Value>, b: Option<&'a Value>) -> Option<&'a Value> {
    if truthy(a) { a } else { b }
}

/// JS `String.prototype.trim` white space.
pub(crate) fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}'
    )
}

pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// lodash `_.toNumber`.
pub(crate) fn to_number(v: Option<&Value>) -> f64 {
    match v {
        None => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => string_to_number(s),
        // shortcut: arrays and objects give NaN, lodash converts `[5]` to 5; WOF has none in these keys.
        Some(_) => f64::NAN,
    }
}

/// JS `Number(string)`.
fn string_to_number(s: &str) -> f64 {
    let t = js_trim(s);
    if t.is_empty() {
        return 0.0;
    }
    for (prefix, radix) in [("0x", 16), ("0X", 16), ("0b", 2), ("0B", 2), ("0o", 8), ("0O", 8)] {
        if let Some(digits) = t.strip_prefix(prefix) {
            return u64::from_str_radix(digits, radix).map_or(f64::NAN, |n| n as f64);
        }
    }
    match t.trim_start_matches(['+', '-']) {
        "Infinity" => {
            return if t.starts_with('-') { f64::NEG_INFINITY } else { f64::INFINITY };
        }
        // Rust also reads "inf" and "nan", JS does not.
        u if u.chars().any(|c| c.is_ascii_alphabetic() && c != 'e' && c != 'E') => {
            return f64::NAN;
        }
        _ => {}
    }
    t.parse::<f64>().unwrap_or(f64::NAN)
}

/// lodash `_.toFinite`.
pub(crate) fn to_finite(v: Option<&Value>) -> f64 {
    let n = to_number(v);
    if n.is_nan() {
        0.0
    } else if n.is_infinite() {
        f64::MAX.copysign(n)
    } else {
        n
    }
}

/// lodash `_.toInteger`.
pub(crate) fn to_integer(v: Option<&Value>) -> i64 {
    to_finite(v).trunc() as i64
}

/// `_.isFinite(_.toNumber(v))` with a non-empty `_.trim(v)`: `isFiniteNumber` of `wof.js`.
pub(crate) fn is_finite_number(v: Option<&Value>) -> bool {
    !to_js_string(v).trim_matches(is_js_space).is_empty() && to_number(v).is_finite()
}

/// lodash `_.toString` (`null` and `undefined` give "").
pub(crate) fn to_js_string(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

/// JS `parseInt(v, 10)` (`None` is NaN).
pub(crate) fn parse_int(v: &Value) -> Option<i64> {
    let s = match v {
        Value::Number(n) => {
            return n.as_i64().or_else(|| n.as_f64().filter(|f| f.abs() < 1e21).map(|f| f.trunc() as i64));
        }
        Value::String(s) => s.as_str(),
        _ => return None,
    };
    let t = s.trim_start_matches(is_js_space);
    let (neg, digits) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let end = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
    let n: i64 = digits[..end].parse().ok()?;
    Some(if neg { -n } else { n })
}

/// JS `parseFloat` (`None` is NaN).
pub(crate) fn parse_float(s: &str) -> Option<f64> {
    let t = s.trim_start_matches(is_js_space);
    let body = t.trim_start_matches(['+', '-']);
    if body.starts_with("Infinity") {
        return Some(if t.starts_with('-') { f64::NEG_INFINITY } else { f64::INFINITY });
    }
    // The longest prefix that is a decimal literal.
    let b = t.as_bytes();
    let mut i = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    let start_digits = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let mut seen_digit = i > start_digits;
    if i < b.len() && b[i] == b'.' {
        let mut j = i + 1;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        seen_digit |= j > i + 1;
        i = j;
    }
    if !seen_digit {
        return None;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut j = i + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            j += 1;
        }
        let k = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j > k {
            i = j;
        }
    }
    t[..i].parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers_as_js() {
        assert_eq!(to_integer(Some(&json!("123"))), 123);
        assert_eq!(to_integer(Some(&json!(12.9))), 12);
        assert_eq!(to_integer(Some(&json!("abc"))), 0);
        assert_eq!(to_integer(None), 0);
        assert!(is_finite_number(Some(&json!("50.1"))));
        assert!(!is_finite_number(Some(&json!(""))));
        assert!(!is_finite_number(Some(&json!("inf"))));
        assert_eq!(parse_int(&json!(" 12abc")), Some(12));
        assert_eq!(parse_int(&json!("abc")), None);
        assert_eq!(parse_float("1.5abc"), Some(1.5));
        assert_eq!(parse_float(".5"), Some(0.5));
        assert_eq!(parse_float("x"), None);
    }
}
