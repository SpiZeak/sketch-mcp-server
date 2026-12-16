//! Node details: geometry, styles, images and symbol data.

use serde_json::{Map, Value, json};

use super::content::ShownNode;
use super::{id_value, layout, not_found, tokens};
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

/// A layer's export presets, as `[{"format": "png", "scale": 2, "suffix": "@2x"}]`.
pub(crate) fn export_formats(layer: &crate::sketch::raw::Layer) -> Option<Value> {
    let options: Value = style::parse_raw(&layer.export_options);
    let formats: Vec<Value> = options["exportFormats"]
        .as_array()?
        .iter()
        .map(|f| {
            let mut e = json!({"format": f["fileFormat"], "scale": f["scale"]});
            if let Some(s) = f["name"].as_str().filter(|s| !s.is_empty()) {
                e["suffix"] = json!(s);
            }
            if let Some(size) = f["absoluteSize"].as_f64().filter(|s| *s > 0.0) {
                e["size"] = json!(size);
            }
            e
        })
        .collect();
    (!formats.is_empty()).then(|| Value::Array(formats))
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

/// A layout grid's columns and gutters, and a square grid's size, when they are turned on.
fn grid_fields(layer: &crate::sketch::raw::Layer, v: &mut Value) {
    let layout: Value = style::parse_raw(&layer.layout);
    if layout["isEnabled"].as_bool() == Some(true) {
        let mut g = json!({
            "columns": layout["numberOfColumns"],
            "columnWidth": layout["columnWidth"],
            "gutterWidth": layout["gutterWidth"],
            "offset": layout["horizontalOffset"],
            "totalWidth": layout["totalWidth"],
            "guttersOutside": layout["guttersOutside"],
        });
        if layout["drawHorizontal"].as_bool() == Some(true) {
            g["rowGutterHeight"] = layout["gutterHeight"].clone();
            g["rowHeightMultiplication"] = layout["rowHeightMultiplication"].clone();
        }
        v["layoutGrid"] = g;
    }
    let grid: Value = style::parse_raw(&layer.grid);
    if grid["isEnabled"].as_bool() == Some(true) {
        v["grid"] = json!({"size": grid["gridSize"], "thickLinesEvery": grid["thickGridTimes"]});
    }
}

/// Prototype data: a link to another screen, the start screen, layers fixed while the screen
/// scrolls, and a screen's preview size and scrolling setting.
fn prototype_fields(doc: &Document, idx: NodeIdx, v: &mut Value) {
    let layer = &doc.node(idx).layer;
    let mut p = Map::new();
    let flow: Value = style::parse_raw(&layer.flow);
    if let Some(dest) = flow["destinationArtboardID"].as_str() {
        let animation = match flow["animationType"].as_i64() {
            Some(0) => json!("none"),
            Some(1) => json!("slideFromLeft"),
            Some(2) => json!("slideFromRight"),
            Some(3) => json!("slideFromBottom"),
            Some(4) => json!("slideFromTop"),
            _ => flow["animationType"].clone(),
        };
        let mut link = json!({"animationType": animation});
        if dest == "back" {
            link["back"] = json!(true);
        } else if !dest.is_empty() {
            link["destinationId"] = json!(dest);
            if let Some(d) = doc.find(dest) {
                link["destinationName"] = json!(doc.node(d).name());
            }
        }
        if flow["maintainScrollPosition"].as_bool() == Some(true) {
            link["maintainScrollPosition"] = json!(true);
        }
        p.insert("link".into(), link);
    }
    for key in ["overlaySettings", "presentationStyle", "overlayBackgroundInteraction"] {
        if !flow[key].is_null() {
            p.insert(key.into(), flow[key].clone());
        }
    }
    if layer.is_flow_home {
        p.insert("flowStart".into(), json!(true));
    }
    if layer.is_fixed_to_viewport {
        p.insert("fixedToViewport".into(), json!(true));
    }
    let viewport: Value = style::parse_raw(&layer.prototype_viewport);
    if let Some((w, h)) = viewport["size"].as_str().and_then(crate::sketch::raw::parse_point) {
        p.insert(
            "viewport".into(),
            json!({"name": viewport["name"], "width": w, "height": h}),
        );
    }
    if let Some(scrolling) = layer.prototype_scrolling.filter(|s| *s != 0) {
        p.insert("scrolling".into(), json!(scrolling));
    }
    if let Some(area) = layer.prototype_scrolling_area.filter(|s| *s != 0) {
        p.insert("scrollingArea".into(), json!(area));
    }
    if let Some(presentation) = layer.presentation_style.filter(|s| *s != 0) {
        p.entry("presentationStyle".to_string()).or_insert(json!(presentation));
    }
    if let Some(interaction) = layer.overlay_background_interaction.filter(|s| *s != 0) {
        p.entry("overlayBackgroundInteraction".to_string())
            .or_insert(json!(interaction));
    }
    let overlay: Value = style::parse_raw(&layer.overlay_settings);
    if overlay.as_object().is_some_and(|o| o.keys().any(|k| k != "_class")) {
        p.entry("overlaySettings".to_string()).or_insert(overlay);
    }
    if !p.is_empty() {
        v["prototype"] = Value::Object(p);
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
    node_info_with(doc, idx, None)
}

/// Details of a layer as a symbol instance shows it: its overrides, effective style and
/// size, and whether the instance's overrides show it.
pub fn node_info_shown(doc: &Document, shown: &ShownNode) -> Value {
    node_info_with(doc, shown.idx, Some(shown))
}

/// Resolves either a plain node id or `<instanceId>/<layerId>` (a layer as an instance
/// shows it).
pub fn node_info_by_id(doc: &Document, id: &str) -> Result<Value, String> {
    if let Some(idx) = doc.find(id) {
        return Ok(node_info(doc, idx));
    }
    if id.contains('/') {
        let shown = super::content::shown_node_by_path(doc, id)?;
        return Ok(node_info_shown(doc, &shown));
    }
    Err(not_found(id))
}

fn node_info_with(doc: &Document, idx: NodeIdx, shown: Option<&ShownNode>) -> Value {
    let node = doc.node(idx);
    let class = node.class();
    let f = shown.map_or_else(|| node.frame(), ShownNode::display_frame);
    let style = match shown {
        Some(s) => s.ov.style_for(doc, idx),
        None => node_style(doc, idx),
    };
    let visible = shown.map_or(node.layer.is_visible, |s| s.is_visible(doc));
    let mut v = json!({
        "id": id_value(doc, idx),
        "name": node.name(),
        "type": class,
        "parentId": node.parent.map_or(Value::Null, |p| id_value(doc, p)),
        "position": {"x": f.x, "y": f.y},
        "size": {"width": f.width, "height": f.height},
        "rotation": node.layer.rotation,
        "isVisible": visible,
        "isLocked": node.layer.is_locked,
        "opacity": style.opacity(),
        "style": style.to_json(),
    });
    if node.layer.has_clipping_mask {
        v["isMask"] = json!(true);
        if node.layer.clipping_mask_mode == Some(1) {
            v["maskMode"] = json!("alpha");
        }
    }
    match class {
        "text" => {
            let mut text = match shown {
                Some(s) => s.ov.text_info(doc, idx, &style).to_json(),
                None => TextInfo::parse(&node.layer.attributed_string, &style).to_json(),
            };
            super::css::resolve_font_families(doc, &mut text);
            v["text"] = text;
        }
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
    grid_fields(&node.layer, &mut v);
    prototype_fields(doc, idx, &mut v);
    if let Some(exports) = export_formats(&node.layer) {
        v["exportFormats"] = exports;
    }
    if let Some(shared) = tokens::shared_style_json(doc, idx) {
        v["sharedStyle"] = shared;
    }
    if is_container(class) || doc.is_page(idx) {
        v["children"] = Value::Array(node.children.iter().rev().map(|&c| id_value(doc, c)).collect());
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
        match node_info_by_id(doc, id) {
            Ok(v) => nodes.push(v),
            Err(_) => missing.push(id.clone()),
        }
    }
    let mut v = json!({"nodes": nodes, "total": nodes.len(), "requested": ids.len()});
    if !missing.is_empty() {
        v["notFound"] = json!(missing);
    }
    v
}
