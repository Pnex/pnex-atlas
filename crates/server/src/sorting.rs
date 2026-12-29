//! `pelias-sorting`: the order of a response with only Admin areas (`sortResponseData` with `hasAdminOnlyResults`).

use serde_json::{Map, Value};

use crate::dedupe::layer;

type Is = fn(&Value) -> bool;

fn num(p: &Value, k: &str) -> f64 {
    p[k].as_f64().unwrap_or(0.0)
}

/// `_.inRange(value, start, end)`: `start <= value < end`.
fn in_range(p: &Value, l: &str, k: &str, lo: f64, hi: f64) -> bool {
    layer(p) == l && (lo..hi).contains(&num(p, k))
}

macro_rules! band {
    ($name:ident, $layer:literal) => {
        fn $name(p: &Value) -> bool {
            layer(p) == $layer
        }
    };
    ($name:ident, $layer:literal, $field:literal, $lo:expr, $hi:expr) => {
        fn $name(p: &Value) -> bool {
            in_range(p, $layer, $field, $lo, $hi)
        }
    };
}

const INF: f64 = f64::INFINITY;
band!(continent, "continent");
band!(country, "country");
band!(dependency, "dependency");
band!(macroregion, "macroregion");
band!(region, "region");
band!(macrocounty, "macrocounty");
band!(county, "county");
band!(borough, "borough");
band!(macrohood, "macrohood");
band!(venue, "venue");
band!(mega_locality, "locality", "population", 4_000_000.0, INF);
band!(large_locality, "locality", "population", 500_000.0, 4_000_000.0);
band!(medium_locality, "locality", "population", 5_000.0, 500_000.0);
band!(small_locality, "locality", "population", 0.0, 5_000.0);
band!(mega_localadmin, "localadmin", "population", 4_000_000.0, INF);
band!(large_localadmin, "localadmin", "population", 500_000.0, 4_000_000.0);
band!(medium_localadmin, "localadmin", "population", 5_000.0, 500_000.0);
band!(small_localadmin, "localadmin", "population", 0.0, 5_000.0);
band!(very_popular_hood, "neighbourhood", "popularity", 10_000.0, INF);
band!(popular_hood, "neighbourhood", "popularity", 1_000.0, 10_000.0);
band!(nonpopular_hood, "neighbourhood", "popularity", 0.0, 1_000.0);

enum Resolve {
    Population,
    /// The focus point, else the field.
    Focus(&'static str),
    Score,
}

/// `fallbacks`, in order.
const FALLBACKS: [(Is, Resolve); 21] = [
    (mega_locality, Resolve::Population),
    (mega_localadmin, Resolve::Population),
    (continent, Resolve::Population),
    (country, Resolve::Population),
    (dependency, Resolve::Population),
    (large_locality, Resolve::Focus("population")),
    (large_localadmin, Resolve::Focus("population")),
    (macroregion, Resolve::Population),
    (region, Resolve::Population),
    (borough, Resolve::Population),
    (very_popular_hood, Resolve::Focus("popularity")),
    (medium_locality, Resolve::Focus("population")),
    (medium_localadmin, Resolve::Focus("population")),
    (macrohood, Resolve::Population),
    (venue, Resolve::Score),
    (popular_hood, Resolve::Focus("popularity")),
    (small_locality, Resolve::Focus("population")),
    (small_localadmin, Resolve::Focus("population")),
    // D57: Pelias has the two counties before `macrohood`, thus a French canton before its commune.
    (macrocounty, Resolve::Population),
    (county, Resolve::Population),
    (nonpopular_hood, Resolve::Focus("popularity")),
];

/// The JS comparator: negative when `a` comes first. The score is `_score`, NaN when absent (Placeholder).
fn compare(a: (&Value, f64), b: (&Value, f64), focus: Option<(f64, f64)>) -> f64 {
    let ((p1, s1), (p2, s2)) = (a, b);
    let Some((is, resolve)) = FALLBACKS.iter().find(|(is, _)| is(p1) || is(p2)) else {
        // The 'else' case: never 0, as the JS.
        if s1.is_nan() || s2.is_nan() || s1 == s2 {
            return -1.0;
        }
        return if s1 > s2 { -1.0 } else { 1.0 };
    };
    if !(is(p1) && is(p2)) {
        return if is(p1) { -1.0 } else { 1.0 };
    }
    match resolve {
        Resolve::Population => num(p2, "population") - num(p1, "population"),
        Resolve::Score => s2 - s1,
        Resolve::Focus(field) => match focus {
            Some((lat, lon)) => {
                let d = |p: &Value| crate::geolib_distance(lat, lon, p["center"][1].as_f64().unwrap_or(0.0), p["center"][0].as_f64().unwrap_or(0.0));
                d(p1) - d(p2)
            }
            None => num(p2, field) - num(p1, field),
        },
    }
}

/// `hasAdminOnlyResults`: no `venue`, `address` or `street`.
pub fn admin_only(places: &[(f32, Value)]) -> bool {
    !places.iter().any(|(_, p)| matches!(layer(p), "venue" | "address" | "street"))
}

/// `res.data.sort(comparator)`. The comparator is not consistent on ties, so the order depends on the algorithm:
/// this is the V8 TimSort for less than 64 items, one run then a binary insertion sort.
/// shortcut: no merge of runs above 63 items; port `MergeCollapse` if a response can have more.
pub fn sort(places: &mut [(f32, Value)], clean: &Map<String, Value>) {
    let focus = clean.get("focus.point.lat").and_then(Value::as_f64).zip(clean.get("focus.point.lon").and_then(Value::as_f64));
    let score = |x: &(f32, Value)| f64::from(x.0);
    let cmp = |x: &(f32, Value), y: &(f32, Value)| compare((&x.1, score(x)), (&y.1, score(y)), focus);
    let n = places.len();
    if n < 2 || n >= 64 {
        return;
    }
    // `CountAndMakeRun`.
    let mut run = 2;
    let descending = cmp(&places[1], &places[0]) < 0.0;
    while run < n {
        let o = cmp(&places[run], &places[run - 1]);
        if (descending && o >= 0.0) || (!descending && o < 0.0) {
            break;
        }
        run += 1;
    }
    if descending {
        places[..run].reverse();
    }
    // `BinaryInsertionSort`.
    for start in run..n {
        let (mut left, mut right) = (0, start);
        while left < right {
            let mid = left + ((right - left) >> 1);
            if cmp(&places[start], &places[mid]) < 0.0 {
                right = mid;
            } else {
                left = mid + 1;
            }
        }
        places[left..=start].rotate_right(1);
    }
    own_town_first(places);
}

/// D125: Pelias puts a borough before a town with less than 500,000 people: "Lyon" gave its 7th arrondissement.
fn own_town_first(places: &mut [(f32, Value)]) {
    for i in 0..places.len() {
        let Some(town) = places[i].1["parent"]["locality"][0]["id"].as_str().filter(|_| borough(&places[i].1)) else { continue };
        let gid = format!("whosonfirst:locality:{town}");
        if let Some(n) = places[i..].iter().position(|(_, p)| p["gid"] == *gid) {
            places[i..=i + n].rotate_right(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn mega_locality_first() {
        let p = |gid: &str, pop: u64| (f32::NAN, json!({ "gid": gid, "population": pop }));
        let mut v = vec![p("whosonfirst:localadmin:1", 500_000), p("whosonfirst:neighbourhood:2", 0), p("whosonfirst:locality:3", 5_000_000)];
        super::sort(&mut v, &Default::default());
        let gids: Vec<&str> = v.iter().map(|x| x.1["gid"].as_str().unwrap()).collect();
        assert_eq!(gids, ["whosonfirst:locality:3", "whosonfirst:localadmin:1", "whosonfirst:neighbourhood:2"]);
    }

    #[test]
    fn town_before_its_borough() {
        let town = |id: &str, pop: u64| (f32::NAN, json!({ "gid": format!("whosonfirst:locality:{id}"), "population": pop }));
        let borough = |town: &str| (f32::NAN, json!({ "gid": "whosonfirst:borough:1", "parent": { "locality": [{ "id": town }] } }));
        let order = |mut v: Vec<(f32, serde_json::Value)>| {
            super::sort(&mut v, &Default::default());
            v[0].1["gid"].as_str().unwrap().to_owned()
        };
        assert_eq!(order(vec![borough("69"), town("69", 472_317), town("7", 0)]), "whosonfirst:locality:69");
        assert_eq!(order(vec![borough("99"), town("69", 472_317)]), "whosonfirst:borough:1");
    }

    #[test]
    fn small_commune_before_its_canton() {
        let p = |gid: &str| (f32::NAN, json!({ "gid": gid, "population": 0 }));
        let mut v = vec![p("whosonfirst:county:1"), p("whosonfirst:locality:2"), p("whosonfirst:region:3")];
        super::sort(&mut v, &Default::default());
        assert_eq!(
            v.iter().map(|x| x.1["gid"].as_str().unwrap()).collect::<Vec<_>>(),
            ["whosonfirst:region:3", "whosonfirst:locality:2", "whosonfirst:county:1"]
        );
    }
}
