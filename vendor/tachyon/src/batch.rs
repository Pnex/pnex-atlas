//! Parallel offline batch geocoding over delimited tables (CSV/TSV/semicolon).
//!
//! Reads rows in bounded chunks, runs forward or reverse geocoding in parallel directly against
//! memory-mapped shards using `std::thread::scope`, preserves exact input row order, and writes
//! RFC-4180 escaped output with appended `tachyon_*` columns.
use crate::format::{NONE, UNIT};
use crate::search::{Hit, Query};
use crate::world::World;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::Path;
use std::time::Instant;

const CHUNK_ROWS: usize = 4096;

/// Configuration for `tachyon batch`.
#[derive(Clone, Debug)]
pub struct BatchOpts {
    /// Column name holding the search query (forward mode). Auto-detects `q`, `query`, `address`, `adresse` when empty.
    pub col: Option<String>,
    /// Optional longitude column (bias in forward mode, required in reverse mode).
    pub lon_col: Option<String>,
    /// Optional latitude column (bias in forward mode, required in reverse mode).
    pub lat_col: Option<String>,
    /// Field separator (`None` = auto-detect from header).
    pub sep: Option<u8>,
    /// Language code for localized names (`""` = local OSM name).
    pub lang: String,
    /// Number of worker threads (`0` = auto, capped at 8).
    pub threads: usize,
    /// Enable house-number linear interpolation for unmapped house numbers.
    pub interpolate: bool,
    /// Run reverse geocoding (`--lon-col` + `--lat-col`) instead of forward geocoding.
    pub reverse: bool,
    /// Search radius in km for reverse mode.
    pub radius_km: f64,
}

impl Default for BatchOpts {
    fn default() -> Self {
        Self {
            col: None,
            lon_col: None,
            lat_col: None,
            sep: None,
            lang: String::new(),
            threads: 0,
            interpolate: false,
            reverse: false,
            radius_km: 1.0,
        }
    }
}

/// Summary metrics returned by [`run`].
#[derive(Clone, Copy, Debug, Default)]
pub struct BatchStats {
    pub rows: usize,
    pub matched: usize,
    pub interpolated: usize,
    pub elapsed_secs: f64,
}

/// Detects delimiter (`\t`, `;`, or `,`) from the header line, ignoring delimiters inside double quotes.
pub fn detect_sep(header: &str) -> u8 {
    let mut tabs = 0usize;
    let mut semis = 0usize;
    let mut commas = 0usize;
    let mut in_q = false;
    for b in header.bytes() {
        if b == b'"' {
            in_q = !in_q;
        } else if !in_q {
            match b {
                b'\t' => tabs += 1,
                b';' => semis += 1,
                b',' => commas += 1,
                _ => {}
            }
        }
    }
    if tabs >= semis && tabs >= commas && tabs > 0 {
        b'\t'
    } else if semis > commas {
        b';'
    } else {
        b','
    }
}

/// Parses one RFC-4180 CSV/TSV record (single line, stripped of trailing `\r\n`).
pub fn split_csv_line(line: &str, sep: u8) -> Vec<String> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    loop {
        if i >= b.len() {
            out.push(String::new());
            break;
        }
        if b[i] == b'"' {
            i += 1;
            let mut field = String::new();
            while i < b.len() {
                if b[i] == b'"' {
                    if i + 1 < b.len() && b[i + 1] == b'"' {
                        field.push('"');
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    let start = i;
                    while i < b.len() && b[i] != b'"' {
                        i += 1;
                    }
                    field.push_str(&line[start..i]);
                }
            }
            out.push(field);
            if i < b.len() && b[i] == sep {
                i += 1;
                continue;
            }
            break;
        } else {
            let start = i;
            while i < b.len() && b[i] != sep {
                i += 1;
            }
            out.push(line[start..i].to_string());
            if i < b.len() && b[i] == sep {
                i += 1;
                continue;
            }
            break;
        }
    }
    out
}

/// Writes one RFC-4180 escaped field.
fn write_csv_field<W: Write>(w: &mut W, field: &str, sep: u8) -> io::Result<()> {
    let needs_quote = field.bytes().any(|b| b == sep || b == b'"' || b == b'\n' || b == b'\r');
    if !needs_quote {
        return w.write_all(field.as_bytes());
    }
    w.write_all(b"\"")?;
    for part in field.split('"') {
        if part.as_ptr() != field.as_ptr() {
            w.write_all(b"\"\"")?;
        }
        w.write_all(part.as_bytes())?;
    }
    w.write_all(b"\"")
}

fn find_col(headers: &[String], want: Option<&str>, fallbacks: &[&str]) -> Option<usize> {
    if let Some(name) = want {
        return headers.iter().position(|h| h.trim().eq_ignore_ascii_case(name.trim()));
    }
    for &fb in fallbacks {
        if let Some(i) = headers.iter().position(|h| h.trim().eq_ignore_ascii_case(fb)) {
            return Some(i);
        }
    }
    None
}

struct RowOut {
    lon: String,
    lat: String,
    name: String,
    housenumber: String,
    street: String,
    postcode: String,
    city: String,
    countrycode: String,
    kind: String,
    score: String,
    interpolated: bool,
    matched: bool,
}

impl RowOut {
    fn empty() -> Self {
        Self {
            lon: String::new(),
            lat: String::new(),
            name: String::new(),
            housenumber: String::new(),
            street: String::new(),
            postcode: String::new(),
            city: String::new(),
            countrycode: String::new(),
            kind: String::new(),
            score: String::new(),
            interpolated: false,
            matched: false,
        }
    }

    fn from_hit(w: &World, h: &Hit, lang: &str) -> Self {
        let s = &w.shards[h.shard as usize];
        let e = s.ent(h.ent);
        let name_id = match lang {
            "" => e.name,
            "en" if e.name_en != NONE => e.name_en,
            "en" => e.name,
            other => s.lang_name(h.ent, other).unwrap_or(e.name),
        };
        let entry_name = s.str(name_id).unwrap_or_default();
        let (name, street, housenumber, kind) = if h.is_street_house() {
            let hn = if h.num != NONE {
                s.num(&e, h.num).map(|n| n.0).unwrap_or_default()
            } else {
                h.interp.to_string()
            };
            (String::new(), entry_name, hn, "house".to_string())
        } else {
            (
                entry_name,
                s.str(e.street).unwrap_or_default(),
                s.str(e.hnr).unwrap_or_default(),
                crate::format::ATYPE[crate::world::ent_atype(&e)].to_string(),
            )
        };
        let postcode = s.str(e.postcode).unwrap_or_default();
        let (city, countrycode) = if e.adm != NONE {
            let a = s.adm(e.adm);
            let city = s.str(s.adm_lang(e.adm, 0, lang).unwrap_or(a.city)).unwrap_or_default();
            let cc = s.str(a.cc).map(|c| c.to_ascii_uppercase()).unwrap_or_default();
            (city, cc)
        } else {
            (String::new(), s.meta.cc.to_ascii_uppercase())
        };
        Self {
            lon: format!("{:.7}", h.x as f64 / UNIT),
            lat: format!("{:.7}", h.y as f64 / UNIT),
            name,
            housenumber,
            street,
            postcode,
            city,
            countrycode,
            kind,
            score: format!("{:.3}", h.score),
            interpolated: h.interp != 0,
            matched: true,
        }
    }
}

/// Runs batch geocoding from `reader` to `writer` against `w`.
pub fn run_io<R: BufRead, W: Write>(w: &World, mut reader: R, mut writer: W, opts: &BatchOpts) -> io::Result<BatchStats> {
    let t0 = Instant::now();
    let mut header_line = String::new();
    if reader.read_line(&mut header_line)? == 0 {
        return Ok(BatchStats::default());
    }
    // Strip UTF-8 BOM and trailing CR/LF
    let header_clean = header_line.trim_end_matches(['\r', '\n']).trim_start_matches('\u{feff}');
    let sep = opts.sep.unwrap_or_else(|| detect_sep(header_clean));
    let headers = split_csv_line(header_clean, sep);

    let q_idx = if opts.reverse {
        None
    } else {
        let idx = find_col(&headers, opts.col.as_deref(), &["q", "query", "address", "adresse", "location"]);
        match idx {
            Some(i) => Some(i),
            None => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "query column {:?} not found in header {:?}",
                        opts.col.as_deref().unwrap_or("q"),
                        headers
                    ),
                ));
            }
        }
    };
    let lon_idx = find_col(&headers, opts.lon_col.as_deref(), &["lon", "lng", "longitude"]);
    let lat_idx = find_col(&headers, opts.lat_col.as_deref(), &["lat", "latitude"]);
    if opts.reverse && (lon_idx.is_none() || lat_idx.is_none()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("--reverse needs longitude and latitude columns in header {:?}", headers),
        ));
    }

    // Write output header: original header + appended tachyon_* columns
    let extra_cols = [
        "tachyon_lon",
        "tachyon_lat",
        "tachyon_name",
        "tachyon_housenumber",
        "tachyon_street",
        "tachyon_postcode",
        "tachyon_city",
        "tachyon_countrycode",
        "tachyon_type",
        "tachyon_score",
        "tachyon_interpolated",
    ];
    for (i, h) in headers.iter().enumerate() {
        if i > 0 {
            writer.write_all(&[sep])?;
        }
        write_csv_field(&mut writer, h, sep)?;
    }
    for col in extra_cols {
        writer.write_all(&[sep])?;
        writer.write_all(col.as_bytes())?;
    }
    writer.write_all(b"\n")?;

    let threads = if opts.threads > 0 {
        opts.threads.clamp(1, 32)
    } else {
        std::thread::available_parallelism().map_or(4, |n| n.get()).min(8)
    };
    let radius_km = if opts.radius_km.is_finite() && opts.radius_km > 0.0 {
        opts.radius_km.clamp(0.001, 50.0)
    } else {
        1.0
    };

    let mut stats = BatchStats::default();
    let mut raw_chunk: Vec<String> = Vec::with_capacity(CHUNK_ROWS);
    let mut line = String::new();
    loop {
        raw_chunk.clear();
        while raw_chunk.len() < CHUNK_ROWS {
            line.clear();
            let n = reader.read_line(&mut line)?;
            if n == 0 {
                break;
            }
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                continue;
            }
            raw_chunk.push(trimmed.to_string());
        }
        if raw_chunk.is_empty() {
            break;
        }
        let parsed_rows: Vec<Vec<String>> = raw_chunk.iter().map(|l| split_csv_line(l, sep)).collect();
        let n_rows = parsed_rows.len();
        let results: Vec<RowOut> = if threads == 1 || n_rows < 16 {
            parsed_rows
                .iter()
                .map(|row| geocode_row(w, row, q_idx, lon_idx, lat_idx, opts, radius_km))
                .collect()
        } else {
            let chunk_size = n_rows.div_ceil(threads);
            let mut parts: Vec<Vec<RowOut>> = Vec::with_capacity(threads);
            std::thread::scope(|scope| {
                let mut handles = Vec::new();
                for slice in parsed_rows.chunks(chunk_size) {
                    handles.push(scope.spawn(move || {
                        slice
                            .iter()
                            .map(|row| geocode_row(w, row, q_idx, lon_idx, lat_idx, opts, radius_km))
                            .collect::<Vec<_>>()
                    }));
                }
                for h in handles {
                    parts.push(h.join().unwrap_or_default());
                }
            });
            let mut merged = Vec::with_capacity(n_rows);
            for p in parts {
                merged.extend(p);
            }
            merged
        };

        for (raw, res) in raw_chunk.iter().zip(results.iter()) {
            stats.rows += 1;
            if res.matched {
                stats.matched += 1;
            }
            if res.interpolated {
                stats.interpolated += 1;
            }
            writer.write_all(raw.as_bytes())?;
            let fields = [
                res.lon.as_str(),
                res.lat.as_str(),
                res.name.as_str(),
                res.housenumber.as_str(),
                res.street.as_str(),
                res.postcode.as_str(),
                res.city.as_str(),
                res.countrycode.as_str(),
                res.kind.as_str(),
                res.score.as_str(),
                if res.interpolated { "true" } else { "" },
            ];
            for f in fields {
                writer.write_all(&[sep])?;
                write_csv_field(&mut writer, f, sep)?;
            }
            writer.write_all(b"\n")?;
        }
    }
    writer.flush()?;
    stats.elapsed_secs = t0.elapsed().as_secs_f64();
    Ok(stats)
}

fn geocode_row(
    w: &World,
    row: &[String],
    q_idx: Option<usize>,
    lon_idx: Option<usize>,
    lat_idx: Option<usize>,
    opts: &BatchOpts,
    radius_km: f64,
) -> RowOut {
    let parse_f64 = |idx: Option<usize>| -> Option<f64> {
        let s = row.get(idx?)?.trim();
        let v = s.parse::<f64>().ok()?;
        v.is_finite().then_some(v)
    };
    let lon = parse_f64(lon_idx).filter(|v| (-180.0..=180.0).contains(v));
    let lat = parse_f64(lat_idx).filter(|v| (-90.0..=90.0).contains(v));
    if opts.reverse {
        let (Some(x), Some(y)) = (lon, lat) else {
            return RowOut::empty();
        };
        let hits = w.reverse(x, y, 1, radius_km);
        return hits.first().map_or_else(RowOut::empty, |h| RowOut::from_hit(w, h, &opts.lang));
    }
    let q = q_idx.and_then(|i| row.get(i)).map(|s| s.trim()).unwrap_or("");
    if q.is_empty() {
        return RowOut::empty();
    }
    let (lon_opt, lat_opt) = match (lon, lat) {
        (Some(x), Some(y)) => (Some(x), Some(y)),
        _ => (None, None),
    };
    let p = Query {
        q: q.chars().take(200).collect(),
        lon: lon_opt,
        lat: lat_opt,
        limit: 1,
        bbox: None,
        typos: true,
        zoom: None,
        filter: None,
        interpolate: opts.interpolate,
    };
    let hits = w.search(&p);
    hits.first().map_or_else(RowOut::empty, |h| RowOut::from_hit(w, h, &opts.lang))
}

/// Runs batch geocoding from file paths (`"-"` for stdin / stdout).
pub fn run_files(w: &World, input: &str, output: &str, opts: &BatchOpts) -> io::Result<BatchStats> {
    let reader: Box<dyn BufRead> = if input == "-" {
        Box::new(BufReader::new(io::stdin().lock()))
    } else {
        Box::new(BufReader::with_capacity(64 * 1024, std::fs::File::open(Path::new(input))?))
    };
    let writer: Box<dyn Write> = if output == "-" {
        Box::new(BufWriter::with_capacity(64 * 1024, io::stdout().lock()))
    } else {
        Box::new(BufWriter::with_capacity(64 * 1024, std::fs::File::create(Path::new(output))?))
    };
    run_io(w, reader, writer, opts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_parsing_handles_quotes_and_delimiters() {
        assert_eq!(detect_sep("id,q,note"), b',');
        assert_eq!(detect_sep("id\tq\tnote"), b'\t');
        assert_eq!(detect_sep("id;q;note"), b';');
        assert_eq!(
            split_csv_line(r#"1,"Stephansplatz 1, 1010 Wien","quoted ""ok"""#, b','),
            vec!["1", "Stephansplatz 1, 1010 Wien", r#"quoted "ok""#]
        );
    }
}
