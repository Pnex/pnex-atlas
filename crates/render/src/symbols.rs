//! The names and the icons. Two of them never cover each other: the layers at the top take their place first.

use std::collections::HashMap;
use std::io;

use maplibre_expr::{EvaluationContext, Value};
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Rect, Transform};

use crate::style::Layer;
use crate::text::{EM, Glyphs, Placed, Text, edge};
use crate::tile::{Kind, Shape};
use crate::{Files, Place, View, paint};

/// From the anchor to the center of the text, in parts of its size.
const ANCHORS: [(&str, [f32; 2]); 9] = [
    ("center", [0.0, 0.0]),
    ("left", [0.5, 0.0]),
    ("right", [-0.5, 0.0]),
    ("top", [0.0, 0.5]),
    ("bottom", [0.0, -0.5]),
    ("top-left", [0.5, 0.5]),
    ("top-right", [-0.5, 0.5]),
    ("bottom-left", [0.5, -0.5]),
    ("bottom-right", [-0.5, -0.5]),
];
/// The largest turn between two characters, in radians: 45° in MapLibre.
const TURN: f32 = 0.785;

struct Symbol {
    layer: usize,
    sort: f32,
    /// One point, or a line that the text follows. In pixels of the image.
    line: Vec<[f32; 2]>,
    text: String,
    font: Option<String>,
    size: f32,
    longest: f32,
    spacing: f32,
    /// The distance between two texts on one line.
    repeat: f32,
    anchors: Vec<[f32; 2]>,
    justify: Option<f32>,
    offset: [f32; 2],
    radial: f32,
    padding: f32,
    color: Option<[f32; 4]>,
    halo: Option<([f32; 4], f32)>,
    icon: Option<(String, f32)>,
}

struct Label {
    layer: usize,
    font: String,
    /// Each character with its position in pixels and its direction.
    glyphs: Vec<(Placed, [f32; 2], [f32; 2])>,
    size: f32,
    color: Option<[f32; 4]>,
    halo: Option<([f32; 4], f32)>,
}

#[derive(Default)]
pub struct Symbols {
    all: Vec<Symbol>,
    labels: Vec<Label>,
    icons: Vec<(usize, String, [f32; 2], f32)>,
}

/// The icons of the style.
pub struct Sprite {
    image: Option<Pixmap>,
    index: serde_json::Value,
}

impl Sprite {
    pub fn new<'a>(name: Option<&str>, ratio: f32, file: &dyn Fn(&str) -> Option<&'a [u8]>) -> Sprite {
        let read = |end: &str| {
            let name = name?;
            let index = serde_json::from_slice(file(&format!("sprites/{name}{end}.json"))?).ok()?;
            Some(Sprite { image: Some(Pixmap::decode_png(file(&format!("sprites/{name}{end}.png"))?).ok()?), index })
        };
        let large = if ratio > 1.0 { read("@2x") } else { None };
        large.or_else(|| read("")).unwrap_or(Sprite { image: None, index: serde_json::Value::Null })
    }

    /// The part of the image, and its pixels for one pixel of the map.
    fn find(&self, name: &str) -> Option<([u32; 4], f32)> {
        let icon = self.index.get(name)?;
        let n = |k: &str| icon[k].as_u64().and_then(|n| u32::try_from(n).ok());
        Some(([n("x")?, n("y")?, n("width")?, n("height")?], icon["pixelRatio"].as_f64().unwrap_or(1.0) as f32))
    }
}

fn pair(list: &[Value]) -> [f32; 2] {
    [0, 1].map(|k| list.get(k).and_then(Value::as_number).unwrap_or(0.0) as f32)
}

impl Symbols {
    #[allow(clippy::too_many_arguments)]
    pub fn add(&mut self, layer: usize, style: &Layer, at: &EvaluationContext, shape: &Shape, place: &Place, view: &View, glyphs: &Glyphs) {
        let text = style.text("text-field", at).unwrap_or_default();
        let text = match style.text("text-transform", at).as_deref() {
            Some("uppercase") => text.to_uppercase(),
            Some("lowercase") => text.to_lowercase(),
            _ => text,
        };
        let icon = style.text("icon-image", at).filter(|i| !i.is_empty()).map(|i| (i, style.number("icon-size", at, 1.0))).filter(|i| i.1 > 0.0);
        if text.trim().is_empty() && icon.is_none() {
            return;
        }
        let follows = style.text("symbol-placement", at).is_some_and(|p| p != "point");
        // A part of a next Map tile is also in this one: only one of the two gives the name.
        let is_here = |p: &[f32; 2]| p.iter().all(|v| (0.0..1.0).contains(v));
        let lines: Vec<Vec<[f32; 2]>> = match (follows, shape.kind) {
            (true, Kind::Point) => return,
            (true, _) => shape.lines.iter().filter(|l| l.len() > 1).cloned().collect(),
            (false, Kind::Point) => shape.lines.iter().filter(|l| l.first().is_some_and(is_here)).cloned().collect(),
            (false, _) => {
                let Some(l) = shape.lines.first().filter(|l| !l.is_empty()) else { return };
                let middle = [0, 1].map(|k| l.iter().map(|p| p[k]).sum::<f32>() / l.len() as f32);
                if is_here(&middle) { vec![vec![middle]] } else { return }
            }
        };
        let strings = |v: Value| if let Value::String(s) = v { Some(s) } else { None };
        let fonts: Vec<String> = style.list("text-font", at).into_iter().filter_map(strings).collect();
        let anchor = |name: &str| ANCHORS.iter().find(|a| a.0 == name).map(|a| a.1);
        let mut anchors: Vec<[f32; 2]> = style.list("text-variable-anchor", at).into_iter().filter_map(strings).filter_map(|a| anchor(&a)).collect();
        if anchors.is_empty() {
            anchors.push(style.text("text-anchor", at).and_then(|a| anchor(&a)).unwrap_or_default());
        }
        let justify = match style.text("text-justify", at).as_deref() {
            Some("auto") => None,
            Some("left") => Some(0.0),
            Some("right") => Some(1.0),
            _ => Some(0.5),
        };
        let width = style.number("text-halo-width", at, 0.0);
        for l in lines {
            self.all.push(Symbol {
                layer,
                sort: style.number("symbol-sort-key", at, 0.0),
                line: l.iter().map(|p| place.pixel(*p)).collect(),
                text: text.clone(),
                font: glyphs.font(&fonts),
                size: style.number("text-size", at, 16.0).clamp(0.1, 256.0),
                longest: if follows { f32::MAX } else { style.number("text-max-width", at, 10.0) * EM },
                spacing: style.number("text-letter-spacing", at, 0.0) * EM,
                repeat: style.number("symbol-spacing", at, 250.0).max(20.0) * view.ratio,
                anchors: anchors.clone(),
                justify,
                offset: pair(&style.list("text-offset", at)).map(|v| v * EM),
                radial: style.number("text-radial-offset", at, 0.0) * EM,
                padding: style.number("text-padding", at, 2.0) * view.ratio,
                color: style.color("text-color", "text-opacity", at).or_else(|| style.get("text-color", at).is_none().then_some([0.0, 0.0, 0.0, 1.0])),
                halo: style.color("text-halo-color", "text-opacity", at).filter(|_| width > 0.0).map(|c| (c, width)),
                icon: icon.clone(),
            });
        }
    }

    /// Selects the names that have a free place, and their position.
    pub fn place(&mut self, glyphs: &mut Glyphs, sprite: &Sprite, view: &View, files: &Files) -> io::Result<()> {
        let mut all = join(std::mem::take(&mut self.all));
        all.sort_by(|a, b| b.layer.cmp(&a.layer).then(a.sort.total_cmp(&b.sort)));
        let limits = [view.width as f32 * view.ratio, view.height as f32 * view.ratio];
        let mut taken: Vec<[f32; 4]> = Vec::new();
        let mut names: HashMap<(usize, String), Vec<[f32; 2]>> = HashMap::new();
        for s in all {
            files.check_time()?;
            let scale = s.size / EM * view.ratio;
            if s.line.len() > 1 {
                let Some(text) = s.font.as_ref().and_then(|f| glyphs.text(f, &s.text, s.longest, s.spacing, 0.5)) else { continue };
                let places = names.entry((s.layer, s.text.clone())).or_default();
                for (middle, glyphs) in along(&s.line, &text, scale, s.repeat) {
                    let half = s.size * view.ratio * 0.5 + s.padding;
                    let boxes: Vec<_> = glyphs
                        .iter()
                        .map(|(g, at, turn)| {
                            let center = [0, 1].map(|k| at[k] + turn[k] * g.advance * scale / 2.0);
                            [center[0] - half, center[1] - half, center[0] + half, center[1] + half]
                        })
                        .collect();
                    let far = |p: &[f32; 2]| (p[0] - middle[0]).hypot(p[1] - middle[1]) > s.repeat * 0.8;
                    if is_in(&boxes, limits) && places.iter().all(far) && is_free(&boxes, &taken) {
                        taken.extend(boxes);
                        places.push(middle);
                        self.labels.push(Label { layer: s.layer, font: text.font.clone(), glyphs, size: s.size, color: s.color, halo: s.halo });
                    }
                }
                continue;
            }
            let Some(at) = s.line.first().copied() else { continue };
            let icon = s.icon.as_ref().and_then(|(name, size)| {
                let ([_, _, w, h], pixels) = sprite.find(name)?;
                let half = [w, h].map(|v| v as f32 / pixels * size * view.ratio / 2.0);
                Some([at[0] - half[0], at[1] - half[1], at[0] + half[0], at[1] + half[1]])
            });
            if icon.is_some_and(|b| !is_in(&[b], limits) || !is_free(&[b], &taken)) {
                continue;
            }
            // With several anchors, the first free place is the correct one.
            let mut found = None;
            for anchor in &s.anchors {
                let justify = s.justify.unwrap_or(0.5 - anchor[0]);
                let Some(text) = s.font.as_ref().and_then(|f| glyphs.text(f, &s.text, s.longest, s.spacing, justify)) else { break };
                let several = s.anchors.len() > 1;
                let center = [0, 1].map(|k| {
                    let side = if anchor[k] == 0.0 { 0.0 } else { anchor[k].signum() };
                    let offset = if several { s.offset[k].abs() * side } else { s.offset[k] };
                    at[k] + (anchor[k] * [text.width, text.height][k] + offset + s.radial * side) * scale
                });
                let half = [text.width, text.height].map(|v| v * scale / 2.0 + s.padding);
                let area = [center[0] - half[0], center[1] - half[1], center[0] + half[0], center[1] + half[1]];
                if is_in(&[area], limits) && is_free(&[area], &taken) {
                    found = Some((text, center, area));
                    break;
                }
            }
            if found.is_none() && !s.text.trim().is_empty() {
                continue;
            }
            taken.extend(icon);
            if let (Some((name, size)), Some(_)) = (s.icon, icon) {
                self.icons.push((s.layer, name, at, size));
            }
            if let Some((text, center, area)) = found {
                taken.push(area);
                let glyphs = text.glyphs.iter().map(|g| (*g, [0, 1].map(|k| center[k] + g.at[k] * scale), [1.0, 0.0])).collect();
                self.labels.push(Label { layer: s.layer, font: text.font, glyphs, size: s.size, color: s.color, halo: s.halo });
            }
        }
        Ok(())
    }

    pub fn draw(&self, image: &mut Pixmap, layer: usize, glyphs: &mut Glyphs, sprite: &Sprite, ratio: f32) {
        for (_, name, at, size) in self.icons.iter().filter(|i| i.0 == layer) {
            let (Some(sheet), Some(([x, y, w, h], pixels))) = (&sprite.image, sprite.find(name)) else { continue };
            let Some(icon) = tiny_skia::IntRect::from_xywh(x as i32, y as i32, w, h).and_then(|r| sheet.clone_rect(r)) else { continue };
            let scale = size * ratio / pixels;
            let corner = [at[0] - w as f32 * scale / 2.0, at[1] - h as f32 * scale / 2.0];
            // An icon with no change of its size stays on the full pixels.
            let corner = if scale == 1.0 { corner.map(f32::round) } else { corner };
            let transform = Transform::from_row(scale, 0.0, 0.0, scale, corner[0], corner[1]);
            image.draw_pixmap(0, 0, icon.as_ref(), &PixmapPaint { quality: FilterQuality::Bilinear, ..PixmapPaint::default() }, transform, None);
        }
        for label in self.labels.iter().filter(|l| l.layer == layer) {
            write(image, label, glyphs, ratio);
        }
    }
}

fn write(image: &mut Pixmap, label: &Label, glyphs: &mut Glyphs, ratio: f32) {
    let scale = label.size / EM * ratio;
    let halo = label.halo.map(|(c, width)| (c, edge(width, label.size)));
    for (color, edge) in [halo, label.color.map(|c| (c, edge(0.0, label.size)))].into_iter().flatten() {
        for (glyph, at, turn) in &label.glyphs {
            glyphs.draw(image, &label.font, glyph, *at, *turn, scale, color, edge);
        }
    }
}

/// The credit in the corner at the bottom right.
pub fn credit(image: &mut Pixmap, text: &str, glyphs: &mut Glyphs, ratio: f32) {
    const SIZE: f32 = 10.0;
    let Some(text) = glyphs.font(&["Noto Sans Regular".into()]).and_then(|f| glyphs.text(&f, text, f32::MAX, 0.0, 0.5)) else { return };
    let scale = SIZE / EM * ratio;
    let [w, h] = [text.width * scale + 8.0 * ratio, 14.0 * ratio];
    let [right, bottom] = [image.width() as f32, image.height() as f32];
    if let Some(area) = Rect::from_ltrb((right - w).max(0.0), (bottom - h).max(0.0), right, bottom) {
        image.fill_rect(area, &paint([1.0, 1.0, 1.0, 0.75]), Transform::identity(), None);
    }
    let center = [right - w / 2.0, bottom - h / 2.0];
    let placed = text.glyphs.iter().map(|g| (*g, [0, 1].map(|k| center[k] + g.at[k] * scale), [1.0, 0.0])).collect();
    write(image, &Label { layer: 0, font: text.font, glyphs: placed, size: SIZE, color: Some([0.2, 0.2, 0.2, 1.0]), halo: None }, glyphs, ratio);
}

fn is_in(boxes: &[[f32; 4]], limits: [f32; 2]) -> bool {
    boxes.iter().any(|b| b[2] > 0.0 && b[3] > 0.0 && b[0] < limits[0] && b[1] < limits[1])
}

/// shortcut: compares all the boxes, some hundreds for one image; use a grid if a large image is slow here.
fn is_free(boxes: &[[f32; 4]], taken: &[[f32; 4]]) -> bool {
    !boxes.iter().any(|a| taken.iter().any(|b| a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]))
}

/// The Map tiles cut a road at each crossing: this joins the parts with the same name, thus the name has more space.
fn join(all: Vec<Symbol>) -> Vec<Symbol> {
    let mut out: Vec<Option<Symbol>> = Vec::with_capacity(all.len());
    let mut ends: HashMap<(usize, String, [i32; 2]), usize> = HashMap::new();
    let key = |s: &Symbol, p: [f32; 2]| (s.layer, s.text.clone(), p.map(|v| v.round() as i32));
    for mut s in all {
        if s.line.len() > 1 {
            for _ in 0..2 {
                let at = s.line[0];
                // Only an end that is still an end, and not a line that another one took.
                let near = |p: [f32; 2]| (p[0] - at[0]).abs() <= 1.0 && (p[1] - at[1]).abs() <= 1.0;
                if let Some(mut other) = ends.remove(&key(&s, at)).and_then(|i| out[i].take_if(|o| near(o.line[0]) || near(o.line[o.line.len() - 1]))) {
                    if near(other.line[0]) {
                        other.line.reverse();
                    }
                    other.line.extend(s.line.drain(1..));
                    s.line = other.line;
                }
                s.line.reverse();
            }
            for p in [s.line[0], s.line[s.line.len() - 1]] {
                ends.insert(key(&s, p), out.len());
            }
        }
        out.push(Some(s));
    }
    out.into_iter().flatten().collect()
}

type Glyph = (Placed, [f32; 2], [f32; 2]);

/// The places of the text on a line: the middle, then each character.
fn along(line: &[[f32; 2]], text: &Text, scale: f32, repeat: f32) -> Vec<([f32; 2], Vec<Glyph>)> {
    let mut starts = vec![0.0];
    for s in line.windows(2) {
        starts.push(starts[starts.len() - 1] + (s[1][0] - s[0][0]).hypot(s[1][1] - s[0][1]));
    }
    let (length, width) = (starts[starts.len() - 1], text.width * scale);
    if length < width || width <= 0.0 {
        return Vec::new();
    }
    let position = |d: f32| {
        let i = starts.partition_point(|s| *s <= d).clamp(1, line.len() - 1);
        let (a, b, size) = (line[i - 1], line[i], (starts[i] - starts[i - 1]).max(1e-6));
        let turn = [(b[0] - a[0]) / size, (b[1] - a[1]) / size];
        ([a[0] + turn[0] * (d - starts[i - 1]), a[1] + turn[1] * (d - starts[i - 1])], turn)
    };
    let number = (length / repeat).floor().max(1.0);
    let mut out = Vec::new();
    for i in 0..number as usize {
        let start = (length * (i as f32 + 0.5) / number - width / 2.0).clamp(0.0, length - width);
        // The text goes from left to right.
        let back = position(start).0[0] > position(start + width).0[0];
        let mut last: Option<[f32; 2]> = None;
        let glyphs: Option<Vec<Glyph>> = text
            .glyphs
            .iter()
            .map(|g| {
                let middle = (g.at[0] + g.advance / 2.0) * scale + width / 2.0;
                let (at, turn) = position(if back { start + width - middle } else { start + middle });
                let turn = if back { [-turn[0], -turn[1]] } else { turn };
                let bend = last.map_or(0.0, |l| (l[0] * turn[1] - l[1] * turn[0]).atan2(l[0] * turn[0] + l[1] * turn[1]).abs());
                last = Some(turn);
                let half = g.advance * scale / 2.0;
                (bend < TURN).then_some((*g, [at[0] - turn[0] * half, at[1] - turn[1] * half], turn))
            })
            .collect();
        if let Some(glyphs) = glyphs {
            out.push((position(start + width / 2.0).0, glyphs));
        }
    }
    out
}
