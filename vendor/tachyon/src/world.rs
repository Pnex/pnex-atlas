//! All loaded shards together: which of them a query goes to, and its answers merged.
//!
//! A server loads the shards of the countries it wants and, when present, the world shard (every country,
//! state, city and town and the best known objects of the planet). A query goes to the world shard, to the
//! shards around the centre of the map, and to the countries of the places its words name ("Marienplatz
//! München" asked from Vienna goes to Germany). With a map position the shards are asked in steps, nearest
//! first, and the search ends as soon as one has an answer with every word (`search_view`).
use crate::format::{Shard, ATYPE, CELL, NONE, UNIT};
use crate::memo::Memo;
use crate::search::{self, Hit, Query};
use crate::stage::{self, Stage};
use std::cell::RefCell;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;

type FxSet<T> = HashSet<T, std::hash::BuildHasherDefault<crate::memo::Fx>>;

struct RevScratch {
    found: Vec<(f64, f64, Hit)>,
    seen: FxSet<(u16, u32)>,
    pts: Vec<(i32, i32)>,
    class_ok: Vec<u8>,
    kbuf: String,
    vbuf: String,
    ccbuf: String,
}
impl RevScratch {
    fn new() -> Self {
        Self {
            found: Vec::with_capacity(256),
            seen: FxSet::with_capacity_and_hasher(1024, Default::default()),
            pts: Vec::with_capacity(64),
            class_ok: Vec::new(),
            kbuf: String::with_capacity(32),
            vbuf: String::with_capacity(32),
            ccbuf: String::with_capacity(8),
        }
    }
}
thread_local! {
    static REV_SCRATCH: RefCell<RevScratch> = RefCell::new(RevScratch::new());
}

/// Shards asked first besides the one under the centre: those within half the view.
const STAGE1_NEAR: usize = 2;
/// Shards asked at most when the first have no full answer.
const STAGE2_NEAR: usize = 6;
/// A view reaches at least this far: a town at a border looks across it.
const MIN_REACH_KM: f64 = 25.0;
/// From this zoom on (a town or closer), answers farther than `FAR_FACTOR` times the view's reach lose
/// `FAR_PENALTY` of their score.
const FAR_ZOOM: f64 = 10.0;
const FAR_FACTOR: f64 = 2.0;
const FAR_PENALTY: f32 = 1.5;

/// How far a map's view reaches from its centre: half the diagonal of a 1280 x 800 window at this zoom (a
/// position without a zoom is read as zoom 10, about 75 km in central Europe).
pub fn view_km(lat: f64, zoom: Option<f64>) -> f64 {
    let z = zoom.unwrap_or(10.0);
    754.7 * 156.543 * lat.to_radians().cos().max(0.05) / 2f64.powf(z)
}

/// With a view zoomed in to a town or closer, answers farther than `FAR_FACTOR` times its reach lose
/// `FAR_PENALTY` of their score.
fn push_back_far(p: &Query, lon: f64, lat: f64, hits: &mut [Hit]) {
    if p.zoom.unwrap_or(10.0) < FAR_ZOOM {
        return;
    }
    let reach = view_km(lat, p.zoom).max(MIN_REACH_KM);
    for h in hits.iter_mut() {
        if search::metres(lon, lat, h.x as f64 / UNIT, h.y as f64 / UNIT) / 1000.0 > reach * FAR_FACTOR {
            h.score -= FAR_PENALTY;
        }
    }
}

/// Whether the best answer so far is near enough to end the search: within one and a half times the view's reach.
fn strong(hits: &[Hit], lon: f64, lat: f64, reach: f64) -> bool {
    let Some(best) = hits.iter().max_by(|a, b| a.score.total_cmp(&b.score)) else { return false };
    search::metres(lon, lat, best.x as f64 / UNIT, best.y as f64 / UNIT) / 1000.0 <= reach * 1.5
}

pub struct World {
    pub shards: Vec<Arc<Shard>>,
    /// how often each shard was asked (for the order of warming)
    pub asked: Vec<AtomicU64>,
    world: Option<usize>,
    pub source: String,
    pub loaded_at: std::time::SystemTime,
    /// the one-degree cells (`y * 360 + x`) with anything in them, in order, and where their country shards end in
    /// `cell_shards` (pnex-atlas: the list of all the cells takes 259 KB, and the world has 492 of these)
    cells: Vec<(u32, u32)>,
    cell_shards: Vec<u16>,
    /// what typed words mean in each shard, remembered (the same answers, less work)
    pub memo: Memo,
    /// whole answers, remembered (off unless the server sets a budget)
    pub answers: crate::memo::Answers,
}

/// The expansion memo's budget unless set otherwise.
pub const MEMO_MB: usize = 32;

impl World {
    /// Opens one shard file, or every `*.idx` in a directory.
    pub fn open(path: &Path) -> Result<World, String> {
        World::open_keeping(path, None)
    }

    /// Opens the data again, keeping every shard of `old` whose file is the same (path, inode, size and time): it
    /// is neither mapped nor read again.
    pub fn open_keeping(path: &Path, old: Option<&World>) -> Result<World, String> {
        let real = std::fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut files = Vec::new();
        if real.is_dir() {
            for f in std::fs::read_dir(&real).map_err(|e| e.to_string())? {
                let f = f.map_err(|e| e.to_string())?.path();
                if f.extension().is_some_and(|e| e == "idx") {
                    files.push(f);
                }
            }
            files.sort();
        } else {
            files.push(real.clone());
        }
        let mut shards: Vec<Arc<Shard>> = Vec::new();
        for f in &files {
            let same = old.and_then(|o| {
                let m = std::fs::metadata(f).ok()?;
                let ident = crate::format::file_ident(f, &m);
                o.shards.iter().find(|s| s.ident == ident).cloned()
            });
            shards.push(match same {
                Some(s) => s,
                None => Arc::new(Shard::open(f)?),
            });
        }
        if shards.is_empty() {
            return Err(format!("{}: no shards", real.display()));
        }
        let world = shards.iter().position(|s| s.meta.cc == "world");
        let mut lists: Vec<Vec<u16>> = vec![Vec::new(); 360 * 180];
        for (i, s) in shards.iter().enumerate() {
            if Some(i) == world {
                continue;
            }
            for (b, &byte) in s.cover().iter().enumerate().take(360 * 180 / 8) {
                for k in 0..8 {
                    if byte & (1 << k) != 0 {
                        lists[b * 8 + k].push(i as u16);
                    }
                }
            }
        }
        let mut cells = Vec::new();
        let mut cell_shards = Vec::new();
        for (c, l) in lists.into_iter().enumerate().filter(|(_, l)| !l.is_empty()) {
            cell_shards.extend(l);
            cells.push((c as u32, cell_shards.len() as u32));
        }
        cells.shrink_to_fit();
        cell_shards.shrink_to_fit();
        Ok(World {
            asked: shards.iter().map(|_| AtomicU64::new(0)).collect(),
            shards,
            world,
            source: real.display().to_string(),
            loaded_at: std::time::SystemTime::now(),
            cells,
            cell_shards,
            memo: Memo::new(MEMO_MB << 20),
            answers: crate::memo::Answers::new(0),
        })
    }
    /// The country shards with anything in the one-degree cell `c`.
    fn in_cell(&self, c: usize) -> &[u16] {
        let Ok(i) = self.cells.binary_search_by_key(&(c as u32), |e| e.0) else { return &[] };
        let start = if i == 0 { 0 } else { self.cells[i - 1].1 };
        &self.cell_shards[start as usize..self.cells[i].1 as usize]
    }
    /// The order to warm the shards in: the world shard, the countries named (`first`), then the most asked, then
    /// the largest.
    pub fn warm_order(&self, first: &[String]) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.shards.len()).collect();
        let rank = |i: usize| {
            let s = &self.shards[i];
            let named = first.iter().position(|c| *c == s.meta.cc).unwrap_or(usize::MAX);
            (Some(i) != self.world, named, u64::MAX - self.asked[i].load(Relaxed), u64::MAX - s.file_len() as u64)
        };
        order.sort_by_key(|&i| rank(i));
        order
    }
    pub fn entries(&self) -> u64 {
        self.shards.iter().map(|s| s.meta.entries).sum()
    }
    pub fn house_numbers(&self) -> u64 {
        self.shards.iter().map(|s| s.meta.house_numbers).sum()
    }
    pub fn bytes(&self) -> u64 {
        self.shards.iter().map(|s| s.file_len() as u64).sum()
    }

    /// The country shards with anything within `km` of a point, nearest first, with how far their nearest
    /// one-degree cell is.
    fn shards_near(&self, lon: f64, lat: f64, km: f64) -> Vec<(f64, usize)> {
        let mut out: Vec<(f64, usize)> = Vec::new();
        let (cx, cy) = ((lon + 180.0).floor() as i32, (lat + 90.0).floor() as i32);
        let km_lat = 110.54;
        let rings_y = (km / km_lat).ceil() as i32 + 1;
        let rings_x = ((km / (111.32 * lat.to_radians().cos().max(0.05))).ceil() as i32 + 1).min(180);
        for y in (cy - rings_y).max(0)..=(cy + rings_y).min(179) {
            for dx in -rings_x..=rings_x {
                let x = (cx + dx).rem_euclid(360);
                let c = (y * 360 + x) as usize;
                let list = self.in_cell(c);
                if list.is_empty() {
                    continue;
                }
                // the nearest point of the cell
                let (w, s) = ((cx + dx) as f64 - 180.0, y as f64 - 90.0);
                let (px, py) = (lon.clamp(w, w + 1.0), lat.clamp(s, s + 1.0));
                let d = search::metres(lon, lat, px, py) / 1000.0;
                if d > km {
                    continue;
                }
                for &i in list {
                    match out.iter_mut().find(|o| o.1 == i as usize) {
                        Some(o) => o.0 = o.0.min(d),
                        None => out.push((d, i as usize)),
                    }
                }
            }
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out
    }

    /// Country shards whose one-degree cells overlap `b` (`[west, south, east, north]`), largest first.
    fn shards_in_bbox(&self, b: [f64; 4]) -> Vec<usize> {
        let [w, s, e, n] = b;
        if !w.is_finite() || !s.is_finite() || !e.is_finite() || !n.is_finite() || w > e || s > n {
            return Vec::new();
        }
        let y0 = ((s + 90.0).floor() as i32).clamp(0, 179);
        let y1 = ((n + 90.0).floor() as i32).clamp(0, 179);
        let x0 = ((w + 180.0).floor() as i32).clamp(0, 359);
        let x1 = ((e + 180.0).floor() as i32).clamp(0, 359);
        let mut seen = vec![false; self.shards.len()];
        let mut out: Vec<(u64, usize)> = Vec::new();
        for y in y0..=y1 {
            for x in x0..=x1 {
                let c = (y * 360 + x) as usize;
                for &i in self.in_cell(c) {
                    let i = i as usize;
                    if Some(i) != self.world && !seen[i] {
                        seen[i] = true;
                        out.push((self.shards[i].meta.entries, i));
                    }
                }
            }
        }
        out.sort_unstable_by(|a, b| b.cmp(a));
        out.into_iter().map(|(_, i)| i).collect()
    }

    /// Bounded set of country shards for typo-tolerant fallback when exact word routing yields nothing:
    /// either the shards overlapping `p.bbox` (when at most 16 overlap, capped at 8), or all country shards
    /// in a regional deployment (at most 16 country shards). Returns empty on large planet deployments
    /// without a regional `bbox` so routing never fans out across hundreds of shards.
    fn fallback_shards(&self, p: &Query) -> Vec<usize> {
        const REGIONAL_CAP: usize = 16;
        if let Some(b) = p.bbox {
            let in_bbox = self.shards_in_bbox(b);
            if !in_bbox.is_empty() && in_bbox.len() <= REGIONAL_CAP {
                return in_bbox.into_iter().take(8).collect();
            }
            return Vec::new();
        }
        let mut country: Vec<(u64, usize)> = self
            .shards
            .iter()
            .enumerate()
            .filter(|&(i, _)| Some(i) != self.world)
            .map(|(i, s)| (s.meta.entries, i))
            .collect();
        if country.len() <= REGIONAL_CAP {
            country.sort_unstable_by(|a, b| b.cmp(a));
            return country.into_iter().map(|(_, i)| i).collect();
        }
        Vec::new()
    }

    /// The shards a query without a map position goes to, and how many of them were chosen for knowing every
    /// word as typed. `extra` carries country shards already identified by searching `world.idx`.
    fn route(&self, p: &Query, extra: &[usize]) -> (Vec<usize>, usize) {
        if self.shards.len() == 1 {
            return (vec![0], 0);
        }
        let mut picked: Vec<usize> = Vec::new();
        let mut guessed = 0;
        let pick = |i: usize, picked: &mut Vec<usize>| {
            if !picked.contains(&i) && Some(i) != self.world {
                picked.push(i)
            }
        };
        let bbox_shards = p.bbox.map(|b| self.shards_in_bbox(b));
        // Unambiguous country postcode shapes (NL, GB, CA, PL, PT) route straight to their country shard.
        if let Some(cc) = postcode_country(&p.q) {
            if let Some(i) = self.shards.iter().position(|s| s.meta.cc == cc) {
                if bbox_shards.as_ref().is_none_or(|a| a.contains(&i)) {
                    pick(i, &mut picked);
                }
            }
        }
        for &i in extra {
            if bbox_shards.as_ref().is_none_or(|a| a.contains(&i)) {
                pick(i, &mut picked);
            }
        }
        // the countries of the places and landmarks the query names (restricted to bbox when given)
        for i in self.named(p) {
            if bbox_shards.as_ref().is_none_or(|a| a.contains(&i)) {
                pick(i, &mut picked);
            }
        }
        // no centre and no place named: the largest shards that know every word as typed
        if picked.is_empty() {
            self.guess(p).into_iter().for_each(|i| pick(i, &mut picked));
            guessed = picked.len();
        }
        // regional deployments without a world shard (or regional bbox searches): when exact word routing finds
        // no shard, fall back to typo-tolerant search across the bounded candidate shards
        if picked.is_empty() && self.world.is_none() && p.typos {
            picked = self.fallback_shards(p);
        }
        if let Some(w) = self.world {
            picked.insert(0, w);
        }
        (picked, guessed)
    }

    pub fn search(&self, p: &Query) -> Vec<Hit> {
        self.search_traced(p).0
    }

    /// The countries of the places a query's words name, by the world shard: at most five, ranked by how many
    /// query words match a place there and its importance.
    fn named(&self, p: &Query) -> Vec<usize> {
        let mut out = Vec::new();
        let Some(w) = self.world else { return out };
        let g = &self.shards[w];
        let dict = g.dict();
        let qwords = search::words_of(&p.q, 0);
        let has_non_kind = qwords.iter().any(|w| !crate::text::is_street_kind(w, crate::text::ALL_LANGS));
        let mut by_cc: Vec<(u32, u32, u32)> = Vec::new(); // (cc_str_id, word_mask, best_rank)
        for (wi, word) in qwords.iter().enumerate().take(32) {
            if has_non_kind && crate::text::is_street_kind(word, crate::text::ALL_LANGS) {
                continue;
            }
            if let Some(t) = dict.find(word) {
                for e in g.postings(t).take(24) {
                    let ent = g.ent(e);
                    if (ent.kind == 0 || ent.kind == 2) && ent.adm != NONE {
                        let cc = g.adm(ent.adm).cc;
                        if let Some(slot) = by_cc.iter_mut().find(|x| x.0 == cc) {
                            slot.1 |= 1 << wi;
                            slot.2 = slot.2.min(e);
                        } else {
                            by_cc.push((cc, 1 << wi, e));
                        }
                    }
                }
            }
        }
        by_cc.sort_unstable_by(|a, b| b.1.count_ones().cmp(&a.1.count_ones()).then(a.2.cmp(&b.2)));
        for (cc, _, _) in by_cc {
            let Some(cc) = g.str(cc) else { continue };
            if let Some(i) = self.shards.iter().position(|s| s.meta.cc == cc) {
                if !out.contains(&i) && Some(i) != self.world {
                    out.push(i);
                    if out.len() >= 5 {
                        break;
                    }
                }
            }
        }
        out
    }

    /// The answers, and the shards that were asked for them.
    pub fn search_traced(&self, p: &Query) -> (Vec<Hit>, Vec<usize>) {
        let owned_q: Query;
        let p = if p.filter.as_ref().and_then(|f| f.country.as_deref()).is_none() {
            if let Some((stripped, cc)) = crate::text::strip_country_qualifier(&p.q) {
                let mut flt = p.filter.as_deref().cloned().unwrap_or_default();
                flt.country = Some(cc.to_string());
                owned_q = Query { q: stripped.to_string(), filter: Some(std::sync::Arc::new(flt)), ..p.clone() };
                &owned_q
            } else {
                p
            }
        } else {
            p
        };
        if let Some(want_cc) = p.filter.as_ref().and_then(|f| f.country.as_deref()) {
            if self.shards.len() > 1 {
                let bbox_shards = p.bbox.map(|b| self.shards_in_bbox(b));
                if let Some(i) = self
                    .shards
                    .iter()
                    .enumerate()
                    .position(|(idx, s)| Some(idx) != self.world && s.meta.cc.eq_ignore_ascii_case(want_cc))
                {
                    if bbox_shards.as_ref().is_none_or(|a| a.contains(&i)) {
                        self.asked[i].fetch_add(1, Relaxed);
                        let (h, _) = search::search_memo(&self.shards[i], i as u16, p, Some(&self.memo));
                        return (self.merge(p, h), vec![i]);
                    }
                    return (Vec::new(), Vec::new());
                }
                if let Some(w) = self.world {
                    self.asked[w].fetch_add(1, Relaxed);
                    let (h, _) = search::search_memo(&self.shards[w], w as u16, p, Some(&self.memo));
                    return (self.merge(p, h), vec![w]);
                }
                return (Vec::new(), Vec::new());
            }
        }
        if let (Some(lon), Some(lat), true) = (p.lon, p.lat, self.shards.len() > 1) {
            return self.search_view(p, lon, lat);
        }
        // Query `world.idx` first when present (at zero extra cost) so the country of its best place/landmark
        // hits (e.g. Eiffel Tower -> fr, Colosseum -> it, Via del Corso -> it, Lisbn -> pt, Toky -> jp) is
        // always included in the country shards asked.
        let mut world_hits: Option<Vec<Hit>> = None;
        let mut world_ccs: Vec<usize> = Vec::new();
        if let Some(w) = self.world.filter(|_| self.shards.len() > 1) {
            self.asked[w].fetch_add(1, Relaxed);
            let wh = search::search_memo(&self.shards[w], w as u16, p, Some(&self.memo)).0;
            let g = &self.shards[w];
            for h in wh.iter().take(5) {
                let e = g.ent(h.ent);
                if e.adm == NONE {
                    continue;
                }
                let Some(cc) = g.str(g.adm(e.adm).cc) else { continue };
                if let Some(i) = self.shards.iter().position(|s| s.meta.cc == cc) {
                    if Some(i) != self.world && !world_ccs.contains(&i) {
                        world_ccs.push(i);
                        if world_ccs.len() >= 2 {
                            break;
                        }
                    }
                }
            }
            world_hits = Some(wh);
        }
        let (shards, guessed) = self.route(p, &world_ccs);
        let (hits, mut asked) = self.ask(p, &shards, guessed, world_hits);
        if hits.is_empty() && guessed == 0 && self.shards.len() > 1 {
            // If `named()` / `world.idx` routed only to shards that returned zero hits (e.g. a street name
            // without a town where a common word matched unrelated countries), fall back to `guess()` (#38).
            let retry: Vec<usize> = self.guess(p).into_iter().filter(|i| !asked.contains(i)).collect();
            if !retry.is_empty() {
                let (more, more_asked) = self.ask(p, &retry, retry.len(), None);
                for i in more_asked {
                    if !asked.contains(&i) {
                        asked.push(i);
                    }
                }
                if !more.is_empty() {
                    return (more, asked);
                }
            }
        }
        if hits.is_empty() && p.typos && self.shards.len() > 1 {
            let fallback = self.fallback_shards(p);
            let retry: Vec<usize> = fallback
                .into_iter()
                .filter(|&i| !asked.contains(&i) || (guessed > 0 && Some(i) != self.world))
                .collect();
            if !retry.is_empty() {
                let (more, more_asked) = self.ask(p, &retry, 0, None);
                for i in more_asked {
                    if !asked.contains(&i) {
                        asked.push(i);
                    }
                }
                return (more, asked);
            }
        }
        (hits, asked)
    }

    /// A search with the map's view: the shards nearest its centre first, more only when they have no answer
    /// with every word.
    ///
    /// 1. The world shard, the country under the centre of the map (and the next one when the view reaches
    ///    well into it), and the countries of the towns the world shard finds outside the view, unless the town
    ///    is all that was asked for.
    /// 2. When none of them has an answer with every word near enough: the other countries the view reaches.
    /// 3. When still none has every word: the countries of places named by the words, then the largest shards
    ///    that know every word as typed.
    ///
    /// Answers far outside a view zoomed in to a town or closer come after those inside it, unless they are
    /// much better: a village of the same name abroad does not push back the street one is looking at.
    fn search_view(&self, p: &Query, lon: f64, lat: f64) -> (Vec<Hit>, Vec<usize>) {
        let reach = view_km(lat, p.zoom).max(MIN_REACH_KM);
        let near = self.shards_near(lon, lat, reach);
        let mut asked: Vec<usize> = Vec::new();
        let mut hits: Vec<Hit> = Vec::new();
        let mut full = false;
        let ask = |i: usize, q: &Query, asked: &mut Vec<usize>, hits: &mut Vec<Hit>, full: &mut bool| {
            if asked.contains(&i) {
                return;
            }
            asked.push(i);
            self.asked[i].fetch_add(1, Relaxed);
            let (h, f) = search::search_memo(&self.shards[i], i as u16, q, Some(&self.memo));
            *full |= f && !h.is_empty();
            hits.extend(h);
        };
        let far = |h: &Hit| search::metres(lon, lat, h.x as f64 / UNIT, h.y as f64 / UNIT) / 1000.0 > reach;
        let digits = p.q.chars().any(|c| c.is_ascii_digit() || matches!(c, '０'..='９'));
        // the country under the centre first (and the next when the view reaches well into it): when one has an
        // answer near the view with every word as typed, the countries of towns the words name elsewhere are not
        // asked, and the world shard is asked without typos
        let mut typed = false;
        for (k, &(d, i)) in near.iter().enumerate() {
            if k == 0 || (k < STAGE1_NEAR && d <= reach * 0.5) {
                if asked.contains(&i) {
                    continue;
                }
                asked.push(i);
                self.asked[i].fetch_add(1, Relaxed);
                let (h, f, t) = search::search_typed(&self.shards[i], i as u16, p, Some(&self.memo));
                full |= f && !h.is_empty();
                typed |= t && !h.is_empty() && strong(&h, lon, lat, reach);
                hits.extend(h);
            }
        }
        // the world shard: towns and countries, and through them the countries the words name.
        // Skip when a near shard already answered a query containing digits (house number / postcode) as typed:
        // world.idx holds neither streets nor house numbers.
        let mut towns: Vec<usize> = Vec::new();
        if let Some(w) = self.world.filter(|_| !(typed && digits)) {
            let plain = Query { typos: false, ..p.clone() };
            let (h, f) = search::search_memo(&self.shards[w], w as u16, if typed { &plain } else { p }, Some(&self.memo));
            asked.insert(0, w);
            self.asked[w].fetch_add(1, Relaxed);
            if (!f || digits) && !typed {
                let g = &self.shards[w];
                for x in h.iter().take(5).filter(|x| far(x)) {
                    let e = g.ent(x.ent);
                    if e.kind != 0 || e.adm == NONE {
                        continue;
                    }
                    let Some(cc) = g.str(g.adm(e.adm).cc) else { continue };
                    if let Some(i) = self.shards.iter().position(|s| s.meta.cc == cc) {
                        if !towns.contains(&i) && towns.len() < 3 {
                            towns.push(i);
                        }
                    }
                }
            }
            full |= f && !h.is_empty() && !digits;
            hits.extend(h);
        }
        // ("Dorfstraße, Ludesch": the world shard has no answer with both words, its words still name a town)
        let from_named = towns.is_empty() && !typed && search::words_of(&p.q, 0).len() >= 2;
        if from_named {
            towns = self.named(p);
        }
        for (k, i) in towns.into_iter().enumerate() {
            if from_named && k >= 3 && full {
                break;
            }
            ask(i, p, &mut asked, &mut hits, &mut full);
        }
        if !full || !strong(&hits, lon, lat, reach) {
            for &(_, i) in near.iter().take(STAGE2_NEAR) {
                ask(i, p, &mut asked, &mut hits, &mut full);
            }
        }
        if !full && !from_named {
            for i in self.named(p) {
                ask(i, p, &mut asked, &mut hits, &mut full);
            }
        }
        if !full {
            let plain = Query { typos: false, ..p.clone() };
            for i in self.guess(p) {
                ask(i, &plain, &mut asked, &mut hits, &mut full);
            }
        }
        push_back_far(p, lon, lat, &mut hits);
        (self.merge(p, hits), asked)
    }

    /// The most relevant shards that know every word as typed (the last a beginning), at most six.
    /// Pre-filters through each shard's compact `WordBloom` so irrelevant shards never fault in their dictionaries,
    /// then ranks matching shards by admin-place coverage (e.g. "Budapest" / "Szeged" in `hu.idx`) and rarest-word
    /// posting weight rather than raw shard size alone so smaller country shards are never crowded out by larger
    /// countries with incidental street-name or POI matches (#37).
    fn guess(&self, p: &Query) -> Vec<usize> {
        let bbox_shards = p.bbox.map(|b| self.shards_in_bbox(b));
        let mut known: Vec<(u64, u64, usize)> = Vec::new();
        for (i, s) in self.shards.iter().enumerate() {
            if Some(i) == self.world {
                continue;
            }
            if let Some(ref allowed) = bbox_shards {
                if !allowed.contains(&i) {
                    continue;
                }
            }
            let langs = s.effective_langs();
            let mode = crate::text::PostcodeMode::from_cc(&s.meta.cc);
            let ends_dot = p.q.trim_end().ends_with('.');
            let raw_words = if mode != crate::text::PostcodeMode::Default {
                let parsed = search::parse_of(&p.q, mode);
                let w = search::words_query_of(&parsed.text, langs, !ends_dot);
                if w.is_empty() { search::words_query_of(&p.q, langs, !ends_dot) } else { w }
            } else {
                search::words_query_of(&p.q, langs, !ends_dot)
            };
            let syn = &s.meta.synonyms;
            let n_raw = raw_words.len();
            let words: Vec<&str> = raw_words
                .iter()
                .enumerate()
                .map(|(k, w)| if !ends_dot && k + 1 == n_raw { w.as_str() } else { crate::text::synonym_of(w.as_str(), syn) })
                .collect();
            let n = words.len();
            // Skip house numbers when the query also has text words; for numeric-only queries (e.g. postcode
            // prefixes like "949" or "800"), check the shard's dictionary so only shards that index them are asked.
            let skip_digits = words.iter().any(|w| !w.as_bytes()[0].is_ascii_digit());
            let is_kind = |w: &str| crate::text::is_street_kind(w, langs) || s.is_custom_synonym_target(w);
            let skip_kind = n >= 2 && words.iter().any(|w| !w.as_bytes()[0].is_ascii_digit() && !is_kind(w));
            let may_have = words.iter().enumerate().all(|(k, w)| {
                (skip_digits && w.as_bytes()[0].is_ascii_digit())
                    || (skip_kind && is_kind(w))
                    || if k + 1 == n {
                        s.may_have_prefix(w)
                    } else {
                        s.may_have_word(w)
                    }
                    || (n >= 2
                        && crate::text::split_suffix(w, langs).is_some_and(|(st, sf)| {
                            s.may_have_word(st) && if k + 1 == n { s.may_have_prefix(sf) } else { s.may_have_word(sf) }
                        }))
                    || crate::text::directional_alt(w, langs).is_some_and(|alt| s.may_have_word(alt))
                    || (k + 1 == n
                        && (crate::text::short_abbr_expansion(w, langs).is_some_and(|alt| s.may_have_word(&alt))
                            || {
                                let st = crate::text::synonym_of(w, syn);
                                st != *w && s.may_have_word(st)
                            }))
            });
            if !may_have {
                continue;
            }
            let dict = s.dict();
            let mut all = true;
            let mut max_adm_bytes = 0u64;
            let mut min_post = u64::MAX;
            let mut score_range = |lo: u32, hi: u32| {
                let hi_cap = hi.min(lo.saturating_add(8));
                let aw = s.adm_with(lo, hi_cap);
                let mut ab = 0u64;
                for &entry in aw.iter().take(16) {
                    ab = ab.saturating_add(s.adm_member_bytes(entry as u32) as u64);
                }
                max_adm_bytes = max_adm_bytes.max(ab);
                let pb = (s.post_bytes(lo, hi_cap) as u64).max(ab);
                min_post = min_post.min(pb);
            };
            for (k, w) in words.iter().enumerate() {
                if skip_digits && w.as_bytes()[0].is_ascii_digit() {
                    continue;
                }
                if k + 1 == n {
                    let (a, b) = dict.prefix_range(w);
                    if b > a {
                        score_range(a, b);
                        continue;
                    }
                } else if let Some(id) = dict.find(w) {
                    score_range(id, id + 1);
                    continue;
                }
                if n >= 2 {
                    if let Some((st, sf)) = crate::text::split_suffix(w, langs) {
                        if let Some(st_id) = dict.find(st) {
                            let sf_ok = if k + 1 == n {
                                let (a, b) = dict.prefix_range(sf);
                                b > a
                            } else {
                                dict.find(sf).is_some()
                            };
                            if sf_ok {
                                score_range(st_id, st_id + 1);
                                continue;
                            }
                        }
                    }
                }
                if let Some(alt_id) = crate::text::directional_alt(w, langs).and_then(|alt| dict.find(alt)) {
                    score_range(alt_id, alt_id + 1);
                    continue;
                }
                if k + 1 == n {
                    if let Some(alt_id) = crate::text::short_abbr_expansion(w, langs).and_then(|alt| dict.find(&alt)) {
                        score_range(alt_id, alt_id + 1);
                        continue;
                    }
                    let st = crate::text::synonym_of(w, syn);
                    if st != *w {
                        if let Some(alt_id) = dict.find(st) {
                            score_range(alt_id, alt_id + 1);
                            continue;
                        }
                    }
                }
                if skip_kind && is_kind(w) {
                    continue;
                }
                all = false;
                break;
            }
            if all {
                if min_post == u64::MAX {
                    min_post = 0;
                }
                let rank = max_adm_bytes.min(100_000).saturating_add(min_post.saturating_mul(16));
                known.push((rank, s.meta.entries, i));
            }
        }
        known.sort_unstable_by(|a, b| b.cmp(a));
        known.iter().take(6).map(|&(_, _, i)| i).collect()
    }

    fn ask(&self, p: &Query, shards: &[usize], guessed: usize, world_hits: Option<Vec<Hit>>) -> (Vec<Hit>, Vec<usize>) {
        let world_done = world_hits.is_some();
        let mut hits: Vec<Hit> = world_hits.unwrap_or_default();
        // (shards chosen for knowing the words as typed are asked for the words as typed)
        let plain = Query { typos: false, ..p.clone() };
        for &i in shards {
            if Some(i) == self.world && world_done {
                continue;
            }
            let exact = guessed > 0 && Some(i) != self.world;
            self.asked[i].fetch_add(1, Relaxed);
            hits.extend(search::search_memo(&self.shards[i], i as u16, if exact { &plain } else { p }, Some(&self.memo)).0);
        }
        // (a server with one shard and a map's view: far answers after near ones, as with many shards)
        if let (Some(lon), Some(lat)) = (p.lon, p.lat) {
            push_back_far(p, lon, lat, &mut hits);
        }
        (self.merge(p, hits), shards.to_vec())
    }

    /// The answers of several shards in one list, best first, each place once.
    fn merge(&self, p: &Query, mut hits: Vec<Hit>) -> Vec<Hit> {
        let t = std::time::Instant::now();
        // Prefer country-shard copies over `world.idx` on equal scores: `world.idx` strips street and
        // house-number fields to stay compact, whereas the country shard carries the full address (#39).
        let is_world = |h: &Hit| self.world == Some(h.shard as usize);
        hits.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| is_world(a).cmp(&is_world(b))));
        struct SeenHit {
            osm_type: u8,
            osm_id: u64,
            shard: u16,
            name: u32,
            x: i32,
            y: i32,
            town: u32,
            kind: u8,
            out_idx: usize,
        }
        struct SeenNum {
            shard: u16,
            name: u32,
            num: String,
            x: i32,
            y: i32,
        }
        // an entry of the world shard is also in its country's shard: once
        let mut out: Vec<Hit> = Vec::with_capacity(p.limit);
        let mut world_in_out = 0usize;
        // Names are compared by string ID within a shard (each string is stored once) and as text only between
        // shards, and only when the points are near and share the same feature kind (so a street never suppresses
        // a nearby same-named locality).
        let mut seen: Vec<SeenHit> = Vec::new();
        // Same address from two sources, or from two pieces of one street, once.
        let mut seen_num: Vec<SeenNum> = Vec::new();
        let (mut a, mut b) = (String::new(), String::new());
        for h in hits {
            if out.len() >= p.limit {
                if world_in_out == 0 {
                    break;
                }
                if h.is_street_house() || is_world(&h) {
                    continue;
                }
            }
            let s = &self.shards[h.shard as usize];
            let e = s.ent(h.ent);
            if h.is_street_house() {
                let n = if h.num != NONE {
                    s.num(&e, h.num).map(|n| n.0).unwrap_or_default()
                } else {
                    h.interp.to_string()
                };
                let near = |k: &SeenNum| search::metres(k.x as f64 / UNIT, k.y as f64 / UNIT, h.x as f64 / UNIT, h.y as f64 / UNIT) < 150.0;
                if seen_num.iter().any(|k| k.shard == h.shard && k.name == e.name && k.num == n && near(k)) {
                    continue;
                }
                seen_num.push(SeenNum { shard: h.shard, name: e.name, num: n, x: h.x, y: h.y });
            }
            // (a street's town)
            let town = if e.kind == 1 && e.adm != NONE { s.adm(e.adm).city } else { NONE };
            let same = |k: &SeenHit, a: &mut String, b: &mut String| {
                if e.osm_id != 0 && k.osm_type == e.osm_type && k.osm_id == e.osm_id && !h.is_street_house() {
                    return true;
                }
                if h.is_street_house() {
                    return false;
                }
                // one street, one answer: the pieces of a street with the same name in the same town, however far
                // apart (the best piece first)
                if e.kind == 1 && k.shard == h.shard && k.name == e.name && k.town != NONE && k.town == town {
                    return true;
                }
                if k.kind != e.kind {
                    return false;
                }
                if search::metres(k.x as f64 / UNIT, k.y as f64 / UNIT, h.x as f64 / UNIT, h.y as f64 / UNIT) >= 400.0 {
                    return false;
                }
                if k.shard == h.shard {
                    return k.name == e.name;
                }
                self.shards[k.shard as usize].strs().get(k.name, a) == s.strs().get(e.name, b)
            };
            if let Some(pos) = seen.iter().position(|k| same(k, &mut a, &mut b)) {
                let oi = seen[pos].out_idx;
                let exact_osm = e.osm_id != 0 && seen[pos].osm_type == e.osm_type && seen[pos].osm_id == e.osm_id;
                // Upgrade a `world.idx` hit in place when its country-shard copy arrives with a slightly lower
                // score (e.g. language rules differing between `world.idx` and the country shard), preserving the
                // winning rank score while restoring full street / housenumber properties (#39).
                if is_world(&out[oi]) && !is_world(&h) && !h.is_street_house() && (exact_osm || out[oi].score - h.score <= 0.25) {
                    out[oi] = Hit { score: out[oi].score, ..h };
                    seen[pos] = SeenHit {
                        osm_type: e.osm_type,
                        osm_id: e.osm_id,
                        shard: h.shard,
                        name: e.name,
                        x: h.x,
                        y: h.y,
                        town,
                        kind: e.kind,
                        out_idx: oi,
                    };
                    world_in_out -= 1;
                }
                continue;
            }
            if out.len() >= p.limit {
                continue;
            }
            let out_idx = out.len();
            if !h.is_street_house() {
                if is_world(&h) {
                    world_in_out += 1;
                }
                seen.push(SeenHit {
                    osm_type: e.osm_type,
                    osm_id: e.osm_id,
                    shard: h.shard,
                    name: e.name,
                    x: h.x,
                    y: h.y,
                    town,
                    kind: e.kind,
                    out_idx,
                });
            }
            out.push(h);
            if out.len() >= p.limit && world_in_out == 0 {
                break;
            }
        }
        // world hits whose country shard was not asked
        if world_in_out > 0 {
            for h in out.iter_mut().filter(|h| is_world(h)) {
                *h = self.country_copy(*h);
            }
        }
        stage::add(Stage::Merge, t);
        out
    }

    /// The same OSM object from its country shard's grid cell at a world hit's point, keeping the hit's score.
    fn country_copy(&self, h: Hit) -> Hit {
        let g = &self.shards[h.shard as usize];
        let e = g.ent(h.ent);
        // Only POIs/landmarks (`kind == 2`) had street/housenumber stripped in `world.idx`;
        // skip places (`kind == 0`) so city hits do not fault in foreign country grid cells.
        if h.num != NONE || e.kind != 2 || e.osm_id == 0 || e.adm == NONE {
            return h;
        }
        let Some(cc) = g.str(g.adm(e.adm).cc) else { return h };
        let (lon, lat) = (e.x as f64 / UNIT, e.y as f64 / UNIT);
        for (k, s) in self.shards.iter().enumerate() {
            if Some(k) == self.world || s.meta.cc != cc || !s.covers(lon, lat) {
                continue;
            }
            let mut found = None;
            let mut cur = (usize::MAX, 0usize, 0usize);
            s.cell(e.x.div_euclid(CELL), e.y.div_euclid(CELL), |id| {
                if found.is_none() {
                    // (v4: check kind from the hot row before decoding the cold record for the OSM id)
                    let mut c = s.ent_cursor(id, &mut cur);
                    if c.kind != 2 {
                        return;
                    }
                    s.ent_cold(&mut c);
                    if c.osm_id == e.osm_id && c.osm_type == e.osm_type {
                        found = Some((id, c.x, c.y));
                    }
                }
            });
            if let Some((ent, x, y)) = found {
                return Hit { shard: k as u16, ent, num: NONE, interp: 0, score: h.score, x, y };
            }
        }
        h
    }

    /// What is at a point: the nearest house numbers, streets, places and objects, nearest first.
    /// Uses stored simplified street polylines when present so long streets match anywhere along their length.
    pub fn reverse(&self, lon: f64, lat: f64, limit: usize, radius_km: f64) -> Vec<Hit> {
        self.reverse_filtered(lon, lat, limit, radius_km, None)
    }

    /// Reverse lookup with an optional Photon `Filter` applied inside the spatial search, so excluded layers
    /// (such as house numbers when `layer=street` is requested) never crowd out matching hits or waste work.
    pub fn reverse_filtered(&self, lon: f64, lat: f64, limit: usize, radius_km: f64, filter: Option<&Filter>) -> Vec<Hit> {
        // A street polyline runs along the full road corridor, so a tap near a house or POI beside the road often
        // lands slightly closer to the street centreline than to the building point. A small rank offset keeps
        // houses and objects right at the point ahead of their road while empty road taps still find the street.
        const STREET_BIAS_M: f64 = 20.0;
        const MAX_REVERSE_VISITED: usize = 25_000;
        let f = filter.filter(|f| !f.is_empty());
        let allow_houses = f.is_none_or(Filter::allows_house_number);
        let addr_mode = f.is_some_and(Filter::has_address_layer);
        let has_tag_filter = f.is_some_and(|f| !f.include.is_empty() || !f.exclude.is_empty());
        // Precompute per-layer acceptance once so inner grid cells never compare layer strings.
        let allow_atype = match f.filter(|f| !f.layers.is_empty()) {
            None => [true; 9],
            Some(f) => {
                let mut at = [false; 9];
                for (idx, name) in ATYPE.iter().enumerate() {
                    at[idx] = f.layers.iter().any(|l| l == name);
                }
                at
            }
        };
        let max_d = radius_km * 1000.0;
        let max_d_sq = max_d * max_d;
        let cos_lat = lat.to_radians().cos().max(0.05);
        let kx = 111_320.0 * cos_lat;
        let ky = 110_540.0;
        let dist_sq = |px: f64, py: f64| -> f64 {
            let dx = (px - lon) * kx;
            let dy = (py - lat) * ky;
            dx * dx + dy * dy
        };
        let seg_dist_sq = |ax: f64, ay: f64, bx: f64, by: f64| -> (f64, i32, i32) {
            let (dx, dy) = ((bx - ax) * kx, (by - ay) * ky);
            let len_sq = dx * dx + dy * dy;
            let t = if len_sq == 0.0 { 0.0 } else { (((lon - ax) * kx * dx + (lat - ay) * ky * dy) / len_sq).clamp(0.0, 1.0) };
            let (cx, cy) = (ax + t * (bx - ax), ay + t * (by - ay));
            let ex = (lon - cx) * kx;
            let ey = (lat - cy) * ky;
            (ex * ex + ey * ey, (cx * UNIT).round() as i32, (cy * UNIT).round() as i32)
        };
        let (cx, cy) = (((lon * UNIT) as i32).div_euclid(CELL), ((lat * UNIT) as i32).div_euclid(CELL));
        let rings_x = ((radius_km / (1.113 * cos_lat)).ceil() as i32).clamp(0, 12);
        let rings_y = ((radius_km / 1.105).ceil() as i32).clamp(0, 6);
        let rings = rings_x.max(rings_y);
        REV_SCRATCH.with(|cell| {
            let sc = &mut *cell.borrow_mut();
            if sc.found.capacity() > 16_384 {
                sc.found = Vec::with_capacity(256);
            } else {
                sc.found.clear();
            }
            if sc.seen.capacity() > 65_536 {
                sc.seen = FxSet::with_capacity_and_hasher(1024, Default::default());
            } else {
                sc.seen.clear();
            }
            let found = &mut sc.found;
            let seen_ent = &mut sc.seen;
            let pts = &mut sc.pts;
            let class_ok = &mut sc.class_ok;
            let kbuf = &mut sc.kbuf;
            let vbuf = &mut sc.vbuf;
            let ccbuf = &mut sc.ccbuf;
            'shards: for (i, s) in self.shards.iter().enumerate() {
                if Some(i) == self.world || !(-1..=1).any(|dx| (-1..=1).any(|dy| s.covers(lon + dx as f64 * 0.1, lat + dy as f64 * 0.1))) {
                    continue;
                }
                if let Some(want_cc) = f.and_then(|f| f.country.as_deref()) {
                    if !s.meta.cc.is_empty() && !want_cc.eq_ignore_ascii_case(&s.meta.cc) {
                        continue;
                    }
                }
                // Lazy per-class cache (0=unknown, 1=rejected, 2=accepted) reused via thread-local scratch.
                if has_tag_filter {
                    class_ok.clear();
                    class_ok.resize(s.n_classes(), 0);
                }
                let strs = s.strs();
                let hot = s.hot_view();
                let grid = s.grid_view();
                let geom = s.geom_view();
                for r in 0..=rings {
                    for dx in -r..=r {
                        if dx.abs() > rings_x {
                            continue;
                        }
                        for dy in -r..=r {
                            if dy.abs() > rings_y || (dx.abs() != r && dy.abs() != r) {
                                continue;
                            }
                            if seen_ent.len() >= MAX_REVERSE_VISITED {
                                break 'shards;
                            }
                            let mut ent_cur = (usize::MAX, 0usize, 0usize);
                            grid.cell(cx + dx, cy + dy, |id| {
                                if seen_ent.len() >= MAX_REVERSE_VISITED {
                                    return;
                                }
                                if !seen_ent.insert((i as u16, id)) {
                                    return;
                                }
                                let e = match &hot {
                                    Some(h) => h.ent_hot(id, None).0,
                                    None => s.ent_cursor(id, &mut ent_cur),
                                };
                                let mut entry_ok = allow_atype[ent_atype(&e)];
                                let mut cc_ok: Option<bool> = None;
                                if let Some(want_cc) = f.and_then(|f| f.country.as_deref()) {
                                    if entry_ok || (allow_houses && e.nnum > 0) {
                                        let cc = if e.adm != NONE {
                                            let cid = s.adm(e.adm).cc;
                                            if cid != NONE { strs.get(cid, ccbuf) } else { "" }
                                        } else {
                                            s.meta.cc.as_str()
                                        };
                                        let ok = want_cc.eq_ignore_ascii_case(cc);
                                        cc_ok = Some(ok);
                                        if !ok {
                                            entry_ok = false;
                                        }
                                    }
                                }
                                if entry_ok && has_tag_filter {
                                    let cid = e.class as usize;
                                    let mut cached = class_ok.get(cid).copied().unwrap_or(0);
                                    if cached == 0 {
                                        let flt = f.unwrap();
                                        let class = s.class(e.class);
                                        let k = strs.get(class.key, kbuf);
                                        let v = strs.get(class.value, vbuf);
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
                                let want_nums = allow_houses && e.nnum > 0 && cc_ok.unwrap_or(true);
                                if !entry_ok && !want_nums {
                                    return;
                                }
                                let mut m_sq = f64::INFINITY;
                                let (mut hx, mut hy) = (e.x, e.y);
                                if entry_ok || !addr_mode {
                                    m_sq = dist_sq(e.lon(), e.lat());
                                    if e.kind == 1 {
                                        geom.geom(id, e.x, e.y, pts, |line| {
                                            for seg in line.windows(2) {
                                                let (d_sq, sx, sy) = seg_dist_sq(
                                                    seg[0].0 as f64 / UNIT,
                                                    seg[0].1 as f64 / UNIT,
                                                    seg[1].0 as f64 / UNIT,
                                                    seg[1].1 as f64 / UNIT,
                                                );
                                                if d_sq < m_sq {
                                                    (m_sq, hx, hy) = (d_sq, sx, sy);
                                                }
                                            }
                                        });
                                    }
                                }
                                if entry_ok && m_sq <= max_d_sq {
                                    let m = m_sq.sqrt();
                                    let rank = if e.kind == 1 { m + STREET_BIAS_M } else { m };
                                    found.push((rank, m, Hit { shard: i as u16, ent: id, num: NONE, interp: 0, score: 0.0, x: hx, y: hy }));
                                }
                                // a street's houses lie around its line or point: `layer=address` collects every
                                // house number within `radius` regardless of street centroid distance or per-street
                                // cap, while default / `layer=house` keeps up to `limit.clamp(1, 5)` nearest houses
                                if want_nums && (addr_mode || m_sq < 9_000_000.0) {
                                    if addr_mode {
                                        s.num_coords(&e, |k, nx, ny| {
                                            let d_sq = dist_sq(nx as f64 / UNIT, ny as f64 / UNIT);
                                            if d_sq <= max_d_sq {
                                                let d = d_sq.sqrt();
                                                found.push((d, d, Hit { shard: i as u16, ent: id, num: k, interp: 0, score: 0.0, x: nx, y: ny }));
                                            }
                                        });
                                    } else {
                                        let keep = limit.clamp(1, 5);
                                        let mut top = [(f64::INFINITY, 0u32, 0i32, 0i32); 5];
                                        let mut ntop = 0usize;
                                        s.num_coords(&e, |k, nx, ny| {
                                            let d_sq = dist_sq(nx as f64 / UNIT, ny as f64 / UNIT);
                                            if d_sq <= max_d_sq && (ntop < keep || d_sq < top[ntop - 1].0) {
                                                let mut pos = ntop.min(keep - 1);
                                                if ntop < keep {
                                                    ntop += 1;
                                                }
                                                while pos > 0 && d_sq < top[pos - 1].0 {
                                                    top[pos] = top[pos - 1];
                                                    pos -= 1;
                                                }
                                                top[pos] = (d_sq, k, nx, ny);
                                            }
                                        });
                                        for &(d_sq, k, x, y) in &top[..ntop] {
                                            let d = d_sq.sqrt();
                                            found.push((d, d, Hit { shard: i as u16, ent: id, num: k, interp: 0, score: 0.0, x, y }));
                                        }
                                    }
                                }
                            });
                        }
                    }
                    // nothing in a farther ring can be nearer than what a full ring around the point has given
                    let reach = (r as f64) * 700.0 * cos_lat;
                    if found.iter().filter(|f| f.0 <= reach).count() >= limit {
                        break;
                    }
                }
            }
            let cmp_rev = |a: &(f64, f64, Hit), b: &(f64, f64, Hit)| {
                a.0.total_cmp(&b.0)
                    .then_with(|| a.2.shard.cmp(&b.2.shard))
                    .then_with(|| a.2.ent.cmp(&b.2.ent))
                    .then_with(|| a.2.num.cmp(&b.2.num))
            };
            if limit > 0 && found.len() > limit.saturating_mul(3) {
                let (head, _, _) = found.select_nth_unstable_by(limit, cmp_rev);
                head.sort_unstable_by(cmp_rev);
            } else {
                found.sort_by(|a, b| a.0.total_cmp(&b.0));
            }
            found
                .iter()
                .take(limit)
                .map(|&(_, m, mut h)| {
                    h.score = m as f32;
                    h
                })
                .collect()
        })
    }

    /// Photon's answer: a GeoJSON FeatureCollection with Photon's properties. Written straight into one string
    /// in fixed alphabetical key order (zero per-property heap allocations, byte-identical to `photon_json_tree`).
    pub fn photon_json(&self, hits: &[Hit], lang: &str) -> String {
        self.photon_json_inner(hits, lang, None)
    }

    /// Like `photon_json`, plus a `debug` diagnostic object inside each feature's `properties` (`&debug=1`, #43).
    pub fn photon_json_debug(&self, hits: &[Hit], lang: &str, p: &Query) -> String {
        self.photon_json_inner(hits, lang, Some(p))
    }

    fn photon_json_inner(&self, hits: &[Hit], lang: &str, debug_q: Option<&Query>) -> String {
        let mut out = String::with_capacity(256 + hits.len() * 400);
        out.push_str("{\"features\":[");
        let mut buf = String::with_capacity(64);
        for (n, h) in hits.iter().enumerate() {
            let s = &self.shards[h.shard as usize];
            let e = s.ent(h.ent);
            let strs = s.strs();
            let name = match lang {
                "" => e.name,
                "en" if e.name_en != NONE => e.name_en,
                "en" => e.name,
                other => s.lang_name(h.ent, other).unwrap_or(e.name),
            };
            let class = s.class(e.class);
            let adm = (e.adm != NONE).then(|| s.adm(e.adm));
            if n > 0 {
                out.push(',');
            }
            out.push_str("{\"geometry\":{\"coordinates\":[");
            push_f64(&mut out, h.x as f64 / UNIT);
            out.push(',');
            push_f64(&mut out, h.y as f64 / UNIT);
            out.push_str("],\"type\":\"Point\"},\"properties\":{");

            let mut first = true;
            let put_str = |out: &mut String, first: &mut bool, k: &str, v: &str| {
                if v.is_empty() {
                    return;
                }
                if !*first {
                    out.push(',');
                }
                *first = false;
                out.push('"');
                out.push_str(k);
                out.push_str("\":");
                push_str_json(out, v);
            };
            let put_id = |out: &mut String, first: &mut bool, k: &str, id: u32, buf: &mut String| {
                if id != NONE {
                    put_str(out, first, k, strs.get(id, buf));
                }
            };

            // 1. city
            if let Some(ref a) = adm {
                put_id(&mut out, &mut first, "city", s.adm_lang(e.adm, 0, lang).unwrap_or(a.city), &mut buf);
                // 2. country & 3. countrycode
                if a.cc != NONE {
                    let cc = strs.get(a.cc, &mut buf);
                    if !cc.is_empty() {
                        if let Some(c) = s.meta.countries.get(cc).and_then(|n| n.get(lang).or(n.get("name"))).filter(|c| !c.is_empty()) {
                            put_str(&mut out, &mut first, "country", c);
                        }
                        if cc.is_ascii() && cc.len() <= 16 {
                            let mut up = [0u8; 16];
                            for (dst, &src) in up.iter_mut().zip(cc.as_bytes()) {
                                *dst = src.to_ascii_uppercase();
                            }
                            let up_s = std::str::from_utf8(&up[..cc.len()]).unwrap_or("");
                            put_str(&mut out, &mut first, "countrycode", up_s);
                        } else {
                            let up = cc.to_uppercase();
                            put_str(&mut out, &mut first, "countrycode", &up);
                        }
                    }
                }
                // 4. county
                put_id(&mut out, &mut first, "county", s.adm_lang(e.adm, 2, lang).unwrap_or(a.county), &mut buf);
                // 5. district
                put_id(&mut out, &mut first, "district", s.adm_lang(e.adm, 1, lang).unwrap_or(a.district), &mut buf);
            }
            let is_house = h.is_street_house();
            // 6. extent
            if let (Some(x), true) = (e.ext, !is_house) {
                if !first {
                    out.push(',');
                }
                first = false;
                out.push_str("\"extent\":[");
                for (k, &c) in x.iter().enumerate() {
                    if k > 0 {
                        out.push(',');
                    }
                    push_f64(&mut out, c as f64 / UNIT);
                }
                out.push(']');
            }
            // 7. housenumber
            if h.num != NONE {
                if let Some((hn, _, _)) = s.num(&e, h.num) {
                    put_str(&mut out, &mut first, "housenumber", &hn);
                }
            } else if h.interp != 0 {
                buf.clear();
                let _ = write!(&mut buf, "{}", h.interp);
                put_str(&mut out, &mut first, "housenumber", &buf);
            } else {
                put_id(&mut out, &mut first, "housenumber", e.hnr, &mut buf);
            }
            // 7b. interpolated (only when house number was linearly interpolated)
            if h.interp != 0 {
                if !first {
                    out.push(',');
                }
                first = false;
                out.push_str("\"interpolated\":true");
            }
            // 8. locality
            if let Some(ref a) = adm {
                put_id(&mut out, &mut first, "locality", s.adm_lang(e.adm, 4, lang).unwrap_or(a.locality), &mut buf);
            }
            // 9. name
            if !is_house {
                put_id(&mut out, &mut first, "name", name, &mut buf);
            }
            let hit_osm = if h.num != NONE {
                s.num_osm_ent(&e, h.num)
            } else if h.interp != 0 {
                None
            } else if e.osm_id > 0 {
                Some((e.osm_type, e.osm_id))
            } else {
                None
            };
            // 10. osm_id
            if let Some((_, oid)) = hit_osm {
                if !first {
                    out.push(',');
                }
                first = false;
                let _ = write!(&mut out, "\"osm_id\":{}", oid);
            }
            // 11. osm_key
            if is_house {
                put_str(&mut out, &mut first, "osm_key", "place");
            } else {
                put_id(&mut out, &mut first, "osm_key", class.key, &mut buf);
            }
            // 12. osm_type
            if let Some((ot, _)) = hit_osm {
                let mut ch = [0u8; 4];
                put_str(&mut out, &mut first, "osm_type", (ot as char).encode_utf8(&mut ch));
            }
            // 13. osm_value
            if is_house {
                put_str(&mut out, &mut first, "osm_value", "house");
            } else {
                put_id(&mut out, &mut first, "osm_value", class.value, &mut buf);
            }
            // 14. postcode
            put_id(&mut out, &mut first, "postcode", e.postcode, &mut buf);
            // 15. state
            if let Some(ref a) = adm {
                put_id(&mut out, &mut first, "state", s.adm_lang(e.adm, 3, lang).unwrap_or(a.state), &mut buf);
            }
            // 16. street
            if is_house {
                put_id(&mut out, &mut first, "street", name, &mut buf);
            } else {
                put_id(&mut out, &mut first, "street", e.street, &mut buf);
            }
            // 17. type
            if is_house {
                put_str(&mut out, &mut first, "type", "house");
            } else {
                put_str(&mut out, &mut first, "type", ATYPE[ent_atype(&e)]);
            }
            if let Some(q) = debug_q {
                let d = search::explain_hit(s, q, h);
                if !first {
                    out.push(',');
                }
                out.push_str("\"debug\":{\"shard\":");
                push_str_json(&mut out, &d.shard);
                let _ = write!(&mut out, ",\"score\":{:.3},\"importance\":{:.3},\"match\":", d.score, d.importance);
                push_str_json(&mut out, d.match_type);
                let _ = write!(&mut out, ",\"max_edit_distance\":{},\"matched_fields\":[", d.max_edit_distance);
                for (fi, f) in d.matched_fields.iter().enumerate() {
                    if fi > 0 {
                        out.push(',');
                    }
                    push_str_json(&mut out, f);
                }
                out.push(']');
                if let Some(pm) = d.postcode_match {
                    out.push_str(",\"postcode_match\":");
                    push_str_json(&mut out, pm);
                }
                if let Some(hm) = d.housenumber_match {
                    out.push_str(",\"housenumber_match\":");
                    push_str_json(&mut out, hm);
                }
                out.push_str(",\"words\":[");
                for (wi, w) in d.words.iter().enumerate() {
                    if wi > 0 {
                        out.push(',');
                    }
                    out.push_str("{\"word\":");
                    push_str_json(&mut out, &w.word);
                    out.push_str(",\"field\":");
                    push_str_json(&mut out, w.field);
                    out.push_str(",\"match\":");
                    push_str_json(&mut out, w.match_type);
                    if let Some(ed) = w.edit_distance {
                        let _ = write!(&mut out, ",\"edit_distance\":{ed}");
                    }
                    if let Some(ref m) = w.matched {
                        out.push_str(",\"matched\":");
                        push_str_json(&mut out, m);
                    }
                    out.push('}');
                }
                out.push_str("]}");
            }

            out.push_str("},\"type\":\"Feature\"}");
        }
        out.push_str("],\"type\":\"FeatureCollection\"}");
        out
    }

    /// Photon's answer built as a JSON tree: the way `photon_json` was written before, kept as the tests' reference.
    pub fn photon_json_tree(&self, hits: &[Hit], lang: &str) -> String {
        let mut feats = Vec::with_capacity(hits.len());
        for h in hits {
            let s = &self.shards[h.shard as usize];
            let e = s.ent(h.ent);
            let mut pr = serde_json::Map::new();
            let mut put = |k: &str, v: Option<String>| {
                if let Some(v) = v.filter(|v| !v.is_empty()) {
                    pr.insert(k.into(), serde_json::Value::String(v));
                }
            };
            let name = match lang {
                "" => s.str(e.name),
                "en" if e.name_en != NONE => s.str(e.name_en),
                "en" => s.str(e.name),
                other => s.lang_name(h.ent, other).and_then(|id| s.str(id)).or_else(|| s.str(e.name)),
            };
            let class = s.class(e.class);
            if h.is_street_house() {
                let n = if h.num != NONE { s.num(&e, h.num).map(|n| n.0) } else { Some(h.interp.to_string()) };
                put("osm_key", Some("place".into()));
                put("osm_value", Some("house".into()));
                put("type", Some("house".into()));
                put("street", name);
                put("housenumber", n);
            } else {
                put("osm_key", s.str(class.key));
                put("osm_value", s.str(class.value));
                put("type", Some(ATYPE[ent_atype(&e)].to_string()));
                put("name", name);
                put("street", s.str(e.street));
                put("housenumber", s.str(e.hnr));
            }
            put("postcode", s.str(e.postcode));
            if e.adm != NONE {
                let a = s.adm(e.adm);
                put("city", s.str(s.adm_lang(e.adm, 0, lang).unwrap_or(a.city)));
                put("district", s.str(s.adm_lang(e.adm, 1, lang).unwrap_or(a.district)));
                put("locality", s.str(s.adm_lang(e.adm, 4, lang).unwrap_or(a.locality)));
                put("county", s.str(s.adm_lang(e.adm, 2, lang).unwrap_or(a.county)));
                put("state", s.str(s.adm_lang(e.adm, 3, lang).unwrap_or(a.state)));
                if let Some(cc) = s.str(a.cc) {
                    let names = s.meta.countries.get(&cc);
                    put("country", names.and_then(|n| n.get(lang).or(n.get("name"))).cloned());
                    put("countrycode", Some(cc.to_uppercase()));
                }
            }
            if h.interp != 0 {
                pr.insert("interpolated".into(), serde_json::Value::Bool(true));
            }
            let hit_osm = if h.num != NONE {
                s.num_osm_ent(&e, h.num)
            } else if h.interp != 0 {
                None
            } else if e.osm_id > 0 {
                Some((e.osm_type, e.osm_id))
            } else {
                None
            };
            if let Some((ot, oid)) = hit_osm {
                pr.insert("osm_type".into(), serde_json::Value::String((ot as char).to_string()));
                pr.insert("osm_id".into(), serde_json::Value::from(oid));
            }
            if let (Some(x), true) = (e.ext, !h.is_street_house()) {
                pr.insert("extent".into(), serde_json::json!(x.iter().map(|&v| v as f64 / UNIT).collect::<Vec<_>>()));
            }
            feats.push(serde_json::json!({
                "type": "Feature",
                "properties": pr,
                "geometry": { "type": "Point", "coordinates": [h.x as f64 / UNIT, h.y as f64 / UNIT] }
            }));
        }
        serde_json::json!({ "type": "FeatureCollection", "features": feats }).to_string()
    }
}

/// A number as serde_json writes it (shortest form that reads back the same).
fn push_f64(out: &mut String, v: f64) {
    // SAFETY: serde_json writes valid UTF-8
    serde_json::to_writer(unsafe { out.as_mut_vec() }, &v).expect("a number");
}

/// A string as serde_json writes it, quotes and escapes included.
fn push_str_json(out: &mut String, v: &str) {
    // SAFETY: as above
    serde_json::to_writer(unsafe { out.as_mut_vec() }, v).expect("a string");
}

/// Photon's filters: `osm_tag` (`key`, `key:value`, `:value`, each with `!` to leave out) and `layer`, and the
/// country of a structured search. An answer is kept when it has one of the tags asked for (if any), none of the
/// tags left out, one of the layers asked for (if any), and the country.
#[derive(Clone, Default, Debug)]
pub struct Filter {
    pub include: Vec<(Option<String>, Option<String>)>,
    pub exclude: Vec<(Option<String>, Option<String>)>,
    pub layers: Vec<String>,
    pub country: Option<String>,
}

impl Filter {
    /// From the values of Photon's parameters `osm_tag` and `layer`.
    pub fn parse(tags: &[&str], layers: &[&str]) -> Filter {
        let mut f = Filter::default();
        for t in tags {
            let (neg_key, t) = match t.strip_prefix('!') {
                Some(r) => (true, r),
                None => (false, *t),
            };
            let (k, v) = t.split_once(':').unwrap_or((t, ""));
            let (neg_val, v) = match v.strip_prefix('!') {
                Some(r) => (true, r),
                None => (false, v),
            };
            let some = |x: &str| (!x.is_empty()).then(|| x.to_string());
            let (k, v) = (some(k), some(v));
            if k.is_none() && v.is_none() {
                continue;
            }
            if neg_key {
                f.exclude.push((k, v));
            } else if neg_val {
                if k.is_some() {
                    f.include.push((k.clone(), None));
                }
                f.exclude.push((k, v));
            } else {
                f.include.push((k, v));
            }
        }
        f.layers = layers.iter().flat_map(|l| l.split(',')).map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
        f
    }
    pub fn is_empty(&self) -> bool {
        self.include.is_empty() && self.exclude.is_empty() && self.layers.is_empty() && self.country.is_none()
    }
    /// Whether `layer=address` (every house number within radius, excluding POIs/streets) is requested.
    pub fn has_address_layer(&self) -> bool {
        self.layers.iter().any(|l| l == "address")
    }
    /// Whether only `layer=address` is requested.
    pub fn addresses_only(&self) -> bool {
        !self.layers.is_empty() && self.layers.iter().all(|l| l == "address")
    }
    /// Whether house-number hits (`osm_key=place`, `osm_value=house`, `layer=house` or `layer=address`) can pass this filter.
    pub fn allows_house_number(&self) -> bool {
        let is = |p: &(Option<String>, Option<String>)| {
            p.0.as_ref().is_none_or(|x| x == "place") && p.1.as_ref().is_none_or(|x| x == "house")
        };
        (self.include.is_empty() || self.include.iter().any(is))
            && !self.exclude.iter().any(is)
            && (self.layers.is_empty() || self.layers.iter().any(|l| l == "house" || l == "address"))
    }
}

impl World {
    /// Whether an answer passes Photon's filters (zero heap allocations on the hot path).
    pub fn keeps(&self, f: &Filter, h: &Hit) -> bool {
        if f.is_empty() {
            return true;
        }
        let s = &self.shards[h.shard as usize];
        let e = s.ent(h.ent);
        if !f.layers.is_empty() {
            let ok = if h.is_street_house() {
                f.layers.iter().any(|l| l == "house" || l == "address")
            } else {
                let t = ATYPE[ent_atype(&e)];
                f.layers.iter().any(|l| l == t)
            };
            if !ok {
                return false;
            }
        }
        let strs = s.strs();
        if let Some(want_cc) = f.country.as_deref() {
            let mut ccbuf = String::new();
            let cc = if e.adm != NONE {
                let cid = s.adm(e.adm).cc;
                if cid != NONE { strs.get(cid, &mut ccbuf) } else { "" }
            } else {
                s.meta.cc.as_str()
            };
            if !want_cc.eq_ignore_ascii_case(cc) {
                return false;
            }
        }
        if !f.include.is_empty() || !f.exclude.is_empty() {
            let (mut kbuf, mut vbuf) = (String::new(), String::new());
            let (k, v) = if h.is_street_house() {
                ("place", "house")
            } else {
                let class = s.class(e.class);
                (
                    if class.key != NONE { strs.get(class.key, &mut kbuf) } else { "" },
                    if class.value != NONE { strs.get(class.value, &mut vbuf) } else { "" },
                )
            };
            let is = |p: &(Option<String>, Option<String>)| p.0.as_deref().is_none_or(|x| x == k) && p.1.as_deref().is_none_or(|x| x == v);
            if (!f.include.is_empty() && !f.include.iter().any(is)) || f.exclude.iter().any(is) {
                return false;
            }
        }
        true
    }
}

/// Recognises unambiguous country-specific postcode shapes so positionless queries route straight to the
/// right country shard (NL `1012 AB`, GB `SW1A 1AA`, CA `K1A 0B1`, IE `D02 X285`, PL `00-001`, PT `1000-001`,
/// BR `01310-100`), both standalone and (for unambiguous shapes) embedded inside full address queries.
fn postcode_country(q: &str) -> Option<&'static str> {
    fn is_ca_letter(b: u8) -> bool {
        b.is_ascii_alphabetic()
            && !matches!(b.to_ascii_lowercase(), b'd' | b'f' | b'i' | b'o' | b'q' | b'u')
    }
    fn is_eircode_char(b: u8) -> bool {
        b.is_ascii_digit()
            || matches!(
                b.to_ascii_lowercase(),
                b'a' | b'c' | b'd' | b'e' | b'f' | b'h' | b'k' | b'n' | b'p' | b'r' | b't' | b'v' | b'w' | b'x' | b'y'
            )
    }
    fn classify_compact(c: &[u8], allow_nl: bool) -> Option<&'static str> {
        let n = c.len();
        // NL: 4 digits + 2 letters (standalone only to avoid colliding with "3100 St Pölten")
        if allow_nl
            && n == 6
            && matches!(c[0], b'1'..=b'9')
            && c[1..4].iter().all(u8::is_ascii_digit)
            && c[4..6].iter().all(u8::is_ascii_alphabetic)
            && !matches!((c[4], c[5]), (b'S', b'A') | (b'S', b'D') | (b'S', b'S'))
        {
            return Some("nl");
        }
        // CA: A1A 1A1 (with valid Canada Post letters)
        if n == 6
            && is_ca_letter(c[0])
            && !matches!(c[0], b'W' | b'Z')
            && c[1].is_ascii_digit()
            && is_ca_letter(c[2])
            && c[3].is_ascii_digit()
            && is_ca_letter(c[4])
            && c[5].is_ascii_digit()
        {
            return Some("ca");
        }
        // IE Eircode: (A99 | D6W) + 4 Eircode chars (with at least 1 digit in the unique ID)
        if n == 7
            && c[0].is_ascii_alphabetic()
            && c[1].is_ascii_digit()
            && (c[2].is_ascii_digit() || (c[0] == b'D' && c[1] == b'6' && c[2] == b'W'))
            && c[3..7].iter().all(|&b| is_eircode_char(b))
            && c[3..7].iter().any(u8::is_ascii_digit)
        {
            return Some("ie");
        }
        // GB: outcode (A9, A99, AA9, AA99, A9A, AA9A) + incode (9AA)
        if (5..=7).contains(&n)
            && c[n - 3].is_ascii_digit()
            && c[n - 2].is_ascii_alphabetic()
            && c[n - 1].is_ascii_alphabetic()
            && c[0].is_ascii_alphabetic()
        {
            let out = &c[..n - 3];
            let ok = match out.len() {
                2 => out[0].is_ascii_alphabetic() && out[1].is_ascii_digit(),
                3 => {
                    out[0].is_ascii_alphabetic()
                        && ((out[1].is_ascii_alphabetic() && out[2].is_ascii_digit())
                            || (out[1].is_ascii_digit() && out[2].is_ascii_alphanumeric()))
                }
                4 => out[0].is_ascii_alphabetic() && out[1].is_ascii_alphabetic() && out[2].is_ascii_digit() && out[3].is_ascii_alphanumeric(),
                _ => false,
            };
            if ok {
                return Some("gb");
            }
        }
        None
    }
    let s = q.trim();
    if s.is_empty() {
        return None;
    }
    // 1. Standalone whole-query check (also matches NL `1012 AB` and PL `00-001`)
    if s.len() <= 16 && s.is_ascii() {
        let b = s.as_bytes();
        if b.len() == 6 && b[2] == b'-' && b[..2].iter().all(u8::is_ascii_digit) && b[3..].iter().all(u8::is_ascii_digit) {
            return Some("pl");
        }
        if b.len() == 8 && b[4] == b'-' && b[..4].iter().all(u8::is_ascii_digit) && b[5..].iter().all(u8::is_ascii_digit) {
            return Some("pt");
        }
        if b.len() == 9 && b[5] == b'-' && b[..5].iter().all(u8::is_ascii_digit) && b[6..].iter().all(u8::is_ascii_digit) {
            return Some("br");
        }
        let mut compact = [0u8; 8];
        let mut n = 0usize;
        let mut spaces = 0usize;
        let mut ok = true;
        for &c in b {
            if c == b' ' {
                spaces += 1;
                if spaces > 1 {
                    ok = false;
                    break;
                }
            } else if c.is_ascii_alphanumeric() {
                if n >= compact.len() {
                    ok = false;
                    break;
                }
                compact[n] = c.to_ascii_uppercase();
                n += 1;
            } else {
                ok = false;
                break;
            }
        }
        if ok {
            if let Some(cc) = classify_compact(&compact[..n], true) {
                return Some(cc);
            }
        }
    }
    // 2. Embedded unambiguous postcodes inside multi-token address queries (BR, PT, CA, IE, GB)
    let mut prev: Option<&str> = None;
    for raw in s.split_whitespace() {
        let t = raw.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-');
        let tb = t.as_bytes();
        if t.is_ascii() {
            if tb.len() == 9 && tb[5] == b'-' && tb[..5].iter().all(u8::is_ascii_digit) && tb[6..].iter().all(u8::is_ascii_digit) {
                return Some("br");
            }
            if tb.len() == 8 && tb[4] == b'-' && tb[..4].iter().all(u8::is_ascii_digit) && tb[5..].iter().all(u8::is_ascii_digit) {
                return Some("pt");
            }
            if (5..=7).contains(&tb.len()) && tb.iter().all(u8::is_ascii_alphanumeric) {
                let mut buf = [0u8; 7];
                for (i, &ch) in tb.iter().enumerate() {
                    buf[i] = ch.to_ascii_uppercase();
                }
                if let Some(cc) = classify_compact(&buf[..tb.len()], false) {
                    return Some(cc);
                }
            }
            if let Some(p) = prev {
                let pb = p.as_bytes();
                let tot = pb.len() + tb.len();
                if (2..=4).contains(&pb.len())
                    && (3..=4).contains(&tb.len())
                    && (5..=7).contains(&tot)
                    && pb.iter().all(u8::is_ascii_alphanumeric)
                    && tb.iter().all(u8::is_ascii_alphanumeric)
                {
                    let mut buf = [0u8; 7];
                    for (i, &ch) in pb.iter().enumerate() {
                        buf[i] = ch.to_ascii_uppercase();
                    }
                    for (i, &ch) in tb.iter().enumerate() {
                        buf[pb.len() + i] = ch.to_ascii_uppercase();
                    }
                    if let Some(cc) = classify_compact(&buf[..tot], false) {
                        return Some(cc);
                    }
                }
            }
        }
        prev = if t.is_ascii() && (2..=4).contains(&tb.len()) && tb.iter().all(u8::is_ascii_alphanumeric) {
            Some(t)
        } else {
            None
        };
    }
    None
}

/// Photon `type` / layer index in `ATYPE` for an entry (`e.rank`'s low 4 bits store `atype`, while
/// streets are always `"street"`). Older shards store `0` (`"house"`) on POI entries.
#[inline]
pub(crate) fn ent_atype(e: &crate::format::Ent<'_>) -> usize {
    if e.kind == 1 {
        1
    } else {
        (e.rank & 15).min(8) as usize
    }
}
