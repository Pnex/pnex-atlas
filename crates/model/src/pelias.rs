//! Conversion of a Pelias Elasticsearch document to a Place (D4).
//! Field reference: `pelias/model` and `schema/mappings/document.js`.

use std::collections::BTreeMap;
use std::fmt;

use geo_types::Point;
use serde::Deserialize;
use serde_json::Value;

use crate::{AddressParts, Gid, LicenseFamily, ParentRef, Place, rect};

#[derive(Debug)]
pub enum DocError {
    Json(serde_json::Error),
    Invalid(String),
}

impl fmt::Display for DocError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DocError::Json(e) => write!(f, "bad JSON: {e}"),
            DocError::Invalid(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for DocError {}

/// Pelias writes some fields as a string or as an array, depending on the importer version.
#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

impl OneOrMany {
    fn into_vec(self) -> Vec<String> {
        match self {
            OneOrMany::One(s) => vec![s],
            OneOrMany::Many(v) => v,
        }
    }
}

#[derive(Deserialize)]
struct Hit {
    #[serde(rename = "_source")]
    source: Doc,
}

#[derive(Deserialize)]
struct LatLon {
    lat: f64,
    lon: f64,
}

#[derive(Deserialize)]
struct BBox {
    min_lat: f64,
    max_lat: f64,
    min_lon: f64,
    max_lon: f64,
}

#[derive(Deserialize)]
struct Doc {
    source: String,
    layer: String,
    source_id: String,
    #[serde(default)]
    name: BTreeMap<String, OneOrMany>,
    address_parts: Option<AddressParts0>,
    center_point: Option<LatLon>,
    /// A JSON text in a string, as in Pelias.
    bounding_box: Option<String>,
    #[serde(default)]
    parent: BTreeMap<String, Value>,
    popularity: Option<u32>,
    population: Option<u32>,
    category: Option<OneOrMany>,
    #[serde(default)]
    addendum: BTreeMap<String, Value>,
}

#[derive(Deserialize)]
struct AddressParts0 {
    name: Option<OneOrMany>,
    number: Option<OneOrMany>,
    street: Option<OneOrMany>,
    cross_street: Option<OneOrMany>,
    unit: Option<OneOrMany>,
    zip: Option<OneOrMany>,
}

pub(crate) fn from_json(line: &str) -> Result<Place, DocError> {
    let value: Value = serde_json::from_str(line).map_err(DocError::Json)?;
    let doc: Doc = if value.get("_source").is_some() {
        serde_json::from_value::<Hit>(value).map_err(DocError::Json)?.source
    } else {
        serde_json::from_value(value).map_err(DocError::Json)?
    };
    convert(doc)
}

fn convert(doc: Doc) -> Result<Place, DocError> {
    let gid = Gid { layer: doc.layer.parse().map_err(DocError::Invalid)?, source: doc.source, id: doc.source_id };
    let center = doc.center_point.ok_or_else(|| DocError::Invalid(format!("{gid}: no center_point")))?;
    let bbox = match doc.bounding_box {
        Some(s) => {
            let b: BBox = serde_json::from_str(&s).map_err(DocError::Json)?;
            Some(rect(b.min_lon, b.min_lat, b.max_lon, b.max_lat))
        }
        None => None,
    };
    let (license, family) = license_of(&gid.source);
    Ok(Place {
        name: doc.name.into_iter().map(|(k, v)| (k, v.into_vec())).collect(),
        address: doc.address_parts.map(|a| {
            let v = |x: Option<OneOrMany>| x.map(OneOrMany::into_vec).unwrap_or_default();
            AddressParts { name: v(a.name), number: v(a.number), street: v(a.street), cross_street: v(a.cross_street), unit: v(a.unit), zip: v(a.zip) }
        }),
        center: Point::new(center.lon, center.lat),
        bbox,
        parent: hierarchy(doc.parent),
        popularity: doc.popularity.unwrap_or(0),
        population: doc.population.unwrap_or(0),
        category: doc.category.map(OneOrMany::into_vec).unwrap_or_default(),
        addendum: doc.addendum.into_iter().map(|(k, v)| (k, v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string()))).collect(),
        license,
        family,
        gid,
    })
}

/// Pelias `parent` is flat: `<placetype>`, `<placetype>_id`, `_a`, `_source`, each an array in the same order.
/// An entry can be `null` (a locality without abbreviation).
fn hierarchy(mut flat: BTreeMap<String, Value>) -> crate::Hierarchy {
    let placetypes: Vec<String> = flat.keys().filter(|k| !k.ends_with("_id") && !k.ends_with("_a") && !k.ends_with("_source")).cloned().collect();
    let mut take = |key: String| -> Vec<Option<String>> {
        match flat.remove(&key) {
            Some(Value::Array(a)) => a.into_iter().map(|v| v.as_str().map(str::to_owned)).collect(),
            Some(Value::String(s)) => vec![Some(s)],
            _ => Vec::new(),
        }
    };
    let mut out = crate::Hierarchy::new();
    for pt in placetypes {
        let names = take(pt.clone());
        let ids = take(format!("{pt}_id"));
        let abbrs = take(format!("{pt}_a"));
        let sources = take(format!("{pt}_source"));
        let refs: Vec<ParentRef> = names
            .into_iter()
            .zip(ids)
            .enumerate()
            .filter_map(|(i, (name, id))| {
                Some(ParentRef { id: id?, name: name?, abbr: abbrs.get(i).cloned().flatten(), source: sources.get(i).cloned().flatten() })
            })
            .collect();
        if !refs.is_empty() {
            out.insert(pt, refs);
        }
    }
    out
}

/// shortcut: license per Source, not per OA file; the dump has no OA license. Phase 2 ingest sets the real one (licensing.md §3.1).
fn license_of(source: &str) -> (String, LicenseFamily) {
    match source {
        "openstreetmap" => ("ODbL-1.0".into(), LicenseFamily::Odbl),
        "whosonfirst" | "geonames" => ("CC-BY-4.0".into(), LicenseFamily::Open),
        other => (format!("unknown:{other}"), LicenseFamily::Open),
    }
}
