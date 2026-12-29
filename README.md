<p align="center">
  <a href="https://pnex.io">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://pnex.io/logo-light.png">
      <img src="https://pnex.io/logo.png" alt="PNeX" width="200">
    </picture>
  </a>
</p>

<h1 align="center">PNeX Atlas</h1>

<h3 align="center">Your addresses, your routes and your map. Your server. One binary.</h3>

<p align="center">
  An open-source product of <a href="https://pnex.io">PNeX</a>: a geocoder, a router and a 3D map in one server.<br>
  Give it one file for each service that you want.
</p>

<p align="center">
  <a href="https://www.rust-lang.org"><img alt="Rust" src="https://img.shields.io/badge/rust-2024-orange?logo=rust"></a>
  <a href="#status"><img alt="Status: beta" src="https://img.shields.io/badge/status-beta-blue"></a>
  <a href="#services"><img alt="APIs: Pelias, Nominatim, Photon, Addok and Valhalla" src="https://img.shields.io/badge/API-Pelias%20%7C%20Nominatim%20%7C%20Photon%20%7C%20Addok%20%7C%20Valhalla-blue"></a>
</p>

<p align="center">
  <a href="https://pnex.io"><b>PNeX</b></a> ·
  <a href="docs/architecture/overview.md"><b>Docs</b></a> ·
  <a href="docs/architecture/roadmap.md"><b>Roadmap</b></a> ·
  <a href="docs/journal/"><b>Results</b></a>
</p>

<p align="center"><img src="assets/ui-directions-3d.jpg" alt="The Directions page: a route from Zermatt to Interlaken on the 3D relief of the Alps, with the time of each mode" width="900"></p>

---

> [!NOTE]
> **Beta.** The three services work: search, routes and map. The format of the files and the settings can still change between two versions. The numbers below come from a laptop with the data of Belgium. The test on a dedicated machine comes next.

## Start in one command

The files of the regions are public. Give the name of a region, and the server downloads its files. Switzerland is about 2.5 GB, and the model of the addresses is 763 MB:

```sh
docker run -p 4001:4001 -v atlas:/var/cache/geo \
  -e PNEX_ATLAS_ARTIFACT=ch \
  -e PNEX_ATLAS_ROUTING_ARTIFACT=ch \
  shanisma/pnex-atlas
```

Then open <http://localhost:4001/ui/>. The names are in [`regions.json`](crates/geo/regions.json): `fr`, `de`, `us-tx`. Several names also work: `"fr be lu"`.

| | |
|---|---|
| <img src="assets/ui-directions.jpg" alt="A bicycle route from Zermatt to Interlaken on the relief map"> | <img src="assets/ui-city-3d.jpg" alt="A walk in Zurich with the buildings in 3D"> |
| **Routes** by car, motorcycle, truck, bicycle and on foot, with the time of each one | **Cities** with the buildings in 3D |
| <img src="assets/ui-directions-dark.jpg" alt="The same route with the dark theme"> | <img src="assets/ui-search.jpg" alt="The Search page: a reverse request on the Grand-Place of Brussels"> |
| **Dark theme** for each page | **Search** by name, or by a click on the map |

The smallest system, for the search and the routes ([measures](docs/architecture/deployment.md#34-minimum-system)):

| Data | Memory | Processor | Disk |
|---|---|---|---|
| One small country | 512 MB | 1 core | 5 GB |
| The world, from your bucket | 2 GB | 2 cores | 25 GB, with `PNEX_ATLAS_CACHE_SIZE=8GB` |

The other ways to deploy it, each with an example:

| You want | Read |
|---|---|
| One machine: public files, your bucket, or local files | [Standalone](docs/architecture/deployment.md#36-examples-standalone) |
| Kubernetes, with more than one pod | [Cluster](docs/architecture/deployment.md#37-examples-cluster) |
| No disk, or more speed with more memory | [Select a deployment](docs/architecture/deployment.md#35-select-a-deployment) |
| Many addresses in one file | [Batch](docs/architecture/deployment.md#38-many-addresses-in-one-file) |
| All the settings | [Env vars](docs/architecture/storage.md#61-env-vars) |

With no map file, the map comes from OpenFreeMap and has no relief. For your own map with the 3D relief, see [Your map](#your-map).

## Your bucket

The server also reads your own S3 bucket, public or private. One command copies the public files there with [rclone](https://rclone.org):

```sh
python3 tools/mirror.py my-remote:my-bucket/atlas geo-fr valhalla-fr
```

Then the same names work with your bucket:

```sh
docker run -p 4001:4001 -v atlas:/var/cache/geo --env-file s3.env \
  -e PNEX_ATLAS_CHANNELS=s3://my-bucket/atlas/channels \
  -e PNEX_ATLAS_ARTIFACT=fr \
  -e PNEX_ATLAS_ROUTING_ARTIFACT=fr \
  shanisma/pnex-atlas
```

`s3.env` has your keys: `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_REGION` and `AWS_ENDPOINT_URL`. The server reads the bucket. The keys never go to the browser.

## Your map

The map and the relief are two files that you download one time from their projects:

- the map of the planet: [Protomaps](https://docs.protomaps.com/basemaps/downloads)
- the relief of the planet: [Mapterhorn](https://mapterhorn.com)

Put them on your bucket. The server does not copy them to its disk. The third file has the styles, the fonts and the icons, and `geo basemap` makes it ([how](docs/architecture/basemap.md)):

```sh
PNEX_ATLAS_BASEMAP_ARTIFACT="s3://my-bucket/planet.pmtiles s3://my-bucket/relief.pmtiles s3://my-bucket/basemap.tar"
```

## Services

| Service | What it does | API | Status |
|---|---|---|---|
| [**Geocoder**](#geocoder) | Finds addresses and places | [Pelias](https://github.com/pelias) `/v1/*`, and the APIs of Nominatim, Photon and Addok | beta |
| [**Router**](#router) | Calculates routes, matrices and isochrones | [Valhalla](https://github.com/valhalla/valhalla) | beta |
| **Basemap** | Gives the background map: vector tiles, styles, fonts, icons and 3D relief from PMTiles files | MapLibre style and TileJSON | beta |

One image, one version and one server. Each service has its own file on S3, and the URL of the file starts the service:

```sh
PNEX_ATLAS_ARTIFACT=s3://bucket/artifacts/geo-2026-W53-be.tar \
PNEX_ATLAS_ROUTING_ARTIFACT=s3://bucket/artifacts/valhalla-2026-W53-be.tar \
geo run
```

Leave one URL out, and its service is off. For a large load, start the image two times, with one service in each.

The APIs are drop-in replacements. A client changes only its base URL:

| Client of | Base URL |
|---|---|
| Pelias | `http://server/pelias` or `http://server` |
| Valhalla | `http://server/valhalla`, or `http://server` without `/status` |
| Nominatim, Photon, Addok | `http://server/nominatim`, `http://server/photon`, `http://server/addok` |

## Geocoder

<p align="center">
  <img src="assets/logo.svg" width="88" alt="PNeX Atlas logo">
</p>

The Geocoder needs one process and one file on S3. No Elasticsearch. It reads open data and finds addresses and places. It keeps the HTTP API of [Pelias](https://github.com/pelias), so the clients of Pelias still work.

- **Build**: each week, `task build` reads OpenStreetMap, OpenAddresses and Who's On First. It writes one Artifact for S3 and a torrent.
- **Run**: `geo run` serves the API from that Artifact. One process does the work of the Pelias services and of Elasticsearch.

The Geocoder is part of the PNeX vision. Your sources, your server, your data: a team can host it alone, on a small machine, from open data.

### How it evolves

The Geocoder started as a port of Pelias to Rust. It is now more than a port. The rule does not change: the Pelias response comes first. An improvement applies only where Pelias does not find the words of the text.

| Step | What changes | State |
|---|---|---|
| 1. Same results | The routes, the parsers and the scores of Pelias, in one process | done, except the interpolation |
| 2. Better answers | Communes with no polygon, streets that OpenStreetMap does not have, venues by their full name | done |
| 3. More clients | The APIs of [Nominatim](https://nominatim.org), [Photon](https://github.com/komoot/photon) and [Addok](https://github.com/addok/addok), on the same index | done |
| 4. One file on S3 | The server reads the index from S3, and changes to a new version without a restart | done, not yet measured on a cloud S3 |
| 5. Typos | A small second index finds the texts with a typo. Its engine is [Tachyon](https://github.com/marselnenaj/tachyon) (MIT) | done |
| 6. Smaller and faster | Less repeated data in the index, and a faster Build | ideas, no decision |
| 7. The world | 12 regions work today, with their languages and scripts. The whole USA and the planet are next | in progress |

| Region | Texts of the test | Correct first answer |
|---|---|---|
| Belgium | complete addresses | 98.8 % |
| France | addresses, streets and cities | 95.3 % |
| Germany | addresses | 98.8 to 99.5 % |
| Netherlands | addresses, streets and cities | 98.9 % |
| Luxembourg, Greece | addresses | 99 % |
| Delaware (USA) | addresses | 98 to 99 % |
| Texas (USA) | addresses | 99.3 to 100 % |
| Virginia (USA) | addresses | 97.6 to 99.8 % |
| Japan | complete addresses | 99.4 to 100 % |
| China | city, street and number | 95.6 to 96.8 % |
| India | addresses | 59 to 61 % |

India has no OpenAddresses source, and many of its places have the same name. The names of cities and towns are weaker than the addresses in some countries. In China, 60 % of the cities have a correct first answer. The texts come from the same open data as the index. Thus the table does not give the quality on the texts of real users. Each region has its record in [`docs/journal/`](docs/journal/).

We also compare the Geocoder with the other open-source geocoders, on the same Belgian texts. The figures are the share of correct first answers.

| Geocoder | Correct address | One typo | Median time | Index size |
|---|---|---|---|---|
| Geocoder, with step 5 | 98.8 % | 95.8 % | 1.3 ms | about 3 GB |
| Geocoder, without step 5 | 96.0 % | 13.4 % | 1.1 ms | about 3 GB |
| [Tachyon](https://github.com/marselnenaj/tachyon) | 98.8 % | 97.7 % | 0.3 ms | 83 MB |
| [open-geocode](https://github.com/open-geocode-rs/open-geocode) | 96.9 % | 92.8 % | 2.8 ms | 284 MB |
| Pelias | 71.8 % | 14.5 % | 12.6 ms | 3.0 GiB |

Tachyon is faster and much smaller. The Geocoder keeps the full Pelias document of each address, with its identifier and its source. It needs them to give the Pelias responses. A part of this size is repeated data, and step 6 is about that part.

The typos are artificial, and the addresses of the texts come from the same open data as the indexes. Thus the table compares the engines. It does not give the quality on the texts of real users.

### Status

#### Speed and memory (Belgium)

| | Pelias | Geocoder | Gain |
|---|---|---|---|
| Open data → file ready to serve | 36 min 22 s | 9 min 22 s (ingest 155 s + index 407 s) | ×3.9 |
| `/v1/search` under load (16 users) | 79 req/s, p95 669 ms | 5,989 req/s, p95 4.9 ms | ×76 |
| `/v1/autocomplete` under load (16 users) | 191 req/s, p95 151 ms | 3,733 req/s, p95 12.7 ms | ×20 |
| `/v1/search/structured` under load (16 users) | 183 req/s, p95 266 ms | 4,518 req/s, p95 6.0 ms | ×25 |
| `/v1/place` under load (16 users) | 1,000 req/s, p95 19.8 ms | 35,875 req/s, p95 0.8 ms | ×36 |
| `/v1/reverse` under load (16 users) | 145 req/s, p95 194 ms | 2,614 req/s, p95 9.9 ms | ×18 |
| Memory at idle | 4.4 GiB (6 containers) | 465 MiB (1 process) | ×10 less |
| Memory under load | 4.7 GiB | 3.9 GiB, of which 3.4 GiB are file pages that the system can take back | — |
| Index size | 3.0 GiB (Elasticsearch) | 2.8 GiB (tantivy and the Rescue Index). The file on S3 has 4.9 GB, with the libpostal model | — |
| Server start | — | 32 s with an empty cache, 1.9 s after | — |

We measured the Geocoder on 2026-12-15 and Pelias on 2026-12-11, on the same laptop ([record](docs/journal/2026-12-15-belgium-measures.md)).

#### Parity with Pelias

We compare each route with a running Pelias on the same data. The goal is the same response, field by field. The improvements of steps 2 and 5 change some responses on purpose. The four text routes are from 2026-12-15, with these improvements. The other lines are from before them.

| Part | Result |
|---|---|
| Text analyzers | all golden texts are the same |
| Admin lookup (the parents of each place) | 20,000 / 20,000 the same |
| `/v1/place` | 4,256 / 4,256 Features the same |
| `/v1/reverse` | 226 / 276 responses the same, 238 if we ignore the order of ties. All 65 coarse requests are the same. |
| `/v1/search` sanitizers | 57 / 60 the same |
| Address parser (port of `pelias/parser`) | 5,518 / 5,518 texts give the same solutions |
| Placeholder (port of `pelias/placeholder`) | 8,686 / 8,686 texts give the same JSON |
| `/v1/search`: first result | 195 / 200 the same label, 185 / 200 the same 10 first labels |
| `/v1/autocomplete`: first result | 179 / 200 the same label, 167 / 200 the same 10 first labels |
| `/v1/search/structured`: first result | 189 / 190 the same label, 188 / 190 the same 10 first labels |
| `/v1/search` on 300 other forms of text | 282 / 300 the same label |

The other `/v1/reverse` responses differ only on ties. Two places are at the same distance, and Elasticsearch orders them by an internal number. The text routes differ on ties too, and on the interpolation of Pelias, which comes later. There, a street becomes an address with the house number of the text.

The details are in [`docs/journal/`](docs/journal/).

#### What works today

- All the routes of the Pelias API: `/v1/search`, `/v1/autocomplete`, `/v1/search/structured`, `/v1/place`, `/v1/reverse` and `/v1/nearby`, with `lang` and `Accept-Language`.
- The APIs of Nominatim (`/nominatim`), Photon (`/photon`) and Addok (`/addok`). `/addok/search/csv` finds all the addresses of a CSV file. Their limits are in [`docs/architecture/run.md`](docs/architecture/run.md).
- The index read from S3, with a local copy that fills while the server answers.
- libpostal, the address parser of Pelias and Placeholder, ported to Rust, in the same process. The port of libpostal gives the same results as the C library.
- The Build of 12 regions: Belgium, China, Delaware, France, Germany, Greece, India, Japan, Luxembourg, the Netherlands, Texas and Virginia.
- The addresses with no spaces of Japan and China, and the local names of the areas in each script.
- A container image of 46 MB (compressed), with a Compose file in [`deploy/`](deploy/compose.yaml).
- A web Dashboard at `/ui`, in French and English, with a light and a dark theme. It puts together the Pelias tools: a search page with a map, a page that compares two servers and the API reference. See [`docs/architecture/ui.md`](docs/architecture/ui.md).
- An OpenAPI 3.1 document at `/v1/openapi.json`. The Dashboard shows it and gives its download.

#### Try it

`tools/fetch.py` downloads the sources of Belgium: OpenStreetMap, OpenAddresses, Who's On First and the license of each address file. The Build drops the files with no accepted license. Then build the Artifact of Belgium and serve it. At the first start, the server downloads the libpostal model (763 MB):

```sh
python3 tools/fetch.py be
task build REGION=be WEEK=2026-W51
PNEX_ATLAS_ARTIFACT=file://$PWD/work/2026-W51-be/geo-2026-W51-be.tar PNEX_ATLAS_CACHE_DIR=/tmp/geo target/release/geo run
curl -G 127.0.0.1:4001/pelias/v1/search --data-urlencode 'text=Ledeganckstaat 12, Gent'
```

Or with Docker, for an Artifact on S3:

```sh
PNEX_ATLAS_ARTIFACT=s3://bucket/channels/prod.json docker compose -f deploy/compose.yaml up -d --build
```

#### The Dashboard

A reverse request on the Grand-Place of Brussels. A click on the map sends a new request for that point.

<p align="center"><img src="assets/ui-search-dark.jpg" alt="The same Search page with the dark theme" width="800"></p>

The same request to the Geocoder and to Pelias, side by side:

<p align="center"><img src="assets/ui-compare.jpg" alt="The Compare page: the Geocoder at the left, Pelias at the right, the same Features" width="800"></p>

The API page shows each route and gives the JSON file:

<p align="center"><img src="assets/ui-api.jpg" alt="The API page: the routes /v1/place and /v1/reverse with their parameters, and the download button" width="800"></p>

Not yet: the interpolation of house numbers. See the [roadmap](docs/architecture/roadmap.md).

## Router

The Router is a routing service with the Valhalla API. The binary links the Valhalla library. The server downloads one file from S3 to a temporary volume, then serves `/route`, `/sources_to_targets`, `/isochrone` and the map matching routes. It also has the API of `vroom-express` under `/vroom` (route optimization) and the API of openrouteservice under `/ors`. It needs no other service and no database.

On 785 requests on Belgium and on France, 782 responses are the same as those of Valhalla 3.9.3. The differences are `/height`, which does not exist yet, and the text of the error 404. See [`docs/architecture/routing.md`](docs/architecture/routing.md).

## Documentation

Start with [`docs/architecture/overview.md`](docs/architecture/overview.md). Then read [`docs/architecture/roadmap.md`](docs/architecture/roadmap.md).

## License

The code of pnex-atlas is under the MIT license or the Apache License 2.0, at your choice. See [`LICENSE-MIT`](LICENSE-MIT) and [`LICENSE-APACHE`](LICENSE-APACHE). Unless you state otherwise, a contribution that you submit has the same two licenses.

## Credits

The Geocoder ports the logic of the Pelias project (MIT). It is not part of the Pelias project, and Pelias does not endorse it. The Router links the Valhalla library (MIT). It is not part of the Valhalla project, and Valhalla does not endorse it. The licenses of the code that we port or ship are in [`THIRD-PARTY-NOTICES.md`](THIRD-PARTY-NOTICES.md). Each data source keeps its license. See [`docs/journal/2026-12-03-sources-and-licenses.md`](docs/journal/2026-12-03-sources-and-licenses.md).
