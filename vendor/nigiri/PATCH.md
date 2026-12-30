# nigiri, copy for pnex-atlas

This is the source of nigiri (`https://github.com/motis-project/nigiri`, MIT), the timetable engine of MOTIS, at the commit `88b04ac07874c48f1aaf507079a4a93197aa0ccc` (`transit.md` D164). `crates/transit/build.rs` compiles all the files of this folder with `cc`.

The copy keeps only the parts that read GTFS files and find journeys. These parts are out:

- the delays (GTFS-RT, VDV, SIRI) and NeTEx: they need Protobuf and pugixml
- the search on a graphics card (CUDA)
- the tools, the tests and the generator of requests.

Changes in the files that stay:

- `get_otel_tracer.h`: empty classes in place of OpenTelemetry.
- `transliterator.cc`: no ICU, a name keeps its script.
- `register.cc`: no Lua, a script of the user is an error.
- `interval_estimate.h`: a search with too few journeys gets a range that is 2 times larger, not up to 6 times.

`deps/` has only the files that the compiler reads, from the commits in `.pkg.lock` of nigiri: cista, ctx, date, fmt, geo, libmorton, miniz, oh, PEGTL, rtree.c, unordered_dense, utl, wyhash, and `zstd.h`. Each folder has its license. `deps/gen/miniz_export.h` replaces a file that CMake generates. Boost comes from the system.

`build.rs` renames the namespace `date` to `nigiri_date`, because Valhalla has another version of this library in the same binary.
