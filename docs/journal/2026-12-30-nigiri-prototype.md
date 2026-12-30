# Prototype of the public transport with nigiri (2026-12-30)

Question: can the engine `nigiri` of MOTIS go into the `geo` binary, and what does it cost? The prototype is a separate program. It is not linked with Valhalla.

- nigiri commit `88b04ac07874c48f1aaf507079a4a93197aa0ccc`, MIT.
- Data: the official GTFS file of Luxembourg, `gtfs-20261223-20270702.zip` (17.7 MB, CC-BY), 2,889 stops.
- Computer: 16 threads, g++ 13.3.

| Measure | Value |
|---|---|
| Build of the timetable, 60 days | 1.3 s, 113 MB of memory |
| Timetable file, 60 days | 4.7 MB, 0.6 MB with zstd |
| Timetable file, 180 days | 6.3 MB |
| Shapes of the lines | 37 MB with no compression |
| Search in a range of one hour, 1,000 random pairs, one thread | 14 ms at p50, 185 ms at p99, 351 ms at most |
| Memory of the search program | 26 MB |
| Size in the binary (Build and search, no debug symbols) | 3.3 MB |
| Compilation of the reduced copy | about 11 minutes of processor time, one minute with 14 threads |

A search from the center of Luxembourg to the center of Esch-sur-Alzette, from 17:00 to 18:00, gives 11 journeys. The first one is the tram T1, then the train RE, in 48 minutes. The walks to the stops are straight lines here. The times were not compared with another planner.

## The parts that Atlas does not need

The full nigiri needs about 35 libraries and 1.1 GB of source code. These parts are out of the reduced copy:

| Part | Library that goes out |
|---|---|
| Delays (GTFS-RT, VDV, SIRI) | Protobuf, pugixml |
| Names in another script | ICU |
| Scripts of the user | LuaJIT, sol2 |
| NeTEx files | pugixml |
| Traces | OpenTelemetry |
| Search on a graphics card | CUDA |

These libraries stay: cista, utl, fmt, date, geo, oh, PEGTL, miniz, zstd, wyhash, unordered_dense, rtree.c, and Boost.JSON.

## Not known yet

- Valhalla also contains the library `date`. Two copies in one binary can conflict.
- The time zones: the prototype reads the ones of the operating system. The Run image does not have them.
- Clang 18 refuses three lines of nigiri. g++ 13 accepts them.
- The size and the memory for a large country.
