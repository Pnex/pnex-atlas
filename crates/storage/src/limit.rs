//! `PNEX_ATLAS_CACHE_SIZE` (D108): the largest size of the Blocks of the Index in the Cache. When the Cache is full, the server
//! removes the Blocks that no query read for the longest time: it makes a hole in the sparse file.
//!
//! The queries read the `mmap` of the file, and a hole gives zeros with no error. Thus each read pins its Blocks until the
//! last use of its bytes, and a pinned Block stays.

use super::*;
use std::collections::VecDeque;

/// The size that each Linux disk reads in one time.
const AHEAD: usize = 128 << 10;

/// The longest wait for the Blocks of other queries.
const SPACE: Duration = Duration::from_secs(3);

pub(crate) struct Limit {
    max: u64,
    used: AtomicU64,
    /// The Blocks in the Cache. The next one to remove is at the front.
    queue: Mutex<VecDeque<(Weak<RemoteFile>, usize)>>,
    /// After `save`, the files must not change.
    stopped: AtomicBool,
}

/// The part of a `RemoteFile` with a limit.
pub(crate) struct Limited {
    limit: Arc<Limit>,
    me: Weak<RemoteFile>,
    path: PathBuf,
    /// For each Block: the number of reads in use, and whether a query read it since the last look of `make_space`.
    uses: Arc<Mutex<Vec<(u32, bool)>>>,
}

pub(crate) struct Pin {
    uses: Arc<Mutex<Vec<(u32, bool)>>>,
    blocks: Range<usize>,
    /// The file stays open while its bytes are in use.
    _file: Option<Arc<RemoteFile>>,
}

impl Pin {
    pub(crate) fn file(&self) -> Weak<RemoteFile> {
        self._file.as_ref().map_or_else(Weak::new, Arc::downgrade)
    }
}

impl Limited {
    pub(crate) fn max(&self) -> u64 {
        self.limit.max
    }
}

impl Drop for Pin {
    fn drop(&mut self) {
        self.uses.lock().expect("uses lock")[self.blocks.clone()].iter_mut().for_each(|u| u.0 -= 1);
    }
}

pub(crate) struct Pinned {
    pub bytes: OwnedBytes,
    pub _pin: Pin,
}

impl std::ops::Deref for Pinned {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}

// SAFETY: the address of the bytes is the one of `OwnedBytes`, which is stable.
unsafe impl stable_deref_trait::StableDeref for Pinned {}

/// `64GiB`, `64Gi`, `64GB`, `64G` or a number of bytes.
pub(crate) fn size(text: &str) -> Option<u64> {
    let text = text.trim();
    let digits = text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len());
    let unit = text[digits..].trim().trim_end_matches('B');
    let base: u64 = if unit.ends_with('i') { 1024 } else { 1000 };
    let power = match unit.trim_end_matches('i') {
        "" if base == 1000 => 0,
        "K" | "k" => 1,
        "M" => 2,
        "G" => 3,
        "T" => 4,
        _ => return None,
    };
    text[..digits].parse::<u64>().ok()?.checked_mul(base.pow(power)).filter(|n| *n > 0)
}

/// One limit for the process.
pub(crate) fn from_env() -> io::Result<Option<Arc<Limit>>> {
    static LIMIT: LazyLock<Result<Option<Arc<Limit>>, String>> = LazyLock::new(|| {
        let Some(text) = std::env::var("PNEX_ATLAS_CACHE_SIZE").ok().filter(|t| !t.is_empty()) else { return Ok(None) };
        if let Some(speed) = std::env::var("PNEX_ATLAS_COPY_SPEED").ok().filter(|t| !t.is_empty() && size(t).is_none()) {
            return Err(format!("PNEX_ATLAS_COPY_SPEED={speed}: not a size for one second, for example 20MB"));
        }
        let max = size(&text).ok_or_else(|| format!("PNEX_ATLAS_CACHE_SIZE={text}: not a size, for example 40GiB"))?;
        eprintln!("the Cache keeps {} MB of the Index", max / 1_000_000);
        Ok(Some(Arc::new(Limit::new(max))))
    });
    LIMIT.clone().map_err(io::Error::other)
}

pub fn is_limited() -> bool {
    from_env().is_ok_and(|l| l.is_some())
}

/// The size of the Blocks in the Cache, and its limit.
pub fn cache() -> Option<(u64, u64)> {
    from_env().ok()?.as_ref().map(|l| (l.used(), l.max))
}

/// Call it at the end of the process: the next one continues with the Blocks of the Cache. After a crash there is no such
/// file, and the next process starts with an empty Cache: the system possibly did not write all the Blocks.
pub fn save() {
    if let Ok(Some(limit)) = from_env() {
        limit.save();
    }
}

impl Limit {
    pub fn new(max: u64) -> Limit {
        Limit { max, used: AtomicU64::new(0), queue: Default::default(), stopped: AtomicBool::new(false) }
    }

    pub fn max(&self) -> u64 {
        self.max
    }

    pub fn used(&self) -> u64 {
        self.used.load(Relaxed)
    }

    /// Puts a file below the limit, with the Blocks that `save` of an earlier process kept.
    pub fn adopt(self: &Arc<Self>, path: &Path, mut file: RemoteFile) -> io::Result<Arc<RemoteFile>> {
        let map = with(path, ".map");
        let saved = std::fs::read(&map).ok();
        // From now on, the files change: these positions are correct for one start only.
        for old in [&map, &done(path), &file.at] {
            if let Err(e) = std::fs::remove_file(old)
                && e.kind() != io::ErrorKind::NotFound
            {
                return Err(e);
            }
        }
        let blocks = file.blocks.get_mut().expect("blocks lock");
        if !file.complete.swap(false, Relaxed) {
            match saved.filter(|s| s.len() == blocks.len()) {
                Some(saved) => blocks.iter_mut().zip(saved).for_each(|(b, s)| *b = if s == 1 { Block::Ready } else { Block::Missing }),
                None => {
                    blocks.fill(Block::Missing);
                    file.punch(0..file.len())?;
                }
            }
        }
        let blocks = file.blocks.get_mut().expect("blocks lock");
        let ready: Vec<usize> = (0..blocks.len()).filter(|i| blocks[*i] == Block::Ready).collect();
        let uses = Arc::new(Mutex::new(vec![(0, false); blocks.len()]));
        let file = Arc::new_cyclic(|me| {
            file.limited = Some(Limited { limit: self.clone(), me: me.clone(), path: path.to_owned(), uses });
            file
        });
        self.used.fetch_add(ready.iter().map(|i| file.block_len(*i)).sum(), Relaxed);
        self.queue.lock().expect("queue lock").extend(ready.into_iter().map(|i| (Arc::downgrade(&file), i)));
        Ok(file)
    }

    /// `try_space`, with a wait for the end of other queries: they give their Blocks back.
    fn make_space(&self, size: u64) -> io::Result<()> {
        let end = std::time::Instant::now() + SPACE;
        loop {
            match self.try_space(size) {
                Err(e) if e.kind() == io::ErrorKind::QuotaExceeded && std::time::Instant::now() < end => std::thread::sleep(Duration::from_millis(20)),
                result => return result,
            }
        }
    }

    /// Removes Blocks until the Cache has space for `size` more bytes, which it reserves.
    fn try_space(&self, size: u64) -> io::Result<()> {
        if self.stopped.load(Relaxed) {
            return Err(io::Error::other("the server stops"));
        }
        self.used.fetch_add(size, Relaxed);
        let mut queue = self.queue.lock().expect("queue lock");
        // The first look at a Block clears its mark, the second one can remove it.
        for _ in 0..2 * queue.len() {
            if self.used() <= self.max {
                break;
            }
            let Some((weak, i)) = queue.pop_front() else { break };
            let Some(file) = weak.upgrade() else { continue };
            match file.remove(i) {
                Ok(true) => _ = self.used.fetch_sub(file.block_len(i), Relaxed),
                Ok(false) => queue.push_back((weak, i)),
                Err(e) => {
                    queue.push_back((weak, i));
                    self.used.fetch_sub(size, Relaxed);
                    return Err(io::Error::new(e.kind(), format!("the disk of the Cache cannot free a part of a file: {e}")));
                }
            }
        }
        if self.used() > self.max {
            self.used.fetch_sub(size, Relaxed);
            return Err(io::Error::new(
                io::ErrorKind::QuotaExceeded,
                format!("PNEX_ATLAS_CACHE_SIZE is too small: the queries in progress use all the {} MB", self.max / 1_000_000),
            ));
        }
        Ok(())
    }

    fn save(&self) {
        self.stopped.store(true, Relaxed);
        let queue = std::mem::take(&mut *self.queue.lock().expect("queue lock"));
        let files: HashMap<_, _> = queue.iter().filter_map(|(f, _)| f.upgrade()).map(|f| (Arc::as_ptr(&f), f)).collect();
        for file in files.values() {
            let map: Vec<u8> = file.blocks.lock().expect("blocks lock").iter().map(|b| (*b == Block::Ready) as u8).collect();
            let path = with(&file.limited.as_ref().expect("a file with a limit").path, ".map");
            if let Err(e) = file.local.sync_data().and_then(|()| std::fs::write(&path, map)) {
                eprintln!("{}: the next start reads this file again: {e}", path.display());
                _ = std::fs::remove_file(path);
            }
        }
    }
}

impl RemoteFile {
    fn block_len(&self, i: usize) -> u64 {
        self.bytes_of(&(i..i + 1)).len() as u64
    }

    /// Frees the disk space of a part of the entry.
    fn punch(&self, range: Range<usize>) -> io::Result<()> {
        if range.is_empty() {
            return Ok(());
        }
        let flags = rustix::fs::FallocateFlags::PUNCH_HOLE | rustix::fs::FallocateFlags::KEEP_SIZE;
        Ok(rustix::fs::fallocate(&*self.local, flags, (self.base + range.start) as u64, range.len() as u64)?)
    }

    pub(crate) fn pin(&self, range: &Range<usize>) -> Option<Pin> {
        let limited = self.limited.as_ref()?;
        let blocks = self.blocks_of(range);
        limited.uses.lock().expect("uses lock")[blocks.clone()].iter_mut().for_each(|u| *u = (u.0 + 1, true));
        Some(Pin { uses: limited.uses.clone(), blocks, _file: limited.me.upgrade() })
    }

    /// Frees one Block, if no query uses it and no query read it since the last call.
    fn remove(&self, i: usize) -> io::Result<bool> {
        let limited = self.limited.as_ref().expect("a file with a limit");
        // The order is `blocks`, then `uses`. A reader pins first, then it looks at `blocks`: it finds a Block that stays, or `Missing`.
        let mut blocks = self.blocks.lock().expect("blocks lock");
        let mut uses = limited.uses.lock().expect("uses lock");
        let (count, read) = uses[i];
        uses[i].1 = false;
        if count > 0 || read || blocks[i] != Block::Ready {
            return Ok(false);
        }
        drop(uses);
        // `Missing` before the hole. A reader that pins now waits for `blocks`, then it copies the Block again.
        blocks[i] = Block::Missing;
        self.punch(self.bytes_of(&(i..i + 1))).inspect_err(|_| blocks[i] = Block::Ready)?;
        Ok(true)
    }

    fn run_len(&self, run: &Range<usize>) -> u64 {
        run.clone().map(|i| self.block_len(i)).sum()
    }

    pub(crate) fn reserve(&self, runs: &[Range<usize>]) -> io::Result<()> {
        self.limited.as_ref().map_or(Ok(()), |l| l.limit.make_space(runs.iter().map(|r| self.run_len(r)).sum()))
    }

    /// After the copy of `runs`: the good ones enter the queue, the others give their space back.
    pub(crate) fn copied(&self, runs: &[Range<usize>], results: &[io::Result<()>]) {
        let Some(l) = &self.limited else { return };
        for (run, result) in runs.iter().zip(results) {
            match result {
                Ok(()) => l.limit.queue.lock().expect("queue lock").extend(run.clone().map(|i| (l.me.clone(), i))),
                Err(_) => _ = l.limit.used.fetch_sub(self.run_len(run), Relaxed),
            }
        }
    }
}

/// One entry of an Artifact in a sparse file, below the limit of the Cache.
#[derive(Clone)]
pub struct Cached(pub(crate) Arc<RemoteFile>);

impl Cached {
    pub fn size(&self) -> usize {
        self.0.len()
    }

    /// The bytes of the entry. They stay in the file until the last use of the result.
    pub fn read(&self, range: Range<usize>) -> io::Result<OwnedBytes> {
        self.0.read_bytes(range)
    }

    pub fn ahead(&self, range: Range<usize>) {
        self.0.ahead(range);
    }
}

impl RemoteFile {
    /// The disk starts to read these bytes of the local file. The caller does not wait.
    pub(crate) fn ahead(&self, range: Range<usize>) {
        // One call reads no more than the largest read of the disk, and Linux ignores the rest of the range.
        for start in range.clone().step_by(AHEAD) {
            let size = (range.end - start).min(AHEAD) as u64;
            // Only the speed changes if the system refuses.
            _ = rustix::fs::fadvise(&*self.local, (self.base + start) as u64, std::num::NonZeroU64::new(size), rustix::fs::Advice::WillNeed);
        }
    }
}

impl Drop for RemoteFile {
    fn drop(&mut self) {
        self.end_view();
        // The file of an old Artifact, after a Swap: `delete_old` deletes it later.
        if let Some(l) = &self.limited
            && !l.limit.stopped.load(Relaxed)
        {
            let ready = self.blocks.lock().map(|b| (0..b.len()).filter(|i| b[*i] == Block::Ready).map(|i| self.block_len(i)).sum()).unwrap_or(0);
            l.limit.used.fetch_sub(ready, Relaxed);
            _ = self.punch(0..self.len());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_store::memory::InMemory;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn sizes() {
        assert_eq!(["64GiB", "64Gi", "1GB", "2 M", "7"].map(size), [Some(64 << 30), Some(64 << 30), Some(1_000_000_000), Some(2_000_000), Some(7)]);
        assert!(["", "0", "GB", "5X", "-1", "1.5G", "5i"].iter().all(|t| size(t).is_none()));
    }

    #[test]
    fn the_shared_files_go_to_the_disk_if_they_fit() {
        let _one = crate::tests::COUNTERS.lock();
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
        let entry = |name: &str, blocks: usize| (format!("data/{name}"), Content::Bytes(vec![7; blocks * BLOCK]));
        pack(&dir.path().join("a"), "w", vec![entry("a.fieldnorm", 2), entry("a.fast", 3), entry("a.term", 11), entry("a.store", 1)]).unwrap();
        RUNTIME.block_on(store.put(&Key::from("a"), std::fs::read(dir.path().join("a")).unwrap().into())).unwrap();
        let mut artifact =
            Artifact::with_source(Source { url: "a".into(), store, key: Key::from("a"), part: None, local: None }, &dir.path().join("cache")).unwrap();
        artifact.limit = Some(Arc::new(Limit::new(20 * BLOCK as u64)));
        let d = RemoteDirectory::open(&artifact, "data").unwrap();
        let here = || {
            ["a.fieldnorm", "a.fast", "a.term", "a.store"].map(|n| d.files[Path::new(n)].blocks.lock().unwrap().iter().filter(|b| **b == Block::Ready).count())
        };
        let artifacts = [Arc::new(artifact)];
        copy_shared(&artifacts, Duration::ZERO).unwrap();
        assert_eq!(here(), [0; 4]);
        // The 11 Blocks of `term` are too many for 3/4 of the 20 Blocks.
        copy_shared(&artifacts, Duration::from_secs(60)).unwrap();
        assert_eq!(here(), [2, 3, 0, 0]);
        assert!(shared(&artifacts).iter().all(|part| copy_part(part).unwrap() == 0));
        // The background copy does what the start had no time to do.
        let file = d.files[Path::new("a.fast")].clone();
        while !file.remove(1).unwrap() {}
        assert_eq!(here(), [2, 2, 0, 0]);
        copy_rest(&artifacts);
        assert_eq!(here(), [2, 3, 0, 0]);
    }

    #[test]
    fn the_hot_files_load_only_if_they_fit() {
        let _one = crate::tests::COUNTERS.lock();
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
        let entry = |name: &str| (format!("data/{name}"), Content::Bytes(vec![7; 3 * BLOCK + 5]));
        pack(&dir.path().join("a"), "w", vec![entry("a.fast"), entry("a.store")]).unwrap();
        RUNTIME.block_on(store.put(&Key::from("a"), std::fs::read(dir.path().join("a")).unwrap().into())).unwrap();
        let mut artifact =
            Artifact::with_source(Source { url: "a".into(), store, key: Key::from("a"), part: None, local: None }, &dir.path().join("cache")).unwrap();
        artifact.limit = Some(Arc::new(Limit::new(20 * BLOCK as u64)));
        let d = RemoteDirectory::open(&artifact, "data").unwrap();
        let here = |name: &str| d.files[Path::new(name)].blocks.lock().unwrap().iter().filter(|b| **b == Block::Ready).count();
        let artifacts = [Arc::new(artifact)];
        assert_eq!(warm_files(&artifacts, 4 * BLOCK as u64).unwrap(), 0);
        assert_eq!(here("a.fast"), 0);
        assert_eq!(warm_files(&artifacts, 100 * BLOCK as u64).unwrap(), 3 * BLOCK as u64 + 5);
        assert_eq!((here("a.fast"), here("a.store")), (4, 0));
    }

    #[test]
    fn a_small_cache_gives_the_correct_bytes() {
        let _one = crate::tests::COUNTERS.lock();
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
        let bytes: Vec<u8> = (0..40 * BLOCK + 123).map(|i| (i / 7 % 251) as u8 | 1).collect();
        pack(&dir.path().join("a"), "w", vec![("data/a.idx".into(), Content::Bytes(bytes.clone()))]).unwrap();
        RUNTIME.block_on(store.put(&Key::from("a"), std::fs::read(dir.path().join("a")).unwrap().into())).unwrap();
        let open = |max: usize| {
            let source = Source { url: "a".into(), store: store.clone(), key: Key::from("a"), part: None, local: None };
            let mut artifact = Artifact::with_source(source, &dir.path().join("cache")).unwrap();
            let limit = Arc::new(Limit::new(max as u64));
            artifact.limit = Some(limit.clone());
            let d = RemoteDirectory::open(&artifact, "data").unwrap();
            let file = d.files[Path::new("a.idx")].clone();
            (artifact, d, file, limit)
        };
        let (artifact, d, file, limit) = open(12 * BLOCK);

        // Many threads read more than the limit, and they keep some bytes in use while the others remove Blocks.
        std::thread::scope(|s| {
            for t in 0..4usize {
                let (file, bytes) = (&file, &bytes);
                s.spawn(move || {
                    let mut kept = None;
                    for n in 0..300 {
                        let at = (t * 7919 + n * 104_729 * 31) % (bytes.len() - BLOCK);
                        let range = at..at + 1 + n * 3000 % BLOCK;
                        let read = file.read_bytes(range.clone()).unwrap();
                        assert!(read.as_slice() == &bytes[range.clone()]);
                        if let Some((old, range)) = kept.replace((read, range)) {
                            let (old, range): (OwnedBytes, Range<usize>) = (old, range);
                            assert!(old.as_slice() == &bytes[range]);
                        }
                    }
                });
            }
        });
        let on_disk = || std::fs::metadata(artifact.dir.join("data/a.idx")).unwrap().blocks() * 512;
        assert!(limit.used() <= 12 * BLOCK as u64 && on_disk() <= 12 * BLOCK as u64 + 65536, "{} {}", limit.used(), on_disk());

        // A second open of the same Artifact uses the same file.
        assert!(Arc::ptr_eq(&file, &RemoteDirectory::open(&artifact, "data").unwrap().files[Path::new("a.idx")]));

        // Bytes in use stay, thus a read that needs more space fails, with the flag for the `503`. Then the next one is correct.
        let used = file.read_bytes(0..10 * BLOCK).unwrap();
        assert!(file.read_bytes(20 * BLOCK..25 * BLOCK).is_err() && take_failure());
        assert!(used.as_slice() == &bytes[..10 * BLOCK]);
        drop(used);
        assert!(file.read_bytes(20 * BLOCK..25 * BLOCK).unwrap().as_slice() == &bytes[20 * BLOCK..25 * BLOCK]);

        // The next process continues with the same Blocks, one time. After a crash, it starts with an empty Cache.
        limit.save();
        drop((d, file, artifact));
        let (artifact, d, file, limit) = open(12 * BLOCK);
        let before = limit.used();
        assert!(before > 0 && file.read_bytes(20 * BLOCK..25 * BLOCK).unwrap().as_slice() == &bytes[20 * BLOCK..25 * BLOCK]);
        assert_eq!(limit.used(), before);
        limit.stopped.store(true, Relaxed);
        drop((d, file, artifact));
        let (artifact, _d, file, limit) = open(12 * BLOCK);
        assert_eq!(limit.used(), 0);
        assert!(file.read_bytes(5..BLOCK + 5).unwrap().as_slice() == &bytes[5..BLOCK + 5]);

        // Blocks of other sizes, at two positions of one file that are not on a page, with a patch.
        let all = dir.path().join("all");
        let cuts: Vec<usize> = (1..80).map(|i| i * (BLOCK * 477 / 1000 + 1)).chain([bytes.len()]).collect();
        let size = 2 * bytes.len() as u64 + 700;
        let patch = |at: usize, b: &mut [u8]| {
            (at..).zip(b).filter(|(at, _)| at % 1000 == 0).for_each(|(_, b)| *b = 0);
            Ok(())
        };
        let parts = [512, 700 + bytes.len() as u64].map(|base| artifact.cached("data/a.idx", &all, base, size, cuts.clone(), Box::new(patch)).unwrap());
        let expected: Vec<u8> = bytes.iter().enumerate().map(|(i, b)| if i % 1000 == 0 { 0 } else { *b }).collect();
        for n in 0..400 {
            let at = n * 104_729 * 31 % (bytes.len() - BLOCK);
            let range = at..at + 1 + n * 3000 % BLOCK;
            assert!(parts[n % 2].read(range.clone()).unwrap().as_slice() == &expected[range]);
        }
        assert!(limit.used() <= 12 * BLOCK as u64);
        // A hole does not free the page that two Blocks share.
        assert!(std::fs::metadata(&all).unwrap().blocks() * 512 <= (13 * BLOCK + 160 * 4096) as u64);
    }
}
