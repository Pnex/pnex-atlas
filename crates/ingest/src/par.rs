//! Parallel helpers. The results keep the input order, so a Build gives the same files each time.

use std::ops::RangeInclusive;
use std::path::Path;

use osmpbf::{BlobDecode, BlobReader, BlobType, ByteOffset, Element, PrimitiveBlock};
use rayon::prelude::*;

/// Number of PBF blocks that are in memory at the same time.
const BLOCKS: usize = 256;

/// The parts of a sorted PBF, in file order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    Nodes,
    Ways,
    Relations,
}

fn part(e: &Element) -> Part {
    match e {
        Element::Node(_) | Element::DenseNode(_) => Part::Nodes,
        Element::Way(_) => Part::Ways,
        Element::Relation(_) => Part::Relations,
    }
}

/// The first block that can have an element of `parts`, and the number of blocks to read from there. `None` if the file
/// does not say that it is sorted. The nodes are most of the file, so a pass on the rest is much shorter.
fn find(path: &Path, parts: &RangeInclusive<Part>) -> Result<Option<(ByteOffset, usize)>, osmpbf::Error> {
    let mut blobs = BlobReader::seekable_from_path(path)?;
    let Some(header) = blobs.next().transpose()? else { return Ok(None) };
    let BlobDecode::OsmHeader(header) = header.decode()? else { return Ok(None) };
    if !header.optional_features().iter().any(|f| f == "Sort.Type_then_ID") {
        return Ok(None);
    }
    let mut blocks = Vec::new();
    while let Some(blob) = blobs.next_header_skip_blob() {
        match blob? {
            (h, Some(at)) if h.blob_type() == BlobType::OsmData => blocks.push(at),
            _ => return Ok(None),
        }
    }
    let mut first = |i: usize| -> Result<Option<Part>, osmpbf::Error> {
        Ok(blobs.blob_from_offset(blocks[i])?.to_primitiveblock()?.elements().next().map(|e| part(&e)))
    };
    Ok(span(blocks.len(), &parts, &mut first)?.and_then(|(start, count)| Some((*blocks.get(start)?, count))))
}

/// The first block to read and the number of blocks, with a binary search on the part of the first element of each
/// block. `None` if a block is empty.
fn span<E>(len: usize, parts: &RangeInclusive<Part>, first: &mut impl FnMut(usize) -> Result<Option<Part>, E>) -> Result<Option<(usize, usize)>, E> {
    // The number of blocks before the first one that starts with a part for which `before` is false.
    let mut count = |before: &dyn Fn(Part) -> bool| -> Result<Option<usize>, E> {
        let (mut low, mut high) = (0, len);
        while low < high {
            let middle = (low + high) / 2;
            let Some(part) = first(middle)? else { return Ok(None) };
            if before(part) { low = middle + 1 } else { high = middle }
        }
        Ok(Some(low))
    };
    let (Some(start), Some(end)) = (count(&|p| p < *parts.start())?, count(&|p| p <= *parts.end())?) else { return Ok(None) };
    // The block before can end with the first elements of the part.
    let start = start.saturating_sub(1);
    Ok(Some((start, end - start)))
}

#[cfg(test)]
mod tests {
    use super::{Part, Part::*, span};

    #[test]
    fn the_blocks_of_a_part() {
        let file = [Nodes, Nodes, Nodes, Ways, Ways, Relations];
        let span = |parts| span::<()>(file.len(), &parts, &mut |i| Ok(Some(file[i]))).unwrap();
        assert_eq!(span(Ways..=Ways), Some((2, 3)));
        assert_eq!(span(Nodes..=Nodes), Some((0, 3)));
        assert_eq!(span(Ways..=Relations), Some((2, 4)));
        assert_eq!(span(Relations..=Relations), Some((4, 2)));
        let none = |parts: std::ops::RangeInclusive<Part>| super::span::<()>(3, &parts, &mut |i| Ok([Some(Nodes), None, Some(Ways)][i]));
        assert_eq!(none(Ways..=Ways), Ok(None));
    }
}

/// Applies `f` to the data blocks of a PBF on all the cores, then gives the results to `each` in file order. The blocks
/// with no element of `parts` are not all there.
pub fn pbf_blocks<T: Send>(path: &Path, parts: RangeInclusive<Part>, f: impl Fn(&PrimitiveBlock) -> T + Sync, mut each: impl FnMut(T)) -> Result<(), osmpbf::Error> {
    let found = if parts == (Part::Nodes..=Part::Relations) { None } else { find(path, &parts)? };
    let mut blobs = BlobReader::seekable_from_path(path)?;
    let mut left = usize::MAX;
    if let Some((start, count)) = found {
        blobs.seek(start)?;
        left = count;
    }
    loop {
        let batch = blobs.by_ref().take(BLOCKS.min(left)).collect::<Result<Vec<_>, _>>()?;
        left -= batch.len();
        if batch.is_empty() {
            return Ok(());
        }
        let out: Vec<Option<T>> = batch
            .into_par_iter()
            .map(|blob| match blob.decode()? {
                BlobDecode::OsmData(block) => Ok(Some(f(&block))),
                _ => Ok(None),
            })
            .collect::<Result<_, osmpbf::Error>>()?;
        out.into_iter().flatten().for_each(&mut each);
    }
}

/// Number of items that one parallel batch holds in memory.
pub const BATCH: usize = 1 << 16;

/// Maps the items in batches on all the cores, then gives the results to `emit` in order.
pub fn ordered<I: Send, O: Send>(
    items: impl Iterator<Item = I> + Send,
    map: impl Fn(I) -> O + Sync,
    mut emit: impl FnMut(O) + Send,
) {
    let mut items = items.peekable();
    while items.peek().is_some() {
        let batch: Vec<I> = items.by_ref().take(BATCH).collect();
        let out: Vec<O> = batch.into_par_iter().map(&map).collect();
        out.into_iter().for_each(&mut emit);
    }
}
