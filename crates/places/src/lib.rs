//! The Places table (D5): one GeoParquet file per Partition, zstd, written by `geo ingest`
//! and read by the Index build. The columns are in `docs/architecture/data-model.md` §5.

use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::JoinHandle;

use rayon::prelude::*;

use arrow_array::{
    Array, ArrayRef, BinaryArray, Float64Array, RecordBatch, StringArray, UInt32Array,
};
use arrow_schema::{DataType, Field, Schema, SchemaRef};
use geo_types::{Point, Rect, coord};
use model::{Gid, LicenseFamily, Place};
use parquet::arrow::{ArrowWriter, ProjectionMask};
use parquet::arrow::arrow_writer::{ArrowColumnChunk, ArrowRowGroupWriterFactory, compute_leaves};
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use parquet::basic::{Compression, ZstdLevel};
use parquet::file::properties::WriterProperties;
use parquet::file::metadata::KeyValue;

pub use parquet::errors::ParquetError as Error;

const BATCH: usize = 65_536;

/// GeoParquet 1.1 metadata: one WKB Point column, CRS default (OGC:CRS84).
const GEO: &str = r#"{"version":"1.1.0","primary_column":"geometry","columns":{"geometry":{"encoding":"WKB","geometry_types":["Point"]}}}"#;

fn schema() -> SchemaRef {
    let s = |n: &str, null: bool| Field::new(n, DataType::Utf8, null);
    let f = |n: &str| Field::new(n, DataType::Float64, true);
    Arc::new(Schema::new(vec![
        s("gid", false),
        s("source", false),
        s("layer", false),
        Field::new("geometry", DataType::Binary, false),
        f("bbox_min_lon"),
        f("bbox_min_lat"),
        f("bbox_max_lon"),
        f("bbox_max_lat"),
        s("name", false),
        s("address", true),
        s("parent", false),
        s("category", false),
        s("addendum", false),
        Field::new("popularity", DataType::UInt32, false),
        Field::new("population", DataType::UInt32, false),
        s("license", false),
    ]))
}

/// The file of a Partition in the table directory.
pub fn file(dir: &Path, family: LicenseFamily) -> PathBuf {
    dir.join(match family {
        LicenseFamily::Odbl => "odbl.parquet",
        LicenseFamily::Open => "open.parquet",
    })
}

/// One Partition: a thread encodes and compresses the batches, so the Sources do not wait.
struct Part {
    tx: SyncSender<Vec<Place>>,
    thread: JoinHandle<Result<(), Error>>,
    rows: Vec<Place>,
    count: u64,
}

/// Writes the Places of one Build. The Partition of a Place comes from its `family`.
pub struct Writer {
    dir: PathBuf,
    parts: [Option<Part>; 2],
}

impl Writer {
    pub fn create(dir: &Path) -> Result<Writer, Error> {
        std::fs::create_dir_all(dir)?;
        Ok(Writer { dir: dir.to_owned(), parts: [None, None] })
    }

    pub fn push(&mut self, p: Place) -> Result<(), Error> {
        let family = p.family;
        let slot = &mut self.parts[family as usize];
        if slot.is_none() {
            let props = WriterProperties::builder()
                .set_compression(Compression::ZSTD(ZstdLevel::try_new(LEVEL)?))
                .set_key_value_metadata(Some(vec![KeyValue::new("geo".to_owned(), GEO.to_owned())]))
                .build();
            let writer = ArrowWriter::try_new(File::create(file(&self.dir, family))?, schema(), Some(props))?;
            let (tx, rx) = sync_channel::<Vec<Place>>(2);
            let thread = std::thread::spawn(move || encode(writer, rx));
            *slot = Some(Part { tx, thread, rows: Vec::with_capacity(BATCH), count: 0 });
        }
        let part = slot.as_mut().expect("created above");
        part.rows.push(p);
        part.count += 1;
        if part.rows.len() == BATCH {
            let rows = std::mem::replace(&mut part.rows, Vec::with_capacity(BATCH));
            if part.tx.send(rows).is_err() {
                // The thread stopped on an error: `finish` gives it.
                return Err(Error::General("Places table writer stopped".into()));
            }
        }
        Ok(())
    }

    /// Closes the files. Returns the Places count of `[odbl, open]`.
    pub fn finish(self) -> Result<[u64; 2], Error> {
        let mut counts = [0; 2];
        for (i, part) in self.parts.into_iter().enumerate() {
            if let Some(part) = part {
                if !part.rows.is_empty() {
                    let _ = part.tx.send(part.rows);
                }
                drop(part.tx);
                part.thread.join().map_err(|_| Error::General("Places table writer panicked".into()))??;
                counts[i] = part.count;
            }
        }
        Ok(counts)
    }
}

/// zstd level: the decompression speed does not depend on it, only the write time does.
const LEVEL: i32 = 19;

/// Row groups of 4 batches (262,144 rows): many groups compress at the same time.
const ROW_GROUP: usize = 4;

/// The results of the pool tasks of `encode`.
enum Done {
    Batch(usize, Result<RecordBatch, Error>),
    Group(usize, Result<Vec<ArrowColumnChunk>, Error>),
}

/// A pipeline of two stages on the rayon pool, each in order: one task builds the Arrow columns
/// of a batch, one task compresses a row group. This thread only receives, orders and appends.
fn encode(writer: ArrowWriter<File>, rx: Receiver<Vec<Place>>) -> Result<(), Error> {
    let (mut file, factory) = writer.into_serialized_writer()?;
    let factory = Arc::new(factory);
    // The tasks in progress hold most of the memory of the Build: a batch of Places is about 130 MB. The two Partitions use
    // the same pool, and one row group compresses its columns on many cores.
    let threads = rayon::current_num_threads();
    let (max_batches, max_groups) = (threads.div_ceil(4), threads.div_ceil(2));
    let (tx, done) = std::sync::mpsc::channel::<Done>();
    let stopped = || Error::General("Places table encoder stopped".into());
    let (mut input_open, mut batches_sent, mut batches_done, mut next_batch) = (true, 0, 0, 0);
    let (mut groups_sent, mut groups_written) = (0, 0);
    let (mut ready_batches, mut ready_groups) = (BTreeMap::new(), BTreeMap::new());
    let mut group: Vec<RecordBatch> = Vec::new();
    loop {
        // Stage 1: start a batch task if there is room. The compression is the slow stage: without a limit on its tasks,
        // the row groups that wait for a core fill the memory.
        if input_open && batches_sent - batches_done < max_batches && groups_sent - groups_written < max_groups {
            match rx.recv() {
                Ok(rows) => {
                    let (tx, i) = (tx.clone(), batches_sent);
                    rayon::spawn(move || drop(tx.send(Done::Batch(i, batch(&rows)))));
                    batches_sent += 1;
                    continue;
                }
                Err(_) => input_open = false,
            }
        }
        // Stage 2: start a row group task when it is full, or at the end of the input.
        let all_batches = !input_open && batches_done == batches_sent && next_batch == batches_sent;
        if group.len() == ROW_GROUP || (all_batches && !group.is_empty()) {
            let (tx, factory, i, batches) = (tx.clone(), Arc::clone(&factory), groups_sent, std::mem::take(&mut group));
            rayon::spawn(move || drop(tx.send(Done::Group(i, encode_group(&factory, i, &batches)))));
            groups_sent += 1;
            continue;
        }
        if all_batches && groups_written == groups_sent {
            break;
        }
        match done.recv().map_err(|_| stopped())? {
            Done::Batch(i, b) => {
                ready_batches.insert(i, b?);
                batches_done += 1;
                while group.len() < ROW_GROUP
                    && let Some(b) = ready_batches.remove(&next_batch)
                {
                    group.push(b);
                    next_batch += 1;
                }
            }
            Done::Group(i, chunks) => {
                ready_groups.insert(i, chunks?);
                while let Some(chunks) = ready_groups.remove(&groups_written) {
                    let mut rg = file.next_row_group()?;
                    for chunk in chunks {
                        chunk.append_to_row_group(&mut rg)?;
                    }
                    rg.close()?;
                    groups_written += 1;
                }
            }
        }
        // A batch can wait in `ready_batches` while the group is full: move it after a group starts.
        while group.len() < ROW_GROUP
            && let Some(b) = ready_batches.remove(&next_batch)
        {
            group.push(b);
            next_batch += 1;
        }
    }
    file.close().map(drop)
}

fn encode_group(factory: &ArrowRowGroupWriterFactory, i: usize, batches: &[RecordBatch]) -> Result<Vec<ArrowColumnChunk>, Error> {
    let mut columns = factory.create_column_writers(i)?;
    for batch in batches {
        let mut leaves = Vec::with_capacity(columns.len());
        for (field, array) in batch.schema().fields().iter().zip(batch.columns()) {
            leaves.extend(compute_leaves(field, array)?);
        }
        columns.par_iter_mut().zip(leaves.par_iter()).try_for_each(|(c, leaf)| c.write(leaf))?;
    }
    columns.into_par_iter().map(|c| c.close()).collect()
}

/// The columns of one batch, built on all the cores.
fn batch(rows: &[Place]) -> Result<RecordBatch, Error> {
    type Column = fn(&[Place]) -> ArrayRef;
    fn text(rows: &[Place], v: impl Fn(&Place) -> String) -> ArrayRef {
        Arc::new(StringArray::from_iter_values(rows.iter().map(v)))
    }
    fn bbox(rows: &[Place], v: impl Fn(&Rect<f64>) -> f64) -> ArrayRef {
        Arc::new(Float64Array::from_iter(rows.iter().map(|p| p.bbox.as_ref().map(&v))))
    }
    let columns: [Column; 16] = [
        |r| text(r, |p| p.gid.to_string()),
        |r| text(r, |p| p.gid.source.clone()),
        |r| text(r, |p| p.gid.layer.to_string()),
        |r| Arc::new(BinaryArray::from_iter_values(r.iter().map(|p| wkb(p.center)))),
        |r| bbox(r, |b| b.min().x),
        |r| bbox(r, |b| b.min().y),
        |r| bbox(r, |b| b.max().x),
        |r| bbox(r, |b| b.max().y),
        |r| text(r, |p| to_json(&p.name)),
        |r| Arc::new(StringArray::from_iter(r.iter().map(|p| p.address.as_ref().map(to_json)))),
        |r| text(r, |p| to_json(&p.parent)),
        |r| text(r, |p| to_json(&p.category)),
        |r| text(r, |p| to_json(&p.addendum)),
        |r| Arc::new(UInt32Array::from_iter_values(r.iter().map(|p| p.popularity))),
        |r| Arc::new(UInt32Array::from_iter_values(r.iter().map(|p| p.population))),
        |r| text(r, |p| p.license.clone()),
    ];
    let arrays: Vec<ArrayRef> = columns.par_iter().map(|c| c(rows)).collect();
    Ok(RecordBatch::try_new(schema(), arrays)?)
}

fn from_json<T: serde::de::DeserializeOwned>(s: &str, what: &str) -> Result<T, Error> {
    serde_json::from_str(s).map_err(|e| Error::General(format!("{what}: {e}")))
}

fn to_json<T: serde::Serialize + ?Sized>(v: &T) -> String {
    serde_json::to_string(v).expect("a Place field always serializes")
}

/// WKB Point, little-endian.
fn wkb(p: Point<f64>) -> Vec<u8> {
    let mut b = Vec::with_capacity(21);
    b.push(1);
    b.extend(1u32.to_le_bytes());
    b.extend(p.x().to_le_bytes());
    b.extend(p.y().to_le_bytes());
    b
}

/// The number of Places of each `<source>:<layer>` in the table of `dir`.
pub fn counts(dir: &Path) -> Result<BTreeMap<String, u64>, Error> {
    let mut counts = BTreeMap::new();
    for family in [LicenseFamily::Odbl, LicenseFamily::Open] {
        let path = file(dir, family);
        // A region with no Place of a Partition has no file for it.
        if !path.exists() {
            continue;
        }
        let reader = ParquetRecordBatchReaderBuilder::try_new(File::open(path)?)?;
        let columns = ProjectionMask::columns(reader.parquet_schema(), ["source", "layer"]);
        for batch in reader.with_projection(columns).with_batch_size(BATCH).build()? {
            let batch = batch?;
            let text = |i: usize| batch.column(i).as_any().downcast_ref::<StringArray>().ok_or_else(|| Error::General("source, layer: not text".into()));
            let (source, layer) = (text(0)?, text(1)?);
            for i in 0..batch.num_rows() {
                *counts.entry(format!("{}:{}", source.value(i), layer.value(i))).or_default() += 1;
            }
        }
    }
    Ok(counts)
}

/// Reads one Partition file and gives each Place to `emit`.
pub fn read(path: &Path, family: LicenseFamily, mut emit: impl FnMut(Place)) -> Result<u64, Error> {
    let bad = |m: String| Error::General(m);
    let reader = ParquetRecordBatchReaderBuilder::try_new(File::open(path)?)?.with_batch_size(BATCH).build()?;
    let mut n = 0;
    for batch in reader {
        let batch = batch?;
        let col = |name: &str| batch.column_by_name(name).ok_or_else(|| bad(format!("no column {name}")));
        let text = |name: &str| -> Result<StringArray, Error> {
            Ok(col(name)?.as_any().downcast_ref::<StringArray>().ok_or_else(|| bad(format!("{name}: not text")))?.clone())
        };
        let float = |name: &str| -> Result<Float64Array, Error> {
            Ok(col(name)?.as_any().downcast_ref::<Float64Array>().ok_or_else(|| bad(format!("{name}: not f64")))?.clone())
        };
        let uint = |name: &str| -> Result<UInt32Array, Error> {
            Ok(col(name)?.as_any().downcast_ref::<UInt32Array>().ok_or_else(|| bad(format!("{name}: not u32")))?.clone())
        };
        let (gid, name, address, parent, category, addendum, license) =
            (text("gid")?, text("name")?, text("address")?, text("parent")?, text("category")?, text("addendum")?, text("license")?);
        let geometry = col("geometry")?.as_any().downcast_ref::<BinaryArray>().ok_or_else(|| bad("geometry: not binary".into()))?.clone();
        let bbox = [float("bbox_min_lon")?, float("bbox_min_lat")?, float("bbox_max_lon")?, float("bbox_max_lat")?];
        let (popularity, population) = (uint("popularity")?, uint("population")?);
        for i in 0..batch.num_rows() {
            let g = geometry.value(i);
            if g.len() != 21 || g[0] != 1 || g[1..5] != 1u32.to_le_bytes() {
                return Err(bad(format!("row {i}: not a little-endian WKB Point")));
            }
            let xy = |at: usize| f64::from_le_bytes(g[at..at + 8].try_into().expect("8 bytes"));
            let gid_text = gid.value(i);
            emit(Place {
                gid: gid_text.parse::<Gid>().map_err(|_| bad(format!("bad gid {gid_text}")))?,
                name: from_json(name.value(i), "name")?,
                address: if address.is_null(i) { None } else { Some(from_json(address.value(i), "address")?) },
                center: Point::new(xy(5), xy(13)),
                bbox: (!bbox[0].is_null(i)).then(|| {
                    Rect::new(coord! { x: bbox[0].value(i), y: bbox[1].value(i) }, coord! { x: bbox[2].value(i), y: bbox[3].value(i) })
                }),
                parent: from_json(parent.value(i), "parent")?,
                popularity: popularity.value(i),
                population: population.value(i),
                category: from_json(category.value(i), "category")?,
                addendum: from_json(addendum.value(i), "addendum")?,
                license: license.value(i).to_owned(),
                family,
            });
            n += 1;
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use model::{AddressParts, Layer, ParentRef};

    fn place(id: &str, family: LicenseFamily) -> Place {
        Place {
            gid: Gid { source: "openstreetmap".into(), layer: Layer::Venue, id: id.into() },
            name: [("default".to_owned(), vec!["Café".to_owned(), "Le Café".to_owned()])].into(),
            address: Some(AddressParts { number: vec!["3".into()], ..Default::default() }),
            center: Point::new(4.35, 50.85),
            bbox: Some(Rect::new(coord! { x: 4.3, y: 50.8 }, coord! { x: 4.4, y: 50.9 })),
            parent: [("country".to_owned(), vec![ParentRef { id: "1".into(), name: "Belgium".into(), abbr: Some("BEL".into()), source: None }])].into(),
            popularity: 7,
            population: 0,
            category: vec!["food".into()],
            addendum: [("osm".to_owned(), r#"{"wheelchair":"yes"}"#.to_owned())].into(),
            license: "ODbL-1.0".into(),
            family,
        }
    }

    #[test]
    fn round_trip_per_partition() {
        let dir = std::env::temp_dir().join(format!("places-test-{}", std::process::id()));
        let mut w = Writer::create(&dir).unwrap();
        let (a, mut b) = (place("node/1", LicenseFamily::Odbl), place("node/2", LicenseFamily::Open));
        b.address = None;
        b.bbox = None;
        w.push(a.clone()).unwrap();
        w.push(b.clone()).unwrap();
        assert_eq!(w.finish().unwrap(), [1, 1]);
        assert_eq!(counts(&dir).unwrap(), [("openstreetmap:venue".to_owned(), 2)].into());
        let mut back = Vec::new();
        read(&file(&dir, LicenseFamily::Odbl), LicenseFamily::Odbl, |p| back.push(p)).unwrap();
        read(&file(&dir, LicenseFamily::Open), LicenseFamily::Open, |p| back.push(p)).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(back, [a, b]);
    }
}
