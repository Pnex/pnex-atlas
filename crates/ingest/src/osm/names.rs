//! D77: the OSM names of the WOF areas. WOF does not have the local name of many towns, and OSM has it. The names
//! stay in their own ODbL file: the Build does not write them in the `open` Partition.
//! D86: the OSM towns that WOF does not have are Places of the `odbl` Partition.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use admin::AdminIndex;
use geo_types::Point;
use model::{Gid, Layer, LicenseFamily, ParentRef, Place};
use osmpbf::Element;
use unicode_normalization::UnicodeNormalization;

/// What OSM adds to each WOF id: its names, and a population if WOF has a wrong one (else 0).
pub type Names = BTreeMap<i64, (BTreeSet<String>, u32)>;

const PLACES: [&str; 6] = ["city", "town", "village", "municipality", "county", "district"];
const LAYERS: [Layer; 3] = [Layer::Locality, Layer::Localadmin, Layer::County];
/// A shared name is a proof only near the area. A shared Wikidata id is a better proof: the area can be large.
const NAME_KM: f64 = 10.0;
const WIKIDATA_KM: f64 = 40.0;

/// The unit at the end of a Chinese or Japanese name: "安平县" is "安平".
const UNITS: [char; 14] = ['市', '县', '縣', '区', '區', '镇', '鎮', '乡', '鄉', '町', '村', '旗', '郡', '盟'];
/// The same units in the Latin names of WOF and of OSM: "Anping County", "Anping Xian".
const LATIN_UNITS: [&str; 13] = ["city", "county", "district", "town", "township", "shi", "xian", "qu", "zhen", "xiang", "cho", "machi", "gun"];

struct Area {
    id: i64,
    layer: Layer,
    at: [f64; 2],
    keys: BTreeSet<String>,
    population: u32,
}

/// The WOF areas, then the place nodes of the PBF files that are the same towns.
#[derive(Default)]
pub struct Matcher {
    areas: Vec<Area>,
    cells: HashMap<(i32, i32), Vec<usize>>,
    wikidata: HashMap<String, Vec<usize>>,
    /// The names of the WOF areas of the other layers: Merksem is a `neighbourhood`.
    others: HashMap<(i32, i32), Vec<([f64; 2], BTreeSet<String>)>>,
}

struct Node {
    id: i64,
    /// A `city` or a `town`.
    town: bool,
    name: String,
    at: [f64; 2],
    wikidata: Option<String>,
    /// All the names, to compare. Only `added` goes in the file.
    keys: BTreeSet<String>,
    added: BTreeSet<String>,
    /// The smallest population that this `place` can have, and the `population` of OSM.
    least: u32,
    population: u32,
}

impl Matcher {
    /// Keeps the Place if it is a WOF area: the towns and the counties get the OSM names.
    pub fn push(&mut self, p: &Place) {
        let Ok(id) = p.gid.id.parse() else { return };
        if p.gid.source != "whosonfirst" || p.gid.layer == Layer::Postalcode {
            return;
        }
        let at = [p.center.x(), p.center.y()];
        let keys: BTreeSet<String> = p.name.values().flatten().filter_map(|n| key(n)).collect();
        if !LAYERS.contains(&p.gid.layer) {
            self.others.entry(cell(at)).or_default().push((at, keys));
            return;
        }
        let concordances = p.addendum.get("concordances").and_then(|c| serde_json::from_str::<serde_json::Value>(c).ok());
        if let Some(q) = concordances.as_ref().and_then(|c| c["wd:id"].as_str()) {
            self.wikidata.entry(q.to_owned()).or_default().push(self.areas.len());
        }
        self.cells.entry(cell(at)).or_default().push(self.areas.len());
        self.areas.push(Area { id, layer: p.gid.layer, at, keys, population: p.population });
    }

    pub fn read(&self, pbf: &Path, out: &mut Names) -> Result<(), osmpbf::Error> {
        crate::par::pbf_blocks(pbf, crate::par::Part::Nodes..=crate::par::Part::Nodes, nodes, |nodes| {
            for n in nodes {
                for a in self.find(&n) {
                    let (names, population) = out.entry(a.id).or_default();
                    names.extend(n.added.iter().cloned());
                    // WOF has 1,328 for Bhopal, and nothing for many cities. Without it, a village with the same name comes first.
                    if a.population < n.least {
                        *population = n.population.max(n.least).max(*population);
                    }
                }
            }
        })
    }

    /// D86: gives a `locality` for each `city` and `town` that WOF does not have. Returns their number.
    pub fn missing(&self, pbf: &Path, admin: &AdminIndex, mut emit: impl FnMut(Place)) -> Result<u64, osmpbf::Error> {
        let mut count = 0;
        crate::par::pbf_blocks(pbf, crate::par::Part::Nodes..=crate::par::Part::Nodes, nodes, |nodes| {
            for p in nodes.into_iter().filter(|n| self.is_missing(n)).filter_map(|n| locality(n, admin)) {
                count += 1;
                emit(p);
            }
        })?;
        Ok(count)
    }

    /// D87: the communes of WOF in this boundary, if there are two or more and if no area in it or near them has one of the names `keys`.
    pub(super) fn in_commune(&self, boundary: &[Vec<[f64; 2]>], keys: &[String]) -> Vec<i64> {
        let points = || boundary.iter().flatten();
        let cells = |i: usize, f: fn(f64, f64) -> f64, from: f64| (points().map(|p| p[i]).fold(from, f) * 5.0).floor() as i32;
        let (x0, x1, y0, y1) = (cells(0, f64::min, 180.0), cells(0, f64::max, -180.0), cells(1, f64::min, 90.0), cells(1, f64::max, -90.0));
        let all = || (x0..=x1).flat_map(|x| (y0..=y1).map(move |y| (x, y)));
        let near = all().filter_map(|c| self.cells.get(&c)).flatten().map(|&i| &self.areas[i]).filter(|a| a.layer != Layer::County);
        let (found, out): (Vec<&Area>, Vec<&Area>) = near.partition(|a| super::communes::inside(boundary, a.at));
        // The point of Mons in WOF is out of its commune.
        let close = out.into_iter().filter(|o| found.iter().any(|f| km(f.at, o.at) < NAME_KM));
        let same = |known: &BTreeSet<String>| keys.iter().any(|k| known.contains(k));
        // WOF has Anderlecht as a neighbourhood.
        let other = all().filter_map(|c| self.others.get(&c)).flatten().any(|(at, known)| same(known) && super::communes::inside(boundary, *at));
        if other || found.iter().copied().chain(close).any(|a| same(&a.keys)) {
            return Vec::new();
        }
        // Each address has its `localadmin`. Where WOF has only the villages, the name gives a village with a larger
        // population first: "Rebecq" gave "Enghien".
        let communes: Vec<i64> = found.iter().filter(|a| a.layer == Layer::Localadmin).map(|a| a.id).collect();
        if communes.len() < 2 { Vec::new() } else { communes }
    }

    fn is_missing(&self, n: &Node) -> bool {
        let same = |(at, keys): &([f64; 2], BTreeSet<String>)| km(*at, n.at) < NAME_KM && !keys.is_disjoint(&n.keys);
        n.town
            && !n.name.is_empty()
            && !n.keys.is_empty()
            && self.find(n).is_empty()
            && !near_cells(n.at).filter_map(|c| self.others.get(&c)).flatten().any(same)
    }

    /// The areas of this town: the nearest one of each layer with its Wikidata id, else with one of its names.
    /// The nearest, because WOF has the id of Lede on Oordegem too. A far area with the id comes last: WOF has the id of
    /// Boechout (Antwerp) on a hamlet 30 km away.
    fn find(&self, n: &Node) -> Vec<&Area> {
        let nearest = |areas: &[&Area]| -> Vec<usize> {
            let of = |l: &Layer| (0..areas.len()).filter(|&i| areas[i].layer == *l).min_by(|&a, &b| km(areas[a].at, n.at).total_cmp(&km(areas[b].at, n.at)));
            LAYERS.iter().filter_map(of).collect()
        };
        let same = n.wikidata.as_ref().and_then(|q| self.wikidata.get(q)).into_iter().flatten();
        let same: Vec<&Area> = same.map(|&i| &self.areas[i]).filter(|a| km(a.at, n.at) < WIKIDATA_KM).collect();
        let by_id = || nearest(&same).into_iter().map(|i| same[i]).collect();
        if same.iter().any(|a| km(a.at, n.at) < NAME_KM) {
            return by_id();
        }
        let near = near_cells(n.at).filter_map(|c| self.cells.get(&c)).flatten();
        let near: Vec<&Area> = near.map(|&i| &self.areas[i]).filter(|a| km(a.at, n.at) < NAME_KM && !a.keys.is_disjoint(&n.keys)).collect();
        if near.is_empty() { by_id() } else { nearest(&near).into_iter().map(|i| near[i]).collect() }
    }
}

/// Cells of 0.2 degree, about 22 km. Two cells of longitude are more than 10 km up to 76 degrees north.
fn cell([lon, lat]: [f64; 2]) -> (i32, i32) {
    ((lon * 5.0).floor() as i32, (lat * 5.0).floor() as i32)
}

/// The cells that can have a point at 10 km or less.
fn near_cells(at: [f64; 2]) -> impl Iterator<Item = (i32, i32)> {
    let (x, y) = cell(at);
    (x - 2..=x + 2).flat_map(move |x| (y - 1..=y + 1).map(move |y| (x, y)))
}

fn km(a: [f64; 2], b: [f64; 2]) -> f64 {
    111.2 * ((a[0] - b[0]) * ((a[1] + b[1]) / 2.0).to_radians().cos()).hypot(a[1] - b[1])
}

/// The names of a boundary: to compare, and to add.
pub(super) fn boundary_names<'a>(tags: impl Iterator<Item = (&'a str, &'a str)>) -> Option<(Vec<String>, Vec<String>)> {
    // The rule of a village: no translations.
    let n = node(0, [0.0, 0.0], tags.chain([("place", "village")]))?;
    (!n.added.is_empty()).then(|| (n.keys.into_iter().collect(), n.added.into_iter().collect()))
}

fn nodes(block: &osmpbf::PrimitiveBlock) -> Vec<Node> {
    let nodes = block.elements().filter_map(|e| match e {
        Element::Node(n) => node(n.id(), [n.lon(), n.lat()], n.tags()),
        Element::DenseNode(n) => node(n.id(), [n.lon(), n.lat()], n.tags()),
        _ => None,
    });
    nodes.collect()
}

/// `None` if the town is in no country of the region: a PBF file has towns on the other side of the border.
fn locality(n: Node, admin: &AdminIndex) -> Option<Place> {
    let mut parent = admin.hierarchy(n.at[0], n.at[1], Layer::Locality);
    if !["country", "dependency"].iter().any(|pt| parent.contains_key(*pt)) {
        return None;
    }
    let id = format!("node/{}", n.id);
    // The point can be in the polygon of another town.
    parent.insert("locality".into(), vec![ParentRef { id: id.clone(), name: n.name.clone(), abbr: None, source: Some("openstreetmap".into()) }]);
    // The search reads the default names only: they have the English name too.
    let others = n.added.into_iter().filter(|a| *a != n.name);
    let names = std::iter::once(n.name.clone()).chain(others).collect();
    let mut p = Place {
        gid: Gid { source: "openstreetmap".into(), layer: Layer::Locality, id },
        name: BTreeMap::from([("default".to_owned(), names)]),
        address: None,
        center: Point::new(n.at[0], n.at[1]),
        bbox: None,
        parent,
        popularity: 0,
        population: n.population.max(n.least),
        category: Vec::new(),
        addendum: BTreeMap::new(),
        license: "ODbL-1.0".into(),
        family: LicenseFamily::Odbl,
    };
    model::post::apply(&mut p);
    Some(p)
}

fn node<'a>(id: i64, at: [f64; 2], tags: impl Iterator<Item = (&'a str, &'a str)>) -> Option<Node> {
    let tags: HashMap<&str, &str> = tags.collect();
    let place = tags.get("place").filter(|p| PLACES.contains(p))?;
    let name = tags.get("name")?.split(';').next()?.trim().to_owned();
    let (mut keys, mut added) = (BTreeSet::new(), BTreeSet::new());
    for (k, v) in &tags {
        let translated = k.starts_with("name:");
        if !translated && !matches!(*k, "name" | "alt_name" | "official_name") {
            continue;
        }
        for name in v.split(';').map(str::trim).filter(|n| !n.is_empty()) {
            keys.extend(key(name));
            // The translations of a village are often automatic (D62).
            if !translated || matches!(*place, "city" | "town") && (*k == "name:en" || !crate::wof::is_latin(name)) {
                added.insert(name.to_owned());
                added.extend(no_unit(name).map(str::to_owned));
            }
        }
    }
    // Half of the limits of the OSM wiki: 100,000 for a city and 10,000 for a town.
    // A town stays below 5,000: from there, Pelias puts each `locality` before a `localadmin` with 256,000 people.
    let least = match *place {
        "city" => 50_000,
        "town" => 4_999,
        _ => 0,
    };
    // No city has more than 40 million: a larger value is an error.
    let population = tags.get("population").and_then(|p| p.parse().ok()).filter(|p| *p < 40_000_000).unwrap_or(0);
    Some(Node {
        id,
        town: matches!(*place, "city" | "town"),
        name,
        at,
        wikidata: tags.get("wikidata").map(|q| (*q).to_owned()),
        keys,
        added,
        least,
        population,
    })
}

/// "安平县" is also "安平". The name must keep two characters or more.
fn no_unit(name: &str) -> Option<&str> {
    name.strip_suffix(UNITS).filter(|n| n.chars().count() > 1)
}

/// The name with no unit, no accent, no space and no case, to compare two names.
fn key(name: &str) -> Option<String> {
    let name: String =
        no_unit(name).unwrap_or(name).nfkd().filter(|c| !unicode_normalization::char::is_combining_mark(*c)).flat_map(char::to_lowercase).collect();
    let words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let key: String = words.iter().enumerate().filter(|(i, w)| *i == 0 || !LATIN_UNITS.contains(w)).map(|(_, w)| *w).collect();
    (key.chars().count() > 1).then_some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_one_town() {
        assert_eq!(key("安平县"), key("安平"));
        assert_eq!(key("Anping County"), key("Anping Xian"));
        assert_ne!(key("Anping"), key("Anqiu"));
        assert_eq!((key("市"), key("...")), (None, None));
        // "Town" alone is a name.
        assert_eq!(key("Town"), Some("town".into()));

        let area = |id, layer, at, name: &str| Area { id, layer, at, keys: key(name).into_iter().collect(), population: 0 };
        let m = |areas: Vec<Area>, wikidata: &[(&str, usize)]| {
            let mut m = Matcher::default();
            for (i, a) in areas.iter().enumerate() {
                m.cells.entry(cell(a.at)).or_default().push(i);
            }
            m.wikidata = wikidata.iter().map(|(q, i)| ((*q).to_owned(), vec![*i])).collect();
            m.areas = areas;
            m
        };
        let at = [115.52, 38.23];
        let tags =
            [("place", "town"), ("name", "安平县"), ("name:en", "Anping County"), ("name:fr", "Xian d'Anping"), ("wikidata", "Q1"), ("population", "330000")];
        let n = node(7, at, tags.into_iter()).unwrap();
        assert_eq!((n.least, n.population), (4_999, 330_000));
        assert_eq!(n.added.iter().map(String::as_str).collect::<Vec<_>>(), ["Anping County", "安平", "安平县"]);
        let areas = || {
            vec![
                area(1, Layer::Locality, [115.55, 38.23], "Anping"),
                area(2, Layer::Locality, [115.53, 38.23], "Anping"),
                area(3, Layer::Locality, [115.52, 38.23], "Other"),
                area(4, Layer::Locality, [116.9, 38.23], "Anping"),
            ]
        };
        let ids = |m: &Matcher| m.find(&n).iter().map(|a| a.id).collect::<Vec<_>>();
        assert_eq!(ids(&m(areas(), &[])), [2]);
        assert_eq!(ids(&m(areas(), &[("Q1", 2)])), [3]);
        // Two areas with the same Wikidata id: one is an error of WOF.
        let mut two = m(areas(), &[("Q1", 0)]);
        two.wikidata.insert("Q1".into(), vec![0, 2]);
        assert_eq!(ids(&two), [3]);
        // 30 km away, the id loses against a near name, and wins if there is none.
        let far = |name| vec![area(1, Layer::Locality, [115.53, 38.23], name), area(2, Layer::Locality, [115.86, 38.23], "Anping")];
        assert_eq!(ids(&m(far("Anping"), &[("Q1", 1)])), [1]);
        assert_eq!(ids(&m(far("Other"), &[("Q1", 1)])), [2]);
        // A Wikidata id on a far area is an error of the data.
        assert_eq!(ids(&m(areas(), &[("Q1", 3)])), [2]);
        assert!(node(7, at, [("place", "city")].into_iter()).is_none() && node(7, at, [("name", "x"), ("shop", "y")].into_iter()).is_none());
    }

    /// D86: only a town that is in no layer of WOF, and in a country of the region.
    #[test]
    fn a_town_that_wof_does_not_have() {
        let tags = |place| [("place", place), ("name", "蓬溪县;x"), ("name:en", "Pengxi"), ("population", "700000")];
        let n = |place| node(7, [105.7, 30.75], tags(place).into_iter()).unwrap();
        let mut m = Matcher::default();
        assert!(m.is_missing(&n("city")) && m.is_missing(&n("town")) && !m.is_missing(&n("village")));
        let other = |at: [f64; 2]| (cell(at), vec![(at, key("Pengxi").into_iter().collect::<BTreeSet<_>>())]);
        m.others = [other([106.7, 30.75])].into();
        assert!(m.is_missing(&n("city")));
        m.others = [other([105.71, 30.75])].into();
        assert!(!m.is_missing(&n("city")));

        assert!(locality(n("city"), &AdminIndex::new(Vec::new())).is_none());
        let square = vec![vec![[105.0, 30.0], [106.0, 30.0], [106.0, 31.0], [105.0, 31.0], [105.0, 30.0]]];
        let china = admin::AdminArea {
            id: 1,
            placetype: "country".into(),
            name: "China".into(),
            abbr: Some("CHN".into()),
            centroid: (None, None),
            hierarchy: vec![1],
            bbox: None,
            polygons: vec![square],
        };
        let p = locality(n("city"), &AdminIndex::new(vec![china])).unwrap();
        assert_eq!((p.gid.to_string().as_str(), p.population), ("openstreetmap:locality:node/7", 700_000));
        assert_eq!((p.name["default"][0].as_str(), p.parent["locality"][0].name.as_str()), ("蓬溪县", "蓬溪县"));
        assert!(["蓬溪", "Pengxi"].iter().all(|n| p.name["default"].contains(&(*n).to_owned())));
        assert_eq!(p.family, LicenseFamily::Odbl);
    }

    #[test]
    fn the_towns_of_a_merged_commune() {
        let area = |id, at, name: &str| Area { id, layer: Layer::Localadmin, at, keys: key(name).into_iter().collect(), population: 0 };
        let towns = |areas: Vec<Area>, name: &str| {
            let mut m = Matcher::default();
            m.others.entry(cell([5.5, 50.9])).or_default().push(([5.5, 50.9], key("Anderlecht").into_iter().collect()));
            areas.iter().enumerate().for_each(|(i, a)| m.cells.entry(cell(a.at)).or_default().push(i));
            m.areas = areas;
            let mut ids = m.in_commune(&[vec![[5.4, 50.8], [5.6, 50.8], [5.6, 51.0], [5.4, 51.0], [5.4, 50.8]]], &[key(name).unwrap()]);
            ids.sort_unstable();
            ids
        };
        let areas = || {
            vec![
                area(1, [5.52, 50.87], "Bilzen"),
                area(2, [5.49, 50.85], "Hoeselt"),
                area(3, [5.61, 50.87], "Lanaken"),
                area(4, [7.0, 50.87], "Bilzen-Hoeselt"),
            ]
        };
        assert_eq!(towns(areas(), "Bilzen-Hoeselt"), [1, 2]);
        let mut villages = areas();
        villages[1].layer = Layer::Locality;
        assert!(towns(villages, "Bilzen-Hoeselt").is_empty());
        // WOF has the commune, in the boundary or near it.
        assert!(towns(areas(), "Hoeselt").is_empty() && towns(areas(), "Lanaken").is_empty());
        assert!(towns(areas(), "Anderlecht").is_empty());
        // One town is not a merged commune.
        assert!(towns(areas().split_off(1), "Bilzen-Hoeselt").is_empty());
    }
}
