# VROOM, copy for pnex-atlas

This is the source of VROOM from our fork `https://github.com/Pnex/vroom`, at the commit `d80a2f73` (`routing.md` D144). The fork starts at the commit `3408457` of VROOM (2026-12-09, after v1.15.0). It has three changes, each one with its cases in `tests/pnex/` of the fork:

- `src/structures/vroom/tw_route.cpp`: a break goes first only when the job cannot go first (VROOM issues #1345, #1251, #1337, #1355). Before, a shipment stayed unassigned, and VROOM refused some of its own routes.
- `src/structures/vroom/input/input.cpp`: a job stays possible for a vehicle when its setup time disappears at a shared place (#1329).
- `src/problems/vrp.h`: the solutions are the same with several threads (#1276). All the first solutions finish, then the server removes the duplicates in a fixed order.

The copy keeps only `LICENSE`, `src/` and the headers of the three bundled libraries: RapidJSON (MIT, without `bin/jsonchecker/`, the only part under the JSON License), polylineencoder (MIT) and cxxopts (MIT).

`crates/vroom/build.rs` compiles `src/` with `cc`, without `main.cpp`, `routing/` (the HTTP clients of the routing engines) and `algorithms/validation/check.cpp` and `choose_ETA.cpp` (the plan mode, which needs GLPK, GPL-3). Atlas gives the matrices. `make -C vendor/vroom/src USE_ROUTING=false` gives the `vroom` command with the same files.

To change VROOM, make the commit in the fork, then copy its `src/` here and update this file.

**Caution:** VROOM refuses all contributions made with an LLM (`AI_POLICY.md` of VROOM). Do not send our changes to VROOM. Keep them in the fork.
