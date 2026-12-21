//! Differential check of the port (D52) with the C library, for each text: the features of each token (C
//! prints them), the labels of the CRF from the features of C, and the result of `parse_address`.
//! Usage: `PNEX_ATLAS_LIBPOSTAL_DATA=<dir> cargo run --release -p postal --features c-oracle --example port_parse -- corpus.jsonl`
//! (one JSON string, or an object with `text`, per line).
use std::ffi::{CStr, CString, c_char, c_void};
use std::io::{BufRead, Read, Seek};

#[repr(C)]
struct Response {
    n: usize,
    components: *mut *mut c_char,
    labels: *mut *mut c_char,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Options {
    language: *mut c_char,
    country: *mut c_char,
}
unsafe extern "C" {
    fn libpostal_get_address_parser_default_options() -> Options;
    fn libpostal_parse_address(address: *mut c_char, options: Options) -> *mut Response;
    fn address_parser_print_features(on: bool) -> bool;
    fn fflush(f: *mut c_void) -> i32;
    fn dup(fd: i32) -> i32;
    fn dup2(a: i32, b: i32) -> i32;
}

fn main() {
    let data = std::env::var("PNEX_ATLAS_LIBPOSTAL_DATA").expect("PNEX_ATLAS_LIBPOSTAL_DATA");
    let texts: Vec<String> =
        std::io::BufReader::new(std::fs::File::open(std::env::args().nth(1).unwrap()).unwrap())
            .lines()
            .map(|l| match serde_json::from_str(&l.unwrap()).unwrap() {
                serde_json::Value::String(s) => s,
                v => v["text"].as_str().unwrap_or_default().to_string(),
            })
            .collect();
    let t0 = std::time::Instant::now();
    let parser = postal::port::Parser::load(std::path::Path::new(&data)).unwrap();
    eprintln!("port model load: {:?}", t0.elapsed());
    // Memory and latency, before the comparison (C prints its features in the comparison).
    let rss = || {
        let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        s.lines()
            .filter(|l| l.starts_with("RssAnon") || l.starts_with("RssFile"))
            .map(|l| l.split_whitespace().take(2).collect::<Vec<_>>().join(" "))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let r0 = rss();
    let t = std::time::Instant::now();
    texts.iter().for_each(|x| drop(parser.parse(x)));
    eprintln!(
        "port, first pass (page faults of the memory map): {:?} per text",
        t.elapsed() / texts.len().max(1) as u32
    );
    let t = std::time::Instant::now();
    texts.iter().for_each(|x| drop(parser.parse(x)));
    eprintln!(
        "port: {:?} per text; RSS {r0} -> {}",
        t.elapsed() / texts.len().max(1) as u32,
        rss()
    );
    let r0 = rss();
    let t = std::time::Instant::now();
    postal::c::setup(&data).unwrap();
    let load = t.elapsed();
    texts.iter().for_each(|x| drop(postal::c::parse(x)));
    let t = std::time::Instant::now();
    texts.iter().for_each(|x| drop(postal::c::parse(x)));
    eprintln!(
        "C: load {load:?}, {:?} per text; RSS {r0} -> {}",
        t.elapsed() / texts.len().max(1) as u32,
        rss()
    );
    let mut out = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(std::env::temp_dir().join("port_parse.features"))
        .unwrap();
    let (mut same, mut n, mut bypass) = (0, 0, 0);
    let (mut same_features, mut same_parse, mut shown) = (0, 0, 0);
    for text in &texts {
        let ct = CString::new(text.replace('\0', " ")).unwrap();
        out.set_len(0).unwrap();
        out.rewind().unwrap();
        // SAFETY: stdout is redirected to the file during the C call, then restored.
        let (labels, c_parse): (Vec<String>, Vec<(String, String)>) = unsafe {
            fflush(std::ptr::null_mut());
            let saved = dup(1);
            dup2(std::os::fd::AsRawFd::as_raw_fd(&out), 1);
            address_parser_print_features(true);
            let r = libpostal_parse_address(
                ct.as_ptr() as *mut _,
                libpostal_get_address_parser_default_options(),
            );
            fflush(std::ptr::null_mut());
            dup2(saved, 1);
            let get = |p: *mut *mut c_char, i: usize| {
                CStr::from_ptr(*p.add(i)).to_string_lossy().into_owned()
            };
            (
                (0..(*r).n).map(|i| get((*r).labels, i)).collect(),
                (0..(*r).n)
                    .map(|i| (get((*r).labels, i), get((*r).components, i)))
                    .collect(),
            )
        };
        let ours_parse = parser.parse(text);
        if ours_parse == c_parse {
            same_parse += 1;
        } else if shown < 15 {
            shown += 1;
            println!("parse {text:?}\n  c:    {c_parse:?}\n  port: {ours_parse:?}");
        }
        let mut s = String::new();
        out.rewind().unwrap();
        out.read_to_string(&mut s).unwrap();
        let features: Vec<(Vec<String>, Vec<String>)> = s
            .lines()
            .filter(|l| l.starts_with("{ "))
            .map(|l| {
                let (mut st, mut prev) = (Vec::new(), Vec::new());
                for f in l
                    .trim_start_matches("{ ")
                    .trim_end_matches(" }")
                    .split(", ")
                {
                    match f.strip_prefix("prev tag+") {
                        Some(p) => prev.push(p.to_string()),
                        None => st.push(f.to_string()),
                    }
                }
                (st, prev)
            })
            .collect();
        if features.is_empty() {
            bypass += 1;
            continue;
        }
        let c_lines: Vec<&str> = s.lines().filter(|l| l.starts_with("{ ")).collect();
        let ours_lines: Vec<String> = parser
            .all_features(text)
            .iter()
            .map(|(f, p)| {
                let mut v: Vec<String> = f
                    .iter()
                    .map(|x| String::from_utf8_lossy(x).into_owned())
                    .collect();
                v.extend(
                    p.iter()
                        .map(|x| format!("prev tag+{}", String::from_utf8_lossy(x))),
                );
                format!("{{ {} }}", v.join(", "))
            })
            .collect();
        if ours_lines == c_lines {
            same_features += 1;
        } else if shown < 15 {
            shown += 1;
            for (k, (a, b)) in c_lines.iter().zip(ours_lines.iter()).enumerate() {
                if a != b {
                    let (sa, sb): (
                        std::collections::BTreeSet<&str>,
                        std::collections::BTreeSet<&str>,
                    ) = (
                        a.trim_matches(|c| c == '{' || c == '}' || c == ' ')
                            .split(", ")
                            .collect(),
                        b.trim_matches(|c| c == '{' || c == '}' || c == ' ')
                            .split(", ")
                            .collect(),
                    );
                    println!(
                        "features {text:?} token {k}\n  only c:    {:?}\n  only port: {:?}",
                        sa.difference(&sb).collect::<Vec<_>>(),
                        sb.difference(&sa).collect::<Vec<_>>()
                    );
                    break;
                }
            }
            if c_lines.len() != ours_lines.len() {
                println!(
                    "features {text:?}: {} tokens in C, {} in the port",
                    c_lines.len(),
                    ours_lines.len()
                );
            }
        }
        let mut ours: Vec<String> = parser
            .crf
            .predict(&features)
            .into_iter()
            .map(|i| parser.crf.classes[i].clone())
            .collect();
        ours.dedup();
        n += 1;
        if ours == labels {
            same += 1;
        } else if n - same <= 10 {
            println!("{text:?}\n  c:    {labels:?}\n  port: {ours:?}");
        }
    }
    println!(
        "{n} texts through the CRF: same features {same_features}, same labels from the C features {same}; {bypass} texts without the CRF"
    );
    println!("{} texts: same parse_address {same_parse}", texts.len());
}
