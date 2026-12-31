//! D187: the position of a house number that the data does not have, between its two neighbours in the street
//! (`pelias/interpolation`). The neighbours come from the Index, thus the Artifact has no other file for them.

use analysis::Analyzer;
use index::search as q;
use serde_json::{Map, Value, json};

use crate::Data;
use crate::dedupe::{kind, layer};

/// The start of the id of an address that the data does not have. `/v1/place` calculates it again (pelias/pelias#537).
const ID: &str = "interpolated/";
/// The houses of one street are not farther than this distance from its centre, in km.
const STREET_KM: f64 = 5.0;
/// Two neighbours with a larger distance, in km, are not in the same part of the street.
const GAP_KM: f64 = 1.0;
/// How far a neighbour can be from the number. The second search is for a street with few houses.
const REACH: [u32; 2] = [6, 20];
/// The documents of one search: a building has one document for each of its flats.
const DOCUMENTS: usize = 150;

#[derive(Clone, Debug, PartialEq)]
struct House {
    /// The first and the last number: "12-14" has two.
    numbers: (u32, u32),
    lat: f64,
    lon: f64,
    town: Option<String>,
    zip: Option<String>,
}

pub enum Found {
    /// The data has this house.
    House(Box<Value>),
    /// The latitude and the longitude between two neighbours.
    Between(f64, f64),
}

/// The leading number of "12", "12B" and "12-14", and the end of the range.
fn numbers(text: &str) -> Option<(u32, u32)> {
    let mut parts = text.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).map_while(|p| p.parse().ok());
    let first: u32 = parts.next()?;
    let last = parts.next().filter(|l| text.contains('-') && (first..=first.saturating_add(20)).contains(l));
    Some((first, last.unwrap_or(first)))
}

fn town(p: &Value) -> Option<String> {
    p["parent"]["locality"][0]["id"].as_str().map(str::to_owned)
}

fn zip(p: &Value) -> Option<String> {
    p["address"]["zip"][0].as_str().map(|z| z.to_ascii_lowercase())
}

/// Two houses with one street name can be in two villages: many addresses have no town, but they have a postcode.
fn is_same<T: PartialEq>(a: &Option<T>, b: &Option<T>) -> bool {
    a.is_none() || b.is_none() || a == b
}

/// The point between the two nearest numbers around `number`. The even and the odd numbers are on the two sides of most
/// streets, thus the neighbours with the same parity come first.
fn between(houses: &[House], number: u32, (lat, lon): (f64, f64)) -> Option<(f64, f64)> {
    let pair = |same_side: bool| {
        let side = |h: &&House| !same_side || h.numbers.0 % 2 == number % 2;
        let before = || houses.iter().filter(side).filter(|h| h.numbers.1 < number);
        let after = || houses.iter().filter(side).filter(|h| h.numbers.0 > number);
        before()
            .flat_map(|a| after().map(move |b| (a, b)))
            .filter(|(a, b)| is_same(&a.town, &b.town) && is_same(&a.zip, &b.zip))
            .filter(|(a, b)| q::km(a.lat, a.lon, b.lat, b.lon) <= GAP_KM)
            .min_by(|x, y| {
                let key = |(a, b): &(&House, &House)| (b.numbers.0 - a.numbers.1, q::km(lat, lon, a.lat, a.lon));
                let (x, y) = (key(x), key(y));
                x.0.cmp(&y.0).then(x.1.total_cmp(&y.1))
            })
    };
    let (a, b) = pair(true).or_else(|| pair(false))?;
    let ratio = f64::from(number - a.numbers.1) / f64::from(b.numbers.0 - a.numbers.1);
    // At this distance, a straight line and a great circle are the same.
    Some((a.lat + (b.lat - a.lat) * ratio, a.lon + (b.lon - a.lon) * ratio))
}

/// The house `number` of the street `street` of `p`, in its town. `code` is the postcode of the text.
pub fn find(data: &Data, clean: &Map<String, Value>, street: &str, p: &Value, code: Option<&str>, number: &str) -> Option<Found> {
    // The first house of "68C-70".
    let (text, number) = (number.split('-').next()?.trim(), numbers(number)?.0);
    let (lat, lon) = (p["center"][1].as_f64()?, p["center"][0].as_f64()?);
    let (in_town, in_zip) = (town(p), code.map(str::to_ascii_lowercase).or_else(|| zip(p)));
    let mut only: Map<String, Value> = clean.iter().filter(|(k, _)| k.as_str() == "sources").map(|(k, v)| (k.clone(), v.clone())).collect();
    only.insert("layers".into(), json!(["address"]));
    only.insert("querySize".into(), json!(DOCUMENTS));
    let near = q::Geo { circle: Some((lat, lon, STREET_KM)), ..crate::search::geo(&Map::new(), 1.0, 1.0, STREET_KM) };
    for reach in REACH {
        let around: Vec<String> = (number.saturating_sub(reach).max(1)..=number.saturating_add(reach)).map(|n| n.to_string()).collect();
        let found = crate::search::places(data, &only, &near, |schema| {
            let must = vec![q::phrase(schema, "address_street", Analyzer::Query, street, 0, 1.0), q::terms(schema, "address_number", &around)];
            crate::search::query(must, Vec::new(), crate::search::filters(data, schema, &only))
        });
        let mut houses = Vec::new();
        for (_, p) in found {
            let house = || {
                let numbers = numbers(p["address"]["number"][0].as_str()?)?;
                Some(House { numbers, lat: p["center"][1].as_f64()?, lon: p["center"][0].as_f64()?, town: town(&p), zip: zip(&p) })
            };
            // The next town can have a street with the same name.
            let Some(house) = house().filter(|h| is_same(&h.town, &in_town) && is_same(&h.zip, &in_zip)) else { continue };
            houses.push((house, p));
        }
        let km = |h: &House| q::km(lat, lon, h.lat, h.lon);
        // "68C" is not "68A".
        let other_letter = |p: &Value| p["address"]["number"][0].as_str().is_none_or(|n| !n.eq_ignore_ascii_case(text));
        let same = houses
            .iter()
            .filter(|(h, _)| (h.numbers.0..=h.numbers.1).contains(&number))
            .min_by(|a, b| other_letter(&a.1).cmp(&other_letter(&b.1)).then(km(&a.0).total_cmp(&km(&b.0))));
        if let Some((_, p)) = same {
            return Some(Found::House(Box::new(p.clone())));
        }
        let houses: Vec<House> = houses.into_iter().map(|h| h.0).collect();
        if let Some((lat, lon)) = between(&houses, number, (lat, lon)) {
            return Some(Found::Between(lat, lon));
        }
    }
    None
}

/// The house `number` in the street of `p`, which is this street, or a house or a venue of it.
fn in_street(data: &Data, clean: &Map<String, Value>, p: &Value, code: Option<&str>, number: &str) -> Option<Value> {
    let street = if layer(p) == "street" { &p["name"]["default"][0] } else { &p["address"]["street"][0] }.as_str()?;
    let (lat, lon) = match find(data, clean, street, p, code, number)? {
        Found::House(p) => return Some(*p),
        Found::Between(lat, lon) => (lat, lon),
    };
    // The other characters are separators of a gid, or of a list of them.
    let number = if number.chars().all(|c| c.is_alphanumeric() || c == '-') { number.to_owned() } else { numbers(number)?.0.to_string() };
    let code = code.filter(|c| c.chars().all(|c| c.is_alphanumeric() || " -".contains(c))).unwrap_or("");
    let mut gid = p["gid"].as_str()?.splitn(3, ':');
    let (source, base, id) = (gid.next()?, gid.next()?, gid.next()?);
    // Not the other fields: the category or the phone number of a venue is not for this house.
    let mut house = json!({
        "gid": format!("{source}:address:{ID}{number}/{code}/{base}/{id}"),
        "name": { "default": [format!("{number} {street}")] },
        "address": { "street": [street], "number": [number] },
        "center": [lon, lat],
        "parent": p["parent"],
    });
    if p["address"]["zip"].is_array() {
        house["address"]["zip"] = p["address"]["zip"].clone();
    }
    Some(house)
}

/// If this Place is not in the data.
pub fn is_estimate(p: &Value) -> bool {
    p["gid"].as_str().and_then(|g| g.splitn(3, ':').nth(2)).is_some_and(|id| id.starts_with(ID))
}

/// Puts the house of the text in place of its street, if the first Place is only the street, or another house or a venue of it.
pub fn first(data: &Data, clean: &Map<String, Value>, parsed: &Map<String, Value>, places: &mut [Value]) {
    let part = |k: &str| parsed.get(k).and_then(Value::as_str).filter(|v| !v.is_empty());
    let (Some(number), Some(street), Some(p)) = (part("housenumber"), part("street"), places.first_mut()) else { return };
    let layers = crate::search::strings(clean, "layers");
    if crate::is_late() || !layers.is_empty() && !layers.iter().any(|l| l == "address") {
        return;
    }
    let other = match (kind(layer(p)), numbers(number)) {
        ("street", Some(_)) => true,
        ("address", Some((n, _))) => p["address"]["number"][0].as_str().and_then(numbers).is_some_and(|(a, b)| !(a..=b).contains(&n)),
        ("venue", Some(_)) => {
            let words = |s: &str| q::tokens(Analyzer::Query, s).into_iter().map(|t| t.1).collect::<Vec<_>>();
            part("query").is_none() && p["address"]["street"][0].as_str().is_some_and(|s| words(s) == words(street))
        }
        _ => false,
    };
    if other && let Some(house) = in_street(data, clean, p, part("postalcode"), number) {
        *p = house;
    }
}

/// The gid of the street of an estimate, the number, and the postcode of the text or "".
pub fn street_of(gid: &str) -> Option<(String, String, String)> {
    let mut parts = gid.splitn(3, ':');
    let (source, _, id) = (parts.next()?, parts.next()?, parts.next()?.strip_prefix(ID)?);
    let mut parts = id.splitn(4, '/');
    let (number, code, base, id) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    Some((format!("{source}:{base}:{id}"), number.to_owned(), code.to_owned()))
}

/// The estimate again, for `/v1/place`.
pub fn place(data: &Data, street: &Value, number: &str, code: &str) -> Option<Value> {
    in_street(data, &Map::new(), street, Some(code).filter(|c| !c.is_empty()), number)
}

/// Pelias keeps the confidence of the street.
pub fn mark(f: &mut Value) {
    f["properties"]["match_type"] = json!("interpolated");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn house(number: &str, lat: f64, town: Option<&str>) -> House {
        House { numbers: numbers(number).unwrap(), lat, lon: 6.0, town: town.map(str::to_owned), zip: None }
    }

    #[test]
    fn numbers_of_a_house() {
        assert_eq!(numbers("12B"), Some((12, 12)));
        assert_eq!(numbers("12-14"), Some((12, 14)));
        assert_eq!(numbers("12-3"), Some((12, 12)));
        assert_eq!(numbers("12/14"), Some((12, 12)));
        assert_eq!(numbers("bis"), None);
    }

    #[test]
    fn point_between_the_neighbours() {
        let at = |houses: &[House], n| between(houses, n, (49.0, 6.0)).map(|p| (p.0 * 1e6).round() / 1e6);
        // The other side of the street is nearer in numbers, but it is not the correct side.
        let street = [house("10", 49.0, None), house("13", 49.005, None), house("15", 49.006, None), house("18", 49.004, None)];
        assert_eq!(at(&street, 14), Some(49.002));
        // Only one side has numbers.
        assert_eq!(at(&[house("13", 49.0, None), house("15", 49.002, None)], 14), Some(49.001));
        assert_eq!(at(&[house("12-14", 49.0, None), house("18", 49.004, None)], 16), Some(49.002));
        // The number is after the last house, the neighbours are too far, or they are in two towns.
        assert_eq!(at(&street, 40), None);
        assert_eq!(at(&[house("10", 49.0, None), house("14", 49.1, None)], 12), None);
        assert_eq!(at(&[house("10", 49.0, Some("1")), house("14", 49.001, Some("2"))], 12), None);
    }

    #[test]
    fn gid_of_an_estimate() {
        let street = |g: &str| street_of(g);
        let some = |a: &str, b: &str, c: &str| Some((a.to_owned(), b.to_owned(), c.to_owned()));
        assert_eq!(street("openstreetmap:address:interpolated/12B/L-9999/street/way/5"), some("openstreetmap:street:way/5", "12B", "L-9999"));
        assert_eq!(street("openaddresses:address:interpolated/7//address/be/x:ab"), some("openaddresses:address:be/x:ab", "7", ""));
        assert_eq!(street("openstreetmap:address:way/5"), None);
        assert!(is_estimate(&json!({ "gid": "openstreetmap:address:interpolated/12/street/way/5" })));
    }
}
