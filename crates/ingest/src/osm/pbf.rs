//! Port of `pelias/pbf2json` (`pbf2json.go`, `cache.go`, `*_centroid.go`): the OSM elements
//! that match the tag patterns, with a centroid and a bounding box for ways and relations.
//!
//! The coordinates of the node cache keep only the 48 high bits of the f64, as the 6-byte
//! LevelDB values of pbf2json, then 7 decimals. The centroids keep the same values in this way.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use osmpbf::{Element, RelMemberType};

use rayon::prelude::*;

use crate::par;

/// One `key` or `key~value` condition. A pattern is a list of conditions that must all match.
pub type Pattern = Vec<(String, Option<String>)>;

/// `"amenity+name"`, `"railway~station+name"`.
pub fn parse_pattern(s: &str) -> Pattern {
    s.split('+')
        .map(|c| match c.split_once('~') {
            Some((k, v)) => (k.to_owned(), Some(v.to_owned())),
            None => (c.to_owned(), None),
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Node,
    Way,
    Relation,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Node => "node",
            Kind::Way => "way",
            Kind::Relation => "relation",
        }
    }
}

/// One pbf2json output line.
#[derive(Debug, Clone)]
pub struct Record {
    pub kind: Kind,
    pub id: i64,
    /// Trimmed keys and values, sorted by key (Go `json.Marshal` sorts map keys).
    pub tags: BTreeMap<String, String>,
    /// `(lat, lon)`: the node position, or the computed centroid.
    pub centroid: (f64, f64),
    /// `[n, s, e, w]`, ways and relations only.
    pub bounds: Option<[f64; 4]>,
}

/// A point after the cache: 7-decimal values, as `bytesToLatLon` gives them.
#[derive(Clone, Copy)]
struct LatLon {
    lat: f64,
    lon: f64,
    entrance: Option<(u8, u8)>,
}

fn matches(tags: &[(&str, &str)], patterns: &[Pattern]) -> bool {
    // Go map: a duplicate key keeps the last value.
    let get = |k: &str| tags.iter().rev().find(|(key, _)| *key == k).map(|(_, v)| *v);
    !tags.is_empty()
        && patterns.iter().any(|p| p.iter().all(|(k, v)| get(k).is_some_and(|found| v.as_deref().is_none_or(|v| v == found))))
}

fn trim_tags(tags: &[(&str, &str)]) -> BTreeMap<String, String> {
    tags.iter().map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned())).collect()
}

/// Keeps the 48 high bits of the f64 (6 bytes of the big-endian value).
fn truncate(x: f64) -> f64 {
    f64::from_bits(x.to_bits() & !0xFFFF)
}

/// Go `strconv.FormatFloat(x, 'f', 7, 64)`, parsed back.
fn seven(x: f64) -> f64 {
    format!("{x:.7}").parse().unwrap_or(x)
}

fn entrance_flags(tags: &[(&str, &str)]) -> Option<(u8, u8)> {
    let get = |k: &str| tags.iter().rev().find(|(key, _)| *key == k).map(|(_, v)| v.to_lowercase());
    let entrance = match get("entrance").as_deref() {
        Some("main") => 2,
        Some("yes" | "home" | "staircase") => 1,
        _ => return None,
    };
    let wheelchair = match get("wheelchair").as_deref() {
        Some("yes") => 2,
        Some("no") | None => 0,
        Some(_) => 1,
    };
    Some((entrance, wheelchair))
}

type Members = Vec<(i64, String, RelMemberType)>;

/// A large set of ids: sorted on all the cores, then binary search. It is much faster to build
/// than a `HashSet` of tens of millions of ids, which fills on one core.
struct IdSet(Vec<i64>);

impl IdSet {
    fn new(mut ids: Vec<i64>) -> IdSet {
        ids.par_sort_unstable();
        ids.dedup();
        IdSet(ids)
    }

    fn contains(&self, id: &i64) -> bool {
        self.0.binary_search(id).is_ok()
    }
}

/// The Node cache: the positions of a known set of nodes, 16 bytes per node. All the cores fill it at the same time.
// shortcut: in memory, about 100 GiB for a planet; the sparse file of D20 before a planet Build.
pub(super) struct NodeCache {
    ids: IdSet,
    /// Latitude and longitude of `ids[i]` in 1e-7 degree, the unit of OSM: one `i32` each.
    positions: Vec<AtomicU64>,
}

/// No latitude has this value.
const ABSENT: u64 = (i32::MIN as u32 as u64) << 32;

impl NodeCache {
    pub(super) fn new(ids: Vec<i64>) -> NodeCache {
        let ids = IdSet::new(ids);
        let positions = ids.0.iter().map(|_| AtomicU64::new(ABSENT)).collect();
        NodeCache { ids, positions }
    }

    /// Keeps the position if the node is in the set.
    pub(super) fn set(&self, id: i64, lat: f64, lon: f64) -> bool {
        let Ok(i) = self.ids.0.binary_search(&id) else { return false };
        let e7 = |x: f64| u64::from((x * 1e7).round() as i32 as u32);
        self.positions[i].store(e7(lat) << 32 | e7(lon), Ordering::Relaxed);
        true
    }

    /// `(lat, lon)`, with 7 decimals.
    pub(super) fn get(&self, id: i64) -> Option<(f64, f64)> {
        let v = self.positions[self.ids.0.binary_search(&id).ok()?].load(Ordering::Relaxed);
        let degrees = |v: u32| f64::from(v as i32) / 1e7;
        (v != ABSENT).then(|| (degrees((v >> 32) as u32), degrees(v as u32)))
    }
}

/// Pass 1 of one block: the ids that match, and the ids that they need.
#[derive(Default)]
struct Index {
    nodes: Vec<i64>,
    ways: Vec<i64>,
    relations: Vec<i64>,
    way_refs: Vec<i64>,
    rel_nodes: Vec<i64>,
    rel_ways: Vec<i64>,
}

/// Reads the PBF in four passes and gives each matching element to `emit`, in the order of pbf2json: the nodes, then
/// the ways, then the relations, each in file order. The blocks decode on all the cores.
pub fn read(path: &Path, patterns: &[Pattern], mut emit: impl FnMut(Record) + Send) -> Result<(), osmpbf::Error> {
    // Pass 1: `index`.
    let mut all = Index::default();
    par::pbf_blocks(
        path,
        |block| {
            let mut ix = Index::default();
            for e in block.elements() {
                match e {
                    Element::Node(n) => {
                        if matches(&n.tags().collect::<Vec<_>>(), patterns) {
                            ix.nodes.push(n.id());
                        }
                    }
                    Element::DenseNode(n) => {
                        if matches(&n.tags().collect::<Vec<_>>(), patterns) {
                            ix.nodes.push(n.id());
                        }
                    }
                    Element::Way(w) => {
                        if matches(&w.tags().collect::<Vec<_>>(), patterns) {
                            ix.ways.push(w.id());
                            ix.way_refs.extend(w.refs());
                        }
                    }
                    Element::Relation(r) => {
                        if !matches(&r.tags().collect::<Vec<_>>(), patterns) || !r.members().any(|m| m.member_type == RelMemberType::Way) {
                            continue;
                        }
                        ix.relations.push(r.id());
                        for m in r.members() {
                            match m.member_type {
                                RelMemberType::Node => ix.rel_nodes.push(m.member_id),
                                RelMemberType::Way => ix.rel_ways.push(m.member_id),
                                RelMemberType::Relation => {}
                            }
                        }
                    }
                }
            }
            ix
        },
        |ix| {
            all.nodes.extend(ix.nodes);
            all.ways.extend(ix.ways);
            all.relations.extend(ix.relations);
            all.way_refs.extend(ix.way_refs);
            all.rel_nodes.extend(ix.rel_nodes);
            all.rel_ways.extend(ix.rel_ways);
        },
    )?;
    let (nodes, ways, relations, rel_ways) = (IdSet::new(all.nodes), IdSet::new(all.ways), IdSet::new(all.relations), IdSet::new(all.rel_ways));
    let mut needed = all.way_refs;
    needed.append(&mut all.rel_nodes);

    // Pass 2: `indexRelationMembers`.
    let mut way_cache: HashMap<i64, Vec<i64>> = HashMap::new();
    if !rel_ways.0.is_empty() {
        let member_ways = |block: &osmpbf::PrimitiveBlock| -> Vec<(i64, Vec<i64>)> {
            let ways = block.elements().filter_map(|e| if let Element::Way(w) = e { Some(w) } else { None });
            ways.filter(|w| rel_ways.contains(&w.id())).map(|w| (w.id(), w.refs().collect())).collect()
        };
        par::pbf_blocks(path, member_ways, |ways| {
            for (id, refs) in ways {
                needed.extend(&refs);
                way_cache.insert(id, refs);
            }
        })?;
    }

    // Pass 3: the nodes. The positions must all be there before the first way.
    let cache = NodeCache::new(needed);
    let mut entrances: HashMap<i64, (u8, u8)> = HashMap::new();
    par::pbf_blocks(
        path,
        |block| {
            let (mut records, mut entrances) = (Vec::new(), Vec::new());
            let mut on_node = |id: i64, lat: f64, lon: f64, tags: &[(&str, &str)]| {
                if cache.set(id, truncate(lat), truncate(lon)) {
                    entrances.extend(entrance_flags(tags).map(|f| (id, f)));
                }
                if nodes.contains(&id) {
                    records.push(Record { kind: Kind::Node, id, tags: trim_tags(tags), centroid: (lat, lon), bounds: None });
                }
            };
            for e in block.elements() {
                match e {
                    Element::Node(n) => on_node(n.id(), n.lat(), n.lon(), &n.tags().collect::<Vec<_>>()),
                    Element::DenseNode(n) => on_node(n.id(), n.lat(), n.lon(), &n.tags().collect::<Vec<_>>()),
                    _ => {}
                }
            }
            (records, entrances)
        },
        |(records, e)| {
            entrances.extend(e);
            records.into_iter().for_each(&mut emit);
        },
    )?;

    // Pass 4: the ways, and the relations after the last way.
    let lookup = |id: &i64| cache.get(*id).map(|(lat, lon)| LatLon { lat, lon, entrance: entrances.get(id).copied() });
    let mut rel_records = Vec::new();
    par::pbf_blocks(
        path,
        |block| {
            let (mut records, mut rels) = (Vec::new(), Vec::new());
            for e in block.elements() {
                match e {
                    Element::Way(w) if ways.contains(&w.id()) => {
                        // cacheLookupNodes: a missing node skips the way.
                        if let Some(latlons) = w.refs().map(|id| lookup(&id)).collect::<Option<Vec<_>>>() {
                            let (centroid, bounds) = centroid_and_bounds(&latlons);
                            let tags = trim_tags(&w.tags().collect::<Vec<_>>());
                            records.push(Record { kind: Kind::Way, id: w.id(), tags, centroid, bounds: Some(bounds) });
                        }
                    }
                    Element::Relation(r) if relations.contains(&r.id()) => {
                        let tags: Vec<_> = r.tags().collect();
                        let admin = tags.iter().rev().find(|(k, _)| *k == "boundary").is_some_and(|(_, v)| *v == "administrative");
                        let members = r.members().map(|m| (m.member_id, m.role().unwrap_or_default().to_owned(), m.member_type)).collect();
                        rels.push((r.id(), trim_tags(&tags), admin, members));
                    }
                    _ => {}
                }
            }
            (records, rels)
        },
        |(records, rels)| {
            records.into_iter().for_each(&mut emit);
            rel_records.extend(rels);
        },
    )?;
    let relation = |(id, tags, admin, members): (i64, BTreeMap<String, String>, bool, Members)| {
        // findMemberWayLatLons: stops at the first member way that is missing.
        let mut member_ways = Vec::new();
        for (mid, _, t) in &members {
            if *t != RelMemberType::Way {
                continue;
            }
            match way_cache.get(mid).and_then(|refs| refs.iter().map(lookup).collect::<Option<Vec<_>>>()) {
                Some(l) => member_ways.push(l),
                None => break,
            }
        }
        let mut largest = 0.0;
        let mut best = None;
        for latlons in &member_ways {
            let (c, b) = centroid_and_bounds(latlons);
            let area = geo_width(&b).max(0.000001) * geo_height(&b).max(0.000001);
            if area > largest {
                largest = area;
                best = Some((c, b));
            }
        }
        let (mut centroid, bounds) = best?;
        if admin {
            for (mid, role, t) in &members {
                if *t == RelMemberType::Node
                    && role == "admin_centre"
                    && let Some(n) = lookup(mid)
                {
                    centroid = (n.lat, n.lon);
                    break;
                }
            }
        }
        Some(Record { kind: Kind::Relation, id, tags, centroid, bounds: Some(bounds) })
    };
    par::ordered(rel_records.into_iter(), relation, |r| r.into_iter().for_each(&mut emit));
    Ok(())
}

/// `computeCentroidAndBounds`: entrance, else polygon centroid if closed, else line centroid.
fn centroid_and_bounds(latlons: &[LatLon]) -> ((f64, f64), [f64; 4]) {
    let pts: Vec<[f64; 2]> = latlons.iter().map(|p| [p.lon, p.lat]).collect();
    let bounds = if pts.is_empty() {
        [0.0; 4]
    } else {
        let (mut n, mut s, mut e, mut w) = (f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY);
        for p in &pts {
            (w, e, s, n) = (w.min(p[0]), e.max(p[0]), s.min(p[1]), n.max(p[1]));
        }
        [seven(n), seven(s), seven(e), seven(w)]
    };
    let entrances: Vec<&LatLon> = latlons.iter().filter(|p| p.entrance.is_some()).collect();
    if !entrances.is_empty() {
        // selectEntrance: a main entrance, else a wheelchair one, else the first.
        let e = entrances
            .iter()
            .find(|p| p.entrance.is_some_and(|(e, _)| e == 2))
            .or_else(|| entrances.iter().find(|p| p.entrance.is_some_and(|(_, w)| w != 0)))
            .unwrap_or(&entrances[0]);
        return ((e.lat, e.lon), bounds);
    }
    let closed = pts.len() > 2 && pts[0] == pts[pts.len() - 1];
    let [lon, lat] = if closed { polygon_centroid(&pts) } else { line_centroid(&pts) };
    let fix = |x: f64| {
        let v = seven(x);
        if v == 0.0 { 0.0 } else { v }
    };
    ((fix(lat), fix(lon)), bounds)
}

/// `GetLineCentroid`: the middle of the path, in planar degrees.
fn line_centroid(pts: &[[f64; 2]]) -> [f64; 2] {
    let dist = |a: [f64; 2], b: [f64; 2]| ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
    let half = pts.windows(2).map(|w| dist(w[0], w[1])).sum::<f64>() / 2.0;
    let mut travelled = 0.0;
    for w in pts.windows(2) {
        let d = dist(w[0], w[1]);
        if travelled + d > half {
            let t = (half - travelled) / d;
            return [w[0][0] + t * (w[1][0] - w[0][0]), w[0][1] + t * (w[1][1] - w[0][1])];
        }
        travelled += d;
    }
    geo_centroid(pts)
}

/// `GetPolygonCentroid`: drops the points with a bearing change under 0.01°, then `GeoCentroid`.
fn polygon_centroid(pts: &[[f64; 2]]) -> [f64; 2] {
    let n = pts.len();
    let kept: Vec<[f64; 2]> = (0..n)
        .filter(|&i| {
            let (prev, this, next) = (pts[(i + n - 1) % n], pts[i], pts[(i + 1) % n]);
            (bearing(prev, this) - bearing(prev, next)).abs() > 1e-2
        })
        .map(|i| pts[i])
        .collect();
    geo_centroid(&kept)
}

/// go.geo `Point.BearingTo`, in degrees. Points are `[lon, lat]`.
fn bearing(p: [f64; 2], q: [f64; 2]) -> f64 {
    let d_lng = deg2rad(q[0] - p[0]);
    let (p_lat, q_lat) = (deg2rad(p[1]), deg2rad(q[1]));
    let y = d_lng.sin() * q_lat.cos();
    let x = p_lat.cos() * q_lat.sin() - p_lat.sin() * q_lat.cos() * d_lng.cos();
    rad2deg(y.atan2(x))
}

/// go.geo `deg2rad` / `rad2deg` use `d * Pi / 180`, not `to_radians` (other rounding).
fn rad2deg(r: f64) -> f64 {
    180.0 * r / std::f64::consts::PI
}

fn deg2rad(d: f64) -> f64 {
    d * std::f64::consts::PI / 180.0
}

/// go.geo `PointSet.GeoCentroid` (from Geolib).
fn geo_centroid(pts: &[[f64; 2]]) -> [f64; 2] {
    let (mut x, mut y, mut z) = (0.0, 0.0, 0.0);
    for p in pts {
        let (lng_sin, lng_cos) = deg2rad(p[0]).sin_cos();
        let (lat_sin, lat_cos) = deg2rad(p[1]).sin_cos();
        x += lat_cos * lng_cos;
        y += lat_cos * lng_sin;
        z += lat_sin;
    }
    let np = pts.len() as f64;
    (x, y, z) = (x / np, y / np, z / np);
    [rad2deg(y.atan2(x)), rad2deg(z.atan2((x * x + y * y).sqrt()))]
}

/// go.geo `Bound.GeoHeight`.
fn geo_height(b: &[f64; 4]) -> f64 {
    111131.75 * (b[0] - b[1])
}

/// go.geo `Bound.GeoWidth`: equirectangular distance across the bound, at its center latitude.
fn geo_width(b: &[f64; 4]) -> f64 {
    let c_lat = (b[0] + b[1]) / 2.0;
    let d_lng = deg2rad(b[2] - b[3]).abs();
    let d_lng = if d_lng > std::f64::consts::PI { 2.0 * std::f64::consts::PI - d_lng } else { d_lng };
    let x = d_lng * deg2rad(c_lat).cos();
    x.abs() * 6378137.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ll(lat: f64, lon: f64) -> LatLon {
        LatLon { lat, lon, entrance: None }
    }

    #[test]
    fn patterns() {
        let p = vec![parse_pattern("railway~station+name")];
        assert!(matches(&[("railway", "station"), ("name", "X")], &p));
        assert!(!matches(&[("railway", "halt"), ("name", "X")], &p));
        assert!(!matches(&[("railway", "station")], &p));
    }

    #[test]
    fn truncation_keeps_48_bits() {
        let x = 50.8466123456789;
        assert_eq!(truncate(x).to_bits() & 0xFFFF, 0);
        assert!((truncate(x) - x).abs() < 1e-9);
    }

    #[test]
    fn node_cache_gives_seven_decimals() {
        let cache = NodeCache::new(vec![7, 3, 7, 5]);
        let (lat, lon) = (-21.1234567, 179.9999999);
        assert!(cache.set(7, truncate(lat), truncate(lon)) && cache.set(3, 0.0, 0.0) && !cache.set(4, 1.0, 1.0));
        assert_eq!([3, 4, 5, 7].map(|id| cache.get(id)), [Some((0.0, 0.0)), None, None, Some((lat, lon))]);
    }

    #[test]
    fn line_centroid_is_the_middle() {
        let (c, b) = centroid_and_bounds(&[ll(0.0, 0.0), ll(0.0, 2.0), ll(0.0, 4.0)]);
        assert_eq!(c, (0.0, 2.0));
        assert_eq!(b, [0.0, 0.0, 4.0, 0.0]);
    }

    #[test]
    fn closed_way_uses_geo_centroid_and_entrance_wins() {
        let ring = [ll(0.0, 0.0), ll(0.0, 1.0), ll(1.0, 1.0), ll(1.0, 0.0), ll(0.0, 0.0)];
        let (c, _) = centroid_and_bounds(&ring);
        assert!((c.0 - 0.5).abs() < 0.2 && (c.1 - 0.5).abs() < 0.2, "{c:?}");
        let mut with_entrance = ring.to_vec();
        with_entrance[2].entrance = Some((1, 0));
        with_entrance[3].entrance = Some((2, 0));
        assert_eq!(centroid_and_bounds(&with_entrance).0, (1.0, 0.0), "main entrance");
    }
}
