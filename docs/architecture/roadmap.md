# Roadmap

| Topic | Doc |
|---|---|
| Lexicon and phases | `overview.md` §2, D3 |

## 1. Summary

This page says what comes next. It does not tell what is done: git keeps that. Each domain has one line and a link to the "Remaining work" section of its doc. The order of the phases follows D3: Oracle, then ingest, then Run.

## 2. Phases

```mermaid
---
config:
  layout: elk
---
flowchart LR
    p0[P0 Oracle] --> p1[P1 Ingest]
    p1 --> p2[P2 Run]
    p2 --> p3[P3 Publish]
    p3 --> p4[P4 Quality]
```

| Phase | Content | Exit test |
|---|---|---|
| P0 Oracle | Run Pelias (`pelias/docker`, project `belgium`) on Belgium. Record the `acceptance-tests` pass rate. Dump the Elasticsearch index to NDJSON. | dump and pass rate in `docs/journal/` |
| P1 Ingest | WOF, Admin lookup, OA, OSM, Geonames, in the order of `ingestion.md` D19. | Same Places as the Oracle per Source (`compare_wof` for WOF), all differences explained |
| P2 Run | Build the Index from the Places table. Port the Analyzers, the Parser and the Coarse geocoder. Then `/v1/place`, `search`, `autocomplete`, `reverse`, `structured`. Read from S3 with the Cache. | pass rate ≥ Oracle, p95 measured per Cache profile |
| P3 Publish | Artifact format, `publish` Stage, torrent, Feed, Gate, weekly Build. | one public Week |
| P4 Quality | interpolation, languages, regions, Road reverse (`run.md` §3.5). | pass rate higher than the Oracle, Road reverse test set passes |

## 3. Domains

| Domain | Next | Doc |
|---|---|---|
| Storage and Cache | one hash per Block | `storage.md` §7 |
| Run | open bugs of Pelias, sizing charts, then benchmark of the world, new address parser (D53), batch geocoding, context of a point, population of an area | `run.md` §7 |
| Data model | WOF layers, OSM popularity | `data-model.md` §6 |
| Ingestion | open bugs of Pelias in the data, whole USA and planet, deduplication rule, Overture, population and time zones as Sources | `ingestion.md` §7 |
| Distribution | Change of the version of France (D103), then the world | `distribution.md` §7 |
| Licensing | legal check, sources with no license text | `licensing.md` §7 |
| Build pipeline | `geo fetch` and `geo gate`, WOF source, Build machine | `build.md` §7 |
| Deployment | Build image, CI, registry and cluster choice | `deployment.md` §7 |
| Router | Zones of the world, `routing-gate`, route optimization, openrouteservice API, height, places along a route, public transport | `routing.md` §7 |
| Basemap | Load test with the planet file on a cloud S3, visibility, static map | `basemap.md` §7 |
| Offline application | One region on a computer with no network, then Android, iOS and Windows | `deployment.md` §7.1 |
| UI | Dashboard in the binary and in the Run image, Placeholder and interpolation Tools | `ui.md` §7 |

The order for the Services and the offline application is:

1. Find why a text with no meaning gives an address (`run.md` §7).
2. Make the sizing charts on a VM: latency and users in one second against resources and topology (`run.md` §7).
3. Compare Atlas with Pelias, Tachyon, Photon and Nominatim on the world (`run.md` §7).
4. Complete the zones of the Router (`routing.md` §7).
5. Add the batch routes for search and reverse (`run.md` §7), then the route optimization (`routing.md` §7).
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
- Street Places from the OA addresses (`ingestion.md` §7).
- Test set of the P2 exit test: real Belgian queries, or a country with more `acceptance-tests` (`run.md` §7).
- Index size: edge n-grams or prefix on the term dictionary, `doc` inside or outside the Index (`run.md` §7, `storage.md` §7).
