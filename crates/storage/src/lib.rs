//! Reads an Index from the Object store (`docs/architecture/storage.md`, D11).
//!
//! Each Index file has a local sparse file with the same size. A read copies the missing Blocks from the Object store into
//! this file, then gives the `mmap` of the file. Thus tantivy gets its large arrays in one piece, with no copy. A thread
//! copies the rest of the files in the background.

use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::ops::Range;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::{Acquire, Relaxed, Release}};
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::time::Duration;

use futures::TryStreamExt;
use object_store::{ObjectStore, ObjectStoreExt, path::Path as Key};
use tantivy::directory::error::{DeleteError, LockError, OpenReadError, OpenWriteError};
use tantivy::directory::{Directory, DirectoryLock, FileHandle, Lock, MmapDirectory, OwnedBytes, WatchCallback, WatchHandle, WritePtr};
use tantivy::{HasLen, Index};

/// The best size of the benchmark (journal `2026-12-13-blocks-mode-prototype.md`).
const BLOCK: usize = 1 << 20;
/// The largest Range read, in Blocks. A longer read becomes some Range reads in parallel.
const READ: usize = 8;
/// The Range reads in parallel, for all the files.
static READS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(16);
/// The Pinned parts (D13): each query reads them.
const PINNED: [&str; 3] = ["term", "fast", "fieldnorm"];

/// The Range reads come from blocking code, so they have their own runtime.
static RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread().worker_threads(4).thread_name("geo-s3").enable_all().build().expect("tokio runtime")
});

pub static RANGE_READS: AtomicU64 = AtomicU64::new(0);
pub static BYTES: AtomicU64 = AtomicU64::new(0);

thread_local!(static FAILED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

/// True if a read on this thread failed since the last call. The query code drops the errors of tantivy, so the server
/// asks here if the response must be `503`.
pub fn take_failure() -> bool {
    FAILED.take()
}

/// Opens the Index in a local folder, or at an `s3://` or `file://` URL with its local copy in `cache`.
pub fn open(location: &str, cache: &Path) -> tantivy::Result<Index> {
    if !location.contains("://") {
        return Index::open_in_dir(location);
    }
    let url = url::Url::parse(location).map_err(io::Error::other)?;
    let (store, prefix): (Arc<dyn ObjectStore>, Key) = if url.scheme() == "s3" {
        let retry = object_store::RetryConfig { max_retries: 3, retry_timeout: Duration::from_secs(10), ..Default::default() };
        let s3 = object_store::aws::AmazonS3Builder::from_env()
            .with_url(location)
            .with_retry(retry)
            .with_skip_signature(std::env::var_os("AWS_ACCESS_KEY_ID").is_none());
        (Arc::new(s3.build().map_err(io::Error::other)?), Key::from_url_path(url.path()).map_err(io::Error::other)?)
    } else {
        let (store, prefix) = object_store::parse_url(&url).map_err(io::Error::other)?;
        (store.into(), prefix)
    };
    let dir = cache.join(url.host_str().unwrap_or("local")).join(prefix.as_ref());
    Index::open(RemoteDirectory::open(store, &prefix, &dir)?)
}

/// The state of one Block in the local file.
#[derive(Clone, Copy, PartialEq)]
enum Block {
    Missing,
    Loading,
    Ready,
}

struct RemoteFile {
    store: Arc<dyn ObjectStore>,
    key: Key,
    local: Arc<File>,
    map: Arc<dyn FileHandle>,
    blocks: Mutex<Vec<Block>>,
    changed: Condvar,
    complete: AtomicBool,
}

impl std::fmt::Debug for RemoteFile {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "RemoteFile({})", self.key)
    }
}

impl HasLen for RemoteFile {
    fn len(&self) -> usize {
        self.map.len()
    }
}

impl FileHandle for RemoteFile {
    fn read_bytes(&self, range: Range<usize>) -> io::Result<OwnedBytes> {
        if !self.complete.load(Acquire) {
            // The other requests of this worker thread go to another thread during the wait.
            let on_worker = tokio::runtime::Handle::try_current().is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread);
            let load = || self.load(range.clone());
            (if on_worker { tokio::task::block_in_place(load) } else { load() }).inspect_err(|e| {
                if !FAILED.replace(true) {
                    eprintln!("read of {}: {e}", self.key);
                }
            })?;
        }
        self.map.read_bytes(range)
    }
}

impl RemoteFile {
    /// Copies the missing Blocks of the range. Two threads never copy the same Block.
    fn load(&self, range: Range<usize>) -> io::Result<()> {
        let want = range.start / BLOCK..range.end.div_ceil(BLOCK);
        let mut blocks = self.blocks.lock().expect("blocks lock");
        loop {
            let mut runs: Vec<Range<usize>> = Vec::new();
            for i in want.clone().filter(|i| blocks[*i] == Block::Missing) {
                match runs.last_mut() {
                    Some(r) if r.end == i && r.len() < READ => r.end += 1,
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
            let results = self.copy(&runs);
            blocks = self.blocks.lock().expect("blocks lock");
            for (r, result) in runs.iter().zip(&results) {
                blocks[r.clone()].fill(if result.is_ok() { Block::Ready } else { Block::Missing });
            }
            self.changed.notify_all();
            results.into_iter().collect::<io::Result<()>>()?;
        }
    }

    fn copy(&self, runs: &[Range<usize>]) -> Vec<io::Result<()>> {
        let tasks: Vec<_> = runs
            .iter()
            .map(|r| {
                let (store, key, local) = (self.store.clone(), self.key.clone(), self.local.clone());
                let range = (r.start * BLOCK) as u64..(r.end * BLOCK).min(self.len()) as u64;
                let (done, result) = std::sync::mpsc::sync_channel(1);
                RUNTIME.spawn(async move {
                    let copy = async {
                        let _permit = READS.acquire().await.map_err(io::Error::other)?;
                        let bytes = store.get_range(&key, range.clone()).await?;
                        if bytes.len() as u64 != range.end - range.start {
                            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
                        }
                        RANGE_READS.fetch_add(1, Relaxed);
                        BYTES.fetch_add(bytes.len() as u64, Relaxed);
                        local.write_all_at(&bytes, range.start)
                    };
                    let _ = done.send(copy.await);
                });
                result
            })
            .collect();
        tasks.into_iter().map(|t| t.recv().unwrap_or_else(|e| Err(io::Error::other(e)))).collect()
    }

    /// Copies the full file.
    fn fill(&self) -> io::Result<()> {
        // Small steps: a query that needs one of these Blocks does not wait for the full file.
        for start in (0..self.len()).step_by(4 * READ * BLOCK) {
            self.load(start..(start + 4 * READ * BLOCK).min(self.len()))?;
        }
        self.complete.store(true, Release);
        Ok(())
    }

    /// Writes the `.done` file: the next start does not copy this file again.
    fn finish(&self, done: &Path) -> io::Result<()> {
        self.local.sync_all()?;
        File::create(done).map(|_| ())
    }
}

/// A read-only tantivy `Directory` on a folder of the Object store.
#[derive(Clone, Debug)]
pub struct RemoteDirectory {
    files: Arc<HashMap<PathBuf, Arc<RemoteFile>>>,
    local: MmapDirectory,
    /// One process per local folder: a second one would cut the files that the first one reads.
    _lock: Arc<File>,
}

impl RemoteDirectory {
    /// `dir` is the local folder of this Index. An object never changes (`distribution.md` D16), thus a complete local file
    /// stays valid.
    pub fn open(store: Arc<dyn ObjectStore>, prefix: &Key, dir: &Path) -> tantivy::Result<RemoteDirectory> {
        std::fs::create_dir_all(dir)?;
        let lock = File::create(dir.join(".lock"))?;
        lock.try_lock().map_err(|e| io::Error::other(format!("{}: in use by another process: {e}", dir.display())))?;
        let local = MmapDirectory::open(dir)?;
        let objects: Vec<_> = {
            let (store, prefix) = (store.clone(), prefix.clone());
            wait(async move { store.list(Some(&prefix)).try_collect().await })?
        };
        let mut files = HashMap::new();
        for o in objects {
            let name = PathBuf::from(o.location.filename().unwrap_or_default());
            let path = dir.join(&name);
            match name.extension().and_then(|e| e.to_str()) {
                Some("json") => {
                    let (store, key) = (store.clone(), o.location.clone());
                    std::fs::write(&path, wait(async move { store.get(&key).await?.bytes().await })?)?;
                }
                Some("lock") | None => {}
                Some(_) => {
                    let complete = done(&path).exists() && path.metadata().is_ok_and(|m| m.len() == o.size);
                    if !complete && done(&path).exists() {
                        // Else, after a crash, the next start takes a partial file for a complete one.
                        std::fs::remove_file(done(&path))?;
                    }
                    let file = File::options().write(true).create(true).truncate(!complete).open(&path)?;
                    file.set_len(o.size)?;
                    let map = local.get_file_handle(&name)?;
                    let state = if complete { Block::Ready } else { Block::Missing };
                    files.insert(
                        name,
                        Arc::new(RemoteFile {
                            store: store.clone(),
                            key: o.location,
                            local: Arc::new(file),
                            blocks: Mutex::new(vec![state; map.len().div_ceil(BLOCK)]),
                            map,
                            changed: Condvar::new(),
                            complete: AtomicBool::new(complete),
                        }),
                    );
                }
            }
        }
        let pinned = |name: &Path| name.extension().is_some_and(|e| PINNED.iter().any(|p| e == *p));
        for (_, f) in files.iter().filter(|(name, f)| pinned(name) && !f.complete.load(Relaxed)) {
            f.load(0..f.len())?;
        }
        let rest: Vec<_> = files.iter().filter(|(_, f)| !f.complete.load(Relaxed)).map(|(name, f)| (done(&dir.join(name)), f.clone())).collect();
        std::thread::spawn(move || {
            let retry = |f: &RemoteFile, step: &dyn Fn() -> io::Result<()>| {
                while let Err(e) = step() {
                    eprintln!("background copy of {}: {e}", f.key);
                    std::thread::sleep(Duration::from_secs(30));
                }
            };
            rest.iter().for_each(|(_, f)| retry(f, &|| f.fill()));
            // The sync of a large file is slow: it must not delay the copy of the other files.
            rest.iter().for_each(|(done, f)| retry(f, &|| f.finish(done)));
        });
        Ok(RemoteDirectory { files: Arc::new(files), local, _lock: Arc::new(lock) })
    }
}

fn done(path: &Path) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(".done");
    p.into()
}

/// Waits for a request of the start. The caller can be in an async function, so the request executes on `RUNTIME`.
fn wait<T: Send + 'static>(f: impl Future<Output = object_store::Result<T>> + Send + 'static) -> io::Result<T> {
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
mod tests {
    use super::*;
    use object_store::memory::InMemory;
    use tantivy::{collector::Count, doc, query::QueryParser, schema::{Schema, TEXT}};

    fn file(store: &Arc<dyn ObjectStore>, dir: &Path) -> Arc<RemoteFile> {
        let d = RemoteDirectory::open(store.clone(), &Key::from("i"), dir).unwrap();
        d.files[Path::new("a.idx")].clone()
    }

    #[test]
    fn index_blocks_restart_and_failure() {
        let dir = std::env::temp_dir().join(format!("geo-storage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
        let put = |name: String, bytes: Vec<u8>| RUNTIME.block_on(store.put(&Key::from(name), bytes.into())).unwrap();

        // A tantivy Index gives the same result from the Object store.
        let source = dir.join("source");
        std::fs::create_dir_all(&source).unwrap();
        let mut schema = Schema::builder();
        let name = schema.add_text_field("name", TEXT);
        let index = Index::create_in_dir(&source, schema.build()).unwrap();
        let mut w = index.writer_with_num_threads(1, 20_000_000).unwrap();
        w.add_document(doc!(name => "rue de la gare")).unwrap();
        w.add_document(doc!(name => "place de la gare")).unwrap();
        w.commit().unwrap();
        for f in std::fs::read_dir(&source).unwrap().flatten() {
            put(format!("idx/{}", f.file_name().to_str().unwrap()), std::fs::read(f.path()).unwrap());
        }
        let remote = Index::open(RemoteDirectory::open(store.clone(), &Key::from("idx"), &dir.join("idx")).unwrap()).unwrap();
        let q = QueryParser::for_index(&remote, vec![name]).parse_query("gare").unwrap();
        assert_eq!(remote.reader().unwrap().searcher().search(&q, &Count).unwrap(), 2);

        // Reads in parallel, on Blocks that are not aligned, give the bytes of the object.
        let bytes: Vec<u8> = (0..20 * BLOCK + 123).map(|i| (i / 7) as u8).collect();
        put("i/a.idx".into(), bytes.clone());
        let f = file(&store, &dir.join("i"));
        std::thread::scope(|s| {
            for i in 0..8 {
                let (f, bytes) = (&f, &bytes);
                s.spawn(move || {
                    let r = i * BLOCK + 5..(i + 12) * BLOCK + 130;
                    assert!(f.read_bytes(r.clone()).unwrap().as_slice() == &bytes[r]);
                });
            }
        });
        while !done(&dir.join("i/a.idx")).exists() {
            std::thread::sleep(Duration::from_millis(5));
        }
        // After a restart, the complete file needs no Range read. The object is not necessary.
        let reopened = file(&store, &dir.join("i"));
        assert!(reopened.complete.load(Relaxed));
        // An object with another size is copied again.
        put("i/a.idx".into(), vec![1; 10]);
        let changed = file(&store, &dir.join("i"));
        assert!(changed.read_bytes(0..10).unwrap().as_slice() == [1; 10]);
        put("i/a.idx".into(), bytes);

        // A failed read gives an error and the flag for the `503`, then a later read can succeed.
        let part = RemoteFile { store: store.clone(), key: Key::from("absent"), local: f.local.clone(), map: f.map.clone(), blocks: Mutex::new(vec![Block::Missing; 21]), changed: Condvar::new(), complete: AtomicBool::new(false) };
        assert!(!take_failure());
        assert!(part.read_bytes(0..10).is_err());
        assert!(take_failure() && !take_failure());
        assert!(part.blocks.lock().unwrap().iter().all(|b| *b == Block::Missing));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
