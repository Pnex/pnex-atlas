//! Zones of a Valhalla graph (`docs/architecture/routing.md` D96): a Build makes the Tiles of one zone, and the Router puts
//! the zones together. The format is the one of the Valhalla Tiles, version 3 (`baldr/graphtileheader.h`).
//!
//! An edge gives its end node as a level, a Tile and a number in this Tile. Two Builds give other numbers to the nodes of a
//! Tile if one of them has only a part of it. A `Joint` thus keeps the position of the end node. A Tile also has lists of edges
//! of other Tiles: the edges that go through it, and the complex turn restrictions. A `Reference` corrects them.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io;
use std::ops::Range;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use serde::{Deserialize, Serialize};

const HEADER: usize = 272;
const NODE: usize = 32;
const TRANSITION: usize = 8;
const EDGE: usize = 48;
/// A block of a tar file.
const TAR: u64 = 512;
/// The Tiles in a row at the levels 0, 1 and 2: Tiles of 4°, 1° and 0.25°.
const COLUMNS: [u32; 3] = [90, 360, 1440];
/// The bits of an end node that give the level and the Tile.
const OF_TILE: u64 = 0x1ff_ffff;
const NUMBER: u64 = 0x1f_ffff;
/// The first bit of `opp_index_` in the first word of an edge, and the bits of `length_` in the fifth one.
const OPPOSITE: u32 = 54;
const LENGTH: u64 = 0xff_ffff << 32;
/// `forwardaccess_` and `reverseaccess_` in the fourth word of an edge. Nobody can use an edge with no end: the matrix of Valhalla
/// reads the edge that goes back from the place of a request with no check, and the process stops.
const ACCESS: u64 = 0xff_ffff;

/// What a zone keeps to correct its Tiles when the other zones are there.
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
pub struct Joints {
    edges: Vec<Joint>,
    references: Vec<Reference>,
}

impl std::fmt::Display for Joints {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} edges go to other zones, {} edges of other zones in the lists", self.edges.len(), self.references.len())
    }
}

/// An edge of another zone in a list of a Tile.
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Reference {
    tile: u32,
    /// The position in the Tile.
    at: u32,
    to: u32,
    /// The position of its first node.
    place: u64,
    edge: Edge,
}

/// What two Builds give in the same way for one edge of a node: the Tile of its end, its length and its direction.
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone, Copy)]
struct Edge {
    to: u32,
    length: u32,
    forward: bool,
}

/// An edge that goes to another zone.
#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Joint {
    /// The level and the number of the Tile, as in `index.bin`.
    tile: u32,
    edge: u32,
    to: u32,
    node: Node,
}

/// The position of a node with its access, and the number of its edges.
#[derive(Serialize, Deserialize, Debug, PartialEq, Eq, Hash, Clone, Copy)]
struct Node {
    place: u64,
    edges: u8,
}

/// The Tile of the level 0 that contains the Tile `id`.
fn cell(id: u32) -> Option<u32> {
    let (level, number) = ((id & 7) as usize, id >> 3);
    let (columns, side) = (*COLUMNS.get(level)?, 1 << (2 * level));
    Some(number / columns / side * COLUMNS[0] + number % columns / side)
}

fn word(bytes: &[u8], at: usize) -> io::Result<u64> {
    let word = bytes.get(at..at + 8).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "a Tile is too short"))?;
    Ok(u64::from_le_bytes(word.try_into().expect("8 bytes")))
}

/// The nodes of a Tile, the position of its edges, and the number of edges.
fn parts(tile: &[u8]) -> io::Result<(usize, usize, usize)> {
    let (counts, transitions) = (word(tile, 40)?, word(tile, 48)? as usize & 0x3f_ffff);
    let (nodes, edges) = ((counts & NUMBER) as usize, (counts >> 21 & NUMBER) as usize);
    Ok((nodes, HEADER + NODE * nodes + TRANSITION * transitions, edges))
}

/// The first part of a Tile that a reader wants in one time: its nodes and its edges. A long route reads most of them at the levels 0
/// and 1. At the level 2, it reads many of a small Tile, but only some streets of a city, where the result is 0. A route by bicycle or
/// on foot (`streets`) reads most of the level 2, and only some large roads. The names and the shapes are after them, about 1/3 of the Tile, and only the edges of the path
/// use them.
pub fn soon(tile: &[u8], streets: bool) -> usize {
    match (tile.first().map(|b| b & 7), parts(tile)) {
        (level, Ok((_, edges, count))) if if streets { level == Some(2) } else { matches!(level, Some(0 | 1)) || edges + EDGE * count <= 4 << 20 } => {
            (edges + EDGE * count).min(tile.len())
        }
        _ => 0,
    }
}

/// The number of a Tile, from its first bytes.
pub fn id(tile: &[u8]) -> Option<u32> {
    word(tile, 0).ok().map(|w| (w & OF_TILE) as u32)
}

/// The Tiles around a Tile, at the same level.
pub fn neighbours(id: u32) -> impl Iterator<Item = u32> {
    let (level, number) = (id & 7, i64::from(id >> 3));
    let columns = COLUMNS.get(level as usize).map_or(0, |c| i64::from(*c));
    let around = (-1..=1).flat_map(|y| (-1..=1).map(move |x| (x, y))).filter(move |at| *at != (0, 0) && columns > 0);
    // The rows are half of the columns. The first column is next to the last one.
    around.filter_map(move |(x, y)| {
        let row = number / columns + y;
        (0..columns / 2).contains(&row).then(|| ((row * columns + (number % columns + x).rem_euclid(columns)) as u32) << 3 | level)
    })
}

/// The bits of `Node::place` that give the position in the Tile.
const POSITION: u64 = (1 << 52) - 1;

fn node(tile: &[u8], number: usize) -> io::Result<Node> {
    let at = HEADER + NODE * number;
    Ok(Node { place: word(tile, at)?, edges: (word(tile, at + 8)? >> 21 & 0x7f) as u8 })
}

/// The edge at the position `at` of a Tile.
fn edge(tile: &[u8], at: usize) -> io::Result<Edge> {
    let first = word(tile, at)?;
    Ok(Edge { to: (first & OF_TILE) as u32, length: ((word(tile, at + 32)? & LENGTH) >> 32) as u32, forward: first >> 61 & 1 == 1 })
}

/// The first edge of a node.
fn first(tile: &[u8], number: usize) -> io::Result<usize> {
    Ok((word(tile, HEADER + NODE * number + 8)? & NUMBER) as usize)
}

/// The nodes of a Tile at each of the positions `wanted`. A Tile of a large city has some hundred thousand nodes.
fn places(tile: &[u8], wanted: impl Iterator<Item = u64>) -> io::Result<HashMap<u64, Vec<(usize, Node)>>> {
    let mut places: HashMap<u64, Vec<(usize, Node)>> = wanted.map(|place| (place, Vec::new())).collect();
    for n in 0..parts(tile)?.0 {
        let node = node(tile, n)?;
        if let Some(nodes) = places.get_mut(&(node.place & POSITION)) {
            nodes.push((n, node));
        }
    }
    Ok(places)
}

/// The positions in a Tile of the edges in its lists: the edges near each place (`edge_bins_`), then the complex restrictions.
fn lists(tile: &[u8]) -> io::Result<Vec<usize>> {
    let number = |at: usize| Ok::<_, io::Error>((word(tile, at)? & 0xffff_ffff) as usize);
    let (restrictions, end) = (number(96)?, number(104)?);
    // The last of the 25 `bin_offsets_` is the number of edges.
    let bins = 8 * number(116 + 4 * 24)?;
    // The bounding circles of these edges are after them, if the Tile has circles.
    let after = match number(228)? {
        0 => restrictions,
        circles => circles,
    };
    let start = after.checked_sub(bins).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "the lists of a Tile are not correct"))?;
    let mut all: Vec<usize> = (start..after).step_by(8).collect();
    let mut at = restrictions;
    while at < end {
        // The first edge, the last edge, the data with the number of edges between them, then these edges.
        let between = (word(tile, at + 16)? >> 16 & 0x1f) as usize;
        all.extend([at, at + 8]);
        all.extend((0..between).map(|i| at + 24 + 8 * i));
        at += 24 + 8 * between;
    }
    Ok(all)
}

/// Keeps the Tiles of `cells` (Tiles of the level 0) in the Tile folder `dir`, and gives their links to the other Tiles.
pub fn cut(dir: &Path, cells: &[u32]) -> io::Result<Joints> {
    let mut files = BTreeMap::new();
    let mut folders = vec![dir.to_owned()];
    while let Some(folder) = folders.pop() {
        for e in fs::read_dir(&folder)? {
            let path = e?.path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "gph") {
                // `2/000/814/336.gph`
                let name = path.with_extension("");
                let name = name.strip_prefix(dir).expect("a file of the folder").to_string_lossy().into_owned();
                let id = name.split_once('/').and_then(|(l, n)| Some(l.parse::<u32>().ok()? | n.replace('/', "").parse::<u32>().ok()? << 3));
                files.insert(id.ok_or_else(|| io::Error::other(format!("{name}: not a Tile")))?, path);
            }
        }
    }
    let here = |id: u32| cell(id).is_some_and(|c| cells.contains(&c));
    let (mut joints, mut others) = (Joints::default(), HashMap::new());
    for (&id, path) in files.iter().filter(|(id, _)| here(**id)) {
        let tile = fs::read(path)?;
        let (_, at, edges) = parts(&tile)?;
        let ends = (0..edges).map(|e| (Some(e), at + EDGE * e));
        for (own, at) in ends.chain(lists(&tile)?.into_iter().map(|at| (None, at))) {
            let link = word(&tile, at)?;
            let (to, number) = ((link & OF_TILE) as u32, (link >> 25 & NUMBER) as usize);
            let Some(other) = files.get(&to).filter(|_| !here(to)) else { continue };
            if !others.contains_key(&to) {
                others.insert(to, fs::read(other)?);
            }
            let other: &[u8] = &others[&to];
            match own {
                Some(edge) => joints.edges.push(Joint { tile: id, edge: edge as u32, to, node: node(other, number)? }),
                None => {
                    let (nodes, edges, _) = parts(other)?;
                    // The edges are in the order of their nodes.
                    let (mut low, mut high) = (0, nodes);
                    while high - low > 1 {
                        let middle = (low + high) / 2;
                        if first(other, middle)? <= number { low = middle } else { high = middle }
                    }
                    joints.references.push(Reference {
                        tile: id,
                        at: at as u32,
                        to,
                        place: node(other, low)?.place & POSITION,
                        edge: edge(other, edges + EDGE * number)?,
                    });
                }
            }
        }
    }
    for (_, path) in files.iter().filter(|(id, _)| !here(**id)) {
        fs::remove_file(path)?;
    }
    Ok(joints)
}

/// The file with the Tiles of all the zones, complete or not.
pub trait Store: Sync {
    fn read(&self, bytes: &mut [u8], at: u64) -> io::Result<()>;
    /// Each correction is one word.
    fn write(&self, word: u64, at: u64) -> io::Result<()>;
}

impl Store for File {
    fn read(&self, bytes: &mut [u8], at: u64) -> io::Result<()> {
        self.read_exact_at(bytes, at)
    }
    fn write(&self, word: u64, at: u64) -> io::Result<()> {
        self.write_all_at(&word.to_le_bytes(), at)
    }
}

/// Identifier -> zone, position, size.
pub type Tiles = BTreeMap<u32, (usize, u64, u32)>;

/// The Tiles of the Tile extract at `base`: the identifier, the position in the file and the size, from its `index.bin`.
pub fn index(extract: &impl Store, base: u64) -> io::Result<Vec<(u32, u64, u32)>> {
    let mut head = [0; TAR as usize];
    extract.read(&mut head, base)?;
    let head = tar::Header::from_byte_slice(&head);
    if head.path_bytes().as_ref() != b"index.bin" {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the Tile extract does not start with index.bin"));
    }
    let mut bytes = vec![0; head.entry_size()? as usize];
    extract.read(&mut bytes, base + TAR)?;
    let number = |b: &[u8]| u32::from_le_bytes(b.try_into().expect("4 bytes"));
    Ok(bytes.chunks_exact(16).map(|e| (number(&e[8..12]), base + u64::from_le_bytes(e[..8].try_into().expect("8 bytes")), number(&e[12..]))).collect())
}

/// The position of the first zone in the file of `join`. The index is before it: 20 MiB have space for all the Tiles of the Earth.
pub const START: u64 = 20 << 20;

/// The Tiles of all the zones, from their Tile extracts, and the start of the common file: the `index.bin` that Valhalla reads.
pub fn head(zones: impl IntoIterator<Item = Vec<(u32, u64, u32)>>) -> io::Result<(Tiles, Vec<u8>)> {
    // If two zones have a Tile, the first one gives it.
    let mut from = Tiles::new();
    for (zone, tiles) in zones.into_iter().enumerate() {
        for (id, at, size) in tiles {
            from.entry(id).or_insert((zone, at, size));
        }
    }
    let mut head = tar::Header::new_gnu();
    head.set_path("index.bin")?;
    head.set_size(16 * from.len() as u64);
    head.set_mode(0o644);
    head.set_cksum();
    let entries = from.iter().flat_map(|(id, (_, at, size))| at.to_le_bytes().into_iter().chain(id.to_le_bytes()).chain(size.to_le_bytes()));
    let head: Vec<u8> = head.as_bytes().iter().copied().chain(entries).collect();
    if head.len() as u64 > START {
        return Err(io::Error::other(format!("{} Tiles: too many for the index", from.len())));
    }
    Ok((from, head))
}

/// The corrections of the edges that go to a Tile that no zone has: the position from the first edge, and the word.
fn closed<'a>(edges: &'a [u8], tiles: &'a Tiles) -> impl Iterator<Item = (usize, u64)> + 'a {
    (0..edges.len() / EDGE).map(|e| EDGE * e).filter_map(|e| {
        let known = tiles.contains_key(&((word(edges, e).ok()? & OF_TILE) as u32));
        (!known).then(|| Some((e + 24, word(edges, e + 24).ok()? & !ACCESS)))?
    })
}

/// `join` for one Tile in memory: closes its edges to the Tiles that no zone has.
pub fn close(tile: &mut [u8], tiles: &Tiles) -> io::Result<()> {
    let (_, start, count) = parts(tile)?;
    let edges = tile.get_mut(start..start + EDGE * count).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "a Tile is too short"))?;
    let words: Vec<_> = closed(edges, tiles).collect();
    words.into_iter().for_each(|(at, word)| edges[at..at + 8].copy_from_slice(&word.to_le_bytes()));
    Ok(())
}

/// Makes one Tile extract of the file `out`, and corrects the edges between the zones. The file already has the Tile extract of
/// each zone, from the position that comes with its Joints. Valhalla reads only `index.bin`, thus the Tiles stay at their place.
/// A second call after a stop gives the same file.
pub fn join(zones: &[(u64, Joints)], out: &Path) -> io::Result<()> {
    let file = File::options().read(true).write(true).open(out)?;
    let (from, head) = head(zones.iter().map(|(base, _)| index(&file, *base)).collect::<io::Result<Vec<_>>>()?)?;
    file.write_all_at(&head, 0)?;
    // The world has 100 GB of Tiles: read only their edges, in the order of the file, with several threads.
    let mut all: Vec<(u64, u32)> = from.values().map(|(_, at, size)| (*at, *size)).collect();
    all.sort_unstable();
    let next = AtomicUsize::new(0);
    let close = || -> io::Result<()> {
        while let Some(&(at, size)) = all.get(next.fetch_add(1, Relaxed)) {
            let mut head = [0; HEADER];
            file.read_exact_at(&mut head, at)?;
            let (_, start, count) = parts(&head)?;
            if start + EDGE * count > size as usize {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "a Tile is too short"));
            }
            let mut edges = vec![0; EDGE * count];
            file.read_exact_at(&mut edges, at + start as u64)?;
            for (e, word) in closed(&edges, &from) {
                file.write(word, at + (start + e) as u64)?;
            }
        }
        Ok(())
    };
    std::thread::scope(|s| {
        let threads: Vec<_> = (0..16).map(|_| s.spawn(close)).collect();
        threads.into_iter().try_for_each(|t| t.join().expect("a thread of join"))
    })?;
    link(zones, &from, &file)?;
    file.sync_all()
}

/// Corrects the edges between the zones: the number of the end node in the Tiles of the other zone. It reads only the Tiles at the
/// limits of the zones.
pub fn link(zones: &[(u64, Joints)], from: &Tiles, file: &impl Store) -> io::Result<()> {
    // Only the links of the Tiles that are in the file.
    let used = |zone: usize, tile: u32, end: u32| from.get(&tile).is_some_and(|f| f.0 == zone) && from.contains_key(&end);
    let used = &used;
    let joints: Vec<&Joint> = zones.iter().enumerate().flat_map(|(z, (_, j))| j.edges.iter().filter(move |j| used(z, j.tile, j.to))).collect();
    let references: Vec<&Reference> = zones.iter().enumerate().flat_map(|(z, (_, j))| j.references.iter().filter(move |r| used(z, r.tile, r.to))).collect();
    let (edges, lists) = (joints.len(), references.len());
    let (lost, unknown) = correct(joints, references, from, file)?;
    eprintln!("{} zones, {} Tiles, {edges} edges between them ({lost} with no end), {lists} edges in lists ({unknown} unknown)", zones.len(), from.len());
    Ok(())
}

impl Joints {
    /// For `link_tile`: the edges in the order of their Tiles.
    pub fn sort(&mut self) {
        self.edges.sort_by_key(|j| j.tile);
        self.references.sort_by_key(|r| r.tile);
    }

    /// `link` for the Tiles `ids` of this zone. `file` has the Tiles with no correction.
    pub fn link_tiles(&self, ids: impl Iterator<Item = u32> + Clone, from: &Tiles, file: &impl Store) -> io::Result<()> {
        let edges = ids.clone().flat_map(|id| &self.edges[self.edges.partition_point(|j| j.tile < id)..self.edges.partition_point(|j| j.tile <= id)]);
        let references =
            ids.flat_map(|id| &self.references[self.references.partition_point(|r| r.tile < id)..self.references.partition_point(|r| r.tile <= id)]);
        correct(edges.filter(|j| from.contains_key(&j.to)).collect(), references.filter(|r| from.contains_key(&r.to)).collect(), from, file).map(drop)
    }
}

/// The first bytes to read of a Tile: a small Tile is then complete.
const FIRST: usize = 256 << 10;
/// Two parts of a Tile with less than this between them are one read.
const GAP: usize = 256 << 10;

/// The nodes of a Tile at the positions `wanted`, the position of its edges, and its bytes: only its nodes and the edges of these
/// nodes. The other bytes are zero, and they use no memory. Two zones are thus linked with a small part of their Tiles.
#[expect(clippy::type_complexity, reason = "one use")]
fn far(
    (_, at, size): (usize, u64, u32),
    wanted: impl Iterator<Item = u64>,
    file: &impl Store,
) -> io::Result<(Vec<u8>, usize, HashMap<u64, Vec<(usize, Node)>>)> {
    let mut tile = vec![0; size as usize];
    let read = |tile: &mut Vec<u8>, part: Range<usize>| match tile.get_mut(part.clone()) {
        Some([]) => Ok(()),
        Some(bytes) => file.read(bytes, at + part.start as u64),
        None => Err(io::Error::new(io::ErrorKind::InvalidData, "a Tile is too short")),
    };
    let start = tile.len().min(FIRST);
    read(&mut tile, 0..start)?;
    let (nodes, edges, _) = parts(&tile)?;
    let start = start.max(HEADER + NODE * nodes);
    read(&mut tile, FIRST.min(start)..start)?;
    let places = places(&tile, wanted)?;
    let mut needed = Vec::new();
    for (n, node) in places.values().flatten() {
        let from = edges + EDGE * first(&tile, *n)?;
        needed.push(from..from + EDGE * usize::from(node.edges));
    }
    needed.sort_unstable_by_key(|r| r.start);
    let mut run = start..start;
    for r in needed {
        if r.start > run.end + GAP {
            read(&mut tile, std::mem::replace(&mut run, r))?;
        } else {
            run.end = run.end.max(r.end);
        }
    }
    read(&mut tile, run)?;
    Ok((tile, edges, places))
}

/// The number of edges with no end, and of unknown edges in the lists.
fn correct(mut joints: Vec<&Joint>, mut references: Vec<&Reference>, to: &Tiles, file: &impl Store) -> io::Result<(usize, usize)> {
    joints.sort_by_key(|j| j.to);
    references.sort_by_key(|r| r.to);
    let (mut lost, mut unknown) = (0, 0);
    let ends: BTreeSet<u32> = joints.iter().map(|j| j.to).chain(references.iter().map(|r| r.to)).collect();
    let ends: Vec<_> = ends
        .into_iter()
        .map(|end| {
            let joints = &joints[joints.partition_point(|j| j.to < end)..joints.partition_point(|j| j.to <= end)];
            (end, joints, &references[references.partition_point(|r| r.to < end)..references.partition_point(|r| r.to <= end)])
        })
        .collect();
    let read = |(end, joints, references): &(u32, &[&Joint], &[&Reference])| {
        far(to[end], joints.iter().map(|j| j.node.place & POSITION).chain(references.iter().map(|r| r.place)), file)
    };
    // Each Tile costs some requests to the Object store, one after the other. Four Tiles at the same time stay small in memory.
    let tiles = ends.chunks(4).flat_map(|some| {
        std::thread::scope(|s| {
            let threads: Vec<_> = some.iter().map(|end| s.spawn(|| read(end))).collect();
            threads.into_iter().map(|t| t.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))).collect::<Vec<_>>()
        })
    });
    for ((_, joints, references), tile) in ends.iter().zip(tiles) {
        let (tile, edges, places) = tile?;
        for j in *joints {
            let (at, of) = (to[&j.tile].1, read_word(file, to[&j.tile].1 + 40)?);
            let transitions = read_word(file, at + 48)? & 0x3f_ffff;
            let edge = at + HEADER as u64 + NODE as u64 * (of & NUMBER) + TRANSITION as u64 * transitions + EDGE as u64 * u64::from(j.edge);
            let end = read_word(file, edge)?;
            let length = read_word(file, edge + 32)? & LENGTH;
            // The edge that goes back, as its index at the end node: Valhalla uses it to search from the two ends of a route.
            let back = |n: usize, count: u8| -> io::Result<Option<usize>> {
                let first = first(&tile, n)?;
                let index = (end >> OPPOSITE & 0x7f) as usize;
                for i in [index].into_iter().chain(0..count.into()).filter(|i| *i < count.into()) {
                    let at = edges + EDGE * (first + i);
                    if (word(&tile, at)? & OF_TILE) as u32 == j.tile && word(&tile, at + 32)? & LENGTH == length {
                        return Ok(Some(i));
                    }
                }
                Ok(None)
            };
            // Two nodes can have the same position, for example on two levels of a bridge. Far from its zone, for example at the
            // port of a ferry, a Build can give another number of edges to the node: the same number is only better.
            let mut found = None;
            for &(n, node) in places.get(&(j.node.place & POSITION)).into_iter().flatten() {
                if found.is_none() || node == j.node {
                    if let Some(i) = back(n, node.edges)? {
                        found = Some((n, i));
                        if node == j.node {
                            break;
                        }
                    }
                }
            }
            // The data of the two zones can have different dates. An edge with no end goes to a Tile that is not there, at the
            // South Pole: Valhalla then stops at the edge of the data, as for a zone that is not in service.
            let end = match found {
                Some((n, i)) => {
                    if i as u64 != end >> OPPOSITE & 0x7f {
                        // The same index among the edges of the level (`localedgeidx_`, `opp_local_idx_`).
                        let first = first(&tile, n)?;
                        let local = word(&tile, edges + EDGE * (first + i) + 40)? >> 32 & 0x7f;
                        let last = read_word(file, edge + 40)?;
                        file.write(last & !(0x7f << 39) | local << 39, edge + 40)?;
                    }
                    end & !(NUMBER << 25 | 0x7f << OPPOSITE) | (n as u64) << 25 | (i as u64) << OPPOSITE
                }
                None => {
                    lost += 1;
                    file.write(read_word(file, edge + 24)? & !ACCESS, edge + 24)?;
                    end & !(NUMBER << 25 | OF_TILE) | u64::from(j.tile & 7)
                }
            };
            file.write(end, edge)?;
        }
        for r in *references {
            let mut found = None;
            for &(n, node) in places.get(&r.place).into_iter().flatten() {
                let first = first(&tile, n)?;
                for e in first..first + usize::from(node.edges) {
                    if found.is_none() && edge(&tile, edges + EDGE * e)? == r.edge {
                        found = Some(e as u64);
                    }
                }
            }
            let at = to[&r.tile].1 + u64::from(r.at);
            let link = read_word(file, at)?;
            let link = match found {
                Some(e) => link & !(NUMBER << 25) | e << 25,
                None => {
                    unknown += 1;
                    link & !(NUMBER << 25 | OF_TILE) | u64::from(r.tile & 7)
                }
            };
            file.write(link, at)?;
        }
    }
    Ok((lost, unknown))
}

fn read_word(file: &impl Store, at: u64) -> io::Result<u64> {
    let mut b = [0; 8];
    file.read(&mut b, at)?;
    Ok(u64::from_le_bytes(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Tile with nodes `(place, end nodes)`, and its lists: a near edge, the first and the last edge of a restriction, its data, an edge.
    fn tile(nodes: &[(u64, Vec<u64>)], list: [u64; 5]) -> Vec<u8> {
        let mut t = vec![0; HEADER];
        let edges: usize = nodes.iter().map(|n| n.1.len()).sum();
        t[40..48].copy_from_slice(&(nodes.len() as u64 | (edges as u64) << 21).to_le_bytes());
        let mut first = 0u64;
        for (place, ends) in nodes {
            t.extend(place.to_le_bytes());
            t.extend((first | (ends.len() as u64) << 21).to_le_bytes());
            t.extend([0; 16]);
            first += ends.len() as u64;
        }
        for end in nodes.iter().flat_map(|n| &n.1) {
            t.extend(end.to_le_bytes());
            t.extend([7; EDGE - 8]);
        }
        // One edge in the list of the last place, then a restriction with one edge between the two others.
        // The bounding circle of the near edge is between them.
        let restrictions = t.len() as u32 + 16;
        t[228..232].copy_from_slice(&(restrictions - 8).to_le_bytes());
        t.extend(list[0].to_le_bytes());
        t.extend([9; 8]);
        list[1..].iter().for_each(|e| t.extend(e.to_le_bytes()));
        t[96..100].copy_from_slice(&restrictions.to_le_bytes());
        t[104..108].copy_from_slice(&(restrictions + 32).to_le_bytes());
        t[212..216].copy_from_slice(&1u32.to_le_bytes());
        t
    }

    fn end(tile: u32, node: u64) -> u64 {
        u64::from(tile) | node << 25
    }

    /// The Tile folder and its Tile extract, as `valhalla_build_extract` makes it.
    fn extract(dir: &Path) -> Vec<(u32, Vec<u8>)> {
        let tiles: Vec<_> = [A, B].into_iter().filter_map(|id| Some((id, fs::read(dir.join(name(id))).ok()?))).collect();
        let mut out = tar::Builder::new(File::create(dir.join("tiles.tar")).unwrap());
        let (mut at, mut index) = (1024u64, Vec::new());
        for (id, t) in &tiles {
            at += 512;
            index.extend(at.to_le_bytes().into_iter().chain(id.to_le_bytes()).chain((t.len() as u32).to_le_bytes()));
            at += (t.len() as u64).next_multiple_of(512);
        }
        let mut add = |name: &str, bytes: &[u8]| {
            let mut h = tar::Header::new_gnu();
            h.set_size(bytes.len() as u64);
            out.append_data(&mut h, name, bytes).unwrap();
        };
        add("index.bin", &index);
        tiles.iter().for_each(|(id, t)| add(&name(*id), t));
        out.finish().unwrap();
        tiles
    }

    fn name(id: u32) -> String {
        format!("0/{:03}/{:03}.gph", (id >> 3) / 1000, (id >> 3) % 1000)
    }

    const A: u32 = 3195 << 3;
    const B: u32 = 3196 << 3;

    #[test]
    fn a_tile_is_in_one_cell() {
        assert_eq!(cell(A), Some(3195));
        // 4.0° E, 51.25° N, then 3° E, 50° N.
        assert_eq!(cell(814_336 << 3 | 2), Some(3196));
        assert_eq!(cell(50_583 << 3 | 1), Some(3195));
        assert_eq!(cell(3), None);
    }

    /// A file in memory that counts the bytes that it gives.
    struct Counted(Vec<u8>, AtomicUsize);

    impl Store for Counted {
        fn read(&self, bytes: &mut [u8], at: u64) -> io::Result<()> {
            self.1.fetch_add(bytes.len(), Relaxed);
            bytes.copy_from_slice(self.0.get(at as usize..at as usize + bytes.len()).ok_or(io::ErrorKind::UnexpectedEof)?);
            Ok(())
        }
        fn write(&self, _: u64, _: u64) -> io::Result<()> {
            unreachable!()
        }
    }

    #[test]
    fn a_link_reads_a_part_of_a_large_tile() {
        // Each node has two edges, and its number is its position.
        let nodes: Vec<_> = (0..20_000).map(|n| (n, vec![end(A, n), end(B, n)])).collect();
        let whole = tile(&nodes, [end(B, 0); 5]);
        let file = Counted([vec![7; 100], whole.clone()].concat(), AtomicUsize::new(0));
        let wanted = [0, 3, 9_000, 19_999, 30_000];
        let (part, edges, places) = far((0, 100, whole.len() as u32), wanted.into_iter(), &file).unwrap();
        assert_eq!(wanted.map(|w| places[&w].len()), [1, 1, 1, 1, 0]);
        for w in &wanted[..4] {
            let first = first(&whole, *w as usize).unwrap();
            let range = edges + EDGE * first..edges + EDGE * (first + 2);
            assert!(whole[range.clone()].iter().any(|b| *b != 0) && part[range.clone()] == whole[range]);
        }
        // The nodes are 640 KB of 2.6 MB.
        assert!(file.1.load(Relaxed) < 700_000, "{}", file.1.load(Relaxed));
        let mut level_2 = whole.clone();
        level_2[0] = 2;
        assert_eq!((soon(&whole, false), soon(&level_2, false)), (edges + EDGE * 40_000, edges + EDGE * 40_000));
        // The number of edges of a city.
        level_2[40..48].copy_from_slice(&(20_000u64 | 90_000 << 21).to_le_bytes());
        assert_eq!(soon(&level_2, false), 0);
        assert_eq!(soon(&level_2, true), level_2.len());
    }

    #[test]
    fn the_tiles_around_a_tile() {
        let around = |level: u32, number: u32| neighbours(number << 3 | level).map(|n| (n & 7, n >> 3)).collect::<Vec<_>>();
        assert_eq!(around(1, 1000), [639, 640, 641, 999, 1001, 1359, 1360, 1361].map(|n| (1, n)));
        // The first column of the first row.
        assert_eq!(around(0, 0), [89, 1, 179, 90, 91].map(|n| (0, n)));
        assert_eq!(neighbours(3).count(), 0);
    }

    #[test]
    fn two_zones_make_one_graph() {
        // The place 30 is in A, and 10 and 20 are in B. Each Build has all the nodes of its zone, and a part of the other one.
        // B has two nodes at the place 20, and only the second one has an edge to A. The west part gives it one edge less.
        // The lists of A have the edge from the second node 20 to A, and an edge of A. In B, it is an edge that the west part does
        // not have at the same number.
        let data = 1 << 16;
        let none = [end(B, 0), end(B, 0), end(B, 0), data, end(B, 0)];
        let whole = [
            tile(&[(30, vec![end(B, 2)]), (31, vec![end(B, 9)])], [end(B, 2), end(A, 0), end(B, 2), data, end(B, 2)]),
            tile(&[(10, vec![]), (20, vec![end(B, 0)]), (20, vec![end(B, 0), end(A, 0)])], none),
        ];
        let west = [
            tile(&[(30, vec![end(B, 0)]), (31, vec![end(B, 1)])], [end(B, 0), end(A, 0), end(B, 0), data, end(B, 0)]),
            tile(&[(20, vec![end(A, 0)]), (77, vec![end(A, 1)])], none),
        ];
        let east = [tile(&[(5, vec![]), (30, vec![end(B, 2)])], none), tile(&[(10, vec![]), (20, vec![end(B, 0)]), (20, vec![end(B, 0), end(A, 1)])], none)];
        let dir = tempfile::tempdir().unwrap();
        let mut zones = Vec::new();
        for (zone, cell, tiles) in [("west", 3195, west), ("east", 3196, east)] {
            let dir = dir.path().join(zone);
            for (id, t) in [A, B].into_iter().zip(tiles) {
                fs::create_dir_all(dir.join(name(id)).parent().unwrap()).unwrap();
                fs::write(dir.join(name(id)), t).unwrap();
            }
            let joints = cut(&dir, &[cell]).unwrap();
            assert_eq!(extract(&dir).len(), 1);
            zones.push((dir.join("tiles.tar"), joints));
        }
        let out = dir.path().join("all.tar");
        // The Tile extracts one after the other, as the server copies them.
        let put = |zones: &[(std::path::PathBuf, Joints)]| {
            let (mut bytes, mut places) = (vec![0; START as usize], Vec::new());
            for (path, joints) in zones {
                places.push((bytes.len() as u64, joints.clone()));
                bytes.extend(fs::read(path).unwrap());
            }
            fs::write(&out, bytes).unwrap();
            places
        };
        let places = put(&zones);
        join(&places, &out).unwrap();
        let once = fs::read(&out).unwrap();
        join(&places, &out).unwrap();
        assert!(once == fs::read(&out).unwrap(), "a second call changes the file");
        let file = File::open(&out).unwrap();
        let read: Vec<_> = index(&file, 0)
            .unwrap()
            .into_iter()
            .map(|(id, at, size)| {
                let mut t = vec![0; size as usize];
                file.read_exact_at(&mut t, at).unwrap();
                (id, t)
            })
            .collect();
        // The node 77 is not in the east part: its edge has no end.
        let mut a = whole[0].clone();
        let last = a.len() - 48 - EDGE;
        a[last..last + 8].fill(0);
        a[last + 24..last + 27].fill(0);
        // The edge that goes back is the second one of its node.
        let first = last - EDGE;
        a[first..first + 8].copy_from_slice(&(end(B, 2) | 1 << OPPOSITE).to_le_bytes());
        let local = word(&a, first + 40).unwrap() & !(0x7f << 39) | 7 << 39;
        a[first + 40..first + 48].copy_from_slice(&local.to_le_bytes());
        assert_eq!(read, [(A, a), (B, whole[1].clone())]);

        // With no east part, nobody can use the two edges that go there. The other bits stay.
        join(&put(&zones[..1]), &out).unwrap();
        let file = File::open(&out).unwrap();
        let (_, at, _) = index(&file, 0).unwrap()[0];
        for edge in [first, last] {
            assert_eq!(read_word(&file, at + edge as u64 + 24).unwrap(), 0x0707_0707_0700_0000);
        }
    }
}
