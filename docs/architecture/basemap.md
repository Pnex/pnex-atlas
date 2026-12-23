# Basemap

| Topic | Doc |
|---|---|
| Lexicon | `overview.md` §2 |
| Artifact read and Cache | `storage.md` |
| Stages and Build machine | `build.md` |
| Map of the Dashboard | `ui.md` |

## 1. Summary

The Basemap is the third Service of PNeX Atlas (D97). It gives the background map: vector tiles, styles, fonts and icons. It replaces a separate tile server, for example Martin or TileServer GL. The target users are teams that want the map, the addresses and the routes from one process. The server and the pack of the Artifact have code. The workflow `basemap.yml` publishes the planet in GitHub Releases.

## 2. Concepts

- **Map tile**: one vector tile in the MVT format, at a zoom, a column and a row. The word "Tile" alone is a Valhalla graph file (`routing.md` §2).
- **PMTiles file**: one file that contains all the Map tiles and their index. A reader gets one Map tile with some Range reads.
- **Schema**: the names of the layers and of the fields in the Map tiles. A Style works with one Schema only.
- **Style**: the JSON file that tells MapLibre how to draw the Map tiles.
- **Glyphs**: the font files that MapLibre reads, in ranges of 256 characters.
- **Sprite**: one image with all the icons of a Style, and its JSON index.
- **Basemap artifact**: the Artifact of the Basemap. It contains the Manifest, the PMTiles file, the Styles, the Glyphs, the Sprites and the credits. Each of these parts can be absent (§3.3).
- **Relief**: the heights of the ground, in PNG or WebP tiles with the Terrarium format. MapLibre draws the shadows of the mountains from them.
- **Mapterhorn**: the project that publishes the PMTiles file of the Relief of the planet, for the zooms 0 to 12.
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
3. For a full file, compare its hash with the hash that Protomaps publishes.
4. Pack the PMTiles file with the Styles, the Glyphs, the Sprites and the credits (`geo basemap`).

`geo basemap` reads these folders of `PNEX_ATLAS_WORK`. It stops if one of them is empty. `tools/fetch.py <region> basemap` fills the fonts and the sprites.

| Folder | Content |
|---|---|
| `sources/<region>/basemap/` | one `.pmtiles` file. Without this folder, the Artifact has no Map tiles |
| `sources/basemap/fonts/` | `<font>/<range>.pbf` |
| `sources/basemap/sprites/` | `<name>.json`, `<name>.png`, and the same with `@2x` |

The Styles are in the binary (`crates/geo/basemap/`): `light` and `dark`, each in `fr`, `de`, `it` and `en`. They are the Styles of Protomaps v4, with the buildings in 3D from the zoom 14. Martin serves the same ones for PNeX today.

The Basemap artifact goes to GitHub Releases in parts of 1,800 MiB, as the other Artifacts (`distribution.md` D93). The server already reads an Artifact in parts. The planet file of 2026-12-21 (140 GB) gives 75 parts. No person must put the parts together to use them with `geo run`. The name `world` gives this Artifact (D102).

The Relief is in a second Artifact, with the name `relief`. Its file has 356 GB, thus an operator takes it only if the map must show it: `PNEX_ATLAS_BASEMAP_ARTIFACT="world relief"`.

The workflow `basemap.yml` starts `tools/planet.py`, which needs 6 GB of disk for one of the two files:

1. Download one part of the file from Protomaps or Mapterhorn.
2. Send it to a draft Release, then delete it.
3. Do the steps 1 and 2 again for each part, but keep the first part.
4. Compare the MD5 of the file with the MD5 that its project publishes.
5. Write the Manifest in the first part, and send this part. The Manifest contains the `sha256` of all the bytes, thus the first part goes last.
6. Make the Release public, then change the Channel.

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

- The Channel and the Swap work as in the other Services (`storage.md` §3.3).
- The server checks the `sha256` of the Styles, the Glyphs, the Sprites and the credits. It keeps these files in memory.
- The server never reads the full PMTiles file, so it cannot check its `sha256`. At start, it checks the header, the root directory, the positions of the parts and the last byte.
- The server does not copy the PMTiles file to its disk (D100). It reads each Map tile from the Bucket with a Range read. For a `file://` Artifact, it reads the file in place.
- The index of the planet is too large for the memory. The server keeps the parts that the requests use, 96 MB at most.
- A Swap opens the new file and needs no second copy.
- The server does not decode a Map tile. It sends the bytes of the PMTiles file, with their `Content-Encoding`.
- If a read of the Bucket fails, the Map tile gives HTTP `503`.
- The client draws the map. The server does not make PNG images.

### 3.3 One Artifact or more

`PNEX_ATLAS_BASEMAP_ARTIFACT` can give several URLs, with a space between them (D104). Each one can be in another Bucket. A URL is one of these:

- a Basemap artifact, with all its parts or only some of them. For example, an Artifact can have only Styles.
- a Channel.
- a `.pmtiles` file with no tar around it, for example the file that Martin reads today. It has no Styles and no Glyphs. A second Artifact gives them.

If two Artifacts have the same Map tile or the same file, the first one in the list gives it. Thus put your own Styles before the other Artifacts, to replace a Style with the same name.

Two regions have the same Map tiles at their border and at the small zooms. An extract does not cut the content of a Map tile. Thus each copy is complete, if the two regions come from the same daily file.

### 3.4 Relief

The entry `tiles/relief.pmtiles` of an Artifact contains the Relief. If an Artifact has it, the server adds a `hillshade` layer to each Style, below the water, the roads and the names. A Style with its own `raster-dem` source does not change. Thus the Artifact of the map and the Artifact of the Relief are independent.

### 3.5 URLs in a Style

A Style of the Artifact has no host. Its URLs start with `basemap://`, for example `basemap://tiles.json`. The server writes its own URL in place of `basemap://`. It uses `PNEX_ATLAS_SERVER_URL`, or the headers `Host` and `X-Forwarded-Proto` of the request.

**Caution:** Set `PNEX_ATLAS_SERVER_URL` if a proxy does not send the correct headers. Otherwise a page in `https` gets URLs in `http`, and the browser refuses them.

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
- **D104 Several Artifacts in one Basemap.** The first Artifact that has a Map tile or a file gives it. An Artifact can have only a part of the files, and a `.pmtiles` file works alone. Thus an operator can put its Styles in another Bucket than the Map tiles.
- **D100 No local copy of the PMTiles file.** A tile server such as Martin reads the planet from S3 with no local disk, so the Basemap must not need more. This is an exception to the full copy of `storage.md` §3.2.

## 6. Interfaces

| Route | Content |
|---|---|
| `/basemap/tiles.json` | TileJSON |
| `/basemap/{z}/{x}/{y}` | Map tile |
| `/basemap/relief.json`, `/basemap/relief/{z}/{x}/{y}` | TileJSON and tiles of the Relief. HTTP `404` for the TileJSON if no Artifact has it |
| `/basemap/catalog.json` | names of the Styles, the fonts and the Sprites |
| `/basemap/styles/{name}.json` | Style (`light-fr`, `dark-fr`, …) |
| `/basemap/fonts/{fontstack}/{range}.pbf` | Glyphs |
| `/basemap/sprites/{name}.json`, `.png`, and the same with `@2x` | Sprite |
| `/basemap/health/live`, `/health/ready`, `/metrics`, `/attribution` | same as the other Services. If the Basemap is alone, these routes are at the root too |

| Item | Value |
|---|---|
| Env var | `PNEX_ATLAS_BASEMAP_ARTIFACT`: the same values as `PNEX_ATLAS_ARTIFACT` (`storage.md` §6.1), or a `.pmtiles` file (§3.3) |
| Env var | `PNEX_ATLAS_SERVER_URL`: the URL of the server for the clients, for example `https://map.example.com` (§3.5) |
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
| Relief (Mapterhorn, 151 sources) | open licenses, most of them with a credit. Mapterhorn adds no license | show "© Mapterhorn" with a link to its credits, and keep the list of the sources in `ATTRIBUTION.md` |

A changed copy, or an API that serves the Map tiles, must not have the name "Protomaps". Our name is "PNeX Atlas Basemap".

| Other Schema | License | Result |
|---|---|---|
| OpenMapTiles | BSD-3-Clause and CC-BY-4.0 | permitted, with a visible "© OpenMapTiles" on each map |
| Shortbread | CC0-1.0 | permitted, with no credit for the Schema |

## 7. Remaining work

- Relief of Japan: 6 of the 151 sources come from the Geospatial Information Authority of Japan. Mapterhorn uses them with an approval that has a number (`R 8JHs 131`). It is not clear if another project that distributes the file needs its own approval. The user must choose before the Relief is public.
- Extract of a region from the planet: no code. It is not necessary for an operator who gives the URL of the planet file, because the server reads only the parts that it needs. The center of Paris shows correctly in MapLibre, with the Styles `light-fr` and `dark-fr`.
- More Styles: add the other free Styles of Protomaps if a user asks for them. The PNeX Styles stay out of Atlas. PNeX can put them in a second Artifact.
- Measure the delay of a Map tile on a cloud S3, and the PMTiles file of Belgium at the zooms 14 and 15. No measure exists yet.
- Glyphs: Protomaps has Noto Sans and one font for Devanagari. Check the maps of China, Japan and India with no network.
- Full PMTiles file by Range read, for a client that reads the file itself, for example a 3D globe. The server gives only `z/x/y` today. A public Bucket can give the file.
- PNG images, WMTS and static maps: add them only if a client needs them.
