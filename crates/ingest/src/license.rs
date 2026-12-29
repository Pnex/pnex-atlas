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
    License {
        id: "CC-BY-4.0",
        url: "https://creativecommons.org/licenses/by/4.0/",
        texts: &["CC BY 4.0", "CC-BY 4.0", "CC BY 4.0 (公共データ利用規約 第1.0版 / PDL1.0)"],
    },
    License {
        id: "CC0-1.0",
        url: "https://creativecommons.org/publicdomain/zero/1.0/",
        texts: &["CC0 1.0", "CC 0", "CC0 1.0 Universal (Public Domain Dedication)"],
    },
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
    License {
        id: "DL-DE-BY-2.0",
        url: "https://www.govdata.de/dl-de/by-2-0",
        texts: &["dl-de/by-2-0", "DL-DE->BY-2.0", "Datenlizenz Deutschland Namensnennung 2.0"],
    },
    License {
        id: "DL-DE-ZERO-2.0",
        url: "https://www.govdata.de/dl-de/zero-2-0",
        texts: &["DL-DE->Zero-2.0", "Datenlizenz Deutschland - Zero - Version 2.0", "Datenlizenz Deutschland – Zero – Version 2.0"],
    },
];

/// An OA source with terms that a person read on the site of its owner. The OA catalogue has only "Public Domain", a URL or nothing for
/// these sources, and that is not sufficient. A new source needs this check and the approval of the user.
struct Owner {
    source: &'static str,
    /// Its credit, if the OA catalogue has none.
    name: &'static str,
    /// `texts` has the text or the URL of the OA catalogue on the day of the check: if it changes, the source needs a new check.
    license: License,
}

const fn owner(source: &'static str, name: &'static str, id: &'static str, url: &'static str, texts: &'static [&'static str]) -> Owner {
    Owner { source, name, license: License { id, url, texts } }
}

const CC_BY: &str = "https://creativecommons.org/licenses/by/4.0/";
const CC0: &str = "https://creativecommons.org/publicdomain/zero/1.0/";
const PUBLIC_DOMAIN: &str = "LicenseRef-Public-Domain";

const OWNERS: [Owner; 16] = [
    owner("at/countrywide", "", "CC-BY-4.0", CC_BY, &["CC BY 4.0 DEED"]),
    owner(
        "ca/countrywide",
        "",
        "LicenseRef-Statistics-Canada",
        "https://www.statcan.gc.ca/en/reference/licence",
        &["https://www.statcan.gc.ca/en/reference/licence"],
    ),
    owner(
        "ch/countrywide",
        "",
        "LicenseRef-swisstopo",
        "https://www.swisstopo.admin.ch/de/nutzungsbedingungen-kostenlose-geodaten-und-geodienste",
        &[
            "Die kostenlosen Geodaten und Geodienste von swisstopo dürfen genutzt, verbreitet und zugänglich gemacht werden. Weiter dürfen sie angereichert, bearbeitet sowie auch kommerziell genutzt werden.",
        ],
    ),
    owner("fo/countrywide", "", "LicenseRef-Umhvorvisstovan", FAROE, &[FAROE]),
    owner("gl/countrywide", "", "LicenseRef-Asiaq", GREENLAND, &[GREENLAND]),
    owner(
        "hr/countrywide",
        "Državna geodetska uprava",
        "LicenseRef-Otvorena-dozvola",
        "https://data.gov.hr/otvorena-dozvola",
        &["no limitations to public access"],
    ),
    owner(
        "mx/countrywide",
        "",
        "LicenseRef-INEGI",
        "https://en.www.inegi.org.mx/contenidos/inegi/doc/terminos_info_t.pdf",
        &["INEGI TERMS OF FREE USE OF INFORMATION"],
    ),
    owner("rs/countrywide", "Republički geodetski zavod", "LicenseRef-data.gov.rs", "https://data.gov.rs/sr/terms/", &["https://data.gov.rs/sr/terms/"]),
    owner("tw/nwt/regionwide", "", "OGDL-Taiwan-1.0", "https://data.gov.tw/license", &["Open Government Data License, version 1.0"]),
    owner("us/ct/statewide", "", PUBLIC_DOMAIN, "https://data.ct.gov/d/m6xx-nb28", &["Public Domain"]),
    owner("us/dc/statewide", "DC Office of the Chief Technology Officer", "CC-BY-4.0", CC_BY, &["https://dc.gov/page/terms-and-conditions-use-district-data"]),
    // The owner gives CC0: https://www.arcgis.com/home/item.html?id=2834b20ab27c4b599759a873e9e2b4d2
    owner("us/ky/statewide", "Kentucky 911 Services Board", "CC0-1.0", CC0, &[""]),
    owner("us/ma/statewide", "", PUBLIC_DOMAIN, "https://www.arcgis.com/home/item.html?id=a0049ad319674c439516b2df1173d8f5", &["Public Domain"]),
    owner(
        "us/tx/city_of_houston",
        "",
        PUBLIC_DOMAIN,
        "https://www.arcgis.com/home/item.html?id=341d9a73b80941dbb514c5ce6051d55f",
        &["COHGIS information is in the public domain and may be copied without permission; citation of the source is appreciated."],
    ),
    // The owner gives CC0: https://www.arcgis.com/home/item.html?id=8105f26377d2495f8eb8aeed0794fe7c
    owner("us/va/statewide", "", "CC0-1.0", CC0, &["public domain"]),
    owner(
        "us/countrywide",
        "National Address Database, US Department of Transportation and its partners. It is not a mailing list: laws of some states forbid this use",
        PUBLIC_DOMAIN,
        NAD,
        &[NAD],
    ),
];

const FAROE: &str = "https://www.foroyakort.fo/um-foeroyakort/terms-and-conditions-in-english";
const GREENLAND: &str = "https://kortforsyning.asiaq.gl/Downloads/EN_Terms%20of%20use.pdf";
const NAD: &str = "https://www.transportation.gov/mission/open/gis/national-address-database/national-address-database-nad-disclaimer";

/// The OA catalogue has a correct license text for these sources, but the terms of the owner do not permit our use.
/// Liechtenstein: a copy must keep the same terms.
const REFUSED: [&str; 1] = ["li/countrywide"];

/// The first part of the Attribution file: the Sources of all the regions.
const ATTRIBUTION: &str = "\
# Attribution

PNeX Atlas changed the data of these sources: it selected, cleaned and joined the records.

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
    if REFUSED.contains(&prefix) {
        return Err("the terms of the owner do not permit this use".into());
    }
    let l = &layer["license"];
    let filled = |v: &Value| v.as_str().map(|t| t.trim().to_owned()).filter(|t| !t.is_empty());
    let text = filled(&l["text"]);
    let said = text.clone().or_else(|| filled(&l["url"])).or_else(|| filled(l)).unwrap_or_default();
    let owner = OWNERS.iter().find(|o| o.source == prefix && o.license.texts.contains(&said.as_str()));
    let license = match owner {
        Some(o) => &o.license,
        None => {
            let text = text.ok_or("no license text")?;
            ALLOWLIST.iter().find(|a| a.texts.contains(&text.as_str())).ok_or_else(|| format!("license {text:?} not in the Allowlist"))?
        }
    };
    if l["share-alike"] == true {
        return Err("share-alike".into());
    }
    let one_line = |v: &Value| v.as_str().map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|s| !s.is_empty());
    let name = one_line(&l["attribution name"]).or_else(|| owner.map(|o| o.name.to_owned()).filter(|n| !n.is_empty()));
    let parts = [name, Some(license.id.into()), Some(license.url.into()), one_line(&layer["website"])];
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
        for l in [
            Value::Null,
            json!("CC0 1.0"),
            json!({"url": "https://creativecommons.org/licenses/by/4.0/"}),
            json!({"text": ""}),
            json!({"text": "CC BY-NC 4.0"}),
            json!({"text": "CC BY 4.0", "share-alike": true}),
        ] {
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
    fn the_terms_that_a_person_read() {
        let of = |license: Value, prefix: &str| check(&json!({"layers": {"addresses": [{"license": license}]}}), prefix).map(|(l, credit)| (l.id, credit));
        assert_eq!(of(json!({"url": NAD}), "us/countrywide").unwrap().0, PUBLIC_DOMAIN);
        assert!(of(Value::Null, "us/ky/statewide").unwrap().1.contains("Kentucky 911"));
        assert_eq!(of(json!("https://dc.gov/page/terms-and-conditions-use-district-data"), "us/dc/statewide").unwrap().0, "CC-BY-4.0");
        // Another source, or other terms: a person must read them.
        assert!(of(Value::Null, "us/nowhere/statewide").is_err() && of(json!({"url": "https://a.example"}), "us/countrywide").is_err());
        assert!(of(json!({"text": "CC BY 4.0"}), "li/countrywide").is_err());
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
