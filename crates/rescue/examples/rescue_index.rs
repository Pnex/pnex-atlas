//! Writes the Rescue Index of each Partition next to its Index.
//! Usage: rescue_index <index dir> <importPlace,importPlace,...> <wof.db>...

use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let import_place: Vec<i64> = args[2].split(',').map(|id| id.parse().expect("importPlace")).collect();
    let names = ingest::wof::names(&args[3..], &import_place).unwrap();
    for partition in ["odbl", "open"] {
        let t = std::time::Instant::now();
        let index = index::tantivy::Index::open_in_dir(Path::new(&args[1]).join(partition)).unwrap();
        let out = Path::new(&args[1]).join("rescue").join(partition);
        rescue::build(&index.reader().unwrap().searcher(), &index.schema(), &names, &out).unwrap();
        for f in std::fs::read_dir(&out).unwrap().flatten() {
            println!("{partition} {:?}: {:.1} MB, {:.1?}", f.file_name(), f.metadata().unwrap().len() as f64 / 1e6, t.elapsed());
        }
    }
}
