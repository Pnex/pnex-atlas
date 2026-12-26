//! Prints the documents that one Rescue Index finds. Usage: rescue_find <index dir> <partition> <text>...
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let r = rescue::Rescue::open(&[(format!("{}/rescue/{}", args[1], args[2]).as_ref(), 0)]).unwrap();
    let index = index::tantivy::Index::open_in_dir(format!("{}/{}", args[1], args[2])).unwrap();
    let s = index.reader().unwrap().searcher();
    for text in &args[3..] {
        println!("== {text}");
        for (score, a) in r.search(&rescue::Query { text, focus: None, rect: None, limit: 8 }, None) {
            let p = index::place::stored(&s, &index.schema(), a).unwrap();
            println!("  {score:.2} {} {} {} {}", p["gid"], p["name"]["default"][0], p["parent"]["localadmin"][0]["name"], p["parent"]["locality"][0]["name"]);
        }
    }
}
