//! Symbol overrides: the values an instance sets on layers of its master, by layer path.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::sketch::document::{Document, NodeIdx};
use crate::sketch::style::{self, Color, Style, TextInfo, TextRun};

/// Override values by layer path (layer ids relative to the current master, joined by `/`)
/// and property.
#[derive(Debug, Default, Clone)]
pub(crate) struct Overrides {
    by_path: HashMap<String, HashMap<String, Value>>,
    /// The first layer id of every path: the layers whose subtree an override reaches.
    heads: HashSet<String>,
}

impl Overrides {
    fn insert(&mut self, path: String, prop: String, value: Value) {
        let head = path.split('/').next().unwrap_or(&path);
        if !self.heads.contains(head) {
            self.heads.insert(head.to_string());
        }
        self.by_path.entry(path).or_default().insert(prop, value);
    }

    pub(crate) fn from_instance(doc: &Document, idx: NodeIdx) -> Self {
        let mut ov = Self::default();
        for o in style::parse_overrides(&doc.node(idx).layer.override_values) {
            if let Some((path, prop)) = o.override_name.rsplit_once('_') {
                ov.insert(path.to_string(), prop.to_string(), o.value);
            }
        }
        ov
    }

    /// Overrides from an outer instance that target the layer `id`'s subtree, re-rooted at
    /// that layer, layered on top of `self`.
    pub(crate) fn with_outer(mut self, outer: &Overrides, id: &str) -> Self {
        if !outer.heads.contains(id) {
            return self;
        }
        let prefix = format!("{id}/");
        for (path, props) in &outer.by_path {
            if let Some(rest) = path.strip_prefix(&prefix) {
                for (prop, v) in props {
                    self.insert(rest.to_string(), prop.clone(), v.clone());
                }
            }
        }
        self
    }

    pub(crate) fn get(&self, id: &str, prop: &str) -> Option<&Value> {
        self.by_path.get(id)?.get(prop)
    }

    /// A 0/1 or boolean override such as `isVisible`.
    pub(crate) fn get_bool(&self, id: &str, prop: &str) -> Option<bool> {
        match self.get(id, prop)? {
            Value::Bool(b) => Some(*b),
            Value::Number(v) => v.as_f64().map(|v| v != 0.0),
            _ => None,
        }
    }

    pub(crate) fn get_i64(&self, id: &str, prop: &str) -> Option<i64> {
        self.get(id, prop)?.as_i64()
    }

    /// A sizing override (`horizontalSizing`/`verticalSizing`): Sketch's number or a name.
    pub(crate) fn get_sizing(&self, id: &str, prop: &str) -> Option<i64> {
        match self.get(id, prop)? {
            Value::Number(n) => n.as_i64(),
            Value::String(s) => match s.to_lowercase().as_str() {
                "fixed" => Some(0),
                "fit" => Some(1),
                "fill" => Some(2),
                "relative" => Some(3),
                _ => None,
            },
            _ => None,
        }
    }

    pub(crate) fn get_color(&self, id: &str, prop: &str) -> Option<Color> {
        match self.get(id, prop)? {
            v @ Value::Object(_) => serde_json::from_value(v.clone()).ok(),
            _ => None,
        }
    }

    /// A shared style id override (`layerStyle`, `textStyle`), resolved in the document.
    fn shared_style(&self, doc: &Document, id: &str, prop: &str) -> Option<Style> {
        let style_id = self.get(id, prop)?.as_str()?;
        let shared = doc.tokens.shared_style(style_id)?;
        Some(style::parse_raw(&shared.style))
    }

    /// The layer's style after its `layerStyle`/`textStyle`, `color:fill-N` and `color:border-N`
    /// overrides.
    pub(crate) fn style_for(&self, doc: &Document, idx: NodeIdx) -> Style {
        let node = doc.node(idx);
        let mut style: Style = style::parse_raw(&node.layer.style);
        let Some(id) = node.id_str() else {
            return style;
        };
        if let Some(shared) = self.shared_style(doc, id, "layerStyle") {
            style = shared;
        }
        if let Some(shared) = self.shared_style(doc, id, "textStyle")
            && shared.text_style.is_some()
        {
            style.text_style = shared.text_style;
        }
        self.apply_color_overrides(id, &mut style);
        style
    }

    /// Applies `color:fill-N` and `color:border-N` overrides to a style.
    pub(crate) fn apply_color_overrides(&self, id: &str, style: &mut Style) {
        for (prop, value) in self.of_layer(id) {
            let Some((kind, index)) = prop.strip_prefix("color:").and_then(|p| p.split_once('-')) else {
                continue;
            };
            let (Ok(i), Ok(color)) = (index.parse::<usize>(), serde_json::from_value::<Color>(value.clone())) else {
                continue;
            };
            match kind {
                "fill" => {
                    if let Some(f) = style.fills.get_mut(i) {
                        f.color = Some(color);
                    }
                }
                "border" => {
                    if let Some(b) = style.borders.get_mut(i) {
                        b.color = Some(color);
                    }
                }
                _ => {}
            }
        }
    }

    /// Text horizontal alignment from `textHAlign` (a name or Sketch's number).
    pub(crate) fn text_align(&self, id: &str) -> Option<i64> {
        match self.get(id, "textHAlign")? {
            Value::String(s) => match s.as_str() {
                "left" => Some(0),
                "right" => Some(1),
                "center" => Some(2),
                "justified" => Some(3),
                _ => None,
            },
            Value::Number(n) => n.as_i64().filter(|v| (0..=3).contains(v)),
            _ => None,
        }
    }

    /// The layer's text after its `textStyle`, `stringValue`, `textColor`, `textHAlign`,
    /// `textSize` and `textDecoration` overrides.
    pub(crate) fn text_info(&self, doc: &Document, idx: NodeIdx, style: &Style) -> TextInfo {
        let node = doc.node(idx);
        let mut info = TextInfo::parse(&node.layer.attributed_string, style);
        let Some(id) = node.id_str() else {
            return info;
        };
        if let Some(shared) = self.shared_style(doc, id, "textStyle") {
            let fallback = TextInfo::parse(&None, &shared);
            for run in &mut info.runs {
                if let Some(f) = fallback.runs.first() {
                    run.font_name = f.font_name.clone();
                    run.font_size = f.font_size;
                    run.weight = f.weight;
                    run.kerning = f.kerning;
                    run.color = f.color;
                }
            }
            info.alignment = fallback.alignment;
            info.line_height = fallback.line_height;
            info.text_transform = fallback.text_transform;
            info.underline = fallback.underline;
            info.strikethrough = fallback.strikethrough;
            if let Some(Value::String(s)) = self.get(id, "stringValue") {
                info.content = s.clone();
                info.runs = vec![TextRun {
                    start: 0,
                    end: s.len(),
                    ..fallback.runs.first().cloned().unwrap_or_else(|| TextRun {
                        start: 0,
                        end: s.len(),
                        font_name: style::DEFAULT_FONT.into(),
                        font_size: style::DEFAULT_FONT_SIZE,
                        weight: None,
                        color: Color::default(),
                        kerning: None,
                    })
                }];
            }
        }
        if let Some(Value::String(s)) = self.get(id, "stringValue") {
            let mut run = info.primary().cloned().unwrap_or_else(|| TextRun {
                start: 0,
                end: 0,
                font_name: style::DEFAULT_FONT.into(),
                font_size: style::DEFAULT_FONT_SIZE,
                weight: None,
                color: Color::default(),
                kerning: None,
            });
            run.start = 0;
            run.end = s.len();
            info.content = s.clone();
            info.runs = vec![run];
        }
        if info.runs.is_empty() && !info.content.is_empty() {
            info.runs.push(TextRun {
                start: 0,
                end: info.content.len(),
                font_name: style::DEFAULT_FONT.into(),
                font_size: style::DEFAULT_FONT_SIZE,
                weight: None,
                color: Color::default(),
                kerning: None,
            });
        }
        if let Some(color) = self.get_color(id, "textColor") {
            for run in &mut info.runs {
                run.color = color;
            }
        }
        if let Some(align) = self.text_align(id) {
            info.alignment = align;
        }
        if let Some(size) = self.get(id, "textSize").and_then(|v| match v {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        }) && size.is_finite()
            && size > 0.0
        {
            for run in &mut info.runs {
                run.font_size = size;
            }
        }
        if let Some(Value::String(deco)) = self.get(id, "textDecoration") {
            info.underline = deco == "underline";
            info.strikethrough = deco == "strikethrough";
        }
        info
    }

    /// Overrides of the layer `id` itself, as `(property, value)`.
    pub(crate) fn of_layer<'a>(&'a self, id: &str) -> impl Iterator<Item = (&'a str, &'a Value)> + 'a {
        self.by_path
            .get(id)
            .into_iter()
            .flat_map(|props| props.iter().map(|(p, v)| (p.as_str(), v)))
    }

    /// Whether any override targets the layer `id` or a layer inside a symbol nested there.
    pub(crate) fn targets(&self, id: &str) -> bool {
        self.heads.contains(id)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.by_path.is_empty()
    }
}
