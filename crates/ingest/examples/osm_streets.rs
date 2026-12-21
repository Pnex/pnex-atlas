//! Writes the polyline file of a PBF on stdout. Usage: osm_streets <file.osm.pbf>

fn main() {
    let pbf = std::env::args().nth(1).expect("usage: osm_streets <file.osm.pbf>");
    let out = std::io::BufWriter::new(std::io::stdout().lock());
    let n = ingest::osm::streets::write(std::path::Path::new(&pbf), &std::env::temp_dir(), out).expect("read PBF");
    eprintln!("{} lines", n.len());
}
