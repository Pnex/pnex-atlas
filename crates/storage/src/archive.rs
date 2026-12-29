//! The download of a `.tar.gz` that a third party publishes, for example the libpostal model.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path};
use std::sync::Arc;

use sha2::{Digest, Sha256};

use crate::{BLOCK, READ, RUNTIME, Source, dirty, pace, pack, parallel, wait, with};

pub struct Archive {
    /// `https://` or `file://`.
    pub url: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

/// Puts the files of the archives in `dir`, if it is not there. `dir` appears only when it is complete.
pub fn unpack(archives: &[Archive], dir: &Path) -> io::Result<()> {
    if dir.exists() {
        return Ok(());
    }
    // Two processes can start at the same time.
    let part = with(dir, &format!(".{}.part", std::process::id()));
    _ = fs::remove_dir_all(&part);
    fs::create_dir_all(&part)?;
    let copy = || {
        for a in archives {
            eprintln!("download of {}, {} MB", a.url, a.size / 1_000_000);
            let file = part.join("archive");
            let (out, mut at, mut hash) = (Arc::new(File::create(&file)?), 0, Sha256::new());
            // One request for the full file is longer than the limit of a request.
            let source = Source::open(a.url)?;
            let starts: Vec<u64> = (0..a.size).step_by(READ * BLOCK).collect();
            for starts in starts.chunks(parallel()) {
                let reads: Vec<_> = starts
                    .iter()
                    .map(|at| {
                        let (source, range) = (source.clone(), *at..(at + (READ * BLOCK) as u64).min(a.size));
                        RUNTIME.spawn(async move { source.read(range).await })
                    })
                    .collect();
                for read in reads {
                    let bytes = wait(async move { read.await.map_err(io::Error::other)? })?;
                    hash.update(&bytes);
                    pace(bytes.len() as u64);
                    dirty::write(&out, &bytes, at)?;
                    at += bytes.len() as u64;
                }
            }
            if pack::hex(hash.finalize()) != a.sha256 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{} does not have the correct sha256", a.url)));
            }
            extract(tar::Archive::new(flate2::read::GzDecoder::new(File::open(&file)?)), &part)?;
            fs::remove_file(&file)?;
        }
        fs::rename(&part, dir).or_else(|e| if dir.exists() { Ok(()) } else { Err(e) })
    };
    let result = copy();
    _ = fs::remove_dir_all(&part);
    result
}

/// `tar::Archive::unpack`, with the writes of `dirty`.
fn extract(mut archive: tar::Archive<impl Read>, dir: &Path) -> io::Result<()> {
    let mut bytes = Vec::new();
    for entry in archive.entries()? {
        let mut entry = entry?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let name = entry.path()?.into_owned();
        if !name.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir)) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{}: a file out of the folder", name.display())));
        }
        let path = dir.join(name);
        fs::create_dir_all(path.parent().expect("parent of a file"))?;
        let (file, mut at) = (Arc::new(File::create(path)?), 0);
        loop {
            // The size of the other copies: each one waits for its turn in `pace`. With parts of 32 KB, the model needed hours.
            bytes.clear();
            let n = entry.by_ref().take((READ * BLOCK) as u64).read_to_end(&mut bytes)?;
            if n == 0 {
                break;
            }
            pace(n as u64);
            dirty::write(&file, &bytes, at)?;
            at += n as u64;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_archive_is_complete_or_absent() {
        let dir = tempfile::tempdir().unwrap();
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
        let mut header = tar::Header::new_gnu();
        header.set_size(5);
        header.set_mode(0o644);
        tar.append_data(&mut header, "model/a.dat", &b"model"[..]).unwrap();
        let bytes = tar.into_inner().unwrap().finish().unwrap();
        let file = dir.path().join("a.tar.gz");
        fs::write(&file, &bytes).unwrap();
        let url: &'static str = format!("file://{}", file.display()).leak();
        let sha256: &'static str = pack::hex(Sha256::digest(&bytes)).leak();
        let archive = |sha256| [Archive { url, size: bytes.len() as u64, sha256 }];

        let out = dir.path().join("model-v1.0.0");
        assert_eq!(unpack(&archive("00"), &out).unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        unpack(&archive(sha256), &out).unwrap();
        assert_eq!(fs::read(out.join("model/a.dat")).unwrap(), b"model");
        // The second time, it reads nothing.
        fs::remove_file(&file).unwrap();
        unpack(&archive(sha256), &out).unwrap();
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
