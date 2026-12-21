# Basemap

| Topic | Doc |
|---|---|
| Lexicon | `overview.md` §2 |
| Artifact read and Cache | `storage.md` |
| Stages and Build machine | `build.md` |
| Map of the Dashboard | `ui.md` |

## 1. Summary

The Basemap is the third Service of PNeX Atlas (D97). It gives the background map: vector tiles, styles, fonts and icons. It replaces a separate tile server, for example Martin or TileServer GL. The target users are teams that want the map, the addresses and the routes from one process. This document is the design. The Basemap has no code yet.

## 2. Concepts

- **Map tile**: one vector tile in the MVT format, at a zoom, a column and a row. The word "Tile" alone is a Valhalla graph file (`routing.md` §2).
- **PMTiles file**: one file that contains all the Map tiles and their index. A reader gets one Map tile with some Range reads.
- **Schema**: the names of the layers and of the fields in the Map tiles. A Style works with one Schema only.
- **Style**: the JSON file that tells MapLibre how to draw the Map tiles.
- **Glyphs**: the font files that MapLibre reads, in ranges of 256 characters.
- **Sprite**: one image with all the icons of a Style, and its JSON index.
- **Basemap artifact**: the Artifact of the Basemap. It contains the Manifest, the PMTiles file, the Styles, the Glyphs, the Sprites and the credits.
- **Protomaps**: the project that publishes the PMTiles file of the planet, with its Schema, Styles, Glyphs and Sprites.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    protomaps[Protomaps daily file] --> pmtiles[PMTiles file of the region]
    pmtiles --> artifact[Basemap artifact]
    assets[Styles, Glyphs, Sprites] --> artifact
    artifact --> bucket[(Bucket)]
    bucket --> run[Run]
    run --> client[MapLibre client]
```

## 3. Operation

### 3.1 Build

The Build does not make Map tiles (D99). Protomaps publishes a PMTiles file of the planet each day, and keeps the files of one week.

1. Select one daily file, and write its name in the Manifest.
2. Copy the file, or only the area of the region (`pmtiles extract`).
3. For a full file, compare its BLAKE3 hash with the hash that Protomaps publishes.
4. Pack the PMTiles file with the Styles, the Glyphs, the Sprites and the credits.

The Basemap artifact goes to GitHub Releases in parts of 1,800 MiB, as the other Artifacts (`distribution.md` D93). The server already reads an Artifact in parts. The planet file of 2026-12-21 (140 GB) gives 75 parts. No person must put the parts together to use them with `geo run`.

The OSM data of the map can be some days newer or older than the data of the routes.

### 3.2 Run

```mermaid
sequenceDiagram
    participant C as MapLibre client
    participant R as Run
    participant A as Basemap artifact
    C->>R: GET Style
    R-->>C: Style with the URLs of this server
    C->>R: GET Map tile z/x/y
    R->>A: read the index, then the Map tile
    A-->>R: compressed bytes
    R-->>C: the same bytes
```

- The Basemap uses the `Service` trait of the server. Thus the Channel and the Swap work as in the other Services. The `sha256` check is open (§7).
- The server does not copy the PMTiles file to its disk (D100). It keeps the index in memory, and reads each Map tile from the Bucket with a Range read. For a `file://` Artifact, it reads the file in place.
- A Swap opens the new file and needs no second copy.
- The server does not decode a Map tile. It sends the bytes of the PMTiles file.
- The client draws the map. The server does not make PNG images.

## 4. Requirements

1. `PNEX_ATLAS_BASEMAP_ARTIFACT` must start the Basemap. With no value, the Basemap must be off.
2. A Style must give only URLs of the same server: no font, icon or Map tile from another host.
3. A MapLibre client must show the map with only the URL of the Style.
4. A Map tile that does not exist must give HTTP `204`, not an error.
5. The map must show the credits of OpenStreetMap, and the credit of ESA WorldCover if the Style draws the layer `landcover`.
6. The Glyphs must include the scripts of all the regions in service.

## 5. Decisions

- **D97 The Basemap is a Service in the binary.** It reads a PMTiles file in an Artifact, with some routes in the crate `server`. Martin is refused, because PostGIS and its other sources are not necessary here. PNG images are refused, because MapLibre draws on the client and MapLibre Native adds a large C++ part.
- **D99 Protomaps makes the Map tiles, and we distribute them.** The Build copies a daily file of Protomaps, for the planet or for one region. Its licenses permit this (§6.1). OpenMapTiles is refused, because it asks for one more visible credit. Planetiler stays the way out if Protomaps stops.
- **D100 No local copy of the PMTiles file.** A tile server such as Martin reads the planet from S3 with no local disk, so the Basemap must not need more. This is an exception to the full copy of `storage.md` §3.2.

## 6. Interfaces

| Route | Content |
|---|---|
| `/basemap/tiles.json` | TileJSON |
| `/basemap/{z}/{x}/{y}` | Map tile |
| `/basemap/styles/{name}.json` | Style (`light-fr`, `dark-fr`, …) |
| `/basemap/fonts/{fontstack}/{range}.pbf` | Glyphs |
| `/basemap/sprites/{name}.json`, `.png` | Sprite |
| `/basemap/health/live`, `/health/ready`, `/metrics`, `/attribution` | same as the other Services |

| Item | Value |
|---|---|
| Env var | `PNEX_ATLAS_BASEMAP_ARTIFACT`: the same values as `PNEX_ATLAS_ARTIFACT` (`storage.md` §6.1) |
| Bucket key | `artifacts/basemap-<week>-<region>.tar` |

### 6.1 Licenses

Checked on 2026-12-21 in the repositories and on the sites of the projects. All these licenses permit commercial use.

| Part | License | What we must do |
|---|---|---|
| Protomaps Map tiles | ODbL Produced Work | show "© OpenStreetMap" with a link to its license |
| Protomaps Schema | MIT (Tilezen) | keep the notice |
| Protomaps Styles | CC0 for the design, BSD-3-Clause for the code | keep the notice of the code |
| Glyphs (Noto Sans) | SIL OFL | keep `OFL.txt` |
| Sprites | MIT | keep the notice |
| Natural Earth | public domain | nothing |
| Layer `landcover` (ESA WorldCover) | CC-BY-4.0 | give the credit, or remove the layer |
| Crate `pmtiles` | MIT or Apache-2.0 | keep the notice |

A changed copy, or an API that serves the Map tiles, must not have the name "Protomaps". Our name is "PNeX Atlas Basemap".

| Other Schema | License | Result |
|---|---|---|
| OpenMapTiles | BSD-3-Clause and CC-BY-4.0 | permitted, with a visible "© OpenMapTiles" on each map |
| Shortbread | CC0-1.0 | permitted, with no credit for the Schema |

## 7. Remaining work

- Prototype on Belgium: the copy of the region, the pack, the routes, then the Dashboard on this Basemap.
- Check that the `pmtiles` crate can read a file inside the tar, at an offset. If it cannot, write the small reader.
- Styles: a palette and a language per Style (`fr`, `en`, `de`, `it`), as the PNeX Styles that Martin serves today.
- Reads with no copy (D100): the code of `storage.md` §3.2 always copies the Artifact. Write the direct read, then measure its delay on a cloud S3. Decide how to check the `sha256`, because the server never reads the full file.
- `geo publish` for the Basemap artifact: it reads only `geo-<week>-<region>.tar` today.
- Copy of the planet with a small disk: read one part from Protomaps, send it to GitHub, delete it, then read the next one. The Manifest is in the first part and needs the `sha256` of the full file. Thus send the first part last. Test if a machine of GitHub can do this in its time limit.
- Measure the PMTiles file of Belgium at the zooms 14 and 15. No measure exists yet.
- Glyphs: Protomaps has Noto Sans and one font for Devanagari. Check the maps of China, Japan and India with no network.
- Several regions: decide how the server puts together the Map tiles of two regions at their border.
- PNG images, WMTS and static maps: add them only if a client needs them.
