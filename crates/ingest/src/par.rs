//! Parallel helpers. The results keep the input order, so a Build gives the same files each time.

use std::path::Path;

use osmpbf::{BlobDecode, BlobReader, PrimitiveBlock};
use rayon::prelude::*;

/// Number of PBF blocks that are in memory at the same time.
const BLOCKS: usize = 256;

/// Applies `f` to each data block of a PBF on all the cores, then gives the results to `each` in file order.
pub fn pbf_blocks<T: Send>(path: &Path, f: impl Fn(&PrimitiveBlock) -> T + Sync, mut each: impl FnMut(T)) -> Result<(), osmpbf::Error> {
    let mut blobs = BlobReader::from_path(path)?;
    loop {
        let batch = blobs.by_ref().take(BLOCKS).collect::<Result<Vec<_>, _>>()?;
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
