# VROOM, copy for pnex-atlas

This is the source of VROOM at the commit `3408457` of 2026-12-09 (after v1.15.0), from `https://github.com/VROOM-Project/vroom` (`routing.md` D144). It has no change yet.

The copy keeps only `LICENSE`, `src/` and the headers of the three bundled libraries: RapidJSON (MIT, without `bin/jsonchecker/`, the only part under the JSON License), polylineencoder (MIT) and cxxopts (MIT).

Build: `make -C vendor/vroom/src USE_ROUTING=false`. It writes `lib/libvroom.a` and `bin/vroom`, with no system library. Atlas gives the matrix, thus VROOM does not call a routing engine.

To update VROOM, copy the new version with the same files, then apply the changes of this file.

**Caution:** VROOM refuses all contributions made with an LLM (`AI_POLICY.md` of VROOM). Do not send our changes to VROOM. Keep them in this copy.
