//! The shard file: one read-only file per country, memory-mapped, never loaded.
//!
//! A shard is a header, a table of sections and the sections themselves, each starting on an 8-byte boundary so
//! the arrays of numbers in it can be read in place. Nothing is parsed when a shard opens: the operating system
//! pages in what a search touches and drops it again under memory pressure. docs/format.md describes every
//! section.
use memmap2::Mmap;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

pub const MAGIC: &[u8; 8] = b"TACHYON\x04";
/// The format before: every entry one varint record (`EntData`). Still read.
pub const MAGIC_V3: &[u8; 8] = b"TACHYON\x03";
/// Legacy v3 shard magic accepted on read.
pub const MAGIC_LEGACY: &[u8; 8] = b"ORTOLAN\x03";
pub const NONE: u32 = u32::MAX;
/// Strings and words are front-coded in blocks of this many.
pub const FC_BLOCK: usize = 16;
/// Entry records are addressed in blocks of this many.
pub const ENT_BLOCK: usize = 8;
/// Hot rows and cold records (v4) are addressed in blocks of this many.
pub const HOT_BLOCK: usize = 16;
/// Street lines (v4) are addressed in blocks of this many streets.
pub const GEOM_BLOCK: usize = 16;
/// The layout of a v4 shard this build writes and reads (`Meta::rev`). 1: house OSM ids are found through the
/// cold record (no `NumOsmOff`), house number offsets count from a base at the head of the cold block, and
/// `GeomOff` has one entry a block of `GEOM_BLOCK` streets. 2: as 1, with every field of a hot row and every
/// word number bit-packed at the bits this shard's largest value needs (`Hot` holds bits, not bytes), and the
/// word masks folded onto 32 bits (`Masks::Folded`).
pub const V4_REV: u8 = 2;
/// The oldest layout of a v4 shard still read.
pub const V4_REV_MIN: u8 = 1;
/// No offset: an entry without house OSM ids (`Ent::num_osm_off`).
pub const NONE_OFF: u64 = u64::MAX;
/// Coordinates are kept in units of 1e-5 degrees (about a metre).
pub const UNIT: f64 = 1e5;
/// The grid's cells are this many units wide: 0.01 degrees, about a kilometre.
pub const CELL: i32 = 1000;
/// How many of its most important entries a very common beginning of a word keeps ready.
pub const PFX_TOP: usize = 64;
pub const PFX_KEY: usize = 16;
/// A beginning shared by more words than this keeps its most important entries ready.
pub const PFX_MIN_WORDS: usize = 1500;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum Sec {
    Meta = 1,
    StrBlocks,
    StrData,
    DictBlocks,
    DictData,
    DictMask,
    DictLen,
    PostOff,
    PostData,
    EntBlocks,
    EntData,
    AdmOff,
    AdmData,
    ClsOff,
    ClsData,
    NumData,
    GridKeys,
    GridOff,
    GridData,
    Phon,
    PfxKeys,
    PfxIds,
    Cover,
    DictPairs,
    AdmWords,
    AdmMemOff,
    AdmMem,
    GeomOff,
    GeomData,
    LangNames,
    WordBloom,
    AdmLangNames,
    NumOsmOff,
    NumOsmData,
    EntHot,
    EntHotOff,
    EntCold,
    EntColdOff,
}
const N_SEC: usize = 39;

/// How wide a hot row's (v4) fields are where that depends on the shard; all 0 in a v3 shard. Layout revision 1:
/// `class`, `adm`, `x`, `y` and `word` in bytes, the rest unused. Revision 2: every field in bits.
#[derive(Serialize, Deserialize, Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hot {
    pub class: u8,
    pub adm: u8,
    pub x: u8,
    pub y: u8,
    pub word: u8,
    /// the word counts `nw`, `nn`, `nx`, `nc` (revision 2)
    #[serde(default, skip_serializing_if = "is_zero4")]
    pub counts: [u8; 4],
    /// where the entry's words begin behind its block's rows, and its cold record in the block's, in bytes
    /// (revision 2; a `u16` each in revision 1)
    #[serde(default, skip_serializing_if = "is_zero")]
    pub word_at: u8,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cold_at: u8,
}
fn is_zero(v: &u8) -> bool {
    *v == 0
}
fn is_zero4(v: &[u8; 4]) -> bool {
    *v == [0; 4]
}
impl Hot {
    /// The fixed part of a row: flags, importance, rank, the four word counts (revision 1).
    pub const FIXED: usize = 7;
    /// After the fields: where the entry's words begin behind its block's rows, and its cold record in the
    /// block's (a `u16` each, in bytes; revision 1).
    pub const TAIL: usize = 4;
    /// A row's length in bytes (revision 1).
    pub fn row(&self) -> usize {
        Hot::FIXED + self.class as usize + self.adm as usize + self.x as usize + self.y as usize + Hot::TAIL
    }
    /// The fewest bytes that hold `max`.
    pub fn width(max: u64) -> u8 {
        assert!(max <= u32::MAX as u64, "a hot field over 32 bits");
        (1 + (max >= 1 << 8) as u8) + (max >= 1 << 16) as u8 + (max >= 1 << 24) as u8
    }
    /// The fewest bits that hold `max` (0 for 0).
    pub fn bits(max: u64) -> u8 {
        assert!(max <= u32::MAX as u64, "a hot field over 32 bits");
        (64 - max.leading_zeros()) as u8
    }
}

/// The fields of a hot row, in the order they are stored.
pub mod hf {
    pub const FLAGS: usize = 0;
    pub const IMP: usize = 1;
    pub const RANK: usize = 2;
    pub const NW: usize = 3;
    pub const NN: usize = 4;
    pub const NX: usize = 5;
    pub const NC: usize = 6;
    pub const CLASS: usize = 7;
    pub const ADM: usize = 8;
    pub const X: usize = 9;
    pub const Y: usize = 10;
    pub const WORD_AT: usize = 11;
    pub const COLD_AT: usize = 12;
    pub const N: usize = 13;
}

/// A v4 shard's hot rows as bit positions, for either layout revision: a revision-1 row is the case of every
/// field a whole number of bytes. Little-endian bit order: field `k` of row `i` of a block starting at byte `b`
/// is the `width[k]` bits from bit `8 * b + i * row + at[k]`.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Layout {
    pub width: [u8; hf::N],
    pub at: [u16; hf::N],
    mask: [u32; hf::N],
    /// a row's length in bits
    pub row: usize,
    /// the bits of a word number
    pub word: u32,
    word_mask: u32,
}
impl Layout {
    pub fn new(width: [u8; hf::N], word: u8) -> Layout {
        let mut l = Layout { width, word: word as u32, word_mask: mask(word), ..Default::default() };
        // (a row is at most 3 * 8 + 4 * 8 + 6 * 32 bits)
        let mut at = 0;
        for (k, &w) in width.iter().enumerate() {
            l.at[k] = at;
            l.mask[k] = mask(w);
            at += w as u16;
        }
        l.row = at as usize;
        l
    }
    /// The layout `meta.hot` describes in layout revision `rev`.
    pub fn of(h: &Hot, rev: u8) -> Result<Layout, String> {
        match rev {
            1 => {
                if [h.class, h.adm, h.x, h.y, h.word].iter().any(|w| !(1..=4).contains(w)) {
                    return Err(format!("hot row field widths out of range ({h:?})"));
                }
                let b = |w: u8| 8 * w;
                Ok(Layout::new([8, 8, 8, 8, 8, 8, 8, b(h.class), b(h.adm), b(h.x), b(h.y), 16, 16], b(h.word)))
            }
            2 => {
                let w = [8, 8, 8, h.counts[0], h.counts[1], h.counts[2], h.counts[3], h.class, h.adm, h.x, h.y, h.word_at, h.cold_at];
                if h.counts.iter().any(|&c| c > 8) || w.iter().any(|&b| b > 32) || !(1..=32).contains(&h.word) {
                    return Err(format!("hot row field widths out of range ({h:?})"));
                }
                Ok(Layout::new(w, h.word))
            }
            _ => Err(format!("layout revision {rev}")),
        }
    }
    /// Bytes the rows of a block of `rows` entries take (its words begin behind them).
    #[inline(always)]
    pub fn rows_len(&self, rows: usize) -> usize {
        (rows * self.row).div_ceil(8)
    }
    /// Bytes `n` word numbers take.
    #[inline(always)]
    pub fn words_len(&self, n: usize) -> usize {
        (n * self.word as usize).div_ceil(8)
    }
}
#[inline(always)]
fn mask(bits: u8) -> u32 {
    if bits == 0 {
        0
    } else {
        u32::MAX >> (32 - bits as u32)
    }
}
/// The 64 bits from bit `bit` of `b` on, of which the low 57 are whole (eight bytes must be readable).
#[inline(always)]
fn load(b: &[u8], bit: usize) -> u64 {
    let at = bit >> 3;
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap()) >> (bit & 7)
}

/// The words' letter masks (`Shard::masks`).
#[derive(Clone, Copy)]
pub enum Masks<'a> {
    Wide(&'a [u64]),
    Folded(&'a [u32]),
}

/// Writes numbers at a given number of bits each, little-endian bit order (the hot rows and word numbers of a
/// v4 shard).
#[derive(Default)]
pub struct BitWriter {
    pub out: Vec<u8>,
    acc: u64,
    n: u32,
}
impl BitWriter {
    #[inline]
    pub fn push(&mut self, v: u32, bits: u8) {
        assert!(v as u64 <= mask(bits) as u64, "{v} does not fit in {bits} bits");
        self.acc |= (v as u64) << self.n;
        self.n += bits as u32;
        while self.n >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }
    /// Fills the last byte with zeros.
    pub fn align(&mut self) {
        if self.n > 0 {
            self.out.push(self.acc as u8);
            (self.acc, self.n) = (0, 0);
        }
    }
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct Meta {
    /// ISO country code in lower case, or "world" for the shard of places known everywhere
    pub cc: String,
    pub langs: u64,
    pub built: String,
    pub data_date: String,
    pub sources: Vec<String>,
    pub entries: u64,
    pub words: u64,
    pub strings: u64,
    pub house_numbers: u64,
    /// west, south, east, north in degrees
    pub bbox: [f64; 4],
    /// the point coordinates are counted from, in units
    pub origin: [i32; 2],
    /// country code -> its name, and its names by language
    pub countries: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
    /// the field widths of the hot rows (v4)
    #[serde(default)]
    pub hot: Hot,
    /// the layout revision of a v4 shard (`V4_REV`); 0 in a v3 shard and in the first v4 shards
    #[serde(default)]
    pub rev: u8,
    /// optional custom `(abbr, canonical)` street-type synonyms loaded via `--street-synonyms` at build time
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub synonyms: Vec<(String, String)>,
    /// optional extra `--name-langs` language codes stored in `Sec::LangNames` at codes `4..=14` (beyond built-in de=1, fr=2, it=3)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub name_langs: Vec<String>,
}

/* ------------------------------------------------------------------------------------------------ varints */

pub fn put(mut v: u64, out: &mut Vec<u8>) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}
pub fn put_signed(v: i64, out: &mut Vec<u8>) {
    put(((v << 1) ^ (v >> 63)) as u64, out)
}
#[cold]
#[inline(never)]
fn get_slow(b: &[u8], pos: &mut usize) -> u64 {
    let mut v = 0u64;
    let mut shift = 0u32;
    while *pos < b.len() {
        let x = b[*pos];
        *pos += 1;
        if shift < 64 {
            v |= ((x & 0x7f) as u64) << shift;
        }
        if x < 0x80 {
            return v;
        }
        shift += 7;
    }
    v
}
#[inline(always)]
pub fn get(b: &[u8], pos: &mut usize) -> u64 {
    let p = *pos;
    if p < b.len() {
        let x = b[p];
        if x < 0x80 {
            *pos = p + 1;
            return x as u64;
        }
        if p + 1 < b.len() {
            let y = b[p + 1];
            if y < 0x80 {
                *pos = p + 2;
                return ((x & 0x7f) as u64) | ((y as u64) << 7);
            }
        }
        // three to eight bytes: load eight at once, end at the first clear high bit, pack the 7-bit groups
        if let Some(w) = b.get(p..p + 8) {
            let w = u64::from_le_bytes(w.try_into().unwrap());
            let stop = !w & 0x8080_8080_8080_8080;
            if stop != 0 {
                let n = (stop.trailing_zeros() >> 3) + 1;
                let w = w & (u64::MAX >> (64 - 8 * n)) & 0x7f7f_7f7f_7f7f_7f7f;
                let w = (w & 0x007f_007f_007f_007f) | ((w & 0x7f00_7f00_7f00_7f00) >> 1);
                let w = (w & 0x0000_3fff_0000_3fff) | ((w & 0x3fff_0000_3fff_0000) >> 2);
                *pos = p + n as usize;
                return (w & 0x0000_0000_0fff_ffff) | ((w & 0x0fff_ffff_0000_0000) >> 4);
            }
        }
    }
    get_slow(b, pos)
}
#[inline]
pub fn get_signed(b: &[u8], pos: &mut usize) -> i64 {
    let v = get(b, pos);
    ((v >> 1) as i64) ^ -((v & 1) as i64)
}

/// Packs `(osm_type, osm_id)` into a `u64` (`0` when absent or out of range).
#[inline]
pub fn pack_osm(osm_type: u8, osm_id: u64) -> u64 {
    if osm_id == 0 || osm_id >= (1u64 << 60) {
        return 0;
    }
    let t: u64 = match osm_type {
        b'N' => 1,
        b'W' => 2,
        b'R' => 3,
        _ => return 0,
    };
    (t << 62) | osm_id
}

/// Unpacks `(osm_type, osm_id)` stored by `pack_osm` (ignoring any builder flag bits in bits 60..62).
#[inline]
pub fn unpack_osm(packed: u64) -> Option<(u8, u64)> {
    let t = match packed >> 62 {
        1 => b'N',
        2 => b'W',
        3 => b'R',
        _ => return None,
    };
    let id = packed & ((1u64 << 60) - 1);
    (id > 0).then_some((t, id))
}

/* ------------------------------------------------------------------------------------------------ writing */

pub struct Writer {
    w: BufWriter<File>,
    pos: u64,
    table: Vec<(u32, u64, u64)>,
    open: Option<(u32, u64)>,
    magic: &'static [u8; 8],
}
const HEADER: u64 = 16 + (N_SEC as u64) * 24;

/// Where sections go: the file, or memory (`Sections`).
#[allow(clippy::len_without_is_empty)]
pub trait SecWrite {
    fn begin(&mut self, s: Sec) -> io::Result<()>;
    fn write(&mut self, b: &[u8]) -> io::Result<()>;
    /// How many bytes the open section has so far.
    fn len(&self) -> u64;
    fn end(&mut self);
    fn section(&mut self, s: Sec, b: &[u8]) -> io::Result<()> {
        self.begin(s)?;
        self.write(b)?;
        self.end();
        Ok(())
    }
    fn section_u32(&mut self, s: Sec, v: &[u32]) -> io::Result<()> {
        self.begin(s)?;
        for x in v {
            self.write(&x.to_le_bytes())?;
        }
        self.end();
        Ok(())
    }
    fn section_u64(&mut self, s: Sec, v: &[u64]) -> io::Result<()> {
        self.begin(s)?;
        for x in v {
            self.write(&x.to_le_bytes())?;
        }
        self.end();
        Ok(())
    }
}

impl SecWrite for Writer {
    fn begin(&mut self, s: Sec) -> io::Result<()> {
        assert!(self.open.is_none());
        let pad = (8 - self.pos % 8) % 8;
        self.w.write_all(&[0u8; 8][..pad as usize])?;
        self.pos += pad;
        self.open = Some((s as u32, self.pos));
        Ok(())
    }
    fn write(&mut self, b: &[u8]) -> io::Result<()> {
        self.pos += b.len() as u64;
        self.w.write_all(b)
    }
    fn len(&self) -> u64 {
        self.pos - self.open.expect("a section is open").1
    }
    fn end(&mut self) {
        let (id, start) = self.open.take().expect("a section is open");
        self.table.push((id, start, self.pos - start));
    }
}

/// Sections built in memory, written later with `Writer::append`.
#[derive(Default)]
pub struct Sections {
    done: Vec<(Sec, Vec<u8>)>,
    open: Option<(Sec, Vec<u8>)>,
}
impl SecWrite for Sections {
    fn begin(&mut self, s: Sec) -> io::Result<()> {
        assert!(self.open.is_none());
        self.open = Some((s, Vec::new()));
        Ok(())
    }
    fn write(&mut self, b: &[u8]) -> io::Result<()> {
        self.open.as_mut().expect("a section is open").1.extend_from_slice(b);
        Ok(())
    }
    fn len(&self) -> u64 {
        self.open.as_ref().expect("a section is open").1.len() as u64
    }
    fn end(&mut self) {
        let s = self.open.take().expect("a section is open");
        self.done.push(s);
    }
}

impl Writer {
    pub fn create(path: &Path) -> io::Result<Writer> {
        let mut w = BufWriter::with_capacity(1 << 20, File::create(path)?);
        w.write_all(&vec![0u8; HEADER as usize])?;
        Ok(Writer { w, pos: HEADER, table: Vec::new(), open: None, magic: MAGIC })
    }
    /// For a shard in the format before (`EntData`, `EntBlocks`).
    pub fn v3(mut self) -> Writer {
        self.magic = MAGIC_V3;
        self
    }
    /// Writes `s` as if its sections had been written here directly.
    pub fn append(&mut self, s: Sections) -> io::Result<()> {
        assert!(s.open.is_none(), "a section is still open");
        for (sec, b) in s.done {
            self.begin(sec)?;
            self.write(&b)?;
            self.end();
        }
        Ok(())
    }
    pub fn finish(mut self) -> io::Result<u64> {
        self.w.flush()?;
        let mut f = self.w.into_inner().map_err(|e| e.into_error())?;
        f.seek(SeekFrom::Start(0))?;
        let mut head = Vec::with_capacity(HEADER as usize);
        head.extend_from_slice(self.magic);
        head.extend_from_slice(&(self.table.len() as u64).to_le_bytes());
        for (id, off, len) in &self.table {
            head.extend_from_slice(&(*id as u64).to_le_bytes());
            head.extend_from_slice(&off.to_le_bytes());
            head.extend_from_slice(&len.to_le_bytes());
        }
        f.write_all(&head)?;
        f.sync_all()?;
        Ok(self.pos)
    }
}

/// Sorted strings, front-coded: the first of every block in full, the others as what they share with the one
/// before and what follows. Returns the offset of every block.
pub fn write_front_coded<S: AsRef<str>>(w: &mut impl SecWrite, sorted: &[S]) -> io::Result<Vec<u32>> {
    let mut blocks = Vec::with_capacity(sorted.len() / FC_BLOCK + 1);
    let mut buf = Vec::with_capacity(256);
    let mut prev: &[u8] = b"";
    for (i, s) in sorted.iter().enumerate() {
        let s = s.as_ref().as_bytes();
        buf.clear();
        if i % FC_BLOCK == 0 {
            let at = w.len();
            assert!(at <= u32::MAX as u64, "string section over 4 GB: split the shard");
            blocks.push(at as u32);
            put(s.len() as u64, &mut buf);
            buf.extend_from_slice(s);
        } else {
            let mut lcp = prev.iter().zip(s).take_while(|(a, b)| a == b).count();
            while lcp > 0 && lcp < s.len() && (s[lcp] & 0xC0) == 0x80 {
                lcp -= 1; // never cut inside a character
            }
            put(lcp as u64, &mut buf);
            put((s.len() - lcp) as u64, &mut buf);
            buf.extend_from_slice(&s[lcp..]);
        }
        w.write(&buf)?;
        prev = s;
    }
    Ok(blocks)
}

/* ------------------------------------------------------------------------------------------------ reading */

/// Stack-backed byte scratch for front-coded decoding: zero heap allocations for strings up to 256 bytes.
struct FcBuf {
    stack: [u8; 256],
    len: usize,
    heap: Vec<u8>,
    on_heap: bool,
}
impl FcBuf {
    #[inline]
    fn new() -> FcBuf {
        FcBuf { stack: [0; 256], len: 0, heap: Vec::new(), on_heap: false }
    }
    #[inline]
    fn clear(&mut self) {
        self.len = 0;
        self.heap.clear();
        self.on_heap = false;
    }
    #[inline]
    fn truncate(&mut self, n: usize) {
        if self.on_heap {
            self.heap.truncate(n.min(self.heap.len()));
        } else {
            self.len = n.min(self.len);
        }
    }
    #[inline]
    fn extend(&mut self, bytes: &[u8]) {
        if !self.on_heap && self.len + bytes.len() <= self.stack.len() {
            self.stack[self.len..self.len + bytes.len()].copy_from_slice(bytes);
            self.len += bytes.len();
            return;
        }
        if !self.on_heap {
            self.heap.clear();
            self.heap.extend_from_slice(&self.stack[..self.len]);
            self.on_heap = true;
        }
        self.heap.extend_from_slice(bytes);
    }
    #[inline]
    fn as_bytes(&self) -> &[u8] {
        if self.on_heap {
            &self.heap
        } else {
            &self.stack[..self.len]
        }
    }
}

/// Two independent 64-bit hashes for a shard's per-word Bloom filter (`tag = 0` for whole words, `1` for 3-char prefixes).
#[inline]
pub fn bloom_hashes(tag: u8, bytes: &[u8]) -> (u64, u64) {
    let mut h = 0xcbf2_9ce4_8422_2325u64 ^ (tag as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let mut h1 = h ^ (h >> 30);
    h1 = h1.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h1 ^= h1 >> 27;
    h1 = h1.wrapping_mul(0x94d0_49bb_1331_11eb);
    h1 ^= h1 >> 31;
    let mut h2 = h1.wrapping_add(0x9e37_79b9_7f4a_7c15);
    h2 = (h2 ^ (h2 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h2 = (h2 ^ (h2 >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    h2 ^= h2 >> 31;
    (h1, h2)
}

/// First three UTF-8 characters of `w`, or `None` if `w` has fewer than three characters.
#[inline]
pub fn prefix3(w: &str) -> Option<&str> {
    let mut it = w.char_indices();
    it.next()?;
    it.next()?;
    it.next()?;
    Some(match it.next() {
        Some((end, _)) => &w[..end],
        None => w,
    })
}

/// A front-coded set of sorted strings, read in place.
#[derive(Clone, Copy)]
pub struct Fc<'a> {
    blocks: &'a [u32],
    data: &'a [u8],
    pub len: u32,
    heads: Option<&'a Heads>,
}

/// The first string of one block in `HEADS`, in memory: a binary search reads only its last blocks from the disk.
#[derive(Default)]
struct Heads {
    ends: Vec<u32>,
    bytes: Vec<u8>,
}

const HEADS: usize = 64;

impl Heads {
    fn new(fc: &Fc) -> Heads {
        let mut heads = Heads::default();
        for b in (0..fc.blocks.len()).step_by(HEADS) {
            heads.bytes.extend_from_slice(fc.head_bytes(b));
            heads.ends.push(heads.bytes.len() as u32);
        }
        heads
    }
    fn get(&self, i: usize) -> &[u8] {
        &self.bytes[if i == 0 { 0 } else { self.ends[i - 1] as usize }..self.ends[i] as usize]
    }
}

impl<'a> Fc<'a> {
    /// The number of blocks whose first string is not after `s`.
    fn blocks_up_to(&self, s: &[u8]) -> usize {
        let (mut lo, mut hi) = (0usize, self.blocks.len());
        if let Some(heads) = self.heads {
            let (mut a, mut b) = (0, heads.ends.len());
            while a < b {
                let mid = (a + b) / 2;
                if heads.get(mid) <= s {
                    a = mid + 1;
                } else {
                    b = mid;
                }
            }
            (lo, hi) = (a.saturating_sub(1) * HEADS, hi.min(a * HEADS));
        }
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.head_bytes(mid) <= s {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }
    #[inline(always)]
    fn head_bytes(&self, b: usize) -> &'a [u8] {
        let Some(&off) = self.blocks.get(b) else { return b"" };
        let mut p = off as usize;
        let n = get(self.data, &mut p) as usize;
        self.data.get(p..p.saturating_add(n)).unwrap_or(b"")
    }
    /// The string with this number, written into `buf`.
    pub fn get<'b>(&self, id: u32, buf: &'b mut String) -> &'b str {
        buf.clear();
        let b = id as usize / FC_BLOCK;
        let Some(&off) = self.blocks.get(b) else { return "" };
        let mut p = off as usize;
        let n = get(self.data, &mut p) as usize;
        let Some(first) = self.data.get(p..p.saturating_add(n)) else { return "" };
        let mut tmp = FcBuf::new();
        tmp.extend(first);
        p += n;
        for _ in 0..id as usize % FC_BLOCK {
            let lcp = get(self.data, &mut p) as usize;
            let n = get(self.data, &mut p) as usize;
            let Some(rest) = self.data.get(p..p.saturating_add(n)) else { break };
            tmp.truncate(lcp);
            tmp.extend(rest);
            p += n;
        }
        if let Ok(s) = std::str::from_utf8(tmp.as_bytes()) {
            buf.push_str(s);
        }
        buf.as_str()
    }
    pub fn string(&self, id: u32) -> String {
        let mut s = String::new();
        self.get(id, &mut s);
        s
    }
    /// The number of the first string that is not below `s`.
    #[inline]
    pub fn lower_bound(&self, s: &str) -> u32 {
        self.lower_bound_bytes(s.as_bytes())
    }
    /// Exact lookup in one binary search and one stack-buffered block walk (zero heap allocation).
    pub fn find(&self, s: &str) -> Option<u32> {
        let target = s.as_bytes();
        let lo = self.blocks_up_to(target);
        if lo == 0 {
            return None;
        }
        let b = lo - 1;
        let start = (b * FC_BLOCK) as u32;
        let end = self.len.min(((b + 1) * FC_BLOCK) as u32);
        let &off = self.blocks.get(b)?;
        let mut p = off as usize;
        let n = get(self.data, &mut p) as usize;
        let first = self.data.get(p..p.saturating_add(n))?;
        match first.cmp(target) {
            std::cmp::Ordering::Equal => return Some(start),
            std::cmp::Ordering::Greater => return None,
            std::cmp::Ordering::Less => {}
        }
        let mut v = FcBuf::new();
        v.extend(first);
        p += n;
        for id in start + 1..end {
            let lcp = get(self.data, &mut p) as usize;
            let n = get(self.data, &mut p) as usize;
            let rest = self.data.get(p..p.saturating_add(n))?;
            v.truncate(lcp);
            v.extend(rest);
            p += n;
            match v.as_bytes().cmp(target) {
                std::cmp::Ordering::Equal => return Some(id),
                std::cmp::Ordering::Greater => return None,
                std::cmp::Ordering::Less => {}
            }
        }
        None
    }
    /// The numbers [lo, hi) of the strings that begin with `p`.
    pub fn prefix_range(&self, p: &str) -> (u32, u32) {
        let pb = p.as_bytes();
        let lo = self.lower_bound_bytes(pb);
        if pb.len() <= 64 {
            let mut end = [0u8; 64];
            let mut len = pb.len();
            end[..len].copy_from_slice(pb);
            // the smallest byte string above everything that begins with p
            while len > 0 {
                len -= 1;
                if end[len] < 0xFF {
                    end[len] += 1;
                    len += 1;
                    break;
                }
            }
            if len == 0 {
                return (lo, self.len);
            }
            let hi = self.lower_bound_bytes(&end[..len]);
            return (lo, hi.max(lo));
        }
        let mut end = pb.to_vec();
        while let Some(last) = end.pop() {
            if last < 0xFF {
                end.push(last + 1);
                break;
            }
        }
        if end.is_empty() {
            return (lo, self.len);
        }
        // (compared as bytes: the bumped end may not be valid text)
        let hi = self.lower_bound_bytes(&end);
        (lo, hi.max(lo))
    }
    fn lower_bound_bytes(&self, s: &[u8]) -> u32 {
        let lo = self.blocks_up_to(s);
        if lo == 0 {
            return 0;
        }
        let b = lo - 1;
        let start = (b * FC_BLOCK) as u32;
        let end = self.len.min(((b + 1) * FC_BLOCK) as u32);
        let Some(&off) = self.blocks.get(b) else { return end };
        let mut p = off as usize;
        let n = get(self.data, &mut p) as usize;
        let Some(first) = self.data.get(p..p.saturating_add(n)) else { return end };
        if first >= s {
            return start;
        }
        let mut v = FcBuf::new();
        v.extend(first);
        p += n;
        for id in start + 1..end {
            let lcp = get(self.data, &mut p) as usize;
            let n = get(self.data, &mut p) as usize;
            let Some(rest) = self.data.get(p..p.saturating_add(n)) else { return end };
            v.truncate(lcp);
            v.extend(rest);
            p += n;
            if v.as_bytes() >= s {
                return id;
            }
        }
        end
    }
    /// The strings with these numbers (in ascending order), each given to `each`: the strings of one block are
    /// decoded in one walk, not one walk each.
    pub fn walk(&self, ids: &[u32], buf: &mut String, mut each: impl FnMut(u32, &str)) {
        buf.clear();
        let mut v = FcBuf::new();
        // the string decoded last, and where the next begins
        let mut at: Option<(u32, usize)> = None;
        for &id in ids {
            let (mut cur, mut p) = match at {
                Some((c, p)) if c / FC_BLOCK as u32 == id / FC_BLOCK as u32 && c <= id => (c, p),
                _ => {
                    let b = id as usize / FC_BLOCK;
                    let Some(&off) = self.blocks.get(b) else { continue };
                    let mut p = off as usize;
                    let n = get(self.data, &mut p) as usize;
                    let Some(first) = self.data.get(p..p.saturating_add(n)) else { continue };
                    v.clear();
                    v.extend(first);
                    ((b * FC_BLOCK) as u32, p + n)
                }
            };
            while cur < id {
                let lcp = get(self.data, &mut p) as usize;
                let n = get(self.data, &mut p) as usize;
                let Some(rest) = self.data.get(p..p.saturating_add(n)) else { break };
                v.truncate(lcp);
                v.extend(rest);
                p += n;
                cur += 1;
            }
            at = Some((cur, p));
            if let Ok(s) = std::str::from_utf8(v.as_bytes()) {
                each(id, s);
            }
        }
    }
    /// Every string from `lo` up to `hi` in order, until `each` returns false.
    pub fn scan(&self, lo: u32, hi: u32, buf: &mut String, mut each: impl FnMut(u32, &str) -> bool) {
        let hi = hi.min(self.len);
        if lo >= hi {
            return;
        }
        buf.clear();
        let mut v = FcBuf::new();
        let mut id = (lo as usize / FC_BLOCK * FC_BLOCK) as u32;
        let Some(&off) = self.blocks.get(id as usize / FC_BLOCK) else { return };
        let mut p = off as usize;
        while id < hi {
            if (id as usize).is_multiple_of(FC_BLOCK) {
                let n = get(self.data, &mut p) as usize;
                let Some(first) = self.data.get(p..p.saturating_add(n)) else { return };
                v.clear();
                v.extend(first);
                p += n;
            } else {
                let lcp = get(self.data, &mut p) as usize;
                let n = get(self.data, &mut p) as usize;
                let Some(rest) = self.data.get(p..p.saturating_add(n)) else { return };
                v.truncate(lcp);
                v.extend(rest);
                p += n;
            }
            if id >= lo {
                if let Ok(s) = std::str::from_utf8(v.as_bytes()) {
                    if !each(id, s) {
                        return;
                    }
                }
            }
            id += 1;
        }
    }
}

/// One entry, decoded from its record.
#[derive(Clone, Copy, Default)]
pub struct Ent<'a> {
    /// 0 a place, 1 a street, 2 a named object
    pub kind: u8,
    /// the first extra word is the display name's words written together
    pub joined: bool,
    pub class: u32,
    pub name: u32,
    pub name_en: u32,
    pub adm: u32,
    pub postcode: u32,
    pub street: u32,
    pub hnr: u32,
    /// in units of 1e-5 degrees
    pub x: i32,
    pub y: i32,
    /// west, north, east, south
    pub ext: Option<[i32; 4]>,
    pub imp: u8,
    /// low four bits: what it is as an address (`atype`), bits 4..6: how large a place (`psize`)
    pub rank: u8,
    /// whether the entry carries a postcode (in v4: bit 7 of the stored rank byte)
    pub has_pc: bool,
    pub osm_type: u8,
    pub osm_id: u64,
    /// how many of the name words are the display name's
    pub nw: u8,
    pub nn: u8,
    pub nx: u8,
    /// words of the street a named object stands on
    pub nc: u8,
    toks: &'a [u8],
    /// bits a word number takes in `toks` (v4), 0 for varints (v3)
    tw: u8,
    flags: u8,
    /// whether the fields of the cold record are filled (always in v3)
    cold: bool,
    /// where its cold record begins in its block (v4)
    cold_rel: u32,
    /// byte offset of a street's extent inside `EntHot` (v4, 0 if none)
    ext_off: usize,
    id: u32,
    /// where its house numbers begin; with `nnum` only right once the cold record is read (`Shard::ent_cold`),
    /// before that `nnum` says only whether there are any
    pub num_off: u64,
    pub nnum: u32,
    /// where the OSM ids of its house numbers begin in `NumOsmData` (v4, once the cold record is read), or
    /// `NONE_OFF`: none are stored, or a v3 shard, which finds them by the entry's number (`Shard::num_osm`)
    pub num_osm_off: u64,
}
/// An extent of a v4 shard around the point (`x`, `y`): how far west, with a bit that says whether north, east
/// and south follow (a point's extent is one byte).
#[inline]
fn get_ext(b: &[u8], p: &mut usize, x: i32, y: i32) -> [i32; 4] {
    let v = get(b, p);
    let w = x - (v >> 1) as i32;
    let (mut n, mut ea, mut s) = (y, x, y);
    if v & 1 != 0 {
        n += get(b, p) as i32;
        ea += get(b, p) as i32;
        s -= get(b, p) as i32;
    }
    [w, n, ea, s]
}
/// `w` bytes at `at` as a number (little-endian, 1 to 4 bytes; four bytes must be readable).
#[cfg(test)]
#[inline(always)]
fn rd(b: &[u8], at: usize, w: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) & (u32::MAX >> (32 - 8 * w as u32))
}
/// What an entry is as part of an address (Photon's `type`).
pub const ATYPE: [&str; 9] = ["house", "street", "locality", "district", "city", "county", "state", "country", "other"];
pub fn atype(name: &str) -> u8 {
    ATYPE.iter().position(|a| *a == name).unwrap_or(8) as u8
}
/// How large a place is: 0 none, 1 city, 2 town, 3 village, 4 part of a town, 5 an administrative area, 6 other.
pub fn psize(key: &str, value: &str) -> u8 {
    match (key, value) {
        ("place", "city") => 1,
        ("place", "town") => 2,
        ("place", "village") => 3,
        ("place", "suburb" | "borough" | "quarter") => 4,
        ("boundary", "administrative") => 5,
        _ => 6,
    }
}
pub const F_EXT: u8 = 4;
pub const F_NUM: u8 = 8;
pub const F_OSM: u8 = 16;
pub const F_EN: u8 = 32;
pub const F_ADDR: u8 = 64;
pub const F_JOINED: u8 = 128;
/// High bit of the stored `rank` byte in v4: whether the cold record carries a postcode.
pub const R_POSTCODE: u8 = 0x80;

/// Word numbers of `bits` bits each (v4; `toks` holds eight readable bytes past the last one's first).
#[inline(always)]
fn copy_tokens(toks: &[u8], bits: u32, out: &mut [u32]) {
    let n = out.len();
    if n == 0 {
        return;
    }
    let m = mask(bits as u8);
    // (one bounds check for all of them)
    let toks = &toks[..(((n - 1) * bits as usize) >> 3) + 8];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = load(toks, i * bits as usize) as u32 & m;
    }
}

impl Ent<'_> {
    /// Whether the entry carries its own street or house number (`F_ADDR`).
    #[inline(always)]
    pub fn has_addr(&self) -> bool {
        self.flags & F_ADDR != 0
    }
    /// Whether the cold fields (`name`, `postcode`, `osm_id`, etc.) are already decoded.
    #[inline(always)]
    pub fn is_cold_loaded(&self) -> bool {
        self.cold
    }
    /// Its word numbers: names first, then extras, then the words of its street. Returns how many.
    #[inline]
    pub fn tokens(&self, out: &mut [u32; 96]) -> usize {
        let n = (self.nn as usize + self.nx as usize + self.nc as usize).min(96);
        if self.tw != 0 {
            copy_tokens(self.toks, self.tw as u32, &mut out[..n]);
            return n;
        }
        let mut p = 0;
        for slot in out.iter_mut().take(n) {
            *slot = get(self.toks, &mut p) as u32;
        }
        n
    }
    pub fn lon(&self) -> f64 {
        self.x as f64 / UNIT
    }
    pub fn lat(&self) -> f64 {
        self.y as f64 / UNIT
    }
}

/// The places an entry lies in, kept once for all entries that share them.
pub struct Adm<'a> {
    pub city: u32,
    pub district: u32,
    pub county: u32,
    pub state: u32,
    pub cc: u32,
    /// the neighbourhood or quarter
    pub locality: u32,
    near: &'a [u8],
    far: &'a [u8],
}
impl Adm<'_> {
    /// Word numbers of the city and the district.
    pub fn near(&self, mut each: impl FnMut(u32)) {
        let mut p = 0;
        while p < self.near.len() {
            each(get(self.near, &mut p) as u32)
        }
    }
    /// Word numbers of the county, the state and the country.
    pub fn far(&self, mut each: impl FnMut(u32)) {
        let mut p = 0;
        while p < self.far.len() {
            each(get(self.far, &mut p) as u32)
        }
    }
}

pub struct Class<'a> {
    pub key: u32,
    pub value: u32,
    words: &'a [u8],
}
impl Class<'_> {
    /// Word numbers of what people call this kind of object ("pharmacy", "Apotheke").
    pub fn words(&self, mut each: impl FnMut(u32)) {
        let mut p = 0;
        while p < self.words.len() {
            each(get(self.words, &mut p) as u32)
        }
    }
}

/// One house number of a street.
pub struct Num<'a> {
    /// the leading number ("12" of "12-16"), u32::MAX when it does not begin with one
    pub n: u32,
    /// what follows the leading number ("a", "-16"), or all of it
    pub rest: &'a str,
    pub x: i32,
    pub y: i32,
}
impl Num<'_> {
    pub fn text(&self) -> String {
        if self.n == u32::MAX {
            self.rest.to_string()
        } else {
            format!("{}{}", self.n, self.rest)
        }
    }
}

/// The largest read that each Linux disk does in one time.
const AHEAD: usize = 128 << 10;
/// The size of a read around one position: a cloud disk counts the reads, not their size.
const PART: usize = 32 << 10;

pub struct Shard {
    map: Mmap,
    sec: [(usize, usize); N_SEC],
    pub meta: Meta,
    pub n_ents: u32,
    pub n_words: u32,
    /// entries as hot rows and cold records (`TACHYON\x04`), not as one record each
    pub v4: bool,
    /// where a hot row's fields are (v4)
    hot: Layout,
    /// the file it was opened from: path, inode, size, modification time (seconds and nanoseconds)
    pub ident: (std::path::PathBuf, u64, u64, i64, i64),
    /// `category::tier` per class, filled on first use
    class_tiers: std::sync::OnceLock<Vec<i8>>,
    /// after `keep_filters`
    filters: std::sync::OnceLock<Filters>,
}

/// The small parts of a shard that stay in memory.
struct Filters {
    /// `Sec::WordBloom` and `Sec::Cover`
    bloom: Vec<u8>,
    cover: Vec<u8>,
    heads: Heads,
    /// the word of one entry of `Sec::AdmWords` in `ADM_STEP`
    adm: Vec<u32>,
}

/// The entries of `Sec::AdmWords` in 4 KB.
const ADM_STEP: usize = 512;

/// The sections every question touches: the dictionary and its masks, pairs and lengths, where postings and
/// entries begin, the place words, the grid's keys and the prefix keys (warm start, level 0).
pub const LEVEL0: [Sec; 20] = [
    Sec::EntHotOff,
    Sec::EntColdOff,
    Sec::Meta,
    Sec::DictBlocks,
    Sec::DictData,
    Sec::DictMask,
    Sec::DictLen,
    Sec::DictPairs,
    Sec::PostOff,
    Sec::EntBlocks,
    Sec::AdmOff,
    Sec::AdmWords,
    Sec::AdmMemOff,
    Sec::ClsOff,
    Sec::ClsData,
    Sec::GridKeys,
    Sec::GridOff,
    Sec::PfxKeys,
    Sec::Phon,
    Sec::WordBloom,
];
/// The rest: postings, entries, strings, house numbers, places, the grid, street lines, translated names, house OSM IDs (level 1).
pub const LEVEL1: [Sec; 18] = [
    Sec::PostData,
    Sec::EntData,
    Sec::EntHot,
    Sec::EntCold,
    Sec::StrBlocks,
    Sec::StrData,
    Sec::AdmData,
    Sec::AdmMem,
    Sec::NumData,
    Sec::GridData,
    Sec::PfxIds,
    Sec::Cover,
    Sec::GeomOff,
    Sec::GeomData,
    Sec::LangNames,
    Sec::AdmLangNames,
    Sec::NumOsmOff,
    Sec::NumOsmData,
];

fn cast<T>(b: &[u8]) -> &[T] {
    let (a, mid, _) = unsafe { b.align_to::<T>() };
    assert!(a.is_empty(), "section not aligned");
    mid
}

/// Stable on-disk identity of a shard file across Unix and Windows for zero-copy reload reuse.
pub fn file_ident(path: &Path, m: &std::fs::Metadata) -> (std::path::PathBuf, u64, u64, i64, i64) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (path.to_path_buf(), m.ino(), m.len(), m.mtime(), m.mtime_nsec())
    }
    #[cfg(not(unix))]
    {
        let (sec, nsec) = m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| (d.as_secs() as i64, d.subsec_nanos() as i64))
            .unwrap_or((0, 0));
        (path.to_path_buf(), 0, m.len(), sec, nsec)
    }
}

impl Shard {
    pub fn open(path: &Path) -> Result<Shard, String> {
        if cfg!(target_endian = "big") {
            return Err("shard files are little-endian".into());
        }
        let f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let ident = {
            let m = f.metadata().map_err(|e| format!("{}: {e}", path.display()))?;
            file_ident(path, &m)
        };
        let map = unsafe { Mmap::map(&f) }.map_err(|e| format!("{}: {e}", path.display()))?;
        // A search reads small parts at random positions. An error has no effect.
        #[cfg(unix)]
        let _ = map.advise(memmap2::Advice::Random);
        if map.len() < 16 || (&map[..8] != MAGIC && &map[..8] != MAGIC_V3 && &map[..8] != MAGIC_LEGACY) {
            return Err(format!("{}: not a shard of this version", path.display()));
        }
        let v4 = &map[..8] == MAGIC;
        let n = u64::from_le_bytes(map[8..16].try_into().unwrap()) as usize;
        if n > 256 || map.len() < 16 + n * 24 {
            return Err(format!("{}: truncated section table", path.display()));
        }
        let mut sec = [(0usize, 0usize); N_SEC];
        for i in 0..n {
            let at = 16 + i * 24;
            let f = |k: usize| u64::from_le_bytes(map[at + k * 8..at + k * 8 + 8].try_into().unwrap()) as usize;
            let (id, off, len) = (f(0), f(1), f(2));
            if !off.checked_add(len).is_some_and(|end| end <= map.len()) {
                return Err(format!("{}: a section lies outside the file", path.display()));
            }
            if id < N_SEC {
                sec[id] = (off, len);
            }
        }
        for s in [
            Sec::StrBlocks,
            Sec::DictBlocks,
            Sec::PostOff,
            Sec::AdmOff,
            Sec::ClsOff,
            Sec::GridKeys,
            Sec::GridOff,
            Sec::PfxIds,
            Sec::AdmMemOff,
        ] {
            let (off, len) = sec[s as usize];
            if off % 4 != 0 || len % 4 != 0 {
                return Err(format!("{}: section {:?} not aligned to 4 bytes", path.display(), s));
            }
        }
        for s in [
            Sec::DictMask,
            Sec::DictPairs,
            Sec::EntBlocks,
            Sec::Phon,
            Sec::AdmWords,
            Sec::GeomOff,
            Sec::LangNames,
            Sec::AdmLangNames,
            Sec::NumOsmOff,
            Sec::EntHotOff,
            Sec::EntColdOff,
        ] {
            let (off, len) = sec[s as usize];
            if off % 8 != 0 || len % 8 != 0 {
                return Err(format!("{}: section {:?} not aligned to 8 bytes", path.display(), s));
            }
        }
        let (_, cov_len) = sec[Sec::Cover as usize];
        if cov_len != 0 && cov_len < 360 * 180 / 8 {
            return Err(format!("{}: coverage section truncated ({cov_len} bytes)", path.display()));
        }
        let (o, l) = sec[Sec::Meta as usize];
        let mut meta: Meta = serde_json::from_slice(&map[o..o + l]).map_err(|e| format!("{}: {e}", path.display()))?;
        if meta.synonyms.len() > crate::text::MAX_SYNONYMS {
            return Err(format!("{}: too many custom synonyms ({})", path.display(), meta.synonyms.len()));
        }
        if !meta.synonyms.is_empty() {
            meta.synonyms.sort_by(|a, b| a.0.cmp(&b.0));
            meta.synonyms.dedup_by(|a, b| a.0 == b.0);
        }
        let (n_ents, n_words) = (meta.entries as u32, meta.words as u32);
        if v4 && !(V4_REV_MIN..=V4_REV).contains(&meta.rev) {
            return Err(format!(
                "{}: a format 4 shard of layout revision {}, this version reads revisions {V4_REV_MIN} to {V4_REV}: build it again",
                path.display(),
                meta.rev
            ));
        }
        let hot = if v4 { Layout::of(&meta.hot, meta.rev).map_err(|e| format!("{}: {e}", path.display()))? } else { Layout::default() };
        let shard = Shard { map, sec, meta, n_ents, n_words, v4, hot, ident, class_tiers: std::sync::OnceLock::new(), filters: std::sync::OnceLock::new() };
        shard.validate_tables(path)?;
        Ok(shard)
    }
    /// Verifies that every offset table in the shard is monotonic, within its data section, and matches `meta`
    /// counts, so a truncated or malformed shard is rejected on open instead of panicking on queries.
    fn validate_tables(&self, path: &Path) -> Result<(), String> {
        let check_u32 = |name: &str, off_sec: Sec, data_sec: Sec, min_len: usize| -> Result<(), String> {
            let offs: &[u32] = cast(self.s(off_sec));
            let dlen = self.s(data_sec).len();
            if offs.len() < min_len {
                return Err(format!("{}: {name} truncated ({} < {min_len})", path.display(), offs.len()));
            }
            if offs.is_empty() {
                return Ok(());
            }
            let mut prev = 0u32;
            for &v in offs {
                if v < prev || (v as usize) > dlen {
                    return Err(format!("{}: {name} has out-of-bounds or non-monotonic offset ({v} vs {prev}/{dlen})", path.display()));
                }
                prev = v;
            }
            Ok(())
        };
        let nw = self.n_words as usize;
        let ne = self.n_ents as usize;
        let pairs_len = cast::<u64>(self.s(Sec::DictPairs)).len();
        let masks_len = match self.masks() {
            Masks::Wide(m) => m.len(),
            Masks::Folded(m) => m.len(),
        };
        if masks_len < nw
            || (pairs_len != 0 && pairs_len < nw)
            || self.s(Sec::DictLen).len() < nw
        {
            return Err(format!("{}: word metadata sections shorter than meta.words ({nw})", path.display()));
        }
        check_u32("PostOff", Sec::PostOff, Sec::PostData, if nw > 0 { nw + 1 } else { 0 })?;
        check_u32("AdmOff", Sec::AdmOff, Sec::AdmData, 0)?;
        check_u32("AdmMemOff", Sec::AdmMemOff, Sec::AdmMem, 0)?;
        check_u32("ClsOff", Sec::ClsOff, Sec::ClsData, 0)?;
        check_u32("StrBlocks", Sec::StrBlocks, Sec::StrData, 0)?;
        check_u32("DictBlocks", Sec::DictBlocks, Sec::DictData, 0)?;
        let n_grid = cast::<u32>(self.s(Sec::GridKeys)).len();
        check_u32("GridOff", Sec::GridOff, Sec::GridData, if n_grid > 0 { n_grid + 1 } else { 0 })?;
        let check_u64 = |name: &str, off_sec: Sec, data_sec: Sec, need: usize, tail: u64| -> Result<(), String> {
            let offs: &[u64] = cast(self.s(off_sec));
            let dlen = self.s(data_sec).len() as u64;
            if offs.len() < need {
                return Err(format!("{}: {name} truncated ({} < {need})", path.display(), offs.len()));
            }
            let mut prev = 0u64;
            for &v in offs {
                if v < prev || v.checked_add(tail).is_none_or(|end| end > dlen) {
                    return Err(format!("{}: {name} offset out of bounds ({v} > {dlen})", path.display()));
                }
                prev = v;
            }
            Ok(())
        };
        if self.v4 {
            let need = ne.div_ceil(HOT_BLOCK);
            check_u64("EntHotOff", Sec::EntHotOff, Sec::EntHot, need, 0)?;
            check_u64("EntColdOff", Sec::EntColdOff, Sec::EntCold, need, 0)?;
            // (every block's rows lie inside the section, with eight more bytes for the last field's load)
            let hot_len = self.s(Sec::EntHot).len();
            for (blk, &at) in cast::<u64>(self.s(Sec::EntHotOff)).iter().take(need).enumerate() {
                let rows = (ne - blk * HOT_BLOCK).min(HOT_BLOCK);
                if at as usize + self.hot.rows_len(rows) + 8 > hot_len {
                    return Err(format!("{}: EntHot truncated in block {blk}", path.display()));
                }
            }
        } else {
            check_u64("EntBlocks", Sec::EntBlocks, Sec::EntData, ne.div_ceil(ENT_BLOCK), 0)?;
        }
        let geom_len = self.s(Sec::GeomData).len();
        let mut prev = None;
        for &entry in cast::<u64>(self.s(Sec::GeomOff)) {
            if (entry & 0xffff_ffff) as usize > geom_len {
                return Err(format!("{}: GeomOff offset out of bounds", path.display()));
            }
            // (v4: one entry a block of streets, found by its first street: the blocks are in order)
            if self.v4 && prev.is_some_and(|p: u64| p >> 32 >= entry >> 32 || p & 0xffff_ffff > entry & 0xffff_ffff) {
                return Err(format!("{}: GeomOff blocks out of order", path.display()));
            }
            prev = Some(entry);
        }
        let num_osm_len = self.s(Sec::NumOsmData).len();
        for &entry in cast::<u64>(self.s(Sec::NumOsmOff)) {
            if (entry & 0xffff_ffff) as usize > num_osm_len {
                return Err(format!("{}: NumOsmOff offset out of bounds", path.display()));
            }
        }
        Ok(())
    }
    /// Reads the sections of a warm level into memory, in file order, at most `budget` bytes (it is lowered by
    /// what was read). Returns the bytes read. The pages are read ahead in large pieces, which a disk does far
    /// faster than the single pages a cold search faults in one after the other.
    pub fn warm(&self, level: u8, budget: &mut usize) -> usize {
        let secs: &[Sec] = if level == 0 { &LEVEL0 } else { &LEVEL1 };
        let mut ranges: Vec<(usize, usize)> = secs.iter().map(|&s| self.sec[s as usize]).filter(|r| r.1 > 0).collect();
        ranges.sort_unstable();
        let mut done = 0;
        const PIECE: usize = 4 << 20;
        for (off, len) in ranges {
            // (from the start of the page that holds the section's first byte)
            let (start, end) = (off & !4095, off + len);
            let mut at = start;
            while at < end {
                if *budget == 0 {
                    return done;
                }
                let n = (end - at).min(PIECE).min(*budget);
                #[cfg(target_os = "linux")]
                let populated = self.map.advise_range(memmap2::Advice::PopulateRead, at, n).is_ok();
                #[cfg(not(target_os = "linux"))]
                let populated = false;
                if !populated {
                    #[cfg(unix)]
                    let _ = self.map.advise_range(memmap2::Advice::WillNeed, at, n);
                    let mut sum = 0u8;
                    for p in (at..at + n).step_by(4096) {
                        sum = sum.wrapping_add(unsafe { std::ptr::read_volatile(&self.map[p]) });
                    }
                    std::hint::black_box(sum);
                }
                at += n;
                done += n;
                *budget -= n;
            }
        }
        done
    }
    #[inline]
    fn s(&self, s: Sec) -> &[u8] {
        let (o, l) = self.sec[s as usize];
        &self.map[o..o + l]
    }
    pub fn file_len(&self) -> usize {
        self.map.len()
    }
    pub fn section_sizes(&self) -> Vec<(u32, usize)> {
        (1..N_SEC).map(|i| (i as u32, self.sec[i].1)).collect()
    }
    /// Effective language bitmask for query normalization: includes the shard's built-in `meta.langs` plus
    /// expand-only street abbreviation rules for `meta.cc` so existing shards built with `langs = 0` work
    /// without rebuilding (#45).
    #[inline]
    pub fn effective_langs(&self) -> u64 {
        self.meta.langs | (crate::text::country_langs(&self.meta.cc) & crate::text::EXPAND_ONLY_LANGS)
    }
    /// Whether `w` is a canonical target of a custom `--street-synonyms` entry in this shard.
    #[inline]
    pub fn is_custom_synonym_target(&self, w: &str) -> bool {
        !self.meta.synonyms.is_empty() && self.meta.synonyms.iter().any(|(_, to)| to == w)
    }
    pub fn strs(&self) -> Fc<'_> {
        Fc { blocks: cast(self.s(Sec::StrBlocks)), data: self.s(Sec::StrData), len: self.meta.strings as u32, heads: None }
    }
    pub fn dict(&self) -> Fc<'_> {
        Fc { blocks: cast(self.s(Sec::DictBlocks)), data: self.s(Sec::DictData), len: self.n_words, heads: self.filters.get().map(|f| &f.heads) }
    }
    pub fn str(&self, id: u32) -> Option<String> {
        (id != NONE).then(|| self.strs().string(id))
    }
    /// Per word, which letters it has (`text::mask`): 64 bits, or folded onto 32 (`text::fold_mask`) in a v4
    /// shard of layout revision 2.
    pub fn masks(&self) -> Masks<'_> {
        if self.v4 && self.meta.rev >= 2 {
            Masks::Folded(cast(self.s(Sec::DictMask)))
        } else {
            Masks::Wide(cast(self.s(Sec::DictMask)))
        }
    }
    pub fn lens(&self) -> &[u8] {
        self.s(Sec::DictLen)
    }
    /// Per word, which pairs of neighbouring letters it has (64 bits, several pairs a bit).
    pub fn pairs(&self) -> &[u64] {
        cast(self.s(Sec::DictPairs))
    }
    /// The place tuples that carry a word in their town, district, county, state or country.
    pub fn adm_with(&self, lo: u32, hi: u32) -> &[u64] {
        let v: &[u64] = cast(self.s(Sec::AdmWords));
        // The number of entries before the word `w`.
        let before = |w: u32| {
            let part = self.filters.get().map_or(0..v.len(), |f| {
                let n = f.adm.partition_point(|x| *x < w);
                n.saturating_sub(1) * ADM_STEP..v.len().min(n * ADM_STEP)
            });
            part.start + v[part].partition_point(|x| ((x >> 32) as u32) < w)
        };
        let a = before(lo);
        &v[a..before(hi).max(a)]
    }
    /// How many bytes the list of a place tuple's entries takes.
    pub fn adm_member_bytes(&self, adm: u32) -> usize {
        let off: &[u32] = cast(self.s(Sec::AdmMemOff));
        (off[adm as usize + 1] - off[adm as usize]) as usize
    }
    /// Hoisted `(adm_mem_off, adm_mem_data)` slices for fast place-member walks in `search::gather`.
    #[inline]
    pub fn adm_mem_slices(&self) -> (&[u32], &[u8]) {
        (cast(self.s(Sec::AdmMemOff)), self.s(Sec::AdmMem))
    }
    /// Walks the entries that lie in a place tuple using pre-fetched slices.
    #[inline]
    pub fn walk_adm_members_raw(off: &[u32], data: &[u8], adm: u32, mut each: impl FnMut(u32)) {
        let b = &data[off[adm as usize] as usize..off[adm as usize + 1] as usize];
        let (mut p, mut id) = (0, 0u32);
        while p < b.len() {
            id += get(b, &mut p) as u32;
            each(id);
        }
    }
    /// The entries that lie in a place tuple, in rank order.
    pub fn adm_members(&self, adm: u32, each: impl FnMut(u32)) {
        let (off, data) = self.adm_mem_slices();
        Self::walk_adm_members_raw(off, data, adm, each);
    }
    fn post_off(&self) -> &[u32] {
        cast(self.s(Sec::PostOff))
    }
    /// Hoisted `(post_off, post_data)` slices for monomorphized posting walks in `search::gather`.
    #[inline]
    pub fn post_slices(&self) -> (&[u32], &[u8]) {
        (cast(self.s(Sec::PostOff)), self.s(Sec::PostData))
    }
    /// Walks word `w`'s postings using pre-fetched slices without repeated section lookups.
    #[inline(always)]
    pub fn walk_postings_raw(off: &[u32], data: &[u8], w: u32, mut each: impl FnMut(u32) -> bool) -> bool {
        let b = &data[off[w as usize] as usize..off[w as usize + 1] as usize];
        if b.is_empty() {
            return true;
        }
        let mut pos = 0;
        let left = get(b, &mut pos) as u32;
        let mut last = 0u32;
        for _ in 0..left {
            last += get(b, &mut pos) as u32;
            if !each(last) {
                return false;
            }
        }
        true
    }
    /// How many bytes the posting lists of the words [lo, hi) take: a quick measure of how common they are.
    pub fn post_bytes(&self, lo: u32, hi: u32) -> usize {
        let o = self.post_off();
        (o[hi as usize] - o[lo as usize]) as usize
    }
    /// The entries that carry this word, most important first.
    pub fn postings(&self, w: u32) -> Postings<'_> {
        let o = self.post_off();
        let b = &self.s(Sec::PostData)[o[w as usize] as usize..o[w as usize + 1] as usize];
        let mut pos = 0;
        let left = if b.is_empty() { 0 } else { get(b, &mut pos) as u32 };
        Postings { b, pos, left, last: 0 }
    }
    /// Entry `id` with every field.
    pub fn ent(&self, id: u32) -> Ent<'_> {
        if let Some(h) = self.hot_view() {
            let mut e = h.ent_hot(id, None).0;
            if e.ext_off != 0 {
                e.ext = h.street_ext(&e);
            }
            self.ent_cold(&mut e);
            return e;
        }
        let mut cur = (usize::MAX, 0, 0);
        self.ent_raw(id, None, &mut cur).0
    }
    /// Hoisted view over v4 hot rows so tight scoring/reverse loops avoid repeated section lookups and casts.
    #[inline]
    pub fn hot_view(&self) -> Option<HotView<'_>> {
        if !self.v4 {
            return None;
        }
        Some(HotView {
            offs: cast(self.s(Sec::EntHotOff)),
            data: self.s(Sec::EntHot),
            n_ents: self.n_ents as usize,
            origin: self.meta.origin,
            l: self.hot,
        })
    }
    /// Where a v4 shard's hot row fields are (all 0 in a v3 shard).
    pub fn hot_layout(&self) -> &Layout {
        &self.hot
    }
    /// Decodes a street's extent lazily (already present in v3; read from `EntHot` on demand in v4).
    #[inline]
    pub fn street_ext(&self, e: &Ent<'_>) -> Option<[i32; 4]> {
        if let Some(ext) = e.ext {
            return Some(ext);
        }
        if self.v4 && e.ext_off != 0 {
            let mut p = e.ext_off;
            return Some(get_ext(self.s(Sec::EntHot), &mut p, e.x, e.y));
        }
        None
    }
    /// The entry's display-name string id, reading only its hot row's cold offset and the first varint of its
    /// cold record in v4 (avoiding full entry/token/cold decoding during hit deduplication).
    #[inline]
    pub fn ent_name(&self, id: u32) -> u32 {
        if !self.v4 {
            return self.ent(id).name;
        }
        let hot_offs: &[u64] = cast(self.s(Sec::EntHotOff));
        let hot_data = self.s(Sec::EntHot);
        let (blk, idx) = (id as usize / HOT_BLOCK, id as usize % HOT_BLOCK);
        let l = &self.hot;
        let base = hot_offs[blk] as usize;
        let bit = idx * l.row + l.at[hf::COLD_AT] as usize;
        let cold_rel = (load(&hot_data[base..], bit) as u32 & l.mask[hf::COLD_AT]) as usize;
        let cold_offs: &[u64] = cast(self.s(Sec::EntColdOff));
        let cold_data = self.s(Sec::EntCold);
        let mut p = cold_offs[blk] as usize + cold_rel;
        get(cold_data, &mut p) as u32
    }
    /// Decodes entry `id` reusing `cursor` across ascending `id`s (e.g. inside one grid cell). In a v4 shard
    /// only the hot fields (kind, class, place, point, importance, rank, word counts, and whether it has house
    /// numbers or a postcode): `street_ext` decodes a street's extent on demand and `ent_cold` reads the others
    /// (`nums` does so itself).
    #[inline]
    pub fn ent_cursor(&self, id: u32, cursor: &mut (usize, usize, usize)) -> Ent<'_> {
        if let Some(h) = self.hot_view() {
            return h.ent_hot(id, None).0;
        }
        self.ent_raw(id, None, cursor).0
    }
    /// Decodes entry `id` and its tokens in one pass, advancing `cursor` (`(block, entry_in_block, byte_off)`)
    /// when called on ascending `id`s so consecutive entries of one `ENT_BLOCK` are walked once. In a v4 shard
    /// only the hot fields, as `ent_cursor`.
    pub fn ent_tokens(&self, id: u32, toks: &mut [u32; 96], cursor: &mut (usize, usize, usize)) -> (Ent<'_>, usize) {
        if let Some(h) = self.hot_view() {
            return h.ent_hot(id, Some(toks));
        }
        self.ent_raw(id, Some(toks), cursor)
    }
    /// Fills the fields of the cold record (names, postcode, OSM id, the extent of what is not a street, address,
    /// house numbers) into an entry that has only its hot row. Nothing to do in a v3 shard, or a second time.
    #[inline]
    pub fn ent_cold(&self, e: &mut Ent<'_>) {
        if e.cold || !self.v4 {
            return;
        }
        e.cold = true;
        let offs: &[u64] = cast(self.s(Sec::EntColdOff));
        let b = self.s(Sec::EntCold);
        let mut p = offs[e.id as usize / HOT_BLOCK] as usize + e.cold_rel as usize;
        let flags = e.flags;
        e.name = get(b, &mut p) as u32;
        if e.has_pc {
            e.postcode = get(b, &mut p) as u32;
        }
        if flags & F_OSM != 0 {
            let v = get(b, &mut p);
            e.osm_id = v >> 2;
            e.osm_type = match v & 3 {
                1 => b'N',
                2 => b'W',
                3 => b'R',
                _ => {
                    // (past the section's end in a damaged file: `get` reads zeros there, and so does this)
                    p += 1;
                    b.get(p - 1).copied().unwrap_or(0)
                }
            };
        }
        if flags & F_EXT != 0 && e.kind != 1 {
            e.ext = Some(get_ext(b, &mut p, e.x, e.y));
        }
        if flags & F_EN != 0 {
            e.name_en = get(b, &mut p) as u32;
        }
        if flags & F_ADDR != 0 {
            e.street = (get(b, &mut p) as u32).wrapping_sub(1);
            e.hnr = (get(b, &mut p) as u32).wrapping_sub(1);
        }
        if flags & F_NUM != 0 {
            // (a block with house numbers begins with where its first street's numbers and OSM ids are; its
            // streets count from there)
            let mut h = offs[e.id as usize / HOT_BLOCK] as usize;
            let num_base = get(b, &mut h);
            let osm_base = get(b, &mut h);
            e.num_off = num_base.wrapping_add(get(b, &mut p));
            e.nnum = get(b, &mut p) as u32;
            e.num_osm_off = match get(b, &mut p) {
                0 => NONE_OFF,
                v => osm_base.wrapping_add(v - 1),
            };
        }
    }
    /// Two-stage software prefetch for ascending candidate scoring: warms `EntBlocks` for `far_id` and
    /// `EntData` for `near_id` into L1 so random accesses across large shards overlap DRAM latency.
    #[inline(always)]
    pub fn prefetch_ent(&self, near_id: u32, far_id: u32) {
        if let Some(h) = self.hot_view() {
            h.prefetch(near_id, far_id);
            return;
        }
        #[cfg(target_arch = "x86_64")]
        {
            use std::arch::x86_64::{_mm_prefetch, _MM_HINT_T0};
            let blocks: &[u64] = cast(self.s(Sec::EntBlocks));
            let data = self.s(Sec::EntData);
            let fblk = far_id as usize / ENT_BLOCK;
            if fblk < blocks.len() {
                unsafe { _mm_prefetch(blocks.as_ptr().add(fblk) as *const i8, _MM_HINT_T0) };
            }
            let nblk = near_id as usize / ENT_BLOCK;
            if nblk < blocks.len() {
                let off = blocks[nblk] as usize;
                if off < data.len() {
                    unsafe { _mm_prefetch(data.as_ptr().add(off) as *const i8, _MM_HINT_T0) };
                    if off + 64 < data.len() {
                        unsafe { _mm_prefetch(data.as_ptr().add(off + 64) as *const i8, _MM_HINT_T0) };
                    }
                }
            }
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            let _ = (near_id, far_id);
        }
    }
    #[inline]
    fn ent_raw(&self, id: u32, out_toks: Option<&mut [u32; 96]>, cursor: &mut (usize, usize, usize)) -> (Ent<'_>, usize) {
        let blocks: &[u64] = cast(self.s(Sec::EntBlocks));
        let data = self.s(Sec::EntData);
        let blk = id as usize / ENT_BLOCK;
        let idx = id as usize % ENT_BLOCK;
        let (mut cur_idx, mut p) = if cursor.0 == blk && cursor.1 <= idx {
            (cursor.1, cursor.2)
        } else {
            (0, blocks[blk] as usize)
        };
        while cur_idx < idx {
            let n = get(data, &mut p) as usize;
            p += n;
            cur_idx += 1;
        }
        let n = get(data, &mut p) as usize;
        let next_p = p + n;
        *cursor = (blk, idx + 1, next_p);
        // read in the section, not a record slice, so `get` has eight bytes at a record's end
        let b = data;
        let flags = b[p];
        p += 1;
        let mut e =
            Ent { kind: flags & 3, joined: flags & F_JOINED != 0, flags, cold: true, id, num_osm_off: NONE_OFF, ..Default::default() };
        e.class = get(b, &mut p) as u32;
        e.name = get(b, &mut p) as u32;
        e.adm = (get(b, &mut p) as u32).wrapping_sub(1);
        e.postcode = (get(b, &mut p) as u32).wrapping_sub(1);
        e.has_pc = e.postcode != NONE;
        e.x = get(b, &mut p) as i32 + self.meta.origin[0];
        e.y = get(b, &mut p) as i32 + self.meta.origin[1];
        e.imp = b[p];
        e.rank = b[p + 1];
        p += 2;
        if flags & F_OSM != 0 {
            e.osm_type = b[p];
            p += 1;
            e.osm_id = get(b, &mut p);
        }
        if flags & F_EXT != 0 {
            let w = e.x - get(b, &mut p) as i32;
            let n = e.y + get(b, &mut p) as i32;
            let ea = e.x + get(b, &mut p) as i32;
            let s = e.y - get(b, &mut p) as i32;
            e.ext = Some([w, n, ea, s]);
        }
        e.name_en = if flags & F_EN != 0 { get(b, &mut p) as u32 } else { NONE };
        if flags & F_ADDR != 0 {
            e.street = (get(b, &mut p) as u32).wrapping_sub(1);
            e.hnr = (get(b, &mut p) as u32).wrapping_sub(1);
        } else {
            e.street = NONE;
            e.hnr = NONE;
        }
        e.nw = b[p];
        e.nn = b[p + 1];
        e.nx = b[p + 2];
        e.nc = b[p + 3];
        p += 4;
        let start = p;
        let total = e.nn as usize + e.nx as usize + e.nc as usize;
        let mut ntok = 0usize;
        if let Some(out) = out_toks {
            for k in 0..total {
                let t = get(b, &mut p) as u32;
                if let Some(slot) = out.get_mut(k) {
                    *slot = t;
                    ntok = k + 1;
                }
            }
        } else {
            for _ in 0..total {
                get(b, &mut p);
            }
        }
        e.toks = &b[start..p];
        if flags & F_NUM != 0 {
            e.num_off = get(b, &mut p);
            e.nnum = get(b, &mut p) as u32;
        }
        assert!(p <= next_p, "an entry is longer than its record");
        (e, ntok)
    }
    pub fn adm(&self, id: u32) -> Adm<'_> {
        let off: &[u32] = cast(self.s(Sec::AdmOff));
        let b = &self.s(Sec::AdmData)[off[id as usize] as usize..off[id as usize + 1] as usize];
        let mut p = 0;
        let mut f = || (get(b, &mut p) as u32).wrapping_sub(1);
        let (city, district, county, state, cc, locality) = (f(), f(), f(), f(), f(), f());
        let n = get(b, &mut p) as usize;
        Adm { city, district, county, state, cc, locality, near: &b[p..p + n], far: &b[p + n..] }
    }
    pub fn n_classes(&self) -> usize {
        cast::<u32>(self.s(Sec::ClsOff)).len().saturating_sub(1)
    }
    /// `category::tier` of a class.
    pub fn class_tier(&self, id: u32) -> i8 {
        let tiers = self.class_tiers.get_or_init(|| {
            let strs = self.strs();
            let (mut k, mut v) = (String::new(), String::new());
            (0..self.n_classes() as u32)
                .map(|c| {
                    let class = self.class(c);
                    crate::category::tier(strs.get(class.key, &mut k), strs.get(class.value, &mut v))
                })
                .collect()
        });
        tiers.get(id as usize).copied().unwrap_or(0)
    }
    pub fn class(&self, id: u32) -> Class<'_> {
        let off: &[u32] = cast(self.s(Sec::ClsOff));
        let b = &self.s(Sec::ClsData)[off[id as usize] as usize..off[id as usize + 1] as usize];
        let mut p = 0;
        let key = get(b, &mut p) as u32;
        let value = get(b, &mut p) as u32;
        Class { key, value, words: &b[p..] }
    }
    /// The house numbers of a street, in the order of their leading number.
    pub fn nums(&self, e: &Ent, mut each: impl FnMut(u32, Num) -> bool) {
        if e.nnum == 0 {
            return;
        }
        // (an entry with only its hot row: where its numbers are is in the cold record)
        let mut full = *e;
        self.ent_cold(&mut full);
        let e = &full;
        // (a cold record of a damaged file may point outside the section: such a street has no numbers)
        let Some(b) = usize::try_from(e.num_off).ok().and_then(|at| self.s(Sec::NumData).get(at..)) else { return };
        let mut p = 0;
        let (mut n, mut x, mut y) = (0u32, e.x, e.y);
        for i in 0..e.nnum {
            let v = get(b, &mut p);
            let mut rest = "";
            if v & 1 != 0 {
                let Some(&len) = b.get(p) else { return };
                let len = len as usize;
                let Some(slice) = b.get(p + 1..p + 1 + len) else { return };
                rest = std::str::from_utf8(slice).unwrap_or("");
                p += 1 + len;
            }
            let num = if v & 2 != 0 {
                u32::MAX
            } else {
                n += (v >> 2) as u32;
                n
            };
            x += get_signed(b, &mut p) as i32;
            y += get_signed(b, &mut p) as i32;
            if !each(i, Num { n: num, rest, x, y }) {
                return;
            }
        }
    }
    /// Walks a street's house number coordinates `(index, x, y)` without decoding number strings or UTF-8 suffixes.
    /// Used on the reverse geocoding hot path where only spatial distance is needed.
    #[inline]
    pub fn num_coords(&self, e: &Ent, mut each: impl FnMut(u32, i32, i32)) {
        if e.nnum == 0 {
            return;
        }
        let mut full = *e;
        self.ent_cold(&mut full);
        let e = &full;
        let Some(b) = usize::try_from(e.num_off).ok().and_then(|at| self.s(Sec::NumData).get(at..)) else { return };
        let mut p = 0;
        let (mut x, mut y) = (e.x, e.y);
        for i in 0..e.nnum {
            let v = get(b, &mut p);
            if v & 1 != 0 {
                let Some(&len) = b.get(p) else { return };
                let next = p + 1 + len as usize;
                if next > b.len() {
                    return;
                }
                p = next;
            }
            x += get_signed(b, &mut p) as i32;
            y += get_signed(b, &mut p) as i32;
            each(i, x, y);
        }
    }
    pub fn num(&self, e: &Ent, i: u32) -> Option<(String, i32, i32)> {
        let mut out = None;
        self.nums(e, |k, n| {
            if k == i {
                out = Some((n.text(), n.x, n.y));
                return false;
            }
            true
        });
        out
    }
    /// OpenStreetMap `(osm_type, osm_id)` of a street's `num_idx`-th house number, if stored.
    /// Returns `None` on older shards without `NumOsmData` or for register-only house numbers.
    pub fn num_osm(&self, id: u32, num_idx: u32) -> Option<(u8, u64)> {
        if let Some(h) = self.hot_view() {
            if id >= self.n_ents {
                return None;
            }
            return self.num_osm_ent(&h.ent_hot(id, None).0, num_idx);
        }
        let idx: &[u64] = cast(self.s(Sec::NumOsmOff));
        if idx.is_empty() {
            return None;
        }
        let pos = idx.partition_point(|&v| (v >> 32) < id as u64);
        let &entry = idx.get(pos)?;
        if (entry >> 32) as u32 != id {
            return None;
        }
        self.num_osm_at(entry & 0xffff_ffff, num_idx)
    }
    /// As `num_osm`, of an entry already read. In a v4 shard its cold record says where the street's OSM ids
    /// are (it is read here if the entry has only its hot row), so nothing is searched; a v3 shard looks the
    /// entry up in `NumOsmOff`.
    pub fn num_osm_ent(&self, e: &Ent, num_idx: u32) -> Option<(u8, u64)> {
        if !self.v4 {
            return self.num_osm(e.id, num_idx);
        }
        if e.nnum == 0 {
            return None;
        }
        let mut full = *e;
        self.ent_cold(&mut full);
        if full.num_osm_off == NONE_OFF || num_idx >= full.nnum {
            return None;
        }
        self.num_osm_at(full.num_osm_off, num_idx)
    }
    /// The `num_idx`-th of the house OSM ids that begin at `off` in `NumOsmData`.
    fn num_osm_at(&self, off: u64, num_idx: u32) -> Option<(u8, u64)> {
        let data = self.s(Sec::NumOsmData);
        // (an offset of a damaged file may point outside the section)
        let mut p = usize::try_from(off).ok().filter(|&p| p < data.len())?;
        let mut prev = [0i64; 4];
        for k in 0..=num_idx {
            if p >= data.len() {
                return None;
            }
            let v = get(data, &mut p);
            if v == 0 {
                if k == num_idx {
                    return None;
                }
                continue;
            }
            let t = (v & 3) as usize;
            let zz = v >> 2;
            let delta = ((zz >> 1) as i64) ^ -((zz & 1) as i64);
            let oid = prev[t].wrapping_add(delta);
            prev[t] = oid;
            if k == num_idx {
                let ch = match t {
                    1 => b'N',
                    2 => b'W',
                    3 => b'R',
                    _ => return None,
                };
                return (oid > 0).then_some((ch, oid as u64));
            }
        }
        None
    }
    /// Hoisted view over this shard's spatial grid for ring and box scans without repeated section lookups.
    #[inline]
    pub fn grid_view(&self) -> GridView<'_> {
        GridView {
            keys: cast(self.s(Sec::GridKeys)),
            off: cast(self.s(Sec::GridOff)),
            data: self.s(Sec::GridData),
            ox: self.meta.origin[0].div_euclid(CELL),
            oy: self.meta.origin[1].div_euclid(CELL),
        }
    }
    /// The entries in the grid cell around a point (in units), most important first.
    pub fn cell(&self, cx: i32, cy: i32, each: impl FnMut(u32)) {
        self.grid_view().cell(cx, cy, each);
    }
    /// The dictionary words with this phonetic code.
    pub fn phon(&self, hash: u32, mut each: impl FnMut(u32)) {
        let v: &[u64] = cast(self.s(Sec::Phon));
        let lo = v.partition_point(|x| ((x >> 32) as u32) < hash);
        for x in &v[lo..] {
            if (x >> 32) as u32 != hash {
                break;
            }
            each(*x as u32);
        }
    }
    /// The most important entries of the words that begin with `p`, when `p` is common enough to have them.
    pub fn prefix_top(&self, p: &str) -> Option<&[u32]> {
        if p.len() > PFX_KEY {
            return None;
        }
        let keys = self.s(Sec::PfxKeys);
        let mut key = [0u8; PFX_KEY];
        key[..p.len()].copy_from_slice(p.as_bytes());
        let n = keys.len() / PFX_KEY;
        let (mut lo, mut hi) = (0, n);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if keys[mid * PFX_KEY..(mid + 1) * PFX_KEY] < key[..] {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        if lo < n && keys[lo * PFX_KEY..(lo + 1) * PFX_KEY] == key[..] {
            let ids: &[u32] = cast(self.s(Sec::PfxIds));
            let s = &ids[lo * PFX_TOP..(lo + 1) * PFX_TOP];
            let n = s.iter().position(|&x| x == NONE).unwrap_or(PFX_TOP);
            return Some(&s[..n]);
        }
        None
    }
    /// The one-degree cells the shard has anything in: bit `y * 360 + x` for the cell west of `x - 179`
    /// degrees east and south of `y - 89` degrees north.
    pub fn cover(&self) -> &[u8] {
        self.s(Sec::Cover)
    }
    /// Hoisted view over this shard's street polylines so reverse geocoding avoids repeated section lookups.
    #[inline]
    pub fn geom_view(&self) -> GeomView<'_> {
        GeomView {
            idx: cast(self.s(Sec::GeomOff)),
            data: self.s(Sec::GeomData),
            v4: self.v4,
        }
    }
    /// Simplified polylines of a street (each polyline as `(x, y)` in units of 1e-5 degrees).
    /// Returns true if the street had stored geometry.
    pub fn geom(&self, id: u32, ex: i32, ey: i32, pts: &mut Vec<(i32, i32)>, each: impl FnMut(&[(i32, i32)])) -> bool {
        self.geom_view().geom(id, ex, ey, pts, each)
    }
    /// Translated display name string id for `lang` (`de`, `fr`, `it`, or any code in `Meta.name_langs`), if stored.
    pub fn lang_name(&self, id: u32, lang: &str) -> Option<u32> {
        let code: u64 = match lang {
            "de" => 1,
            "fr" => 2,
            "it" => 3,
            other => {
                if other.is_empty() {
                    return None;
                }
                self.meta
                    .name_langs
                    .iter()
                    .take(11)
                    .position(|l| l.eq_ignore_ascii_case(other))
                    .map(|i| 4 + i as u64)?
            }
        };
        let v: &[u64] = cast(self.s(Sec::LangNames));
        let key = (id as u64) << 32 | (code << 28);
        let pos = v.partition_point(|&x| x < key);
        let &entry = v.get(pos)?;
        if (entry >> 28) == (id as u64) << 4 | code {
            Some((entry & 0x0FFF_FFFF) as u32)
        } else {
            None
        }
    }
    /// Visits every translated/promoted name `(code, str_id)` stored in `Sec::LangNames` for entry `id` with a single
    /// binary search. Return `false` from `f` to stop early.
    #[inline]
    pub fn for_each_lang_name(&self, id: u32, mut f: impl FnMut(u8, u32) -> bool) {
        let v: &[u64] = cast(self.s(Sec::LangNames));
        if v.is_empty() {
            return;
        }
        let start = (id as u64) << 32;
        let mut pos = v.partition_point(|&x| x < start);
        while let Some(&entry) = v.get(pos) {
            if (entry >> 32) != id as u64 {
                break;
            }
            let code = ((entry >> 28) & 0xF) as u8;
            let sid = (entry & 0x0FFF_FFFF) as u32;
            if !f(code, sid) {
                break;
            }
            pos += 1;
        }
    }
    /// Language label for a `Sec::LangNames` 4-bit code (`1..=15`), used by `&debug=1`.
    pub fn lang_label(&self, code: u8) -> Option<&str> {
        match code {
            1 => Some("de"),
            2 => Some("fr"),
            3 => Some("it"),
            4..=14 => self.meta.name_langs.get((code - 4) as usize).map(String::as_str),
            15 => Some("extra"),
            _ => None,
        }
    }
    /// Translated administrative field string id for `adm` tuple, `field` (`0=city, 1=district, 2=county,
    /// 3=state, 4=locality`) and `lang` (`en`, `de`, `fr`, `it`), if stored.
    pub fn adm_lang(&self, adm: u32, field: u8, lang: &str) -> Option<u32> {
        let code: u64 = match lang {
            "en" => 0,
            "de" => 1,
            "fr" => 2,
            "it" => 3,
            _ => return None,
        };
        let v: &[u64] = cast(self.s(Sec::AdmLangNames));
        if v.is_empty() {
            return None;
        }
        let tag = ((adm as u64) << 8) | ((field as u64) << 4) | code;
        let key = tag << 28;
        let pos = v.partition_point(|&x| x < key);
        let &entry = v.get(pos)?;
        if (entry >> 28) == tag {
            Some((entry & 0x0FFF_FFFF) as u32)
        } else {
            None
        }
    }
    /// Fast membership filter for `World::guess()` so shards that do not know a query word never fault in their
    /// dictionary pages. False positives are possible (~1 %); false negatives never occur.
    #[inline]
    pub fn may_have_word(&self, w: &str) -> bool {
        self.bloom_has(0, w.as_bytes())
    }
    /// Fast membership filter for a prefix word in `World::guess()`: checks the 3-character prefix when `w` has
    /// at least 3 characters.
    #[inline]
    pub fn may_have_prefix(&self, w: &str) -> bool {
        match prefix3(w) {
            Some(p3) => self.bloom_has(1, p3.as_bytes()),
            None => true,
        }
    }
    /// The two bits of `bytes` in a filter of `len` bytes.
    #[inline]
    fn bloom_bits(len: usize, tag: u8, bytes: &[u8]) -> [usize; 2] {
        let bits = (len as u64) * 8;
        let (h1, h2) = bloom_hashes(tag, bytes);
        [h1, h2].map(|h| ((h as u128 * bits as u128) >> 64) as usize)
    }
    /// Copies to the memory the filters of `may_have_word` and `covers`, because a question reads those of all the shards, and
    /// the first steps of the binary searches.
    pub fn keep_filters(&self) {
        self.filters.get_or_init(|| {
            for s in [Sec::WordBloom, Sec::Cover, Sec::DictBlocks, Sec::DictData, Sec::AdmWords] {
                self.will_need_part(s, 0..usize::MAX);
            }
            let adm: &[u64] = cast(self.s(Sec::AdmWords));
            Filters {
                bloom: self.s(Sec::WordBloom).to_vec(),
                cover: self.s(Sec::Cover).to_vec(),
                heads: Heads::new(&self.dict()),
                adm: adm.iter().step_by(ADM_STEP).map(|x| (x >> 32) as u32).collect(),
            }
        });
    }
    /// The disk starts to read a part of a section. The caller does not wait.
    fn will_need_part(&self, s: Sec, part: std::ops::Range<usize>) {
        let (start, len) = self.sec[s as usize];
        let (a, b) = (part.start.min(len), part.end.min(len));
        // One call reads no more than the largest read of the disk, and Linux ignores the rest of the range.
        #[cfg(unix)]
        for at in (a..b).step_by(AHEAD) {
            let _ = self.map.advise_range(memmap2::Advice::WillNeed, start + at, (b - at).min(AHEAD));
        }
    }
    /// The bytes that a scan of the words [lo, hi) for typos uses.
    pub fn will_need_scan(&self, lo: u32, hi: u32) {
        let (lo, hi, words) = (lo as usize, hi as usize, (self.n_words as usize).max(1));
        for s in [Sec::DictLen, Sec::DictMask, Sec::DictPairs] {
            // `DictLen` and `DictPairs` have 1 and 8 bytes for each word, `DictMask` has 4 or 8.
            let size = self.sec[s as usize].1 / words;
            self.will_need_part(s, lo * size..hi * size);
        }
    }
    /// The bytes of these words, in ascending order.
    pub fn will_need_words(&self, ids: &[u32]) {
        let blocks: &[u32] = self.dict().blocks;
        self.will_need_around(Sec::DictData, ids.iter().filter_map(|&id| blocks.get(id as usize / FC_BLOCK)).map(|&off| off as usize));
    }
    /// The hot rows of these entries, in ascending order.
    pub fn will_need_entries(&self, ids: &[u32]) {
        if self.v4 {
            let blocks = ids.iter().map(|&id| id as usize / HOT_BLOCK);
            self.will_need_around(Sec::EntHotOff, blocks.clone().map(|b| b * 8));
            let offs: &[u64] = cast(self.s(Sec::EntHotOff));
            self.will_need_around(Sec::EntHot, blocks.filter_map(|b| offs.get(b)).map(|&off| off as usize));
        }
    }
    /// The lists of the entries of these place tuples, in ascending order.
    pub fn will_need_adms(&self, adms: &[u32]) {
        self.will_need_around(Sec::AdmMemOff, adms.iter().map(|&a| a as usize * 4));
        let off: &[u32] = cast(self.s(Sec::AdmMemOff));
        self.will_need_around(Sec::AdmMem, adms.iter().filter_map(|&a| off.get(a as usize)).map(|&o| o as usize));
    }
    /// The parts of `PART` bytes that have these positions of a section.
    fn will_need_around(&self, s: Sec, positions: impl Iterator<Item = usize>) {
        let mut last = usize::MAX;
        for part in positions.map(|at| at / PART) {
            if part != last {
                last = part;
                self.will_need_part(s, part * PART..(part + 1) * PART);
            }
        }
    }
    /// The disk starts to read the bytes that `may_have_word` and `covers` use for these words and points (lon, lat). The
    /// caller does not wait: with many shards, it calls this for all of them first.
    pub fn will_need(&self, words: &[String], points: &[(f64, f64)]) {
        #[cfg(unix)]
        if self.filters.get().is_none() {
            let bloom = self.sec[Sec::WordBloom as usize];
            let cover = self.sec[Sec::Cover as usize];
            let of_words = words.iter().filter(|_| bloom.1 > 0).flat_map(|w| Self::bloom_bits(bloom.1, 0, w.as_bytes())).map(|b| bloom.0 + b / 8);
            let of_points = points.iter().filter_map(|(lon, lat)| cover_bit(*lon, *lat)).filter(|b| b / 8 < cover.1).map(|b| cover.0 + b / 8);
            let mut pages: Vec<usize> = of_words.chain(of_points).map(|at| at / 4096).collect();
            pages.sort_unstable();
            pages.dedup();
            for p in pages {
                // An error changes only the speed.
                let _ = self.map.advise_range(memmap2::Advice::WillNeed, p * 4096, 1);
            }
        }
    }
    #[inline]
    fn bloom_has(&self, tag: u8, bytes: &[u8]) -> bool {
        let b = self.filters.get().map_or_else(|| self.s(Sec::WordBloom), |f| &f.bloom);
        if b.is_empty() {
            return true;
        }
        let [b1, b2] = Self::bloom_bits(b.len(), tag, bytes);
        (b[b1 >> 3] & (1 << (b1 & 7))) != 0 && (b[b2 >> 3] & (1 << (b2 & 7))) != 0
    }
    /// Whether the shard has anything in the one-degree cell around a point.
    pub fn covers(&self, lon: f64, lat: f64) -> bool {
        let c = self.filters.get().map_or_else(|| self.s(Sec::Cover), |f| &f.cover);
        if c.len() < 360 * 180 / 8 {
            return false;
        }
        cover_bit(lon, lat).is_some_and(|bit| c[bit / 8] & (1 << (bit % 8)) != 0)
    }
}

/// The bit of the one-degree cell of a point in `Sec::Cover`.
fn cover_bit(lon: f64, lat: f64) -> Option<usize> {
    let (x, y) = ((lon + 180.0).floor() as i32, (lat + 90.0).floor() as i32);
    ((0..360).contains(&x) && (0..180).contains(&y)).then_some((y * 360 + x) as usize)
}

/// Hoisted view over a v4 shard's hot rows, avoiding per-candidate section lookups and width shifts.
#[derive(Clone, Copy)]
pub struct HotView<'a> {
    offs: &'a [u64],
    data: &'a [u8],
    n_ents: usize,
    origin: [i32; 2],
    l: Layout,
}
impl<'a> HotView<'a> {
    /// A v4 entry's hot row and its words: found by position, every field one load, shift and mask.
    #[inline(always)]
    pub fn ent_hot(&self, id: u32, out_toks: Option<&mut [u32; 96]>) -> (Ent<'a>, usize) {
        let (blk, idx) = (id as usize / HOT_BLOCK, id as usize % HOT_BLOCK);
        let base = self.offs[blk] as usize;
        let rows = (self.n_ents - blk * HOT_BLOCK).min(HOT_BLOCK);
        let l = &self.l;
        let blk_data = &self.data[base..];
        let row = idx * l.row;
        // (flags, importance, rank and the four counts are the first 56 bits at most: one load)
        let head = load(blk_data, row);
        let h = |k: usize| (head >> l.at[k]) as u32 & l.mask[k];
        let f = |k: usize| load(blk_data, row + l.at[k] as usize) as u32 & l.mask[k];
        let flags = head as u8;
        let rank_byte = (head >> 16) as u8;
        let word_rel = f(hf::WORD_AT) as usize;
        let mut e = Ent {
            kind: flags & 3,
            joined: flags & F_JOINED != 0,
            imp: (head >> 8) as u8,
            rank: rank_byte & !R_POSTCODE,
            has_pc: rank_byte & R_POSTCODE != 0,
            nw: h(hf::NW) as u8,
            nn: h(hf::NN) as u8,
            nx: h(hf::NX) as u8,
            nc: h(hf::NC) as u8,
            class: f(hf::CLASS),
            adm: f(hf::ADM).wrapping_sub(1),
            x: f(hf::X) as i32 + self.origin[0],
            y: f(hf::Y) as i32 + self.origin[1],
            name_en: NONE,
            postcode: NONE,
            street: NONE,
            hnr: NONE,
            nnum: u32::from(flags & F_NUM != 0),
            tw: l.word as u8,
            flags,
            cold_rel: f(hf::COLD_AT),
            ext_off: 0,
            id,
            num_osm_off: NONE_OFF,
            ..Default::default()
        };
        let mut total = e.nn as usize + e.nx as usize + e.nc as usize;
        let len = l.words_len(total);
        // (the row's word offset is not checked when a shard is opened: in a damaged file it may point outside
        // the section, and such an entry has no words)
        let toks = base
            .checked_add(l.rows_len(rows))
            .and_then(|s| s.checked_add(word_rel))
            .and_then(|start| start.checked_add(len + 8).and_then(|end| self.data.get(start..end)).map(|t| (start, t)));
        e.toks = match toks {
            Some((start, t)) => {
                if flags & F_EXT != 0 && e.kind == 1 {
                    e.ext_off = start + len;
                }
                t
            }
            None => {
                (e.nw, e.nn, e.nx, e.nc, total) = (0, 0, 0, 0, 0);
                &[]
            }
        };
        let mut ntok = 0;
        if let Some(out) = out_toks {
            ntok = total.min(96);
            copy_tokens(e.toks, l.word, &mut out[..ntok]);
        }
        (e, ntok)
    }
    /// Lazily decodes a street's extent from `EntHot` only when distance scoring or formatting needs it.
    #[inline(always)]
    pub fn street_ext(&self, e: &Ent<'_>) -> Option<[i32; 4]> {
        if let Some(ext) = e.ext {
            return Some(ext);
        }
        if e.ext_off != 0 {
            let mut p = e.ext_off;
            return Some(get_ext(self.data, &mut p, e.x, e.y));
        }
        None
    }
    /// Two-stage software prefetch for ascending candidate scoring on v4 hot rows.
    #[inline(always)]
    pub fn prefetch(&self, near_id: u32, far_id: u32) {
        #[cfg(target_arch = "x86_64")]
        {
            use std::arch::x86_64::{_mm_prefetch, _MM_HINT_T0};
            let fblk = far_id as usize / HOT_BLOCK;
            if fblk < self.offs.len() {
                unsafe { _mm_prefetch(self.offs.as_ptr().add(fblk) as *const i8, _MM_HINT_T0) };
            }
            let (nblk, idx) = (near_id as usize / HOT_BLOCK, near_id as usize % HOT_BLOCK);
            if nblk < self.offs.len() {
                let base = self.offs[nblk] as usize;
                let rows = (self.n_ents - nblk * HOT_BLOCK).min(HOT_BLOCK);
                let at = base + ((idx * self.l.row) >> 3);
                let words = base + self.l.rows_len(rows);
                if at < self.data.len() {
                    unsafe { _mm_prefetch(self.data.as_ptr().add(at) as *const i8, _MM_HINT_T0) };
                }
                if words < self.data.len() {
                    unsafe { _mm_prefetch(self.data.as_ptr().add(words) as *const i8, _MM_HINT_T0) };
                }
            }
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            let _ = (near_id, far_id);
        }
    }
}

pub struct Postings<'a> {
    b: &'a [u8],
    pos: usize,
    pub left: u32,
    last: u32,
}
impl Iterator for Postings<'_> {
    type Item = u32;
    #[inline]
    fn next(&mut self) -> Option<u32> {
        if self.left == 0 {
            return None;
        }
        self.left -= 1;
        self.last += get(self.b, &mut self.pos) as u32;
        Some(self.last)
    }
}

/// Hoisted view over a shard's spatial grid (`GridKeys`, `GridOff`, `GridData`).
#[derive(Clone, Copy)]
pub struct GridView<'a> {
    keys: &'a [u32],
    off: &'a [u32],
    data: &'a [u8],
    ox: i32,
    oy: i32,
}
impl<'a> GridView<'a> {
    #[inline]
    fn walk_bucket(&self, i: usize, each: &mut impl FnMut(u32)) {
        let b = &self.data[self.off[i] as usize..self.off[i + 1] as usize];
        let (mut p, mut id) = (0, 0u32);
        while p < b.len() {
            id += get(b, &mut p) as u32;
            each(id);
        }
    }
    /// Entries in one grid cell `(cx, cy)`.
    #[inline]
    pub fn cell(&self, cx: i32, cy: i32, mut each: impl FnMut(u32)) {
        let (cx, cy) = (cx - self.ox, cy - self.oy);
        if !(0..65536).contains(&cx) || !(0..65536).contains(&cy) {
            return;
        }
        let key = (cx as u32) << 16 | cy as u32;
        let Ok(i) = self.keys.binary_search(&key) else { return };
        self.walk_bucket(i, &mut each);
    }
    /// Entries in all non-empty grid cells of column `cx` with `cy` in `[cy0, cy1]`, using one binary search
    /// instead of one per cell because `GridKeys` is sorted by `(cx << 16) | cy`.
    #[inline]
    pub fn col_range(&self, cx: i32, cy0: i32, cy1: i32, mut each: impl FnMut(u32)) {
        let cx = cx - self.ox;
        if !(0..65536).contains(&cx) {
            return;
        }
        let y0 = (cy0 - self.oy).max(0);
        let y1 = (cy1 - self.oy).min(65535);
        if y0 > y1 {
            return;
        }
        let lo_key = (cx as u32) << 16 | y0 as u32;
        let hi_key = (cx as u32) << 16 | y1 as u32;
        let mut i = self.keys.partition_point(|&k| k < lo_key);
        while i < self.keys.len() && self.keys[i] <= hi_key {
            self.walk_bucket(i, &mut each);
            i += 1;
        }
    }
}

/// Hoisted view over a shard's street polylines (`GeomOff`, `GeomData`).
#[derive(Clone, Copy)]
pub struct GeomView<'a> {
    idx: &'a [u64],
    data: &'a [u8],
    v4: bool,
}
impl<'a> GeomView<'a> {
    #[inline]
    fn geom_at(&self, id: u32) -> Option<usize> {
        let idx = self.idx;
        if idx.is_empty() {
            return None;
        }
        if !self.v4 {
            let &entry = idx.get(idx.partition_point(|&v| (v >> 32) < id as u64))?;
            return ((entry >> 32) as u32 == id).then_some((entry as u32) as usize);
        }
        let data = self.data;
        let &entry = idx.get(idx.partition_point(|&v| (v >> 32) <= id as u64).checked_sub(1)?)?;
        let mut p = (entry as u32) as usize;
        let head = get(data, &mut p) as usize;
        let end = p.checked_add(head).filter(|&end| end <= data.len())?;
        let (mut cur, mut at) = (entry >> 32, end);
        for _ in 1..GEOM_BLOCK {
            if cur >= id as u64 || p >= end {
                break;
            }
            cur = cur.wrapping_add(get(data, &mut p));
            at = at.checked_add(get(data, &mut p) as usize)?;
        }
        (cur == id as u64).then_some(at)
    }
    /// Simplified polylines of a street (each polyline as `(x, y)` in units of 1e-5 degrees).
    #[inline]
    pub fn geom(&self, id: u32, ex: i32, ey: i32, pts: &mut Vec<(i32, i32)>, mut each: impl FnMut(&[(i32, i32)])) -> bool {
        let data = self.data;
        let Some(mut p) = self.geom_at(id).filter(|&p| p < data.len()) else { return false };
        let n_lines = get(data, &mut p) as usize;
        for _ in 0..n_lines.min(64) {
            let n_pts = get(data, &mut p) as usize;
            pts.clear();
            let (mut x, mut y) = (ex, ey);
            for _ in 0..n_pts.min(256) {
                if p >= data.len() {
                    break;
                }
                x += get_signed(data, &mut p) as i32;
                y += get_signed(data, &mut p) as i32;
                pts.push((x, y));
            }
            if pts.len() >= 2 {
                each(pts);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `get` and `get_slow` return the same value and position.
    fn same(b: &[u8], at: usize) {
        let (mut p, mut q) = (at, at);
        let (v, w) = (get(b, &mut p), get_slow(b, &mut q));
        assert_eq!((v, p), (w, q), "at {at} of {b:?}");
    }

    #[test]
    fn a_hot_field_gets_the_bytes_its_largest_value_needs() {
        for (max, w) in [(0, 1), (255, 1), (256, 2), (65_535, 2), (65_536, 3), (16_777_215, 3), (16_777_216, 4), (u32::MAX as u64, 4)] {
            assert_eq!(Hot::width(max), w, "{max}");
        }
        let b = [0x11, 0x22, 0x33, 0x44, 0x55];
        assert_eq!([rd(&b, 0, 1), rd(&b, 0, 2), rd(&b, 1, 3), rd(&b, 1, 4)], [0x11, 0x2211, 0x44_3322, 0x5544_3322]);
        let h = Hot { class: 2, adm: 2, x: 3, y: 3, word: 3, ..Default::default() };
        assert_eq!(h.row(), 21);
        // revision 1 as bits: every field where its bytes were
        let l = Layout::of(&h, 1).unwrap();
        assert_eq!((l.row, l.word), (8 * 21, 24));
        assert_eq!(l.at.map(|a| a / 8), [0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 14, 17, 19]);
        assert!(Layout::of(&Hot { class: 5, ..h }, 1).is_err());
        assert!(Layout::of(&h, 3).is_err());
        for (max, b) in [(0, 0), (1, 1), (2, 2), (255, 8), (256, 9), (u32::MAX as u64, 32)] {
            assert_eq!(Hot::bits(max), b, "{max}");
        }
    }

    #[test]
    fn bit_packed_rows_and_words_read_back() {
        let h = Hot { class: 11, adm: 16, x: 20, y: 19, word: 19, counts: [3, 5, 4, 2], word_at: 9, cold_at: 10 };
        let l = Layout::of(&h, 2).unwrap();
        assert_eq!(l.row, 24 + 14 + 11 + 16 + 20 + 19 + 19);
        assert!(Layout::of(&Hot { counts: [9, 0, 0, 0], ..h }, 2).is_err());
        assert!(Layout::of(&Hot { word: 0, ..h }, 2).is_err());
        let mut s = 0x2545_F491_4F6C_DD1Du64;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        };
        // rows of random fields, each at its full width somewhere, read back in place
        let rows: Vec<[u32; hf::N]> =
            (0..37).map(|r| std::array::from_fn(|k| if r == k { mask(l.width[k]) } else { next() as u32 & mask(l.width[k]) })).collect();
        let mut w = BitWriter::default();
        for r in &rows {
            for (&v, &bits) in r.iter().zip(&l.width) {
                w.push(v, bits);
            }
        }
        w.align();
        assert_eq!(w.out.len(), l.rows_len(rows.len()));
        w.out.extend([0; 8]);
        for (i, r) in rows.iter().enumerate() {
            for (k, &v) in r.iter().enumerate() {
                assert_eq!(load(&w.out, i * l.row + l.at[k] as usize) as u32 & l.mask[k], v, "row {i} field {k}");
            }
        }
        // word numbers of every width
        for bits in 1..=32u8 {
            let vals: Vec<u32> = (0..50).map(|_| next() as u32 & mask(bits)).collect();
            let mut w = BitWriter::default();
            vals.iter().for_each(|&v| w.push(v, bits));
            w.align();
            assert_eq!(w.out.len(), (50 * bits as usize).div_ceil(8));
            w.out.extend([0; 8]);
            let mut out = [0u32; 50];
            copy_tokens(&w.out, bits as u32, &mut out);
            assert_eq!(&out[..], &vals[..], "{bits} bits");
        }
    }

    #[test]
    fn get_reads_what_the_loop_reads() {
        // every length at the 7-bit borders: padded, and cut off anywhere
        let mut values = vec![0u64, 1, u64::MAX];
        for k in 1..10 {
            let v = 1u64 << (7 * k);
            values.extend([v - 1, v, v + 1, v | ((v - 1) >> 1)]);
        }
        for &v in &values {
            let mut enc = Vec::new();
            put(v, &mut enc);
            for fill in [0x00u8, 0x7f, 0x80, 0xff] {
                for pad in 0..10 {
                    let mut b = enc.clone();
                    b.resize(enc.len() + pad, fill);
                    let mut p = 0;
                    assert_eq!((get(&b, &mut p), p), (v, enc.len()), "{v} and {pad} bytes of {fill:#x}");
                    same(&b, 0);
                }
            }
            for cut in 0..enc.len() {
                same(&enc[..cut], 0);
            }
        }
        // overlong and unterminated
        for n in 0..24 {
            let mut b = vec![0x80u8; n];
            same(&b, 0);
            b.push(1);
            same(&b, 0);
            b.extend([0xff; 9]);
            same(&b, 0);
        }
        // random bytes, read from every offset
        let mut s = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        };
        for round in 0..20_000u64 {
            let len = (next() % 40) as usize;
            // continuation bits set on 4, 8, 12 or 15 bytes in 16
            let more = [4, 8, 12, 15][(round % 4) as usize];
            let b: Vec<u8> = (0..len)
                .map(|_| {
                    let r = next();
                    (r as u8 & 0x7f) | if (r >> 8) % 16 < more { 0x80 } else { 0 }
                })
                .collect();
            for at in 0..=len {
                same(&b, at);
            }
        }
        // round trip of a stream
        let vals: Vec<u64> = (0..5000).map(|_| next() >> (next() % 64)).collect();
        let mut b = Vec::new();
        for &v in &vals {
            put(v, &mut b);
        }
        let mut p = 0;
        for &v in &vals {
            assert_eq!(get(&b, &mut p), v);
        }
        assert_eq!(p, b.len());
    }

    #[test]
    fn fc_zero_alloc_lookups_match_reference() {
        let mut words: Vec<String> = vec![
            "".into(),
            "a".into(),
            "aa".into(),
            "ab".into(),
            "berlin".into(),
            "berliner".into(),
            "berlinerstrasse".into(),
            "muenchen".into(),
            "münchen".into(),
            "wien".into(),
            "zürich".into(),
            "東京".into(),
            "東京都".into(),
            "a".repeat(70),
            format!("{}b", "a".repeat(70)),
            format!("{}c", "a".repeat(70)),
        ];
        // span multiple FC_BLOCK boundaries
        for i in 0..2000u32 {
            words.push(format!("blk{i:03}"));
            words.push(format!("blk{i:03}x"));
        }
        words.sort();
        words.dedup();
        let refs: Vec<&str> = words.iter().map(|s| s.as_str()).collect();
        let mut secs = Sections::default();
        secs.begin(Sec::DictData).unwrap();
        let blocks = write_front_coded(&mut secs, &refs).unwrap();
        secs.end();
        let data = &secs.done[0].1;
        let all = Fc { blocks: &blocks, data, len: refs.len() as u32, heads: None };
        let heads = Heads::new(&all);
        for heads in [None, Some(&heads)] {
            let fc = Fc { blocks: &blocks, data, len: refs.len() as u32, heads };
            for (i, &w) in refs.iter().enumerate() {
                assert_eq!(fc.find(w), Some(i as u32), "find({w:?})");
                assert_eq!(fc.lower_bound(w), i as u32, "lower_bound({w:?})");
            }
            for missing in ["!", "aaa", "berl", "berlins", "blk015a", "blk016a", "zz", "東", "zzzz", &"a".repeat(71)] {
                assert_eq!(fc.find(missing), None, "find missing({missing:?})");
                let want = refs.partition_point(|&w| w < missing) as u32;
                assert_eq!(fc.lower_bound(missing), want, "lower_bound missing({missing:?})");
            }
            for pfx in ["", "a", "ber", "blk01", "blk015", "mü", "東京", "zzz", &"a".repeat(70)] {
                let want_lo = refs.iter().position(|w| w.starts_with(pfx)).map(|i| i as u32).unwrap_or_else(|| refs.partition_point(|&w| w < pfx) as u32);
                let want_hi = refs.iter().rposition(|w| w.starts_with(pfx)).map(|i| (i + 1) as u32).unwrap_or(want_lo);
                assert_eq!(fc.prefix_range(pfx), (want_lo, want_hi), "prefix_range({pfx:?})");
            }
        }
    }
}
