//! Reads the Map tiles of a PMTiles file (version 3) in the Object store, with no local copy (`docs/architecture/basemap.md` D100).
//! The format: https://github.com/protomaps/PMTiles/blob/main/spec/v3/spec.md

use std::collections::HashMap;
use std::io::{self, Read};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};

use crate::{Artifact, BYTES, Entry, RANGE_READS, READS, Source, wait};

/// The entry of the Artifact that contains the PMTiles file.
pub const MAP: &str = "tiles/map.pmtiles";
/// The header and the root directory are in these first bytes.
const HEAD: u64 = 16_384;
const HEADER: usize = 127;
/// The leaf directories in memory have this number of lines at most: 96 MB.
const LINES: usize = 4_000_000;

/// One line of a directory: Map tiles with the same bytes, or a leaf directory if `run` is 0.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Line {
    id: u64,
    offset: u64,
    length: u32,
    run: u32,
}

type Directory = Arc<Vec<Line>>;

pub struct Pmtiles {
    source: Source,
    file: Entry,
    root: Directory,
    leaves: Mutex<HashMap<u64, Directory>>,
    leaf_start: u64,
    data_start: u64,
    gzip_directories: bool,
    /// `Content-Type` and `Content-Encoding` of the Map tiles.
    pub content_type: &'static str,
    pub encoding: Option<&'static str>,
    pub zooms: [u8; 2],
    /// West, south, east, north.
    pub bounds: [f64; 4],
    /// The JSON of the file: `vector_layers`, `attribution`, …
    pub metadata: serde_json::Value,
    /// Another file has another version.
    pub version: String,
}

fn invalid(text: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("PMTiles: {text}"))
}

impl Artifact {
    /// The PMTiles file of the Artifact, if it has one.
    pub fn pmtiles(&self) -> io::Result<Option<Pmtiles>> {
        let Some(file) = self.manifest.entries.get(MAP) else { return Ok(None) };
        // D192: the Cache keeps what this reads, for a start with no network.
        let mut map = Pmtiles::open(self, file.clone()).inspect_err(|_| _ = std::fs::remove_dir_all(self.dir.join(".kept/tiles")))?;
        // A `.pmtiles` file with no tar has no hash.
        map.version = if file.sha256.is_empty() { &self.manifest.sha256 } else { &file.sha256 }.clone();
        Ok(Some(map))
    }
}

impl Pmtiles {
    fn open(artifact: &Artifact, file: Entry) -> io::Result<Pmtiles> {
        let read = |at: u64, size: u64| artifact.kept_range(MAP, at..at + size);
        let head = read(0, HEAD.min(file.size))?;
        if head.len() < HEADER || &head[..7] != b"PMTiles" || head[7] != 3 {
            return Err(invalid("the file is not a PMTiles file of version 3"));
        }
        let u64_at = |i: usize| u64::from_le_bytes(head[i..i + 8].try_into().expect("8 bytes"));
        let degrees = |i: usize| f64::from(i32::from_le_bytes(head[i..i + 4].try_into().expect("4 bytes"))) / 1e7;
        // Root, metadata, leaves, data: position and size.
        let parts = [8, 24, 40, 56].map(|i| (u64_at(i), u64_at(i + 8)));
        if parts.iter().any(|(at, size)| at.checked_add(*size).is_none_or(|end| end > file.size)) {
            return Err(invalid("a part is out of the file: the file is not complete"));
        }
        let [root, metadata, leaves, data] = parts;
        if root.0 + root.1 > head.len() as u64 {
            return Err(invalid("the root directory is not in the first 16 KiB"));
        }
        // The Object store must have the last byte too: no hash checks this file.
        read(file.size - 1, 1)?;
        let gzip_directories = match head[97] {
            1 => false,
            2 => true,
            n => return Err(invalid(format!("compression {n} of the directories, this version reads 1 (none) and 2 (gzip)"))),
        };
        let encoding = match head[98] {
            0 | 1 => None,
            2 => Some("gzip"),
            3 => Some("br"),
            4 => Some("zstd"),
            n => return Err(invalid(format!("unknown compression {n} of the Map tiles"))),
        };
        let content_type = match head[99] {
            1 => "application/x-protobuf",
            2 => "image/png",
            3 => "image/jpeg",
            4 => "image/webp",
            5 => "image/avif",
            n => return Err(invalid(format!("unknown type {n} of the Map tiles"))),
        };
        let root = directory(&unpack(&head[root.0 as usize..(root.0 + root.1) as usize], gzip_directories)?)?;
        let inside = |l: &Line| l.offset.checked_add(l.length.into()).is_some_and(|end| end <= if l.run == 0 { leaves.1 } else { data.1 });
        if !root.iter().all(inside) {
            return Err(invalid("the root directory gives a position out of the file"));
        }
        let metadata =
            if metadata.1 == 0 { serde_json::Value::Null } else { serde_json::from_slice(&unpack(&read(metadata.0, metadata.1)?, gzip_directories)?)? };
        Ok(Pmtiles {
            source: artifact.source.clone(),
            file,
            root: Arc::new(root),
            leaves: Mutex::default(),
            leaf_start: leaves.0,
            data_start: data.0,
            gzip_directories,
            content_type,
            encoding,
            zooms: [head[100], head[101]],
            bounds: [102, 106, 110, 114].map(degrees),
            metadata,
            version: String::new(),
        })
    }

    pub fn size(&self) -> u64 {
        self.file.size
    }

    /// Bytes of the file itself, for a client that reads its directories.
    pub fn bytes(&self, range: std::ops::Range<u64>) -> io::Result<Vec<u8>> {
        read(&self.source, &self.file, range.start, range.end.saturating_sub(range.start))
    }

    /// The bytes of one Map tile as they are in the file, or `None` if the file does not have it.
    pub fn tile(&self, z: u8, x: u32, y: u32) -> io::Result<Option<Vec<u8>>> {
        let Some(id) = tile_id(z, x, y) else { return Ok(None) };
        let mut lines = self.root.clone();
        // The format permits 3 levels of leaves at most.
        for _ in 0..4 {
            let Some(line) = lines[..lines.partition_point(|l| l.id <= id)].last().copied() else { return Ok(None) };
            if line.run > 0 {
                if id - line.id >= line.run.into() {
                    return Ok(None);
                }
                return read(&self.source, &self.file, self.data_start.saturating_add(line.offset), line.length.into()).map(Some);
            }
            lines = self.leaf(line)?;
        }
        Err(invalid("too many levels of directories"))
    }

    /// `tile`, with no gzip around it.
    pub fn unpacked(&self, z: u8, x: u32, y: u32) -> io::Result<Option<Vec<u8>>> {
        self.tile(z, x, y)?.map(|bytes| unpack(&bytes, self.encoding == Some("gzip"))).transpose()
    }

    fn leaf(&self, line: Line) -> io::Result<Directory> {
        if let Some(leaf) = self.leaves.lock().expect("leaves lock").get(&line.offset) {
            return Ok(leaf.clone());
        }
        let bytes = read(&self.source, &self.file, self.leaf_start.saturating_add(line.offset), line.length.into())?;
        let leaf = Arc::new(directory(&unpack(&bytes, self.gzip_directories)?)?);
        let mut leaves = self.leaves.lock().expect("leaves lock");
        // shortcut: a full memory drops all the leaves; drop only the oldest ones if the planet shows slow requests here.
        if leaves.values().map(|l| l.len()).sum::<usize>() + leaf.len() > LINES {
            leaves.clear();
        }
        leaves.insert(line.offset, leaf.clone());
        Ok(leaf)
    }
}

fn read(source: &Source, file: &Entry, at: u64, size: u64) -> io::Result<Vec<u8>> {
    let end = at.checked_add(size).filter(|end| *end <= file.size).ok_or_else(|| invalid("a position is out of the file"))?;
    let (source, range) = (source.clone(), file.offset + at..file.offset + end);
    let bytes = wait(async move {
        let _permit = READS.acquire().await.map_err(io::Error::other)?;
        source.read(range).await
    })?;
    if bytes.len() as u64 != size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    RANGE_READS.fetch_add(1, Relaxed);
    BYTES.fetch_add(size, Relaxed);
    Ok(bytes)
}

fn unpack(bytes: &[u8], gzip: bool) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    if gzip {
        flate2::read::MultiGzDecoder::new(bytes).read_to_end(&mut out)?
    } else {
        io::copy(&mut &*bytes, &mut out)? as usize
    };
    Ok(out)
}

/// The number of lines, then one column for each field, in varints.
fn directory(mut bytes: &[u8]) -> io::Result<Vec<Line>> {
    let mut varint = || {
        let mut n = 0u64;
        for shift in (0..64).step_by(7) {
            let (first, rest) = bytes.split_first().ok_or_else(|| invalid("a directory is not complete"))?;
            bytes = rest;
            n |= u64::from(first & 0x7f) << shift;
            if first & 0x80 == 0 {
                return Ok(n);
            }
        }
        Err(invalid("a number of a directory is too large"))
    };
    let small = |n: u64| u32::try_from(n).map_err(invalid);
    let (count, mut lines, mut id) = (varint()?, Vec::new(), 0u64);
    // `count` can be incorrect: the vector grows only with the bytes that are there.
    for _ in 0..count {
        id = id.checked_add(varint()?).ok_or_else(|| invalid("the number of a Map tile is too large"))?;
        lines.push(Line { id, offset: 0, length: 0, run: 0 });
    }
    for l in &mut lines {
        l.run = small(varint()?)?;
    }
    for l in &mut lines {
        l.length = small(varint()?)?;
    }
    let mut next = 0u64;
    for (i, l) in lines.iter_mut().enumerate() {
        l.offset = match varint()? {
            0 if i > 0 => next,
            0 => return Err(invalid("the first line of a directory has no position")),
            n => n - 1,
        };
        next = l.offset.saturating_add(l.length.into());
    }
    Ok(lines)
}

/// The position on the Hilbert curve of the zoom, after all the Map tiles of the smaller zooms.
fn tile_id(z: u8, mut x: u32, mut y: u32) -> Option<u64> {
    if z > 31 || x >= 1 << z || y >= 1 << z {
        return None;
    }
    let mut id = ((1u64 << (2 * z)) - 1) / 3;
    for bit in (0..z).rev() {
        let (rx, ry) = (x >> bit & 1, y >> bit & 1);
        id += u64::from((3 * rx) ^ ry) << (2 * bit);
        if ry == 0 {
            if rx == 1 {
                (x, y) = (!x, !y);
            }
            (x, y) = (y, x);
        }
    }
    Some(id)
}

/// `z`, `x`, `y` and the bytes of one Map tile.
type Sample<'a> = ((u8, u32, u32), &'a [u8]);

/// A PMTiles file for the tests: `tiles` are the Map tiles with their bytes, and each leaf has two lines.
#[doc(hidden)]
pub fn sample(tiles: &[Sample], metadata: &str) -> Vec<u8> {
    use std::io::Write;
    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        out.write_all(bytes).expect("write in memory");
        out.finish().expect("write in memory")
    }
    fn pack(lines: &[Line]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut varint = |mut n: u64| {
            while n > 0x7f {
                out.push(n as u8 | 0x80);
                n >>= 7;
            }
            out.push(n as u8);
        };
        varint(lines.len() as u64);
        let mut last = 0;
        lines.iter().for_each(|l| varint(l.id - std::mem::replace(&mut last, l.id)));
        lines.iter().for_each(|l| varint(l.run.into()));
        lines.iter().for_each(|l| varint(l.length.into()));
        lines.iter().for_each(|l| varint(l.offset + 1));
        gzip(&out)
    }
    let (mut data, mut lines) = (Vec::new(), Vec::new());
    for ((z, x, y), bytes) in tiles {
        let bytes = gzip(bytes);
        lines.push(Line { id: tile_id(*z, *x, *y).expect("a correct Map tile"), offset: data.len() as u64, length: bytes.len() as u32, run: 1 });
        data.extend(bytes);
    }
    lines.sort_by_key(|l| l.id);
    let (mut leaves, mut root) = (Vec::new(), Vec::new());
    for lines in lines.chunks(2) {
        let leaf = pack(lines);
        root.push(Line { id: lines[0].id, offset: leaves.len() as u64, length: leaf.len() as u32, run: 0 });
        leaves.extend(leaf);
    }
    let zooms = || tiles.iter().map(|t| t.0.0);
    let mut out = b"PMTiles\x03".to_vec();
    let mut at = HEADER as u64;
    let parts = [pack(&root), gzip(metadata.as_bytes()), leaves, data];
    for p in &parts {
        out.extend(at.to_le_bytes());
        out.extend((p.len() as u64).to_le_bytes());
        at += p.len() as u64;
    }
    out.extend([0; 24]);
    out.extend([1, 2, 2, 1, zooms().min().unwrap_or(0), zooms().max().unwrap_or(0)]);
    [2.5, 49.5, 6.4, 51.5].iter().for_each(|d: &f64| out.extend(((d * 1e7) as i32).to_le_bytes()));
    out.resize(HEADER, 0);
    out.extend(parts.concat());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Content, pack};

    #[test]
    fn numbers_of_the_specification() {
        for (tile, id) in [((0, 0, 0), 0), ((1, 0, 0), 1), ((1, 0, 1), 2), ((1, 1, 1), 3), ((1, 1, 0), 4), ((2, 0, 0), 5), ((12, 3423, 1763), 19_078_479)] {
            assert_eq!(tile_id(tile.0, tile.1, tile.2), Some(id), "{tile:?}");
        }
        assert_eq!((tile_id(1, 2, 0), tile_id(32, 0, 0)), (None, None));
        // Each Map tile of a zoom has its own number.
        let mut ids: Vec<_> = (0..64).flat_map(|x| (0..64).map(move |y| tile_id(6, x, y).unwrap())).collect();
        ids.sort();
        assert!(ids.windows(2).all(|w| w[1] == w[0] + 1));
    }

    #[test]
    fn a_file_in_an_artifact_and_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = |n: &str| dir.path().join(n);
        let tiles: [Sample; 5] = [((0, 0, 0), b"world"), ((1, 0, 0), b"a"), ((1, 1, 1), b"b"), ((3, 4, 2), b"c"), ((3, 7, 7), b"d")];
        let file = sample(&tiles, r#"{"attribution":"OSM"}"#);
        std::fs::write(path("20261221.pmtiles"), &file).unwrap();
        pack(&path("a.tar"), "2026-W52", vec![("styles/x.json".into(), Content::Bytes(b"{}".to_vec())), (MAP.into(), Content::Bytes(file.clone()))]).unwrap();

        for (name, week) in [("a.tar", "2026-W52"), ("20261221.pmtiles", "20261221")] {
            let artifact = Artifact::open(&format!("file://{}", path(name).display()), &path("cache").join(name)).unwrap();
            assert_eq!(artifact.manifest.week, week);
            let map = artifact.pmtiles().unwrap().unwrap();
            assert_eq!((map.zooms, map.bounds, map.encoding), ([0, 3], [2.5, 49.5, 6.4, 51.5], Some("gzip")));
            assert_eq!(map.metadata["attribution"], "OSM");
            for ((z, x, y), bytes) in tiles {
                assert_eq!(unpack(&map.tile(z, x, y).unwrap().unwrap(), true).unwrap(), bytes);
            }
            assert!([(1, 0, 1), (2, 0, 0), (3, 0, 0), (9, 1, 1), (1, 9, 9)].iter().all(|(z, x, y)| map.tile(*z, *x, *y).unwrap().is_none()));
        }

        // A file that is not complete, or that is not a PMTiles file, stops the start.
        for (name, bytes) in [("short.pmtiles", &file[..file.len() - 1]), ("text.pmtiles", b"<html>".as_slice())] {
            std::fs::write(path(name), bytes).unwrap();
            let artifact = Artifact::open(&format!("file://{}", path(name).display()), &path("cache").join(name)).unwrap();
            assert!(artifact.pmtiles().is_err(), "{name}");
        }
    }

    #[test]
    fn a_damaged_directory_is_an_error() {
        assert!(directory(&[]).is_err());
        // 2^63 lines, with no bytes for them.
        assert!(directory(&[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f]).is_err());
        assert!(directory(&[1, 5, 1, 9, 0]).is_err());
        assert_eq!(directory(&[1, 5, 1, 9, 1]).unwrap(), [Line { id: 5, offset: 0, length: 9, run: 1 }]);
    }
}
