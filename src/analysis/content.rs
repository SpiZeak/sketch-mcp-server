//! The layer tree as it is shown: symbol instances expanded into their master's layers,
//! with the instance's overrides of text, visibility and nested symbols applied, and
//! children in Sketch's layer-list order (the topmost layer first, which is also the order
//! of a stack's items).

use std::rc::Rc;

use serde::Deserialize;
use serde_json::{Value, json};

use super::{brief, id_value};
use crate::render::LayoutEngine;
use crate::sketch::document::{Document, NodeIdx};
use crate::sketch::overrides::Overrides;
use crate::sketch::raw::Frame;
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
    /// The frame the shown layer takes, in its parent's layout coordinates.
    pub frame: Frame,
    /// Cumulative scale from enclosing instances.
    pub scale: f64,
    /// The displayed size of the parent, for relative sizing.
    pub parent_size: Option<(f64, f64)>,
}

impl ShownNode {
    pub fn root(idx: NodeIdx) -> Self {
        Self {
            idx,
            ov: Rc::new(Overrides::default()),
            symbol_depth: 0,
            frame: Frame::default(),
            scale: 1.0,
            parent_size: None,
        }
    }

    pub fn root_of(doc: &Document, idx: NodeIdx) -> Self {
        let parent_size = doc.node(idx).parent.map(|p| {
            let f = doc.node(p).frame();
            (f.width, f.height)
        });
        Self {
            frame: doc.node(idx).frame(),
            parent_size,
            ..Self::root(idx)
        }
    }

    /// The frame as displayed, with the scale of enclosing instances applied.
    pub fn display_frame(&self) -> Frame {
        let s = self.scale;
        Frame {
            x: self.frame.x * s,
            y: self.frame.y * s,
            width: self.frame.width * s,
            height: self.frame.height * s,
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
    /// layers, with the instance's overrides (and those of enclosing instances) applied and
    /// their frames laid out again for the instance's size.
    pub fn children(&self, doc: &Document, expand: bool, layout: &mut LayoutEngine) -> Vec<ShownNode> {
        let node = doc.node(self.idx);
        if node.class() == "symbolInstance" {
            if !expand || self.symbol_depth >= MAX_SYMBOL_DEPTH {
                return Vec::new();
            }
            let Some(master) = self.master(doc) else {
                return Vec::new();
            };
            let inner = Rc::new(Overrides::from_instance(doc, self.idx).with_outer(&self.ov, self.id(doc)));
            let node_scale = node.layer.scale.filter(|s| s.is_finite() && *s > 0.0).unwrap_or(1.0);
            let master_frame = doc.node(master).frame();
            let target = (self.frame.width / node_scale, self.frame.height / node_scale);
            let frames = layout.child_frames(master, (master_frame.width, master_frame.height), target, &inner);
            let parent_size = (self.display_frame().width, self.display_frame().height);
            return doc
                .node(master)
                .children
                .iter()
                .rev()
                .zip(frames.into_iter().rev())
                .map(|(&c, frame)| ShownNode {
                    idx: c,
                    ov: inner.clone(),
                    symbol_depth: self.symbol_depth + 1,
                    frame,
                    scale: self.scale * node_scale,
                    parent_size: Some(parent_size),
                })
                .collect();
        }
        let frames = if self.symbol_depth > 0 {
            let original = node.frame();
            layout.child_frames(
                self.idx,
                (original.width, original.height),
                (self.frame.width, self.frame.height),
                &self.ov,
            )
        } else {
            node.children.iter().map(|&c| doc.node(c).frame()).collect()
        };
        node.children
            .iter()
            .rev()
            .zip(frames.into_iter().rev())
            .map(|(&c, frame)| ShownNode {
                idx: c,
                ov: self.ov.clone(),
                symbol_depth: self.symbol_depth,
                frame,
                scale: self.scale,
                parent_size: Some((self.display_frame().width, self.display_frame().height)),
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
    let mut v = brief(doc, n.idx);
    let visible = n.is_visible(doc);
    if fields.details {
        let f = n.display_frame();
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
        layout: &mut LayoutEngine,
        path: &mut Vec<String>,
        visit: &mut impl FnMut(&ShownNode, &[String]),
    ) {
        for c in n.children(doc, expand, layout) {
            path.push(doc.node(c.idx).name().to_string());
            visit(&c, path);
            go(doc, &c, expand, layout, path, visit);
            path.pop();
        }
    }
    let mut path = Vec::new();
    let mut layout = LayoutEngine::new(doc);
    go(
        doc,
        &ShownNode::root_of(doc, root),
        expand,
        &mut layout,
        &mut path,
        &mut visit,
    );
}

/// Resolves an id such as `<instanceId>/<layerId>` (or a longer chain through nested
/// instances) to the layer as that instance shows it, with its overrides and layout applied.
pub(crate) fn shown_node_by_path(doc: &Document, id: &str) -> Result<ShownNode, String> {
    let parts: Vec<&str> = id.split('/').collect();
    if parts.iter().any(|p| p.is_empty()) {
        return Err(format!("Invalid instance layer id: {id}"));
    }
    let first = doc
        .find(parts[0])
        .ok_or_else(|| format!("Node not found: {}", parts[0]))?;
    let mut current = ShownNode::root_of(doc, first);
    if parts.len() == 1 {
        return Ok(current);
    }
    if doc.node(first).class() != "symbolInstance" {
        return Err(format!(
            "{} is not a symbol instance; use <instanceId>/<layerId> with an instance as the first part",
            parts[0]
        ));
    }
    let mut layout = LayoutEngine::new(doc);
    for part in &parts[1..] {
        let kids = current.children(doc, true, &mut layout);
        let Some(next) = kids.into_iter().find(|k| doc.node(k.idx).id_str() == Some(*part)) else {
            let ids: Vec<String> = current
                .children(doc, true, &mut layout)
                .into_iter()
                .filter_map(|k| doc.node(k.idx).id_str().map(str::to_string))
                .collect();
            return Err(format!(
                "Layer {} is not shown by instance {}; available layers: {}",
                part,
                parts[0],
                ids.join(", ")
            ));
        };
        current = next;
    }
    Ok(current)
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
    use crate::analysis::{StructureOptions, component_spec, node_css, node_info_by_id, page_structure};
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

    fn styled_doc() -> Document {
        let c = |r: f64, g: f64, b: f64| json!({"red": r, "green": g, "blue": b, "alpha": 1});
        load_config(&json!({"document": {"pages": [
            {"_class": "page", "do_objectID": "P", "name": "Page", "layers": [
                {"_class": "symbolMaster", "do_objectID": "M", "name": "Card", "symbolID": "S",
                 "frame": {"x": 0, "y": 0, "width": 100, "height": 40}, "layers": [
                    {"_class": "rectangle", "do_objectID": "BG", "name": "Background",
                     "frame": {"x": 0, "y": 0, "width": 100, "height": 40},
                     "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": {"red": 0, "green": 0, "blue": 0, "alpha": 1}}],
                               "borders": [{"isEnabled": true, "thickness": 1, "position": 1, "color": {"red": 0, "green": 0, "blue": 0, "alpha": 1}}]}},
                    {"_class": "text", "do_objectID": "L", "name": "Label",
                     "frame": {"x": 10, "y": 5, "width": 50, "height": 20},
                     "attributedString": {"string": "Default", "attributes": [{"location": 0, "length": 7, "attributes": {
                        "MSAttributedStringFontAttribute": {"attributes": {"name": "Arial", "size": 10}},
                        "MSAttributedStringColorAttribute": {"red": 0, "green": 0, "blue": 0, "alpha": 1}}}]}},
                    {"_class": "text", "do_objectID": "B", "name": "Badge", "isVisible": false,
                     "frame": {"x": 60, "y": 5, "width": 30, "height": 20}, "attributedString": {"string": "New"}}
                 ]},
                {"_class": "artboard", "do_objectID": "A", "name": "Screen", "frame": {"x": 200, "y": 0, "width": 300, "height": 200}, "layers": [
                    {"_class": "symbolInstance", "do_objectID": "I1", "name": "Card", "symbolID": "S",
                     "frame": {"x": 0, "y": 0, "width": 200, "height": 80},
                     "overrideValues": [
                        {"overrideName": "BG_color:fill-0", "value": c(0.0, 1.0, 0.0)},
                        {"overrideName": "BG_color:border-0", "value": c(1.0, 0.0, 0.0)},
                        {"overrideName": "L_stringValue", "value": "Buy now"},
                        {"overrideName": "L_textColor", "value": c(1.0, 0.0, 0.0)},
                        {"overrideName": "L_textHAlign", "value": "center"},
                        {"overrideName": "B_isVisible", "value": 1}
                     ]}
                ]}
            ]}
        ]}}))
        .unwrap()
    }

    #[test]
    fn expanded_instances_apply_style_overrides_and_show_computed_sizes() {
        let d = styled_doc();
        let opts = StructureOptions {
            include_details: true,
            max_depth: 5,
            max_nodes: 100,
            include_text: true,
            expand_instances: true,
            ..Default::default()
        };
        let v = page_structure(&d, d.find("A").unwrap(), &opts);
        let kids = v["children"][0]["children"].as_array().unwrap();
        let bg = kids.iter().find(|c| c["id"] == "BG").unwrap();
        assert_eq!(bg["size"]["width"], 200.0, "{bg}");
        assert_eq!(bg["size"]["height"], 80.0, "{bg}");
        let label = kids.iter().find(|c| c["id"] == "L").unwrap();
        assert_eq!(label["position"]["x"], 20.0, "{label}");
        assert_eq!(label["size"]["width"], 100.0, "{label}");
        assert_eq!(label["text"], "Buy now");
        let badge = kids.iter().find(|c| c["id"] == "B").unwrap();
        assert_eq!(badge["isVisible"], true, "the override shows it: {badge}");

        let css = node_css(&d, d.find("A").unwrap(), 5, 100, true)["css"]
            .as_str()
            .unwrap()
            .to_string();
        let bg_rule = css
            .split(".background {")
            .nth(1)
            .and_then(|s| s.split('}').next())
            .unwrap();
        assert!(bg_rule.contains("background-color: #00ff00"), "{css}");
        assert!(bg_rule.contains("border: 1px solid #ff0000"), "{css}");
        assert!(bg_rule.contains("width: 200px"), "{css}");
        assert!(bg_rule.contains("height: 80px"), "{css}");
        let label_rule = css.split(".label {").nth(1).and_then(|s| s.split('}').next()).unwrap();
        assert!(label_rule.contains("color: #ff0000"), "{css}");
        assert!(label_rule.contains("text-align: center"), "{css}");
        assert!(label_rule.contains("left: 20px"), "{css}");
        assert!(label_rule.contains("font-size: 10px"), "{css}");
    }

    #[test]
    fn node_info_for_an_instance_layer_shows_it_as_the_instance_does() {
        let d = styled_doc();
        let bg = node_info_by_id(&d, "I1/BG").unwrap();
        assert_eq!(bg["size"]["width"], 200.0, "{bg}");
        assert_eq!(bg["style"]["fills"][0]["color"]["hex"], "#00ff00", "{bg}");
        assert_eq!(bg["style"]["borders"][0]["color"]["hex"], "#ff0000", "{bg}");
        let label = node_info_by_id(&d, "I1/L").unwrap();
        assert_eq!(label["text"]["content"], "Buy now");
        assert_eq!(label["text"]["color"], "#ff0000");
        assert_eq!(label["text"]["alignment"], "center");
        assert_eq!(label["position"]["x"], 20.0, "{label}");
        let badge = node_info_by_id(&d, "I1/B").unwrap();
        assert_eq!(badge["isVisible"], true);
        // A plain id still works, and a missing layer in the instance explains itself.
        assert_eq!(node_info_by_id(&d, "I1").unwrap()["name"], "Card");
        let err = node_info_by_id(&d, "I1/NOPE").unwrap_err();
        assert!(err.contains("available layers"), "{err}");
    }
}
