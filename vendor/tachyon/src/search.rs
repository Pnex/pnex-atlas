//! One query against one shard.
//!
//! The query's words are each expanded to the dictionary words they may mean: the word itself, the words it
//! begins while it is still being typed, words one or two typos away, words that sound the same. The entries
//! those words name are gathered from the posting lists, each is checked against every word of the query and
//! scored.
//!
//! What keeps this fast, after flea's file search (github.com/thisisgm/flea): a word's letters are one 64-bit
//! mask, so a dictionary word missing more letters than the typos allowed is passed over without an edit
//! distance; the query's words are marked once by their dictionary numbers and an entry is then checked by its
//! word numbers alone, never by its text; entries are numbered by rank, so a word too common to gather in full
//! gives its most important entries first, and the entries around the map's centre cell by cell.
use crate::build::norm_num;
use crate::format::{Masks, Shard, ATYPE, CELL, NONE, PFX_MIN_WORDS, UNIT};
use crate::memo::{Key, Memo};
use crate::scan;
use crate::stage::{self, Stage};
use crate::text;
use crate::world::{ent_atype, Filter};
use std::cell::RefCell;
use std::sync::Arc;

/// Words a query is read with at most (pairs of characters count one each: a Japanese address needs 16).
pub const MAX_WORDS: usize = 16;
/// A word whose entries (by name and by place) take more than this many bytes of posting lists is too common to
/// look at every one of them.
const CAP_BYTES: usize = 16_000;
/// When every word is common, another word's lists are walked up to this many bytes.
const COMMON_WALK: usize = 150_000;
/// Maximum `AdmMem` byte sum for which `Gather` will ever walk a word's `AdmWords` place list (`2 * COMMON_WALK`).
/// `build.rs` prunes oversized country/state words down to the smallest subset exceeding this threshold.
pub(crate) const ADM_WORDS_WALK_CAP: usize = 2 * COMMON_WALK;
/// How many entries of a common word are held as a set to meet another word's entries.
const SET_IDS: usize = 60_000;
/// A word's posting lists are walked in full to meet another word's places up to this many bytes.
const WALK_BYTES: usize = 400_000;
/// A place with at most this many bytes of entries is looked at whole.
const SMALL_PLACE: usize = 6_000;
/// How many entries a query looks at, at most: the most important ones, and those around the centre of the map.
const MAX_CANDIDATES: usize = 6_000;
/// How much a word counts that names the county, state or country an object or a street lies in (a town or a
/// part of a town: 0.7): "Kirchengasse 4, Bruck an der Leitha" is the street in the town, not in its county.
const FAR_ROLE: f32 = 0.4;
const MARKS: usize = 1 << 13;

#[derive(Clone, Debug, Default)]
pub struct Query {
    pub q: String,
    pub lon: Option<f64>,
    pub lat: Option<f64>,
    pub limit: usize,
    /// west, south, east, north
    pub bbox: Option<[f64; 4]>,
    /// false: only the words as typed and what they begin
    pub typos: bool,
    /// the map's zoom (as Photon's `zoom`): how far the view around `lon`, `lat` reaches
    pub zoom: Option<f64>,
    /// optional Photon `osm_tag` / `layer` / `country` filter applied inside search scoring
    pub filter: Option<Arc<Filter>>,
    /// opt-in linear interpolation between bracketing house numbers when an exact number is unmapped
    pub interpolate: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub shard: u16,
    pub ent: u32,
    /// which of the street's house numbers, or NONE
    pub num: u32,
    /// interpolated numeric house number (0 when not interpolated)
    pub interp: u32,
    pub score: f32,
    pub x: i32,
    pub y: i32,
}

impl Hit {
    /// True when this hit represents a house number on a street (exact or interpolated).
    #[inline]
    pub fn is_street_house(&self) -> bool {
        self.num != NONE || self.interp != 0
    }
}

// the dictionary words of this query, by word number: how well each query word means it
struct Marks {
    key: Vec<u32>,
    /// 16-bit epoch stamps (16 KB total, fits in L1 cache; misses never touch `key`)
    stamp: Vec<u16>,
    /// active query-word bitmask per slot (16 KB; skips scanning inactive words in `row`)
    mask: Vec<u16>,
    /// 2048-bit L1-resident bit-filter: rejects >95% of non-matching candidate tokens in ~1 ns
    bloom: [u64; 32],
    row: Vec<[f32; MAX_WORDS]>,
    epoch: u16,
    used: usize,
}
impl Marks {
    fn new() -> Marks {
        Marks {
            key: vec![0; MARKS],
            stamp: vec![0; MARKS],
            mask: vec![0; MARKS],
            bloom: [0; 32],
            row: vec![[0.0; MAX_WORDS]; MARKS],
            epoch: 0,
            used: 0,
        }
    }
    fn clear(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        if self.epoch == 0 {
            self.stamp.fill(0);
            self.epoch = 1;
        }
        self.bloom = [0; 32];
        self.used = 0;
    }
    #[inline(always)]
    fn slot(&self, id: u32, h: u32) -> (usize, bool) {
        let mut i = (h >> 19) as usize & (MARKS - 1);
        let ep = self.epoch;
        loop {
            if self.stamp[i] != ep {
                return (i, false);
            }
            if self.key[i] == id {
                return (i, true);
            }
            i = (i + 1) & (MARKS - 1);
        }
    }
    fn add(&mut self, id: u32, word: usize, score: f32) -> bool {
        let h = id.wrapping_mul(0x9E37_79B1);
        let (i, found) = self.slot(id, h);
        if !found {
            if self.used >= MARKS / 2 {
                return false;
            }
            self.used += 1;
            self.stamp[i] = self.epoch;
            self.key[i] = id;
            self.mask[i] = 0;
            let b = (h >> 21) as usize & 2047;
            self.bloom[b >> 6] |= 1u64 << (b & 63);
            self.row[i] = [0.0; MAX_WORDS];
        }
        if score > 0.0 {
            self.mask[i] |= 1u16 << word;
            let r = &mut self.row[i][word];
            *r = r.max(score);
        }
        true
    }
    #[inline(always)]
    fn get(&self, id: u32) -> Option<(u16, &[f32; MAX_WORDS])> {
        let h = id.wrapping_mul(0x9E37_79B1);
        let b = (h >> 21) as usize & 2047;
        if (self.bloom[b >> 6] & (1u64 << (b & 63))) == 0 {
            return None;
        }
        let (i, found) = self.slot(id, h);
        found.then(|| (self.mask[i], &self.row[i]))
    }
}
// a set of entry numbers, emptied by raising a counter
struct IdSet {
    key: Vec<u32>,
    /// 16-bit epoch stamps (256 KB vs 512 KB u32; 32 stamps per cache line, misses never touch `key`)
    stamp: Vec<u16>,
    epoch: u16,
    used: usize,
}
const SET: usize = 1 << 17;
const SET_MAX: usize = SET - SET / 4;
impl IdSet {
    fn new() -> IdSet {
        IdSet { key: vec![0; SET], stamp: vec![0; SET], epoch: 0, used: 0 }
    }
    fn clear(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        if self.epoch == 0 {
            self.stamp.fill(0);
            self.epoch = 1;
        }
        self.used = 0;
    }
    #[inline(always)]
    fn slot(&self, id: u32) -> (usize, bool) {
        let mut i = (id.wrapping_mul(0x9E37_79B1) >> 15) as usize & (SET - 1);
        let ep = self.epoch;
        loop {
            if self.stamp[i] != ep {
                return (i, false);
            }
            if self.key[i] == id {
                return (i, true);
            }
            i = (i + 1) & (SET - 1);
        }
    }
    #[inline]
    fn add(&mut self, id: u32) {
        if self.used >= SET_MAX {
            return;
        }
        let (i, found) = self.slot(id);
        if !found {
            self.stamp[i] = self.epoch;
            self.key[i] = id;
            self.used += 1;
        }
    }
    #[inline(always)]
    fn has(&self, id: u32) -> bool {
        self.slot(id).1
    }
}
const ADM_CACHE: usize = 512;
#[derive(Clone, Copy)]
struct AdmMeta {
    stamp: u16,
    nb_mask: u16,
    fb_mask: u16,
    near_exact: u16,
    all_exact: u16,
    _pad: u16,
    adm: u32,
}
impl Default for AdmMeta {
    fn default() -> Self {
        AdmMeta { stamp: 0, nb_mask: 0, fb_mask: 0, near_exact: 0, all_exact: 0, _pad: 0, adm: NONE }
    }
}
#[derive(Clone, Copy)]
struct AdmScores {
    nb: [f32; MAX_WORDS],
    fb: [f32; MAX_WORDS],
}
impl Default for AdmScores {
    fn default() -> Self {
        AdmScores { nb: [0.0; MAX_WORDS], fb: [0.0; MAX_WORDS] }
    }
}
const CLS_CACHE_CAP: usize = 4096;
struct ClsCache {
    stamp: Vec<u16>,
    any: Vec<u8>,
    cm: Vec<u32>,
    cb: Vec<[f32; MAX_WORDS]>,
    epoch: u16,
}
impl ClsCache {
    fn new() -> ClsCache {
        ClsCache { stamp: Vec::new(), any: Vec::new(), cm: Vec::new(), cb: Vec::new(), epoch: 0 }
    }
    fn reset(&mut self, n: usize) {
        let cap = n.min(CLS_CACHE_CAP);
        if self.stamp.len() < cap {
            self.stamp.resize(cap, 0);
            self.any.resize(cap, 0);
            self.cm.resize(cap, 0);
            self.cb.resize(cap, [0.0; MAX_WORDS]);
        }
        self.epoch = self.epoch.wrapping_add(1);
        if self.epoch == 0 {
            self.stamp.fill(0);
            self.epoch = 1;
        }
    }
}
struct AdmCache {
    /// 8 KB L1-resident metadata table; misses and non-matching towns never load `scores`
    meta: Vec<AdmMeta>,
    scores: Vec<AdmScores>,
    epoch: u16,
}
impl AdmCache {
    fn new() -> AdmCache {
        AdmCache { meta: vec![AdmMeta::default(); ADM_CACHE], scores: vec![AdmScores::default(); ADM_CACHE], epoch: 0 }
    }
    fn reset(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        if self.epoch == 0 {
            for m in &mut self.meta {
                m.stamp = 0;
            }
            self.epoch = 1;
        }
    }
}
type PostcodeMap = std::collections::HashMap<u32, String, std::hash::BuildHasherDefault<crate::memo::Fx>>;
struct Scratch {
    marks: Marks,
    set: IdSet,
    cands: Vec<u32>,
    near: Vec<u32>,
    /// (hit, name, kind, class tier)
    hits: Vec<(Hit, u32, u8, i8)>,
    postcodes: PostcodeMap,
    class_ok: Vec<u8>,
    cls_cache: ClsCache,
    adm_cache: AdmCache,
}
impl Scratch {
    fn new() -> Scratch {
        Scratch {
            marks: Marks::new(),
            set: IdSet::new(),
            cands: Vec::with_capacity(2048),
            near: Vec::with_capacity(512),
            hits: Vec::with_capacity(256),
            postcodes: Default::default(),
            class_ok: Vec::new(),
            cls_cache: ClsCache::new(),
            adm_cache: AdmCache::new(),
        }
    }
}
thread_local! {
    static TRACE: bool = std::env::var_os("TACHYON_TRACE").is_some() || std::env::var_os("ORTOLAN_TRACE").is_some();
    static SCRATCH: RefCell<Scratch> = RefCell::new(Scratch::new());
}

/// What a typed word may mean in a shard's dictionary.
#[derive(Default)]
pub struct Expansion {
    /// (word number, how well), the best first
    pub(crate) ids: Vec<(u32, f32)>,
    /// the words it begins, as a range of word numbers
    pub(crate) range: (u32, u32),
    pub(crate) chars: f32,
    pub(crate) bytes: usize,
    /// the place tuples the word names
    pub(crate) places: Vec<u32>,
    pub(crate) place_bytes: usize,
}

/// An expansion as one query uses it: the words the query's marks could hold, of the expansion (perhaps
/// remembered and shared).
struct Ex {
    x: Arc<Expansion>,
    ids: Vec<(u32, f32)>,
}
impl std::ops::Deref for Ex {
    type Target = Expansion;
    fn deref(&self) -> &Expansion {
        &self.x
    }
}

/// Score of a prefix of `typed` characters on a word of `len`: by coverage up to 5 characters, close to exact
/// (below 0.999) from 10, blended between.
fn prefix_score(typed: f32, len: f32) -> f32 {
    let r = typed / len;
    let short = 0.55 + 0.4 * r;
    let long = 0.85 + 0.12 * r;
    let t = ((typed - 5.0) / 5.0).clamp(0.0, 1.0);
    short + t * (long - short)
}

/// `strict`: in a query of several words, a word that is in use as typed is left as typed.
fn expand(s: &Shard, w: &str, prefix: bool, typos: bool, strict: bool) -> Expansion {
    let t_all = std::time::Instant::now();
    let x = expand_inner(s, w, prefix, typos, strict);
    stage::add(Stage::Expand, t_all);
    x
}

fn expand_inner(s: &Shard, w: &str, prefix: bool, typos: bool, strict: bool) -> Expansion {
    let dict = s.dict();
    let mut x = Expansion { chars: w.chars().count() as f32, ..Default::default() };
    let nchars = x.chars as usize;
    let exact = dict.find(w);
    if let Some(i) = exact {
        x.ids.push((i, 1.0));
    }
    let langs = s.effective_langs();
    if let Some(alt) = text::directional_alt(w, langs) {
        if let Some(i) = dict.find(alt) {
            x.ids.push((i, 0.999));
        }
    }
    if prefix {
        x.range = dict.prefix_range(w);
        for alt in text::prefix_alts(w, langs) {
            if let Some(i) = dict.find(alt) {
                x.ids.push((i, 0.9));
            }
        }
        // Keep literal prefix matching intact when a live trailing token is also a short->long street abbreviation
        // (e.g. `7000 Ch` -> `Chur`, `01067 Dr` -> `Dresden`), while still matching non-prefix expansions (`Wien Hbf`
        // -> `Hauptbahnhof`, `3100 St` -> `Sankt Pölten`) and multi-word street kinds (`Mariahilfer Str`).
        if let Some(long) = text::short_abbr_expansion(w, langs) {
            if !long.starts_with(w) || strict {
                if let Some(i) = dict.find(&long) {
                    x.ids.push((i, 0.95));
                }
            }
        }
        let syn_target = text::synonym_of(w, &s.meta.synonyms);
        if syn_target != w && (!syn_target.starts_with(w) || strict) {
            if let Some(i) = dict.find(syn_target) {
                x.ids.push((i, 0.95));
            }
        }
    }
    // (a common word typed in full, "Straße", "Wien": its typos would add only other common words, and the scan
    // costs the most of all; a rarer word, even one that exists, "Stefansplatz", still gets them)
    let common = exact.is_some_and(|i| s.post_bytes(i, i + 1) > if strict { 300 } else { 4000 });
    let first = w.chars().next().unwrap();
    if typos && nchars >= 4 && !first.is_numeric() && !common {
        let maxd = if nchars <= 7 { 1 } else { 2 };
        let qm = text::mask(w);
        let qm_folded = text::fold_mask(qm) as u64;
        let qp = text::pairs(w);
        let (masks, lens, pairs) = (s.masks(), s.lens(), s.pairs());
        let (lo, hi) = dict.prefix_range(&w[..first.len_utf8()]);
        let mut buf = String::new();
        let t_scan = std::time::Instant::now();
        // (the lengths first: a byte a word, and most words are too short or too long; then the letters and the
        // pairs: a word of the same letters in another order passes the letters, the pairs and the distance decide)
        let (lo_len, hi_len) = (nchars.saturating_sub(maxd) as u8, (nchars + maxd).min(255) as u8);
        let mut passed: Vec<u32> = Vec::new();
        s.will_need_scan(lo, hi);
        match masks {
            Masks::Wide(m) => scan::typo(lens, m, pairs, lo as usize, hi as usize, lo_len, hi_len, qm, qp, maxd, &mut passed),
            Masks::Folded(m) => scan::typo(lens, m, pairs, lo as usize, hi as usize, lo_len, hi_len, qm_folded, qp, maxd, &mut passed),
        }
        s.will_need_words(&passed);
        dict.walk(&passed, &mut buf, |i, word| {
            if let Some(d) = text::word_distance(w, word, maxd) {
                if d > 0 {
                    x.ids.push((i, 0.85 - 0.15 * d as f32));
                }
            }
        });
        stage::add(Stage::Typo, t_scan);
        // a typo in what is still being typed: a word whose beginning is one typo away
        let t_scan = std::time::Instant::now();
        if prefix && nchars >= 5 {
            let second = first.len_utf8() + w[first.len_utf8()..].chars().next().map_or(0, char::len_utf8);
            let (lo, hi) = dict.prefix_range(&w[..second]);
            if hi - lo <= 200_000 {
                let longer = nchars.min(254) as u8;
                passed.clear();
                match masks {
                    Masks::Wide(m) => scan::prefix(lens, m, pairs, lo as usize, hi as usize, longer, qm, qp, &mut passed),
                    Masks::Folded(m) => scan::prefix(lens, m, pairs, lo as usize, hi as usize, longer, qm_folded, qp, &mut passed),
                }
                dict.walk(&passed, &mut buf, |i, word| {
                    let cut = word.char_indices().nth(nchars).map_or(word.len(), |c| c.0);
                    let head = &word[..cut];
                    // (the last letter typed is taken as right: a typo there is every word that begins like
                    // the letters before it)
                    if head != w && head.chars().next_back() == w.chars().next_back() && text::word_distance(w, head, 1).is_some() {
                        x.ids.push((i, 0.5));
                    }
                });
            }
            stage::add(Stage::TypoPrefix, t_scan);
        }
        let t_scan = std::time::Instant::now();
        // the same sound, only for a word that is not itself in the dictionary: "Weiringergasse" is the
        // Weyringergasse, "Daliastraße" the Thaliastraße (a first letter wrong, which the typos above never
        // reach), but "Mödling" stays Mödling and does not become Meidling
        if s.meta.langs & text::DE != 0 && exact.is_none() && w.bytes().all(|b| b.is_ascii_lowercase()) {
            let code = text::koeln(w);
            if code.len() >= 3 {
                let mut same = Vec::new();
                s.phon(text::code_hash(&code), |i| same.push(i));
                if same.len() <= 400 {
                    for i in same {
                        if text::koeln(dict.get(i, &mut buf)) == code {
                            x.ids.push((i, 0.55));
                        }
                    }
                }
            }
            stage::add(Stage::Sounds, t_scan);
        }
    }
    x.ids.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)));
    x.ids.dedup_by_key(|x| x.0);
    if x.ids.len() > 600 {
        x.ids.sort_by(|a, b| b.1.total_cmp(&a.1));
        x.ids.truncate(600);
    }
    x.bytes = x.ids.iter().map(|&(i, _)| s.post_bytes(i, i + 1)).sum::<usize>() + s.post_bytes(x.range.0, x.range.1);
    // (the best first, should there be more than a query's marks hold; a stable sort, so equals stay in word order)
    x.ids.sort_by(|a, b| b.1.total_cmp(&a.1));
    // the places it names: a town, a district, a county
    let begun = s.adm_with(x.range.0, x.range.1);
    if begun.len() > 4096 {
        x.place_bytes = usize::MAX / 4;
    } else {
        x.places.extend(begun.iter().map(|&p| p as u32));
        for &(i, _) in &x.ids {
            x.places.extend(s.adm_with(i, i + 1).iter().map(|&p| p as u32));
        }
        x.places.sort_unstable();
        x.places.dedup();
        s.will_need_adms(&x.places);
        x.place_bytes = x.places.iter().map(|&a| s.adm_member_bytes(a)).sum();
    }
    x
}

/// The entries of a set that lie around a point: cell by cell outwards until there are enough.
fn around(s: &Shard, lon: f64, lat: f64, set: &IdSet, cands: &mut Vec<u32>) {
    let (cx, cy) = (((lon * UNIT) as i32).div_euclid(CELL), ((lat * UNIT) as i32).div_euclid(CELL));
    let grid = s.grid_view();
    let start = cands.len();
    grid.cell(cx, cy, |id| {
        if set.has(id) {
            cands.push(id);
        }
    });
    if cands.len() - start >= 300 {
        return;
    }
    for r in 1..=15i32 {
        // Left and right vertical columns of ring `r` are contiguous in `GridKeys` (1 binary search each).
        let mut push = |id: u32| {
            if set.has(id) {
                cands.push(id);
            }
        };
        grid.col_range(cx - r, cy - r, cy + r, &mut push);
        grid.col_range(cx + r, cy - r, cy + r, &mut push);
        for dx in (-r + 1)..r {
            grid.cell(cx + dx, cy - r, &mut push);
            grid.cell(cx + dx, cy + r, &mut push);
        }
        if cands.len() - start >= 300 {
            return;
        }
    }
}

/// Entries inside a bounding box: for boxes up to 256 grid cells, walk the cells directly and match
/// against `set` (or accept cell entries up to a cap if `set` overflowed on a tiny box); for larger
/// boxes, fall back to `around` at the map centre or box centre.
fn in_bbox(s: &Shard, b: [f64; 4], center: Option<(f64, f64)>, set: &IdSet, complete: bool, cands: &mut Vec<u32>) {
    let x0 = ((b[0] * UNIT).floor() as i32).div_euclid(CELL);
    let x1 = ((b[2] * UNIT).ceil() as i32).div_euclid(CELL);
    let y0 = ((b[1] * UNIT).floor() as i32).div_euclid(CELL);
    let y1 = ((b[3] * UNIT).ceil() as i32).div_euclid(CELL);
    let nx = (x1 - x0 + 1).max(0) as u64;
    let ny = (y1 - y0 + 1).max(0) as u64;
    let cells = nx.saturating_mul(ny);
    if cells > 256 {
        let (lon, lat) = center.unwrap_or(((b[0] + b[2]) * 0.5, (b[1] + b[3]) * 0.5));
        around(s, lon, lat, set, cands);
        return;
    }
    let scan_all = !complete && cells <= 9;
    let cap = if scan_all { 4000 } else { 1000 };
    let grid = s.grid_view();
    let mut found = 0usize;
    for cx in x0..=x1 {
        grid.col_range(cx, y0, y1, |id| {
            if found < cap && (scan_all || set.has(id)) {
                cands.push(id);
                found += 1;
            }
        });
        if found >= cap {
            return;
        }
    }
}

fn eq_norm_num(raw: &str, norm: &str) -> bool {
    raw.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).eq(norm.chars())
}

fn in_range(rest: &str, a: u32, n: u32) -> bool {
    let Some(b) = rest.strip_prefix('-') else { return false };
    let b = b.trim_start();
    let end = b.bytes().take_while(u8::is_ascii_digit).count();
    if end == 0 {
        return false;
    }
    match b[..end].parse::<u32>() {
        Ok(b) => a <= n && n <= b && ((n - a).is_multiple_of(2) || n == b),
        Err(_) => false,
    }
}

#[inline]
pub fn metres(lon1: f64, lat1: f64, lon2: f64, lat2: f64) -> f64 {
    let mut dlon = lon1 - lon2;
    if dlon.abs() > 360.0 {
        dlon %= 360.0;
    }
    if dlon > 180.0 {
        dlon -= 360.0;
    } else if dlon < -180.0 {
        dlon += 360.0;
    }
    let dx = dlon * 111_320.0 * lat1.to_radians().cos();
    let dy = (lat1 - lat2) * 110_540.0;
    (dx * dx + dy * dy).sqrt()
}

/// Fast planar distance when `kx = 111_320.0 * lat1.to_radians().cos()` is already precomputed for a query.
#[inline(always)]
fn metres_kx(lon1: f64, lat1: f64, lon2: f64, lat2: f64, kx: f64) -> f64 {
    let mut dlon = lon1 - lon2;
    if dlon > 180.0 {
        dlon -= 360.0;
    } else if dlon < -180.0 {
        dlon += 360.0;
    }
    let dx = dlon * kx;
    let dy = (lat1 - lat2) * 110_540.0;
    (dx * dx + dy * dy).sqrt()
}

/// The best entries of one shard for a query. `shard` is only written into the hits.
pub fn search(s: &Shard, shard: u16, p: &Query) -> Vec<Hit> {
    search_full(s, shard, p).0
}

/// The best entries of one shard, and whether one of them has every word of the query (as typed, or with
/// typos when they are tried).
pub fn search_full(s: &Shard, shard: u16, p: &Query) -> (Vec<Hit>, bool) {
    search_memo(s, shard, p, None)
}

/// `search_full` with the expansions of its words remembered in `memo` (the same answers).
pub fn search_memo(s: &Shard, shard: u16, p: &Query, memo: Option<&Memo>) -> (Vec<Hit>, bool) {
    let (h, f, _) = search_typed(s, shard, p, memo);
    (h, f)
}

/// `search_memo`, and whether an answer with every word was found with the words as typed (two words or more,
/// no typo needed).
pub fn search_typed(s: &Shard, shard: u16, p: &Query, memo: Option<&Memo>) -> (Vec<Hit>, bool, bool) {
    let t = std::time::Instant::now();
    let out = search_shard(s, shard, p, memo.filter(|m| m.enabled()));
    stage::add(Stage::Shard, t);
    out
}

type WordsEntry = (u64, std::rc::Rc<Vec<String>>, Option<usize>);
struct WordsSlot {
    q: String,
    comma_at: Option<usize>,
    preserve_last: bool,
    entries: Vec<WordsEntry>,
}
struct WordsCache {
    slots: Vec<WordsSlot>,
    next: usize,
}
struct ParsedCache {
    q: String,
    slots: [Option<std::rc::Rc<text::Parsed>>; text::PostcodeMode::COUNT],
}

thread_local! {
    /// Cached word splits for the active query: holds up to 4 inputs so `p.q` and `parsed.text`
    /// do not evict each other across shards of a multi-shard query.
    static WORDS: RefCell<WordsCache> = const { RefCell::new(WordsCache { slots: Vec::new(), next: 0 }) };
    static PARSED: RefCell<ParsedCache> = const { RefCell::new(ParsedCache { q: String::new(), slots: [const { None }; text::PostcodeMode::COUNT] }) };
}

/// `text::parse_for`, remembered for the last query of this thread.
pub fn parse_of(q: &str, mode: text::PostcodeMode) -> std::rc::Rc<text::Parsed> {
    PARSED.with(|c| {
        let mut c = c.borrow_mut();
        if c.q != q || c.q.is_empty() {
            c.q.clear();
            c.q.push_str(q);
            c.slots = [const { None }; text::PostcodeMode::COUNT];
        }
        c.slots[mode as usize]
            .get_or_insert_with(|| std::rc::Rc::new(text::parse_for(q, mode)))
            .clone()
    })
}

fn words_cached(q: &str, comma_at: Option<usize>, langs: u64, preserve_last: bool) -> (std::rc::Rc<Vec<String>>, Option<usize>) {
    const CAP: usize = 4;
    WORDS.with(|c| {
        let mut c = c.borrow_mut();
        if let Some(slot) = c.slots.iter_mut().find(|s| s.q == q && s.comma_at == comma_at && s.preserve_last == preserve_last) {
            if let Some((_, w, cw)) = slot.entries.iter().find(|x| x.0 == langs) {
                return (w.clone(), *cw);
            }
            let (w, cw) = split_words_at(q, comma_at, langs, preserve_last);
            let w = std::rc::Rc::new(w);
            slot.entries.push((langs, w.clone(), cw));
            return (w, cw);
        }
        let (w, cw) = split_words_at(q, comma_at, langs, preserve_last);
        let w = std::rc::Rc::new(w);
        if c.slots.len() < CAP {
            c.slots.push(WordsSlot { q: q.to_string(), comma_at, preserve_last, entries: vec![(langs, w.clone(), cw)] });
        } else {
            let idx = c.next % CAP;
            c.next = (idx + 1) % CAP;
            let slot = &mut c.slots[idx];
            slot.q.clear();
            slot.q.push_str(q);
            slot.comma_at = comma_at;
            slot.preserve_last = preserve_last;
            slot.entries.clear();
            slot.entries.push((langs, w.clone(), cw));
        }
        (w, cw)
    })
}

fn split_words_at(q: &str, comma_at: Option<usize>, langs: u64, preserve_last: bool) -> (Vec<String>, Option<usize>) {
    match comma_at {
        Some(at) => {
            let tail = text::words_query(&q[at..], langs, preserve_last);
            let mut w = text::words_query(&q[..at], langs, preserve_last && tail.is_empty());
            let cw = w.len();
            w.extend(tail);
            (w, Some(cw))
        }
        None => (text::words_query(q, langs, preserve_last), None),
    }
}

/// `text::words`, remembered for the current query of this thread.
pub fn words_of(q: &str, langs: u64) -> std::rc::Rc<Vec<String>> {
    words_cached(q, None, langs, false).0
}

/// Like `words_of`, keeping a live trailing prefix unexpanded across short->long abbreviations when `preserve_last` is true.
pub fn words_query_of(q: &str, langs: u64, preserve_last: bool) -> std::rc::Rc<Vec<String>> {
    words_cached(q, None, langs, preserve_last).0
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SplitMode {
    /// Split compound words only when every resulting token exists in `s`'s dictionary (allowing a prefix on
    /// the last token when `last_text` is true). Skips typo queries in ~100 ns with zero wasted search passes.
    Exact,
    /// Split only words absent from `s`'s dictionary, used as a fast fallback after a typo scan still failed.
    UnknownOnly,
}

fn word_in_dict(dict: crate::format::Fc<'_>, w: &str, prefix: bool) -> bool {
    if prefix {
        let (a, b) = dict.prefix_range(w);
        b > a
    } else {
        dict.find(w).is_some()
    }
}

/// Splits compound German/Dutch street words inside a multi-word query (e.g. `["maria", "theresienstrasse"]`
/// -> `["maria", "theresien", "strasse"]`) so half-hyphenated queries match hyphenated street names without
/// changing the shard format.
fn split_compound_words<'a>(
    s: &Shard,
    words: &[&'a str],
    langs: u64,
    after_comma_mask: u32,
    last_text: bool,
    mode: SplitMode,
) -> Option<(Vec<&'a str>, u32)> {
    if words.len() < 2 || langs & (text::DE | text::NL) == 0 {
        return None;
    }
    let nt = words.len();
    // Fast pre-check: avoid touching the dictionary unless at least one word has a splittable street suffix.
    if !words.iter().any(|&w| text::split_suffix(w, langs).is_some()) {
        return None;
    }
    let dict = s.dict();
    let mut parts: [Option<(&'a str, &'static str)>; MAX_WORDS] = [None; MAX_WORDS];
    let mut extra = 0usize;
    for (i, &w) in words.iter().enumerate() {
        let is_last = last_text && i + 1 == nt;
        match mode {
            SplitMode::Exact => {
                if let Some((stem, suffix)) = text::split_suffix(w, langs) {
                    if dict.find(stem).is_some() && word_in_dict(dict, suffix, is_last) {
                        parts[i] = Some((stem, suffix));
                        extra += 1;
                        continue;
                    }
                }
                if !word_in_dict(dict, w, is_last) {
                    return None;
                }
            }
            SplitMode::UnknownOnly => {
                if !word_in_dict(dict, w, is_last) {
                    if let Some((stem, suffix)) = text::split_suffix(w, langs) {
                        parts[i] = Some((stem, suffix));
                        extra += 1;
                    } else {
                        // Another non-splittable word is also absent from this shard (e.g. a foreign city in
                        // World search): skip the fallback typo pass on irrelevant shards.
                        return None;
                    }
                }
            }
        }
    }
    if extra == 0 || nt + extra > MAX_WORDS {
        return None;
    }
    let mut out = Vec::with_capacity(nt + extra);
    let mut mask = 0u32;
    for (i, &w) in words.iter().enumerate() {
        let after = i < 32 && (after_comma_mask & (1 << i)) != 0;
        if let Some((stem, suffix)) = parts[i] {
            if after && out.len() < 32 {
                mask |= 1 << out.len();
            }
            out.push(stem);
            if after && out.len() < 32 {
                mask |= 1 << out.len();
            }
            out.push(suffix);
        } else {
            if after && out.len() < 32 {
                mask |= 1 << out.len();
            }
            out.push(w);
        }
    }
    Some((out, mask))
}

fn merge_split_hits(base: &mut Vec<Hit>, extra: Vec<Hit>, limit: usize) {
    for mut h in extra {
        h.score -= 0.02;
        if let Some(ex) = base.iter_mut().find(|x| x.ent == h.ent && x.num == h.num) {
            if h.score > ex.score {
                ex.score = h.score;
            }
        } else {
            base.push(h);
        }
    }
    base.sort_by(|a, b| b.score.total_cmp(&a.score));
    base.truncate(limit);
}

/// On a full exact hit without house numbers, only consider a split pass when a trailing word (`words[1..]`,
/// e.g. `"Maria Theresienstraße"`) is a splittable compound whose stem exists in `s`, and either the top hit is
/// weak (`score < 4.0`) or only a single rare street matched (`hits.len() == 1 && post_bytes < 64`). Normal
/// `<street> <city>` queries have their compound at `words[0]` and return `false` without touching the dictionary.
fn should_merge_full_split(s: &Shard, words: &[&str], hits: &[Hit], langs: u64) -> bool {
    if hits.len() > 2 || langs & (text::DE | text::NL) == 0 || words.len() < 2 {
        return false;
    }
    let weak = hits.first().is_none_or(|h| h.score < 4.0);
    if !weak && hits.len() > 1 {
        return false;
    }
    let mut dict_opt = None;
    for &w in &words[1..] {
        let Some((stem, _)) = text::split_suffix(w, langs) else {
            continue;
        };
        let dict = *dict_opt.get_or_insert_with(|| s.dict());
        if dict.find(stem).is_none() {
            continue;
        }
        if weak || dict.find(w).is_none_or(|id| s.post_bytes(id, id + 1) < 64) {
            return true;
        }
    }
    false
}

/// Drops German abbreviated place prepositions (`Limburg a d Lahn`, `Bad Homburg v d Hoehe`, `Au i d Hallertau`,
/// `Altdorf b. Nuernberg`, `Gmund a. Tegernsee`), post-comma city-qualifier prepositions (`Wesel am Rhein`,
/// `Bad Wildbad im Schwarzwald`), and municipal spa/resort prefixes (`Kurort Oybin`, `Ostseebad Boltenhagen`)
/// in multi-word queries so streets inside those towns are not rejected or outscored by city nodes / POIs that
/// happen to repeat the abbreviation literally. Zero allocations when no trigger word is present.
fn strip_de_place_qualifiers(words: &mut Vec<&str>, after_comma_mask: &mut u32) {
    let n = words.len();
    if n < 3 {
        return;
    }
    let is_spa = |w: &str| {
        matches!(
            w,
            "kurort" | "luftkurort" | "ostseebad" | "nordseebad" | "seebad" | "heilbad" | "kneippkurort"
        )
    };
    let is_post_prep = |w: &str| {
        matches!(w, "a" | "b" | "i" | "am" | "an" | "im" | "in" | "der" | "dem" | "den" | "vor" | "bei" | "auf")
    };
    // Fast pre-check so normal German queries return in ~10 ns without touching anything.
    let mut maybe = false;
    for &w in words.iter() {
        if w.len() <= 3 && matches!(w, "a" | "b" | "d" | "i" | "v" | "am" | "an" | "im" | "in" | "der" | "dem" | "den" | "vor" | "bei" | "auf")
            || is_spa(w)
        {
            maybe = true;
            break;
        }
    }
    if !maybe {
        return;
    }
    let mask = *after_comma_mask;
    let after = |i: usize| i < 32 && (mask & (1 << i)) != 0;
    let mut drop = [false; MAX_WORDS];
    let mut dropped = 0usize;
    let mut i = 0;
    while i < n {
        // Two-token abbreviated German place prepositions ("a d", "v d", "i d") between words: works with or
        // without a comma ("Limburg a d Lahn", "Bad Homburg v d Hoehe", "Au i d Hallertau", "Wörth a.d.Isar").
        if n >= 4 && i > 0 && i + 2 < n && matches!((words[i], words[i + 1]), ("a" | "v" | "i", "d")) {
            drop[i] = true;
            drop[i + 1] = true;
            dropped += 2;
            i += 2;
            continue;
        }
        // Municipal spa/resort prefixes before a town name ("Hauptstr., 02797 Kurort Oybin",
        // "Ostseeallee, 23946 Ostseebad Boltenhagen"): keep if the query only names the town itself (`n < 3`).
        if is_spa(words[i]) && i + 1 < n && (after(i) || i > 0) {
            drop[i] = true;
            dropped += 1;
            i += 1;
            continue;
        }
        // Prepositions strictly between two post-comma place words ("Wesel am Rhein", "Altdorf b. Nuernberg",
        // "Gmund a. Tegernsee", "Bad Wildbad im Schwarzwald"): never triggers on street prefixes like
        // "Wien, Am Graben" because `i - 1` is before the comma.
        if i > 0 && i + 1 < n && after(i - 1) && after(i) && after(i + 1) && is_post_prep(words[i]) {
            drop[i] = true;
            dropped += 1;
        }
        i += 1;
    }
    if dropped == 0 || n - dropped < 2 {
        return;
    }
    let mut new_mask = 0u32;
    let mut out_idx = 0usize;
    for idx in 0..n {
        if drop[idx] {
            continue;
        }
        if after(idx) && out_idx < 32 {
            new_mask |= 1 << out_idx;
        }
        words[out_idx] = words[idx];
        out_idx += 1;
    }
    words.truncate(out_idx);
    *after_comma_mask = new_mask;
}

fn search_shard(s: &Shard, shard: u16, p: &Query, memo: Option<&Memo>) -> (Vec<Hit>, bool, bool) {
    let langs = s.effective_langs();
    let all = words_of(&p.q, langs);
    if all.is_empty() || s.n_ents == 0 {
        return (vec![], false, false);
    }
    let digit = |w: &str| w.as_bytes()[0].is_ascii_digit();
    let mut last_text = !digit(all.last().unwrap());
    // House numbers are read from the query as typed, so "4/2" and "12-14" stay one house number: its digits and
    // letters, and how many of them are the leading number. A number inside a name ("国道266号", "US-101") is a
    // word of the text like any other.
    let parsed = parse_of(&p.q, text::PostcodeMode::from_cc(&s.meta.cc));
    let mut nums: Vec<(String, usize)> = parsed.nums.iter().take(32).cloned().collect();
    let preserve_last = last_text && !p.q.trim_end().ends_with('.');
    let (text, comma_word) = words_cached(&parsed.text, parsed.comma_at, langs, preserve_last);
    let syn = &s.meta.synonyms;
    let n_text = text.len().min(MAX_WORDS);
    let mut words: Vec<&str> = text
        .iter()
        .take(n_text)
        .enumerate()
        .map(|(i, w)| if preserve_last && i + 1 == n_text { w.as_str() } else { text::synonym_of(w.as_str(), syn) })
        .collect();
    let mut after_comma_mask: u32 = 0;
    if words.is_empty() {
        // only numbers: a postcode, or a name that is a number; allow prefix autocomplete on the last token
        words = all.iter().take(MAX_WORDS).map(|w| text::synonym_of(w.as_str(), syn)).collect();
        nums.clear();
        last_text = true;
    } else if let Some(cw) = comma_word {
        for i in cw..words.len().min(32) {
            after_comma_mask |= 1 << i;
        }
    }
    if langs & text::DE != 0 && words.len() >= 3 {
        strip_de_place_qualifiers(&mut words, &mut after_comma_mask);
    }
    SCRATCH.with(|m| {
        let sc = &mut *m.borrow_mut();
        // Most queries are spelled right. From two words on, the words are first taken as typed; only when no
        // entry has all of them are typos and sounds tried.
        if words.len() >= 2 && p.typos {
            let (mut hits, full, kind_full) = run(s, shard, p, &words, &nums, after_comma_mask, last_text, false, true, None, sc, memo);
            if full {
                if nums.is_empty() && should_merge_full_split(s, &words, &hits, langs) {
                    if let Some((sw, smask)) =
                        split_compound_words(s, &words, langs, after_comma_mask, last_text, SplitMode::Exact)
                    {
                        let (shits, sfull, _) = run(s, shard, p, &sw, &nums, smask, last_text, false, true, None, sc, memo);
                        if sfull && !shits.is_empty() {
                            merge_split_hits(&mut hits, shits, p.limit);
                        }
                    }
                }
                return (hits, true, true);
            }
            let mut kind_best = kind_full.then_some(hits);
            // Before falling back to typo scans, try splitting compound street words when every resulting token
            // exists in the shard ("Franz Josefskai", "Kurt Schumacherstraße", "Sankt Veitgasse"): exact hits
            // here are both more accurate and faster than a typo scan.
            if let Some((sw, smask)) =
                split_compound_words(s, &words, langs, after_comma_mask, last_text, SplitMode::Exact)
            {
                let (shits, sfull, skind_full) = run(s, shard, p, &sw, &nums, smask, last_text, false, true, None, sc, memo);
                if sfull {
                    return (shits, true, true);
                }
                if skind_full && kind_best.is_none() {
                    kind_best = Some(shits);
                }
            }
            if let Some(khits) = kind_best {
                return (khits, false, false);
            }
        }
        let (mut hits, mut full, mut kind_full) =
            run(s, shard, p, &words, &nums, after_comma_mask, last_text, p.typos, false, None, sc, memo);
        if words.len() >= 2 {
            if full && !p.typos && nums.is_empty() && should_merge_full_split(s, &words, &hits, langs) {
                if let Some((sw, smask)) =
                    split_compound_words(s, &words, langs, after_comma_mask, last_text, SplitMode::Exact)
                {
                    let (shits, sfull, _) = run(s, shard, p, &sw, &nums, smask, last_text, false, false, None, sc, memo);
                    if sfull && !shits.is_empty() {
                        merge_split_hits(&mut hits, shits, p.limit);
                    }
                }
            } else if !full {
                let mode = if !p.typos { SplitMode::Exact } else { SplitMode::UnknownOnly };
                if let Some((sw, smask)) = split_compound_words(s, &words, langs, after_comma_mask, last_text, mode) {
                    let (shits, sfull, skind_full) =
                        run(s, shard, p, &sw, &nums, smask, last_text, p.typos, false, None, sc, memo);
                    if sfull {
                        return (shits, true, !p.typos);
                    }
                    if !shits.is_empty() {
                        merge_split_hits(&mut hits, shits, p.limit);
                        full |= sfull;
                        kind_full |= skind_full;
                    }
                }
            }
        }
        if !full && !kind_full && !nums.is_empty() && words.len() >= MIN_WORDS_TO_LEAVE_OUT {
            let cjk = words.iter().any(|w| w.chars().any(text::is_ngram_script));
            if !(cjk && !hits.is_empty()) {
                let partial = without_words(s, shard, p, &words, &nums, after_comma_mask, last_text, sc, memo);
                if hits.is_empty() {
                    hits = partial;
                } else if !partial.is_empty() {
                    merge_split_hits(&mut hits, partial, p.limit);
                }
            }
        }
        (hits, full, full && !p.typos && words.len() >= 2)
    })
}

// An address written out in full often holds words that no entry shares: a company's or a building's name before
// it ("Kelso House, 11 Burnett Street"), a county or a region after it ("West Yorkshire", "Îledefrance"). When no
// entry has every word, the entries with all but a few of them answer, each word left out costing
// `LEFT_OUT_PENALTY`, so an answer with every word still comes first wherever one exists. At most half the words
// are left out: a lone word of a foreign address ("Avinguda Picasso, Palma") names no address of this shard. Only a
// query with a number (a house number, a postcode) is an address: a miss of plain words costs no more searches.
// A partial answer (`run` with `partial`) may lack a kept word as any answer may, at the same cost and within the
// same half, and lies in the area of the query's postcode when it has one: with words left out, the postcode is
// what still ties it to the address.
const MIN_WORDS_TO_LEAVE_OUT: usize = 3;
const MAX_LEFT_OUT: usize = 3;
const MAX_LEFT_OUT_WORDS: usize = 16;
const MAX_LEFT_OUT_RUNS: usize = 32;
// (the candidates that the searches of one fallback score together: an address of rare words scores a few hundred
// a search and never reaches it, a query of common words stops after a few searches)
const MAX_LEFT_OUT_CANDIDATES: usize = 4 * MAX_CANDIDATES;
// Each left-out word costs `LEFT_OUT_PENALTY`, matching `missing_cost` (2.0) in `run()` so a cross-shard
// `without_words` fallback that dropped 2 of 4 words never outscores a shard that matched 3 of 4 words (#37).
const LEFT_OUT_PENALTY: f32 = 2.0;

/// The best entries that have every word of the query but a few: the words that no entry has, and then the
/// fewest others that let an entry have the rest (at most `MAX_LEFT_OUT` of them, in at most `MAX_LEFT_OUT_RUNS`
/// searches, scoring at most `MAX_LEFT_OUT_CANDIDATES` candidates). Empty when no such set of words has an entry.
#[allow(clippy::too_many_arguments)]
fn without_words(
    s: &Shard,
    shard: u16,
    p: &Query,
    words: &[&str],
    nums: &[(String, usize)],
    after_comma_mask: u32,
    last_text: bool,
    sc: &mut Scratch,
    memo: Option<&Memo>,
) -> Vec<Hit> {
    let n = words.len();
    if n > MAX_LEFT_OUT_WORDS {
        return Vec::new();
    }
    let dict = s.dict();
    let prefix_at = |i: usize| last_text && i == n - 1;
    let (unknown, known): (Vec<usize>, Vec<usize>) = (0..n).partition(|&i| !word_in_dict(dict, words[i], prefix_at(i)));
    let (mut runs, mut scored) = (0, 0);
    for extra in 0..=MAX_LEFT_OUT {
        let out = unknown.len() + extra;
        if out == 0 || 2 * out > n || extra > known.len() {
            continue;
        }
        let mut found: Vec<Hit> = Vec::new();
        // each set of `extra` known words, the first ones first: a name before the address is the likeliest
        let mut pick: Vec<usize> = (0..extra).collect();
        loop {
            if runs == MAX_LEFT_OUT_RUNS || scored >= MAX_LEFT_OUT_CANDIDATES {
                return found;
            }
            runs += 1;
            let left_out = |i: usize| unknown.contains(&i) || pick.iter().any(|&k| known[k] == i);
            let mut kept: Vec<&str> = Vec::with_capacity(n - out);
            let mut mask = 0u32;
            for (i, w) in words.iter().enumerate().filter(|(i, _)| !left_out(*i)) {
                if i < 32 && after_comma_mask & (1 << i) != 0 && kept.len() < 32 {
                    mask |= 1 << kept.len();
                }
                kept.push(w);
            }
            let spare = n / 2 - out;
            let (hits, _, _) = run(s, shard, p, &kept, nums, mask, last_text && !left_out(n - 1), false, true, Some(spare), sc, memo);
            scored += sc.cands.len();
            if !hits.is_empty() {
                let penalised = hits.into_iter().map(|mut h| {
                    h.score -= LEFT_OUT_PENALTY * out as f32;
                    h
                });
                merge_split_hits(&mut found, penalised.collect(), p.limit);
            }
            // the next set of `extra` known words, in lexicographic order
            let mut i = extra;
            while i > 0 && pick[i - 1] == known.len() - extra + i - 1 {
                i -= 1;
            }
            if i == 0 {
                break;
            }
            pick[i - 1] += 1;
            for j in i..extra {
                pick[j] = pick[j - 1] + 1;
            }
        }
        if !found.is_empty() {
            return found;
        }
    }
    Vec::new()
}

#[cold]
#[inline(never)]
fn score_class_words(
    s: &Shard,
    class_id: u32,
    nt: usize,
    last_chars: f32,
    m: &Marks,
    begins: &impl Fn(u32) -> f32,
) -> (bool, u32, [f32; MAX_WORDS]) {
    let mut cb = [0.0f32; MAX_WORDS];
    let mut cm = 0u32;
    let mut any = false;
    let last_bit: u16 = if nt > 0 { 1u16 << (nt - 1) } else { 0 };
    s.class(class_id).words(|t| {
        let pre = begins(t);
        let hit = m.get(t);
        let mut bits = hit.map_or(0u16, |(mk, _)| mk) | if pre > 0.0 { last_bit } else { 0 };
        while bits != 0 {
            let i = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let mut r = hit.map_or(0.0, |(_, row)| row[i]);
            if i == nt - 1 {
                r = r.max(pre);
            }
            if r > 0.0 {
                any = true;
                cb[i] = cb[i].max(r * 0.8);
                if (r >= 0.85 || (i == nt - 1 && pre > 0.0 && last_chars >= 4.0)) && i < 32 {
                    cm |= 1 << i;
                }
            }
        }
    });
    (any, cm, cb)
}

#[inline(always)]
fn walk_names(post_off: &[u32], post_data: &[u8], ex: &Ex, mut each: impl FnMut(u32) -> bool) {
    for &(id, _) in &ex.ids {
        if !Shard::walk_postings_raw(post_off, post_data, id, &mut each) {
            return;
        }
    }
    for id in ex.range.0..ex.range.1 {
        if !Shard::walk_postings_raw(post_off, post_data, id, &mut each) {
            return;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run(
    s: &Shard,
    shard: u16,
    p: &Query,
    words: &[&str],
    nums: &[(String, usize)],
    after_comma_mask: u32,
    last_text: bool,
    typos: bool,
    speculative_exact: bool,
    partial: Option<usize>,
    sc: &mut Scratch,
    memo: Option<&Memo>,
) -> (Vec<Hit>, bool, bool) {
    let flt = p.filter.as_deref().filter(|f| !f.is_empty());
    if let Some(want_cc) = flt.and_then(|f| f.country.as_deref()) {
        if !s.meta.cc.is_empty() && s.meta.cc != "world" && !want_cc.eq_ignore_ascii_case(&s.meta.cc) {
            return (Vec::new(), false, false);
        }
    }
    let has_filter = flt.is_some();
    let allow_houses = flt.is_none_or(Filter::allows_house_number);
    let has_tag_filter = flt.is_some_and(|f| !f.include.is_empty() || !f.exclude.is_empty());
    let allow_atype = match flt.filter(|f| !f.layers.is_empty()) {
        None => [true; 9],
        Some(f) => {
            let mut at = [false; 9];
            for (idx, name) in ATYPE.iter().enumerate() {
                at[idx] = f.layers.iter().any(|l| l == name);
            }
            at
        }
    };
    let class_ok = &mut sc.class_ok;
    if has_tag_filter {
        class_ok.clear();
        class_ok.resize(s.n_classes(), 0);
    }
    let cls_cache = &mut sc.cls_cache;
    cls_cache.reset(s.n_classes());
    let adm_cache = &mut sc.adm_cache;
    adm_cache.reset();
    let m = &mut sc.marks;
    let set = &mut sc.set;
    let cands = &mut sc.cands;
    let near = &mut sc.near;
    let hits = &mut sc.hits;
    let postcodes = &mut sc.postcodes;
    cands.clear();
    near.clear();
    hits.clear();
    postcodes.clear();
    let langs = s.effective_langs();
    let nt = words.len();
    let mut kind_mask = 0u32;
    for (i, &w) in words.iter().enumerate().take(32) {
        if text::is_street_kind(w, langs) || s.is_custom_synonym_target(w) {
            kind_mask |= 1 << i;
        }
    }
    let lens = s.lens();
    m.clear();
    let t0 = std::time::Instant::now();
    let mut exp: Vec<Ex> = Vec::with_capacity(nt);
    for (i, w) in words.iter().enumerate() {
        let prefix = last_text && i == nt - 1;
        let strict = nt >= 2;
        // (only expansions with typos are remembered: the others cost little)
        let x = match memo.filter(|_| typos) {
            Some(memo) => {
                let k = Key { shard, flags: prefix as u8 | (strict as u8) << 1, word: (*w).into() };
                let st = if prefix { Stage::MemoLast } else { Stage::MemoWord };
                match memo.get(&k) {
                    Some(x) => {
                        stage::add_nanos(st, 1);
                        x
                    }
                    None => {
                        stage::add_nanos(st, 0);
                        let x = Arc::new(expand(s, w, prefix, typos, strict));
                        memo.put(k, x.clone());
                        x
                    }
                }
            }
            None => Arc::new(expand(s, w, prefix, typos, strict)),
        };
        // (the best first, should there be more than the marks hold)
        let ids = x.ids.iter().copied().filter(|&(id, sc)| m.add(id, i, sc)).collect();
        exp.push(Ex { x, ids });
    }
    let t1 = std::time::Instant::now();
    // a number that is part of a name ("5th Avenue", "Straße des 17. Juni")
    let dict = s.dict();
    let num_word: Vec<u32> = nums.iter().map(|n| dict.find(&n.0).unwrap_or(NONE)).collect();
    let has_num_word = num_word.iter().any(|&w| w != NONE);
    let (plo, phi) = exp[nt - 1].range;
    let pchars = exp[nt - 1].chars;
    let begins = |t: u32| -> f32 {
        if t >= plo && t < phi && lens[t as usize] as f32 > pchars {
            prefix_score(pchars, lens[t as usize] as f32)
        } else {
            0.0
        }
    };

    // ---- the entries to check: every entry of a word that is not too common; else the most important ones of
    // the rarest word and those around the centre of the map
    let (post_off, post_data) = s.post_slices();
    let (adm_off, adm_data) = s.adm_mem_slices();
    // Every answer names or lies in every word of the query (all but one, from three words on). So it is enough
    // to start from the rarest word: the entries that carry it in their name, and the entries of the places it
    // names that carry another word of the query. When typos are tried the second rarest too, should the rarest
    // be the word an answer may lack.
    let cost = |i: usize| if nt == 1 { exp[i].bytes } else { exp[i].bytes.saturating_add(exp[i].place_bytes) };
    let mut order: Vec<usize> = (0..nt).collect();
    order.sort_by_key(|&i| cost(i));
    // From three words on an answer may lack one. Where words are pairs of characters (Chinese, Japanese, Thai),
    // one wrong character breaks two pairs, and a pair across the border of a town and a street ("市岩" in
    // "佐久市岩村田") is in no name: one in three may be missing.
    let is_pair: Vec<bool> = words.iter().map(|w| w.chars().any(text::is_ngram_script)).collect();
    let pairs = is_pair.iter().filter(|&&p| p).count();
    let allowed = if nt >= 3 { (pairs / 3).max(1) } else { 0 };
    // (as many words to start from as may be missing, and one: an answer has at least one of them)
    let mut pivots = if pairs >= 3 && typos { allowed + 1 } else if nt >= 3 && typos { 2 } else { 1 };
    // Never let a generic street-kind word (e.g. "ulice" in Czech or "ulica" in Polish when OSM omits it from
    // street names) starve the distinctive street word when it sorts first by posting cost (#45).
    if nt >= 2 && order[0] < 32 && kind_mask & (1 << order[0]) != 0 {
        pivots = pivots.max(2);
    }
    if cost(order[0]) <= CAP_BYTES {
        let mut skipped_pivot = false;
        for &i in order.iter().take(pivots) {
            if cost(i) > CAP_BYTES {
                skipped_pivot = true;
                continue;
            }
            walk_names(post_off, post_data, &exp[i], |e| {
                cands.push(e);
                true
            });
            if exp[i].places.is_empty() || nt == 1 {
                continue;
            }
            if exp[i].place_bytes <= SMALL_PLACE {
                for &a in &exp[i].places {
                    Shard::walk_adm_members_raw(adm_off, adm_data, a, |e| cands.push(e));
                }
                continue;
            }
            set.clear();
            for &a in &exp[i].places {
                Shard::walk_adm_members_raw(adm_off, adm_data, a, |e| set.add(e));
            }
            for k in (0..nt).filter(|&k| k != i && exp[k].bytes <= WALK_BYTES) {
                walk_names(post_off, post_data, &exp[k], |e| {
                    if set.has(e) {
                        cands.push(e);
                    }
                    true
                });
            }
        }
        // When a rare cross-boundary CJK pair (e.g. "市本" in "仙台市本町") took order[0] and the next pivot
        // exceeded CAP_BYTES, also intersect the two rarest remaining words so valid entries are not starved.
        if skipped_pivot && pairs >= 2 && nt >= 3 {
            let mut rest: Vec<usize> = order[1..].to_vec();
            rest.sort_by_key(|&i| exp[i].bytes);
            let (a, b) = (rest[0], rest[1]);
            for (u, v, both) in [(a, b, true), (b, a, false)] {
                if !both && (exp[v].places.is_empty() || exp[v].place_bytes > 2 * COMMON_WALK) {
                    continue;
                }
                set.clear();
                let mut held = 0;
                walk_names(post_off, post_data, &exp[u], |e| {
                    set.add(e);
                    held += 1;
                    held < SET_IDS
                });
                if both && exp[v].bytes <= COMMON_WALK {
                    walk_names(post_off, post_data, &exp[v], |e| {
                        if set.has(e) {
                            cands.push(e);
                        }
                        true
                    });
                }
                if exp[v].place_bytes <= 2 * COMMON_WALK {
                    for &t in &exp[v].places {
                        Shard::walk_adm_members_raw(adm_off, adm_data, t, |e| {
                            if set.has(e) {
                                cands.push(e);
                            }
                        });
                    }
                }
            }
        }
        // Exact pass-1 pre-intersection (step 36): when every query word must match (`speculative_exact` or
        // `allowed == 0`) and `cands` is large enough that walking a small second word's postings pays back
        // far more in `Score` than it costs in `Gather`, intersect before decoding entries.
        if !typos && (speculative_exact || allowed == 0) && nt >= 2 && cands.len() > 600 {
            let max_walk = (cands.len() * 12).min(64_000);
            if let Some(&k) = order[1..].iter().find(|&&k| {
                let is_last_pfx = last_text && k == nt - 1;
                let is_kind = k < 32 && kind_mask & (1 << k) != 0;
                !is_last_pfx && !is_kind && exp[k].bytes.saturating_add(exp[k].place_bytes) <= max_walk
            }) {
                set.clear();
                walk_names(post_off, post_data, &exp[k], |e| {
                    set.add(e);
                    true
                });
                for &a in &exp[k].places {
                    Shard::walk_adm_members_raw(adm_off, adm_data, a, |e| set.add(e));
                }
                if set.used < SET_MAX {
                    cands.retain(|&e| set.has(e));
                }
            }
        }
    } else if nt >= 2 {
        // every word is common: the entries that carry the two rarest by name, or one by name in a place the
        // other names
        order.sort_by_key(|&i| exp[i].bytes);
        let (a, b) = (order[0], order[1]);
        for (u, v, both) in [(a, b, true), (b, a, false)] {
            if !both && (exp[v].places.is_empty() || exp[v].place_bytes > 2 * COMMON_WALK) {
                continue;
            }
            set.clear();
            let mut held = 0;
            walk_names(post_off, post_data, &exp[u], |e| {
                set.add(e);
                held += 1;
                held < SET_IDS
            });
            if both && exp[v].bytes <= COMMON_WALK {
                walk_names(post_off, post_data, &exp[v], |e| {
                    if set.has(e) {
                        cands.push(e);
                    }
                    true
                });
            }
            if exp[v].place_bytes <= 2 * COMMON_WALK {
                for &t in &exp[v].places {
                    Shard::walk_adm_members_raw(adm_off, adm_data, t, |e| {
                        if set.has(e) {
                            cands.push(e);
                        }
                    });
                }
            }
            if both {
                // the rarer word's entries inside the bounding box or around the centre of the map, else its most important ones
                if let Some(b) = p.bbox {
                    in_bbox(s, b, p.lon.zip(p.lat), set, held < SET_IDS, near);
                } else if let (Some(lon), Some(lat)) = (p.lon, p.lat) {
                    around(s, lon, lat, set, near);
                } else {
                    let mut n = 0;
                    walk_names(post_off, post_data, &exp[u], |e| {
                        cands.push(e);
                        n += 1;
                        n < 1500
                    });
                }
            }
        }
    } else {
        // one common word: its most important entries, and its entries inside the bounding box or around the map centre
        // When a Photon filter (osm_tag/layer) is active, scan deeper per word so lower-importance matching
        // POIs (e.g. `q=Wien&osm_tag=amenity:cafe`) are not crowded out by the top 40 unfiltered entries.
        let i = 0;
        let per_word = if has_filter { 2000 } else { 40 };
        let cands_cap = if has_filter { MAX_CANDIDATES } else { 4000 };
        for &(id, _) in exp[i].ids.iter().take(3000) {
            cands.extend(s.postings(id).take(per_word));
            if cands.len() >= cands_cap {
                break;
            }
        }
        let (lo, hi) = exp[i].range;
        if hi > lo && cands.len() < cands_cap {
            let top = if !has_filter && (hi - lo) as usize > PFX_MIN_WORDS { s.prefix_top(words[i]) } else { None };
            match top {
                Some(top) => cands.extend_from_slice(top),
                None => {
                    for id in (lo..hi).take(3000) {
                        cands.extend(s.postings(id).take(per_word));
                        if cands.len() >= cands_cap {
                            break;
                        }
                    }
                }
            }
        }
        if p.bbox.is_some() || (p.lon.is_some() && p.lat.is_some()) {
            set.clear();
            let mut held = 0;
            walk_names(post_off, post_data, &exp[i], |e| {
                set.add(e);
                held += 1;
                held < SET_IDS
            });
            if let Some(b) = p.bbox {
                in_bbox(s, b, p.lon.zip(p.lat), set, held < SET_IDS, near);
            } else if let (Some(lon), Some(lat)) = (p.lon, p.lat) {
                around(s, lon, lat, set, near);
            }
        }
    }
    // Issue #28 & lettered postcodes (e.g. "9490 Vaduz", "1012 AB"): a 3+ digit number that appears in the
    // dictionary (such as a `place=postcode` feature whose name is the postcode) is gathered alongside text words
    // so locality-qualified or mixed postcode queries find the postcode feature itself.
    for (k, &nw_id) in num_word.iter().enumerate() {
        if nw_id != NONE && nums[k].1 >= 3 && s.post_bytes(nw_id, nw_id + 1) <= CAP_BYTES {
            cands.extend(s.postings(nw_id).take(512));
        }
    }
    // (entry numbers are ranks: the first are the most important)
    if !near.is_empty() && cands.len() <= MAX_CANDIDATES {
        cands.extend_from_slice(near);
        cands.sort_unstable();
        cands.dedup();
    } else {
        cands.sort_unstable();
        cands.dedup();
        cands.truncate(MAX_CANDIDATES);
        if !near.is_empty() {
            cands.extend_from_slice(near);
            cands.sort_unstable();
            cands.dedup();
        }
    }
    let t2 = std::time::Instant::now();
    stage::add_nanos(Stage::Gather, (t2 - t1).as_nanos() as u64);

    // ---- each entry checked against every word of the query
    let mut full = false;
    let mut kind_full = false;
    let mut toks = [0u32; 96];
    let mut buf = String::new();
    let (mut kbuf, mut vbuf) = (String::new(), String::new());
    let strs = s.strs();
    let block = s.meta.cc == "jp";
    let mut dup_mask = 0u32;
    for i in 0..nt.min(32) {
        if words.iter().filter(|&&w| w == words[i]).count() >= 2 {
            dup_mask |= 1 << i;
        }
    }
    let query_mask = if nt >= 32 { u32::MAX } else { (1u32 << nt) - 1 };
    let before_comma_mask = if after_comma_mask != 0 { query_mask & !after_comma_mask } else { 0 };
    // When a comma separates `<street>, <city>` and a street-kind token or German/Dutch street suffix appears
    // strictly before the comma, a candidate street matching only post-comma words in its display name has
    // swapped street and city across the comma (e.g. "Erlangenstr. 16, 90765 Fuerth" -> "Fürther Straße, Erlangen").
    let pre_has_street = before_comma_mask != 0
        && (kind_mask & after_comma_mask) == 0
        && ((kind_mask & before_comma_mask) != 0
            || words.iter().enumerate().take(32).any(|(i, w)| {
                (before_comma_mask & (1 << i)) != 0
                    && text::split_suffix(w, s.meta.langs).is_some_and(|(_, suf)| text::is_street_kind(suf, s.meta.langs))
            }));
    let mut cursor = (usize::MAX, 0usize, 0usize);
    let hot = s.hot_view();
    let last_bit: u16 = if nt > 0 { 1u16 << (nt - 1) } else { 0 };
    let pos_geo = p.lon.zip(p.lat).map(|(lon, lat)| {
        let kx = 111_320.0 * lat.to_radians().cos();
        let kind_scale = (crate::world::view_km(lat, p.zoom) / 4.0).max(0.5) as f32;
        (lon, lat, kx, kind_scale)
    });
    let ncands = cands.len();
    s.will_need_entries(cands);
    for (ci, &id) in cands.iter().enumerate() {
        if ci + 4 < ncands {
            let near_id = cands[ci + 4];
            let far_id = cands[(ci + 12).min(ncands - 1)];
            match &hot {
                Some(h) => h.prefetch(near_id, far_id),
                None => s.prefetch_ent(near_id, far_id),
            }
        }
        let (mut e, n) = match &hot {
            Some(h) => h.ent_hot(id, Some(&mut toks)),
            None => s.ent_tokens(id, &mut toks, &mut cursor),
        };
        // Apply Photon filter before token/adm/house scoring so excluded layers and tags never crowd out
        // matching hits or waste scoring work.
        let (mut entry_ok, mut cc_ok) = (true, true);
        if let Some(flt) = flt {
            entry_ok = allow_atype[ent_atype(&e)];
            if let Some(want_cc) = flt.country.as_deref() {
                let cc = if e.adm != NONE {
                    let cc_id = s.adm(e.adm).cc;
                    if cc_id != NONE { strs.get(cc_id, &mut buf) } else { "" }
                } else {
                    s.meta.cc.as_str()
                };
                cc_ok = want_cc.eq_ignore_ascii_case(cc);
                if !cc_ok {
                    continue;
                }
            }
            if entry_ok && has_tag_filter {
                let cid = e.class as usize;
                let mut cached = class_ok.get(cid).copied().unwrap_or(0);
                if cached == 0 {
                    let class = s.class(e.class);
                    let k = strs.get(class.key, &mut kbuf);
                    let v = strs.get(class.value, &mut vbuf);
                    let is = |p: &(Option<String>, Option<String>)| {
                        p.0.as_deref().is_none_or(|x| x == k) && p.1.as_deref().is_none_or(|x| x == v)
                    };
                    let ok = (flt.include.is_empty() || flt.include.iter().any(is)) && !flt.exclude.iter().any(is);
                    cached = if ok { 2 } else { 1 };
                    if let Some(slot) = class_ok.get_mut(cid) {
                        *slot = cached;
                    }
                }
                entry_ok = cached == 2;
            }
            let can_house = allow_houses && e.nnum > 0 && !nums.is_empty();
            if !entry_ok && !can_house {
                continue;
            }
        }
        if let Some(b) = p.bbox {
            if e.nnum == 0 {
                let (x, y) = (e.lon(), e.lat());
                if x < b[0] || x > b[2] || y < b[1] || y > b[3] {
                    continue;
                }
            }
        }
        let (nn, nw) = (e.nn as usize, e.nw as usize);
        let mut best = [0f32; MAX_WORDS];
        let mut by_name = false;
        let (mut covered, mut exact) = (0u32, 0u32);
        let mut split_part = false;
        let mut num_named = 0u32;
        // which query words a name names at all, exactly, non-typo (exact or live prefix), and via alternate names
        let (mut name_mask, mut exact_name_mask, mut clean_name_mask, mut alt_mask, mut alt_any_mask) = (0u32, 0u32, 0u32, 0u32, 0u32);
        let named = nn + e.nx as usize;
        for (j, &t) in toks[..n].iter().enumerate() {
            let pre = begins(t);
            let hit = m.get(t);
            if has_num_word && j < nn {
                for (k, &word) in num_word.iter().enumerate().take(32) {
                    if word == t {
                        num_named |= 1 << k;
                        if j < nw && j < 32 {
                            covered |= 1 << j;
                            exact |= 1 << j;
                        }
                    }
                }
            }
            let mut bits = hit.map_or(0u16, |(mk, _)| mk) | if pre > 0.0 { last_bit } else { 0 };
            if bits == 0 {
                continue;
            }
            let role = if j < nw {
                1.0
            } else if j < named {
                0.92
            } else {
                0.7
            };
            while bits != 0 {
                let i = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                let mut r = hit.map_or(0.0, |(_, row)| row[i]);
                if i == nt - 1 {
                    r = r.max(pre);
                }
                if r <= 0.0 {
                    continue;
                }
                best[i] = best[i].max(r * role);
                if j >= named {
                    continue;
                }
                by_name = true;
                name_mask |= 1 << i;
                if r >= 0.999 {
                    exact_name_mask |= 1 << i;
                }
                if r >= 0.89 || (i == nt - 1 && pre > 0.0) {
                    clean_name_mask |= 1 << i;
                }
                if j >= nw {
                    alt_any_mask |= 1 << i;
                    if r >= 0.999 {
                        alt_mask |= 1 << i;
                    }
                }
                if j < nw && j < 32 {
                    covered |= 1 << j;
                    if r >= 0.999 {
                        exact |= 1 << j;
                    }
                }
                if j == nn && e.joined {
                    covered = u32::MAX;
                    if r >= 0.999 {
                        exact = u32::MAX;
                    }
                } else if j >= nn {
                    split_part = true;
                }
            }
        }
        // what its kind is called (decoded at most once per class per query via bounded epoch-stamped table)
        let cid = e.class as usize;
        let cls_cm: u32;
        if cid < cls_cache.stamp.len() {
            if cls_cache.stamp[cid] != cls_cache.epoch {
                let (any, cm, cb) = score_class_words(s, e.class, nt, pchars, m, &begins);
                cls_cache.stamp[cid] = cls_cache.epoch;
                cls_cache.any[cid] = any as u8;
                cls_cache.cm[cid] = cm;
                if any {
                    cls_cache.cb[cid] = cb;
                }
            }
            cls_cm = cls_cache.cm[cid];
            if cls_cache.any[cid] != 0 {
                by_name = true;
                let cb = &cls_cache.cb[cid];
                for i in 0..nt {
                    if cb[i] > 0.0 {
                        best[i] = best[i].max(cb[i]);
                    }
                }
            }
        } else {
            let (any, cm, cb) = score_class_words(s, e.class, nt, pchars, m, &begins);
            cls_cm = cm;
            if any {
                by_name = true;
                for i in 0..nt {
                    if cb[i] > 0.0 {
                        best[i] = best[i].max(cb[i]);
                    }
                }
            }
        }
        let any_cls = cls_cm != 0;
        let kind_hit = any_cls && nums.is_empty() && (cls_cm & query_mask) == query_mask;
        // the kind and a town ("Apotheke Mödling"): words for what it is, the others where it lies (not its name)
        let named_before = name_mask;
        // (a street whose name is a number, as blocks in Japan: named by a number of the query)
        if !by_name && num_named == 0 {
            continue;
        }
        let mut adm_near_exact = 0u32;
        let mut adm_all_exact = 0u32;
        if e.adm != NONE && (nt >= 2 || best[..nt].iter().any(|&b| b <= 0.0)) {
            let slot_idx = (e.adm.wrapping_mul(0x9E37_79B1) >> 23) as usize & (ADM_CACHE - 1);
            let meta = &mut adm_cache.meta[slot_idx];
            if meta.stamp != adm_cache.epoch || meta.adm != e.adm {
                let a = s.adm(e.adm);
                let (mut nb, mut fb) = ([0.0f32; MAX_WORDS], [0.0f32; MAX_WORDS]);
                let (mut ne, mut fe) = (0u16, 0u16);
                let (mut nb_mask, mut fb_mask) = (0u16, 0u16);
                a.near(|t| {
                    let pre = begins(t);
                    let hit = m.get(t);
                    let mut bits = hit.map_or(0u16, |(mk, _)| mk) | if pre > 0.0 { last_bit } else { 0 };
                    while bits != 0 {
                        let i = bits.trailing_zeros() as usize;
                        bits &= bits - 1;
                        let mut r = hit.map_or(0.0, |(_, row)| row[i]);
                        if i == nt - 1 {
                            r = r.max(pre);
                        }
                        if r > 0.0 {
                            nb_mask |= 1u16 << i;
                            nb[i] = nb[i].max(r);
                            if r >= 0.999 {
                                ne |= 1u16 << i;
                            }
                        }
                    }
                });
                a.far(|t| {
                    let pre = begins(t);
                    let hit = m.get(t);
                    let mut bits = hit.map_or(0u16, |(mk, _)| mk) | if pre > 0.0 { last_bit } else { 0 };
                    while bits != 0 {
                        let i = bits.trailing_zeros() as usize;
                        bits &= bits - 1;
                        let mut r = hit.map_or(0.0, |(_, row)| row[i]);
                        if i == nt - 1 {
                            r = r.max(pre);
                        }
                        if r > 0.0 {
                            fb_mask |= 1u16 << i;
                            fb[i] = fb[i].max(r);
                            if r >= 0.999 {
                                fe |= 1u16 << i;
                            }
                        }
                    }
                });
                meta.stamp = adm_cache.epoch;
                meta.adm = e.adm;
                meta.nb_mask = nb_mask;
                meta.fb_mask = fb_mask;
                meta.near_exact = ne;
                meta.all_exact = ne | fe;
                if (nb_mask | fb_mask) != 0 {
                    adm_cache.scores[slot_idx] = AdmScores { nb, fb };
                }
            }
            adm_near_exact = meta.near_exact as u32;
            adm_all_exact = meta.all_exact as u32;
            let (mut nb_m, mut fb_m) = (meta.nb_mask, meta.fb_mask);
            if (nb_m | fb_m) != 0 {
                let sc = &adm_cache.scores[slot_idx];
                while nb_m != 0 {
                    let i = nb_m.trailing_zeros() as usize;
                    nb_m &= nb_m - 1;
                    best[i] = best[i].max(sc.nb[i] * 0.7);
                }
                if fb_m != 0 {
                    let far_role = if e.kind == 0 { 0.7 } else { FAR_ROLE };
                    while fb_m != 0 {
                        let i = fb_m.trailing_zeros() as usize;
                        fb_m &= fb_m - 1;
                        best[i] = best[i].max(sc.fb[i] * far_role);
                    }
                }
            }
        }
        // A candidate whose name matched ONLY generic street-kind word(s) (e.g. "weg" in "Hainbuchenweg" for
        // "Wildgartenweg 7, Wien", or "gasse" in "Neubaugasse" for "Mariahilfer Gasse 12, Wien") unless that
        // word is its entire exact display name: never hand out its house numbers, never treat it as a full
        // match, and penalize when every non-kind word only matched `adm` so it cannot beat a real name match.
        let only_street_kind = nt >= 2
            && kind_mask != 0
            && by_name
            && !any_cls
            && num_named == 0
            && (name_mask & !kind_mask) == 0
            && !(nw == 1 && (exact & 1) != 0);
        // Soft street-kind equivalence (#34): when a street matched at least one distinctive (non-kind) word
        // in its own name, treat an unmatched generic street-kind word ("Gasse" vs "Straße", "Weg" vs "Allee")
        // as a low-weight kind mismatch rather than a missing street word.
        let mut kind_swaps = 0u32;
        if e.kind == 1 && kind_mask != 0 && (name_mask & !kind_mask) != 0 {
            for (i, b) in best.iter_mut().enumerate().take(nt.min(32)) {
                if *b <= 0.0 && (kind_mask & (1 << i) != 0) {
                    *b = 0.30;
                    kind_swaps += 1;
                }
            }
        }
        let unmatched = best[..nt].iter().filter(|&&b| b <= 0.0).count();
        if unmatched > partial.map_or(allowed, |spare| spare.min(allowed)) {
            continue;
        }
        let unmatched_non_kind = if unmatched == 0 {
            0
        } else {
            (0..nt).filter(|&i| best[i] <= 0.0 && (i >= 32 || kind_mask & (1 << i) == 0)).count()
        };
        let kind_town = !kind_hit
            && any_cls
            && nums.is_empty()
            && nt >= 2
            && unmatched == 0
            && e.adm != NONE
            && ((cls_cm | (!named_before & adm_all_exact)) & query_mask) == query_mask;
        // When a comma separates `<street>, <city>` and a street-kind token or German/Dutch street suffix appears
        // strictly before the comma, a candidate street matching only post-comma words in its display name has
        // swapped street and city across the comma: never treat it as a full match (which would short-circuit typo
        // lookup for the real street), penalize it, and never hand out its house numbers.
        let swapped_street = e.kind == 1
            && pre_has_street
            && (name_mask & before_comma_mask & !kind_mask) == 0
            && (name_mask & after_comma_mask) != 0;
        full |= unmatched == 0 && kind_swaps == 0 && !only_street_kind && !swapped_street;
        kind_full |= unmatched == 0 && !only_street_kind && !swapped_street;
        let nwc = (nw as u32).clamp(1, 32);
        let all_words = if nwc >= 32 { u32::MAX } else { (1u32 << nwc) - 1 };
        let mut cov = (covered & all_words).count_ones() as f32 / nwc as f32;
        if cov == 0.0 && split_part {
            cov = 0.6;
        }
        // found by another of its names ("Athens" for Αθήνα, "Lisbon"/"Lisbn" for Lisboa, "Toky" for Tokyo):
        // as good as most of the name, including prefix/typo matches on alternate names
        if alt_any_mask != 0 && name_mask != 0 {
            cov = cov.max(0.8 * alt_any_mask.count_ones() as f32 / name_mask.count_ones() as f32);
        }
        let mut full_exact = unmatched == 0 && kind_swaps == 0 && exact & all_words == all_words;
        // When a place (`kind == 0`) or named landmark/POI (`kind == 2`) matches its English, built-in
        // (`de`/`fr`/`it`), `--name-langs`, or promoted `--extra-names` display name completely ("Rome" -> Roma,
        // "Athens" -> Αθήνα, "Eiffel Tower" -> Tour Eiffel, "Варшава" -> Warszawa, "Gerona" -> Girona,
        // "Helsingfors" -> Helsinki), score it on par with an exact local-name match so importance decides between
        // namesakes rather than match class (#38, #46). Places check translated display names even when
        // `alt_mask == 0` because bilingual slash names keep their words in the primary name (`j < nw`).
        if ((e.kind == 0 && exact_name_mask != 0) || ((e.kind == 0 || e.kind == 2) && alt_mask != 0))
            && unmatched == 0
            && !full_exact
        {
            // (v4: the names are in the cold record)
            s.ent_cold(&mut e);
            let matches_full = |sid: u32, buf: &mut String| -> bool {
                if sid == NONE || sid == e.name {
                    return false;
                }
                let aw = text::words(s.strs().get(sid, buf), langs);
                !aw.is_empty() && aw.len() <= nt && aw.iter().all(|w| words.iter().any(|qw| qw == w))
            };
            let mut matched_translated = matches_full(e.name_en, &mut buf);
            if !matched_translated {
                s.for_each_lang_name(id, |_, sid| {
                    if matches_full(sid, &mut buf) {
                        matched_translated = true;
                        return false;
                    }
                    true
                });
            }
            if matched_translated {
                for (i, b) in best.iter_mut().enumerate().take(nt) {
                    if i < 32 && alt_mask & (1 << i) != 0 {
                        *b = b.max(1.0);
                    }
                }
                cov = 1.0;
                full_exact = true;
            }
        }
        let text_avg = best[..nt].iter().sum::<f32>() / nt as f32;
        // (a missing pair of characters costs less than a missing word)
        let missing_cost: f32 = if unmatched == 0 {
            0.0
        } else {
            (0..nt).filter(|&i| best[i] <= 0.0).map(|i| if is_pair[i] { 0.5 } else { 2.0 }).sum()
        };
        let name_typo = name_mask != 0 && (name_mask & !clean_name_mask) != 0;
        let mut score = 3.0 * text_avg + 1.2 * cov + 2.5 * (e.imp as f32 / 255.0) - missing_cost - 0.50 * kind_swaps as f32;
        if name_typo {
            score -= 0.50;
        }
        if only_street_kind && unmatched == 0 {
            score -= 2.5;
        }
        if full_exact {
            score += 0.6;
            // An exact multi-word full-name match where every query word is an exact name word (e.g.
            // "Central Park", "Temple Bar", "Hyde Park") outranks `kind_town` entries that only match one
            // word via their admin area ("Yamashita Park" in Naka/Central Ward, "Park C" in Central Huron) (#38).
            let query_mask = if nt >= 32 { u32::MAX } else { (1u32 << nt) - 1 };
            if nt >= 2 && (exact_name_mask & query_mask) == query_mask {
                score += 0.7;
            }
        }
        // exact city/district/locality match that is not already an exact display-name word (or appears repeatedly /
        // after a comma): "Hagener Straße, Hagen" beats "Hagener Straße" in Drolshagen, and "Hüttentalstraße,
        // Siegen" beats Kreuztal in Kreis Siegen-Wittgenstein
        let place_hits = (adm_near_exact & (!exact_name_mask | dup_mask | after_comma_mask)).count_ones();
        if place_hits > 0 {
            score += (place_hits as f32 * 0.35).min(0.70);
        }
        if kind_town {
            // (an object of that kind in that town, before one that only has the word in its name;
            // scaled down when only a distant county/state matches and kept below an exact full-name
            // landmark like "Central Park" or "Temple Bar")
            let near_town = (!cls_cm & adm_near_exact & query_mask) != 0;
            score += if near_town { 1.4 } else { 1.1 };
        }
        score += match (e.kind, e.rank >> 4) {
            (0, 1) => 0.6,
            (0, 2) => 0.45,
            (0, 3) => 0.25,
            (0, 4) => 0.3,
            (0, 5) => 0.1,
            (0, _) => 0.05,
            (1, _) => 0.25,
            _ => 0.0,
        };
        // (accessories rank lower, unless the query asks for their kind)
        let tier = if e.kind == 2 && e.class != NONE { s.class_tier(e.class) } else { 0 };
        if tier < 0 && !any_cls && !has_tag_filter {
            score -= 0.2;
        }

        // ---- house numbers and postcodes
        let mut num = NONE;
        let mut interp = 0u32;
        let (mut hx, mut hy) = (e.x, e.y);
        let mut missing = 0;
        // (whether the query names a postcode, and whether this entry lies in its area: the same UK district, the
        // same first two digits)
        let (mut area_named, mut in_area) = (false, false);
        // (v4: postcode, house number and house numbers are in the cold record; skip it completely for
        // candidates that have none of those fields according to their hot row)
        if !nums.is_empty() && (e.nnum > 0 || e.has_pc || e.has_addr()) {
            s.ent_cold(&mut e);
        }
        // (a postcode is normalised once a query, however many candidates share it)
        let postcode: &str = if e.postcode != NONE && !nums.is_empty() {
            postcodes.entry(e.postcode).or_insert_with(|| norm_num(s.strs().get(e.postcode, &mut buf)))
        } else {
            ""
        };
        // Do not hand out house numbers from a street that did not match the queried street (#35):
        // when a distinctive (non-kind) query word is missing or words were dropped in `without_words`,
        // only allow house lookup if this street's own full display name matched (`cov >= 0.99`) with an
        // exact distinctive name word.
        if swapped_street {
            score -= 2.5;
        }
        // A street whose own name matched via a typo/phonetic edit or street-kind swap (not exact or live prefix):
        // damp its house-number boost so a neighbouring 1-edit street cannot outrank an exact existing street
        // when a house number is unmapped.
        let street_typo = e.kind == 1 && (name_typo || kind_swaps > 0);
        let allow_street_house = e.kind != 1
            || (!only_street_kind
                && !swapped_street
                && ((unmatched_non_kind == 0 && partial.is_none())
                    || (cov >= 0.99 && (exact_name_mask & !kind_mask) != 0)));
        for (k, (q, digits)) in nums.iter().enumerate() {
            let digits = *digits;
            let typing = !last_text && k == nums.len() - 1;
            if digits == 0 {
                // Country-shaped postcode (`text::parse_for` gives it no leading digits):
                // UK (`EC3R 7LP`, 3-char inward), NL (`3521 CB`, 2-char letter tail), CA (`K1A 0B1`, 3-char LDU),
                // IE Eircode (`D02 X285`, 4-char unique ID after 3-char routing key), PL/CZ/SK/SE (`31019`, 3-char
                // local tail), PT (`1000001`, 3-char tail), BR (`01310100`, 3-char tail).
                // A house number is never read from it; entries without a postcode neither gain nor lose.
                let qb = q.as_bytes();
                let tail = if qb.len() == 6 && qb[..4].iter().all(u8::is_ascii_digit) {
                    2
                } else if qb.len() == 7 && qb[0].is_ascii_alphabetic() && qb[1].is_ascii_digit() {
                    4
                } else {
                    3
                };
                area_named = true;
                if postcode.is_empty() {
                } else if postcode == q.as_str() {
                    score += 1.5;
                    in_area = true;
                } else if postcode.len() > tail
                    && q.len() > tail
                    && postcode.get(..postcode.len() - tail).is_some_and(|d| Some(d) == q.get(..q.len() - tail))
                {
                    score += 0.6;
                    in_area = true;
                } else {
                    score -= 1.5;
                }
                continue;
            }
            if !postcode.is_empty() && postcode == q.as_str() {
                score += 1.5;
                (area_named, in_area) = (true, true);
                continue;
            }
            if k < 32 && num_named & (1 << k) != 0 {
                score += 0.5;
                continue;
            }
            if allow_street_house && num == NONE && interp == 0 && e.nnum > 0 {
                let lead: u32 = q[..digits].parse().unwrap_or(u32::MAX);
                let rest = &q[digits..];
                let want_interp = p.interpolate && !typing && rest.is_empty() && lead > 0 && lead < u32::MAX && e.nnum >= 2;
                let mut same_lo: Option<(u32, i32, i32)> = None;
                let mut same_hi: Option<(u32, i32, i32)> = None;
                let mut any_lo: Option<(u32, i32, i32)> = None;
                let mut any_hi: Option<(u32, i32, i32)> = None;
                // the number itself, else one that begins with it ("12-16", "12a"), else a range on the house
                // that holds it ("5" of "3-5", "7" of "3-9" on the same side), else, while it is still being
                // typed, the first that begins so ("12" of "121")
                let mut found: Option<(u32, f32, i32, i32)> = None;
                s.nums(&e, |i, h| {
                    if h.n == u32::MAX {
                        if found.is_none() && eq_norm_num(h.rest, q) {
                            found = Some((i, 1.2, h.x, h.y));
                        }
                        return found.is_none();
                    }
                    if h.n == lead {
                        if eq_norm_num(h.rest, rest) {
                            found = Some((i, 1.2, h.x, h.y));
                            return false;
                        }
                        if found.is_none() {
                            found = Some((i, 0.8, h.x, h.y));
                        }
                    } else if h.n < lead {
                        // (in Japan "9-1" is block 9, house 1, never the houses 9 to 1)
                        if found.is_none() && !block && in_range(h.rest, h.n, lead) {
                            found = Some((i, 0.8, h.x, h.y));
                        }
                        if want_interp && h.n > 0 {
                            any_lo = Some((h.n, h.x, h.y));
                            if (h.n & 1) == (lead & 1) {
                                same_lo = Some((h.n, h.x, h.y));
                            }
                        }
                    } else if typing && found.is_none() {
                        if norm_num(&h.text()).starts_with(q.as_str()) {
                            found = Some((i, 0.6, h.x, h.y));
                            return false;
                        }
                    } else if want_interp && found.is_none() {
                        if any_hi.is_none() {
                            any_hi = Some((h.n, h.x, h.y));
                        }
                        if same_hi.is_none() && (h.n & 1) == (lead & 1) {
                            same_hi = Some((h.n, h.x, h.y));
                        }
                        if same_lo.is_none() || same_hi.is_some() {
                            return false;
                        }
                    } else if !typing {
                        return false;
                    }
                    true
                });
                if let Some((i, bonus, x, y)) = found {
                    num = i;
                    (hx, hy) = (x, y);
                    score += if street_typo { bonus * 0.4 } else { bonus };
                    continue;
                }
                if want_interp {
                    type NumPt = (u32, i32, i32);
                    let bracket = |lo: Option<NumPt>, hi: Option<NumPt>| -> Option<(NumPt, NumPt)> {
                        let (l, h) = (lo?, hi?);
                        let span = h.0.saturating_sub(l.0);
                        let dx = (h.1 as i64 - l.1 as i64).abs();
                        let dy = (h.2 as i64 - l.2 as i64).abs();
                        (span > 0 && span <= 100 && dx <= 200_000 && dy <= 200_000).then_some((l, h))
                    };
                    if let Some((lo, hi)) = bracket(same_lo, same_hi).or_else(|| bracket(any_lo, any_hi)) {
                        let t = (lead - lo.0) as f64 / (hi.0 - lo.0) as f64;
                        hx = (lo.1 as f64 + t * (hi.1 - lo.1) as f64).round() as i32;
                        hy = (lo.2 as f64 + t * (hi.2 - lo.2) as f64).round() as i32;
                        interp = lead;
                        score += if street_typo { 0.2 } else { 0.5 };
                        continue;
                    }
                }
            }
            if e.hnr != NONE && eq_norm_num(s.strs().get(e.hnr, &mut buf), q) {
                score += 0.8;
                continue;
            }
            // A number of four digits or more that did not match a house number is a numeric postcode.
            if digits >= 4 && digits == q.len() {
                area_named = true;
                if !postcode.is_empty() {
                    if typing && postcode.starts_with(q.as_str()) {
                        score += 0.6;
                        in_area = true;
                        continue;
                    }
                    // Rescue Excel-truncated leading-zero 5-digit postcodes (e.g. "7980" -> "07980" in eastern
                    // Germany or "2138" -> "02138" on the US East Coast) when the 4-digit tail matches exactly.
                    if digits == 4 && postcode.len() == 5 && postcode.as_bytes()[0] == b'0' && &postcode[1..] == q.as_str() {
                        score += 1.0;
                        in_area = true;
                        continue;
                    }
                    if postcode.len() == q.len() {
                        let same_region = postcode.len() >= 2 && postcode.get(..2) == q.get(..2);
                        in_area |= same_region;
                        score -= if same_region { 0.8 } else { 1.5 };
                        continue;
                    }
                }
            }
            missing += 1;
        }
        if partial.is_some() {
            if area_named && !in_area {
                continue;
            }
            score -= 0.4 * unmatched as f32;
        }
        if let Some(b) = p.bbox {
            let (fx, fy) = (hx as f64 / UNIT, hy as f64 / UNIT);
            if fx < b[0] || fx > b[2] || fy < b[1] || fy > b[3] {
                continue;
            }
        }
        let is_house = num != NONE || interp != 0;
        if has_filter {
            let kept = if is_house { allow_houses && cc_ok } else { entry_ok };
            if !kept {
                continue;
            }
        }
        if missing > 0 {
            // a number the street does not have: the street itself, further down
            score -= if is_house {
                0.2
            } else if e.nnum > 0 {
                0.5
            } else {
                0.8
            } * missing as f32;
        }
        if let Some((lon, lat, kx, kind_scale)) = pos_geo {
            // near the centre of the map first: use exact house coordinates for houses, and nearest point on the
            // bounding box for streets so long highways/avenues are not penalized by a far centroid
            let (px, py) = if is_house {
                (hx as f64 / UNIT, hy as f64 / UNIT)
            } else if e.kind == 1 {
                if let Some([w, n, ea, s]) = hot.map_or(e.ext, |h| h.street_ext(&e)) {
                    (lon.clamp(w as f64 / UNIT, ea as f64 / UNIT), lat.clamp(s as f64 / UNIT, n as f64 / UNIT))
                } else {
                    (e.lon(), e.lat())
                }
            } else {
                (e.lon(), e.lat())
            };
            let km = metres_kx(lon, lat, px, py, kx) / 1000.0;
            score += 2.0 / (1.0 + km as f32 / 3.0);
            if kind_hit {
                // objects of the kind asked for, nearest first, over the scale of the view: before anything that
                // only carries the word in its name
                score += 3.0 + 3.0 / (1.0 + km as f32 / kind_scale);
            }
        }
        // (v4: the name is in the cold record; reuse it when already loaded, else read only the name varint below)
        let hit_name = if s.v4 && !e.is_cold_loaded() { NONE } else { e.name };
        hits.push((Hit { shard, ent: id, num, interp, score, x: hx, y: hy }, hit_name, e.kind, tier));
    }
    stage::add(Stage::Score, t2);
    if TRACE.with(|t| *t) {
        eprintln!(
            "trace ({} words): expand {} µs (ids {:?}, ranges {:?}, bytes {:?}), gather {} µs ({} candidates, order {:?}), score {} µs ({} hits)",
            words.len(),
            (t1 - t0).as_micros(),
            exp.iter().map(|x| x.ids.len()).collect::<Vec<_>>(),
            exp.iter().map(|x| x.range.1 - x.range.0).collect::<Vec<_>>(),
            exp.iter().map(|x| x.bytes).collect::<Vec<_>>(),
            (t2 - t1).as_micros(),
            cands.len(),
            order,
            t2.elapsed().as_micros(),
            hits.len()
        );
    }
    // Top-k selection avoids O(N log N) full sort when hundreds/thousands of candidates survive scoring.
    // Ties: tier, then importance (entry order), then house number.
    let cmp_hit = |a: &(Hit, u32, u8, i8), b: &(Hit, u32, u8, i8)| {
        b.0.score
            .total_cmp(&a.0.score)
            .then_with(|| b.3.cmp(&a.3))
            .then_with(|| a.0.ent.cmp(&b.0.ent))
            .then_with(|| a.0.num.cmp(&b.0.num))
    };
    let top_k = (p.limit.saturating_mul(4)).max(40);
    let split = if hits.len() > top_k.saturating_mul(3) {
        let (head, _, _) = hits.select_nth_unstable_by(top_k, cmp_hit);
        head.sort_unstable_by(cmp_hit);
        top_k
    } else {
        hits.sort_unstable_by(cmp_hit);
        hits.len()
    };
    // the same thing twice (a station's building and its platform, two pieces of one street, a town node and
    // its boundary): once; distinct feature kinds sharing a name nearby (e.g. a street and a locality) stay separate.
    // A group led by an accessory is answered by a higher-tier member within `REPRESENT`, keeping the group's score.
    const REPRESENT: f32 = 0.5;
    let mut out: Vec<Hit> = Vec::with_capacity(p.limit);
    // (name, 0 for a house on a street else NONE, x, y, kind, tier, index in `out`)
    let mut kept: Vec<(u32, u32, i32, i32, u8, i8, usize)> = Vec::new();
    let mut push_dedup = |slice: &[(Hit, u32, u8, i8)]| {
        for &(h, name, kind, tier) in slice {
            let full = out.len() >= p.limit;
            // (sorted: when full, stop immediately if no kept entry is an accessory or nothing further can replace)
            if full
                && (!kept.iter().any(|k| k.5 < 0)
                    || out.iter().map(|o| o.score).fold(f32::MAX, f32::min) - h.score > REPRESENT)
            {
                break;
            }
            let name = if s.v4 && name == NONE { s.ent_name(h.ent) } else { name };
            let near_hit = |k: &(u32, u32, i32, i32, u8, i8, usize)| {
                metres(k.2 as f64 / UNIT, k.3 as f64 / UNIT, h.x as f64 / UNIT, h.y as f64 / UNIT) < 400.0
            };
            if let Some(k) =
                kept.iter_mut().find(|k| k.0 == name && k.4 == kind && (k.1 == NONE) == !h.is_street_house() && near_hit(k))
            {
                // (only an accessory is replaced)
                if k.5 < 0 && tier > k.5 && out[k.6].score - h.score <= REPRESENT {
                    out[k.6] = Hit { score: out[k.6].score, ..h };
                    k.5 = tier;
                }
                continue;
            }
            if full {
                continue;
            }
            kept.push((name, if h.is_street_house() { 0 } else { NONE }, h.x, h.y, kind, tier, out.len()));
            out.push(h);
        }
        out.len() >= p.limit
    };
    if !push_dedup(&hits[..split]) && split < hits.len() {
        hits[split..].sort_unstable_by(cmp_hit);
        push_dedup(&hits[split..]);
    }
    (out, full, kind_full)
}

/// Per-query-word diagnostic match breakdown returned only in opt-in debug mode (`&debug=1` / `--debug`).
#[derive(Debug, Clone)]
pub struct WordDebug {
    pub word: String,
    pub field: &'static str,
    pub match_type: &'static str,
    pub edit_distance: Option<u8>,
    pub matched: Option<String>,
}

/// Per-hit diagnostic explanation computed cold after search, solely for the final `<= limit` hits (#43).
#[derive(Debug, Clone)]
pub struct HitDebug {
    pub shard: String,
    pub score: f32,
    pub importance: f32,
    pub match_type: &'static str,
    pub max_edit_distance: u8,
    pub matched_fields: Vec<String>,
    pub postcode_match: Option<&'static str>,
    pub housenumber_match: Option<&'static str>,
    pub words: Vec<WordDebug>,
}

/// Cold diagnostic explainer for one returned hit. Never called on the normal serving path.
pub fn explain_hit(s: &Shard, p: &Query, hit: &Hit) -> HitDebug {
    let q_str = if p.filter.as_ref().and_then(|f| f.country.as_deref()).is_none() {
        text::strip_country_qualifier(&p.q).map_or(p.q.as_str(), |(stripped, _)| stripped)
    } else {
        p.q.as_str()
    };
    let langs = s.effective_langs();
    let all = words_of(q_str, langs);
    let mut last_text = all.last().is_some_and(|w| !w.as_bytes()[0].is_ascii_digit());
    let parsed = parse_of(q_str, text::PostcodeMode::from_cc(&s.meta.cc));
    let mut nums: Vec<(String, usize)> = parsed.nums.iter().take(32).cloned().collect();
    let preserve_last = last_text && !q_str.trim_end().ends_with('.');
    let (text_words, comma_word) = words_cached(&parsed.text, parsed.comma_at, langs, preserve_last);
    let syn = &s.meta.synonyms;
    let n_text = text_words.len().min(MAX_WORDS);
    let mut words: Vec<&str> = text_words
        .iter()
        .take(n_text)
        .enumerate()
        .map(|(i, w)| if preserve_last && i + 1 == n_text { w.as_str() } else { text::synonym_of(w.as_str(), syn) })
        .collect();
    let mut after_comma_mask: u32 = 0;
    if words.is_empty() {
        words = all.iter().take(MAX_WORDS).map(|w| text::synonym_of(w.as_str(), syn)).collect();
        nums.clear();
        last_text = true;
    } else if let Some(cw) = comma_word {
        for i in cw..words.len().min(32) {
            after_comma_mask |= 1 << i;
        }
    }
    if langs & text::DE != 0 && words.len() >= 3 {
        strip_de_place_qualifiers(&mut words, &mut after_comma_mask);
    }

    let e = s.ent(hit.ent);
    let mut toks = [0u32; 96];
    let n = e.tokens(&mut toks);
    let (nn, nw) = (e.nn as usize, e.nw as usize);
    let named = nn + e.nx as usize;
    let dict = s.dict();
    let mut buf = String::new();

    // Collect candidate field words with priority: name < alt < street/extra < class < adm_near < adm_far
    let mut field_words: Vec<(u8, &'static str, String)> = Vec::new();
    for (j, &tid) in toks[..n].iter().enumerate() {
        let (prio, field) = if j < nw {
            (0, "name")
        } else if j < named {
            (1, "alt")
        } else if e.kind == 2 && e.street != NONE {
            (2, "street")
        } else {
            (4, "adm_near")
        };
        field_words.push((prio, field, dict.get(tid, &mut buf).to_string()));
    }
    s.class(e.class).words(|tid| {
        field_words.push((3, "class", dict.get(tid, &mut buf).to_string()));
    });
    if e.adm != NONE {
        let a = s.adm(e.adm);
        a.near(|tid| field_words.push((4, "adm_near", dict.get(tid, &mut buf).to_string())));
        a.far(|tid| field_words.push((5, "adm_far", dict.get(tid, &mut buf).to_string())));
    }

    let is_de = s.meta.langs & text::DE != 0;
    struct WordCand<'a> {
        rank: u8,
        prio: u8,
        field: &'static str,
        match_type: &'static str,
        edit_distance: Option<u8>,
        matched: &'a str,
    }
    let match_one = |qw: &str, allow_prefix: bool| -> WordDebug {
        let mut best: Option<WordCand<'_>> = None;
        let qk = (is_de && qw.len() >= 4).then(|| text::koeln(qw));
        let qtr = text::translit(qw);
        for (prio, field, tw) in &field_words {
            let cand = if tw == qw {
                Some(WordCand { rank: 0, prio: *prio, field, match_type: "exact", edit_distance: Some(0), matched: tw.as_str() })
            } else if allow_prefix && tw.len() > qw.len() && tw.starts_with(qw) {
                Some(WordCand { rank: 1, prio: *prio, field, match_type: "prefix", edit_distance: Some(0), matched: tw.as_str() })
            } else if let Some(d) = text::word_distance(qw, tw, 2) {
                Some(WordCand {
                    rank: 1 + d as u8,
                    prio: *prio,
                    field,
                    match_type: "typo",
                    edit_distance: Some(d as u8),
                    matched: tw.as_str(),
                })
            } else if let Some(ref tr) = qtr {
                if tw == tr {
                    Some(WordCand { rank: 1, prio: *prio, field, match_type: "phonetic", edit_distance: Some(0), matched: tw.as_str() })
                } else {
                    None
                }
            } else if let Some(ref k) = qk {
                if tw.len() >= 4 && text::koeln(tw) == *k {
                    let d = text::word_distance(qw, tw, 3).map(|x| x as u8);
                    Some(WordCand { rank: 4, prio: *prio, field, match_type: "phonetic", edit_distance: d, matched: tw.as_str() })
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(c) = cand {
                if best.as_ref().is_none_or(|b| (c.rank, c.prio) < (b.rank, b.prio)) {
                    best = Some(c);
                }
            }
        }
        match best {
            Some(c) => WordDebug {
                word: qw.to_string(),
                field: c.field,
                match_type: c.match_type,
                edit_distance: c.edit_distance,
                matched: Some(c.matched.to_string()),
            },
            None => WordDebug {
                word: qw.to_string(),
                field: "none",
                match_type: "none",
                edit_distance: None,
                matched: None,
            },
        }
    };

    let mut word_dbg: Vec<WordDebug> = Vec::with_capacity(words.len());
    for (i, &qw) in words.iter().enumerate() {
        let allow_prefix = last_text && i + 1 == words.len();
        let d = match_one(qw, allow_prefix);
        if d.field == "none" {
            if let Some((stem, suf)) = text::split_suffix(qw, s.meta.langs) {
                let ds = match_one(stem, false);
                if ds.field != "none" {
                    word_dbg.push(ds);
                    word_dbg.push(match_one(suf, allow_prefix));
                    continue;
                }
            }
        }
        word_dbg.push(d);
    }

    let mut matched_fields: Vec<String> = Vec::new();
    let mut push_field = |f: &str| {
        if !matched_fields.iter().any(|x| x == f) {
            matched_fields.push(f.to_string());
        }
    };
    let mut any_alt = false;
    let mut max_ed: u8 = 0;
    for wd in &word_dbg {
        if wd.field != "none" {
            push_field(wd.field);
            if wd.field == "alt" {
                any_alt = true;
            }
        }
        if let Some(d) = wd.edit_distance {
            max_ed = max_ed.max(d);
        }
    }
    if any_alt {
        let strs = s.strs();
        let mut lbuf = String::new();
        let mut check_lang = |sid: u32, label: &str| {
            if sid == NONE {
                return;
            }
            let lw = text::words(strs.get(sid, &mut lbuf), langs);
            if word_dbg
                .iter()
                .any(|w| w.field == "alt" && w.matched.as_deref().is_some_and(|m| lw.iter().any(|x| x == m)))
            {
                push_field(label);
            }
        };
        check_lang(e.name_en, "name:en");
        s.for_each_lang_name(hit.ent, |code, sid| {
            if let Some(lbl) = s.lang_label(code) {
                let tag = format!("name:{lbl}");
                check_lang(sid, &tag);
            }
            true
        });
    }

    let postcode = if e.postcode != NONE {
        norm_num(s.strs().get(e.postcode, &mut buf))
    } else {
        String::new()
    };
    let hnr = if e.hnr != NONE {
        norm_num(s.strs().get(e.hnr, &mut buf))
    } else {
        String::new()
    };
    let mut postcode_match: Option<&'static str> = None;
    let mut housenumber_match: Option<&'static str> = if hit.num != NONE {
        Some("exact")
    } else if hit.interp != 0 {
        Some("interpolated")
    } else {
        None
    };
    let mut unmatched_num = false;
    for (k, (q, digits)) in nums.iter().enumerate() {
        let digits = *digits;
        let typing = !last_text && k + 1 == nums.len();
        if digits == 0 {
            if !postcode.is_empty() {
                let tail = if q.len() == 6 && q.as_bytes()[..4].iter().all(u8::is_ascii_digit) { 2 } else { 3 };
                if postcode == q.as_str() {
                    postcode_match = Some("exact");
                } else if postcode.len() > tail
                    && q.len() > tail
                    && postcode.get(..postcode.len() - tail).is_some_and(|d| Some(d) == q.get(..q.len() - tail))
                {
                    postcode_match = Some("prefix");
                } else if postcode_match.is_none() {
                    postcode_match = Some("mismatch");
                }
            }
            continue;
        }
        if !postcode.is_empty() && postcode == q.as_str() {
            postcode_match = Some("exact");
            continue;
        }
        if !hnr.is_empty() && hnr == q.as_str() {
            housenumber_match = Some("exact");
            continue;
        }
        if hit.num != NONE {
            if let Some((hn_text, _, _)) = s.num(&e, hit.num) {
                if norm_num(&hn_text) == q.as_str() {
                    housenumber_match = Some("exact");
                    continue;
                }
            }
        }
        if !postcode.is_empty() && digits >= 3 {
            if typing && postcode.starts_with(q.as_str()) {
                postcode_match = Some("prefix");
                continue;
            }
            if digits == 4 && postcode.len() == 5 && postcode.as_bytes()[0] == b'0' && &postcode[1..] == q.as_str() {
                postcode_match = Some("leading_zero");
                continue;
            }
            if postcode.len() == q.len() {
                if postcode_match.is_none() {
                    postcode_match = Some("mismatch");
                }
                continue;
            }
        }
        unmatched_num = true;
    }
    if matches!(postcode_match, Some("exact" | "prefix" | "leading_zero")) {
        push_field("postcode");
    }
    if matches!(housenumber_match, Some("exact" | "interpolated")) {
        push_field("housenumber");
    } else if unmatched_num && housenumber_match.is_none() {
        housenumber_match = Some("missing");
    }

    let match_type = if word_dbg.iter().any(|w| w.match_type == "none") {
        "partial"
    } else if word_dbg.iter().any(|w| w.match_type == "typo") {
        "typo"
    } else if word_dbg.iter().any(|w| w.match_type == "phonetic") {
        "phonetic"
    } else if word_dbg.iter().any(|w| w.match_type == "prefix") {
        "prefix"
    } else if !word_dbg.is_empty() && word_dbg.iter().all(|w| w.field == "class") {
        "class"
    } else {
        "exact"
    };

    HitDebug {
        shard: s.meta.cc.clone(),
        score: hit.score,
        importance: e.imp as f32 / 255.0,
        match_type,
        max_edit_distance: max_ed,
        matched_fields,
        postcode_match,
        housenumber_match,
        words: word_dbg,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn after_comma_mask_is_positional_when_words_repeat() {
        let p = text::parse("Am Graben 5, Wesel am Rhein");
        let (ws, cw) = words_cached(&p.text, p.comma_at, text::DE, false);
        assert_eq!(ws.as_slice(), &["am", "graben", "wesel", "am", "rhein"]);
        assert_eq!(cw, Some(2));
        let mut mask = 0u32;
        for i in cw.unwrap()..ws.len() {
            mask |= 1 << i;
        }
        assert_eq!(mask, 0b11100);
        let mut refs: Vec<&str> = ws.iter().map(String::as_str).collect();
        strip_de_place_qualifiers(&mut refs, &mut mask);
        // Pre-comma "am" in "Am Graben" stays untouched; only post-comma "am" in "Wesel am Rhein" is stripped.
        assert_eq!(refs, vec!["am", "graben", "wesel", "rhein"]);
        assert_eq!(mask, 0b1100);
    }
}
