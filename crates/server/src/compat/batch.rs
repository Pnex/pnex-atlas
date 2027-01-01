//! D155: `/search/csv` and `/reverse/csv` of the plugin `addok-csv`: one file, one result for each row.

use std::time::Duration;

use axum::extract::{DefaultBodyLimit, Multipart};
use axum::routing::post;
use encoding_rs::Encoding;

use super::*;

/// `CSV_MAX_SIZE` of `addok-csv`, with some space for the other fields of the form.
const MAX_BODY: usize = (10 << 20) + (64 << 10);

/// The cells of the rows. One request has the time for some thousand rows.
const MAX_CELLS: usize = 1_000_000;

/// The longest time to receive the file. The request holds its slot during this time.
const UPLOAD: Duration = Duration::from_secs(15);

/// No row starts in the last seconds of the request: the client then gets the reason, not a `503`.
const LAST: Duration = Duration::from_secs(5);

/// `CSV_MIN_SCORE` of `addok-csv`.
const MIN_SCORE: f64 = 0.5;

const FIELDS: [&str; 5] = ["name", "street", "postcode", "city", "context"];
const SEARCH: [&str; 13] = [
    "latitude",
    "longitude",
    "result_label",
    "result_score",
    "result_score_next",
    "result_type",
    "result_id",
    "result_housenumber",
    "result_name",
    "result_street",
    "result_postcode",
    "result_city",
    "result_context",
];
const REVERSE: [&str; 12] = [
    "result_latitude",
    "result_longitude",
    "result_label",
    "result_distance",
    "result_type",
    "result_id",
    "result_housenumber",
    "result_name",
    "result_street",
    "result_postcode",
    "result_city",
    "result_context",
];

/// The new cells of one row: column and value.
type Cells = Vec<(String, String)>;

pub fn routes<S: Clone + Send + Sync + 'static>(paths: [&str; 2]) -> Router<S> {
    let route = |reverse: bool| {
        post(move |Extension(data): Extension<Arc<Data>>, headers: HeaderMap, uri: Uri, form: Multipart| async move {
            answer(&data, &headers, &uri, form, reverse).await.unwrap_or_else(|e| e)
        })
    };
    Router::new().route(paths[0], route(false)).route(paths[1], route(true)).layer(DefaultBodyLimit::max(MAX_BODY))
}

fn too_large(description: &str) -> Response {
    (StatusCode::PAYLOAD_TOO_LARGE, Json(json!({ "title": "Too many rows", "description": description }))).into_response()
}

/// The file and its name. The other fields of the form are parameters, as those of the URL.
async fn read(mut form: Multipart, q: &mut Query) -> Result<(String, Vec<u8>), Response> {
    let mut file = None;
    while let Some(field) = form.next_field().await.map_err(IntoResponse::into_response)? {
        let name = field.name().unwrap_or("").to_owned();
        if name == "data" && file.is_none() {
            let file_name = field.file_name().unwrap_or("").to_owned();
            file = Some((file_name, field.bytes().await.map_err(IntoResponse::into_response)?.to_vec()));
        } else {
            q.push((name, field.text().await.map_err(IntoResponse::into_response)?));
        }
    }
    file.ok_or_else(|| addok_missing("data"))
}

async fn answer(data: &Data, headers: &HeaderMap, uri: &Uri, form: Multipart, reverse: bool) -> Result<Response, Response> {
    let mut q = http::query(uri);
    let late = |_| (StatusCode::REQUEST_TIMEOUT, Json(json!({ "title": "The file takes too much time to arrive" }))).into_response();
    let (name, bytes) = tokio::time::timeout(UPLOAD, read(form, &mut q)).await.map_err(late)??;

    let label = param(&q, "encoding").unwrap_or("utf-8-sig");
    let encoding = if label.eq_ignore_ascii_case("utf-8-sig") { Some(encoding_rs::UTF_8) } else { Encoding::for_label(label.as_bytes()) };
    let encoding = encoding.filter(|e| e.output_encoding() == *e).ok_or_else(|| addok_invalid("encoding", "unknown encoding"))?;
    let (content, _, wrong) = encoding.decode(&bytes);
    if wrong {
        return Err(addok_error("Bad request", format!("Unable to decode with encoding \"{label}\"")));
    }
    let mut table = Table::read(&content, &q)?;

    let min_score = match param(&q, "min_score") {
        Some(v) => v.parse().ok().filter(|n: &f64| n.is_finite()).ok_or_else(|| addok_invalid("min_score", "invalid value"))?,
        None => MIN_SCORE,
    };
    let requests = if reverse { table.reverse_requests(&q)? } else { table.search_requests(&q)? };
    let end = storage::deadline().and_then(|d| d.checked_sub(LAST));
    // Half of the cores: the other clients also need them. A small memory gives fewer threads.
    let found = crate::search::read_all_on((*crate::CLIENT_SLOTS / 4).max(1), &requests, |r| {
        if end.is_some_and(|end| std::time::Instant::now() > end) {
            return None;
        }
        Some(if reverse { near(data, headers, r) } else { find(data, headers, r, min_score) }.unwrap_or_default())
    });
    let done = found.iter().filter(|r| r.is_some()).count();
    let Some(found) = found.into_iter().collect::<Option<Vec<Cells>>>() else {
        return Err(too_large(&format!("The server did {done} of {} rows in the time of one request. Send smaller files.", requests.len())));
    };
    table.add(if reverse { &REVERSE } else { &SEARCH }, found);

    let mut out = table.write().map_err(|e| addok_error("Bad request", e.to_string()))?;
    if encoding == encoding_rs::UTF_8 && param(&q, "with_bom").is_some_and(|v| matches!(v.to_lowercase().as_str(), "1" | "true" | "yes" | "on" | "t" | "y")) {
        out.insert(0, '\u{feff}');
    }
    let (out, _, wrong) = encoding.encode(&out);
    if wrong {
        return Err(addok_error("Wrong encoding", format!("A result has a letter that \"{label}\" does not have. Use utf-8.")));
    }
    let stem = name.rsplit_once('.').map_or(name.as_str(), |n| n.0);
    let stem: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() || "-_. ".contains(c) { c } else { '_' }).collect();
    let content_type = format!("text/csv; charset={}", encoding.name().to_lowercase());
    let disposition = format!("attachment; filename=\"{stem}.geocoded.csv\"");
    Ok(([(header::CONTENT_TYPE, content_type), (header::CONTENT_DISPOSITION, disposition)], out.into_owned()).into_response())
}

/// `None`: no result, or a value of the row is incorrect. The row then keeps its columns, and the others are empty.
fn find(data: &Data, headers: &HeaderMap, row: &Query, min_score: f64) -> Option<Cells> {
    let q = param(row, "q")?;
    let found = addok_find(data, headers, &Addok::new(row, 3).ok()?, q, true).ok()?;
    // The street, and not another house of it.
    let found: Vec<Value> = found.into_iter().map(|f| if crate::search::other_number(q, &f["properties"]) { street_of(f) } else { f }).collect();
    let score = |f: Option<&Value>| f.map_or(0.0, |f| (addok_score(q, f) * 100.0).round() / 100.0);
    let best = score(found.first());
    if best <= min_score {
        return None;
    }
    let mut cells = cells(&addok_place(found.first()?, Some(q)), "");
    cells.push(("result_score".into(), best.to_string()));
    cells.push(("result_score_next".into(), score(found.get(1)).to_string()));
    Some(cells)
}

/// The street of an address, at the position of the address.
fn street_of(mut f: Value) -> Value {
    if let (Some(street), Some(p)) = (text(&f, "street").map(str::to_owned), f["properties"].as_object_mut()) {
        // The identifier is the one of the house.
        ["housenumber", "gid"].iter().for_each(|k| drop(p.remove(*k)));
        p.insert("layer".into(), json!("street"));
        p.insert("name".into(), json!(street));
    }
    f
}

fn near(data: &Data, headers: &HeaderMap, row: &Query) -> Option<Cells> {
    let found = addok_near(data, headers, &Addok::new(row, 1).ok()?).ok()?;
    Some(cells(&addok_place(found.first()?, None), "result_"))
}

fn cells(place: &Value, position: &str) -> Cells {
    let value = |v: &Value| v.as_str().map_or_else(|| if v.is_null() { String::new() } else { v.to_string() }, str::to_owned);
    let p = &place["properties"];
    let mut out = vec![
        (format!("{position}latitude"), value(&place["geometry"]["coordinates"][1])),
        (format!("{position}longitude"), value(&place["geometry"]["coordinates"][0])),
    ];
    for k in ["label", "distance", "type", "id", "housenumber"].iter().chain(&FIELDS) {
        out.push((format!("result_{k}"), value(&p[*k])));
    }
    out
}

struct Table {
    delimiter: u8,
    quote: u8,
    header: Vec<String>,
    rows: Vec<Vec<String>>,
}

impl Table {
    fn read(content: &str, q: &Query) -> Result<Table, Response> {
        let byte = |name: &str| match param(q, name).filter(|v| !v.is_empty()) {
            Some(v) if v.len() == 1 => Ok(Some(v.as_bytes()[0])),
            Some(_) => Err(addok_invalid(name, "one ASCII character is necessary")),
            None => Ok(None),
        };
        let first = content.lines().next().unwrap_or("");
        let count = |c: &char| first.matches(*c).count();
        const DELIMITERS: [char; 4] = [';', ',', '\t', '|'];
        let delimiter = match byte("delimiter")? {
            Some(d) => d,
            // A file with one column: a character that no cell has.
            None if DELIMITERS.iter().all(|c| count(c) == 0) => DELIMITERS
                .iter()
                .find(|c| !content.contains(**c))
                .map(|c| *c as u8)
                .ok_or_else(|| addok_error("Bad request", "Unable to detect delimiter, please add one with \"delimiter\" parameter.".into()))?,
            None => DELIMITERS.iter().max_by_key(|c| count(c)).map_or(b',', |c| *c as u8),
        };
        let quote = byte("quote")?.unwrap_or(b'"');
        // A row can have more or fewer cells than the first one, as for the `DictReader` of Python.
        let mut reader = csv::ReaderBuilder::new().delimiter(delimiter).quote(quote).flexible(true).from_reader(content.as_bytes());
        let wrong = |e: csv::Error| addok_error("Bad request", e.to_string());
        let header: Vec<String> = reader.headers().map_err(wrong)?.iter().map(String::from).collect();
        if header.is_empty() {
            return Err(addok_error("Empty file", "The file has no row.".into()));
        }
        let mut rows = Vec::new();
        for row in reader.records() {
            let mut row: Vec<String> = row.map_err(wrong)?.iter().map(String::from).collect();
            // A short row gets the cells of the header: 2 KB of names and 10 MB of short rows would be 100 GB.
            if (rows.len() + 1) * header.len() > MAX_CELLS {
                return Err(too_large(&format!("The file has more than {MAX_CELLS} cells. Send smaller files.")));
            }
            row.resize(header.len(), String::new());
            rows.push(row);
        }
        Ok(Table { delimiter, quote, header, rows })
    }

    fn column(&self, name: &str) -> Result<usize, Response> {
        self.header
            .iter()
            .position(|h| h == name)
            .ok_or_else(|| addok_error("Bad request", format!("Cannot find column \"{name}\" in columns {}", self.header.join(", "))))
    }

    /// The parameters of each row. `columns` gives the name of a parameter and its column.
    fn requests(&self, columns: &[(&str, usize)], text: impl Fn(&[String]) -> Option<String>) -> Vec<Query> {
        let of_row = |row: &Vec<String>| {
            let mut r: Query = columns.iter().filter(|(_, i)| !row[*i].trim().is_empty()).map(|(k, i)| ((*k).to_owned(), row[*i].trim().to_owned())).collect();
            r.extend(text(row).map(|t| ("q".to_owned(), t)));
            r
        };
        self.rows.iter().map(of_row).collect()
    }

    /// The filters: the value of the parameter is the name of a column.
    fn filters(&self, q: &Query) -> Result<Vec<(&'static str, usize)>, Response> {
        ["type", "postcode"].into_iter().filter_map(|k| Some((k, param(q, k).filter(|v| !v.is_empty())?))).map(|(k, v)| Ok((k, self.column(v)?))).collect()
    }

    fn search_requests(&self, q: &Query) -> Result<Vec<Query>, Response> {
        let mut columns = self.filters(q)?;
        if let (Some(lat), Some(lon)) = (param(q, "lat"), param(q, "lon")) {
            columns.extend([("lat", self.column(lat)?), ("lon", self.column(lon)?)]);
        }
        let mut texts = all(q, "columns").map(|c| self.column(c)).collect::<Result<Vec<_>, _>>()?;
        // The same column many times would make a text of some GB.
        let mut seen = std::collections::HashSet::new();
        texts.retain(|i| seen.insert(*i));
        if texts.is_empty() {
            texts = (0..self.header.len()).collect();
        }
        Ok(self.requests(&columns, |row| {
            let words: Vec<&str> = texts.iter().map(|i| row[*i].trim()).filter(|c| !c.is_empty()).collect();
            (!words.is_empty()).then(|| words.join(" "))
        }))
    }

    fn reverse_requests(&self, q: &Query) -> Result<Vec<Query>, Response> {
        let mut columns = self.filters(q)?;
        for (name, others) in [("lat", &["latitude", "lat"][..]), ("lon", &["longitude", "lon", "lng", "long"])] {
            let found = others.iter().find_map(|o| self.column(o).ok());
            columns.push((name, found.ok_or_else(|| addok_error("Bad request", format!("The file has no column \"{}\".", others[0])))?));
        }
        Ok(self.requests(&columns, |_| None))
    }

    /// Adds the columns of the results. A column of the file with the same name gets the result, if the row has one.
    fn add(&mut self, columns: &[&str], found: Vec<Cells>) {
        for c in columns {
            if !self.header.iter().any(|h| h == c) {
                self.header.push((*c).to_owned());
            }
        }
        for (row, cells) in self.rows.iter_mut().zip(found) {
            row.resize(self.header.len(), String::new());
            for (column, value) in cells {
                if let Some(i) = self.header.iter().position(|h| *h == column) {
                    row[i] = value;
                }
            }
        }
    }

    fn write(&self) -> Result<String, Box<dyn std::error::Error>> {
        let mut w = csv::WriterBuilder::new().delimiter(self.delimiter).quote(self.quote).terminator(csv::Terminator::CRLF).from_writer(Vec::new());
        w.write_record(&self.header)?;
        for row in &self.rows {
            w.write_record(row)?;
        }
        Ok(String::from_utf8(w.into_inner().map_err(|e| e.into_error())?)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(s: &str) -> Query {
        http::query(&format!("/x?{s}").parse().unwrap())
    }

    #[test]
    fn rows_of_a_file() {
        let file = "id;voie;ville;cp\r\n1;\"10 rue; \"\"A\"\"\";Paris;75001\r\n2;;;\r\n3;x\r\n";
        let mut t = Table::read(file, &q("")).unwrap();
        let r = t.search_requests(&q("columns=voie&columns=ville&postcode=cp")).unwrap();
        assert_eq!(r[0], q("postcode=75001&q=10+rue%3B+%22A%22+Paris"));
        assert_eq!((&r[1], &r[2]), (&q(""), &q("q=x")));
        assert!(t.search_requests(&q("columns=no")).is_err() && t.search_requests(&q("postcode=no")).is_err());
        t.add(&["latitude", "ville"], vec![vec![("latitude".into(), "48.8".into()), ("result_x".into(), "no column".into())], vec![], vec![]]);
        assert_eq!(t.write().unwrap(), "id;voie;ville;cp;latitude\r\n1;\"10 rue; \"\"A\"\"\";Paris;75001;48.8\r\n2;;;;\r\n3;x;;;\r\n");
    }

    #[test]
    fn a_file_has_a_limit_of_cells() {
        let file = |columns: usize, rows: usize| format!("{}\n{}", vec!["a"; columns].join(";"), "x\n".repeat(rows));
        assert_eq!(Table::read(&file(1000, 1000), &q("")).unwrap().rows.len(), 1000);
        assert_eq!(Table::read(&file(1000, 1001), &q("")).err().unwrap().status(), StatusCode::PAYLOAD_TOO_LARGE);
        let t = Table::read("a;b\nx;y\n", &q("")).unwrap();
        assert_eq!(t.search_requests(&q("columns=b&columns=a&columns=b")).unwrap(), [q("q=y+x")]);
    }

    #[test]
    fn an_address_becomes_its_street() {
        let f = json!({ "geometry": { "coordinates": [6.1, 49.8] }, "properties": { "layer": "address", "name": "33 Grand-Rue", "housenumber": "33", "street": "Grand-Rue", "gid": "x", "locality": "Ettelbruck", "label": "33 Grand-Rue, Ettelbruck" } });
        let p = addok_place(&street_of(f), Some("Grand-Rue 5 Ettelbruck"));
        assert_eq!((&p["properties"]["type"], &p["properties"]["label"]), (&json!("street"), &json!("Grand-Rue Ettelbruck")));
        assert!(p["properties"].get("housenumber").is_none() && p["properties"].get("id").is_none());
    }

    #[test]
    fn delimiters_and_positions() {
        // One column, and the cells have a comma.
        let t = Table::read("adresse\n10 rue A, Paris\n", &q("")).unwrap();
        assert_eq!(t.search_requests(&q("")).unwrap(), [q("q=10+rue+A%2C+Paris")]);
        assert_eq!(Table::read("a|b\n1|2\n", &q("")).unwrap().delimiter, b'|');
        assert!(Table::read("a\n", &q("delimiter=ab")).is_err() && Table::read("", &q("")).is_err());
        let t = Table::read("lng,lat\n4.35,50.84\n", &q("")).unwrap();
        assert_eq!(t.reverse_requests(&q("")).unwrap(), [q("lat=50.84&lon=4.35")]);
        assert!(t.search_requests(&q("lat=x&lon=lng")).is_err());
        assert!(Table::read("a,b\n", &q("")).unwrap().reverse_requests(&q("")).is_err());
    }
}
