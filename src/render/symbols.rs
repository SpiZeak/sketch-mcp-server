//! Symbol instances and their overrides.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use serde_json::Value;

use super::geometry::n;
use super::paint::solid_rect;
use super::{Ctx, MAX_SYMBOL_DEPTH, is_frame};
use crate::analysis;
use crate::sketch::document::{Document, NodeIdx};
use crate::sketch::raw::Frame;
use crate::sketch::style::{self, Color, Style};

/// Override values by layer path (layer ids relative to the current master, joined by `/`)
/// and property.
#[derive(Debug, Default, Clone)]
pub(super) struct Overrides {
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

    pub(super) fn from_instance(doc: &Document, idx: NodeIdx) -> Self {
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
    pub(super) fn with_outer(mut self, outer: &Overrides, id: &str) -> Self {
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

    pub(super) fn get(&self, id: &str, prop: &str) -> Option<&Value> {
        self.by_path.get(id)?.get(prop)
    }

    /// A 0/1 or boolean override such as `isVisible`.
    pub(super) fn get_bool(&self, id: &str, prop: &str) -> Option<bool> {
        match self.get(id, prop)? {
            Value::Bool(b) => Some(*b),
            Value::Number(v) => v.as_f64().map(|v| v != 0.0),
            _ => None,
        }
    }

    pub(super) fn get_i64(&self, id: &str, prop: &str) -> Option<i64> {
        self.get(id, prop)?.as_i64()
    }

    pub(super) fn get_color(&self, id: &str, prop: &str) -> Option<Color> {
        match self.get(id, prop)? {
            v @ Value::Object(_) => serde_json::from_value(v.clone()).ok(),
            _ => None,
        }
    }

    /// Overrides of the layer `id` itself, as `(property, value)`.
    pub(super) fn of_layer<'a>(&'a self, id: &str) -> impl Iterator<Item = (&'a str, &'a Value)> + 'a {
        self.by_path
            .get(id)
            .into_iter()
            .flat_map(|props| props.iter().map(|(p, v)| (p.as_str(), v)))
    }

    /// Whether any override targets the layer `id` or a layer inside a symbol nested there.
    pub(super) fn targets(&self, id: &str) -> bool {
        self.heads.contains(id)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.by_path.is_empty()
    }
}

impl Ctx<'_> {
    /// The master an instance shows, after any `symbolID` override.
    pub(super) fn instance_master(&self, idx: NodeIdx, ov: &Overrides) -> Option<NodeIdx> {
        let node = self.doc.node(idx);
        let symbol_id = match node.id_str().and_then(|id| ov.get(id, "symbolID")) {
            Some(Value::String(s)) => s.as_str(),
            _ => node.layer.symbol_id.as_deref().unwrap_or(""),
        };
        if symbol_id.is_empty() {
            return None;
        }
        self.doc.master_for_symbol(symbol_id)
    }

    pub(super) fn emit_instance(&mut self, idx: NodeIdx, f: Frame, ov: &Overrides, out: &mut String) {
        let doc = self.doc;
        let node = doc.node(idx);
        let id = node.id_str().unwrap_or("");
        let symbol_id = match ov.get(id, "symbolID") {
            Some(Value::String(s)) => s.clone(),
            _ => node.layer.symbol_id.clone().unwrap_or_default(),
        };
        // An empty symbolID override hides the nested symbol.
        if symbol_id.is_empty() {
            return;
        }
        let Some(master) = doc.master_for_symbol(&symbol_id) else {
            self.warn(format!(
                "Symbol master {symbol_id} is not in this document; drawn as a placeholder"
            ));
            let _ = write!(
                out,
                r##"<rect width="{}" height="{}" fill="#eeeeee" stroke="#999999" stroke-dasharray="3 3"/>"##,
                n(f.width),
                n(f.height)
            );
            return;
        };
        if self.active_masters.contains(&master) {
            self.warn(format!(
                "Symbol {} contains an instance of itself; the nested copy was skipped",
                doc.node(master).name()
            ));
            return;
        }
        if self.symbol_depth >= MAX_SYMBOL_DEPTH {
            self.warn("Symbol nesting is too deep; inner symbols were skipped");
            return;
        }
        let inner = Overrides::from_instance(doc, idx).with_outer(ov, id);
        let mf = doc.node(master).frame();
        let master_layer = &doc.node(master).layer;
        let mut body = String::new();
        if master_layer.include_background_color_in_instance
            && let Some(bg) = analysis::background_color(doc, master)
        {
            body.push_str(&solid_rect(f, &bg));
        }
        // A scaled instance lays the master out at size/scale, then scales the result up.
        let scale = node.layer.scale.filter(|s| s.is_finite() && *s > 0.0).unwrap_or(1.0);
        self.active_masters.push(master);
        self.symbol_depth += 1;
        let mut kids = String::new();
        self.emit_children(
            master,
            (mf.width, mf.height),
            (f.width / scale, f.height / scale),
            &inner,
            &mut kids,
        );
        self.active_masters.pop();
        self.symbol_depth -= 1;
        if !kids.is_empty() && scale != 1.0 {
            kids = format!(r#"<g transform="scale({})">{kids}</g>"#, n(scale));
        }
        // A frame master's own fills, borders and corners are part of every instance.
        let master_node = doc.node(master);
        let master_style = if is_frame(&master_node.layer, master_node.class()) {
            analysis::node_style(doc, master)
        } else {
            Style::default()
        };
        let clip = analysis::clips_content(&master_node.layer, master_node.class());
        self.emit_frame(&master_style, f, &kids, clip, &mut body);
        // The instance's tint replaces the master's. An enclosing instance's override wins,
        // then the instance's own override (Sketch keys it by the instance's own id), then
        // its tint fill.
        let tint = ov
            .get_color(id, "fillColor")
            .or_else(|| inner.get_color(id, "fillColor"))
            .map(|c| (c, 1.0))
            .or_else(|| own_tint(doc, idx))
            .or_else(|| own_tint(doc, master));
        match tint {
            Some((color, opacity)) if !body.is_empty() => out.push_str(&self.tinted(&body, color, opacity, f)),
            _ => out.push_str(&body),
        }
    }
}

/// The tint a group, symbol master or instance applies to its contents: a fill marked as a
/// tint, or in files older than Sketch 2025 (no `groupBehavior`), any solid fill on a group
/// or master. Any solid fill on an instance is a tint.
pub(super) fn own_tint(doc: &Document, idx: NodeIdx) -> Option<(Color, f64)> {
    let node = doc.node(idx);
    if node.layer.style.is_none() || !matches!(node.class(), "group" | "symbolMaster" | "symbolInstance") {
        return None;
    }
    tint_in(doc, idx, &analysis::node_style(doc, idx))
}

/// [`own_tint`] from an already parsed style of the layer `idx`.
pub(super) fn tint_in(doc: &Document, idx: NodeIdx, style: &Style) -> Option<(Color, f64)> {
    let node = doc.node(idx);
    let class = node.class();
    if !matches!(class, "group" | "symbolMaster" | "symbolInstance") {
        return None;
    }
    let legacy = class == "symbolInstance" || node.layer.group_behavior.is_none();
    style
        .enabled_fills()
        .find(|f| f.fill_type == 0 && (f.is_tint() || (legacy && f.layering_type.is_none())))
        .map(|f| (f.color.unwrap_or_default(), f.opacity()))
}
