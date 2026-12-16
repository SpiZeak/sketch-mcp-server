//! Symbol overrides: the values an instance sets on layers of its master, by layer path.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::sketch::document::{Document, NodeIdx};
use crate::sketch::style::{self, Color};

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

    pub(crate) fn get_color(&self, id: &str, prop: &str) -> Option<Color> {
        match self.get(id, prop)? {
            v @ Value::Object(_) => serde_json::from_value(v.clone()).ok(),
            _ => None,
        }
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
