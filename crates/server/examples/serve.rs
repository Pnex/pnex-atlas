//! Serves the Pelias routes from the Index of each Partition.
//! Usage: serve <URL of an Artifact or of a Channel> (`s3://bucket/geo.tar`, `file:///data/channels/prod.json`), with the
//! local copy in `GEO_CACHE_DIR`. `GEO_ARTIFACT_POLL` is the time in seconds between two reads of the Channel (default 300).
//! or: serve <index dir> <importPlace,importPlace,...> <wof.db>...
//! `GEO_ADDR` sets the address (default 127.0.0.1:4001).
//! `GEO_UI_DIR` (the `public` folder of `dx build` in `crates/ui`) adds the dashboard at `/ui`.

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let t = std::time::Instant::now();
    let live = if args[1].contains("://") { from_artifact(&args[1]) } else { server::Live::new(from_files(&args[1], &args[2], &args[3..])) };
    let addr = std::env::var("GEO_ADDR").unwrap_or("127.0.0.1:4001".into());
    let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
    eprintln!("ready on {addr} in {:.1?}", t.elapsed());
    let mut app = server::router(live);
    if let Ok(ui) = std::env::var("GEO_UI_DIR") {
        // The routes of the dashboard are client-side: an unknown path gets `index.html`.
        let index = std::path::Path::new(&ui).join("index.html");
        app = app.nest_service(
            "/ui",
            tower_http::services::ServeDir::new(&ui)
                .fallback(tower_http::services::ServeFile::new(index)),
        );
    }
    axum::serve(listener, app).await.unwrap();
}

fn from_artifact(url: &str) -> server::Live {
    let cache = std::path::PathBuf::from(std::env::var_os("GEO_CACHE_DIR").unwrap_or("/var/cache/geo".into()));
    let poll = std::env::var("GEO_ARTIFACT_POLL").map_or(300, |s| s.parse().expect("GEO_ARTIFACT_POLL is a number of seconds"));
    server::follow(url, &cache, std::time::Duration::from_secs(poll)).unwrap()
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
    // The files of the example `rescue_index`, if they are there.
    if std::path::Path::new(&format!("{dir}/rescue")).is_dir() {
        data.rescue = ["odbl", "open"].map(|p| rescue::Rescue::open(format!("{dir}/rescue/{p}").as_ref()).unwrap()).into();
    }
    data
}
