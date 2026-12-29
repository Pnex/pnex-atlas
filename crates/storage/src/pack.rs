//! Writes the Artifact: an uncompressed tar with the Manifest first (`docs/architecture/distribution.md` D15).

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::{Entry, FORMAT, Manifest, PACKED_FORMAT};

/// The size of a tar header, and the alignment of the entries.
pub(crate) const HEADER: u64 = 512;

/// The content of one entry.
pub enum Content {
    File(PathBuf),
    /// `pack` deletes this file after its copy, so the disk never has the Index two times.
    Moved(PathBuf),
    /// `Moved`, in small zstd frames (D142).
    Packed(PathBuf),
    Bytes(Vec<u8>),
}

pub(crate) fn hex(hash: impl AsRef<[u8]>) -> String {
    hash.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn header(name: &str, size: u64) -> io::Result<tar::Header> {
    let mut h = tar::Header::new_ustar();
    h.set_path(name)?;
    h.set_size(size);
    h.set_mode(0o644);
    h.set_cksum();
    Ok(h)
}

/// Writes the Artifact of the Week at `out`. The same input gives the same bytes.
pub fn pack(out: &Path, week: &str, mut entries: Vec<(String, Content)>) -> io::Result<Manifest> {
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    // The size and the hash of the entries in frames, before zstd.
    let mut packed = BTreeMap::new();
    for (name, c) in &mut entries {
        if let Content::Packed(path) = c {
            let (new, size, hash) = crate::packed::compress(path)?;
            std::fs::remove_file(&*path)?;
            packed.insert(name.clone(), (size, hash));
            *c = Content::Moved(new);
        }
    }
    let format = if packed.is_empty() { FORMAT } else { PACKED_FORMAT };
    let mut sizes = Vec::new();
    for (_, c) in &entries {
        sizes.push(match c {
            Content::File(p) | Content::Moved(p) | Content::Packed(p) => p.metadata()?.len(),
            Content::Bytes(b) => b.len() as u64,
        });
    }
    // The offsets depend on the size of the Manifest, and the Manifest contains the offsets. So its size comes from the
    // largest offset, and spaces fill the rest.
    let list = |start: Option<u64>| {
        let mut next = start.unwrap_or(0);
        let mut list = BTreeMap::new();
        for ((name, _), size) in entries.iter().zip(&sizes) {
            list.insert(
                name.clone(),
                Entry {
                    offset: if start.is_some() { next + HEADER } else { u64::MAX },
                    size: packed.get(name).map_or(*size, |p| p.0),
                    sha256: "0".repeat(64),
                    stored: packed.get(name).map(|_| *size),
                },
            );
            next += HEADER + size.next_multiple_of(HEADER);
        }
        Manifest { format, week: week.into(), sha256: "0".repeat(64), entries: list }
    };
    let size = (serde_json::to_vec(&list(None))?.len() as u64).next_multiple_of(HEADER);
    let mut manifest = list(Some(HEADER + size));
    if manifest.entries.len() != entries.len() {
        return Err(io::Error::other("two entries have the same name"));
    }

    let mut file = File::create(out)?;
    file.seek(SeekFrom::Start(HEADER + size))?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    let mut write = |file: &mut File, bytes: &[u8]| {
        hash.update(bytes);
        file.write_all(bytes)
    };
    for ((name, content), size) in entries.iter().zip(&sizes) {
        write(&mut file, header(name, *size)?.as_bytes())?;
        let mut source: Box<dyn Read> = match content {
            Content::File(p) | Content::Moved(p) | Content::Packed(p) => Box::new(File::open(p)?),
            Content::Bytes(b) => Box::new(b.as_slice()),
        };
        let (mut copied, mut entry) = (0, Sha256::new());
        loop {
            let n = source.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            copied += n as u64;
            entry.update(&buffer[..n]);
            write(&mut file, &buffer[..n])?;
        }
        if copied != *size {
            return Err(io::Error::other(format!("{name} changed during the copy")));
        }
        manifest.entries.get_mut(name).expect("entry of the list").sha256 = packed.get(name).map_or_else(|| hex(entry.finalize()), |p| p.1.clone());
        write(&mut file, &[0; HEADER as usize][..(size.next_multiple_of(HEADER) - size) as usize])?;
        if let Content::Moved(p) = content {
            std::fs::remove_file(p)?;
        }
    }
    // The end of a tar is two empty blocks.
    write(&mut file, &[0; 2 * HEADER as usize])?;
    manifest.sha256 = hex(hash.finalize());

    let mut json = serde_json::to_vec(&manifest)?;
    json.resize(size as usize, b' ');
    file.seek(SeekFrom::Start(0))?;
    file.write_all(header("manifest.json", size)?.as_bytes())?;
    file.write_all(&json)?;
    file.sync_all()?;
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_moved_file_is_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let path = |n: &str| dir.path().join(n);
        std::fs::write(path("index"), "abc").unwrap();
        std::fs::write(path("model"), "def").unwrap();
        let entries = || vec![("i".to_owned(), Content::Moved(path("index"))), ("m".to_owned(), Content::File(path("model")))];
        pack(&path("a.tar"), "2026-W53", entries()).unwrap();
        assert!(!path("index").exists() && path("model").exists());
        let tar = std::fs::read(path("a.tar")).unwrap();
        assert!(tar.windows(3).any(|w| w == b"abc") && tar.windows(3).any(|w| w == b"def"));
        assert!(pack(&path("b.tar"), "2026-W53", entries()).is_err());
    }
}
