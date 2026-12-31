//! The texts: the Glyphs of the Basemap are images of the distance to the edge of a character (SDF), thus one image is
//! correct for each size and for each direction.

use std::collections::HashMap;

use tiny_skia::Pixmap;
use unicode_bidi::{BidiInfo, Level};

use crate::arabic::{is_arabic, shape};
use crate::protobuf::{Message, signed};

/// The size of the Glyphs in their file. All the measures of a text are in this unit, then multiplied by `size / EM`.
pub const EM: f32 = 24.0;
const LINE: f32 = 1.2 * EM;
/// The pixels around the character in its image.
const BORDER: f32 = 3.0;
/// The position of the top of the characters from the middle of their line (`SHAPING_DEFAULT_OFFSET` of MapLibre).
const TOP: f32 = -17.0;

struct Glyph {
    image: Vec<u8>,
    width: usize,
    height: usize,
    left: f32,
    top: f32,
    advance: f32,
}

/// The Glyphs that one image uses.
pub struct Glyphs<'a> {
    files: &'a dyn Fn(&str) -> Option<&'a [u8]>,
    known: HashMap<(String, u32), HashMap<char, Glyph>>,
}

/// One character of a text, from the anchor.
#[derive(Clone, Copy)]
pub struct Placed {
    char: char,
    /// The left end of its advance and the middle of its line.
    pub at: [f32; 2],
    pub advance: f32,
}

pub struct Text {
    pub font: String,
    pub glyphs: Vec<Placed>,
    pub width: f32,
    pub height: f32,
}

/// The characters that this engine does not write correctly: the Glyphs do not have the joined forms of these scripts.
/// shortcut: a text with one of them is absent; add a shaper and the fonts when a region needs it.
fn is_complex(c: char) -> bool {
    matches!(c as u32, 0x700..=0x74f | 0x780..=0x89f | 0x900..=0xdff | 0xf00..=0x109f | 0x1780..=0x17ff)
}

/// A character that changes only the order or the form of the others.
fn is_control(c: char) -> bool {
    matches!(c as u32, 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x2069 | 0xfeff)
}

/// The characters of a line from left to right on the image. `level` is the direction of the full text.
fn order(line: &mut Vec<(char, f32)>, level: Level) {
    let text: String = line.iter().map(|c| c.0).collect();
    let info = BidiInfo::new(&text, Some(level));
    if !info.has_rtl() {
        return;
    }
    let levels: Vec<Level> = text.char_indices().map(|(i, _)| info.levels[i]).collect();
    let mirror = |c: char| match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '«' => '»',
        '»' => '«',
        c => c,
    };
    *line = BidiInfo::reorder_visual(&levels).into_iter().map(|i| if levels[i].is_rtl() { (mirror(line[i].0), line[i].1) } else { line[i] }).collect();
}

/// A line can end after a CJK character with no space.
fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x2e80..=0x9fff | 0xac00..=0xd7af | 0xf900..=0xfaff | 0xff00..=0xffef)
}

impl<'a> Glyphs<'a> {
    pub fn new(files: &'a dyn Fn(&str) -> Option<&'a [u8]>) -> Self {
        Glyphs { files, known: HashMap::new() }
    }

    /// A font without the character uses the image of the main font: the italic has only Latin, Greek and Cyrillic.
    fn get(&mut self, font: &str, c: char) -> Option<&Glyph> {
        let font = if self.range(font, c).contains_key(&c) { font } else { "Noto Sans Regular" };
        self.range(font, c).get(&c)
    }

    fn range(&mut self, font: &str, c: char) -> &HashMap<char, Glyph> {
        let start = c as u32 / 256 * 256;
        let files = self.files;
        self.known.entry((font.to_owned(), start)).or_insert_with(|| read(files(&format!("fonts/{font}/{start}-{}.pbf", start + 255)).unwrap_or_default()))
    }

    /// The first font of the list that the Basemap has.
    pub fn font(&self, fonts: &[String]) -> Option<String> {
        fonts.iter().flat_map(|f| f.split(',')).map(str::trim).find(|f| (self.files)(&format!("fonts/{f}/0-255.pbf")).is_some()).map(str::to_owned)
    }

    /// Puts the characters in lines of `longest` at most. `justify`: 0 for the left, 0.5 for the center and 1 for the right.
    /// The anchor is the center of the text. A character that the font does not have is absent.
    pub fn text(&mut self, font: &str, text: &str, longest: f32, spacing: f32, justify: f32) -> Option<Text> {
        if text.chars().any(is_complex) {
            return None;
        }
        let level = BidiInfo::new(text, None).paragraphs.first().map_or(Level::ltr(), |p| p.level);
        // A space between two joined letters cuts the word.
        let spacing = if text.chars().any(is_arabic) { 0.0 } else { spacing };
        let text = shape(text);
        // Each word with its width. The space belongs to the word before it.
        let mut words: Vec<(Vec<(char, f32)>, f32, bool)> = vec![Default::default()];
        for c in text.trim().chars().filter(|c| !is_control(*c)) {
            let end = c == '\n';
            let advance = if end {
                0.0
            } else if let Some(g) = self.get(font, c) {
                g.advance + spacing
            } else {
                continue;
            };
            let word = words.last_mut()?;
            word.0.push((c, advance));
            word.1 += advance;
            word.2 = end;
            if end || c.is_whitespace() || is_cjk(c) || c == '-' || c == '/' {
                words.push(Default::default());
            }
        }
        let total: f32 = words.iter().map(|w| w.1).sum();
        // Lines with almost the same width are better than a long line and a short one.
        let target = total / (total / longest).ceil().max(1.0);
        let mut lines: Vec<(Vec<(char, f32)>, f32)> = vec![Default::default()];
        let mut end = false;
        for (chars, width, ends) in words {
            let line = lines.last()?;
            if end || line.1 > 0.0 && line.1 + width / 2.0 > target {
                lines.push(Default::default());
            }
            end = ends;
            let line = lines.last_mut()?;
            line.0.extend(chars);
            line.1 += width;
        }
        for line in &mut lines {
            while let Some((c, advance)) = line.0.last().copied().filter(|l| l.0.is_whitespace()) {
                debug_assert!(c.is_whitespace());
                line.0.pop();
                line.1 -= advance;
            }
        }
        lines.retain(|l| !l.0.is_empty());
        lines.iter_mut().for_each(|l| order(&mut l.0, level));
        let width = lines.iter().map(|l| l.1).fold(0.0, f32::max);
        let height = lines.len() as f32 * LINE;
        let mut glyphs = Vec::new();
        for (i, (chars, w)) in lines.iter().enumerate() {
            let mut x = (width - w) * justify - width / 2.0;
            for (c, advance) in chars {
                glyphs.push(Placed { char: *c, at: [x, (i as f32 + 0.5) * LINE - height / 2.0], advance: *advance });
                x += advance;
            }
        }
        (!glyphs.is_empty()).then(|| Text { font: font.to_owned(), glyphs, width, height })
    }

    /// Draws one character. `at` is the position of its left end and of the middle of its line, in pixels of the image.
    /// `turn` is the cosine and the sine of its direction, and `scale` the pixels of one unit. `edge`: see `edge`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, image: &mut Pixmap, font: &str, glyph: &Placed, at: [f32; 2], turn: [f32; 2], scale: f32, color: [f32; 4], edge: f32) {
        let Some(g) = self.get(font, glyph.char) else { return };
        if g.width == 0 || g.height == 0 {
            return;
        }
        let ([cos, sin], left, top) = (turn, g.left - BORDER, TOP - g.top - BORDER);
        let (w, h) = (g.width as f32, g.height as f32);
        let corners = [[left, top], [left + w, top], [left, top + h], [left + w, top + h]];
        let corners = corners.map(|[x, y]| [at[0] + (x * cos - y * sin) * scale, at[1] + (x * sin + y * cos) * scale]);
        let range = |k: usize, size: u32| {
            let (min, max) = corners.iter().fold((f32::MAX, f32::MIN), |(a, b), c| (a.min(c[k]), b.max(c[k])));
            (min.floor().max(0.0) as u32, max.ceil().clamp(0.0, size as f32) as u32)
        };
        let ((x0, x1), (y0, y1)) = (range(0, image.width()), range(1, image.height()));
        let soft = 0.105 / scale;
        let across = image.width();
        let pixels = image.pixels_mut();
        for y in y0..y1 {
            for x in x0..x1 {
                let (dx, dy) = ((x as f32 + 0.5 - at[0]) / scale, (y as f32 + 0.5 - at[1]) / scale);
                let near = g.sample(dx * cos + dy * sin - left - 0.5, dy * cos - dx * sin - top - 0.5);
                let t = ((near - edge + soft) / (2.0 * soft)).clamp(0.0, 1.0);
                let alpha = t * t * (3.0 - 2.0 * t) * color[3];
                if alpha > 0.0 {
                    blend(&mut pixels[(y * across + x) as usize], color, alpha);
                }
            }
        }
    }
}

/// The value of the image at the edge of the character, or at `halo` pixels outside. `size` is the size of the text.
pub fn edge(halo: f32, size: f32) -> f32 {
    (6.0 - halo / (size / EM)) / 8.0
}

fn blend(pixel: &mut tiny_skia::PremultipliedColorU8, color: [f32; 4], alpha: f32) {
    let mix = |new: f32, old: u8| (new * alpha * 255.0 + f32::from(old) * (1.0 - alpha)).round() as u8;
    let a = mix(1.0, pixel.alpha());
    let [r, g, b] = [mix(color[0], pixel.red()), mix(color[1], pixel.green()), mix(color[2], pixel.blue())].map(|c| c.min(a));
    if let Some(p) = tiny_skia::PremultipliedColorU8::from_rgba(r, g, b, a) {
        *pixel = p;
    }
}

impl Glyph {
    fn sample(&self, x: f32, y: f32) -> f32 {
        let (x0, y0) = (x.floor(), y.floor());
        let at = |x: f32, y: f32| {
            let inside = x >= 0.0 && y >= 0.0 && x < self.width as f32 && y < self.height as f32;
            if inside { f32::from(self.image[y as usize * self.width + x as usize]) / 255.0 } else { 0.0 }
        };
        let (fx, fy) = (x - x0, y - y0);
        let line = |y: f32| at(x0, y) * (1.0 - fx) + at(x0 + 1.0, y) * fx;
        line(y0) * (1.0 - fy) + line(y0 + 1.0) * fy
    }
}

/// The Glyphs of one file.
fn read(file: &[u8]) -> HashMap<char, Glyph> {
    let mut glyphs = HashMap::new();
    for (_, stack) in Message(file).filter(|f| f.0 == 1) {
        for (_, glyph) in Message(stack.bytes()).filter(|f| f.0 == 3) {
            let (mut n, mut image) = ([0i64; 8], Vec::new());
            for (field, f) in Message(glyph.bytes()) {
                match field {
                    2 => image = f.bytes().to_vec(),
                    5 | 6 => n[field as usize] = signed(f.number()),
                    1..=7 => n[field as usize] = f.number() as i64,
                    _ => {}
                }
            }
            let [_, id, _, width, height, left, top, advance] = n;
            let (mut width, mut height) = (width as usize + 2 * BORDER as usize, height as usize + 2 * BORDER as usize);
            // A space has no image.
            if width.checked_mul(height) != Some(image.len()) {
                (width, height) = (0, 0);
            }
            if let Some(c) = char::from_u32(id as u32) {
                glyphs.insert(c, Glyph { image, width, height, left: left as f32, top: top as f32, advance: advance as f32 });
            }
        }
    }
    glyphs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, level: Level) -> String {
        let mut line = shape(text).chars().map(|c| (c, 1.0)).collect();
        order(&mut line, level);
        line.into_iter().map(|c| c.0).collect()
    }

    #[test]
    fn texts_from_right_to_left() {
        // Cairo: alef and lam, qaf and alef, heh and reh, teh marbuta. The last letter is on the left.
        assert_eq!(line("القاهرة", Level::rtl()), "\u{fe93}\u{feae}\u{feeb}\u{fe8e}\u{fed8}\u{fedf}\u{fe8d}");
        // Lam and alef are one image, and a vowel sign does not cut the word.
        assert_eq!(shape("سلام"), "\u{feb3}\u{fefc}\u{fee1}");
        assert_eq!(shape("لا"), "\u{fefb}");
        assert_eq!(shape("بَب"), "\u{fe91}\u{64e}\u{fe90}");
        // A number stays from left to right, and the brackets turn.
        assert_eq!(line("אב 12 (ג)", Level::rtl()), "(ג) 12 בא");
        assert_eq!(line("Rue אב 12", Level::ltr()), "Rue 12 בא");
        assert_eq!(line("Rue (12)", Level::ltr()), "Rue (12)");
    }
}
