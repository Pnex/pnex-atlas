//! Writes the Artifact: the Index and the Rescue Index of each Partition (example `rescue_index`), the Admin areas and the model of libpostal in one tar.
//! Usage: pack_artifact <out.tar> <week> <index dir> <libpostal dir> <importPlace,importPlace,...> <wof.db>...

use std::collections::BTreeMap;
use std::path::Path;

use storage::Content;

/// The files that the crate `postal` reads.
const LIBPOSTAL: [&str; 5] = [
    "address_expansions/address_dictionary.dat",
    "address_parser/address_parser_crf.dat",
    "address_parser/address_parser_phrases.dat",
    "address_parser/address_parser_postal_codes.dat",
    "address_parser/address_parser_vocab.trie",
];

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (out, week, index, libpostal, dbs) = (&args[1], &args[2], Path::new(&args[3]), Path::new(&args[4]), &args[6..]);
    let import_place: Vec<i64> = args[5].split(',').map(|id| id.parse().expect("importPlace")).collect();

    let mut entries = Vec::new();
    for partition in ["odbl", "open", "rescue/odbl", "rescue/open"] {
        for f in std::fs::read_dir(index.join(partition)).unwrap() {
            let (path, name) = (f.as_ref().unwrap().path(), f.unwrap().file_name().into_string().unwrap());
            if !name.ends_with(".lock") {
                let folder = if partition.starts_with("rescue/") { partition.to_owned() } else { format!("index/{partition}") };
                entries.push((format!("{folder}/{name}"), Content::File(path)));
            }
        }
    }
    entries.extend(LIBPOSTAL.iter().map(|f| (format!("libpostal/{f}"), Content::File(libpostal.join(f)))));
    let admin = admin::AdminIndex::new(ingest::wof::admin_areas(dbs, &import_place).unwrap());
    entries.push(("admin/areas.bin".into(), Content::Bytes(postcard::to_allocvec(admin.areas()).unwrap())));
    // Sorted: the same data must give the same Artifact. A `HashMap` has another order at each start.
    let names = ingest::wof::names(dbs, &import_place).unwrap();
    let names: BTreeMap<_, BTreeMap<_, _>> = names.into_iter().map(|(id, n)| (id, n.into_iter().collect())).collect();
    entries.push(("admin/names.bin".into(), Content::Bytes(postcard::to_allocvec(&names).unwrap())));
    let [tokens, docs] = placeholder::Placeholder::build(dbs, &import_place).unwrap().save().unwrap();
    entries.push(("placeholder/tokens.sqlite3".into(), Content::Bytes(tokens)));
    entries.push(("placeholder/docs.bin".into(), Content::Bytes(docs)));

    let manifest = storage::pack(Path::new(out), week, entries).unwrap();
    for (name, e) in &manifest.entries {
        println!("{:>12} {name}", e.size);
    }
    println!("sha256 {}", manifest.sha256);
}
