//! The Map tiles: Mapbox Vector Tile 2.1.

use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;

use maplibre_expr::{Feature, Value};

use crate::protobuf::{Field, Message, signed, varint};

pub type Lines = Vec<Vec<[f32; 2]>>;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Point,
    Line,
    Polygon,
}

pub struct Shape {
    pub kind: Kind,
    /// From 0 to 1 in the Map tile. The parts of the next Map tiles are outside.
    pub lines: Rc<Lines>,
}

/// Gives the features of the layers that `wanted` selects, with only the properties of `keys`.
pub fn read(tile: &[u8], wanted: impl Fn(&str) -> bool, keys: &HashSet<String>, mut give: impl FnMut(&str, Feature, Shape)) {
    for (_, layer) in Message(tile).filter(|f| f.0 == 3) {
        let layer = layer.bytes();
        let (mut name, mut extent, mut names, mut values) = (String::new(), 4096.0, Vec::new(), Vec::new());
        for (n, f) in Message(layer) {
            match n {
                1 => name = f.text(),
                3 => names.push(Some(f.text()).filter(|n| keys.contains(n))),
                4 => values.push(f.bytes()),
                5 => extent = f.number().max(1) as f32,
                _ => {}
            }
        }
        if !wanted(&name) {
            continue;
        }
        for (_, feature) in Message(layer).filter(|f| f.0 == 2) {
            let (mut properties, mut kind, mut geometry) = (BTreeMap::new(), 0, &[][..]);
            for (n, f) in Message(feature.bytes()) {
                match n {
                    2 => {
                        let mut tags = f.bytes();
                        while let (Some(k), Some(v)) = (varint(&mut tags), varint(&mut tags)) {
                            if let (Some(Some(k)), Some(v)) = (names.get(k as usize), values.get(v as usize)) {
                                properties.insert(k.clone(), value(v));
                            }
                        }
                    }
                    3 => kind = f.number(),
                    4 => geometry = f.bytes(),
                    _ => {}
                }
            }
            let (kind, text) = match kind {
                1 => (Kind::Point, "Point"),
                2 => (Kind::Line, "LineString"),
                3 => (Kind::Polygon, "Polygon"),
                _ => continue,
            };
            let lines = Rc::new(lines(geometry, extent, kind));
            give(&name, Feature { properties, geometry_type: Some(text.into()), ..Feature::default() }, Shape { kind, lines });
        }
    }
}

fn value(v: &[u8]) -> Value {
    match Message(v).next() {
        Some((1, f)) => Value::String(f.text()),
        Some((2, Field::F32(n))) => Value::Number(n.into()),
        Some((3, Field::F64(n))) => Value::Number(n),
        Some((4, f)) => Value::Number(f.number() as i64 as f64),
        Some((5, f)) => Value::Number(f.number() as f64),
        Some((6, f)) => Value::Number(signed(f.number()) as f64),
        Some((7, f)) => Value::Bool(f.number() != 0),
        _ => Value::Null,
    }
}

fn lines(mut commands: &[u8], extent: f32, kind: Kind) -> Lines {
    let (mut lines, mut at): (Lines, [i64; 2]) = (Vec::new(), [0; 2]);
    while let Some(command) = varint(&mut commands) {
        match command & 7 {
            id @ (1 | 2) => {
                for _ in 0..command >> 3 {
                    let (Some(x), Some(y)) = (varint(&mut commands), varint(&mut commands)) else { return lines };
                    at = [at[0].wrapping_add(signed(x)), at[1].wrapping_add(signed(y))];
                    if id == 1 {
                        lines.push(Vec::new());
                    }
                    let Some(line) = lines.last_mut() else { return lines };
                    line.push([at[0] as f32 / extent, at[1] as f32 / extent]);
                }
            }
            7 if kind == Kind::Polygon => {
                if let Some(line) = lines.last_mut() {
                    line.extend(line.first().copied());
                }
            }
            _ => return lines,
        }
    }
    lines
}
