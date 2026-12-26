//! Building a shard: every source hands in `Place`s, the builder joins streets and their house numbers, ranks
//! the entries and writes the file.
//!
//! Entries are numbered by rank (importance first), so every posting list starts with its most important
//! entries and a search that cannot look at all of a common word's entries looks at the best ones.
use crate::category;
use crate::format::{self, put, put_signed, Hot, Meta, Sec, SecWrite, Sections, Writer, CELL, ENT_BLOCK, HOT_BLOCK, NONE, PFX_KEY, PFX_MIN_WORDS, PFX_TOP};
use crate::text;
use std::collections::{BTreeMap, BinaryHeap, HashMap};
use std::hash::BuildHasherDefault;
use std::io;
use std::path::Path;

/// Fast hasher for the builder's maps (never iterated, so the shard is unchanged).
#[derive(Default)]
struct Fx(u64);
impl std::hash::Hasher for Fx {
    fn write(&mut self, b: &[u8]) {
        for c in b.chunks(8) {
            let mut w = [0u8; 8];
            w[..c.len()].copy_from_slice(c);
            self.0 = (self.0.rotate_left(5) ^ u64::from_le_bytes(w)).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
        }
    }
    fn finish(&self) -> u64 {
        self.0.rotate_left(26)
    }
}
type FxMap<K, V> = HashMap<K, V, BuildHasherDefault<Fx>>;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Kind {
    Place = 0,
    Street = 1,
    #[default]
    Poi = 2,
    /// an address without a name of its own: a house number on a street
    House = 3,
}

/// What a source knows about one object.
#[derive(Default, Clone, Debug)]
pub struct Place {
    pub kind: Kind,
    pub key: String,
    pub value: String,
    /// the name to show first, then every other name it is known by
    pub names: Vec<String>,
    pub name_en: String,
    pub housenumber: String,
    pub street: String,
    pub postcode: String,
    pub city: String,
    pub district: String,
    pub county: String,
    pub state: String,
    /// lower case ISO code
    pub cc: String,
    /// the neighbourhood or quarter in the town (Photon's `locality`)
    pub locality: String,
    pub lon: f64,
    pub lat: f64,
    /// west, north, east, south
    pub bbox: Option<[f64; 4]>,
    pub importance: f32,
    pub osm_type: u8,
    pub osm_id: u64,
    /// what it is as part of an address: "house", "street", "city", ... (format::ATYPE)
    pub atype: String,
    /// translated display names: (lang code: 1=de, 2=fr, 3=it, name)
    pub lang_names: Vec<(u8, String)>,
    /// translated admin names: (field: 0=city, 1=district, 2=county, 3=state, 4=locality, lang: 0=en,1=de,2=fr,3=it, text)
    pub adm_langs: Vec<(u8, u8, String)>,
    /// simplified street polylines in 1e-5 degree units (for reverse geocoding)
    pub lines: Vec<Vec<(i32, i32)>>,
    /// (languages, street key, first-name key), computed on a reading thread
    pub keys: Option<Box<(u64, String, String)>>,
}

/// Importance floor of a POI from its distinct translated names (from 3) and Wikidata; below the world-shard cut-off.
pub fn landmark_importance(translated: usize, wikidata: bool) -> f32 {
    let by_names = if translated >= 3 { (0.12 + 0.03 * translated as f32).min(0.30) } else { 0.0 };
    by_names.max(if wikidata { 0.11 } else { 0.0 })
}

impl Place {
    pub fn precompute_keys(&mut self, langs: u64) {
        let house = !self.housenumber.is_empty() && !self.street.is_empty();
        let street = self.kind == Kind::Street && self.names.first().is_some_and(|n| !n.is_empty());
        if !house && !street {
            return;
        }
        let ks = if house { street_key_text(&self.street, langs) } else { String::new() };
        let kn = if street { street_key_text(&self.names[0], langs) } else { String::new() };
        self.keys = Some(Box::new((langs, ks, kn)));
    }
}

/// A street of an address register with all its house numbers.
pub struct RegisterStreet {
    pub names: Vec<String>,
    pub postcode: String,
    pub city: String,
    pub district: String,
    pub cc: String,
    /// number as written, lon, lat
    pub numbers: Vec<(String, f64, f64)>,
}

/// Texts numbered in the order they are first seen. Each text is stored once: an open-addressing table of
/// ids finds it by its hash, which is kept so a reading thread's batch can hand it over with the text.
#[derive(Default)]
struct Interner {
    list: Vec<Box<str>>,
    hashes: Vec<u64>,
    /// at each slot the high half of the text's hash and its id + 1 in the low half, 0 for an empty slot;
    /// its length is a power of two, at most half full
    table: Vec<u64>,
}
const TAG: u64 = 0xffff_ffff_0000_0000;

/// The interner's hash of a text: 8 bytes a step.
fn str_hash(s: &str) -> u64 {
    const K: u64 = 0x51_7c_c1_b7_27_22_0a_95;
    let b = s.as_bytes();
    let mut h = (b.len() as u64).wrapping_mul(K);
    let (words, r) = b.as_chunks::<8>();
    for w in words {
        h = (h.rotate_left(5) ^ u64::from_le_bytes(*w)).wrapping_mul(K);
    }
    if !r.is_empty() {
        let mut w = [0u8; 8];
        w[..r.len()].copy_from_slice(r);
        h = (h.rotate_left(5) ^ u64::from_le_bytes(w)).wrapping_mul(K);
    }
    h ^ h >> 29
}

impl Interner {
    fn new() -> Interner {
        let mut i = Interner::default();
        i.id("");
        i
    }
    /// The slot of `s`, or the empty slot where it would go.
    fn slot(&self, s: &str, h: u64) -> usize {
        let mask = self.table.len() - 1;
        let mut at = h as usize & mask;
        loop {
            let t = self.table[at];
            if t == 0 {
                return at;
            }
            if t & TAG == h & TAG {
                let i = (t as u32 - 1) as usize;
                if self.hashes[i] == h && *self.list[i] == *s {
                    return at;
                }
            }
            at = (at + 1) & mask;
        }
    }
    /// Asks for the slot of hash `h` to be in the cache when it is looked up.
    fn prefetch(&self, h: u64) {
        #[cfg(target_arch = "x86_64")]
        if !self.table.is_empty() {
            let at = h as usize & (self.table.len() - 1);
            // SAFETY: a prefetch of an address inside the table never faults and has no effect on memory
            unsafe { std::arch::x86_64::_mm_prefetch(self.table.as_ptr().add(at) as *const i8, std::arch::x86_64::_MM_HINT_T0) };
        }
        #[cfg(not(target_arch = "x86_64"))]
        let _ = h;
    }
    fn grow(&mut self) {
        let len = (self.table.len() * 2).max(64);
        let mut table = vec![0u64; len];
        let mask = len - 1;
        for (i, &h) in self.hashes.iter().enumerate() {
            let mut at = h as usize & mask;
            while table[at] != 0 {
                at = (at + 1) & mask;
            }
            table[at] = h & TAG | (i as u64 + 1);
        }
        self.table = table;
    }
    fn id(&mut self, s: &str) -> u32 {
        let h = str_hash(s);
        if (self.list.len() + 1) * 2 > self.table.len() {
            self.grow();
        }
        let at = self.slot(s, h);
        if self.table[at] != 0 {
            return self.table[at] as u32 - 1;
        }
        let i = self.list.len() as u32;
        self.list.push(s.into());
        self.hashes.push(h);
        self.table[at] = h & TAG | (i as u64 + 1);
        i
    }
    /// The id of a text of another interner with its hash, taking the text over when it is new here.
    fn take(&mut self, s: &mut Box<str>, h: u64) -> u32 {
        if (self.list.len() + 1) * 2 > self.table.len() {
            self.grow();
        }
        let at = self.slot(s, h);
        if self.table[at] != 0 {
            return self.table[at] as u32 - 1;
        }
        let i = self.list.len() as u32;
        self.list.push(std::mem::take(s));
        self.hashes.push(h);
        self.table[at] = h & TAG | (i as u64 + 1);
        i
    }
    fn get(&self, id: u32) -> &str {
        &self.list[id as usize]
    }
}

struct Draft {
    kind: u8,
    rank: u8,
    osm_type: u8,
    /// its point and extent come from its house numbers
    from_houses: bool,
    /// a street of an address register
    register: bool,
    class: u32,
    names: Vec<u32>,
    name_en: u32,
    street: u32,
    hnr: u32,
    postcode: u32,
    adm: u32,
    // 1e-7 degrees
    x: i32,
    y: i32,
    ext: [i32; 4],
    imp: f32,
    span: f32,
    osm_id: u64,
    /// `(hn_str_id, x_e7, y_e7, packed_osm)`
    nums: Vec<(u32, i32, i32, u64)>,
    lang_names: Vec<(u8, u32)>,
    lines: Vec<Vec<(i32, i32)>>,
}

struct House {
    key: u32,
    street: u32,
    adm: u32,
    postcode: u32,
    hn: u32,
    x: i32,
    y: i32,
    osm: u64,
}

#[derive(Default, Debug, Clone)]
pub struct Stats {
    pub places: u64,
    pub streets: u64,
    pub street_pieces_joined: u64,
    /// pieces of streets made for the houses of a part of a town the street's entry does not name
    pub street_parts: u64,
    pub pois: u64,
    pub houses_seen: u64,
    pub register_streets: u64,
    pub register_numbers: u64,
    pub entries: u64,
    pub house_numbers: u64,
    pub words: u64,
    pub postings: u64,
    pub bytes: u64,
}

/// The shard format a new `Builder` writes: 4, or 3 for the one before (`tachyon build --format 3`).
pub static FORMAT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(4);
/// The layout revision of format 4 a new `Builder` writes (`tachyon build --format 4.1` for revision 1).
pub static REV: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(format::V4_REV);

/// Which named POIs (`Kind::Poi`) a build profile keeps (places, streets, and house numbers are controlled separately).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PoiMode {
    /// Keep every named POI (default server profile).
    #[default]
    All,
    /// Keep offline-navigation/everyday POIs (supermarkets, pharmacies, fuel, transit, food, lodging, healthcare, landmarks)
    /// and high-importance POIs (`importance >= 0.20`). House numbers attached to filtered-out POI buildings are still kept.
    Mobile,
    /// Drop all POI entries (keeps all places, streets, and house numbers including those carried by POI buildings).
    None,
}

/// Optional section/content knobs for compact mobile, embedded, and low-RAM server shards (`--profile mobile|address`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BuildOptions {
    pub house_osm: bool,
    pub sounds: bool,
    pub word_pairs: bool,
    pub geom: bool,
    pub coarse_geom: bool,
    pub houses: bool,
    pub poi_mode: PoiMode,
    pub keep_poi_ext: bool,
    pub keep_osm_id: bool,
    pub adm_langs: bool,
}
impl Default for BuildOptions {
    fn default() -> Self {
        Self::full()
    }
}
impl BuildOptions {
    pub const fn full() -> Self {
        Self {
            house_osm: true,
            sounds: true,
            word_pairs: true,
            geom: true,
            coarse_geom: false,
            houses: true,
            poi_mode: PoiMode::All,
            keep_poi_ext: true,
            keep_osm_id: true,
            adm_langs: true,
        }
    }
    /// Compact offline/mobile profile: keeps all places, streets, house numbers, navigation/everyday POIs, and
    /// coarse (~25m) street polylines for offline `/reverse`, omitting house OSM IDs, phonetic sounds, word pairs,
    /// POI extents, entry OSM IDs, and translated admin tables.
    pub const fn mobile() -> Self {
        Self {
            house_osm: false,
            sounds: false,
            word_pairs: false,
            geom: true,
            coarse_geom: true,
            houses: true,
            poi_mode: PoiMode::Mobile,
            keep_poi_ext: false,
            keep_osm_id: false,
            adm_langs: false,
        }
    }
    /// Pure address profile: keeps all places, streets, and house numbers, drops all POIs and optional auxiliary sections.
    pub const fn address() -> Self {
        Self {
            house_osm: false,
            sounds: false,
            word_pairs: false,
            geom: false,
            coarse_geom: false,
            houses: true,
            poi_mode: PoiMode::None,
            keep_poi_ext: false,
            keep_osm_id: false,
            adm_langs: false,
        }
    }
    /// Packs into a bitmask where `0` equals `BuildOptions::full()`.
    pub const fn to_bits(self) -> u32 {
        let mut b = 0u32;
        if !self.house_osm {
            b |= 1 << 0;
        }
        if !self.sounds {
            b |= 1 << 1;
        }
        if !self.word_pairs {
            b |= 1 << 2;
        }
        if !self.geom {
            b |= 1 << 3;
        }
        if self.coarse_geom {
            b |= 1 << 4;
        }
        if !self.houses {
            b |= 1 << 5;
        }
        b |= match self.poi_mode {
            PoiMode::All => 0,
            PoiMode::Mobile => 1 << 6,
            PoiMode::None => 2 << 6,
        };
        if !self.keep_poi_ext {
            b |= 1 << 8;
        }
        if !self.keep_osm_id {
            b |= 1 << 9;
        }
        if !self.adm_langs {
            b |= 1 << 10;
        }
        b
    }
    pub const fn from_bits(b: u32) -> Self {
        Self {
            house_osm: (b & (1 << 0)) == 0,
            sounds: (b & (1 << 1)) == 0,
            word_pairs: (b & (1 << 2)) == 0,
            geom: (b & (1 << 3)) == 0,
            coarse_geom: (b & (1 << 4)) != 0,
            houses: (b & (1 << 5)) == 0,
            poi_mode: match (b >> 6) & 3 {
                1 => PoiMode::Mobile,
                2 => PoiMode::None,
                _ => PoiMode::All,
            },
            keep_poi_ext: (b & (1 << 8)) == 0,
            keep_osm_id: (b & (1 << 9)) == 0,
            adm_langs: (b & (1 << 10)) == 0,
        }
    }
}

/// Default build options for CLI builds (`0` == `BuildOptions::full()`).
pub static OPTIONS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn set_default_options(opts: BuildOptions) {
    OPTIONS.store(opts.to_bits(), std::sync::atomic::Ordering::Relaxed);
}
pub fn default_options() -> BuildOptions {
    BuildOptions::from_bits(OPTIONS.load(std::sync::atomic::Ordering::Relaxed))
}

/// Whether a `Kind::Poi` object is kept in the `mobile` offline-navigation profile.
pub fn is_mobile_poi(key: &str, value: &str, importance: f32) -> bool {
    if importance >= 0.20 {
        return true;
    }
    match key {
        "healthcare" => true,
        "amenity" => matches!(
            value,
            "pharmacy"
                | "hospital"
                | "clinic"
                | "doctors"
                | "dentist"
                | "fuel"
                | "charging_station"
                | "parking"
                | "parking_entrance"
                | "restaurant"
                | "cafe"
                | "fast_food"
                | "bar"
                | "pub"
                | "biergarten"
                | "bakery"
                | "atm"
                | "bank"
                | "post_office"
                | "police"
                | "fire_station"
                | "townhall"
                | "library"
                | "university"
                | "college"
                | "school"
                | "kindergarten"
                | "cinema"
                | "theatre"
                | "bus_station"
                | "ferry_terminal"
                | "bicycle_rental"
                | "car_rental"
                | "toilets"
                | "marketplace"
                | "place_of_worship"
                | "community_centre"
        ),
        "shop" => matches!(
            value,
            "supermarket"
                | "convenience"
                | "bakery"
                | "butcher"
                | "chemist"
                | "department_store"
                | "mall"
                | "hardware"
                | "doityourself"
                | "electronics"
                | "bicycle"
                | "car_repair"
                | "optician"
                | "books"
                | "clothes"
                | "shoes"
                | "furniture"
                | "florist"
                | "kiosk"
                | "beverages"
                | "greengrocer"
                | "organic"
                | "variety_store"
        ),
        "tourism" => matches!(
            value,
            "hotel"
                | "motel"
                | "hostel"
                | "guest_house"
                | "apartment"
                | "camp_site"
                | "caravan_site"
                | "alpine_hut"
                | "museum"
                | "attraction"
                | "viewpoint"
                | "gallery"
                | "theme_park"
                | "zoo"
                | "aquarium"
                | "information"
                | "castle"
        ),
        "railway" | "public_transport" | "aeroway" => matches!(
            value,
            "station" | "halt" | "tram_stop" | "subway_entrance" | "stop_position" | "platform" | "aerodrome" | "terminal" | "helipad"
        ),
        "highway" => matches!(value, "bus_stop" | "services" | "rest_area" | "motorway_junction"),
        "leisure" => matches!(
            value,
            "park" | "swimming_pool" | "sports_centre" | "stadium" | "fitness_centre" | "playground" | "marina" | "beach_resort" | "water_park"
        ),
        "historic" => matches!(value, "castle" | "monument" | "memorial" | "ruins" | "archaeological_site"),
        "natural" => matches!(value, "peak" | "beach" | "glacier" | "spring" | "hot_spring" | "cave_entrance" | "waterfall"),
        _ => false,
    }
}

/// Ramer-Douglas-Peucker simplification for street polylines in `1e-5` deg units (~1 m/unit), preserving endpoints.
pub fn simplify_polyline(pts: &[(i32, i32)], tol: i32, max_pts: usize) -> Vec<(i32, i32)> {
    if pts.len() <= 2 {
        return pts.to_vec();
    }
    let tol_sq = (tol as i64) * (tol as i64);
    let mut keep = vec![false; pts.len()];
    keep[0] = true;
    keep[pts.len() - 1] = true;
    let mut stack = vec![(0usize, pts.len() - 1)];
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (ax, ay) = (pts[a].0 as i64, pts[a].1 as i64);
        let (bx, by) = (pts[b].0 as i64, pts[b].1 as i64);
        let (dx, dy) = (bx - ax, by - ay);
        let len_sq = dx * dx + dy * dy;
        let (mut best_i, mut best_d) = (a, -1i64);
        for (i, &(px, py)) in pts.iter().enumerate().take(b).skip(a + 1) {
            let (vx, vy) = (px as i64 - ax, py as i64 - ay);
            let d_sq = if len_sq == 0 {
                vx * vx + vy * vy
            } else {
                let cross = vx * dy - vy * dx;
                (cross * cross) / len_sq
            };
            if d_sq > best_d {
                best_d = d_sq;
                best_i = i;
            }
        }
        if best_d > tol_sq {
            keep[best_i] = true;
            stack.push((a, best_i));
            stack.push((best_i, b));
        }
    }
    let mut out: Vec<(i32, i32)> = pts.iter().zip(keep).filter_map(|(&p, k)| k.then_some(p)).collect();
    if out.len() > max_pts && max_pts >= 2 {
        let mut thin = Vec::with_capacity(max_pts);
        let last = out.len() - 1;
        for k in 0..max_pts {
            thin.push(out[k * last / (max_pts - 1)]);
        }
        out = thin;
    }
    out
}

pub struct Builder {
    pub cc: String,
    pub langs: u64,
    /// 4: hot rows and cold records; 3: one varint record an entry
    pub format: u8,
    /// the layout revision of format 4 (`format::V4_REV_MIN..=format::V4_REV`)
    pub rev: u8,
    /// Optional section/content knobs (default: `BuildOptions::full()`).
    pub options: BuildOptions,
    pub sources: Vec<String>,
    pub data_date: String,
    pub countries: BTreeMap<String, BTreeMap<String, String>>,
    /// optional custom `(abbr, canonical)` street-type synonyms stored in `Meta.synonyms` and applied on build+query
    pub synonyms: Vec<(String, String)>,
    /// optional extra `--name-langs` codes stored in `Meta.name_langs` (codes 4..=14 in `Sec::LangNames`)
    pub name_langs: Vec<String>,
    pub stats: Stats,
    /// texts, keys, place tuples and classes, numbered in the order places come in
    n: Numbers,
    /// how many places each tuple has (to weigh the vote below)
    adm_seen: Vec<u32>,
    /// consensus tally per (adm, field, lang): (votes matching local name, candidate alt str_id, alt Boyer-Moore count)
    adm_lang_votes: FxMap<(u32, u8, u8), (u32, u32, u32)>,
    /// entries and houses (on the merging thread during `add_batch`)
    m: Merge,
    merging: Option<(std::sync::mpsc::SyncSender<Vec<Rec>>, std::thread::JoinHandle<Merge>)>,
    /// records sent to the merging thread
    queued: u64,
}

/// The second half of `add`: entries, houses and street merging. Works on numbers only, so it can run on its own
/// thread.
#[derive(Default)]
struct Merge {
    drafts: Vec<Draft>,
    houses: Vec<House>,
    street_at: FxMap<(u32, u32, u32), u32>,
    by_name: FxMap<u32, Vec<u32>>,
    /// the town of each place tuple
    adm_city: Vec<u32>,
    stats: Stats,
}

/// A place with its texts numbered.
struct Rec {
    x: i32,
    y: i32,
    adm: u32,
    /// the town of `adm`
    city: u32,
    postcode: u32,
    /// translated admin names: (field, lang, text, whether it is the tuple's own name)
    adm_langs: Vec<(u8, u8, u32, bool)>,
    house: Option<House>,
    entry: Option<Box<Entry>>,
}
struct Entry {
    kind: Kind,
    osm_type: u8,
    osm_id: u64,
    names: Vec<u32>,
    /// a street's key
    key: u32,
    /// `NONE` for a non-highway street: set after merging (see `Builder::add`)
    class: u32,
    highway: bool,
    name_en: u32,
    street: u32,
    hnr: u32,
    lang_names: Vec<(u8, u32)>,
    rank: u8,
    /// raw importance, and with the street-class bonus
    importance: f32,
    imp: f32,
    ext: [i32; 4],
    span: f32,
    lines: Vec<Vec<(i32, i32)>>,
}

impl Merge {
    fn note_adm(&mut self, adm: u32, city: u32) {
        let a = adm as usize;
        if self.adm_city.len() <= a {
            self.adm_city.resize(a + 1, 0);
        }
        self.adm_city[a] = city;
    }
    /// Returns the index of a new entry, if one was made.
    fn apply(&mut self, r: Rec) -> Option<usize> {
        self.note_adm(r.adm, r.city);
        if let Some(h) = r.house {
            self.stats.houses_seen += 1;
            self.houses.push(h);
        }
        let e = r.entry?;
        let (x, y, city, postcode) = (r.x, r.y, r.city, r.postcode);
        if e.kind == Kind::Street {
            let key = e.key;
            let mut target = self.street_at.get(&(key, city, postcode)).copied();
            if target.is_none() {
                // a piece of a street already known under another postcode, or of a register street nearby;
                // never merge non-register streets across different towns
                let mut best = (1.5f64, None);
                for &i in self.by_name.get(&key).map(|v| v.as_slice()).unwrap_or(&[]) {
                    let d = &self.drafts[i as usize];
                    if !d.register && self.adm_city[d.adm as usize] != city {
                        continue;
                    }
                    let m = km(d.x, d.y, x, y);
                    if m < best.0 {
                        best = (m, Some(i));
                    }
                }
                target = best.1;
            }
            if let Some(i) = target {
                self.stats.street_pieces_joined += 1;
                let class = if e.highway { e.class } else { u32::MAX };
                let span = e.span;
                let d = &mut self.drafts[i as usize];
                if d.osm_id == 0 || span > d.span {
                    d.osm_type = e.osm_type;
                    d.osm_id = e.osm_id;
                    if class != u32::MAX {
                        d.class = class;
                    }
                    if d.nums.is_empty() {
                        d.x = x;
                        d.y = y;
                    }
                    d.span = span;
                }
                d.imp = d.imp.max(e.importance);
                let ext = e.ext;
                if ext != [0; 4] {
                    d.ext = if d.ext == [0; 4] {
                        ext
                    } else {
                        [d.ext[0].min(ext[0]), d.ext[1].max(ext[1]), d.ext[2].max(ext[2]), d.ext[3].min(ext[3])]
                    };
                }
                for n in &e.names[1..] {
                    if !d.names.contains(n) && d.names.len() < 12 {
                        d.names.push(*n);
                    }
                }
                for &(l, sid) in &e.lang_names {
                    if !d.lang_names.iter().any(|x| x.0 == l) {
                        d.lang_names.push((l, sid));
                    }
                }
                // every piece's line, up to a generous bound: a long street merged from many OSM ways
                // must keep geometry along its whole length. finish() subsamples to the reader's limit
                // across 2D spatial buckets so every arm and end stays covered (issue #18).
                for line in e.lines {
                    if d.lines.len() >= 512 {
                        break;
                    }
                    if line.len() >= 2 && !d.lines.iter().any(|l| l.first() == line.first() && l.last() == line.last()) {
                        d.lines.push(line);
                    }
                }
                return None;
            }
            let id = self.drafts.len() as u32;
            self.street_at.insert((key, city, postcode), id);
            self.by_name.entry(key).or_default().push(id);
            self.stats.streets += 1;
        } else if e.kind == Kind::Place {
            self.stats.places += 1;
        } else {
            self.stats.pois += 1;
        }
        let e = *e;
        self.drafts.push(Draft {
            kind: e.kind as u8,
            rank: e.rank,
            osm_type: e.osm_type,
            from_houses: false,
            register: false,
            class: e.class,
            names: e.names,
            name_en: e.name_en,
            street: e.street,
            hnr: e.hnr,
            postcode,
            adm: r.adm,
            x,
            y,
            ext: e.ext,
            imp: e.imp,
            span: e.span,
            osm_id: e.osm_id,
            nums: Vec::new(),
            lang_names: e.lang_names,
            lines: e.lines,
        });
        Some(self.drafts.len() - 1)
    }
}

fn e7(v: f64) -> i32 {
    (v * 1e7).round() as i32
}
fn unit(v7: i32) -> i32 {
    (v7 as f64 / 100.0).round() as i32
}
fn km(ax: i32, ay: i32, bx: i32, by: i32) -> f64 {
    let lat = (ay as f64 / 1e7).to_radians();
    ((ax - bx) as f64 / 1e7 * 111.32 * lat.cos()).hypot((ay - by) as f64 / 1e7 * 110.54)
}
fn leading(h: &str) -> u32 {
    let d: String = h.chars().take_while(|c| c.is_ascii_digit()).collect();
    d.parse().unwrap_or(u32::MAX)
}
pub fn norm_num(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}
pub fn street_key_text(name: &str, langs: u64) -> String {
    text::words(name, langs).join(" ")
}

/// Texts, street keys, place tuples and classes, each numbered in the order it is first seen. The builder has one;
/// a reading thread numbers a batch with one of its own (`number_batch`), and the builder takes that batch's numbers
/// over in the same order (`add_local`), so the shard is the same as when every place is numbered here.
struct Numbers {
    langs: u64,
    strs: Interner,
    keys: Interner,
    classes: Vec<(u32, u32)>,
    class_at: FxMap<(u32, u32), u32>,
    adms: Vec<[u32; 6]>,
    adm_at: FxMap<[u32; 6], u32>,
    /// The previous place's tuple, postcode and (street, key): usually the next one's too.
    last_adm: Option<u32>,
    last_postcode: u32,
    last_street: Option<(u32, u32)>,
}

impl Numbers {
    fn new(langs: u64) -> Numbers {
        Numbers {
            langs,
            strs: Interner::new(),
            keys: Interner::new(),
            classes: Vec::new(),
            class_at: FxMap::default(),
            adms: Vec::new(),
            adm_at: FxMap::default(),
            last_adm: None,
            last_postcode: 0,
            last_street: None,
        }
    }
    /// How many of each there are: what a place numbered so far has added.
    fn marks(&self) -> [u32; 4] {
        [self.strs.list.len() as u32, self.keys.list.len() as u32, self.adms.len() as u32, self.classes.len() as u32]
    }
    fn class(&mut self, key: &str, value: &str) -> u32 {
        let k = (self.strs.id(key), self.strs.id(value));
        if let Some(&c) = self.class_at.get(&k) {
            return c;
        }
        self.classes.push(k);
        self.class_at.insert(k, self.classes.len() as u32 - 1);
        self.classes.len() as u32 - 1
    }
    fn adm(&mut self, city: &str, district: &str, county: &str, state: &str, cc: &str, locality: &str) -> u32 {
        let k = [self.strs.id(city), self.strs.id(district), self.strs.id(county), self.strs.id(state), self.strs.id(cc), self.strs.id(locality)];
        self.adm_of(k)
    }
    fn adm_of(&mut self, k: [u32; 6]) -> u32 {
        if let Some(&a) = self.adm_at.get(&k) {
            return a;
        }
        self.adms.push(k);
        self.adm_at.insert(k, self.adms.len() as u32 - 1);
        self.adms.len() as u32 - 1
    }
    fn street_key(&mut self, name: &str) -> u32 {
        let k = street_key_text(name, self.langs);
        self.keys.id(&k)
    }
    /// Uses the precomputed key when the languages match.
    fn place_key(&mut self, p: &Place, first_name: bool) -> u32 {
        match p.keys.as_deref() {
            Some((langs, ks, kn)) if *langs == self.langs => self.keys.id(if first_name { kn } else { ks }),
            _ => self.street_key(if first_name { &p.names[0] } else { &p.street }),
        }
    }


    /// Reuses the previous tuple when its texts match.
    fn place_adm(&mut self, p: &Place) -> u32 {
        if let Some(a) = self.last_adm {
            let k = self.adms[a as usize];
            let s = &self.strs;
            if s.get(k[0]) == p.city
                && s.get(k[1]) == p.district
                && s.get(k[2]) == p.county
                && s.get(k[3]) == p.state
                && s.get(k[4]) == p.cc
                && s.get(k[5]) == p.locality
            {
                return a;
            }
        }
        let a = self.adm(&p.city, &p.district, &p.county, &p.state, &p.cc, &p.locality);
        self.last_adm = Some(a);
        a
    }
    fn place_postcode(&mut self, p: &Place) -> u32 {
        if self.strs.get(self.last_postcode) != p.postcode {
            self.last_postcode = self.strs.id(&p.postcode);
        }
        self.last_postcode
    }
    /// A house's (street, key), cached like `place_adm`.
    fn house_street(&mut self, p: &Place) -> (u32, u32) {
        if let Some((street, key)) = self.last_street {
            if self.strs.get(street) == p.street {
                return (street, key);
            }
        }
        let key = self.place_key(p, false);
        let street = self.strs.id(&p.street);
        self.last_street = Some((street, key));
        (street, key)
    }

    /// The first half of `add`: numbers texts, tuple and class. Tuples and classes are numbered in place order;
    /// string numbers don't matter (strings are sorted on write).
    fn rec(&mut self, p: &Place, lines: Vec<Vec<(i32, i32)>>, opts: BuildOptions) -> Rec {
        let (x, y) = (e7(p.lon), e7(p.lat));
        let adm = self.place_adm(p);
        let city = self.adms[adm as usize][0];
        let postcode = self.place_postcode(p);
        let mut adm_langs = Vec::new();
        if opts.adm_langs && !p.adm_langs.is_empty() {
            let cur = self.adms[adm as usize];
            for (field, lc, val) in &p.adm_langs {
                let v = val.trim();
                let slot = match *field {
                    0 => 0,
                    1 => 1,
                    2 => 2,
                    3 => 3,
                    4 => 5,
                    _ => continue,
                };
                if v.is_empty() || cur[slot] == 0 {
                    continue;
                }
                let sid = self.strs.id(v);
                adm_langs.push((*field, *lc, sid, sid == cur[slot]));
            }
        }
        let mut house = None;
        if opts.houses && !p.housenumber.is_empty() && !p.street.is_empty() && p.housenumber.len() <= 24 {
            let (street, key) = self.house_street(p);
            let hn = self.strs.id(p.housenumber.trim());
            let mut osm = if opts.house_osm { format::pack_osm(p.osm_type, p.osm_id) } else { 0 };
            if osm != 0 && p.kind == Kind::House {
                osm |= 1u64 << 61;
            }
            house = Some(House { key, street, adm, postcode, hn, x, y, osm });
        }
        let mut rec = Rec { x, y, adm, city, postcode, adm_langs, house, entry: None };
        if p.kind == Kind::House || p.names.is_empty() || p.names[0].is_empty() {
            return rec;
        }
        let poi = p.kind == Kind::Poi;
        if poi {
            match opts.poi_mode {
                PoiMode::All => {}
                PoiMode::Mobile => {
                    if !is_mobile_poi(&p.key, &p.value, p.importance) {
                        return rec;
                    }
                }
                PoiMode::None => return rec,
            }
        }
        let street = p.kind == Kind::Street;
        let highway = p.key == "highway";
        let names: Vec<u32> = p.names.iter().map(|n| self.strs.id(n)).collect();
        let key = if street { self.place_key(p, true) } else { 0 };
        // a non-highway street's class depends on the merge: `add` sets it afterwards
        let class = if !street || highway { self.class(&p.key, &p.value) } else { NONE };
        // subtle street-class tie-breaker (zero index size cost; breaks ties between equal street names)
        let bonus = if street && highway {
            match p.value.as_str() {
                "motorway" | "trunk" | "primary" => 0.02,
                "secondary" | "tertiary" => 0.01,
                "residential" | "living_street" | "pedestrian" => 0.005,
                _ => 0.0,
            }
        } else {
            0.0
        };
        let lines = if !opts.geom {
            Vec::new()
        } else if opts.coarse_geom {
            lines.into_iter().map(|l| simplify_polyline(&l, 25, 12)).filter(|l| l.len() >= 2).collect()
        } else {
            lines
        };
        let (osm_type, osm_id) = if opts.keep_osm_id { (p.osm_type, p.osm_id) } else { (0, 0) };
        let ext = if poi && !opts.keep_poi_ext {
            [0; 4]
        } else {
            p.bbox.map(|b| [e7(b[0]), e7(b[1]), e7(b[2]), e7(b[3])]).unwrap_or([0; 4])
        };
        rec.entry = Some(Box::new(Entry {
            kind: p.kind,
            osm_type,
            osm_id,
            names,
            key,
            class,
            highway,
            name_en: self.strs.id(&p.name_en),
            street: if poi { self.strs.id(&p.street) } else { 0 },
            hnr: if poi { self.strs.id(&p.housenumber) } else { 0 },
            lang_names: p.lang_names.iter().map(|(l, s)| (*l, self.strs.id(s))).collect(),
            rank: match p.kind {
                Kind::Street => 1,
                Kind::Place => format::atype(&p.atype) | format::psize(&p.key, &p.value) << 4,
                _ => {
                    if p.atype.is_empty() {
                        0
                    } else {
                        format::atype(&p.atype)
                    }
                }
            },
            importance: p.importance,
            imp: (p.importance + bonus).min(1.0),
            ext,
            span: p.bbox.map(|b| ((b[2] - b[0]).abs() + (b[1] - b[3]).abs()) as f32).unwrap_or(0.0),
            lines,
        }));
        rec
    }
}

#[allow(clippy::large_enum_variant)] // (boxing the common case would cost an allocation per place)
enum Item {
    /// a numbered place and `Numbers::marks` after it
    Rec(Rec, [u32; 4]),
    /// a non-highway street: its class depends on the merge, so the builder adds it itself (`Builder::add`)
    Raw(Box<Place>),
}

/// Places numbered on a reading thread with numbers of their own (see `Numbers`).
pub struct LocalBatch {
    strs: Vec<Box<str>>,
    str_hashes: Vec<u64>,
    keys: Vec<Box<str>>,
    key_hashes: Vec<u64>,
    adms: Vec<[u32; 6]>,
    classes: Vec<(u32, u32)>,
    items: Vec<Item>,
}
impl LocalBatch {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// The part of `add_batch` that needs no other place: numbers `places` for a shard of languages `langs`.
pub fn number_batch(langs: u64, places: Vec<Place>) -> LocalBatch {
    let opts = default_options();
    let mut n = Numbers::new(langs);
    let mut items = Vec::with_capacity(places.len());
    for mut p in places {
        if p.kind == Kind::Street && p.key != "highway" {
            items.push(Item::Raw(Box::new(p)));
            continue;
        }
        let lines = std::mem::take(&mut p.lines);
        let r = n.rec(&p, lines, opts);
        items.push(Item::Rec(r, n.marks()));
    }
    LocalBatch { strs: n.strs.list, str_hashes: n.strs.hashes, keys: n.keys.list, key_hashes: n.keys.hashes, adms: n.adms, classes: n.classes, items }
}

/// A batch's numbers in the builder's: filled up to a place's marks just before that place.
#[derive(Default)]
struct Remap {
    strs: Vec<u32>,
    keys: Vec<u32>,
    adms: Vec<u32>,
    classes: Vec<u32>,
}
impl Remap {
    /// Takes the batch's new texts over (what is left of them is empty).
    fn advance(&mut self, n: &mut Numbers, lb: &mut LocalBatch, marks: [u32; 4]) {
        // (the batch's next texts are looked up soon: their slots are fetched ahead)
        const AHEAD: usize = 12;
        for i in self.strs.len()..marks[0] as usize {
            if let Some(&h) = lb.str_hashes.get(i + AHEAD) {
                n.strs.prefetch(h);
            }
            self.strs.push(n.strs.take(&mut lb.strs[i], lb.str_hashes[i]));
        }
        for i in self.keys.len()..marks[1] as usize {
            if let Some(&h) = lb.key_hashes.get(i + AHEAD) {
                n.keys.prefetch(h);
            }
            self.keys.push(n.keys.take(&mut lb.keys[i], lb.key_hashes[i]));
        }
        for a in &lb.adms[self.adms.len()..marks[2] as usize] {
            let k = a.map(|x| self.strs[x as usize]);
            self.adms.push(n.adm_of(k));
        }
        for &(k, v) in &lb.classes[self.classes.len()..marks[3] as usize] {
            let k = (self.strs[k as usize], self.strs[v as usize]);
            let c = match n.class_at.get(&k) {
                Some(&c) => c,
                None => {
                    n.classes.push(k);
                    n.class_at.insert(k, n.classes.len() as u32 - 1);
                    n.classes.len() as u32 - 1
                }
            };
            self.classes.push(c);
        }
    }
    fn rec(&self, r: &mut Rec) {
        let s = |x: u32| self.strs[x as usize];
        r.adm = self.adms[r.adm as usize];
        r.city = s(r.city);
        r.postcode = s(r.postcode);
        r.adm_langs.iter_mut().for_each(|x| x.2 = s(x.2));
        if let Some(h) = r.house.as_mut() {
            h.key = self.keys[h.key as usize];
            h.street = s(h.street);
            h.adm = self.adms[h.adm as usize];
            h.postcode = s(h.postcode);
            h.hn = s(h.hn);
        }
        if let Some(e) = r.entry.as_mut() {
            e.names.iter_mut().for_each(|x| *x = s(*x));
            e.key = self.keys[e.key as usize];
            if e.class != NONE {
                e.class = self.classes[e.class as usize];
            }
            e.name_en = s(e.name_en);
            e.street = s(e.street);
            e.hnr = s(e.hnr);
            e.lang_names.iter_mut().for_each(|x| x.1 = s(x.1));
        }
    }
}

impl Builder {
    pub fn new(cc: &str, langs: u64) -> Builder {
        Builder {
            cc: cc.to_string(),
            langs,
            format: FORMAT.load(std::sync::atomic::Ordering::Relaxed),
            rev: REV.load(std::sync::atomic::Ordering::Relaxed),
            options: default_options(),
            sources: Vec::new(),
            data_date: String::new(),
            countries: BTreeMap::new(),
            synonyms: Vec::new(),
            name_langs: Vec::new(),
            stats: Stats::default(),
            n: Numbers::new(langs),
            adm_seen: Vec::new(),
            adm_lang_votes: FxMap::default(),
            m: Merge::default(),
            merging: None,
            queued: 0,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.m.drafts.is_empty() && self.m.houses.is_empty() && self.queued == 0
    }
    /// Joins the merging thread.
    fn settle(&mut self) {
        if let Some((tx, h)) = self.merging.take() {
            drop(tx);
            let mut m = h.join().expect("the merging thread");
            let s = std::mem::take(&mut m.stats);
            self.stats.houses_seen += s.houses_seen;
            self.stats.street_pieces_joined += s.street_pieces_joined;
            self.stats.streets += s.streets;
            self.stats.places += s.places;
            self.stats.pois += s.pois;
            self.m = m;
        }
    }
    /// Sends records to the merging thread, starting it if needed.
    fn queue(&mut self, recs: Vec<Rec>) {
        if recs.is_empty() {
            return;
        }
        if self.merging.is_none() {
            let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<Rec>>(4);
            let mut m = std::mem::take(&mut self.m);
            let h = std::thread::Builder::new()
                .name(format!("merge {}", self.cc))
                .spawn(move || {
                    for batch in rx {
                        for r in batch {
                            m.apply(r);
                        }
                    }
                    m
                })
                .expect("a merging thread");
            self.merging = Some((tx, h));
        }
        self.queued += recs.len() as u64;
        let (tx, _) = self.merging.as_ref().unwrap();
        tx.send(recs).expect("the merging thread stopped");
    }
    pub fn add_register_street(&mut self, s: RegisterStreet) {
        if s.names.is_empty() || s.numbers.is_empty() {
            return;
        }
        self.settle();
        let key = self.n.street_key(&s.names[0]);
        let adm = self.n.adm(&s.city, &s.district, "", "", &s.cc, "");
        let postcode = self.n.strs.id(&s.postcode);
        let class = self.n.class("highway", "residential");
        let names = s.names.iter().map(|n| self.n.strs.id(n)).collect();
        let mut nums = Vec::with_capacity(s.numbers.len());
        let (mut x, mut y) = (0, 0);
        for (h, lon, lat) in &s.numbers {
            (x, y) = (e7(*lon), e7(*lat));
            if !h.is_empty() {
                nums.push((self.n.strs.id(h), x, y, 0));
            }
        }
        self.stats.register_streets += 1;
        self.stats.register_numbers += nums.len() as u64;
        // (a street's weight before the map's importance joins it: how many houses it has)
        let imp = 0.05 + 0.01 * (s.numbers.len() as f32).ln_1p().min(5.0);
        let (ext, px, py) = spread(s.numbers.iter().map(|n| (e7(n.1), e7(n.2)))).unwrap_or(([0; 4], x, y));
        let id = self.m.drafts.len() as u32;
        self.m.drafts.push(Draft {
            kind: Kind::Street as u8,
            rank: 1,
            osm_type: 0,
            from_houses: false,
            register: true,
            class,
            names,
            name_en: 0,
            street: 0,
            hnr: 0,
            postcode,
            adm,
            x: px,
            y: py,
            ext,
            imp,
            span: 0.0,
            osm_id: 0,
            nums,
            lang_names: Vec::new(),
            lines: Vec::new(),
        });
        let city = self.n.adms[adm as usize][0];
        self.m.note_adm(adm, city);
        self.m.street_at.insert((key, city, postcode), id);
        self.m.by_name.entry(key).or_default().push(id);
    }

    /// Counts a place for its tuple and its vote on the tuple's translated names. In place order.
    fn vote(&mut self, r: &Rec) {
        let adm = r.adm;
        if self.adm_seen.len() <= adm as usize {
            self.adm_seen.resize(adm as usize + 1, 0);
        }
        self.adm_seen[adm as usize] = self.adm_seen[adm as usize].saturating_add(1);
        for &(field, lc, s_id, own) in &r.adm_langs {
            let e = self.adm_lang_votes.entry((adm, field, lc)).or_insert((0, 0, 0));
            if own {
                e.0 = e.0.saturating_add(1);
            } else if e.2 == 0 {
                e.1 = s_id;
                e.2 = 1;
            } else if e.1 == s_id {
                e.2 = e.2.saturating_add(1);
            } else {
                e.2 -= 1;
            }
        }
    }

    /// Adds one place without the pipeline.
    pub fn add(&mut self, p: &Place) {
        self.settle();
        let rec = self.n.rec(p, p.lines.clone(), self.options);
        self.vote(&rec);
        let late_class = rec.entry.as_ref().is_some_and(|e| e.class == NONE);
        let made = self.m.apply(rec);
        let s = std::mem::take(&mut self.m.stats);
        self.stats.houses_seen += s.houses_seen;
        self.stats.street_pieces_joined += s.street_pieces_joined;
        self.stats.streets += s.streets;
        self.stats.places += s.places;
        self.stats.pois += s.pois;
        if let (true, Some(i)) = (late_class, made) {
            self.m.drafts[i].class = self.n.class(&p.key, &p.value);
        }
    }

    /// Numbers a batch here while the merging thread handles the previous one. Takes the places' lines.
    pub fn add_batch(&mut self, batch: &mut [Place]) {
        let mut recs = Vec::with_capacity(batch.len());
        for p in batch.iter_mut() {
            if p.kind == Kind::Street && p.key != "highway" {
                // rare, see `rec`
                self.queue(std::mem::take(&mut recs));
                self.add(p);
                continue;
            }
            let lines = std::mem::take(&mut p.lines);
            let r = self.n.rec(p, lines, self.options);
            self.vote(&r);
            if r.house.is_some() || r.entry.is_some() {
                recs.push(r);
            }
        }
        self.queue(recs);
    }

    /// Adds a batch numbered on a reading thread, in order: before each place, the texts, keys, tuples and classes
    /// it was first to number get the builder's numbers, so they are numbered as if the place were added here.
    /// Takes the batch's places; what is left of it can be dropped anywhere.
    pub fn add_local(&mut self, lb: &mut LocalBatch) {
        let items = std::mem::take(&mut lb.items);
        let mut map = Remap::default();
        let mut recs = Vec::with_capacity(items.len());
        for item in items {
            match item {
                Item::Rec(mut r, marks) => {
                    map.advance(&mut self.n, lb, marks);
                    map.rec(&mut r);
                    self.vote(&r);
                    if r.house.is_some() || r.entry.is_some() {
                        recs.push(r);
                    }
                }
                Item::Raw(p) => {
                    self.queue(std::mem::take(&mut recs));
                    self.add(&p);
                }
            }
        }
        self.queue(recs);
    }

    /// House numbers onto their streets: the street of that name in that town and postcode, else the nearest
    /// street of that name, else a street made of the addresses themselves.
    /// The street a house belongs to, if it is known: by name, town and postcode, else the nearest of that name
    /// within 2 km.
    fn street_of(&self, h: &House) -> Option<u32> {
        let city = self.n.adms[h.adm as usize][0];
        if let Some(&t) = self.m.street_at.get(&(h.key, city, h.postcode)) {
            return Some(t);
        }
        let mut best = (2.0f64, None);
        for &i in self.m.by_name.get(&h.key).map(|v| v.as_slice()).unwrap_or(&[]) {
            let d = &self.m.drafts[i as usize];
            // (a street of the same name in the next town is another street; a register names towns its own way,
            // so its streets are matched by distance alone)
            if !d.register && self.n.adms[d.adm as usize][0] != city {
                continue;
            }
            let m = km(d.x, d.y, h.x, h.y);
            if m < best.0 {
                best = (m, Some(i));
            }
        }
        best.1
    }

    fn attach_houses(&mut self) {
        let houses = std::mem::take(&mut self.m.houses);
        let class = self.n.class("highway", "residential");
        let empty = self.n.strs.id("");
        // pieces of a street for the houses of one part of the town (suburb or district) that the street's own
        // entry does not name: "Fischerweg 5a, Nofels" where the street is known as "Fischerweg, Feldkirch"
        let mut part_at: HashMap<(u32, u32, u32, u32), u32> = HashMap::new();
        // (piece, the street it was taken from)
        let mut taken: Vec<(u32, u32)> = Vec::new();
        // a register's street that names no part of the town takes the part most of its houses on the map name
        // (the others get pieces of their own, below)
        let mut tally: HashMap<(u32, u32), u32> = HashMap::new();
        // (and the county, state and locality a register does not name, from its houses on the map)
        let mut above: HashMap<u32, (u32, u32, u32)> = HashMap::new();
        // majority postcode of houses on each non-register street (fixes merged multi-postcode streets
        // where an early way segment carried a minority/PO-box postcode)
        let mut pc_tally: HashMap<(u32, u32), u32> = HashMap::new();
        for h in &houses {
            let part = self.n.adms[h.adm as usize][1];
            let Some(t) = self.street_of(h) else { continue };
            let d = &self.m.drafts[t as usize];
            if d.register {
                let ha = self.n.adms[h.adm as usize];
                if ha[3] != empty || ha[5] != empty {
                    let e = above.entry(t).or_insert((empty, empty, empty));
                    if e.0 == empty && ha[2] != empty {
                        e.0 = ha[2];
                    }
                    if e.1 == empty && ha[3] != empty {
                        e.1 = ha[3];
                    }
                    if e.2 == empty && ha[5] != empty {
                        e.2 = ha[5];
                    }
                }
                if part != empty && self.n.adms[d.adm as usize][1] == empty {
                    *tally.entry((t, part)).or_default() += 1;
                }
            } else if h.postcode != empty {
                *pc_tally.entry((t, h.postcode)).or_default() += 1;
            }
        }
        let mut most: HashMap<u32, (u32, u32)> = HashMap::new();
        for (&(t, part), &n) in &tally {
            let m = most.entry(t).or_insert((0, part));
            if (n, part) > (m.0, m.1) {
                *m = (n, part);
            }
        }
        let mut most_pc: HashMap<u32, (u32, bool, u32)> = HashMap::new();
        for (&(t, pc), &n) in &pc_tally {
            let keep = self.m.drafts[t as usize].postcode == pc;
            let m = most_pc.entry(t).or_insert((0, false, pc));
            if (n, keep, self.n.strs.get(pc)) > (m.0, m.1, self.n.strs.get(m.2)) {
                *m = (n, keep, pc);
            }
        }
        // in street order: new tuples are numbered as they are first seen, and a HashMap's order changes per run
        let mut most: Vec<_> = most.into_iter().collect();
        most.sort_unstable_by_key(|e| e.0);
        let mut above: Vec<_> = above.into_iter().collect();
        above.sort_unstable_by_key(|e| e.0);
        let mut most_pc: Vec<_> = most_pc.into_iter().collect();
        most_pc.sort_unstable_by_key(|e| e.0);
        for (t, (_, part)) in most {
            let mut k = self.n.adms[self.m.drafts[t as usize].adm as usize];
            k[1] = part;
            self.m.drafts[t as usize].adm = self.n.adm_of(k);
        }
        for (t, (_, _, pc)) in most_pc {
            self.m.drafts[t as usize].postcode = pc;
        }
        for (t, (county, state, loc)) in above {
            let mut k = self.n.adms[self.m.drafts[t as usize].adm as usize];
            let mut changed = false;
            if k[2] == empty && county != empty {
                k[2] = county;
                changed = true;
            }
            if k[3] == empty && state != empty {
                k[3] = state;
                changed = true;
            }
            if k[5] == empty && loc != empty {
                k[5] = loc;
                changed = true;
            }
            if changed {
                self.m.drafts[t as usize].adm = self.n.adm_of(k);
            }
        }
        for h in &houses {
            let city = self.n.adms[h.adm as usize][0];
            let part = self.n.adms[h.adm as usize][1];
            let mut target = self.street_of(h);
            if let Some(t) = target {
                let d = &self.m.drafts[t as usize];
                let d_part = self.n.adms[d.adm as usize][1];
                let diff_part = part != empty && d_part != part;
                let diff_pc = !d.register && h.postcode != empty && d.postcode != h.postcode;
                if diff_part || diff_pc {
                    let (p_osm_type, p_osm_id, p_class, p_imp) = (d.osm_type, d.osm_id, d.class, d.imp);
                    let piece_part = if part != empty { part } else { d_part };
                    let piece_pc = if h.postcode != empty { h.postcode } else { d.postcode };
                    let piece_adm = if part != empty { h.adm } else { d.adm };
                    let piece_imp = if diff_pc && !diff_part { (p_imp - 0.02).max(0.05) } else { 0.05 };
                    let piece = *part_at.entry((h.key, city, piece_pc, piece_part)).or_insert_with(|| {
                        let id = self.m.drafts.len() as u32;
                        self.m.drafts.push(Draft {
                            kind: Kind::Street as u8,
                            rank: 1,
                            osm_type: p_osm_type,
                            from_houses: true,
                            register: false,
                            class: p_class,
                            names: vec![h.street],
                            name_en: 0,
                            street: 0,
                            hnr: 0,
                            postcode: piece_pc,
                            adm: piece_adm,
                            x: h.x,
                            y: h.y,
                            ext: [0; 4],
                            imp: piece_imp,
                            span: 0.0,
                            osm_id: p_osm_id,
                            nums: Vec::new(),
                            lang_names: Vec::new(),
                            lines: Vec::new(),
                        });
                        self.stats.streets += 1;
                        self.stats.street_parts += 1;
                        id
                    });
                    taken.push((piece, t));
                    target = Some(piece);
                }
            }
            let i = target.unwrap_or_else(|| {
                let id = self.m.drafts.len() as u32;
                self.m.drafts.push(Draft {
                    kind: Kind::Street as u8,
                    rank: 1,
                    osm_type: 0,
                    from_houses: true,
                    register: false,
                    class,
                    names: vec![h.street],
                    name_en: 0,
                    street: 0,
                    hnr: 0,
                    postcode: h.postcode,
                    adm: h.adm,
                    x: h.x,
                    y: h.y,
                    ext: [0; 4],
                    imp: 0.05,
                    span: 0.0,
                    osm_id: 0,
                    nums: Vec::new(),
                    lang_names: Vec::new(),
                    lines: Vec::new(),
                });
                self.m.street_at.insert((h.key, city, h.postcode), id);
                self.m.by_name.entry(h.key).or_default().push(id);
                self.stats.streets += 1;
                id
            });
            let d = &mut self.m.drafts[i as usize];
            if d.nums.len() < 30_000 {
                d.nums.push((h.hn, h.x, h.y, h.osm));
            }
        }
        // a number a piece holds is not also on the street it was taken from (a register's street names the same
        // houses without the part of the town)
        taken.sort_unstable();
        taken.dedup();
        for &(piece, from) in &taken {
            if !self.m.drafts[from as usize].register {
                continue;
            }
            let have: std::collections::HashSet<String> = self.m.drafts[piece as usize].nums.iter().map(|n| norm_num(self.n.strs.get(n.0))).collect();
            let strs = &self.n.strs;
            self.m.drafts[from as usize].nums.retain(|n| !have.contains(&norm_num(strs.get(n.0))));
        }
        for d in self.m.drafts.iter_mut().filter(|d| d.from_houses) {
            if let Some((ext, x, y)) = spread(d.nums.iter().map(|n| (n.1, n.2))) {
                (d.x, d.y) = (x, y);
                if d.nums.len() > 1 {
                    d.ext = ext;
                }
            }
            d.imp = 0.05 + 0.01 * (d.nums.len() as f32).ln_1p().min(5.0);
        }
    }

    pub fn finish(mut self, out: &Path, built: &str) -> io::Result<Stats> {
        self.settle();
        self.attach_houses();
        self.m.street_at = FxMap::default();
        self.m.by_name = FxMap::default();
        let langs = self.langs;
        let mut synonyms = self.synonyms.clone();
        if !synonyms.is_empty() {
            synonyms.sort_by(|a, b| a.0.cmp(&b.0));
            synonyms.dedup_by(|a, b| a.0 == b.0);
            synonyms.truncate(text::MAX_SYNONYMS);
        }
        let synonyms_ref = &synonyms;
        let strs = &self.n.strs;
        let classes = &self.n.classes;

        // ---- rank: importance, places a little before streets before objects
        let rank = |d: &Draft| {
            d.imp
                + match (d.kind, strs.get(classes[d.class as usize].1)) {
                    (0, "city") => 0.3,
                    (0, "town") => 0.2,
                    (0, "village" | "suburb" | "borough") => 0.1,
                    (0, _) => 0.02,
                    (1, _) => 0.03,
                    _ => 0.0,
                }
        };
        let mut drafts = std::mem::take(&mut self.m.drafts);
        drafts.sort_by(|a, b| rank(b).total_cmp(&rank(a)));
        let n = drafts.len();

        // ---- house numbers in order, each spelling once (the first source to name it wins), in parallel
        let par = threads();
        std::thread::scope(|sc| {
            for part in drafts.chunks_mut(n.div_ceil(par).max(1024)) {
                sc.spawn(move || {
                    type KeyedNum = (u32, String, (u32, i32, i32, u64));
                    for d in part.iter_mut().filter(|d| !d.nums.is_empty()) {
                        let mut keyed: Vec<KeyedNum> =
                            d.nums.drain(..).map(|n| (leading(strs.get(n.0)), norm_num(strs.get(n.0)), n)).collect();
                        keyed.sort_by(|a, b| (a.0, a.1.len(), &a.1).cmp(&(b.0, b.1.len(), &b.1)));
                        keyed.dedup_by(|a, b| {
                            if a.1 == b.1 {
                                const FROM_HOUSE: u64 = 1u64 << 61;
                                if a.2.3 != 0 && (b.2.3 == 0 || ((b.2.3 & FROM_HOUSE) == 0 && (a.2.3 & FROM_HOUSE) != 0)) {
                                    b.2.3 = a.2.3;
                                }
                                true
                            } else {
                                false
                            }
                        });
                        d.nums = keyed.into_iter().map(|k| k.2).collect();
                        d.nums.shrink_to_fit();
                    }
                    for d in part.iter_mut() {
                        pick_lines(d);
                    }
                });
            }
        });

        // ---- words of every entry, place tuple and class: computed in parallel, numbered in a dictionary split
        // by hash, then sorted and renumbered (so the result depends on neither)
        let mut words = Words::new(par);
        let mut tok: Vec<u32> = Vec::new();
        let mut tok_at: Vec<u32> = Vec::with_capacity(n + 1);
        let mut counts: Vec<[u8; 4]> = Vec::with_capacity(n);
        let mut joined: Vec<bool> = Vec::with_capacity(n);
        for block in drafts.chunks(1 << 16) {
            let parts = on_threads(block, par, |d| entry_words(d, strs, langs, synonyms_ref));
            let items: Vec<&EntryWords> = parts.iter().flatten().collect();
            let ids = words.ids(&items.iter().map(|e| (&e.texts[..], &e.hash[..])).collect::<Vec<_>>());
            let mut at = 0;
            for e in items {
                let ids = &ids[at..at + e.texts.len()];
                at += e.texts.len();
                tok_at.push(tok.len() as u32);
                joined.push(e.join);
                counts.push([e.nw, e.nn.len() as u8, e.xx.len() as u8, e.cc.len() as u8]);
                tok.extend(e.nn.iter().chain(&e.xx).chain(&e.cc).map(|&i| ids[i as usize]));
            }
        }
        tok_at.push(tok.len() as u32);
        // Resolve translated admin names by consensus: reject minority/outlier tags (e.g. a border node whose
        // addr:city disagrees with its enclosing boundary) so one mistagged object cannot poison a shared adm tuple.
        let mut adm_langs: BTreeMap<(u32, u8, u8), u32> = BTreeMap::new();
        for (&(adm, field, lc), &(local_votes, cand, alt_votes)) in &self.adm_lang_votes {
            let seen = self.adm_seen.get(adm as usize).copied().unwrap_or(0);
            if cand != 0 && alt_votes > local_votes && (seen < 4 || alt_votes.saturating_mul(4) >= seen) {
                adm_langs.insert((adm, field, lc), cand);
            }
        }
        let countries = &self.countries;
        let adm_list: Vec<(u32, [u32; 6])> = self.n.adms.iter().enumerate().map(|(i, a)| (i as u32, *a)).collect();
        let adm_langs_ref = &adm_langs;
        let adm_parts = on_threads(&adm_list, par, |(i, a)| adm_words(*i, a, adm_langs_ref, strs, countries, langs));
        let adm_items: Vec<&ListWords> = adm_parts.iter().flatten().collect();
        let adm_ids = words.ids(&adm_items.iter().map(|e| (&e.texts[..], &e.hash[..])).collect::<Vec<_>>());
        let class_items: Vec<ListWords> = classes.iter().map(|&(k, v)| class_words_of(strs.get(k), strs.get(v), langs)).collect();
        let class_ids = words.ids(&class_items.iter().map(|e| (&e.texts[..], &e.hash[..])).collect::<Vec<_>>());
        // the dictionary sorted (words that begin alike are one range), numbers rewritten
        let (dict, final_id) = words.finish();
        let n_words = dict.len();
        let fin = |t: u32| final_id[(t & 7) as usize][(t >> 3) as usize];
        std::thread::scope(|sc| {
            let piece = tok.len().div_ceil(par).max(1 << 16);
            for part in tok.chunks_mut(piece) {
                sc.spawn(|| part.iter_mut().for_each(|t| *t = fin(*t)));
            }
        });
        let mut at = 0;
        let mut adm_words: Vec<(Vec<u32>, Vec<u32>)> = Vec::with_capacity(adm_items.len());
        for e in &adm_items {
            let ids = &adm_ids[at..at + e.texts.len()];
            at += e.texts.len();
            adm_words.push((e.a.iter().map(|&i| fin(ids[i as usize])).collect(), e.b.iter().map(|&i| fin(ids[i as usize])).collect()));
        }
        let mut at = 0;
        let mut class_words: Vec<Vec<u32>> = Vec::with_capacity(class_items.len());
        for e in &class_items {
            let ids = &class_ids[at..at + e.texts.len()];
            at += e.texts.len();
            class_words.push(e.a.iter().map(|&i| fin(ids[i as usize])).collect());
        }
        drop((adm_parts, class_items, adm_ids, class_ids, final_id));

        // ---- postings: an entry is listed under its names, its extras, its street's words and what its kind is called
        let mut post_at = vec![0u32; n_words + 1];
        let each_word = |i: usize, f: &mut dyn FnMut(u32)| {
            for &t in &tok[tok_at[i] as usize..tok_at[i + 1] as usize] {
                f(t);
            }
            for &t in &class_words[drafts[i].class as usize] {
                f(t);
            }
        };
        for i in 0..n {
            each_word(i, &mut |t| post_at[t as usize + 1] += 1);
        }
        for i in 0..n_words {
            post_at[i + 1] += post_at[i];
        }
        let mut fill = post_at.clone();
        let mut post = vec![0u32; post_at[n_words] as usize];
        for i in 0..n {
            each_word(i, &mut |t| {
                post[fill[t as usize] as usize] = i as u32;
                fill[t as usize] += 1;
            });
        }
        drop(fill);
        let list = |w: usize| &post[post_at[w] as usize..post_at[w + 1] as usize];

        // ---- strings in use, sorted
        let mut used = vec![false; strs.list.len()];
        for d in &drafts {
            for &s in d.names.iter().chain([d.name_en, d.street, d.hnr, d.postcode].iter()) {
                used[s as usize] = true;
            }
            for &(_, s) in &d.lang_names {
                used[s as usize] = true;
            }
        }
        for a in &self.n.adms {
            a.iter().for_each(|&s| used[s as usize] = true);
        }
        for &s in adm_langs.values() {
            used[s as usize] = true;
        }
        for (k, v) in classes {
            used[*k as usize] = true;
            used[*v as usize] = true;
        }
        used[0] = false;
        let mut sorted: Vec<u32> = (0..strs.list.len() as u32).filter(|&i| used[i as usize]).collect();
        sorted.sort_unstable_by(|&a, &b| strs.list[a as usize].cmp(&strs.list[b as usize]));
        let mut sid = vec![NONE; strs.list.len()];
        for (i, &o) in sorted.iter().enumerate() {
            sid[o as usize] = i as u32;
        }
        // (a string number plus one, 0 for none)
        let opt = |s: u32| if s == 0 { 0u64 } else { sid[s as usize] as u64 + 1 };

        // ---- the file
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for d in &drafts {
            let (x, y) = (unit(d.x), unit(d.y));
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
        if n == 0 {
            (x0, y0, x1, y1) = (0, 0, 0, 0);
        }
        let house_numbers: u64 = drafts.iter().map(|d| d.nums.len() as u64).sum();
        // (v4: a hot row gives each field as many bits (revision 1: bytes) as this shard's largest value needs;
        // where words and cold records begin in their block is known once the blocks are written)
        let v4 = self.format != 3;
        let rev = self.rev;
        assert!(!v4 || (format::V4_REV_MIN..=format::V4_REV).contains(&rev), "format 4 layout revision {rev}");
        let maxima = [
            drafts.iter().map(|d| d.class as u64).max().unwrap_or(0),
            drafts.iter().map(|d| d.adm.wrapping_add(1) as u64).max().unwrap_or(0),
            (x1 - x0) as u64,
            (y1 - y0) as u64,
            tok.iter().map(|&t| t as u64).max().unwrap_or(0),
        ];
        let hot = if !v4 {
            Hot::default()
        } else if rev == 1 {
            let [class, adm, x, y, word] = maxima.map(Hot::width);
            Hot { class, adm, x, y, word, ..Default::default() }
        } else {
            let [class, adm, x, y, word] = maxima.map(Hot::bits);
            let count = |k: usize| Hot::bits(counts.iter().map(|c| c[k] as u64).max().unwrap_or(0));
            Hot { class, adm, x, y, word: word.max(1), counts: [count(0), count(1), count(2), count(3)], ..Default::default() }
        };
        let meta = Meta {
            cc: self.cc.clone(),
            langs,
            built: built.to_string(),
            data_date: self.data_date.clone(),
            sources: self.sources.clone(),
            entries: n as u64,
            words: n_words as u64,
            strings: sorted.len() as u64,
            house_numbers,
            bbox: [x0 as f64 / 1e5, y0 as f64 / 1e5, x1 as f64 / 1e5, y1 as f64 / 1e5],
            origin: [x0, y0],
            countries: self.countries.clone(),
            hot,
            rev: if v4 { rev } else { 0 },
            synonyms,
            name_langs: self.name_langs.clone(),
        };
        let tmp = out.with_extension("part");
        let mut w = Writer::create(&tmp)?;
        if !v4 {
            w = w.v3();
        }
        // (a v4 shard's meta is written last: it holds widths found while writing the hot rows)
        let mut meta = meta;
        if !v4 {
            w.section(Sec::Meta, &serde_json::to_vec(&meta).unwrap())?;
        }
        let hot_tails = std::sync::Mutex::new((0u8, 0u8));
        let hot_tails = &hot_tails;

        let opts = self.options;
        // per-house-number OpenStreetMap (osm_type, osm_id), per-type zigzag delta-coded, only for streets that
        // have at least one house number with an OSM identity. Encoded before the sections: a v4 cold record
        // says where its street's ids begin, a v3 shard has a table of them (`NumOsmOff`).
        let mut num_osm: Vec<u8> = Vec::new();
        let mut num_osm_off: Vec<u64> = Vec::new();
        let mut num_osm_at = vec![format::NONE_OFF; n];
        if opts.house_osm && opts.houses {
            for (i, d) in drafts.iter().enumerate() {
                if d.nums.is_empty() || !d.nums.iter().any(|n| format::unpack_osm(n.3).is_some()) {
                    continue;
                }
                let at = num_osm.len() as u64;
                if at > u32::MAX as u64 {
                    break;
                }
                num_osm_off.push((i as u64) << 32 | at);
                num_osm_at[i] = at;
                let mut prev = [0i64; 4];
                for &(_, _, _, osm) in &d.nums {
                    if let Some((ch, oid)) = format::unpack_osm(osm) {
                        let t: usize = match ch {
                            b'N' => 1,
                            b'W' => 2,
                            b'R' => 3,
                            _ => {
                                num_osm.push(0);
                                continue;
                            }
                        };
                        let delta = oid as i64 - prev[t];
                        prev[t] = oid as i64;
                        let zz = ((delta << 1) ^ (delta >> 63)) as u64;
                        put((zz << 2) | (t as u64), &mut num_osm);
                    } else {
                        num_osm.push(0);
                    }
                }
            }
        }
        let (num_osm, num_osm_off, num_osm_at) = (&num_osm, &num_osm_off, &num_osm_at);

        // section groups are built in memory in parallel, then written in their usual order
        let adms = &self.n.adms;
        type Job<'a> = Box<dyn FnOnce() -> io::Result<Sections> + Send + 'a>;
        let jobs: Vec<Job> = vec![
            Box::new(|| {
                let mut w = Sections::default();
                w.begin(Sec::StrData)?;
                let names: Vec<&str> = sorted.iter().map(|&o| strs.get(o)).collect();
                let blocks = format::write_front_coded(&mut w, &names)?;
                w.end();
                w.section_u32(Sec::StrBlocks, &blocks)?;
                drop(names);
                Ok(w)
            }),
            Box::new(|| {
                let mut w = Sections::default();
                w.begin(Sec::DictData)?;
                let blocks = format::write_front_coded(&mut w, &dict)?;
                w.end();
                w.section_u32(Sec::DictBlocks, &blocks)?;
                // (v4 revision 2: folded onto 32 bits, padded to a whole 8 bytes)
                if v4 && rev >= 2 {
                    let mut masks: Vec<u32> = dict.iter().map(|d| text::fold_mask(text::mask(d))).collect();
                    if masks.len() % 2 == 1 {
                        masks.push(0);
                    }
                    w.section_u32(Sec::DictMask, &masks)?;
                } else {
                    let masks: Vec<u64> = dict.iter().map(|d| text::mask(d)).collect();
                    w.section_u64(Sec::DictMask, &masks)?;
                }
                if opts.word_pairs {
                    let pairs: Vec<u64> = dict.iter().map(|d| text::pairs(d)).collect();
                    w.section_u64(Sec::DictPairs, &pairs)?;
                    drop(pairs);
                } else {
                    w.section_u64(Sec::DictPairs, &[])?;
                }
                let lens: Vec<u8> = dict.iter().map(|d| d.chars().count().min(255) as u8).collect();
                w.section(Sec::DictLen, &lens)?;
                Ok(w)
            }),
            Box::new(|| {
                let mut w = Sections::default();
                let mut buf: Vec<u8> = Vec::new();
                // postings: how many, then the gaps between entry numbers
                let mut off = Vec::with_capacity(n_words + 1);
                w.begin(Sec::PostData)?;
                for i in 0..n_words {
                    assert!(w.len() <= u32::MAX as u64, "postings over 4 GB: split the shard");
                    off.push(w.len() as u32);
                    let l = list(i);
                    if l.is_empty() {
                        continue;
                    }
                    buf.clear();
                    put(l.len() as u64, &mut buf);
                    let mut last = 0;
                    for &e in l {
                        put((e - last) as u64, &mut buf);
                        last = e;
                    }
                    w.write(&buf)?;
                }
                off.push(w.len() as u32);
                w.end();
                w.section_u32(Sec::PostOff, &off)?;
                Ok(w)
            }),
            Box::new(|| {
                let mut w = Sections::default();
                let mut buf: Vec<u8> = Vec::new();
                // the house numbers of each street
                let mut num_at = vec![0u64; n];
                w.begin(Sec::NumData)?;
                for (i, d) in drafts.iter().enumerate() {
                    if d.nums.is_empty() {
                        continue;
                    }
                    num_at[i] = w.len();
                    buf.clear();
                    let (mut pn, mut px, mut py) = (0u32, unit(d.x), unit(d.y));
                    for (h, x, y, _) in &d.nums {
                        let h = strs.get(*h);
                        let lead = leading(h);
                        let digits = h.chars().take_while(|c| c.is_ascii_digit()).count();
                        let rest = if lead == u32::MAX { h } else { &h[digits..] };
                        let rest = &rest[..rest.len().min(255)];
                        let rest = if rest.is_char_boundary(rest.len()) { rest } else { "" };
                        let v = if lead == u32::MAX {
                            2
                        } else {
                            let dn = lead - pn;
                            pn = lead;
                            (dn as u64) << 2
                        };
                        put(v | u64::from(!rest.is_empty()), &mut buf);
                        if !rest.is_empty() {
                            buf.push(rest.len() as u8);
                            buf.extend_from_slice(rest.as_bytes());
                        }
                        let (ux, uy) = (unit(*x), unit(*y));
                        put_signed((ux - px) as i64, &mut buf);
                        put_signed((uy - py) as i64, &mut buf);
                        (px, py) = (ux, uy);
                    }
                    w.write(&buf)?;
                }
                w.end();

                // the entries, v4: a fixed-width row each (what scoring, reverse and routing read), in blocks of
                // `HOT_BLOCK` with those entries' word numbers behind; what only an answer shows in a cold record
                if v4 {
                    let mut hot_off: Vec<u64> = Vec::with_capacity(n / HOT_BLOCK + 1);
                    let mut cold_off: Vec<u64> = Vec::with_capacity(n / HOT_BLOCK + 1);
                    let mut cold: Vec<u8> = Vec::new();
                    let mut cold_at: Vec<u32> = Vec::with_capacity(n);
                    let put_ext = |e: [i32; 4], x: i32, y: i32, out: &mut Vec<u8>| {
                        let rest = [(e[1] - y).max(0) as u64, (e[2] - x).max(0) as u64, (y - e[3]).max(0) as u64];
                        let any = rest.iter().any(|&v| v != 0);
                        put(((x - e[0]).max(0) as u64) << 1 | u64::from(any), out);
                        if any {
                            rest.iter().for_each(|&v| put(v, out));
                        }
                    };
                    let flags_of = |i: usize| {
                        let d = &drafts[i];
                        let mut flags = d.kind;
                        if d.ext != [0; 4] {
                            flags |= format::F_EXT;
                        }
                        if !d.nums.is_empty() {
                            flags |= format::F_NUM;
                        }
                        if d.osm_id != 0 {
                            flags |= format::F_OSM;
                        }
                        if d.name_en != 0 && d.name_en != d.names[0] {
                            flags |= format::F_EN;
                        }
                        if d.street != 0 || d.hnr != 0 {
                            flags |= format::F_ADDR;
                        }
                        if joined[i] {
                            flags |= format::F_JOINED;
                        }
                        flags
                    };
                    // the words of a block's entries, each from a whole byte on, a street's extent behind its
                    // words; `at`: where each entry's begin
                    let word_bits = if rev == 1 { 8 * hot.word } else { hot.word };
                    let area_of = |first: usize, last: usize, area: &mut format::BitWriter, at: &mut Vec<u32>| {
                        area.out.clear();
                        at.clear();
                        for i in first..last {
                            at.push(area.out.len() as u32);
                            for &t in &tok[tok_at[i] as usize..tok_at[i + 1] as usize] {
                                area.push(t, word_bits);
                            }
                            area.align();
                            let d = &drafts[i];
                            if flags_of(i) & format::F_EXT != 0 && d.kind == 1 {
                                put_ext(d.ext.map(unit), unit(d.x), unit(d.y), &mut area.out);
                            }
                        }
                    };
                    let (mut area, mut word_at) = (format::BitWriter::default(), Vec::new());
                    let (mut max_word_at, mut max_cold_at) = (0u32, 0u32);
                    // the cold records, and how far into their blocks words and cold records reach
                    for first in (0..n).step_by(HOT_BLOCK) {
                        cold_off.push(cold.len() as u64);
                        let cold_base = cold.len();
                        let last = (first + HOT_BLOCK).min(n);
                        area_of(first, last, &mut area, &mut word_at);
                        max_word_at = max_word_at.max(word_at.iter().copied().max().unwrap_or(0));
                        // (a block with house numbers begins with where its first street's numbers and its first
                        // OSM ids are: its streets count from there, in one or two bytes instead of four)
                        let (mut num_base, mut osm_base) = (0, 0);
                        if let Some(i) = (first..last).find(|&i| !drafts[i].nums.is_empty()) {
                            num_base = num_at[i];
                            osm_base = num_osm_at[first..last].iter().copied().find(|&at| at != format::NONE_OFF).unwrap_or(0);
                            put(num_base, &mut cold);
                            put(osm_base, &mut cold);
                        }
                        for i in first..last {
                            let d = &drafts[i];
                            let has_addr = d.street != 0 || d.hnr != 0;
                            let flags = flags_of(i);
                            let (x, y) = (unit(d.x), unit(d.y));
                            let at = cold.len() - cold_base;
                            assert!(at <= u32::MAX as usize, "a block of entries too large");
                            cold_at.push(at as u32);
                            max_cold_at = max_cold_at.max(at as u32);
                            // (a street's extent is with its words: scoring reads it; any other's in the cold record)
                            let ext_hot = flags & format::F_EXT != 0 && d.kind == 1;
                            put(sid[d.names[0] as usize] as u64, &mut cold);
                            if d.postcode != 0 {
                                put(sid[d.postcode as usize] as u64, &mut cold);
                            }
                            if flags & format::F_OSM != 0 {
                                assert!(d.osm_id < 1 << 62, "an OSM id over 62 bits");
                                let t = match d.osm_type {
                                    b'N' => 1,
                                    b'W' => 2,
                                    b'R' => 3,
                                    _ => 0,
                                };
                                put(d.osm_id << 2 | t, &mut cold);
                                if t == 0 {
                                    cold.push(d.osm_type);
                                }
                            }
                            if flags & format::F_EXT != 0 && !ext_hot {
                                put_ext(d.ext.map(unit), x, y, &mut cold);
                            }
                            if flags & format::F_EN != 0 {
                                put(sid[d.name_en as usize] as u64, &mut cold);
                            }
                            if has_addr {
                                put(opt(d.street), &mut cold);
                                put(opt(d.hnr), &mut cold);
                            }
                            if flags & format::F_NUM != 0 {
                                put(num_at[i] - num_base, &mut cold);
                                put(d.nums.len() as u64, &mut cold);
                                // (0: no OSM ids, else where they begin, plus one)
                                put(if num_osm_at[i] == format::NONE_OFF { 0 } else { num_osm_at[i] - osm_base + 1 }, &mut cold);
                            }
                        }
                    }
                    // the rows: where words and cold records begin get the bits (revision 1: a u16 each) the
                    // farthest needs
                    let mut h = hot;
                    if rev == 1 {
                        assert!(max_word_at <= u16::MAX as u32 && max_cold_at <= u16::MAX as u32, "a block of entries too large");
                    } else {
                        (h.word_at, h.cold_at) = (Hot::bits(max_word_at as u64), Hot::bits(max_cold_at as u64));
                        *hot_tails.lock().unwrap() = (h.word_at, h.cold_at);
                    }
                    let l = format::Layout::of(&h, rev).expect("hot row widths");
                    let mut rows = format::BitWriter::default();
                    w.begin(Sec::EntHot)?;
                    for first in (0..n).step_by(HOT_BLOCK) {
                        hot_off.push(w.len());
                        let last = (first + HOT_BLOCK).min(n);
                        area_of(first, last, &mut area, &mut word_at);
                        rows.out.clear();
                        for i in first..last {
                            let d = &drafts[i];
                            let c = counts[i];
                            let fields = [
                                flags_of(i) as u32,
                                (d.imp.clamp(0.0, 1.0) * 255.0).round() as u32,
                                (d.rank | if d.postcode != 0 { format::R_POSTCODE } else { 0 }) as u32,
                                c[0] as u32,
                                c[1] as u32,
                                c[2] as u32,
                                c[3] as u32,
                                d.class,
                                d.adm.wrapping_add(1),
                                (unit(d.x) - x0) as u32,
                                (unit(d.y) - y0) as u32,
                                word_at[i - first],
                                cold_at[i],
                            ];
                            for (v, &bits) in fields.into_iter().zip(&l.width) {
                                rows.push(v, bits);
                            }
                        }
                        rows.align();
                        w.write(&rows.out)?;
                        w.write(&area.out)?;
                    }
                    // (the last field and word are loaded as eight bytes)
                    w.write(&[0u8; 8])?;
                    w.end();
                    w.section_u64(Sec::EntHotOff, &hot_off)?;
                    w.section(Sec::EntCold, &cold)?;
                    w.section_u64(Sec::EntColdOff, &cold_off)?;
                    return Ok(w);
                }
                // the entries, v3
                let mut blocks: Vec<u64> = Vec::with_capacity(n / ENT_BLOCK + 1);
                let mut rec = Vec::new();
                w.begin(Sec::EntData)?;
                for (i, d) in drafts.iter().enumerate() {
                    if i % ENT_BLOCK == 0 {
                        blocks.push(w.len());
                    }
                    rec.clear();
                    let has_addr = d.street != 0 || d.hnr != 0;
                    let mut flags = d.kind;
                    if d.ext != [0; 4] {
                        flags |= format::F_EXT;
                    }
                    if !d.nums.is_empty() {
                        flags |= format::F_NUM;
                    }
                    if d.osm_id != 0 {
                        flags |= format::F_OSM;
                    }
                    if d.name_en != 0 && d.name_en != d.names[0] {
                        flags |= format::F_EN;
                    }
                    if has_addr {
                        flags |= format::F_ADDR;
                    }
                    if joined[i] {
                        flags |= format::F_JOINED;
                    }
                    rec.push(flags);
                    put(d.class as u64, &mut rec);
                    put(sid[d.names[0] as usize] as u64, &mut rec);
                    put(d.adm as u64 + 1, &mut rec);
                    put(opt(d.postcode), &mut rec);
                    let (x, y) = (unit(d.x), unit(d.y));
                    put((x - x0) as u64, &mut rec);
                    put((y - y0) as u64, &mut rec);
                    rec.push((d.imp.clamp(0.0, 1.0) * 255.0).round() as u8);
                    rec.push(d.rank);
                    if flags & format::F_OSM != 0 {
                        rec.push(d.osm_type);
                        put(d.osm_id, &mut rec);
                    }
                    if flags & format::F_EXT != 0 {
                        let e = d.ext.map(unit);
                        put((x - e[0]).max(0) as u64, &mut rec);
                        put((e[1] - y).max(0) as u64, &mut rec);
                        put((e[2] - x).max(0) as u64, &mut rec);
                        put((y - e[3]).max(0) as u64, &mut rec);
                    }
                    if flags & format::F_EN != 0 {
                        put(sid[d.name_en as usize] as u64, &mut rec);
                    }
                    if has_addr {
                        put(opt(d.street), &mut rec);
                        put(opt(d.hnr), &mut rec);
                    }
                    rec.extend_from_slice(&counts[i]);
                    for &t in &tok[tok_at[i] as usize..tok_at[i + 1] as usize] {
                        put(t as u64, &mut rec);
                    }
                    if flags & format::F_NUM != 0 {
                        put(num_at[i], &mut rec);
                        put(d.nums.len() as u64, &mut rec);
                    }
                    buf.clear();
                    put(rec.len() as u64, &mut buf);
                    w.write(&buf)?;
                    w.write(&rec)?;
                }
                w.end();
                w.section_u64(Sec::EntBlocks, &blocks)?;
                Ok(w)
            }),
            Box::new(|| {
                let mut w = Sections::default();
                let mut buf: Vec<u8> = Vec::new();
                // the place tuples and the classes
                let mut off = Vec::with_capacity(adms.len() + 1);
                w.begin(Sec::AdmData)?;
                for (a, (near, far)) in adms.iter().zip(&adm_words) {
                    off.push(w.len() as u32);
                    buf.clear();
                    a.iter().for_each(|&s| put(opt(s), &mut buf));
                    let mut t = Vec::new();
                    near.iter().for_each(|&x| put(x as u64, &mut t));
                    put(t.len() as u64, &mut buf);
                    buf.extend_from_slice(&t);
                    far.iter().for_each(|&x| put(x as u64, &mut buf));
                    w.write(&buf)?;
                }
                off.push(w.len() as u32);
                w.end();
                w.section_u32(Sec::AdmOff, &off)?;
                // Build AdmMem + AdmMemOff first so we know each adm tuple's exact byte weight when pruning
                // oversized country/state words in AdmWords.
                let mut mem_at = vec![0u32; adms.len() + 1];
                for d in &drafts {
                    mem_at[d.adm as usize + 1] += 1;
                }
                for i in 0..adms.len() {
                    mem_at[i + 1] += mem_at[i];
                }
                let mut fill = mem_at.clone();
                let mut mem = vec![0u32; n];
                for (i, d) in drafts.iter().enumerate() {
                    mem[fill[d.adm as usize] as usize] = i as u32;
                    fill[d.adm as usize] += 1;
                }
                let mut mem_off = Vec::with_capacity(adms.len() + 1);
                w.begin(Sec::AdmMem)?;
                for a in 0..adms.len() {
                    mem_off.push(w.len() as u32);
                    buf.clear();
                    let mut last = 0;
                    for &e in &mem[mem_at[a] as usize..mem_at[a + 1] as usize] {
                        put((e - last) as u64, &mut buf);
                        last = e;
                    }
                    w.write(&buf)?;
                }
                mem_off.push(w.len() as u32);
                w.end();
                w.section_u32(Sec::AdmMemOff, &mem_off)?;
                drop(mem);

                // which tuples a word names, and which entries lie in a tuple: "Hauptstraße" in "Hanau" without looking at
                // every Hauptstraße of the country. Words whose total AdmMem bytes exceed `ADM_WORDS_WALK_CAP`
                // (e.g. country/state names repeated across tens of thousands of adm tuples) are never walked by
                // Gather, so keeping only the largest tuples until their sum exceeds `ADM_WORDS_WALK_CAP` preserves
                // exact search/Gather decisions and full v3 compatibility while saving ~200+ MB across the planet.
                let mut named: Vec<u64> = Vec::new();
                for (a, (near, far)) in adm_words.iter().enumerate() {
                    named.extend(near.iter().chain(far).map(|&t| (t as u64) << 32 | a as u64));
                }
                named.sort_unstable();
                named.dedup();
                let mut pruned: Vec<u64> = Vec::with_capacity(named.len());
                let mut kept_adms: Vec<u32> = Vec::new();
                let walk_cap = crate::search::ADM_WORDS_WALK_CAP;
                let mut idx = 0;
                while idx < named.len() {
                    let word = named[idx] >> 32;
                    let mut end = idx + 1;
                    while end < named.len() && (named[end] >> 32) == word {
                        end += 1;
                    }
                    let mut total = 0usize;
                    for &v in &named[idx..end] {
                        let a = v as u32 as usize;
                        total = total.saturating_add((mem_off[a + 1] - mem_off[a]) as usize);
                        if total > walk_cap {
                            break;
                        }
                    }
                    if total <= walk_cap {
                        pruned.extend_from_slice(&named[idx..end]);
                    } else {
                        kept_adms.clear();
                        kept_adms.extend(named[idx..end].iter().map(|&v| v as u32));
                        kept_adms.sort_unstable_by(|&a, &b| {
                            let sa = mem_off[a as usize + 1] - mem_off[a as usize];
                            let sb = mem_off[b as usize + 1] - mem_off[b as usize];
                            sb.cmp(&sa).then_with(|| a.cmp(&b))
                        });
                        let mut sum = 0usize;
                        let mut take = 0usize;
                        for &a in &kept_adms {
                            sum = sum.saturating_add((mem_off[a as usize + 1] - mem_off[a as usize]) as usize);
                            take += 1;
                            if sum > walk_cap {
                                break;
                            }
                        }
                        kept_adms.truncate(take);
                        kept_adms.sort_unstable();
                        for &a in &kept_adms {
                            pruned.push((word << 32) | a as u64);
                        }
                    }
                    idx = end;
                }
                w.section_u64(Sec::AdmWords, &pruned)?;
                drop(named);
                drop(pruned);
                Ok(w)
            }),
            Box::new(|| {
                let mut w = Sections::default();
                let mut buf: Vec<u8> = Vec::new();
                let mut off = Vec::with_capacity(classes.len() + 1);
                w.begin(Sec::ClsData)?;
                for ((k, v), list) in classes.iter().zip(&class_words) {
                    off.push(w.len() as u32);
                    buf.clear();
                    put(sid[*k as usize] as u64, &mut buf);
                    put(sid[*v as usize] as u64, &mut buf);
                    list.iter().for_each(|&x| put(x as u64, &mut buf));
                    w.write(&buf)?;
                }
                off.push(w.len() as u32);
                w.end();
                w.section_u32(Sec::ClsOff, &off)?;
                Ok(w)
            }),
            Box::new(|| {
                let mut w = Sections::default();
                let mut buf: Vec<u8> = Vec::new();
                // the grid: the entries of every cell of about a kilometre, in rank order; streets with polylines are
                // placed in every cell their line crosses so reverse lookup finds long streets everywhere along them
                let (ox_cell, oy_cell) = (x0.div_euclid(CELL), y0.div_euclid(CELL));
                let mut cells: Vec<(u32, u32)> = Vec::with_capacity(n + n / 4);
                for (i, d) in drafts.iter().enumerate() {
                    let push_cell = |ux: i32, uy: i32, cells: &mut Vec<(u32, u32)>| {
                        let cx = (ux.div_euclid(CELL) - ox_cell).clamp(0, 65535) as u32;
                        let cy = (uy.div_euclid(CELL) - oy_cell).clamp(0, 65535) as u32;
                        cells.push((cx << 16 | cy, i as u32));
                    };
                    push_cell(unit(d.x), unit(d.y), &mut cells);
                    for &(_, hx, hy, _) in &d.nums {
                        push_cell(unit(hx), unit(hy), &mut cells);
                    }
                    for line in &d.lines {
                        for seg in line.windows(2) {
                            let (ax, ay) = seg[0];
                            let (bx, by) = seg[1];
                            let steps = (((bx - ax).abs().max((by - ay).abs())) / (CELL / 2)).clamp(1, 64);
                            for s in 0..=steps {
                                let ux = ax + (bx - ax) * s / steps;
                                let uy = ay + (by - ay) * s / steps;
                                push_cell(ux, uy, &mut cells);
                            }
                        }
                    }
                }
                cells.sort_unstable();
                cells.dedup();
                let (mut keys, mut off) = (Vec::new(), Vec::new());
                w.begin(Sec::GridData)?;
                let mut i = 0;
                while i < cells.len() {
                    keys.push(cells[i].0);
                    off.push(w.len() as u32);
                    buf.clear();
                    let mut last = 0;
                    let mut j = i;
                    while j < cells.len() && cells[j].0 == cells[i].0 {
                        put((cells[j].1 - last) as u64, &mut buf);
                        last = cells[j].1;
                        j += 1;
                    }
                    w.write(&buf)?;
                    i = j;
                }
                off.push(w.len() as u32);
                w.end();
                w.section_u32(Sec::GridKeys, &keys)?;
                w.section_u32(Sec::GridOff, &off)?;
                drop(cells);
                Ok(w)
            }),
            Box::new(|| {
                let mut w = Sections::default();
                // German sounds: words by their phonetic code
                let mut phon: Vec<u64> = Vec::new();
                if opts.sounds && langs & text::DE != 0 {
                    for (i, d) in dict.iter().enumerate() {
                        if d.len() >= 4 && d.bytes().all(|b| b.is_ascii_lowercase()) {
                            let c = text::koeln(d);
                            if c.len() >= 3 {
                                phon.push((text::code_hash(&c) as u64) << 32 | i as u64);
                            }
                        }
                    }
                    phon.sort_unstable();
                }
                w.section_u64(Sec::Phon, &phon)?;
                Ok(w)
            }),
            Box::new(|| {
                let mut w = Sections::default();
                // very common beginnings of words keep their most important entries ready
                let mut pfx: Vec<([u8; PFX_KEY], Vec<u32>)> = Vec::new();
                for k in 1..=6usize {
                    let cut = |s: &str| s.char_indices().nth(k).map(|(i, _)| i).or((s.chars().count() == k).then_some(s.len()));
                    let mut i = 0;
                    while i < n_words {
                        let Some(end) = cut(&dict[i]) else {
                            i += 1;
                            continue;
                        };
                        let p = &dict[i][..end];
                        let mut j = i + 1;
                        while j < n_words && dict[j].starts_with(p) {
                            j += 1;
                        }
                        if j - i > PFX_MIN_WORDS && p.len() <= PFX_KEY {
                            let mut heap: BinaryHeap<u32> = BinaryHeap::new();
                            for wd in i..j {
                                for &e in list(wd) {
                                    if heap.len() >= PFX_TOP * 2 {
                                        if e >= *heap.peek().unwrap() {
                                            break;
                                        }
                                        heap.pop();
                                    }
                                    heap.push(e);
                                }
                            }
                            let mut top = heap.into_sorted_vec();
                            top.dedup();
                            top.truncate(PFX_TOP);
                            let mut key = [0u8; PFX_KEY];
                            key[..p.len()].copy_from_slice(p.as_bytes());
                            pfx.push((key, top));
                        }
                        i = j;
                    }
                }
                pfx.sort();
                w.begin(Sec::PfxKeys)?;
                for (k, _) in &pfx {
                    w.write(k)?;
                }
                w.end();
                w.begin(Sec::PfxIds)?;
                for (_, top) in &pfx {
                    for i in 0..PFX_TOP {
                        w.write(&top.get(i).copied().unwrap_or(NONE).to_le_bytes())?;
                    }
                }
                w.end();
                Ok(w)
            }),
            Box::new(|| {
                let mut w = Sections::default();
                // which one-degree cells of the world the shard has anything in
                let mut cover = vec![0u8; 360 * 180 / 8];
                for d in &drafts {
                    let (x, y) = ((d.x as f64 / 1e7 + 180.0).floor() as i32, (d.y as f64 / 1e7 + 90.0).floor() as i32);
                    if (0..360).contains(&x) && (0..180).contains(&y) {
                        let bit = (y * 360 + x) as usize;
                        cover[bit / 8] |= 1 << (bit % 8);
                    }
                }
                w.section(Sec::Cover, &cover)?;
                Ok(w)
            }),
            Box::new(|| {
                let mut w = Sections::default();
                let mut buf: Vec<u8> = Vec::new();
                // simplified street polylines for reverse geocoding
                let mut geom_off: Vec<u64> = Vec::new();
                // (v4: the streets of a block, their lines so far and where each street's begin in them)
                let mut blk: Vec<(usize, usize)> = Vec::new();
                let mut body: Vec<u8> = Vec::new();
                let mut head: Vec<u8> = Vec::new();
                // a v4 block: the length of its head, then for every street after the first how far its number is
                // from the street before and how long that street's lines are, then the lines. `GeomOff` has the
                // first street of every block and where the block begins.
                type Blk = Vec<(usize, usize)>;
                let mut flush = |w: &mut Sections, geom_off: &mut Vec<u64>, blk: &mut Blk, body: &mut Vec<u8>| -> io::Result<bool> {
                    if blk.is_empty() {
                        return Ok(true);
                    }
                    let at = w.len();
                    if at > u32::MAX as u64 {
                        return Ok(false);
                    }
                    geom_off.push((blk[0].0 as u64) << 32 | at);
                    head.clear();
                    for k in 1..blk.len() {
                        put((blk[k].0 - blk[k - 1].0) as u64, &mut head);
                        put((blk[k].1 - blk[k - 1].1) as u64, &mut head);
                    }
                    let mut len = Vec::new();
                    put(head.len() as u64, &mut len);
                    w.write(&len)?;
                    w.write(&head)?;
                    w.write(body)?;
                    blk.clear();
                    body.clear();
                    Ok(true)
                };
                w.begin(Sec::GeomData)?;
                if opts.geom {
                    for (i, d) in drafts.iter().enumerate() {
                        if d.lines.is_empty() {
                            continue;
                        }
                        if v4 {
                            if blk.len() == format::GEOM_BLOCK && !flush(&mut w, &mut geom_off, &mut blk, &mut body)? {
                                break;
                            }
                            blk.push((i, body.len()));
                        } else {
                            let at = w.len();
                            if at > u32::MAX as u64 {
                                break;
                            }
                            geom_off.push((i as u64) << 32 | at);
                        }
                        buf.clear();
                        put(d.lines.len() as u64, &mut buf);
                        let (ex, ey) = (unit(d.x), unit(d.y));
                        for line in &d.lines {
                            put(line.len() as u64, &mut buf);
                            let (mut px, mut py) = (ex, ey);
                            for &(ux, uy) in line {
                                put_signed((ux - px) as i64, &mut buf);
                                put_signed((uy - py) as i64, &mut buf);
                                (px, py) = (ux, uy);
                            }
                        }
                        if v4 {
                            body.extend_from_slice(&buf);
                        } else {
                            w.write(&buf)?;
                        }
                    }
                    flush(&mut w, &mut geom_off, &mut blk, &mut body)?;
                }
                w.end();
                w.section_u64(Sec::GeomOff, &geom_off)?;
                Ok(w)
            }),
            Box::new(|| {
                let mut w = Sections::default();
                // translated display names (de, fr, it) when different from the primary name
                let mut lnames: Vec<u64> = Vec::new();
                for (i, d) in drafts.iter().enumerate() {
                    let main_sid = sid[d.names[0] as usize];
                    for &(code, s) in &d.lang_names {
                        let ls = sid[s as usize];
                        if ls != NONE && ls != main_sid && ls < (1 << 28) && (1..=15).contains(&code) {
                            lnames.push((i as u64) << 32 | ((code as u64) << 28) | ls as u64);
                        }
                    }
                }
                lnames.sort_unstable();
                lnames.dedup();
                w.section_u64(Sec::LangNames, &lnames)?;

                // translated administrative names (en, de, fr, it) per adm tuple when different from local name
                let mut adm_lnames: Vec<u64> = Vec::new();
                if opts.adm_langs {
                    adm_lnames.reserve(adm_langs.len());
                    for (&(adm, field, lc), &s) in &adm_langs {
                        let ls = sid[s as usize];
                        if ls != NONE && ls < (1 << 28) && (adm as u64) < (1 << 28) && field < 5 && lc < 4 {
                            let tag = ((adm as u64) << 8) | ((field as u64) << 4) | (lc as u64);
                            adm_lnames.push((tag << 28) | ls as u64);
                        }
                    }
                    adm_lnames.sort_unstable();
                    adm_lnames.dedup();
                }
                w.section_u64(Sec::AdmLangNames, &adm_lnames)?;
                Ok(w)
            }),
            Box::new(|| {
                let mut w = Sections::default();
                // compact per-shard word Bloom filter (~1.25 bytes/word) for World::guess() routing without faulting in
                // irrelevant shards' dictionaries under tight RAM caps
                let bloom_bytes = if n_words == 0 { 0 } else { ((n_words * 10).div_ceil(64) * 8).max(8) };
                let mut bloom = vec![0u8; bloom_bytes];
                if bloom_bytes > 0 {
                    let bits = (bloom_bytes as u64) * 8;
                    let mut set_word = |tag: u8, bytes: &[u8]| {
                        let (h1, h2) = format::bloom_hashes(tag, bytes);
                        let b1 = ((h1 as u128 * bits as u128) >> 64) as usize;
                        let b2 = ((h2 as u128 * bits as u128) >> 64) as usize;
                        bloom[b1 >> 3] |= 1 << (b1 & 7);
                        bloom[b2 >> 3] |= 1 << (b2 & 7);
                    };
                    for wd in &dict {
                        set_word(0, wd.as_bytes());
                        if let Some(p3) = format::prefix3(wd) {
                            set_word(1, p3.as_bytes());
                        }
                    }
                }
                w.section(Sec::WordBloom, &bloom)?;
                Ok(w)
            }),
            Box::new(|| {
                let mut w = Sections::default();
                // the house OSM ids (an optional section), and in a v3 shard where each street's begin
                w.section(Sec::NumOsmData, num_osm)?;
                if !v4 {
                    w.section_u64(Sec::NumOsmOff, num_osm_off)?;
                }
                Ok(w)
            }),
        ];
        let made: Vec<io::Result<Sections>> = std::thread::scope(|sc| {
            let hs: Vec<_> = jobs.into_iter().map(|j| sc.spawn(j)).collect();
            hs.into_iter().map(|h| h.join().expect("a section thread")).collect()
        });
        for s in made {
            w.append(s?)?;
        }
        if v4 {
            if rev >= 2 {
                (meta.hot.word_at, meta.hot.cold_at) = *hot_tails.lock().unwrap();
            }
            w.section(Sec::Meta, &serde_json::to_vec(&meta).unwrap())?;
        }

        let bytes = w.finish()?;
        std::fs::rename(&tmp, out)?;
        self.stats.entries = n as u64;
        self.stats.house_numbers = house_numbers;
        self.stats.words = n_words as u64;
        self.stats.postings = post.len() as u64;
        self.stats.bytes = bytes;
        Ok(self.stats)
    }
}

/// Threads for the parallel parts of `finish`.
fn threads() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 8)
}

/// Maps `f` over `items` on `par` threads, keeping their order.
fn on_threads<T: Sync, R: Send>(items: &[T], par: usize, f: impl Fn(&T) -> R + Sync) -> Vec<Vec<R>> {
    let f = &f;
    std::thread::scope(|sc| {
        let hs: Vec<_> = items
            .chunks(items.len().div_ceil(par).max(1))
            .map(|c| sc.spawn(move || c.iter().map(f).collect::<Vec<R>>()))
            .collect();
        hs.into_iter().map(|h| h.join().expect("a worker thread")).collect()
    })
}

/// Picks a word's dictionary part (from bits the part tables don't use).
fn word_hash(w: &str) -> u64 {
    use std::hash::Hasher;
    let mut h = Fx::default();
    h.write(w.as_bytes());
    h.finish()
}
fn word_part(h: u64, parts: usize) -> usize {
    ((h >> 40) % parts as u64) as usize
}

/// The dictionary split by hash into up to 8 parts, one thread each. Ids are `local << 3 | part` until `finish`.
struct Words {
    parts: Vec<Interner>,
}
impl Words {
    fn new(parts: usize) -> Words {
        Words { parts: (0..parts.clamp(1, 8)).map(|_| Interner::default()).collect() }
    }
    /// Ids for all texts of `groups` (texts, hashes), in order.
    fn ids(&mut self, groups: &[(&[String], &[u64])]) -> Vec<u32> {
        let n = self.parts.len();
        let found: Vec<Vec<u32>> = std::thread::scope(|sc| {
            let hs: Vec<_> = self
                .parts
                .iter_mut()
                .enumerate()
                .map(|(p, part)| {
                    sc.spawn(move || {
                        let mut out = Vec::new();
                        for (texts, hashes) in groups {
                            for (t, &h) in texts.iter().zip(hashes.iter()) {
                                if word_part(h, n) == p {
                                    out.push(part.id(t));
                                }
                            }
                        }
                        out
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().expect("a dictionary thread")).collect()
        });
        let mut next = vec![0usize; n];
        let mut ids = Vec::with_capacity(groups.iter().map(|g| g.0.len()).sum());
        for (_, hashes) in groups {
            for &h in hashes.iter() {
                let p = word_part(h, n);
                ids.push(found[p][next[p]] << 3 | p as u32);
                next[p] += 1;
            }
        }
        ids
    }
    /// The sorted dictionary and each part's local-to-final ids (each part sorted, then merged).
    fn finish(self) -> (Vec<Box<str>>, Vec<Vec<u32>>) {
        let mut lists: Vec<(Vec<Box<str>>, Vec<u32>)> = std::thread::scope(|sc| {
            let hs: Vec<_> = self
                .parts
                .into_iter()
                .map(|part| {
                    sc.spawn(move || {
                        let list = part.list;
                        let mut order: Vec<u32> = (0..list.len() as u32).collect();
                        order.sort_unstable_by(|&a, &b| list[a as usize].cmp(&list[b as usize]));
                        (list, order)
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().expect("a sorting thread")).collect()
        });
        let total: usize = lists.iter().map(|l| l.0.len()).sum();
        let mut final_id: Vec<Vec<u32>> = lists.iter().map(|l| vec![0u32; l.0.len()]).collect();
        let mut head = vec![0usize; lists.len()];
        let mut dict: Vec<Box<str>> = Vec::with_capacity(total);
        for k in 0..total {
            let mut best: Option<usize> = None;
            for p in 0..lists.len() {
                if head[p] < lists[p].1.len() {
                    let w = &lists[p].0[lists[p].1[head[p]] as usize];
                    if best.is_none_or(|b| *w < lists[b].0[lists[b].1[head[b]] as usize]) {
                        best = Some(p);
                    }
                }
            }
            let p = best.expect("a word left");
            let local = lists[p].1[head[p]] as usize;
            head[p] += 1;
            final_id[p][local] = k as u32;
            dict.push(std::mem::take(&mut lists[p].0[local]));
        }
        (dict, final_id)
    }
}

/// Index of `w` in `texts`, added if new.
fn local_id(texts: &mut Vec<String>, w: &str) -> u32 {
    match texts.iter().position(|t| t == w) {
        Some(i) => i as u32,
        None => {
            texts.push(w.to_string());
            texts.len() as u32 - 1
        }
    }
}

/// Like `EntryWords`, for a place tuple (near, far) or a class (one list).
struct ListWords {
    texts: Vec<String>,
    hash: Vec<u64>,
    a: Vec<u32>,
    b: Vec<u32>,
}

/// Near: town, district, locality and their accepted translations. Far: county, state, country and theirs.
fn adm_words(
    adm_i: u32,
    a: &[u32; 6],
    adm_langs: &BTreeMap<(u32, u8, u8), u32>,
    strs: &Interner,
    countries: &BTreeMap<String, BTreeMap<String, String>>,
    langs: u64,
) -> ListWords {
    let mut texts = Vec::new();
    let mut near = Vec::new();
    let mut near_strs = vec![a[0], a[1], a[5]];
    let mut far_extra: Vec<u32> = Vec::new();
    for (&(_, field, _), &s_id) in adm_langs.range((adm_i, 0, 0)..=(adm_i, 4, 3)) {
        if matches!(field, 0 | 1 | 4) {
            if !near_strs.contains(&s_id) {
                near_strs.push(s_id);
            }
        } else if s_id != a[2] && s_id != a[3] && !far_extra.contains(&s_id) {
            far_extra.push(s_id);
        }
    }
    for f in near_strs {
        for w in text::words(strs.get(f), langs) {
            for w in std::iter::once(text::translit(&w)).flatten().chain(std::iter::once(w.clone())) {
                let t = local_id(&mut texts, &w);
                if !near.contains(&t) {
                    near.push(t);
                }
            }
        }
    }
    let mut far = Vec::new();
    let mut fs: Vec<String> = vec![strs.get(a[2]).to_string(), strs.get(a[3]).to_string()];
    if let Some(c) = countries.get(strs.get(a[4])) {
        fs.extend(c.values().cloned());
    }
    fs.extend(far_extra.into_iter().map(|f| strs.get(f).to_string()));
    for f in &fs {
        for w in text::words(f, langs) {
            for w in std::iter::once(text::translit(&w)).flatten().chain(std::iter::once(w.clone())) {
                let t = local_id(&mut texts, &w);
                if !far.contains(&t) && !near.contains(&t) && far.len() < 32 {
                    far.push(t);
                }
            }
        }
    }
    let hash = texts.iter().map(|t| word_hash(t)).collect();
    ListWords { texts, hash, a: near, b: far }
}

/// The words of a class.
fn class_words_of(key: &str, value: &str, langs: u64) -> ListWords {
    let mut texts = Vec::new();
    let mut list = Vec::new();
    for c in category::words(key, value, langs) {
        for w in text::words(c, langs) {
            let t = local_id(&mut texts, &w);
            if !list.contains(&t) {
                list.push(t);
            }
        }
    }
    let hash = texts.iter().map(|t| word_hash(t)).collect();
    ListWords { texts, hash, a: list, b: Vec::new() }
}

/// An entry's words before numbering: unique `texts` (with hashes) and lists of indexes into them.
struct EntryWords {
    hash: Vec<u64>,
    texts: Vec<String>,
    /// name words; the first `nw` are the display name's
    nn: Vec<u32>,
    /// extras: joined names, stems and suffixes, transliterations
    xx: Vec<u32>,
    /// street words of a named object
    cc: Vec<u32>,
    nw: u8,
    join: bool,
}

/// An entry's words. Pure, so it runs on any thread.
fn entry_words(d: &Draft, strs: &Interner, langs: u64, synonyms: &[(String, String)]) -> EntryWords {
    let mut texts: Vec<String> = Vec::new();
    let id = local_id;
    let push = |t: u32, list: &mut Vec<u32>, cap: usize| {
        if !list.contains(&t) && list.len() < cap {
            list.push(t)
        }
    };
    let plain = |w: &str| w.is_ascii() || !text::words(w, 0).iter().any(|x| x != w);
    let (mut nn, mut xx, mut cc): (Vec<u32>, Vec<u32>, Vec<u32>) = (Vec::new(), Vec::new(), Vec::new());
    let mut disp = text::words(strs.get(d.names[0]), langs);
    text::apply_synonyms(&mut disp, synonyms);
    for w in &disp {
        push(id(&mut texts, w), &mut nn, 40);
    }
    let nw = nn.len() as u8;
    let join = (2..=3).contains(&disp.len()) && disp.iter().all(|w| plain(w)) && disp.concat().len() <= 30;
    if join {
        push(id(&mut texts, &disp.concat()), &mut xx, 24);
    }
    for name in &d.names[1..] {
        let mut ws = text::words(strs.get(*name), langs);
        text::apply_synonyms(&mut ws, synonyms);
        for w in &ws {
            push(id(&mut texts, w), &mut nn, 40);
        }
        if (2..=3).contains(&ws.len()) && ws.iter().all(|w| plain(w)) && ws.concat().len() <= 30 {
            push(id(&mut texts, &ws.concat()), &mut xx, 24);
        }
    }
    for w in &disp {
        if let Some((stem, suffix)) = text::split_suffix(w, langs) {
            push(id(&mut texts, stem), &mut xx, 24);
            push(id(&mut texts, suffix), &mut xx, 24);
        }
    }
    for i in 0..nn.len() {
        if let Some(t) = text::translit(&texts[nn[i] as usize]) {
            let t = id(&mut texts, &t);
            if !nn.contains(&t) {
                push(t, &mut xx, 24);
            }
        }
    }
    // a named object's street: "Billa Mariahilfer Straße"
    if d.street != 0 {
        let mut sw = text::words(strs.get(d.street), langs);
        text::apply_synonyms(&mut sw, synonyms);
        for w in sw {
            let t = id(&mut texts, &w);
            if !nn.contains(&t) && !xx.contains(&t) {
                push(t, &mut cc, 8);
            }
        }
    }
    let hash = texts.iter().map(|t| word_hash(t)).collect();
    EntryWords { hash, texts, nn, xx, cc, nw, join }
}

/// Street polylines: at most 64 lines per street (the reader's limit), picked across 2D spatial buckets (grid
/// cell + 4x4 sub-cell quadrants) instead of just the first pieces in dump order (issue #18: a long street whose
/// stored lines cover only one end is invisible to /reverse at the other, and 2D sub-cell bucketing protects both
/// east-west and north-south arms).
fn pick_lines(d: &mut Draft) {
    if d.lines.len() <= 64 {
        d.lines.shrink_to_fit();
        return;
    }
    let bucket_of = |l: &[(i32, i32)]| -> (i32, i32, i32, i32) {
        let &(x, y) = l.first().unwrap_or(&(0, 0));
        let bx = (x.rem_euclid(CELL) * 4 / CELL).min(3);
        let by = (y.rem_euclid(CELL) * 4 / CELL).min(3);
        (x.div_euclid(CELL), y.div_euclid(CELL), bx, by)
    };
    let mut by_bucket: std::collections::BTreeMap<(i32, i32, i32, i32), std::collections::VecDeque<usize>> =
        std::collections::BTreeMap::new();
    for (i, line) in d.lines.iter().enumerate() {
        by_bucket.entry(bucket_of(line)).or_default().push_back(i);
    }
    type LineBucket = ((i32, i32, i32, i32), std::collections::VecDeque<usize>);
    let mut buckets: Vec<LineBucket> = by_bucket.into_iter().collect();
    let mut picked: Vec<Vec<(i32, i32)>> = Vec::with_capacity(64);
    'rounds: loop {
        let mut any = false;
        buckets.sort_by_key(|(k, v)| (v.len(), *k));
        for (_, v) in buckets.iter_mut() {
            if let Some(i) = v.pop_front() {
                picked.push(std::mem::take(&mut d.lines[i]));
                any = true;
                if picked.len() >= 64 {
                    break 'rounds;
                }
            }
        }
        if !any {
            break;
        }
    }
    d.lines = picked;
}

/// The extent of some points (west, north, east, south) and the one nearest their middle.
fn spread(points: impl Iterator<Item = (i32, i32)> + Clone) -> Option<([i32; 4], i32, i32)> {
    let mut xs: Vec<i32> = points.clone().map(|p| p.0).collect();
    let mut ys: Vec<i32> = points.clone().map(|p| p.1).collect();
    if xs.is_empty() {
        return None;
    }
    xs.sort_unstable();
    ys.sort_unstable();
    let (mx, my) = (xs[xs.len() / 2], ys[ys.len() / 2]);
    let best = points.min_by_key(|p| (p.0 - mx).abs() as i64 + (p.1 - my).abs() as i64)?;
    Some(([xs[0], *ys.last().unwrap(), *xs.last().unwrap(), ys[0]], best.0, best.1))
}
