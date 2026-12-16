//! Layer hierarchies for pages and whole documents.

use std::collections::VecDeque;

use serde_json::{Map, Value, json};

use super::content::{NodeFields, ShownNode, node_json};
use super::{brief, id_value};
use crate::render::LayoutEngine;
use crate::sketch::document::{Document, NodeIdx};

/// How a hierarchy is built and which fields its nodes carry.
#[derive(Debug, Clone, Default)]
pub struct StructureOptions {
    /// Position, size and visibility on every node.
    pub include_details: bool,
    /// Levels below the starting node to include. Deeper nodes are summarised by `childCount`.
    pub max_depth: usize,
    /// Nodes to include, chosen breadth-first so a truncated result still shows every
    /// top-level layer before any deep detail.
    pub max_nodes: usize,
    /// Only keep these fields on each node. `children` is always kept.
    pub fields: Option<Vec<String>>,
    /// Drop these fields from each node.
    pub exclude_fields: Option<Vec<String>>,
    /// Collapse adjacent leaf siblings with the same type, name and text into one entry with a `count`.
    pub group_similar: bool,
    /// The text of text layers, after instance overrides.
    pub include_text: bool,
    /// Show the layers inside symbol instances, with the instance's overrides applied.
    pub expand_instances: bool,
}

impl StructureOptions {
    fn wants(&self, field: &str) -> bool {
        self.fields.as_ref().is_some_and(|f| f.iter().any(|x| x == field))
    }

    fn node_fields(&self) -> NodeFields {
        NodeFields {
            details: self.include_details || ["position", "size", "isVisible"].iter().any(|f| self.wants(f)),
            text: self.include_text || self.wants("text"),
            instances: self.expand_instances,
        }
    }
}

struct Built {
    value: Value,
    kids: Vec<usize>,
    total_kids: usize,
}

/// The hierarchy below `root`, with `truncated`, `nodesReturned` and `nodesWithinMaxDepth`
/// on the root when the node budget cut it short.
fn hierarchy(doc: &Document, root: NodeIdx, opts: &StructureOptions) -> Value {
    let fields = opts.node_fields();
    let start = ShownNode::root_of(doc, root);
    let mut layout = LayoutEngine::new(doc);
    let mut arena = vec![Built {
        value: node_json(doc, &start, fields),
        kids: Vec::new(),
        total_kids: 0,
    }];
    // Breadth first. Nodes past the budget are still walked (without a slot in the
    // result) so that `nodesWithinMaxDepth` counts every node the depth allows.
    let mut queue: VecDeque<(ShownNode, Option<usize>, usize)> = VecDeque::from([(start, Some(0), 0)]);
    let (mut included, mut available) = (0usize, 0usize);
    while let Some((n, slot, depth)) = queue.pop_front() {
        let kids = n.children(doc, opts.expand_instances, &mut layout);
        if let Some(s) = slot {
            arena[s].total_kids = kids.len();
        }
        if depth >= opts.max_depth {
            continue;
        }
        for k in kids {
            available += 1;
            let kid_slot = match slot {
                Some(s) if included < opts.max_nodes => {
                    included += 1;
                    arena.push(Built {
                        value: node_json(doc, &k, fields),
                        kids: Vec::new(),
                        total_kids: 0,
                    });
                    let i = arena.len() - 1;
                    arena[s].kids.push(i);
                    Some(i)
                }
                _ => None,
            };
            queue.push_back((k, kid_slot, depth + 1));
        }
    }
    let mut v = assemble(&mut arena, 0, opts.group_similar);
    if included < available {
        v["truncated"] = json!(true);
        v["nodesReturned"] = json!(included);
        v["nodesWithinMaxDepth"] = json!(available);
    }
    filter_fields(v, opts.fields.as_deref(), opts.exclude_fields.as_deref())
}

fn assemble(arena: &mut [Built], i: usize, group: bool) -> Value {
    let kids = std::mem::take(&mut arena[i].kids);
    let total = arena[i].total_kids;
    let mut v = std::mem::take(&mut arena[i].value);
    if kids.len() < total {
        v["childCount"] = json!(total);
    }
    if !kids.is_empty() {
        let mut children: Vec<Value> = kids.into_iter().map(|k| assemble(arena, k, group)).collect();
        if group {
            children = group_similar(children);
        }
        v["children"] = Value::Array(children);
    }
    v
}

/// Collapses runs of adjacent leaf siblings that share a type, name and text into one entry
/// with a `count`.
fn group_similar(children: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::with_capacity(children.len());
    for child in children {
        let is_leaf = child.get("children").is_none() && child.get("childCount").is_none();
        if is_leaf
            && let Some(prev) = out.last_mut()
            && prev.get("children").is_none()
            && prev.get("childCount").is_none()
            && prev["type"] == child["type"]
            && prev["name"] == child["name"]
            && prev.get("text") == child.get("text")
        {
            let count = prev.get("count").and_then(Value::as_u64).unwrap_or(1) + 1;
            prev["count"] = json!(count);
            continue;
        }
        out.push(child);
    }
    out
}

pub fn page_structure(doc: &Document, idx: NodeIdx, opts: &StructureOptions) -> Value {
    hierarchy(doc, idx, opts)
}

#[derive(Debug, Clone, Default)]
pub struct DocumentStructureOptions {
    pub structure: StructureOptions,
    pub summary_mode: bool,
}

/// Keys describing the result rather than the node; field filters never remove them.
const STRUCTURE_META_KEYS: &[&str] = &[
    "count",
    "childCount",
    "truncated",
    "nodesReturned",
    "nodesWithinMaxDepth",
];

fn filter_fields(v: Value, fields: Option<&[String]>, exclude: Option<&[String]>) -> Value {
    let Value::Object(obj) = v else { return v };
    let mut out = Map::new();
    for (k, val) in obj {
        let excluded = exclude.is_some_and(|e| e.contains(&k));
        // The hierarchy itself stays unless it is excluded by name.
        let kept = STRUCTURE_META_KEYS.contains(&k.as_str())
            || (k == "children" && !excluded)
            || (fields.is_none_or(|f| f.contains(&k)) && !excluded);
        if !kept {
            continue;
        }
        let val = if k == "children" {
            match val {
                Value::Array(items) => {
                    Value::Array(items.into_iter().map(|c| filter_fields(c, fields, exclude)).collect())
                }
                other => other,
            }
        } else {
            val
        };
        out.insert(k, val);
    }
    Value::Object(out)
}

fn metadata(doc: &Document) -> Value {
    let meta = doc.meta.clone().unwrap_or_default();
    json!({
        "version": meta.version.unwrap_or_else(|| json!("unknown")),
        "appVersion": meta.app_version,
        "created": meta.created,
    })
}

pub fn document_structure(doc: &Document, opts: &DocumentStructureOptions) -> Value {
    if opts.summary_mode {
        return document_summary(doc, opts.structure.max_nodes);
    }
    let pages: Vec<Value> = doc
        .pages
        .iter()
        .map(|&page| hierarchy(doc, page, &opts.structure))
        .collect();
    json!({"pages": pages, "totalPages": doc.pages.len(), "metadata": metadata(doc)})
}

fn document_summary(doc: &Document, max_nodes_per_page: usize) -> Value {
    let samples = max_nodes_per_page.min(20);
    let mut node_types: Map<String, Value> = Map::new();
    let mut total = 0;
    let pages: Vec<Value> = doc
        .pages
        .iter()
        .map(|&page| {
            let mut page_types: Map<String, Value> = Map::new();
            for i in doc.descendants(page) {
                let class = doc.node(i).class().to_string();
                for map in [&mut page_types, &mut node_types] {
                    let count = map.get(&class).and_then(Value::as_u64).unwrap_or(0) + 1;
                    map.insert(class.clone(), json!(count));
                }
            }
            let count = doc.descendant_count(page);
            total += count;
            json!({
                "id": id_value(doc, page),
                "name": doc.node(page).name(),
                "nodeCount": count,
                "nodeTypes": page_types,
                "topLevelNodes": doc.node(page).children.iter().rev().take(samples).map(|&c| brief(doc, c)).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({"totalPages": doc.pages.len(), "totalNodes": total, "nodeTypes": node_types, "pages": pages})
}
