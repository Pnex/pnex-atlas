//! Serves the Pelias routes from the Index of each Partition.
//! Usage: serve <Artifact URL> (`s3://bucket/geo.tar`, `file:///data/geo.tar`), with the local copy in `GEO_CACHE_DIR`,
//! or: serve <index dir> <importPlace,importPlace,...> <wof.db>...
//! `GEO_ADDR` sets the address (default 127.0.0.1:4001).
//! `GEO_UI_DIR` (the `public` folder of `dx build` in `crates/ui`) adds the dashboard at `/ui`.

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let t = std::time::Instant::now();
    let data = if args[1].contains("://") { from_artifact(&args[1]) } else { from_files(&args[1], &args[2], &args[3..]) };
    let addr = std::env::var("GEO_ADDR").unwrap_or("127.0.0.1:4001".into());
    let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
    eprintln!("ready on {addr} in {:.1?}", t.elapsed());
    let mut app = server::router(data);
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

fn from_artifact(url: &str) -> server::Data {
    let cache = std::path::PathBuf::from(std::env::var_os("GEO_CACHE_DIR").unwrap_or("/var/cache/geo".into()));
    let artifact = storage::Artifact::open(url, &cache).unwrap();
    let bytes = |name: &str| artifact.bytes(name).unwrap();
    postal::setup(artifact.folder("libpostal").unwrap().to_str().expect("UTF-8 path")).unwrap();
    server::Data::open(
        vec![artifact.index("index/odbl").unwrap(), artifact.index("index/open").unwrap()],
        postcard::from_bytes(&bytes("admin/names.bin")).unwrap(),
        // The second simplification of the polygons changes nothing: it keeps the same points.
        admin::AdminIndex::new(postcard::from_bytes(&bytes("admin/areas.bin")).unwrap()),
        placeholder::Placeholder::load(&bytes("placeholder/tokens.sqlite3"), &bytes("placeholder/docs.bin")).unwrap(),
    )
    .unwrap()
}

fn from_files(dir: &str, import_place: &str, dbs: &[String]) -> server::Data {
    let import_place: Vec<i64> = import_place.split(',').map(|id| id.parse().expect("importPlace")).collect();
    server::Data::open(
        ["odbl", "open"].map(|p| index::tantivy::Index::open_in_dir(format!("{dir}/{p}")).unwrap()).into(),
        ingest::wof::names(dbs, &import_place).unwrap(),
        admin::AdminIndex::new(ingest::wof::admin_areas(dbs, &import_place).unwrap()),
        placeholder::Placeholder::build(dbs, &import_place).unwrap(),
    )
    .unwrap()
}
