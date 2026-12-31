//! The Places of the operator, in CSV files with the columns of `pelias/csv-importer` (D180).
//!
//! Port of `lib/streams/documentStream.js`. `parent_json` comes before the Admin lookup, as in Pelias.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use admin::AdminIndex;
use geo_types::Point;
use model::{AddressParts, Gid, Hierarchy, Layer, LicenseFamily, ParentRef, Place, post};
use serde_json::Value;

/// The credit of these Places in the Attribution file.
pub const CREDIT: &str = "\n## Places of the operator in `index/open`\n\n- The operator of this server gives them\n";

/// These Sources have their own importers and their own ids.
const TAKEN: [&str; 3] = ["openstreetmap", "openaddresses", "whosonfirst"];

/// The errors that the log shows for each file.
const SHOWN: usize = 5;

#[derive(Debug, Default, Clone, Copy)]
pub struct Stats {
    pub places: u64,
    pub bad: u64,
    /// Places dropped because a later row has the same Gid.
    pub duplicates: u64,
}

/// One row. The name of a column can be in lower case or in upper case.
struct Row<'a>(HashMap<&'a str, &'a str>);

impl Row<'_> {
    fn get(&self, column: &str) -> Option<&str> {
        let find = |c: &str| self.0.get(c).copied().filter(|v| !v.is_empty());
        find(&column.to_lowercase()).or_else(|| find(&column.to_uppercase()))
    }

    fn first(&self, columns: &[&str]) -> Option<&str> {
        columns.iter().find_map(|c| self.get(c))
    }

    fn json(&self, column: &str) -> Result<Value, String> {
        self.get(column).map_or(Ok(Value::Null), |v| serde_json::from_str(v).map_err(|e| format!("{column}: {e}")))
    }

    /// `<column>` and the list of `<column>_json`, with the suffix of the language.
    fn list(&self, column: &str, suffix: &str) -> Result<Vec<String>, String> {
        let key = format!("{column}_json{suffix}");
        let more = match self.json(&key)? {
            Value::Null => Vec::new(),
            Value::Array(a) => {
                a.into_iter().map(|v| v.as_str().map(str::to_owned).ok_or_else(|| format!("{key} is not a list of texts"))).collect::<Result<_, _>>()?
            }
            _ => return Err(format!("{key} is not a list of texts")),
        };
        Ok(self.get(&format!("{column}{suffix}")).map(str::to_owned).into_iter().chain(more).collect())
    }

    fn number(&self, column: &str, limit: f64) -> Result<f64, String> {
        let text = self.get(column).ok_or_else(|| format!("no {column}"))?;
        text.parse().ok().filter(|v: &f64| v.abs() <= limit).ok_or_else(|| format!("{column} is not correct: {text}"))
    }
}

/// A source or a layer is a part of the Gid and of a list in the URL.
fn key(column: &str, value: &str) -> Result<String, String> {
    let good = value.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if good && !value.starts_with('-') { Ok(value.to_owned()) } else { Err(format!("{column} can have only letters, digits, `_`, `-` and `.`: {value}")) }
}

fn parents(row: &Row) -> Result<Hierarchy, String> {
    let mut out = Hierarchy::new();
    let fields = match row.json("parent_json")? {
        Value::Null => return Ok(out),
        Value::Object(o) => o,
        _ => return Err("parent_json is not an object".into()),
    };
    for (placetype, areas) in fields {
        // `Document.js`: the placetypes of the areas, and the postcode.
        if matches!(placetype.parse::<Layer>(), Err(_) | Ok(Layer::Venue | Layer::Address | Layer::Street)) {
            return Err(format!("parent_json: unknown field {placetype}"));
        }
        for a in areas.as_array().into_iter().flatten() {
            let text = |k: &str| a[k].as_str().map(str::to_owned).or_else(|| a[k].as_i64().map(|n| n.to_string())).filter(|v| !v.is_empty());
            let (Some(id), Some(name)) = (text("id"), text("name")) else { return Err(format!("parent_json: a {placetype} has no id or no name")) };
            out.entry(placetype.clone()).or_default().push(ParentRef { id, name, abbr: text("abbr"), source: text("source") });
        }
    }
    Ok(out)
}

fn to_place(row: &Row, n: usize, admin: &AdminIndex) -> Result<Place, String> {
    let source = key("source", row.get("source").unwrap_or("csv"))?;
    if TAKEN.contains(&source.as_str()) {
        return Err(format!("the source {source} is not for a CSV file"));
    }
    let layer = Layer::named(&key("layer", row.first(&["layer", "layer_id"]).unwrap_or("venue"))?);
    let id = row.first(&["id", "hash"]).map_or_else(|| n.to_string(), str::to_owned);
    let (lat, lon) = (row.number("lat", 90.0)?, row.number("lon", 180.0)?);

    let part = |columns: &[&str]| {
        let mut list = Vec::new();
        post::set_first(&mut list, row.first(columns).unwrap_or(""));
        list
    };
    let address = AddressParts {
        number: part(&["housenumber", "number"]),
        street: part(&["street"]),
        cross_street: part(&["cross_street"]),
        zip: part(&["zipcode", "postcode", "postalcode"]),
        ..Default::default()
    };

    let mut name: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let languages = row.0.keys().filter_map(|c| {
        let c = c.to_lowercase();
        let l = c.strip_prefix("name_json_").or_else(|| c.strip_prefix("name_"))?;
        (l.len() == 2 && l.bytes().all(|b| b.is_ascii_lowercase())).then(|| l.to_owned())
    });
    for language in std::iter::once("default".to_owned()).chain(languages) {
        let suffix = if language == "default" { String::new() } else { format!("_{language}") };
        let names: Vec<String> = row.list("name", &suffix)?.iter().map(|n| post::strip_urls(n)).filter(|n| !n.is_empty()).collect();
        if !names.is_empty() {
            name.insert(language, names);
        }
    }
    if !name.contains_key("default") {
        // Pelias keeps a Place with no name, and no search finds it.
        let Some(street) = address.street.first() else { return Err("no name".into()) };
        name.insert("default".into(), vec![format!("{} {street}", address.number.first().map_or("", String::as_str)).trim().to_owned()]);
    }

    let popularity = row.get("popularity").map_or(Ok(0), str::parse).map_err(|_| "popularity is not a whole number".to_owned())?;
    let mut addendum = BTreeMap::new();
    for (column, value) in row.0.iter().filter(|(_, v)| !v.is_empty()) {
        if let Some(namespace) = column.strip_prefix("addendum_json_") {
            let value: Value = serde_json::from_str(value).map_err(|e| format!("{column}: {e}"))?;
            addendum.insert(namespace.to_owned(), value.to_string());
        }
    }
    let mut parent = parents(row)?;
    for (placetype, areas) in admin.hierarchy(lon, lat, layer) {
        parent.entry(placetype).or_default().extend(areas);
    }

    let mut place = Place {
        gid: Gid { source, layer, id },
        name,
        address: (address != AddressParts::default()).then_some(address),
        center: Point::new(lon, lat),
        bbox: None,
        parent,
        popularity,
        population: 0,
        category: row.list("category", "")?,
        addendum,
        license: "LicenseRef-Operator".into(),
        family: LicenseFamily::Open,
    };
    post::apply(&mut place);
    Ok(place)
}

/// Reads the files in order and gives the last Place of each Gid. A row with an error is in the log, and the others stay.
/// shortcut: all the Places are in the memory (about 1 GB for one million); do two passes as `oa` if a file is larger.
pub fn read_files(files: &[PathBuf], admin: &AdminIndex, emit: impl FnMut(Place)) -> std::io::Result<Stats> {
    let mut stats = Stats::default();
    let mut places: Vec<Option<Place>> = Vec::new();
    let mut last: HashMap<String, usize> = HashMap::new();
    // The number of the row is its id if it has none. It continues in the next file: two files do not share an id.
    let mut n = 0;
    for file in files {
        let (good, bad) = (stats.places, stats.bad);
        let mut reader = ::csv::ReaderBuilder::new().flexible(true).trim(::csv::Trim::All).from_path(file)?;
        let headers = reader.headers()?.clone();
        for record in reader.records() {
            let record = record?;
            let row = Row(headers.iter().zip(record.iter()).collect());
            match to_place(&row, n, admin) {
                Ok(p) => {
                    stats.places += 1;
                    if let Some(before) = last.insert(p.gid.to_string(), places.len()) {
                        places[before] = None;
                        stats.duplicates += 1;
                    }
                    places.push(Some(p));
                }
                Err(e) => {
                    stats.bad += 1;
                    if stats.bad - bad <= SHOWN as u64 {
                        eprintln!("{} line {}: {e}", file.display(), record.position().map_or(0, |p| p.line()));
                    }
                }
            }
            n += 1;
        }
        if stats.places == good {
            return Err(std::io::Error::other(format!("{}: no row is a Place", file.display())));
        }
    }
    places.into_iter().flatten().for_each(emit);
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(texts: &[&str]) -> std::io::Result<(Vec<Place>, Stats)> {
        let dir = tempfile::tempdir()?;
        let mut files = Vec::new();
        for (i, t) in texts.iter().enumerate() {
            files.push(dir.path().join(format!("{i}.csv")));
            std::fs::write(&files[i], t)?;
        }
        let mut places = Vec::new();
        let stats = read_files(&files, &AdminIndex::new(Vec::new()), |p| places.push(p))?;
        Ok((places, stats))
    }

    #[test]
    fn the_columns_of_pelias() {
        let text = "\u{feff}id,NAME,name_json,name_fr,name_json_es,source,layer,lat,lon,housenumber,street,postcode,popularity,category,category_json,parent_json,addendum_json_shop\n\
            7, Depot North ,\"[\"\"DN\"\"]\",Dépôt Nord,\"[\"\"Depósito\"\"]\",acme,depot,49.6,6.1,12,Rue X,1234,50,storage,\"[\"\"a:b\"\"]\",\"{\"\"locality\"\":[{\"\"id\"\":5,\"\"name\"\":\"\"Mersch\"\"}]}\",\"{\"\"open\"\": true}\"\n";
        let (places, stats) = read(&[text]).unwrap();
        let p = &places[0];
        assert_eq!((stats.places, stats.bad, p.gid.to_string().as_str()), (1, 0, "acme:depot:7"));
        assert_eq!(
            (p.name["default"].join("|"), p.name["fr"].join("|"), p.name["es"].join("|")),
            ("Depot North|DN".into(), "Dépôt Nord".into(), "Depósito".into())
        );
        let a = p.address.as_ref().unwrap();
        assert_eq!((a.number[0].as_str(), a.street[0].as_str(), a.zip[0].as_str()), ("12", "Rue X", "1234"));
        assert_eq!((p.popularity, p.category.join("|"), p.addendum["shop"].as_str()), (50, "storage|a:b".into(), r#"{"open":true}"#));
        assert_eq!((p.parent["locality"][0].id.as_str(), p.parent["locality"][0].name.as_str()), ("5", "Mersch"));
    }

    #[test]
    fn a_wrong_row_does_not_stop_the_others() {
        let rows = "name,lat,lon,source,popularity,name_json\nA,1,2,,,\nB,91,2,,,\nC,,2,,,\nD,1,2,openstreetmap,,\nE,1,2,a:b,,\nF,1,2,,high,\nG,1,2,,,[\n,1,2,,,\nH,1,2,,,\n";
        let (places, stats) = read(&[rows, "id,lat,lon,street,number\nx,1,2,Rue X,3\nx,1,2,Rue Y,\n"]).unwrap();
        let all: Vec<_> = places.iter().map(|p| format!("{} {}", p.gid, p.name["default"][0])).collect();
        assert_eq!(all, ["csv:venue:0 A", "csv:venue:8 H", "csv:venue:x Rue Y"]);
        assert_eq!((stats.bad, stats.duplicates), (7, 1));
        assert!(read(&["name,latitude\nA,1\n"]).is_err());
    }
}
