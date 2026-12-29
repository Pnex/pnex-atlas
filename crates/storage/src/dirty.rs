//! D114: the bytes that are in the memory but not yet on the disk. The system cannot free this memory before the end of the
//! write, thus with a small memory limit it stops the process. All the large writes of the Cache go through `write`: it waits
//! for the disk when these bytes use more than 1/4 of the memory: 1/8 for the Tiles of the Router, and 1/8 for the rest.

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::sync::{Arc, Condvar, LazyLock, Mutex};

struct Dirty {
    max: u64,
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    files: Vec<Arc<File>>,
    /// The bytes that a `write` copies now, the bytes of `files`, and the bytes that the thread sends to the disk now.
    writing: u64,
    waiting: u64,
    syncing: u64,
    /// The number of `write` that wait for the disk.
    blocked: u32,
}

impl State {
    fn total(&self) -> u64 {
        self.writing + self.waiting + self.syncing
    }
}

/// D152: with `PNEX_ATLAS_COPY_SPEED`, other applications use the disk. Each one waits for the full batch before its own write
/// is safe.
const SHARED_BATCH: u64 = 4 << 20;

static DIRTY: LazyLock<Arc<Dirty>> = LazyLock::new(|| {
    let max = super::memory() / 8;
    Dirty::start(if super::copy_speed().is_some() { max.min(2 * SHARED_BATCH) } else { max })
});
/// D129: the Tiles of the Router have their own limit. With one limit, a small write of a search waited for the hundreds of MB of
/// a first long route.
static TILES: LazyLock<Arc<Dirty>> = LazyLock::new(|| Dirty::start(super::memory() / 8));

pub(crate) fn write(file: &Arc<File>, bytes: &[u8], at: u64) -> io::Result<()> {
    DIRTY.write(file, bytes, at)
}

pub(crate) fn write_tile(file: &Arc<File>, bytes: &[u8], at: u64) -> io::Result<()> {
    TILES.write(file, bytes, at)
}

impl Dirty {
    fn start(max: u64) -> Arc<Dirty> {
        let dirty = Arc::new(Dirty { max, state: Default::default(), changed: Condvar::new() });
        let me = dirty.clone();
        std::thread::Builder::new().name("geo-sync".into()).spawn(move || me.sync()).expect("thread for the disk");
        dirty
    }

    fn write(&self, file: &Arc<File>, bytes: &[u8], at: u64) -> io::Result<()> {
        let size = bytes.len() as u64;
        // A write that is larger than the limit goes alone.
        let full = |s: &mut State| s.total() > 0 && s.total() + size > self.max;
        let mut state = self.state.lock().expect("dirty lock");
        if full(&mut state) {
            state.blocked += 1;
            self.changed.notify_all();
            state = self.changed.wait_while(state, full).expect("dirty lock");
            state.blocked -= 1;
        }
        state.writing += size;
        drop(state);
        let result = file.write_all_at(bytes, at);
        let mut state = self.state.lock().expect("dirty lock");
        state.writing -= size;
        state.waiting += size;
        if !state.files.iter().any(|f| Arc::ptr_eq(f, file)) {
            state.files.push(file.clone());
        }
        drop(state);
        self.changed.notify_all();
        result
    }

    fn sync(&self) {
        loop {
            // With a large memory, the system writes the files before this limit.
            let mut state = self
                .changed
                .wait_while(self.state.lock().expect("dirty lock"), |s| s.waiting == 0 || (s.waiting <= self.max / 2 && s.blocked == 0))
                .expect("dirty lock");
            let files = std::mem::take(&mut state.files);
            state.syncing = std::mem::take(&mut state.waiting);
            drop(state);
            let start = std::time::Instant::now();
            for file in files {
                // Each opening of a file gets a write error one time. With its own opening here, the `sync_all` before the
                // `.done` file gets it too.
                if let Err(e) = File::open(format!("/proc/self/fd/{}", file.as_raw_fd())).and_then(|f| f.sync_data()) {
                    eprintln!("write to the disk of the Cache: {e}");
                }
            }
            super::rest(start.elapsed());
            self.state.lock().expect("dirty lock").syncing = 0;
            self.changed.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_writes_wait_for_the_disk() {
        let dir = tempfile::tempdir().unwrap();
        let dirty = Dirty::start(1000);
        let files: Vec<_> =
            (0..3).map(|i| Arc::new(File::options().read(true).write(true).create_new(true).open(dir.path().join(i.to_string())).unwrap())).collect();
        std::thread::scope(|s| {
            for t in 0..8u64 {
                let (dirty, files) = (&dirty, &files);
                s.spawn(move || {
                    for i in 0..20 {
                        dirty.write(&files[(i % 3) as usize], &[t as u8 + 1; 300], (t * 20 + i) * 300).unwrap();
                        let state = dirty.state.lock().unwrap();
                        assert!(state.total() <= 1000);
                    }
                });
            }
        });
        // Less than half of the limit waits, and the next write does not fit: the thread must start for it.
        for size in [450, 600, 450, 600] {
            dirty.write(&files[2], &vec![1; size], 200_000).unwrap();
        }
        // It is larger than the limit.
        dirty.write(&files[0], &[9; 5000], 100_000).unwrap();
        let mut one = [0; 300];
        files[1].read_exact_at(&mut one, (7 * 20 + 19) * 300).unwrap();
        assert_eq!(one, [8; 300]);
    }
}
