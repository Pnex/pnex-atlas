# France online

Date: 2026-12-22. Question (D103): can an empty server get France from the public files? The user agreed to put France online on this day.

## Build on a machine of GitHub

The first Build stopped after 48 minutes, and nothing was public. The polyline file has one street in each line, and there were more lines than streets. In the code, only a line break in the name of a street can make one more line. We did not find the street in OSM, because the public search servers were full. The Build now writes a space in place of the line break.

| Measure | Value |
|---|---|
| Total time, with the publication | 2 h 23 min |
| `fetch` | 1,469 s |
| `ingest` | 1,668 s |
| `index` | 2,815 s |
| `route` | 1,325 s |
| Largest memory, without `route` | 8.4 GB |
| Smallest free disk | 69 GB |
| Artifact of the Geocoder | 11.0 GB, in 6 parts |
| Artifact of the Router | 4.5 GB, in 3 parts |

## An empty server

The server had an empty Cache in memory (`tmpfs`), 6 cores and the name `fr`. The two Services started one after the other.

| Measure | Geocoder | Router |
|---|---|---|
| Time from the start to the first response | 92 s | 98 s |
| Size of the Cache after the copy | 12.0 GB, with the libpostal model | 4.3 GB |

- The Geocoder gives responses before the copy is complete. In this time, a search took up to 8 s. After the copy, the median was 5 ms and the longest time was 63 ms.
- We stopped the Router with `SIGKILL` after 2.4 GB. It continued the download, received 2.1 GB, and was ready 29 s after the restart.

## Quality

- 17 searches of 17 gave the correct place: addresses, monuments, towns, and the five overseas departments.
- Ten routes have a plausible length, for example Paris to Marseille with 775 km. They include the ferry from Nice to Bastia and the overseas departments.
- A place in the sea near Martinique went to the line of a ferry. This is the usual operation of Valhalla.
- A matrix from Paris and Lyon to Toulouse and Nantes gave the error 154. The usual limit of Valhalla is 400 km.

## Not tested

- The change of the version with France. The two versions of the Geocoder need 22 GB, and the laptop did not have this space.
- The two Services in one process with France.
