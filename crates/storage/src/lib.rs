//! Writes the Artifact (`pack`), and reads it from the Object store (`docs/architecture/storage.md`, D11).
//!
//! Each Index file has a local sparse file with the same size. A read copies the missing Blocks from the Object store into
//! this file, then gives the `mmap` of the file. Thus tantivy gets its large arrays in one piece, with no copy. A thread
//! copies the rest of the files in the background.

mod archive;
mod bucket;
mod dirty;
mod lazy;
mod limit;
mod pack;
mod packed;
pub mod pmtiles;
mod redirect;

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io;
use std::ops::Range;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{
    AtomicBool, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};
use std::sync::{Arc, Condvar, LazyLock, Mutex, Weak};
use std::time::Duration;

use base64::Engine as _;
use futures_util::StreamExt as _;
use object_store::{ObjectStore, ObjectStoreExt, path::Path as Key};
use sha2::{Digest, Sha256};
use tantivy::directory::error::{DeleteError, LockError, OpenReadError, OpenWriteError};
use tantivy::directory::{Directory, DirectoryLock, FileHandle, Lock, MmapDirectory, OwnedBytes, WatchCallback, WatchHandle, WritePtr};
use tantivy::{HasLen, Index};

use limit::Limit;

pub use archive::{Archive, unpack};
pub use bucket::Bucket;
pub use lazy::prepare;
pub use limit::{Cached, cache, is_limited, save};
pub use pack::{Content, pack};
pub use pmtiles::Pmtiles;
pub use touch;

/// Most reads of a search ask for some KB. With 1 MiB, a search of the world copied 10 times more bytes than it used.
const BLOCK: usize = 128 << 10;
/// The part of a long read that the disk gives before its use. More would push the useful pages out of a small memory.
const MOST_AHEAD: usize = 2 << 20;
/// The largest Range read, in Blocks. A longer read becomes some Range reads in parallel.
const READ: usize = 64;
/// `fill` saves its position after this number of bytes.
const SAVE: usize = 256 << 20;
/// The Blocks that all the Range reads copy at the same time: `parallel` of the largest reads, or 8 times more small reads (`SMALL`).
static READS: LazyLock<tokio::sync::Semaphore> = LazyLock::new(|| tokio::sync::Semaphore::new(parallel() * READ));
/// The same for the Tiles of the Router. The turns are in the order of arrival: with one list, the small reads of the searches
/// waited for the hundreds of MB of a first long route.
static TILE_READS: LazyLock<tokio::sync::Semaphore> = LazyLock::new(|| tokio::sync::Semaphore::new(parallel() * READ));

/// The largest reads at the same time. Their bytes stay in memory until the end of the write: at most 1/8 of the memory (D113).
fn parallel() -> usize {
    in_memory((READ * BLOCK) as u64).clamp(1, 16)
}

static MEMORY: LazyLock<u64> = LazyLock::new(memory);

/// The number of tasks of `size` bytes that fit in 1/8 of the memory.
pub fn in_memory(size: u64) -> usize {
    (*MEMORY / 8 / size) as usize
}

/// The requests that execute, and the memory that they can use (D116).
#[derive(Default)]
struct Working {
    count: u64,
    /// The memory of the process with no request.
    idle: u64,
}

static WORKING: Mutex<Working> = Mutex::new(Working { count: 0, idle: 0 });

/// The memory for one request. A search of the world uses about 10 MB.
const REQUEST: u64 = 12 << 20;

/// The memory for one request, until the drop.
pub struct Room(());

impl Room {
    /// `None`: the requests can use more than 2/3 of the memory. The rest is for the downloads, the stacks and the system. One
    /// request can always execute, else a server with little memory answers to nobody.
    pub fn take() -> Option<Room> {
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        // The page cache is not in this number: the system can free it.
        let used = status.lines().find_map(|l| l.strip_prefix("RssAnon:")?.trim().strip_suffix(" kB")?.parse::<u64>().ok()).unwrap_or(0) * 1024;
        let mut working = WORKING.lock().unwrap_or_else(|e| e.into_inner());
        // Not `then_some`: it drops the `Room` that it does not give, and the drop waits for this lock.
        working.enter(used, *MEMORY).then(|| Room(()))
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        WORKING.lock().unwrap_or_else(|e| e.into_inner()).count -= 1;
    }
}

impl Working {
    fn enter(&mut self, used: u64, memory: u64) -> bool {
        if self.count == 0 {
            self.idle = used;
        }
        // The last requests did not use their memory yet.
        let next = used.max(self.idle + self.count * REQUEST) + REQUEST;
        let enter = self.count == 0 || next <= memory / 3 * 2;
        self.count += u64::from(enter);
        enter
    }
}
/// The smallest number of `READS` that one Range read takes. It limits the connections to the Object store.
const SMALL: usize = 8;
/// The connections of one read that is larger than `READ`.
const PARTS: usize = 4;
/// The number of `Priority` that exist.
static PRIORITY: AtomicU64 = AtomicU64::new(0);

/// The background copies wait while one exists: they must not take the `READS` of a load that the users wait for.
pub struct Priority(());

impl Priority {
    #[expect(clippy::new_without_default, reason = "it is a guard, not a value")]
    pub fn new() -> Priority {
        PRIORITY.fetch_add(1, Relaxed);
        Priority(())
    }

    fn wait() {
        while PRIORITY.load(Relaxed) > 0 {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

impl Drop for Priority {
    fn drop(&mut self) {
        PRIORITY.fetch_sub(1, Relaxed);
    }
}

/// The Pinned parts (D13): each query reads them.
const PINNED: [&str; 3] = ["term", "fast", "fieldnorm"];

/// The Range reads come from blocking code, so they have their own runtime.
static RUNTIME: LazyLock<tokio::runtime::Runtime> =
    LazyLock::new(|| tokio::runtime::Builder::new_multi_thread().worker_threads(4).thread_name("geo-s3").enable_all().build().expect("tokio runtime"));

pub static RANGE_READS: AtomicU64 = AtomicU64::new(0);
pub static BYTES: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static FAILED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub use touch::{deadline, set_deadline};

/// True if a read on this thread failed since the last call. The query code drops the errors of tantivy, so the server
/// asks here if the response must be `503`.
pub fn take_failure() -> bool {
    FAILED.take()
}

/// For the thread of the request, when a read on one of its other threads failed.
pub fn set_failure() {
    FAILED.set(true);
}

/// The format of the Artifact that this code writes and reads.
const FORMAT: u32 = 1;
/// An Artifact with an entry in frames (D142): the versions before 0.2.26 do not read it.
const PACKED_FORMAT: u32 = 2;

/// The first entry of the Artifact (`distribution.md` §6.1).
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Manifest {
    pub format: u32,
    pub week: String,
    /// The hash of the tar without the Manifest entry.
    pub sha256: String,
    pub entries: BTreeMap<String, Entry>,
}

/// The position and the hash of the bytes of one entry in the tar.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Entry {
    pub offset: u64,
    pub size: u64,
    /// Empty in an Artifact from before D83: its bytes have no check.
    #[serde(default)]
    pub sha256: String,
    /// The number of bytes in the tar, if the entry is in frames. `size` and `sha256` are for the bytes before zstd.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stored: Option<u64>,
}

impl Entry {
    fn check(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        self.check_hash(name, Sha256::new_with_prefix(bytes))
    }

    fn check_hash(&self, name: &str, hash: Sha256) -> io::Result<()> {
        if self.sha256.is_empty() || self.sha256 == pack::hex(hash.finalize()) {
            return Ok(());
        }
        Err(io::Error::new(io::ErrorKind::InvalidData, format!("{name}: the bytes do not have the sha256 of the Manifest")))
    }
}

/// The Object store and the key of an `s3://`, `https://` or `file://` URL.
fn locate(url: &url::Url) -> io::Result<(Arc<dyn ObjectStore>, Key)> {
    connect(url, Duration::from_secs(30), Duration::from_secs(10))
}

/// The header `Authorization` for `https://<user>:<password>@host/…`.
fn basic(url: &url::Url) -> Option<http::HeaderValue> {
    if url.scheme() != "https" || (url.username().is_empty() && url.password().is_none()) {
        return None;
    }
    let decode = |text: &str| percent_encoding::percent_decode_str(text).collect::<Vec<u8>>();
    let pair = [decode(url.username()), decode(url.password().unwrap_or_default())].join(&b':');
    let mut value = http::HeaderValue::from_str(&format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(pair))).ok()?;
    value.set_sensitive(true);
    Some(value)
}

type Credentials = BTreeMap<String, String>;

/// D175: the credentials of this server or Bucket in the file `PNEX_ATLAS_CREDENTIALS`.
fn credentials(url: &url::Url) -> io::Result<Option<Credentials>> {
    let Some(path) = std::env::var_os("PNEX_ATLAS_CREDENTIALS").filter(|p| !p.is_empty()) else { return Ok(None) };
    let text = std::fs::read_to_string(&path).map_err(|e| io::Error::other(format!("PNEX_ATLAS_CREDENTIALS: {e}")))?;
    credentials_of(url, &text)
}

fn credentials_of(url: &url::Url, text: &str) -> io::Result<Option<Credentials>> {
    let error = |text: String| io::Error::other(format!("PNEX_ATLAS_CREDENTIALS: {text}"));
    // The text of the error of serde can contain a key.
    let all: BTreeMap<String, Credentials> =
        serde_json::from_str(text).map_err(|e| error(format!("the JSON is not correct at line {}, column {}", e.line(), e.column())))?;
    let mut own = None;
    for (place, values) in all {
        let known = url::Url::parse(&place).ok().filter(|p| ["s3", "https"].contains(&p.scheme()) && matches!(p.path(), "" | "/") && basic(p).is_none());
        let known = known.ok_or_else(|| error(format!("{} must be https://<host> or s3://<bucket>", shown(&place))))?;
        if (known.scheme(), known.host_str(), known.port()) == (url.scheme(), url.host_str(), url.port()) {
            own = Some(values);
        }
    }
    Ok(own)
}

fn headers(values: Credentials) -> io::Result<http::HeaderMap> {
    let header = |(name, value): (String, String)| {
        let mut value = http::HeaderValue::from_str(&value).ok()?;
        value.set_sensitive(true);
        Some((http::HeaderName::from_bytes(name.as_bytes()).ok()?, value))
    };
    values
        .into_iter()
        .map(|(n, v)| header((n.clone(), v)).ok_or_else(|| io::Error::other(format!("PNEX_ATLAS_CREDENTIALS: the header {n} is not correct"))))
        .collect()
}

/// The URL for a log or an error, with no password.
pub fn shown(location: &str) -> String {
    match url::Url::parse(location) {
        Ok(mut url) if url.password().is_some() || !url.username().is_empty() => {
            _ = url.set_username("***").and_then(|()| url.set_password(None));
            url.into()
        }
        _ => location.into(),
    }
}

/// The client of a server or of a Bucket, one for all its Artifacts: a new client costs a DNS request and a TLS connection.
fn connect(url: &url::Url, request: Duration, retries: Duration) -> io::Result<(Arc<dyn ObjectStore>, Key)> {
    type Clients = Mutex<HashMap<(String, Duration, Duration), Arc<dyn ObjectStore>>>;
    static CLIENTS: LazyLock<Clients> = LazyLock::new(Default::default);
    // The URL of the other stores can have the name of the Bucket in its path.
    if url.scheme() != "s3" && !matches!(object_store::ObjectStoreScheme::parse(url), Ok((object_store::ObjectStoreScheme::Http, _))) {
        return new_client(url, request, retries);
    }
    let id = (url[..url::Position::BeforePath].to_owned(), request, retries);
    let known = CLIENTS.lock().expect("clients lock").get(&id).cloned();
    if let Some(store) = known {
        return Ok((store, Key::from_url_path(url.path()).map_err(io::Error::other)?));
    }
    let (store, key) = new_client(url, request, retries)?;
    Ok((CLIENTS.lock().expect("clients lock").entry(id).or_insert(store).clone(), key))
}

/// `request` is the limit of one request, `retries` the time during which a request can start again.
fn new_client(url: &url::Url, request: Duration, retries: Duration) -> io::Result<(Arc<dyn ObjectStore>, Key)> {
    let own = credentials(url)?;
    if matches!(object_store::ObjectStoreScheme::parse(url), Ok((object_store::ObjectStoreScheme::Http, _))) {
        let mut headers = headers(own.unwrap_or_default())?;
        headers.extend(basic(url).map(|value| (http::header::AUTHORIZATION, value)));
        // Without them in the URL, the errors of the client do not show the password.
        let mut url = url.clone();
        _ = url.set_username("").and_then(|()| url.set_password(None));
        let connector = redirect::Connector(headers);
        let store = object_store::http::HttpBuilder::new().with_url(&url[..url::Position::BeforePath]).with_http_connector(connector).build()?;
        return Ok((Arc::new(store), Key::from_url_path(url.path()).map_err(io::Error::other)?));
    }
    if url.scheme() != "s3" {
        let (store, key) = object_store::parse_url(url)?;
        return Ok((store.into(), key));
    }
    let retry = object_store::RetryConfig { max_retries: 3, retry_timeout: retries, ..Default::default() };
    // The values of the file replace all the vars: a session token of another key gives an error that is not easy to understand.
    let var = |name: &str| own.as_ref().map_or_else(|| std::env::var(name).ok(), |own| own.get(name).cloned());
    let builder = match &own {
        None => object_store::aws::AmazonS3Builder::from_env(),
        Some(own) => own.iter().filter(|(name, _)| *name != "AWS_ALLOW_HTTP").try_fold(object_store::aws::AmazonS3Builder::new(), |b, (name, value)| {
            let key = name.to_lowercase().parse().map_err(|_| io::Error::other(format!("PNEX_ATLAS_CREDENTIALS: {name} is not an option of S3")))?;
            Ok::<_, io::Error>(b.with_config(key, value))
        })?,
    };
    let s3 = builder
        .with_url(url.as_str())
        .with_retry(retry)
        // `AWS_ALLOW_HTTP` is an option of the client too.
        .with_client_options(object_store::ClientOptions::new().with_timeout(request).with_allow_http(var("AWS_ALLOW_HTTP").is_some_and(|v| v == "true")))
        .with_skip_signature(var("AWS_ACCESS_KEY_ID").is_none());
    Ok((Arc::new(s3.build()?), Key::from_url_path(url.path()).map_err(io::Error::other)?))
}

/// The URL of the Artifact: `location` itself, or the Artifact that the Channel `<root>/channels/<name>.json` gives:
/// `{"artifact": "artifacts/geo-2026-W49.tar"}`, with the key from `<root>` (D46). The second text is the `date` of the Channel, or nothing.
pub fn resolve(location: &str) -> io::Result<(String, String)> {
    match read_channel(location)? {
        Some(bytes) => channel(location, &bytes),
        None => Ok((location.into(), String::new())),
    }
}

/// `resolve`, and the Cache keeps the Channel for `last_channel` (D192).
pub fn resolve_and_keep(location: &str, cache: &Path) -> io::Result<(String, String)> {
    let Some(bytes) = read_channel(location)? else { return Ok((location.into(), String::new())) };
    let result = channel(location, &bytes)?;
    keep(&kept_channel(location, cache), &bytes);
    Ok(result)
}

/// The Channel that the Cache kept from the last good read.
pub fn last_channel(location: &str, cache: &Path) -> Option<(String, String)> {
    channel(location, &std::fs::read(kept_channel(location, cache)).ok()?).ok()
}

fn kept_channel(location: &str, cache: &Path) -> PathBuf {
    cache.join("channels").join(pack::hex(Sha256::digest(shown(location)))).with_extension("json")
}

/// Writes a small file of the Cache in one step. After a failure, the next start needs the network, as without this file.
fn keep(path: &Path, bytes: &[u8]) {
    if std::fs::read(path).is_ok_and(|old| old == bytes) {
        return;
    }
    let part = with(path, ".part");
    let write = || {
        std::fs::create_dir_all(path.parent().expect("parent of a file"))?;
        std::fs::write(&part, bytes)?;
        std::fs::rename(&part, path)
    };
    if let Err(e) = write() {
        eprintln!("{}: the Cache does not keep this file: {e}", path.display());
    }
}

/// The bytes of a Channel, or nothing if `location` is an Artifact.
fn read_channel(location: &str) -> io::Result<Option<Vec<u8>>> {
    if !location.ends_with(".json") {
        return Ok(None);
    }
    let (store, key) = locate(&url::Url::parse(location).map_err(io::Error::other)?)?;
    Ok(Some(wait(async move { store.get(&key).await?.bytes().await })?.into()))
}

fn channel(location: &str, bytes: &[u8]) -> io::Result<(String, String)> {
    #[derive(serde::Deserialize)]
    struct Channel {
        artifact: String,
        #[serde(default)]
        date: String,
    }
    let url = url::Url::parse(location).map_err(io::Error::other)?;
    let channel: Channel = serde_json::from_slice(bytes)?;
    Ok((url.join(&format!("../{}", channel.artifact)).map_err(io::Error::other)?.into(), channel.date))
}

/// The bytes of one Artifact: one object, or the objects `<key>.000`, `<key>.001`, … of `part` bytes each (D93).
#[derive(Clone)]
struct Source {
    /// With no password.
    url: String,
    store: Arc<dyn ObjectStore>,
    key: Key,
    part: Option<u64>,
    /// The file of a `file://` URL that is not in parts (D174).
    local: Option<PathBuf>,
}

impl Source {
    fn open(location: &str) -> io::Result<Source> {
        let mut url = url::Url::parse(location).map_err(io::Error::other)?;
        let part = match url.fragment() {
            None => None,
            Some(f) => Some(
                f.strip_prefix("part=")
                    .and_then(|n| n.parse().ok())
                    .filter(|n| *n > 0)
                    .ok_or_else(|| io::Error::other(format!("{}: the text after # must be part=<bytes>", shown(location))))?,
            ),
        };
        url.set_fragment(None);
        let (store, key) = locate(&url)?;
        let local = if url.scheme() == "file" && part.is_none() { url.to_file_path().ok() } else { None };
        Ok(Source { url: shown(location), store, key, part, local })
    }

    /// The client does not start again a read that stops in the middle of its bytes: a start of the world has thousands of them.
    async fn read(&self, range: Range<u64>) -> io::Result<Vec<u8>> {
        for wait in [200, 1000, 3000] {
            match self.read_once(range.clone()).await {
                Err(e) if e.kind() != io::ErrorKind::NotFound => tokio::time::sleep(Duration::from_millis(wait)).await,
                end => return end,
            }
        }
        self.read_once(range).await
    }

    /// `read` with some connections: one connection gives about 40 MB/s, and a Tile can have 90 MB.
    async fn read_parts(&self, range: Range<u64>) -> io::Result<Vec<u8>> {
        let part = (READ * BLOCK) as u64;
        if range.end - range.start <= part {
            return self.read(range).await;
        }
        let mut bytes = Vec::with_capacity((range.end - range.start) as usize);
        let starts = range.clone().step_by(part as usize);
        let mut parts = futures_util::stream::iter(starts).map(|at| self.read(at..(at + part).min(range.end))).buffered(PARTS);
        while let Some(part) = parts.next().await {
            bytes.extend_from_slice(&part?);
        }
        Ok(bytes)
    }

    async fn read_once(&self, range: Range<u64>) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::with_capacity((range.end - range.start) as usize);
        let Some(part) = self.part else {
            self.append(&self.key, range, &mut bytes).await?;
            return Ok(bytes);
        };
        for i in range.start / part..range.end.div_ceil(part) {
            let of_part = range.start.max(i * part) - i * part..range.end.min((i + 1) * part) - i * part;
            self.append(&Key::from(format!("{}.{i:03}", self.key)), of_part, &mut bytes).await?;
        }
        Ok(bytes)
    }

    /// Puts the bytes at the end of `bytes` when they arrive. `get_range` keeps all the pieces, then copies them: two or three times the
    /// memory of a large read.
    async fn append(&self, key: &Key, range: Range<u64>, bytes: &mut Vec<u8>) -> io::Result<()> {
        let options = object_store::GetOptions { range: Some(range.into()), ..Default::default() };
        let mut pieces = self.store.get_opts(key, options).await?.into_stream();
        while let Some(piece) = pieces.next().await {
            bytes.extend_from_slice(&piece?);
        }
        Ok(())
    }

    /// A PMTiles file with no tar around it, as an Artifact with one entry. Its name is its Week, for example `20261221`.
    fn pmtiles_manifest(&self) -> io::Result<Manifest> {
        if self.part.is_some() {
            return Err(io::Error::other(format!("{}: only an Artifact can be in parts", self.key)));
        }
        let (store, key) = (self.store.clone(), self.key.clone());
        let meta = wait(async move { store.head(&key).await })?;
        // It identifies the file. It is not the hash of its bytes: no one reads all of them.
        let sha256 = pack::hex(Sha256::digest(format!("{} {} {:?} {}", self.key, meta.size, meta.e_tag, meta.last_modified)));
        let week = self.key.filename().unwrap_or_default().trim_end_matches(".pmtiles").to_owned();
        let entry = Entry { offset: 0, size: meta.size, sha256: String::new(), stored: None };
        Ok(Manifest { format: FORMAT, week, sha256, entries: BTreeMap::from([(pmtiles::MAP.to_owned(), entry)]) })
    }
}

/// One Artifact in the Object store, with its local folder.
pub struct Artifact {
    pub manifest: Manifest,
    source: Source,
    /// The frames of the entries that are in frames, by the position of the entry.
    ends: HashMap<u64, Arc<Vec<u64>>>,
    dir: PathBuf,
    lock: Arc<File>,
    /// `PNEX_ATLAS_CACHE_SIZE`: the limit for the files of the Index.
    limit: Option<Arc<Limit>>,
    /// The files of the Index in use, with a limit: a second `index` must not cut them.
    open: Mutex<HashMap<PathBuf, Weak<RemoteFile>>>,
}

impl Artifact {
    /// Opens the Artifact at an `s3://`, `https://` or `file://` URL, with `#part=<bytes>` if it is in parts. The local copy is
    /// in a folder of `cache`.
    pub fn open(location: &str, cache: &Path) -> io::Result<Artifact> {
        Self::with_source(Source::open(location)?, cache)
    }

    fn with_source(source: Source, cache: &Path) -> io::Result<Artifact> {
        let key = &source.key;
        let read = |range: Range<u64>| {
            let source = source.clone();
            wait(async move { source.read(range).await })
        };
        let from_source = || {
            if key.as_ref().ends_with(".pmtiles") {
                return Ok(serde_json::to_vec(&source.pmtiles_manifest()?)?);
            }
            let size = tar::Header::from_byte_slice(&read(0..pack::HEADER)?).entry_size()?;
            read(pack::HEADER..pack::HEADER + size)
        };
        // D192. shortcut: an entry in frames still needs the network for its table; keep the table when the public files are in frames.
        let bytes = match from_source() {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                let kept = kept_manifest(&source.url, cache).ok_or(e)?;
                eprintln!("{}: no answer, the server uses its copy in the Cache", source.url);
                kept
            }
            result => result?,
        };
        let manifest: Manifest = serde_json::from_slice(&bytes)?;
        if ![FORMAT, PACKED_FORMAT].contains(&manifest.format) {
            return Err(io::Error::other(format!("{key}: format {} of the Artifact, this version reads {FORMAT} and {PACKED_FORMAT}", manifest.format)));
        }
        // The hash and the names become local paths: they must stay in the cache.
        let inside = |name: &str| Path::new(name).components().all(|c| matches!(c, std::path::Component::Normal(_)));
        if !is_hash(&manifest.sha256) || !manifest.entries.keys().all(|name| inside(name)) {
            return Err(io::Error::other(format!("{key}: the Manifest has a hash or a name that is not valid")));
        }
        let artifact = Self::with_manifest(manifest, source, cache)?;
        if artifact.source.local.is_none() {
            keep(&artifact.dir.join(KEPT_MANIFEST), &[artifact.source.url.as_bytes(), b"\n", &bytes].concat());
        }
        Ok(artifact)
    }

    fn with_manifest(manifest: Manifest, source: Source, cache: &Path) -> io::Result<Artifact> {
        let dir = cache.join(&manifest.sha256);
        std::fs::create_dir_all(&dir)?;
        let lock = File::create(dir.join(".lock"))?;
        lock.try_lock().map_err(|e| io::Error::other(format!("{}: in use by another process: {e}", dir.display())))?;
        let mut ends = HashMap::new();
        for entry in manifest.entries.values().filter(|e| e.stored.is_some()) {
            let (at, source, entry) = (entry.offset, source.clone(), entry.clone());
            ends.extend(wait(async move { packed::Body::ends(&source, &entry).await })?.map(|e| (at, e)));
        }
        Ok(Artifact { manifest, source, ends, dir, lock: Arc::new(lock), limit: limit::from_env()?, open: Default::default() })
    }

    /// For the tests of the other crates: a limit that is not the one of the process.
    #[doc(hidden)]
    pub fn with_limit(self, max: u64) -> Artifact {
        Artifact { limit: Some(Arc::new(Limit::new(max))), ..self }
    }

    /// The Cache folder, for the files that are the same for all the Artifacts.
    pub fn cache(&self) -> &Path {
        self.dir.parent().expect("the folder of the Cache")
    }

    /// The Index in the entries `<folder>/…`. It is ready when its Pinned parts are in the local files.
    pub fn index(&self, folder: &str) -> tantivy::Result<Index> {
        Index::open(RemoteDirectory::open(self, folder)?)
    }

    /// The bytes of one small entry. The Cache keeps them for a start with no network (D192).
    pub fn bytes(&self, name: &str) -> io::Result<Vec<u8>> {
        let e = self.manifest.entries.get(name).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no entry {name} in the Artifact")))?;
        // With no hash, a damaged copy would stay.
        let path = (self.source.local.is_none() && !e.sha256.is_empty()).then(|| self.dir.join(".kept").join(name));
        if let Some(kept) = path.as_ref().and_then(|p| std::fs::read(p).ok()).filter(|b| e.check(name, b).is_ok()) {
            return Ok(kept);
        }
        let body = self.body(e.clone());
        let bytes = wait(async move { body.read(0..body.entry.size).await })?;
        if bytes.len() as u64 != e.size {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        e.check(name, &bytes)?;
        if let Some(path) = path {
            keep(&path, &bytes);
        }
        Ok(bytes)
    }

    /// Some bytes of one entry, with no check of the hash.
    pub fn range(&self, name: &str, range: Range<u64>) -> io::Result<Vec<u8>> {
        let e = self.manifest.entries.get(name).filter(|e| range.end <= e.size).ok_or(io::ErrorKind::UnexpectedEof)?;
        let body = self.body(e.clone());
        RANGE_READS.fetch_add(1, Relaxed);
        wait(async move { body.read(range).await })
    }

    /// `range` for the small parts that each start reads. The Cache keeps them, with their hash, for a start with no network (D192).
    pub fn kept_range(&self, name: &str, range: Range<u64>) -> io::Result<Vec<u8>> {
        let kept = format!("{name}.{}-{}", range.start, range.end);
        if let Some(bytes) = self.kept(&kept) {
            return Ok(bytes);
        }
        let bytes = self.range(name, range)?;
        self.keep(&kept, &bytes);
        Ok(bytes)
    }

    /// The bytes that `keep` wrote, if they are not damaged.
    fn kept(&self, name: &str) -> Option<Vec<u8>> {
        let kept = std::fs::read(self.dir.join(".kept").join(name)).ok()?;
        let (hash, bytes) = kept.split_at_checked(32)?;
        (hash == Sha256::digest(bytes).as_slice()).then(|| bytes.to_vec())
    }

    fn keep(&self, name: &str, bytes: &[u8]) {
        if self.source.local.is_none() {
            keep(&self.dir.join(".kept").join(name), &[Sha256::digest(bytes).as_slice(), bytes].concat());
        }
    }

    fn body(&self, entry: Entry) -> packed::Body {
        let ends = self.ends.get(&entry.offset).cloned();
        packed::Body::new(self.source.clone(), entry, ends)
    }

    /// One entry at the position `base` of the sparse file `path`, below the limit of the Cache. `cuts` gives the end of each Block.
    /// The bytes of the Object store go through `patch`. For the same `path`, it must always be the same.
    pub fn cached(&self, name: &str, path: &Path, base: u64, size: u64, cuts: Vec<usize>, patch: Patch) -> io::Result<Cached> {
        let entry = self.manifest.entries.get(name).cloned().ok_or(io::ErrorKind::NotFound)?;
        let limit = self.limit.as_ref().ok_or_else(|| io::Error::other("the Cache has no limit"))?;
        let parent = MmapDirectory::open(path.parent().expect("parent of a file")).map_err(io::Error::other)?;
        let state = with(path, &format!(".{base}"));
        let mut file = self.part(&parent, path, entry, &state, base, size)?;
        if cuts.last() != Some(&file.len()) || !cuts.is_sorted() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{name}: the Blocks are not correct")));
        }
        file.blocks = Mutex::new(vec![Block::Missing; cuts.len()]);
        file.cuts = cuts;
        file.patch = Some(patch);
        Ok(Cached(limit.adopt(&state, file)?))
    }

    /// One entry whose Blocks come when they are necessary. `None`: the hot files fit, or the Cache has no limit, thus a full
    /// copy is faster.
    pub fn by_parts(&self, name: &str) -> io::Result<Option<Cached>> {
        let Some(limit) = self.limit.as_ref().filter(|_| touch::is_enabled()) else { return Ok(None) };
        let entry = self.manifest.entries.get(name).cloned().ok_or(io::ErrorKind::NotFound)?;
        let path = self.dir.join(name);
        let parent = path.parent().expect("parent of a file");
        std::fs::create_dir_all(parent)?;
        let parent = MmapDirectory::open_with_madvice(parent, tantivy::directory::Advice::Random).map_err(io::Error::other)?;
        Ok(Some(Cached(self.limited_file(&parent, &path, entry, limit)?)))
    }

    /// The bytes of all the entries, except `large`. The small files are next to each other: one Range read gives many of them.
    /// The Cache keeps them for a start with no network (D192).
    pub fn small_files(&self, large: &str) -> io::Result<BTreeMap<String, Vec<u8>>> {
        let mut entries: Vec<_> = self.manifest.entries.iter().filter(|(name, _)| *name != large).collect();
        entries.sort_by_key(|(_, e)| e.offset);
        let mut files = BTreeMap::new();
        for (name, _) in entries.extract_if(.., |(_, e)| e.stored.is_some()) {
            files.insert(name.clone(), self.bytes(name)?);
        }
        while let Some((_, first)) = entries.first() {
            let start = first.offset;
            let near = entries
                .windows(2)
                .take_while(|w| w[1].1.offset <= w[0].1.offset + w[0].1.size + 2 * pack::HEADER && w[1].1.offset + w[1].1.size - start <= (READ * BLOCK) as u64)
                .count()
                + 1;
            let group: Vec<_> = entries.drain(..near).collect();
            let end = group.iter().map(|(_, e)| e.offset + e.size).max().unwrap_or(start);
            let source = self.source.clone();
            let name = format!("small.{start}-{end}");
            let kept = self.kept(&name);
            let is_new = kept.is_none();
            let bytes = kept.map_or_else(|| wait(async move { source.read(start..end).await }), Ok)?;
            for (name, e) in group {
                let bytes = bytes.get((e.offset - start) as usize..(e.offset - start + e.size) as usize).ok_or(io::ErrorKind::UnexpectedEof)?;
                e.check(name, bytes)?;
                files.insert(name.clone(), bytes.to_vec());
            }
            // After the check: a damaged copy would stay.
            if is_new {
                self.keep(&name, &bytes);
            }
        }
        Ok(files)
    }

    /// Copies the entries `<folder>/…` to the local folder, and gives its path.
    pub fn folder(&self, folder: &str) -> io::Result<PathBuf> {
        // The Rescue Indexes of the world are 850 files: one after the other, they wait for the network and for the disk.
        each(4, &self.entries(folder).collect::<Vec<_>>(), |(name, entry)| {
            let path = self.dir.join(folder).join(name);
            let parent = path.parent().expect("parent of a file");
            std::fs::create_dir_all(parent)?;
            let file = self.file(&MmapDirectory::open(parent).map_err(io::Error::other)?, &path, entry.clone())?;
            if !file.complete.load(Relaxed) {
                let file = Arc::new(file);
                fill(&Arc::downgrade(&file), || ())?;
                file.finish(&done(&path))?;
            }
            Ok(())
        })?;
        Ok(self.dir.join(folder))
    }

    /// Copies one entry to the position `base` of the file `path`, which has `size` bytes in total. Several Artifacts can thus
    /// make one file. A second call continues the copy, or does nothing if it is complete.
    pub fn copy_to(&self, name: &str, path: &Path, base: u64, size: u64) -> io::Result<()> {
        let entry =
            self.manifest.entries.get(name).cloned().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no entry {name} in the Artifact")))?;
        let parent = MmapDirectory::open(path.parent().expect("parent of a file")).map_err(io::Error::other)?;
        let state = with(path, &format!(".{base}"));
        let file = Arc::new(self.part(&parent, path, entry, &state, base, size)?);
        if !file.complete.load(Relaxed) {
            fill(&Arc::downgrade(&file), || ())?;
            file.finish(&done(&state))?;
        }
        Ok(())
    }

    /// `index` does not need a copy of the entries `<folder>/…`: they are in the local folder, or in a local Artifact. Before
    /// that, a second `index` or `folder` can cut a file in use.
    pub fn is_copied(&self, folder: &str) -> bool {
        let ready = |name: &str, e: &Entry| name.ends_with(".json") || self.in_place(e).is_some() || done(&self.dir.join(folder).join(name)).exists();
        self.limit.is_some() || self.entries(folder).all(|(name, e)| ready(name, &e))
    }

    /// The file that has the bytes of this entry with no change (D174).
    fn in_place(&self, entry: &Entry) -> Option<&Path> {
        self.source.local.as_deref().filter(|_| entry.stored.is_none())
    }

    /// One entry of a local Artifact, with no copy. `parent` is the folder of the Artifact.
    fn file_in_place(&self, parent: &MmapDirectory, tar: &Path, path: &Path, entry: Entry) -> io::Result<RemoteFile> {
        let local = File::open(tar)?;
        // A read after the end of an `mmap` stops the process.
        if local.metadata()?.len() < entry.offset + entry.size {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, format!("{} is not complete", tar.display())));
        }
        // The copies of a version before D174.
        for old in [path.to_owned(), done(path), with(path, ".at"), with(path, ".map")] {
            _ = std::fs::remove_file(old);
        }
        Ok(RemoteFile {
            at: with(path, ".at"),
            base: entry.offset as usize,
            local: Arc::new(local),
            map: parent.get_file_handle(Path::new(tar.file_name().expect("name of a file"))).map_err(io::Error::other)?,
            blocks: Mutex::new(vec![Block::Ready; (entry.size as usize).div_ceil(BLOCK)]),
            changed: Condvar::new(),
            complete: AtomicBool::new(true),
            limited: None,
            cuts: Vec::new(),
            patch: None,
            body: self.body(entry),
        })
    }

    fn entries<'a>(&'a self, folder: &'a str) -> impl Iterator<Item = (&'a str, Entry)> {
        self.manifest.entries.iter().filter_map(move |(name, e)| Some((name.strip_prefix(folder)?.strip_prefix('/')?, e.clone())))
    }

    /// The sparse local file of one entry.
    fn file(&self, parent: &MmapDirectory, path: &Path, entry: Entry) -> io::Result<RemoteFile> {
        let size = entry.size;
        self.part(parent, path, entry, path, 0, size)
    }

    /// One entry at the position `base` of a local file of `size` bytes. The names of the `.done` and `.at` files start with `state`.
    fn part(&self, parent: &MmapDirectory, path: &Path, entry: Entry, state: &Path, base: u64, size: u64) -> io::Result<RemoteFile> {
        let complete = done(state).exists() && path.metadata().is_ok_and(|m| m.len() == size);
        if !complete && done(state).exists() {
            // Else, after a crash, the next start takes a partial file for a complete one.
            std::fs::remove_file(done(state))?;
        }
        // The start of the file that an earlier process copied.
        let copied = std::fs::read_to_string(with(state, ".at")).ok().and_then(|at| at.parse().ok()).filter(|at| *at <= entry.size).unwrap_or(0);
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(!complete && copied == 0 && size == entry.size && !with(state, ".map").exists())
            .open(path)?;
        file.set_len(size)?;
        let map = parent.get_file_handle(Path::new(path.file_name().expect("name of a file"))).map_err(io::Error::other)?;
        let mut blocks = vec![if complete { Block::Ready } else { Block::Missing }; (entry.size as usize).div_ceil(BLOCK)];
        blocks[..copied as usize / BLOCK].fill(Block::Ready);
        Ok(RemoteFile {
            body: self.body(entry),
            at: with(state, ".at"),
            base: base as usize,
            local: Arc::new(file),
            blocks: Mutex::new(blocks),
            map,
            changed: Condvar::new(),
            complete: AtomicBool::new(complete),
            limited: None,
            cuts: Vec::new(),
            patch: None,
        })
    }

    /// One file of the Index, with the limit of the Cache.
    fn limited_file(&self, parent: &MmapDirectory, path: &Path, entry: Entry, limit: &Arc<Limit>) -> io::Result<Arc<RemoteFile>> {
        let mut open = self.open.lock().expect("open files lock");
        if let Some(file) = open.get(path).and_then(Weak::upgrade) {
            return Ok(file);
        }
        let file = limit.adopt(path, self.file(parent, path, entry)?)?;
        open.insert(path.to_owned(), Arc::downgrade(&file));
        Ok(file)
    }
}

/// The files that each search reads at random positions: the Pinned parts, the Rescue Index and the areas.
fn is_hot(name: &str) -> bool {
    PINNED.iter().any(|end| name.ends_with(&format!(".{end}"))) || name.starts_with("rescue/") || name == "areas/areas.sqlite3"
}

/// The memory of the machine, or the limit of the container if it is smaller.
pub fn memory() -> u64 {
    let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
    let total = read("/proc/meminfo").split_whitespace().nth(1).and_then(|n| n.parse::<u64>().ok()).map_or(0, |n| n * 1024);
    // In a container, the folder of the group is `/`.
    let group = read("/proc/self/cgroup").lines().find_map(|l| l.strip_prefix("0::")).unwrap_or("/").trim_end_matches('/').to_owned();
    [&format!("/sys/fs/cgroup{group}/memory.max"), "/sys/fs/cgroup/memory/memory.limit_in_bytes"]
        .iter()
        .filter_map(|p| read(p).trim().parse().ok())
        .fold(total, u64::min)
}

/// D112: reads the hot files one time in a thread, so the page cache has them. Else a disk needs many minutes of random
/// reads to give the same speed.
pub fn warm(artifacts: Vec<Arc<Artifact>>) {
    std::thread::spawn(move || {
        let start = std::time::Instant::now();
        match warm_files(&artifacts, memory()) {
            Ok(0) => {}
            Ok(size) => eprintln!("{} MB of hot files are in memory after {:.1} s", size / 1_000_000, start.elapsed().as_secs_f32()),
            Err(e) => eprintln!("the hot files are not all in memory: {e}"),
        }
        copy_rest(&artifacts);
    });
}

/// The size of the hot files, and whether they fit in the memory and in the Cache.
fn hot_size(artifacts: &[Arc<Artifact>], memory: u64) -> (u64, bool) {
    let size = artifacts.iter().flat_map(|a| &a.manifest.entries).filter(|(name, _)| is_hot(name)).map(|(_, e)| e.size).sum();
    let limit = artifacts.iter().find_map(|a| a.limit.as_ref()).map_or(u64::MAX, |l| l.max());
    (size, size <= memory / 4 * 3 && size <= limit / 2)
}

/// Gives the number of bytes. It is 0 if the files do not fit: then each one would remove another one from the page cache.
fn warm_files(artifacts: &[Arc<Artifact>], memory: u64) -> io::Result<u64> {
    let hot = || artifacts.iter().flat_map(|a| a.manifest.entries.iter().filter(|(name, _)| is_hot(name)).map(move |(name, e)| (a, a.dir.join(name), e)));
    let (size, fits) = hot_size(artifacts, memory);
    if !fits {
        eprintln!("the {} MB of hot files are too large for the memory or the Cache: the searches read them from the disk", size / 1_000_000);
        return Ok(0);
    }
    let step = READ * BLOCK;
    let mut bytes = vec![0; READ * BLOCK];
    for (artifact, path, entry) in hot() {
        let size = entry.size;
        let limited = artifact.open.lock().expect("open files lock").get(&path).cloned();
        // The Index of a local Artifact has no copy. The other hot files have one.
        let tar = artifact.in_place(entry).filter(|_| !path.exists());
        let (local, base) = (File::open(tar.unwrap_or(&path))?, if tar.is_some() { entry.offset } else { 0 });
        for start in (0..size as usize).step_by(step) {
            Priority::wait();
            let range = start..(start + step).min(size as usize);
            if let Some(file) = &limited {
                // After a Swap, nothing uses the file.
                let Some(file) = file.upgrade() else { return Ok(0) };
                file.load(range.clone())?;
            }
            local.read_exact_at(&mut bytes[..range.len()], base + start as u64)?;
        }
    }
    Ok(size)
}

/// The time when the next copy can start.
static NEXT: Mutex<Option<std::time::Instant>> = Mutex::new(None);

fn copy_speed() -> Option<u64> {
    static SPEED: LazyLock<Option<u64>> = LazyLock::new(|| limit::size(&std::env::var("PNEX_ATLAS_COPY_SPEED").ok()?));
    *SPEED
}

/// D132: waits until the copies of the start can write `bytes` more. The reads of the requests do not call it.
pub fn pace(bytes: u64) {
    if let Some(speed) = copy_speed() {
        std::thread::sleep(turn(&mut NEXT.lock().expect("pace lock"), std::time::Instant::now(), bytes, speed));
    }
}

/// D152: after a write that kept the disk busy for `busy`, the copies leave it free for 3 times as long. A disk that becomes slower
/// than `PNEX_ATLAS_COPY_SPEED` thus keeps 3/4 of its time for the other applications.
fn rest(busy: Duration) {
    if copy_speed().is_some() {
        pause(&mut NEXT.lock().expect("pace lock"), std::time::Instant::now(), busy);
    }
}

fn pause(next: &mut Option<std::time::Instant>, now: std::time::Instant, busy: Duration) {
    *next = (*next).max(Some(now + 3 * busy));
}

/// The wait before a copy of `bytes`. All the copies share `next`, the time when the next one can start.
fn turn(next: &mut Option<std::time::Instant>, now: std::time::Instant, bytes: u64, speed: u64) -> Duration {
    let start = next.map_or(now, |n| n.max(now));
    *next = Some(start + Duration::from_secs_f64(bytes as f64 / speed as f64));
    start - now
}

/// D131: the parts of the files that every search reads at random positions. The kinds with the most reads one after the other
/// are first. It stops at a kind that does not fit in 3/4 of the Cache.
fn shared(artifacts: &[Arc<Artifact>]) -> Vec<(Weak<RemoteFile>, Range<usize>)> {
    let step = READ * BLOCK;
    let limit = artifacts.iter().find_map(|a| a.limit.as_ref()).map_or(u64::MAX, |l| l.max());
    let (mut parts, mut total) = (Vec::new(), 0);
    for kind in [".fieldnorm", ".sqlite3", ".fast", ".term"] {
        let files: Vec<_> = artifacts
            .iter()
            .flat_map(|a| a.manifest.entries.iter().filter(|(name, _)| name.ends_with(kind)).map(move |(name, e)| (a, a.dir.join(name), e.size)))
            .collect();
        total += files.iter().map(|f| f.2).sum::<u64>();
        if total > limit / 4 * 3 {
            break;
        }
        for (artifact, path, size) in files {
            let Some(file) = artifact.open.lock().expect("open files lock").get(&path).cloned() else { continue };
            parts.extend((0..size as usize).step_by(step).map(|at| (file.clone(), at..(at + step).min(size as usize))));
        }
    }
    parts
}

/// Copies one part of `shared`, and gives the number of bytes. It is 0 if the disk has them, or after a Swap.
fn copy_part((file, range): &(Weak<RemoteFile>, Range<usize>)) -> io::Result<u64> {
    let Some(file) = file.upgrade().filter(|f| !f.is_here(range)) else { return Ok(0) };
    pace(range.len() as u64);
    file.load(range.clone())?;
    Ok(range.len() as u64)
}

/// The shared files that `copy_shared` had no time to copy. With a slow disk, it copied 2 GB of 29 GB, and each new word waited
/// for hundreds of reads of the Object store. One read at a time: the requests come first.
fn copy_rest(artifacts: &[Arc<Artifact>]) {
    if artifacts.iter().all(|a| a.limit.is_none()) {
        return;
    }
    let (start, mut copied) = (std::time::Instant::now(), 0);
    for part in shared(artifacts) {
        Priority::wait();
        match copy_part(&part) {
            Ok(size) => copied += size,
            Err(e) => {
                // The searches copy this part.
                take_failure();
                eprintln!("background copy: {e}");
                std::thread::sleep(Duration::from_secs(30));
            }
        }
    }
    if copied > 0 {
        eprintln!("the other shared files, {} MB, are on the disk after {:.1} s", copied / 1_000_000, start.elapsed().as_secs_f32());
    }
}

/// D131: copies the `shared` files to the disk: a new word then does not wait for them. It stops after `longest`.
pub fn copy_shared(artifacts: &[Arc<Artifact>], longest: Duration) -> io::Result<()> {
    let (start, copied) = (std::time::Instant::now(), AtomicU64::new(0));
    // The other connections are for the requests.
    each((parallel() / 4 * 3).max(1), &shared(artifacts), |part| {
        if start.elapsed() < longest {
            copied.fetch_add(copy_part(part)?, Relaxed);
        }
        Ok(())
    })?;
    eprintln!("{} MB of shared files are on the disk after {:.1} s", copied.load(Relaxed) / 1_000_000, start.elapsed().as_secs_f32());
    Ok(())
}

/// Calls `f` for each item on this number of threads. It gives the first error, and then no more items start.
fn each<T: Sync>(threads: usize, items: &[T], f: impl Fn(&T) -> io::Result<()> + Sync) -> io::Result<()> {
    let (next, error) = (std::sync::atomic::AtomicUsize::new(0), Mutex::new(None));
    std::thread::scope(|s| {
        for _ in 0..threads.min(items.len()) {
            s.spawn(|| {
                while let Some(item) = items.get(next.fetch_add(1, Relaxed)) {
                    if let Err(e) = f(item) {
                        next.store(items.len(), Relaxed);
                        error.lock().expect("error lock").get_or_insert(e);
                    }
                }
            });
        }
    });
    error.into_inner().expect("error lock").map_or(Ok(()), Err)
}

fn is_hash(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// In the folder of an Artifact: its URL, a line break, then its Manifest.
const KEPT_MANIFEST: &str = ".manifest";

/// The Manifest of the last Artifact from this URL.
fn kept_manifest(url: &str, cache: &Path) -> Option<Vec<u8>> {
    std::fs::read_dir(cache).ok()?.flatten().filter(|e| e.file_name().to_str().is_some_and(is_hash)).find_map(|e| {
        let kept = std::fs::read(e.path().join(KEPT_MANIFEST)).ok()?;
        Some(kept.strip_prefix(url.as_bytes())?.strip_prefix(b"\n")?.to_vec())
    })
}

/// Deletes the folders of the Artifacts, except those that a process uses.
pub fn delete_old(cache: &Path) {
    for e in std::fs::read_dir(cache).into_iter().flatten().flatten() {
        let name = e.file_name();
        let Some(name) = name.to_str().filter(|n| is_hash(n)) else { continue };
        let Ok(lock) = File::open(e.path().join(".lock")) else { continue };
        if lock.try_lock().is_ok()
            && let Err(e) = std::fs::remove_dir_all(e.path())
        {
            eprintln!("the old Artifact {name} stays in the cache: {e}");
        }
    }
}

/// The state of one Block in the local file.
#[derive(Clone, Copy, PartialEq)]
enum Block {
    Missing,
    Loading,
    Ready,
}

struct RemoteFile {
    body: packed::Body,
    /// The file that keeps the position of `fill`.
    at: PathBuf,
    /// The position of the entry in the local file.
    base: usize,
    local: Arc<File>,
    map: Arc<dyn FileHandle>,
    blocks: Mutex<Vec<Block>>,
    changed: Condvar,
    /// All the Blocks are here for ever. Never true with a limit.
    complete: AtomicBool,
    limited: Option<limit::Limited>,
    /// The end of each Block, for Blocks that do not have the size `BLOCK`.
    cuts: Vec<usize>,
    /// It changes the bytes of the Object store before they go to the local file.
    patch: Option<Patch>,
}

/// The bytes that wait for the patch, with their part of `READS`.
type Held = (Vec<u8>, tokio::sync::SemaphorePermit<'static>);

/// It gets the position of the bytes in the entry. It can read the Object store.
pub type Patch = Box<dyn Fn(usize, &mut [u8]) -> io::Result<()> + Send + Sync>;

impl std::fmt::Debug for RemoteFile {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "RemoteFile({})", self.body.source.key)
    }
}

impl HasLen for RemoteFile {
    fn len(&self) -> usize {
        self.body.entry.size as usize
    }
}

impl FileHandle for RemoteFile {
    fn read_bytes(&self, range: Range<usize>) -> io::Result<OwnedBytes> {
        if touch::is_view()
            && let Some(bytes) = self.view(range.clone())?
        {
            return Ok(bytes);
        }
        self.read(range)
    }
}

impl RemoteFile {
    fn read(&self, range: Range<usize>) -> io::Result<OwnedBytes> {
        if self.limited.is_some() && deadline().is_some_and(|end| std::time::Instant::now() > end) {
            FAILED.set(true);
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the request takes too much time"));
        }
        // Before the load: from now on, no other thread removes these Blocks.
        let pin = self.pin(&range);
        if !self.complete.load(Acquire) {
            self.on_blocking_thread(|| self.load(range.clone())).inspect_err(|e| {
                if !FAILED.replace(true) {
                    // The error of a server can contain a full web page.
                    eprintln!("read of {}: {}", self.body.source.key, e.to_string().lines().next().unwrap_or_default());
                }
            })?;
        }
        // The list of the documents of a word: most of it is necessary. SQLite and `touch` ask for less.
        if pin.is_some() && range.len() > BLOCK {
            self.ahead(range.start..range.end.min(range.start + MOST_AHEAD));
        }
        let bytes = self.local_bytes(range)?;
        Ok(match pin {
            Some(pin) => OwnedBytes::new(limit::Pinned { bytes, _pin: pin }),
            None => bytes,
        })
    }

    /// The other requests of this worker thread go to another thread during the wait.
    fn on_blocking_thread<R>(&self, load: impl FnOnce() -> R) -> R {
        let on_worker = tokio::runtime::Handle::try_current().is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread);
        if on_worker { tokio::task::block_in_place(load) } else { load() }
    }

    fn local_bytes(&self, range: Range<usize>) -> io::Result<OwnedBytes> {
        self.map.read_bytes(self.base + range.start..self.base + range.end)
    }

    /// The Blocks of a range of bytes.
    fn blocks_of(&self, range: &Range<usize>) -> Range<usize> {
        if self.cuts.is_empty() {
            return range.start / BLOCK..range.end.div_ceil(BLOCK).max(range.start / BLOCK);
        }
        let start = self.cuts.partition_point(|end| *end <= range.start);
        start..(self.cuts.partition_point(|end| *end < range.end) + usize::from(range.end > range.start)).max(start)
    }

    /// The bytes of some Blocks.
    fn bytes_of(&self, blocks: &Range<usize>) -> Range<usize> {
        if self.cuts.is_empty() {
            return blocks.start * BLOCK..(blocks.end * BLOCK).min(self.len());
        }
        let end = |i: usize| if i == 0 { 0 } else { self.cuts[i - 1] };
        end(blocks.start)..end(blocks.end)
    }

    fn is_here(&self, range: &Range<usize>) -> bool {
        self.blocks.lock().expect("blocks lock")[self.blocks_of(range)].iter().all(|b| *b == Block::Ready)
    }

    /// Copies the missing Blocks of the range. Two threads never copy the same Block.
    fn load(&self, range: Range<usize>) -> io::Result<()> {
        let want = self.blocks_of(&range);
        let mut blocks = self.blocks.lock().expect("blocks lock");
        loop {
            let mut runs: Vec<Range<usize>> = Vec::new();
            for i in want.clone().filter(|i| blocks[*i] == Block::Missing) {
                match runs.last_mut() {
                    Some(r) if r.end == i && self.bytes_of(&(r.start..i + 1)).len() <= READ * BLOCK => r.end += 1,
                    _ => runs.push(i..i + 1),
                }
            }
            if runs.is_empty() {
                if blocks[want.clone()].iter().all(|b| *b == Block::Ready) {
                    return Ok(());
                }
                blocks = self.changed.wait(blocks).expect("blocks lock");
                continue;
            }
            if FAILED.get() {
                // The response is already a `503`: do not wait for the retries of each other read.
                return Err(io::Error::other("an earlier read of this request failed"));
            }
            runs.iter().for_each(|r| blocks[r.clone()].fill(Block::Loading));
            drop(blocks);
            // A panic must not leave the Blocks in `Loading`: the other readers would wait with no end.
            let work = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let reserved = self.reserve(&runs);
                let results = if reserved.is_ok() { self.copy(&runs) } else { Vec::new() };
                (reserved, results)
            }));
            let (reserved, results, panic) = match work {
                Ok((reserved, results)) => (reserved, results, None),
                Err(panic) => (Ok(()), Vec::new(), Some(panic)),
            };
            blocks = self.blocks.lock().expect("blocks lock");
            for (i, r) in runs.iter().enumerate() {
                blocks[r.clone()].fill(if results.get(i).is_some_and(|r| r.is_ok()) { Block::Ready } else { Block::Missing });
            }
            self.changed.notify_all();
            if let Some(panic) = panic {
                drop(blocks);
                std::panic::resume_unwind(panic);
            }
            reserved?;
            drop(blocks);
            self.copied(&runs, &results);
            blocks = self.blocks.lock().expect("blocks lock");
            results.into_iter().collect::<io::Result<()>>()?;
        }
    }

    fn copy(&self, runs: &[Range<usize>]) -> Vec<io::Result<()>> {
        let start = |r: &Range<usize>| {
            let (body, local, base) = (self.body.clone(), self.local.clone(), self.base as u64);
            let range = self.bytes_of(r);
            // A Block with its own size can have some MB.
            // `read_parts` also keeps the parts that arrive before their turn.
            let ahead = if range.len() > READ * BLOCK { (PARTS - 1) * READ } else { 0 };
            let permits = (range.len().div_ceil(BLOCK) + ahead).clamp(SMALL, parallel() * READ) as u32;
            let (range, keep) = (range.start as u64..range.end as u64, self.patch.is_some());
            let (done, result) = std::sync::mpsc::sync_channel(1);
            RUNTIME.spawn(async move {
                let copy = async {
                    let permit = if keep { &TILE_READS } else { &READS }.acquire_many(permits).await.map_err(io::Error::other)?;
                    let bytes = body.read(range.clone()).await?;
                    if bytes.len() as u64 != range.end - range.start {
                        return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
                    }
                    RANGE_READS.fetch_add(1, Relaxed);
                    if keep {
                        return Ok(Some((bytes, permit)));
                    }
                    // Not on the threads of `RUNTIME`: a write waits for the disk, and all the other reads would wait with it.
                    let write = tokio::task::spawn_blocking(move || {
                        // The permit counts the bytes until the end of the write.
                        let _permit = permit;
                        dirty::write(&local, &bytes, base + range.start)
                    });
                    write.await.map_err(io::Error::other)?.map(|()| None)
                };
                let _ = done.send(copy.await);
            });
            result
        };
        let end = |r: &Range<usize>, result: std::sync::mpsc::Receiver<io::Result<Option<Held>>>| {
            // Not in the task: the patch can wait for other reads. Its bytes keep their permit until the write.
            let Some((mut bytes, _permit)) = result.recv().unwrap_or_else(|e| Err(io::Error::other(e)))? else { return Ok(()) };
            let start = self.bytes_of(r).start;
            self.patch.as_ref().map_or(Ok(()), |patch| patch(start, &mut bytes))?;
            dirty::write_tile(&self.local, &bytes, (self.base + start) as u64)
        };
        if self.patch.is_some() {
            // One after the other: a run that waits for a permit must not wait for the next run, which has one.
            return runs.iter().map(|r| end(r, start(r))).collect();
        }
        let tasks: Vec<_> = runs.iter().map(start).collect();
        tasks.into_iter().zip(runs).map(|(t, r)| end(r, t)).collect()
    }

    /// Writes the `.done` file: the next start does not copy this file again.
    fn finish(&self, done: &Path) -> io::Result<()> {
        self.local.sync_all()?;
        File::create(done)?;
        _ = std::fs::remove_file(&self.at);
        Ok(())
    }
}

/// Copies the full file. It stops when nothing uses the file, after a Swap.
/// It calls `before` before each step.
fn fill(file: &Weak<RemoteFile>, before: fn()) -> io::Result<()> {
    // Small steps: a query that needs one of these Blocks does not wait for the full file.
    let step = 4 * READ * BLOCK;
    for start in (0..).step_by(step) {
        before();
        let Some(f) = file.upgrade() else { break };
        if start >= f.len() {
            // Not from `map`: its reads are for random positions, and slow for a full file.
            let (mut hash, mut block) = (Sha256::new(), vec![0; BLOCK]);
            for at in (0..f.len()).step_by(BLOCK) {
                let part = &mut block[..BLOCK.min(f.len() - at)];
                f.local.read_exact_at(part, (f.base + at) as u64)?;
                hash.update(part);
            }
            // The next copy reads all the Blocks again.
            f.body.entry.check_hash(&format!("{} in {}", f.at.with_extension("").display(), f.body.source.key), hash).inspect_err(|_| {
                _ = std::fs::remove_file(&f.at);
                f.blocks.lock().expect("blocks lock").fill(Block::Missing)
            })?;
            f.complete.store(true, Release);
            break;
        }
        pace(step.min(f.len() - start) as u64);
        f.load(start..(start + step).min(f.len()))?;
        // After a stop, the next process continues from here. The check of the full file finds a position that is incorrect.
        if (start + step).is_multiple_of(SAVE) && start + step < f.len() {
            f.local.sync_data()?;
            std::fs::write(&f.at, (start + step).to_string())?;
        }
    }
    Ok(())
}

/// A read-only tantivy `Directory` on a folder of the Artifact.
#[derive(Clone, Debug)]
pub struct RemoteDirectory {
    files: Arc<HashMap<PathBuf, Arc<RemoteFile>>>,
    local: MmapDirectory,
    /// One process per local folder: a second one would cut the files that the first one reads.
    _lock: Arc<File>,
}

impl RemoteDirectory {
    /// An Artifact never changes (`distribution.md` D16), thus a complete local file stays valid.
    fn open(artifact: &Artifact, folder: &str) -> tantivy::Result<RemoteDirectory> {
        let dir = artifact.dir.join(folder);
        std::fs::create_dir_all(&dir)?;
        // A search reads small parts of the files: the system must not read some MB around each one. But a short text reads
        // a value of the `fast` and `fieldnorm` files for each of its thousands of documents: a large read is better there.
        let local = MmapDirectory::open_with_madvice(&dir, tantivy::directory::Advice::Random)?;
        // With a small memory, the pages that the system reads before their use push out the useful ones: some disks read 8 MB each time.
        let columns = if touch::is_enabled() { local.clone() } else { MmapDirectory::open(&dir)? };
        let in_place = match artifact.source.local.as_deref().and_then(Path::parent) {
            Some(parent) => {
                let random = MmapDirectory::open_with_madvice(parent, tantivy::directory::Advice::Random)?;
                Some((if touch::is_enabled() { random.clone() } else { MmapDirectory::open(parent)? }, random))
            }
            None => None,
        };
        let mut files = HashMap::new();
        for (name, entry) in artifact.entries(folder) {
            if name.ends_with(".json") {
                std::fs::write(dir.join(name), artifact.bytes(&format!("{folder}/{name}"))?)?;
                continue;
            }
            let (is_column, path) = (name.ends_with(".fast") || name.ends_with(".fieldnorm"), dir.join(name));
            if let (Some((columns, random)), Some(tar)) = (&in_place, artifact.in_place(&entry)) {
                let file = artifact.file_in_place(if is_column { columns } else { random }, tar, &path, entry)?;
                files.insert(PathBuf::from(name), Arc::new(file));
                continue;
            }
            let parent = if is_column { &columns } else { &local };
            let file = match &artifact.limit {
                Some(limit) => artifact.limited_file(parent, &path, entry, limit)?,
                None => {
                    _ = std::fs::remove_file(with(&path, ".map"));
                    Arc::new(artifact.file(parent, &path, entry)?)
                }
            };
            files.insert(PathBuf::from(name), file);
        }
        if artifact.limit.is_some() {
            // The queries copy the Blocks that they need: all the Pinned parts can be larger than the limit.
            return Ok(RemoteDirectory { files: Arc::new(files), local, _lock: artifact.lock.clone() });
        }
        let pinned = |name: &Path| name.extension().is_some_and(|e| PINNED.iter().any(|p| e == *p));
        let priority = Priority::new();
        files.iter().filter(|(name, f)| pinned(name) && !f.complete.load(Relaxed)).try_for_each(|(_, f)| f.load(0..f.len()))?;
        drop(priority);
        let rest: Vec<_> = files.iter().filter(|(_, f)| !f.complete.load(Relaxed)).map(|(name, f)| (done(&dir.join(name)), Arc::downgrade(f))).collect();
        std::thread::spawn(move || {
            let retry = |step: &dyn Fn() -> io::Result<()>| {
                let mut wait = Duration::from_secs(30);
                while let Err(e) = step() {
                    eprintln!("background copy: {e}");
                    std::thread::sleep(wait);
                    // A file that is incorrect in the Object store must not cost one copy each 30 s.
                    wait = (wait * 2).min(Duration::from_secs(3600));
                }
            };
            rest.iter().for_each(|(_, f)| retry(&|| fill(f, Priority::wait)));
            // The sync of a large file is slow: it must not delay the copy of the other files.
            rest.iter().for_each(|(done, f)| retry(&|| f.upgrade().map_or(Ok(()), |f| f.finish(done))));
        });
        Ok(RemoteDirectory { files: Arc::new(files), local, _lock: artifact.lock.clone() })
    }
}

fn done(path: &Path) -> PathBuf {
    with(path, ".done")
}

fn with(path: &Path, end: &str) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(end);
    p.into()
}

/// Waits for a request of the start. The caller can be in an async function, so the request executes on `RUNTIME`.
fn wait<T: Send + 'static, E: Send + 'static>(f: impl Future<Output = Result<T, E>> + Send + 'static) -> io::Result<T>
where
    io::Error: From<E>,
{
    let (send, recv) = std::sync::mpsc::sync_channel(1);
    RUNTIME.spawn(async move { send.send(f.await) });
    Ok(recv.recv().map_err(io::Error::other)??)
}

fn read_only() -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, "the Index is read-only")
}

impl Directory for RemoteDirectory {
    fn get_file_handle(&self, path: &Path) -> Result<Arc<dyn FileHandle>, OpenReadError> {
        self.files.get(path).map(|f| f.clone() as Arc<dyn FileHandle>).ok_or_else(|| OpenReadError::FileDoesNotExist(path.into()))
    }
    fn exists(&self, path: &Path) -> Result<bool, OpenReadError> {
        Ok(self.files.contains_key(path) || self.local.exists(path)?)
    }
    fn atomic_read(&self, path: &Path) -> Result<Vec<u8>, OpenReadError> {
        self.local.atomic_read(path)
    }
    fn acquire_lock(&self, lock: &Lock) -> Result<DirectoryLock, LockError> {
        self.local.acquire_lock(lock)
    }
    fn watch(&self, callback: WatchCallback) -> tantivy::Result<WatchHandle> {
        self.local.watch(callback)
    }
    fn delete(&self, path: &Path) -> Result<(), DeleteError> {
        Err(DeleteError::IoError { io_error: Arc::new(read_only()), filepath: path.into() })
    }
    fn open_write(&self, path: &Path) -> Result<WritePtr, OpenWriteError> {
        Err(OpenWriteError::IoError { io_error: Arc::new(read_only()), filepath: path.into() })
    }
    fn atomic_write(&self, _: &Path, _: &[u8]) -> io::Result<()> {
        Err(read_only())
    }
    fn sync_directory(&self) -> io::Result<()> {
        Err(read_only())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use object_store::memory::InMemory;
    use tantivy::{
        collector::Count,
        doc,
        query::QueryParser,
        schema::{Schema, TEXT},
    };

    /// For the tests that read a lot: one of them counts `BYTES`.
    pub static COUNTERS: Mutex<()> = Mutex::new(());

    fn source(store: &Arc<dyn ObjectStore>, name: &str) -> Source {
        Source { url: name.into(), store: store.clone(), key: Key::from(name), part: None, local: None }
    }

    fn open(store: &Arc<dyn ObjectStore>, name: &str, cache: &Path) -> Artifact {
        Artifact::with_source(source(store, name), cache).unwrap()
    }

    /// D174: the Index of a `file://` Artifact is not copied, with and without a limit.
    #[test]
    fn a_local_artifact_is_read_in_place() {
        let _one = COUNTERS.lock();
        let dir = tempfile::tempdir().unwrap();
        let mut b = Schema::builder();
        let text = b.add_text_field("text", TEXT);
        std::fs::create_dir(dir.path().join("source")).unwrap();
        let index = Index::create_in_dir(dir.path().join("source"), b.build()).unwrap();
        let mut writer = index.writer_with_num_threads::<tantivy::TantivyDocument>(1, 20_000_000).unwrap();
        (0..1000).for_each(|i| _ = writer.add_document(doc!(text => format!("word{} all", i % 10))).unwrap());
        writer.commit().unwrap();
        let entries = std::fs::read_dir(dir.path().join("source")).unwrap().map(|e| e.unwrap().path());
        let entries = entries.filter(|p| !p.ends_with(".managed.json") && p.extension().is_none_or(|e| e != "lock"));
        let entries = entries.map(|p| (format!("index/{}", p.file_name().unwrap().to_str().unwrap()), Content::File(p))).collect();
        let tar = dir.path().join("a.tar");
        pack(&tar, "2027-W01", entries).unwrap();
        for limit in [None, Some(3 << 20)] {
            let artifact = Artifact::open(&format!("file://{}", tar.display()), &dir.path().join("cache")).unwrap();
            let artifact = if let Some(max) = limit { artifact.with_limit(max) } else { artifact };
            let old = artifact.dir.join("index");
            std::fs::create_dir_all(&old).unwrap();
            let name = artifact.entries("index").find(|(n, _)| n.ends_with(".idx")).unwrap().0.to_owned();
            std::fs::write(old.join(&name), "an old copy").unwrap();
            let index = artifact.index("index").unwrap();
            let query = QueryParser::for_index(&index, vec![text]).parse_query("word3").unwrap();
            assert_eq!(index.reader().unwrap().searcher().search(&query, &Count).unwrap(), 100);
            assert!(artifact.is_copied("index"));
            let copies = std::fs::read_dir(&old).unwrap().map(|e| e.unwrap()).filter(|e| e.path().extension().is_none_or(|e| e != "json"));
            let copies: Vec<_> = copies.map(|e| (e.file_name(), e.metadata().unwrap().len())).filter(|(_, size)| *size > 0).collect();
            assert_eq!(copies, []);
            let artifact = Arc::new(artifact);
            assert!(warm_files(std::slice::from_ref(&artifact), u64::MAX).unwrap() > 0);
        }
        let artifact = Artifact::open(&format!("file://{}", tar.display()), &dir.path().join("cache")).unwrap();
        let last = artifact.manifest.entries.values().map(|e| e.offset).max().unwrap();
        File::options().write(true).open(&tar).unwrap().set_len(last).unwrap();
        assert!(artifact.index("index").is_err());
    }

    #[test]
    fn artifact_blocks_restart_and_failure() {
        let _one = COUNTERS.lock();
        let dir = std::env::temp_dir().join(format!("geo-storage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (index_dir, cache) = (dir.join("source"), dir.join("cache"));
        std::fs::create_dir_all(&index_dir).unwrap();
        let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
        let put = |name: &str, entries: Vec<(String, Content)>| {
            let tar = dir.join(name);
            pack(&tar, name, entries).unwrap();
            RUNTIME.block_on(store.put(&Key::from(name), std::fs::read(&tar).unwrap().into())).unwrap();
            tar
        };

        let mut schema = Schema::builder();
        let name = schema.add_text_field("name", TEXT);
        let index = Index::create_in_dir(&index_dir, schema.build()).unwrap();
        let mut w = index.writer_with_num_threads(1, 20_000_000).unwrap();
        w.add_document(doc!(name => "rue de la gare")).unwrap();
        w.add_document(doc!(name => "place de la gare")).unwrap();
        w.commit().unwrap();
        let bytes: Vec<u8> = (0..20 * BLOCK + 123).map(|i| (i / 7) as u8).collect();
        let mut entries: Vec<_> = std::fs::read_dir(&index_dir)
            .unwrap()
            .flatten()
            .map(|f| (format!("index/a/{}", f.file_name().to_str().unwrap()), Content::File(f.path())))
            .filter(|(n, _)| !n.ends_with(".lock"))
            .collect();
        entries.push(("data/a.idx".into(), Content::Bytes(bytes.clone())));
        entries.push(("model/x/y.dat".into(), Content::Bytes(vec![7; 600])));
        let tar = put("one", entries);

        // A standard tar reader gives the same entries at the same positions.
        let artifact = open(&store, "one", &cache);
        let mut archive = tar::Archive::new(File::open(tar).unwrap());
        let found: BTreeMap<String, (u64, u64)> = archive
            .entries()
            .unwrap()
            .map(|e| e.unwrap())
            .map(|e| (e.path().unwrap().to_str().unwrap().to_owned(), (e.raw_file_position(), e.size())))
            .filter(|(n, _)| n != "manifest.json")
            .collect();
        assert_eq!(found, artifact.manifest.entries.iter().map(|(n, e)| (n.clone(), (e.offset, e.size))).collect());

        // A tantivy Index gives the same result from the Object store.
        let remote = artifact.index("index/a").unwrap();
        let q = QueryParser::for_index(&remote, vec![name]).parse_query("gare").unwrap();
        assert_eq!(remote.reader().unwrap().searcher().search(&q, &Count).unwrap(), 2);
        assert_eq!(std::fs::read(artifact.folder("model").unwrap().join("x/y.dat")).unwrap(), vec![7; 600]);

        // Reads in parallel, on Blocks that are not aligned, give the bytes of the entry.
        let d = RemoteDirectory::open(&artifact, "data").unwrap();
        let f = d.files[Path::new("a.idx")].clone();
        std::thread::scope(|s| {
            for i in 0..8 {
                let (f, bytes) = (&f, &bytes);
                s.spawn(move || {
                    let r = i * BLOCK + 5..(i + 12) * BLOCK + 130;
                    assert!(f.read_bytes(r.clone()).unwrap().as_slice() == &bytes[r]);
                });
            }
        });
        while !done(&artifact.dir.join("data/a.idx")).exists() {
            std::thread::sleep(Duration::from_millis(5));
        }
        // A second process cannot use the same folder.
        assert!(Artifact::with_source(source(&store, "one"), &cache).is_err());

        // A failed read gives an error and the flag for the `503`, then a later read can succeed.
        let mut absent = RemoteFile {
            body: packed::Body::new(source(&store, "absent"), Entry { offset: 0, ..f.body.entry.clone() }, None),
            at: dir.join("absent.at"),
            base: 0,
            local: f.local.clone(),
            map: f.map.clone(),
            blocks: Mutex::new(vec![Block::Missing; 21]),
            changed: Condvar::new(),
            complete: AtomicBool::new(false),
            limited: None,
            cuts: Vec::new(),
            patch: None,
        };
        assert!(!take_failure());
        assert!(absent.read_bytes(0..10).is_err());
        assert!(take_failure() && !take_failure());
        assert!(absent.blocks.lock().unwrap().iter().all(|b| *b == Block::Missing));
        // A panic during a copy too: the next reader tries again, and does not wait with no end.
        absent.body = packed::Body::new(source(&store, "one"), f.body.entry.clone(), None);
        absent.patch = Some(Box::new(|_, _| panic!("a test")));
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| absent.read_bytes(0..10))).is_err());
        assert!(absent.blocks.lock().unwrap().iter().all(|b| *b == Block::Missing));

        // After a restart, a complete file needs no Range read.
        let old = artifact.dir.clone();
        drop((artifact, remote, d));
        let artifact = open(&store, "one", &cache);
        let d = RemoteDirectory::open(&artifact, "data").unwrap();
        assert!(d.files[Path::new("a.idx")].complete.load(Relaxed));

        // Other bytes than the ones of the Manifest are refused, in memory and in a file.
        let mut wrong = std::fs::read(dir.join("one")).unwrap();
        let at = |n: &str| artifact.manifest.entries[n].offset as usize;
        wrong[at("data/a.idx") + 3 * BLOCK] ^= 1;
        wrong[at("model/x/y.dat")] ^= 1;
        RUNTIME.block_on(store.put(&Key::from("wrong"), wrong.into())).unwrap();
        let bad = open(&store, "wrong", &dir.join("wrong"));
        for n in ["data", "model"] {
            assert_eq!(bad.folder(n).unwrap_err().kind(), io::ErrorKind::InvalidData);
        }
        assert!(bad.small_files("data/a.idx").is_err());
        let small = artifact.small_files("data/a.idx").unwrap();
        assert_eq!((small.len(), &small["model/x/y.dat"]), (artifact.manifest.entries.len() - 1, &vec![7; 600]));
        assert!(small.iter().all(|(name, bytes)| artifact.bytes(name).unwrap() == *bytes));
        assert!(bad.bytes("model/x/y.dat").is_err() && artifact.bytes("model/x/y.dat").is_ok());
        assert!(!done(&bad.dir.join("data/a.idx")).exists());

        // After a stop, the copy continues: the first Blocks of the Object store, which are incorrect here, are not read again.
        let resumed = dir.join("resumed");
        let data = resumed.join(&artifact.manifest.sha256).join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("a.idx"), &bytes[..10 * BLOCK]).unwrap();
        std::fs::write(data.join("a.idx.at"), (10 * BLOCK).to_string()).unwrap();
        open(&store, "wrong", &resumed).folder("data").unwrap();
        assert!(std::fs::read(data.join("a.idx")).unwrap() == bytes && !data.join("a.idx.at").exists());

        // An Artifact in parts gives the same bytes, also for a read across more than two parts.
        let part = BLOCK / 3 + 11;
        for (i, p) in std::fs::read(dir.join("one")).unwrap().chunks(part).enumerate() {
            std::fs::write(dir.join(format!("one.{i:03}")), p).unwrap();
        }
        let parts = Artifact::open(&format!("file://{}/one#part={part}", dir.display()), &dir.join("parts")).unwrap();
        assert!(std::fs::read(parts.folder("data").unwrap().join("a.idx")).unwrap() == bytes);
        assert!(Artifact::open(&format!("file://{}/one#part=0", dir.display()), &dir.join("parts")).is_err());

        // Two entries in one file, each at its position. A second process continues the copy, and does not touch the other entry.
        let (all, len) = (dir.join("all.part"), bytes.len() as u64);
        let (first, size) = (4096, 4096 + len + 512);
        artifact.copy_to("model/x/y.dat", &all, 0, size).unwrap();
        std::fs::write(dir.join("all.part.4096.at"), BLOCK.to_string()).unwrap();
        File::options().write(true).open(&all).unwrap().write_all_at(&bytes[..BLOCK], first).unwrap();
        let before = BYTES.load(Relaxed);
        artifact.copy_to("data/a.idx", &all, first, size).unwrap();
        assert_eq!(BYTES.load(Relaxed) - before, len - BLOCK as u64);
        artifact.copy_to("data/a.idx", &all, first, size).unwrap();
        assert_eq!(BYTES.load(Relaxed) - before, len - BLOCK as u64);
        let all = std::fs::read(&all).unwrap();
        assert!(all[..600] == [7; 600] && all[4096..4096 + bytes.len()] == bytes && all.len() as u64 == size);

        // A name that goes out of the cache is refused.
        let evil = std::fs::read(dir.join("one")).unwrap();
        let at = evil.windows(10).position(|w| w == b"data/a.idx").unwrap();
        let evil = [&evil[..at], b"../../.idx", &evil[at + 10..]].concat();
        RUNTIME.block_on(store.put(&Key::from("evil"), evil.into())).unwrap();
        assert!(Artifact::with_source(source(&store, "evil"), &dir.join("evil")).is_err());

        // A new Artifact deletes the folder of the old one when no process uses it. Other folders stay.
        std::fs::create_dir(cache.join("photos")).unwrap();
        put("two", vec![("data/b.idx".into(), Content::Bytes(vec![1]))]);
        drop(open(&store, "two", &cache));
        assert!(old.exists());
        drop((artifact, d));
        drop(open(&store, "two", &cache));
        delete_old(&cache);
        assert!(!old.exists() && cache.join("photos").exists());

        // D192: with no network, the Cache gives the Manifest and the small entries of this URL only.
        let two = open(&store, "two", &cache);
        let bytes = two.bytes("data/b.idx").unwrap();
        assert_eq!(two.kept_range("data/b.idx", 0..1).unwrap(), bytes);
        drop(two);
        let closed = |name: &str| {
            let (store, key) = new_client(&url::Url::parse("http://127.0.0.1:1/two").unwrap(), Duration::from_secs(1), Duration::from_secs(1)).unwrap();
            Artifact::with_source(Source { url: name.into(), store, key, part: None, local: None }, &cache)
        };
        assert_eq!(closed("two").unwrap().bytes("data/b.idx").unwrap(), bytes);
        assert!(closed("one").is_err());
        // A damaged copy is not used.
        let two = closed("two").unwrap();
        assert_eq!(two.kept_range("data/b.idx", 0..1).unwrap(), bytes);
        for name in ["b.idx", "b.idx.0-1"] {
            std::fs::write(two.dir.join(".kept/data").join(name), [2; 33]).unwrap();
        }
        assert!(two.bytes("data/b.idx").is_err() && two.kept_range("data/b.idx", 0..1).is_err());
        drop(two);

        // The same for a PMTiles file, alone and next to small files. Only its Map tiles need the network.
        let map = pmtiles::sample(&[((0, 0, 0), b"world")], r#"{"attribution":"OSM"}"#);
        RUNTIME.block_on(store.put(&Key::from("m.pmtiles"), map.clone().into())).unwrap();
        put("map", vec![("styles/x.json".into(), Content::Bytes(b"{}".to_vec())), (pmtiles::MAP.into(), Content::Bytes(map))]);
        for name in ["m.pmtiles", "map"] {
            let read = |a: &Artifact| (a.small_files(pmtiles::MAP).unwrap(), a.pmtiles().unwrap().unwrap());
            let (files, map) = read(&open(&store, name, &cache));
            assert!(map.tile(0, 0, 0).unwrap().is_some());
            let (kept_files, kept) = read(&closed(name).unwrap());
            assert_eq!((kept_files, &kept.metadata, &kept.version), (files, &map.metadata, &map.version));
            assert!(kept.tile(0, 0, 0).is_err());
        }
        // The start of a file that is not correct does not stay in the Cache.
        RUNTIME.block_on(store.put(&Key::from("bad.pmtiles"), vec![b'x'; 200].into())).unwrap();
        let bad = open(&store, "bad.pmtiles", &cache);
        assert!(bad.pmtiles().is_err() && !bad.dir.join(".kept/tiles").exists());
        drop(bad);

        // A Channel gives an Artifact next to its folder.
        std::fs::create_dir(dir.join("channels")).unwrap();
        std::fs::write(dir.join("channels/prod.json"), r#"{"artifact": "artifacts/geo.tar"}"#).unwrap();
        let root = format!("file://{}", dir.display());
        assert_eq!(resolve(&format!("{root}/channels/prod.json")).unwrap().0, format!("{root}/artifacts/geo.tar"));
        std::fs::write(dir.join("channels/parts.json"), r#"{"artifact": "week/geo.tar#part=9", "date": "2026-12-21T13:51:30Z"}"#).unwrap();
        assert_eq!(resolve(&format!("{root}/channels/parts.json")).unwrap(), (format!("{root}/week/geo.tar#part=9"), "2026-12-21T13:51:30Z".into()));
        assert_eq!(resolve("s3://b/geo.tar").unwrap().0, "s3://b/geo.tar");
        let parts = format!("{root}/channels/parts.json");
        assert!(last_channel(&parts, &cache).is_none());
        let now = resolve_and_keep(&parts, &cache).unwrap();
        std::fs::remove_file(dir.join("channels/parts.json")).unwrap();
        assert!(resolve_and_keep(&parts, &cache).is_err() && last_channel(&parts, &cache) == Some(now));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_requests_wait_for_the_memory() {
        let mb = |n: u64| n << 20;
        let mut w = Working::default();
        // 200 MB for the process, 100 MB with no request.
        assert_eq!((0..20).filter(|_| w.enter(mb(100), mb(300))).count(), 8);
        w.count = 3;
        assert!(w.enter(mb(180), mb(300)) && !w.enter(mb(190), mb(300)));
        // One request executes, also with no memory.
        w.count = 0;
        assert!(w.enter(mb(290), mb(300)) && !w.enter(mb(290), mb(300)));
        // A refusal gives nothing back, and it does not block.
        let first = Room::take().unwrap();
        WORKING.lock().unwrap().idle = u64::MAX / 2;
        assert!(Room::take().is_none());
        drop(first);
        assert_eq!(WORKING.lock().unwrap().count, 0);
    }

    #[test]
    fn the_copies_share_one_speed() {
        let (mut next, now) = (None, std::time::Instant::now());
        let waits: Vec<_> = (0..3).map(|_| turn(&mut next, now, 40, 20).as_secs()).collect();
        assert_eq!(waits, [0, 2, 4]);
        // After a pause, the copies do not go faster.
        let later = now + Duration::from_secs(60);
        assert_eq!([0, 1].map(|_| turn(&mut next, later, 40, 20).as_secs()), [0, 2]);
        // The next copy starts after 4 s. A write of 1 s changes nothing, and a write of 5 s adds a wait.
        pause(&mut next, later, Duration::from_secs(1));
        assert_eq!(turn(&mut next, later, 0, 20).as_secs(), 4);
        pause(&mut next, later, Duration::from_secs(5));
        assert_eq!(turn(&mut next, later, 0, 20).as_secs(), 15);
    }

    #[test]
    fn credentials_of_a_server_and_of_a_bucket() {
        let text = r#"{ "https://host": { "Authorization": "Bearer s3cret" }, "s3://b": { "AWS_ACCESS_KEY_ID": "id" } }"#;
        let of = |u: &str| credentials_of(&url::Url::parse(u).unwrap(), text).unwrap().map(|c| c.into_values().next().unwrap());
        assert_eq!(of("https://host/channels/fr.json").as_deref(), Some("Bearer s3cret"));
        assert_eq!(of("s3://b/a.tar").as_deref(), Some("id"));
        assert!(["https://other/a", "https://host:8443/a", "http://host/a", "s3://c/a.tar"].iter().all(|u| of(u).is_none()));
        let url = url::Url::parse("https://host/a").unwrap();
        for wrong in [r#"{ "https://host": "s3cret" }"#, r#"{ "http://host": {} }"#, r#"{ "https://bob:s3cret@host": {} }"#, r#"{ "https://host/s": {} }"#] {
            assert!(!credentials_of(&url, wrong).unwrap_err().to_string().contains("s3cret"));
        }
        let all = headers(BTreeMap::from([("X-Api-Key".into(), "s3cret".into())])).unwrap();
        assert!(all.contains_key("x-api-key") && !format!("{all:?}").contains("s3cret"));
        assert!(headers(BTreeMap::from([("a b".into(), "s3cret".into())])).is_err_and(|e| !e.to_string().contains("s3cret")));
    }

    #[test]
    fn a_password_in_the_url() {
        let of = |u: &str| basic(&url::Url::parse(u).unwrap()).map(|v| v.to_str().unwrap().to_owned());
        // `bob:s3cr#t/x`
        assert_eq!(of("https://bob:s3cr%23t%2Fx@host/m.pmtiles").unwrap(), "Basic Ym9iOnMzY3IjdC94");
        // Without TLS, the password is not secret on the network.
        assert!(of("https://host/m.pmtiles").is_none() && of("http://bob:x@host/m.pmtiles").is_none());
        assert_eq!(shown("https://bob:s3cr%23t@host/m.pmtiles#part=9"), "https://***@host/m.pmtiles#part=9");
        assert_eq!(shown("s3://bucket/m.pmtiles"), "s3://bucket/m.pmtiles");
    }
}
