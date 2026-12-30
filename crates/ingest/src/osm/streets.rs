//! The polyline file (`0sv`) of the street layer: port of `missinglink/pbf streets`
//! (`command/street_merge.go`, `handler/streets.go`), as `pelias/polylines` executes it.
//!
//! The named ways with a main `highway` value are joined per lowercase name, then each
//! line is `{polyline, precision 6}\0{name}\0{other name}...`, sorted by name. Pelias has no other names (D169).

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::Path;

use osmpbf::Element;

use crate::par::Part;

use super::pbf::{NodeCache, NodeIds};

/// `tags.Highway()`, then the classes that Pelias does not read (D55).
const HIGHWAY: &[&str] = &[
    "motorway",
    "trunk",
    "primary",
    "secondary",
    "residential",
    "service",
    "tertiary",
    "road", //
    "unclassified",
    "living_street",
    "pedestrian",
];

/// `0.0005` degree, about 55 m.
const TOLERANCE: f64 = 0.0005;

struct Street {
    /// The smallest id of its ways, for the gid (D34).
    way: i64,
    name: String,
    /// The names in the other languages and the other usual names, of all its ways.
    others: Vec<String>,
    path: Vec<[f64; 2]>,
}

/// Reads the PBF and writes the polyline file. Returns the way id of each line. The Node cache is in `dir`.
pub fn write(pbf: &Path, dir: &Path, out: impl Write) -> Result<Vec<i64>, osmpbf::Error> {
    Ok(lines(&join(read(pbf, dir)?), out)?)
}

fn lines(streets: &[Street], mut out: impl Write) -> std::io::Result<Vec<i64>> {
    let mut ways = Vec::new();
    for s in streets.iter().filter(|s| !s.name.is_empty()) {
        // An empty name gives no Place in `pelias/polylines`: the line is not written.
        // Some names of OSM have a line break: the next lines then get the way id of another street.
        write!(out, "{}", encode(&s.path))?;
        for name in std::iter::once(&s.name).chain(&s.others) {
            write!(out, "\0{}", name.replace('\n', " "))?;
        }
        writeln!(out)?;
        ways.push(s.way);
    }
    Ok(ways)
}

/// Fills the Node cache.
pub(super) fn positions(pbf: &Path, nodes: &NodeCache) -> Result<(), osmpbf::Error> {
    let keep = |block: &osmpbf::PrimitiveBlock| {
        for e in block.elements() {
            match e {
                Element::Node(n) => nodes.set(n.id(), n.lat(), n.lon()),
                Element::DenseNode(n) => nodes.set(n.id(), n.lat(), n.lon()),
                _ => false,
            };
        }
    };
    crate::par::pbf_blocks(pbf, Part::Nodes..=Part::Nodes, keep, |()| {})
}

fn read(pbf: &Path, dir: &Path) -> Result<Vec<Street>, osmpbf::Error> {
    let mut ways: Vec<(i64, String, Vec<String>, Vec<i64>)> = Vec::new();
    let named = |block: &osmpbf::PrimitiveBlock| {
        let mut ways = Vec::new();
        for e in block.elements() {
            if let Element::Way(w) = e {
                // Go map: a duplicate key keeps the last value. The filter reads the raw tags.
                let tags: HashMap<&str, &str> = w.tags().collect();
                let Some(name) = tags.get("name") else { continue };
                if tags.get("highway").is_some_and(|h| HIGHWAY.contains(h)) {
                    ways.push((w.id(), name.trim().to_owned(), other_names(&tags), w.refs().collect()));
                }
            }
        }
        ways
    };
    crate::par::pbf_blocks(pbf, Part::Ways..=Part::Ways, named, |w| ways.extend(w))?;
    // The coordinates of `missinglink/pbf` pass through SQLite text with 15 significant digits: they are the 7 decimals of OSM.
    let mut ids = NodeIds::new(dir)?;
    ways.iter().for_each(|w| ids.extend(&w.3));
    let nodes = NodeCache::new(ids)?;
    positions(pbf, &nodes)?;
    ways.sort_by_key(|w| w.0);
    // The SQL JOIN drops the missing nodes. A way with 0 or 1 node left is dropped.
    Ok(ways
        .into_iter()
        .map(|(way, name, others, refs)| Street { way, name, others, path: refs.iter().filter_map(|r| nodes.get(*r).map(|(lat, lon)| [lon, lat])).collect() })
        .filter(|s| s.path.len() > 1)
        .collect())
}

/// In the order of the keys, for the same file in each Build. An old name is not here: it can be the name of another street.
fn other_names(tags: &HashMap<&str, &str>) -> Vec<String> {
    let usual = |k: &str| matches!(k, "alt_name" | "loc_name" | "official_name" | "short_name");
    let mut keys: Vec<_> = tags.keys().filter(|k| usual(k) || k.strip_prefix("name:").is_some_and(|l| super::LANGS.iter().any(|x| x == l))).collect();
    keys.sort_unstable();
    let mut names = Vec::new();
    for name in keys.into_iter().flat_map(|k| super::semicolon_values(tags[k])) {
        if name != tags["name"].trim() && !names.iter().any(|n| n == name) {
            names.push(name.to_owned());
        }
    }
    names
}

fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
    ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt()
}

/// `joinStreets`. In the 4 Go cases, `match` points into the path of `str1` and a reverse
/// changes the value: the skipped point is always the last point of `str1` before the merge.
fn join(streets: Vec<Street>) -> Vec<Street> {
    let mut streets = streets;
    let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, s) in streets.iter().enumerate() {
        // Go `strings.ToLower`: one character at a time.
        let key = s.name.chars().flat_map(char::to_lowercase).collect();
        groups.entry(key).or_default().push(i);
    }
    let mut merged = vec![false; streets.len()];
    for idx in groups.values() {
        let mut i = 0;
        while i < idx.len() {
            let (a, mut again) = (idx[i], false);
            for &b in &idx[i + 1..] {
                if merged[b] {
                    continue;
                }
                let (p1, p2) = (&streets[a].path, &streets[b].path);
                let (f1, l1, f2, l2) = (p1[0], p1[p1.len() - 1], p2[0], p2[p2.len() - 1]);
                let other: Vec<[f64; 2]> = p2.iter().copied().filter(|p| *p != l1).collect();
                let p1 = &mut streets[a].path;
                if dist(l1, f2) < TOLERANCE {
                    p1.extend(other);
                } else if dist(f1, l2) < TOLERANCE {
                    p1.splice(0..0, other);
                } else if dist(l1, l2) < TOLERANCE {
                    p1.extend(other.into_iter().rev());
                } else if dist(f1, f2) < TOLERANCE {
                    p1.splice(0..0, other.into_iter().rev());
                } else {
                    continue;
                }
                merged[b] = true;
                for name in std::mem::take(&mut streets[b].others) {
                    if !streets[a].others.contains(&name) {
                        streets[a].others.push(name);
                    }
                }
                again = true;
                break;
            }
            if !again {
                i += 1;
            }
        }
    }
    // Go sorts the keys (byte order); a group keeps the order of the way ids.
    let keep: Vec<usize> = groups.into_values().flatten().filter(|&i| !merged[i]).collect();
    let mut slots: Vec<Option<Street>> = streets.drain(..).map(Some).collect();
    keep.into_iter().filter_map(|i| slots[i].take()).collect()
}

/// go.geo `Path.Encode(1e6)`: `[lat, lon]` deltas.
fn encode(path: &[[f64; 2]]) -> String {
    let mut out = String::new();
    let (mut p_lat, mut p_lon) = (0i64, 0i64);
    let mut push = |num: i64| {
        let mut v = num << 1;
        if num < 0 {
            v = !v;
        }
        while v >= 0x20 {
            out.push(char::from((0x20 | (v & 0x1f)) as u8 + 63));
            v >>= 5;
        }
        out.push(char::from(v as u8 + 63));
    };
    for p in path {
        let lat = (p[1] * 1e6 + 0.5).floor() as i64;
        let lon = (p[0] * 1e6 + 0.5).floor() as i64;
        push(lat - p_lat);
        push(lon - p_lon);
        (p_lat, p_lon) = (lat, lon);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(name: &str, path: &[[f64; 2]]) -> Street {
        Street { way: path[0][0] as i64, name: name.into(), others: Vec::new(), path: path.to_vec() }
    }

    #[test]
    fn encodes_like_go_geo() {
        // The Google example at precision 5, scaled to precision 6.
        let p = [[-120.2, 38.5], [-120.95, 40.7], [-126.453, 43.252]];
        let five: Vec<[f64; 2]> = p.iter().map(|q| [q[0] / 10.0, q[1] / 10.0]).collect();
        assert_eq!(encode(&five), "_p~iF~ps|U_ulLnnqC_mqNvxq`@");
    }

    #[test]
    fn a_name_with_a_line_break_is_one_line() {
        let mut out = Vec::new();
        let ways = lines(&[st("Rue\ndu Port", &[[1.0, 0.0], [2.0, 0.0]]), st("Quai", &[[3.0, 0.0], [4.0, 0.0]])], &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        let names: Vec<_> = text.lines().map(|l| l.split_once('\0').unwrap().1).collect();
        assert_eq!((ways, names), (vec![1, 3], vec!["Rue du Port", "Quai"]));
    }

    #[test]
    fn the_other_names_of_all_the_ways() {
        let tags = HashMap::from([
            ("name", "Avenue X"),
            ("name:lb", "X-Avenue"),
            ("name:fr", "Avenue X"),
            ("alt_name", "Allée X;X"),
            ("old_name", "Y"),
            ("name:left", "Z"),
        ]);
        assert_eq!(other_names(&tags), ["Allée X", "X", "X-Avenue"]);
        let mut all = vec![st("A", &[[0.0, 0.0], [1.0, 0.0]]), st("A", &[[1.0, 0.0], [2.0, 0.0]])];
        all[0].others = vec!["B".into()];
        all[1].others = vec!["B".into(), "C".into()];
        let mut out = Vec::new();
        lines(&join(all), &mut out).unwrap();
        assert!(String::from_utf8(out).unwrap().ends_with("\0A\0B\0C\n"));
    }

    #[test]
    fn joins_per_name_in_the_go_order() {
        let out = join(vec![
            st("B", &[[0.0, 0.0], [1.0, 0.0]]),
            st("a", &[[5.0, 5.0], [6.0, 5.0]]),
            st("b", &[[1.0, 0.0], [2.0, 0.0]]),
            st("A", &[[9.0, 9.0], [9.5, 9.0]]),
            st("b", &[[3.0, 0.0], [2.0, 0.0]]),
        ]);
        let names: Vec<&str> = out.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["a", "A", "B"]);
        assert_eq!(out.iter().map(|s| s.way).collect::<Vec<_>>(), [5, 9, 0]);
        assert_eq!(out[2].path, [[0.0, 0.0], [1.0, 0.0], [2.0, 0.0], [3.0, 0.0]]);
    }
}
