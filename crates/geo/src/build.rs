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

/// The regions: `osm` has the Geofabrik extracts, `wof` the WOF files, `oa` a regular expression of the OA sources,
/// `nad` a state in the National Address Database of the USA, and `places`
/// the WOF ids. Without `places`, the region is all the countries of its WOF files. `tools/fetch.py` reads this file too.
const REGIONS: &str = include_str!("../regions.json");

/// The GTFS files with an open license (D164). `tools/fetch.py` downloads them.
const GTFS: &str = include_str!("../gtfs.json");

/// The days of a timetable, from the Monday of the Week.
#[cfg(feature = "transit")]
const TIMETABLE_DAYS: u32 = 90;

/// The Zones of the Router and their regions (`docs/architecture/routing.md` §3.2). `tools/zones.py` writes this file.
const ZONES: &str = include_str!("../zones.json");

#[derive(serde::Deserialize)]
struct Zone {
    regions: Vec<String>,
}

#[derive(serde::Deserialize)]
struct Region {
    wof: Vec<String>,
    #[serde(default)]
    places: Vec<i64>,
}

/// D87: the regions where `admin_level=8` in OSM is the commune.
const COMMUNES: [&str; 5] = ["be", "de", "fr", "lu", "nl"];

/// D96: the Tiles of the level 0 of a zone, in `sources/<zone>/`. Its PBF has a margin of 1° around them.
const CELLS: &str = "cells";

const PARTITIONS: [(LicenseFamily, &str); 2] = [(LicenseFamily::Odbl, "odbl"), (LicenseFamily::Open, "open")];

/// D84: a Source that loses more than this share of a layer in one Week is an incomplete download, not a change.
const MAX_LOSS: f64 = 0.1;
/// A smaller layer can change more.
const MIN_PLACES: u64 = 1000;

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

/// The version of the Valhalla tools: the one of the `valhalla` crate (`crates/server/Cargo.toml`).
const VALHALLA: &str = "3.9.3";

/// The credits of the Routing artifact.
const ROUTING_ATTRIBUTION: &str = "\
The routing graph and the time zones contain data of OpenStreetMap, © OpenStreetMap contributors, under the Open Database
License (ODbL) 1.0: https://www.openstreetmap.org/copyright
The time zones come from timezone-boundary-builder: https://github.com/evansiroky/timezone-boundary-builder
Valhalla (MIT) made the graph: https://github.com/valhalla/valhalla
";

/// The Styles of the Basemap, in French: Protomaps v4 with buildings in 3D. The other languages change only the field of the names.
const STYLES: [(&str, &str); 2] = [("light", include_str!("../basemap/light.json")), ("dark", include_str!("../basemap/dark.json"))];
const STYLE_LANGUAGES: [&str; 4] = ["fr", "de", "it", "en"];

/// The credits of the Basemap artifact (`docs/architecture/basemap.md` §6.1).
const BASEMAP_ATTRIBUTION: &str = "\
The Map tiles contain data of OpenStreetMap, © OpenStreetMap contributors, under the Open Database License (ODbL) 1.0:
https://www.openstreetmap.org/copyright
Protomaps made the Map tiles, the design of the styles (CC0) and their code (BSD-3-Clause): https://github.com/protomaps/basemaps
The layer `landcover` comes from ESA WorldCover (CC-BY-4.0): https://esa-worldcover.org
The layers of the small zooms come from Natural Earth (public domain): https://www.naturalearthdata.com
The fonts are Noto Sans, under the SIL Open Font License 1.1: https://github.com/notofonts
The icons come from https://github.com/protomaps/basemaps-assets (MIT)
";

pub struct Build {
    week: String,
    /// The WOF ids of `REGIONS`.
    places: Vec<i64>,
    /// `<PNEX_ATLAS_WORK>/sources`: `<region>/osm/*.osm.pbf`, `<region>/oa/**/*.geojson` (optional), `<region>/wof/*.db`,
    /// `<region>/postal-cities/*.tsv` (optional), `libpostal/` (optional) and `openaddresses/**/*.json` (the OA catalogue).
    sources: PathBuf,
    region: String,
    out: PathBuf,
    /// Two Builds of the same Week must not write at the same time. The system releases it at the end of the process.
    _lock: File,
}

/// D110: the Groups of the Geocoder and their regions.
pub fn groups() -> BTreeMap<String, Vec<String>> {
    serde_json::from_str(include_str!("../groups.json")).expect("groups.json")
}

fn regions() -> BTreeMap<String, Region> {
    serde_json::from_str(REGIONS).expect("regions.json is correct")
}

/// The Channels of the public files (`docs/architecture/distribution.md` §3.4).
const CHANNELS: &str = "https://github.com/Pnex/pnex-atlas/releases/download/channels";

/// The URLs for `value`, a list of URLs and names. A name is a region, a country in one region or more, or `world` (D102).
/// The Router reads one region, or Zones: with several regions, each one gives its Zones.
pub fn locations(service: &str, value: &str) -> Result<String, Error> {
    let regions = regions();
    let mut found: Vec<String> = Vec::new();
    for word in value.split_whitespace() {
        let names = match word {
            url if url.contains("://") => {
                found.push(url.into());
                continue;
            }
            // D110: the Groups have all the regions.
            "world" if service == "geo" => groups().keys().map(|g| format!("group-{g}")).chain(["areas-world".into()]).collect(),
            // D164: few regions have a timetable.
            "world" if service == "transit" => serde_json::from_str::<BTreeMap<String, serde_json::Value>>(GTFS)?.into_keys().collect(),
            "world" => regions.keys().cloned().collect(),
            // A zone of the Router (D96), a Group and its areas (D110).
            name if regions.contains_key(name) || ["zone-", "group-", "areas-"].iter().any(|p| name.starts_with(p)) => vec![name.to_owned()],
            country => regions.iter().filter(|r| r.1.wof.iter().any(|w| w == country)).map(|r| r.0.clone()).collect(),
        };
        if names.is_empty() {
            return Err(format!("{word:?} is not a URL, a region or a country, known regions: {}", regions.into_keys().collect::<Vec<_>>().join(", ")).into());
        }
        found.extend(names);
    }
    let unique = |mut names: Vec<String>| {
        let mut seen = std::collections::HashSet::new();
        names.retain(|n| seen.insert(n.clone()));
        names
    };
    found = unique(found);
    if service == "valhalla" && found.len() > 1 {
        let zones: BTreeMap<String, Zone> = serde_json::from_str(ZONES)?;
        let mut all = Vec::new();
        for name in found {
            if name.contains("://") || name.starts_with("zone-") {
                all.push(name);
                continue;
            }
            let before = all.len();
            all.extend(zones.iter().filter(|z| z.1.regions.contains(&name)).map(|z| z.0.clone()));
            if all.len() == before {
                return Err(format!("the Router reads several regions from their Zones, and {name:?} has no Zone: give this region alone").into());
            }
        }
        found = unique(all);
    }
    // The copy of the public files on the Bucket of the operator (`tools/mirror.py`).
    let channels = std::env::var("PNEX_ATLAS_CHANNELS").ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| CHANNELS.into());
    let channels = channels.trim().trim_end_matches('/');
    Ok(found.into_iter().map(|n| if n.contains("://") { n } else { format!("{channels}/{service}-{n}.json") }).collect::<Vec<_>>().join(" "))
}

impl Build {
    /// `importPlace` of Pelias: only these WOF places and their descendants. A record with no country is not in the region.
    fn import_place(&self, dbs: &[PathBuf]) -> Result<Vec<i64>, Error> {
        let places = if self.places.is_empty() { ingest::wof::countries(dbs)? } else { self.places.clone() };
        if places.is_empty() {
            return Err(format!("the WOF files of {} have no country: write `places` in regions.json", self.region).into());
        }
        Ok(places)
    }

    /// `PNEX_ATLAS_WORK` is the local folder of the Build (default `work`).
    pub fn new(week: &str, region: &str) -> Result<Build, Error> {
        if !is_week(week) {
            return Err(format!("{week:?} is not an ISO week, for example 2026-W51").into());
        }
        // The Valhalla tools execute in another folder.
        let work = std::path::absolute(std::env::var_os("PNEX_ATLAS_WORK").unwrap_or("work".into()))?;
        let places = match regions().remove(region) {
            Some(r) => r.places,
            // A zone of the Router (D96).
            None if region.starts_with("zone-") && !region.contains('/') && work.join("sources").join(region).join(CELLS).exists() => Vec::new(),
            None => return Err(format!("unknown region {region:?}, known: {}", regions().into_keys().collect::<Vec<_>>().join(", ")).into()),
        };
        let out = work.join(format!("{week}-{region}"));
        fs::create_dir_all(&out)?;
        let lock = File::create(out.join("lock"))?;
        lock.try_lock().map_err(|e| format!("another Build of {week} {region} executes: {e}"))?;
        Ok(Build { week: week.into(), places, sources: work.join("sources"), region: region.into(), out, _lock: lock })
    }

    pub fn publish(&self) -> Result<(), Error> {
        let var = |name: &str| std::env::var(name).map_err(|_| format!("{name} is not set (docs/architecture/distribution.md §6)"));
        crate::publish::publish(&self.out, &self.week, &self.region, &var("PNEX_ATLAS_BUCKET")?, &var("PNEX_ATLAS_PUBLIC_URL")?)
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
            // D180: the Places of the operator.
            let csv = if self.sources.join(&self.region).join("csv").exists() { self.files("csv", ".csv")? } else { Vec::new() };
            let (pbfs, dbs) = (self.files("osm", ".osm.pbf")?, self.files("wof", ".db")?);
            let areas = || ingest::wof::admin_areas(&dbs, &self.import_place(&dbs)?);
            let admin = AdminIndex::new(areas()?);
            let oa_admin = AdminIndex::new(areas()?.into_iter().filter(|a| ingest::oa::ADMIN_LAYERS.contains(&a.placetype.as_str())).collect());
            // `push` cannot give an error to the readers: keep the first one, and stop the writes.
            let writer = || -> Result<_, Error> { Ok((places::Writer::create(out)?, None)) };
            let wof = ingest::wof::read(&dbs, &self.import_place(&dbs)?)?.places;
            let mut towns = ingest::osm::names::Matcher::default();
            wof.iter().for_each(|p| towns.push(p));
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
                wof.into_iter().for_each(|p| push(&mut w, p));
                let s = ingest::oa::read_files(&oa, &self.sources.join(&self.region).join("oa"), &oa_admin, |p| push(&mut w, p))?;
                eprintln!("oa {s:?}");
                if s.places == 0 && !oa.is_empty() {
                    return Err("the OA files have no address: the download is not complete".into());
                }
                if !csv.is_empty() {
                    eprintln!("csv {:?}", ingest::csv::read_files(&csv, &admin, |p| push(&mut w, p))?);
                }
                Ok(finish(w)?[1])
            };
            let odbl = || -> Result<u64, Error> {
                let mut w = writer()?;
                // One polyline file for all the PBF files, with the way id of each line.
                let (mut lines, mut ways) = (Vec::new(), Vec::new());
                for pbf in &pbfs {
                    let s = ingest::osm::read(pbf, &self.out, &admin, |p| push(&mut w, p))?;
                    eprintln!("osm {s:?}");
                    ways.extend(ingest::osm::streets::write(pbf, &self.out, &mut lines)?);
                    eprintln!("osm towns that WOF does not have: {}", towns.missing(pbf, &admin, |p| push(&mut w, p))?);
                }
                let s = ingest::polylines::read(lines.as_slice(), &admin, |n| format!("way/{}", ways[n]), |p| push(&mut w, p))?;
                eprintln!("streets {s:?}");
                Ok(finish(w)?[0])
            };
            let (open, odbl) = std::thread::scope(|s| {
                let open = s.spawn(open);
                let odbl = odbl();
                (open.join().unwrap_or_else(|_| Err("the read of WOF and OA stopped".into())), odbl)
            });
            eprintln!("Places: {} odbl, {} open", odbl?, open?);
            let own = if csv.is_empty() { "" } else { ingest::csv::CREDIT };
            fs::write(out.join(ATTRIBUTION), ingest::license::attribution(&credits) + own)?;
            self.compare(out)
        })?;
        Ok(())
    }

    /// Compares the new Places table with the one of the last Week of this region, if it is in the work folder.
    fn compare(&self, new: &Path) -> Result<(), Error> {
        let Some(last) = last_week(self.out.parent().unwrap_or(Path::new(".")), &self.week, &self.region)? else {
            eprintln!("no earlier Week of {} to compare with", self.region);
            return Ok(());
        };
        let lost = losses(&places::counts(&last)?, &places::counts(new)?);
        if lost.is_empty() {
            return Ok(());
        }
        let text = format!("fewer Places than in {}: {}", last.display(), lost.join(", "));
        if std::env::var_os("PNEX_ATLAS_ACCEPT_LOSS").is_some() {
            eprintln!("{text}");
            return Ok(());
        }
        Err(format!("{text}. Check the Sources. If the loss is correct, set PNEX_ATLAS_ACCEPT_LOSS=1").into())
    }

    /// The Routing artifact: the Valhalla tools make the Tile extract (`docs/architecture/routing.md` §3.1).
    pub fn route(&self) -> Result<(), Error> {
        let artifact = self.output(&format!("valhalla-{}-{}.tar", self.week, self.region), |out| {
            let version = tool("valhalla_build_tiles", ["--version"], None)?;
            if !String::from_utf8_lossy(&version).split_whitespace().any(|w| w.trim_start_matches('v').split('-').next() == Some(VALHALLA)) {
                return Err(format!("the Valhalla tools must have the version {VALHALLA}: {}", String::from_utf8_lossy(&version).trim()).into());
            }
            let pbfs = self.files("osm", ".osm.pbf")?;
            let cells = self.sources.join(&self.region).join(CELLS);
            let cells =
                if cells.exists() { Some(fs::read_to_string(cells)?.split_whitespace().map(str::parse).collect::<Result<Vec<u32>, _>>()?) } else { None };
            let extract = self.output("tiles.tar", |extract| {
                // The Tiles, `admins.sqlite`, `timezones.sqlite` and the temporary files.
                let dir = self.out.join("valhalla-tiles");
                if dir.exists() {
                    fs::remove_dir_all(&dir)?;
                }
                fs::create_dir_all(&dir)?;
                let (config, timezones) = (dir.join("valhalla.json"), dir.join("timezones.sqlite"));
                let paths =
                    [("tile-dir", dir.join("tiles")), ("tile-extract", extract.into()), ("timezone", timezones.clone()), ("admin", dir.join("admins.sqlite"))];
                let options = paths.iter().flat_map(|(k, v)| [format!("--mjolnir-{k}").into(), v.clone().into_os_string()]);
                fs::write(&config, tool("valhalla_build_config", options, None)?)?;
                fs::write(&timezones, tool("valhalla_build_timezones", [""; 0], Some(&dir))?)?;
                let with = |files: &[PathBuf]| ["-c".into(), config.clone()].into_iter().chain(files.iter().cloned()).collect::<Vec<_>>();
                for (name, args) in [("valhalla_build_admins", with(&pbfs)), ("valhalla_build_tiles", with(&pbfs)), ("valhalla_build_extract", with(&[]))] {
                    let t = Instant::now();
                    if let (Some(cells), "valhalla_build_extract") = (&cells, name) {
                        let joints = tiles::cut(&dir.join("tiles"), cells)?;
                        eprintln!("{joints}");
                        fs::write(self.out.join("joints.bin"), postcard::to_allocvec(&joints)?)?;
                    }
                    tool(name, args, Some(&dir))?;
                    eprintln!("{name}: {:.0?}", t.elapsed());
                }
                Ok(fs::remove_dir_all(&dir)?)
            })?;
            // D142: not the default, because the public version 0.2.25 does not read these files.
            let tiles = if std::env::var_os("PNEX_ATLAS_PACKED_TILES").is_some() { Content::Packed(extract) } else { Content::Moved(extract) };
            let mut entries = vec![(ATTRIBUTION.to_owned(), Content::Bytes(ROUTING_ATTRIBUTION.into())), ("tiles/tiles.tar".to_owned(), tiles)];
            if cells.is_some() {
                entries.push(("joints.bin".into(), Content::Bytes(fs::read(self.out.join("joints.bin"))?)));
            }
            eprintln!("sha256 {}", storage::pack(out, &self.week, entries)?.sha256);
            Ok(())
        })?;
        println!("{}", artifact.display());
        Ok(())
    }

    /// The Basemap artifact: the PMTiles file of the region, with the Styles, the Glyphs and the Sprites that all the regions use.
    /// A region with no `basemap/` folder gives an Artifact with no Map tiles, for an operator who has a PMTiles file.
    pub fn basemap(&self) -> Result<(), Error> {
        let artifact = self.output(&format!("basemap-{}-{}.tar", self.week, self.region), |out| {
            let assets = self.sources.join("basemap");
            let mut entries = vec![(ATTRIBUTION.to_owned(), Content::Bytes(BASEMAP_ATTRIBUTION.into()))];
            if self.sources.join(&self.region).join("basemap").exists() {
                let maps = self.files("basemap", ".pmtiles")?;
                let [map] = &maps[..] else { return Err(format!("{} PMTiles files for {}, not one", maps.len(), self.region).into()) };
                entries.push((storage::pmtiles::MAP.to_owned(), Content::File(map.clone())));
            } else {
                eprintln!("no PMTiles file for {}: the Artifact has only the styles, the fonts and the icons", self.region);
            }
            for (theme, style) in STYLES {
                entries.extend(STYLE_LANGUAGES.map(|l| {
                    (
                        format!("styles/{theme}-{l}.json"),
                        Content::Bytes(style.replace("name:fr", &format!("name:{l}")).replace("(fr)", &format!("({l})")).into()),
                    )
                }));
            }
            for folder in ["fonts", "sprites"] {
                let mut files = Vec::new();
                find(&assets.join(folder), "", &mut files).map_err(|e| format!("{}: {e}", assets.join(folder).display()))?;
                if files.is_empty() {
                    return Err(format!("no file in {}", assets.join(folder).display()).into());
                }
                for f in files {
                    let name = f.strip_prefix(&assets)?.to_str().ok_or_else(|| format!("{} is not UTF-8", f.display()))?.to_owned();
                    entries.push((name, Content::File(f)));
                }
            }
            eprintln!("sha256 {}", storage::pack(out, &self.week, entries)?.sha256);
            Ok(())
        })?;
        println!("{}", artifact.display());
        Ok(())
    }

    /// D164: the timetable of the GTFS files, then the Artifact of the Transit Service.
    #[cfg(feature = "transit")]
    pub fn transit(&self) -> Result<(), Error> {
        let known: BTreeMap<String, Vec<serde_json::Value>> = serde_json::from_str(GTFS)?;
        let known = known.get(&self.region).map(Vec::as_slice).unwrap_or_default();
        let mut files = Vec::new();
        let mut credits = String::from("The timetables of the public transport come from these files:\n");
        for path in self.files("gtfs", ".zip")? {
            let tag = path.file_stem().and_then(|s| s.to_str()).ok_or_else(|| format!("{} is not UTF-8", path.display()))?.to_owned();
            credits += &match known.iter().find(|k| k["tag"] == *tag) {
                Some(k) => {
                    let text = |name: &str| k[name].as_str().unwrap_or_default();
                    format!("- {tag}: {}, {}, {}\n", text("credit"), text("license"), text("page"))
                }
                None => format!("- {tag}: a file that the operator of this server added\n"),
            };
            files.push((tag, path.to_str().ok_or("the path is not UTF-8")?.to_owned()));
        }
        credits += "nigiri (MIT) made the timetable: https://github.com/motis-project/nigiri\n";
        let (y, m, d) = transit::date(monday(&self.week).ok_or("the Week is not correct")?);
        let timetable = self.output("timetable.bin", |out| {
            // A file with no time zone is not valid GTFS: UTC only keeps the Build from an error.
            let built = transit::build(&files, &format!("{y:04}-{m:02}-{d:02}"), TIMETABLE_DAYS, "Etc/UTC", out, &self.out.join("lines.bin"))?;
            eprintln!("{} stops, {} trips", built["stops"], built["trips"]);
            let old: Vec<&str> = files.iter().enumerate().filter(|(i, _)| built["active"][*i] == 0).map(|(_, f)| f.0.as_str()).collect();
            if old.len() == files.len() {
                return Err("no GTFS file has a trip in the days of the timetable: their calendars are not correct for this Week".into());
            }
            // An annotation of GitHub.
            old.iter().for_each(|tag| eprintln!("::warning::{tag}: no trip in the days of the timetable"));
            Ok(())
        })?;
        let artifact = self.output(&format!("transit-{}-{}.tar", self.week, self.region), |out| {
            let tags: Vec<&String> = files.iter().map(|f| &f.0).collect();
            let entries = vec![
                (ATTRIBUTION.to_owned(), Content::Bytes(credits.into())),
                ("timetable/sources.json".to_owned(), Content::Bytes(serde_json::to_vec(&tags)?)),
                ("timetable/timetable.bin".to_owned(), Content::File(timetable)),
                ("timetable/lines.bin".to_owned(), Content::File(self.out.join("lines.bin"))),
            ];
            eprintln!("sha256 {}", storage::pack(out, &self.week, entries)?.sha256);
            Ok(())
        })?;
        println!("{}", artifact.display());
        Ok(())
    }

    #[cfg(not(feature = "transit"))]
    pub fn transit(&self) -> Result<(), Error> {
        Err("this binary does not have the cargo feature `transit`".into())
    }

    /// The Index and the Rescue Index of each Partition, then the Artifact.
    pub fn index(&self) -> Result<(), Error> {
        let name = format!("geo-{}-{}.tar", self.week, self.region);
        if self.out.join(&name).exists() {
            eprintln!("{name}: already done");
            println!("{}", self.out.join(&name).display());
            return Ok(());
        }
        let places = self.out.join("places");
        if !places.exists() {
            return Err(format!("{} does not exist: execute geo ingest first", places.display()).into());
        }
        let dbs = self.files("wof", ".db")?;
        let names = ingest::wof::names(&dbs, &self.import_place(&dbs)?)?;
        let index = self.output("index", |out| {
            // The two Partitions are independent: build them at the same time.
            std::thread::scope(|s| {
                let tasks = PARTITIONS.map(|(family, name)| {
                    let places = &places;
                    s.spawn(move || partition(&out.join(name), |push| Ok(places::read(&places::file(places, family), family, push).map(|_| ())?)))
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
                if COMMUNES.contains(&self.region.as_str()) {
                    let merged = ingest::osm::communes::read(pbf, &self.out, &areas, &mut names)?;
                    eprintln!("communes that WOF does not have: {} {:?}", merged.len(), &merged[..merged.len().min(20)]);
                }
            }
            eprintln!("osm names: {} areas, {} names", names.len(), names.values().map(|n| n.0.len()).sum::<usize>());
            Ok(fs::write(out, postcard::to_allocvec(&names)?)?)
        })?;
        let artifact = self.output(&name, |out| {
            // `geo ingest` writes it after the License filter: Places with no filter cannot become an Artifact.
            let credits = fs::read(places.join(ATTRIBUTION)).map_err(|e| format!("{ATTRIBUTION} of {}: {e}", places.display()))?;
            // `pack` deletes the files of the Index. With this name, the next `geo index` after a stop makes a new Index.
            let packed = self.out.join("index.tmp");
            fs::rename(&index, &packed)?;
            let mut entries = vec![(ATTRIBUTION.to_owned(), Content::Bytes(credits))];
            for (_, name) in PARTITIONS {
                for (from, to) in [(name.to_owned(), format!("index/{name}")), (format!("rescue/{name}"), format!("rescue/{name}"))] {
                    for f in fs::read_dir(packed.join(from))? {
                        let f = f?;
                        let file = f.file_name().into_string().map_err(|f| format!("{f:?} is not UTF-8"))?;
                        if !file.ends_with(".lock") {
                            entries.push((format!("{to}/{file}"), Content::Moved(f.path())));
                        }
                    }
                }
            }
            // D94: without this folder, the server downloads the model.
            let libpostal = self.sources.join("libpostal");
            if libpostal.exists() {
                entries.extend(LIBPOSTAL.iter().map(|f| (format!("libpostal/{f}"), Content::File(libpostal.join(f)))));
            }
            let admin = AdminIndex::new(ingest::wof::admin_areas(&dbs, &self.import_place(&dbs)?)?);
            entries.push(("admin/areas.bin".into(), Content::Bytes(postcard::to_allocvec(admin.areas())?)));
            // Sorted: the same data must give the same Artifact. A `HashMap` has another order at each start.
            let names: BTreeMap<_, BTreeMap<_, _>> = names.iter().map(|(id, n)| (id, n.iter().collect())).collect();
            entries.push(("admin/names.bin".into(), Content::Bytes(postcard::to_allocvec(&names)?)));
            let [tokens, docs] = placeholder::Placeholder::build(&dbs, &self.import_place(&dbs)?)?.save()?;
            entries.push(("placeholder/tokens.sqlite3".into(), Content::Bytes(tokens)));
            entries.push(("placeholder/docs.bin".into(), Content::Bytes(docs)));
            entries.push(("osm/area-names.bin".into(), Content::File(osm_names)));
            let manifest = storage::pack(out, &self.week, entries)?;
            fs::remove_dir_all(&packed)?;
            eprintln!("sha256 {}", manifest.sha256);
            Ok(())
        })?;
        println!("{}", artifact.display());
        Ok(())
    }
}

/// Executes a Valhalla tool and gives its standard output.
fn tool<A: AsRef<std::ffi::OsStr>>(name: &str, args: impl IntoIterator<Item = A>, dir: Option<&Path>) -> Result<Vec<u8>, Error> {
    let mut command = std::process::Command::new(name);
    command.args(args);
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    let out = command.output().map_err(|e| format!("{name}: {e}. The Valhalla tools {VALHALLA} must be in the PATH"))?;
    if !out.status.success() {
        let text = [out.stdout, out.stderr].map(|b| String::from_utf8_lossy(&b).into_owned()).concat();
        let last: Vec<_> = text.lines().rev().take(10).collect();
        return Err(format!("{name}: {}\n{}", out.status, last.into_iter().rev().collect::<Vec<_>>().join("\n")).into());
    }
    Ok(out.stdout)
}

/// The Places table of the last Week of `region` before `week`.
fn last_week(work: &Path, week: &str, region: &str) -> std::io::Result<Option<PathBuf>> {
    let mut last: Option<(String, PathBuf)> = None;
    for f in fs::read_dir(work)? {
        let f = f?;
        let name = f.file_name().to_string_lossy().into_owned();
        let Some(w) = name.strip_suffix(region).and_then(|n| n.strip_suffix('-')).filter(|w| is_week(w) && *w < week) else { continue };
        if f.path().join("places").exists() && last.as_ref().is_none_or(|(l, _)| w > l.as_str()) {
            last = Some((w.to_owned(), f.path().join("places")));
        }
    }
    Ok(last.map(|l| l.1))
}

/// The layers of a Source that lose more than `MAX_LOSS` of their Places.
fn losses(old: &BTreeMap<String, u64>, new: &BTreeMap<String, u64>) -> Vec<String> {
    let lost = old.iter().map(|(k, o)| (k, *o, new.get(k).copied().unwrap_or(0)));
    lost.filter(|(_, o, n)| *o >= MIN_PLACES && (*n as f64) < *o as f64 * (1.0 - MAX_LOSS)).map(|(k, o, n)| format!("{k} {o} -> {n}")).collect()
}

/// The Index of one Partition, from the Places that `read` gives.
pub fn partition(dir: &Path, read: impl FnOnce(&mut dyn FnMut(model::Place)) -> Result<(), Error>) -> Result<(), Error> {
    fs::create_dir_all(dir)?;
    let (index, mut writer) = index::create(dir, &["default", "en"])?;
    let schema = index.schema();
    let (mut result, mut number): (Result<(), Error>, u64) = (Ok(()), 0);
    read(&mut |p| {
        if result.is_ok() {
            result = (|| {
                writer.add_document(index::document(&schema, &p, number))?;
                number += 1;
                Ok(())
            })();
        }
    })?;
    result?;
    writer.commit()?;
    index::merge(&index, writer)?;
    Ok(())
}

pub fn find(dir: &Path, extension: &str, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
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

/// The Monday of a Week, in days from 1970-01-01. The week 1 has the 4th of January.
#[cfg(feature = "transit")]
fn monday(week: &str) -> Option<i64> {
    let (year, number) = week.split_once("-W")?;
    let fourth = transit::days(year.parse().ok()?, 1, 4);
    // 1970-01-01 was a Thursday.
    Some(fourth - (fourth + 3).rem_euclid(7) + 7 * (number.parse::<i64>().ok()? - 1))
}

pub fn is_week(w: &str) -> bool {
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    w.len() == 8 && w.is_ascii() && digits(&w[..4]) && &w[4..6] == "-W" && digits(&w[6..]) && ("01"..="53").contains(&&w[6..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_of_the_regions() {
        let of = |v: &str| locations("geo", v).map(|u| u.replace(&format!("{CHANNELS}/geo-"), "").replace(".json", ""));
        assert_eq!(of("fr file:///a.tar  be").unwrap(), "fr file:///a.tar be");
        // Qatar and Kuwait are in one region, Saint Martin is in another one, and the USA has a region for each state.
        assert_eq!(of("qa kw mf").unwrap(), "gcc caribbean");
        let usa = of("us").unwrap();
        assert!(usa.contains("us-tx us-ut") && usa.starts_with("pr us-ak"), "{usa}");
        assert!(of("world").unwrap().starts_with("group-america ") && of("world").unwrap().ends_with(" areas-world"));
        // Each region is in one Group.
        let mut all: Vec<_> = groups().into_values().flatten().collect();
        all.sort();
        assert_eq!(all, regions().into_keys().collect::<Vec<_>>());
        assert!(of("fr nowhere").is_err());
    }

    #[test]
    fn several_regions_of_the_router_are_zones() {
        let of = |v: &str| locations("valhalla", v).map(|u| u.replace(&format!("{CHANNELS}/valhalla-"), "").replace(".json", ""));
        assert_eq!(locations("transit", "world").unwrap(), locations("transit", "fr lu").unwrap());
        assert_eq!(of("lu lu").unwrap(), "lu");
        assert_eq!(of("us-ny").unwrap(), "us-ny");
        // Two regions can have the same Zone.
        assert_eq!(of("lu mc").unwrap(), "zone-3106 zone-3196 zone-2837");
        assert_eq!(of("lu ch").unwrap().matches("zone-3106").count(), 1);
        assert_eq!(of("zone-3106 file:///a.tar").unwrap(), "zone-3106 file:///a.tar");
        assert!(of("lu us-ny").unwrap().starts_with("zone-3106 zone-3196 "));
        assert!(of("world").unwrap().split(' ').all(|z| z.starts_with("zone-")));
        let zones: BTreeMap<String, Zone> = serde_json::from_str(ZONES).unwrap();
        assert!(zones.values().all(|z| z.regions.iter().all(|r| regions().contains_key(r))));
    }

    #[test]
    fn each_region_has_its_sources() {
        let all: BTreeMap<String, serde_json::Value> = serde_json::from_str(REGIONS).unwrap();
        assert_eq!(all.len(), regions().len());
        for (name, r) in &all {
            for key in ["osm", "wof"] {
                assert!(r[key].as_array().is_some_and(|a| !a.is_empty()), "{name}: no {key}");
            }
            assert!(r["oa"].is_string(), "{name}: no oa");
            // The file `us` has all the states: without its id, a state is all the country.
            assert!(!r["wof"].as_array().unwrap().contains(&"us".into()) || r["places"].is_array(), "{name}: no places");
        }
        assert_eq!(regions()["us-tx"].places, [85688753]);
    }

    #[test]
    fn a_large_loss_stops_the_build() {
        let counts = |address: u64, venue: u64, small: u64| {
            BTreeMap::from([("oa:address", address), ("osm:venue", venue), ("wof:region", small)].map(|(k, n)| (k.to_owned(), n)))
        };
        let old = counts(100_000, 5_000, 12);
        assert!(losses(&old, &counts(90_000, 9_000, 0)).is_empty());
        assert_eq!(losses(&old, &counts(89_999, 5_000, 12)), ["oa:address 100000 -> 89999"]);
        assert_eq!(losses(&old, &BTreeMap::new()).len(), 2);
    }

    #[test]
    fn the_last_week_of_the_region() {
        let work = tempfile::tempdir().unwrap();
        for d in ["2026-W49-be/places", "2026-W50-be/places", "2026-W51-be", "2026-W52-be/places", "2026-W51-us-be/places", "2026-W51-fr/places"] {
            fs::create_dir_all(work.path().join(d)).unwrap();
        }
        assert_eq!(last_week(work.path(), "2026-W52", "be").unwrap(), Some(work.path().join("2026-W50-be/places")));
        assert_eq!(last_week(work.path(), "2026-W49", "be").unwrap(), None);
    }

    #[test]
    #[cfg(feature = "transit")]
    fn the_monday_of_a_week() {
        for (week, date) in [("2027-W01", (2027, 1, 4)), ("2026-W53", (2026, 12, 28)), ("2026-W01", (2025, 12, 29))] {
            assert_eq!(monday(week).map(transit::date), Some(date));
        }
    }

    #[test]
    fn weeks() {
        assert!(is_week("2026-W51"));
        assert!(["2026-W54", "2026-W00", "2026-51", "../../W01", "2026-W5é", ""].iter().all(|w| !is_week(w)));
    }

    #[test]
    fn the_basemap_artifact() {
        let work = tempfile::tempdir().unwrap();
        let sources = work.path().join("sources");
        let b = Build {
            week: "2026-W52".into(),
            places: vec![],
            sources: sources.clone(),
            region: "be".into(),
            _lock: File::create(work.path().join("lock")).unwrap(),
            out: work.path().into(),
        };
        let put = |name: &str| {
            fs::create_dir_all(sources.join(name).parent().unwrap()).unwrap();
            fs::write(sources.join(name), name).unwrap();
        };
        put("be/basemap/20261221.pmtiles");
        put("basemap/fonts/Noto Sans Regular/0-255.pbf");
        assert!(b.basemap().unwrap_err().to_string().contains("sprites"));
        put("basemap/sprites/light@2x.png");
        b.basemap().unwrap();
        let artifact = storage::Artifact::open(&format!("file://{}/basemap-2026-W52-be.tar", work.path().display()), &work.path().join("cache")).unwrap();
        let names: Vec<_> = artifact.manifest.entries.keys().map(String::as_str).collect();
        assert_eq!(names[..3], ["ATTRIBUTION.md", "fonts/Noto Sans Regular/0-255.pbf", "sprites/light@2x.png"]);
        assert_eq!((names.len(), names[11]), (12, "tiles/map.pmtiles"));
        for (theme, lang) in STYLES.iter().flat_map(|(t, _)| STYLE_LANGUAGES.map(|l| (t, l))) {
            let style = String::from_utf8(artifact.bytes(&format!("styles/{theme}-{lang}.json")).unwrap()).unwrap();
            // No URL of another server.
            assert!(serde_json::from_str::<serde_json::Value>(&style).is_ok() && style.contains(&format!("\"name:{lang}\"")) && !style.contains("http"));
            assert!(["glyphs", "sprite", "url"].iter().all(|k| style.contains(&format!("\"{k}\": \"basemap://"))));
        }

        // With no PMTiles file, the Artifact has the other files.
        drop(artifact);
        fs::remove_file(work.path().join("basemap-2026-W52-be.tar")).unwrap();
        fs::remove_file(sources.join("be/basemap/20261221.pmtiles")).unwrap();
        assert!(b.basemap().is_err());
        fs::remove_dir(sources.join("be/basemap")).unwrap();
        b.basemap().unwrap();
    }

    #[test]
    fn an_output_is_complete_or_absent() {
        let out = std::env::temp_dir().join(format!("geo-build-{}", std::process::id()));
        fs::create_dir_all(&out).unwrap();
        let b = Build {
            week: "2026-W51".into(),
            places: vec![],
            sources: out.clone(),
            region: "be".into(),
            _lock: File::create(out.join("lock")).unwrap(),
            out: out.clone(),
        };
        let half = |p: &Path| -> Result<(), Error> {
            fs::create_dir(p)?;
            Err("stop".into())
        };
        assert!(b.output("x", half).is_err());
        assert!(!out.join("x").exists());
        // The rest of the failed execution does not stop the next one.
        b.output("x", |p| Ok(fs::write(p, "full")?)).unwrap();
        b.output("x", |_| panic!("already done")).unwrap();
        assert_eq!(fs::read(out.join("x")).unwrap(), b"full");
        fs::remove_dir_all(out).unwrap();
    }
}
