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
  No Elasticsearch, no database: one container and some files.
</p>

<p align="center">
  <a href="https://www.rust-lang.org"><img alt="Rust" src="https://img.shields.io/badge/rust-2024-orange?logo=rust"></a>
  <a href="docs/architecture/roadmap.md"><img alt="Status: beta" src="https://img.shields.io/badge/status-beta-blue"></a>
  <a href="#services"><img alt="APIs: Pelias, Nominatim, Photon, Addok and Valhalla" src="https://img.shields.io/badge/API-Pelias%20%7C%20Nominatim%20%7C%20Photon%20%7C%20Addok%20%7C%20Valhalla-blue"></a>
</p>

<p align="center">
  <a href="https://pnex.io"><b>PNeX</b></a> ·
  <a href="docs/architecture/overview.md"><b>Docs</b></a> ·
  <a href="docs/architecture/roadmap.md"><b>Roadmap</b></a> ·
  <a href="docs/journal/2027-01-01-results.md"><b>Results</b></a>
</p>

<p align="center"><img src="assets/ui-directions-3d.jpg" alt="The Directions page: a route between two towns of Vermont on the map with the 3D relief" width="900"></p>

## Quick start

You need Docker and about 3 GB of disk. These two commands copy the data of Vermont (USA) to your computer, and start the server. The data has the addresses, the routes, the map and the 3D relief:

```sh
curl -LO https://raw.githubusercontent.com/Pnex/pnex-atlas/main/deploy/quickstart.yaml
docker compose -f quickstart.yaml up
```

Open <http://localhost:4001/ui/>. Then try the API:

```sh
curl "http://localhost:4001/pelias/v1/search?text=church+street,+burlington"
curl "http://localhost:4001/valhalla/route?json=%7B%22locations%22:%5B%7B%22lat%22:44.476,%22lon%22:-73.212%7D,%7B%22lat%22:44.26,%22lon%22:-72.575%7D%5D,%22costing%22:%22auto%22%7D"
```

The first start downloads about 1.2 GB. The next ones use the local copy. During the first minute, the model of the addresses is not there yet, and a house number can be in the wrong town. To delete all: `docker compose -f quickstart.yaml down -v`.

**Your country.** The files of the world are public. Give a name of [`regions.json`](crates/geo/regions.json), for example `be`, `fr`, `us-tx` or `"fr be lu"`:

```sh
docker run -p 4001:4001 -v atlas:/var/cache/geo \
  -e PNEX_ATLAS_ARTIFACT=be -e PNEX_ATLAS_ROUTING_ARTIFACT=be shanisma/pnex-atlas
```

Without a map file, the page uses the map of OpenFreeMap. To get the map and the relief of your region, see [Map and relief of a region](docs/architecture/deployment.md#map-and-relief-of-a-region).

## What you get

| | |
|---|---|
| <img src="assets/ui-search.jpg" alt="The Search page with an address and its point on the map"> | <img src="assets/ui-analysis.jpg" alt="The Analysis page with the areas that a car reaches in 10, 20 and 30 minutes"> |
| **Search** an address or a place, by its name or by a click | **Analysis**: areas by time, matrices, best order of the stops |
| <img src="assets/ui-directions-dark.jpg" alt="A route with the fuel stations near it, in the dark theme"> | <img src="assets/ui-api.jpg" alt="The API page with the routes of each compatible API"> |
| **Directions** by car, truck, bicycle and on foot, with the places along the route | **API** pages with examples for each route |

Each service is optional, and replaces a known product. A client changes only its base URL:

| Service | Compatible API | Base URL |
|---|---|---|
| **Geocoder** | Pelias, Nominatim, Photon, Addok | `/pelias`, `/nominatim`, `/photon`, `/addok` |
| **Router** | Valhalla, GraphHopper, VROOM, openrouteservice | `/valhalla`, `/valhalla/graphhopper`, `/valhalla/vroom`, `/valhalla/ors` |
| **Basemap** | MapLibre style and TileJSON | `/basemap` |
| **Transit** | MOTIS | `/motis` |

> [!NOTE]
> **Beta.** The format of the files and the settings can still change between two versions.

## Documentation

| You want | Read |
|---|---|
| Your server: Docker, your S3 bucket, no network, Kubernetes | [Deployment](docs/architecture/deployment.md#36-examples-standalone) |
| The memory and the disk that you need | [Minimum system](docs/architecture/deployment.md#34-minimum-system) |
| All the settings | [Env vars](docs/architecture/storage.md#61-env-vars) |
| The search API and its limits | [Geocoder](docs/architecture/run.md) |
| The routes, the matrices and the isochrones | [Router](docs/architecture/routing.md) |
| The map, the relief and the images of the map | [Basemap](docs/architecture/basemap.md) |
| The public transport | [Transit](docs/architecture/transit.md) |
| Files from your own data | [Build](docs/architecture/build.md) |
| The quality, the speed, and the comparison with Pelias | [Results](docs/journal/2027-01-01-results.md) |
| How it works, and what comes next | [Overview](docs/architecture/overview.md), [Roadmap](docs/architecture/roadmap.md) |

## License

The code of pnex-atlas is under the MIT license or the Apache License 2.0, at your choice. See [`LICENSE-MIT`](LICENSE-MIT) and [`LICENSE-APACHE`](LICENSE-APACHE). Unless you state otherwise, a contribution that you submit has the same two licenses.

## Credits

The Geocoder ports the logic of the Pelias project (MIT). It is not part of the Pelias project, and Pelias does not endorse it. The Router links the Valhalla library (MIT). It is not part of the Valhalla project, and Valhalla does not endorse it. The licenses of the code that we port or ship are in [`THIRD-PARTY-NOTICES.md`](THIRD-PARTY-NOTICES.md). Each data source keeps its license. See [`docs/journal/2026-12-03-sources-and-licenses.md`](docs/journal/2026-12-03-sources-and-licenses.md).
