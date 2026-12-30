//! A MapLibre style: its layers with their expressions.

use std::collections::{BTreeMap, HashSet};

use maplibre_expr::{Color, EvaluationContext, Expr, Type, Value, migrate};
use serde_json::Value as Json;

pub struct Style {
    pub layers: Vec<Layer>,
    /// The names in the expressions: the other properties of the Map tiles are not necessary.
    pub keys: HashSet<String>,
    /// The name of the Sprite: the last part of its URL.
    pub sprite: Option<String>,
}

pub struct Layer {
    pub kind: String,
    pub source_layer: String,
    zooms: [f64; 2],
    filter: Option<Expr>,
    properties: BTreeMap<String, Expr>,
}

fn strings(v: &Json, out: &mut HashSet<String>) {
    match v {
        Json::String(s) => {
            out.insert(s.clone());
        }
        Json::Array(a) => a.iter().for_each(|v| strings(v, out)),
        Json::Object(o) => o.values().for_each(|v| strings(v, out)),
        _ => {}
    }
}

fn expression(name: &str, value: &Json) -> Result<Expr, String> {
    let wrong = |e: &dyn std::fmt::Display| format!("{name}: {e}");
    // A list that is not an expression is a value, for example the fonts or a dash.
    let list = (value.is_array() && !maplibre_expr::is_expression(value)).then(|| serde_json::json!(["literal", value]));
    let expr = maplibre_expr::parse_property(name, list.as_ref().unwrap_or(value)).map_err(|e| wrong(&e))?;
    let wanted = match maplibre_expr::migrate::property_spec(name).and_then(|s| s["type"].as_str()) {
        Some("color") => Type::Color,
        Some("number") => Type::Number,
        Some("formatted" | "string" | "resolvedImage") => Type::String,
        _ => return Ok(expr),
    };
    // A `format` or an `image` is not a string: it stays as it is.
    match maplibre_expr::typecheck(&expr, Some(&wanted), wanted == Type::String) {
        Ok(expr) => Ok(expr),
        Err(_) if wanted == Type::String => Ok(expr),
        Err(e) => Err(wrong(&e)),
    }
}

impl Style {
    /// Reads the JSON of a style. The layers of a type that the engine does not draw are ignored.
    pub fn new(style: &Json) -> Result<Style, String> {
        let style = migrate(style).map_err(|e| format!("the style is not correct: {e}"))?;
        let mut out = Style { layers: Vec::new(), keys: HashSet::new(), sprite: None };
        out.sprite = style["sprite"].as_str().and_then(|s| s.rsplit('/').next()).map(str::to_owned);
        for layer in style["layers"].as_array().ok_or("the style has no layers")? {
            let kind = layer["type"].as_str().unwrap_or_default();
            if !["background", "fill", "fill-extrusion", "line", "symbol", "circle"].contains(&kind) || layer["layout"]["visibility"] == "none" {
                continue;
            }
            let id = layer["id"].as_str().unwrap_or_default();
            let mut properties = BTreeMap::new();
            for part in ["paint", "layout"] {
                for (name, value) in layer[part].as_object().into_iter().flatten() {
                    strings(value, &mut out.keys);
                    if name != "visibility" {
                        properties.insert(name.clone(), expression(name, value).map_err(|e| format!("layer {id}: {e}"))?);
                    }
                }
            }
            strings(&layer["filter"], &mut out.keys);
            let filter = match &layer["filter"] {
                Json::Null => None,
                f => Some(maplibre_expr::parse_filter(f).map_err(|e| format!("layer {id}: filter: {e}"))?),
            };
            out.layers.push(Layer {
                kind: kind.into(),
                source_layer: layer["source-layer"].as_str().unwrap_or_default().into(),
                zooms: [layer["minzoom"].as_f64().unwrap_or(0.0), layer["maxzoom"].as_f64().unwrap_or(f64::MAX)],
                filter,
                properties,
            });
        }
        Ok(out)
    }
}

impl Layer {
    pub fn is_visible(&self, zoom: f64) -> bool {
        zoom >= self.zooms[0] && zoom < self.zooms[1]
    }

    pub fn selects(&self, at: &EvaluationContext) -> bool {
        self.filter.as_ref().is_none_or(|f| matches!(maplibre_expr::evaluate(f, at), Ok(Value::Bool(true))))
    }

    /// The value of a property for one feature. An error gives nothing, as in MapLibre: the caller uses its default value.
    pub fn get(&self, name: &str, at: &EvaluationContext) -> Option<Value> {
        maplibre_expr::evaluate(self.properties.get(name)?, at).ok().filter(|v| *v != Value::Null)
    }

    pub fn number(&self, name: &str, at: &EvaluationContext, default: f32) -> f32 {
        if let Some(Value::Number(n)) = self.get(name, at) { n as f32 } else { default }
    }

    pub fn text(&self, name: &str, at: &EvaluationContext) -> Option<String> {
        match self.get(name, at)? {
            Value::String(s) => Some(s),
            Value::Image { name, .. } => Some(name),
            Value::Formatted(parts) => Some(parts.into_iter().map(|p| p.text).collect()),
            _ => None,
        }
    }

    pub fn list(&self, name: &str, at: &EvaluationContext) -> Vec<Value> {
        if let Some(Value::Array(list)) = self.get(name, at) { list } else { Vec::new() }
    }

    /// The color with the opacity, from 0 to 1.
    pub fn color(&self, name: &str, opacity: &str, at: &EvaluationContext) -> Option<[f32; 4]> {
        let color = match self.get(name, at) {
            Some(Value::Color(c)) => c,
            Some(Value::String(s)) => Color::parse(&s)?,
            _ => return None,
        };
        let mut c = [color.r, color.g, color.b, color.a].map(|v| v.clamp(0.0, 1.0) as f32);
        c[3] *= self.number(opacity, at, 1.0).clamp(0.0, 1.0);
        (c[3] > 0.0).then_some(c)
    }
}
