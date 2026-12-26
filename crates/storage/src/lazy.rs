//! D115: the readers of tantivy open the Pinned parts with no read, then they `touch` the bytes that they use.
//!
//! An open Index keeps the full `term`, `fast` and `fieldnorm` files in use. For the world, these files are larger than a small
//! Cache, and each query failed.

use super::*;
use std::sync::RwLock;

/// The files with a view: the first address of the `mmap`, its size, and the file.
static VIEWS: RwLock<BTreeMap<usize, (usize, Weak<RemoteFile>)>> = RwLock::new(BTreeMap::new());

struct Views;

/// The largest read before the use of the bytes, in Blocks.
const AHEAD: usize = 32;

/// The Blocks that a search can skip: the next read is still in the order of the documents.
const GAP: usize = 4;

/// The last reads of the Object store by one thread.
#[derive(Clone, Copy, Default)]
struct Run {
    file: usize,
    end: usize,
    len: usize,
}

thread_local!(static RUNS: std::cell::Cell<([Run; 16], usize)> = const { std::cell::Cell::new(([Run { file: 0, end: 0, len: 0 }; 16], 0)) });

impl touch::Source for Views {
    fn hold(&self, at: usize) -> io::Result<Option<touch::Held>> {
        let (start, file) = {
            let views = VIEWS.read().expect("views lock");
            let Some((start, (size, file))) = views.range(..=at).next_back() else { return Ok(None) };
            if at >= start + size {
                return Ok(None);
            }
            (*start, file.upgrade())
        };
        // The owner of the bytes keeps the file.
        let file = file.ok_or_else(|| io::Error::other("a file with a view is closed"))?;
        let block = (at - start) / BLOCK;
        file.read_ahead(block);
        let range = file.bytes_of(&(block..block + 1));
        let addresses = start + range.start..start + range.end;
        let bytes = if file.is_scanned { file.read(range)? } else { file.read_pages(range)? };
        Ok(Some(touch::Held { addresses, guard: Box::new(bytes) }))
    }
}

/// The largest part that comes from the disk in one read. The start of a list of documents has its skip list.
const DISK_READ: usize = BLOCK;

/// Starts the read of the first bytes from the disk. Without this, each page of 4 KB is one read of the disk.
pub(crate) fn read_from_disk(bytes: &[u8]) {
    const PAGE: usize = 4096;
    let start = bytes.as_ptr() as usize;
    let first = start / PAGE * PAGE;
    let len = start + bytes.len().min(DISK_READ) - first;
    if len > PAGE {
        // SAFETY: the pages are in the `mmap` of the file, and this advice does not change them. An error has no effect.
        _ = unsafe { rustix::mm::madvise(first as *mut _, len, rustix::mm::Advice::WillNeed) };
    }
}

/// Call it before the open of the Indexes: if the hot files do not fit, the searches read them by small parts.
pub fn prepare(artifacts: &[Arc<Artifact>]) {
    if artifacts.iter().any(|a| a.limit.is_some()) && !hot_size(artifacts, memory()).1 {
        touch::set_source(&Views);
    }
}

impl RemoteFile {
    /// A search reads a column in the order of the documents. Each read of the next Blocks is two times longer: one Block at a
    /// time, a cold search waited for hundreds of reads.
    fn read_ahead(&self, block: usize) {
        if self.blocks.lock().expect("blocks lock")[block] != Block::Missing {
            return;
        }
        let file = self as *const RemoteFile as usize;
        let (mut runs, mut next) = RUNS.get();
        let known = runs.iter().position(|r| r.file == file && (r.end..r.end + GAP).contains(&block));
        let slot = known.unwrap_or(next);
        if known.is_none() {
            next = (next + 1) % runs.len();
        }
        let most = AHEAD.min((self.limited.as_ref().map_or(0, |l| l.max()) / BLOCK as u64 / 64) as usize).max(1);
        let len = if known.is_some() { (2 * runs[slot].len).min(most) } else { 1 };
        let blocks = block..(block + len).min(self.len().div_ceil(BLOCK));
        runs[slot] = Run { file, end: blocks.end, len };
        RUNS.set((runs, next));
        // If this read fails, the read of the one Block gives the error.
        if blocks.len() > 1 {
            _ = self.on_blocking_thread(|| self.load(self.bytes_of(&blocks)));
        }
    }

    /// The bytes with no read and no pin. `None`: this file does not have a limit, thus its bytes stay after a read.
    pub(crate) fn view(&self, range: Range<usize>) -> io::Result<Option<OwnedBytes>> {
        let Some(pin) = self.pin(&(0..0)).filter(|_| self.cuts.is_empty() && self.base == 0 && !range.is_empty()) else { return Ok(None) };
        let all = self.local_bytes(0..self.len())?;
        VIEWS.write().expect("views lock").entry(all.as_ptr() as usize).or_insert_with(|| (all.len(), pin.file()));
        Ok(Some(OwnedBytes::new(limit::Pinned { bytes: all.slice(range), _pin: pin })))
    }

    /// Before the end of the `mmap`: another file can get its addresses.
    pub(crate) fn end_view(&self) {
        if self.limited.is_some()
            && self.cuts.is_empty()
            && let Ok(all) = self.local_bytes(0..self.len())
        {
            VIEWS.write().expect("views lock").remove(&(all.as_ptr() as usize));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_store::memory::InMemory;
    use tantivy::collector::{Count, TopDocs};
    use tantivy::query::{BooleanQuery, Occur, Query, RegexQuery, TermQuery};
    use tantivy::schema::{FAST, IndexRecordOption, STORED, STRING, Schema, TEXT};
    use tantivy::{DocAddress, Score, Term, doc};

    /// Each kind of query and of column gives the same result with a view, in a Cache smaller than one of the files.
    #[test]
    fn a_view_gives_the_same_results() {
        const DOCS: u64 = 150_000;
        let _one = crate::tests::COUNTERS.lock();
        let dir = tempfile::tempdir().unwrap();
        let mut b = Schema::builder();
        let (key, text) = (b.add_text_field("key", STRING | STORED), b.add_text_field("text", TEXT));
        let (random, up, wave) = (b.add_f64_field("random", FAST), b.add_u64_field("up", FAST), b.add_u64_field("wave", FAST));
        let (some, many, layer) = (b.add_u64_field("some", FAST), b.add_u64_field("many", FAST), b.add_text_field("layer", STRING | FAST));
        let local = dir.path().join("index");
        std::fs::create_dir(&local).unwrap();
        let index = Index::create_in_dir(&local, b.build()).unwrap();
        let mut writer = index.writer_with_num_threads(1, 200_000_000).unwrap();
        let hash = |n: u64| n.wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(31).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        for n in 0..DOCS {
            let h = hash(n);
            let mut d = doc!(key => format!("{h:016x}{n}"), text => format!("all w{} w{} {}", h % 97, h % 20_011, "x ".repeat((h % 9) as usize)),
                random => h as f64 / 1e15, up => n * 1000 + h % 50, wave => (n / 700 % 9) * 1_000_000 + n % 700 * 13 + h % 8, layer => ["address", "street", "venue"][(h % 3) as usize]);
            if h % 5 == 0 || n / 70_000 == 1 {
                d.add_u64(some, h % 1000);
            }
            (0..h % 3).for_each(|i| d.add_u64(many, h % 100 + i));
            writer.add_document(d).unwrap();
        }
        writer.commit().unwrap();
        writer.wait_merging_threads().unwrap();

        let files = std::fs::read_dir(&local).unwrap().map(|e| e.unwrap().path()).filter(|p| !p.file_name().unwrap().to_str().unwrap().starts_with('.'));
        let files = files.map(|p| (format!("data/{}", p.file_name().unwrap().to_str().unwrap()), Content::Bytes(std::fs::read(p).unwrap()))).collect();
        pack(&dir.path().join("a"), "w", files).unwrap();
        let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
        RUNTIME.block_on(store.put(&Key::from("a"), std::fs::read(dir.path().join("a")).unwrap().into())).unwrap();
        let mut artifact = Artifact::with_source(Source { store, key: Key::from("a"), part: None }, &dir.path().join("cache")).unwrap();
        let limit = Arc::new(Limit::new(36 * BLOCK as u64));
        artifact.limit = Some(limit.clone());
        let artifacts = [Arc::new(artifact)];
        let term = artifacts[0].manifest.entries.iter().find(|(name, _)| name.ends_with(".term")).unwrap().1.size;
        assert!(2 * term > limit.max(), "{term}");
        prepare(&artifacts);
        assert!(touch::is_enabled());
        let cached = Index::open(RemoteDirectory::open(&artifacts[0], "data").unwrap()).unwrap();

        let (a, b) = (index.reader().unwrap().searcher(), cached.reader().unwrap().searcher());
        let word = |w: String| -> Box<dyn Query> { Box::new(TermQuery::new(Term::from_field_text(text, &w), IndexRecordOption::WithFreqs)) };
        let same = |q: &dyn Query| {
            let run = |s: &tantivy::Searcher| -> (Vec<(Score, DocAddress)>, usize) { s.search(q, &(TopDocs::with_limit(20).order_by_score(), Count)).unwrap() };
            assert_eq!(run(&a), run(&b), "{q:?}");
            run(&a).1
        };
        std::thread::scope(|s| {
            for t in 0..3u64 {
                let (same, word, a, b) = (&same, &word, &a, &b);
                s.spawn(move || {
                    for n in (t * 7..DOCS).step_by(1009) {
                        let h = hash(n);
                        assert_eq!(same(&TermQuery::new(Term::from_field_text(key, &format!("{h:016x}{n}")), IndexRecordOption::Basic)), 1);
                        same(&BooleanQuery::new(vec![(Occur::Must, word(format!("w{}", h % 97))), (Occur::Should, word(format!("w{}", h % 20_011)))]));
                    }
                    assert!(same(&RegexQuery::from_pattern(&format!("{t}a[0-3].*5"), key).unwrap()) > 0);
                    let (x, y) = (a.segment_reader(0).fast_fields(), b.segment_reader(0).fast_fields());
                    let docs = || (0..60_000).map(|i| (hash(i + t) % DOCS) as u32).chain(t as u32..5000);
                    for name in ["up", "wave", "some", "many"] {
                        let (x, y) = (x.u64(name).unwrap(), y.u64(name).unwrap());
                        docs().for_each(|d| assert!(x.values_for_doc(d).eq(y.values_for_doc(d)), "{name} {d}"));
                        let ids = |c: &tantivy::columnar::Column<u64>| {
                            let mut ids = Vec::new();
                            c.get_docids_for_value_range(5..=500_000, 0..DOCS as u32, &mut ids);
                            ids
                        };
                        assert_eq!(ids(&x), ids(&y), "{name}");
                    }
                    let (f, g) = (x.f64("random").unwrap(), y.f64("random").unwrap());
                    let (l, m) = (x.str("layer").unwrap().unwrap(), y.str("layer").unwrap().unwrap());
                    assert_eq!(l.dictionary().term_ord("street").unwrap(), m.dictionary().term_ord("street").unwrap());
                    docs().for_each(|d| assert!(f.first(d) == g.first(d) && l.term_ords(d).eq(m.term_ords(d)), "{d}"));
                    let (mut range, mut other) = (vec![0.0; 3000], vec![0.0; 3000]);
                    f.values.get_range(777, &mut range);
                    g.values.get_range(777, &mut other);
                    assert_eq!(range, other);
                    touch::release();
                });
            }
        });
        assert!(limit.used() <= limit.max());
        assert!(!take_failure());

        // The bytes stay correct after the end of the file: a new one can get the same addresses.
        drop((b, cached));
        assert!(VIEWS.read().unwrap().values().all(|(_, f)| f.strong_count() > 0));
    }
}
