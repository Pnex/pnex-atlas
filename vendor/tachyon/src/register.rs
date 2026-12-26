//! Universal official address register reader for `tachyon build`.
//!
//! Enriches OpenStreetMap shards with authoritative open government address registers before OSM
//! records are merged in (the same mechanism as `register_at`, generalised globally).
//!
//! Supported formats (plain, `.gz`, or `.zst`, auto-detected from header/structure):
//! - **Austria (BEV)** relational directory (`GEMEINDE.csv`, `STRASSE.csv`, `ADRESSE.csv`, MGI EPSG:31254..31256)
//! - **Overture Maps Addresses** GeoJSON / GeoJSONSeq / NDJSON (`country`, `street`, `number`, `postcode`, `address_levels`)
//! - **OpenAddresses** CSV and GeoJSON (`LON`, `LAT`, `NUMBER`, `STREET`, `CITY`, `DISTRICT`, `POSTCODE`)
//! - **France (BAN)** CSV (`nom_voie`, `numero`, `rep`, `code_postal`, `nom_commune`, WGS84 / Lambert-93 EPSG:2154)
//! - **Switzerland (swisstopo)** CSV (`STN_LABEL`, `ADR_NUMBER`, `ZIP_LABEL`, `COM_NAME`, LV95 EPSG:2056)
//! - **Netherlands (Kadaster BAG)** CSV/GeoJSON (`openbareruimtenaam`, `huisnummer`, `huisletter`, `huisnummertoevoeging`, `postcode`, `woonplaatsnaam`, WGS84 / RD New EPSG:28992)
//! - **Germany (Open-Data state Hauskoordinaten)** CSV (WGS84 / ETRS89 UTM 32N EPSG:25832 & 33N EPSG:25833)
//! - **Denmark (DAR / DAWA)** CSV (`vejnavn`, `husnr`, `postnr`, `postnrnavn`, WGS84 / UTM 32N)
//! - **Norway (Kartverket Matrikkelen)** CSV (`adressenavn`, `adressenummer`, `adressebokstav`, `postnummer`, `poststed`, WGS84 / UTM 32N/33N)
//! - **USA (USDOT NAD)** CSV (`Add_Number`, `St_PreDir`, `St_Name`, `St_PosTyp`, `St_PosDir`, `Post_Comm`, `Post_Code`)
//! - **Canada (StatCan ODA / NAR)** CSV (`STREET_NO`, `STREET_NAME`, `STREET_TYPE`, `STREET_DIR`, `CITY`, `POSTAL_CODE`)
//! - **New Zealand (LINZ)** CSV (`full_road_name` / `road_name`, `full_address_number` / `address_number`, `town_city`, `suburb_locality`, WGS84 / WKT)
//! - **Australia (Geoscape G-NAF)** CSV/PSV (`NUMBER_FIRST`, `STREET_NAME`, `STREET_TYPE_CODE`, `LOCALITY_NAME`, `POSTCODE`)
//! - **Czechia (CUZK RUIAN)** CSV (`Ulice`, `Cislo domovni`, `Cislo orientacni`, `PSC`, `Obec`, WGS84 / S-JTSK EPSG:5514)
//! - **Poland (GUGiK PRG)** CSV (`ulica`, `numer`, `kod`, `miejscowosc`, WGS84 / PUWG 1992 EPSG:2180)
//! - Any other open government CSV/TSV/GeoJSON register with standard address columns.
use crate::batch::{detect_sep, split_csv_line};
use crate::build::RegisterStreet;
use crate::register_at;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};

/// Summary returned after reading one register into a builder.
#[derive(Clone, Debug, Default)]
pub struct RegisterInfo {
    pub source_label: String,
    pub streets: usize,
    pub numbers: u64,
}

/// One configured register source (`cc: None` means auto-detect country per record or match the active shard).
#[derive(Clone, Debug)]
pub struct RegisterSpec {
    pub cc: Option<String>,
    pub path: PathBuf,
}

impl RegisterSpec {
    /// Parses `[cc:]<path>` (note: single-letter Windows drive prefixes like `C:\...` are kept intact as paths).
    pub fn parse(raw: &str) -> Self {
        if let Some((left, right)) = raw.split_once(':') {
            let cc = left.trim().to_ascii_lowercase();
            let valid_cc = (2..=4).contains(&cc.len()) && cc.bytes().all(|b| b.is_ascii_lowercase());
            if valid_cc && !right.is_empty() && !Path::new(raw).exists() {
                return Self { cc: Some(cc), path: PathBuf::from(right) };
            }
        }
        Self { cc: infer_cc_from_path(Path::new(raw)), path: PathBuf::from(raw) }
    }

    /// True if this spec applies to country shard `cc`.
    pub fn matches_cc(&self, cc: &str) -> bool {
        match &self.cc {
            Some(c) => c == cc,
            None => true,
        }
    }
}

/// Infers an ISO-3166-1 alpha-2 country code from a filename or directory name like `fr.csv.gz`, `ch_2056.csv`,
/// `at/`, or `adresses-france.csv.gz`. Returns `None` for multi-country files (`overture.ndjson.zst`, `addresses.csv`).
pub fn infer_cc_from_path(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    let stem = name
        .trim_end_matches(".zst")
        .trim_end_matches(".gz")
        .trim_end_matches(".geojsonseq")
        .trim_end_matches(".geojson")
        .trim_end_matches(".ndjson")
        .trim_end_matches(".jsonl")
        .trim_end_matches(".csv")
        .trim_end_matches(".tsv")
        .trim_end_matches(".psv");
    if stem.len() == 2 && stem.bytes().all(|b| b.is_ascii_lowercase()) {
        return Some(stem.to_string());
    }
    let first = stem.split(['-', '_', '.']).next().unwrap_or("");
    if first.len() == 2 && first.bytes().all(|b| b.is_ascii_lowercase()) {
        return Some(first.to_string());
    }
    if stem.contains("adresses-france") || stem.contains("france") {
        return Some("fr".into());
    }
    if stem.contains("gebaeudeadressverzeichnis_ch") || stem.contains("swisstopo") {
        return Some("ch".into());
    }
    None
}

/// Discovers all register files and subdirectories inside `dir` (non-recursive except BEV directories).
pub fn scan_dir(dir: &Path) -> io::Result<Vec<RegisterSpec>> {
    let mut entries: Vec<PathBuf> = Vec::new();
    for e in std::fs::read_dir(dir)? {
        let p = e?.path();
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.starts_with('.') {
            continue;
        }
        entries.push(p);
    }
    entries.sort();
    let mut specs = Vec::new();
    for p in entries {
        if p.is_dir() {
            if is_bev_dir(&p) {
                specs.push(RegisterSpec { cc: Some("at".into()), path: p });
            } else {
                // Allow per-country subdirectories like `registers/de/by.csv.gz`, `registers/de/nw.csv.gz`
                let dir_cc = infer_cc_from_path(&p);
                let mut sub: Vec<PathBuf> = std::fs::read_dir(&p)?
                    .filter_map(|e| e.ok().map(|x| x.path()))
                    .filter(|x| x.is_file())
                    .collect();
                sub.sort();
                for f in sub {
                    let cc = dir_cc.clone().or_else(|| infer_cc_from_path(&f));
                    specs.push(RegisterSpec { cc, path: f });
                }
            }
        } else if p.is_file() {
            specs.push(RegisterSpec { cc: infer_cc_from_path(&p), path: p });
        }
    }
    Ok(specs)
}

fn is_bev_dir(p: &Path) -> bool {
    p.is_dir() && p.join("GEMEINDE.csv").is_file() && p.join("STRASSE.csv").is_file() && p.join("ADRESSE.csv").is_file()
}

// ============================================================================
// Pure-Rust Coordinate Reference System (CRS) -> WGS 84 (lon, lat) converters
// ============================================================================

/// Swiss LV95 / CH1903+ (`EPSG:2056`) to WGS 84 `(lon, lat)` using swisstopo's official approximate
/// transformation (accurate to < 1 m across Switzerland and Liechtenstein).
pub fn lv95_to_wgs84(e: f64, n: f64) -> Option<(f64, f64)> {
    if !(2_450_000.0..=2_860_000.0).contains(&e) || !(1_050_000.0..=1_320_000.0).contains(&n) {
        return None;
    }
    let y = (e - 2_600_000.0) / 1_000_000.0;
    let x = (n - 1_200_000.0) / 1_000_000.0;
    let lon = 2.6779094
        + 4.728982 * y
        + 0.791484 * y * x
        + 0.1306 * y * x * x
        - 0.0436 * y * y * y;
    let lat = 16.9023892
        + 3.238272 * x
        - 0.270978 * y * y
        - 0.002528 * x * x
        - 0.0447 * y * y * x
        - 0.0140 * x * x * x;
    Some((lon * 100.0 / 36.0, lat * 100.0 / 36.0))
}

/// Dutch Amersfoort / RD New (`EPSG:28992`) to WGS 84 `(lon, lat)` using Kadaster's official
/// Schreutelkamp & Strang van Hees polynomial (accurate to < 0.5 m across the Netherlands).
pub fn rd_new_to_wgs84(x: f64, y: f64) -> Option<(f64, f64)> {
    if !(-10_000.0..=300_000.0).contains(&x) || !(280_000.0..=640_000.0).contains(&y) {
        return None;
    }
    let dx = (x - 155_000.0) * 1e-5;
    let dy = (y - 463_000.0) * 1e-5;
    const KP: &[(i32, i32, f64)] = &[
        (0, 1, 3235.65389),
        (2, 0, -32.58297),
        (0, 2, -0.24750),
        (2, 1, -0.84978),
        (0, 3, -0.06550),
        (2, 2, -0.01709),
        (1, 0, -0.00738),
        (4, 0, 0.00530),
        (2, 3, -0.00039),
        (4, 1, 0.00033),
        (1, 1, -0.00012),
    ];
    const KQ: &[(i32, i32, f64)] = &[
        (1, 0, 5260.52916),
        (1, 1, 105.94684),
        (1, 2, 2.45656),
        (3, 0, -0.81885),
        (1, 3, 0.05594),
        (3, 1, -0.05607),
        (0, 1, 0.01199),
        (3, 2, -0.00256),
        (1, 4, 0.00128),
        (0, 2, 0.00022),
        (2, 0, -0.00022),
        (5, 0, 0.00026),
    ];
    let sum_lat: f64 = KP.iter().map(|&(p, q, k)| k * dx.powi(p) * dy.powi(q)).sum();
    let sum_lon: f64 = KQ.iter().map(|&(p, q, k)| k * dx.powi(p) * dy.powi(q)).sum();
    Some((5.38720621 + sum_lon / 3600.0, 52.15517440 + sum_lat / 3600.0))
}

/// Generic Transverse Mercator inverse on WGS 84 / GRS 80 (accurate to < 1 mm).
/// Used for ETRS89/WGS84 UTM zones (DE, DK, NO, SE, FI, etc.) and Poland PUWG 1992 (`EPSG:2180`).
pub fn tm_wgs84_inverse(easting: f64, northing: f64, lon0_deg: f64, k0: f64, false_e: f64, false_n: f64) -> Option<(f64, f64)> {
    const A: f64 = 6_378_137.0;
    const F: f64 = 1.0 / 298.257223563;
    let n = F / (2.0 - F);
    let a = A / (1.0 + n) * (1.0 + n * n / 4.0 + n.powi(4) / 64.0);
    let beta = [
        n / 2.0 - 2.0 * n * n / 3.0 + 37.0 * n.powi(3) / 96.0,
        n * n / 48.0 + n.powi(3) / 15.0,
        17.0 * n.powi(3) / 480.0,
    ];
    let delta = [
        2.0 * n - 2.0 * n * n / 3.0 - 2.0 * n.powi(3),
        7.0 * n * n / 3.0 - 8.0 * n.powi(3) / 5.0,
        56.0 * n.powi(3) / 15.0,
    ];
    let xi = (northing - false_n) / (k0 * a);
    let eta = (easting - false_e) / (k0 * a);
    let (mut xi2, mut eta2) = (xi, eta);
    for (j, &b) in beta.iter().enumerate() {
        let m = 2.0 * (j + 1) as f64;
        xi2 -= b * (m * xi).sin() * (m * eta).cosh();
        eta2 -= b * (m * xi).cos() * (m * eta).sinh();
    }
    let chi = (xi2.sin() / eta2.cosh()).clamp(-1.0, 1.0).asin();
    let mut lat = chi;
    for (j, &d) in delta.iter().enumerate() {
        lat += d * (2.0 * (j + 1) as f64 * chi).sin();
    }
    let lon = lon0_deg.to_radians() + eta2.sinh().atan2(xi2.cos());
    let (lon_d, lat_d) = (lon.to_degrees(), lat.to_degrees());
    (lon_d.is_finite() && lat_d.is_finite() && (-180.0..=180.0).contains(&lon_d) && (-90.0..=90.0).contains(&lat_d))
        .then_some((lon_d, lat_d))
}

/// ETRS89 / WGS84 UTM Northern hemisphere (zone 1..=60, e.g. 32 for `EPSG:25832`, 33 for `EPSG:25833`) to WGS 84.
/// Also accepts German 8-digit prefixed eastings (`32_390_000` -> zone 32, easting `390_000`).
pub fn utm_north_to_wgs84(mut easting: f64, northing: f64, mut zone: u32) -> Option<(f64, f64)> {
    if easting >= 1_000_000.0 {
        let prefix = (easting / 1_000_000.0).floor() as u32;
        if (1..=60).contains(&prefix) {
            zone = prefix;
            easting -= (prefix as f64) * 1_000_000.0;
        }
    }
    if !(1..=60).contains(&zone) || !(100_000.0..=900_000.0).contains(&easting) || !(0.0..=10_000_000.0).contains(&northing) {
        return None;
    }
    let lon0 = (zone as f64 - 1.0) * 6.0 - 180.0 + 3.0;
    tm_wgs84_inverse(easting, northing, lon0, 0.9996, 500_000.0, 0.0)
}

/// Poland PUWG 1992 (`EPSG:2180`) to WGS 84 `(lon, lat)` (accurate to < 1 mm).
pub fn puwg1992_to_wgs84(easting: f64, northing: f64) -> Option<(f64, f64)> {
    if !(140_000.0..=900_000.0).contains(&easting) || !(120_000.0..=820_000.0).contains(&northing) {
        return None;
    }
    tm_wgs84_inverse(easting, northing, 19.0, 0.9993, 500_000.0, -5_300_000.0)
}

/// France RGF93 / Lambert-93 (`EPSG:2154`) to WGS 84 `(lon, lat)` (accurate to < 1 mm).
pub fn lambert93_to_wgs84(x: f64, y: f64) -> Option<(f64, f64)> {
    if !(50_000.0..=1_300_000.0).contains(&x) || !(6_000_000.0..=7_200_000.0).contains(&y) {
        return None;
    }
    const E: f64 = 0.0818191910428158; // GRS80 eccentricity
    const N: f64 = 0.725_607_765_053_267;
    const C: f64 = 11_754_255.426096;
    const XS: f64 = 700_000.0;
    const YS: f64 = 12_655_612.049876;
    const LON0: f64 = 3.0_f64 * std::f64::consts::PI / 180.0;
    let dx = x - XS;
    let dy = y - YS;
    let r = dx.hypot(dy);
    let gamma = dx.atan2(-dy);
    let lon = LON0 + gamma / N;
    let lat_iso = -(r / C).ln() / N;
    let mut lat = 2.0 * lat_iso.exp().atan() - std::f64::consts::FRAC_PI_2;
    for _ in 0..7 {
        let esin = E * lat.sin();
        lat = 2.0 * (lat_iso.exp() * ((1.0 + esin) / (1.0 - esin)).powf(E / 2.0)).atan() - std::f64::consts::FRAC_PI_2;
    }
    Some((lon.to_degrees(), lat.to_degrees()))
}

/// Czechia / Slovakia S-JTSK Krovak (`EPSG:5514`) to WGS 84 `(lon, lat)` (accurate to ~1 m).
/// Accepts either standard negative East North (`x = -743000, y = -1043000`) or RUIAN positive `Y, X` (`y = 743000, x = 1043000`).
pub fn sjtsk_to_wgs84(y_west: f64, x_south: f64) -> Option<(f64, f64)> {
    let (y, x) = (y_west.abs(), x_south.abs());
    if !(150_000.0..=950_000.0).contains(&y) || !(900_000.0..=1_400_000.0).contains(&x) {
        return None;
    }
    const A_B: f64 = 6_377_397.155_08;
    const E2_B: f64 = 0.006674372230614;
    let e = E2_B.sqrt();
    let r = x.hypot(y);
    const PHI0: f64 = 49.5 * std::f64::consts::PI / 180.0;
    const UQ: f64 = (59.0 + 42.0 / 60.0 + 42.6969 / 3600.0) * std::f64::consts::PI / 180.0;
    const S0: f64 = 78.5 * std::f64::consts::PI / 180.0;
    const K0: f64 = 0.9999;
    let alpha = (1.0 + (E2_B / (1.0 - E2_B)) * PHI0.cos().powi(4)).sqrt();
    let u0 = (PHI0.sin() / alpha).asin();
    let k = ((u0 / 2.0 + std::f64::consts::FRAC_PI_4).tan())
        / ((PHI0 / 2.0 + std::f64::consts::FRAC_PI_4).tan().powf(alpha)
            * ((1.0 - e * PHI0.sin()) / (1.0 + e * PHI0.sin())).powf(alpha * e / 2.0));
    let n = S0.sin();
    let r_sphere = A_B * (1.0 - E2_B).sqrt() / (1.0 - E2_B * PHI0.sin().powi(2));
    let rho0 = K0 * r_sphere * S0.cos() / S0.sin();
    let ad = std::f64::consts::FRAC_PI_2 - UQ;
    let theta = y.atan2(x);
    let d_rot = theta / n;
    let s_ob = 2.0 * ((rho0 / r).powf(1.0 / n) * (S0 / 2.0 + std::f64::consts::FRAC_PI_4).tan()).atan()
        - std::f64::consts::FRAC_PI_2;
    let u = (ad.cos() * s_ob.sin() - ad.sin() * s_ob.cos() * d_rot.cos()).clamp(-1.0, 1.0).asin();
    let dv = (s_ob.cos() * d_rot.sin() / u.cos()).clamp(-1.0, 1.0).asin();
    let lam_ferro = 42.5_f64.to_radians() - dv / alpha;
    let lam_b = lam_ferro - (17.0_f64 + 40.0 / 60.0).to_radians();
    let mut phi_b = u;
    for _ in 0..8 {
        let t = ((u / 2.0 + std::f64::consts::FRAC_PI_4).tan() / k).powf(1.0 / alpha)
            * ((1.0 + e * phi_b.sin()) / (1.0 - e * phi_b.sin())).powf(e / 2.0);
        phi_b = 2.0 * t.atan() - std::f64::consts::FRAC_PI_2;
    }
    // 7-parameter Helmert shift Bessel 1841 -> WGS 84 (EPSG:1623)
    const DX: f64 = 589.0;
    const DY: f64 = 76.0;
    const DZ: f64 = 480.0;
    let nb = A_B / (1.0 - E2_B * phi_b.sin().powi(2)).sqrt();
    let (xb, yb, zb) = (
        nb * phi_b.cos() * lam_b.cos() + DX,
        nb * phi_b.cos() * lam_b.sin() + DY,
        nb * (1.0 - E2_B) * phi_b.sin() + DZ,
    );
    const WGS_A: f64 = 6_378_137.0;
    const WGS_F: f64 = 1.0 / 298.257223563;
    let e2w = WGS_F * (2.0 - WGS_F);
    let p = xb.hypot(yb);
    let mut lat = zb.atan2(p * (1.0 - e2w));
    for _ in 0..4 {
        let nw = WGS_A / (1.0 - e2w * lat.sin().powi(2)).sqrt();
        let h = p / lat.cos() - nw;
        lat = zb.atan2(p * (1.0 - e2w * nw / (nw + h)));
    }
    let (lon_d, lat_d) = (yb.atan2(xb).to_degrees(), lat.to_degrees());
    ((11.5..=23.5).contains(&lon_d) && (47.5..=51.5).contains(&lat_d)).then_some((lon_d, lat_d))
}

/// Converts a pair of numeric coordinates `(x, y)` to WGS 84 `(lon, lat)` according to country and value ranges.
fn resolve_coords(x: f64, y: f64, cc: &str, epsg: Option<u32>) -> Option<(f64, f64)> {
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    if let Some(code) = epsg {
        return match code {
            4326 | 4258 | 4167 | 4283 => ((-180.0..=180.0).contains(&x) && (-90.0..=90.0).contains(&y)).then_some((x, y)),
            31254..=31256 => register_at::to_wgs84(x, y, code),
            2056 => lv95_to_wgs84(x, y),
            28992 => rd_new_to_wgs84(x, y),
            2154 => lambert93_to_wgs84(x, y),
            2180 => puwg1992_to_wgs84(x, y),
            5514 => sjtsk_to_wgs84(x, y),
            25831..=25836 => utm_north_to_wgs84(x, y, code - 25800),
            32601..=32660 => utm_north_to_wgs84(x, y, code - 32600),
            _ => None,
        };
    }
    // WGS 84 geographic degrees
    if (-180.0..=180.0).contains(&x) && (-90.0..=90.0).contains(&y) && (x != 0.0 || y != 0.0) {
        return Some((x, y));
    }
    // Auto-detect national projected coordinates when clearly outside degree range
    match cc {
        "ch" | "li" => lv95_to_wgs84(x, y),
        "nl" => rd_new_to_wgs84(x, y),
        "fr" => lambert93_to_wgs84(x, y),
        "pl" => puwg1992_to_wgs84(x, y),
        "cz" | "sk" => sjtsk_to_wgs84(x, y),
        "de" => utm_north_to_wgs84(x, y, 32),
        "dk" => utm_north_to_wgs84(x, y, 32),
        "no" => utm_north_to_wgs84(x, y, 33),
        "se" => utm_north_to_wgs84(x, y, 33),
        "fi" => utm_north_to_wgs84(x, y, 35),
        _ => None,
    }
}

/// Parses a WKT point string such as `"POINT (174.7762 -41.2865)"` or `"SRID=4326;POINT(16.37 48.20)"`.
fn parse_wkt_point(wkt: &str) -> Option<(f64, f64)> {
    let s = wkt.trim();
    let start = s.find('(')?;
    let end = s[start + 1..].find(')')?;
    let mut parts = s[start + 1..start + 1 + end].split_whitespace();
    let x: f64 = parts.next()?.parse().ok()?;
    let y: f64 = parts.next()?.parse().ok()?;
    Some((x, y))
}

/// Opens a plain, `.gz`, or `.zst` file as a buffered reader.
fn open_reader(path: &Path) -> io::Result<Box<dyn BufRead>> {
    let f = File::open(path)?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "gz" => Ok(Box::new(BufReader::with_capacity(256 * 1024, flate2::read::MultiGzDecoder::new(f)))),
        "zst" => {
            let dec = zstd::stream::read::Decoder::new(f)?;
            Ok(Box::new(BufReader::with_capacity(256 * 1024, dec)))
        }
        _ => Ok(Box::new(BufReader::with_capacity(256 * 1024, f))),
    }
}

/// Reads any supported official address register at `path` for country `cc` and hands each grouped
/// `RegisterStreet` to `each` in deterministic order.
pub fn read(path: &Path, cc: &str, mut each: impl FnMut(RegisterStreet)) -> io::Result<RegisterInfo> {
    // 1. Austrian BEV relational directory
    if is_bev_dir(path) {
        let mut info = RegisterInfo::default();
        let date = register_at::read(path, |s| {
            info.streets += 1;
            info.numbers += s.numbers.len() as u64;
            each(s);
        })?;
        info.source_label = if date.is_empty() {
            "Österreichisches Adressregister, BEV (CC BY 4.0)".into()
        } else {
            format!("Österreichisches Adressregister, BEV (CC BY 4.0), {date}")
        };
        return Ok(info);
    }

    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
    let inner = name.trim_end_matches(".zst").trim_end_matches(".gz");
    if inner.ends_with(".geojson") || inner.ends_with(".geojsonseq") || inner.ends_with(".ndjson") || inner.ends_with(".jsonl") {
        read_ndjson(path, cc, each)
    } else {
        read_delimited(path, cc, each)
    }
}

/// Groups `(street, postcode, city, district)` records into deterministic `RegisterStreet`s.
struct StreetGrouper {
    cc: String,
    groups: HashMap<(String, String, String), RegisterStreet>,
    numbers: u64,
}

struct AddrRow<'a> {
    street: &'a str,
    number: &'a str,
    postcode: &'a str,
    city: &'a str,
    district: &'a str,
    lon: f64,
    lat: f64,
}

impl StreetGrouper {
    fn new(cc: &str) -> Self {
        Self { cc: cc.to_string(), groups: HashMap::new(), numbers: 0 }
    }

    fn push(&mut self, r: AddrRow<'_>) {
        let st = r.street.trim();
        let hn = r.number.trim();
        if st.is_empty() || hn.is_empty() {
            return;
        }
        let pc = r.postcode.trim();
        let ci = r.city.trim();
        let di = r.district.trim();
        let key = (st.to_lowercase(), pc.to_lowercase(), ci.to_lowercase());
        let entry = self.groups.entry(key).or_insert_with(|| RegisterStreet {
            names: vec![st.to_string()],
            postcode: pc.to_string(),
            city: ci.to_string(),
            district: di.to_string(),
            cc: self.cc.clone(),
            numbers: Vec::new(),
        });
        if entry.district.is_empty() && !di.is_empty() {
            entry.district = di.to_string();
        }
        entry.numbers.push((hn.to_string(), r.lon, r.lat));
        self.numbers += 1;
    }

    fn flush(self, mut each: impl FnMut(RegisterStreet)) -> (usize, u64) {
        let n_streets = self.groups.len();
        let n_nums = self.numbers;
        let mut all: Vec<_> = self.groups.into_iter().collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        for (_, mut s) in all {
            s.numbers.sort_by(|a, b| a.0.cmp(&b.0));
            s.numbers.dedup_by(|a, b| a.0 == b.0);
            each(s);
        }
        (n_streets, n_nums)
    }
}

/// Reads Overture Maps Addresses or OpenAddresses GeoJSON / GeoJSONSeq / NDJSON.
fn read_ndjson(path: &Path, cc: &str, each: impl FnMut(RegisterStreet)) -> io::Result<RegisterInfo> {
    let mut rd = open_reader(path)?;
    let mut grouper = StreetGrouper::new(cc);
    let mut is_overture = false;
    let mut datasets: Vec<String> = Vec::new();
    let mut line = String::new();
    loop {
        line.clear();
        if rd.read_line(&mut line)? == 0 {
            break;
        }
        let t = line.trim().trim_start_matches('\u{1e}'); // RFC 7464 GeoJSONSeq RS prefix
        if t.is_empty() || !t.starts_with('{') {
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(t) else {
            continue;
        };
        let Some(props) = v.get("properties").and_then(|p| p.as_object()) else {
            continue;
        };
        // Country filter when the file carries a country field (e.g. Overture Maps multi-country export)
        if let Some(rec_cc) = props.get("country").and_then(|c| c.as_str()) {
            if !rec_cc.is_empty() && !rec_cc.eq_ignore_ascii_case(cc) {
                continue;
            }
        }
        let coords = v.get("geometry").and_then(|g| g.get("coordinates")).and_then(|c| c.as_array());
        let (Some(lon), Some(lat)) = (
            coords.and_then(|c| c.first()).and_then(|x| x.as_f64()),
            coords.and_then(|c| c.get(1)).and_then(|y| y.as_f64()),
        ) else {
            continue;
        };
        let Some((lon, lat)) = resolve_coords(lon, lat, cc, None) else {
            continue;
        };
        let sprop = |keys: &[&str]| -> String {
            for &k in keys {
                if let Some(s) = props.get(k).and_then(|v| v.as_str()) {
                    let s = s.trim();
                    if !s.is_empty() {
                        return s.to_string();
                    }
                }
            }
            String::new()
        };
        let street = sprop(&["street", "openbareruimtenaam", "nom_voie", "vejnavn", "ulica"]);
        let number = sprop(&["number", "housenumber", "huisnummer", "numero", "husnr"]);
        let postcode = sprop(&["postcode", "postal_code", "code_postal", "plz", "postnr"]);
        let mut city = sprop(&["city", "woonplaatsnaam", "nom_commune", "locality", "postnrnavn"]);
        let mut district = sprop(&["district", "suburb", "region"]);

        // Overture Maps stores sub-country hierarchy in `address_levels` (either `["NY", "New York"]` or `[{"value": ...}]`)
        if city.is_empty() {
            if let Some(levels) = props.get("address_levels").and_then(|a| a.as_array()) {
                is_overture = true;
                let vals: Vec<&str> = levels
                    .iter()
                    .filter_map(|item| item.as_str().or_else(|| item.get("value").and_then(|v| v.as_str())))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect();
                if let Some(&last) = vals.last() {
                    city = last.to_string();
                }
                if district.is_empty() && vals.len() >= 3 {
                    district = vals[vals.len() - 2].to_string();
                }
            }
        }
        if datasets.len() < 4 {
            if let Some(srcs) = props.get("sources").and_then(|s| s.as_array()) {
                is_overture = true;
                for s in srcs {
                    if let Some(ds) = s.get("dataset").and_then(|d| d.as_str()) {
                        let ds = ds.trim();
                        if !ds.is_empty() && !datasets.iter().any(|x| x == ds) && datasets.len() < 4 {
                            datasets.push(ds.to_string());
                        }
                    }
                }
            }
        }
        grouper.push(AddrRow { street: &street, number: &number, postcode: &postcode, city: &city, district: &district, lon, lat });
    }
    let (streets, numbers) = grouper.flush(each);
    let source_label = if is_overture {
        if datasets.is_empty() {
            "Overture Maps Addresses (upstream open government licenses)".into()
        } else {
            format!("Overture Maps Addresses ({})", datasets.join(", "))
        }
    } else {
        let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("register");
        format!("Open address register {fname}")
    };
    Ok(RegisterInfo { source_label, streets, numbers })
}

/// Detected delimited register dialect and column indices.
struct CsvSchema {
    label: &'static str,
    sep: u8,
    street: Option<usize>,
    street_pre_dir: Option<usize>,
    street_type: Option<usize>,
    street_post_dir: Option<usize>,
    number: Option<usize>,
    number_suffix: Option<usize>,
    number_extra: Option<usize>,
    postcode: Option<usize>,
    zip_label: Option<usize>,
    city: Option<usize>,
    district: Option<usize>,
    lon: Option<usize>,
    lat: Option<usize>,
    wkt: Option<usize>,
    epsg_col: Option<usize>,
    status_col: Option<usize>,
    fixed_epsg: Option<u32>,
    swap_xy: bool,
}

fn find_any(headers: &[String], names: &[&str]) -> Option<usize> {
    for &want in names {
        if let Some(i) = headers.iter().position(|h| h == want) {
            return Some(i);
        }
    }
    None
}

fn detect_csv_schema(header_line: &str, cc: &str) -> CsvSchema {
    // Check pipe separator (Australian G-NAF PSV) in addition to tab / semicolon / comma
    let pipes = header_line.bytes().filter(|&b| b == b'|').count();
    let sep = if pipes >= 3 && !header_line.contains('\t') {
        b'|'
    } else {
        detect_sep(header_line)
    };
    let headers: Vec<String> = split_csv_line(header_line, sep)
        .into_iter()
        .map(|h| h.trim().trim_start_matches('\u{feff}').to_ascii_lowercase())
        .collect();
    let has = |name: &str| headers.iter().any(|h| h == name);

    // Detect specific national schemas for accurate attribution, CRS, and field assembly
    let (label, fixed_epsg, swap_xy) = if has("nom_voie") && has("code_postal") && has("nom_commune") {
        let epsg = if has("lon") && has("lat") { Some(4326) } else { Some(2154) };
        ("Base Adresse Nationale, IGN/Etalab (Licence Ouverte 2.0)", epsg, false)
    } else if has("stn_label") || (has("adr_easting") && has("adr_northing")) {
        ("Amtliches Gebäudeadressverzeichnis, swisstopo (Open Data)", Some(2056), false)
    } else if has("openbareruimtenaam") && has("huisnummer") {
        let epsg = if has("lon") || has("longitude") { Some(4326) } else { Some(28992) };
        ("Basisregistratie Adressen en Gebouwen (BAG), Kadaster (CC0)", epsg, false)
    } else if has("vejnavn") && has("husnr") {
        ("Danmarks Adresseregister (DAR), Klimadatastyrelsen (CC BY 4.0)", None, false)
    } else if has("adressenavn") && (has("postnummer") || has("poststed")) {
        ("Matrikkelen Adresse, Kartverket (CC BY 4.0)", None, false)
    } else if has("add_number") && has("st_name") {
        ("National Address Database (NAD), USDOT (Public Domain / CC0)", Some(4326), false)
    } else if has("street_no") && has("street_name") && has("postal_code") {
        ("Open Database of Addresses (ODA), Statistics Canada (OGL Canada)", Some(4326), false)
    } else if has("full_road_name") || (has("road_name") && has("suburb_locality")) {
        ("NZ Street Addresses, Toitū Te Whenua LINZ (CC BY 4.0)", Some(4326), false)
    } else if has("number_first") && has("street_name") && has("locality_name") {
        ("Geocoded National Address File (G-NAF), Geoscape Australia (Open EULA)", Some(4326), false)
    } else if has("název ulice") || has("číslo domovní") || (has("ulice") && has("psč")) {
        let epsg = if has("lon") || has("longitude") { Some(4326) } else { Some(5514) };
        ("RÚIAN Address Register, ČÚZK (Open Data)", epsg, false)
    } else if has("miejscowosc") && has("ulica") && has("numer") {
        let epsg = if has("lon") || has("longitude") { Some(4326) } else { Some(2180) };
        ("Państwowy Rejestr Granic (PRG), GUGiK (Open Data)", epsg, false)
    } else if cc == "de" && (has("ostwert") || has("strassenname") || has("hnr")) {
        ("Amtliche Hauskoordinaten (Open Data, DL-DE-BY-2.0 / CC BY 4.0)", None, false)
    } else {
        ("OpenAddresses / Open Government Address Register", None, false)
    };

    let street = find_any(
        &headers,
        &[
            "full_road_name",
            "stn_label",
            "strname",
            "nom_voie",
            "openbareruimtenaam",
            "vejnavn",
            "adressenavn",
            "strassenname",
            "straße",
            "strasse",
            "str",
            "st_name",
            "street_name",
            "road_name",
            "název ulice",
            "ulice",
            "ulica",
            "street",
        ],
    );
    let street_pre_dir = find_any(&headers, &["st_predir", "street_pre_dir"]);
    let street_type = find_any(&headers, &["st_postyp", "st_typ", "street_type", "street_type_code", "road_name_type"]);
    let street_post_dir = find_any(&headers, &["st_posdir", "street_dir", "road_name_suffix"]);
    let number = find_any(
        &headers,
        &[
            "full_address_number",
            "adr_number",
            "numero",
            "huisnummer",
            "husnr",
            "adressenummer",
            "nummer",
            "add_number",
            "street_no",
            "address_number",
            "number_first",
            "číslo orientační",
            "číslo domovní",
            "hausnummer",
            "hnr",
            "numer",
            "housenumber",
            "number",
        ],
    );
    let number_suffix = find_any(
        &headers,
        &[
            "rep",
            "huisletter",
            "adressebokstav",
            "bokstav",
            "address_number_suffix",
            "number_first_suffix",
            "adz",
            "zusatz",
            "hnr_zusatz",
        ],
    );
    let number_extra = find_any(&headers, &["huisnummertoevoeging"]);
    let postcode = find_any(
        &headers,
        &[
            "code_postal",
            "postcode",
            "postal_code",
            "post_code",
            "postnr",
            "postnummer",
            "plz",
            "psč",
            "psc",
            "kod",
            "zip",
        ],
    );
    let zip_label = find_any(&headers, &["zip_label"]);
    let city = find_any(
        &headers,
        &[
            "nom_commune",
            "com_name",
            "woonplaatsnaam",
            "postnrnavn",
            "poststed",
            "town_city",
            "locality_name",
            "post_comm",
            "inc_muni",
            "csdname",
            "municipality",
            "název obce",
            "obec",
            "miejscowosc",
            "gemeindename",
            "ort",
            "city",
            "locality",
        ],
    );
    let district = find_any(&headers, &["suburb_locality", "kommunenavn", "ortsteil", "district", "suburb", "quartier"]);
    let lon = find_any(
        &headers,
        &[
            "lon",
            "lng",
            "longitude",
            "wgs84koordinat_længde",
            "gd2000_xcoord",
            "adr_easting",
            "ostwert",
            "ost",
            "rw",
            "souřadnice y",
            "e",
            "x",
        ],
    );
    let lat = find_any(
        &headers,
        &[
            "lat",
            "latitude",
            "wgs84koordinat_bredde",
            "gd2000_ycoord",
            "adr_northing",
            "nordwert",
            "nord",
            "hw",
            "souřadnice x",
            "n",
            "y",
        ],
    );
    let wkt = find_any(&headers, &["geometry_wkt", "wkt", "geom"]);
    let epsg_col = find_any(&headers, &["epsg", "srid"]);
    let status_col = find_any(&headers, &["adr_status", "address_lifecycle", "status"]);

    CsvSchema {
        label,
        sep,
        street,
        street_pre_dir,
        street_type,
        street_post_dir,
        number,
        number_suffix,
        number_extra,
        postcode,
        zip_label,
        city,
        district,
        lon,
        lat,
        wkt,
        epsg_col,
        status_col,
        fixed_epsg,
        swap_xy,
    }
}

fn read_delimited(path: &Path, cc: &str, each: impl FnMut(RegisterStreet)) -> io::Result<RegisterInfo> {
    let mut rd = open_reader(path)?;
    let mut header = String::new();
    if rd.read_line(&mut header)? == 0 {
        return Ok(RegisterInfo::default());
    }
    let header_clean = header.trim_end_matches(['\r', '\n']);
    let sc = detect_csv_schema(header_clean, cc);
    let mut grouper = StreetGrouper::new(cc);
    let mut line = String::new();
    loop {
        line.clear();
        if rd.read_line(&mut line)? == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            continue;
        }
        let row = split_csv_line(trimmed, sc.sep);
        let get = |idx: Option<usize>| -> &str { idx.and_then(|i| row.get(i)).map(|s| s.trim()).unwrap_or("") };

        // Skip explicitly non-existent / planned / retired / demolished addresses
        let status = get(sc.status_col);
        if !status.is_empty()
            && matches!(
                status.to_ascii_lowercase().as_str(),
                "planned" | "projected" | "outdated" | "retired" | "demolished" | "historic"
            )
        {
            continue;
        }

        // Coordinates: explicit (lon/x, lat/y) or WKT POINT
        let epsg = get(sc.epsg_col).parse::<u32>().ok().or(sc.fixed_epsg);
        let raw_xy = match (get(sc.lon).replace(',', ".").parse::<f64>(), get(sc.lat).replace(',', ".").parse::<f64>()) {
            (Ok(x), Ok(y)) => Some(if sc.swap_xy { (y, x) } else { (x, y) }),
            _ => parse_wkt_point(get(sc.wkt)),
        };
        let Some((rx, ry)) = raw_xy else {
            continue;
        };
        let Some((lon, lat)) = resolve_coords(rx, ry, cc, epsg) else {
            continue;
        };

        // Street name (assemble US/CA/AU/NZ component columns when present)
        let base_st = get(sc.street);
        if base_st.is_empty() {
            continue;
        }
        let pre = get(sc.street_pre_dir);
        let typ = get(sc.street_type);
        let post = get(sc.street_post_dir);
        let street = if pre.is_empty() && typ.is_empty() && post.is_empty() {
            base_st.to_string()
        } else {
            let mut parts = Vec::with_capacity(4);
            if !pre.is_empty() {
                parts.push(pre);
            }
            parts.push(base_st);
            if !typ.is_empty() && !base_st.to_ascii_lowercase().ends_with(&typ.to_ascii_lowercase()) {
                parts.push(typ);
            }
            if !post.is_empty() {
                parts.push(post);
            }
            parts.join(" ")
        };

        // House number (combine suffix / bis / ter / huisletter / toevoeging)
        let base_hn = get(sc.number);
        if base_hn.is_empty() {
            continue;
        }
        let suf = get(sc.number_suffix);
        let ext = get(sc.number_extra);
        let number = if suf.is_empty() && ext.is_empty() {
            base_hn.to_string()
        } else if !ext.is_empty() {
            format!("{base_hn}{suf}-{ext}")
        } else if suf.len() > 1 {
            format!("{base_hn} {suf}")
        } else {
            format!("{base_hn}{suf}")
        };

        // Postcode & city (handle swisstopo `ZIP_LABEL` = "8001 Zürich")
        let mut postcode = get(sc.postcode).to_string();
        let mut city = get(sc.city).to_string();
        if (postcode.is_empty() || city.is_empty()) && sc.zip_label.is_some() {
            let zl = get(sc.zip_label);
            if let Some((z, loc)) = zl.split_once(' ') {
                if postcode.is_empty() {
                    postcode = z.trim().to_string();
                }
                if city.is_empty() {
                    city = loc.trim().to_string();
                }
            }
        }
        let district = get(sc.district);
        grouper.push(AddrRow { street: &street, number: &number, postcode: &postcode, city: &city, district, lon, lat });
    }
    let (streets, numbers) = grouper.flush(each);
    Ok(RegisterInfo { source_label: sc.label.to_string(), streets, numbers })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crs_transforms_match_known_landmarks() {
        // Zurich Paradeplatz in Swiss LV95 (EPSG:2056) -> ~ (8.5389, 47.3697)
        let (lon, lat) = lv95_to_wgs84(2_683_063.0, 1_247_113.0).unwrap();
        assert!((lon - 8.5389).abs() < 0.001 && (lat - 47.3697).abs() < 0.001, "LV95: {lon}, {lat}");

        // Amsterdam Dam Square in Dutch RD New (EPSG:28992) -> ~ (4.8926, 52.3731)
        let (lon, lat) = rd_new_to_wgs84(121_313.0, 487_360.0).unwrap();
        assert!((lon - 4.8926).abs() < 0.001 && (lat - 52.3731).abs() < 0.001, "RD New: {lon}, {lat}");

        // Berlin Brandenburg Gate in ETRS89 UTM 33N (EPSG:25833) -> ~ (13.3777, 52.5163)
        let (lon, lat) = utm_north_to_wgs84(389_922.0, 5_819_696.0, 33).unwrap();
        assert!((lon - 13.3777).abs() < 0.001 && (lat - 52.5163).abs() < 0.001, "UTM33N: {lon}, {lat}");
        // Same with German 8-digit zone-prefixed easting
        let (lon2, lat2) = utm_north_to_wgs84(33_389_922.0, 5_819_696.0, 32).unwrap();
        assert!((lon - lon2).abs() < 1e-6 && (lat - lat2).abs() < 1e-6);

        // Paris Eiffel Tower in RGF93 / Lambert-93 (EPSG:2154) -> ~ (2.2945, 48.8583)
        let (lon, lat) = lambert93_to_wgs84(648_236.0, 6_862_271.0).unwrap();
        assert!((lon - 2.2945).abs() < 0.001 && (lat - 48.8583).abs() < 0.001, "L93: {lon}, {lat}");

        // Warsaw Royal Castle in PUWG 1992 (EPSG:2180) -> ~ (21.0143, 52.2479)
        let (lon, lat) = puwg1992_to_wgs84(637_469.3, 488_784.6).unwrap();
        assert!((lon - 21.0143).abs() < 0.0005 && (lat - 52.2479).abs() < 0.0005, "PUWG1992: {lon}, {lat}");

        // Prague Old Town Square in S-JTSK (EPSG:5514) -> ~ (14.4213, 50.0875)
        let (lon, lat) = sjtsk_to_wgs84(742_965.0, 1_043_453.0).unwrap();
        assert!((lon - 14.4213).abs() < 0.005 && (lat - 50.0875).abs() < 0.005, "S-JTSK: {lon}, {lat}");
    }

    #[test]
    fn spec_parsing_and_path_inference() {
        let s = RegisterSpec::parse("fr:/tmp/adresses-france.csv.gz");
        assert_eq!(s.cc.as_deref(), Some("fr"));
        assert_eq!(s.path, PathBuf::from("/tmp/adresses-france.csv.gz"));
        assert_eq!(infer_cc_from_path(Path::new("ch_2056.csv.zst")).as_deref(), Some("ch"));
        assert_eq!(infer_cc_from_path(Path::new("nl.csv.gz")).as_deref(), Some("nl"));
        assert_eq!(infer_cc_from_path(Path::new("overture-addresses.ndjson.zst")), None);
    }
}
