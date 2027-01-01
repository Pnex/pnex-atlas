//! D163: draws an image of the map on the CPU from a MapLibre style, Map tiles, Glyphs and a Sprite
//! (`docs/architecture/basemap.md` §6.3). This crate does not know the server: the caller gives the style and the files, thus
//! another style gives another image with no change here.

mod arabic;
mod protobuf;
mod style;
mod symbols;
mod text;
mod tile;

use std::io;
use std::rc::Rc;

use maplibre_expr::{EvaluationContext, Value};
use tiny_skia::{Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, StrokeDash, Transform};

pub use style::{Style, change};
use symbols::Symbols;
use text::Glyphs;
use tile::{Kind, Lines};

/// The pixels of a Map tile at its own zoom, as in MapLibre.
const TILE: f64 = 512.0;
pub const MAX_ZOOM: f64 = 22.0;
/// What the layers of one image draw at most: about 200 MB. The Styles of Atlas draw some 10,000.
const MAX_INKS: usize = 2_000_000;

/// The part of the map in the image. The positions are `[lon, lat]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub center: [f64; 2],
    pub zoom: f64,
    /// In pixels of the map: the image has `ratio` times more pixels.
    pub width: u32,
    pub height: u32,
    pub ratio: f32,
}

/// What the caller has.
pub struct Files<'a> {
    /// Map tiles with no gzip, in the order of the list of `z, x, y`. An absent one gives nothing.
    pub tiles: &'a dyn Fn(&[(u8, u32, u32)]) -> io::Result<Vec<Option<Vec<u8>>>>,
    /// The first and the last zoom of the Map tiles.
    pub zooms: [u8; 2],
    /// `fonts/<font>/<range>.pbf`, `sprites/<name>.json` and `sprites/<name>.png`.
    pub file: &'a dyn Fn(&str) -> Option<&'a [u8]>,
    /// The image is an error after this time: a style of a client can have expressions that take minutes.
    pub end: Option<std::time::Instant>,
}

impl Files<'_> {
    fn check_time(&self) -> io::Result<()> {
        if self.end.is_some_and(|end| std::time::Instant::now() > end) {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the image takes too much time"));
        }
        Ok(())
    }
}

/// A line or an area above the map. The colors are from 0 to 1.
#[derive(Clone, Debug, PartialEq)]
pub struct Drawing {
    pub points: Vec<[f64; 2]>,
    pub fill: Option<[f32; 4]>,
    pub stroke: Option<[f32; 4]>,
    pub width: f32,
    pub border: Option<[f32; 4]>,
    pub border_width: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Marker {
    pub at: [f64; 2],
    pub color: [f32; 4],
    pub scale: f32,
}

/// A color of CSS, for example `red`, `#0e7c9c` or `rgba(0,64,255,0.7)`.
pub fn color(text: &str) -> Option<[f32; 4]> {
    maplibre_expr::Color::parse(text).map(|c| [c.r, c.g, c.b, c.a].map(|v| v as f32))
}

/// The position on a map with a side of 1.
fn mercator([lon, lat]: [f64; 2]) -> [f64; 2] {
    let sin = lat.clamp(-85.051_129, 85.051_129).to_radians().sin();
    [lon / 360.0 + 0.5, 0.5 - ((1.0 + sin) / (1.0 - sin)).ln() / (4.0 * std::f64::consts::PI)]
}

impl View {
    /// The view that shows all the `points`, with this part of the image free on each side.
    pub fn fit(points: impl Iterator<Item = [f64; 2]>, width: u32, height: u32, ratio: f32, padding: f64, max_zoom: f64) -> Option<View> {
        let (mut min, mut max) = ([f64::MAX; 2], [f64::MIN; 2]);
        for p in points.map(mercator) {
            for k in 0..2 {
                min[k] = min[k].min(p[k]);
                max[k] = max[k].max(p[k]);
            }
        }
        if min[0] > max[0] {
            return None;
        }
        let zoom = |k: usize, size: u32| (f64::from(size) * (1.0 - 2.0 * padding).max(0.01) / TILE / (max[k] - min[k])).log2();
        let zoom = zoom(0, width).min(zoom(1, height)).clamp(0.0, max_zoom);
        let [x, y] = [0, 1].map(|k| (min[k] + max[k]) / 2.0);
        let lat = (std::f64::consts::PI * (1.0 - 2.0 * y)).sinh().atan().to_degrees();
        Some(View { center: [(x - 0.5) * 360.0, lat], zoom, width, height, ratio })
    }

    /// The position in pixels of the image.
    fn pixel(&self, at: [f64; 2]) -> [f32; 2] {
        let (world, center, at) = (TILE * self.zoom.exp2(), mercator(self.center), mercator(at));
        let pixel = |k: usize, size: u32| (((at[k] - center[k]) * world + f64::from(size) / 2.0) * f64::from(self.ratio)) as f32;
        [pixel(0, self.width), pixel(1, self.height)]
    }
}

/// The place of a Map tile in the image, in pixels.
#[derive(Clone, Copy)]
struct Place {
    at: [f64; 2],
    size: f64,
}

impl Place {
    fn pixel(&self, p: [f32; 2]) -> [f32; 2] {
        [0, 1].map(|k| (self.at[k] + f64::from(p[k]) * self.size) as f32)
    }

    /// The limits on full pixels: two Map tiles thus have no line between them.
    fn limits(&self, more: f32) -> [f32; 4] {
        let edge = |v: f64| v.round() as f32;
        [edge(self.at[0]) - more, edge(self.at[1]) - more, edge(self.at[0] + self.size) + more, edge(self.at[1] + self.size) + more]
    }
}

#[derive(Clone, PartialEq)]
enum Pen {
    Fill,
    Line { width: f32, dash: Vec<f32>, cap: LineCap, join: LineJoin },
}

/// What one layer draws, in the order of the features.
struct Ink {
    place: Place,
    shape: Rc<Lines>,
    color: [f32; 4],
    pen: Pen,
}

/// Draws the image and gives it as a PNG file. `credit` is the text in its corner.
pub fn png(style: &Style, view: &View, files: &Files, drawings: &[Drawing], markers: &[Marker], credit: &str) -> io::Result<Vec<u8>> {
    let size = |n: u32| (n as f32 * view.ratio).round() as u32;
    let mut image =
        Pixmap::new(size(view.width), size(view.height)).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the size of the image is not correct"))?;
    let mut glyphs = Glyphs::new(files.file);
    let (inks, mut symbols) = read(style, view, files, &mut glyphs)?;
    let sprite = symbols::Sprite::new(style.sprite.as_deref(), view.ratio, files.file);
    symbols.place(&mut glyphs, &sprite, view, files)?;
    for (i, layer) in style.layers.iter().enumerate() {
        if layer.kind == "background" {
            let at = EvaluationContext::new().with_zoom(view.zoom);
            if let Some(c) = layer.color("background-color", "background-opacity", &at).filter(|_| layer.is_visible(view.zoom)) {
                image.fill(solid(c));
            }
        }
        // Features with the same ink make one path: a crossing with an opacity has one color.
        for inks in inks[i].chunk_by(|a, b| a.color == b.color && a.pen == b.pen && a.place.at == b.place.at) {
            files.check_time()?;
            draw(&mut image, inks, view.ratio);
        }
        files.check_time()?;
        symbols.draw(&mut image, i, &mut glyphs, &sprite, view.ratio);
    }
    for d in drawings {
        files.check_time()?;
        let points: Vec<_> = d.points.iter().map(|p| view.pixel(*p)).collect();
        let mut path = PathBuilder::new();
        line(&mut path, &points, false);
        let Some(path) = path.finish() else { continue };
        if let Some(c) = d.fill {
            image.fill_path(&path, &paint(c), FillRule::EvenOdd, Transform::identity(), None);
        }
        for (c, width) in [(d.border, d.width + 2.0 * d.border_width), (d.stroke, d.width)] {
            if let Some(c) = c.filter(|_| width > 0.0) {
                let stroke = Stroke { width: width * view.ratio, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
                image.stroke_path(&path, &paint(c), &stroke, Transform::identity(), None);
            }
        }
    }
    for m in markers {
        files.check_time()?;
        pin(&mut image, view.pixel(m.at), m.color, m.scale * view.ratio);
    }
    symbols::credit(&mut image, credit, &mut glyphs, view.ratio);
    image.encode_png().map_err(io::Error::other)
}

/// Reads the Map tiles of the view: what each layer draws, and the texts.
fn read(style: &Style, view: &View, files: &Files, glyphs: &mut Glyphs) -> io::Result<(Vec<Vec<Ink>>, Symbols)> {
    let z = (view.zoom.floor() as u8).clamp(files.zooms[0], files.zooms[1]);
    let tiles = 2f64.powi(z.into());
    let ratio = f64::from(view.ratio);
    let side = TILE * view.zoom.exp2() / tiles * ratio;
    let center = mercator(view.center);
    let size = [f64::from(view.width) * ratio, f64::from(view.height) * ratio];
    let first = [0, 1].map(|k| center[k] * tiles - size[k] / 2.0 / side);
    let last = [0, 1].map(|k| center[k] * tiles + size[k] / 2.0 / side);
    let mut inks: Vec<Vec<Ink>> = style.layers.iter().map(|_| Vec::new()).collect();
    let mut symbols = Symbols::default();
    let mut left = MAX_INKS;
    let layers: Vec<_> = style.layers.iter().enumerate().filter(|(_, l)| l.is_visible(view.zoom)).collect();
    let rows = first[1].floor().max(0.0) as i64..=(last[1].ceil() as i64 - 1).min(tiles as i64 - 1);
    let places: Vec<(i64, i64)> = rows.flat_map(|y| (first[0].floor() as i64..=last[0].ceil() as i64 - 1).map(move |x| (x, y))).collect();
    // The map continues on the other side of the line of 180°.
    let found = (files.tiles)(&places.iter().map(|(x, y)| (z, x.rem_euclid(tiles as i64) as u32, *y as u32)).collect::<Vec<_>>())?;
    for ((x, y), bytes) in places.into_iter().zip(found) {
        if let Some(bytes) = bytes {
            let place = Place { at: [(x as f64 - first[0]) * side, (y as f64 - first[1]) * side], size: side };
            let mut at = EvaluationContext::new().with_zoom(view.zoom);
            tile::read(
                &bytes,
                |name| layers.iter().any(|(_, l)| l.source_layer == name),
                &style.keys,
                |name, feature, shape| {
                    if left == 0 || files.check_time().is_err() {
                        return;
                    }
                    at.feature = feature;
                    for (i, layer) in layers.iter().filter(|(_, l)| l.source_layer == name) {
                        if !layer.selects(&at) {
                            continue;
                        }
                        left = left.saturating_sub(1);
                        let mut ink = |color, pen| inks[*i].push(Ink { place, shape: shape.lines.clone(), color, pen });
                        match (layer.kind.as_str(), shape.kind) {
                            ("fill", Kind::Polygon) => {
                                if let Some(c) = layer.color("fill-color", "fill-opacity", &at) {
                                    ink(c, Pen::Fill);
                                }
                                if let Some(c) = layer.color("fill-outline-color", "fill-opacity", &at) {
                                    ink(c, Pen::Line { width: 1.0, dash: Vec::new(), cap: LineCap::Butt, join: LineJoin::Miter });
                                }
                            }
                            // The view is from above: a building is its ground.
                            ("fill-extrusion", Kind::Polygon) => {
                                if let Some(c) = layer.color("fill-extrusion-color", "fill-extrusion-opacity", &at) {
                                    ink(c, Pen::Fill);
                                }
                            }
                            ("line", Kind::Line | Kind::Polygon) => {
                                let width = layer.number("line-width", &at, 1.0);
                                let gap = layer.number("line-gap-width", &at, 0.0);
                                // shortcut: a line with a gap is one large line, because the styles draw the road above it; draw two lines if a style does not.
                                let width = if gap > 0.0 { gap + 2.0 * width } else { width };
                                let Some(c) = layer.color("line-color", "line-opacity", &at).filter(|_| width > 0.0) else { continue };
                                let dash = layer.list("line-dasharray", &at).iter().filter_map(Value::as_number).map(|n| n as f32 * width).collect();
                                let cap = match layer.text("line-cap", &at).as_deref() {
                                    Some("round") => LineCap::Round,
                                    Some("square") => LineCap::Square,
                                    _ => LineCap::Butt,
                                };
                                let join = match layer.text("line-join", &at).as_deref() {
                                    Some("round") => LineJoin::Round,
                                    Some("bevel") => LineJoin::Bevel,
                                    _ => LineJoin::Miter,
                                };
                                ink(c, Pen::Line { width, dash, cap, join });
                            }
                            ("symbol", _) => symbols.add(*i, layer, &at, &shape, &place, view, glyphs),
                            _ => {}
                        }
                    }
                },
            );
            files.check_time()?;
            if left == 0 {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "the layers of the style draw too many features: use fewer layers or a smaller image"));
            }
        }
    }
    Ok((inks, symbols))
}

fn solid([r, g, b, a]: [f32; 4]) -> Color {
    Color::from_rgba(r, g, b, a).unwrap_or(Color::BLACK)
}

fn paint(c: [f32; 4]) -> Paint<'static> {
    let mut paint = Paint { anti_alias: true, ..Paint::default() };
    paint.set_color(solid(c));
    paint
}

/// Adds a line. The points that are less than half a pixel from the point before them have no effect on the image.
fn line(path: &mut PathBuilder, points: &[[f32; 2]], close: bool) {
    let Some(([x, y], rest)) = points.split_first() else { return };
    path.move_to(*x, *y);
    let mut old = [*x, *y];
    for (i, p) in rest.iter().enumerate() {
        if i + 1 == rest.len() || (p[0] - old[0]).abs() + (p[1] - old[1]).abs() >= 0.5 {
            path.line_to(p[0], p[1]);
            old = *p;
        }
    }
    if close {
        path.close();
    }
}

fn draw(image: &mut Pixmap, inks: &[Ink], ratio: f32) {
    let Some(first) = inks.first() else { return };
    let mut path = PathBuilder::new();
    let more = if let Pen::Line { width, .. } = &first.pen { width * ratio + 2.0 } else { 0.0 };
    let limits = first.place.limits(more);
    for ink in inks {
        for l in ink.shape.iter() {
            let points: Vec<_> = l.iter().map(|p| ink.place.pixel(*p)).collect();
            if first.pen == Pen::Fill {
                line(&mut path, &clip_ring(points, limits), true);
            } else {
                clip_line(&points, limits).iter().for_each(|l| line(&mut path, l, false));
            }
        }
    }
    let Some(path) = path.finish() else { return };
    match &first.pen {
        Pen::Fill => image.fill_path(&path, &paint(first.color), FillRule::Winding, Transform::identity(), None),
        Pen::Line { width, dash, cap, join } => {
            // Two times an odd list, as in SVG.
            let dash = if dash.len() % 2 == 1 { [&dash[..], &dash[..]].concat() } else { dash.clone() };
            // A pattern smaller than a pixel is a full line, with up to a million dashes.
            let dash = if dash.iter().sum::<f32>() * ratio < 1.0 { Vec::new() } else { dash };
            let dash = StrokeDash::new(dash.iter().map(|d| d * ratio).collect(), 0.0);
            let stroke = Stroke { width: width * ratio, line_cap: *cap, line_join: *join, dash, ..Stroke::default() };
            image.stroke_path(&path, &paint(first.color), &stroke, Transform::identity(), None);
        }
    }
}

/// The part of a ring in the rectangle `[left, top, right, bottom]` (Sutherland–Hodgman).
fn clip_ring(mut ring: Vec<[f32; 2]>, limits: [f32; 4]) -> Vec<[f32; 2]> {
    for (side, limit) in limits.into_iter().enumerate() {
        let k = side % 2;
        let inside = |p: &[f32; 2]| if side < 2 { p[k] >= limit } else { p[k] <= limit };
        if ring.iter().all(inside) {
            continue;
        }
        let mut out = Vec::with_capacity(ring.len() + 4);
        for (i, b) in ring.iter().enumerate() {
            let a = &ring[(i + ring.len() - 1) % ring.len()];
            if inside(a) != inside(b) {
                let t = (limit - a[k]) / (b[k] - a[k]);
                let mut p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                p[k] = limit;
                out.push(p);
            }
            if inside(b) {
                out.push(*b);
            }
        }
        ring = out;
    }
    ring
}

/// The parts of a line in the rectangle (Liang–Barsky for each segment).
fn clip_line(points: &[[f32; 2]], limits: [f32; 4]) -> Vec<Vec<[f32; 2]>> {
    let mut out: Vec<Vec<[f32; 2]>> = Vec::new();
    let mut open = false;
    for s in points.windows(2) {
        let ([a, b], mut from, mut to) = ([s[0], s[1]], 0f32, 1f32);
        for k in 0..2 {
            let d = b[k] - a[k];
            if d == 0.0 {
                if a[k] < limits[k] || a[k] > limits[k + 2] {
                    to = -1.0;
                }
                continue;
            }
            let (t0, t1) = ((limits[k] - a[k]) / d, (limits[k + 2] - a[k]) / d);
            from = from.max(t0.min(t1));
            to = to.min(t0.max(t1));
        }
        if from > to {
            open = false;
            continue;
        }
        let at = |t: f32| {
            if t == 0.0 {
                a
            } else if t == 1.0 {
                b
            } else {
                [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
            }
        };
        if !open || from > 0.0 {
            out.push(vec![at(from)]);
        }
        out.last_mut().expect("a line").push(at(to));
        open = to == 1.0;
    }
    out
}

/// A pin with its point at `at`.
fn pin(image: &mut Pixmap, [x, y]: [f32; 2], c: [f32; 4], scale: f32) {
    let (r, up) = (9.0 * scale, 24.0 * scale);
    let mut path = PathBuilder::new();
    // The circle, then the two sides to the point.
    let k = 0.5523 * r;
    let cy = y - up;
    path.move_to(x, y);
    path.cubic_to(x - 0.35 * r, y - 0.35 * up, x - r, cy + 0.75 * r, x - r, cy);
    path.cubic_to(x - r, cy - k, x - k, cy - r, x, cy - r);
    path.cubic_to(x + k, cy - r, x + r, cy - k, x + r, cy);
    path.cubic_to(x + r, cy + 0.75 * r, x + 0.35 * r, y - 0.35 * up, x, y);
    path.close();
    let white = paint([1.0; 4]);
    if let Some(path) = path.finish() {
        image.fill_path(&path, &paint(c), FillRule::Winding, Transform::identity(), None);
        image.stroke_path(&path, &white, &Stroke { width: 1.5 * scale, line_join: LineJoin::Round, ..Stroke::default() }, Transform::identity(), None);
    }
    if let Some(dot) = PathBuilder::from_circle(x, cy, 0.38 * r) {
        image.fill_path(&dot, &white, FillRule::Winding, Transform::identity(), None);
    }
}

#[cfg(test)]
mod tests;
