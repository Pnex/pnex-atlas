//! Serves the Pelias routes from the files of `geo index`, before the Artifact. `geo run` serves an Artifact.
//! Usage: serve <index dir> <importPlace,importPlace,...> <wof.db>...
//! `PNEX_ATLAS_ADDR` and `PNEX_ATLAS_UI_DIR`: see `server::serve`.

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    server::serve(server::router(server::Live::new(from_files(&args[1], &args[2], &args[3..])))).await.unwrap();
}

fn from_files(dir: &str, import_place: &str, dbs: &[String]) -> server::Data {
    let import_place: Vec<i64> = import_place.split(',').map(|id| id.parse().expect("importPlace")).collect();
    // The server reads the areas from one file, also here.
    let work = std::env::temp_dir().join(format!("atlas-serve-{}", std::process::id()));
    std::fs::create_dir_all(&work).unwrap();
    let put = |name: &str, bytes: Vec<u8>| {
        let path = work.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    };
    let [tokens, docs] = placeholder::Placeholder::build(dbs, &import_place).unwrap().save().unwrap();
    let admin = admin::AdminIndex::new(ingest::wof::admin_areas(dbs, &import_place).unwrap());
    let none: Vec<(i64, (Vec<String>, u32))> = Vec::new();
    let files = server::areas::Files {
        tokens: put("tokens", tokens),
        docs: put("docs", docs),
        areas: put("areas", postcard::to_allocvec(admin.areas()).unwrap()),
        names: put("names", postcard::to_allocvec(&ingest::wof::names(dbs, &import_place).unwrap()).unwrap()),
        osm: put("osm", postcard::to_allocvec(&none).unwrap()),
    };
    let mut writer = server::areas::Writer::new(&work.join("all"));
    writer.add(&files).unwrap();
    let partitions: Vec<_> = ["odbl", "open"].map(|p| server::reader(&index::tantivy::Index::open_in_dir(format!("{dir}/{p}")).unwrap()).unwrap()).into();
    let searchers: Vec<_> = partitions.iter().map(|(r, s)| (r.searcher(), s.clone())).collect();
    let types = server::targets::TypeMapping::from_counts(&server::targets::TypeMapping::count(&searchers).unwrap());
    let mut data = server::Data::open(partitions, types, server::areas::Areas::open(&work.join("all")).unwrap());
    // The connections are open: they keep the file.
    writer.finish().unwrap();
    std::fs::remove_dir_all(&work).unwrap();
    // An Index from before D70 has no Rescue Index.
    if std::path::Path::new(&format!("{dir}/rescue")).is_dir() {
        data.rescue = ["odbl", "open"].map(|p| std::sync::Arc::new(rescue::Rescue::open(&[(format!("{dir}/rescue/{p}").as_ref(), 0)]).unwrap())).into();
    }
    data
}
