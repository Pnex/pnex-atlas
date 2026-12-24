//! The Data in service, from an Artifact, and its Swap (`docs/architecture/storage.md` §3.3).

use std::collections::{BTreeMap, BTreeSet, HashMap};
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

/// The folder of the libpostal model: in an Artifact, else the one of the operator, else a download to the Cache.
fn model(artifacts: &[Arc<Artifact>]) -> std::io::Result<std::path::PathBuf> {
    if let Some(artifact) = artifacts.iter().find(|a| a.manifest.entries.keys().any(|name| name.starts_with("libpostal/"))) {
        return artifact.folder("libpostal");
    }
    if let Some(dir) = std::env::var_os("PNEX_ATLAS_LIBPOSTAL_DATA") {
        return Ok(dir.into());
    }
    let dir = artifacts[0].cache().join("libpostal-v1.0.0");
    storage::unpack(&LIBPOSTAL, &dir)?;
    Ok(dir)
}

/// The data that a Service serves from its Artifact.
pub trait Service: Send + Sync + Sized + 'static {
    const NAME: &str;
    /// The start of the name of an entry that only the Artifacts of this Service have.
    const ENTRIES: &[&str];

    /// It keeps an Artifact if it reads the local folder later: the Artifact holds the lock of this folder.
    fn load(artifacts: &[Arc<Artifact>]) -> Result<Self, Box<dyn Error + Send + Sync>>;
    /// The Week of the Artifact, or the Weeks if they are different.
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
    const ENTRIES: &[&str] = &["admin/areas.bin"];

    fn week(&self) -> Option<&str> {
        self.artifact.as_deref()
    }

    /// The data of several regions, as if one Artifact had them. An area that two Artifacts have comes from the first one.
    fn load(artifacts: &[Arc<Artifact>]) -> Result<Data, Box<dyn Error + Send + Sync>> {
        // shortcut: one libpostal model per process, so a Swap keeps the model of the start; load the new one when
        // a Week changes the model.
        if !postal::ready() {
            postal::setup(model(artifacts)?.to_str().ok_or("the path of the cache is not UTF-8")?)?;
        }
        let (mut indexes, mut rescues, mut weeks, mut credits) = (Vec::new(), Vec::new(), BTreeSet::new(), String::new());
        let (mut names, mut areas, mut osm) = (HashMap::new(), BTreeMap::new(), BTreeMap::new());
        let mut placeholder: Option<placeholder::Placeholder> = None;
        for artifact in artifacts {
            for (index, rescue) in INDEXES.iter().zip(RESCUES) {
                indexes.push(artifact.index(index)?);
                rescues.push(rescue::Rescue::open(&artifact.folder(rescue)?)?);
            }
            names.extend(postcard::from_bytes::<index::place::Translations>(&artifact.bytes("admin/names.bin")?)?);
            for area in postcard::from_bytes::<Vec<admin::AdminArea>>(&artifact.bytes("admin/areas.bin")?)? {
                areas.entry(area.id).or_insert(area);
            }
            let (tokens, docs) = (artifact.bytes("placeholder/tokens.sqlite3")?, artifact.bytes("placeholder/docs.bin")?);
            match &mut placeholder {
                Some(p) => p.add(&tokens, &docs)?,
                None => placeholder = Some(placeholder::Placeholder::load(&tokens, &docs)?),
            }
            for (id, area) in postcard::from_bytes::<Vec<(i64, (Vec<String>, u32))>>(&artifact.bytes(OSM_NAMES)?)? {
                osm.entry(id).or_insert(area);
            }
            weeks.insert(artifact.manifest.week.clone());
            // Each Attribution file starts with the same text.
            let text = String::from_utf8(artifact.bytes("ATTRIBUTION.md")?)?;
            let new: Vec<&str> = text.lines().filter(|l| credits.is_empty() || !l.is_empty() && !credits.lines().any(|c| c == *l)).collect();
            credits += &(new.join("\n") + "\n");
        }
        let mut placeholder = placeholder.ok_or("no Artifact")?;
        placeholder.add_names(osm.iter().flat_map(|(id, (names, _))| names.iter().map(|n| (*id, n.as_str()))))?;
        let mut osm_names = Vec::new();
        for (id, (osm, population)) in &osm {
            let Some((gid, indexed)) = placeholder.gid(*id) else { continue };
            let corrected = if *population > 0 { i64::from(*population) } else { indexed };
            osm_names.extend(osm.iter().map(|n| (n, crate::osm_names::Area { gid: gid.clone(), indexed, population: corrected })));
            if *population > 0 {
                placeholder.set_population(*id, *population);
            }
        }
        // The second simplification of the polygons changes nothing: it keeps the same points.
        let admin = admin::AdminIndex::new(areas.into_values().collect());
        let mut data = Data::open(indexes, names, admin, placeholder)?;
        data.osm_names = crate::osm_names::OsmNames::new(osm_names);
        data.rescue = rescues;
        data.credits = credits;
        data.artifact = Some(weeks.into_iter().collect::<Vec<_>>().join(","));
        Ok(data)
    }
}

/// Serves `app` at `PNEX_ATLAS_ADDR` (default 127.0.0.1:4001). `PNEX_ATLAS_UI_DIR` (the `public` folder of `dx build` in `crates/ui`)
/// adds the Dashboard at `/ui`. An empty value turns it off.
pub async fn serve(mut app: axum::Router) -> std::io::Result<()> {
    let addr = std::env::var("PNEX_ATLAS_ADDR").unwrap_or("127.0.0.1:4001".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    eprintln!("ready on {addr}");
    if let Some(ui) = std::env::var("PNEX_ATLAS_UI_DIR").ok().filter(|ui| !ui.is_empty()) {
        // The routes of the Dashboard are client-side: an unknown path gets `index.html`.
        let index = Path::new(&ui).join("index.html");
        app = app.nest_service("/ui", ServeDir::new(&ui).fallback(ServeFile::new(index)));
    }
    // In a container, the process has the id 1: without a handler, it ignores SIGTERM.
    let mut stop = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>()).with_graceful_shutdown(async move { _ = stop.recv().await }).await
}

/// The URLs of the Artifacts of each Service. A Service without a URL is off.
#[derive(Default)]
pub struct Locations {
    pub geocoder: Option<String>,
    pub router: Option<String>,
    pub basemap: Option<String>,
}

/// The routes of the Services that are on (D92). Each one has its Artifact and its Swap. See `follow`.
pub fn open(urls: &Locations, cache: &Path, poll: Duration) -> Result<axum::Router, Box<dyn Error + Send + Sync>> {
    let mut app = urls.geocoder.as_deref().map(|url| Ok::<_, Box<dyn Error + Send + Sync>>(crate::router(follow(url, cache, poll)?))).transpose()?;
    // `delete_old` deletes the other Artifacts of its folder, so each Service has its own.
    #[cfg(feature = "routing")]
    if let Some(url) = &urls.router {
        app = Some(crate::routing::join(crate::routing::router(follow(url, &cache.join("routing"), poll)?), app));
    }
    #[cfg(not(feature = "routing"))]
    if let Some(url) = &urls.router {
        return Err(format!("{url}: this binary does not have the cargo feature `routing`").into());
    }
    if let Some(url) = &urls.basemap {
        app = Some(crate::basemap::join(crate::basemap::router(follow(url, &cache.join("basemap"), poll)?), app));
    }
    app.ok_or("no Artifact".into())
}

/// The Artifacts of the last Channels. A CDN can give a new Channel, then the old one again for a minute (seen on GitHub): a
/// Channel with a date before the one of `seen` changes nothing.
fn newest(seen: &mut [(String, String)], read: Vec<(String, String)>) -> Vec<String> {
    for (seen, read) in seen.iter_mut().zip(read) {
        if read.1.is_empty() || read.1 >= seen.1 {
            *seen = read;
        }
    }
    seen.iter().map(|s| s.0.clone()).collect()
}

/// Serves the Artifacts at `locations`: URLs with a space between them. Each one is an Artifact, or a Channel that gives an
/// Artifact. The server reads the Channels again at each `poll`, and it does a Swap when one gives another Artifact.
fn follow<T: Service>(locations: &str, cache: &Path, poll: Duration) -> Result<Live<T>, Box<dyn Error + Send + Sync>> {
    let locations: Vec<String> = locations.split_whitespace().map(str::to_owned).collect();
    let resolve = |locations: &[String]| locations.iter().map(|l| storage::resolve(l).map_err(|e| format!("read of the Channel {}: {e}", storage::shown(l)))).collect::<Result<Vec<_>, _>>();
    let shown = |urls: &[String]| urls.iter().map(|u| storage::shown(u)).collect::<Vec<_>>().join(" ");
    let mut seen = resolve(&locations)?;
    let mut current: Vec<String> = seen.iter().map(|s| s.0.clone()).collect();
    let mut artifacts = Vec::new();
    for url in &current {
        let artifact = Artifact::open(url, cache).map_err(|e| format!("{}: {e}", storage::shown(url)))?;
        if !artifact.manifest.entries.keys().any(|name| T::ENTRIES.iter().any(|e| name.starts_with(e))) {
            return Err(format!("{} is not an Artifact of the {}", storage::shown(url), T::NAME).into());
        }
        artifacts.push(Arc::new(artifact));
    }
    storage::delete_old(cache);
    let live = Live::new(T::load(&artifacts)?);
    if poll.is_zero() || current == locations {
        return Ok(live);
    }
    let (swap, cache) = (live.clone(), cache.to_owned());
    std::thread::spawn(move || {
        // The Artifacts whose load failed, with the time of the next one: each load can copy some GB.
        let mut failed: Option<(Vec<String>, Instant, Duration)> = None;
        loop {
            std::thread::sleep(poll);
            // The folders of the old Artifacts, when their last request is finished.
            storage::delete_old(&cache);
            let next = match resolve(&locations).map(|read| newest(&mut seen, read)) {
                Ok(next) if next != current && failed.as_ref().is_none_or(|(urls, at, _)| *urls != next || Instant::now() >= *at) => next,
                Ok(_) => continue,
                Err(e) => {
                    eprintln!("{e}");
                    continue;
                }
            };
            // The new Data opens the Artifacts that do not change a second time.
            if !artifacts.iter().all(|a| INDEXES.iter().all(|i| a.is_copied(i))) {
                continue;
            }
            let load = || -> Result<(T, Vec<Arc<Artifact>>), Box<dyn Error + Send + Sync>> {
                let mut all = Vec::new();
                for url in &next {
                    if let Some(i) = current.iter().position(|c| c == url) {
                        all.push(artifacts[i].clone());
                        continue;
                    }
                    let artifact = Artifact::open(url, &cache)?;
                    // The old Artifact serves the requests: wait for the full copy, then the first requests are not slow.
                    for i in INDEXES {
                        artifact.folder(i)?;
                    }
                    all.push(Arc::new(artifact));
                }
                Ok((T::load(&all)?, all))
            };
            // A panic must not stop this thread: the server would stay on its Week.
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(load)).unwrap_or_else(|_| Err("a panic".into())) {
                Ok((data, all)) => {
                    swap.swap(data);
                    for (old, new) in current.iter().zip(&next).filter(|(old, new)| old != new) {
                        eprintln!("Swap from {} to {}", storage::shown(old), storage::shown(new));
                    }
                    (current, artifacts, failed) = (next, all, None);
                }
                Err(e) => {
                    let wait = failed.filter(|f| f.0 == next).map_or(poll, |f| (f.2 * 2).min(MAX_WAIT.max(poll)));
                    eprintln!("{} stays in service, the load of {} failed, next try in {} s: {e}", shown(&current), shown(&next), wait.as_secs());
                    failed = Some((next, Instant::now() + wait, wait));
                }
            }
        }
    });
    Ok(live)
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_old_channel_changes_nothing() {
        let c = |url: &str, date: &str| (url.to_owned(), date.to_owned());
        let mut seen = vec![c("a1", "2026-12-21T13:00:00Z"), c("b1", "")];
        assert_eq!(super::newest(&mut seen, vec![c("a2", "2026-12-21T14:00:00Z"), c("b2", "")]), ["a2", "b2"]);
        assert_eq!(super::newest(&mut seen, vec![c("a1", "2026-12-21T13:00:00Z"), c("b1", "")]), ["a2", "b1"]);
        // A rollback has a new date.
        assert_eq!(super::newest(&mut seen, vec![c("a1", "2026-12-21T15:00:00Z"), c("b1", "")]), ["a1", "b1"]);
    }
}
