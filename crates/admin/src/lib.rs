//! Admin lookup: the Admin areas that contain a point (`docs/architecture/run.md` D8).
//!
//! Port of `pelias/wof-admin-lookup` (`src/pip/index.js`, `src/pip/worker.js`, `src/lookupStream.js`)
//! and of `polygon-lookup` + `point-in-polygon`. The polygons are given in their final form:
//! the reader (WOF ingest) builds the `AdminArea` values.

use std::collections::HashMap;

use model::{Hierarchy, Layer, ParentRef};
mod rbush;

use rbush::{BBox, RBush};

/// The layers that the lookup searches, from the most precise to the least precise (`pip/index.js`).
pub const LAYERS: &[&str] = &[
    "neighbourhood", "borough", "locality", "localadmin", "county", "macrocounty", "region", "macroregion",
    "dependency", "country", "empire", "continent", "marinearea", "ocean",
];

/// A hit in this layer is not trusted: the search continues to the next layer.
const UNTRUSTED: &str = "neighbourhood";

/// One ring: `[lon, lat]` points.
pub type Ring = Vec<[f64; 2]>;

/// One polygon: the outer ring, then the holes.
pub type Polygon = Vec<Ring>;

/// One Admin area with its polygons.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AdminArea {
    pub id: i64,
    pub name: String,
    pub placetype: String,
    pub abbr: Option<String>,
    /// The WOF ids of the first `wof:hierarchy`, or the id of the area itself.
    pub hierarchy: Vec<i64>,
    pub polygons: Vec<Polygon>,
    /// `geom:latitude` and `geom:longitude`, as the PIP service gives them in `centroid`.
    pub centroid: (Option<f64>, Option<f64>),
    /// `geom:bbox`: "min lon,min lat,max lon,max lat".
    pub bbox: Option<String>,
}

pub struct AdminIndex {
    areas: Vec<AdminArea>,
    by_id: HashMap<i64, usize>,
    /// One `rbush` per layer of `LAYERS`, on the bbox of each outer ring. Data: (area, polygon).
    trees: Vec<RBush<(usize, usize)>>,
}

impl AdminIndex {
    /// Builds the index. The outer rings are simplified at 0.0003° as in `simplifyGeometry.js`.
    pub fn new(mut areas: Vec<AdminArea>) -> AdminIndex {
        let mut entries: Vec<Vec<(BBox, (usize, usize))>> = vec![Vec::new(); LAYERS.len()];
        for (a, area) in areas.iter_mut().enumerate() {
            for poly in &mut area.polygons {
                if let Some(outer) = poly.first_mut() {
                    *outer = simplify(outer, 0.0003);
                }
            }
            let Some(layer) = LAYERS.iter().position(|l| *l == area.placetype) else { continue };
            for (p, poly) in area.polygons.iter().enumerate() {
                let Some([min_x, min_y, max_x, max_y]) = bbox(poly) else { continue };
                entries[layer].push((BBox { min_x, min_y, max_x, max_y }, (a, p)));
            }
        }
        AdminIndex {
            by_id: areas.iter().enumerate().map(|(i, a)| (a.id, i)).collect(),
            areas,
            trees: entries.into_iter().map(RBush::load).collect(),
        }
    }

    pub fn areas(&self) -> &[AdminArea] {
        &self.areas
    }

    pub fn len(&self) -> usize {
        self.areas.len()
    }

    pub fn is_empty(&self) -> bool {
        self.areas.is_empty()
    }

    /// The first area of `layer` whose polygon contains the point.
    fn hit(&self, layer: usize, lon: f64, lat: f64) -> Option<&AdminArea> {
        // polygon-lookup returns the first match in the `rbush` order.
        self.trees[layer]
            .search(&point(lon, lat))
            .into_iter()
            .find(|&&(a, p)| contains(&self.areas[a].polygons[p], lon, lat))
            .map(|&(a, _)| &self.areas[a])
    }

    /// The ids of all the areas of `layer` that contain the point, in read order.
    pub fn hits(&self, layer: &str, lon: f64, lat: f64) -> Vec<i64> {
        let Some(l) = LAYERS.iter().position(|x| *x == layer) else { return Vec::new() };
        let mut c: Vec<(usize, usize)> = self.trees[l].search(&point(lon, lat)).into_iter().copied().collect();
        c.sort_unstable();
        c.into_iter().filter(|&(a, p)| contains(&self.areas[a].polygons[p], lon, lat)).map(|(a, _)| self.areas[a].id).collect()
    }

    fn resolve(&self, ids: &[i64]) -> Vec<&AdminArea> {
        ids.iter().filter_map(|id| self.by_id.get(id)).map(|&i| &self.areas[i]).collect()
    }

    /// The areas of the first trusted hit and of its hierarchy.
    pub fn lookup(&self, lon: f64, lat: f64, layers: &[&str]) -> Vec<&AdminArea> {
        let found = lookup(layers, |asked| {
            Ok::<_, std::convert::Infallible>(match asked {
                Asked::Layer(layer) => self.hit(layer, lon, lat).into_iter().collect(),
                Asked::Ids(ids) => self.resolve(ids),
            })
        });
        found.unwrap_or_else(|e| match e {})
    }

    /// `lookupStream.js`: the Hierarchy of a Place of `layer` at the point. The first area per placetype.
    pub fn hierarchy(&self, lon: f64, lat: f64, layer: Layer) -> Hierarchy {
        let mut out = Hierarchy::new();
        for area in self.lookup(lon, lat, admin_layers(layer)) {
            if area.name.is_empty() || out.contains_key(&area.placetype) {
                continue;
            }
            out.insert(
                area.placetype.clone(),
                vec![ParentRef { id: area.id.to_string(), name: area.name.clone(), abbr: area.abbr.clone(), source: None }],
            );
        }
        out
    }
}

/// `getAdminLayers.js`: the layers to search for a Place of `layer`.
pub fn admin_layers(layer: Layer) -> &'static [&'static str] {
    const C: &[&str] = &["country", "macroregion", "region", "macrocounty", "county", "localadmin", "locality"];
    match layer {
        Layer::Country => &C[..1],
        Layer::Macroregion => &C[..2],
        Layer::Region => &C[..3],
        Layer::County => &C[..5],
        Layer::Localadmin => &C[..6],
        Layer::Locality => C,
        _ => LAYERS,
    }
}

/// What `lookup` asks the store of the areas.
pub enum Asked<'a> {
    /// The first area of this layer (its position in `LAYERS`) that contains the point.
    Layer(usize),
    /// The areas with these ids, in this order.
    Ids(&'a [i64]),
}

/// `pip/index.js` `searchWorker` + `handleResults`: the areas of the first trusted hit and of its hierarchy.
pub fn lookup<A: std::borrow::Borrow<AdminArea>, E>(layers: &[&str], mut ask: impl FnMut(Asked) -> Result<Vec<A>, E>) -> Result<Vec<A>, E> {
    let search: Vec<usize> = (0..LAYERS.len()).filter(|&i| layers.contains(&LAYERS[i])).collect();
    let mut partial = Vec::new();
    for (n, &layer) in search.iter().enumerate() {
        let Some(area) = ask(Asked::Layer(layer))?.pop() else { continue };
        if LAYERS[layer] != UNTRUSTED {
            partial.extend(ask(Asked::Ids(&area.borrow().hierarchy))?);
            return Ok(partial);
        }
        if n + 1 == search.len() {
            return ask(Asked::Ids(&area.borrow().hierarchy));
        }
        partial.push(area);
    }
    Ok(partial)
}

/// The box of the outer ring: min x, min y, max x, max y.
pub fn bbox(polygon: &Polygon) -> Option<[f64; 4]> {
    let outer = polygon.first().filter(|r| !r.is_empty())?;
    Some(outer.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])]))
}

/// The positions of the boxes in the order in which a search in their `rbush` gives them.
pub fn search_order(boxes: impl Iterator<Item = [f64; 4]>) -> Vec<usize> {
    RBush::load(boxes.enumerate().map(|(i, [min_x, min_y, max_x, max_y])| (BBox { min_x, min_y, max_x, max_y }, i)).collect()).order()
}

/// `point-in-polygon` (ray casting), with holes as in `polygon-lookup`.
pub fn contains(poly: &Polygon, x: f64, y: f64) -> bool {
    let inside = |ring: &Ring| {
        let mut inside = false;
        let mut j = ring.len().wrapping_sub(1);
        for i in 0..ring.len() {
            let ([xi, yi], [xj, yj]) = (ring[i], ring[j]);
            if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
                inside = !inside;
            }
            j = i;
        }
        inside
    };
    match poly.split_first() {
        Some((outer, holes)) => inside(outer) && !holes.iter().any(inside),
        None => false,
    }
}

fn point(lon: f64, lat: f64) -> BBox {
    BBox { min_x: lon, min_y: lat, max_x: lon, max_y: lat }
}

/// `simplify-js` with `highQuality = true`: Ramer-Douglas-Peucker on squared distances.
fn simplify(points: &Ring, tolerance: f64) -> Ring {
    if points.len() <= 2 {
        return points.clone();
    }
    let sq_tol = tolerance * tolerance;
    let mut keep = vec![false; points.len()];
    let last = points.len() - 1;
    keep[0] = true;
    keep[last] = true;
    let mut stack = vec![(0, last)];
    while let Some((first, last)) = stack.pop() {
        let mut max = sq_tol;
        let mut index = None;
        for i in first + 1..last {
            let d = sq_seg_dist(points[i], points[first], points[last]);
            if d > max {
                max = d;
                index = Some(i);
            }
        }
        if let Some(i) = index {
            keep[i] = true;
            stack.push((first, i));
            stack.push((i, last));
        }
    }
    points.iter().zip(keep).filter(|(_, k)| *k).map(|(p, _)| *p).collect()
}

/// `simplify-js` `getSqSegDist`.
fn sq_seg_dist(p: [f64; 2], p1: [f64; 2], p2: [f64; 2]) -> f64 {
    let (mut x, mut y) = (p1[0], p1[1]);
    let (dx, dy) = (p2[0] - x, p2[1] - y);
    if dx != 0.0 || dy != 0.0 {
        let t = ((p[0] - x) * dx + (p[1] - y) * dy) / (dx * dx + dy * dy);
        if t > 1.0 {
            (x, y) = (p2[0], p2[1]);
        } else if t > 0.0 {
            (x, y) = (x + dx * t, y + dy * t);
        }
    }
    let (dx, dy) = (p[0] - x, p[1] - y);
    dx * dx + dy * dy
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x0: f64, y0: f64, size: f64) -> Ring {
        vec![[x0, y0], [x0 + size, y0], [x0 + size, y0 + size], [x0, y0 + size], [x0, y0]]
    }

    fn area(id: i64, placetype: &str, hierarchy: Vec<i64>, polygons: Vec<Polygon>) -> AdminArea {
        AdminArea { id, name: format!("n{id}"), placetype: placetype.into(), abbr: None, hierarchy, polygons, centroid: (None, None), bbox: None }
    }

    fn index() -> AdminIndex {
        AdminIndex::new(vec![
            area(1, "country", vec![1], vec![vec![square(0.0, 0.0, 10.0)]]),
            // a locality with a hole at (2..3, 2..3)
            area(2, "locality", vec![1, 2], vec![vec![square(1.0, 1.0, 4.0), square(2.0, 2.0, 1.0)]]),
            // a neighbourhood that claims a parent locality 2, but lies outside it
            area(3, "neighbourhood", vec![1, 2, 3], vec![vec![square(6.0, 6.0, 1.0)]]),
        ])
    }

    fn ids(v: Vec<&AdminArea>) -> Vec<i64> {
        v.into_iter().map(|a| a.id).collect()
    }

    #[test]
    fn first_trusted_hit_gives_its_hierarchy() {
        let idx = index();
        assert_eq!(ids(idx.lookup(1.5, 1.5, LAYERS)), [1, 2]);
        assert_eq!(ids(idx.lookup(2.5, 2.5, LAYERS)), [1], "hole");
        assert_eq!(ids(idx.lookup(20.0, 20.0, LAYERS)), Vec::<i64>::new());
    }

    #[test]
    fn a_search_keeps_the_order_of_all_the_boxes() {
        let boxes: Vec<[f64; 4]> = (0..500).map(|i| (f64::from(i * 7919 % 97), f64::from(i * 104_729 % 89), f64::from(i % 13))).map(|(x, y, s)| [x, y, x + s, y + s]).collect();
        let order = search_order(boxes.iter().copied());
        let tree = RBush::load(boxes.iter().enumerate().map(|(i, b)| (BBox { min_x: b[0], min_y: b[1], max_x: b[2], max_y: b[3] }, i)).collect());
        for (x, y) in (0..90).map(|i| (f64::from(i), f64::from(i * 31 % 90))) {
            let found: Vec<usize> = tree.search(&point(x, y)).into_iter().copied().collect();
            assert_eq!(found, order.iter().copied().filter(|i| found.contains(i)).collect::<Vec<_>>());
        }
    }

    #[test]
    fn neighbourhood_is_not_trusted() {
        let idx = index();
        // neighbourhood first, then the country hierarchy: the locality of the neighbourhood is lost
        assert_eq!(ids(idx.lookup(6.5, 6.5, LAYERS)), [3, 1]);
        // only the neighbourhood layer: its own hierarchy
        assert_eq!(ids(idx.lookup(6.5, 6.5, &["neighbourhood"])), [1, 2, 3]);
    }

    #[test]
    fn hierarchy_per_layer() {
        let idx = index();
        let h = idx.hierarchy(1.5, 1.5, Layer::Address);
        assert_eq!(h.keys().collect::<Vec<_>>(), ["country", "locality"]);
        let h = idx.hierarchy(1.5, 1.5, Layer::Country);
        assert_eq!(h.keys().collect::<Vec<_>>(), ["country"]);
    }

    #[test]
    fn simplify_drops_points_under_tolerance() {
        let line = vec![[0.0, 0.0], [1.0, 0.0001], [2.0, 0.0], [3.0, 1.0]];
        assert_eq!(simplify(&line, 0.0003), vec![[0.0, 0.0], [2.0, 0.0], [3.0, 1.0]]);
    }
}
