//! The loaded document: every layer flattened into an arena in depth-first order.
//!
//! Because the arena is filled in pre-order, the descendants of a node are exactly the
//! nodes in `idx + 1 .. node.end`, which makes subtree walks allocation-free.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use super::raw::{Frame, Layer, Meta};
use super::tokens::Tokens;

pub type NodeIdx = u32;

#[derive(Debug)]
pub struct Node {
    /// `id`, falling back to `do_objectID`. `None` when the layer has neither.
    pub id: Option<String>,
    /// The layer's own fields; its `layers` have been moved into the arena.
    pub layer: Layer,
    pub parent: Option<NodeIdx>,
    pub children: Vec<NodeIdx>,
    /// Exclusive end of this node's subtree in the arena.
    pub end: NodeIdx,
}

impl Node {
    pub fn name(&self) -> &str {
        self.layer.name.as_deref().unwrap_or("")
    }

    /// The layer's `_class`, or `"unknown"`.
    pub fn class(&self) -> &str {
        self.layer.class.as_deref().unwrap_or("unknown")
    }

    pub fn frame(&self) -> Frame {
        self.layer.frame.unwrap_or_default()
    }

    pub fn id_str(&self) -> Option<&str> {
        self.id.as_deref()
    }
}

/// Whether a `_class` is a vector shape layer.
pub fn is_shape(class: &str) -> bool {
    matches!(
        class,
        "rectangle" | "oval" | "shapePath" | "triangle" | "star" | "polygon"
    )
}

/// Whether a `_class` holds child layers.
pub fn is_container(class: &str) -> bool {
    matches!(class, "group" | "artboard" | "symbolMaster" | "shapeGroup" | "page")
}

/// Where the document came from; used to read assets (images, fonts) lazily.
#[derive(Debug, Clone)]
pub enum Source {
    Archive(PathBuf),
    Directory(PathBuf),
    Inline,
}

#[derive(Debug)]
pub struct ForeignMaster {
    pub root: NodeIdx,
    pub library: Option<String>,
    /// Name of the library variant set (e.g. `"Button"`) the master is a variant of.
    pub variant_set: Option<String>,
}

#[derive(Debug)]
pub struct Document {
    pub id: String,
    pub name: String,
    pub nodes: Vec<Node>,
    /// Root node of each page, in document order.
    pub pages: Vec<NodeIdx>,
    /// Library symbol masters copied into the document (`foreignSymbols` and the variants
    /// in `foreignVariantSets`).
    pub foreign_masters: Vec<ForeignMaster>,
    pub meta: Option<Meta>,
    pub source: Source,
    /// Colour variables, shared styles and variant properties.
    pub tokens: Tokens,
    /// Archive paths of embedded fonts (`fonts/<hash>`).
    pub font_refs: Vec<String>,
    /// Number of layers whose id was already taken by an earlier layer.
    pub duplicate_ids: usize,
    /// Nodes `0..page_nodes_end` belong to pages; the rest are foreign symbol masters.
    page_nodes_end: NodeIdx,
    by_id: HashMap<String, NodeIdx>,
    masters_by_symbol_id: HashMap<String, NodeIdx>,
    pub(crate) fonts: OnceLock<Arc<crate::render::fonts::FontSet>>,
}

pub struct ForeignInput {
    pub library: Option<String>,
    pub variant_set: Option<String>,
    pub master: Layer,
}

pub struct DocumentParts {
    pub id: String,
    pub name: String,
    pub pages: Vec<Layer>,
    pub foreign: Vec<ForeignInput>,
    pub meta: Option<Meta>,
    pub source: Source,
    pub font_refs: Vec<String>,
    pub tokens: Tokens,
}

impl Document {
    pub fn build(parts: DocumentParts) -> Self {
        let mut doc = Document {
            id: parts.id,
            name: parts.name,
            nodes: Vec::new(),
            pages: Vec::with_capacity(parts.pages.len()),
            foreign_masters: Vec::with_capacity(parts.foreign.len()),
            meta: parts.meta,
            source: parts.source,
            tokens: parts.tokens,
            font_refs: parts.font_refs,
            duplicate_ids: 0,
            page_nodes_end: 0,
            by_id: HashMap::new(),
            masters_by_symbol_id: HashMap::new(),
            fonts: OnceLock::new(),
        };
        for page in parts.pages {
            let idx = doc.add(page, None);
            doc.pages.push(idx);
        }
        doc.page_nodes_end = doc.nodes.len() as NodeIdx;
        for foreign in parts.foreign {
            let root = doc.add(foreign.master, None);
            doc.foreign_masters.push(ForeignMaster {
                root,
                library: foreign.library,
                variant_set: foreign.variant_set,
            });
        }
        // Variant sets drawn on pages define their properties on the set's group.
        for node in &doc.nodes {
            if node.layer.variant_properties.is_some() {
                doc.tokens.add_variant_properties(&node.layer.variant_properties);
            }
        }
        // Local masters take precedence over library copies with the same symbolID.
        for (idx, node) in doc.nodes.iter().enumerate() {
            if node.class() == "symbolMaster"
                && let Some(symbol_id) = &node.layer.symbol_id
            {
                doc.masters_by_symbol_id
                    .entry(symbol_id.clone())
                    .or_insert(idx as NodeIdx);
            }
        }
        doc
    }

    fn add(&mut self, mut layer: Layer, parent: Option<NodeIdx>) -> NodeIdx {
        let idx = self.nodes.len() as NodeIdx;
        let children = std::mem::take(&mut layer.layers);
        let id = layer
            .id
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| layer.object_id.clone().filter(|s| !s.is_empty()));
        if let Some(id) = &id {
            if self.by_id.contains_key(id) {
                self.duplicate_ids += 1;
            } else {
                self.by_id.insert(id.clone(), idx);
            }
        }
        self.nodes.push(Node {
            id,
            layer,
            parent,
            children: Vec::new(),
            end: idx + 1,
        });
        let mut child_ids = Vec::with_capacity(children.len());
        for child in children {
            child_ids.push(self.add(child, Some(idx)));
        }
        let end = self.nodes.len() as NodeIdx;
        let node = &mut self.nodes[idx as usize];
        node.children = child_ids;
        node.end = end;
        idx
    }

    pub fn node(&self, idx: NodeIdx) -> &Node {
        &self.nodes[idx as usize]
    }

    pub fn find(&self, id: &str) -> Option<NodeIdx> {
        self.by_id.get(id).copied()
    }

    pub fn master_for_symbol(&self, symbol_id: &str) -> Option<NodeIdx> {
        self.masters_by_symbol_id.get(symbol_id).copied()
    }

    /// Every node that belongs to a page (pages included), in document order.
    pub fn page_nodes(&self) -> impl Iterator<Item = NodeIdx> + '_ {
        0..self.page_nodes_end
    }

    /// Whether `idx` is a page root. Decided by position, because config pages may omit `_class`.
    pub fn is_page(&self, idx: NodeIdx) -> bool {
        idx < self.page_nodes_end && self.node(idx).parent.is_none()
    }

    pub fn is_foreign(&self, idx: NodeIdx) -> bool {
        idx >= self.page_nodes_end
    }

    /// Descendants of `idx` (not including itself), in document order.
    pub fn descendants(&self, idx: NodeIdx) -> std::ops::Range<NodeIdx> {
        idx + 1..self.node(idx).end
    }

    pub fn descendant_count(&self, idx: NodeIdx) -> usize {
        self.descendants(idx).len()
    }

    /// Layers excluding page roots.
    pub fn layer_count(&self) -> usize {
        self.page_nodes_end as usize - self.pages.len()
    }

    /// Ancestors of `idx`, outermost first.
    pub fn ancestors(&self, idx: NodeIdx) -> Vec<NodeIdx> {
        let mut out = Vec::new();
        let mut cur = self.node(idx).parent;
        while let Some(p) = cur {
            out.push(p);
            cur = self.node(p).parent;
        }
        out.reverse();
        out
    }

    /// The root (page or foreign master) containing `idx`.
    pub fn root_of(&self, idx: NodeIdx) -> NodeIdx {
        let mut cur = idx;
        while let Some(p) = self.node(cur).parent {
            cur = p;
        }
        cur
    }

    /// Position in page coordinates: Sketch frames are relative to the parent, and pages
    /// have no offset of their own.
    pub fn absolute_position(&self, idx: NodeIdx) -> (f64, f64) {
        let (mut x, mut y) = (0.0, 0.0);
        let mut cur = Some(idx);
        while let Some(i) = cur {
            let node = self.node(i);
            if self.is_page(i) {
                break;
            }
            let f = node.frame();
            x += f.x;
            y += f.y;
            cur = node.parent;
        }
        (x, y)
    }

    /// Names of the ancestors below the page plus the node itself, e.g. `"Home / Header / Logo"`.
    pub fn path_string(&self, idx: NodeIdx) -> String {
        let mut names: Vec<&str> = self
            .ancestors(idx)
            .into_iter()
            .filter(|&a| self.node(a).parent.is_some())
            .map(|a| self.node(a).name())
            .collect();
        names.push(self.node(idx).name());
        names.join(" / ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(json: &str) -> Layer {
        serde_json::from_str(json).unwrap()
    }

    fn doc() -> Document {
        let page = layer(
            r#"{"_class":"page","do_objectID":"P","name":"Page","layers":[
                {"_class":"artboard","do_objectID":"A","name":"Board","frame":{"x":100,"y":50,"width":10,"height":10},"layers":[
                    {"_class":"group","do_objectID":"G","name":"Group","frame":{"x":5,"y":6},"layers":[
                        {"_class":"text","do_objectID":"T","name":"Label","frame":{"x":1,"y":2}}
                    ]}
                ]},
                {"_class":"rectangle","do_objectID":"T","name":"Duplicate id"}
            ]}"#,
        );
        Document::build(DocumentParts {
            id: "D".into(),
            name: "Doc".into(),
            pages: vec![page],
            foreign: vec![],
            meta: None,
            source: Source::Inline,
            font_refs: vec![],
            tokens: Tokens::default(),
        })
    }

    #[test]
    fn arena_layout_and_lookup() {
        let d = doc();
        assert_eq!(d.nodes.len(), 5);
        assert_eq!(d.layer_count(), 4);
        let g = d.find("G").unwrap();
        assert_eq!(d.descendant_count(g), 1);
        assert_eq!(d.descendant_count(d.pages[0]), 4);
        assert_eq!(d.duplicate_ids, 1);
        assert_eq!(d.node(d.find("T").unwrap()).name(), "Label", "first id wins");
    }

    #[test]
    fn absolute_position_sums_parent_frames() {
        let d = doc();
        assert_eq!(d.absolute_position(d.find("T").unwrap()), (106.0, 58.0));
        assert_eq!(d.path_string(d.find("T").unwrap()), "Board / Group / Label");
    }
}
