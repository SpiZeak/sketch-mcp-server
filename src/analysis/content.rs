//! The layer tree as it is shown: symbol instances expanded into their master's layers,
//! with the instance's overrides of text, visibility and nested symbols applied, and
//! children in Sketch's layer-list order (the topmost layer first, which is also the order
//! of a stack's items).

use std::rc::Rc;

use serde::Deserialize;
use serde_json::{Value, json};

use super::{brief, id_value};
use crate::sketch::document::{Document, NodeIdx};
use crate::sketch::overrides::Overrides;
use crate::sketch::style;

/// Instances nested deeper than this are not expanded, which also ends symbol cycles.
pub(crate) const MAX_SYMBOL_DEPTH: usize = 16;

/// Only the text of an `attributedString`, without parsing its attributes.
#[derive(Default, Deserialize)]
struct TextString {
    #[serde(default)]
    string: String,
}

/// A layer in the shown tree: a document layer, or a master layer inside an instance, with
/// the overrides that apply to it.
#[derive(Clone)]
pub(crate) struct ShownNode {
    pub idx: NodeIdx,
    /// Overrides keyed relative to the master this layer belongs to (empty outside instances).
    pub ov: Rc<Overrides>,
    /// How many instances enclose this layer.
    pub symbol_depth: usize,
}

impl ShownNode {
    pub fn root(idx: NodeIdx) -> Self {
        Self {
            idx,
            ov: Rc::new(Overrides::default()),
            symbol_depth: 0,
        }
    }

    fn id<'a>(&self, doc: &'a Document) -> &'a str {
        doc.node(self.idx).id_str().unwrap_or("")
    }

    /// Whether an override of this layer's `prop` is in effect.
    pub fn overridden(&self, doc: &Document, prop: &str) -> bool {
        self.ov.get(self.id(doc), prop).is_some()
    }

    /// The layer's own overridden properties, sorted, e.g. `["isVisible", "stringValue"]`.
    pub fn overrides(&self, doc: &Document) -> Vec<String> {
        let mut props: Vec<String> = self.ov.of_layer(self.id(doc)).map(|(p, _)| p.to_string()).collect();
        props.sort();
        props
    }

    pub fn is_visible(&self, doc: &Document) -> bool {
        self.ov
            .get_bool(self.id(doc), "isVisible")
            .unwrap_or(doc.node(self.idx).layer.is_visible)
    }

    /// A text layer's text, after a `stringValue` override.
    pub fn text(&self, doc: &Document) -> Option<String> {
        let node = doc.node(self.idx);
        if node.class() != "text" {
            return None;
        }
        if let Some(Value::String(s)) = self.ov.get(self.id(doc), "stringValue") {
            return Some(s.clone());
        }
        Some(style::parse_raw::<TextString>(&node.layer.attributed_string).string)
    }

    /// The master an instance shows, after a `symbolID` override (a swapped symbol).
    pub fn master(&self, doc: &Document) -> Option<NodeIdx> {
        let node = doc.node(self.idx);
        if node.class() != "symbolInstance" {
            return None;
        }
        let symbol_id = match self.ov.get(self.id(doc), "symbolID") {
            Some(Value::String(s)) => s.as_str(),
            _ => node.layer.symbol_id.as_deref().unwrap_or(""),
        };
        doc.master_for_symbol(symbol_id)
    }

    /// Children in layer-list order. With `expand`, an instance's children are its master's
    /// layers, with the instance's overrides (and those of enclosing instances) applied.
    pub fn children(&self, doc: &Document, expand: bool) -> Vec<ShownNode> {
        let node = doc.node(self.idx);
        if node.class() == "symbolInstance" {
            if !expand || self.symbol_depth >= MAX_SYMBOL_DEPTH {
                return Vec::new();
            }
            let Some(master) = self.master(doc) else {
                return Vec::new();
            };
            let inner = Rc::new(Overrides::from_instance(doc, self.idx).with_outer(&self.ov, self.id(doc)));
            return doc
                .node(master)
                .children
                .iter()
                .rev()
                .map(|&c| ShownNode {
                    idx: c,
                    ov: inner.clone(),
                    symbol_depth: self.symbol_depth + 1,
                })
                .collect();
        }
        node.children
            .iter()
            .rev()
            .map(|&c| ShownNode {
                idx: c,
                ov: self.ov.clone(),
                symbol_depth: self.symbol_depth,
            })
            .collect()
    }
}

/// What a shown layer's JSON carries beyond `id`, `name`, `type` and `kind`.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct NodeFields {
    /// Position, size and visibility.
    pub details: bool,
    /// The text of text layers.
    pub text: bool,
    /// For instances: the master shown; for layers inside instances: their overrides.
    pub instances: bool,
}

pub(crate) fn node_json(doc: &Document, n: &ShownNode, fields: NodeFields) -> Value {
    let node = doc.node(n.idx);
    let mut v = brief(doc, n.idx);
    let visible = n.is_visible(doc);
    if fields.details {
        let f = node.frame();
        v["position"] = json!({"x": f.x, "y": f.y});
        v["size"] = json!({"width": f.width, "height": f.height});
        v["isVisible"] = json!(visible);
    } else if !visible {
        v["isVisible"] = json!(false);
    }
    if fields.text
        && let Some(text) = n.text(doc)
    {
        v["text"] = json!(text);
    }
    if fields.instances {
        if let Some(master) = n.master(doc) {
            let mut m = json!({"id": id_value(doc, master), "name": doc.node(master).name()});
            if let Some(variant) = super::tokens::variant_json(doc, master) {
                m["variant"] = variant;
            }
            if n.overridden(doc, "symbolID") {
                m["swapped"] = json!(true);
            }
            v["master"] = m;
        }
        if n.symbol_depth > 0 {
            let props = n.overrides(doc);
            if !props.is_empty() {
                v["overrides"] = json!(props);
            }
        }
    }
    v
}

/// Every shown layer below `root`, depth first in layer-list order, with the names of the
/// layers on the way to it (below `root`), the outermost first.
pub(crate) fn walk(doc: &Document, root: NodeIdx, expand: bool, mut visit: impl FnMut(&ShownNode, &[String])) {
    fn go(
        doc: &Document,
        n: &ShownNode,
        expand: bool,
        path: &mut Vec<String>,
        visit: &mut impl FnMut(&ShownNode, &[String]),
    ) {
        for c in n.children(doc, expand) {
            path.push(doc.node(c.idx).name().to_string());
            visit(&c, path);
            go(doc, &c, expand, path, visit);
            path.pop();
        }
    }
    let mut path = Vec::new();
    go(doc, &ShownNode::root(root), expand, &mut path, &mut visit);
}

/// Text layers whose shown text contains `query` (case-insensitive), inside instances too.
/// A hit inside an instance names that instance (`instanceId`, the outermost one on the
/// page) and the master's text layer (`id`).
pub fn find_nodes_by_text(doc: &Document, query: &str, root: Option<NodeIdx>, limit: usize, offset: usize) -> Value {
    let q = query.to_lowercase();
    let roots: Vec<NodeIdx> = match root {
        Some(r) => vec![r],
        None => doc.pages.clone(),
    };
    let mut total = 0;
    let mut nodes = Vec::new();
    for r in roots {
        let base = if doc.is_page(r) {
            String::new()
        } else {
            doc.path_string(r)
        };
        // The outermost instance on the way to each layer, tracked by depth in the walk.
        let mut instance_at: Vec<Option<NodeIdx>> = Vec::new();
        walk(doc, r, true, |n, path| {
            instance_at.truncate(path.len() - 1);
            let outer = instance_at.last().copied().flatten();
            let here =
                outer.or_else(|| (n.symbol_depth == 0 && doc.node(n.idx).class() == "symbolInstance").then_some(n.idx));
            instance_at.push(here);
            let Some(text) = n.text(doc) else { return };
            if !text.to_lowercase().contains(&q) {
                return;
            }
            if total >= offset && nodes.len() < limit {
                let mut v = brief(doc, n.idx);
                v["text"] = json!(text);
                let mut full = base.clone();
                for name in path {
                    if !full.is_empty() {
                        full.push_str(" / ");
                    }
                    full.push_str(name);
                }
                v["path"] = json!(full);
                if !n.is_visible(doc) {
                    v["isVisible"] = json!(false);
                }
                if let Some(inst) = outer {
                    v["instanceId"] = id_value(doc, inst);
                    v["instanceName"] = json!(doc.node(inst).name());
                    if n.overridden(doc, "stringValue") {
                        v["overridden"] = json!(true);
                    }
                }
                nodes.push(v);
            }
            total += 1;
        });
    }
    json!({"nodes": nodes, "total": total, "limit": limit, "offset": offset})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::{StructureOptions, component_spec, node_css, page_structure};
    use crate::sketch::loader::load_config;

    /// A "Button" master with a label and a hidden badge, and two instances on a screen:
    /// one overrides the label and shows the badge, the other keeps the master's text.
    fn doc() -> Document {
        let text = |id: &str, name: &str, s: &str| {
            json!({"_class": "text", "do_objectID": id, "name": name, "frame": {"x": 0, "y": 0, "width": 80, "height": 20},
                   "attributedString": {"string": s}})
        };
        load_config(&json!({"document": {"pages": [
            {"_class": "page", "do_objectID": "P", "name": "Page", "layers": [
                {"_class": "symbolMaster", "do_objectID": "M", "name": "Button", "symbolID": "S",
                 "frame": {"x": 0, "y": 0, "width": 80, "height": 20}, "layers": [
                    text("L", "Label", "Default"),
                    {"_class": "text", "do_objectID": "B", "name": "Badge", "isVisible": false,
                     "frame": {"x": 60, "y": 0, "width": 20, "height": 20}, "attributedString": {"string": "New"}}
                ]},
                {"_class": "artboard", "do_objectID": "A", "name": "Screen", "frame": {"x": 200, "y": 0, "width": 300, "height": 100}, "layers": [
                    {"_class": "symbolInstance", "do_objectID": "I1", "name": "Buy", "symbolID": "S",
                     "frame": {"x": 0, "y": 0, "width": 80, "height": 20},
                     "overrideValues": [{"overrideName": "L_stringValue", "value": "Buy now"},
                                        {"overrideName": "B_isVisible", "value": 1}]},
                    {"_class": "symbolInstance", "do_objectID": "I2", "name": "Plain", "symbolID": "S",
                     "frame": {"x": 0, "y": 40, "width": 80, "height": 20}}
                ]}
            ]}
        ]}}))
        .unwrap()
    }

    #[test]
    fn text_search_sees_inside_instances() {
        let d = doc();
        let v = find_nodes_by_text(&d, "BUY", None, 10, 0);
        assert_eq!(v["total"], 1);
        let hit = &v["nodes"][0];
        assert_eq!(hit["id"], "L");
        assert_eq!(hit["text"], "Buy now");
        assert_eq!(hit["instanceId"], "I1");
        assert_eq!(hit["overridden"], true);
        assert_eq!(hit["path"], "Screen / Buy / Label");
        // The master's own text, and the instance that keeps it.
        let v = find_nodes_by_text(&d, "default", None, 10, 0);
        assert_eq!(v["total"], 2);
        assert!(v["nodes"].as_array().unwrap().iter().any(|n| n["instanceId"] == "I2"));
        // Limited to a node, and paged.
        let screen = d.find("A");
        assert_eq!(find_nodes_by_text(&d, "default", screen, 10, 0)["total"], 1);
        // Layer-list order: the screen (topmost on the page) before the master.
        assert_eq!(
            find_nodes_by_text(&d, "default", None, 1, 0)["nodes"][0]["instanceId"],
            "I2"
        );
        let second = &find_nodes_by_text(&d, "default", None, 1, 1)["nodes"][0];
        assert!(second.get("instanceId").is_none(), "{second}");
    }

    #[test]
    fn structure_expands_instances_with_their_overrides() {
        let d = doc();
        let opts = StructureOptions {
            max_depth: 5,
            max_nodes: 100,
            include_text: true,
            expand_instances: true,
            ..Default::default()
        };
        let v = page_structure(&d, d.find("A").unwrap(), &opts);
        let buy = v["children"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "I1")
            .unwrap();
        assert_eq!(buy["master"]["name"], "Button");
        let kids = buy["children"].as_array().unwrap();
        let label = kids.iter().find(|c| c["id"] == "L").unwrap();
        assert_eq!(label["text"], "Buy now");
        assert_eq!(label["overrides"], json!(["stringValue"]));
        let badge = kids.iter().find(|c| c["id"] == "B").unwrap();
        assert!(
            badge.get("isVisible").is_none(),
            "the override shows the badge: {badge}"
        );
        let plain = v["children"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "I2")
            .unwrap();
        let badge = plain["children"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "B")
            .unwrap();
        assert_eq!(badge["isVisible"], false);
        // Without expansion an instance has no children.
        let v = page_structure(
            &d,
            d.find("A").unwrap(),
            &StructureOptions {
                max_depth: 5,
                max_nodes: 100,
                ..Default::default()
            },
        );
        assert!(v["children"][0].get("children").is_none());
    }

    #[test]
    fn css_can_follow_instances_into_their_master() {
        let d = doc();
        let flat = node_css(&d, d.find("A").unwrap(), 5, 100, false);
        assert!(!flat["css"].as_str().unwrap().contains(".label"));
        let expanded = node_css(&d, d.find("A").unwrap(), 5, 100, true);
        let css = expanded["css"].as_str().unwrap();
        assert!(css.contains(".label"), "{css}");
        // The badge the first instance shows has no display: none; the second hides it.
        assert_eq!(css.matches(".badge").count(), 1, "{css}");
        assert!(!css.contains("display: none"), "{css}");
    }

    #[test]
    fn a_symbol_outside_variant_sets_has_a_standalone_spec() {
        let d = doc();
        let spec = component_spec(&d, Some("S"), None, 3).unwrap();
        assert_eq!(spec["standalone"], true);
        assert_eq!(spec["variants"].as_array().unwrap().len(), 1);
        assert!(component_spec(&d, None, Some("Button"), 3).is_ok(), "found by its name");
        assert!(component_spec(&d, None, Some("Nope"), 3).is_err());
    }
}
