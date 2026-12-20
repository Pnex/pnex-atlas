//! The commands of the Build (`docs/architecture/build.md`).
//! shortcut: each output is a local file, and a command skips an output that exists. Use the Stage keys and the Bucket
//! (D25) with `geo fetch` and `geo publish`.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::Instant;

use admin::AdminIndex;
use model::LicenseFamily;
use storage::Content;

use crate::Error;

/// The WOF ids of each region.
const REGIONS: [(&str, &[i64]); 12] = [("de", &[85633111]), ("cn", &[85632695]), ("in", &[85632469]), ("nl", &[85633337]), ("jp", &[85632429]), ("us-de", &[85688611]), ("us-tx", &[85688753]), ("us-va", &[85688747]), ("gr", &[85633171]), ("be", &[85632997]), ("lu", &[85633275]), ("fr", &[136253037, 85633147])];

const PARTITIONS: [(LicenseFamily, &str); 2] = [(LicenseFamily::Odbl, "odbl"), (LicenseFamily::Open, "open")];

/// The credits of the Sources, in `places/` and in the Artifact.
const ATTRIBUTION: &str = "ATTRIBUTION.md";

/// The files that the crate `postal` reads.
const LIBPOSTAL: [&str; 5] = [
    "address_expansions/address_dictionary.dat",
    "address_parser/address_parser_crf.dat",
    "address_parser/address_parser_phrases.dat",
    "address_parser/address_parser_postal_codes.dat",
    "address_parser/address_parser_vocab.trie",
];

pub struct Build {
    week: String,
    import_place: &'static [i64],
    /// `<PNEX_GEO_WORK>/sources`: `<region>/osm/*.osm.pbf`, `<region>/oa/**/*.geojson` (optional), `<region>/wof/*.db`,
    /// `<region>/postal-cities/*.tsv` (optional), `libpostal/` and `openaddresses/**/*.json` (the OA catalogue).
    sources: PathBuf,
    region: String,
    out: PathBuf,
    /// Two Builds of the same Week must not write at the same time. The system releases it at the end of the process.
    _lock: File,
}

impl Build {
    /// `PNEX_GEO_WORK` is the local folder of the Build (default `work`).
    pub fn new(week: &str, region: &str) -> Result<Build, Error> {
        if !is_week(week) {
            return Err(format!("{week:?} is not an ISO week, for example 2026-W51").into());
        }
        let Some((_, import_place)) = REGIONS.iter().find(|r| r.0 == region) else {
            return Err(format!("unknown region {region:?}, known: {}", REGIONS.map(|r| r.0).join(", ")).into());
        };
        let work = PathBuf::from(std::env::var_os("PNEX_GEO_WORK").unwrap_or("work".into()));
        let out = work.join(format!("{week}-{region}"));
        fs::create_dir_all(&out)?;
        let lock = File::create(out.join("lock"))?;
        lock.try_lock().map_err(|e| format!("another Build of {week} {region} executes: {e}"))?;
        Ok(Build { week: week.into(), import_place, sources: work.join("sources"), region: region.into(), out, _lock: lock })
    }

    fn files(&self, source: &str, extension: &str) -> Result<Vec<PathBuf>, Error> {
        let dir = self.sources.join(&self.region).join(source);
        let mut files = Vec::new();
        find(&dir, extension, &mut files).map_err(|e| format!("{}: {e}", dir.display()))?;
        files.sort();
        if files.is_empty() {
            return Err(format!("no {extension} file in {}", dir.display()).into());
        }
        for f in &files {
            if fs::metadata(f)?.len() == 0 {
                return Err(format!("{} is empty: the download is not complete", f.display()).into());
            }
        }
        Ok(files)
    }

    /// Writes `name` with `write`, if it is not there. The final name always holds a complete output.
    fn output(&self, name: &str, write: impl FnOnce(&Path) -> Result<(), Error>) -> Result<PathBuf, Error> {
        let (path, tmp) = (self.out.join(name), self.out.join(format!("{name}.tmp")));
        if path.exists() {
            eprintln!("{name}: already done");
            return Ok(path);
        }
        match fs::symlink_metadata(&tmp) {
            Ok(m) if m.is_dir() => fs::remove_dir_all(&tmp)?,
            Ok(_) => fs::remove_file(&tmp)?,
            Err(_) => {}
        }
        let t = Instant::now();
        write(&tmp)?;
        fs::rename(&tmp, &path)?;
        eprintln!("{name}: {:.0?}", t.elapsed());
        Ok(path)
    }

    /// The License filter (D21): the OA files with an accepted license and its SPDX id, and the credits of their sources.
    fn accepted<'a>(&self, files: &'a [PathBuf]) -> Result<(Vec<(&'a Path, &'static str)>, Vec<String>), Error> {
        let (catalogue, dir) = (self.sources.join("openaddresses"), self.sources.join(&self.region).join("oa"));
        let (mut accepted, mut credits) = (Vec::new(), Vec::new());
        for f in files {
            let prefix = ingest::oa::id_prefix(f, &dir);
            match ingest::license::of_source(&catalogue, &prefix)? {
                Ok((license, credit)) => {
                    accepted.push((f.as_path(), license.id));
                    credits.push(credit);
                }
                Err(reason) => eprintln!("oa {prefix}: excluded, {} addresses: {reason}", BufReader::new(File::open(f)?).split(b'\n').count()),
            }
        }
        Ok((accepted, credits))
    }

    /// The Places table of all the Sources.
    pub fn ingest(&self) -> Result<(), Error> {
        self.output("places", |out| {
            // A region with no `oa/` folder has no OA source, for example India. An empty folder is an error.
            let oa = if self.sources.join(&self.region).join("oa").exists() { self.files("oa", ".geojson")? } else { Vec::new() };
            let (oa, credits) = self.accepted(&oa)?;
            let (pbfs, dbs) = (self.files("osm", ".osm.pbf")?, self.files("wof", ".db")?);
            let areas = || ingest::wof::admin_areas(&dbs, self.import_place);
            let admin = AdminIndex::new(areas()?);
            let oa_admin = AdminIndex::new(areas()?.into_iter().filter(|a| ingest::oa::ADMIN_LAYERS.contains(&a.placetype.as_str())).collect());
            // `push` cannot give an error to the readers: keep the first one, and stop the writes.
            let writer = || -> Result<_, Error> { Ok((places::Writer::create(out)?, None)) };
            let cities = ingest::postal_cities::PostalCities::load(&self.sources.join(&self.region).join("postal-cities"))?;
            eprintln!("postal cities: {:?}", cities.countries());
            let push = |(w, e): &mut (places::Writer, Option<Error>), mut p| {
                if e.is_none() {
                    cities.apply(&mut p);
                    *e = w.push(p).err().map(Error::from);
                }
            };
            let finish = |(w, e): (places::Writer, Option<Error>)| -> Result<[u64; 2], Error> { e.map_or_else(|| Ok(w.finish()?), Err) };
            // The Partitions are separate files: the `open` Sources and the `odbl` Sources execute at the same time.
            let open = || -> Result<u64, Error> {
                let mut w = writer()?;
                ingest::wof::read(&dbs, self.import_place)?.places.into_iter().for_each(|p| push(&mut w, p));
                let s = ingest::oa::read_files(&oa, &self.sources.join(&self.region).join("oa"), &oa_admin, |p| push(&mut w, p))?;
                eprintln!("oa {s:?}");
                if s.places == 0 && !oa.is_empty() {
                    return Err("the OA files have no address: the download is not complete".into());
                }
                Ok(finish(w)?[1])
            };
            let odbl = || -> Result<u64, Error> {
                let mut w = writer()?;
                // One polyline file for all the PBF files: the street gid is its line number.
                let mut lines = Vec::new();
                for pbf in &pbfs {
                    let s = ingest::osm::read(pbf, &self.out, &admin, |p| push(&mut w, p))?;
                    eprintln!("osm {s:?}");
                    ingest::osm::streets::write(pbf, &self.out, &mut lines)?;
                }
                let s = ingest::polylines::read(lines.as_slice(), &admin, |p| push(&mut w, p))?;
                eprintln!("streets {s:?}");
                Ok(finish(w)?[0])
            };
            let (open, odbl) = std::thread::scope(|s| {
                let open = s.spawn(open);
                let odbl = odbl();
                (open.join().unwrap_or_else(|_| Err("the read of WOF and OA stopped".into())), odbl)
            });
            eprintln!("Places: {} odbl, {} open", odbl?, open?);
            Ok(fs::write(out.join(ATTRIBUTION), ingest::license::attribution(&credits))?)
        })?;
        Ok(())
    }

    /// The Index and the Rescue Index of each Partition, then the Artifact.
    pub fn index(&self) -> Result<(), Error> {
        let places = self.out.join("places");
        if !places.exists() {
            return Err(format!("{} does not exist: execute geo ingest first", places.display()).into());
        }
        let dbs = self.files("wof", ".db")?;
        let names = ingest::wof::names(&dbs, self.import_place)?;
        let index = self.output("index", |out| {
            // The two Partitions are independent: build them at the same time.
            std::thread::scope(|s| {
                let tasks = PARTITIONS.map(|(family, name)| {
                    let places = &places;
                    s.spawn(move || partition(places, family, &out.join(name)))
                });
                tasks.into_iter().try_for_each(|t| t.join().unwrap_or_else(|_| Err("the build of an Index stopped".into())))
            })?;
            for (_, name) in PARTITIONS {
                let index = index::tantivy::Index::open_in_dir(out.join(name))?;
                rescue::build(&index.reader()?.searcher(), &index.schema(), &names, &out.join("rescue").join(name))?;
            }
            Ok(())
        })?;
        let osm_names = self.output("osm-names.bin", |out| {
            let mut areas = ingest::osm::names::Matcher::default();
            places::read(&places::file(&places, LicenseFamily::Open), LicenseFamily::Open, |p| areas.push(&p))?;
            let mut names = ingest::osm::names::Names::new();
            for pbf in &self.files("osm", ".osm.pbf")? {
                areas.read(pbf, &mut names)?;
            }
            eprintln!("osm names: {} areas, {} names", names.len(), names.values().map(|n| n.0.len()).sum::<usize>());
            Ok(fs::write(out, postcard::to_allocvec(&names)?)?)
        })?;
        let artifact = self.output(&format!("geo-{}-{}.tar", self.week, self.region), |out| {
            // `geo ingest` writes it after the License filter: Places with no filter cannot become an Artifact.
            let credits = fs::read(places.join(ATTRIBUTION)).map_err(|e| format!("{ATTRIBUTION} of {}: {e}", places.display()))?;
            let mut entries = vec![(ATTRIBUTION.to_owned(), Content::Bytes(credits))];
            for (_, name) in PARTITIONS {
                for (from, to) in [(name.to_owned(), format!("index/{name}")), (format!("rescue/{name}"), format!("rescue/{name}"))] {
                    for f in fs::read_dir(index.join(from))? {
                        let f = f?;
                        let file = f.file_name().into_string().map_err(|f| format!("{f:?} is not UTF-8"))?;
                        if !file.ends_with(".lock") {
                            entries.push((format!("{to}/{file}"), Content::File(f.path())));
                        }
                    }
                }
            }
            entries.extend(LIBPOSTAL.iter().map(|f| (format!("libpostal/{f}"), Content::File(self.sources.join("libpostal").join(f)))));
            let admin = AdminIndex::new(ingest::wof::admin_areas(&dbs, self.import_place)?);
            entries.push(("admin/areas.bin".into(), Content::Bytes(postcard::to_allocvec(admin.areas())?)));
            // Sorted: the same data must give the same Artifact. A `HashMap` has another order at each start.
            let names: BTreeMap<_, BTreeMap<_, _>> = names.iter().map(|(id, n)| (id, n.iter().collect())).collect();
            entries.push(("admin/names.bin".into(), Content::Bytes(postcard::to_allocvec(&names)?)));
            let [tokens, docs] = placeholder::Placeholder::build(&dbs, self.import_place)?.save()?;
            entries.push(("placeholder/tokens.sqlite3".into(), Content::Bytes(tokens)));
            entries.push(("placeholder/docs.bin".into(), Content::Bytes(docs)));
            entries.push(("osm/area-names.bin".into(), Content::File(osm_names)));
            let manifest = storage::pack(out, &self.week, entries)?;
            eprintln!("sha256 {}", manifest.sha256);
            Ok(())
        })?;
        println!("{}", artifact.display());
        Ok(())
    }
}

/// The Index of one Partition, from the Places table.
fn partition(places: &Path, family: LicenseFamily, dir: &Path) -> Result<(), Error> {
    fs::create_dir_all(dir)?;
    let (index, mut writer) = index::create(dir, &["default"])?;
    let schema = index.schema();
    // `exp` `e4`, `e4r`: the Places go to `docs.bin`, the Index keeps their reference.
    let mut docs = schema.get_field("doc_ref").ok().map(|f| Ok::<_, Error>((f, index::exp::DocsWriter::create(dir)?))).transpose()?;
    let (mut result, mut number): (Result<(), Error>, u64) = (Ok(()), 0);
    places::read(&places::file(places, family), family, |p| {
        if result.is_ok() {
            result = (|| {
                let mut d = index::document(&schema, &p, number);
                if let Some((f, w)) = &mut docs {
                    d.add_u64(*f, w.push(&index::exp::Bin::new(&p))?);
                }
                writer.add_document(d)?;
                number += 1;
                Ok(())
            })();
        }
    })?;
    result?;
    writer.commit()?;
    index::merge(&index, writer)?;
    if let Some((_, w)) = docs {
        w.finish()?;
        index::exp::install(&index, dir)?;
    }
    Ok(())
}

fn find(dir: &Path, extension: &str, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for f in fs::read_dir(dir)? {
        let path = f?.path();
        if path.is_dir() {
            find(&path, extension, files)?;
        } else if path.to_string_lossy().ends_with(extension) {
            files.push(path);
        }
    }
    Ok(())
}

fn is_week(w: &str) -> bool {
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    w.len() == 8 && w.is_ascii() && digits(&w[..4]) && &w[4..6] == "-W" && digits(&w[6..]) && ("01"..="53").contains(&&w[6..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weeks() {
        assert!(is_week("2026-W51"));
        assert!(["2026-W54", "2026-W00", "2026-51", "../../W01", "2026-W5é", ""].iter().all(|w| !is_week(w)));
    }

    #[test]
    fn an_output_is_complete_or_absent() {
        let out = std::env::temp_dir().join(format!("geo-build-{}", std::process::id()));
        fs::create_dir_all(&out).unwrap();
        let b = Build { week: "2026-W51".into(), import_place: &[], sources: out.clone(), region: "be".into(), _lock: File::create(out.join("lock")).unwrap(), out: out.clone() };
        let half = |p: &Path| -> Result<(), Error> { fs::create_dir(p)?; Err("stop".into()) };
        assert!(b.output("x", half).is_err());
        assert!(!out.join("x").exists());
        // The rest of the failed execution does not stop the next one.
        b.output("x", |p| Ok(fs::write(p, "full")?)).unwrap();
        b.output("x", |_| panic!("already done")).unwrap();
        assert_eq!(fs::read(out.join("x")).unwrap(), b"full");
        fs::remove_dir_all(out).unwrap();
    }
}
