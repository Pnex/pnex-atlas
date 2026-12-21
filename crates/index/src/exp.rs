//! Index size experiments (branch `exp/index-size`, journal `2026-12-10-index-size-belgium.md`).
//! `PNEX_ATLAS_INDEX_EXP` lists the active ones, comma-separated. Set the same value for the Build and for the reads.
//! - `e1`: edge n-gram fields without freqs and positions.
//! - `e2`: no edge n-gram fields.
//! - `e4`: `doc` out of tantivy, postcard records in zstd blocks (`docs.bin`). `e4r`: same, rkyv records, no compression.
//! The experiments `e3` (postcard, docstore zstd), `e5` (sort by `rank`) and `e6` (no fieldnorms on the raw fields)
//! are the default since D51.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::OnceLock;

use model::{AddressParts, ParentRef, Place};
use serde_json::Value;

pub fn on(name: &str) -> bool {
    static ON: OnceLock<Vec<String>> = OnceLock::new();
    ON.get_or_init(|| std::env::var("PNEX_ATLAS_INDEX_EXP").unwrap_or_default().split(',').map(|s| s.trim().to_owned()).collect())
        .iter()
        .any(|s| s == name)
}

/// The stored fields of a Place, in a form that postcard and rkyv can write.
#[derive(serde::Serialize, serde::Deserialize, rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub struct Bin {
    gid: String,
    name: BTreeMap<String, Vec<String>>,
    /// name, number, street, cross_street, unit, zip.
    address: Option<[Vec<String>; 6]>,
    center: [f64; 2],
    bbox: Option<[f64; 4]>,
    parent: BTreeMap<String, Vec<(String, String, Option<String>, Option<String>)>>,
    category: Vec<String>,
    addendum: BTreeMap<String, String>,
    popularity: u32,
    population: u32,
    license: String,
}

impl Bin {
    pub fn new(p: &Place) -> Bin {
        Bin {
            gid: p.gid.to_string(),
            name: p.name.clone(),
            address: p.address.as_ref().map(|a| {
                [a.name.clone(), a.number.clone(), a.street.clone(), a.cross_street.clone(), a.unit.clone(), a.zip.clone()]
            }),
            center: [p.center.x(), p.center.y()],
            bbox: p.bbox.map(|r| [r.min().x, r.min().y, r.max().x, r.max().y]),
            parent: p
                .parent
                .iter()
                .map(|(k, v)| (k.clone(), v.iter().map(|r| (r.id.clone(), r.name.clone(), r.abbr.clone(), r.source.clone())).collect()))
                .collect(),
            category: p.category.clone(),
            addendum: p.addendum.clone(),
            popularity: p.popularity,
            population: p.population,
            license: p.license.clone(),
        }
    }

    /// The JSON of `crate::stored`: the only JSON path, so all the experiments give the same Value.
    pub fn json(&self) -> Value {
        let address = self.address.clone().map(|[name, number, street, cross_street, unit, zip]| AddressParts {
            name,
            number,
            street,
            cross_street,
            unit,
            zip,
        });
        let parent: BTreeMap<&String, Vec<ParentRef>> = self
            .parent
            .iter()
            .map(|(k, v)| {
                (k, v.iter().map(|(id, name, abbr, source)| ParentRef { id: id.clone(), name: name.clone(), abbr: abbr.clone(), source: source.clone() }).collect())
            })
            .collect();
        serde_json::json!({
            "gid": self.gid,
            "name": self.name,
            "address": address,
            "center": self.center,
            "bbox": self.bbox,
            "parent": parent,
            "category": self.category,
            "addendum": self.addendum,
            "popularity": self.popularity,
            "population": self.population,
            "license": self.license,
        })
    }
}

/// The stored bytes of the `doc` field: postcard (D51).
pub fn encode(b: &Bin) -> Vec<u8> {
    postcard::to_allocvec(b).expect("postcard of a Place")
}

pub fn decode(bytes: &[u8]) -> Value {
    postcard::from_bytes::<Bin>(bytes).expect("postcard Place").json()
}

pub const DOCS: &str = "docs.bin";
const TMP: &str = "docs.bin.tmp";

/// Copies `docs.bin.tmp` into the Index directory as `docs.bin`, with the tantivy footer that `open_read` checks.
/// Call it after the last merge.
/// shortcut: tantivy manages the file, so a later IndexWriter can delete it in its garbage collection; give it its own directory if `e4` stays.
pub fn install(index: &tantivy::Index, dir: &Path) -> std::io::Result<()> {
    use tantivy::Directory as _;
    use tantivy::directory::TerminatingWrite as _;
    let mut w = index.directory().open_write(Path::new(DOCS)).map_err(std::io::Error::other)?;
    std::io::copy(&mut std::fs::File::open(dir.join(TMP))?, &mut w)?;
    w.terminate()?;
    std::fs::remove_file(dir.join(TMP))
}
const BLOCK: usize = 16 * 1024;
const REF_BITS: u32 = 24;

/// Writes `docs.bin` (`e4`, `e4r`). Each Place gets a reference that the Index keeps in the `doc_ref` fast field.
/// `e4`: zstd blocks of postcard records (u32 length first), block offsets at the end, then their count (u64).
/// Reference = block << 24 | record number in the block.
/// `e4r`: rkyv records, each at a 16-byte boundary. Reference = offset << 24 | length.
pub struct DocsWriter {
    out: std::io::BufWriter<std::fs::File>,
    pos: u64,
    raw: Vec<u8>,
    in_block: u64,
    offsets: Vec<u64>,
}

impl DocsWriter {
    pub fn create(dir: &Path) -> std::io::Result<DocsWriter> {
        let out = std::io::BufWriter::new(std::fs::File::create(dir.join(TMP))?);
        Ok(DocsWriter { out, pos: 0, raw: Vec::new(), in_block: 0, offsets: Vec::new() })
    }

    pub fn push(&mut self, b: &Bin) -> std::io::Result<u64> {
        if on("e4r") {
            let bytes = rkyv::to_bytes::<rkyv::rancor::Error>(b).expect("rkyv of a Place");
            let pad = (16 - self.pos % 16) % 16;
            self.out.write_all(&[0u8; 16][..pad as usize])?;
            let r = (self.pos + pad) << REF_BITS | bytes.len() as u64;
            self.out.write_all(&bytes)?;
            self.pos += pad + bytes.len() as u64;
            return Ok(r);
        }
        let bytes = postcard::to_allocvec(b).expect("postcard of a Place");
        self.raw.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        self.raw.extend_from_slice(&bytes);
        let r = (self.offsets.len() as u64) << REF_BITS | self.in_block;
        self.in_block += 1;
        if self.raw.len() >= BLOCK {
            self.flush_block()?;
        }
        Ok(r)
    }

    fn flush_block(&mut self) -> std::io::Result<()> {
        let z = zstd::bulk::compress(&self.raw, 3)?;
        self.offsets.push(self.pos);
        self.out.write_all(&z)?;
        self.pos += z.len() as u64;
        self.raw.clear();
        self.in_block = 0;
        Ok(())
    }

    pub fn finish(mut self) -> std::io::Result<()> {
        if !self.raw.is_empty() {
            self.flush_block()?;
        }
        if on("e4") {
            self.offsets.push(self.pos); // end of the last block
            for o in &self.offsets {
                self.out.write_all(&o.to_le_bytes())?;
            }
            self.out.write_all(&(self.offsets.len() as u64).to_le_bytes())?;
        }
        self.out.flush()
    }
}

/// The mmap of `docs.bin` and the `doc_ref` column, opened one time per segment. tantivy keeps only weak
/// references to its mmaps, and the open of a column reads its block headers: 0.5 ms on the Belgian `open`.
pub type Docs = (tantivy::directory::OwnedBytes, tantivy::columnar::Column<u64>);

pub fn docs(searcher: &tantivy::Searcher, segment_ord: u32) -> tantivy::Result<Docs> {
    use tantivy::Directory as _;
    static OPEN: OnceLock<std::sync::RwLock<std::collections::HashMap<tantivy::index::SegmentId, Docs>>> = OnceLock::new();
    let open = OPEN.get_or_init(Default::default);
    let segment = searcher.segment_reader(segment_ord);
    if let Some(d) = open.read().unwrap().get(&segment.segment_id()) {
        return Ok(d.clone());
    }
    let d = (searcher.index().directory().open_read(Path::new(DOCS))?.read_bytes()?, segment.fast_fields().u64("doc_ref")?);
    open.write().unwrap().insert(segment.segment_id(), d.clone());
    Ok(d)
}

/// Reads the Place of `doc_ref` from `docs.bin`. `file` is the whole file (mmap).
pub fn read(file: &[u8], doc_ref: u64) -> Value {
    let (hi, lo) = ((doc_ref >> REF_BITS) as usize, (doc_ref & ((1 << REF_BITS) - 1)) as usize);
    if on("e4r") {
        // Zero copy: the archived record is read in place, then only the output JSON is built.
        let a = rkyv::access::<ArchivedBin, rkyv::rancor::Error>(&file[hi..hi + lo]).expect("rkyv Place");
        return rkyv::deserialize::<Bin, rkyv::rancor::Error>(a).expect("rkyv Place").json();
    }
    let u64_at = |i: usize| u64::from_le_bytes(file[i..i + 8].try_into().unwrap()) as usize;
    let n = u64_at(file.len() - 8);
    let table = file.len() - 8 - n * 8;
    let (start, end) = (u64_at(table + hi * 8), u64_at(table + hi * 8 + 8));
    let raw = zstd::decode_all(&file[start..end]).expect("zstd block");
    let mut i = 0;
    for _ in 0..lo {
        i += 4 + u32::from_le_bytes(raw[i..i + 4].try_into().unwrap()) as usize;
    }
    let len = u32::from_le_bytes(raw[i..i + 4].try_into().unwrap()) as usize;
    postcard::from_bytes::<Bin>(&raw[i + 4..i + 4 + len]).expect("postcard Place").json()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_forms_give_the_same_json() {
        let mut p = Place::from_pelias_json(
            r#"{"_id":"openstreetmap:venue:1","_source":{"source":"openstreetmap","layer":"venue","source_id":"1","name":{"default":"Grand Café","fr":"Le Grand Café"},"center_point":{"lon":4.35,"lat":50.85},"parent":{"country":["Belgium"],"country_id":["85632997"],"country_a":["BEL"]}}}"#,
        )
        .unwrap();
        p.address = Some(AddressParts { street: vec!["Sint-Pieterstraat".into()], number: vec!["12a".into()], ..Default::default() });
        let b = Bin::new(&p);
        let json = b.json();
        assert_eq!(postcard::from_bytes::<Bin>(&postcard::to_allocvec(&b).unwrap()).unwrap().json(), json);
        let bytes = rkyv::to_bytes::<rkyv::rancor::Error>(&b).unwrap();
        let a = rkyv::access::<ArchivedBin, rkyv::rancor::Error>(&bytes).unwrap();
        assert_eq!(rkyv::deserialize::<Bin, rkyv::rancor::Error>(a).unwrap().json(), json);
        assert_eq!(json["address"], serde_json::json!({"street": ["Sint-Pieterstraat"], "number": ["12a"]}));
    }
}
