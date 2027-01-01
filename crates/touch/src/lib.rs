//! D115: the reads of large files that are not all in the Cache. `view` gives the bytes of a file with no copy from the Object
//! store. Before a reader uses some of these bytes, it calls `touch`: they arrive, and they stay for a short time. Thus an open
//! Index keeps nothing in the Cache.
//!
//! tantivy, tantivy-fst and tantivy-columnar call this crate (`PATCH.md` of each one). Without a `Source`, it does nothing.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::io;
use std::ops::Range;
use std::sync::OnceLock;
use std::time::Instant;

/// The owner of the files.
pub trait Source: Sync {
    /// Reads the part of a file at the address `at`. `None`: no file has this address, thus the bytes are always here.
    fn hold(&self, at: usize) -> io::Result<Option<Held>>;
}

/// A part of a file that is in memory at these addresses. It stays until the drop of `guard`.
pub struct Held {
    pub addresses: Range<usize>,
    pub guard: Box<dyn Any>,
}

/// The panic of `touch` after a read that failed: the bytes are not correct, and most readers cannot return an error.
pub struct ReadFailed;

/// The parts that one thread keeps: about 2 MB of the Cache. A search reads about 10 columns at the same time.
const SLOTS: usize = 16;

static SOURCE: OnceLock<&'static dyn Source> = OnceLock::new();

/// The parts, each with the time of its last use.
struct Parts {
    now: u64,
    parts: [Option<(u64, Held)>; SLOTS],
}

impl Parts {
    /// The end of the part that has this address.
    #[inline]
    fn find(&mut self, at: usize) -> Option<usize> {
        let (used, part) = self.parts.iter_mut().flatten().find(|(_, part)| part.addresses.contains(&at))?;
        self.now += 1;
        *used = self.now;
        Some(part.addresses.end)
    }

    /// Replaces the part with the oldest use: the parts of the current `touch` stay.
    fn insert(&mut self, part: Held) -> Option<(u64, Held)> {
        self.now += 1;
        let oldest = self.parts.iter_mut().min_by_key(|p| p.as_ref().map_or(0, |(used, _)| *used)).expect("a slot");
        oldest.replace((self.now, part))
    }
}

thread_local! {
    static PARTS: RefCell<Parts> = const { RefCell::new(Parts { now: 0, parts: [const { None }; SLOTS] }) };
    static VIEW: Cell<bool> = const { Cell::new(false) };
    static DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// The time after which the reads of this thread fail (D117). Give it to the other threads of the request.
pub fn deadline() -> Option<Instant> {
    DEADLINE.get()
}

pub fn set_deadline(end: Option<Instant>) {
    DEADLINE.set(end);
}

/// The first call has an effect, the others do nothing.
pub fn set_source(source: &'static dyn Source) {
    _ = SOURCE.set(source);
}

#[inline]
pub fn is_enabled() -> bool {
    SOURCE.get().is_some()
}

/// In `f`, a read of a file gives its bytes before they are here. The caller must `touch` them.
pub fn view<R>(f: impl FnOnce() -> R) -> R {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            VIEW.set(self.0);
        }
    }
    let _reset = Reset(VIEW.replace(true));
    f()
}

/// Without a source, no `touch` reads the bytes: a view would give zeros.
pub fn is_view() -> bool {
    VIEW.get() && is_enabled()
}

/// The end of a request: this thread keeps no part.
pub fn release() {
    if is_enabled() {
        let _old = PARTS.with_borrow_mut(|p| std::mem::replace(&mut p.parts, [const { None }; SLOTS]));
    }
}

/// Reads `data[range]`. The part of the range after the end of `data` has no effect.
#[inline]
pub fn try_touch(data: &[u8], range: Range<usize>) -> io::Result<()> {
    let Some(source) = SOURCE.get() else { return Ok(()) };
    let start = data.as_ptr() as usize;
    let (mut at, end) = (start + range.start, start + range.end.min(data.len()));
    while at < end {
        let here = PARTS.with_borrow_mut(|p| p.find(at));
        at = match here {
            Some(end) => end,
            None => match source.hold(at)? {
                Some(part) => {
                    let end = part.addresses.end;
                    // The drop of the old part is out of the borrow.
                    let _old = PARTS.with_borrow_mut(|p| p.insert(part));
                    end
                }
                None => return Ok(()),
            },
        };
    }
    Ok(())
}

/// `try_touch` for a reader that cannot return an error.
#[inline]
pub fn touch(data: &[u8], range: Range<usize>) {
    if is_enabled() && try_touch(data, range).is_err() {
        std::panic::resume_unwind(Box::new(ReadFailed));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Nothing;

    impl Source for Nothing {
        fn hold(&self, _: usize) -> io::Result<Option<Held>> {
            Ok(None)
        }
    }

    /// Before, a server with much memory and a limit of the Cache read zeros in place of the dictionary, and it did not start.
    #[test]
    fn a_view_needs_a_source() {
        assert!(!view(is_view));
        set_source(&Nothing);
        assert!(view(is_view) && !is_view());
    }
}
