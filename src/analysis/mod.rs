//! Read-only queries over a loaded [`Document`], producing the JSON returned by tools.

pub(crate) mod content;
mod css;
mod layout;
mod node;
mod structure;
mod summary;
mod symbols;
mod tokens;

use serde_json::{Value, json};

use crate::sketch::document::{Document, NodeIdx};

pub use content::find_nodes_by_text;
pub use css::{component_spec, css_name, node_css, tokens_css};
pub use layout::clips_content;
pub use node::{
    background_color, corner_radii, multiple_node_info, node_info, node_info_by_id, node_position, node_style,
};
pub use structure::{DocumentStructureOptions, StructureOptions, document_structure, page_structure};
pub use summary::{GroupBy, nodes_summary};
pub use symbols::{symbol_instance_styles, symbol_instances, symbol_master_by_symbol_id, symbol_masters};
pub use tokens::{TokenKind, design_tokens};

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

/// `id`, `name` and `type` (the Sketch `_class`), plus `kind` for Sketch 2025+ frames,
/// graphics, variant sets and sections, which are all `group`s or `symbolMaster`s.
fn brief(doc: &Document, idx: NodeIdx) -> Value {
    let n = doc.node(idx);
    let mut v = json!({"id": id_value(doc, idx), "name": n.name(), "type": n.class()});
    if let Some(kind) = layout::distinct_kind(doc, idx) {
        v["kind"] = json!(kind);
    }
    v
}

/// A type filter matches the Sketch `_class` or the container kind (`frame`, `graphic`, ...).
fn matches(doc: &Document, idx: NodeIdx, kind: Option<&str>, name_lower: Option<&str>) -> bool {
    let n = doc.node(idx);
    kind.is_none_or(|k| n.class() == k || layout::container_kind(&n.layer, n.class()) == Some(k))
        && name_lower.is_none_or(|q| n.name().to_lowercase().contains(q))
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
    let tokens = &doc.tokens;
    if !tokens.swatches.is_empty() || !tokens.styles.is_empty() {
        let count = |kind| tokens.styles.iter().filter(|s| s.kind == kind).count();
        v["designTokens"] = json!({
            "swatches": tokens.swatches.len(),
            "textStyles": count(crate::sketch::tokens::StyleKind::Text),
            "layerStyles": count(crate::sketch::tokens::StyleKind::Layer),
        });
    }
    if doc.duplicate_ids > 0 {
        v["duplicateIds"] = json!(doc.duplicate_ids);
    }
    v
}

pub fn list_pages(doc: &Document) -> Value {
    Value::Array(doc.pages.iter().map(|&p| page_json(doc, p)).collect())
}

pub fn find_nodes_by_name(doc: &Document, name: &str, exact: bool, limit: usize, offset: usize) -> Value {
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
        .skip(offset)
        .take(limit)
        .map(|&i| {
            let mut v = brief(doc, i);
            v["path"] = json!(doc.path_string(i));
            v
        })
        .collect();
    json!({"nodes": nodes, "total": hits.len(), "limit": limit, "offset": offset})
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
        assert_eq!(find_nodes_by_name(&d, "butt", false, 10, 0)["total"], 2);
        assert_eq!(find_nodes_by_name(&d, "butt", true, 10, 0)["total"], 0);
        let v = find_nodes_by_name(&d, "Title", true, 10, 0);
        assert_eq!(v["nodes"][0]["path"], "Screen / Title");
    }

    #[test]
    fn page_structure_reports_child_count_at_depth_limit() {
        let d = doc();
        let opts = |max_depth| StructureOptions {
            max_depth,
            max_nodes: 500,
            ..Default::default()
        };
        let v = page_structure(&d, d.find("P1").unwrap(), &opts(1));
        // Layer-list order: the topmost layer (last in Sketch's array) first.
        let ids: Vec<&str> = v["children"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["M1", "A1"]);
        let artboard = &v["children"][1];
        assert!(artboard.get("children").is_none());
        assert_eq!(artboard["childCount"], 4);
        let v = page_structure(&d, d.find("P1").unwrap(), &opts(0));
        assert_eq!(v["childCount"], 2);
    }

    #[test]
    fn document_structure_budget_reports_real_totals() {
        let d = doc();
        let opts = DocumentStructureOptions {
            structure: StructureOptions {
                max_nodes: 3,
                max_depth: 3,
                ..Default::default()
            },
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
            structure: StructureOptions {
                max_nodes: 200,
                max_depth: 3,
                // `children` is kept without being listed.
                fields: Some(vec!["name".into()]),
                group_similar: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let v = document_structure(&d, &opts);
        let screen = v["pages"][0]["children"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "Screen")
            .unwrap();
        assert!(screen.get("id").is_none());
        let kids = screen["children"].as_array().unwrap();
        assert_eq!(kids.len(), 3, "the two identical Buttons collapse");
        assert_eq!(kids[1]["count"], 2);
    }

    #[test]
    fn find_by_name_pages_with_offset() {
        let d = doc();
        let first = find_nodes_by_name(&d, "butt", false, 1, 0);
        let second = find_nodes_by_name(&d, "butt", false, 1, 1);
        assert_eq!(first["total"], 2);
        assert_ne!(first["nodes"][0]["id"], second["nodes"][0]["id"]);
        assert_eq!(
            find_nodes_by_name(&d, "butt", false, 1, 2)["nodes"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
    }

    #[test]
    fn page_structure_budget_and_fields() {
        let d = doc();
        let opts = StructureOptions {
            max_depth: 5,
            max_nodes: 2,
            ..Default::default()
        };
        let v = page_structure(&d, d.find("P1").unwrap(), &opts);
        assert_eq!(v["truncated"], true);
        assert_eq!(v["nodesReturned"], 2);
        assert_eq!(v["nodesWithinMaxDepth"], 6);
        // Naming position in `fields` includes it; children stay.
        let opts = StructureOptions {
            max_depth: 5,
            max_nodes: 100,
            fields: Some(vec!["name".into(), "position".into()]),
            ..Default::default()
        };
        let v = page_structure(&d, d.find("A1").unwrap(), &opts);
        let title = v["children"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "Title")
            .unwrap();
        assert_eq!(title["position"]["x"], 10.0);
        assert!(title.get("id").is_none());
    }

    #[test]
    fn node_info_reports_grids_prototypes_exports_and_mask_mode() {
        let d = load_config(&json!({"document": {"pages": [
            {"_class": "page", "do_objectID": "P", "layers": [
                {"_class": "artboard", "do_objectID": "A", "name": "Home", "isFlowHome": true,
                 "frame": {"x": 0, "y": 0, "width": 390, "height": 2000},
                 "prototypeScrolling": 2,
                 "prototypeViewport": {"_class": "MSImmutablePrototypeViewport", "name": "Custom", "size": "{390, 844}"},
                 "layout": {"_class": "layoutGrid", "isEnabled": true, "numberOfColumns": 4, "columnWidth": 77.5,
                            "gutterWidth": 16, "horizontalOffset": 16, "totalWidth": 358, "guttersOutside": false},
                 "layers": [
                    {"_class": "rectangle", "do_objectID": "Bar", "name": "Bar", "isFixedToViewport": true,
                     "frame": {"x": 0, "y": 0, "width": 390, "height": 60},
                     "flow": {"_class": "MSImmutableFlowConnection", "destinationArtboardID": "B", "animationType": 0},
                     "exportOptions": {"exportFormats": [{"fileFormat": "png", "scale": 2, "name": "@2x"}]}},
                    {"_class": "rectangle", "do_objectID": "Mask", "name": "Fade", "hasClippingMask": true, "clippingMaskMode": 1,
                     "frame": {"x": 0, "y": 0, "width": 10, "height": 10}}
                 ]},
                {"_class": "artboard", "do_objectID": "B", "name": "Detail", "frame": {"x": 500, "y": 0, "width": 390, "height": 844}}
            ]}
        ]}}))
        .unwrap();
        let home = node_info(&d, d.find("A").unwrap());
        assert_eq!(home["layoutGrid"]["columns"], 4);
        assert_eq!(home["layoutGrid"]["gutterWidth"], 16);
        assert_eq!(home["prototype"]["flowStart"], true);
        assert_eq!(
            home["prototype"]["viewport"],
            json!({"name": "Custom", "width": 390.0, "height": 844.0})
        );
        assert_eq!(home["prototype"]["scrolling"], 2);
        let bar = node_info(&d, d.find("Bar").unwrap());
        assert_eq!(bar["prototype"]["fixedToViewport"], true);
        assert_eq!(bar["prototype"]["link"]["destinationName"], "Detail");
        assert_eq!(
            bar["exportFormats"],
            json!([{"format": "png", "scale": 2, "suffix": "@2x"}])
        );
        assert_eq!(node_info(&d, d.find("Mask").unwrap())["maskMode"], "alpha");
        let css = node_css(&d, d.find("A").unwrap(), 2, 10, false)["css"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(
            css.contains("layout grid: 4 columns of 77.5px, 16px gutters, 16px margins"),
            "{css}"
        );
        assert!(css.contains("position: fixed or sticky"), "{css}");
    }

    #[test]
    fn prototype_overlay_and_scrolling_fields_are_reported() {
        let d = load_config(
            &json!({"document": {"pages": [{"_class": "page", "do_objectID": "P", "layers": [
                {"_class": "artboard", "do_objectID": "A", "name": "Screen",
                 "frame": {"x": 0, "y": 0, "width": 390, "height": 844},
                 "prototypeScrolling": 2, "prototypeScrollingArea": 3,
                 "presentationStyle": 2, "overlayBackgroundInteraction": 1,
                 "overlaySettings": {"_class": "MSImmutableOverlaySettings", "hasBackground": true},
                 "layers": [
                    {"_class": "rectangle", "do_objectID": "L", "name": "Link",
                     "frame": {"x": 0, "y": 0, "width": 10, "height": 10},
                     "flow": {"_class": "MSImmutableFlowConnection", "destinationArtboardID": "B",
                              "animationType": 2, "maintainScrollPosition": true}},
                    {"_class": "rectangle", "do_objectID": "Z", "name": "Zero defaults",
                     "frame": {"x": 0, "y": 0, "width": 10, "height": 10},
                     "presentationStyle": 0, "overlayBackgroundInteraction": 0,
                     "overlaySettings": {"_class": "MSImmutableOverlaySettings"}}
                 ]},
                {"_class": "artboard", "do_objectID": "B", "name": "Other",
                 "frame": {"x": 500, "y": 0, "width": 390, "height": 844}}
            ]}]}}),
        )
        .unwrap();
        let screen = node_info(&d, d.find("A").unwrap());
        let p = &screen["prototype"];
        assert_eq!(p["scrolling"], 2, "{p}");
        assert_eq!(p["scrollingArea"], 3, "{p}");
        assert_eq!(p["presentationStyle"], 2, "{p}");
        assert_eq!(p["overlayBackgroundInteraction"], 1, "{p}");
        assert_eq!(p["overlaySettings"]["hasBackground"], true, "{p}");
        let link = node_info(&d, d.find("L").unwrap());
        assert_eq!(link["prototype"]["link"]["animationType"], "slideFromRight", "{link}");
        assert_eq!(link["prototype"]["link"]["maintainScrollPosition"], true, "{link}");
        assert!(
            node_info(&d, d.find("Z").unwrap()).get("prototype").is_none(),
            "zero defaults stay out of the output"
        );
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

    #[test]
    fn pins_and_relative_sizing_are_reported_and_become_css() {
        let d = load_config(&json!({"document": {"pages": [
            {"_class": "page", "do_objectID": "P", "layers": [
                {"_class": "artboard", "do_objectID": "A", "name": "Screen",
                 "frame": {"x": 0, "y": 0, "width": 200, "height": 100}, "layers": [
                    {"_class": "rectangle", "do_objectID": "Stretch", "name": "Stretch",
                     "horizontalPins": 5, "verticalPins": 5, "horizontalSizing": 0, "verticalSizing": 0,
                     "frame": {"x": 10, "y": 10, "width": 80, "height": 20},
                     "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": {"red": 1, "alpha": 1}}]}},
                    {"_class": "rectangle", "do_objectID": "Relative", "name": "Relative",
                     "horizontalPins": 0, "verticalPins": 4, "horizontalSizing": 3, "verticalSizing": 0,
                     "percentageSize": "{0.5, 0.25}",
                     "frame": {"x": 20, "y": 30, "width": 100, "height": 25}}
                 ]}
            ]}
        ]}}))
        .unwrap();
        let rel = node_info(&d, d.find("Relative").unwrap());
        assert_eq!(rel["pins"], json!({"horizontal": "none", "vertical": "max"}));
        assert_eq!(rel["sizing"], json!({"horizontal": "relative", "vertical": "fixed"}));
        assert_eq!(rel["percentageSize"], json!({"width": 0.5, "height": 0.25}));
        let stretch = node_info(&d, d.find("Stretch").unwrap());
        assert_eq!(stretch["pins"], json!({"horizontal": "all", "vertical": "all"}));

        let css = node_css(&d, d.find("A").unwrap(), 1, 10, false)["css"]
            .as_str()
            .unwrap()
            .to_string();
        let rule = |name: &str| {
            let start = css.find(&format!(".{name} {{")).unwrap();
            let end = start + css[start..].find('}').unwrap();
            css[start..end].to_string()
        };
        let stretch = rule("stretch");
        assert!(
            stretch.contains("left: 10px") && stretch.contains("right: 110px"),
            "{stretch}"
        );
        assert!(
            stretch.contains("top: 10px") && stretch.contains("bottom: 70px"),
            "{stretch}"
        );
        assert!(!stretch.contains("width:") && !stretch.contains("height:"), "{stretch}");
        let rel = rule("relative");
        assert!(rel.contains("width: 50%"), "{rel}");
        assert!(rel.contains("left: 10%"), "{rel}");
        assert!(rel.contains("bottom: 45px"), "{rel}");
        assert!(rel.contains("height: 25px"), "{rel}");
    }

    #[test]
    fn style_extras_are_reported_and_become_css() {
        let d = load_config(&json!({"document": {"pages": [
            {"_class": "page", "do_objectID": "P", "layers": [
                {"_class": "artboard", "do_objectID": "A", "name": "Screen",
                 "frame": {"x": 0, "y": 0, "width": 100, "height": 100}, "layers": [
                    {"_class": "rectangle", "do_objectID": "Mix", "name": "Mix",
                     "frame": {"x": 0, "y": 0, "width": 10, "height": 10},
                     "style": {"contextSettings": {"blendMode": 2, "opacity": 1},
                               "colorControls": {"isEnabled": true, "hue": 90, "saturation": 0.5, "brightness": 0.1, "contrast": 1.2}}},
                    {"_class": "shapePath", "do_objectID": "Line", "name": "Line",
                     "frame": {"x": 0, "y": 20, "width": 10, "height": 10},
                     "style": {"startMarkerType": 1, "endMarkerType": 2, "miterLimit": 5,
                               "borders": [{"isEnabled": true, "thickness": 1}]}},
                    {"_class": "text", "do_objectID": "Label", "name": "Label",
                     "frame": {"x": 0, "y": 40, "width": 100, "height": 30},
                     "attributedString": {"string": "Hi", "attributes": [{"location": 0, "length": 2, "attributes": {
                         "textStyleVerticalAlignmentKey": 1}}]}}
                 ]}
            ]}
        ]}}))
        .unwrap();
        let mix = node_info(&d, d.find("Mix").unwrap());
        assert_eq!(mix["style"]["blendMode"], "multiply");
        assert_eq!(
            mix["style"]["colorControls"],
            json!({"hue": 90.0, "saturation": 0.5, "brightness": 0.1, "contrast": 1.2})
        );
        let line = node_info(&d, d.find("Line").unwrap());
        assert_eq!(line["style"]["startMarker"], "openArrow");
        assert_eq!(line["style"]["endMarker"], "filledArrow");
        assert_eq!(line["style"]["miterLimit"], 5.0);
        let label = node_info(&d, d.find("Label").unwrap());
        assert_eq!(label["text"]["verticalAlignment"], "center");

        let css = node_css(&d, d.find("A").unwrap(), 1, 10, false)["css"]
            .as_str()
            .unwrap()
            .to_string();
        let rule = |name: &str| {
            let start = css.find(&format!(".{name} {{")).unwrap();
            let end = start + css[start..].find('}').unwrap();
            css[start..end].to_string()
        };
        let mix = rule("mix");
        assert!(mix.contains("mix-blend-mode: multiply"), "{mix}");
        assert!(
            mix.contains("filter: hue-rotate(90deg) saturate(0.5) brightness(1.1) contrast(1.2)"),
            "{mix}"
        );
        let label = rule("label");
        assert!(label.contains("display: flex"), "{label}");
        assert!(label.contains("justify-content: center"), "{label}");
    }

    #[test]
    fn blur_types_and_angular_gradients_become_css() {
        let d = load_config(&json!({"document": {"pages": [
            {"_class": "page", "do_objectID": "P", "layers": [
                {"_class": "artboard", "do_objectID": "A", "name": "Screen",
                 "frame": {"x": 0, "y": 0, "width": 100, "height": 100}, "layers": [
                    {"_class": "rectangle", "do_objectID": "Bg", "name": "Frosted",
                     "frame": {"x": 0, "y": 0, "width": 50, "height": 50},
                     "style": {"blurs": [{"isEnabled": true, "type": 3, "radius": 8, "saturation": 0.5}]}},
                    {"_class": "rectangle", "do_objectID": "Motion", "name": "Streak",
                     "frame": {"x": 0, "y": 60, "width": 50, "height": 20},
                     "style": {"blurs": [{"isEnabled": true, "type": 1, "radius": 10, "motionAngle": 45}]}},
                    {"_class": "rectangle", "do_objectID": "Wheel", "name": "Wheel",
                     "frame": {"x": 0, "y": 0, "width": 100, "height": 100},
                     "style": {"fills": [{"isEnabled": true, "fillType": 1, "gradient": {
                         "gradientType": 2, "from": "{0.5, 0.5}", "to": "{1, 0.5}",
                         "stops": [{"position": 0, "color": {"red": 1, "alpha": 1}},
                                   {"position": 1, "color": {"blue": 1, "alpha": 1}}]}}]}}
                 ]}
            ]}
        ]}}))
        .unwrap();
        let css = node_css(&d, d.find("A").unwrap(), 1, 10, false)["css"]
            .as_str()
            .unwrap()
            .to_string();
        let rule = |class: &str| {
            let start = css.find(&format!(".{class} {{")).unwrap();
            let end = start + css[start..].find('}').unwrap();
            css[start..end].to_string()
        };
        let frosted = rule("frosted");
        assert!(
            frosted.contains("backdrop-filter: blur(4px) saturate(0.5)"),
            "{frosted}"
        );
        let streak = rule("streak");
        assert!(streak.contains("filter: blur(5px)"), "{streak}");
        assert!(
            css.contains("motion blur approximated as a uniform blur (angle 45 deg)"),
            "{css}"
        );
        let wheel = rule("wheel");
        assert!(wheel.contains("conic-gradient(from 90deg at 50% 50%,"), "{wheel}");
        let motion = node_info(&d, d.find("Motion").unwrap());
        assert_eq!(motion["style"]["blur"]["motionAngle"], 45.0);
        let frosted_info = node_info(&d, d.find("Bg").unwrap());
        assert_eq!(frosted_info["style"]["blur"]["saturation"], 0.5);
    }
}
