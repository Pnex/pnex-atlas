//! The Rescue Index (D70, `docs/architecture/run.md` §3.8): it finds the Places of a text with typos, or with words that
//! the Pelias queries do not join. The engine is Tachyon. Each entry keeps the address of its document in the Index.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use index::place::{Names, Translations};
use index::tantivy::schema::Schema;
use index::tantivy::{DocAddress, Searcher};
use serde_json::Value;
use tachyon::build::{Builder, Kind, Place};
use tachyon::text;
use tachyon::world::World;

pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// The ISO 639-3 code of each language bit of `tachyon::text`.
const LANGS: [&str; 40] = [
    "deu", "eng", "fra", "nld", "spa", "por", "ita", "pol", "ces", "slk", "rus", "ukr", "kaz", "tur", "bul", "srp", "ron", "hun", "ell", "swe",
    "nor", "dan", "fin", "lit", "lav", "est", "ind", "vie", "ara", "heb", "uzb", "aze", "isl", "sqi", "kat", "hye", "fas", "tha", "kor", "tgl",
];

fn str_of(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

/// ISO alpha-2 code of the country of a stored Place, in lower case. `xx`: no country.
fn country(p: &Value) -> String {
    let code = |pt: &str| index::place::country_code(str_of(&p["parent"][pt][0]["abbr"]));
    code("country").or_else(|| code("dependency")).map_or("xx".into(), str::to_lowercase)
}

/// The names of an Admin area in English and in the languages of the country.
fn translated(id: &str, langs: u64, t: &dyn Names) -> impl Iterator<Item = String> {
    let mut names = id.parse().ok().and_then(|id| t.names_of(id));
    let codes = std::iter::once("eng").chain((0..LANGS.len()).filter(move |i| langs >> i & 1 == 1 && LANGS[*i] != "eng").map(|i| LANGS[i]));
    codes.filter_map(move |l| names.as_mut()?.remove(l))
}

/// The entry of a stored Place. `None`: the layer is not in the Rescue Index.
fn entry(p: &Value, id: u64, cc: String, t: &Translations) -> Option<Place> {
    let layer = str_of(&p["gid"]).split(':').nth(1)?;
    let area = |pt: &str| str_of(&p["parent"][pt][0]["name"]);
    let part = |k: &str| str_of(&p["address"][k][0]).to_owned();
    // `log10`: 1 million gives 0.6.
    let size = |v: &Value, max: f32| ((v.as_f64().unwrap_or(0.0) as f32 + 1.0).log10() / 10.0).min(max);
    let (kind, key, value, atype) = match layer {
        "address" => (Kind::House, "place", "house", "house"),
        "street" => (Kind::Street, "highway", "residential", "street"),
        "venue" => (Kind::Poi, "venue", "venue", ""),
        "locality" => match p["population"].as_u64().unwrap_or(0) {
            100_000.. => (Kind::Place, "place", "city", "city"),
            10_000.. => (Kind::Place, "place", "town", "city"),
            _ => (Kind::Place, "place", "village", "city"),
        },
        "localadmin" => (Kind::Place, "boundary", "administrative", "city"),
        "borough" | "macrohood" | "neighbourhood" | "microhood" => (Kind::Place, "place", "suburb", "district"),
        "county" | "macrocounty" => (Kind::Place, "boundary", "administrative", "county"),
        "region" | "macroregion" => (Kind::Place, "boundary", "administrative", "state"),
        "country" | "dependency" => (Kind::Place, "boundary", "administrative", "country"),
        _ => return None,
    };
    if kind == Kind::House && cc == "xx" {
        // An address is in a country. The sources have points that are far from their country.
        return None;
    }
    let langs = text::country_langs(&cc);
    let mut names: Vec<String> = Vec::new();
    if kind != Kind::House {
        // The default names first, then the other languages.
        let all = p["name"].as_object()?;
        let values = all.get("default").into_iter().chain(all.iter().filter(|(l, _)| *l != "default").map(|(_, v)| v));
        let own = str_of(&p["gid"]).rsplit(':').next().unwrap_or("");
        let own = translated(own, langs, t).filter(|_| kind == Kind::Place);
        for n in values.flat_map(|v| v.as_array().into_iter().flatten()).map(str_of).map(str::to_owned).chain(own) {
            if !n.is_empty() && names.len() < 12 && !names.iter().any(|x| *x == n) {
                names.push(n);
            }
        }
        if names.is_empty() {
            return None;
        }
    }
    // A Tachyon place has three fields for the town and its parts: the first three different names.
    let mut towns: Vec<&str> = Vec::new();
    for pt in ["source_city", "locality", "localadmin", "borough", "neighbourhood"] {
        if !area(pt).is_empty() && towns.iter().all(|t| area(t) != area(pt)) {
            towns.push(pt);
        }
    }
    let town = |i: usize| towns.get(i).copied().unwrap_or("none");
    let fields = [(0u8, town(0)), (1, town(1)), (2, "county"), (3, "region"), (4, town(2))];
    let mut adm_langs = Vec::new();
    for (field, pt) in fields {
        // Four names per field. Their language is not used: the response has the names of the Place.
        let names = translated(str_of(&p["parent"][pt][0]["id"]), langs, t).filter(|n| *n != area(pt)).take(4);
        adm_langs.extend(names.enumerate().map(|(i, n)| (field, i as u8, n)));
    }
    let bbox = p["bbox"].as_array().and_then(|b| Some([b.first()?.as_f64()?, b.get(3)?.as_f64()?, b.get(2)?.as_f64()?, b.get(1)?.as_f64()?]));
    Some(Place {
        kind,
        key: key.into(),
        value: value.into(),
        atype: atype.into(),
        names,
        housenumber: part("number"),
        street: part("street"),
        postcode: if part("zip").is_empty() { area("postalcode").into() } else { part("zip") },
        city: area(town(0)).into(),
        district: area(town(1)).into(),
        county: area("county").into(),
        state: area("region").into(),
        locality: area(town(2)).into(),
        adm_langs,
        cc,
        lon: p["center"][0].as_f64()?,
        lat: p["center"][1].as_f64()?,
        bbox,
        importance: if kind == Kind::Place { 0.1 + size(&p["population"], 0.8) } else { size(&p["popularity"], 0.3) },
        osm_type: b'N',
        osm_id: id,
        ..Place::default()
    })
}

/// The number of Places that the threads read before the builder takes them.
const BATCH: u32 = 1 << 20;

/// Writes the Rescue Index of one Partition in `out`: one file per country.
pub fn build(searcher: &Searcher, schema: &Schema, t: &Translations, out: &Path) -> Result<(), Error> {
    std::fs::create_dir_all(out)?;
    let threads = std::thread::available_parallelism()?.get() as u32;
    let mut builders: BTreeMap<String, Builder> = BTreeMap::new();
    for (ord, segment) in searcher.segment_readers().iter().enumerate() {
        let docs = segment.max_doc();
        for first in (0..docs).step_by(BATCH as usize) {
            let end = (first + BATCH).min(docs);
            let step = BATCH.div_ceil(threads);
            let parts = std::thread::scope(|s| {
                let read = |a: u32| {
                    s.spawn(move || -> index::tantivy::Result<Vec<Place>> {
                        let mut v = Vec::new();
                        for doc in a..(a + step).min(end) {
                            let p = index::place::stored(searcher, schema, DocAddress::new(ord as u32, doc))?;
                            let cc = country(&p);
                            v.extend(entry(&p, ((ord as u64) << 32 | u64::from(doc)) + 1, cc, t));
                        }
                        Ok(v)
                    })
                };
                let parts: Vec<_> = (first..end).step_by(step as usize).map(read).collect();
                parts.into_iter().map(|h| h.join().expect("a reading thread")).collect::<Result<Vec<_>, _>>()
            })?;
            let mut by_country: BTreeMap<String, Vec<Place>> = BTreeMap::new();
            for p in parts.into_iter().flatten() {
                by_country.entry(p.cc.clone()).or_default().push(p);
            }
            for (cc, mut places) in by_country {
                let b = builders.entry(cc).or_insert_with_key(|cc| Builder::new(cc, text::country_langs(cc)));
                b.add_batch(&mut places);
            }
        }
    }
    for (cc, b) in builders {
        b.finish(&out.join(format!("{cc}.idx")), "")?;
    }
    Ok(())
}

/// What to find. The caller applies the other filters to the Places.
pub struct Query<'a> {
    pub text: &'a str,
    /// lat, lon
    pub focus: Option<(f64, f64)>,
    /// west, south, east, north
    pub rect: Option<[f64; 4]>,
    pub limit: usize,
}

/// The Rescue Index of one Partition: the files of each region, and the number of its first document in the Index.
pub struct Rescue(Vec<(World, u32)>);

impl Rescue {
    pub fn open(regions: &[(&Path, u32)]) -> Result<Rescue, Error> {
        let open = |(dir, first): &(&Path, u32)| {
            let mut world = World::open(dir)?;
            // The default is 32 MB, and the world has 492 of these Indexes (D107).
            world.memo = tachyon::memo::Memo::new(64 << 10);
            Ok((world, *first))
        };
        Ok(Rescue(regions.iter().map(open).collect::<Result<_, Error>>()?))
    }

    /// If a file of this Index has data in the one-degree cell of the point.
    pub fn covers(&self, lat: f64, lon: f64) -> bool {
        self.0.iter().flat_map(|(w, _)| &w.shards).any(|s| s.covers(lon, lat))
    }

    /// For each word, if this Index can have it. This reads only the small word filter of each file.
    fn knows(&self, words: &[String]) -> Vec<bool> {
        words.iter().map(|w| self.0.iter().flat_map(|(world, _)| &world.shards).any(|s| s.may_have_word(w))).collect()
    }

    /// The documents that match best, with their score.
    pub fn search(&self, q: &Query) -> Vec<(f32, DocAddress)> {
        let query = tachyon::search::Query {
            q: q.text.to_owned(),
            lat: q.focus.map(|f| f.0),
            lon: q.focus.map(|f| f.1),
            limit: q.limit,
            bbox: q.rect,
            typos: true,
            ..Default::default()
        };
        let mut out = Vec::new();
        for (h, world, first) in self.0.iter().flat_map(|(w, first)| w.search(&query).into_iter().map(move |h| (h, w, first))) {
            let shard = &world.shards[h.shard as usize];
            let mut e = shard.ent(h.ent);
            let id = if h.is_street_house() {
                shard.num_osm_ent(&e, h.num).map(|n| n.1)
            } else {
                shard.ent_cold(&mut e);
                Some(e.osm_id).filter(|id| *id > 0)
            };
            // A street that only its house numbers give has no Place: its middle house answers.
            let id = id.or_else(|| shard.num_osm_ent(&e, e.nnum / 2).map(|n| n.1));
            if let Some(id) = id.map(|id| id - 1) {
                out.push((h.score, DocAddress::new((id >> 32) as u32, id as u32 + first)));
            }
        }
        out
    }
}

/// The Indexes that know the rarest words of the text, at most `max`, the best first (D118). `World::guess` of Tachyon does the
/// same for the countries of one `World`, but each Partition has its own `World`. A word that all the Indexes know has no weight.
pub fn likely(all: &[&Rescue], text: &str, max: usize) -> Vec<usize> {
    let words: Vec<String> = tachyon::search::words_of(text, 0).iter().filter(|w| !w.starts_with(|c: char| c.is_ascii_digit())).cloned().collect();
    let known: Vec<Vec<bool>> = all.iter().map(|r| r.knows(&words)).collect();
    rank(&known, max)
}

/// `known`: for each Index, if it knows each word.
fn rank(known: &[Vec<bool>], max: usize) -> Vec<usize> {
    let weight = |w: usize| (known.len() as f64 / known.iter().filter(|k| k[w]).count().max(1) as f64).ln();
    let score = |k: &Vec<bool>| k.iter().enumerate().filter(|(_, known)| **known).map(|(w, _)| weight(w)).sum::<f64>();
    let mut order: Vec<(f64, usize)> = known.iter().enumerate().map(|(i, k)| (score(k), i)).filter(|(s, _)| *s > 0.0).collect();
    order.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    order.into_iter().take(max).map(|(_, i)| i).collect()
}

/// The languages of the country of a stored Place.
pub fn langs_of(p: &Value) -> u64 {
    text::country_langs(&country(p))
}

/// For each word of the text: 0 if the Place has it, 0.3 if the Place has it with a typo, else 1.
/// `prefix`: the last word can be the start of a word. `langs` sets the abbreviations: to compare two Places, use the
/// same `langs`, then the words of the text are the same.
pub fn costs(text: &str, p: &Value, t: &dyn Names, langs: u64, prefix: bool) -> Vec<f32> {
    let own = langs_of(p);
    let mut have: HashSet<String> = HashSet::new();
    // Also the words without abbreviations: "ledeganckstaat" is near "ledeganckstraat", not near "ledeganckstr".
    let mut add = |s: &str| have.extend(text::words(s, langs).into_iter().chain(text::words(s, 0)));
    for v in p["name"].as_object().into_iter().flat_map(|n| n.values()).chain(["number", "street", "zip", "unit"].map(|k| &p["address"][k])) {
        v.as_array().into_iter().flatten().for_each(|s| add(str_of(s)));
    }
    let gid = str_of(&p["gid"]);
    translated(gid.rsplit(':').next().unwrap_or(""), own, t).filter(|_| gid.starts_with("whosonfirst")).for_each(|n| add(&n));
    // No county: many have the name of their main town, and "10 rue de la Gare, Arlon" is not in another town.
    let parents = p["parent"].as_object().into_iter().flatten().filter(|(pt, _)| !pt.ends_with("county")).map(|(_, v)| v);
    for a in parents.flat_map(|v| v.as_array().into_iter().flatten()) {
        add(str_of(&a["name"]));
        add(str_of(&a["abbr"]));
        translated(str_of(&a["id"]), own, t).for_each(|n| add(&n));
    }
    let words = text::words(text, langs);
    let typed = text::words(text, 0);
    let last = words.len().saturating_sub(1);
    let digit = |w: &str| w.starts_with(|c: char| c.is_ascii_digit());
    let one = |(i, w): (usize, &String)| -> f32 {
        let max = if w.len() >= 8 { 2 } else { 1 };
        // "du", "de", "la": "gare du nord" is also "Gare de Bruxelles-Nord".
        // Not an abbreviation: "avenue" is "av".
        let small = w.chars().count() <= 2 && w.chars().all(char::is_alphabetic) && typed.contains(w) && !(prefix && i == last);
        if small || have.contains(w) || prefix && i == last && have.iter().any(|h| h.starts_with(w.as_str())) {
            0.0
        } else if !digit(w) && w.chars().count() >= 4 && have.iter().any(|h| text::word_distance(w, h, max).is_some()) {
            0.3
        } else {
            1.0
        }
    };
    words.iter().enumerate().map(one).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_indexes_with_the_rare_words_come_first() {
        // The words: "hotel" (all know it), "lyon" (two), "bellecour" (one).
        let known = [vec![true, false, false], vec![true, true, false], vec![true, true, true], vec![true, false, false]];
        assert_eq!(rank(&known, 6), [2, 1]);
        assert_eq!(rank(&known, 1), [2]);
        assert!(rank(&[vec![true], vec![true]], 6).is_empty());
    }

    #[test]
    fn costs_of_words() {
        let p = serde_json::json!({ "gid": "openaddresses:address:1", "name": { "default": ["12 Rue de la Station"] },
            "address": { "number": ["12"], "street": ["Rue de la Station"], "zip": ["1060"] },
            "parent": { "country": [{ "id": "1", "name": "Belgium", "abbr": "BEL" }], "locality": [{ "id": "2", "name": "Ghent" }], "county": [{ "id": "3", "name": "Aalst" }] } });
        let t = Translations::from([(2, [("fra".to_owned(), "Gand".to_owned())].into())]);
        let cost = |text: &str, prefix| costs(text, &p, &t, langs_of(&p), prefix).iter().sum::<f32>();
        assert_eq!(cost("12 rue de la Station, 1060 Gand", false), 0.0);
        assert_eq!(cost("12 rue de la Sttaion, Gand", false), 0.3);
        assert_eq!(costs("Stationstaat", &serde_json::json!({ "name": { "default": ["Stationstraat"] } }), &t, text::NL, false), [0.3]);
        assert_eq!(cost("12 rue du Station, Gand", false), 0.0);
        assert_eq!(cost("12 rue de la Station, Aalst", false), 1.0);
        assert_eq!(cost("12 avenue de la Station, Gand", false), 1.0);
        assert_eq!(cost("13 rue de la Station, Gand", false), 1.0);
        assert_eq!((cost("rue de la Stat", false), cost("rue de la Stat", true)), (1.0, 0.0));
    }
}
