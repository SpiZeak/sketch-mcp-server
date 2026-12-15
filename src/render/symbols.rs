//! Symbol instances and their overrides.

use std::collections::HashMap;
use std::fmt::Write;

use serde_json::Value;

use super::geometry::{self, n};
use super::paint::solid_rect;
use super::{Ctx, MAX_SYMBOL_DEPTH};
use crate::analysis;
use crate::sketch::document::{Document, NodeIdx};
use crate::sketch::raw::Frame;
use crate::sketch::style;

/// Override values keyed by (layer path relative to the current master, property).
#[derive(Debug, Default, Clone)]
pub(super) struct Overrides(HashMap<(String, String), Value>);

impl Overrides {
    pub(super) fn from_instance(doc: &Document, idx: NodeIdx) -> Self {
        let mut map = HashMap::new();
        for o in style::parse_overrides(&doc.node(idx).layer.override_values) {
            if let Some((path, prop)) = o.override_name.rsplit_once('_') {
                map.insert((path.to_string(), prop.to_string()), o.value);
            }
        }
        Self(map)
    }

    /// Overrides from an outer instance that target the layer `id`'s subtree, re-rooted at
    /// that layer, layered on top of `self`.
    pub(super) fn with_outer(mut self, outer: &Overrides, id: &str) -> Self {
        let prefix = format!("{id}/");
        for ((path, prop), v) in &outer.0 {
            if let Some(rest) = path.strip_prefix(&prefix) {
                self.0.insert((rest.to_string(), prop.clone()), v.clone());
            }
        }
        self
    }

    pub(super) fn get(&self, id: &str, prop: &str) -> Option<&Value> {
        self.0.get(&(id.to_string(), prop.to_string()))
    }
}

impl Ctx<'_> {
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
        if master_layer.include_background_color_in_instance
            && let Some(bg) = analysis::background_color(doc, master)
        {
            out.push_str(&solid_rect(f, &bg));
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
        if !kids.is_empty() {
            if scale != 1.0 {
                kids = format!(r#"<g transform="scale({})">{kids}</g>"#, n(scale));
            }
            let clip = self.clip_path(&geometry::rect_path(f, [0.0; 4]), "nonzero", "");
            let _ = write!(out, r#"<g clip-path="url(#{clip})">{kids}</g>"#);
        }
    }
}
