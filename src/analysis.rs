//! Read-only queries over a loaded [`Document`], producing the JSON returned by tools.

use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::sketch::document::{Document, NodeIdx};
use crate::sketch::style::{self, Color, Style, TextInfo};

pub type QueryResult = Result<Value, String>;

pub fn not_found(id: &str) -> String {
    format!("Node not found: {id}. Use findNodesByName or listNodes to discover node IDs.")
}

pub fn resolve(doc: &Document, id: &str) -> Result<NodeIdx, String> {
    doc.find(id).ok_or_else(|| not_found(id))
}

fn id_value(doc: &Document, idx: NodeIdx) -> Value {
    doc.node(idx).id_str().map_or(Value::Null, |s| json!(s))
}

fn brief(doc: &Document, idx: NodeIdx) -> Value {
    let n = doc.node(idx);
    json!({"id": id_value(doc, idx), "name": n.name(), "type": n.class()})
}

fn matches(doc: &Document, idx: NodeIdx, kind: Option<&str>, name_lower: Option<&str>) -> bool {
    let n = doc.node(idx);
    kind.is_none_or(|k| n.class() == k) && name_lower.is_none_or(|q| n.name().to_lowercase().contains(q))
}

fn page_json(doc: &Document, page: NodeIdx) -> Value {
    let n = doc.node(page);
    json!({"id": id_value(doc, page), "name": n.name(), "layerCount": doc.descendant_count(page)})
}

pub fn load_summary(doc: &Document) -> Value {
    let mut v = json!({
        "document": doc.name,
        "pages": doc.pages.len(),
        "layers": doc.layer_count(),
        "pageList": doc.pages.iter().map(|&p| page_json(doc, p)).collect::<Vec<_>>(),
    });
    if !doc.foreign_masters.is_empty() {
        v["librarySymbols"] = json!(doc.foreign_masters.len());
    }
    if doc.duplicate_ids > 0 {
        v["duplicateIds"] = json!(doc.duplicate_ids);
    }
    v
}

pub fn list_pages(doc: &Document) -> Value {
    Value::Array(doc.pages.iter().map(|&p| page_json(doc, p)).collect())
}

fn is_container(class: &str) -> bool {
    matches!(class, "group" | "artboard" | "symbolMaster" | "shapeGroup" | "page")
}

fn is_shape(class: &str) -> bool {
    matches!(
        class,
        "rectangle" | "oval" | "shapePath" | "triangle" | "star" | "polygon"
    )
}

/// Corner radii in Sketch point order (top-left, top-right, bottom-right, bottom-left).
pub fn corner_radii(doc: &Document, idx: NodeIdx) -> Option<Vec<f64>> {
    let layer = &doc.node(idx).layer;
    let points = style::parse_points(&layer.points, &layer.path);
    let radii: Vec<f64> = points.iter().map(|p| p.corner_radius).collect();
    if radii.iter().any(|r| *r > 0.0) {
        return Some(radii);
    }
    layer.fixed_radius.filter(|r| *r > 0.0).map(|r| vec![r; 4])
}

fn shape_json(doc: &Document, idx: NodeIdx) -> Value {
    let node = doc.node(idx);
    let layer = &node.layer;
    let mut v = Map::new();
    let radii = if node.class() == "rectangle" {
        corner_radii(doc, idx)
    } else {
        None
    };
    match &radii {
        Some(r) if r.iter().all(|x| *x == r[0]) => {
            v.insert("cornerRadius".into(), json!(r[0]));
        }
        Some(r) => {
            v.insert("cornerRadius".into(), json!(r.iter().cloned().fold(0.0, f64::max)));
            v.insert("cornerRadii".into(), json!(r));
        }
        None => {
            v.insert("cornerRadius".into(), json!(layer.fixed_radius.unwrap_or(0.0)));
        }
    }
    let legacy = style::parse_legacy_path(&layer.path);
    let is_closed = layer.is_closed.or(legacy.is_closed);
    let path = if node.class() == "shapePath" || is_closed.is_some() {
        json!({
            "isClosed": is_closed.unwrap_or(false),
            "pointRadiusBehaviour": layer.point_radius_behaviour.or(legacy.point_radius_behaviour).unwrap_or(1),
        })
    } else {
        Value::Null
    };
    v.insert("path".into(), path);
    if let Some(op) = layer.boolean_operation.filter(|op| *op >= 0) {
        let name = match op {
            0 => "union",
            1 => "subtract",
            2 => "intersect",
            _ => "difference",
        };
        v.insert("booleanOperation".into(), json!(name));
    }
    Value::Object(v)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ImageRef {
    #[serde(rename = "_ref")]
    reference: Option<String>,
}

fn image_json(doc: &Document, idx: NodeIdx) -> Value {
    let node = doc.node(idx);
    let image: ImageRef = style::parse_raw(&node.layer.image);
    let f = node.frame();
    let mut v = json!({
        "imageType": "unknown",
        "originalSize": {"width": f.width, "height": f.height},
    });
    if let Some(r) = image.reference {
        let ext = std::path::Path::new(&r)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");
        if !ext.is_empty() {
            v["imageType"] = json!(ext.to_lowercase());
        }
        v["imageRef"] = json!(r);
    }
    v
}

fn overrides_json(doc: &Document, idx: NodeIdx) -> Value {
    Value::Array(
        style::parse_overrides(&doc.node(idx).layer.override_values)
            .into_iter()
            .map(|o| json!({"overrideName": o.override_name, "value": o.value}))
            .collect(),
    )
}

fn master_ref(doc: &Document, master: NodeIdx) -> Value {
    let mut v = json!({"id": id_value(doc, master), "name": doc.node(master).name()});
    if let Some(lib) = doc
        .foreign_masters
        .iter()
        .find(|f| f.root == master)
        .and_then(|f| f.library.as_ref())
    {
        v["library"] = json!(lib);
    }
    v
}

fn symbol_json(doc: &Document, idx: NodeIdx) -> Value {
    let node = doc.node(idx);
    let symbol_id = node.layer.symbol_id.clone().unwrap_or_default();
    if node.class() == "symbolInstance" {
        let mut v = json!({"symbolID": symbol_id, "overrides": overrides_json(doc, idx)});
        if let Some(scale) = node.layer.scale.filter(|s| *s > 0.0 && *s != 1.0) {
            v["scale"] = json!(scale);
        }
        if let Some(master) = doc.master_for_symbol(&symbol_id) {
            v["master"] = master_ref(doc, master);
        }
        v
    } else {
        json!({
            "symbolID": symbol_id,
            "includeBackgroundColorInExport": node.layer.include_background_color_in_export,
            "includeBackgroundColorInInstance": node.layer.include_background_color_in_instance,
        })
    }
}

pub fn node_style(doc: &Document, idx: NodeIdx) -> Style {
    style::parse_raw(&doc.node(idx).layer.style)
}

pub fn background_color(doc: &Document, idx: NodeIdx) -> Option<Color> {
    let layer = &doc.node(idx).layer;
    if !layer.has_background_color || layer.background_color.is_none() {
        return None;
    }
    Some(style::parse_raw::<Color>(&layer.background_color))
}

pub fn node_info(doc: &Document, idx: NodeIdx) -> Value {
    let node = doc.node(idx);
    let class = node.class();
    let f = node.frame();
    let style = node_style(doc, idx);
    let mut v = json!({
        "id": id_value(doc, idx),
        "name": node.name(),
        "type": class,
        "parentId": node.parent.map_or(Value::Null, |p| id_value(doc, p)),
        "position": {"x": f.x, "y": f.y},
        "size": {"width": f.width, "height": f.height},
        "rotation": node.layer.rotation,
        "isVisible": node.layer.is_visible,
        "isLocked": node.layer.is_locked,
        "opacity": style.opacity(),
        "style": style.to_json(),
    });
    if node.layer.has_clipping_mask {
        v["isMask"] = json!(true);
    }
    match class {
        "text" => v["text"] = TextInfo::parse(&node.layer.attributed_string, &style).to_json(),
        c if is_shape(c) => v["shape"] = shape_json(doc, idx),
        "bitmap" => v["image"] = image_json(doc, idx),
        "symbolInstance" => v["symbol"] = symbol_json(doc, idx),
        "symbolMaster" => v["symbol"] = symbol_json(doc, idx),
        _ => {}
    }
    if let Some(bg) = background_color(doc, idx) {
        v["backgroundColor"] = bg.to_json();
    }
    if is_container(class) || doc.is_page(idx) {
        v["children"] = Value::Array(node.children.iter().map(|&c| id_value(doc, c)).collect());
    }
    v
}

pub fn node_position(doc: &Document, idx: NodeIdx) -> Value {
    let f = doc.node(idx).frame();
    let (ax, ay) = doc.absolute_position(idx);
    json!({"x": f.x, "y": f.y, "width": f.width, "height": f.height, "absoluteX": ax, "absoluteY": ay})
}

pub fn multiple_node_info(doc: &Document, ids: &[String]) -> Value {
    let mut nodes = Vec::new();
    let mut missing = Vec::new();
    for id in ids {
        match doc.find(id) {
            Some(idx) => nodes.push(node_info(doc, idx)),
            None => missing.push(id.clone()),
        }
    }
    let mut v = json!({"nodes": nodes, "total": nodes.len(), "requested": ids.len()});
    if !missing.is_empty() {
        v["notFound"] = json!(missing);
    }
    v
}

pub fn find_nodes_by_name(doc: &Document, name: &str, exact: bool, limit: usize) -> Value {
    let query = name.to_lowercase();
    let hits: Vec<NodeIdx> = doc
        .page_nodes()
        .filter(|&i| {
            let n = doc.node(i).name();
            if exact {
                n == name
            } else {
                n.to_lowercase().contains(&query)
            }
        })
        .collect();
    let nodes: Vec<Value> = hits
        .iter()
        .take(limit)
        .map(|&i| {
            let mut v = brief(doc, i);
            v["path"] = json!(doc.path_string(i));
            v
        })
        .collect();
    json!({"nodes": nodes, "total": hits.len()})
}

fn paginate(
    doc: &Document,
    candidates: impl Iterator<Item = NodeIdx>,
    kind: Option<&str>,
    name_contains: Option<&str>,
    limit: usize,
    offset: usize,
) -> (Vec<Value>, usize) {
    let name_lower = name_contains.map(str::to_lowercase);
    let mut total = 0;
    let mut out = Vec::new();
    for idx in candidates {
        if !matches(doc, idx, kind, name_lower.as_deref()) {
            continue;
        }
        if total >= offset && out.len() < limit {
            out.push(brief(doc, idx));
        }
        total += 1;
    }
    (out, total)
}

pub fn list_nodes(
    doc: &Document,
    kind: Option<&str>,
    name_contains: Option<&str>,
    limit: usize,
    offset: usize,
) -> Value {
    let (nodes, total) = paginate(doc, doc.page_nodes(), kind, name_contains, limit, offset);
    json!({"nodes": nodes, "total": total, "limit": limit, "offset": offset})
}

pub fn list_nodes_by_page(
    doc: &Document,
    page: NodeIdx,
    kind: Option<&str>,
    name_contains: Option<&str>,
    limit: usize,
    offset: usize,
) -> Value {
    let (nodes, total) = paginate(doc, doc.descendants(page), kind, name_contains, limit, offset);
    json!({"page": page_json(doc, page), "nodes": nodes, "total": total, "limit": limit, "offset": offset})
}

// ---------------------------------------------------------------------------------------
// Structure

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

// ---------------------------------------------------------------------------------------
// Symbols

pub fn symbol_masters(doc: &Document, limit: usize, offset: usize) -> Value {
    let local = doc.page_nodes().filter(|&i| doc.node(i).class() == "symbolMaster");
    let foreign = doc.foreign_masters.iter().map(|f| f.root);
    let all: Vec<NodeIdx> = local.chain(foreign).collect();
    let masters: Vec<Value> = all
        .iter()
        .skip(offset)
        .take(limit)
        .map(|&i| {
            let node = doc.node(i);
            let mut v = json!({
                "id": id_value(doc, i),
                "name": node.name(),
                "symbolID": node.layer.symbol_id.clone().unwrap_or_default(),
                "layers": node.children.iter().map(|&c| id_value(doc, c)).collect::<Vec<_>>(),
            });
            if let Some(f) = doc.foreign_masters.iter().find(|f| f.root == i) {
                v["library"] = json!(f.library.clone().unwrap_or_else(|| "unknown".into()));
            }
            v
        })
        .collect();
    json!({"masters": masters, "total": all.len(), "limit": limit, "offset": offset})
}

pub fn symbol_master_by_symbol_id(doc: &Document, symbol_id: &str) -> QueryResult {
    let master = doc
        .master_for_symbol(symbol_id)
        .ok_or_else(|| format!("No symbol master with symbolID {symbol_id}. Use getSymbolMasters to list them."))?;
    let mut v = node_info(doc, master);
    if let Some(f) = doc.foreign_masters.iter().find(|f| f.root == master) {
        v["library"] = json!(f.library.clone().unwrap_or_else(|| "unknown".into()));
    }
    Ok(v)
}

pub fn symbol_instances(doc: &Document, symbol_id: Option<&str>, limit: usize, offset: usize) -> Value {
    let all: Vec<NodeIdx> = doc
        .page_nodes()
        .filter(|&i| {
            let n = doc.node(i);
            n.class() == "symbolInstance" && symbol_id.is_none_or(|s| n.layer.symbol_id.as_deref() == Some(s))
        })
        .collect();
    let instances: Vec<Value> = all
        .iter()
        .skip(offset)
        .take(limit)
        .map(|&i| {
            let node = doc.node(i);
            let sid = node.layer.symbol_id.clone().unwrap_or_default();
            let mut v = json!({
                "id": id_value(doc, i),
                "name": node.name(),
                "symbolID": sid,
                "overrides": overrides_json(doc, i),
            });
            if let Some(m) = doc.master_for_symbol(&sid) {
                v["masterName"] = json!(doc.node(m).name());
            }
            v
        })
        .collect();
    json!({"instances": instances, "total": all.len(), "limit": limit, "offset": offset})
}

pub fn symbol_instance_styles(doc: &Document, idx: NodeIdx) -> QueryResult {
    let node = doc.node(idx);
    if node.class() != "symbolInstance" {
        return Err(format!(
            "{} is a {}, not a symbolInstance",
            node.id_str().unwrap_or("node"),
            node.class()
        ));
    }
    let sid = node.layer.symbol_id.clone().unwrap_or_default();
    let mut v = json!({
        "instanceId": id_value(doc, idx),
        "symbolID": sid,
        "style": node_style(doc, idx).to_json(),
        "overrides": overrides_json(doc, idx),
    });
    if let Some(m) = doc.master_for_symbol(&sid) {
        let mut master = master_ref(doc, m);
        master["style"] = node_style(doc, m).to_json();
        v["master"] = master;
    } else {
        v["master"] = Value::Null;
    }
    Ok(v)
}

// ---------------------------------------------------------------------------------------
// Summaries

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum GroupBy {
    Type,
    Style,
    Position,
    Size,
}

#[derive(Deserialize)]
struct Toggle {
    #[serde(rename = "isEnabled", default = "yes")]
    is_enabled: bool,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct StyleCounts {
    fills: Vec<Toggle>,
    borders: Vec<Toggle>,
    shadows: Vec<Toggle>,
}

fn group_key(doc: &Document, idx: NodeIdx, by: GroupBy) -> String {
    let node = doc.node(idx);
    match by {
        GroupBy::Type => node.class().to_string(),
        GroupBy::Style => {
            if node.layer.style.is_none() {
                return "no-style".into();
            }
            let s: StyleCounts = style::parse_raw(&node.layer.style);
            let n = |v: &[Toggle]| v.iter().filter(|t| t.is_enabled).count();
            format!(
                "fills:{}-borders:{}-shadows:{}",
                n(&s.fills),
                n(&s.borders),
                n(&s.shadows)
            )
        }
        GroupBy::Position => match node.layer.frame {
            None => "no-position".into(),
            Some(f) => format!(
                "x:{}-y:{}",
                (f.x / 100.0).floor() * 100.0,
                (f.y / 100.0).floor() * 100.0
            ),
        },
        GroupBy::Size => match node.layer.frame {
            None => "no-size".into(),
            Some(f) if f.width < 50.0 && f.height < 50.0 => "small".into(),
            Some(f) if f.width < 200.0 && f.height < 200.0 => "medium".into(),
            Some(f) if f.width < 500.0 && f.height < 500.0 => "large".into(),
            Some(_) => "xlarge".into(),
        },
    }
}

#[derive(Default)]
struct Group {
    count: usize,
    samples: Vec<NodeIdx>,
    pages: Vec<NodeIdx>,
}

/// Groups in first-seen order, with a key index.
#[derive(Default)]
struct Groups {
    list: Vec<(String, Group)>,
    index: HashMap<String, usize>,
}

fn collect_groups(doc: &Document, root: NodeIdx, by: GroupBy, max_samples: usize, groups: &mut Groups) -> usize {
    let mut total = 0;
    for idx in doc.descendants(root) {
        total += 1;
        let key = group_key(doc, idx, by);
        let pos = match groups.index.get(&key) {
            Some(&p) => p,
            None => {
                groups.index.insert(key.clone(), groups.list.len());
                groups.list.push((key, Group::default()));
                groups.list.len() - 1
            }
        };
        let g = &mut groups.list[pos].1;
        g.count += 1;
        if g.samples.len() < max_samples {
            g.samples.push(idx);
        }
        if g.pages.last() != Some(&root) {
            g.pages.push(root);
        }
    }
    total
}

fn pct(count: usize, total: usize) -> f64 {
    if total == 0 {
        0.0
    } else {
        (count as f64 * 1000.0 / total as f64).round() / 10.0
    }
}

fn statistics(groups: &[(String, Group)], total: usize) -> Value {
    let mut sorted: Vec<&(String, Group)> = groups.iter().collect();
    sorted.sort_by_key(|(_, g)| std::cmp::Reverse(g.count));
    let entry = |(k, g): &&(String, Group)| json!({"key": k, "count": g.count, "percentage": pct(g.count, total)});
    json!({
        "totalGroups": groups.len(),
        "largestGroup": sorted.first().map(entry),
        "distribution": sorted.iter().take(5).map(entry).collect::<Vec<_>>(),
    })
}

fn groups_json(doc: &Document, groups: &[(String, Group)], with_pages: bool) -> Value {
    let mut out = Map::new();
    for (key, g) in groups {
        let mut v = json!({
            "count": g.count,
            "samples": g.samples.iter().map(|&i| brief(doc, i)).collect::<Vec<_>>(),
        });
        if with_pages {
            v["pages"] = Value::Array(g.pages.iter().map(|&p| id_value(doc, p)).collect());
        }
        out.insert(key.clone(), v);
    }
    Value::Object(out)
}

pub fn nodes_summary(
    doc: &Document,
    page: Option<NodeIdx>,
    by: GroupBy,
    include_stats: bool,
    max_samples: usize,
) -> Value {
    if let Some(page) = page {
        let mut groups = Groups::default();
        let total = collect_groups(doc, page, by, max_samples, &mut groups);
        let mut v = json!({
            "pageId": id_value(doc, page),
            "pageName": doc.node(page).name(),
            "totalNodes": total,
            "groups": groups_json(doc, &groups.list, false),
        });
        if include_stats {
            v["statistics"] = statistics(&groups.list, total);
        }
        return v;
    }
    let mut groups = Groups::default();
    let mut total = 0;
    let mut pages = Vec::new();
    for &p in &doc.pages {
        let mut page_groups = Groups::default();
        let count = collect_groups(doc, p, by, max_samples, &mut page_groups);
        total += count;
        let mut sorted: Vec<&(String, Group)> = page_groups.list.iter().collect();
        sorted.sort_by_key(|(_, g)| std::cmp::Reverse(g.count));
        pages.push(json!({
            "pageId": id_value(doc, p),
            "pageName": doc.node(p).name(),
            "nodeCount": count,
            "topGroups": sorted.iter().take(3).map(|(k, g)| json!({"key": k, "count": g.count})).collect::<Vec<_>>(),
        }));
        collect_groups(doc, p, by, max_samples, &mut groups);
    }
    let mut v = json!({
        "totalPages": doc.pages.len(),
        "totalNodes": total,
        "groups": groups_json(doc, &groups.list, true),
        "pages": pages,
    });
    if include_stats {
        v["statistics"] = statistics(&groups.list, total);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sketch::loader::load_config;

    fn doc() -> Document {
        load_config(&json!({"document": {"name": "T", "pages": [
            {"_class": "page", "do_objectID": "P1", "name": "Home", "layers": [
                {"_class": "artboard", "do_objectID": "A1", "name": "Screen", "frame": {"x": 0, "y": 0, "width": 375, "height": 800}, "layers": [
                    {"_class": "text", "do_objectID": "T1", "name": "Title", "frame": {"x": 10, "y": 20, "width": 100, "height": 20}},
                    {"_class": "rectangle", "do_objectID": "R1", "name": "Button", "fixedRadius": 8, "frame": {"x": 10, "y": 60, "width": 100, "height": 40}},
                    {"_class": "rectangle", "do_objectID": "R2", "name": "Button", "frame": {"x": 10, "y": 110, "width": 100, "height": 40}},
                    {"_class": "symbolInstance", "do_objectID": "I1", "name": "Icon", "symbolID": "S1",
                     "overrideValues": [{"overrideName": "X_stringValue", "value": "Hi"}]}
                ]},
                {"_class": "symbolMaster", "do_objectID": "M1", "name": "Icon master", "symbolID": "S1", "layers": []}
            ]},
            {"_class": "page", "do_objectID": "P2", "name": "Other", "layers": [
                {"_class": "rectangle", "do_objectID": "R3", "name": "Card"}
            ]}
        ]}}))
        .unwrap()
    }

    #[test]
    fn list_nodes_filters_and_paginates_with_real_totals() {
        let d = doc();
        let v = list_nodes(&d, Some("rectangle"), None, 1, 1);
        assert_eq!(v["total"], 3);
        assert_eq!(v["nodes"].as_array().unwrap().len(), 1);
        assert_eq!(v["nodes"][0]["id"], "R2");
        let v = list_nodes(&d, None, Some("BUTT"), 50, 0);
        assert_eq!(v["total"], 2);
    }

    #[test]
    fn list_nodes_by_page_counts_all_matches() {
        let d = doc();
        let v = list_nodes_by_page(&d, d.find("P1").unwrap(), Some("rectangle"), None, 1, 0);
        assert_eq!(v["total"], 2);
        assert_eq!(v["page"]["layerCount"], 6);
    }

    #[test]
    fn find_by_name_is_case_insensitive_substring_unless_exact() {
        let d = doc();
        assert_eq!(find_nodes_by_name(&d, "butt", false, 10)["total"], 2);
        assert_eq!(find_nodes_by_name(&d, "butt", true, 10)["total"], 0);
        let v = find_nodes_by_name(&d, "Title", true, 10);
        assert_eq!(v["nodes"][0]["path"], "Screen / Title");
    }

    #[test]
    fn page_structure_reports_child_count_at_depth_limit() {
        let d = doc();
        let v = page_structure(&d, d.find("P1").unwrap(), false, 1);
        let artboard = &v["children"][0];
        assert!(artboard.get("children").is_none());
        assert_eq!(artboard["childCount"], 4);
        let v = page_structure(&d, d.find("P1").unwrap(), false, 0);
        assert_eq!(v["childCount"], 2);
    }

    #[test]
    fn document_structure_budget_reports_real_totals() {
        let d = doc();
        let opts = DocumentStructureOptions {
            max_nodes_per_page: 3,
            max_depth: 3,
            ..Default::default()
        };
        let v = document_structure(&d, &opts);
        let page = &v["pages"][0];
        assert_eq!(page["truncated"], true);
        assert_eq!(page["nodesReturned"], 3);
        assert_eq!(page["nodesWithinMaxDepth"], 6);
        // Breadth first: both top-level layers are present.
        assert_eq!(page["children"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn document_structure_field_filters_and_grouping() {
        let d = doc();
        let opts = DocumentStructureOptions {
            max_nodes_per_page: 200,
            max_depth: 3,
            fields: Some(vec!["name".into(), "children".into()]),
            group_similar: true,
            ..Default::default()
        };
        let v = document_structure(&d, &opts);
        let screen = &v["pages"][0]["children"][0];
        assert!(screen.get("id").is_none());
        let kids = screen["children"].as_array().unwrap();
        assert_eq!(kids.len(), 3, "the two identical Buttons collapse");
        assert_eq!(kids[1]["count"], 2);
    }

    #[test]
    fn node_info_includes_shape_symbol_and_parent() {
        let d = doc();
        let r1 = node_info(&d, d.find("R1").unwrap());
        assert_eq!(r1["shape"]["cornerRadius"], 8.0);
        assert_eq!(r1["parentId"], "A1");
        let i1 = node_info(&d, d.find("I1").unwrap());
        assert_eq!(i1["symbol"]["master"]["id"], "M1");
        assert_eq!(i1["symbol"]["overrides"][0]["value"], "Hi");
    }

    #[test]
    fn symbol_tools() {
        let d = doc();
        assert_eq!(symbol_masters(&d, 10, 0)["total"], 1);
        assert_eq!(symbol_instances(&d, Some("S1"), 10, 0)["total"], 1);
        assert_eq!(symbol_instances(&d, Some("nope"), 10, 0)["total"], 0);
        assert!(symbol_master_by_symbol_id(&d, "S1").is_ok());
        assert!(symbol_instance_styles(&d, d.find("R1").unwrap()).is_err());
        let s = symbol_instance_styles(&d, d.find("I1").unwrap()).unwrap();
        assert_eq!(s["master"]["id"], "M1");
    }

    #[test]
    fn nodes_summary_groups_and_stats() {
        let d = doc();
        let v = nodes_summary(&d, None, GroupBy::Type, true, 1);
        assert_eq!(v["totalNodes"], 7);
        assert_eq!(v["groups"]["rectangle"]["count"], 3);
        assert_eq!(v["groups"]["rectangle"]["samples"].as_array().unwrap().len(), 1);
        assert_eq!(v["groups"]["rectangle"]["pages"], json!(["P1", "P2"]));
        assert_eq!(v["statistics"]["largestGroup"]["key"], "rectangle");
        assert_eq!(v["statistics"]["largestGroup"]["percentage"], 42.9);
        let v = nodes_summary(&d, d.find("P2"), GroupBy::Size, false, 5);
        assert_eq!(v["totalNodes"], 1);
        assert!(v.get("statistics").is_none());
    }
}
