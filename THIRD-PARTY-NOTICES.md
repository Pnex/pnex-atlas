# Third-party notices

PNeX Pelias ports logic and tables from the projects below, or ships their files. Each project keeps its license. The data sources (OpenStreetMap, OpenAddresses, Who's On First, Geonames) have their own licenses: see `docs/architecture/licensing.md`.

| Project | What PNeX Pelias uses | Where | License |
|---|---|---|---|
| [Pelias](https://github.com/pelias) (api, model, schema, placeholder, pip-service) | the logic of the sanitizers, queries, dedupe, labels and analyzers | `crates/` | MIT, Copyright (c) 2014 Pelias Contributors |
| [remove-accents](https://github.com/tyxla/remove-accents) 0.4.2 | the accent table | `crates/server/src/data/accents.json` | MIT, Copyright (c) 2015 Marin Atanasov |
| [iso-639-3](https://github.com/wooorm/iso-639-3) 1.2.0 | the language table | `crates/server/src/data/languages.json` | MIT, Copyright (c) 2014 Titus Wormer |
| [locale](https://github.com/jed/locale) 0.1.0 | the best match of `Accept-Language` | `crates/server/src/sanitize.rs` | MIT, Copyright (c) 2012 Jed Schmidt |
| [geolib](https://github.com/manuelbieh/geolib) 3.3.14 | the distance formula of `/v1/reverse` | `crates/server/src/lib.rs` | MIT, Copyright (c) 2018 Manuel Bieh |
| [MapLibre GL JS](https://github.com/maplibre/maplibre-gl-js) 6.10.0 | the map of the Dashboard | `crates/ui/assets/maplibre/` (license in `LICENSE.txt`) | BSD-3-Clause, Copyright (c) 2023 MapLibre contributors |
| [Protomaps Basemaps](https://github.com/protomaps/basemaps) 4.5.0 | the styles of the Basemap, with buildings in 3D | `crates/geo/basemap/` | design CC0, code BSD-3-Clause, Protomaps |
| [maplibre-expr](https://github.com/reearth/maplibre-expr-rs) 0.5 | the expressions of the styles, for the static map | dependency of `crates/render` | MIT OR Apache-2.0, Re:Earth and contributors |
| [tiny-skia](https://github.com/linebender/tiny-skia) 0.12 | the drawing of the static map | dependency of `crates/render` | BSD-3-Clause, Copyright (c) 2011 Google Inc., Copyright (c) 2020 Yevhenii Reizner |
| [IBM Plex](https://github.com/IBM/plex) | the fonts of the Dashboard | `crates/ui/style/fonts.css` (license in `fonts-OFL.txt`) | SIL Open Font License 1.1, Copyright 2019 IBM Corp. |
| [tantivy](https://github.com/quickwit-oss/tantivy) 0.27.0 | the search library, with two changes (`vendor/tantivy/PATCH.md`) | `vendor/tantivy/` (license in `LICENSE`) | MIT, Copyright (c) 2018 by the project authors, as listed in the AUTHORS file |
| [Tachyon](https://github.com/marselnenaj/tachyon) `02ac570` | the engine of the Rescue Index | dependency of `crates/rescue` | MIT, Copyright (c) 2026 Marsel Nenaj |
| [Valhalla](https://github.com/valhalla/valhalla) 3.9.3 | the routing library, with the libraries of its `third_party/`, Boost and Protobuf | dependency of `crates/server`, and its errors in `crates/server/src/routing_errors.tsv`. The image has the licenses in `/licenses` | MIT, Copyright (c) 2018 Valhalla contributors, Copyright (c) 2015-2017 Mapillary AB, Mapzen |
| [VROOM](https://github.com/VROOM-Project/vroom), fork [Pnex/vroom](https://github.com/Pnex/vroom) commit `d80a2f73` | the route optimization library, with RapidJSON, polylineencoder and cxxopts | copy in `vendor/vroom` (`vendor/vroom/PATCH.md`), compiled by `crates/vroom` into the binary with the `routing` feature | BSD-2-Clause, Copyright (c) 2015-2025 Julien Coupey. RapidJSON, polylineencoder, cxxopts: MIT |
| [nigiri](https://github.com/motis-project/nigiri) commit `88b04ac` | the timetable engine of the public transport, with cista, ctx, date, fmt, geo, libmorton, miniz, oh, PEGTL, rtree.c, unordered_dense, utl, wyhash and the header of zstd | reduced copy in `vendor/nigiri` (`vendor/nigiri/PATCH.md`), compiled by `crates/transit` into the binary with the `routing` feature. The image has the licenses in `/licenses` | MIT, the license is in `vendor/nigiri/LICENSE`. The libraries: MIT, BSL-1.0 (PEGTL), Unlicense (wyhash), BSD-3-Clause (zstd), each license in its folder |
| PNeX front (pnex-rust) | the shell, tokens and primitives of the Dashboard | `crates/ui/` | MIT, same author |

[OpenFreeMap](https://openfreemap.org) gives the map tiles of the Dashboard. The data is © OpenStreetMap contributors (ODbL) and © OpenMapTiles.

## MIT License

The MIT projects above use this text, with their own copyright line.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
