# Basemap

| Topic | Doc |
|---|---|
| Lexicon | `overview.md` §2 |
| Artifact read and Cache | `storage.md` |
| Stages and Build machine | `build.md` |
| Map of the Dashboard | `ui.md` |

## 1. Summary

The Basemap is the third Service of PNeX Atlas (D97). It gives the background map: vector tiles, styles, fonts and icons. It replaces a separate tile server, for example Martin or TileServer GL. The target users are teams that want the map, the addresses and the routes from one process. The server and the pack of the Artifact have code. The download step of the Build has no code yet.

## 2. Concepts

- **Map tile**: one vector tile in the MVT format, at a zoom, a column and a row. The word "Tile" alone is a Valhalla graph file (`routing.md` §2).
- **PMTiles file**: one file that contains all the Map tiles and their index. A reader gets one Map tile with some Range reads.
- **Schema**: the names of the layers and of the fields in the Map tiles. A Style works with one Schema only.
- **Style**: the JSON file that tells MapLibre how to draw the Map tiles.
- **Glyphs**: the font files that MapLibre reads, in ranges of 256 characters.
- **Sprite**: one image with all the icons of a Style, and its JSON index.
- **Basemap artifact**: the Artifact of the Basemap. It contains the Manifest, the PMTiles file, the Styles, the Glyphs, the Sprites and the credits. Each of these parts can be absent (§3.3).
- **Relief**: a PMTiles file with images. Each image gives the height of the ground, in the `terrarium` format.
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
4. Pack the PMTiles file with the Styles, the Glyphs, the Sprites and the credits (`geo basemap`).

`geo basemap` reads these folders of `PNEX_ATLAS_WORK`. It stops if one of them is empty. `tools/fetch.py <region> basemap` fills the fonts and the sprites.

| Folder | Content |
|---|---|
| `sources/<region>/basemap/` | one `.pmtiles` file. Without this folder, the Artifact has no Map tiles |
| `sources/basemap/fonts/` | `<font>/<range>.pbf` |
| `sources/basemap/sprites/` | `<name>.json`, `<name>.png`, and the same with `@2x` |

The Styles are in the binary (`crates/geo/basemap/`): `light` and `dark`, each in `fr`, `de`, `it` and `en`. They are the Styles of Protomaps v4, with the buildings in 3D from the zoom 14. Martin serves the same ones for PNeX today.

We do not publish the Map tiles of the planet (D99). The server can read an Artifact in parts (`distribution.md` D93), but one large file is simpler for an operator.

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
- a `.pmtiles` file with the Relief, for example the planet file of Mapterhorn (<https://mapterhorn.com>). A file with images is the Relief if another file has vector Map tiles (D105). The Dashboard then shows the shadows, the colors of the heights and the ground in 3D.

We do not distribute the Map tiles of the planet. The operator downloads the file from Protomaps (<https://docs.protomaps.com/basemaps/downloads>) and puts it on a private Bucket or on a protected `https://` server (`storage.md` §6.1):

```sh
AWS_ACCESS_KEY_ID=… AWS_SECRET_ACCESS_KEY=… AWS_REGION=my-region AWS_ENDPOINT_URL=https://s3.example.com \
PNEX_ATLAS_BASEMAP_ARTIFACT="s3://my-bucket/planet.pmtiles s3://my-bucket/relief.pmtiles s3://my-bucket/basemap.tar" geo run
```

If two Artifacts have the same Map tile or the same file, the first one in the list gives it. Thus put your own Styles before the other Artifacts, to replace a Style with the same name.

Two regions have the same Map tiles at their border and at the small zooms. An extract does not cut the content of a Map tile. Thus each copy is complete, if the two regions come from the same daily file.

### 3.4 URLs in a Style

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

- **D97 The Basemap is a Service in the binary.** It reads a PMTiles file in an Artifact, with some routes in the crate `server`. Martin is refused, because PostGIS and its other sources are not necessary here. D163 replaces the rest: the server can also draw a PNG image.
- **D99 Protomaps makes the Map tiles, and the operator downloads them.** We do not distribute the planet, because a second copy of a public file has no use. The operator puts the file on its own storage (§3.3). OpenMapTiles is refused, because it asks for one more visible credit. Planetiler stays the way out if Protomaps stops.
- **D104 Several Artifacts in one Basemap.** The first Artifact that has a Map tile or a file gives it. An Artifact can have only a part of the files, and a `.pmtiles` file works alone. Thus an operator can put its Styles in another Bucket than the Map tiles.
- **D160 What one can see from a point.** `/basemap/visibility` gives the visible area, and `/basemap/line-of-sight` tells if two points see each other (§6.2). The server reads the Relief, thus no Build is necessary.
- **D182 A client can read the PMTiles file itself.** `/basemap/pmtiles/{name}.pmtiles` gives one range of the file, for example for a 3D globe (§6.4). The server never gives the full file, because the planet has 137 GB. The Bucket can stay private.
- **D176 The Style of one image is in the request.** The body has changes to the layers, in the form of JSON Merge Patch (RFC 7396), or a full Style. TileServer GL does not have this. An image stops with `503` at the time limit of the request, because an expression can take minutes.
- **D163 The server draws an image of the map on the CPU.** The crate `render` is a small engine in Rust. It reads a MapLibre Style, the Map tiles, the Glyphs and the Sprite. MapLibre Native and `mln-rs` are refused, because they need a graphics driver. The routes are those of TileServer GL (§6.3). The engine does not know the server, thus another program can use it.
- **D105 The Relief is one more file of the Basemap.** It uses the same list of URLs and the same reader. The server sends the images as they are, and MapLibre calculates the shadows and the 3D. We do not distribute this file, as for the Map tiles (D99).
- **D100 No local copy of the PMTiles file.** A tile server such as Martin reads the planet from S3 with no local disk, so the Basemap must not need more. This is an exception to the full copy of `storage.md` §3.2.

## 6. Interfaces

| Route | Content |
|---|---|
| `/basemap/tiles.json` | TileJSON |
| `/basemap/{z}/{x}/{y}` | Map tile |
| `/basemap/relief.json` | TileJSON of the Relief for a source `raster-dem`, or `404` |
| `/basemap/relief/{z}/{x}/{y}` | image of the Relief |
| `/basemap/pmtiles/{name}.pmtiles` | one range of a PMTiles file (D182) |
| `/basemap/visibility` | GeoJSON of the area that is visible from a point (D160) |
| `/basemap/line-of-sight` | if two points see each other (D160) |
| `/basemap/catalog.json` | names of the Styles, the fonts and the Sprites, `relief` (`true` or `false`), and `pmtiles`: the names of the PMTiles files |
| `/basemap/styles/{name}.json` | Style (`light-fr`, `dark-fr`, …) |
| `/basemap/styles/{name}/static/{position}/{width}x{height}.png` | image of the map (D163) |
| `/basemap/fonts/{fontstack}/{range}.pbf` | Glyphs |
| `/basemap/sprites/{name}.json`, `.png`, and the same with `@2x` | Sprite |
| `/basemap/health/live`, `/health/ready`, `/metrics`, `/attribution` | same as the other Services. The root `/health/ready` gives the state of each Service (D92) |

| Item | Value |
|---|---|
| Env var | `PNEX_ATLAS_BASEMAP_ARTIFACT`: the same values as `PNEX_ATLAS_ARTIFACT` (`storage.md` §6.1), or a `.pmtiles` file (§3.3) |
| Env var | `PNEX_ATLAS_SERVER_URL`: the URL of the server for the clients, for example `https://map.example.com` (§3.4) |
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
| Relief (Mapterhorn) | one license for each source (<https://mapterhorn.com/attribution>) | show "© Mapterhorn" with this link. The TileJSON gives it |
| Layer `landcover` (ESA WorldCover) | CC-BY-4.0 | give the credit, or remove the layer |

A changed copy, or an API that serves the Map tiles, must not have the name "Protomaps". Our name is "PNeX Atlas Basemap".

| Other Schema | License | Result |
|---|---|---|
| OpenMapTiles | BSD-3-Clause and CC-BY-4.0 | permitted, with a visible "© OpenMapTiles" on each map |
| Shortbread | CC0-1.0 | permitted, with no credit for the Schema |

### 6.2 Visibility (D160)

The code is in `crates/server/src/visibility.rs`. Without a Relief, the two routes give `501`.

| Route | Parameters |
|---|---|
| `/basemap/visibility` | `lat`, `lon`, `radius` in km (10, 50 at most), `height` of the eyes (1.7 m), `target_height` (0 m) |
| `/basemap/line-of-sight` | `from` and `to` as `lat,lon` (300 km at most), `from_height` and `to_height` (1.7 m) |

- The heights are above the ground, in meters.
- The area is a `MultiPolygon`. `visible` is the visible part of the circle, from 0 to 1.
- If the ground hides the line, `obstacle` gives the worst point and its height above the line.
- The calculation includes the curve of the Earth and the air that bends the light (13 %).
- The area has 720 directions and 400 steps. Thus a step is 25 m for 10 km, and 125 m for 50 km.
- The Relief has no buildings and no trees. In a city, the result is too large.

### 6.3 Static map (D163)

`GET /basemap/styles/light-fr/static/6.13,49.61,14/600x400@2x.png?marker=6.13,49.61`. The code is in `crates/render` and in `crates/server/src/static_map.rs`.

| Part | Values |
|---|---|
| `position` | `lon,lat,zoom`, or `west,south,east,north`, or `auto` for the view of all the paths and markers |
| size | `600x400.png`, or `600x400@2x.png` and `@3x` for a screen with more pixels. A side has 2,048 pixels at most, and the image 8 million |
| `path` | `stroke:red\|width:3\|fill:blue\|lon,lat\|lon,lat`, or `enc:` and an encoded polyline. `enc6:` is for a line of Valhalla. The request can have many paths |
| `marker` | `lon,lat\|color:red\|scale:1.5`: a pin. The request can have many markers |
| `stroke`, `fill`, `width`, `border`, `borderwidth` | the values for the paths that do not have them |
| `latlng=1` | the positions are `lat,lon` |
| `padding`, `maxzoom` | the free space around the view (`0.1` by default), and its largest zoom |

- A `POST` request with the same parameters in a JSON object is for a long path: `{"path": ["enc6:…"], "marker": ["6.13,49.61"]}`.
- The `POST` body can also change the Style for this image (D176). `layers` is a list of changes. Each one has the `id` of a layer and the members to replace. `null` removes a member.
- An unknown `id` is a new layer, and it needs a `type`. It is above the others, or below the layer `before`. `/basemap/styles/{name}.json` gives the `id` of each layer.
- `style` is a full MapLibre Style in place of the one in the URL. It uses the Map tiles, the Glyphs and the Sprites of this server only. The limit is 300 layers and 2 MB. If the layers draw more than 2,000,000 features, the answer is `400`.

  ```json
  {
    "marker": ["6.13,49.61"],
    "layers": [
      { "id": "water", "paint": { "fill-color": "#0a4d8c" } },
      { "id": "pois", "layout": { "visibility": "none" } }
    ]
  }
  ```

- The zoom is the zoom of TileServer GL. It is larger by 1 than the zoom of MapLibre.
- The north is always at the top. A bearing or a pitch gives `400`. The buildings have no height.
- The names can be in Arabic, Hebrew, Thai and Lao. The engine joins the Arabic letters with the forms that the Glyphs have, and it puts each line in the correct direction. A character that the italic font does not have comes from `Noto Sans Regular`.
- The server ignores the name of an image in `marker`: it always draws a pin.
- The image shows the credits of the Map tiles.
- An image of 800 x 500 pixels at `@2x` takes about 0.15 s of one CPU, and the time to read the Map tiles.

### 6.4 PMTiles file (D182)

`new PMTiles("https://map.example.com/basemap/pmtiles/map.pmtiles")` of the JavaScript library `pmtiles` reads the file through the server.

- The names are `map`, `map-2` and the next ones, then `relief`. `catalog.json` gives the names that the server has.
- The request must have a `Range` header with one range. Without it, or out of the file, the response is `416`.
- A response has 8 MiB at most. `Content-Range` says which bytes it has.
- `HEAD` gives the size of the file.
- The `ETag` changes when a Swap changes the file. A request with an old `If-Match` or `If-Range` gets `412`.
- Each request is one read of the Bucket. A client must show the credits of the file, which are in its metadata.

## 7. Remaining work

- Extract of a region from the planet: no code. It is not necessary for an operator who gives the URL of the planet file, because the server reads only the parts that it needs. The center of Paris shows correctly in MapLibre, with the Styles `light-fr` and `dark-fr`.
- More Styles: add the other free Styles of Protomaps if a user asks for them. The PNeX Styles stay out of Atlas. PNeX can put them in a second Artifact.
- Measure the delay of a Map tile on a cloud S3 with a load test. The planet file (137 GB) on a private Bucket works: four Map tiles took 32 to 379 ms from a home connection.
- Glyphs: Protomaps has Noto Sans and one font for Devanagari. Check the maps of China, Japan and India with no network.
- **Static map: scripts of India and South-East Asia.** A name in the script of an Indian language, Khmer, Burmese or Tibetan is absent. These scripts need a shaper and fonts with the joined forms. Use a Style in another language.
- **Static map: density.** An image of 1400 x 1400 pixels at `@2x` in the center of Paris takes 1.2 s. Make the reading of the expressions faster if users ask for large images.
- PNG tiles and WMTS: add them only if a client needs them.
