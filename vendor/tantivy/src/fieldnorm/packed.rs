//! The fieldnorm ids of one field in blocks of 512 documents (pnex-atlas, see `PATCH.md`).
//!
//! A block has one byte with its number of bits per document (0, 1, 2, 4 or 8), the list of its `1 << bits` different
//! ids (not with 8 bits), then the position of the id of each document in this list. After the blocks: the start of each
//! block (`u32`), the number of documents (`u32`), and `MAGIC`.
//! The format of tantivy has one byte per document, and no `MAGIC`: its reader stays for the older files.

use crate::directory::OwnedBytes;
use crate::DocId;

const BLOCK: usize = 512;
const MAGIC: [u8; 8] = *b"\xffnorms\xff\x01";

pub(crate) fn pack(ids: &[u8]) -> Vec<u8> {
    let (mut out, mut starts) = (Vec::new(), Vec::new());
    for block in ids.chunks(BLOCK) {
        starts.push(out.len() as u32);
        let mut values = block.to_vec();
        values.sort_unstable();
        values.dedup();
        let bits = match values.len() {
            1 => 0,
            2 => 1,
            3..=4 => 2,
            5..=16 => 4,
            _ => 8,
        };
        out.push(bits);
        match bits {
            0 => out.push(values[0]),
            8 => out.extend_from_slice(block),
            _ => {
                values.resize(1 << bits, 0);
                out.extend_from_slice(&values);
                for docs in block.chunks(8 / bits as usize) {
                    let byte = docs.iter().enumerate().fold(0u8, |byte, (i, id)| {
                        let position = values.iter().position(|v| v == id).unwrap_or(0) as u8;
                        byte | position << (i * bits as usize)
                    });
                    out.push(byte);
                }
            }
        }
    }
    starts.iter().for_each(|s| out.extend_from_slice(&s.to_le_bytes()));
    out.extend_from_slice(&(ids.len() as u32).to_le_bytes());
    out.extend_from_slice(&MAGIC);
    out
}

#[derive(Clone)]
pub(crate) struct Packed {
    data: OwnedBytes,
    /// The position of the starts of the blocks.
    starts: usize,
    pub num_docs: u32,
}

fn u32_at(data: &[u8], at: usize) -> usize {
    u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]) as usize
}

impl Packed {
    /// `None`: the file has the format of tantivy.
    pub fn open(data: &OwnedBytes) -> Option<Packed> {
        let end = data.strip_suffix(&MAGIC)?.len().checked_sub(4)?;
        let num_docs = u32_at(data, end);
        let starts = end.checked_sub(num_docs.div_ceil(BLOCK) * 4)?;
        Some(Packed { data: data.clone(), starts, num_docs: num_docs as u32 })
    }

    #[inline]
    pub fn id(&self, doc: DocId) -> u8 {
        let data = self.data.as_slice();
        let (block, i) = (doc as usize / BLOCK, doc as usize % BLOCK);
        let at = self.starts + block * 4;
        touch::touch(data, at..at + 4);
        let start = u32_at(data, at);
        touch::touch(data, start..start + 1 + BLOCK);
        let bits = data[start] as usize;
        let values = start + 1;
        match bits {
            0 => data[values],
            8 => data[values + i],
            _ => {
                let byte = data[values + (1 << bits) + i * bits / 8];
                data[values + (byte as usize >> (i * bits % 8) & ((1 << bits) - 1))]
            }
        }
    }
}
