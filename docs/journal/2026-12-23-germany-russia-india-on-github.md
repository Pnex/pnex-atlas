# Germany, Russia and India on a machine of GitHub

Date: 2026-12-23. The workflow `region.yml` built the two Artifacts of each country on a free machine of GitHub. Nothing went public. The limit of the workflow is 350 minutes.

| Measure | Germany | Russia | India |
|---|---|---|---|
| Fetch | 127 s | 2,387 s | 343 s |
| Ingest | 2,073 s | 1,444 s | 296 s |
| Index | 1,963 s | 704 s | 312 s |
| Routing | 1,258 s | 1,401 s | 815 s |
| Total | 90 min | 99 min | 30 min |
| Largest memory of the Geocoder | 8.6 GiB | 6.0 GiB | 8.3 GiB |
| Smallest free disk | 71 GB | 84 GB | 77 GB |
| Geocoding artifact | 12.0 GB | 3.7 GB | 2.2 GB |
| Routing artifact | 5.3 GB | 3.8 GB | 4.5 GB |

- The first attempt of Russia stopped, and `retry.yml` started it again.
- The test did not measure the memory of the Routing build, or the quality of the answers.
