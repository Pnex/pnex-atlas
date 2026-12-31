//! D142: an entry in small zstd frames. A read of some bytes takes only their frames. The Tiles of the Router become 2.8 times
//! smaller, and a first long route waits for these bytes.

use std::fs::File;
use std::io::{self, Read, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, atomic::Ordering::Relaxed};

use futures_util::StreamExt;
use sha2::{Digest, Sha256};

use crate::{BLOCK, BYTES, Entry, PARTS, READ, Source, pack};

/// The bytes of the entry in one frame. A larger one is not much smaller after zstd: 2.79 times against 2.81 for 256 KB.
const FRAME: u64 = 128 << 10;
const LEVEL: i32 = 15;

/// The size of each frame is at the end, in a frame that zstd ignores: `zstd -d` reads the full entry.
const SKIPPED: u32 = 0x184D_2A50;

/// The bytes of one entry in the Object store.
#[derive(Clone)]
pub(crate) struct Body {
    pub source: Source,
    pub entry: Entry,
    /// The end of each frame, from the start of the entry. `None`: the entry is not in frames.
    ends: Option<Arc<Vec<u64>>>,
}

fn table_size(size: u64) -> u64 {
    8 + 4 * size.div_ceil(FRAME)
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "the frames of an entry are not correct")
}

impl Body {
    pub fn new(source: Source, entry: Entry, ends: Option<Arc<Vec<u64>>>) -> Body {
        Body { source, entry, ends }
    }

    /// The ends of the frames of an entry, for `new`.
    pub async fn ends(source: &Source, entry: &Entry) -> io::Result<Option<Arc<Vec<u64>>>> {
        let Some(stored) = entry.stored else { return Ok(None) };
        let start = stored.checked_sub(table_size(entry.size)).ok_or_else(invalid)?;
        let table = source.read(entry.offset + start..entry.offset + stored).await?;
        let mut end = 0;
        let ends: Vec<u64> = table
            .chunks_exact(4)
            .skip(2)
            .map(|n| {
                end += u64::from(u32::from_le_bytes(n.try_into().expect("4 bytes")));
                end
            })
            .collect();
        if end != start || ends.len() as u64 != entry.size.div_ceil(FRAME) {
            return Err(invalid());
        }
        Ok(Some(Arc::new(ends)))
    }

    /// Some bytes of the entry.
    pub async fn read(&self, range: Range<u64>) -> io::Result<Vec<u8>> {
        if range.start > range.end || range.end > self.entry.size {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let Some(ends) = &self.ends else {
            BYTES.fetch_add(range.end - range.start, Relaxed);
            return self.source.read_parts(self.entry.offset + range.start..self.entry.offset + range.end).await;
        };
        let part = (READ * BLOCK) as u64;
        let mut bytes = Vec::with_capacity((range.end - range.start) as usize);
        let starts = (range.start / part * part..range.end).step_by(part as usize);
        let mut parts = futures_util::stream::iter(starts).map(|at| self.frames(ends, at.max(range.start)..(at + part).min(range.end))).buffered(PARTS);
        while let Some(part) = parts.next().await {
            bytes.extend_from_slice(&part?);
        }
        Ok(bytes)
    }

    async fn frames(&self, ends: &Arc<Vec<u64>>, range: Range<u64>) -> io::Result<Vec<u8>> {
        let (first, last) = ((range.start / FRAME) as usize, range.end.div_ceil(FRAME) as usize);
        let start = |i: usize| if i == 0 { 0 } else { ends[i - 1] };
        let stored = self.source.read(self.entry.offset + start(first)..self.entry.offset + start(last)).await?;
        BYTES.fetch_add(stored.len() as u64, Relaxed);
        let (ends, size) = (ends.clone(), self.entry.size);
        let unpack = move || {
            let start = |i: usize| if i == 0 { 0 } else { ends[i - 1] };
            let (mut zstd, mut bytes) = (zstd::bulk::Decompressor::new()?, Vec::with_capacity((last - first) * FRAME as usize));
            for i in first..last {
                let frame = stored.get((start(i) - start(first)) as usize..(start(i + 1) - start(first)) as usize).ok_or(io::ErrorKind::UnexpectedEof)?;
                let own = FRAME.min(size - i as u64 * FRAME) as usize;
                let some = zstd.decompress(frame, own)?;
                if some.len() != own {
                    return Err(invalid());
                }
                bytes.extend_from_slice(&some);
            }
            let before = (range.start - first as u64 * FRAME) as usize;
            bytes.truncate(before + (range.end - range.start) as usize);
            bytes.drain(..before);
            Ok(bytes)
        };
        // Not on the threads of `RUNTIME`: the other reads would wait.
        tokio::task::spawn_blocking(unpack).await.map_err(io::Error::other)?
    }
}

/// Some frames. Each one has the checksum of its bytes, 4 bytes that the decompression checks: with a limit of the Cache, the
/// server never has all the bytes for the `sha256` of the entry.
fn compress_frames(part: &[u8]) -> io::Result<Vec<Vec<u8>>> {
    let mut zstd = zstd::bulk::Compressor::new(LEVEL)?;
    zstd.include_checksum(true)?;
    part.chunks(FRAME as usize).map(|frame| zstd.compress(frame)).collect()
}

/// The file `path` in frames, next to it: its path, and the size and the hash of its bytes before.
pub(crate) fn compress(path: &Path) -> io::Result<(PathBuf, u64, String)> {
    let mut out = path.as_os_str().to_owned();
    out.push(".zst");
    let (out, file) = (PathBuf::from(out), File::open(path)?);
    let (mut packed, mut hash, mut size, mut sizes) = (io::BufWriter::new(File::create(&out)?), Sha256::new(), 0, Vec::new());
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    loop {
        let mut bytes = Vec::new();
        (&file).take(FRAME * 16 * threads as u64).read_to_end(&mut bytes)?;
        if bytes.is_empty() {
            break;
        }
        hash.update(&bytes);
        size += bytes.len() as u64;
        let frames = std::thread::scope(|s| {
            let tasks: Vec<_> = bytes.chunks(FRAME as usize * 16).map(|part| s.spawn(move || compress_frames(part))).collect();
            tasks.into_iter().map(|t| t.join().unwrap_or_else(|_| Err(io::Error::other("a panic")))).collect::<io::Result<Vec<_>>>()
        })?;
        for frame in frames.iter().flatten() {
            sizes.push(frame.len() as u32);
            packed.write_all(frame)?;
        }
    }
    packed.write_all(&SKIPPED.to_le_bytes())?;
    packed.write_all(&(4 * sizes.len() as u32).to_le_bytes())?;
    for size in sizes {
        packed.write_all(&size.to_le_bytes())?;
    }
    packed.into_inner()?.sync_all()?;
    Ok((out, size, pack::hex(hash.finalize())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Artifact, Content};

    #[test]
    fn a_packed_entry_gives_the_same_bytes() {
        let dir = tempfile::tempdir().unwrap();
        // More than one part of `read`, with an end that is not the end of a frame.
        let bytes: Vec<u8> = (0..(9 << 20) + 12345u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 27) as u8).collect();
        std::fs::write(dir.path().join("tiles"), &bytes).unwrap();
        let tar = dir.path().join("a.tar");
        crate::pack(&tar, "w", vec![("t/tiles".into(), Content::Packed(dir.path().join("tiles"))), ("small".into(), Content::Bytes(vec![7]))]).unwrap();
        assert!(!dir.path().join("tiles").exists() && !dir.path().join("tiles.zst").exists() && tar.metadata().unwrap().len() < bytes.len() as u64 * 3 / 4);
        let artifact = Artifact::open(&format!("file://{}", tar.display()), &dir.path().join("cache")).unwrap();
        let size = bytes.len() as u64;
        for range in [0..0, 0..1, 5..FRAME + 5, FRAME..2 * FRAME, FRAME - 1..FRAME + 1, (8 << 20) - 3..(8 << 20) + 3, size - 7..size, size..size, 0..size] {
            assert!(artifact.range("t/tiles", range.clone()).unwrap() == bytes[range.start as usize..range.end as usize], "{range:?}");
        }
        assert!(artifact.range("t/tiles", size - 1..size + 1).is_err());
        assert!(artifact.bytes("t/tiles").unwrap() == bytes && artifact.bytes("small").unwrap() == [7]);
        assert!(std::fs::read(artifact.folder("t").unwrap().join("tiles")).unwrap() == bytes);
        assert!(artifact.small_files("").unwrap()["t/tiles"] == bytes);
    }

    #[test]
    fn a_wrong_byte_in_a_frame_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        // zstd keeps these bytes as they are, thus only the checksum finds the change.
        let mut n = 1u64;
        let bytes: Vec<u8> = std::iter::repeat_with(|| {
            n = n.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (n >> 56) as u8
        })
        .take(3 * FRAME as usize)
        .collect();
        std::fs::write(dir.path().join("t"), &bytes).unwrap();
        let tar = dir.path().join("a.tar");
        let manifest = crate::pack(&tar, "w", vec![("t".into(), Content::Packed(dir.path().join("t")))]).unwrap();
        let mut all = std::fs::read(&tar).unwrap();
        all[(manifest.entries["t"].offset + FRAME + FRAME / 2) as usize] ^= 1;
        std::fs::write(&tar, &all).unwrap();
        let artifact = Artifact::open(&format!("file://{}", tar.display()), &dir.path().join("cache")).unwrap();
        assert!(artifact.range("t", 0..FRAME).unwrap() == bytes[..FRAME as usize]);
        assert!(artifact.range("t", FRAME..FRAME + 1).is_err());
        assert!(artifact.range("t", 2 * FRAME..3 * FRAME).unwrap() == bytes[2 * FRAME as usize..]);
    }

    #[test]
    fn an_empty_file_has_no_frame() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("e"), "").unwrap();
        let tar = dir.path().join("a.tar");
        crate::pack(&tar, "w", vec![("e".into(), Content::Packed(dir.path().join("e")))]).unwrap();
        let artifact = Artifact::open(&format!("file://{}", tar.display()), &dir.path().join("cache")).unwrap();
        assert!(artifact.bytes("e").unwrap().is_empty());
    }
}
