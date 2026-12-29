//! Compiles libvroom from `vendor/vroom` (`routing.md` D144) with no routing engine: Atlas gives the matrices.
use std::path::{Path, PathBuf};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            // `routing/` holds the HTTP clients of OSRM, ORS and Valhalla, and `USE_ROUTING=false` removes them.
            if path.file_name().unwrap() != "routing" {
                sources(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "cpp")
            // `check.cpp` and `choose_ETA.cpp` give the plan mode (`-c`) and need GLPK, which is GPL-3.
            && !["main.cpp", "check.cpp", "choose_ETA.cpp"].contains(&path.file_name().unwrap().to_str().unwrap())
        {
            out.push(path);
        }
    }
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/vroom");
    let src = root.join("src");
    let mut files = Vec::new();
    sources(&src, &mut files);
    files.sort();
    cc::Build::new()
        .cpp(true)
        .std("c++20")
        .opt_level(3)
        .define("USE_ROUTING", "false")
        .define("ASIO_STANDALONE", None)
        .include(&src)
        .include(root.join("include/rapidjson/include"))
        .warnings(false)
        .files(&files)
        .file("src/shim.cpp")
        .compile("vroom");
    println!("cargo:rerun-if-changed=src/shim.cpp");
    println!("cargo:rerun-if-changed={}", src.display());
}
