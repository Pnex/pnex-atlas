//! OpenStreetMap PBF -> venue and address Places.
//!
//! Port of `pelias/openstreetmap` (`stream/importPipeline.js` and its streams, `config/*`,
//! `schema/*`) on top of the pbf2json port (`pbf.rs`). The street layer (`pelias/polylines`)
//! is a separate Stage.

pub mod communes;
pub mod names;
pub mod pbf;
pub mod streets;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::LazyLock;

use admin::AdminIndex;
use geo_types::{Point, Rect, coord};
use model::post::{add_alias, set_first};
use model::{AddressParts, Gid, Layer, LicenseFamily, Place};
use pbf::{Pattern, Record, parse_pattern};

/// `config/features.js`: the address tags, then the venue tags.
const ADDRESS_TAGS: &[&str] = &["addr:housenumber+addr:street", "addr:housenumber+addr:place"];
const VENUE_TAGS: &[&str] = &[
    "amenity+name",
    "building+name",
    "shop+name",
    "office+name",
    "public_transport+name",
    "cuisine+name",
    "railway~station+name",
    "railway~tram_stop+name",
    "railway~halt+name",
    "railway~subway_entrance+name",
    "railway~train_station_entrance+name",
    "highway~pedestrian+area~yes+name",
    "place~square+name",
    "sport+name",
    "natural+name",
    "tourism+name",
    "leisure+name",
    "historic+name",
    "man_made+name",
    "landuse+name",
    "waterway+name",
    "aerialway+name",
    "craft+name",
    "military+name",
    "aeroway~terminal+name",
    "aeroway~aerodrome+name",
    "aeroway~helipad+name",
    "aeroway~airstrip+name",
    "aeroway~heliport+name",
    "aeroway~spaceport+name",
    "aeroway~landing_strip+name",
    "aeroway~airfield+name",
    "aeroway~airport+name",
    "brand+name",
    "healthcare+name",
];

/// `schema/name_osm.js`.
const NAME_KEYS: &[&str] = &["name", "loc_name", "alt_name", "short_name"];

/// `schema/address_*.js`: OSM key -> address part.
const ADDRESS_KEYS: &[(&str, &str)] = &[
    ("tiger:zip_left", "zip"),
    ("tiger:zip_right", "zip"),
    ("postal_code", "zip"),
    ("naptan:Street", "street"),
    ("addr:housename", "name"),
    ("addr:housenumber", "number"),
    ("addr:street", "street"),
    ("addr:postcode", "zip"),
];

/// `config/addendum_whitelist.js`.
const ADDENDUM_KEYS: &[&str] = &[
    "wheelchair",
    "iata",
    "icao",
    "wikidata",
    "wikipedia",
    "operator",
    "brand",
    "website",
    "phone",
    "opening_hours",
    "opening_hours:covid19",
    "delivery:covid19",
    "safety:mask:covid19",
];

/// `config/localized_name_keys.js`: the ISO 639-1 codes of the npm package `iso-639-3` 1.2.0 (MIT).
static LANGS: LazyLock<Vec<String>> = LazyLock::new(|| serde_json::from_str(include_str!("data/localized_name_keys.json")).unwrap());

type CategoryMap = Vec<(String, Vec<(String, Vec<String>)>)>;
type PopularityMap = Vec<(String, i64, Vec<(String, i64)>)>;

/// `config/category_map.js` (MIT), as `[key, [[value, [categories]]]]` in the source order. We added `transport:metro`.
static CATEGORIES: LazyLock<CategoryMap> = LazyLock::new(|| serde_json::from_str(include_str!("data/category_map.json")).unwrap());

/// `config/popularity_map.js` (MIT), as `[key, key score, [[value, score]]]`.
static POPULARITY: LazyLock<PopularityMap> = LazyLock::new(|| serde_json::from_str(include_str!("data/popularity_map.json")).unwrap());

/// The tag patterns that pbf2json extracts.
pub fn patterns() -> Vec<Pattern> {
    ADDRESS_TAGS.iter().chain(VENUE_TAGS).map(|p| parse_pattern(p)).collect()
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Stats {
    pub records: u64,
    pub venues: u64,
    pub addresses: u64,
}

/// Reads one PBF file and gives each venue and address Place to `emit`, in the pbf2json order. The Node cache is in `dir`.
pub fn read(path: &Path, dir: &Path, admin: &AdminIndex, mut emit: impl FnMut(Place) + Send) -> Result<Stats, osmpbf::Error> {
    let mut stats = Stats::default();
    let to_places = |rec: Record| {
        let city = rec.tags.get("addr:city").cloned().unwrap_or_default();
        let mut out = documents(rec);
        for p in &mut out {
            p.parent = admin.hierarchy(p.center.x(), p.center.y(), p.layer());
            model::set_source_city(&mut p.parent, &city);
            model::post::apply(p);
            if p.address.as_ref().is_some_and(is_empty) {
                p.address = None;
            }
        }
        out
    };
    let mut on_places = |out: Vec<Place>| {
        for p in out {
            match p.layer() {
                Layer::Address => stats.addresses += 1,
                _ => stats.venues += 1,
            }
            emit(p);
        }
    };
    let mut batch = Vec::with_capacity(crate::par::BATCH);
    let mut records = 0;
    pbf::read(path, dir, &patterns(), |rec| {
        records += 1;
        batch.push(rec);
        if batch.len() == crate::par::BATCH {
            crate::par::ordered(batch.drain(..), to_places, &mut on_places);
        }
    })?;
    crate::par::ordered(batch.into_iter(), to_places, &mut on_places);
    stats.records = records;
    Ok(stats)
}

fn is_empty(a: &AddressParts) -> bool {
    [&a.name, &a.number, &a.street, &a.cross_street, &a.unit, &a.zip].iter().all(|v| v.is_empty())
}

/// `_.trim(str, '#$%^*<>-=_{};:",./?\t\n\' ')`.
fn clean_string(s: &str) -> &str {
    s.trim_matches(|c| "#$%^*<>-=_{};:\",./?\t\n' ".contains(c))
}

/// `parseSemicolonDelimitedValues`.
fn semicolon_values(s: &str) -> Vec<&str> {
    s.split(';').map(str::trim).filter(|v| !v.is_empty()).collect()
}

/// The first match of `/\bword\b/i` replaced (ASCII word boundaries, ASCII case).
fn replace_word_ci(s: &str, word: &str, with: &str) -> String {
    let w = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
    let lower = s.to_ascii_lowercase();
    for (i, _) in lower.match_indices(word) {
        if !w(s[..i].chars().last()) && !w(s[i + word.len()..].chars().next()) {
            return format!("{}{with}{}", &s[..i], &s[i + word.len()..]);
        }
    }
    s.to_owned()
}

fn address_part<'a>(a: &'a mut AddressParts, label: &str) -> &'a mut Vec<String> {
    match label {
        "name" => &mut a.name,
        "number" => &mut a.number,
        "street" => &mut a.street,
        _ => &mut a.zip,
    }
}

/// A scalar Pelias value: a list with exactly one value.
fn scalar(v: &[String]) -> Option<&str> {
    match v {
        [one] => Some(one),
        _ => None,
    }
}

/// `document_constructor.js` + `addresses_without_street.js` + `tag_mapper.js` +
/// `address_extractor.js` + `category_mapper.js` + `addendum_mapper.js` + `popularity_mapper.js`.
fn documents(rec: Record) -> Vec<Place> {
    let mut tags = rec.tags;
    let source_id = format!("{}/{}", rec.kind.as_str(), rec.id);
    let round6 = |x: f64| format!("{x:.6}").parse::<f64>().unwrap_or(x);
    let (lat, lon) = (round6(rec.centroid.0), round6(rec.centroid.1));
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return Vec::new(); // document_constructor: setCentroid throws
    }
    let bbox = match rec.bounds {
        Some([n, s, e, w]) => {
            if ![n, s].iter().all(|v| (-90.0..=90.0).contains(v)) || ![e, w].iter().all(|v| (-180.0..=180.0).contains(v)) {
                return Vec::new(); // document_constructor: setBoundingBox throws
            }
            Some(Rect::new(coord! { x: w, y: s }, coord! { x: e, y: n }))
        }
        None => None,
    };

    // addresses_without_street.js
    if tags.contains_key("addr:housenumber") {
        let street = tags.get("addr:street").map(|s| s.trim()).unwrap_or_default();
        let place = tags.get("addr:place").map(|s| s.trim().to_owned()).unwrap_or_default();
        if street.is_empty() && !place.is_empty() {
            tags.insert("addr:street".into(), place);
        }
    }

    // tag_mapper.js: the keys in sorted order, as in the pbf2json JSON.
    let mut names: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut address = AddressParts::default();
    for (key, value) in &tags {
        if let Some(lang) = key.strip_prefix("name:").filter(|s| !s.is_empty()).map(str::to_lowercase)
            && LANGS.contains(&lang)
        {
            for (i, v) in semicolon_values(value).into_iter().enumerate() {
                let list = names.entry(lang.clone()).or_default();
                if i == 0 { set_first(list, v) } else { add_alias(list, v) }
            }
        } else if NAME_KEYS.contains(&key.as_str()) {
            for (i, v) in semicolon_values(clean_string(value)).into_iter().enumerate() {
                let list = names.entry("default".into()).or_default();
                if key == "name" && i == 0 { set_first(list, v) } else { add_alias(list, v) }
            }
        } else if let Some(&(_, label)) = ADDRESS_KEYS.iter().find(|(k, _)| k == key) {
            let v = clean_string(value);
            if !v.is_empty() {
                let v = if label == "street" {
                    let mut s = v.to_owned();
                    for (word, abbr) in [("northwest", "NW"), ("northeast", "NE"), ("southwest", "SW"), ("southeast", "SE")] {
                        s = replace_word_ci(&s, word, abbr);
                    }
                    s
                } else if label == "zip" {
                    // "75001;75002": the first postcode, not the two as one (pelias/postal-cities#13).
                    semicolon_values(v).first().map_or(v, |z| z).to_owned()
                } else {
                    v.to_owned()
                };
                set_first(address_part(&mut address, label), &v);
            }
        }
    }
    names.retain(|_, v| !v.is_empty());

    let mut iata_allowed = true;
    if !names.contains_key("default") {
        let en = names.get("en").and_then(|v| scalar(v)).map(str::to_owned);
        let preferred: Vec<String> = ["official_name", "int_name", "nat_name", "reg_name"]
            .iter()
            .flat_map(|k| tags.get(*k).map(|v| semicolon_values(v)).unwrap_or_default())
            .map(str::to_owned)
            .chain(en.iter().flat_map(|e| semicolon_values(e)).map(str::to_owned))
            .collect();
        if let Some(first) = preferred.first() {
            set_first(names.entry("default".into()).or_default(), first);
        } else {
            let two: Vec<&String> = names.keys().filter(|k| k.chars().count() == 2).collect();
            if let [only] = two.as_slice() {
                match scalar(&names[*only]).map(str::to_owned) {
                    Some(v) => set_first(names.entry("default".into()).or_default(), &v),
                    None => iata_allowed = false, // setName throws on an array: the rest of tag_mapper is skipped
                }
            }
        }
        names.retain(|_, v| !v.is_empty());
    }
    if iata_allowed
        && (tags.contains_key("aerodrome") || tags.contains_key("aeroway"))
        && let Some(iata) = tags.get("iata").map(|v| clean_string(v)).filter(|v| !v.is_empty())
    {
        let list = names.entry("default".into()).or_default();
        add_alias(list, iata);
        add_alias(list, &format!("{iata} Airport"));
    }

    let base = |layer: Layer, id: String| Place {
        gid: Gid { source: "openstreetmap".into(), layer, id },
        name: BTreeMap::new(),
        address: None,
        center: Point::new(lon, lat),
        bbox: None,
        parent: Default::default(),
        popularity: 0,
        population: 0,
        category: Vec::new(),
        addendum: Default::default(),
        license: "ODbL-1.0".into(),
        family: LicenseFamily::Odbl,
    };

    // address_extractor.js
    let mut out = Vec::new();
    let numbers: Vec<String> = scalar(&address.number).map(|n| semicolon_values(n).into_iter().map(str::to_owned).collect()).unwrap_or_default();
    if let (Some(number), Some(street)) = (scalar(&address.number), scalar(&address.street))
        && !number.is_empty()
        && !street.is_empty()
    {
        for (i, streetno) in numbers.iter().enumerate() {
            let id = if i == 0 { source_id.clone() } else { format!("{source_id}/{i}") };
            let mut p = base(Layer::Address, id);
            set_first(p.name.entry("default".into()).or_default(), &format!("{streetno} {street}"));
            p.name.retain(|_, v| !v.is_empty());
            let mut a = AddressParts::default();
            for (label, v) in [("name", &address.name), ("number", &address.number), ("street", &address.street), ("zip", &address.zip)] {
                if let Some(v) = scalar(v).filter(|v| !v.trim().is_empty()) {
                    set_first(address_part(&mut a, label), v);
                }
            }
            set_first(&mut a.number, streetno);
            p.address = Some(a);
            out.push(p);
        }
    }
    // A radio antenna is not a venue: the Empire State Building gave only radio stations in reverse (pelias/openstreetmap#524).
    // A tower that is also for tourists or with an amenity (Tour Eiffel, Fernsehturm) stays.
    let tag = |k: &str| tags.get(k).map(String::as_str);
    let antenna = matches!(tag("man_made"), Some("mast" | "antenna"))
        || (tag("man_made") == Some("tower") && matches!(tag("tower:type"), Some("communication" | "radio" | "transmission")));
    if antenna && tag("tourism").is_none() && tag("amenity").is_none() {
        names.remove("default");
    }
    if names.contains_key("default") {
        let mut a = address;
        if numbers.len() > 1 {
            set_first(&mut a.number, &numbers[0]);
        }
        let mut p = base(Layer::Venue, source_id);
        p.name = names;
        p.address = Some(a);
        p.bbox = bbox;
        out.push(p);
    }

    for p in &mut out {
        if p.layer() != Layer::Address {
            add_categories(p, &tags);
        }
        let addendum: serde_json::Map<String, serde_json::Value> = ADDENDUM_KEYS
            .iter()
            .filter_map(|k| tags.get(*k).map(|v| (k.to_string(), v.trim())))
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| (k, serde_json::Value::String(v.to_owned())))
            .collect();
        if !addendum.is_empty() {
            p.addendum.insert("osm".into(), serde_json::Value::Object(addendum).to_string());
        }
        p.popularity = popularity(p.layer(), &tags);
    }
    out
}

/// `category_mapper.js`: `*` first, then the matching value; lowercase, unique.
fn add_categories(p: &mut Place, tags: &BTreeMap<String, String>) {
    for (key, values) in CATEGORIES.iter() {
        let Some(tag) = tags.get(key) else { continue };
        let star = values.iter().filter(|(v, _)| v == "*");
        let exact = values.iter().filter(|(v, _)| v != "*" && v == tag);
        for (_, cats) in star.chain(exact) {
            for c in cats {
                let c = c.to_lowercase();
                if !c.is_empty() && !p.category.contains(&c) {
                    p.category.push(c);
                }
            }
        }
        // D157: the tag too, for example `amenity:fuel`. The categories of Pelias do not separate a fuel station from a bank.
        if key != "building" {
            for value in tag.split(';').map(|v| v.trim().to_lowercase()).filter(|v| !matches!(v.as_str(), "" | "yes" | "no")) {
                let c = format!("{key}:{value}");
                if !p.category.contains(&c) {
                    p.category.push(c);
                }
            }
        }
    }
}

/// `popularity_mapper.js`. A negative score is not used: `removeDisusedVenues` is not set.
fn popularity(layer: Layer, tags: &BTreeMap<String, String>) -> u32 {
    let mut score: i64 = 0;
    for (key, key_score, values) in POPULARITY.iter() {
        let Some(tag) = tags.get(key) else { continue };
        score += key_score;
        let tag = tag.trim().to_lowercase();
        score += values.iter().filter(|(v, _)| *v == tag).map(|(_, s)| s).sum::<i64>();
    }
    if layer == Layer::Address {
        score = if score >= 10000 { 1000 } else { 0 };
    }
    score.max(0) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use pbf::Kind;

    fn rec(tags: &[(&str, &str)]) -> Record {
        Record {
            kind: Kind::Node,
            id: 7,
            tags: tags.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            centroid: (50.1234567, 4.7654321),
            bounds: None,
        }
    }

    #[test]
    fn a_metro_station_has_its_category() {
        let metro = |tags: &[(&str, &str)]| documents(rec(tags))[0].category.contains(&"transport:metro".to_owned());
        assert!(metro(&[("name", "Opéra"), ("railway", "station"), ("station", "subway")]));
        assert!(!metro(&[("name", "Gare du Nord"), ("railway", "station")]));
    }

    #[test]
    fn venue_with_address_gives_two_places() {
        let docs =
            documents(rec(&[("name", "Café;Le Café"), ("amenity", "cafe"), ("addr:housenumber", "1;3"), ("addr:street", "Rue X"), ("wheelchair", "yes")]));
        let ids: Vec<String> = docs.iter().map(|p| p.gid.to_string()).collect();
        assert_eq!(ids, ["openstreetmap:address:node/7", "openstreetmap:address:node/7/1", "openstreetmap:venue:node/7"]);
        assert_eq!(docs[1].name["default"], ["3 Rue X"]);
        assert_eq!(docs[2].name["default"], ["Café", "Le Café"]);
        assert_eq!(docs[2].address.as_ref().unwrap().number, ["1"]);
        assert!(docs[2].category.contains(&"food".to_owned()), "{:?}", docs[2].category);
        assert!(docs[2].category.contains(&"amenity:cafe".to_owned()));
        assert!(docs[0].category.is_empty());
        assert!(docs[0].addendum.contains_key("osm"));
        assert_eq!(docs[2].center.x_y(), (4.765432, 50.123457));
    }

    #[test]
    fn alt_name_before_name_keeps_both() {
        // sorted keys: alt_name comes first; Pelias gives [name, alt].
        let docs = documents(rec(&[("alt_name", "Alt"), ("name", "Main"), ("shop", "x")]));
        let mut p = docs.into_iter().next().unwrap();
        model::post::apply(&mut p);
        assert_eq!(p.name["default"], ["Main", "Alt"]);
    }

    #[test]
    fn no_radio_antenna() {
        assert!(documents(rec(&[("man_made", "mast"), ("name", "WXYZ-FM")])).is_empty());
        assert!(documents(rec(&[("man_made", "tower"), ("tower:type", "communication"), ("name", "WABC-TV")])).is_empty());
        let tv = rec(&[("man_made", "tower"), ("tower:type", "communication"), ("tourism", "attraction"), ("name", "Fernsehturm")]);
        assert_eq!(documents(tv).len(), 1);
    }

    #[test]
    fn first_of_two_postcodes() {
        for (v, want) in [("75001;75002", "75001"), ("75001", "75001"), (" ;75002", "75002")] {
            let docs = documents(rec(&[("addr:housenumber", "1"), ("addr:street", "Rue X"), ("addr:postcode", v)]));
            assert_eq!(docs[0].address.as_ref().unwrap().zip, [want], "{v}");
        }
    }

    #[test]
    fn address_place_fallback_and_default_name_from_language() {
        let docs = documents(rec(&[("addr:housenumber", "5"), ("addr:place", "Hameau"), ("name:fr", "Église")]));
        assert_eq!(docs[0].name["default"], ["5 Hameau"]);
        assert_eq!(docs[1].name["default"], ["Église"]);
    }

    #[test]
    fn street_direction_contraction() {
        assert_eq!(replace_word_ci("Northwest Northwest Rd", "northwest", "NW"), "NW Northwest Rd");
        assert_eq!(replace_word_ci("Northwestern Rd", "northwest", "NW"), "Northwestern Rd");
    }
}
