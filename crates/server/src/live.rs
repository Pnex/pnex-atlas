//! The Data in service, from an Artifact, and its Swap (`docs/architecture/storage.md` §3.3).

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, Once, RwLock};
use std::time::{Duration, Instant};

use storage::{Archive, Artifact};
use tower_http::services::{ServeDir, ServeFile};

use crate::{Data, areas};

/// The official libpostal model (`docs/architecture/licensing.md` D94).
const LIBPOSTAL: [Archive; 2] = [
    Archive {
        url: "https://github.com/openvenues/libpostal/releases/download/v1.0.0/libpostal_data.tar.gz",
        size: 10_190_140,
        sha256: "d2ec50587bf3a7e46e18e5dcde32419134266f90774e3956f2c2f90d818ff9a1",
    },
    Archive {
        url: "https://github.com/openvenues/libpostal/releases/download/v1.0.0/parser.tar.gz",
        size: 752_483_239,
        sha256: "7194e9b0095f71aecb861269f675e50703e73e352a0b9d41c60f8d8ef5a03624",
    },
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
            while let Err(e) =
                model(&artifacts).map_err(|e| e.to_string()).and_then(|dir| postal::setup(dir.to_str().ok_or("the path of the cache is not UTF-8")?))
            {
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
    parallel_on(16, items, f)
}

/// `parallel` with this number of threads.
pub(crate) fn parallel_on<T: Sync, R: Send>(threads: usize, items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    if items.len() < 2 {
        return items.iter().map(f).collect();
    }
    let (next, results) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
    let deadline = storage::deadline();
    std::thread::scope(|s| {
        let number = items.len().min(threads);
        let mut threads = Vec::with_capacity(number);
        for _ in 0..number {
            threads.push(s.spawn(|| {
                storage::set_deadline(deadline);
                while let Some((i, item)) = Some(next.fetch_add(1, Relaxed)).and_then(|i| Some((i, items.get(i)?))) {
                    let r = f(item);
                    results.lock().expect("results lock").push((i, r));
                }
            }));
        }
        // `scope` replaces the panic of a thread, and `execute` must know a read that failed.
        for panic in threads.into_iter().map(|t| t.join()).collect::<Vec<_>>().into_iter().filter_map(Result::err) {
            std::panic::resume_unwind(panic);
        }
    });
    let mut results = results.into_inner().expect("results lock");
    results.sort_by_key(|(i, _)| *i);
    results.into_iter().map(|(_, r)| r).collect()
}

/// A start does thousands of reads: one that fails must not stop the server. An absent file fails immediately.
fn retry<R, E: Into<Failure>>(step: impl Fn() -> Result<R, E>) -> Result<R, Failure> {
    let step = || match std::panic::catch_unwind(std::panic::AssertUnwindSafe(&step)) {
        Ok(result) => result.map_err(Into::into),
        Err(panic) if panic.is::<storage::touch::ReadFailed>() => Err("a read of the Index failed".into()),
        Err(panic) => std::panic::resume_unwind(panic),
    };
    for wait in [1, 5, 15] {
        // The failure of the last try refuses each read of this thread.
        storage::take_failure();
        match step() {
            Err(e) if e.downcast_ref::<std::io::Error>().is_none_or(|e| e.kind() != std::io::ErrorKind::NotFound) => {
                eprintln!("next try in {wait} s: {e}");
                std::thread::sleep(Duration::from_secs(wait));
            }
            result => return result,
        }
    }
    storage::take_failure();
    step()
}

/// The data that a Service serves from its Artifact.
pub trait Service: Send + Sync + Sized + 'static {
    const NAME: &str;
    /// The start of the name of an entry that only the Artifacts of this Service have.
    const ENTRIES: &[&str];

    /// It keeps an Artifact if it reads the local folder later: the Artifact holds the lock of this folder.
    fn load(artifacts: &[Arc<Artifact>]) -> Result<Self, Failure>;
    /// The first load. It can put a part of the data in service before the end. It gives the positions of the Artifacts whose data
    /// has an error: the others are in service.
    fn start(artifacts: &[Arc<Artifact>], live: &Live<Self>) -> Result<Vec<usize>, Failure> {
        live.swap(retry(|| Self::load(artifacts))?);
        Ok(Vec::new())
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

    /// Before the first load.
    pub(crate) fn empty() -> Self {
        Live(Arc::new(RwLock::new(None)))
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

/// The entry that only a Group has (D110).
pub const GROUP: &str = "group.json";

/// The regions of a Group. The documents of a region follow those of the region before it in the two Partitions.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Group {
    pub regions: Vec<Member>,
    /// The number of documents of each source and layer.
    pub counts: Vec<(String, String, u64)>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Member {
    pub name: String,
    pub week: String,
    /// The hash of the Artifact of the region.
    pub sha256: String,
    /// The number of the first document in each Partition, in the order of `INDEXES`.
    pub first: [u32; 2],
}

/// The areas of all the regions in one file (D110), and the hashes of the Artifacts of these regions.
pub const READY: &str = "areas/areas.sqlite3";
pub const READY_FOR: &str = "areas/regions.json";

/// The longest time between two loads of an Artifact that fails.
const MAX_WAIT: Duration = Duration::from_secs(3600);

impl Service for Data {
    const NAME: &str = "Geocoder";
    const ENTRIES: &[&str] = &["admin/areas.bin", GROUP, READY];

    fn week(&self) -> Option<&str> {
        self.artifact.as_deref()
    }

    fn load(artifacts: &[Arc<Artifact>]) -> Result<Data, Failure> {
        let mut last = None;
        // In a Swap, the old Artifact is better than no region.
        if !regions(artifacts, |data| last = Some(data))?.is_empty() {
            return Err("the data of a region has an error".into());
        }
        last.ok_or_else(|| "no Artifact".into())
    }

    fn start(artifacts: &[Arc<Artifact>], live: &Live<Data>) -> Result<Vec<usize>, Failure> {
        regions(artifacts, |data| {
            eprintln!("{} of {} regions are in service", data.regions.0, data.regions.1);
            live.swap(data);
        })
    }
}

/// D106: gives the Data of the regions that are here, each time that their number doubles, and at the end. The last Data has
/// all the regions. The result is the positions of the Artifacts whose data has an error (D140).
fn regions(artifacts: &[Arc<Artifact>], mut give: impl FnMut(Data)) -> Result<Vec<usize>, Failure> {
    load_model(artifacts);
    let (ready, numbered): (Vec<_>, Vec<_>) = artifacts.iter().cloned().enumerate().partition(|(_, a)| a.manifest.entries.contains_key(READY));
    let ready: Vec<_> = ready.into_iter().map(|a| a.1).collect();
    let (positions, artifacts): (Vec<usize>, Vec<_>) = numbered.into_iter().unzip();
    let groups = parallel(&artifacts, |a| retry(|| group(a))).into_iter().collect::<Result<Vec<_>, _>>()?;
    let sizes: Vec<usize> = groups.iter().map(|g| g.as_ref().map_or(1, |g| g.regions.len())).collect();
    let file = areas_file(&artifacts)?;
    // An earlier start wrote the areas, or the Build.
    let mut areas = if areas::done(&file).exists() { areas::Areas::open(&file).ok() } else { None };
    if areas.is_none() && !ready.is_empty() {
        areas = ready_areas(&ready, &artifacts, &groups)?;
    }
    let saved = areas.is_some();
    let mut writer = areas::Writer::new(&file);
    let (send, loaded) = std::sync::mpsc::channel();
    let numbers: Vec<usize> = (0..artifacts.len()).collect();
    std::thread::scope(|s| {
        let (artifacts, groups, ready_files) = (&artifacts, &groups, &ready);
        s.spawn(move || {
            parallel(&numbers, |i| {
                // tantivy can panic on incorrect data.
                let load = || retry(|| region(&artifacts[*i], groups[*i].as_ref(), saved));
                _ = send.send((*i, std::panic::catch_unwind(std::panic::AssertUnwindSafe(load)).unwrap_or_else(|_| Err("a panic".into()))));
            })
        });
        let mut regions: Vec<Option<Region>> = artifacts.iter().map(|_| None).collect();
        let (mut ready, mut next, mut bad) = (0, if saved { artifacts.len() } else { 1 }, Vec::new());
        while let Ok((i, region)) = loaded.recv() {
            match region {
                Ok(region) => {
                    region.files.iter().try_for_each(|files| writer.add(files))?;
                    regions[i] = Some(region);
                }
                Err(e) => {
                    eprintln!("the data of the Artifact {} has an error: {e}", artifacts[i].manifest.sha256);
                    bad.push(i);
                }
            }
            ready += 1;
            if ready < next && ready < artifacts.len() || bad.len() == ready {
                continue;
            }
            let areas = match &areas {
                Some(areas) => areas.clone(),
                None => areas.insert(areas::Areas::open(&file)?).clone(),
            };
            let total = sizes.iter().enumerate().filter(|(i, _)| !bad.contains(i)).map(|(_, n)| n).sum();
            let data = merge(regions.iter().flatten(), total, areas);
            if ready == artifacts.len() && storage::is_limited() {
                let all: Vec<_> = ready_files.iter().chain(artifacts).cloned().collect();
                if let Err(e) = storage::copy_shared(&all, SHARED_TIME) {
                    eprintln!("the shared files are not all on the disk: {e}");
                }
                data.first_searches();
            }
            give(data);
            next = ready * 2;
        }
        if bad.len() == artifacts.len() {
            return Err("the data of all the regions has an error".into());
        }
        // With a region that failed, the file is not complete: the next load writes it again.
        if !saved && bad.is_empty() {
            writer.finish()?;
            // The one file has all the data of these files.
            for f in regions.iter().flatten().flat_map(|r| &r.files) {
                for f in [&f.tokens, &f.areas] {
                    _ = std::fs::remove_dir_all(f.parent().expect("parent of a file"));
                }
            }
        }
        Ok(bad.into_iter().map(|i| positions[i]).collect())
    })
}

/// D131: the longest copy of the shared files before the ready state. The searches copy the rest.
const SHARED_TIME: Duration = Duration::from_secs(240);

/// The data of one Artifact.
struct Region {
    partitions: Vec<(index::tantivy::IndexReader, index::tantivy::schema::Schema)>,
    counts: BTreeMap<(String, String), u64>,
    rescues: Vec<Arc<rescue::Rescue>>,
    /// The files for `areas::Writer`, if the areas are not in one file.
    files: Vec<areas::Files>,
    regions: usize,
    weeks: BTreeSet<String>,
    credits: String,
}

fn group(artifact: &Artifact) -> Result<Option<Group>, Failure> {
    if !artifact.manifest.entries.contains_key(GROUP) {
        return Ok(None);
    }
    Ok(Some(serde_json::from_slice(&artifact.bytes(GROUP)?)?))
}

/// The file of the areas that the Build made, if it is for the same regions.
fn ready_areas(ready: &[Arc<Artifact>], artifacts: &[Arc<Artifact>], groups: &[Option<Group>]) -> Result<Option<areas::Areas>, Failure> {
    let own = |(a, g): (&Arc<Artifact>, &Option<Group>)| {
        g.as_ref().map_or_else(|| vec![a.manifest.sha256.clone()], |g| g.regions.iter().map(|r| r.sha256.clone()).collect())
    };
    let wanted: BTreeSet<String> = artifacts.iter().zip(groups).flat_map(own).collect();
    for a in ready {
        let has: BTreeSet<String> = serde_json::from_slice(&retry(|| a.bytes(READY_FOR))?)?;
        // D140: with an absent region, the file also has the areas of this region. A new file can have 8 GB.
        if has == wanted || absent(Data::NAME) > 0 && has.is_superset(&wanted) {
            if let Some(file) = retry(|| a.by_parts(READY))? {
                return Ok(Some(retry(|| areas::Areas::remote(file.clone()))?));
            }
            let dir = retry(|| a.folder("areas"))?;
            return Ok(Some(areas::Areas::open(&dir.join("areas.sqlite3"))?));
        }
    }
    eprintln!("the file of the areas is for other regions: the server makes a new one");
    Ok(None)
}

/// The files of the areas in the entries `<folder>…`.
pub fn area_files(artifact: &Artifact, folder: &str) -> std::io::Result<areas::Files> {
    let of = |name: &str| artifact.folder(&format!("{folder}{name}"));
    let (admin, placeholder) = (of("admin")?, of("placeholder")?);
    Ok(areas::Files {
        tokens: placeholder.join("tokens.sqlite3"),
        docs: placeholder.join("docs.bin"),
        areas: admin.join("areas.bin"),
        names: admin.join("names.bin"),
        osm: of("osm")?.join("area-names.bin"),
    })
}

/// The smallest memory for the filters of the Rescue Indexes: 1 GB.
const KEEP_FILTERS: u64 = 1_000_000_000;

/// `saved`: the file of the areas already has this region.
fn region(artifact: &Artifact, group: Option<&Group>, saved: bool) -> Result<Region, Failure> {
    let partitions = INDEXES.iter().map(|i| crate::reader(&artifact.index(i)?)).collect::<Result<Vec<_>, _>>()?;
    let searchers: Vec<_> = partitions.iter().map(|(r, s)| (r.searcher(), s.clone())).collect();
    let members = group.map_or(&[][..], |g| &g.regions);
    let files = match group {
        _ if saved => Vec::new(),
        None => vec![area_files(artifact, "")?],
        Some(_) => members.iter().map(|r| area_files(artifact, &format!("regions/{}/", r.name))).collect::<Result<_, _>>()?,
    };
    let rescue = |(i, r): (usize, &&str)| -> Result<_, Failure> {
        let dir = artifact.folder(r)?;
        let parts: Vec<_> = members.iter().map(|m| (dir.join(&m.name), m.first[i])).filter(|p| p.0.exists()).collect();
        let parts: Vec<(&Path, u32)> = if group.is_some() { parts.iter().map(|p| (p.0.as_path(), p.1)).collect() } else { vec![(&dir, 0)] };
        let rescue = rescue::Rescue::open(&parts)?;
        if storage::memory() >= KEEP_FILTERS {
            rescue.keep_filters();
        }
        Ok(Arc::new(rescue))
    };
    Ok(Region {
        counts: match group {
            Some(g) => g.counts.iter().map(|(s, l, n)| ((s.clone(), l.clone()), *n)).collect(),
            None => crate::targets::TypeMapping::count(&searchers)?,
        },
        partitions,
        rescues: RESCUES.iter().enumerate().map(rescue).collect::<Result<_, _>>()?,
        files,
        regions: group.map_or(1, |g| g.regions.len()),
        weeks: group.map_or_else(|| BTreeSet::from([artifact.manifest.week.clone()]), |g| g.regions.iter().map(|r| r.week.clone()).collect()),
        credits: String::from_utf8(artifact.bytes("ATTRIBUTION.md")?)?,
    })
}

/// The file of the areas of these Artifacts, in the folder of the first one. If it is not complete, this deletes it.
fn areas_file(artifacts: &[Arc<Artifact>]) -> Result<std::path::PathBuf, Failure> {
    let first = artifacts.first().ok_or("no Artifact")?;
    let mut hash = std::hash::DefaultHasher::new();
    // The version of the tables: with another number, the server makes the file again.
    3u8.hash(&mut hash);
    artifacts.iter().for_each(|a| a.manifest.sha256.hash(&mut hash));
    let dir = first.cache().join(&first.manifest.sha256).join("areas");
    let file = dir.join(format!("{:016x}", hash.finish()));
    if !areas::done(&file).exists() {
        // Also the files of other regions. The Data in service has its connections open.
        _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
    }
    Ok(file)
}

/// Each Attribution file starts with the same text: only its new lines are added.
/// The Groups made before 0.2.27 have empty lines in their lists: they are removed here.
pub fn add_credits(all: &mut String, more: &str) {
    let first = all.is_empty();
    for line in more.lines() {
        let last = all.lines().last().unwrap_or_default();
        let known = if line.is_empty() { !first || last.is_empty() || last.starts_with("- ") } else { all.lines().any(|l| l == line) };
        if known {
            continue;
        }
        if line.starts_with('#') && !last.is_empty() {
            all.push('\n');
        }
        *all += line;
        all.push('\n');
    }
}

/// The data of several regions, as if one Artifact had them.
fn merge<'a>(regions: impl Iterator<Item = &'a Region>, total: usize, areas: areas::Areas) -> Data {
    let (mut partitions, mut rescues, mut weeks, mut credits, mut counts) = (Vec::new(), Vec::new(), BTreeSet::new(), String::new(), BTreeMap::new());
    let mut ready = 0;
    for region in regions {
        ready += region.regions;
        partitions.extend(region.partitions.iter().cloned());
        rescues.extend(region.rescues.iter().cloned());
        for (k, n) in &region.counts {
            *counts.entry(k.clone()).or_insert(0) += n;
        }
        weeks.extend(region.weeks.iter().cloned());
        add_credits(&mut credits, &region.credits);
    }
    let mut data = Data::open(partitions, crate::targets::TypeMapping::from_counts(&counts), areas);
    data.rescue = rescues;
    data.credits = credits;
    data.regions = (ready, total);
    data.artifact = Some(weeks.into_iter().collect::<Vec<_>>().join(","));
    data
}

/// The files of the Dashboard. Its routes are client-side: an unknown path gets `index.html`, but not an unknown file of `assets`.
/// During an update, the old server does not have the files of the new page. A browser or a CDN must not keep its answer.
fn dashboard(ui: &Path) -> axum::Router {
    use axum::http::{HeaderValue, StatusCode, header};
    let pages = ServeDir::new(ui).fallback(ServeFile::new(ui.join("index.html")));
    axum::Router::new().nest_service("/ui/assets", ServeDir::new(ui.join("assets"))).nest_service("/ui", pages).layer(axum::middleware::map_response(
        |mut res: axum::response::Response| async {
            let html = res.headers().get(header::CONTENT_TYPE).is_some_and(|t| t.as_bytes().starts_with(b"text/html"));
            if res.status() == StatusCode::NOT_FOUND {
                res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            } else if html {
                res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            }
            res
        },
    ))
}

/// Serves `app` at `PNEX_ATLAS_ADDR` (default 127.0.0.1:4001). `PNEX_ATLAS_UI_DIR` (the `public` folder of `dx build` in `crates/ui`)
/// adds the Dashboard at `/ui`. An empty value turns it off.
pub async fn serve(mut app: axum::Router) -> std::io::Result<()> {
    let addr = std::env::var("PNEX_ATLAS_ADDR").unwrap_or("127.0.0.1:4001".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    eprintln!("listening on {addr}");
    if let Some(ui) = std::env::var("PNEX_ATLAS_UI_DIR").ok().filter(|ui| !ui.is_empty()) {
        app = app.merge(dashboard(Path::new(&ui)));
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
    pub transit: Option<String>,
}

/// The routes of the Services that are on (D92). Each one has its Artifact and its Swap. See `follow`.
pub fn open(urls: &Locations, cache: &Path, poll: Duration) -> Result<axum::Router, Failure> {
    let geocoder = urls.geocoder.as_deref().map(|url| follow::<crate::Data>(url, cache, poll));
    let basemap = urls.basemap.as_deref().map(|url| follow::<crate::basemap::Basemap>(url, &cache.join("basemap"), poll));
    #[cfg(not(feature = "routing"))]
    let for_context = (geocoder.clone(),);
    // `delete_old` deletes the other Artifacts of its folder, so each Service has its own.
    #[cfg(feature = "routing")]
    let (geocoder, router, transit, for_context) = {
        let router = urls.router.as_deref().map(|url| follow::<crate::routing::Routing>(url, &cache.join("routing"), poll));
        // Some routes need the two Services: each one gives its data to the other.
        let (for_router, for_geocoder) = (axum::Extension(geocoder.clone()), axum::Extension(router.clone()));
        let for_context = (geocoder.clone(), router.clone());
        let transit = urls.transit.as_deref().map(|url| follow(url, &cache.join("transit"), poll));
        let for_heights = axum::Extension(basemap.clone());
        let for_multimodal = axum::Extension(transit.clone());
        let transit = transit.map(|t| crate::motis::router(t).layer(for_geocoder.clone()));
        (
            geocoder.map(|g| crate::router(g).layer(for_geocoder)),
            router.map(|r| crate::routing::router(r).layer(for_router).layer(for_multimodal).layer(for_heights)),
            transit,
            for_context,
        )
    };
    #[cfg(not(feature = "routing"))]
    let (geocoder, router, transit) = match urls.router.as_ref().or(urls.transit.as_ref()) {
        Some(url) => return Err(format!("{url}: this binary does not have the cargo feature `routing`").into()),
        None => (geocoder.map(crate::router), None, None),
    };
    let height = basemap.clone().map(crate::height::router);
    let context = crate::context::router(crate::context::Services {
        geocoder: for_context.0,
        #[cfg(feature = "routing")]
        router: for_context.1,
        basemap: basemap.clone(),
    });
    let app = root(geocoder, router, basemap.map(crate::basemap::router), transit)
        .ok_or("no Artifact")?
        .route(crate::context::ROUTE, axum::routing::any_service(context));
    // A route of Valhalla with the data of the Basemap. It comes before the `/valhalla` of the Router, if the two are on.
    Ok(match height {
        Some(height) => app.route(crate::height::ROUTE, axum::routing::any_service(height)),
        None => app,
    })
}

/// D92: each Service under the prefixes of its products, never at the root. The root has only the routes of the whole
/// server: `/health/live`, `/health/ready` for all the Services, and `/metrics`.
pub(crate) fn root(
    geocoder: Option<axum::Router>,
    router: Option<axum::Router>,
    basemap: Option<axum::Router>,
    transit: Option<axum::Router>,
) -> Option<axum::Router> {
    use axum::routing::{any_service, get};
    let services: Vec<(&'static str, axum::Router)> = [("geocoder", &geocoder), ("router", &router), ("basemap", &basemap), ("transit", &transit)]
        .into_iter()
        .filter_map(|(n, r)| Some((n, r.clone()?)))
        .collect();
    // The counters of the requests are for the whole process. The Geocoder adds its Index.
    let metrics = services.first()?.1.clone();
    let mut app = axum::Router::new();
    // `route_service` refuses a `Router`. A route keeps its path: these products have no prefix of their own in Atlas.
    if let Some(g) = geocoder {
        app = app.nest_service("/pelias", g.clone());
        for p in ["/nominatim/{*rest}", "/photon/{*rest}", "/addok/{*rest}"] {
            app = app.route(p, any_service(g.clone()));
        }
    }
    if let Some(r) = router {
        app = app.nest_service("/valhalla", r.clone());
        for p in ["/vroom", "/vroom/{*rest}", "/ors/{*rest}", "/graphhopper/{*rest}"] {
            app = app.route(p, any_service(r.clone()));
        }
    }
    if let Some(b) = basemap {
        app = app.nest_service("/basemap", b);
    }
    if let Some(t) = transit {
        app = app.nest_service("/motis", t);
    }
    Some(
        app.route("/health/live", get(|| async { "ok" }))
            .route("/health/ready", get(move || ready(services.clone())))
            .route("/metrics", any_service(metrics))
            .fallback(|| async { (axum::http::StatusCode::NOT_FOUND, axum::Json(serde_json::json!({ "error": "not found: invalid path" }))) }),
    )
}

/// `200` when each Service is ready, else `503`. The body has the answer of each Service.
async fn ready(services: Vec<(&'static str, axum::Router)>) -> axum::response::Response {
    use axum::response::IntoResponse;
    use tower::ServiceExt;
    let mut all = serde_json::Map::new();
    let mut ok = true;
    for (name, service) in services {
        let request = axum::http::Request::get("/health/ready").body(axum::body::Body::empty()).expect("request");
        let Ok(res) = service.oneshot(request).await;
        ok &= res.status() == axum::http::StatusCode::OK;
        let body = axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap_or_default();
        all.insert(name.to_owned(), serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null));
    }
    let status = if ok { "ready" } else { "loading" };
    all.insert("status".to_owned(), serde_json::json!(status));
    let code = if ok { axum::http::StatusCode::OK } else { axum::http::StatusCode::SERVICE_UNAVAILABLE };
    (code, axum::Json(serde_json::Value::Object(all))).into_response()
}

/// The Artifact and the date of the last Channel of each location. A CDN can give a new Channel, then the old one again for a
/// minute (seen on GitHub): a Channel with a date before the one of `seen` changes nothing, and a read that failed too.
fn newest(seen: &mut [Option<(String, String)>], read: Vec<Option<(String, String)>>) {
    for (seen, read) in seen.iter_mut().zip(read) {
        if let Some(new) = &read
            && seen.as_ref().is_none_or(|seen| new.1.is_empty() || new.1 >= seen.1)
        {
            *seen = read;
        }
    }
}

/// D140: the number of the locations of each Service that have no Artifact in service.
pub(crate) static ABSENT: Mutex<BTreeMap<&str, usize>> = Mutex::new(BTreeMap::new());

pub(crate) fn absent(service: &str) -> usize {
    ABSENT.lock().unwrap_or_else(|e| e.into_inner()).get(service).copied().unwrap_or(0)
}

/// The URL and the Artifact of each location. `None`: this location failed, and the server has no older Artifact for it.
type Sources = Vec<Option<(String, Arc<Artifact>)>>;

fn urls(sources: &Sources) -> Vec<Option<&String>> {
    sources.iter().map(|s| s.as_ref().map(|s| &s.0)).collect()
}

fn artifacts(sources: &Sources) -> Vec<Arc<Artifact>> {
    sources.iter().flatten().map(|s| s.1.clone()).collect()
}

fn note_absent<T: Service>(sources: &Sources) {
    let n = sources.iter().filter(|s| s.is_none()).count();
    ABSENT.lock().unwrap_or_else(|e| e.into_inner()).insert(T::NAME, n);
}

/// Serves the Artifacts at `locations`: URLs with a space between them. Each one is an Artifact, or a Channel that gives an
/// Artifact. The server reads the Channels again at each `poll`, and it does a Swap when one gives another Artifact.
///
/// D106: this thread does the first load too, thus the port is open before the data. If the first load fails, the process stops.
fn follow<T: Service>(locations: &str, cache: &Path, poll: Duration) -> Live<T> {
    let live = Live::empty();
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
    let (start, priority) = (Instant::now(), storage::Priority::new());
    let open = |url: &String| -> Result<Arc<Artifact>, Failure> {
        let artifact = retry(|| Artifact::open(url, cache))?;
        if !artifact.manifest.entries.keys().any(|name| T::ENTRIES.iter().any(|e| name.starts_with(e))) {
            return Err(format!("it is not an Artifact of the {}", T::NAME).into());
        }
        Ok(Arc::new(artifact))
    };
    let mut seen = vec![None; locations.len()];
    // D140: a location that fails keeps its Artifact in service, and does not stop the others.
    let mut read = |current: &Sources| -> Sources {
        newest(&mut seen, parallel(locations, |l| retry(|| storage::resolve(l)).map_err(|e| eprintln!("read of the Channel {}: {e}", storage::shown(l))).ok()));
        let both: Vec<_> = seen.iter().zip(current).collect();
        parallel(&both, |(seen, current)| match seen {
            Some((url, _)) if current.as_ref().is_none_or(|c| c.0 != *url) => match open(url) {
                Ok(artifact) => Some((url.clone(), artifact)),
                Err(e) => {
                    eprintln!("{}: {e}", storage::shown(url));
                    (*current).clone()
                }
            },
            _ => (*current).clone(),
        })
    };
    let shown = |sources: &Sources| urls(sources).into_iter().flatten().map(|u| storage::shown(u)).collect::<Vec<_>>().join(" ");
    let mut current = read(&vec![None; locations.len()]);
    note_absent::<T>(&current);
    let missing = absent(T::NAME);
    // With no poll, an absent Artifact would stay absent.
    if missing == locations.len() || missing > 0 && poll.is_zero() {
        return Err(format!("{missing} of {} Artifacts are absent", locations.len()).into());
    }
    if missing > 0 {
        eprintln!("{missing} of {} Artifacts are absent: the {} serves the others, next try in {} s", locations.len(), T::NAME, poll.as_secs());
    }
    storage::delete_old(cache);
    storage::prepare(&artifacts(&current));
    let bad = T::start(&artifacts(&current), live)?;
    if !bad.is_empty() {
        // The next poll opens them again.
        let open: Vec<usize> = (0..current.len()).filter(|i| current[*i].is_some()).collect();
        for i in bad {
            current[open[i]] = None;
        }
        note_absent::<T>(&current);
        eprintln!("{} of {} Artifacts are not in service", absent(T::NAME), locations.len());
        if poll.is_zero() {
            return Err("the data of an Artifact has an error".into());
        }
    }
    drop(priority);
    eprintln!("the {} is ready after {:.1} s", T::NAME, start.elapsed().as_secs_f32());
    storage::warm(artifacts(&current));
    if poll.is_zero() || urls(&current).into_iter().eq(locations.iter().map(Some)) {
        return Ok(());
    }
    // The Artifacts whose load failed, with the time of the next one: each load can copy some GB.
    let mut failed: Option<(Vec<Option<String>>, Instant, Duration)> = None;
    loop {
        std::thread::sleep(poll);
        // The folders of the old Artifacts, when their last request is finished.
        storage::delete_old(cache);
        let next = read(&current);
        let wanted: Vec<Option<String>> = urls(&next).into_iter().map(|u| u.cloned()).collect();
        if urls(&next) == urls(&current) || failed.as_ref().is_some_and(|(urls, at, _)| *urls == wanted && Instant::now() < *at) {
            continue;
        }
        // The new Data opens the Artifacts that do not change a second time.
        if !artifacts(&current).iter().all(|a| INDEXES.iter().all(|i| a.is_copied(i))) {
            continue;
        }
        note_absent::<T>(&next);
        let load = || -> Result<T, Failure> {
            for (url, artifact) in next.iter().flatten() {
                // The old Artifact serves the requests: wait for the full copy, then the first requests are not slow.
                // With a limit of the Cache, there is no full copy.
                if !storage::is_limited() && !urls(&current).contains(&Some(url)) {
                    INDEXES.iter().try_for_each(|i| artifact.folder(i).map(drop))?;
                }
            }
            storage::prepare(&artifacts(&next));
            T::load(&artifacts(&next))
        };
        // A panic must not stop this thread: the server would stay on its Week.
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(load)).unwrap_or_else(|_| Err("a panic".into())) {
            Ok(data) => {
                live.swap(data);
                eprintln!("Swap from {} to {}", shown(&current), shown(&next));
                (current, failed) = (next, None);
                storage::warm(artifacts(&current));
            }
            Err(e) => {
                let wait = failed.filter(|f| f.0 == wanted).map_or(poll, |f| (f.2 * 2).min(MAX_WAIT.max(poll)));
                eprintln!("{} stays in service, the load of {} failed, next try in {} s: {e}", shown(&current), shown(&next), wait.as_secs());
                failed = Some((wanted, Instant::now() + wait, wait));
                note_absent::<T>(&current);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn each_service_only_under_its_prefixes() {
        use axum::routing::get;
        use tower::ServiceExt;
        let api = |name: &'static str| {
            axum::Router::new()
                .route("/health/ready", get(move || async move { axum::Json(serde_json::json!(name)) }))
                .fallback(move |uri: axum::http::Uri| async move { format!("{name} {}", uri.path()) })
        };
        let ask = async |app: &axum::Router, path: &str| {
            let res = app.clone().oneshot(axum::http::Request::get(path).body(axum::body::Body::empty()).unwrap()).await.unwrap();
            let status = res.status().as_u16();
            (status, String::from_utf8(axum::body::to_bytes(res.into_body(), 1000).await.unwrap().to_vec()).unwrap())
        };
        let all = root(Some(api("pelias")), Some(api("valhalla")), Some(api("basemap")), Some(api("motis"))).unwrap();
        for (path, expected) in [
            ("/pelias/v1/search", "pelias /v1/search"),
            ("/nominatim/search", "pelias /nominatim/search"),
            ("/photon/api", "pelias /photon/api"),
            ("/addok/search", "pelias /addok/search"),
            ("/valhalla/route", "valhalla /route"),
            ("/vroom", "valhalla /vroom"),
            ("/vroom/health", "valhalla /vroom/health"),
            ("/ors/v2/directions/driving-car", "valhalla /ors/v2/directions/driving-car"),
            ("/graphhopper/route", "valhalla /graphhopper/route"),
            ("/basemap/tiles.json", "basemap /tiles.json"),
            ("/motis/api/v6/plan", "motis /api/v6/plan"),
            ("/metrics", "pelias /metrics"),
            ("/health/live", "ok"),
        ] {
            assert_eq!(ask(&all, path).await, (200, expected.to_owned()), "{path}");
        }
        for path in ["/v1/search", "/route", "/status", "/placeholder/parser/search", "/"] {
            assert_eq!(ask(&all, path).await.0, 404, "{path}");
        }
        let (code, body) = ask(&all, "/health/ready").await;
        assert_eq!(code, 200);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({ "geocoder": "pelias", "router": "valhalla", "basemap": "basemap", "transit": "motis", "status": "ready" })
        );
        assert_eq!(ask(&root(None, Some(api("valhalla")), None, None).unwrap(), "/metrics").await.1, "valhalla /metrics");
        assert!(root(None, None, None, None).is_none());
    }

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

    /// The names of its Artifacts.
    struct Names(String);

    impl Service for Names {
        const NAME: &str = "Names";
        const ENTRIES: &[&str] = &["name"];

        fn start(artifacts: &[Arc<Artifact>], live: &Live<Names>) -> Result<Vec<usize>, Failure> {
            let (bad, good): (Vec<_>, Vec<_>) = (0..artifacts.len()).partition(|i| artifacts[*i].manifest.week.starts_with("bad"));
            live.swap(Names::load(&good.iter().map(|i| artifacts[*i].clone()).collect::<Vec<_>>())?);
            Ok(bad)
        }

        fn load(artifacts: &[Arc<Artifact>]) -> Result<Names, Failure> {
            if artifacts.iter().any(|a| a.manifest.week.starts_with("bad")) {
                return Err("bad".into());
            }
            Ok(Names(artifacts.iter().map(|a| a.manifest.week.as_str()).collect::<Vec<_>>().join(" ")))
        }

        fn week(&self) -> Option<&str> {
            Some(&self.0)
        }
    }

    #[test]
    fn the_credits_of_several_regions_have_no_empty_lines_between_them() {
        let mut all = String::new();
        for more in ["# A\n\n- osm\n\n\n- fr\n", "# A\n\n- osm\n", "# A\n\n- osm\n\n## OA\n- ca\n", "# A\n\n- osm\n", "# A\n\n- osm\n\n## OA\n- mx\n"] {
            super::add_credits(&mut all, more);
        }
        assert_eq!(all, "# A\n\n- osm\n- fr\n\n## OA\n- ca\n- mx\n");
    }

    /// D140: before, one absent Channel stopped the server, or the updates of all the others.
    #[test]
    fn an_absent_channel_does_not_stop_the_others() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("channels")).unwrap();
        let publish = |region: &str, week: &str| {
            storage::pack(&dir.path().join(week), week, vec![("name".into(), storage::Content::Bytes(week.into()))]).unwrap();
            let new = dir.path().join("new");
            std::fs::write(&new, format!(r#"{{"artifact":"{week}"}}"#)).unwrap();
            std::fs::rename(new, dir.path().join(format!("channels/{region}.json"))).unwrap();
        };
        let at = |region: &str| format!("file://{}/channels/{region}.json", dir.path().display());
        publish("a", "a1");
        // `b` is absent, and the data of `c` has an error.
        publish("c", "bad");
        let live = follow::<Names>(&format!("{} {} {}", at("b"), at("c"), at("a")), &dir.path().join("cache"), Duration::from_millis(20));
        let wait = |names: &str| {
            let start = Instant::now();
            while live.get().is_none_or(|n| n.0 != names) || absent("Names") != 3 - names.split(' ').count() {
                assert!(start.elapsed() < Duration::from_secs(10), "{names}: {:?}", live.get().map(|n| n.0.clone()));
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait("a1");
        publish("c", "c1");
        wait("c1 a1");
        publish("a", "a2");
        wait("c1 a2");
        publish("b", "b1");
        wait("b1 c1 a2");
        std::fs::remove_file(dir.path().join("channels/b.json")).unwrap();
        publish("a", "a3");
        wait("b1 c1 a3");
    }

    /// An old server that gives its page for a new script makes the Dashboard white for hours.
    #[tokio::test]
    async fn the_dashboard_has_no_page_for_an_unknown_script() {
        use tower::ServiceExt;
        let dir = std::env::temp_dir().join(format!("atlas-ui-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        std::fs::write(dir.join("index.html"), "<html>").unwrap();
        std::fs::write(dir.join("assets/a.js"), "1").unwrap();
        let mut got = Vec::new();
        for path in ["/ui", "/ui/map", "/ui/assets/a.js", "/ui/assets/b.js"] {
            let req = axum::http::Request::get(path).body(axum::body::Body::empty()).unwrap();
            let res = super::dashboard(&dir).oneshot(req).await.unwrap();
            got.push((res.status().as_u16(), res.headers().get("cache-control").map(|v| v.to_str().unwrap().to_owned())));
        }
        std::fs::remove_dir_all(&dir).unwrap();
        let keep = |v: &str| Some(v.to_owned());
        assert_eq!(got, [(200, keep("no-cache")), (200, keep("no-cache")), (200, None), (404, keep("no-store"))]);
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
        let ask =
            async |path: &str| app.clone().oneshot(axum::extract::Request::get(path).body(axum::body::Body::empty()).unwrap()).await.unwrap().status().as_u16();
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
        // A stop before the end leaves a file with no `.done`: the next start deletes it.
        let file = areas_file(&artifacts).unwrap();
        std::fs::write(&file, "partial").unwrap();
        assert_eq!(areas_file(&artifacts).unwrap(), file);
        assert!(!file.exists());
        std::fs::write(&file, "complete").unwrap();
        std::fs::write(areas::done(&file), "").unwrap();
        assert!(areas_file(&artifacts).unwrap() == file && file.exists());
        // Other regions have another file.
        assert_ne!(areas_file(&[artifacts[1].clone(), artifacts[0].clone()]).unwrap(), file);
    }

    #[test]
    fn an_old_channel_changes_nothing() {
        let c = |url: &str, date: &str| Some((url.to_owned(), date.to_owned()));
        let mut seen = vec![c("a1", "2026-12-21T13:00:00Z"), c("b1", ""), None];
        let mut read = |a, b, d| {
            super::newest(&mut seen, vec![a, b, d]);
            seen.iter().flatten().map(|s| s.0.clone()).collect::<Vec<_>>().join(" ")
        };
        assert_eq!(read(c("a2", "2026-12-21T14:00:00Z"), c("b2", ""), None), "a2 b2");
        assert_eq!(read(c("a1", "2026-12-21T13:00:00Z"), c("b1", ""), c("d1", "")), "a2 b1 d1");
        // A rollback has a new date. A read that failed changes nothing.
        assert_eq!(read(c("a1", "2026-12-21T15:00:00Z"), None, None), "a1 b1 d1");
    }
}
