//! `wof-admin-lookup` `postalCityMap.js` and `usePostalCity.js`: the city of the post office, from the postcode.
//! Pelias uses the tables ASM, GUM, MNP, NLD, PRI, USA and VIR only.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use model::{ParentRef, Place};

const USA_ZIP: [&str; 6] = ["USA", "ASM", "GUM", "MNP", "PRI", "VIR"];

struct City {
    placetype: String,
    area: ParentRef,
    weight: u64,
}

/// ISO code of 3 letters -> postcode -> cities, the best one first.
#[derive(Default)]
pub struct PostalCities(HashMap<String, HashMap<String, Vec<City>>>);

impl PostalCities {
    /// The tables `<CCC>.tsv` and `<CCC>.override.tsv` of a folder. No folder: no table.
    pub fn load(dir: &Path) -> std::io::Result<PostalCities> {
        let mut texts: HashMap<String, [String; 2]> = HashMap::new();
        if dir.exists() {
            for f in std::fs::read_dir(dir)? {
                let path = f?.path();
                let file = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let Some(name) = file.strip_suffix(".tsv") else { continue };
                let (country, i) = name.strip_suffix(".override").map_or((name, 0), |c| (c, 1));
                texts.entry(country.to_owned()).or_default()[i] = std::fs::read_to_string(&path)?;
            }
        }
        Ok(PostalCities(texts.into_iter().map(|(country, [base, over])| (country, table(&base, &over))).collect()))
    }

    pub fn countries(&self) -> Vec<&str> {
        self.0.keys().map(String::as_str).collect()
    }

    /// Puts the city of the post office first. The areas that have the point become aliases.
    pub fn apply(&self, p: &mut Place) {
        let Some(zip) = p.address.as_ref().and_then(|a| a.zip.first()) else { return };
        let country = ["dependency", "country"].iter().find_map(|pt| p.parent.get(*pt)?.first()?.abbr.as_deref());
        let Some(country) = country.map(str::to_uppercase) else { return };
        let Some(cities) = self.0.get(&country).and_then(|t| t.get(&normalize(zip, &country))) else { return };
        for placetype in ["borough", "locality"] {
            let mut areas: Vec<ParentRef> = cities.iter().filter(|c| c.placetype == placetype).map(|c| c.area.clone()).collect();
            if areas.is_empty() {
                continue;
            }
            areas.extend(p.parent.remove(placetype).unwrap_or_default());
            let mut seen = HashSet::new();
            areas.retain(|a| seen.insert(a.id.clone()));
            p.parent.insert(placetype.into(), areas);
            return;
        }
    }
}

fn table(base: &str, over: &str) -> HashMap<String, Vec<City>> {
    // postalcode, wofid, name, abbr, placetype, weight
    let rows = |text: &'_ str, weight: u64| -> Vec<(String, City)> {
        text.lines()
            .filter_map(|line| {
                let c: Vec<&str> = line.split('#').next()?.split('\t').map(str::trim).collect();
                let cell = |i: usize| c.get(i).copied().unwrap_or("");
                if cell(0).is_empty() || cell(1).is_empty() || cell(2).is_empty() {
                    return None;
                }
                let abbr = Some(cell(3).to_owned()).filter(|a| !a.is_empty());
                let area = ParentRef { id: cell(1).split_whitespace().collect(), name: cell(2).into(), abbr, source: None };
                Some((normalize(cell(0), ""), City { placetype: cell(4).into(), area, weight: cell(5).parse().unwrap_or(weight) }))
            })
            .collect()
    };
    let mut out: HashMap<String, Vec<City>> = HashMap::new();
    for (zip, city) in rows(base, 0).into_iter().chain(rows(over, u64::MAX)) {
        out.entry(zip).or_default().push(city);
    }
    // A row with two hyphens disables its postcode.
    out.retain(|_, cities| !cities.iter().any(|c| c.area.id == "-" && c.area.name == "-"));
    for cities in out.values_mut() {
        cities.sort_by_key(|c| std::cmp::Reverse(c.weight));
        let mut seen = HashSet::new();
        cities.retain(|c| seen.insert(c.area.id.clone()));
    }
    out
}

/// `normalizePostcode`: in the USA, the first 5 digits that are together, for example in "CA 94610-2737".
fn normalize(zip: &str, country: &str) -> String {
    if USA_ZIP.contains(&country) {
        if let Some(five) = zip.as_bytes().windows(5).find(|w| w.iter().all(u8::is_ascii_digit)) {
            return String::from_utf8_lossy(five).into_owned();
        }
        return zip.split('-').next().unwrap_or("").chars().filter(char::is_ascii_digit).take(5).collect();
    }
    zip.to_uppercase().split_whitespace().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_like_pelias() {
        let base = "19808\t1\tPike Creek\t\tlocality\t2\n19808\t2\tWilmington\tWIL\tlocality\t45\n11225\t3\tBrooklyn\t\tborough\t9\n11225\t4\tNew York\t\tlocality\t1\n1383 gn\t5\tWeesp\t\tlocality\t1\n";
        let cities = PostalCities([("USA".to_owned(), table(base, "# comment\n53149\t6\tMukwonago\t\tlocality\n11225\t-\t-\n"))].into());
        let t = &cities.0["USA"];
        assert_eq!(t["19808"].iter().map(|c| c.area.name.as_str()).collect::<Vec<_>>(), ["Wilmington", "Pike Creek"]);
        assert!(t.contains_key("53149") && t.contains_key("1383GN") && !t.contains_key("11225"));
        assert_eq!(["CA 94610-2737", "946-10"].map(|z| normalize(z, "USA")), ["94610", "946"]);

        let doc = |zip: &str| {
            let mut p = Place::from_pelias_json(&format!(
                r#"{{"source":"openaddresses","layer":"address","source_id":"x","name":{{"default":"1 X"}},"address_parts":{{"zip":"{zip}"}},"center_point":{{"lon":-75.6,"lat":39.7}},
                "parent":{{"country":["United States"],"country_id":["9"],"country_a":["USA"],"locality":["Pike Creek"],"locality_id":["1"],"locality_a":[null]}}}}"#
            ))
            .unwrap();
            cities.apply(&mut p);
            p.parent["locality"].iter().map(|a| a.name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(doc("19808-1234"), ["Wilmington", "Pike Creek"]);
        assert_eq!(doc("99999"), ["Pike Creek"]);
    }
}
