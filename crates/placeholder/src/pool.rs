//! The connections to one database file. SQLite reads its pages from the disk, thus the data is not in the memory of the process.

use std::path::Path;
use std::sync::{Condvar, Mutex};

use rusqlite::Connection;

pub struct Pool {
    idle: Mutex<Vec<Connection>>,
    back: Condvar,
}

struct Lease<'a>(&'a Pool, Option<Connection>);

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        self.0.idle.lock().unwrap_or_else(|e| e.into_inner()).extend(self.1.take());
        self.0.back.notify_one();
    }
}

impl Pool {
    /// All the connections open here: a Swap can then delete the file.
    pub fn open(file: &Path) -> rusqlite::Result<Pool> {
        Pool::with_connections(&|| Connection::open(file))
    }

    pub fn with_connections(connect: &dyn Fn() -> rusqlite::Result<Connection>) -> rusqlite::Result<Pool> {
        let one = |_| {
            let db = connect()?;
            // The OS page cache has the pages (`mmap`), and the memory of each connection stays small.
            db.execute_batch("PRAGMA mmap_size = 1099511627776; PRAGMA cache_size = -256; PRAGMA temp_store = MEMORY; PRAGMA query_only = ON; PRAGMA busy_timeout = 5000")?;
            Ok(db)
        };
        let count = std::thread::available_parallelism().map_or(4, |n| n.get());
        Ok(Pool { idle: Mutex::new((0..count).map(one).collect::<rusqlite::Result<_>>()?), back: Condvar::new() })
    }

    pub(crate) fn one(db: Connection) -> Pool {
        Pool { idle: Mutex::new(vec![db]), back: Condvar::new() }
    }

    /// `f` must not call `with` again: it can wait for its own connection.
    pub fn with<T>(&self, f: impl FnOnce(&mut Connection) -> T) -> T {
        let mut idle = self.idle.lock().unwrap_or_else(|e| e.into_inner());
        let db = loop {
            match idle.pop() {
                Some(db) => break db,
                None => idle = self.back.wait(idle).unwrap_or_else(|e| e.into_inner()),
            }
        };
        drop(idle);
        let mut lease = Lease(self, Some(db));
        f(lease.1.as_mut().expect("the connection of the lease"))
    }
}
