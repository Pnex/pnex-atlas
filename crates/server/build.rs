//! Puts the files of the Dashboard in the binary. `PNEX_ATLAS_UI_FILES` gives their folder: the `public` folder of `dx build`.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::{env, fs, io};

fn list(dir: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() { list(&path, files)? } else { files.push(path) }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=PNEX_ATLAS_UI_FILES");
    let mut rows = String::new();
    if let Some(dir) = env::var_os("PNEX_ATLAS_UI_FILES").filter(|d| !d.is_empty()) {
        let dir = fs::canonicalize(&dir).map_err(|e| io::Error::new(e.kind(), format!("PNEX_ATLAS_UI_FILES {}: {e}", dir.display())))?;
        println!("cargo:rerun-if-changed={}", dir.display());
        assert!(dir.join("index.html").is_file(), "PNEX_ATLAS_UI_FILES: no index.html in {}", dir.display());
        let mut files = Vec::new();
        list(&dir, &mut files)?;
        files.sort();
        for file in files {
            let mut hash = DefaultHasher::new();
            fs::read(&file)?.hash(&mut hash);
            let name = file.strip_prefix(&dir).map_err(io::Error::other)?.display().to_string();
            rows += &format!("({name:?}, \"\\\"{:x}\\\"\", include_bytes!({:?})),\n", hash.finish(), file.display().to_string());
        }
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or(io::ErrorKind::NotFound)?).join("dashboard.rs");
    fs::write(out, format!("&[\n{rows}]"))
}
