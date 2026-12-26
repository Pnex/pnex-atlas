//! The expansion memo: what a typed word means in a shard's dictionary, remembered (P2 of the plan).
//!
//! `search::expand(shard, word, prefix, typos, strict)` is a pure function of the shard and its arguments, so a
//! remembered result is the same as a fresh one: answers do not change. While someone types, every word but the
//! last is the same as one keystroke before, and its typo scan is the most expensive part of a search; the memo
//! makes it a lookup. It belongs to the `World`, so new data starts with an empty memo.
//!
//! 64 parts, each a map under its own lock with second-chance (clock) eviction, a budget in bytes shared out
//! evenly. A budget of 0 turns it off.
use crate::search::Expansion;
use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::{Arc, Mutex};

const PARTS: usize = 64;

/// The key: shard, word, and whether it is a beginning (`prefix`) and from a query of several words (`strict`).
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Key {
    pub shard: u16,
    pub flags: u8,
    pub word: Box<str>,
}

/// A fast hash for short keys (the multiply-rotate of Firefox's hasher).
#[derive(Default)]
pub struct Fx(u64);
impl Hasher for Fx {
    fn write(&mut self, bytes: &[u8]) {
        for c in bytes.chunks(8) {
            let mut v = [0u8; 8];
            v[..c.len()].copy_from_slice(c);
            self.0 = (self.0.rotate_left(5) ^ u64::from_le_bytes(v)).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
        }
    }
    fn write_u8(&mut self, i: u8) {
        self.0 = (self.0.rotate_left(5) ^ i as u64).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
    fn write_u16(&mut self, i: u16) {
        self.0 = (self.0.rotate_left(5) ^ i as u64).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
    fn write_usize(&mut self, i: usize) {
        self.0 = (self.0.rotate_left(5) ^ i as u64).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
    fn finish(&self) -> u64 {
        self.0
    }
}
type FxMap<K, V> = HashMap<K, V, BuildHasherDefault<Fx>>;

struct Entry {
    x: Arc<Expansion>,
    used: bool,
    bytes: usize,
}

#[derive(Default)]
struct Part {
    map: FxMap<Key, Entry>,
    /// the clock: keys in the order they came, each given a second chance when it was used since
    order: VecDeque<Key>,
    bytes: usize,
}

pub struct Memo {
    parts: Vec<Mutex<Part>>,
    part_budget: usize,
}

impl Memo {
    pub fn new(budget_bytes: usize) -> Memo {
        Memo { parts: (0..PARTS).map(|_| Mutex::new(Part::default())).collect(), part_budget: budget_bytes / PARTS }
    }
    pub fn enabled(&self) -> bool {
        self.part_budget > 0
    }
    fn part(&self, k: &Key) -> &Mutex<Part> {
        let mut h = Fx::default();
        std::hash::Hash::hash(k, &mut h);
        &self.parts[(h.finish() >> 58) as usize % PARTS]
    }
    pub fn get(&self, k: &Key) -> Option<Arc<Expansion>> {
        let mut p = self.part(k).lock().unwrap_or_else(|e| e.into_inner());
        let e = p.map.get_mut(k)?;
        e.used = true;
        Some(e.x.clone())
    }
    pub fn put(&self, k: Key, x: Arc<Expansion>) {
        let bytes = 96 + k.word.len() + x.ids.len() * 8 + x.places.len() * 4;
        if bytes > self.part_budget {
            return;
        }
        let mut p = self.part(&k).lock().unwrap_or_else(|e| e.into_inner());
        if p.map.contains_key(&k) {
            return;
        }
        while p.bytes + bytes > self.part_budget {
            let Some(old) = p.order.pop_front() else { break };
            let second = match p.map.get_mut(&old) {
                Some(e) if e.used => {
                    e.used = false;
                    true
                }
                Some(_) => false,
                None => continue,
            };
            if second {
                p.order.push_back(old);
            } else if let Some(e) = p.map.remove(&old) {
                p.bytes -= e.bytes;
            }
        }
        p.bytes += bytes;
        p.order.push_back(k.clone());
        p.map.insert(k, Entry { x, used: false, bytes });
    }
    /// Bytes held and entries, over all parts.
    pub fn usage(&self) -> (usize, usize) {
        self.parts.iter().fold((0, 0), |a, p| {
            let p = p.lock().unwrap();
            (a.0 + p.bytes, a.1 + p.map.len())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(w: &str) -> Key {
        Key { shard: 0, flags: 0, word: w.into() }
    }

    #[test]
    fn keeps_within_budget_and_gives_back_what_was_put() {
        let m = Memo::new(PARTS * 400);
        for i in 0..200 {
            let x = Expansion { ids: vec![(i, 1.0)], ..Default::default() };
            m.put(key(&format!("w{i}")), Arc::new(x));
        }
        let (bytes, n) = m.usage();
        assert!(bytes <= PARTS * 400 && n > 0 && n < 200);
        let x = Expansion { ids: vec![(7, 0.5)], ..Default::default() };
        m.put(key("seven"), Arc::new(x));
        assert_eq!(m.get(&key("seven")).unwrap().ids, vec![(7, 0.5)]);
        assert!(m.get(&key("missing")).is_none());
        assert!(!Memo::new(0).enabled());
    }
}

/// Answers remembered whole (P9): the body and the shards asked, by the request's parameters as read. A request
/// whose answer is being computed waits for it rather than computing it again (single flight). It belongs to the
/// `World`, so new data starts empty. Exact: the same parameters on the same data give the same answer.
pub struct Answers {
    parts: Vec<Mutex<AnswerPart>>,
    part_budget: usize,
}

pub type Answer = Arc<(String, String)>;

enum Slot {
    Ready(Answer, bool),
    Flight(Arc<(Mutex<Option<Answer>>, std::sync::Condvar)>),
}

#[derive(Default)]
struct AnswerPart {
    map: FxMap<String, Slot>,
    order: VecDeque<String>,
    bytes: usize,
}

/// What `Answers::get` found: the answer, or the duty to compute it and `fill` it in.
pub enum Lookup {
    Hit(Answer),
    Miss(Option<Arc<(Mutex<Option<Answer>>, std::sync::Condvar)>>),
}

impl Answers {
    pub fn new(budget_bytes: usize) -> Answers {
        Answers { parts: (0..PARTS).map(|_| Mutex::new(AnswerPart::default())).collect(), part_budget: budget_bytes / PARTS }
    }
    pub fn enabled(&self) -> bool {
        self.part_budget > 0
    }
    fn part(&self, k: &str) -> &Mutex<AnswerPart> {
        let mut h = Fx::default();
        h.write(k.as_bytes());
        &self.parts[(h.finish() >> 58) as usize % PARTS]
    }
    /// The answer for a key; or, when nobody computes it yet, a ticket to compute it (`Miss(Some)`), or nothing
    /// when the cache is off (`Miss(None)`). A request whose answer another computes waits for it.
    pub fn get(&self, k: &str) -> Lookup {
        if !self.enabled() {
            return Lookup::Miss(None);
        }
        let flight = {
            let mut p = self.part(k).lock().unwrap_or_else(|e| e.into_inner());
            match p.map.get_mut(k) {
                Some(Slot::Ready(a, used)) => {
                    *used = true;
                    return Lookup::Hit(a.clone());
                }
                Some(Slot::Flight(f)) => f.clone(),
                None => {
                    let f = Arc::new((Mutex::new(None), std::sync::Condvar::new()));
                    p.map.insert(k.to_string(), Slot::Flight(f.clone()));
                    return Lookup::Miss(Some(f));
                }
            }
        };
        let mut got = flight.0.lock().unwrap_or_else(|e| e.into_inner());
        while got.is_none() {
            got = flight.1.wait(got).unwrap_or_else(|e| e.into_inner());
        }
        Lookup::Hit(got.clone().unwrap())
    }
    /// The answer computed for a ticket (or None when it failed: the waiting compute their own).
    pub fn fill(&self, k: &str, ticket: &Arc<(Mutex<Option<Answer>>, std::sync::Condvar)>, a: Option<Answer>) {
        let mut p = self.part(k).lock().unwrap_or_else(|e| e.into_inner());
        p.map.remove(k);
        if let Some(a) = &a {
            let bytes = 64 + k.len() + a.0.len() + a.1.len();
            if bytes <= self.part_budget {
                while p.bytes + bytes > self.part_budget {
                    let Some(old) = p.order.pop_front() else { break };
                    let second = match p.map.get_mut(&old) {
                        Some(Slot::Ready(_, used)) if *used => {
                            *used = false;
                            true
                        }
                        Some(Slot::Ready(..)) => false,
                        _ => continue,
                    };
                    if second {
                        p.order.push_back(old);
                    } else if let Some(Slot::Ready(x, _)) = p.map.remove(&old) {
                        p.bytes -= 64 + old.len() + x.0.len() + x.1.len();
                    }
                }
                p.bytes += bytes;
                p.order.push_back(k.to_string());
                p.map.insert(k.to_string(), Slot::Ready(a.clone(), false));
            }
        }
        drop(p);
        let (m, cv) = &**ticket;
        // (a failure is passed on as an empty answer the waiting do not use: they compute their own)
        *m.lock().unwrap_or_else(|e| e.into_inner()) = Some(a.unwrap_or_else(|| Arc::new((String::new(), "\u{0}".into()))));
        cv.notify_all();
    }
}

#[cfg(test)]
mod answer_tests {
    use super::*;

    #[test]
    fn computes_once_and_keeps_within_budget() {
        let c = Answers::new(PARTS * 1000);
        let Lookup::Miss(Some(t)) = c.get("a") else { panic!() };
        c.fill("a", &t, Some(Arc::new(("body".into(), "at".into()))));
        let Lookup::Hit(x) = c.get("a") else { panic!() };
        assert_eq!(x.0, "body");
        for i in 0..500 {
            let k = format!("k{i}");
            if let Lookup::Miss(Some(t)) = c.get(&k) {
                c.fill(&k, &t, Some(Arc::new(("x".repeat(100), String::new()))));
            }
        }
        assert!(c.parts.iter().all(|p| p.lock().unwrap().bytes <= 1000));
        assert!(matches!(Answers::new(0).get("a"), Lookup::Miss(None)));
    }
}
