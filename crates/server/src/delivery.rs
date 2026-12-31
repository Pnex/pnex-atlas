//! D178: the parts of a postal address that the Index does not have: the flat, the floor, the PO box, "c/o" and the name of the
//! company. libpostal can read "Apt 4, 1 Kenseckerhaff" as the number 4. If the search does not find the address of the text, it
//! searches again without these parts.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

static PARTS: LazyLock<Regex> = LazyLock::new(|| {
    let floor = r"\d{1,2}\s*(?:\.|er|e|ère|ème|eme|st|nd|rd|th)?\s*(?:étage|etage|floor|stock|og|verdieping)";
    let unit = r"(?:apt|app|appt|appartement|apartment|wohnung|whg|unit|suite|flat|bte|bo[iî]te|bus|box|bât|bat|b[âa]timent|building|porte|door|étage|etage|floor|stock)\.?\s*(?:n[°o]\.?\s*)?(?:\d{1,4}\p{L}?|\p{L})";
    let post = r"(?:b\.?\s?p\.?|p\.?\s?o\.?\s?box|postfach|postbus|bo[iî]te postale)\s*\d+";
    Regex::new(&format!(r"(?i)(^|[\s,(])(?:{floor}|{unit}|{post})\b")).expect("valid regex")
});
/// "36/4": the house 36, then the door or the box.
static DOOR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b((\d{1,4})\p{L}?)\s?/\s?\d{1,4}\b").expect("valid regex"));

/// "10-14": the houses 10 to 14, if the Index does not have this number.
static RANGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(^|[\s,])((\d{1,4})\p{L}?)\s?-\s?(\d{1,4})\p{L}?([\s,]|$)").expect("valid regex"));
/// "37-12 82nd Street" and the postcode "00-950" are not a range.
const LONGEST_RANGE: u32 = 30;

/// "Grand-Duché de Luxembourg": libpostal knows the short name of the country only.
static COUNTRY: LazyLock<Regex> = LazyLock::new(|| {
    let title = r"grand[- ]duch[ée] (?:de|du)|grand[- ]duchy of|gro(?:ß|ss)herzogtum|groussherzogtum|royaume (?:de|du)|kingdom of|koninkrijk|königreich|bundesrepublik|(?:république|republic) (?:de|du|of)";
    Regex::new(&format!(r"(?i),\s*(?:{title})\s+(\p{{L}}[\p{{L}} -]*)$")).expect("valid regex")
});

/// "r. de Dalheim": the synonyms of the Index have "r", not "r.".
static SHORT_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(^|[\s,])(\p{L}{1,5})\.").expect("valid regex"));

/// The first word of the street, after the number or a comma. shortcut: only the words that the synonyms of Pelias do not have and
/// that a measure showed; put them in `custom_street` when a new Index is built, if there are more.
static STREET_WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(^|,\s*|\d\p{L}?\s+|\d\s(?:bis|ter)\s+)(r|q|chem)(?:\.\s*|\s+)(\p{L})").expect("valid regex"));

/// "10 r. de Mersch" is "10 rue de Mersch".
pub fn full_street(text: &str) -> Option<String> {
    let full = STREET_WORD.replace(text, |c: &regex::Captures| {
        let word = match c[2].to_lowercase().as_str() {
            "r" => "rue",
            "q" => "quai",
            _ => "chemin",
        };
        format!("{}{word} {}", &c[1], &c[3])
    });
    (full != text).then(|| full.into_owned())
}

/// The text without these parts, and if the response is less sure: a name before the address or the end of a range is absent.
pub fn shorter(text: &str) -> Option<(String, bool)> {
    let clean = COUNTRY.replace(text, ", $1");
    let clean = PARTS.replace_all(&clean, "$1");
    let clean = DOOR.replace_all(&clean, "$1");
    let mut range = false;
    let clean = RANGE.replace(&clean, |c: &regex::Captures| {
        let (first, last): (u32, u32) = (c[3].parse().unwrap_or(0), c[4].parse().unwrap_or(0));
        range = (first..=first + LONGEST_RANGE).contains(&last);
        if range { format!("{}{}{}", &c[1], &c[2], &c[5]) } else { c[0].to_owned() }
    });
    let clean = SHORT_WORD.replace_all(&clean, "$1$2 ");
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut parts: Vec<&str> = clean.split(',').map(str::trim).filter(|p| p.chars().any(char::is_alphanumeric)).collect();
    // "Muller Sàrl, 3 Bënzert, 7410 Mersch": the street and the city must stay after the name.
    let has_number = |p: &&str| p.chars().any(|c| c.is_ascii_digit());
    let street = parts.iter().position(|p| has_number(p) && p.chars().filter(|c| c.is_alphabetic()).count() >= 3).unwrap_or(0);
    let named = street > 0 && street + 1 < parts.len() && !parts[..street].iter().any(has_number);
    if named {
        parts.drain(..street);
    }
    let changed = named || clean != text;
    (changed && !parts.is_empty()).then(|| (parts.join(", "), named || range))
}

/// If the first Feature is the address of the text, or a venue that the text names.
pub fn is_found(text: &str, feature: &Value) -> bool {
    let p = &feature["properties"];
    let confidence = p["confidence"].as_f64().unwrap_or(0.0);
    match p["layer"].as_str() {
        Some("venue") => confidence >= 0.8,
        // "4 Sauertalstraße" is not the answer to "36/4 Sauertalstraße".
        Some("address") => {
            let house = DOOR.captures(text).map(|c| c[2].to_owned());
            let number = p["housenumber"].as_str().unwrap_or("");
            confidence >= 1.0 && house.is_none_or(|h| number.split(|c: char| !c.is_ascii_digit()).any(|n| n == h))
        }
        _ => false,
    }
}

/// The response of the shorter text for the text of the client. A name that is absent from the address lowers its confidence, as
/// in D154.
pub fn answer(body: &mut Value, text: &str, named: bool) {
    body["geocoding"]["query"]["text"] = json!(text);
    for f in body["features"].as_array_mut().into_iter().flatten().filter(|_| named) {
        let p = &mut f["properties"];
        if p["confidence"].as_f64().unwrap_or(0.0) > 0.8 {
            p["confidence"] = json!(0.8);
            p["match_type"] = json!("fallback");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_parts_that_the_index_does_not_have() {
        let short = |t: &str| shorter(t).unwrap_or_else(|| panic!("{t}"));
        for t in [
            "Apt 4, 1 Rue X, 6246 Bech",
            "1 Rue X app. 4, 6246 Bech",
            "1 Rue X, appartement 4B, 6246 Bech",
            "1 Rue X bte 4, 6246 Bech",
            "1 Rue X boîte n° 4, 6246 Bech",
            "1/4 Rue X, 6246 Bech",
            "1 Rue X, 2e étage, 6246 Bech",
            "1 Rue X, 2. Stock, 6246 Bech",
            "1 Rue X, bâtiment B, 6246 Bech",
            "1 Rue X, B.P. 123, 6246 Bech",
            "1 Rue X, Boîte postale 123, 6246 Bech",
        ] {
            assert_eq!(short(t), ("1 Rue X, 6246 Bech".to_owned(), false), "{t}");
        }
        assert_eq!(short("68C/4 Rue X, 6246 Bech").0, "68C Rue X, 6246 Bech");
        assert_eq!(short("1 Rue X, 6246 Bech, Grand-Duché de Luxembourg").0, "1 Rue X, 6246 Bech, Luxembourg");
        assert_eq!(short("10-14 Rue X, 6246 Bech"), ("10 Rue X, 6246 Bech".to_owned(), true));
        assert_eq!(short("Rue X 68C - 68D, 6246 Bech").0, "Rue X 68C, 6246 Bech");
        assert_eq!(shorter("37-12 82nd Street, 00-950 Bech"), None);
        assert_eq!(short("1 r. de X, 6246 Bech").0, "1 r de X, 6246 Bech");
        assert_eq!(short("1 r.de X, 6246 St. Bech").0, "1 r de X, 6246 St Bech");
        assert_eq!(short("c/o Muller, 1 Rue X, 6246 Bech"), ("1 Rue X, 6246 Bech".to_owned(), true));
        assert_eq!(short("Muller Sàrl, Apt 4, 1 Rue X, 6246 Bech"), ("1 Rue X, 6246 Bech".to_owned(), true));
        // The first part is the street, or there is nothing to remove.
        for t in ["Rue X, 12, 6246 Bech", "Rue X, 6246 Bech", "Rue X, Bech", "1 Rue X, 6246 Bech", "12 Rue du Bus, Bech", "Boxmeer", "1 Rue de la Porte Neuve"]
        {
            assert_eq!(shorter(t), None, "{t}");
        }
    }

    #[test]
    fn the_full_word_of_the_street() {
        let full = |t: &str| full_street(t).unwrap_or_default();
        assert_eq!(full("10A r. de Mersch, 8293 Kehlen"), "10A rue de Mersch, 8293 Kehlen");
        assert_eq!(full("3, Q. de la Moselle"), "3, quai de la Moselle");
        assert_eq!(full("5 bis chem.des Dames"), "5 bis chemin des Dames");
        for t in ["10 Avenue R. Schuman, Bech", "10 Rue X", "Rue X 3 R", "R2 Kehlen"] {
            assert_eq!(full_street(t), None, "{t}");
        }
    }

    #[test]
    fn the_address_of_the_text() {
        let f = |layer: &str, number: &str, c: f64| json!({ "properties": { "layer": layer, "housenumber": number, "confidence": c } });
        assert!(
            is_found("36/4 Rue X", &f("address", "36", 1.0))
                && is_found("36C/4 Rue X", &f("address", "36C", 1.0))
                && is_found("36/4 Rue X", &f("address", "36/4", 1.0))
        );
        assert!(!is_found("36/4 Rue X", &f("address", "4", 1.0)) && !is_found("1 Rue X", &f("address", "1", 0.8)));
        assert!(is_found("BIL, 1 Rue X", &f("venue", "", 0.8)) && !is_found("Mersch", &f("locality", "", 1.0)));
    }
}
