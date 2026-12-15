//! Layer hierarchies for pages and whole documents.

use std::collections::HashSet;

use serde_json::{Map, Value, json};

use super::{brief, id_value};
use crate::sketch::document::{Document, NodeIdx};

/// Nodes to include when a structure is limited to `budget` nodes, chosen breadth-first so
/// a truncated result still shows every top-level layer before any deep detail.
fn budget_set(doc: &Document, root: NodeIdx, max_depth: usize, budget: usize) -> (HashSet<NodeIdx>, usize) {
    let mut included = HashSet::new();
    let mut frontier = vec![(root, true)];
    let mut depth = 0;
    let mut available = 0;
    while !frontier.is_empty() && depth < max_depth {
        let mut next = Vec::new();
        for &(n, parent_included) in &frontier {
            for &c in &doc.node(n).children {
                available += 1;
                let take = parent_included && included.len() < budget;
                if take {
                    included.insert(c);
                }
                next.push((c, take));
            }
        }
        frontier = next;
        depth += 1;
    }
    (included, available)
}

struct StructureOptions<'a> {
    details: bool,
    max_depth: usize,
    include: Option<&'a HashSet<NodeIdx>>,
    group_similar: bool,
}

fn structure(doc: &Document, idx: NodeIdx, depth: usize, opts: &StructureOptions) -> Value {
    let node = doc.node(idx);
    let mut v = brief(doc, idx);
    if opts.details {
        let f = node.frame();
        v["position"] = json!({"x": f.x, "y": f.y});
        v["size"] = json!({"width": f.width, "height": f.height});
        v["isVisible"] = json!(node.layer.is_visible);
    }
    if node.children.is_empty() {
        return v;
    }
    let shown: Vec<NodeIdx> = if depth < opts.max_depth {
        node.children
            .iter()
            .copied()
            .filter(|c| opts.include.is_none_or(|s| s.contains(c)))
            .collect()
    } else {
        Vec::new()
    };
    if shown.len() < node.children.len() {
        v["childCount"] = json!(node.children.len());
    }
    if !shown.is_empty() {
        let mut children: Vec<Value> = shown.iter().map(|&c| structure(doc, c, depth + 1, opts)).collect();
        if opts.group_similar {
            children = group_similar(children);
        }
        v["children"] = Value::Array(children);
    }
    v
}

/// Collapses runs of adjacent leaf siblings that share a type and name into one entry with
/// a `count`.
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
        {
            let count = prev.get("count").and_then(Value::as_u64).unwrap_or(1) + 1;
            prev["count"] = json!(count);
            continue;
        }
        out.push(child);
    }
    out
}

pub fn page_structure(doc: &Document, idx: NodeIdx, details: bool, max_depth: usize) -> Value {
    let opts = StructureOptions {
        details,
        max_depth,
        include: None,
        group_similar: false,
    };
    structure(doc, idx, 0, &opts)
}

#[derive(Debug, Clone, Default)]
pub struct DocumentStructureOptions {
    pub include_details: bool,
    pub max_nodes_per_page: usize,
    pub fields: Option<Vec<String>>,
    pub exclude_fields: Option<Vec<String>>,
    pub summary_mode: bool,
    pub max_depth: usize,
    pub group_similar: bool,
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
        let is_meta = STRUCTURE_META_KEYS.contains(&k.as_str());
        let dropped = fields.is_some_and(|f| !f.contains(&k)) || exclude.is_some_and(|e| e.contains(&k));
        if dropped && !is_meta {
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
        return document_summary(doc, opts.max_nodes_per_page);
    }
    let pages: Vec<Value> = doc
        .pages
        .iter()
        .map(|&page| {
            let (include, available) = budget_set(doc, page, opts.max_depth, opts.max_nodes_per_page);
            let truncated = include.len() < available;
            let sopts = StructureOptions {
                details: opts.include_details,
                max_depth: opts.max_depth,
                include: Some(&include),
                group_similar: opts.group_similar,
            };
            let mut s = structure(doc, page, 0, &sopts);
            if truncated {
                s["truncated"] = json!(true);
                s["nodesReturned"] = json!(include.len());
                s["nodesWithinMaxDepth"] = json!(available);
            }
            filter_fields(s, opts.fields.as_deref(), opts.exclude_fields.as_deref())
        })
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
                "topLevelNodes": doc.node(page).children.iter().take(samples).map(|&c| brief(doc, c)).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({"totalPages": doc.pages.len(), "totalNodes": total, "nodeTypes": node_types, "pages": pages})
}
