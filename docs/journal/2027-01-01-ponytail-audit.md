# Ponytail audit of the full code (2027-01-01)

## Summary

We read the code of the four Services, of the Dashboard, of the Build and of the workflows. The assumed load is a public server with many users, and some of them are hostile. The audit found about 50 faults. We corrected all the faults that need no decision, and they are in the version 0.6.4. The section "To decide" gives the others. The section "To check" gives the suspicions with no proof.

## Method

1. Four readers examined the code at the same time. One read the Dashboard. One read the Router, the Basemap and the Transit Service. One read the Geocoder with the storage, and one read the Build.
2. Each fault has a case: a request or a situation, then its incorrect result. We followed the path in the code before a correction.
3. The large sizes and times in this page are calculations, not measures.

## Faults corrected

### One request could stop or block the server

| Fault | Correction |
|---|---|
| `/valhalla/locate` had no limit of places | 1000 places |
| A CSV file with 1000 columns and short rows used some 100 GB | 1,000,000 cells, then `413` |
| The same `columns` of a CSV request many times multiplied the text | Each column counts one time |
| `/v1/along` had no limit of points and did not look at the time limit | 100,000 points, and the search stops at the time limit |
| The paths and the markers of a static map did not look at the time limit | They stop |
| The layers of a style from a client had no limit of features | 2,000,000, then `400` |
| A slow client held a slot during its `POST` to the Basemap or to the Geocoder | The server reads the body before it gives a slot. A CSV file keeps its own limit of 15 s |
| `/placeholder`, `/libpostal` and `/interpolation` accepted a text of 8 KB | 140 characters, as the API |
| The reads in advance of a search had no time limit | They have the one of the request (D117) |
| The Transit search had its full time for each Artifact | The Artifacts share the time of the request |

### Incorrect results

- `/context` gave `null`, not `"none"`, for a motorway with no speed limit.
- `/ors` and `/graphhopper` said 50 points, but a car or a truck had 20.
- `/graphhopper/route?locale=fr` gave `400`. The texts are in English for each `locale`.
- A ride after a long walk could have a negative time in a multimodal route.
- `/vroom` calculated one matrix for each name of the same costing.
- A word of four Cyrillic letters could have two typing errors, as a word of eight letters.
- `min_score=nan` removed the filter of a CSV request.
- An address of GitHub that did not answer stayed in use for 5 minutes.
- One Artifact with an incorrect `group.json` stopped the start of all the others (D140).

### Dashboard

- The Compare Tool stopped the full page if a server gave a JSON list.
- A busy server (`503`) gave "No result", an incorrect departure time, or a page with parts that were absent. The Dashboard now says that the server is busy, or asks again.
- Each visit to a map kept the old map in the memory.
- The theme Light or Dark changed with the system after a use of Automatic.
- The labels of the map did not change with the language. `<html>` had no language for the screen readers.
- A click on a copy of the world gave a longitude above 180.
- "Earlier" and "Later" could mix two trips. One click could open two departures. An old answer could show in the form of another kind of search.
- The French text said "1 résultat" for zero results.

### Build and publication

- The CI ignored a test that failed in `release.py`, `fetch.py` and `zones.py`. It did not test the Build of the timetables.
- `release.py` did not try again after some network errors, and a Build of some hours was lost.
- A second try could leave a part of the first one in a Release. The draft now goes out first.
- A cut GTFS file was accepted. Zones ignored a region with an unknown name.
- In the workflows that publish, only the step that publishes has the token.
- `geo publish` could put an older Week in `latest-<region>.json`. Two `geo group` of one Week could mix their files.

## To decide

Each line needs a choice of the user.

1. **`/valhalla/expansion`** gives all the edges that a search reads. A contour of 120 minutes in Paris is some 100 MB. Choices: remove the route, put it behind an env var, or give it a smaller limit.
2. **Rows of a CSV file after 10 s.** They get no typing correction and no interpolation (D188). The same address can thus have two results in one file. Choices: full quality with fewer rows in one file, or the present behaviour.
3. **Formulas in a CSV result.** A name of OSM that starts with `=` is a formula for a spreadsheet. A `'` before it stops this, but it changes the data for the other programs.
4. **Region with no new Channel.** If the publication stops between the Release and the Channel, a new start of the workflow Region ignores this region. Choices: one short job for each region, or the manual "Re-run failed jobs".
5. **Departure time with no time zone.** If no road is near the start, the Directions Tool uses UTC. Choices: an error, or the zone of the browser.
6. **Places of `/vroom` by car.** The limit is 500, and the server has no answer above about 150 (`routing.md` §7).
7. **CSS classes with no use.** `ui.rs` has five classes that come from PNeX. Keep them, or delete them.
8. **CSV files and slots.** A slow client can hold a slot for 15 s with a CSV file. A read before the slot would keep 10 MB for each waiting client. Choose the smaller risk.

## To check

- **A machine of GitHub that disappears.** `retry.yml` starts a workflow again only for the step "Reach Geofabrik". We have no example of the answer of GitHub for a lost machine, thus we did not change it.
- **Headers of a slow client.** `axum::serve` has perhaps no time limit for them. A proxy has one.
- **Deletion of the areas.** `areas_file` deletes a folder that can be in service, if only another Artifact changes.
- **A panic during a read of a Block.** The other readers of this Block could wait with no end.
- **A GTFS file with an old calendar** gives no trip, and nothing reports it. The same is true if no OA source matches.
- **"350 5th ave new york"** gives a place in Brooklyn. Compare it with Pelias.
- **Modes with no time.** From Paris to Marseille, the Directions Tool shows a dash for the motorcycle, the bicycle and on foot.

## Not checked

- The copies in `vendor/`, the port of libpostal, the training of `addrparse` and most of the examples.
- The corrections in the workflows: no workflow that publishes started after the change.
