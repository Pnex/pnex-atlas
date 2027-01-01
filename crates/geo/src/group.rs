//! `geo group` (D110, `docs/architecture/build.md` §3.4): one Index for many regions, and the areas of the world in one file.
//! A search on the world then reads some Indexes, not hundreds.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use index::tantivy::Index;
use rayon::prelude::*;
use storage::{Artifact, Content};

use crate::Error;

const PARTITIONS: [&str; 2] = ["odbl", "open"];

/// The files of the areas in the Artifact of a region.
const AREAS: [&str; 5] = ["admin/areas.bin", "admin/names.bin", "placeholder/tokens.sqlite3", "placeholder/docs.bin", "osm/area-names.bin"];

pub fn build(week: &str, name: &str) -> Result<(), Error> {
    if !crate::build::is_week(week) {
        return Err(format!("{week:?} is not an ISO week, for example 2026-W51").into());
    }
    let mut groups = crate::build::groups();
    let (id, sources) = match groups.remove(name) {
        Some(regions) => (format!("group-{name}"), regions),
        None if name == "areas-world" => (name.to_owned(), groups.keys().map(|g| format!("group-{g}")).collect()),
        None => return Err(format!("unknown Group {name:?}, known: areas-world, {}", groups.into_keys().collect::<Vec<_>>().join(", ")).into()),
    };
    let work = std::path::absolute(std::env::var_os("PNEX_ATLAS_WORK").unwrap_or("work".into()))?;
    let dir = work.join(format!("{week}-{id}"));
    let artifact = dir.join(format!("geo-{week}-{id}.tar"));
    if artifact.exists() {
        eprintln!("{}: already done", artifact.display());
        return Ok(());
    }
    fs::create_dir_all(&dir)?;
    let lock = fs::File::create(dir.join("lock"))?;
    lock.try_lock().map_err(|e| format!("another Build of {week} {id} executes: {e}"))?;
    let new = dir.join("new");
    if new.exists() {
        fs::remove_dir_all(&new)?;
    }
    fs::create_dir_all(&new)?;
    let start = Instant::now();
    let urls = crate::build::locations("geo", &sources.join(" "))?;
    let open = |url: &str| Ok::<_, Error>(Artifact::open(&storage::resolve(url)?.0, &dir.join("sources"))?);
    let artifacts = urls.split_whitespace().map(open).collect::<Result<Vec<_>, _>>()?;
    let entries = if name == "areas-world" { areas(&artifacts, &new)? } else { group(&sources, &artifacts, &new)? };
    let tmp = artifact.with_extension("tmp");
    let manifest = storage::pack(&tmp, week, entries)?;
    fs::rename(&tmp, &artifact)?;
    drop(artifacts);
    fs::remove_dir_all(&new)?;
    fs::remove_dir_all(dir.join("sources"))?;
    eprintln!("sha256 {}, {:.0?}", manifest.sha256, start.elapsed());
    println!("{}", artifact.display());
    Ok(())
}

fn group(names: &[String], artifacts: &[Artifact], new: &Path) -> Result<Vec<(String, Content)>, Error> {
    let mut first = vec![[0; 2]; names.len()];
    let mut counts = BTreeMap::new();
    let mut entries = Vec::new();
    for (p, partition) in PARTITIONS.iter().enumerate() {
        let start = Instant::now();
        let folder = format!("index/{partition}");
        let folders = artifacts.par_iter().map(|a| a.folder(&folder)).collect::<std::io::Result<Vec<_>>>()?;
        eprintln!("{folder}: copied after {:.0?}", start.elapsed());
        let indexes = folders.iter().map(Index::open_in_dir).collect::<Result<Vec<_>, _>>()?;
        let count = |i: &Index| {
            let (reader, schema) = server::reader(i)?;
            server::targets::TypeMapping::count(&[(reader.searcher(), schema)])
        };
        for (key, n) in indexes.par_iter().map(count).collect::<Result<Vec<_>, _>>()?.into_iter().flatten() {
            *counts.entry(key).or_insert(0) += n;
        }
        let out = new.join(partition);
        fs::create_dir_all(&out)?;
        for (first, n) in first.iter_mut().zip(index::concat(&indexes, &out)?) {
            first[p] = n;
        }
        // The disk of a machine of GitHub does not have the space for the two Partitions of the regions and of the Group.
        drop(indexes);
        folders.iter().try_for_each(fs::remove_dir_all)?;
        files(&out, &folder, Content::Moved, &mut entries)?;
        eprintln!("{folder}: merged after {:.0?}", start.elapsed());
        for (a, name) in artifacts.iter().zip(names) {
            files(&a.folder(&format!("rescue/{partition}"))?, &format!("rescue/{partition}/{name}"), Content::File, &mut entries)?;
        }
    }
    let mut credits = String::new();
    for (a, name) in artifacts.iter().zip(names) {
        server::add_credits(&mut credits, std::str::from_utf8(&a.bytes("ATTRIBUTION.md")?)?);
        for f in AREAS {
            let (folder, file) = f.split_once('/').expect("a file in a folder");
            entries.push((format!("regions/{name}/{f}"), Content::File(a.folder(folder)?.join(file))));
        }
    }
    let member = |((a, name), first): ((&Artifact, &String), [u32; 2])| server::Member {
        name: name.clone(),
        week: a.manifest.week.clone(),
        sha256: a.manifest.sha256.clone(),
        first,
    };
    let group = server::Group {
        regions: artifacts.iter().zip(names).zip(first).map(member).collect(),
        counts: counts.into_iter().map(|((source, layer), n)| (source, layer, n)).collect(),
    };
    entries.push((server::GROUP.into(), Content::Bytes(serde_json::to_vec(&group)?)));
    entries.push(("ATTRIBUTION.md".into(), Content::Bytes(credits.into_bytes())));
    Ok(entries)
}

/// One SQLite file with the areas of the Groups: a server needs more than 10 minutes to make it.
fn areas(groups: &[Artifact], new: &Path) -> Result<Vec<(String, Content)>, Error> {
    let file = new.join("areas.sqlite3");
    let mut writer = server::areas::Writer::new(&file);
    let (mut hashes, mut credits) = (BTreeSet::new(), String::new());
    for g in groups {
        let group: server::Group = serde_json::from_slice(&g.bytes(server::GROUP)?)?;
        server::add_credits(&mut credits, std::str::from_utf8(&g.bytes("ATTRIBUTION.md")?)?);
        for r in group.regions {
            let folder = format!("regions/{}/", r.name);
            let files = server::area_files(g, &folder)?;
            writer.add(&files)?;
            hashes.insert(r.sha256);
            fs::remove_dir_all(files.docs.ancestors().nth(2).expect("the folder of the region"))?;
        }
        eprintln!("{} regions", hashes.len());
    }
    writer.finish()?;
    server::areas::seal(&file)?;
    Ok(vec![
        (server::READY.into(), Content::Moved(file)),
        (server::READY_FOR.into(), Content::Bytes(serde_json::to_vec(&hashes)?)),
        ("ATTRIBUTION.md".into(), Content::Bytes(credits.into_bytes())),
    ])
}

/// The files of the folder `from`, as entries of `to`.
fn files(from: &Path, to: &str, content: fn(PathBuf) -> Content, entries: &mut Vec<(String, Content)>) -> Result<(), Error> {
    for f in fs::read_dir(from)? {
        let f = f?;
        let file = f.file_name().into_string().map_err(|f| format!("{f:?} is not UTF-8"))?;
        // `.done` and `.at` are the state of the copy.
        if ![".lock", ".done", ".at"].iter().any(|e| file.ends_with(e)) {
            entries.push((format!("{to}/{file}"), content(f.path())));
        }
    }
    Ok(())
}
