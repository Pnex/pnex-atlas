//! Source: delimited text tables (CSV, TSV, or any single-character delimiter).
//!
//! One row is one object. The header row names the columns, so a table can carry more than tachyon reads and
//! unknown columns are ignored. The shard's country comes from `--cc`, not from the table: one table builds one
//! country shard, like a raw `.osm.pbf` extract.
use crate::build::{Kind, Place};
use std::collections::HashMap;
use std::io::{BufRead, Read};

/// What one table produced.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stats {
    pub rows: u64,
    pub places: u64,
    /// rows whose lat/lon was missing, not a number, or out of range
    pub no_coordinate: u64,
    /// rows with a point but nothing to index: no name and no street, or a house number without a street
    pub no_name: u64,
    /// rows whose fields hold a control character (other than tab and newline): kept as data, but counted
    pub control: u64,
}
impl Stats {
    /// Rows that did not become a place, for whatever reason.
    pub fn skipped(&self) -> u64 {
        self.no_coordinate + self.no_name
    }
}

/// Why one row did not become a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Skip {
    NoCoordinate,
    NoName,
}

/// Reads a CSV/TSV table and hands on one [`Place`] per usable row.
///
/// `delimiter` is the field separator; `None` sniffs comma, tab or semicolon from the first line.
/// `mapping` renames header columns (old name -> new name) and never touches values in the rows.
/// The input must be UTF-8: a table in another encoding is an error that says how to convert it.
/// A row is skipped when it has no usable coordinate, or nothing to index: no name and no house number.
pub fn read(
    input: impl BufRead,
    delimiter: Option<u8>,
    mapping: &HashMap<String, String>,
    cc: &str,
    mut each: impl FnMut(Place),
) -> std::io::Result<Stats> {
    // Header names are compared in their normalized form, so both sides of the mapping are normalized once.
    // Sorted first: two raw names may normalize to the same column, and the first in sorted order must win in
    // every run (a HashMap's order changes from process to process).
    let mut pairs: Vec<(&String, &String)> = mapping.iter().collect();
    pairs.sort_unstable();
    let mut by_name: HashMap<String, String> = HashMap::new();
    for (from, to) in pairs {
        by_name.entry(normalize(from)).or_insert_with(|| normalize(to));
    }
    let mut input = input;
    // The first line decides the delimiter. It goes back in front of the rest so that the header is
    // parsed by the same record parser as every other row.
    let mut first = Vec::new();
    input.read_until(b'\n', &mut first)?;
    // A UTF-8 BOM belongs to the file, not to the first column name. Drop it before parsing:
    // after a quote it would make the quote an ordinary character (\uFEFF"name" stays "name").
    if first.starts_with(&[0xEF, 0xBB, 0xBF]) {
        first.drain(..3);
    }
    let delim = delimiter.unwrap_or_else(|| sniff(&first));
    let mut input = std::io::Cursor::new(first).chain(input);

    let mut stats = Stats::default();
    let mut header: Option<HashMap<String, usize>> = None;
    each_record(&mut input, delim, |row| {
        if header.is_none() {
            let mut columns = HashMap::new();
            for (i, name) in row.iter().enumerate() {
                let name = normalize(name);
                // A mapping entry renames the column before it is looked up ("strasse" -> "street").
                let name = by_name.get(&name).cloned().unwrap_or(name);
                // A column named twice keeps its first position.
                if !name.is_empty() {
                    columns.entry(name).or_insert(i);
                }
            }
            // Without a point no row can become a place: say so now instead of silently skipping
            // every row (a misspelled header would otherwise look like an empty table).
            if !has_any(&columns, LAT) || !has_any(&columns, LON) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("no coordinate column: accepted are {} and {} (or x/y)", LAT.join("/"), LON.join("/")),
                ));
            }
            header = Some(columns);
            return Ok(true);
        }
        let columns = header.as_ref().expect("header read above");
        stats.rows += 1;
        // A control character (a lone CR, a NUL) is usually broken data; it is kept, but counted so the
        // summary can point at it. Tab and newline are left out: they are the delimiter and multi-line fields.
        if row.iter().any(|f| f.chars().any(|c| c.is_control() && c != '\t' && c != '\n')) {
            stats.control += 1;
        }
        match place(columns, row, cc) {
            Ok(p) => {
                stats.places += 1;
                each(p);
            }
            Err(Skip::NoCoordinate) => stats.no_coordinate += 1,
            Err(Skip::NoName) => stats.no_name += 1,
        }
        Ok(true)
    })?;
    Ok(stats)
}

/// The delimiter of the first line: whichever of comma, tab and semicolon appears most often outside quotes.
fn sniff(first: &[u8]) -> u8 {
    let mut counts = [0u32; 3];
    let mut quoted = false;
    for &b in first {
        match b {
            b'"' => quoted = !quoted,
            b',' if !quoted => counts[0] += 1,
            b'\t' if !quoted => counts[1] += 1,
            b';' if !quoted => counts[2] += 1,
            b'\n' | b'\r' => break,
            _ => {}
        }
    }
    // Ties go to the earlier one in this list: comma, then tab, then semicolon.
    if counts[1] > counts[0] && counts[1] >= counts[2] {
        b'\t'
    } else if counts[2] > counts[0] && counts[2] > counts[1] {
        b';'
    } else {
        b','
    }
}

/// Calls `each` with the fields of every record; a quoted field may contain the delimiter and newlines.
/// Stops early when `each` returns false.
///
/// Quotes follow RFC 4180: a quote opens a quoted field only at the start of a field, and two quotes
/// inside a quoted field are one literal quote. A table that ends inside a quoted field is an error,
/// never a silently dropped record.
fn each_record(input: &mut impl BufRead, delim: u8, mut each: impl FnMut(&[String]) -> std::io::Result<bool>) -> std::io::Result<()> {
    let mut fields: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    // True while the current field is still empty: only there can a quote open a quoted field.
    let mut field_start = true;
    let mut line = String::new();
    let mut line_no = 0u64;
    loop {
        line.clear();
        // read_line refuses anything that is not UTF-8. Say which line and what to do instead of
        // std's bare "stream did not contain valid UTF-8".
        if let Err(e) = input.read_line(&mut line) {
            if e.kind() == std::io::ErrorKind::InvalidData {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("line {}: the table is not UTF-8 (convert it first, for example iconv -f latin1 -t utf-8)", line_no + 1),
                ));
            }
            return Err(e);
        }
        if line.is_empty() {
            // The file ended. A record still waiting inside quotes is malformed; dropping it without
            // a word would hide data from the build.
            if quoted {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("line {line_no}: the table ends inside a quoted field"),
                ));
            }
            return Ok(());
        }
        line_no += 1;
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                // Two quotes inside a quoted field stand for one literal quote.
                '"' if quoted && chars.peek() == Some(&'"') => {
                    field.push('"');
                    chars.next();
                }
                // The end of a quoted field.
                '"' if quoted => quoted = false,
                // A quote at the start of a field opens it; anywhere else it is an ordinary character
                // (a table with "5\" pipe" or Gasthaus "Zur Post" must not swallow its delimiters).
                '"' if field_start => quoted = true,
                // CRLF: the LF ends the record and the CR is dropped. A lone CR inside a quoted field
                // is data and is kept; outside quotes it is not a line ending here (LF or CRLF are).
                '\r' if quoted && chars.peek() == Some(&'\n') => {}
                '\r' if quoted => field.push('\r'),
                '\r' => {}
                '\n' if quoted => field.push('\n'),
                '\n' => {}
                c if !quoted && c.is_ascii() && c as u8 == delim => {
                    fields.push(std::mem::take(&mut field));
                    field_start = true;
                }
                _ => {
                    field.push(c);
                    field_start = false;
                }
            }
        }
        if quoted {
            // A quoted field may go on on the next line.
            continue;
        }
        fields.push(std::mem::take(&mut field));
        // An empty line between records is not a record of one empty field.
        let blank = fields.len() == 1 && fields[0].trim().is_empty();
        let go_on = blank || each(&fields)?;
        fields.clear();
        field_start = true;
        if !go_on {
            return Ok(());
        }
    }
}

/// The field separator a name stands for: `tab`, `comma`, `semicolon`, `pipe`, `space`, or one ASCII
/// character. `None` when it is something else (the quote is never a separator: the parser reads it itself).
pub fn separator(name: &str) -> Option<u8> {
    // Words are matched in any case.
    let word = match name.to_ascii_lowercase().as_str() {
        "tab" | "\\t" => Some(b'\t'),
        "comma" => Some(b','),
        "semicolon" => Some(b';'),
        "pipe" => Some(b'|'),
        "space" => Some(b' '),
        _ => None,
    };
    word.or_else(|| {
        // One character as typed, case kept (a separator may be a letter): only words are case-insensitive.
        let mut bytes = name.bytes();
        match (bytes.next(), bytes.next()) {
            (Some(c), None) if c.is_ascii() && !matches!(c, b'\n' | b'\r' | b'"') => Some(c),
            _ => None,
        }
    })
}

/// A header name as it is looked up: trimmed, lower case, spaces and dashes as underscores.
fn normalize(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        match c {
            'A'..='Z' => out.push(c.to_ascii_lowercase()),
            ' ' | '-' | '.' => out.push('_'),
            _ => out.push(c),
        }
    }
    out
}

/// Whether the header has a column of any of these names.
fn has_any(header: &HashMap<String, usize>, names: &[&str]) -> bool {
    names.iter().any(|name| header.contains_key(*name))
}

/// The first non-empty value among the columns named by any of `names`.
fn cell<'a>(header: &HashMap<String, usize>, row: &'a [String], names: &[&str]) -> &'a str {
    for name in names {
        if let Some(&i) = header.get(*name) {
            if let Some(v) = row.get(i) {
                let v = v.trim();
                if !v.is_empty() {
                    return v;
                }
            }
        }
    }
    ""
}

const NAME: &[&str] = &["name", "display_name", "label", "title"];
const NAME_EN: &[&str] = &["name_en", "name:en", "english_name"];
const NAME_DE: &[&str] = &["name_de", "name:de"];
const NAME_FR: &[&str] = &["name_fr", "name:fr"];
const NAME_IT: &[&str] = &["name_it", "name:it"];
const STREET: &[&str] = &["street", "strasse", "street_name", "road", "thoroughfare"];
const HOUSENUMBER: &[&str] = &["housenumber", "house_number", "hausnummer", "hnr", "hn"];
const POSTCODE: &[&str] = &["postcode", "post_code", "postal_code", "zip", "zipcode", "plz"];
const CITY: &[&str] = &["city", "town", "municipality", "gemeinde"];
const DISTRICT: &[&str] = &["district", "suburb", "bezirk", "city_district"];
const COUNTY: &[&str] = &["county"];
const STATE: &[&str] = &["state", "region", "province", "bundesland"];
const LOCALITY: &[&str] = &["locality", "neighbourhood", "neighborhood", "quarter"];
const LAT: &[&str] = &["lat", "latitude", "y"];
const LON: &[&str] = &["lon", "lng", "long", "longitude", "x"];
const IMPORTANCE: &[&str] = &["importance", "rank", "score"];
const KIND: &[&str] = &["kind", "feature"];
const ATYPE: &[&str] = &["type", "atype", "address_type"];
const KEY: &[&str] = &["key", "osm_key", "tag_key"];
const VALUE: &[&str] = &["value", "osm_value", "tag_value"];
/// Every column name the reader knows, for checking the targets of a mapping.
const COLUMNS: [&[&str]; 20] = [
    NAME,
    NAME_EN,
    NAME_DE,
    NAME_FR,
    NAME_IT,
    STREET,
    HOUSENUMBER,
    POSTCODE,
    CITY,
    DISTRICT,
    COUNTY,
    STATE,
    LOCALITY,
    LAT,
    LON,
    IMPORTANCE,
    KIND,
    ATYPE,
    KEY,
    VALUE,
];

/// Whether a mapping may rename a column to this name: the reader knows it after normalization.
pub fn is_column(name: &str) -> bool {
    let name = normalize(name);
    COLUMNS.iter().any(|aliases| aliases.contains(&name.as_str()))
}

/// One row as a place, or the reason it cannot become one.
fn place(header: &HashMap<String, usize>, row: &[String], cc: &str) -> Result<Place, Skip> {
    // The point: without one the row cannot be a place.
    let lat: f64 = cell(header, row, LAT).parse().map_err(|_| Skip::NoCoordinate)?;
    let lon: f64 = cell(header, row, LON).parse().map_err(|_| Skip::NoCoordinate)?;
    if !lat.is_finite() || !lon.is_finite() || !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return Err(Skip::NoCoordinate);
    }
    // The name and what it addresses.
    let name = cell(header, row, NAME);
    let housenumber = cell(header, row, HOUSENUMBER).to_string();
    let locality = cell(header, row, LOCALITY).to_string();
    // an address without a street belongs to its quarter or town, as in the Photon dump
    let mut street = cell(header, row, STREET).to_string();
    if street.is_empty() && !housenumber.is_empty() {
        street = if locality.is_empty() { cell(header, row, CITY).to_string() } else { locality.clone() };
    }

    let mut names: Vec<String> = Vec::new();
    if !name.is_empty() {
        names.push(name.to_string());
    }
    // several names in one field, separated by semicolons: the whole first, then each part
    for part in name.split(';') {
        let part = part.trim();
        if !part.is_empty() && !names.iter().any(|n| n == part) && names.len() < 12 {
            names.push(part.to_string());
        }
    }
    // A row needs something to index: a name, or a house number on a street. A street alone is not
    // enough, because the builder creates a street entry only for a row that carries a name.
    if names.is_empty() && (housenumber.is_empty() || street.is_empty()) {
        return Err(Skip::NoName);
    }

    let atype = cell(header, row, ATYPE).to_ascii_lowercase();
    // An explicit kind wins; otherwise a nameless row with a number is a house, a named address is
    // an object (its house entry is added anyway), and a street or admin type decides the rest.
    let kind = match cell(header, row, KIND).to_ascii_lowercase().as_str() {
        "place" => Kind::Place,
        "street" => Kind::Street,
        "poi" => Kind::Poi,
        "house" => Kind::House,
        _ if !housenumber.is_empty() && !street.is_empty() && names.is_empty() => Kind::House,
        _ if !housenumber.is_empty() && !street.is_empty() => Kind::Poi,
        _ if atype == "street" => Kind::Street,
        _ if street.is_empty() && matches!(atype.as_str(), "locality" | "district" | "city" | "county" | "state" | "country") => {
            Kind::Place
        }
        _ => Kind::Poi,
    };
    if kind == Kind::House && (street.is_empty() || housenumber.is_empty()) {
        // A house needs a street and a number: without either the builder stores nothing.
        return Err(Skip::NoName);
    }
    let atype = if atype.is_empty() {
        match kind {
            Kind::House => "house",
            Kind::Street => "street",
            _ => "",
        }
        .to_string()
    } else {
        atype
    };

    // The admin fields, then the translated names.
    let mut city = cell(header, row, CITY).to_string();
    if kind == Kind::Place && names.first().is_some_and(|n| n.eq_ignore_ascii_case(&city)) {
        city.clear(); // a town is not "in" itself
    }
    let name_en = cell(header, row, NAME_EN).to_string();
    let mut lang_names = Vec::new();
    for (code, columns) in [(1u8, NAME_DE), (2, NAME_FR), (3, NAME_IT)] {
        let v = cell(header, row, columns);
        if !v.is_empty() {
            lang_names.push((code, v.to_string()));
        }
    }

    Ok(Place {
        kind,
        key: cell(header, row, KEY).to_string(),
        value: cell(header, row, VALUE).to_string(),
        names,
        name_en,
        housenumber,
        street,
        postcode: cell(header, row, POSTCODE).to_string(),
        city,
        district: cell(header, row, DISTRICT).to_string(),
        county: cell(header, row, COUNTY).to_string(),
        state: cell(header, row, STATE).to_string(),
        cc: cc.to_string(),
        locality,
        lon,
        lat,
        importance: cell(header, row, IMPORTANCE)
            .parse::<f32>()
            .ok()
            // NaN would pass clamp and later rank as the maximum importance
            .filter(|v| v.is_finite())
            .unwrap_or(0.05)
            .clamp(0.0, 1.0),
        atype,
        lang_names,
        ..Place::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn read_all(text: &str) -> (Stats, Vec<Place>) {
        let mut out = Vec::new();
        let stats = read(Cursor::new(text), None, &HashMap::new(), "at", |p| out.push(p)).unwrap();
        (stats, out)
    }

    #[test]
    fn comma_table_maps_an_address() {
        let (stats, places) = read_all(
            "name,street,housenumber,postcode,city,lat,lon\n\
             ,Mariahilfer Strasse,120,1070,Wien,48.2,16.34\n",
        );
        assert_eq!(stats, Stats { rows: 1, places: 1, no_coordinate: 0, no_name: 0, control: 0 });
        let p = &places[0];
        assert_eq!(p.kind, Kind::House);
        assert_eq!(p.street, "Mariahilfer Strasse");
        assert_eq!(p.housenumber, "120");
        assert_eq!(p.postcode, "1070");
        assert_eq!(p.city, "Wien");
        assert_eq!(p.atype, "house");
        assert_eq!(p.cc, "at");
    }

    #[test]
    fn tab_table_is_sniffed() {
        let (_, places) = read_all("name\tlat\tlon\nStephansdom\t48.21\t16.37\n");
        assert_eq!(places.len(), 1);
        assert_eq!(places[0].names[0], "Stephansdom");
    }

    #[test]
    fn semicolon_table_is_sniffed() {
        let (_, places) = read_all("name;lat;lon\nStephansdom;48.21;16.37\n");
        assert_eq!(places.len(), 1);
    }

    #[test]
    fn quoted_fields_keep_their_delimiter() {
        let (_, places) = read_all("name,street,lat,lon\n\"Gasthaus, Zur Post\",Hauptstrasse 1,48.2,16.3\n");
        assert_eq!(places[0].names[0], "Gasthaus, Zur Post");
        assert_eq!(places[0].street, "Hauptstrasse 1");
    }

    #[test]
    fn a_quoted_field_may_span_lines() {
        let (_, places) = read_all("name,lat,lon\n\"Zur\nPost\",48.2,16.3\n");
        assert_eq!(places[0].names[0], "Zur\nPost");
    }

    #[test]
    fn rows_without_coordinates_or_name_are_skipped() {
        let (stats, places) = read_all(
            "name,lat,lon\n\
             Ohne Koordinaten,,\n\
             ,48.2,16.3\n\
             Kapelle,48.2,16.3\n",
        );
        assert_eq!(stats, Stats { rows: 3, places: 1, no_coordinate: 1, no_name: 1, control: 0 });
        assert_eq!(places.len(), 1);
    }

    #[test]
    fn coordinates_out_of_range_are_skipped() {
        let (stats, _) = read_all("name,lat,lon\nFalsch,148.2,16.3\n");
        assert_eq!(stats.no_coordinate, 1);
    }

    #[test]
    fn explicit_kind_and_type_win() {
        let (_, places) = read_all("name,type,kind,lat,lon\nWien,city,place,48.2,16.3\n");
        assert_eq!(places[0].kind, Kind::Place);
    }

    #[test]
    fn a_place_is_not_in_itself() {
        let (_, places) = read_all("name,city,type,lat,lon\nWien,Wien,city,48.2,16.3\n");
        assert!(places[0].city.is_empty());
    }

    #[test]
    fn an_unterminated_quote_is_an_error() {
        // Everything after the open quote used to be dropped without a word.
        let err = read(Cursor::new("name,lat,lon\n\"unclosed,48.2,16.3\n"), None, &HashMap::new(), "at", |_| {}).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("quoted field"), "{err}");
    }

    #[test]
    fn a_quote_inside_a_field_is_an_ordinary_character() {
        let (_, places) = read_all("name,lat,lon\nGasthaus \"Zur Post,48.2,16.3\n");
        assert_eq!(places.len(), 1);
        assert_eq!(places[0].names[0], "Gasthaus \"Zur Post");
    }

    #[test]
    fn a_table_without_a_coordinate_column_is_an_error() {
        // A misspelled header used to skip every row and call the build a success.
        let err = read(Cursor::new("name,city\nX,Wien\n"), None, &HashMap::new(), "at", |_| {}).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("lat"), "{err}");
    }

    #[test]
    fn a_street_without_name_or_number_is_skipped() {
        // Builder::add would create no entry for it, so it must not be counted as a place.
        let (stats, _) = read_all("name,street,lat,lon\n,Mariahilfer Strasse,48.2,16.3\n");
        assert_eq!(stats, Stats { rows: 1, places: 0, no_coordinate: 0, no_name: 1, control: 0 });
    }

    #[test]
    fn a_house_number_without_a_street_is_skipped() {
        let (stats, _) = read_all("name,street,housenumber,lat,lon\n,,7,48.2,16.3\n");
        assert_eq!(stats, Stats { rows: 1, places: 0, no_coordinate: 0, no_name: 1, control: 0 });
    }

    #[test]
    fn a_house_number_borrows_its_town_as_the_street() {
        let (stats, places) = read_all("name,street,housenumber,city,lat,lon\n,,7,Wien,48.2,16.3\n");
        assert_eq!(stats.places, 1);
        assert_eq!(places[0].street, "Wien");
    }

    #[test]
    fn the_type_is_read_case_insensitively() {
        let (_, places) = read_all("name,type,lat,lon\nGross,Street,48.2,16.3\n");
        assert_eq!(places[0].kind, Kind::Street);
        assert_eq!(places[0].atype, "street");
    }

    #[test]
    fn a_non_finite_importance_falls_back_to_the_default() {
        for value in ["NaN", "inf", "-inf"] {
            let (_, places) = read_all(&format!("name,importance,lat,lon\nX,{value},48.2,16.3\n"));
            assert_eq!(places[0].importance, 0.05, "{value}");
        }
        let (_, places) = read_all("name,importance,lat,lon\nX,0.7,48.2,16.3\n");
        assert_eq!(places[0].importance, 0.7);
    }

    #[test]
    fn a_mapping_collision_resolves_the_same_way_every_run() {
        // "a-b" and "a_b" both normalize to "a_b"; the first in sorted order wins, whatever the hash order.
        let mapping: HashMap<String, String> =
            [("a-b".to_string(), "street".to_string()), ("a_b".to_string(), "name".to_string())].into_iter().collect();
        let mut out = Vec::new();
        read(Cursor::new("a_b,housenumber,lat,lon\nHauptstrasse,7,48.2,16.3\n"), None, &mapping, "at", |p| out.push(p)).unwrap();
        assert_eq!(out[0].street, "Hauptstrasse");
    }

    #[test]
    fn known_column_names() {
        assert!(is_column("Street"));
        assert!(is_column("plz"));
        assert!(!is_column("straße"));
    }

    #[test]
    fn doubled_quotes_are_one_quote() {
        let (_, places) = read_all("name,lat,lon\n\"a\"\"b\",48.2,16.3\n");
        assert_eq!(places[0].names[0], "a\"b");
        let (_, places) = read_all("name,lat,lon\n\"\"\"a\",48.2,16.3\n");
        assert_eq!(places[0].names[0], "\"a");
    }

    #[test]
    fn a_lone_cr_inside_quotes_is_kept_and_counted() {
        let (stats, places) = read_all("name,lat,lon\n\"a\rb\",48.2,16.3\n");
        assert_eq!(places[0].names[0], "a\rb");
        assert_eq!(stats.control, 1);
        // CRLF is not a control character in the data: its CR is dropped
        let (stats, _) = read_all("name,lat,lon\r\nKapelle,48.2,16.3\r\n");
        assert_eq!(stats.control, 0);
    }

    #[test]
    fn crlf_and_header_aliases() {
        let (_, places) = read_all("Name,Latitude,Longitude,Zip\r\nTestort,48.2,16.3,1010\r\n");
        assert_eq!(places.len(), 1);
        assert_eq!(places[0].names[0], "Testort");
        assert_eq!(places[0].postcode, "1010");
    }

    #[test]
    fn a_quoted_field_may_contain_crlf() {
        let (_, places) = read_all("name,lat,lon\r\n\"Zur\r\nPost\",48.2,16.3\r\n");
        assert_eq!(places[0].names[0], "Zur\nPost");
    }

    #[test]
    fn a_mapping_renames_columns() {
        // Without the mapping the German street column is unknown and the house number has no street.
        let mapping: HashMap<String, String> = [("Straße".to_string(), "street".to_string())].into_iter().collect();
        let (_, places) = {
            let mut out = Vec::new();
            let stats =
                read(Cursor::new("name,Straße,housenumber,lat,lon\nX,Hauptstrasse,1,48.2,16.3\n"), None, &mapping, "at", |p| out.push(p))
                    .unwrap();
            (stats, out)
        };
        assert_eq!(places[0].street, "Hauptstrasse");
        assert_eq!(places[0].housenumber, "1");
    }

    #[test]
    fn a_mapping_does_not_change_values() {
        // A mapping is a column mapping: a street named "Kapelle" must keep its name.
        let mapping: HashMap<String, String> = [("kapelle".to_string(), "street".to_string())].into_iter().collect();
        let mut out = Vec::new();
        read(Cursor::new("name,lat,lon\nKapelle,48.2,16.3\n"), None, &mapping, "at", |p| out.push(p)).unwrap();
        assert_eq!(out[0].names[0], "Kapelle");
    }

    #[test]
    fn a_table_that_is_not_utf8_is_an_error() {
        // Latin-1 "Café" (the é is one byte, not UTF-8): German CSV exports often come in this encoding.
        let input: &[u8] = b"name,lat,lon\nCaf\xe9,48.2,16.3\n";
        let err = read(Cursor::new(input), None, &HashMap::new(), "at", |_| {}).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("UTF-8"), "{err}");
        assert!(err.to_string().contains("line 2"), "{err}");
    }

    #[test]
    fn a_bom_before_a_quoted_header_is_dropped() {
        // Excel writes a BOM in front of the first header, often quoted.
        let input: &[u8] = b"\xef\xbb\xbf\"name\",\"lat\",\"lon\"\nKapelle,48.2,16.3\n";
        let mut out = Vec::new();
        let stats = read(Cursor::new(input), None, &HashMap::new(), "at", |p| out.push(p)).unwrap();
        assert_eq!(stats.places, 1);
        assert_eq!(out[0].names[0], "Kapelle");
    }

    #[test]
    fn a_house_without_a_number_is_skipped() {
        // Builder::add stores nothing for a named Kind::House, so it must not be counted as a place.
        let (stats, _) = read_all("name,street,kind,lat,lon\nX,Hauptstrasse,house,48.2,16.3\n");
        assert_eq!(stats, Stats { rows: 1, places: 0, no_coordinate: 0, no_name: 1, control: 0 });
    }

    #[test]
    fn separators_by_name_or_character() {
        assert_eq!(separator("tab"), Some(b'\t'));
        assert_eq!(separator("Comma"), Some(b','));
        assert_eq!(separator("|"), Some(b'|'));
        // a single character keeps its case; only the words are case-insensitive
        assert_eq!(separator("A"), Some(b'A'));
        assert_eq!(separator("\""), None);
        assert_eq!(separator(""), None);
        assert_eq!(separator("ab"), None);
    }
}
