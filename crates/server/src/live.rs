//! The Data in service, from an Artifact, and its Swap (`docs/architecture/storage.md` §3.3).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::error::Error;
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, Once, RwLock};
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

/// D106: loads the libpostal model in a thread, one time per process. Before the end, the search uses only the Parser.
/// shortcut: a Swap keeps the model of the start; load the new one when a Week changes the model.
fn load_model(artifacts: &[Arc<Artifact>]) {
    static ONE: Once = Once::new();
    ONE.call_once(|| {
        let artifacts = artifacts.to_vec();
        std::thread::spawn(move || {
            let (start, mut wait) = (Instant::now(), Duration::from_secs(30));
            while let Err(e) = model(&artifacts).map_err(|e| e.to_string()).and_then(|dir| postal::setup(dir.to_str().ok_or("the path of the cache is not UTF-8")?)) {
                eprintln!("the search has no libpostal model, next try in {} s: {e}", wait.as_secs());
                std::thread::sleep(wait);
                wait = (wait * 2).min(MAX_WAIT);
            }
            eprintln!("the libpostal model is ready after {:.1} s", start.elapsed().as_secs_f32());
        });
    });
}

type Failure = Box<dyn Error + Send + Sync>;

/// The results of `f`, in the order of `items`. The work is reads of the Object store, thus there are more threads than cores.
pub(crate) fn parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let (next, results) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
    std::thread::scope(|s| {
        for _ in 0..items.len().min(16) {
            s.spawn(|| {
                while let Some((i, item)) = Some(next.fetch_add(1, Relaxed)).and_then(|i| Some((i, items.get(i)?))) {
                    let r = f(item);
                    results.lock().expect("results lock").push((i, r));
                }
            });
        }
    });
    let mut results = results.into_inner().expect("results lock");
    results.sort_by_key(|(i, _)| *i);
    results.into_iter().map(|(_, r)| r).collect()
}

/// A start does thousands of reads: one that fails must not stop the server. An absent file fails immediately.
fn retry<R, E: Into<Failure>>(step: impl Fn() -> Result<R, E>) -> Result<R, Failure> {
    for wait in [1, 5, 15] {
        match step().map_err(Into::into) {
            Err(e) if e.downcast_ref::<std::io::Error>().is_none_or(|e| e.kind() != std::io::ErrorKind::NotFound) => {
                eprintln!("next try in {wait} s: {e}");
                std::thread::sleep(Duration::from_secs(wait));
            }
            result => return result,
        }
    }
    step().map_err(Into::into)
}

/// The data that a Service serves from its Artifact.
pub trait Service: Send + Sync + Sized + 'static {
    const NAME: &str;
    /// The start of the name of an entry that only the Artifacts of this Service have.
    const ENTRIES: &[&str];

    /// It keeps an Artifact if it reads the local folder later: the Artifact holds the lock of this folder.
    fn load(artifacts: &[Arc<Artifact>]) -> Result<Self, Failure>;
    /// The first load. It can put a part of the data in service before the end.
    fn start(artifacts: &[Arc<Artifact>], live: &Live<Self>) -> Result<(), Failure> {
        live.swap(retry(|| Self::load(artifacts))?);
        Ok(())
    }
    /// The Week of the Artifact, or the Weeks if they are different.
    fn week(&self) -> Option<&str>;
}

/// The Data in service: nothing before the end of the first load. A Swap replaces it.
pub struct Live<T>(Arc<RwLock<Option<Arc<T>>>>);

impl<T> Clone for Live<T> {
    fn clone(&self) -> Self {
        Live(self.0.clone())
    }
}

impl<T: Service> Live<T> {
    pub fn new(data: T) -> Self {
        Live(Arc::new(RwLock::new(Some(Arc::new(data)))))
    }

    pub(crate) fn get(&self) -> Option<Arc<T>> {
        self.0.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn swap(&self, data: T) {
        // The last request on the old Data drops it, not this lock.
        let _old = std::mem::replace(&mut *self.0.write().unwrap_or_else(|e| e.into_inner()), Some(Arc::new(data)));
    }
}

/// The partitions of the Index in the Artifact.
const INDEXES: [&str; 2] = ["index/odbl", "index/open"];

/// The Rescue Index of each partition, in the order of `INDEXES`.
const RESCUES: [&str; 2] = ["rescue/odbl", "rescue/open"];

/// D77: the OSM names and populations of the WOF areas, under the ODbL.
const OSM_NAMES: [&str; 2] = ["osm", "area-names.bin"];

/// The longest time between two loads of an Artifact that fails.
const MAX_WAIT: Duration = Duration::from_secs(3600);

impl Service for Data {
    const NAME: &str = "Geocoder";
    const ENTRIES: &[&str] = &["admin/areas.bin"];

    fn week(&self) -> Option<&str> {
        self.artifact.as_deref()
    }

    fn load(artifacts: &[Arc<Artifact>]) -> Result<Data, Failure> {
        load_model(artifacts);
        let mut areas = Areas::open(artifacts);
        let mut regions = parallel(artifacts, |a| region(a, areas.saved)).into_iter().collect::<Result<Vec<_>, _>>()?;
        regions.iter_mut().try_for_each(|r| areas.add(r))?;
        merge(regions.iter(), artifacts.len(), areas.finish()?)
    }

    /// D106: a region is in service when its Pinned parts are here. The server makes new Data when their number doubles, and
    /// at the end.
    fn start(artifacts: &[Arc<Artifact>], live: &Live<Data>) -> Result<(), Failure> {
        load_model(artifacts);
        let mut areas = Areas::open(artifacts);
        let saved = areas.saved;
        let (send, loaded) = std::sync::mpsc::channel();
        let numbers: Vec<usize> = (0..artifacts.len()).collect();
        std::thread::scope(|s| {
            s.spawn(move || parallel(&numbers, |i| _ = send.send((*i, retry(|| region(&artifacts[*i], saved))))));
            let mut regions: Vec<Option<Region>> = artifacts.iter().map(|_| None).collect();
            // With the file of an earlier start, the regions are on the local disk: they are all here in a moment.
            let (mut ready, mut next) = (0, if saved { artifacts.len() } else { 1 });
            while let Ok(first) = loaded.recv() {
                for (i, region) in std::iter::once(first).chain(loaded.try_iter()) {
                    let mut region = region?;
                    areas.add(&mut region)?;
                    regions[i] = Some(region);
                    ready += 1;
                }
                if ready >= next || ready == artifacts.len() {
                    let places = if ready == artifacts.len() { std::mem::take(&mut areas).finish()? } else { areas.copy()? };
                    live.swap(merge(regions.iter().flatten(), artifacts.len(), places)?);
                    eprintln!("{ready} of {} regions are in service", artifacts.len());
                    next = ready * 2;
                }
            }
            Ok(())
        })
    }
}

/// The data of one Artifact.
struct Region {
    indexes: Vec<index::tantivy::Index>,
    rescues: Vec<Arc<rescue::Rescue>>,
    names: index::place::Translations,
    areas: Vec<admin::AdminArea>,
    /// The two files of `placeholder`, until `Areas` has them.
    placeholder: [Vec<u8>; 2],
    osm: Vec<(i64, (Vec<String>, u32))>,
    week: String,
    credits: String,
}

/// `saved`: `Areas` already has the files of `placeholder`.
fn region(artifact: &Artifact, saved: bool) -> Result<Region, Failure> {
    let indexes = INDEXES.iter().map(|i| artifact.index(i)).collect::<Result<Vec<_>, _>>()?;
    // `merge` does this again for all the regions: the first time here, in parallel, reads the Blocks that it needs.
    for i in &indexes {
        crate::targets::TypeMapping::discover(&[(i.reader()?.searcher(), i.schema())])?;
    }
    // The local copy: the next start does not read the Object store again.
    let file = |folder: &str, name: &str| std::fs::read(artifact.folder(folder)?.join(name));
    Ok(Region {
        indexes,
        rescues: RESCUES.iter().map(|r| Ok(Arc::new(rescue::Rescue::open(&artifact.folder(r)?)?))).collect::<Result<_, Failure>>()?,
        names: postcard::from_bytes(&file("admin", "names.bin")?)?,
        areas: postcard::from_bytes(&file("admin", "areas.bin")?)?,
        placeholder: if saved { Default::default() } else { [artifact.bytes("placeholder/tokens.sqlite3")?, artifact.bytes("placeholder/docs.bin")?] },
        osm: postcard::from_bytes(&file(OSM_NAMES[0], OSM_NAMES[1])?)?,
        week: artifact.manifest.week.clone(),
        credits: String::from_utf8(artifact.bytes("ATTRIBUTION.md")?)?,
    })
}

/// The `placeholder` of several regions. To add a region is slow (90 s for the world), thus the server does it one time, and
/// keeps the result in the folder of the first Artifact for the next start.
#[derive(Default)]
struct Areas {
    all: Option<placeholder::Placeholder>,
    /// `all` comes from the file: it has all the regions.
    saved: bool,
    /// Nothing for one region: its own files are the result.
    file: Option<std::path::PathBuf>,
}

impl Areas {
    fn open(artifacts: &[Arc<Artifact>]) -> Areas {
        let [first, _, ..] = artifacts else { return Areas::default() };
        let mut hash = std::hash::DefaultHasher::new();
        // The version of `placeholder::add`: with another number, the server makes the file again.
        1u8.hash(&mut hash);
        artifacts.iter().for_each(|a| a.manifest.sha256.hash(&mut hash));
        let file = first.cache().join(&first.manifest.sha256).join("areas").join(format!("{:016x}", hash.finish()));
        // The length of the tokens, the tokens, the documents. A file that is not correct is the same as no file.
        let all = std::fs::read(&file).ok().and_then(|bytes| {
            let (length, rest) = bytes.split_first_chunk()?;
            let (tokens, docs) = rest.split_at_checked(u64::from_le_bytes(*length) as usize)?;
            placeholder::Placeholder::load(tokens, docs).ok()
        });
        Areas { saved: all.is_some(), all, file: Some(file) }
    }

    fn add(&mut self, region: &mut Region) -> Result<(), Failure> {
        let [tokens, docs] = std::mem::take(&mut region.placeholder);
        match &mut self.all {
            Some(_) if self.saved => {}
            Some(all) => all.add(&tokens, &docs)?,
            None => self.all = Some(placeholder::Placeholder::load(&tokens, &docs)?),
        }
        Ok(())
    }

    fn copy(&self) -> Result<placeholder::Placeholder, Failure> {
        let [tokens, docs] = self.all.as_ref().ok_or("no Artifact")?.save()?;
        placeholder::Placeholder::load(&tokens, &docs)
    }

    fn finish(self) -> Result<placeholder::Placeholder, Failure> {
        let all = self.all.ok_or("no Artifact")?;
        if let (false, Some(file)) = (self.saved, self.file)
            && let Err(e) = write_areas(&all, &file)
        {
            eprintln!("the next start will be slower, the file of the areas is not written: {e}");
        }
        Ok(all)
    }
}

fn write_areas(all: &placeholder::Placeholder, file: &Path) -> Result<(), Failure> {
    let dir = file.parent().expect("parent of a file");
    // The files of other regions, and the partial file of a stop.
    _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir)?;
    let part = file.with_extension("part");
    let [tokens, docs] = all.save()?;
    let mut out = std::fs::File::create(&part)?;
    for bytes in [&(tokens.len() as u64).to_le_bytes()[..], &tokens, &docs] {
        out.write_all(bytes)?;
    }
    out.sync_all()?;
    Ok(std::fs::rename(&part, file)?)
}

/// The data of several regions, as if one Artifact had them. An area that two Artifacts have comes from the first one.
fn merge<'a>(regions: impl Iterator<Item = &'a Region>, total: usize, mut placeholder: placeholder::Placeholder) -> Result<Data, Failure> {
    let (mut indexes, mut rescues, mut weeks, mut credits) = (Vec::new(), Vec::new(), BTreeSet::new(), String::new());
    let (mut names, mut areas, mut osm) = (HashMap::new(), BTreeMap::new(), BTreeMap::new());
    let mut ready = 0;
    for region in regions {
        ready += 1;
        indexes.extend(region.indexes.iter().cloned());
        rescues.extend(region.rescues.iter().cloned());
        names.extend(region.names.clone());
        for area in &region.areas {
            areas.entry(area.id).or_insert_with(|| area.clone());
        }
        for (id, area) in &region.osm {
            osm.entry(*id).or_insert_with(|| area.clone());
        }
        weeks.insert(region.week.clone());
        // Each Attribution file starts with the same text.
        let new: Vec<&str> = region.credits.lines().filter(|l| credits.is_empty() || !l.is_empty() && !credits.lines().any(|c| c == *l)).collect();
        credits += &(new.join("\n") + "\n");
    }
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
    data.regions = (ready, total);
    data.artifact = Some(weeks.into_iter().collect::<Vec<_>>().join(","));
    Ok(data)
}

/// Serves `app` at `PNEX_ATLAS_ADDR` (default 127.0.0.1:4001). `PNEX_ATLAS_UI_DIR` (the `public` folder of `dx build` in `crates/ui`)
/// adds the Dashboard at `/ui`. An empty value turns it off.
pub async fn serve(mut app: axum::Router) -> std::io::Result<()> {
    let addr = std::env::var("PNEX_ATLAS_ADDR").unwrap_or("127.0.0.1:4001".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    eprintln!("listening on {addr}");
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
pub fn open(urls: &Locations, cache: &Path, poll: Duration) -> Result<axum::Router, Failure> {
    let mut app = urls.geocoder.as_deref().map(|url| crate::router(follow(url, cache, poll)));
    // `delete_old` deletes the other Artifacts of its folder, so each Service has its own.
    #[cfg(feature = "routing")]
    if let Some(url) = &urls.router {
        app = Some(crate::routing::join(crate::routing::router(follow(url, &cache.join("routing"), poll)), app));
    }
    #[cfg(not(feature = "routing"))]
    if let Some(url) = &urls.router {
        return Err(format!("{url}: this binary does not have the cargo feature `routing`").into());
    }
    if let Some(url) = &urls.basemap {
        app = Some(crate::basemap::join(crate::basemap::router(follow(url, &cache.join("basemap"), poll)), app));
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
///
/// D106: this thread does the first load too, thus the port is open before the data. If the first load fails, the process stops.
fn follow<T: Service>(locations: &str, cache: &Path, poll: Duration) -> Live<T> {
    let live = Live(Arc::new(RwLock::new(None)));
    let (locations, cache, swap) = (locations.split_whitespace().map(str::to_owned).collect::<Vec<_>>(), cache.to_owned(), live.clone());
    std::thread::spawn(move || {
        let end = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| load_and_poll(&locations, &cache, poll, &swap)));
        if let Err(e) = end.unwrap_or_else(|_| Err("a panic".into())) {
            eprintln!("geo: {}: {e}", T::NAME);
            std::process::exit(1);
        }
    });
    live
}

fn load_and_poll<T: Service>(locations: &[String], cache: &Path, poll: Duration, live: &Live<T>) -> Result<(), Failure> {
    let start = Instant::now();
    let resolve = |locations: &[String]| {
        parallel(locations, |l| retry(|| storage::resolve(l)).map_err(|e| format!("read of the Channel {}: {e}", storage::shown(l)))).into_iter().collect::<Result<Vec<_>, _>>()
    };
    let shown = |urls: &[String]| urls.iter().map(|u| storage::shown(u)).collect::<Vec<_>>().join(" ");
    let mut seen = resolve(locations)?;
    let mut current: Vec<String> = seen.iter().map(|s| s.0.clone()).collect();
    let open = |url: &String| -> Result<Arc<Artifact>, Failure> {
        let artifact = retry(|| Artifact::open(url, cache)).map_err(|e| format!("{}: {e}", storage::shown(url)))?;
        if !artifact.manifest.entries.keys().any(|name| T::ENTRIES.iter().any(|e| name.starts_with(e))) {
            return Err(format!("{} is not an Artifact of the {}", storage::shown(url), T::NAME).into());
        }
        Ok(Arc::new(artifact))
    };
    let mut artifacts = parallel(&current, open).into_iter().collect::<Result<Vec<_>, _>>()?;
    storage::delete_old(cache);
    T::start(&artifacts, live)?;
    eprintln!("the {} is ready after {:.1} s", T::NAME, start.elapsed().as_secs_f32());
    if poll.is_zero() || current == locations {
        return Ok(());
    }
    // The Artifacts whose load failed, with the time of the next one: each load can copy some GB.
    let mut failed: Option<(Vec<String>, Instant, Duration)> = None;
    loop {
        std::thread::sleep(poll);
        // The folders of the old Artifacts, when their last request is finished.
        storage::delete_old(cache);
        let next = match resolve(locations).map(|read| newest(&mut seen, read)) {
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
        let load = || -> Result<(T, Vec<Arc<Artifact>>), Failure> {
            let mut all = Vec::new();
            for url in &next {
                if let Some(i) = current.iter().position(|c| c == url) {
                    all.push(artifacts[i].clone());
                    continue;
                }
                let artifact = Artifact::open(url, cache)?;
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
                live.swap(data);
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
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Service whose load waits for the file `go` next to the Cache.
    struct Slow(std::path::PathBuf);

    impl Service for Slow {
        const NAME: &str = "Slow";
        const ENTRIES: &[&str] = &["slow"];

        fn load(artifacts: &[Arc<Artifact>]) -> Result<Slow, Failure> {
            let go = artifacts[0].cache().with_file_name("go");
            while !go.exists() {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(Slow(go))
        }

        fn week(&self) -> Option<&str> {
            None
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_server_answers_before_its_data() {
        use axum::{extract::Extension, routing::get};
        use tower::ServiceExt;
        let dir = tempfile::tempdir().unwrap();
        storage::pack(&dir.path().join("a.tar"), "w", vec![("slow".into(), storage::Content::Bytes(vec![1]))]).unwrap();
        let live = follow::<Slow>(&format!("file://{}/a.tar", dir.path().display()), &dir.path().join("cache"), Duration::ZERO);
        let app = axum::Router::new()
            .route("/health/live", get(|| async { "ok" }))
            .route("/health/ready", get(|Extension(data): Extension<Arc<Slow>>| async move { data.0.display().to_string() }))
            .layer(axum::middleware::from_fn_with_state(live, crate::count::<Slow>));
        let ask = async |path: &str| app.clone().oneshot(axum::extract::Request::get(path).body(axum::body::Body::empty()).unwrap()).await.unwrap().status().as_u16();
        assert_eq!((ask("/health/live").await, ask("/health/ready").await), (200, 503));
        std::fs::write(dir.path().join("go"), "").unwrap();
        let start = Instant::now();
        while ask("/health/ready").await != 200 {
            assert!(start.elapsed() < Duration::from_secs(10));
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    #[test]
    fn the_results_keep_their_order_and_a_failure_starts_again() {
        let items: Vec<u64> = (0..50).collect();
        let double = parallel(&items, |i| {
            std::thread::sleep(Duration::from_millis(50 - i));
            i * 2
        });
        assert_eq!(double, items.iter().map(|i| i * 2).collect::<Vec<_>>());
        let calls = AtomicUsize::new(0);
        let step = |kind| retry(|| if calls.fetch_add(1, Relaxed) == 0 { Err(std::io::Error::from(kind)) } else { Ok(1) });
        assert!(step(std::io::ErrorKind::NotFound).is_err());
        calls.store(0, Relaxed);
        assert_eq!(step(std::io::ErrorKind::TimedOut).unwrap(), 1);
    }

    #[test]
    fn the_areas_of_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let artifacts: Vec<_> = ["a", "b"]
            .map(|n| {
                storage::pack(&dir.path().join(n), n, vec![(n.into(), storage::Content::Bytes(vec![1]))]).unwrap();
                Arc::new(Artifact::open(&format!("file://{}/{n}", dir.path().display()), &dir.path().join("cache")).unwrap())
            })
            .into();
        let mut first = Areas::open(&artifacts);
        assert!(!first.saved);
        let none = placeholder::Placeholder::build(&[] as &[&Path], &[]).unwrap();
        first.all = Some(none);
        let file = first.file.clone().unwrap();
        first.finish().unwrap();
        assert!(Areas::open(&artifacts).saved);
        // A damaged file, and other regions.
        std::fs::write(&file, [255; 9]).unwrap();
        assert!(!Areas::open(&artifacts).saved);
        assert!(!Areas::open(&[artifacts[1].clone(), artifacts[0].clone()]).saved);
    }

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
