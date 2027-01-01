//! `geo publish`: the Artifact, its torrent and the Places table to the Bucket (`docs/architecture/distribution.md`).

use std::fs::{self, File};
use std::os::unix::fs::FileExt;
use std::path::Path;

use rayon::prelude::*;
use sha1::{Digest, Sha1};
use storage::Bucket;

use crate::Error;

/// Enough for the start of the Manifest, with the sha256 of the Artifact.
const HEAD: u64 = 1 << 16;

/// Puts the Week in the Bucket. `public` is the URL where a person reads the Bucket: the Web seed. `latest` changes last.
pub fn publish(out: &Path, week: &str, region: &str, bucket: &str, public: &str) -> Result<(), Error> {
    let name = format!("geo-{week}-{region}");
    let (artifact, key) = (out.join(format!("{name}.tar")), format!("artifacts/{name}.tar"));
    let file = File::open(&artifact).map_err(|e| format!("{}: {e}. Execute `geo index` first", artifact.display()))?;
    let size = file.metadata()?.len();
    let mut head = vec![0; HEAD.min(size) as usize];
    file.read_exact_at(&mut head, 0)?;
    let sha256 = sha256(&head).ok_or("the Artifact has no sha256 in its Manifest")?;

    let store = Bucket::open(bucket)?;
    let public = public.trim_end_matches('/');
    let latest = format!("latest-{region}.json");
    let last = store.head(&latest, HEAD)?.and_then(|(_, text)| serde_json::from_slice::<serde_json::Value>(&text).ok());
    if let Some(last) = last.as_ref().and_then(|l| l["week"].as_str()).filter(|l| *l > week) {
        return Err(format!("{last} is in the Bucket and newer than {week}: {latest} must not go back").into());
    }
    // D16: a key never changes. The same Artifact can be there after a stopped `geo publish`.
    let there = match store.head(&key, HEAD)? {
        Some(object) if object == (size, head) => true,
        Some(_) => return Err(format!("{key} is in the Bucket with other bytes, and a key never changes (D16)").into()),
        None => false,
    };
    for f in fs::read_dir(out.join("places"))? {
        let f = f?;
        let file = f.file_name().into_string().map_err(|_| "a file of the Places table has a name that is not UTF-8")?;
        store.upload(&format!("places/{week}-{region}/{file}"), &f.path())?;
    }
    if !there {
        store.upload(&key, &artifact)?;
    }
    let (torrent, hash) = torrent(&file, size, &format!("{name}.tar"), &format!("{public}/{key}"))?;
    let torrent_key = format!("artifacts/{name}.torrent");
    store.put(&torrent_key, torrent)?;

    // The names have only letters, digits, `.` and `-`. The clients that know `xs` need no other peer for the metadata.
    let magnet = format!(
        "magnet:?xt=urn:btih:{hash}&dn={name}.tar&xl={size}&ws={0}&xs={1}",
        escape(&format!("{public}/{key}")),
        escape(&format!("{public}/{torrent_key}"))
    );
    store.put(
        &latest,
        format!("{{\"week\":\"{week}\",\"artifact\":\"{key}\",\"sha256\":\"{sha256}\",\"torrent\":\"{torrent_key}\",\"magnet\":\"{magnet}\"}}\n").into_bytes(),
    )?;
    eprintln!("{key}: {size} bytes{}\n{magnet}", if there { ", already in the Bucket" } else { "" });
    Ok(())
}

/// The `sha256` of the Manifest, which is the first entry of the tar. It comes before the entries, so a part is enough.
fn sha256(head: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(head);
    let (_, rest) = text.split_once("\"sha256\":\"")?;
    rest.get(..64).filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit())).map(str::to_owned)
}

fn escape(url: &str) -> String {
    url.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// A v1 torrent of one file with a Web seed (BEP 3, BEP 19), and its info hash.
fn torrent(file: &File, size: u64, name: &str, web_seed: &str) -> std::io::Result<(Vec<u8>, String)> {
    // About 2,000 pieces, from 1 MiB to 16 MiB: some clients refuse a larger piece.
    let piece = (size / 2_000).next_power_of_two().clamp(1 << 20, 16 << 20);
    let hashes = (0..size.div_ceil(piece)).into_par_iter().map(|i| {
        let mut bytes = vec![0; piece.min(size - i * piece) as usize];
        file.read_exact_at(&mut bytes, i * piece)?;
        Ok(Sha1::digest(&bytes).to_vec())
    });
    let pieces = hashes.collect::<std::io::Result<Vec<_>>>()?.concat();
    // Bencode: the keys of a dictionary are in alphabetical order.
    let mut info = format!("d6:lengthi{size}e4:name{}:{name}12:piece lengthi{piece}e6:pieces{}:", name.len(), pieces.len()).into_bytes();
    info.extend(pieces);
    info.push(b'e');
    let hash = Sha1::digest(&info).iter().map(|b| format!("{b:02x}")).collect();
    let mut torrent = b"d4:info".to_vec();
    torrent.extend(info);
    torrent.extend(format!("8:url-list{}:{web_seed}e", web_seed.len()).into_bytes());
    Ok((torrent, hash))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_week_in_the_bucket() {
        let dir = tempfile::tempdir().unwrap();
        let (out, bucket) = (dir.path().join("out"), dir.path().join("bucket"));
        fs::create_dir_all(out.join("places")).unwrap();
        fs::create_dir(&bucket).unwrap();
        fs::write(out.join("places/open.parquet"), "places").unwrap();
        let tar = out.join("geo-2026-W53-be.tar");
        let pack = |content: &[u8]| storage::pack(&tar, "2026-W53", vec![("a".into(), storage::Content::Bytes(content.to_vec()))]).unwrap();
        let manifest = pack(&[7; 3 << 20]);
        let url = format!("file://{}", bucket.display());
        let publish = || publish(&out, "2026-W53", "be", &url, "https://geo.example.com/");
        // The second time, the Artifact is already there.
        publish().unwrap();
        publish().unwrap();

        assert_eq!(fs::read(bucket.join("artifacts/geo-2026-W53-be.tar")).unwrap(), fs::read(&tar).unwrap());
        assert_eq!(fs::read(bucket.join("places/2026-W53-be/open.parquet")).unwrap(), b"places");
        let latest = fs::read_to_string(bucket.join("latest-be.json")).unwrap();
        assert!(latest.contains(&manifest.sha256) && latest.contains("ws=https%3A%2F%2Fgeo.example.com%2Fartifacts%2Fgeo-2026-W53-be.tar"), "{latest}");
        let torrent = fs::read(bucket.join("artifacts/geo-2026-W53-be.torrent")).unwrap();
        assert!(torrent.starts_with(b"d4:infod6:lengthi") && torrent.ends_with(b"8:url-list53:https://geo.example.com/artifacts/geo-2026-W53-be.tare"));

        // A newer Week is there: an old one cannot take its place.
        fs::write(bucket.join("latest-be.json"), latest.replace("\"week\":\"2026-W53\"", "\"week\":\"2027-W01\"")).unwrap();
        assert!(publish().unwrap_err().to_string().contains("must not go back"));
        fs::write(bucket.join("latest-be.json"), &latest).unwrap();

        // Another Artifact with the same key: nothing changes.
        pack(b"other");
        assert!(publish().unwrap_err().to_string().contains("never changes"));
        assert_eq!(fs::read_to_string(bucket.join("latest-be.json")).unwrap(), latest);
    }
}
