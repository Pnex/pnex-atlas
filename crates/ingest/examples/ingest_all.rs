//! Writes the Places table of all the Sources, as `geo ingest` will do, then reads it back.
//! With `NO_WRITE=1`, it reads the Sources only (the read back then fails: no table).
//! Usage: ingest_all <out dir> <file.osm.pbf,file.osm.pbf,...> <oa dir> <file,file,...> <importPlace,importPlace,... 0 = all> <wof.db>...

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use admin::AdminIndex;
use model::LicenseFamily;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [out, pbfs, oa_dir, oa_files, place, dbs @ ..] = args.as_slice() else { panic!("see usage") };
    let import_place: Vec<i64> = place.split(',').map(|id| id.parse().expect("importPlace")).filter(|&id| id != 0).collect();
    // NO_WRITE=1: the Sources only, to measure them without the compression.
    let write = std::env::var_os("NO_WRITE").is_none();
    let t = Instant::now();
    let lap = |what: &str| eprintln!("{what}: {:.0?}", t.elapsed());
    let areas = || ingest::wof::admin_areas(dbs, &import_place).expect("read WOF");
    let index = AdminIndex::new(areas());
    let oa_index = AdminIndex::new(areas().into_iter().filter(|a| ingest::oa::ADMIN_LAYERS.contains(&a.placetype.as_str())).collect());
    lap("admin index");

    // The Partitions are separate files: the `open` Sources and the `odbl` Sources execute at the same time.
    let (open, odbl) = std::thread::scope(|s| {
        let open = s.spawn(|| {
            let mut w = places::Writer::create(Path::new(out)).expect("create table");
            let mut push = |p| if write { w.push(p).expect("write Place") };
            ingest::wof::read(dbs, &import_place).expect("read WOF").places.into_iter().for_each(&mut push);
            lap("wof");
            let files: Vec<_> = oa_files.split(',').map(|f| Path::new(oa_dir).join(f)).collect();
            let files: Vec<&Path> = files.iter().map(|f| f.as_path()).collect();
            let s = ingest::oa::read_files(&files, Path::new(oa_dir), &oa_index, &mut push).expect("read OA");
            lap(&format!("oa {s:?}"));
            let n = w.finish().expect("close table");
            lap("open written");
            n
        });
        let odbl = s.spawn(|| {
            let mut w = places::Writer::create(Path::new(out)).expect("create table");
            let mut push = |p| if write { w.push(p).expect("write Place") };
            // One polyline file for all the PBF files: the street gid is its line number.
            let mut lines = Vec::new();
            for pbf in pbfs.split(',').map(Path::new) {
                let s = ingest::osm::read(pbf, &index, &mut push).expect("read OSM");
                lap(&format!("osm {s:?}"));
                ingest::osm::streets::write(pbf, &mut lines).expect("streets");
            }
            let s = ingest::polylines::read(lines.as_slice(), &index, &mut push).expect("polylines");
            lap(&format!("streets {s:?}"));
            let n = w.finish().expect("close table");
            lap("odbl written");
            n
        });
        (open.join().expect("open thread"), odbl.join().expect("odbl thread"))
    });
    println!("written [odbl, open]: [{}, {}]", odbl[0], open[1]);

    for family in [LicenseFamily::Odbl, LicenseFamily::Open] {
        let mut count: BTreeMap<String, u64> = BTreeMap::new();
        let file = places::file(Path::new(out), family);
        places::read(&file, family, |p| *count.entry(format!("{}:{}", p.gid.source, p.gid.layer)).or_default() += 1).expect("read back");
        let size = std::fs::metadata(&file).map(|m| m.len() >> 20).unwrap_or(0);
        println!("{family:?} {size} MiB {count:?}");
    }
    lap("read back");
}
