# Data model

| Topic | Doc |
|---|---|
| Lexicon | `overview.md` §2 |
| Users of the model | `ingestion.md`, `run.md` |

## 1. Summary

This doc defines the Place, the one record type of the Geocoder. Each Source gives Places, and the Index and the API read them. The fields follow the Pelias document so that the API output stays the same (D2). The Places table keeps all the Places of one Build in one open format.

## 2. Concepts

- **Place**: see `overview.md` §2.
- **Name**: the label of a Place, one value per language code, plus `default`.
- **Address parts**: house number, street, unit, postcode.
- **Hierarchy**: the Admin areas of the Place. For each placetype: name, id, abbreviation and source, as in the Pelias `parent` object.
- **Source city**: the town that the Source gives (`city` of OA, `addr:city` of OSM), with the key `source_city` in `parent`. It is there only if the commune has another name. Pelias drops it. The Rescue Index reads it (`run.md` D70). If the Place has no `locality` and no `localadmin`, the response gives the Source city as `locality`, with no `locality_gid` (pelias/pelias#936). This occurs in La Réunion, where WOF has no polygon for the towns.
- **Popularity**: a number that ranks the Places. It comes from the Source (WOF population, OSM tags).
- **Address range**: the first and last house numbers on each side of a street segment. Interpolation uses it.

```mermaid
classDiagram
    class Place {
        gid
        layer
        name
        center
        bbox
        popularity
    }
    class AddressParts
    class Hierarchy
    class AddressRange
    Place --> AddressParts : address
    Place --> Hierarchy : parent
    Place --> AddressRange : street only
    Hierarchy --> Place : admin areas
```

## 3. Requirements

1. Each Place must have a unique Gid in one Build.
2. Each Place must have a `center`. A Place without coordinates is not valid.
3. Each Place except a country must have a Hierarchy with its country.
4. The Places table must give the Source license and the License family of each Place (`license`, `family`).

## 4. Decisions

- **D4 Pelias document form.** The `Place` fields follow the Pelias document (`pelias/model`). A dump of the Oracle converts to `Place` without loss. The Build executes the `pelias/model` post scripts (analysis journal §1.3).
- **D5 Places table in GeoParquet.** One Build writes one GeoParquet table with zstd compression. Other people can use it without our code, or build their own Index.

## 5. Interfaces

```rust
pub struct Place {
    pub gid: Gid,                    // source:layer:id, the layer is in the Gid
    pub name: BTreeMap<String, Vec<String>>,  // "default", "en", "fr", ... first = label, others = aliases
    pub address: Option<AddressParts>,
    pub center: Point<f64>,          // WGS84, lon/lat
    pub bbox: Option<Rect<f64>>,
    pub parent: Hierarchy,           // placetype -> [(id, name, abbr, source)]
    pub popularity: u32,
    pub population: u32,
    pub category: Vec<String>,
    pub addendum: BTreeMap<String, String>,  // namespace -> JSON text, as in Pelias
    pub license: String,
    pub family: LicenseFamily,       // odbl | open, see licensing.md
}
```

`Place::from_pelias_json` converts one document of an Oracle dump (D4). The address ranges of the street layer come with interpolation (`run.md` §3.4).

Places table (crate `places`): one file per Partition, `odbl.parquet` and `open.parquet`, zstd level 19, row groups of 262,144 rows. The zstd level changes the write time, not the read time. The writer compresses many row groups and all their columns at the same time. The `geo` key of the file metadata gives the GeoParquet 1.1 metadata. The JSON columns keep the form of the `Place` fields.

| Column | Type | Content |
|---|---|---|
| `gid` | text | `source:layer:id` |
| `source`, `layer` | text | parts of the Gid, for filters |
| `geometry` | WKB Point | `center`, lon/lat |
| `bbox_min_lon`, `bbox_min_lat`, `bbox_max_lon`, `bbox_max_lat` | f64, null | `bbox` |
| `name`, `parent`, `category`, `addendum` | JSON text | the `Place` fields |
| `address` | JSON text, null | `address` |
| `popularity`, `population` | u32 | |
| `license` | text | Source license |

## 6. Remaining work

- List of the WOF layers to keep in the Hierarchy.
- Popularity formula for OSM venues.
