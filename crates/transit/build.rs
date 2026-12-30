//! Compiles the timetable engine nigiri from `vendor/nigiri` (`routing.md` D164).
use std::path::{Path, PathBuf};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "cc" || e == "cpp" || e == "c") {
            out.push(path);
        }
    }
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/nigiri");
    let deps = root.join("deps");
    let mut files = Vec::new();
    sources(&root, &mut files);
    files.sort();
    let (c, cpp): (Vec<_>, Vec<_>) = files.into_iter().partition(|f| f.extension().is_some_and(|e| e == "c"));

    let mut build = cc::Build::new();
    build.warnings(false).extra_warnings(false).flag_if_supported("-w").opt_level(2).debug(false);
    for dir in ["cista", "utl", "fmt", "date", "geo", "ctx", "oh", "unordered_dense", "libmorton", "PEGTL"] {
        build.include(deps.join(dir).join("include"));
    }
    for dir in ["miniz", "wyhash", "rtree.c", "zstd/lib", "gen"] {
        build.include(deps.join(dir));
    }
    build.clone().files(c).compile("nigiri_c");
    build
        .cpp(true)
        .std("c++23")
        .include(root.join("include"))
        .define("FMT_HEADER_ONLY", None)
        .define("CISTA_FMT", None)
        // Valhalla has another version of the library `date` in the same binary: two names, no conflict.
        .define("date", "nigiri_date")
        // The Build reads the time zones of the operating system. The Run does not need them.
        .define("USE_OS_TZDB", "1")
        .define("HAS_REMOTE_API", "0")
        .files(cpp)
        .file("src/shim.cpp")
        .compile("nigiri");
    println!("cargo:rerun-if-changed=src/shim.cpp");
    println!("cargo:rerun-if-changed={}", root.display());
}
