//! Where the time of a request goes: nanoseconds and calls per stage, summed per thread while a request runs and
//! handed to the server's counters when it is answered (`/metrics`, `tachyon_stage_seconds_total`).
//!
//! The stages nest: `search` holds `shard` (one shard's search, every shard asked) and `merge`; `shard` holds
//! `expand`, `gather` and `score` of every pass; `expand` holds the scans `typo`, `typo_prefix` and `sounds`.
//! What is left of `search` outside `shard` and `merge` is the routing. Reading the clock costs about 20 ns; a
//! keystroke reads it a few hundred times.
use std::cell::Cell;
use std::time::Instant;

#[derive(Clone, Copy)]
pub enum Stage {
    /// a word expanded to the dictionary words it may mean (`search::expand`)
    Expand,
    /// of it: the typo scan over the words with the same first letter
    Typo,
    /// of it: the scan for a typo in a word still being typed
    TypoPrefix,
    /// of it: words that sound the same
    Sounds,
    /// candidates gathered from posting lists, places and the grid
    Gather,
    /// candidates checked and scored
    Score,
    /// one shard's search, all its passes
    Shard,
    /// answers of several shards merged
    Merge,
    /// the whole search of a request: routing, shards, merge
    Search,
    /// the answer written as Photon's JSON
    Json,
    /// the request's parameters read
    Parse,
    /// the answer written to the connection
    Write,
    /// time a request waited for a search worker
    Queue,
    /// the memo asked for a word that is not the last one: calls are lookups, "seconds" count the hits (1 ns each)
    MemoWord,
    /// the same for the last word, still being typed
    MemoLast,
}

pub const N: usize = 15;
pub const NAMES: [&str; N] = [
    "expand",
    "typo",
    "typo_prefix",
    "sounds",
    "gather",
    "score",
    "shard",
    "merge",
    "search",
    "json",
    "parse",
    "write",
    "queue",
    "memo_word",
    "memo_last",
];

thread_local! {
    static NANOS: [Cell<u64>; N] = const { [const { Cell::new(0) }; N] };
    static CALLS: [Cell<u64>; N] = const { [const { Cell::new(0) }; N] };
}

/// Adds the time since `since` to a stage.
#[inline]
pub fn add(s: Stage, since: Instant) {
    add_nanos(s, since.elapsed().as_nanos() as u64);
}

#[inline]
pub fn add_nanos(s: Stage, ns: u64) {
    let i = s as usize;
    NANOS.with(|n| n[i].set(n[i].get() + ns));
    CALLS.with(|c| c[i].set(c[i].get() + 1));
}

/// This thread's sums since the last call, then zero.
pub fn take() -> ([u64; N], [u64; N]) {
    let mut ns = [0u64; N];
    let mut calls = [0u64; N];
    NANOS.with(|n| {
        for (i, c) in n.iter().enumerate() {
            ns[i] = c.replace(0);
        }
    });
    CALLS.with(|n| {
        for (i, c) in n.iter().enumerate() {
            calls[i] = c.replace(0);
        }
    });
    (ns, calls)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_and_empties() {
        let _ = take();
        add_nanos(Stage::Expand, 5);
        add_nanos(Stage::Expand, 7);
        add_nanos(Stage::Json, 1);
        let (ns, calls) = take();
        assert_eq!(ns[Stage::Expand as usize], 12);
        assert_eq!(calls[Stage::Expand as usize], 2);
        assert_eq!(ns[Stage::Json as usize], 1);
        let (ns, _) = take();
        assert!(ns.iter().all(|&v| v == 0));
    }
}
