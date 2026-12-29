//! D87: the merged communes. WOF has "Bilzen" and "Hoeselt", and OSM has "Bilzen-Hoeselt". The name of the new commune
//! becomes a name of each WOF area in its OSM boundary, in the ODbL file of D77. The addresses do not change: a parent
//! from an OSM boundary would put ODbL data in the `open` Partition.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use osmpbf::{Element, RelMemberType};

use crate::par::Part;

use super::names::{Matcher, Names, boundary_names};
use super::pbf::{NodeCache, NodeIds};

struct Commune {
    keys: Vec<String>,
    names: Vec<String>,
    ways: Vec<i64>,
}

/// Adds the names of the communes that WOF does not have to `out`. Returns the name of each one, with the number of its
/// areas. The Node cache is in `dir`.
pub fn read(pbf: &Path, dir: &Path, areas: &Matcher, out: &mut Names) -> Result<Vec<(String, usize)>, osmpbf::Error> {
    let mut communes = Vec::new();
    let boundaries =
        |block: &osmpbf::PrimitiveBlock| block.elements().filter_map(|e| if let Element::Relation(r) = e { commune(&r) } else { None }).collect::<Vec<_>>();
    crate::par::pbf_blocks(pbf, Part::Relations..=Part::Relations, boundaries, |c| communes.extend(c))?;

    let members: HashSet<i64> = communes.iter().flat_map(|c| c.ways.iter().copied()).collect();
    let mut ids = NodeIds::new(dir)?;
    let mut ways: HashMap<i64, Vec<i64>> = HashMap::new();
    let refs = |block: &osmpbf::PrimitiveBlock| {
        let ways = block.elements().filter_map(|e| if let Element::Way(w) = e { Some(w) } else { None });
        ways.filter(|w| members.contains(&w.id())).map(|w| (w.id(), w.refs().collect::<Vec<_>>())).collect::<Vec<_>>()
    };
    crate::par::pbf_blocks(pbf, Part::Ways..=Part::Ways, refs, |w| {
        for (id, refs) in w {
            ids.extend(&refs);
            ways.insert(id, refs);
        }
    })?;
    let nodes = NodeCache::new(ids)?;
    super::streets::positions(pbf, &nodes)?;

    let mut merged = Vec::new();
    for c in communes {
        // A boundary with a missing part is at the edge of the file: the commune is in another country.
        let Some(lines) =
            c.ways.iter().map(|w| ways.get(w)?.iter().map(|n| nodes.get(*n).map(|(lat, lon)| [lon, lat])).collect()).collect::<Option<Vec<Vec<_>>>>()
        else {
            continue;
        };
        let found = areas.in_commune(&lines, &c.keys);
        if !found.is_empty() {
            merged.push((c.names[0].clone(), found.len()));
        }
        for id in found {
            out.entry(id).or_default().0.extend(c.names.iter().cloned());
        }
    }
    Ok(merged)
}

fn commune(r: &osmpbf::Relation) -> Option<Commune> {
    let tag = |k: &str| r.tags().find(|t| t.0 == k).map(|t| t.1);
    if tag("boundary") != Some("administrative") || tag("admin_level") != Some("8") {
        return None;
    }
    let (keys, names) = boundary_names(r.tags())?;
    let ways = r.members().filter(|m| m.member_type == RelMemberType::Way).map(|m| m.member_id).collect();
    Some(Commune { keys, names, ways })
}

/// The point is in the area with this boundary: the rings and the holes, in any order, with the even-odd rule.
pub(super) fn inside(lines: &[Vec<[f64; 2]>], [x, y]: [f64; 2]) -> bool {
    let crosses = |p: &&[[f64; 2]]| {
        let ([x1, y1], [x2, y2]) = (p[0], p[1]);
        (y1 > y) != (y2 > y) && x < (x2 - x1) * (y - y1) / (y2 - y1) + x1
    };
    lines.iter().flat_map(|l| l.windows(2)).filter(crosses).count() % 2 == 1
}

#[cfg(test)]
mod tests {
    use super::inside;

    #[test]
    fn a_boundary_in_parts_with_a_hole() {
        let boundary = [
            vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]],
            // In the other direction.
            vec![[0.0, 0.0], [0.0, 10.0], [10.0, 10.0]],
            vec![[4.0, 4.0], [6.0, 4.0], [6.0, 6.0], [4.0, 6.0], [4.0, 4.0]],
        ];
        assert!(inside(&boundary, [1.0, 5.0]) && inside(&boundary, [9.0, 1.0]));
        assert!(!inside(&boundary, [5.0, 5.0]) && !inside(&boundary, [11.0, 5.0]) && !inside(&boundary, [-1.0, 5.0]));
    }
}
