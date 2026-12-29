//! D115: SQLite reads its pages from a `storage::Cached` file, thus the areas of the world need no full copy on the disk.
//! It is a read-only VFS: the functions that open a file are here, the others are those of the default VFS.

use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::sync::{LazyLock, Mutex};

use placeholder::rusqlite::{self, Connection, OpenFlags, ffi};
use storage::Cached;

const NAME: &CStr = c"pnex-atlas";

/// The files to open, by name. An open connection has its own copy.
static FILES: LazyLock<Mutex<HashMap<String, Cached>>> = LazyLock::new(Default::default);

#[repr(C)]
struct File {
    base: ffi::sqlite3_file,
    /// `xClose` drops it.
    file: *mut Cached,
}

/// Gives `open` a function that opens connections to `file`.
pub fn with<T>(file: Cached, open: impl FnOnce(&dyn Fn() -> rusqlite::Result<Connection>) -> rusqlite::Result<T>) -> rusqlite::Result<T> {
    static REGISTERED: LazyLock<c_int> = LazyLock::new(register);
    if *REGISTERED != ffi::SQLITE_OK {
        return Err(rusqlite::Error::SqliteFailure(ffi::Error::new(*REGISTERED), None));
    }
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let name = format!("areas-{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    FILES.lock().expect("files lock").insert(name.clone(), file);
    // `immutable`: no lock, and no search for a journal.
    let result = open(&|| {
        Connection::open_with_flags_and_vfs(
            format!("file:{name}?immutable=1"),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            NAME,
        )
    });
    FILES.lock().expect("files lock").remove(&name);
    result
}

fn register() -> c_int {
    // SAFETY: SQLite keeps the pointer for the life of the process, thus the VFS is never freed. The functions that this VFS
    // takes from the default one do not use the part of `sqlite3_file` that is different.
    unsafe {
        let default = ffi::sqlite3_vfs_find(std::ptr::null());
        if default.is_null() {
            return ffi::SQLITE_ERROR;
        }
        let vfs = Box::leak(Box::new(*default));
        vfs.pNext = std::ptr::null_mut();
        vfs.zName = NAME.as_ptr();
        vfs.szOsFile = size_of::<File>() as c_int;
        vfs.xOpen = Some(open);
        vfs.xAccess = Some(access);
        vfs.xFullPathname = Some(full_pathname);
        ffi::sqlite3_vfs_register(vfs, 0)
    }
}

static METHODS: ffi::sqlite3_io_methods = ffi::sqlite3_io_methods {
    iVersion: 1,
    xClose: Some(close),
    xRead: Some(read),
    xWrite: Some(write),
    xTruncate: Some(truncate),
    xSync: Some(ok),
    xFileSize: Some(file_size),
    xLock: Some(ok),
    xUnlock: Some(ok),
    xCheckReservedLock: Some(no_lock),
    xFileControl: Some(control),
    xSectorSize: Some(sector_size),
    xDeviceCharacteristics: Some(characteristics),
    xShmMap: None,
    xShmLock: None,
    xShmBarrier: None,
    xShmUnmap: None,
    xFetch: None,
    xUnfetch: None,
};

unsafe extern "C" fn open(_: *mut ffi::sqlite3_vfs, name: ffi::sqlite3_filename, out: *mut ffi::sqlite3_file, _: c_int, flags: *mut c_int) -> c_int {
    // SAFETY: SQLite gives `szOsFile` bytes for `out`, and a C string or null for `name`.
    unsafe {
        // SQLite calls `xClose` only if the methods are not null.
        (*out).pMethods = std::ptr::null();
        if name.is_null() {
            return ffi::SQLITE_CANTOPEN;
        }
        let name = CStr::from_ptr(name).to_string_lossy();
        let Some(file) = FILES.lock().ok().and_then(|f| f.get(&*name).cloned()) else { return ffi::SQLITE_CANTOPEN };
        (*out.cast::<File>()).file = Box::into_raw(Box::new(file));
        (*out).pMethods = &METHODS;
        if !flags.is_null() {
            *flags = ffi::SQLITE_OPEN_READONLY;
        }
    }
    ffi::SQLITE_OK
}

unsafe extern "C" fn close(file: *mut ffi::sqlite3_file) -> c_int {
    // SAFETY: `open` made this pointer, and SQLite calls `xClose` one time.
    drop(unsafe { Box::from_raw((*file.cast::<File>()).file) });
    ffi::SQLITE_OK
}

unsafe extern "C" fn read(file: *mut ffi::sqlite3_file, out: *mut c_void, len: c_int, at: ffi::sqlite3_int64) -> c_int {
    // SAFETY: SQLite gives `len` bytes for `out`, and a file that `open` made.
    let (file, out) = unsafe { (&*(*file.cast::<File>()).file, std::slice::from_raw_parts_mut(out.cast::<u8>(), len as usize)) };
    let start = (at as usize).min(file.size());
    let end = (start + out.len()).min(file.size());
    // A panic must not enter the C code.
    let bytes = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| file.read(start..end)));
    let Ok(Ok(bytes)) = bytes else { return ffi::SQLITE_IOERR_READ };
    out[..bytes.len()].copy_from_slice(&bytes);
    out[bytes.len()..].fill(0);
    if bytes.len() < out.len() { ffi::SQLITE_IOERR_SHORT_READ } else { ffi::SQLITE_OK }
}

unsafe extern "C" fn file_size(file: *mut ffi::sqlite3_file, out: *mut ffi::sqlite3_int64) -> c_int {
    // SAFETY: as in `read`.
    unsafe { *out = (*(*file.cast::<File>()).file).size() as i64 };
    ffi::SQLITE_OK
}

unsafe extern "C" fn write(_: *mut ffi::sqlite3_file, _: *const c_void, _: c_int, _: ffi::sqlite3_int64) -> c_int {
    ffi::SQLITE_READONLY
}

unsafe extern "C" fn truncate(_: *mut ffi::sqlite3_file, _: ffi::sqlite3_int64) -> c_int {
    ffi::SQLITE_READONLY
}

unsafe extern "C" fn ok(_: *mut ffi::sqlite3_file, _: c_int) -> c_int {
    ffi::SQLITE_OK
}

unsafe extern "C" fn no_lock(_: *mut ffi::sqlite3_file, out: *mut c_int) -> c_int {
    // SAFETY: SQLite gives a correct pointer.
    unsafe { *out = 0 };
    ffi::SQLITE_OK
}

unsafe extern "C" fn control(_: *mut ffi::sqlite3_file, _: c_int, _: *mut c_void) -> c_int {
    ffi::SQLITE_NOTFOUND
}

unsafe extern "C" fn sector_size(_: *mut ffi::sqlite3_file) -> c_int {
    4096
}

unsafe extern "C" fn characteristics(_: *mut ffi::sqlite3_file) -> c_int {
    ffi::SQLITE_IOCAP_IMMUTABLE
}

unsafe extern "C" fn access(_: *mut ffi::sqlite3_vfs, _: *const c_char, _: c_int, out: *mut c_int) -> c_int {
    // SAFETY: SQLite gives a correct pointer. No other file, as a journal, exists.
    unsafe { *out = 0 };
    ffi::SQLITE_OK
}

unsafe extern "C" fn full_pathname(_: *mut ffi::sqlite3_vfs, name: *const c_char, len: c_int, out: *mut c_char) -> c_int {
    // SAFETY: SQLite gives a C string and `len` bytes for `out`.
    unsafe {
        let name = CStr::from_ptr(name).to_bytes_with_nul();
        if name.len() > len as usize {
            return ffi::SQLITE_CANTOPEN;
        }
        std::ptr::copy_nonoverlapping(name.as_ptr().cast(), out, name.len());
    }
    ffi::SQLITE_OK
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_database_in_a_small_cache() {
        const ROWS: i64 = 40_000;
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("db");
        let db = Connection::open(&local).unwrap();
        db.execute_batch(&format!(
            "CREATE TABLE t( n INTEGER PRIMARY KEY, data BLOB, word TEXT ); CREATE INDEX w ON t( word );
            WITH RECURSIVE s( n ) AS ( SELECT 1 UNION ALL SELECT n + 1 FROM s WHERE n < {ROWS} )
            INSERT INTO t SELECT n, randomblob( 200 + n % 90 ), hex( randomblob( 8 ) ) FROM s;"
        ))
        .unwrap();
        storage::pack(&dir.path().join("a"), "w", vec![("areas/x.sqlite3".into(), storage::Content::Bytes(std::fs::read(&local).unwrap()))]).unwrap();
        let artifact = storage::Artifact::open(&format!("file://{}/a", dir.path().display()), &dir.path().join("cache")).unwrap().with_limit(3 << 20);
        let size = artifact.manifest.entries["areas/x.sqlite3"].size;
        assert!(size > 9 << 20, "{size}");
        let file = artifact
            .cached(
                "areas/x.sqlite3",
                &dir.path().join("cache/x"),
                0,
                size,
                (1..=size.div_ceil(100_000)).map(|i| (i * 100_000).min(size) as usize).collect(),
                Box::new(|_, _| Ok(())),
            )
            .unwrap();
        let pool = Arc::new(with(file, |connect| placeholder::Pool::remote(connect, |n, f| (0..n).for_each(f))).unwrap());
        let row = |db: &Connection, n: i64| {
            db.query_row("SELECT data, word FROM t WHERE n = ?1", [n], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, String>(1)?))).unwrap()
        };
        let rows: Vec<_> = (0..200).map(|i| i * 7919 % ROWS + 1).map(|n| (n, row(&db, n))).collect();
        // It uses the free connections only, so it cannot wait for the one of its caller.
        pool.with(|_| pool.ahead("SELECT data FROM t WHERE n = ?1", &rows.iter().map(|r| r.0).chain([-1]).collect::<Vec<_>>()));
        std::thread::scope(|s| {
            for part in rows.chunks(50) {
                let pool = &pool;
                s.spawn(move || {
                    for (n, expected) in part {
                        pool.with(|db| {
                            assert_eq!(row(db, *n), *expected);
                            assert_eq!(db.query_row("SELECT n FROM t WHERE word = ?1", [&expected.1], |r| r.get::<_, i64>(0)).unwrap(), *n);
                        });
                    }
                });
            }
        });
        assert_eq!(pool.with(|db| db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))).unwrap(), "ok");
        assert!(pool.with(|db| db.execute("DELETE FROM t", [])).is_err());
    }
}
