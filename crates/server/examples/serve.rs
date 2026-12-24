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
    let mut data = server::Data::open(
        ["odbl", "open"].map(|p| index::tantivy::Index::open_in_dir(format!("{dir}/{p}")).unwrap()).into(),
        ingest::wof::names(dbs, &import_place).unwrap(),
        admin::AdminIndex::new(ingest::wof::admin_areas(dbs, &import_place).unwrap()),
        placeholder::Placeholder::build(dbs, &import_place).unwrap(),
    )
    .unwrap();
    // An Index from before D70 has no Rescue Index.
    if std::path::Path::new(&format!("{dir}/rescue")).is_dir() {
        data.rescue = ["odbl", "open"].map(|p| std::sync::Arc::new(rescue::Rescue::open(format!("{dir}/rescue/{p}").as_ref()).unwrap())).into();
    }
    data
}
