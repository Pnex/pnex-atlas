//! D77: the OSM names of the WOF areas. WOF does not have the local name of many towns, and OSM has it. The names
//! stay in their own ODbL file: the Build does not write them in the `open` Partition.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use model::{Layer, Place};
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
}

struct Node {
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
    /// Keeps the Place if it is a WOF town or county.
    pub fn push(&mut self, p: &Place) {
        let Ok(id) = p.gid.id.parse() else { return };
        if p.gid.source != "whosonfirst" || !LAYERS.contains(&p.gid.layer) {
            return;
        }
        let concordances = p.addendum.get("concordances").and_then(|c| serde_json::from_str::<serde_json::Value>(c).ok());
        if let Some(q) = concordances.as_ref().and_then(|c| c["wd:id"].as_str()) {
            self.wikidata.entry(q.to_owned()).or_default().push(self.areas.len());
        }
        let at = [p.center.x(), p.center.y()];
        self.cells.entry(cell(at)).or_default().push(self.areas.len());
        let keys = p.name.values().flatten().filter_map(|n| key(n)).collect();
        self.areas.push(Area { id, layer: p.gid.layer, at, keys, population: p.population });
    }

    pub fn read(&self, pbf: &Path, out: &mut Names) -> Result<(), osmpbf::Error> {
        let nodes = |block: &osmpbf::PrimitiveBlock| {
            let nodes = block.elements().filter_map(|e| match e {
                Element::Node(n) => node([n.lon(), n.lat()], n.tags()),
                Element::DenseNode(n) => node([n.lon(), n.lat()], n.tags()),
                _ => None,
            });
            nodes.collect::<Vec<_>>()
        };
        crate::par::pbf_blocks(pbf, nodes, |nodes| {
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
        let (x, y) = cell(n.at);
        let near = (x - 2..=x + 2).flat_map(|x| (y - 1..=y + 1).map(move |y| (x, y))).filter_map(|c| self.cells.get(&c)).flatten();
        let near: Vec<&Area> = near.map(|&i| &self.areas[i]).filter(|a| km(a.at, n.at) < NAME_KM && !a.keys.is_disjoint(&n.keys)).collect();
        if near.is_empty() { by_id() } else { nearest(&near).into_iter().map(|i| near[i]).collect() }
    }
}

/// Cells of 0.2 degree, about 22 km. Two cells of longitude are more than 10 km up to 76 degrees north.
fn cell([lon, lat]: [f64; 2]) -> (i32, i32) {
    ((lon * 5.0).floor() as i32, (lat * 5.0).floor() as i32)
}

fn km(a: [f64; 2], b: [f64; 2]) -> f64 {
    111.2 * ((a[0] - b[0]) * ((a[1] + b[1]) / 2.0).to_radians().cos()).hypot(a[1] - b[1])
}

fn node<'a>(at: [f64; 2], tags: impl Iterator<Item = (&'a str, &'a str)>) -> Option<Node> {
    let tags: HashMap<&str, &str> = tags.collect();
    let place = tags.get("place").filter(|p| PLACES.contains(p))?;
    tags.get("name")?;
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
    Some(Node { at, wikidata: tags.get("wikidata").map(|q| (*q).to_owned()), keys, added, least, population })
}

/// "安平县" is also "安平". The name must keep two characters or more.
fn no_unit(name: &str) -> Option<&str> {
    name.strip_suffix(UNITS).filter(|n| n.chars().count() > 1)
}

/// The name with no unit, no accent, no space and no case, to compare two names.
fn key(name: &str) -> Option<String> {
    let name: String = no_unit(name).unwrap_or(name).nfkd().filter(|c| !unicode_normalization::char::is_combining_mark(*c)).flat_map(char::to_lowercase).collect();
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
        let tags = [("place", "town"), ("name", "安平县"), ("name:en", "Anping County"), ("name:fr", "Xian d'Anping"), ("wikidata", "Q1"), ("population", "330000")];
        let n = node(at, tags.into_iter()).unwrap();
        assert_eq!((n.least, n.population), (4_999, 330_000));
        assert_eq!(n.added.iter().map(String::as_str).collect::<Vec<_>>(), ["Anping County", "安平", "安平县"]);
        let areas = || vec![area(1, Layer::Locality, [115.55, 38.23], "Anping"), area(2, Layer::Locality, [115.53, 38.23], "Anping"), area(3, Layer::Locality, [115.52, 38.23], "Other"), area(4, Layer::Locality, [116.9, 38.23], "Anping")];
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
        assert!(node(at, [("place", "city")].into_iter()).is_none() && node(at, [("name", "x"), ("shop", "y")].into_iter()).is_none());
    }
}
