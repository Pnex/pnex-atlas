//! The stored form of a Place in the Index: postcard (D51).

use std::collections::BTreeMap;

use model::{AddressParts, ParentRef, Place};
use serde_json::Value;

/// The stored fields of a Place.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Bin {
    gid: String,
    name: BTreeMap<String, Vec<String>>,
    /// name, number, street, cross_street, unit, zip.
    address: Option<[Vec<String>; 6]>,
    center: [f64; 2],
    bbox: Option<[f64; 4]>,
    parent: BTreeMap<String, Vec<(String, String, Option<String>, Option<String>)>>,
    category: Vec<String>,
    addendum: BTreeMap<String, String>,
    popularity: u32,
    population: u32,
    license: String,
}

impl Bin {
    pub fn new(p: &Place) -> Bin {
        Bin {
            gid: p.gid.to_string(),
            name: p.name.clone(),
            address: p.address.as_ref().map(|a| [a.name.clone(), a.number.clone(), a.street.clone(), a.cross_street.clone(), a.unit.clone(), a.zip.clone()]),
            center: [p.center.x(), p.center.y()],
            // An east above 180 crosses the antimeridian: RFC 7946 §5.2 gives it as a west larger than the east.
            bbox: p.bbox.map(|r| [r.min().x, r.min().y, if r.max().x > 180.0 { r.max().x - 360.0 } else { r.max().x }, r.max().y]),
            parent: p
                .parent
                .iter()
                .map(|(k, v)| (k.clone(), v.iter().map(|r| (r.id.clone(), r.name.clone(), r.abbr.clone(), r.source.clone())).collect()))
                .collect(),
            category: p.category.clone(),
            addendum: p.addendum.clone(),
            popularity: p.popularity,
            population: p.population,
            license: p.license.clone(),
        }
    }

    /// The JSON of `crate::stored`: with the field names of the Places table.
    pub fn json(&self) -> Value {
        let address =
            self.address.clone().map(|[name, number, street, cross_street, unit, zip]| AddressParts { name, number, street, cross_street, unit, zip });
        let parent: BTreeMap<&String, Vec<ParentRef>> = self
            .parent
            .iter()
            .map(|(k, v)| {
                (
                    k,
                    v.iter()
                        .map(|(id, name, abbr, source)| ParentRef { id: id.clone(), name: name.clone(), abbr: abbr.clone(), source: source.clone() })
                        .collect(),
                )
            })
            .collect();
        serde_json::json!({
            "gid": self.gid,
            "name": self.name,
            "address": address,
            "center": self.center,
            "bbox": self.bbox,
            "parent": parent,
            "category": self.category,
            "addendum": self.addendum,
            "popularity": self.popularity,
            "population": self.population,
            "license": self.license,
        })
    }
}

/// The stored bytes of the `doc` field: postcard (D51).
pub fn encode(b: &Bin) -> Vec<u8> {
    postcard::to_allocvec(b).expect("postcard of a Place")
}

pub fn decode(bytes: &[u8]) -> Value {
    postcard::from_bytes::<Bin>(bytes).expect("postcard Place").json()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bytes_give_the_same_json() {
        let mut p = Place::from_pelias_json(
            r#"{"_id":"openstreetmap:venue:1","_source":{"source":"openstreetmap","layer":"venue","source_id":"1","name":{"default":"Grand Café","fr":"Le Grand Café"},"center_point":{"lon":4.35,"lat":50.85},"parent":{"country":["Belgium"],"country_id":["85632997"],"country_a":["BEL"]}}}"#,
        )
        .unwrap();
        p.address = Some(AddressParts { street: vec!["Sint-Pieterstraat".into()], number: vec!["12a".into()], ..Default::default() });
        let b = Bin::new(&p);
        let json = b.json();
        assert_eq!(decode(&encode(&b)), json);
        assert_eq!(json["address"], serde_json::json!({"street": ["Sint-Pieterstraat"], "number": ["12a"]}));
    }
}
