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
- **Planetiler**: the external tool that makes the PMTiles file from OSM (Java, Apache-2.0).

```mermaid
---
config:
  layout: elk
---
flowchart LR
    osm[OSM planet of the Week] --> planetiler[Planetiler]
    planetiler --> pmtiles[PMTiles file]
    pmtiles --> artifact[Basemap artifact]
    assets[Styles, Glyphs, Sprites] --> artifact
    artifact --> bucket[(Bucket)]
    bucket --> run[Run]
    run --> client[MapLibre client]
```

## 3. Operation

### 3.1 Build

The Build calls Planetiler as a process, as it calls the Valhalla tools (`build.md` D26). Planetiler reads the same OSM data as the Router, so the map and the routes have the same Week. Then `geo` packs the PMTiles file and the assets in a Basemap artifact.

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

- The Basemap uses the `Service` trait of the server. Thus the Channel, the Swap and the `sha256` check work as in the other Services.
- The server does not decode a Map tile. It sends the bytes of the PMTiles file.
- The client draws the map. The server does not make PNG images.

## 4. Requirements

1. `PNEX_ATLAS_BASEMAP_ARTIFACT` must start the Basemap. With no value, the Basemap must be off.
2. A Style must give only URLs of the same server: no font, icon or Map tile from another host.
3. A MapLibre client must show the map with only the URL of the Style.
4. A Map tile that does not exist must give HTTP `204`, not an error.
5. The map must show the credits of OpenStreetMap, and those of the Schema if its license asks for them.
6. The Glyphs must include the scripts of all the regions in service.

## 5. Decisions

- **D97 The Basemap is a Service in the binary.** It reads a PMTiles file in an Artifact, with some routes in the crate `server`. Martin is refused, because PostGIS and its other sources are not necessary here. PNG images are refused, because MapLibre draws on the client and MapLibre Native adds a large C++ part.

## 6. Interfaces

| Route | Content |
|---|---|
| `/basemap/tiles.json` | TileJSON |
| `/basemap/{z}/{x}/{y}` | Map tile |
| `/basemap/styles/{name}.json` | Style (`light`, `dark`) |
| `/basemap/fonts/{fontstack}/{range}.pbf` | Glyphs |
| `/basemap/sprites/{name}.json`, `.png` | Sprite |
| `/basemap/health/live`, `/health/ready`, `/metrics`, `/attribution` | same as the other Services |

| Item | Value |
|---|---|
| Env var | `PNEX_ATLAS_BASEMAP_ARTIFACT`: the same values as `PNEX_ATLAS_ARTIFACT` (`storage.md` §6.1) |
| Bucket key | `artifacts/basemap-<week>-<region>.tar` |

## 7. Remaining work

- Prototype on Belgium: Planetiler, the pack, the routes, then the Dashboard on this Basemap.
- Choose the Schema: OpenMapTiles, Protomaps or Shortbread. This is the user's choice. OpenMapTiles asks for a visible credit. Check the licenses of the two others, and of each Style, font and icon.
- Check that the `pmtiles` crate can read a file inside the Artifact through the Cache. If it cannot, write the small reader.
- Planet: the PMTiles file is about 81 GB (README of Planetiler, 2026). The server copies the full Artifact, and a Swap needs two copies. A planet needs a Cache with a size limit (`storage.md` §7).
- Several regions: decide how the server puts together the Map tiles of two regions at their border.
- PNG images, WMTS and static maps: add them only if a client needs them.
