# UI

| Topic | Doc |
|---|---|
| Lexicon | `overview.md` §2 |
| Routes of the Run | `run.md` |
| Pelias tools with a page | `docs/journal/2026-12-03-pelias-inventory.md` |

## 1. Summary

The Dashboard is the web interface of PNeX Atlas. It gives the tools of the Geocoder, of the Router and of the Basemap in one place. It is for the team that operates the Run and for the developers who check the parity. It has no login for now. It uses the shell and the design system of the PNeX front, so Atlas and PNeX look the same.

## 2. Concepts

- **Dashboard**: the web interface in `crates/ui`. Dioxus 0.7 makes it, with client-side rendering (WebAssembly).
- **Shell**: the sidebar with the PNeX logo, the menu, the theme switch and the language switch.
- **Rail**: the sidebar with only its icons, 64 pixels wide.
- **Tool**: one page of the Dashboard that replaces one page or one application of Pelias or Valhalla.
- **Server B**: the second server of the Compare Tool, for example the Oracle at `http://127.0.0.1:4000`.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    browser[Browser] -->|/ui| run[Run]
    browser -->|/v1/*, /pelias/*, /valhalla/*| run
    browser -->|/v1/*, Compare only| b[Server B]
```

## 3. Operation

The Run serves the files of the Dashboard at `/ui`. An unknown path under `/ui` gets `index.html`, because the routes of the Dashboard are client-side. The Dashboard sends its requests to the same origin, thus it needs no CORS. The Compare Tool also sends each request to Server B. Server B must accept CORS: the Pelias API does.

| Tool | Route | Page that it replaces |
|---|---|---|
| Overview | `/ui/` | none: the state of each Service and the list of the Tools |
| Search | `/ui/search` | the demo of `pelias/leaflet-plugin` and the map of the pip-service demo |
| CSV file | `/ui/csv` | the upload page of `addok-csv` |
| Directions | `/ui/directions` | the web application of Valhalla |
| Analysis | `/ui/analysis` | the isochrone and matrix demos of Valhalla, the frontend of VROOM |
| Map | `/ui/map` | the catalog of Martin |
| Compare | `/ui/compare` | `pelias/compare` |
| API | `/ui/api` | the `/v1` documentation page of `pelias/api` |
| About | `/ui/about` | none: the purpose and the limits of Atlas |

The Dashboard sends `/pelias/health/ready`, `/valhalla/health/ready`, `/basemap/health/ready` and `/motis/health/ready` to know the Services that are on. The Tools of a Service that is off do not show (D92).

The Directions Tool calculates a route between two ends. An end is an address, a point (`50.85, 4.35`) or a click on the map. `/pelias/v1/autocomplete` gives the suggestions, and `/pelias/v1/search` gives the point of the address. The Tool asks `/valhalla/route` for five modes: car, motorcycle, truck, bicycle and on foot. The selected mode is first, then the others one after the other. If the server is busy (`503`), the Tool asks again up to 3 times. Each mode shows its time, and the selected mode shows its line and its steps, in the language of the Dashboard. The total distance is in kilometers and in miles. The Router gives up to two alternative routes. The Tool shows them in a list, and as pale lines on the map. A click on one of them selects it. If a mode has no route, the Tool asks for a point on a larger street. For a truck, the Tool first looks for a point near the end (D167). A selected suggestion keeps its point: a second search of the same text can give another place first. If the Geocoder is off, an end is a point or a click. While a mode has no answer, it shows a dash. The loading mark of PNeX is only in the header.

If a truck has no route, the Tool asks for the route of a car. It then asks `/valhalla/sources_to_targets` for a truck between 12 points near each end of this route, up to 5 km. The nearest pair with a route gives the ends of the truck. The Tool shows the distance that stays at each end, and the closed streets as a pale line. The route must have no stops, and 800 km at most.

A route can have up to 10 stops between its two ends. The user adds a stop in the form, or selects a place along the route. The Router gives no alternative for a route with stops.

If the Transit Service is on, the Tool has a sixth mode: public transport (`transit.md` D164). The user leaves now, leaves at a time, or arrives before a time. These times are in the time zone of the start. `/motis/api/v6/plan` gives five journeys, with their lines, their walks and their transfers. Two buttons add the journeys before and after. This mode accepts no stop between the two ends.

The Tool also shows more facts about the route that the user selects:

- **Elevation**: a drawing of the heights from `/valhalla/height`, with the climb and the descent. Point at the drawing to see the place on the map. If the Basemap has no Relief, the drawing does not show. For a tunnel or a bridge, it shows the height of the ground.
- **Image**: a button downloads an image of the route from the Basemap (`basemap.md` D163). If the Basemap has no Style, the button does not show.
- **Along the route**: the places that add 5 minutes or less, from `/pelias/v1/along`. The user selects the type of place, for example fuel. If the data has no OSM tags (`run.md` D157), the Tool shows four types from Pelias. If the Geocoder is off, this part does not show. If the server is busy (`503`), the Tool asks again up to 3 times.

The CSV Tool sends a file to `/addok/search/csv` or `/addok/reverse/csv` (`run.md` D155). It finds the columns that look like a part of an address, and the user can change them. It accepts UTF-8 and the encoding of Excel (`windows-1252`), and the result has the same encoding. The Tool shows the first 100 rows in a list and up to 5,000 points on the map. The file to download has all the rows.

The Search, Directions and Analysis Tools have the layout of the Directions Tool. The form and the results are on the left, and the map is on the right. A switch on the map shows the JSON of the response in its place. The Search Tool finds a Place by its name, by its address in parts (`/v1/search/structured`), by a point (`/v1/reverse`, `/v1/nearby`) or by its Gid. A list above the form gives the kind of search. The kind Address parts shows the parts of libpostal and the Admin areas of Placeholder for a text, as the demos of these services. During the typing, `/pelias/v1/autocomplete` gives the suggestions. The Search Tool shows the results on a map. A click on the map sends a reverse request for that point. The Tool then also shows the height, the time zone and the nearest road with its speed limit, from `/context` (`run.md` D159). If the Transit Service is on, the Tool also shows the next departures at 300 m or less. A click on a departure shows its next stops. The map is MapLibre GL 6.10 (`crates/ui/assets/maplibre`, BSD-3-Clause). The background is the Basemap of the server, if that Service is on and has a Style for the theme (`basemap.md`). If the Basemap has the Relief, the map shows the shadows and the colors of the heights. The button `3D` tilts the map, with the buildings and the mountains in 3D. If the server is busy (`503`), the map asks again for the missing parts, up to 5 times in one minute. Otherwise the background is OpenFreeMap: public vector tiles of OpenStreetMap, with no key. Thus the Geocoder and the Router work without the Basemap. The pip-service demo uses the CARTO raster tiles, but CARTO now asks for a key.

The Analysis Tool has up to five tabs on one map. The first three use the five modes of the Directions Tool. Isochrone: a click gives the point, and `/valhalla/isochrone` gives the areas of up to 4 times. If the Transit Service is on, this tab also has the public transport, with a time of departure or arrival. Matrix: each click adds a place, and `/valhalla/sources_to_targets` gives the time and the distance of each pair. Optimization: the first click gives the depot, the next ones the stops. `/vroom` gives their order, and `/valhalla/route` gives the line of the tour. The Tool takes 25 places at most. If the Geocoder is on, an address can also add a place. If the Basemap has a Relief, two more tabs show what one can see (`basemap.md` D160). Visibility: a click gives the visible area. Line of sight: two clicks tell if the two points see each other, and what hides the view. 

The Map Tool shows the Basemap on a large map. Each map opens on the region of the Basemap, if the usual first point is not in it. It shows a small image of each Style. A click on an image puts that Style on the map and in the example for MapLibre. The Tool also gives the URLs of the Map tiles and of the Relief. A button downloads an image of the map on the screen (`basemap.md` D163).

The API Tool has one tab per compatible API of the Services that are on. The Geocoder gives Pelias, the internal services of Pelias, Nominatim, Photon and Addok. The Router gives Valhalla, GraphHopper, VROOM and openrouteservice, and the Basemap gives MapLibre. A client of one of these products works with Atlas: it changes only its base URL. Thus the page shows each route under the prefix of its product, never at the root. Each tab gives the prefix, the documentation and example GET requests. The tabs of the Router also send a POST request with a JSON body. The reader can change the body, and the answer is next to it. The tabs of the Router, of MOTIS and of the Basemap, and `/context`, have the parameters of each route from `crates/ui/src/pages/api_params.json`. The last tab, Atlas, explains the routes of the whole server: `/health/live`, `/health/ready` and `/metrics`. If the Geocoder is on, the header of the page gives the download of `/pelias/v1/openapi.json`. Each Geocoder tab shows its routes of this document, with their parameters and responses. Each route folds. A search field keeps the routes whose path, texts or parameters contain all the words. The test `openapi_lists_the_routes` makes sure that the document lists the routes of the router.

The name Atlas has the red of the PNeX mark. While a request is in flight, the gerbe of PNeX (`assets/tron-gerbe.js`, as in the PNeX front) moves behind the logo. A button changes the sidebar to the Rail, as in the PNeX front. In the Rail, a click on the group Explore opens the full sidebar. On a small screen, the sidebar is a drawer and has no Rail.

The Shell shows the version of the Dashboard, with the suffix `-beta`. The entry "Report a problem" opens the form of a new issue on GitHub. The form has the version, the page, the Services that are on and the browser. It does not have the address of the server or the text of a search. The user reads the form before they send it.

The theme can be light, dark or automatic. The language can be French or English. The browser keeps these choices and the Rail in `localStorage` (`pnex.theme`, `pnex.locale`, `pnex.sidebar_rail`), with the same keys as the PNeX front.

## 4. Requirements

1. Each text of the Dashboard must come from `crates/ui/locales/*.ftl`, in French and in English.
2. The Dashboard must use the tokens and the primitives of the PNeX design system (`crates/ui/src/ui.rs`, `crates/ui/style/`).
3. A menu entry must exist only if its route works on the Run.
4. The Dashboard must work without a login.
5. `crates/ui` must have the same version as `crates/geo`.

## 5. Decisions

- **D47 Dashboard in Dioxus, served by the Run**: the Dashboard is a Dioxus client-side application at `/ui`. It copies the PNeX shell and design system.
- **D130 No page in place of an absent file.** During an update, the old server does not have the files of the new page. An unknown file of `/ui/assets` gets `404` with `no-store`, and not `index.html`. Else a browser keeps the page as the script, and the Dashboard stays white for hours. The browser asks for `index.html` again each time.
- **D167 A truck stops near a closed street.** A street with a limit of weight, height or length can be the only way to an end. The Directions Tool then gives the route to the nearest point that the truck can reach. `/valhalla/route` still gives the error `442`, as Valhalla.
- **D166 The Dashboard in the binary.** If `PNEX_ATLAS_UI_FILES` gives the web build, the compilation puts its files in `geo`. Thus the Run is one file. Without this variable, the binary has no Dashboard. A file with a hash in its name stays in the browser. The browser asks for the other files again, and `304` tells it that they did not change.

## 6. Interfaces

| Item | Value |
|---|---|
| CSS | `cd crates/ui && bun install && bun run css:build` → `assets/tailwind.css` (Tailwind 4.3.3) |
| Web build | `cd crates/ui && ~/.cargo/bin/dx build --platform web --release` → `target/dx/ui/release/web/public` |
| Binary with the Dashboard | `PNEX_ATLAS_UI_FILES=<public folder> cargo build --release -p geo --features routing`. Delete the folder before the web build: `dx` keeps the old files |
| Serve another Dashboard | `PNEX_ATLAS_UI_DIR=<public folder> PNEX_ATLAS_ARTIFACT=<URL> geo run`. An empty value turns the Dashboard off |
| Background map | `/basemap/styles/<light or dark>-<language>.json`, then `…-en`, then the theme alone. With no Basemap: `https://tiles.openfreemap.org/styles/positron` (light), `…/styles/dark` (dark) |
| Run image | the Dashboard is at `/ui/`, from the binary |
| OpenAPI document | `GET /v1/openapi.json` |
| Development | `dx serve` in `crates/ui`: it sends the prefixes of the APIs and `/health/` to `127.0.0.1:4001` |

## 7. Remaining work

- Add a Tool that shows the neighbours of an estimate (`run.md` §3.4), if a user needs it.
- Choose a login before a public deployment of the Dashboard.
