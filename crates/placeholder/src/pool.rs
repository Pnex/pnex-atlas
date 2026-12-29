//! The connections to one database file. SQLite reads its pages from the disk, thus the data is not in the memory of the process.

use std::path::Path;
use std::sync::{Condvar, Mutex};

use rusqlite::Connection;

/// Calls the function with each number below the first argument, on some threads.
pub type Parallel = fn(usize, &(dyn Fn(usize) + Sync));

/// The connections to a remote file: their threads wait for the network, not for a core.
const REMOTE: usize = 16;

pub struct Pool {
    idle: Mutex<Vec<Connection>>,
    back: Condvar,
    /// The pages come from the Object store.
    remote: Option<Parallel>,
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
        let count = std::thread::available_parallelism().map_or(4, |n| n.get());
        Pool::with_connections(count, &|| Connection::open(file), None)
    }

    /// The pages come from the Object store when a query reads them. `ahead` uses `parallel`.
    pub fn remote(connect: &dyn Fn() -> rusqlite::Result<Connection>, parallel: Parallel) -> rusqlite::Result<Pool> {
        Pool::with_connections(REMOTE, connect, Some(parallel))
    }

    fn with_connections(count: usize, connect: &dyn Fn() -> rusqlite::Result<Connection>, remote: Option<Parallel>) -> rusqlite::Result<Pool> {
        let one = |_| {
            let db = connect()?;
            // The OS page cache has the pages (`mmap`), and the memory of each connection stays small.
            db.execute_batch(
                "PRAGMA mmap_size = 1099511627776; PRAGMA cache_size = -256; PRAGMA temp_store = MEMORY; PRAGMA query_only = ON; PRAGMA busy_timeout = 5000",
            )?;
            Ok(db)
        };
        Ok(Pool { idle: Mutex::new((0..count).map(one).collect::<rusqlite::Result<_>>()?), back: Condvar::new(), remote })
    }

    pub(crate) fn one(db: Connection) -> Pool {
        Pool { idle: Mutex::new(vec![db]), back: Condvar::new(), remote: None }
    }

    pub(crate) fn is_remote(&self) -> bool {
        self.remote.is_some()
    }

    /// Reads the rows of the `ids` at the same time, before a query reads them one after the other. `sql` has one parameter, and
    /// its first column is the large one. It does nothing if the file is local. It ignores an error: the query gives it.
    pub fn ahead(&self, sql: &str, ids: &[i64]) {
        let Some(parallel) = self.remote.filter(|_| ids.len() > 1) else { return };
        let parts: Vec<_> = ids.chunks(ids.len().div_ceil(REMOTE)).collect();
        parallel(parts.len(), &|i| {
            // No wait: the caller can have a connection.
            let Some(db) = self.idle.lock().unwrap_or_else(|e| e.into_inner()).pop() else { return };
            let lease = Lease(self, Some(db));
            if let Ok(mut read) = lease.1.as_ref().expect("the connection of the lease").prepare_cached(sql) {
                for id in parts[i] {
                    _ = read.query_row([id], |r| r.get_ref(0).map(|_| ()));
                }
            }
        });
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
