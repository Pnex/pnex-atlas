# Licensing

| Topic | Doc |
|---|---|
| Lexicon | `overview.md` §2 |
| Research and figures | `docs/journal/2026-12-03-sources-and-licenses.md` |
| Use in the Build | `ingestion.md`, `build.md` |

## 1. Summary

This doc gives the license rules for the data and for the code. The Artifact goes on a public torrent, so each Place must have a license that allows redistribution. A full Artifact with OSM is a Derivative Database under the ODbL. Thus the Build keeps the OSM data and the other data in separate Partitions, and the server searches them together. The code dependencies must have permissive licenses. A copyleft tool can execute only as an external process or service.

**Caution:** This doc is a technical plan, not legal advice. Get a legal check before the first public Week.

## 2. Concepts

- **License family**: a group of data licenses with the same rules for the Artifact. The families are `odbl`, `open` and `excluded`.
- **Partition**: the part of the Places table and of the Index for one License family. A Partition is a separate database.
- **Allowlist**: the list of the OA licenses that the Build accepts, with their texts (§6.1). Their License family is `open`.
- **OA catalogue**: the JSON file of each OA source. It gives the license text and the attribution name.
- **Attribution file**: `ATTRIBUTION.md` in the Artifact. It lists each source and its attribution text.
- **Collective database**: an Artifact that contains separate Partitions, each with its own license.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    osm[OSM] --> odbl[Partition odbl]
    ovd[Overture divisions] --> odbl
    wof[WOF] --> open[Partition open]
    oa[OA, Allowlist] --> open
    gn[Geonames] --> open
    ovp[Overture places] --> open
    oaother[OA, other licenses] --> excl[excluded]
    odbl --> artifact[Artifact]
    open --> artifact
```

## 3. Operation

### 3.1 Partition of a Place

**Danger:** Do not publish an Artifact before the legal checks of §7. The filter reads the license that the OA catalogue gives. It does not prove that this license is correct.

The License filter (`ingestion.md` §2) gives each Place one License family:

1. If the Place comes from OSM or from an ODbL source, the family is `odbl`.
2. If the Place comes from WOF, the family is `open`.
3. If the Place comes from OA and the license text of its source is in the Allowlist, the family is `open`. A source in the public domain must also be in the list of §6.1.
4. In all the other cases, the family is `excluded`. The Build does not read the file of the source, and its log gives the number of addresses and the reason.

A source with no license text, with a share-alike license or with more than one address layer is `excluded`. The license URL alone is not sufficient.

The Build never merges two Places of different Partitions into one Place. The Deduplication between Partitions occurs at query time in the server (`run.md` §3.1). The Hierarchy of an OSM Place contains only Gids and names of Admin areas.

### 3.2 Artifact licenses

| Part | License | Obligation |
|---|---|---|
| Partition `odbl` | ODbL 1.0 | share-alike, attribution "© OpenStreetMap contributors" |
| `osm/area-names.bin` (D77) | ODbL 1.0 | as the Partition `odbl`: it is a separate file, and the Build does not write it in `open` |
| Partition `open` | each source license | attribution per source in the Attribution file |
| `crates/rescue/src/cities.tsv` (D118), in the binary | CC BY 4.0 | attribution "Who's On First" |
| Code of pnex-atlas | MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`) | notice |

An operator who serves the API must show the OSM credit. The OSM credit is "© OpenStreetMap contributors". The operator must also show the credit of each `open` source. Each `/v1/*` response gives the URL of these credits in `geocoding.attribution`, as Pelias does. The page `/pelias/attribution` shows the Attribution file of the Artifact in service.

### 3.3 Code dependencies

```mermaid
---
config:
  layout: elk
---
flowchart TD
    dep[New dependency] --> kind{Linked in the binary?}
    kind -- yes --> perm{MIT, Apache-2.0, BSD, ISC, Zlib, Unicode, CC0?}
    perm -- yes --> ok[Accept]
    perm -- no --> no[Refuse]
    kind -- no, external process --> ext[Accept, keep it unmodified]
```

## 4. Requirements

1. Each Place must have one License family before the Build writes it.
2. The Build must drop each Place of the `excluded` family and give the count per source.
3. The Build must never merge Places of two Partitions.
4. The Artifact must contain the Attribution file, with the license URL of each Partition and of each OA source. The server must refuse an Artifact with no Attribution file.
5. The `/v1/*` responses must contain the URL of the attribution text.
6. `cargo deny check licenses` must pass in CI. It must refuse each license that is not in §3.3.
7. The binary must not link GPL, AGPL or LGPL code.

## 5. Decisions

- **D22 Partitions by License family.** The Artifact is a Collective database: one Partition `odbl`, one Partition `open`. The server searches both. This follows the OSMF Geocoding Guideline: a geocoder can search an OSM database and a non-OSM database together.
- **D23 Allowlist, not blocklist.** A Place without a known license goes to `excluded`. 68 % of the OA address sources have no license text, so the default must be safe. The user approved the licenses of §6.1 between 2026-12-15 and 2026-12-21. The public domain and the terms of one owner are accepted per source, after a check.
- **D24 Copyleft only out of process.** `osmium-tool` (GPL-3.0) executes as a process, and Garage (AGPL-3.0) executes as a service. The binary links only permissive code. This replaces the dependency part of D21.

- **D94 No libpostal model in the public files.** No text gives the license of the model. Its code is MIT. The training used OSM, OA and other data. The server downloads the model from the official release of libpostal, and checks its `sha256`. Each Artifact is 1.9 GB smaller.

## 6. Interfaces

### 6.1 Allowlist

The Allowlist is the table `ALLOWLIST` in `crates/ingest/src/license.rs`. Each entry has the SPDX id, the URL of the license and the texts of the OA catalogue that mean this license.

| License | Attribution |
|---|---|
| `CC-BY-4.0` | yes |
| `CC0-1.0` | no |
| `etalab-2.0` | yes |
| `DL-DE-BY-2.0` | yes |
| `DL-DE-ZERO-2.0` | no |
| `PDDL-1.0` | no |

Some sources have "Public Domain", a URL or nothing in the OA catalogue. That is not sufficient. The table `OWNERS` lists the sources with terms that a person read on the site of their owner. If the OA catalogue changes its text, the filter excludes the source until a new check. `LicenseRef-…` is the license id if SPDX has none.

| Source | Terms of the owner | License id |
|---|---|---|
| `at/countrywide`, `us/dc/statewide` | CC BY 4.0 | `CC-BY-4.0` |
| `us/ky/statewide`, `us/va/statewide` | CC0 | `CC0-1.0` |
| `tw/nwt/regionwide` | OGDL 1.0 | `OGDL-Taiwan-1.0` |
| `ca/countrywide`, `ch/countrywide`, `fo/countrywide`, `gl/countrywide`, `hr/countrywide`, `mx/countrywide`, `rs/countrywide` | open terms of the owner, with a credit | `LicenseRef-<owner>` |
| `us/countrywide` | not subject to copyright, "without limitation or restriction". Some states forbid its use as a mailing list, and the credit says it | `LicenseRef-Public-Domain` |
| `us/ct/statewide`, `us/tx/city_of_houston` | public domain | `LicenseRef-Public-Domain` |
| `us/ma/statewide` | public records, "may be used by anyone for their purposes", with a credit | `LicenseRef-Public-Domain` |

The table `REFUSED` lists the sources with a correct text in the OA catalogue, but with other terms on the site of the owner. Liechtenstein is in it, because a copy must keep the same terms.

The OA catalogue is the folder `sources` of the repository `openaddresses/openaddresses`. The Build reads it in `<PNEX_ATLAS_WORK>/sources/openaddresses/`. If this folder is not there, the Build stops.

### 6.2 `deny.toml`

`deny.toml` contains the licenses of §3.3 and the targets: Linux amd64, Linux arm64 and WebAssembly (the UI). The command is `cargo deny --all-features check licenses`.

The file has one exception, `webpki-root-certs` (CDLA-Permissive-2.0). No target links this crate, but `cargo deny` reports it when it reads all the targets together.

## 7. Remaining work

- Legal check: can CC BY 4.0 data be in a Collective database next to an ODbL Partition? Do the WOF names in the Hierarchy of an OSM Place bring CC BY data into the `odbl` Partition?
- Legal check: WOF records with an OSM source (`src:geom`) must go to `odbl`. Count these records.
- Legal check: the name "PNeX Atlas". The MIT license of Pelias gives rights on the code, not on the name. The notices of the ported code are in `THIRD-PARTY-NOTICES.md`.
- Parser data: libpostal dictionaries (MIT), WOF name lists (CC-BY), chromium-i18n address data (license not written in `pelias/parser`). Check the chromium-i18n license before we copy it.
- The CI executes the check of §6.2 for each push.
- Before the first public Week, compare the license on the site of each OA source with the OA catalogue.
- Other licenses: the user must approve each new Allowlist entry.
- Sources with unclear terms stay out of the Build (user decision, 2026-12-21). They are Poland, South Korea, Chile, Uruguay, Singapore, Hong Kong and Indiana. Find a clear official text, or ask the owners. The journal `2026-12-21-licenses-of-the-world.md` has the details.
- Public domain: 69 OA sources with this text are not in `OWNERS`. The site of Colorado (2.8 million addresses) gives only a disclaimer. The site of New Mexico (1.1 million) did not answer. Check their terms, or ask the owners.
- Massachusetts: the terms permit the use by anyone, but they do not name the redistribution. Include them in the legal check.
- The addresses of Delaware and Wuhan have no license text in the OA catalogue, thus they are `excluded`. Ask the owners of the data, or find another source.
