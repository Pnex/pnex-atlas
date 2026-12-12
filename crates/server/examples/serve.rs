//! Serves the Pelias routes from the Index of each Partition.
//! Usage: serve <index dir> <importPlace,importPlace,...> <wof.db>... `GEO_ADDR` sets the address (default 127.0.0.1:4001).
//! `GEO_UI_DIR` (the `public` folder of `dx build` in `crates/ui`) adds the dashboard at `/ui`.

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = std::path::Path::new(&args[1]);
    let t = std::time::Instant::now();
    let import_place: Vec<i64> = args[2].split(',').map(|id| id.parse().expect("importPlace")).collect();
    let translations = ingest::wof::names(&args[3..], &import_place).unwrap();
    let admin =
        admin::AdminIndex::new(ingest::wof::admin_areas(&args[3..], &import_place).unwrap());
    let placeholder = placeholder::Placeholder::build(&args[3..], &import_place).unwrap();
    let data = server::Data::open(
        &[dir.join("odbl"), dir.join("open")],
        translations,
        admin,
        placeholder,
    )
    .unwrap();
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
