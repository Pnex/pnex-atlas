# Roadmap

| Topic | Doc |
|---|---|
| Lexicon | `overview.md` §2 |

## 1. Summary

This page says what comes next. It does not tell what is done: git keeps that. Each domain has one line and a link to the "Remaining work" section of its doc. §2 gives the work in progress, and §3 gives the work to come.

## 2. In progress

| Subject | What remains | Doc |
|---|---|---|
| Open bugs of Pelias | The bugs that Atlas does not fix yet in the Run, the Parser and the data | journal `2026-12-29-pelias-bugs-results.md` |
| Build of the world | A new Build, because the fixes in the ingest and the Analyzers change the data | `ingestion.md` §7 |
| Route optimization (`/vroom`) | A faster matrix, or a limit below 500 places. No public version has this API yet | `routing.md` §7 |
| openrouteservice API (`/ors`) | Comparison with an ORS server on the same region. No public version has this API yet | `routing.md` §7 |
| First search and first long route | Fewer reads when the Cache is empty | `run.md` §7, `routing.md` §7 |
| Memory of the world | 150 MB (D107) | `run.md` §7 |
| Ponytail audit | The findings that stay open | journal `2026-12-29-ponytail-audit.md` |

## 3. Domains

| Domain | Next | Doc |
|---|---|---|
| Storage and Cache | one hash per Block | `storage.md` §7 |
| Run | sizing charts, then benchmark of the world, interpolation, new address parser (D53), Road reverse, batch geocoding, context of a point, population of an area | `run.md` §7 |
| Data model | WOF layers, OSM popularity | `data-model.md` §6 |
| Ingestion | deduplication rule, Overture, population and time zones as Sources | `ingestion.md` §7 |
| Distribution | Change of the version on a server (D103), Feed, complete Manifest | `distribution.md` §7 |
| Licensing | legal check, sources with no license text | `licensing.md` §7 |
| Build pipeline | `geo fetch` and `geo gate`, WOF source, Build machine | `build.md` §7 |
| Deployment | Access of the clients, target `build` and its `CronJob`, autoscaler, cluster choice | `deployment.md` §7 |
| Router | tests of the Zones, `routing-gate`, addresses as input of `/vroom`, height, places along a route, public transport | `routing.md` §7 |
| Basemap | Load test with the planet file on a cloud S3, visibility, static map | `basemap.md` §7 |
| Offline application | One region on a computer with no network, then Android, iOS and Windows | `deployment.md` §7.1 |
| UI | Dashboard in the binary, login, Placeholder and interpolation Tools | `ui.md` §7 |

The order for the Services and the offline application is:

1. Find why a text with no meaning gives an address (`run.md` §7).
2. Make the sizing charts on a VM: latency and users in one second against resources and topology (`run.md` §7).
3. Compare Atlas with Pelias, Tachyon, Photon and Nominatim on the world (`run.md` §7).
4. Test the Zones of the Router: different dates, the border between Europe and Asia, and the line of 180° (`routing.md` §7).
5. Add the batch routes for search and reverse (`run.md` §7), then the addresses as input of `/vroom` (`routing.md` §7).
6. Do a load test of the Basemap with the planet file on a cloud S3 (`basemap.md` §7).
7. Start the three Services on a computer with no network (`deployment.md` §7.1).
8. Use Atlas in PNeX in place of Photon, GraphHopper and Martin (`overview.md` §3.3). Each engine can change alone, when Atlas has the regions in use.
9. Make the application for Android, iOS and Windows.
10. Add the height, then the context of a point (`routing.md` §7, `run.md` §7).
11. Add the population of an area (`run.md` §7), then the visibility (`basemap.md` §7).
12. Add the places along a route (`routing.md` §7).
13. Add the static map (`basemap.md` §7), then the public transport (`routing.md` §7).

The journal `2026-12-29-map-and-compute-features.md` lists the sections to read for steps 10 to 13.

## 4. Open choices for the user

- S3 provider of the public Bucket.
- Height: the Router reads the Relief of the Basemap, or its own file (`routing.md` §7).
- Cloud provider of the Build machine, registry and Kubernetes cluster.
- WOF source: old SQLite files or git repositories.
- Overture addresses next to OA, or in place of OA.
- Road classes of the Road index, and the test set of real Traces.
- Name of the binary.
- Limit of the places of `/vroom`: 500, or a smaller number that always gets an answer (`routing.md` §7).
- Legal check: the data is public, and the docs have no result of the check (`licensing.md` §7).
- Street Places from the OA addresses (`ingestion.md` §7).
- Test set for requirement 2 of `run.md`: real Belgian queries, or a country with more `acceptance-tests` (`run.md` §7).
- Centre of a big city: the OSM point is better than the WOF point, but it is ODbL data (api#1677, `run.md` §7).
- Training data of the new address parser: the world, Europe or the countries of the Artifact (`run.md` §7).
- Index size: edge n-grams or prefix on the term dictionary, `doc` inside or outside the Index (`run.md` §7, `storage.md` §7).
