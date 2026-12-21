//! The Data in service, from an Artifact, and its Swap (`docs/architecture/storage.md` §3.3).

use std::error::Error;
use std::path::Path;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use storage::{Archive, Artifact};
use tower_http::services::{ServeDir, ServeFile};

use crate::Data;

/// The official libpostal model (`docs/architecture/licensing.md` D94).
const LIBPOSTAL: [Archive; 2] = [
    Archive { url: "https://github.com/openvenues/libpostal/releases/download/v1.0.0/libpostal_data.tar.gz", size: 10_190_140, sha256: "d2ec50587bf3a7e46e18e5dcde32419134266f90774e3956f2c2f90d818ff9a1" },
    Archive { url: "https://github.com/openvenues/libpostal/releases/download/v1.0.0/parser.tar.gz", size: 752_483_239, sha256: "7194e9b0095f71aecb861269f675e50703e73e352a0b9d41c60f8d8ef5a03624" },
];

/// The folder of the libpostal model: in the Artifact, else the one of the operator, else a download to the Cache.
fn model(artifact: &Artifact) -> std::io::Result<std::path::PathBuf> {
    if artifact.manifest.entries.keys().any(|name| name.starts_with("libpostal/")) {
        return artifact.folder("libpostal");
    }
    if let Some(dir) = std::env::var_os("PNEX_ATLAS_LIBPOSTAL_DATA") {
        return Ok(dir.into());
    }
    let dir = artifact.cache().join("libpostal-v1.0.0");
    storage::unpack(&LIBPOSTAL, &dir)?;
    Ok(dir)
}

/// The data that the Geocoder or the Router serves from its Artifact.
pub trait Service: Send + Sync + Sized + 'static {
    const NAME: &str;
    /// An entry that only the Artifacts of this Service have.
    const ENTRY: &str;

    /// It keeps the Artifact if it reads the local folder later: the Artifact holds the lock of this folder.
    fn load(artifact: Artifact) -> Result<Self, Box<dyn Error + Send + Sync>>;
    /// The Week of the Artifact.
    fn week(&self) -> Option<&str>;
}

/// The Data in service. A Swap replaces it.
pub struct Live<T>(Arc<RwLock<Arc<T>>>);

impl<T> Clone for Live<T> {
    fn clone(&self) -> Self {
        Live(self.0.clone())
    }
}

impl<T: Service> Live<T> {
    pub fn new(data: T) -> Self {
        Live(Arc::new(RwLock::new(Arc::new(data))))
    }

    pub(crate) fn get(&self) -> Arc<T> {
        self.0.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn swap(&self, data: T) {
        // The last request on the old Data drops it, not this lock.
        let _old = std::mem::replace(&mut *self.0.write().unwrap_or_else(|e| e.into_inner()), Arc::new(data));
    }
}

/// The partitions of the Index in the Artifact.
const INDEXES: [&str; 2] = ["index/odbl", "index/open"];

/// The Rescue Index of each partition, in the order of `INDEXES`.
const RESCUES: [&str; 2] = ["rescue/odbl", "rescue/open"];

/// D77: the OSM names and populations of the WOF areas, under the ODbL.
const OSM_NAMES: &str = "osm/area-names.bin";

/// The longest time between two loads of an Artifact that fails.
const MAX_WAIT: Duration = Duration::from_secs(3600);

impl Service for Data {
    const NAME: &str = "Geocoder";
    const ENTRY: &str = "admin/areas.bin";

    fn week(&self) -> Option<&str> {
        self.artifact.as_deref()
    }

    fn load(artifact: Artifact) -> Result<Data, Box<dyn Error + Send + Sync>> {
        // shortcut: one libpostal model per process, so a Swap keeps the model of the start; load the new one when
        // a Week changes the model.
        if !postal::ready() {
            postal::setup(model(&artifact)?.to_str().ok_or("the path of the cache is not UTF-8")?)?;
        }
        let indexes = INDEXES.iter().map(|i| artifact.index(i)).collect::<Result<_, _>>()?;
        let names = postcard::from_bytes(&artifact.bytes("admin/names.bin")?)?;
        // The second simplification of the polygons changes nothing: it keeps the same points.
        let admin = admin::AdminIndex::new(postcard::from_bytes(&artifact.bytes("admin/areas.bin")?)?);
        let mut placeholder = placeholder::Placeholder::load(&artifact.bytes("placeholder/tokens.sqlite3")?, &artifact.bytes("placeholder/docs.bin")?)?;
        let mut osm_names = crate::osm_names::OsmNames::default();
        // An Artifact from before D77 has no OSM names.
        if artifact.manifest.entries.contains_key(OSM_NAMES) {
            let areas: Vec<(i64, (Vec<String>, u32))> = postcard::from_bytes(&artifact.bytes(OSM_NAMES)?)?;
            placeholder.add_names(areas.iter().flat_map(|(id, (names, _))| names.iter().map(|n| (*id, n.as_str()))))?;
            let mut names = Vec::new();
            for (id, (osm, population)) in &areas {
                let Some((gid, indexed)) = placeholder.gid(*id) else { continue };
                let corrected = if *population > 0 { i64::from(*population) } else { indexed };
                names.extend(osm.iter().map(|n| (n, crate::osm_names::Area { gid: gid.clone(), indexed, population: corrected })));
                if *population > 0 {
                    placeholder.set_population(*id, *population);
                }
            }
            osm_names = crate::osm_names::OsmNames::new(names);
        }
        let mut data = Data::open(indexes, names, admin, placeholder)?;
        data.osm_names = osm_names;
        // An Artifact from before D70 has no Rescue Index.
        if artifact.manifest.entries.keys().any(|e| e.starts_with("rescue/")) {
            data.rescue = RESCUES.iter().map(|r| rescue::Rescue::open(&artifact.folder(r)?)).collect::<Result<_, _>>()?;
        }
        data.credits = String::from_utf8(artifact.bytes("ATTRIBUTION.md")?)?;
        data.artifact = Some(artifact.manifest.week.clone());
        Ok(data)
    }
}

/// Serves `app` at `PNEX_ATLAS_ADDR` (default 127.0.0.1:4001). `PNEX_ATLAS_UI_DIR` (the `public` folder of `dx build` in `crates/ui`)
/// adds the Dashboard at `/ui`.
pub async fn serve(mut app: axum::Router) -> std::io::Result<()> {
    let addr = std::env::var("PNEX_ATLAS_ADDR").unwrap_or("127.0.0.1:4001".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    eprintln!("ready on {addr}");
    if let Ok(ui) = std::env::var("PNEX_ATLAS_UI_DIR") {
        // The routes of the Dashboard are client-side: an unknown path gets `index.html`.
        let index = Path::new(&ui).join("index.html");
        app = app.nest_service("/ui", ServeDir::new(&ui).fallback(ServeFile::new(index)));
    }
    // In a container, the process has the id 1: without a handler, it ignores SIGTERM.
    let mut stop = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>()).with_graceful_shutdown(async move { _ = stop.recv().await }).await
}

/// The routes of the Geocoder, of the Router or of the two (D92). Each one has its Artifact and its Swap. See `follow`.
pub fn open(geocoder: Option<&str>, router: Option<&str>, cache: &Path, poll: Duration) -> Result<axum::Router, Box<dyn Error + Send + Sync>> {
    let geocoder = geocoder.map(|url| Ok::<_, Box<dyn Error + Send + Sync>>(crate::router(follow(url, cache, poll)?))).transpose()?;
    let Some(url) = router else { return geocoder.ok_or("no Artifact".into()) };
    #[cfg(feature = "routing")]
    // `delete_old` deletes the other Artifacts of its folder, so the Router has its own.
    return Ok(crate::routing::join(crate::routing::router(follow(url, &cache.join("routing"), poll)?), geocoder));
    #[cfg(not(feature = "routing"))]
    Err(format!("{url}: this binary does not have the cargo feature `routing`").into())
}

/// Serves the Artifact at `location`, or the Artifact that the Channel at `location` gives. The server reads the Channel
/// again at each `poll`, and it does a Swap when the Channel gives another Artifact.
fn follow<T: Service>(location: &str, cache: &Path, poll: Duration) -> Result<Live<T>, Box<dyn Error + Send + Sync>> {
    let mut current = storage::resolve(location)?;
    let artifact = Artifact::open(&current, cache)?;
    if !artifact.manifest.entries.contains_key(T::ENTRY) {
        return Err(format!("{current} is not an Artifact of the {}", T::NAME).into());
    }
    let mut hash = artifact.manifest.sha256.clone();
    let live = Live::new(T::load(artifact)?);
    if poll.is_zero() || current == location {
        return Ok(live);
    }
    let (swap, location, cache) = (live.clone(), location.to_owned(), cache.to_owned());
    std::thread::spawn(move || {
        // The Artifact whose load failed, with the time of the next one: each load can copy some GB.
        let mut failed: Option<(String, Instant, Duration)> = None;
        loop {
            std::thread::sleep(poll);
            // The folder of the old Artifact, when its last request is finished.
            storage::delete_old(&cache, &hash);
            let next = match storage::resolve(&location) {
                Ok(next) if next != current && failed.as_ref().is_none_or(|(url, at, _)| *url != next || Instant::now() >= *at) => next,
                Ok(_) => continue,
                Err(e) => {
                    eprintln!("read of the Channel {location}: {e}");
                    continue;
                }
            };
            let load = || -> Result<(T, String), Box<dyn Error + Send + Sync>> {
                let artifact = Artifact::open(&next, &cache)?;
                // The old Artifact serves the requests: wait for the full copy, then the first requests are not slow.
                for i in INDEXES {
                    artifact.folder(i)?;
                }
                let sha256 = artifact.manifest.sha256.clone();
                Ok((T::load(artifact)?, sha256))
            };
            // A panic must not stop this thread: the server would stay on its Week.
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(load)).unwrap_or_else(|_| Err("a panic".into())) {
                Ok((data, sha256)) => {
                    swap.swap(data);
                    eprintln!("Swap from {current} to {next}");
                    (current, hash, failed) = (next, sha256, None);
                }
                Err(e) => {
                    let wait = failed.filter(|f| f.0 == next).map_or(poll, |f| (f.2 * 2).min(MAX_WAIT.max(poll)));
                    eprintln!("{current} stays in service, the load of {next} failed, next try in {} s: {e}", wait.as_secs());
                    failed = Some((next, Instant::now() + wait, wait));
                }
            }
        }
    });
    Ok(live)
}
