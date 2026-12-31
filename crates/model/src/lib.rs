//! The Place, the one record type of the Geocoder (`docs/architecture/data-model.md`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;
use std::sync::Mutex;

use geo_types::{Point, Rect, coord};

mod pelias;
pub mod post;

pub use pelias::DocError;

macro_rules! layers {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        /// The kind of a Place. Same values as Pelias.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum Layer {
            $($variant,)+
            /// A layer of the operator, from a CSV file (D180).
            Custom(&'static str),
        }

        impl Layer {
            pub fn as_str(self) -> &'static str {
                match self { $(Layer::$variant => $name,)+ Layer::Custom(name) => name }
            }
        }

        impl FromStr for Layer {
            type Err = String;
            fn from_str(s: &str) -> Result<Self, String> {
                match s { $($name => Ok(Layer::$variant),)+ _ => Err(format!("unknown layer `{s}`")) }
            }
        }
    };
}

layers! {
    Venue => "venue", Address => "address", Street => "street", Postalcode => "postalcode",
    Microhood => "microhood", Neighbourhood => "neighbourhood", Macrohood => "macrohood",
    Borough => "borough", Locality => "locality", Localadmin => "localadmin",
    County => "county", Macrocounty => "macrocounty", Region => "region",
    Macroregion => "macroregion", Dependency => "dependency", Country => "country",
    Empire => "empire", Continent => "continent", Marinearea => "marinearea",
    Ocean => "ocean", Disputed => "disputed",
}

impl Layer {
    /// The layer with this name, also a layer of the operator. The names stay in the memory: a Build has some tens of them.
    pub fn named(name: &str) -> Layer {
        static CUSTOM: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
        name.parse().unwrap_or_else(|_| {
            let mut all = CUSTOM.lock().unwrap_or_else(|e| e.into_inner());
            let known = all.get(name).copied().unwrap_or_else(|| Box::leak(name.to_owned().into_boxed_str()));
            all.insert(known);
            Layer::Custom(known)
        })
    }
}

impl fmt::Display for Layer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The global identifier of a Place: `source:layer:id`. The id can contain `:` (OpenAddresses).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Gid {
    pub source: String,
    pub layer: Layer,
    pub id: String,
}

impl fmt::Display for Gid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}", self.source, self.layer, self.id)
    }
}

impl FromStr for Gid {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let mut parts = s.splitn(3, ':');
        match (parts.next(), parts.next(), parts.next()) {
            (Some(source), Some(layer), Some(id)) if !source.is_empty() && !layer.is_empty() && !id.is_empty() => {
                Ok(Gid { source: source.to_owned(), layer: Layer::named(layer), id: id.to_owned() })
            }
            _ => Err(format!("invalid gid `{s}`")),
        }
    }
}

/// House number, street, unit, postcode, as in the Pelias `address_parts` object.
/// Each part is a list: the first value is the value, the others are aliases (empty = no value).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AddressParts {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub name: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub number: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub street: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cross_street: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unit: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub zip: Vec<String>,
}

/// One Admin area in the Hierarchy of a Place.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ParentRef {
    pub id: String,
    pub name: String,
    pub abbr: Option<String>,
    pub source: Option<String>,
}

/// Placetype (`country`, `locality`, …) -> Admin areas. Pelias permits more than one per placetype.
pub type Hierarchy = BTreeMap<String, Vec<ParentRef>>;

/// D70: the key of the Hierarchy for the town that the Source gives (`city` of OA, `addr:city` of OSM). It is not a
/// placetype: only the Rescue Index reads it. It is absent if the commune has the same name.
pub const SOURCE_CITY: &str = "source_city";

pub fn set_source_city(parent: &mut Hierarchy, city: &str) {
    let city = city.trim();
    let known = ["locality", "localadmin"].iter().filter_map(|pt| parent.get(*pt)).flatten().any(|a| a.name == city);
    if !city.is_empty() && !known {
        parent.insert(SOURCE_CITY.into(), vec![ParentRef { id: String::new(), name: city.into(), abbr: None, source: None }]);
    }
}

/// The License family of a Place (`docs/architecture/licensing.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LicenseFamily {
    Odbl,
    Open,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub gid: Gid,
    /// Language code (`default`, `en`, `fr`, …) -> names. The first name is the label, the others are aliases.
    pub name: BTreeMap<String, Vec<String>>,
    pub address: Option<AddressParts>,
    /// WGS84, x = lon, y = lat.
    pub center: Point<f64>,
    pub bbox: Option<Rect<f64>>,
    pub parent: Hierarchy,
    pub popularity: u32,
    pub population: u32,
    pub category: Vec<String>,
    /// Namespace -> JSON text, as in the Pelias `addendum` object.
    pub addendum: BTreeMap<String, String>,
    pub license: String,
    pub family: LicenseFamily,
}

impl Place {
    pub fn layer(&self) -> Layer {
        self.gid.layer
    }

    /// Converts one document of a Pelias Elasticsearch dump: a full hit (`_source` inside) or a bare `_source`.
    pub fn from_pelias_json(line: &str) -> Result<Place, DocError> {
        pelias::from_json(line)
    }
}

fn rect(min_lon: f64, min_lat: f64, max_lon: f64, max_lat: f64) -> Rect<f64> {
    Rect::new(coord! { x: min_lon, y: min_lat }, coord! { x: max_lon, y: max_lat })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gid_round_trip_keeps_colons_in_id() {
        let s = "openaddresses:address:be/wal/bosa-region-wallonia-fr:5f1c";
        let gid: Gid = s.parse().unwrap();
        assert_eq!(gid.layer, Layer::Address);
        assert_eq!(gid.id, "be/wal/bosa-region-wallonia-fr:5f1c");
        assert_eq!(gid.to_string(), s);
    }

    #[test]
    fn gid_rejects_bad_input() {
        assert!("osm:node".parse::<Gid>().is_err());
        assert!("osm::1".parse::<Gid>().is_err());
        let depot = || "acme:depot:1".parse::<Gid>().unwrap();
        assert_eq!((depot().to_string().as_str(), depot().layer), ("acme:depot:1", Layer::named("depot")));
        assert!(":address:1".parse::<Gid>().is_err());
    }
}
