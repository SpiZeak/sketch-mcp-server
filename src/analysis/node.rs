//! Node details: geometry, styles, images and symbol data.

use serde_json::{Map, Value, json};

use super::{id_value, layout, tokens};
use crate::sketch::document::{Document, NodeIdx, is_container, is_shape};
use crate::sketch::raw::ImageRef;
use crate::sketch::style::{self, Color, Style, TextInfo};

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
            v.insert("cornerRadius".into(), json!(r.iter().copied().fold(0.0, f64::max)));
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

pub(super) fn overrides_json(doc: &Document, idx: NodeIdx) -> Value {
    Value::Array(
        style::parse_overrides(&doc.node(idx).layer.override_values)
            .into_iter()
            .map(|o| json!({"overrideName": o.override_name, "value": o.value}))
            .collect(),
    )
}

pub(super) fn master_ref(doc: &Document, master: NodeIdx) -> Value {
    let mut v = json!({"id": id_value(doc, master), "name": doc.node(master).name()});
    if let Some(lib) = doc
        .foreign_masters
        .iter()
        .find(|f| f.root == master)
        .and_then(|f| f.library.as_ref())
    {
        v["library"] = json!(lib);
    }
    if let Some(variant) = tokens::variant_json(doc, master) {
        v["variant"] = variant;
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
        let mut v = json!({
            "symbolID": symbol_id,
            "includeBackgroundColorInExport": node.layer.include_background_color_in_export,
            "includeBackgroundColorInInstance": node.layer.include_background_color_in_instance,
        });
        if let Some(variant) = tokens::variant_json(doc, idx) {
            v["variant"] = variant;
        }
        v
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
    layout::layout_fields(doc, idx, &mut v);
    if let Some(shared) = tokens::shared_style_json(doc, idx) {
        v["sharedStyle"] = shared;
    }
    if is_container(class) || doc.is_page(idx) {
        v["children"] = Value::Array(node.children.iter().map(|&c| id_value(doc, c)).collect());
    }
    tokens::name_swatches(doc, &mut v);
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
