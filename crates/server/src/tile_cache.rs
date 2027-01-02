//! D109: the Tiles of the Router with a limit of the Cache. The file of the Tile extract has holes, and Valhalla asks for each
//! Tile before it reads it (`vendor/valhalla/PATCH.md`). A Tile gets its links to the other zones when it comes from the Object store.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::error::Error;
use std::ffi::{CStr, c_char, c_void};
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Condvar, LazyLock, Mutex, RwLock, Weak};

use storage::{Artifact, Cached};
use tiles::{Joints, Store};
use valhalla::proto::costing::Type;
use valhalla::proto::{
    Location, Options,
    lat_lng::{HasLat, HasLng},
};

use crate::live::parallel;

/// The smallest size of a Block: some Tiles in a row.
const GROUP: u64 = 1 << 20;

unsafe extern "C" {
    fn atlas_set_tile_hooks(
        acquire: extern "C" fn(*const c_char, u64, u64) -> *mut c_void,
        release: extern "C" fn(*mut c_void),
        ahead: extern "C" fn(*const u32, usize),
    );
}

type Hold = index::tantivy::directory::OwnedBytes;

pub(crate) struct TileCache {
    path: PathBuf,
    parts: Arc<Parts>,
    tiles: Arc<tiles::Tiles>,
    /// The Tiles of the level 0: the long routes of all the zones use them.
    kept: Arc<Mutex<Vec<Hold>>>,
}

/// The position of each zone in the file, in this order, and the Tiles of all the zones.
struct Parts(Vec<(u64, Cached)>, Arc<tiles::Tiles>);

impl Parts {
    fn read(&self, at: u64, size: u64) -> io::Result<Hold> {
        let zone = self.0.partition_point(|(base, _)| *base <= at).checked_sub(1).ok_or(io::ErrorKind::InvalidInput)?;
        let (base, part) = &self.0[zone];
        part.read((at - base) as usize..(at - base + size) as usize)
    }

    /// Reads these Tiles in parallel. A Tile that failed comes when Valhalla asks for it.
    fn read_all(&self, ids: impl Iterator<Item = u32>) {
        let tiles: Vec<_> = ids.filter_map(|id| self.1.get(&id)).collect();
        parallel(&tiles, |(_, at, size)| drop(self.read(*at, u64::from(*size))));
    }

    /// `read` for Valhalla, which then reads 4 KB at a time: a long route waited for 100,000 reads of the disk. For the short routes,
    /// the larger reads removed the useful pages from a small memory: they were ten times slower.
    fn read_soon(&self, at: u64, size: u64, search: Search) -> io::Result<Hold> {
        let tile = self.read(at, size)?;
        let soon = if search == Search::Short { 0 } else { tiles::soon(&tile, search == Search::Streets) };
        if soon > 0 {
            let (base, part) = &self.0[self.0.partition_point(|(base, _)| *base <= at) - 1];
            part.ahead((at - base) as usize..(at - base) as usize + soon);
        }
        Ok(tile)
    }
}

/// The Tiles that a route reads.
#[derive(Clone, Copy, PartialEq)]
enum Search {
    Short,
    /// Between two cities: mostly the large roads.
    Long,
    /// By bicycle or on foot from one city to another: all the streets between them.
    Streets,
}

/// The Tiles around those of a route, for the threads that copy them before Valhalla needs them.
static NEXT: LazyLock<SyncSender<(Weak<Parts>, u32, Search)>> = LazyLock::new(|| {
    // When the queue is full, a Tile waits for Valhalla.
    let (sender, receiver) = std::sync::mpsc::sync_channel::<(Weak<Parts>, u32, Search)>(32);
    let receiver = Arc::new(Mutex::new(receiver));
    for _ in 0..8 {
        let receiver = receiver.clone();
        std::thread::spawn(move || {
            loop {
                let next = receiver.lock().expect("queue lock").recv();
                let Ok((parts, id, search)) = next else { return };
                if let Some(parts) = parts.upgrade()
                    && let Some((_, at, size)) = parts.1.get(&id)
                {
                    // A read that failed starts again when Valhalla asks for the Tile.
                    _ = parts.read_soon(*at, u64::from(*size), search);
                }
            }
        });
    }
    sender
});

/// Asks for the Tiles around `tile`, one time for each route. A search goes from a Tile to the next ones: with one read at a time,
/// Paris to Lyon by bicycle waited for 600 reads of the Object store.
fn copy_around(parts: &Arc<Parts>, tile: &[u8]) {
    let (search, Some(id)) = (SEARCH.get(), tiles::id(tile)) else { return };
    if search == Search::Streets && id & 7 == 2 {
        ASKED.with_borrow_mut(|asked| {
            asked.insert(id);
            for n in tiles::neighbours(id).filter(|n| parts.1.contains_key(n)) {
                if asked.insert(n) && NEXT.try_send((Arc::downgrade(parts), n, search)).is_err() {
                    asked.remove(&n);
                }
            }
        });
    }
}

thread_local! {
    /// The route of this thread. Valhalla uses only the thread of the request.
    static SEARCH: Cell<Search> = const { Cell::new(Search::Short) };
    /// The Tiles that this route has, or that `NEXT` copies for it.
    static ASKED: RefCell<BTreeSet<u32>> = const { RefCell::new(BTreeSet::new()) };
    /// The Tiles in service for the route of this thread.
    static CURRENT: RefCell<Weak<Parts>> = const { RefCell::new(Weak::new()) };
}

/// The files with holes in service.
static OPEN: LazyLock<RwLock<HashMap<Vec<u8>, Arc<Parts>>>> = LazyLock::new(Default::default);

fn key(path: &Path) -> Vec<u8> {
    path.as_os_str().as_encoded_bytes().to_vec()
}

/// A null pointer is a failure. The other pointers are a `Box<Option<Hold>>`: `None` is for a complete file.
extern "C" fn acquire(file: *const c_char, at: u64, size: u64) -> *mut c_void {
    let hold = std::panic::catch_unwind(|| {
        // SAFETY: Valhalla gives the text of a `std::string`.
        let file = unsafe { CStr::from_ptr(file) };
        let parts = OPEN.read().expect("open files lock").get(file.to_bytes()).cloned();
        let tile = parts.as_ref().map(|p| p.read_soon(at, size, SEARCH.get())).transpose();
        if let (Some(parts), Ok(Some(tile))) = (&parts, &tile) {
            copy_around(parts, tile);
        }
        tile
    });
    match hold {
        Ok(Ok(hold)) => Box::into_raw(Box::new(hold)).cast(),
        _ => std::ptr::null_mut(),
    }
}

extern "C" fn release(hold: *mut c_void) {
    // SAFETY: the pointer comes from `acquire`, and Valhalla gives it one time.
    drop(unsafe { Box::from_raw(hold.cast::<Option<Hold>>()) });
}

/// The Tiles that the path of a route uses, before Valhalla reads them.
extern "C" fn of_path(ids: *const u32, count: usize) {
    if count > 0 {
        _ = std::panic::catch_unwind(|| {
            // SAFETY: Valhalla gives the data of a `std::vector` that exists during the call.
            let ids = unsafe { std::slice::from_raw_parts(ids, count) };
            let parts = CURRENT.with_borrow(Weak::upgrade);
            parts.inspect(|p| p.read_all(ids.iter().copied()));
        });
    }
}

/// The Blocks that get their links at the same time (D120). Each one reads Tiles of the other zones, one after the other,
/// and a Tile can have some tens of MB: with no limit, one route in a city used 190 MB.
struct Turns {
    left: Mutex<usize>,
    free: Condvar,
}

static TURNS: LazyLock<Turns> = LazyLock::new(|| Turns { left: Mutex::new(storage::in_memory(32 << 20).clamp(1, 16)), free: Condvar::new() });

impl Turns {
    fn take(&self) -> Turn<'_> {
        *self.free.wait_while(self.left.lock().unwrap_or_else(|e| e.into_inner()), |left| *left == 0).unwrap_or_else(|e| e.into_inner()) -= 1;
        Turn(self)
    }
}

struct Turn<'a>(&'a Turns);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        *self.0.left.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.0.free.notify_one();
    }
}

/// The Tile extract of one zone in the Object store, at its position in the common file.
struct Remote<'a>(&'a Artifact, u64);

impl Store for Remote<'_> {
    fn read(&self, bytes: &mut [u8], at: u64) -> io::Result<()> {
        let read = self.0.range(super::routing::TILES, at - self.1..at - self.1 + bytes.len() as u64)?;
        bytes.copy_from_slice(read.get(..bytes.len()).ok_or(io::ErrorKind::UnexpectedEof)?);
        Ok(())
    }
    fn write(&self, _: u64, _: u64) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// The same bytes, for the list of the Tiles that each start reads.
struct Kept<'a>(Remote<'a>);

impl Store for Kept<'_> {
    fn read(&self, bytes: &mut [u8], at: u64) -> io::Result<()> {
        let Remote(zone, base) = self.0;
        bytes.copy_from_slice(&zone.kept_range(super::routing::TILES, at - base..at - base + bytes.len() as u64)?);
        Ok(())
    }
    fn write(&self, word: u64, at: u64) -> io::Result<()> {
        self.0.write(word, at)
    }
}

/// The Tiles with no correction: the Blocks that arrive are in memory, and the Tiles of the other zones come from the Object store.
struct Raw<'a> {
    start: u64,
    bytes: &'a [u8],
    remotes: &'a [(u64, Arc<Artifact>)],
    /// The corrections, by position.
    words: Mutex<BTreeMap<u64, u64>>,
}

impl Store for Raw<'_> {
    fn read(&self, bytes: &mut [u8], at: u64) -> io::Result<()> {
        let end = at + bytes.len() as u64;
        if at >= self.start && end <= self.start + self.bytes.len() as u64 {
            let from = (at - self.start) as usize;
            bytes.copy_from_slice(&self.bytes[from..from + bytes.len()]);
        } else {
            let zone = self.remotes.partition_point(|(base, _)| *base <= at).checked_sub(1).ok_or(io::ErrorKind::InvalidInput)?;
            Remote(&self.remotes[zone].1, self.remotes[zone].0).read(bytes, at)?;
        }
        let words = self.words.lock().expect("words lock");
        for (word_at, word) in words.range(at..end) {
            if let Some(b) = bytes.get_mut((word_at - at) as usize..(word_at - at) as usize + 8) {
                b.copy_from_slice(&word.to_le_bytes());
            }
        }
        Ok(())
    }
    fn write(&self, word: u64, at: u64) -> io::Result<()> {
        self.words.lock().expect("words lock").insert(at, word);
        Ok(())
    }
}

/// The ends of the Blocks: a Tile is never in two of them. `tiles` has their positions in the entry, sorted, with a tar header before each one.
fn cuts(tiles: &[(u64, u32)], size: u64) -> Vec<usize> {
    let mut cuts = Vec::new();
    let mut last = 0;
    for (at, _) in tiles {
        let start = at.saturating_sub(512);
        if start >= last + GROUP {
            cuts.push(start as usize);
            last = start;
        }
    }
    cuts.push(size as usize);
    cuts
}

impl TileCache {
    /// The file `<name>.tar` of `dir`, with the Tiles of `zones`: the position of each one and its Joints. It has `size` bytes.
    pub fn open(dir: &Path, name: &str, zones: &[Arc<Artifact>], joints: Vec<(u64, Joints)>, size: u64) -> Result<TileCache, Box<dyn Error + Send + Sync>> {
        // SAFETY: the three functions exist for the full life of the process.
        unsafe { atlas_set_tile_hooks(acquire, release, of_path) };
        let path = dir.join(format!("{name}.tar"));
        let remotes: Arc<Vec<(u64, Arc<Artifact>)>> = Arc::new(joints.iter().map(|j| j.0).zip(zones.iter().cloned()).collect());
        let indexes = parallel(&remotes, |(base, zone)| tiles::index(&Kept(Remote(zone, *base)), *base)).into_iter().collect::<io::Result<Vec<_>>>()?;
        let (tiles, head) = tiles::head(indexes.iter().cloned())?;
        let file = File::options().read(true).write(true).create(true).truncate(false).open(&path)?;
        file.set_len(size)?;
        file.write_all_at(&head, 0)?;

        let known = Arc::new(tiles);
        let mut parts = Vec::new();
        for (z, ((base, mut joints), index)) in joints.into_iter().zip(&indexes).enumerate() {
            joints.sort();
            let mut all: Vec<(u64, u32)> = index.iter().map(|(_, at, size)| (at - base, *size)).collect();
            all.sort_unstable();
            // Another zone can give the same Tile: Valhalla does not read this one.
            let mut own: Vec<(u64, u32, u32)> = known.iter().filter(|(_, t)| t.0 == z).map(|(id, t)| (t.1, t.2, *id)).collect();
            own.sort_unstable();
            let (known, remotes) = (known.clone(), remotes.clone());
            let patch = move |at: usize, bytes: &mut [u8]| {
                let start = base + at as u64;
                let here = &own[own.partition_point(|t| t.0 < start)..own.partition_point(|t| t.0 < start + bytes.len() as u64)];
                let raw = Raw { start, bytes, remotes: &remotes, words: Default::default() };
                // It reads the Object store directly, thus it never waits for a Block that waits for its turn.
                let turn = TURNS.take();
                joints.link_tiles(here.iter().map(|t| t.2), &known, &raw)?;
                drop(turn);
                let words = raw.words.into_inner().expect("words lock");
                for (at, size, _) in here {
                    let from = (at - start) as usize;
                    tiles::close(bytes.get_mut(from..from + *size as usize).ok_or(io::ErrorKind::UnexpectedEof)?, &known)?;
                }
                for (at, word) in words {
                    let from = (at - start) as usize;
                    bytes.get_mut(from..from + 8).ok_or(io::ErrorKind::InvalidData)?.copy_from_slice(&word.to_le_bytes());
                }
                Ok(())
            };
            let entry = zones[z].manifest.entries[super::routing::TILES].size;
            parts.push((base, zones[z].cached(super::routing::TILES, &path, base, size, cuts(&all, entry), Box::new(patch))?));
        }
        let parts = Parts(parts, known.clone());
        let parts = Arc::new(parts);
        OPEN.write().expect("open files lock").insert(key(&path), parts.clone());
        let cache = TileCache { path, parts, tiles: known, kept: Default::default() };
        cache.keep_level_0();
        Ok(cache)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reads the Tiles of the level 0 in the background, and keeps them, if they are a small part of the Cache.
    fn keep_level_0(&self) {
        let mut tiles: Vec<(u64, u32)> = self.tiles.iter().filter(|(id, _)| *id & 7 == 0).map(|(_, t)| (t.1, t.2)).collect();
        tiles.sort_unstable();
        let size: u64 = tiles.iter().map(|t| u64::from(t.1)).sum();
        if storage::cache().is_none_or(|(_, max)| size > max / 4) {
            return;
        }
        let (parts, kept) = (Arc::downgrade(&self.parts), Arc::downgrade(&self.kept));
        std::thread::spawn(move || {
            // One after the other: the routes of the users need the other reads.
            for (at, size) in tiles {
                let (Some(parts), Some(kept)) = (parts.upgrade(), kept.upgrade()) else { return };
                // A Tile that failed comes with the first route that needs it.
                storage::pace(size.into());
                kept.lock().expect("kept lock").extend(parts.read(at, size.into()));
            }
        });
    }

    /// Reads the Tiles that the request will probably need, in parallel. Without this, Valhalla waits for them one after the other.
    pub fn ahead(&self, options: &Options) {
        let streets = [Type::Bicycle, Type::Pedestrian].iter().any(|t| options.costing_type == *t as i32);
        let (mut ids, mut long) = (BTreeSet::new(), false);
        for list in [&options.locations, &options.sources, &options.targets, &options.shape, &options.trace] {
            let points: Vec<_> = list.iter().filter_map(point).take(64).collect();
            long |= is_long(&points, if streets { 0.3 } else { 2.0 });
            around(&points, &mut ids);
        }
        SEARCH.set(match (long, streets) {
            (false, _) => Search::Short,
            (true, false) => Search::Long,
            (true, true) => Search::Streets,
        });
        ASKED.take();
        CURRENT.set(Arc::downgrade(&self.parts));
        self.parts.read_all(ids.into_iter());
    }
}

impl Drop for TileCache {
    fn drop(&mut self) {
        let mut open = OPEN.write().expect("open files lock");
        if open.get(&key(&self.path)).is_some_and(|p| Arc::ptr_eq(p, &self.parts)) {
            open.remove(&key(&self.path));
        }
    }
}

fn point(location: &Location) -> Option<(f64, f64)> {
    let ll = location.ll.as_ref()?;
    let (HasLat::Lat(lat), HasLng::Lng(lng)) = (ll.has_lat.as_ref()?, ll.has_lng.as_ref()?);
    Some((*lng, *lat))
}

/// The Tile of a level at a position: 4°, 1° and 0.25°.
fn tile(level: u32, lng: f64, lat: f64) -> Option<u32> {
    let side = [4.0, 1.0, 0.25][level as usize];
    let columns = 360.0 / side;
    if !(-90.0..90.0).contains(&lat) || !(-180.0..180.0).contains(&lng) {
        return None;
    }
    Some((((lat + 90.0) / side).floor() * columns + ((lng + 180.0) / side).floor()) as u32 * 8 + level)
}

/// More than this number of degrees between two points: 2° is about 200 km.
fn is_long(points: &[(f64, f64)], degrees: f64) -> bool {
    points.windows(2).any(|w| (w[0].0 - w[1].0).abs().max((w[0].1 - w[1].1).abs()) > degrees)
}

/// The local Tiles near each point, and the Tiles of the large roads on the line between two points.
fn around(points: &[(f64, f64)], ids: &mut BTreeSet<u32>) {
    for (lng, lat) in points {
        for (x, y) in (-1..=1).flat_map(|x| (-1..=1).map(move |y| (f64::from(x), f64::from(y)))) {
            // About 9 km. A Tile of a city can have tens of MB: all the Tiles around a place were 150 MB for a route of 5 km.
            ids.extend([1, 2].into_iter().filter_map(|level| tile(level, lng + x * 0.08, lat + y * 0.08)));
        }
    }
    for w in points.windows(2) {
        let ((x, y), (to_x, to_y)) = (w[0], w[1]);
        let steps = ((to_x - x).abs().max((to_y - y).abs()) * 2.0).ceil().clamp(1.0, 720.0);
        for i in 0..=steps as u32 {
            let part = f64::from(i) / steps;
            let (lng, lat) = (x + (to_x - x) * part, y + (to_y - y) * part);
            ids.extend(tile(0, lng, lat));
            // On a longer route, the middle uses the level 0 only.
            if steps <= 20.0 {
                ids.extend(tile(1, lng, lat));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tiles_of_a_request() {
        // The examples of the Valhalla documentation: 41.413203 N, 73.623787 W.
        assert_eq!([0, 1, 2].map(|l| tile(l, -73.623787, 41.413203).map(|id| id >> 3)), [Some(2906), Some(47266), Some(756425)]);
        assert!(tile(2, 180.0, 0.0).is_none() && tile(2, 0.0, 90.0).is_none());
        let mut ids = BTreeSet::new();
        // Paris to Berlin.
        around(&[(2.35, 48.85), (13.4, 52.52)], &mut ids);
        assert!(is_long(&[(2.35, 48.85), (13.4, 52.52)], 2.0) && !is_long(&[(2.35, 48.85), (2.38, 48.88)], 2.0) && !is_long(&[], 2.0));
        assert!([(0, 8.0, 50.7), (2, 2.35, 48.85), (2, 13.4, 52.45), (1, 2.35, 48.85)].iter().all(|(l, x, y)| ids.contains(&tile(*l, *x, *y).unwrap())));
        assert!([(1, 8.0, 50.7), (2, 13.4, 52.77)].iter().all(|(l, x, y)| !ids.contains(&tile(*l, *x, *y).unwrap())) && ids.len() < 25, "{}", ids.len());
    }

    #[test]
    fn the_blocks_wait_for_their_turn() {
        let turns = Turns { left: Mutex::new(2), free: Condvar::new() };
        let (now, most) = (Mutex::new(0), Mutex::new(0));
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    let _turn = turns.take();
                    *now.lock().unwrap() += 1;
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    let mut most = most.lock().unwrap();
                    *most = (*most).max(*now.lock().unwrap());
                    *now.lock().unwrap() -= 1;
                });
            }
        });
        assert_eq!((*most.lock().unwrap(), *turns.left.lock().unwrap()), (2, 2));
    }

    #[test]
    fn a_tile_is_in_one_block() {
        let tiles = [(1024, 700_000), (702_000, 900_000), (1_602_560, 10), (5_000_192, 8_999_000), (14_000_640, 5)];
        let cuts = cuts(&tiles, 14_001_152);
        assert_eq!(cuts, [1_602_048, 4_999_680, 14_000_128, 14_001_152]);
        assert!(tiles.iter().all(|(at, size)| cuts.iter().all(|c| *c as u64 <= *at || *c as u64 >= at + u64::from(*size))));
    }
}
