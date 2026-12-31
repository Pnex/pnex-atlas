//! `geo csv` (D181): a small Artifact with only the Places of the operator. The server reads it next to the public ones, thus the
//! operator does not make their Build again.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use admin::{AdminArea, AdminIndex};
use storage::{Artifact, Content};

use crate::Error;
use crate::build::{find, partition};

/// `folder` has the CSV files. The Admin areas come from the Artifacts of `PNEX_ATLAS_ARTIFACT`.
pub fn build(folder: &Path, out: &Path) -> Result<(), Error> {
    let value = std::env::var("PNEX_ATLAS_ARTIFACT").ok().filter(|v| !v.trim().is_empty());
    let value = value.ok_or("PNEX_ATLAS_ARTIFACT is not set: give the Artifacts of the server, for example lu. The Admin areas come from them")?;
    let mut files = Vec::new();
    find(folder, ".csv", &mut files).map_err(|e| format!("{}: {e}", folder.display()))?;
    files.sort();
    if files.is_empty() {
        return Err(format!("no .csv file in {}", folder.display()).into());
    }
    let mut name = out.file_name().ok_or_else(|| format!("{} is not a file", out.display()))?.to_owned();
    name.push(".tmp");
    let tmp = out.with_file_name(name);
    if tmp.exists() {
        fs::remove_dir_all(&tmp)?;
    }
    fs::create_dir_all(&tmp)?;
    let result = write(&value, &files, &tmp, out);
    fs::remove_dir_all(&tmp)?;
    result
}

fn write(value: &str, files: &[std::path::PathBuf], tmp: &Path, out: &Path) -> Result<(), Error> {
    let (mut areas, mut names, mut week) = (Vec::<AdminArea>::new(), index::place::Translations::new(), None);
    let mut known = HashSet::new();
    for url in crate::build::locations("geo", value)?.split_whitespace() {
        let artifact = Artifact::open(&storage::resolve(url)?.0, &tmp.join("cache"))?;
        // A Group has one file for each of its regions.
        for entry in artifact.manifest.entries.keys().filter(|e| e.ends_with("admin/areas.bin")) {
            let list: Vec<AdminArea> = postcard::from_bytes(&artifact.bytes(entry)?)?;
            // Two regions can have the same area. The order stays: the lookup gives the first area.
            areas.extend(list.into_iter().filter(|a| known.insert(a.id)));
            let more: index::place::Translations = postcard::from_bytes(&artifact.bytes(&entry.replace("areas.bin", "names.bin"))?)?;
            names.extend(more);
        }
        week.get_or_insert(artifact.manifest.week);
    }
    if areas.is_empty() {
        return Err(format!("{value} has no Admin areas").into());
    }
    let admin = AdminIndex::new(areas);
    let mut entries = vec![("ATTRIBUTION.md".to_owned(), Content::Bytes(format!("# Attribution\n{}", ingest::csv::CREDIT).into_bytes()))];
    let (dir, rescue) = (tmp.join("index"), tmp.join("rescue"));
    partition(&dir, |push| {
        eprintln!("csv {:?}", ingest::csv::read_files(files, &admin, push)?);
        Ok(())
    })?;
    let index = index::tantivy::Index::open_in_dir(&dir)?;
    rescue::build(&index.reader()?.searcher(), &index.schema(), &names, &rescue)?;
    for (from, to) in [(dir, "index/open"), (rescue, "rescue/open")] {
        for f in fs::read_dir(from)? {
            let f = f?;
            let file = f.file_name().into_string().map_err(|f| format!("{f:?} is not UTF-8"))?;
            if !file.ends_with(".lock") {
                entries.push((format!("{to}/{file}"), Content::Moved(f.path())));
            }
        }
    }
    let packed = tmp.join("artifact.tar");
    let manifest = storage::pack(&packed, &week.unwrap_or_default(), entries)?;
    // A server can read the old file: it keeps it until its next start.
    fs::rename(&packed, out)?;
    eprintln!("sha256 {}", manifest.sha256);
    println!("{}", out.display());
    Ok(())
}
