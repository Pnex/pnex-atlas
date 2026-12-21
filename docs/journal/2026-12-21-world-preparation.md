# Preparation of the world, 2026-12-21

This record gives the state of the work on the day of a pause. The work continues from 2026-12-25. No new data is public.

## Decisions of the user

- France comes before the world, from the Build to the update of a server. The world starts only after the user agrees.
- The user approved the sources with clear terms. A source with unclear terms stays out (journal `2026-12-21-licenses-of-the-world.md`).
- The public files are in GitHub Releases, with no storage cost. There is one Build each month at the start, and the last two versions stay.

## Results

- The list of the regions has 246 regions. All of its 253 Geofabrik files exist, with 84.8 GB in total.
- A server with an empty Cache and the names `lu ad mc` downloaded the three public files. Its answers for Luxembourg and Andorra were correct.
- The National Address Database has 99,226,272 addresses in 45 states, Washington DC and the US Virgin Islands. One state takes 155 s to extract on the laptop, after the download.
- Some machines of GitHub have no route to Geofabrik. The workflow `retry.yml` started Switzerland and California again on another machine.

These regions have a complete Build on a machine of GitHub:

| Region | Geocoder | Router | `ingest` | `index` | `route` |
|---|---|---|---|---|---|
| Spain | 4,862 MB | not noted | 1,051 s | 1,129 s | 638 s |
| Switzerland | 1,739 MB | 662 MB | 185 s | 219 s | 122 s |
| Austria | 1,443 MB | 845 MB | 244 s | 243 s | 212 s |
| Kentucky | 964 MB | 289 MB | 159 s | 216 s | 63 s |
| Malaysia, Singapore, Brunei | 253 MB | 688 MB | 45 s | 41 s | 142 s |
| Gulf countries | 191 MB | not noted | 39 s | 36 s | 169 s |
| Small islands of the Caribbean | 136 MB | not noted | 16 s | 27 s | 23 s |
| Faroe Islands | 13 MB | 9 MB | 3 s | 3 s | 7 s |

Rhode Island also has a complete Build, with the new database of the USA. California and New York were not complete at the time of the pause.

The search was tested with 22 texts on five regions: the Faroe Islands, Guernsey and Jersey, Bermuda, Rhode Island and the Caribbean. One town was wrong: WOF has "Vágur" at the place of Klaksvík. Nobody tested the search on the other regions of the table.

## State of the Zones

- To cut a full continent on one machine is not practical. The estimate is more memory than the machine has. There is no measure.
- The new method is in `tools/zones.py`: each machine downloads only the Geofabrik files that touch its Zone, then cuts and merges them. A border between two continents is then a usual border.
- Some files are downloaded several times. The number is not known yet.
- The small tests of the script pass. No Zone has a Build with this method. The workflow `zones.yml` uses it, but it cannot start before the file `crates/geo/zones.json` exists.
- The groups of cells need the output of the workflow `survey.yml` for Europe and Russia (run 50881574902). GitHub keeps it for 30 days.
