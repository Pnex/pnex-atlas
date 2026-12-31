//! The main OSM tag of a place, and the filters of Photon on it: `osm_tag`, `include` and `exclude`
//! (`docs/architecture/run.md` §6.4). The tags of a venue are its categories (D157).

use serde_json::Value;

use super::{Query, all, push, text};

/// The keys that Nominatim uses as a main tag. The first one that a venue has is its main tag.
const KEYS: [&str; 14] = [
    "amenity",
    "shop",
    "tourism",
    "leisure",
    "railway",
    "aeroway",
    "aerialway",
    "craft",
    "office",
    "historic",
    "natural",
    "military",
    "emergency",
    "public_transport",
];

/// The tag of the other layers. The Index does not have it: `highway=road` is the OSM value for "no more information".
const LAYERS: [(&str, (&str, &str)); 13] = [
    ("address", ("place", "house")),
    ("street", ("highway", "road")),
    ("locality", ("place", "city")),
    ("borough", ("place", "borough")),
    ("neighbourhood", ("place", "neighbourhood")),
    ("postalcode", ("place", "postcode")),
    ("localadmin", ADMINISTRATIVE),
    ("county", ADMINISTRATIVE),
    ("macrocounty", ADMINISTRATIVE),
    ("region", ADMINISTRATIVE),
    ("macroregion", ADMINISTRATIVE),
    ("country", ADMINISTRATIVE),
    ("dependency", ADMINISTRATIVE),
];
const ADMINISTRATIVE: (&str, &str) = ("boundary", "administrative");

/// A request with the property `category` in the response, and no filter.
pub fn shown() -> Query {
    let mut q = Query::new();
    push(&mut q, "categories", "");
    q
}

/// The tags of a Feature, the main one first.
fn of(f: &Value) -> Vec<(&str, &str)> {
    let layer = text(f, "layer").unwrap_or("");
    // A layer of the operator (D180) is a kind of venue.
    if ["address", "street"].contains(&layer) || crate::targets::COARSE.contains(&layer) {
        return vec![LAYERS.iter().find(|(l, _)| *l == layer).map_or(ADMINISTRATIVE, |(_, t)| *t)];
    }
    let categories = f["properties"]["category"].as_array().map_or(&[][..], Vec::as_slice);
    let split: Vec<(&str, &str)> = categories.iter().filter_map(|c| c.as_str()?.split_once(':')).collect();
    let tags: Vec<_> = KEYS.iter().flat_map(|k| split.iter().copied().filter(move |t| t.0 == *k)).collect();
    // A venue that is not from OSM, or data from before D157.
    if tags.is_empty() { vec![("amenity", "yes")] } else { tags }
}

/// The main OSM tag.
pub fn tag(f: &Value) -> (&str, &str) {
    of(f)[0]
}

/// `key:value`. An absent part is each key, or each value.
#[derive(Debug, PartialEq)]
struct Tag {
    key: Option<String>,
    value: Option<String>,
}

impl Tag {
    fn matches(&self, (key, value): (&str, &str)) -> bool {
        self.key.as_deref().is_none_or(|k| k == key) && self.value.as_deref().is_none_or(|v| v == value)
    }

    fn layers(&self) -> impl Iterator<Item = &'static str> {
        LAYERS.iter().filter(|(_, t)| self.matches(*t)).map(|(l, _)| *l)
    }
}

#[derive(Debug, Default)]
pub struct Tags {
    /// A place needs one tag of each list.
    include: Vec<Vec<Tag>>,
    /// A place with all the tags of one list goes out.
    exclude: Vec<Vec<Tag>>,
}

impl Tags {
    pub fn new(q: &Query) -> Result<Tags, String> {
        let mut out = Tags::default();
        let part = |v: &str| Some(v.to_lowercase()).filter(|v| !v.is_empty());
        let mut wanted = Vec::new();
        for raw in all(q, "osm_tag") {
            let (text, not) = raw.strip_prefix('!').map_or((raw, false), |t| (t, true));
            let (key, value) = text.split_once(':').unwrap_or((text, ""));
            let (value, not_value) = value.strip_prefix('!').map_or((value, false), |v| (v, true));
            if key.is_empty() && value.is_empty() || value.contains([':', ',', '!']) || key.contains([',', '!']) {
                return Err(format!("Invalid value for 'osm_tag' parameter: '{raw}'."));
            }
            let tag = Tag { key: part(key), value: part(value) };
            if not_value && !not && !key.is_empty() {
                wanted.push(Tag { key: part(key), value: None });
            }
            if not || not_value { out.exclude.push(vec![tag]) } else { wanted.push(tag) }
        }
        if !wanted.is_empty() {
            out.include.push(wanted);
        }
        for (name, list) in [("include", &mut out.include), ("exclude", &mut out.exclude)] {
            for raw in all(q, name) {
                let tags = raw.split(',').map(|c| {
                    let labels: Vec<&str> = c.trim().split('.').collect();
                    match labels[..] {
                        ["osm", key] if !key.is_empty() => Ok(Tag { key: part(key), value: None }),
                        ["osm", key, value] if !key.is_empty() && !value.is_empty() => Ok(Tag { key: part(key), value: part(value) }),
                        _ => Err(format!("Invalid value for '{name}' parameter: '{c}'. This server has the categories 'osm.<key>' and 'osm.<key>.<value>'.")),
                    }
                });
                list.push(tags.collect::<Result<_, _>>()?);
            }
        }
        Ok(out)
    }

    pub fn is_empty(&self) -> bool {
        self.include.is_empty() && self.exclude.is_empty()
    }

    /// An error is better than results without the filter: the data does not have each tag (D69).
    pub fn check(&self, has_osm_tags: impl FnOnce() -> bool) -> Result<(), String> {
        let tags = || self.include.iter().chain(&self.exclude).flatten();
        for tag in tags() {
            if let (Some(key), Some(value)) = (&tag.key, &tag.value)
                && ["place", "highway", "boundary"].contains(&key.as_str())
                && tag.layers().next().is_none()
            {
                let mut known: Vec<&str> = LAYERS.iter().filter(|(_, t)| t.0 == key).map(|(_, t)| t.1).collect();
                known.dedup();
                return Err(format!("The data of this server has no tag '{key}:{value}'. The values of '{key}' are: {}.", known.join(", ")));
            }
        }
        if tags().any(|t| t.layers().next().is_none()) && !has_osm_tags() {
            return Err("The data of this server has no OSM tag of the venues. Newer data has them.".into());
        }
        Ok(())
    }

    /// The categories and the layers that the Index can filter: one list of `include`, if its tags are all of one type.
    pub fn narrow(&self) -> (Vec<String>, Vec<&'static str>) {
        let Some(tags) = self.include.iter().find(|tags| tags.iter().all(|t| t.layers().next().is_none())) else {
            let layers = self.include.iter().find(|tags| tags.iter().all(|t| t.key.is_some() && t.layers().next().is_some()));
            return (Vec::new(), layers.into_iter().flatten().flat_map(Tag::layers).collect());
        };
        let categories = tags.iter().flat_map(|t| {
            let keys = t.key.as_deref().map_or_else(|| KEYS.to_vec(), |k| vec![k]);
            keys.into_iter().map(|k| format!("{k}:{}", t.value.as_deref().unwrap_or("*"))).collect::<Vec<_>>()
        });
        (categories.collect(), Vec::new())
    }

    pub fn keep(&self, f: &Value) -> bool {
        let tags = of(f);
        let has = |t: &Tag| tags.iter().any(|x| t.matches(*x));
        self.include.iter().all(|any| any.iter().any(has)) && !self.exclude.iter().any(|every| every.iter().all(has))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tags(q: &str) -> Result<Tags, String> {
        Tags::new(&crate::http::query(&format!("/x?{q}").parse().unwrap()))
    }

    fn venue(categories: &[&str]) -> Value {
        json!({ "properties": { "layer": "venue", "category": categories } })
    }

    #[test]
    fn the_tag_of_a_layer_of_the_operator() {
        let tag = |layer: &str| {
            let f = serde_json::json!({ "properties": { "layer": layer } });
            let t = super::of(&f)[0];
            format!("{}={}", t.0, t.1)
        };
        assert_eq!([tag("depot"), tag("venue"), tag("county"), tag("street")], ["amenity=yes", "amenity=yes", "boundary=administrative", "highway=road"]);
    }

    #[test]
    fn main_tag() {
        assert_eq!(tag(&venue(&["food", "cuisine:thai", "tourism:hotel", "amenity:restaurant"])), ("amenity", "restaurant"));
        assert_eq!(tag(&venue(&["transport:rail"])), ("amenity", "yes"));
        assert_eq!(tag(&json!({ "properties": { "layer": "locality" } })), ("place", "city"));
    }

    #[test]
    fn the_filters_of_photon() {
        let (museum, hotel) = (venue(&["tourism:museum"]), venue(&["tourism:hotel"]));
        let city = json!({ "properties": { "layer": "locality" } });
        for (q, expected) in [
            ("osm_tag=tourism:museum", [true, false, false]),
            ("osm_tag=tourism", [true, true, false]),
            ("osm_tag=:museum", [true, false, false]),
            ("osm_tag=!tourism:museum", [false, true, true]),
            ("osm_tag=!tourism", [false, false, true]),
            ("osm_tag=:!museum", [false, true, true]),
            ("osm_tag=tourism:!museum", [false, true, false]),
            ("osm_tag=place:city&osm_tag=tourism:museum", [true, false, true]),
            ("include=osm.tourism.museum,osm.place", [true, false, true]),
            ("include=osm.tourism&include=osm.tourism.hotel", [false, true, false]),
            ("exclude=osm.tourism,osm.tourism.hotel", [true, false, true]),
        ] {
            let t = tags(q).unwrap();
            assert_eq!([&museum, &hotel, &city].map(|f| t.keep(f)), expected, "{q}");
        }
        assert_eq!(tags("osm_tag=tourism").unwrap().narrow(), (vec!["tourism:*".into()], vec![]));
        assert_eq!(tags("osm_tag=place:city").unwrap().narrow(), (vec![], vec!["locality"]));
        assert_eq!(tags("osm_tag=place:city&osm_tag=tourism").unwrap().narrow(), (vec![], vec![]));
        assert_eq!(tags("osm_tag=:museum").unwrap().narrow().0.len(), KEYS.len());
        for bad in ["osm_tag=", "osm_tag=:", "osm_tag=a:b:c", "osm_tag=a,b:c", "include=osm", "include=food.shop"] {
            assert!(tags(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn no_filter_without_its_data() {
        assert!(tags("osm_tag=place:village").unwrap().check(|| true).is_err());
        assert!(tags("osm_tag=place:city&osm_tag=!highway").unwrap().check(|| false).is_ok());
        assert!(tags("osm_tag=amenity:fuel").unwrap().check(|| false).is_err());
        assert!(tags("osm_tag=amenity:fuel").unwrap().check(|| true).is_ok());
    }
}
