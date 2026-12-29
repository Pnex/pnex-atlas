//! `trie.c`: the double-array trie of libpostal, read in place. Each key ends with a NUL byte. A key whose
//! rest is unique stores that rest (the tail) in one array of NUL-terminated strings.

use super::bin::{Array, Cursor};

const SIGNATURE: u32 = 0xABAB_ABAB;
const ROOT: u32 = 2;

pub struct Trie {
    alpha_map: [u8; 256],
    nodes: Array<(u32, u32)>,
    data: Array<(u32, u32)>,
    tail: Array<u8>,
}

/// `trie_prefix_result_t`: the node after a prefix, and the position in its tail. `node == 0`: no match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prefix {
    pub node: u32,
    pub tail_pos: usize,
}

pub const NO_PREFIX: Prefix = Prefix { node: 0, tail_pos: 0 };

#[derive(Clone, Copy)]
pub(crate) struct Node {
    pub base: i32,
    pub check: i32,
}

impl Trie {
    pub fn read(c: &mut Cursor) -> std::io::Result<Self> {
        c.signature(SIGNATURE, "trie signature")?;
        let n = c.u32()? as usize;
        if n > 256 {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "libpostal model: trie alphabet"));
        }
        // As `calloc`: a byte out of the alphabet maps to 0, the index of the first letter.
        let mut alpha_map = [0u8; 256];
        for (i, &b) in c.bytes(n)?.iter().enumerate() {
            alpha_map[b as usize] = i as u8;
        }
        let _num_keys = c.u32()?;
        let n = c.u32()? as usize;
        let nodes = c.array(n)?;
        let n = c.u32()? as usize;
        let data = c.array(n)?;
        let n = c.u32()? as usize;
        let tail = c.array(n)?;
        Ok(Trie { alpha_map, nodes, data, tail })
    }

    /// `trie_get_node`: the null node out of the array and below the root.
    #[inline]
    pub(crate) fn node(&self, i: u32) -> Node {
        if (i as usize) >= self.nodes.len() || i < ROOT {
            return Node { base: 0, check: 0 };
        }
        let (base, check) = self.nodes.get(i as usize);
        Node { base: base as i32, check: check as i32 }
    }

    #[inline]
    pub(crate) fn transition(&self, node: Node, c: u8) -> u32 {
        (node.base as u32).wrapping_add(self.alpha_map[c as usize] as u32 + 1)
    }

    /// `trie_get_data_node`: (tail, data) of a node with a negative base.
    pub(crate) fn data_node(&self, node: Node) -> (u32, u32) {
        let i = node.base.unsigned_abs() as usize;
        if node.base >= 0 || i >= self.data.len() {
            return (0, 0);
        }
        self.data.get(i)
    }

    /// `trie_compare_tail` with `strncmp`: the first `len` bytes of `query` (a NUL ends it) are at `at`.
    fn tail_is(&self, query: &[u8], len: usize, at: usize) -> bool {
        let tail = self.tail.bytes();
        if at >= tail.len() {
            return false;
        }
        for k in 0..len {
            let t = tail.get(at + k).copied().unwrap_or(0);
            let q = query.get(k).copied().unwrap_or(0);
            if t != q {
                return false;
            }
            if t == 0 {
                return true;
            }
        }
        true
    }

    /// `trie_get_from_index`: the node of the whole key (its NUL byte included), or 0.
    pub fn get_from(&self, key: &[u8], start: u32) -> u32 {
        let mut node_id = start;
        let mut node = self.node(start);
        if node.base == 0 {
            return 0;
        }
        let mut next = 0;
        for i in 0..=key.len() {
            let c = key.get(i).copied().unwrap_or(0);
            next = self.transition(node, c);
            node = self.node(next);
            if node.check != node_id as i32 {
                return 0;
            }
            if node.base < 0 {
                let (tail, _) = self.data_node(node);
                let rest = if c != 0 { &key[i + 1..] } else { &[][..] };
                return if tail != 0 && self.tail_is(rest, rest.len() + 1, tail as usize) { next } else { 0 };
            }
            node_id = next;
        }
        next
    }

    pub fn get(&self, key: &[u8]) -> u32 {
        self.get_from(key, ROOT)
    }

    /// `trie_get_data_at_index`.
    pub fn data_at(&self, node_id: u32) -> Option<u32> {
        if node_id == 0 {
            return None;
        }
        let (tail, data) = self.data_node(self.node(node_id));
        (tail != 0).then_some(data)
    }

    /// `trie_get_data`.
    pub fn data(&self, key: &[u8]) -> Option<u32> {
        self.data_at(self.get(key))
    }

    /// `trie_get_prefix_from_index`: follow `key` from `start` (or from `tail_pos` in its tail).
    pub fn prefix_from(&self, key: &[u8], start: u32, tail_pos: usize) -> Prefix {
        let mut node_id = start;
        let mut node = self.node(start);
        if node.base == 0 {
            return NO_PREFIX;
        }
        let no_tail = node.base >= 0;
        let mut next = start;
        let mut i = 0;
        if no_tail {
            while i < key.len() {
                next = self.transition(node, key[i]);
                node = self.node(next);
                if node.check != node_id as i32 {
                    return NO_PREFIX;
                }
                if node.base < 0 {
                    break;
                }
                node_id = next;
                i += 1;
            }
        }
        if node.base < 0 {
            let (tail, _) = self.data_node(node);
            let skip = (i < key.len() && no_tail) as usize;
            let query = &key[i + skip..];
            if tail != 0 && self.tail_is(query, query.len(), tail as usize + tail_pos) {
                Prefix { node: next, tail_pos: tail_pos + query.len() }
            } else {
                NO_PREFIX
            }
        } else {
            Prefix { node: next, tail_pos: 0 }
        }
    }

    pub fn prefix(&self, key: &[u8]) -> Prefix {
        self.prefix_from(key, ROOT, 0)
    }

    pub fn root(&self) -> u32 {
        ROOT
    }

    /// `trie_get_transition`: the node after `c`, with no check of the lower bound.
    pub(crate) fn transition_node(&self, node: Node, c: u8) -> Node {
        let i = self.transition(node, c) as usize;
        if i >= self.nodes.len() {
            return Node { base: 0, check: 0 };
        }
        let (base, check) = self.nodes.get(i);
        Node { base: base as i32, check: check as i32 }
    }

    /// The tail array: NUL-terminated strings.
    pub(crate) fn tail(&self) -> &[u8] {
        self.tail.bytes()
    }
}

impl super::bin::Item for u8 {
    const SIZE: usize = 1;
    fn read(b: &[u8]) -> Self {
        b[0]
    }
}
