//! Source: Austria's address register (BEV "Adresse Relationale Tabellen", CC BY 4.0).
//!
//! Every address of the country with its access point: a street of a municipality and a postcode becomes one
//! register street with all its house numbers. OpenStreetMap then adds the names, the importance and the numbers
//! the register writes differently.
use crate::build::RegisterStreet;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::Path;

// the districts of Vienna by postcode (1010 Innere Stadt ... 1230 Liesing): the register names only "Wien"
const WIEN: [&str; 23] = [
    "Innere Stadt",
    "Leopoldstadt",
    "Landstraße",
    "Wieden",
    "Margareten",
    "Mariahilf",
    "Neubau",
    "Josefstadt",
    "Alsergrund",
    "Favoriten",
    "Simmering",
    "Meidling",
    "Hietzing",
    "Penzing",
    "Rudolfsheim-Fünfhaus",
    "Ottakring",
    "Hernals",
    "Währing",
    "Döbling",
    "Brigittenau",
    "Floridsdorf",
    "Donaustadt",
    "Liesing",
];
pub fn wien_district(postcode: &str) -> Option<&'static str> {
    let n: usize = postcode.parse().ok()?;
    if !(1010..=1239).contains(&n) {
        return None;
    }
    WIEN.get(n / 10 % 100 - 1).copied()
}

/// Gauss-Krüger on MGI (EPSG:31254 to 31256) to WGS 84.
pub fn to_wgs84(rw: f64, hw: f64, epsg: u32) -> Option<(f64, f64)> {
    const BESSEL_A: f64 = 6377397.155;
    const BESSEL_F: f64 = 1.0 / 299.1528128;
    const WGS_A: f64 = 6378137.0;
    const WGS_F: f64 = 1.0 / 298.257223563;
    const SHIFT: [f64; 7] = [577.326, 90.129, 463.919, 5.137, 1.474, 5.297, 2.4232];
    let meridian: f64 = match epsg {
        31254 => 10.0 + 20.0 / 60.0,
        31255 => 13.0 + 20.0 / 60.0,
        31256 => 16.0 + 20.0 / 60.0,
        _ => return None,
    };
    let n = BESSEL_F / (2.0 - BESSEL_F);
    let a = BESSEL_A / (1.0 + n) * (1.0 + n * n / 4.0 + n.powi(4) / 64.0);
    let beta = [n / 2.0 - 2.0 * n * n / 3.0 + 37.0 * n.powi(3) / 96.0, n * n / 48.0 + n.powi(3) / 15.0, 17.0 * n.powi(3) / 480.0];
    let delta = [2.0 * n - 2.0 * n * n / 3.0 - 2.0 * n.powi(3), 7.0 * n * n / 3.0 - 8.0 * n.powi(3) / 5.0, 56.0 * n.powi(3) / 15.0];
    let e2b = BESSEL_F * (2.0 - BESSEL_F);
    let e2w = WGS_F * (2.0 - WGS_F);
    let (xi, eta) = ((hw + 5000000.0) / a, rw / a);
    let (mut xi2, mut eta2) = (xi, eta);
    for (j, b) in beta.iter().enumerate() {
        let j = (j + 1) as f64;
        xi2 -= b * (2.0 * j * xi).sin() * (2.0 * j * eta).cosh();
        eta2 -= b * (2.0 * j * xi).cos() * (2.0 * j * eta).sinh();
    }
    let chi = (xi2.sin() / eta2.cosh()).asin();
    let mut lat = chi;
    for (j, d) in delta.iter().enumerate() {
        lat += d * (2.0 * (j + 1) as f64 * chi).sin();
    }
    let lon = meridian.to_radians() + eta2.sinh().atan2(xi2.cos());
    let nb = BESSEL_A / (1.0 - e2b * lat.sin().powi(2)).sqrt();
    let (x, y, z) = (nb * lat.cos() * lon.cos(), nb * lat.cos() * lon.sin(), nb * (1.0 - e2b) * lat.sin());
    let (rx, ry, rz) = ((SHIFT[3] / 3600.0).to_radians(), (SHIFT[4] / 3600.0).to_radians(), (SHIFT[5] / 3600.0).to_radians());
    let s = 1.0 + SHIFT[6] * 1e-6;
    let xx = SHIFT[0] + s * (x - rz * y + ry * z);
    let yy = SHIFT[1] + s * (rz * x + y - rx * z);
    let zz = SHIFT[2] + s * (-ry * x + rx * y + z);
    let p = xx.hypot(yy);
    let mut la = zz.atan2(p * (1.0 - e2w));
    for _ in 0..4 {
        let nw = WGS_A / (1.0 - e2w * la.sin().powi(2)).sqrt();
        let h = p / la.cos() - nw;
        la = zz.atan2(p * (1.0 - e2w * nw / (nw + h)));
    }
    Some((yy.atan2(xx).to_degrees(), la.to_degrees()))
}

/// One line of the register's CSV files: semicolons, values in quotes.
fn csv_fields(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = line.trim_end_matches(['\r', '\n']).chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ';' if !quoted => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out
}
fn csv_rows(path: &Path, mut each: impl FnMut(&HashMap<String, usize>, &[String])) -> std::io::Result<usize> {
    let f = BufReader::with_capacity(1 << 20, std::fs::File::open(path)?);
    let mut head: HashMap<String, usize> = HashMap::new();
    let mut n = 0;
    for (i, line) in f.lines().enumerate() {
        let line = line?;
        let fields = csv_fields(&line);
        if i == 0 {
            for (j, h) in fields.iter().enumerate() {
                head.insert(h.trim_start_matches('\u{feff}').to_string(), j);
            }
            continue;
        }
        each(&head, &fields);
        n += 1;
    }
    Ok(n)
}
fn col<'a>(head: &HashMap<String, usize>, row: &'a [String], name: &str) -> &'a str {
    head.get(name).and_then(|&i| row.get(i)).map(|s| s.as_str()).unwrap_or("")
}

/// The number as written on the house: none for a plot number or a bare word.
fn house_number(plot: &str, text: &str) -> Option<String> {
    if plot == "1" {
        return None;
    }
    let h = text.trim().split('-').map(str::trim).collect::<Vec<_>>().join("-");
    if !h.bytes().any(|b| b.is_ascii_digit()) && h.len() > 1 && !h.contains('-') {
        return None;
    }
    (!h.is_empty()).then_some(h)
}

/// Reads the register's tables from a directory (GEMEINDE.csv, STRASSE.csv, ADRESSE.csv) and hands on every
/// street. Returns the date of the data.
pub fn read(dir: &Path, mut each: impl FnMut(RegisterStreet)) -> std::io::Result<String> {
    let mut date = String::new();
    if let Ok(s) = std::fs::read(dir.join("Aktualitaetsstand.txt")) {
        let t: String = s.iter().map(|&b| b as char).collect();
        if let Some(i) = t.find(|c: char| c.is_ascii_digit()) {
            date = t[i..].chars().take(10).collect();
        }
    }
    let mut towns: HashMap<String, String> = HashMap::new();
    csv_rows(&dir.join("GEMEINDE.csv"), |h, r| {
        towns.insert(col(h, r, "GKZ").into(), col(h, r, "GEMEINDENAME").trim().into());
    })?;
    // street code -> name, place, municipality, name with its addition
    let mut streets: HashMap<String, (String, String, String, String)> = HashMap::new();
    csv_rows(&dir.join("STRASSE.csv"), |h, r| {
        // (an addition that belongs to the name, "Kirchengasse" "Neubau" where Wien has two: the name as on the
        // sign, and the name with its addition as one more name)
        let name = col(h, r, "STRASSENNAME").trim().to_string();
        let extra = col(h, r, "STRASSENNAMENZUSATZ").trim();
        let full = if !extra.is_empty() && col(h, r, "SZUSADRBEST") == "1" { format!("{name} {extra}") } else { String::new() };
        let town = towns.get(col(h, r, "GKZ")).cloned().unwrap_or_default();
        let place = {
            let z = col(h, r, "ZUSTELLORT").trim();
            if z.is_empty() {
                town.clone()
            } else {
                z.to_string()
            }
        };
        streets.insert(col(h, r, "SKZ").into(), (name, place, town, full));
    })?;
    let mut groups: HashMap<(String, String), RegisterStreet> = HashMap::new();
    csv_rows(&dir.join("ADRESSE.csv"), |h, r| {
        let (rw, hw) = (col(h, r, "RW"), col(h, r, "HW"));
        let Some((name, place, town, full)) = streets.get(col(h, r, "SKZ")) else { return };
        let (Ok(rw), Ok(hw), Ok(epsg)) = (rw.parse::<f64>(), hw.parse::<f64>(), col(h, r, "EPSG").parse::<u32>()) else { return };
        let Some((lon, lat)) = to_wgs84(rw, hw, epsg) else { return };
        let plz = col(h, r, "PLZ").to_string();
        let s = groups.entry((col(h, r, "SKZ").to_string(), plz.clone())).or_insert_with(|| RegisterStreet {
            names: if full.is_empty() { vec![name.clone()] } else { vec![name.clone(), full.clone()] },
            postcode: plz.clone(),
            city: place.clone(),
            district: if place == "Wien" {
                wien_district(&plz).unwrap_or("").to_string()
            } else if town != place {
                town.clone()
            } else {
                String::new()
            },
            cc: "at".into(),
            numbers: Vec::new(),
        });
        let number = house_number(col(h, r, "GNRADRESSE"), col(h, r, "HNR_ADR_ZUSAMMEN")).unwrap_or_default();
        s.numbers.push((number, lon, lat));
    })?;
    let mut all: Vec<_> = groups.into_iter().collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all.into_iter().for_each(|(_, s)| each(s));
    Ok(date)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stephansplatz() {
        // St. Stephen's Cathedral in MGI / Austria GK East
        let (lon, lat) = to_wgs84(2_869.0, 341_190.0, 31256).unwrap();
        assert!((lon - 16.372).abs() < 0.01 && (lat - 48.208).abs() < 0.01, "{lon} {lat}");
    }
    #[test]
    fn vienna_districts() {
        assert_eq!(wien_district("1010"), Some("Innere Stadt"));
        assert_eq!(wien_district("1230"), Some("Liesing"));
        assert_eq!(wien_district("8010"), None);
    }
}
