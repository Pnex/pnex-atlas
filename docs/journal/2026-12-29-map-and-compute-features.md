# New features for the map and the calculations

Date: 2026-12-29. This note lists the seven features that the user added to the roadmap, and the sections to read for each one. The domain docs are the reference. If this note and a domain doc are different, the domain doc is correct.

## Limit between Atlas and PNeX

Atlas calculates on open data and keeps no data of an organization. PNeX (`../pnex-rust`) keeps the layers, the zones and the live positions, and it shows them on the map.

## Features and sections to read

The step is the number in the order of `roadmap.md` §3.

| Step | Feature | Work to do | Read also |
|---|---|---|---|
| 10 | Height (`/height`, profile of a route) | `routing.md` §7, "Height" | `basemap.md` D105 (Relief), `routing.md` §6.1, `roadmap.md` §4 (open choice) |
| 10 | Context of a point | `run.md` §7, "Context of a point" | `ingestion.md` §7 (time zones), `routing.md` §6.1 (`/locate`) |
| 11 | Population of an area | `run.md` §7, "Population of an area" | `ingestion.md` §7 (population), `licensing.md`, `routing.md` §6.1 (`/isochrone`) |
| 11 | Visibility | `basemap.md` §7, "Visibility" | `basemap.md` D105 (Relief) |
| 12 | Places along a route | `routing.md` §7, "Places along a route" | `run.md` §6.1 (routes of the Geocoder), `routing.md` §6.1 (`/sources_to_targets`) |
| 13 | Static map | `basemap.md` §7, "Static map" | `basemap.md` D97 (it refuses PNG images) |
| 13 | Public transport | `routing.md` §7, "Public transport" | `routing.md` §3.1 (Build), `licensing.md` |

## Dependencies

- The context of a point needs the height.
- The height and the visibility read the same Relief. Write the code that reads a height one time.
- The population and the time zones need a new Source, thus they change the Build.
- The batch routes (step 5) come before these features.

## Choices of the user before the code

- Height: the Router reads the Relief of the Basemap, or its own file.
- Static map: a new decision must replace the part of D97 that refuses PNG images.
- Population: WorldPop or GHSL, after the comparison.
- Public transport: the source of the GTFS files.

## Not in Atlas

- PNeX has the capabilities `isochrone` and `matrix`, but no route uses them. The Router gives these two calls and the map matching (`/trace_route`, `/trace_attributes`). This work is in `../pnex-rust` (`docs/architecture/geo-layers.md`).
- Geofences, live positions, parcels and zones of an organization stay in PNeX.
- Live traffic stays an open question (`routing.md` §7), because `traffic.tar` breaks the immutable keys (D16).

## Not verified

Nobody tested these features. The order comes from the docs of the two projects, not from a measure.
