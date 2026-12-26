//! The binary files of the libpostal model: big-endian numbers, read in place from a memory map.

use memmap2::Mmap;
use std::sync::Arc;

/// A memory map of one model file, shared by its arrays.
pub type Map = Arc<Mmap>;

pub fn open(path: &std::path::Path) -> std::io::Result<Map> {
    let f = std::fs::File::open(path)?;
    // SAFETY: the model files are read-only data; the process does not change them.
    let map = unsafe { Mmap::map(&f)? };
    // The parser reads small parts at random positions: without this, some disks read 8 MB each time. An error has no effect.
    #[cfg(unix)]
    let _ = map.advise(memmap2::Advice::Random);
    Ok(Arc::new(map))
}

fn err(what: &str) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        format!("libpostal model: {what}"),
    )
}

/// A read position in a file.
pub struct Cursor {
    pub map: Map,
    pub pos: usize,
}

impl Cursor {
    pub fn new(map: Map) -> Self {
        Cursor { map, pos: 0 }
    }
    pub fn bytes(&mut self, n: usize) -> std::io::Result<&[u8]> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|&e| e <= self.map.len())
            .ok_or_else(|| err("end of file"))?;
        let s = &self.map[self.pos..end];
        self.pos = end;
        Ok(s)
    }
    pub fn u8(&mut self) -> std::io::Result<u8> {
        Ok(self.bytes(1)?[0])
    }
    pub fn u32(&mut self) -> std::io::Result<u32> {
        Ok(u32::from_be_bytes(self.bytes(4)?.try_into().unwrap()))
    }
    pub fn u64(&mut self) -> std::io::Result<u64> {
        Ok(u64::from_be_bytes(self.bytes(8)?.try_into().unwrap()))
    }
    pub fn signature(&mut self, want: u32, what: &str) -> std::io::Result<()> {
        if self.u32()? == want {
            Ok(())
        } else {
            Err(err(what))
        }
    }
    /// `n` items of `size` bytes, kept in the map.
    pub fn array<T: Item>(&mut self, n: usize) -> std::io::Result<Array<T>> {
        let off = self.pos;
        self.bytes(n.checked_mul(T::SIZE).ok_or_else(|| err("array size"))?)?;
        Ok(Array {
            map: self.map.clone(),
            off,
            len: n,
            _t: std::marker::PhantomData,
        })
    }
}

pub trait Item {
    const SIZE: usize;
    fn read(b: &[u8]) -> Self;
}
impl Item for u32 {
    const SIZE: usize = 4;
    fn read(b: &[u8]) -> Self {
        u32::from_be_bytes(b[..4].try_into().unwrap())
    }
}
impl Item for f64 {
    const SIZE: usize = 8;
    fn read(b: &[u8]) -> Self {
        f64::from_bits(u64::from_be_bytes(b[..8].try_into().unwrap()))
    }
}
/// A pair of `u32` (trie nodes: base and check, data nodes: tail and data).
impl Item for (u32, u32) {
    const SIZE: usize = 8;
    fn read(b: &[u8]) -> Self {
        (u32::read(b), u32::read(&b[4..]))
    }
}

/// An array of big-endian items in a memory map.
#[allow(clippy::len_without_is_empty)]
pub struct Array<T> {
    map: Map,
    off: usize,
    len: usize,
    _t: std::marker::PhantomData<T>,
}

impl<T: Item> Array<T> {
    pub fn len(&self) -> usize {
        self.len
    }
    #[inline]
    pub fn get(&self, i: usize) -> T {
        let o = self.off + i * T::SIZE;
        T::read(&self.map[o..o + T::SIZE])
    }
    pub fn bytes(&self) -> &[u8] {
        &self.map[self.off..self.off + self.len * T::SIZE]
    }
}

/// `sparse_matrix_t`: rows in compressed sparse row form.
pub struct Sparse {
    pub rows: u32,
    pub cols: u32,
    pub indptr: Array<u32>,
    pub indices: Array<u32>,
    pub data: Array<f64>,
}

impl Sparse {
    pub fn read(c: &mut Cursor) -> std::io::Result<Self> {
        let (rows, cols) = (c.u32()?, c.u32()?);
        let n = c.u64()? as usize;
        let indptr = c.array(n)?;
        let n = c.u64()? as usize;
        let indices = c.array(n)?;
        let n = c.u64()? as usize;
        let data = c.array(n)?;
        Ok(Sparse {
            rows,
            cols,
            indptr,
            indices,
            data,
        })
    }
    /// The (column, value) pairs of row `r`.
    pub fn row(&self, r: u32) -> impl Iterator<Item = (u32, f64)> + '_ {
        let (a, b) = (
            self.indptr.get(r as usize) as usize,
            self.indptr.get(r as usize + 1) as usize,
        );
        (a..b).map(|i| (self.indices.get(i), self.data.get(i)))
    }
}

/// `double_matrix_t`, copied to memory (it is small).
pub fn dense(c: &mut Cursor) -> std::io::Result<(usize, usize, Vec<f64>)> {
    let (m, n) = (c.u64()? as usize, c.u64()? as usize);
    let a: Array<f64> = c.array(m.checked_mul(n).ok_or_else(|| err("matrix size"))?)?;
    Ok((m, n, (0..a.len()).map(|i| a.get(i)).collect()))
}

/// `graph_t`: adjacency lists in compressed sparse row form.
pub struct Graph {
    m: u32,
    n: u32,
    pub indptr: Array<u32>,
    pub indices: Array<u32>,
}

impl Graph {
    pub fn read(c: &mut Cursor) -> std::io::Result<Self> {
        let (m, n, _fixed_rows) = (c.u32()?, c.u32()?, c.u8()?);
        let len = c.u64()? as usize;
        let indptr = c.array(len)?;
        let len = c.u64()? as usize;
        let indices = c.array(len)?;
        Ok(Graph {
            m,
            n,
            indptr,
            indices,
        })
    }
    /// `graph_has_edge`: `j` is in the sorted list of `i`.
    pub fn has_edge(&self, i: u32, j: u32) -> bool {
        if i > self.m || j > self.n || i as usize + 1 >= self.indptr.len() {
            return false;
        }
        let (mut lo, mut hi) = (
            self.indptr.get(i as usize) as usize,
            self.indptr.get(i as usize + 1) as usize,
        );
        while lo < hi {
            let mid = (lo + hi) / 2;
            match self.indices.get(mid).cmp(&j) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return true,
            }
        }
        false
    }
}
