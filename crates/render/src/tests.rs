use serde_json::json;

use super::*;

/// The fields of a protobuf message.
fn field(n: u8, bytes: &[u8]) -> Vec<u8> {
    [&[n << 3 | 2, bytes.len() as u8][..], bytes].concat()
}

fn number(n: u8, v: u8) -> Vec<u8> {
    vec![n << 3, v]
}

/// A Map tile with an extent of 100: a square of `water` in the west half.
fn water() -> Vec<u8> {
    let zig = |v: i8| ((v << 1) ^ (v >> 7)) as u8;
    let geometry = [9, zig(0), zig(0), 26, zig(50), zig(0), zig(0), zig(100u8 as i8), zig(-50), zig(0), 15];
    // The value 100 does not fit in one byte of zigzag: 200 is two bytes.
    let geometry = [&geometry[..7], &[200, 1], &geometry[8..]].concat();
    let feature = [field(2, &[0, 0]), number(3, 3), field(4, &geometry)].concat();
    let layer = [field(1, b"water"), field(2, &feature), field(3, b"kind"), field(4, &field(1, b"lake")), number(5, 100)].concat();
    field(3, &layer)
}

fn view(center: [f64; 2], zoom: f64) -> View {
    View { center, zoom, width: 100, height: 100, ratio: 1.0 }
}

fn image(style: serde_json::Value, view: View, drawings: &[Drawing], markers: &[Marker]) -> Pixmap {
    let tiles = |list: &[(u8, u32, u32)]| Ok(list.iter().map(|_| Some(water())).collect());
    let files = Files { tiles: &tiles, zooms: [0, 0], file: &|_| None, end: None };
    Pixmap::decode_png(&png(&Style::new(&style).unwrap(), &view, &files, drawings, markers, "").unwrap()).unwrap()
}

fn at(image: &Pixmap, x: u32, y: u32) -> [u8; 3] {
    let c = image.pixel(x, y).unwrap();
    [c.red(), c.green(), c.blue()]
}

#[test]
fn draws_the_layers_of_the_style() {
    let style = |filter: &str| {
        json!({ "version": 8, "sources": {}, "layers": [
            { "id": "a", "type": "background", "paint": { "background-color": "#ff0000" } },
            { "id": "b", "type": "fill", "source": "s", "source-layer": "water", "filter": ["==", "kind", filter],
              "paint": { "fill-color": ["interpolate", ["linear"], ["zoom"], 0, "#0000ff", 10, "#00ff00"] } },
        ] })
    };
    // The view is on the line between the water and the ground.
    let lake = image(style("lake"), view([0.0, 0.0], 0.0), &[], &[]);
    assert_eq!([at(&lake, 10, 50), at(&lake, 49, 50), at(&lake, 51, 50)], [[0, 0, 255], [0, 0, 255], [255, 0, 0]]);
    // The next world is on the other side of 180°.
    let next = image(style("lake"), view([180.0, 0.0], 0.0), &[], &[]);
    assert_eq!([at(&next, 40, 50), at(&next, 60, 50)], [[255, 0, 0], [0, 0, 255]]);
    assert_eq!(at(&image(style("sea"), view([0.0, 0.0], 0.0), &[], &[]), 10, 50), [255, 0, 0]);
    assert!(Style::new(&json!({ "version": 8, "layers": [{ "id": "x", "type": "fill", "paint": { "fill-color": ["no"] } }] })).is_err());
}

#[test]
fn changes_the_layers_of_a_style() {
    let base = || {
        json!({ "version": 8, "sources": {}, "layers": [
            { "id": "ground", "type": "background", "paint": { "background-color": "#ff0000", "background-opacity": 1 } },
            { "id": "water", "type": "fill", "source": "s", "source-layer": "water", "paint": { "fill-color": "#0000ff" } },
        ] })
    };
    let changed = |changes: serde_json::Value| {
        let mut style = base();
        style::change(&mut style, serde_json::from_value(changes).unwrap()).map(|()| style)
    };
    let pixels = |changes| {
        let image = image(changed(changes).unwrap(), view([0.0, 0.0], 0.0), &[], &[]);
        [at(&image, 10, 50), at(&image, 90, 50)]
    };
    assert_eq!(pixels(json!([{ "id": "water", "paint": { "fill-color": "#00ff00" } }])), [[0, 255, 0], [255, 0, 0]]);
    assert_eq!(pixels(json!([{ "id": "water", "layout": { "visibility": "none" } }])), [[255, 0, 0], [255, 0, 0]]);
    let new = |before: Option<&str>| {
        let mut new = json!({ "id": "new", "type": "background", "paint": { "background-color": "#ffffff" } });
        before.iter().for_each(|b| new["before"] = json!(b));
        json!([new])
    };
    assert_eq!(pixels(new(None)), [[255; 3]; 2]);
    assert_eq!(pixels(new(Some("water"))), [[0, 0, 255], [255; 3]]);
    // The other members stay, and `null` removes one.
    let style = changed(json!([{ "id": "ground", "paint": { "background-opacity": null } }])).unwrap();
    assert_eq!(style["layers"][0]["paint"], json!({ "background-color": "#ff0000" }));
    for wrong in [json!([{ "paint": {} }]), json!([{ "id": "no", "paint": {} }]), json!([3]), new(Some("no"))] {
        assert!(changed(wrong.clone()).is_err(), "{wrong}");
    }
    for wrong in [json!("x"), json!(3), json!([]), json!({ "layers": {} })] {
        assert!(style::change(&mut wrong.clone(), Vec::new()).is_err(), "{wrong}");
    }
}

#[test]
fn a_style_cannot_block_the_engine() {
    let style = Style::new(&json!({ "version": 8, "sources": {}, "layers": [
        { "id": "a", "type": "line", "source": "s", "source-layer": "water", "paint": { "line-width": 1e300, "line-dasharray": [1e-9, 1e-9] } },
        { "id": "b", "type": "line", "source": "s", "source-layer": "water", "paint": { "line-width": ["/", 1, 0], "line-dasharray": [0, 0] } },
    ] }))
    .unwrap();
    let tiles = |list: &[(u8, u32, u32)]| Ok(list.iter().map(|_| Some(water())).collect());
    let now = std::time::Instant::now();
    let draw = |end| png(&style, &view([0.0, 0.0], 0.0), &Files { tiles: &tiles, zooms: [0, 0], file: &|_| None, end: Some(end) }, &[], &[], "");
    assert!(draw(now + std::time::Duration::from_secs(20)).is_ok());
    assert_eq!(draw(now).unwrap_err().kind(), io::ErrorKind::TimedOut);
}

#[test]
fn draws_above_the_map() {
    let style = json!({ "version": 8, "sources": {}, "layers": [] });
    let v = View::fit([[4.0, 50.0], [6.0, 51.0]].into_iter(), 100, 100, 1.0, 0.1, 20.0).unwrap();
    let [a, b] = [v.pixel([4.0, 50.0]), v.pixel([6.0, 51.0])];
    assert!((a[0] - 10.0).abs() < 0.01 && (b[0] - 90.0).abs() < 0.01 && a[1] > b[1] && (a[1] + b[1] - 100.0).abs() < 0.01, "{a:?} {b:?}");
    let line = Drawing { points: vec![[4.0, 50.0], [6.0, 51.0]], fill: None, stroke: Some([1.0, 0.0, 0.0, 1.0]), width: 4.0, border: None, border_width: 0.0 };
    let marker = Marker { at: v.center, color: [0.0, 0.0, 1.0, 1.0], scale: 1.0 };
    let image = image(style, v, &[line], &[marker]);
    let near = |p: [f32; 2]| at(&image, p[0] as u32, p[1] as u32);
    assert_eq!(near([a[0] + 2.0, a[1] - 1.0]), [255, 0, 0]);
    // The side of the pin, 24 pixels above its point.
    assert_eq!(at(&image, 43, 26), [0, 0, 255]);
    // One point has the largest zoom.
    assert_eq!(View::fit([[4.0, 50.0]].into_iter(), 100, 100, 1.0, 0.1, 15.0).unwrap().zoom, 15.0);
}

#[test]
fn cuts_at_the_limits() {
    let limits = [0.0, 0.0, 10.0, 10.0];
    assert_eq!(
        clip_line(&[[-5.0, 5.0], [5.0, 5.0], [15.0, 5.0], [15.0, 20.0], [5.0, 5.0]], limits),
        [vec![[0.0, 5.0], [5.0, 5.0], [10.0, 5.0]], vec![[8.333333, 10.0], [5.0, 5.0]]]
    );
    let ring = clip_ring(vec![[-5.0, -5.0], [5.0, -5.0], [5.0, 5.0], [-5.0, 5.0]], limits);
    assert!(ring.iter().all(|p| p.iter().all(|v| (0.0..=5.0).contains(v))) && ring.len() >= 4, "{ring:?}");
}

/// The styles that the Build puts in the Artifact.
#[test]
fn reads_the_styles_of_atlas() {
    for text in [include_str!("../../geo/basemap/light.json"), include_str!("../../geo/basemap/dark.json")] {
        let style = Style::new(&serde_json::from_str(text).unwrap()).unwrap();
        let at = EvaluationContext::new().with_zoom(14.0);
        let get = |name: &str| style.layers.iter().filter_map(|l| l.get(name, &at)).collect::<Vec<_>>();
        assert!(style.layers.len() > 60 && !get("line-dasharray").is_empty() && get("text-font").len() > 5);
        assert!(style.keys.contains("name:fr") && style.sprite.is_some());
    }
}
