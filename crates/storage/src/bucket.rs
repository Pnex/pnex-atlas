//! The writes of `geo publish` to the Bucket (`docs/architecture/storage.md` §6.3).

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use object_store::{Error, GetOptions, ObjectStore, ObjectStoreExt, WriteMultipart, path::Path as Key};

use crate::{connect, wait};

/// The parts in progress at the same time.
const PARTS: usize = 4;

pub struct Bucket {
    store: Arc<dyn ObjectStore>,
    root: Key,
}

impl Bucket {
    /// The Bucket at an `s3://` or `file://` URL.
    pub fn open(url: &str) -> io::Result<Bucket> {
        // A part can take minutes on a slow line.
        let (store, root) = connect(&url::Url::parse(url).map_err(io::Error::other)?, Duration::from_secs(600), Duration::from_secs(900))?;
        Ok(Bucket { store, root })
    }

    fn key(&self, key: &str) -> Key {
        Key::from_iter(self.root.parts().chain(Key::from(key).parts()))
    }

    /// The size of the object and its first `n` bytes. `None` if there is no object.
    pub fn head(&self, key: &str, n: u64) -> io::Result<Option<(u64, Vec<u8>)>> {
        let (store, key) = (self.store.clone(), self.key(key));
        wait(async move {
            let get = match store.get_opts(&key, GetOptions::new().with_range(Some(0..n))).await {
                Err(Error::NotFound { .. }) => return Ok::<_, Error>(None),
                get => get?,
            };
            Ok(Some((get.meta.size, get.bytes().await?.into())))
        })
    }

    pub fn put(&self, key: &str, bytes: Vec<u8>) -> io::Result<()> {
        let (store, key) = (self.store.clone(), self.key(key));
        wait(async move { store.put(&key, bytes.into()).await }).map(|_| ())
    }

    /// Copies a file in parts. The object appears only at the end, when all the parts are there.
    pub fn upload(&self, key: &str, file: &Path) -> io::Result<()> {
        let (store, key, mut file) = (self.store.clone(), self.key(key), File::open(file)?);
        // S3 accepts 10,000 parts.
        let part = (file.metadata()?.len() / 9_000).max(8 << 20) as usize;
        wait(async move {
            let mut upload = WriteMultipart::new_with_chunk_size(store.put_multipart(&key).await?, part);
            let mut buffer = vec![0; part];
            let copy = async {
                loop {
                    let n = file.read(&mut buffer).map_err(|e| Error::Generic { store: "file", source: e.into() })?;
                    if n == 0 {
                        return Ok(());
                    }
                    upload.wait_for_capacity(PARTS).await?;
                    upload.write(&buffer[..n]);
                }
            };
            match copy.await {
                Ok(()) => upload.finish().await.map(|_| ()),
                Err(e) => {
                    // The parts without an end cost money on S3.
                    _ = upload.abort().await;
                    Err(e)
                }
            }
        })
    }
}
