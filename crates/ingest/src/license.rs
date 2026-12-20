//! The License filter of the OA sources (`docs/architecture/licensing.md` D21, D23), and the Attribution file.

use std::path::Path;

use serde_json::Value;

pub struct License {
    /// The SPDX id.
    pub id: &'static str,
    url: &'static str,
    /// The license texts of the OA catalogue that mean this license.
    texts: &'static [&'static str],
}

/// The Allowlist. The user approved these licenses on 2026-12-15, and PDDL-1.0 on 2026-12-20. A new license needs a new approval, a new text of one
/// of these licenses needs a check of the source.
const ALLOWLIST: [License; 6] = [
    License { id: "CC-BY-4.0", url: "https://creativecommons.org/licenses/by/4.0/", texts: &["CC BY 4.0", "CC-BY 4.0", "CC BY 4.0 (公共データ利用規約 第1.0版 / PDL1.0)"] },
    License { id: "CC0-1.0", url: "https://creativecommons.org/publicdomain/zero/1.0/", texts: &["CC0 1.0", "CC 0", "CC0 1.0 Universal (Public Domain Dedication)"] },
    License {
        id: "PDDL-1.0",
        url: "https://opendatacommons.org/licenses/pddl/1-0/",
        texts: &[
            "Public Domain Dedication and License (PDDL) v1.0",
            "Open Data Commons Public Domain Dedication and License (PDDL)",
            "PDDL 1.0",
            "PDDL",
            "ODC PDDL",
            "Open Data Commons Public Domain Dedication and License (PDDL). LOJIC partners permit users to copy, distribute, store, create derivative works based on, and perform and display such data. Attribution is encouraged but not required: 'Mapping Data Source: LOJIC' and/or a link back to the source dataset.",
        ],
    },
    License { id: "etalab-2.0", url: "https://www.etalab.gouv.fr/wp-content/uploads/2018/11/open-licence.pdf", texts: &["Licence Ouverte Etalab 2.0"] },
    License { id: "DL-DE-BY-2.0", url: "https://www.govdata.de/dl-de/by-2-0", texts: &["dl-de/by-2-0", "DL-DE->BY-2.0", "Datenlizenz Deutschland Namensnennung 2.0"] },
    License { id: "DL-DE-ZERO-2.0", url: "https://www.govdata.de/dl-de/zero-2-0", texts: &["DL-DE->Zero-2.0", "Datenlizenz Deutschland - Zero - Version 2.0", "Datenlizenz Deutschland – Zero – Version 2.0"] },
];

/// The OA sources in the public domain. The text "Public Domain" of the OA catalogue is not sufficient: the site of some
/// of these sources does not confirm it. A new source needs a check of the terms of its owner. `url` gives these terms.
const PUBLIC_DOMAIN: [(&str, License); 4] = [
    ("us/ct/statewide", License { id: "LicenseRef-Public-Domain", url: "https://data.ct.gov/d/m6xx-nb28", texts: &["Public Domain"] }),
    ("us/ma/statewide", License { id: "LicenseRef-Public-Domain", url: "https://www.arcgis.com/home/item.html?id=a0049ad319674c439516b2df1173d8f5", texts: &["Public Domain"] }),
    (
        "us/tx/city_of_houston",
        License {
            id: "LicenseRef-Public-Domain",
            url: "https://www.arcgis.com/home/item.html?id=341d9a73b80941dbb514c5ce6051d55f",
            texts: &["COHGIS information is in the public domain and may be copied without permission; citation of the source is appreciated."],
        },
    ),
    // The owner gives CC0: https://www.arcgis.com/home/item.html?id=8105f26377d2495f8eb8aeed0794fe7c
    ("us/va/statewide", License { id: "CC0-1.0", url: "https://creativecommons.org/publicdomain/zero/1.0/", texts: &["public domain"] }),
];

/// The first part of the Attribution file: the Sources of all the regions.
const ATTRIBUTION: &str = "\
# Attribution

PNeX Pelias changed the data of these sources: it selected, cleaned and joined the records.

- `index/odbl`, `rescue/odbl` and `osm/area-names.bin`: © OpenStreetMap contributors, ODbL-1.0, https://opendatacommons.org/licenses/odbl/1-0/
- `index/open`, `rescue/open`, `admin/` and `placeholder/`: Who's On First, CC-BY-4.0, https://whosonfirst.org/docs/licenses/
- `libpostal/`: libpostal, MIT, https://github.com/openvenues/libpostal
";

/// The license and the credit of the OA source `prefix`, or the reason to exclude it. `catalogue` is the folder `sources`
/// of the repository `openaddresses/openaddresses`.
pub fn of_source(catalogue: &Path, prefix: &str) -> std::io::Result<Result<(&'static License, String), String>> {
    let file = catalogue.join(format!("{prefix}.json"));
    let source = match std::fs::read(&file) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| std::io::Error::other(format!("{}: {e}", file.display())))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && catalogue.is_dir() => return Ok(Err("not in the catalogue".into())),
        Err(e) => return Err(std::io::Error::new(e.kind(), format!("{}: {e}", file.display()))),
    };
    Ok(check(&source, prefix))
}

fn check(source: &Value, prefix: &str) -> Result<(&'static License, String), String> {
    // The name of the file does not give the layer of its addresses: a source with two layers needs a person.
    let [layer] = source["layers"]["addresses"].as_array().map_or(&[][..], Vec::as_slice) else {
        return Err("not exactly one address layer".into());
    };
    let l = &layer["license"];
    let text = l["text"].as_str().map(str::trim).filter(|t| !t.is_empty()).ok_or("no license text")?;
    let public_domain = PUBLIC_DOMAIN.iter().filter(|p| p.0 == prefix).map(|p| &p.1);
    let license = ALLOWLIST.iter().chain(public_domain).find(|a| a.texts.contains(&text)).ok_or_else(|| format!("license {text:?} not in the Allowlist"))?;
    if l["share-alike"] == true {
        return Err("share-alike".into());
    }
    let one_line = |v: &Value| v.as_str().map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|s| !s.is_empty());
    let parts = [one_line(&l["attribution name"]), Some(license.id.into()), Some(license.url.into()), one_line(&layer["website"])];
    Ok((license, format!("- `{prefix}`: {}", parts.into_iter().flatten().collect::<Vec<_>>().join(", "))))
}

/// The Attribution file, with the credits of the OA sources.
pub fn attribution(credits: &[String]) -> String {
    if credits.is_empty() {
        return ATTRIBUTION.into();
    }
    format!("{ATTRIBUTION}\n## OpenAddresses sources in `index/open`\n\n{}\n", credits.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn id(license: Value) -> Result<&'static str, String> {
        check(&json!({"layers": {"addresses": [{"license": license}]}}), "x").map(|l| l.0.id)
    }

    #[test]
    fn only_the_allowlist() {
        assert_eq!(id(json!({"text": "CC-BY 4.0"})), Ok("CC-BY-4.0"));
        assert_eq!(id(json!({"text": "DL-DE->Zero-2.0", "share-alike": false})), Ok("DL-DE-ZERO-2.0"));
        for l in [Value::Null, json!("CC0 1.0"), json!({"url": "https://creativecommons.org/licenses/by/4.0/"}), json!({"text": ""}), json!({"text": "CC BY-NC 4.0"}), json!({"text": "CC BY 4.0", "share-alike": true})] {
            assert!(id(l.clone()).is_err(), "{l}");
        }
        assert!(check(&json!({"layers": {"addresses": [{"license": {"text": "CC0 1.0"}}, {}]}}), "x").is_err());
        assert!(check(&json!({}), "x").is_err());
    }

    #[test]
    fn the_public_domain_is_per_source() {
        let s = json!({"layers": {"addresses": [{"license": {"text": "Public Domain"}}]}});
        assert_eq!(check(&s, "us/ct/statewide").map(|l| l.0.id), Ok("LicenseRef-Public-Domain"));
        assert!(check(&s, "us/co/statewide").is_err());
        assert_eq!(id(json!({"text": "PDDL"})), Ok("PDDL-1.0"));
    }

    #[test]
    fn the_credit_is_in_the_attribution() {
        let s = json!({"layers": {"addresses": [{"website": "https://a.example", "license": {"text": "CC BY 4.0", "attribution name": "City\nof A"}}]}});
        let credit = check(&s, "be/a").unwrap_or_else(|e| panic!("{e}")).1;
        assert_eq!(credit, "- `be/a`: City of A, CC-BY-4.0, https://creativecommons.org/licenses/by/4.0/, https://a.example");
        assert!(attribution(&[credit.clone()]).contains(&credit));
    }

    #[test]
    fn a_catalogue_that_is_not_there_is_an_error() {
        assert!(of_source(Path::new("/does/not/exist"), "be/a").is_err());
        assert!(of_source(Path::new(env!("CARGO_MANIFEST_DIR")), "be/a").unwrap().is_err());
    }
}
