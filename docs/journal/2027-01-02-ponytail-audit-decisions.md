# Decisions after the Ponytail audit (2027-01-02)

## Summary

The user asked us to complete the audit of 2027-01-01 (`2027-01-01-ponytail-audit.md`). This page gives the result of its 8 choices and of its 7 suspicions. The changes are on `main`, and the version 0.6.6 has them.

## Choices

| Subject | Result |
|---|---|
| `/valhalla/expansion` | A small limit (`routing.md` D191) |
| Rows of a CSV file after 10 s | No change. `run.md` D155 says it |
| Formulas in a CSV result | No change: a `'` is an error for the other programs. `run.md` D155 says it |
| Region with no new Channel | "Re-run failed jobs" in GitHub (`distribution.md` §3.4) |
| Departure time with no time zone | The zone of the browser |
| Places of `/vroom` by car | 500, as the user decided before |
| CSS classes with no use | Deleted |
| CSV files and slots | No change: 15 s of a slot is a smaller risk than 10 MB for each waiting client |

## Measures

One request at a time on the server of the user (version 0.6.5), by car from the centre of Paris:

| `/valhalla/expansion` | Size | Time |
|---|---|---|
| Contour of 10 minutes | 3 MB | 6.7 s |
| Contour of 20 minutes | 33 MB | 8.3 s |
| Contour of 30 minutes | 100 MB | 8.2 s |
| Route of 100 km to Orléans | 85 MB | 9.9 s |

5000 clients that do not complete their headers, on a local server with no data: the memory goes from 27 MB to 98 MB. After 40 s, the connections are open, and another request takes 1 ms.

## Suspicions

- **A panic during a read of a Block:** true. The other readers waited with no end. Corrected, with a test.
- **A GTFS file with an old calendar:** true. The Build now gives a warning, or stops if no file has a trip. `tools/fetch.py` gives a warning if no OA source matches.
- **Headers of a slow client:** true, with a small effect. No change: a public server needs a proxy (`deployment.md` §7).
- **Deletion of the areas:** false. The server opens all its connections at the load, and Linux keeps an open file after its deletion.
- **Modes with no time from Paris to Marseille:** correct. The distance is above the limit of these modes, and the page says it when the user selects one.
- **A machine of GitHub that disappears:** open. The list of the failed executions has no example.
- **"350 5th ave new york":** open. The four results have the same confidence, and Brooklyn is in the city of New York. The address in Manhattan is the third one. A comparison with Pelias needs its data of New York.
