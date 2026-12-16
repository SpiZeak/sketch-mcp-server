//! Sketch 2025+ container data: what kind of container a group is, its stack layout, and
//! how a layer is sized and placed within its parent's stack.

use serde_json::{Map, Value, json};

use crate::sketch::document::{Document, NodeIdx};
use crate::sketch::raw::{FlexItem, GroupLayout, Layer, parse_point};
use crate::sketch::style;

/// What a group or symbol master is in Sketch 2025+ (`groupBehavior`): a plain `group`, a
/// `frame`, a `graphic`, a `variantSet` or a `section`. `None` for other layers and for
/// files older than Sketch 2025.
pub fn container_kind(layer: &Layer, class: &str) -> Option<&'static str> {
    if !matches!(class, "group" | "symbolMaster") {
        return None;
    }
    Some(match layer.group_behavior? {
        0 => "group",
        1 => "frame",
        2 => "graphic",
        3 => "variantSet",
        4 => "section",
        _ => return None,
    })
}

/// Whether a container clips its content, as Sketch draws it. `clippingBehavior` 1 clips and
/// 2 does not; with 0 (Sketch's default) or none, artboards, symbol masters and frames clip,
/// and groups, graphics, variant sets and sections do not.
pub fn clips_content(layer: &Layer, class: &str) -> bool {
    match layer.clipping_behavior {
        Some(1) => true,
        Some(2) => false,
        _ => matches!(class, "artboard" | "symbolMaster") || container_kind(layer, class) == Some("frame"),
    }
}

/// [`clips_content`] where it tells something: for frames, and wherever `clippingBehavior`
/// says so explicitly. `getNodeInfo` reports it, and CSS turns `true` into `overflow: hidden`.
pub fn reported_clipping(layer: &Layer, class: &str) -> Option<bool> {
    let frame = container_kind(layer, class) == Some("frame");
    (frame || matches!(layer.clipping_behavior, Some(1 | 2))).then(|| clips_content(layer, class))
}

/// The kind when it tells more than the type: frames, graphics, variant sets and sections.
pub fn distinct_kind(doc: &Document, idx: NodeIdx) -> Option<&'static str> {
    let node = doc.node(idx);
    container_kind(&node.layer, node.class()).filter(|k| *k != node.class())
}

fn sizing_name(v: i64) -> &'static str {
    match v {
        1 => "fit",
        2 => "fill",
        3 => "relative",
        _ => "fixed",
    }
}

fn pin_name(v: i64) -> &'static str {
    match (v & 1 != 0, v & 4 != 0) {
        (true, true) => "all",
        (true, false) => "min",
        (false, true) => "max",
        (false, false) => "none",
    }
}

fn size_pair(s: Option<&str>) -> Option<Value> {
    let (w, h) = parse_point(s?)?;
    (w > 0.0 || h > 0.0).then(|| json!({"width": w, "height": h}))
}

/// Layout fields for `getNodeInfo`: `kind`, `layout` (stacks), `sizing`, `minSize`,
/// `maxSize`, `layoutItem` and `clipsContent`, each only when the layer has it.
pub fn layout_fields(doc: &Document, idx: NodeIdx, out: &mut Value) {
    let node = doc.node(idx);
    let layer = &node.layer;
    if let Some(kind) = container_kind(layer, node.class()) {
        out["kind"] = json!(kind);
    }
    let layout: GroupLayout = style::parse_raw(&layer.group_layout);
    if layout.is_flex() {
        let justify = match layout.justify_content {
            1 => "center",
            2 => "end",
            3 => "space-between",
            _ => "start",
        };
        let align = match layout.align_items {
            1 => "center",
            2 => "end",
            3 => "stretch",
            _ => "start",
        };
        let mut v = json!({
            "type": "stack",
            "direction": if layout.flex_direction == 0 { "horizontal" } else { "vertical" },
            "gap": layout.all_gutters_gap,
            "justify": justify,
            "align": align,
            "padding": {"top": layer.top_padding, "right": layer.right_padding, "bottom": layer.bottom_padding, "left": layer.left_padding},
        });
        if layout.wrapping_enabled {
            v["wrap"] = json!(true);
            v["crossGap"] = json!(layout.cross_axis_gutter_gap);
        }
        out["layout"] = v;
    }
    if layer.horizontal_sizing.is_some() || layer.vertical_sizing.is_some() {
        out["sizing"] = json!({
            "horizontal": sizing_name(layer.horizontal_sizing.unwrap_or(0)),
            "vertical": sizing_name(layer.vertical_sizing.unwrap_or(0)),
        });
    }
    if layer.horizontal_pins.is_some() || layer.vertical_pins.is_some() {
        out["pins"] = json!({
            "horizontal": pin_name(layer.horizontal_pins.unwrap_or(0)),
            "vertical": pin_name(layer.vertical_pins.unwrap_or(0)),
        });
    }
    if let Some((w, h)) = layer.percentage_size.as_deref().and_then(parse_point)
        && (w != 0.0 || h != 0.0)
    {
        out["percentageSize"] = json!({"width": w, "height": h});
    }
    if layer.has_explicit_constraints == Some(true) {
        out["hasExplicitConstraints"] = json!(true);
    }
    if let Some(v) = size_pair(layer.min_size.as_deref()) {
        out["minSize"] = v;
    }
    if let Some(v) = size_pair(layer.max_size.as_deref()) {
        out["maxSize"] = v;
    }
    let item: FlexItem = style::parse_raw(&layer.flex_item);
    if item.ignore_layout || item.preserve_space_when_hidden {
        let mut v = Map::new();
        if item.ignore_layout {
            v.insert("ignoresLayout".into(), json!(true));
        }
        if item.preserve_space_when_hidden {
            v.insert("keepsSpaceWhenHidden".into(), json!(true));
        }
        out["layoutItem"] = Value::Object(v);
    }
    if let Some(clips) = reported_clipping(layer, node.class()) {
        out["clipsContent"] = json!(clips);
    }
}
