# VROOM, copy for pnex-atlas

This is the source of VROOM at the commit `3408457` of 2026-12-09 (after v1.15.0), from `https://github.com/VROOM-Project/vroom` (`routing.md` D144). It has no change yet.

The copy keeps only `LICENSE`, `src/` and the headers of the three bundled libraries: RapidJSON (MIT, without `bin/jsonchecker/`, the only part under the JSON License), polylineencoder (MIT) and cxxopts (MIT).

`crates/vroom/build.rs` compiles `src/` with `cc`, without `main.cpp`, `routing/` (the HTTP clients of the routing engines) and `algorithms/validation/check.cpp` and `choose_ETA.cpp` (the plan mode, which needs GLPK, GPL-3). Atlas gives the matrices. `make -C vendor/vroom/src USE_ROUTING=false` gives the `vroom` command with the same files.

To update VROOM, copy the new version with the same files, then apply the changes of this file.

**Caution:** VROOM refuses all contributions made with an LLM (`AI_POLICY.md` of VROOM). Do not send our changes to VROOM. Keep them in this copy.
