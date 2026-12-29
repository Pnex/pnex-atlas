# VROOM and vrp-pragmatic on the Solomon problems, 2026-12-29

The question was: which solver gives the best order of the stops, VROOM (C++) or `vrp-pragmatic` (Rust)? The test used VROOM at the commit `3408457` and `vrp-cli` 1.25.0 on one machine with 16 cores.

`tools/vrp_compare.py` gives the same problem to the two solvers. Each problem has time windows and a capacity. The distance is the straight line, thus the results compare the solvers, not the roads. The script calculates the distance and checks each time window, each capacity and each stop from the routes. It does not use the values of the solvers.

- VROOM: `-x 5 -t 16`, the matrix in integers (distance × 1000), a fixed cost of 10⁹ for each vehicle (fewer vehicles first, as the Solomon objective).
- `vrp-cli solve solomon`: all the cores, `--max-time` 10 s for 100 stops and 60 s for 1000 stops.

## 56 Solomon problems, 100 stops

| Family | VROOM better | vrp better | Same | Distance of vrp | Time of VROOM |
|---|---|---|---|---|---|
| C1 | 0 | 0 | 9 | +0.0 % | 0.17 s |
| C2 | 2 | 0 | 6 | +4.5 % | 0.27 s |
| R1 | 11 | 1 | 0 | +3.2 % | 0.58 s |
| R2 | 11 | 0 | 0 | +3.0 % | 0.62 s |
| RC1 | 8 | 0 | 0 | +1.0 % | 0.46 s |
| RC2 | 4 | 4 | 0 | +6.0 % | 0.89 s |
| All | 36 | 5 | 15 | +2.9 % | median 0.47 s, max 2.19 s |

The 5 problems where vrp is better use one vehicle less. VROOM uses 429 vehicles and vrp uses 435.

## 6 Gehring and Homberger problems, 1000 stops

| Problem | VROOM | vrp (60 s) | Distance of vrp |
|---|---|---|---|
| C1_10_1 | 100 vehicles, 42478.95, 25 s | 100 vehicles, 42632.55 | +0.4 % |
| C2_10_1 | 30 vehicles, 16891.79, 22 s | 31 vehicles, 17844.42 | +5.6 % |
| R1_10_1 | 100 vehicles, 56529.84, 113 s | 101 vehicles, 61896.73 | +9.5 % |
| R2_10_1 | 19 vehicles, 46399.31, 53 s | 21 vehicles, 50154.30 | +8.1 % |
| RC1_10_1 | 93 vehicles, 49306.47, 71 s | 92 vehicles, 53905.47 | +9.3 % |
| RC2_10_1 | 25 vehicles, 30116.00, 64 s | 25 vehicles, 34094.59 | +13.2 % |

- No route of the two solvers breaks a time window or a capacity.
- With `-x 5`, VROOM needs up to 113 s for 1000 stops. A request on the server thus needs a limit of time (`l`) or a lower `x`.
- The code of vrp has 129 commits in 2026, but its last release on crates.io is of 2024.

Decision of the user: VROOM, from our copy in `vendor/vroom` (`routing.md` D144).

## `/vroom` on the server, Luxembourg

The server had the Zone `lu` and one machine with 16 cores. The problem had 120 jobs at random places in Luxembourg, a service of 5 min, a capacity of 35 for each of 4 vehicles, and a window of 3 h for one job in 3.

| Measure | Value |
|---|---|
| Time of the request | 7.9 s |
| Time of VROOM | 2.9 s |
| Time of the matrix (121 places, 9 blocks of 50 × 50) | about 5 s |
| Answer | 4 routes, 758 km, 2 jobs not assigned |
