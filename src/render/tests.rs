//! Renderer tests: SVG output for small documents built from JSON.

use super::*;
use crate::sketch::loader::load_config;
use serde_json::json;

fn doc() -> Document {
    load_config(&json!({"document": {"pages": [
        {"_class": "page", "do_objectID": "P", "name": "Page", "layers": [
            {"_class": "artboard", "do_objectID": "A", "name": "Screen", "hasBackgroundColor": true,
             "backgroundColor": {"red": 0.9, "green": 0.9, "blue": 0.9, "alpha": 1},
             "frame": {"x": 0, "y": 0, "width": 200, "height": 100}, "layers": [
                {"_class": "rectangle", "do_objectID": "R", "name": "Box", "fixedRadius": 4,
                 "frame": {"x": 10, "y": 20, "width": 50, "height": 30},
                 "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": {"red": 1, "green": 0, "blue": 0, "alpha": 1}}],
                           "borders": [{"isEnabled": true, "thickness": 2, "position": 1, "color": {"red": 0, "green": 0, "blue": 1, "alpha": 1}}],
                           "shadows": [{"isEnabled": true, "blurRadius": 4, "offsetY": 2, "color": {"alpha": 0.5}}]}},
                {"_class": "text", "do_objectID": "T", "name": "Hello <b>", "textBehaviour": 0,
                 "frame": {"x": 10, "y": 60, "width": 100, "height": 20},
                 "attributedString": {"string": "Hello & <world>", "attributes": [
                    {"location": 0, "length": 15, "attributes": {
                        "MSAttributedStringFontAttribute": {"attributes": {"name": "Helvetica-Bold", "size": 14}},
                        "MSAttributedStringColorAttribute": {"red": 0, "green": 0, "blue": 0, "alpha": 1}}}]}},
                {"_class": "symbolInstance", "do_objectID": "I", "name": "Btn", "symbolID": "S",
                 "frame": {"x": 100, "y": 10, "width": 80, "height": 20},
                 "overrideValues": [{"overrideName": "MT_stringValue", "value": "Overridden"}]},
                {"_class": "bitmap", "do_objectID": "B", "name": "Photo", "image": {"_ref": "images/missing.png"},
                 "frame": {"x": 0, "y": 0, "width": 10, "height": 10}}
            ]},
            {"_class": "symbolMaster", "do_objectID": "M", "name": "Button", "symbolID": "S",
             "frame": {"x": 400, "y": 0, "width": 40, "height": 20}, "layers": [
                {"_class": "text", "do_objectID": "MT", "name": "Label", "frame": {"x": 0, "y": 0, "width": 40, "height": 20},
                 "attributedString": {"string": "Label"}}
             ]}
        ]}
    ]}}))
    .unwrap()
}

fn svg(d: &Document, id: &str) -> String {
    let opts = RenderOptions {
        format: Format::Svg,
        scale: 1.0,
        max_size: 1000,
    };
    render(d, d.find(id).unwrap(), &opts).unwrap().svg
}

#[test]
fn artboard_svg_places_children_and_escapes_text() {
    let d = doc();
    let s = svg(&d, "A");
    assert!(s.contains(r##"fill="#e6e6e6""##), "background: {s}");
    assert!(s.contains(r#"transform="translate(10 20)""#), "child offset: {s}");
    assert!(s.contains("Hello &amp; &lt;world&gt;"));
    assert!(s.contains(r#"font-weight="700""#));
    assert!(s.contains("<feOffset"), "shadow filter");
    assert!(s.contains("Overridden"), "symbol text override");
    assert!(!s.contains(">Label<"), "override replaces master text");
    assert!(s.contains(r##"fill="#d9d9d9""##), "image placeholder in SVG mode");
}

#[test]
fn masters_without_background_export_transparent() {
    let d = doc();
    let s = svg(&d, "M");
    assert!(!s.contains("<rect"), "no implicit white background: {s}");
    assert!(s.contains(">Label<"));
}

fn color(r: f64, g: f64, b: f64) -> serde_json::Value {
    json!({"red": r, "green": g, "blue": b, "alpha": 1})
}

fn page(layers: serde_json::Value) -> Document {
    load_config(&json!({"document": {"pages": [
        {"_class": "page", "do_objectID": "P", "name": "Page", "layers": layers}
    ]}}))
    .unwrap()
}

/// The `translate()` of the last transform before `marker` in `s`.
fn offset_after(s: &str, marker: &str) -> Option<(f64, f64)> {
    let start = s.find(marker)?;
    let before = &s[..start];
    let t = before.rfind("translate(")?;
    let inner = &before[t + "translate(".len()..];
    let end = inner.find(')')?;
    let mut parts = inner[..end].split(' ').map(|p| p.parse::<f64>().unwrap_or(0.0));
    Some((parts.next()?, parts.next().unwrap_or(0.0)))
}

#[test]
fn stacks_are_laid_out_again_inside_instances() {
    // A horizontal button stack: padding 16, gap 8, centred, with a hidden icon that
    // comes first (it is the topmost layer, so last in `layers`).
    let text = |id: &str, s: &str, w: f64| {
        json!({"_class": "text", "do_objectID": id, "name": id, "horizontalSizing": 1, "verticalSizing": 1,
               "textBehaviour": 0, "frame": {"x": 16, "y": 10, "width": w, "height": 20},
               "attributedString": {"string": s, "attributes": [{"location": 0, "length": s.len(), "attributes": {
                   "MSAttributedStringFontAttribute": {"attributes": {"name": "NoSuchFont", "size": 10}},
                   "paragraphStyle": {"maximumLineHeight": 20}}}]}})
    };
    let d = page(json!([
        {"_class": "symbolMaster", "do_objectID": "M", "name": "Button", "symbolID": "S", "groupBehavior": 1,
         "horizontalSizing": 1, "verticalSizing": 1, "leftPadding": 16, "rightPadding": 16, "topPadding": 10, "bottomPadding": 10,
         "groupLayout": {"_class": "MSImmutableFlexGroupLayout", "flexDirection": 0, "justifyContent": 1, "alignItems": 1, "allGuttersGap": 8},
         "frame": {"x": 0, "y": 0, "width": 76, "height": 40},
         "layers": [
            text("L", "Go go", 44.0),
            {"_class": "rectangle", "do_objectID": "ICON", "name": "Icon", "isVisible": false,
             "frame": {"x": 0, "y": 0, "width": 20, "height": 20},
             "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": color(0.0, 1.0, 0.0)}]}}
         ]},
        {"_class": "symbolInstance", "do_objectID": "I", "name": "With icon", "symbolID": "S",
         "frame": {"x": 0, "y": 100, "width": 104, "height": 40},
         "overrideValues": [{"overrideName": "ICON_isVisible", "value": 1}]},
        {"_class": "symbolInstance", "do_objectID": "W", "name": "Wider", "symbolID": "S",
         "frame": {"x": 0, "y": 200, "width": 200, "height": 40}}
    ]));

    // Shown icon: placed first at the padding, the label follows after the gap.
    let s = svg(&d, "I");
    assert!(s.contains(r##"fill="#00ff00""##), "override shows the icon: {s}");
    assert_eq!(offset_after(&s, r##"fill="#00ff00""##), Some((16.0, 10.0)), "{s}");
    assert_eq!(offset_after(&s, "<text"), Some((44.0, 10.0)), "{s}");

    // A wider instance keeps the label centred instead of stretching it.
    let s = svg(&d, "W");
    assert!(!s.contains(r##"fill="#00ff00""##), "hidden by default");
    assert_eq!(offset_after(&s, "<text"), Some((78.0, 10.0)), "{s}");

    // The master on its own keeps the positions Sketch saved.
    assert_eq!(offset_after(&svg(&d, "M"), "<text"), Some((16.0, 10.0)));
}

#[test]
fn tints_and_colour_overrides() {
    let d = page(json!([
        {"_class": "symbolMaster", "do_objectID": "M", "name": "Icon", "symbolID": "S", "groupBehavior": 2,
         "frame": {"x": 0, "y": 0, "width": 20, "height": 20},
         "style": {"fills": [{"isEnabled": true, "fillType": 0, "layeringType": 1, "color": color(0.0, 0.0, 0.5)}]},
         "layers": [{"_class": "oval", "do_objectID": "O", "frame": {"x": 0, "y": 0, "width": 20, "height": 20},
                     "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": color(0.0, 1.0, 0.0)}],
                               "borders": [{"isEnabled": true, "thickness": 1, "color": color(0.0, 1.0, 0.0)}]}}]},
        {"_class": "symbolInstance", "do_objectID": "I", "name": "Default", "symbolID": "S",
         "frame": {"x": 0, "y": 100, "width": 20, "height": 20}},
        {"_class": "symbolInstance", "do_objectID": "W", "name": "White", "symbolID": "S",
         "frame": {"x": 0, "y": 200, "width": 20, "height": 20},
         "overrideValues": [{"overrideName": "W_fillColor", "value": color(1.0, 1.0, 1.0)},
                            {"overrideName": "O_color:border-0", "value": color(1.0, 0.0, 0.0)}]},
        {"_class": "group", "do_objectID": "LEGACY", "name": "Old tinted group",
         "frame": {"x": 0, "y": 300, "width": 20, "height": 20},
         "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": color(0.5, 0.0, 0.0)}]},
         "layers": [{"_class": "oval", "do_objectID": "LO", "frame": {"x": 0, "y": 0, "width": 20, "height": 20},
                     "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": color(0.0, 1.0, 0.0)}]}}]},
        {"_class": "group", "do_objectID": "PANEL", "name": "Panel", "groupBehavior": 0,
         "frame": {"x": 0, "y": 400, "width": 20, "height": 20},
         "style": {"fills": [{"isEnabled": true, "fillType": 0, "layeringType": 0, "color": color(0.5, 0.0, 0.0)}]},
         "layers": [{"_class": "oval", "do_objectID": "PO", "frame": {"x": 0, "y": 0, "width": 20, "height": 20}}]}
    ]));
    assert!(svg(&d, "I").contains(r##"flood-color="#000080""##), "master tint");
    let white = svg(&d, "W");
    assert!(
        white.contains(r##"flood-color="#ffffff""##),
        "instance's own tint override: {white}"
    );
    assert!(
        white.contains(r##"stroke="#ff0000""##),
        "border colour override: {white}"
    );
    let legacy = svg(&d, "LEGACY");
    assert!(
        legacy.contains(r##"flood-color="#800000""##),
        "pre-2025 group fill is a tint: {legacy}"
    );
    assert!(!legacy.contains(r##"fill="#800000""##));
    let panel = svg(&d, "PANEL");
    assert!(
        panel.contains(r##"fill="#800000""##),
        "a plain group's fill is a background: {panel}"
    );
    assert!(!panel.contains("flood-color"));
}

#[test]
fn text_overrides_and_scaled_shape_groups() {
    let d = page(json!([
        {"_class": "symbolMaster", "do_objectID": "M", "name": "Logo", "symbolID": "S",
         "frame": {"x": 0, "y": 0, "width": 100, "height": 40}, "layers": [
            {"_class": "shapeGroup", "do_objectID": "G", "frame": {"x": 0, "y": 0, "width": 100, "height": 20},
             "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": color(0.0, 0.0, 0.0)}]},
             "layers": [{"_class": "rectangle", "do_objectID": "R2", "frame": {"x": 50, "y": 0, "width": 50, "height": 20}}]},
            {"_class": "text", "do_objectID": "T", "frame": {"x": 0, "y": 20, "width": 100, "height": 20},
             "attributedString": {"string": "Hi"}}
        ]},
        {"_class": "symbolInstance", "do_objectID": "I", "symbolID": "S",
         "frame": {"x": 0, "y": 100, "width": 50, "height": 20},
         "overrideValues": [{"overrideName": "T_textColor", "value": color(1.0, 0.0, 0.0)},
                            {"overrideName": "T_textHAlign", "value": "center"}]}
    ]));
    let s = svg(&d, "I");
    assert!(
        s.contains("M25 0H50V10H25Z"),
        "shape group parts scale with the group: {s}"
    );
    assert!(s.contains(r##"fill="#ff0000""##), "text colour override: {s}");
    assert!(s.contains(r#"text-anchor="middle""#), "alignment override: {s}");
}

#[test]
fn sketch_2025_text_wraps_unless_it_fits_its_content() {
    let text = |id: &str, sizing: i64| {
        json!({"_class": "text", "do_objectID": id, "horizontalSizing": sizing,
               "frame": {"x": 0, "y": 0, "width": 40, "height": 60},
               "attributedString": {"string": "aaaa bbbb cccc", "attributes": [{"location": 0, "length": 14, "attributes": {
                   "MSAttributedStringFontAttribute": {"attributes": {"name": "NoSuchFont", "size": 10}}}}]}})
    };
    let d = page(json!([text("FIXED", 0), text("FILL", 2), text("FIT", 1)]));
    let lines = |id: &str| svg(&d, id).matches("<tspan x=").count();
    assert_eq!(lines("FIXED"), 3);
    assert_eq!(lines("FILL"), 3);
    assert_eq!(lines("FIT"), 1);
}

#[test]
fn smooth_corners_and_blur_list() {
    let d = page(json!([
        {"_class": "group", "do_objectID": "F", "groupBehavior": 1,
         "frame": {"x": 0, "y": 0, "width": 100, "height": 40},
         "style": {"fills": [{"isEnabled": true, "fillType": 0, "layeringType": 0, "color": color(0.0, 0.0, 0.0)}],
                   "corners": {"radii": [8, 8, 8, 8], "style": 1, "smoothing": 0.6},
                   "blurs": [{"isEnabled": true, "type": 0, "radius": 4}]},
         "layers": [{"_class": "oval", "do_objectID": "FO", "frame": {"x": 0, "y": 0, "width": 10, "height": 10}}]}
    ]));
    let s = svg(&d, "F");
    assert!(s.contains("M12.8 0H87.2C"), "smooth corners: {s}");
    assert!(
        s.contains("<feGaussianBlur in=\"SourceGraphic\""),
        "blur from `blurs`: {s}"
    );
}

#[test]
fn frames_paint_their_own_style() {
    let navy = json!({"red": 0, "green": 0, "blue": 0.5, "alpha": 1});
    let fill = json!([{"isEnabled": true, "fillType": 0, "color": navy}]);
    let tint = json!([{"isEnabled": true, "fillType": 0, "layeringType": 1, "color": navy}]);
    let green = json!({"red": 0, "green": 1, "blue": 0, "alpha": 1});
    let glyph = json!([{"_class": "oval", "do_objectID": "GO", "frame": {"x": 0, "y": 0, "width": 20, "height": 20},
                        "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": green}]}}]);
    let d = load_config(&json!({"document": {"pages": [
        {"_class": "page", "do_objectID": "P", "name": "Page", "layers": [
            {"_class": "symbolMaster", "do_objectID": "M", "name": "Button", "symbolID": "S", "groupBehavior": 1,
             "frame": {"x": 0, "y": 0, "width": 100, "height": 40},
             "style": {"fills": fill, "corners": {"radii": [4, 4, 4, 4]},
                       "borders": [{"isEnabled": true, "thickness": 1, "position": 1,
                                    "color": {"red": 1, "green": 0, "blue": 0, "alpha": 1}}]},
             "layers": [{"_class": "text", "do_objectID": "MT", "name": "Label",
                         "frame": {"x": 0, "y": 0, "width": 100, "height": 40},
                         "attributedString": {"string": "Go"}}]},
            {"_class": "symbolInstance", "do_objectID": "I", "name": "CTA", "symbolID": "S",
             "frame": {"x": 0, "y": 100, "width": 100, "height": 40}},
            {"_class": "group", "do_objectID": "F", "name": "Card", "groupBehavior": 1,
             "frame": {"x": 0, "y": 200, "width": 50, "height": 50}, "style": {"fills": fill},
             "layers": [{"_class": "rectangle", "do_objectID": "FR", "frame": {"x": 0, "y": 0, "width": 10, "height": 10}}]},
            {"_class": "group", "do_objectID": "G", "name": "Icon", "groupBehavior": 2,
             "frame": {"x": 0, "y": 300, "width": 20, "height": 20}, "style": {"fills": tint},
             "layers": glyph},
            {"_class": "group", "do_objectID": "TF", "name": "Icon Slot", "groupBehavior": 1,
             "frame": {"x": 0, "y": 400, "width": 20, "height": 20}, "style": {"fills": tint},
             "layers": [{"_class": "group", "do_objectID": "TG", "name": "Glyph", "frame": {"x": 0, "y": 0, "width": 20, "height": 20},
                         "layers": [{"_class": "oval", "do_objectID": "TGO", "frame": {"x": 0, "y": 0, "width": 20, "height": 20},
                                     "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": green}]}}]}]}
        ]}
    ]}}))
    .unwrap();

    let instance = svg(&d, "I");
    let label = instance.find(">Go<").expect("label");
    let background = instance.find(r##"fill="#000080""##).expect("master fill in instance");
    let border = instance
        .find(r##"stroke="#ff0000""##)
        .expect("master border in instance");
    assert!(
        background < label && label < border,
        "fill under, border over: {instance}"
    );
    assert!(instance.contains("A4 4 0 0 1"), "rounded corners: {instance}");

    assert!(svg(&d, "M").contains(r##"fill="#000080""##), "master renders its fill");
    assert!(
        svg(&d, "F").contains(r##"fill="#000080""##),
        "frame group renders its fill"
    );
    for id in ["G", "TF"] {
        let icon = svg(&d, id);
        assert!(
            !icon.contains(r##"fill="#000080""##),
            "{id}: a tint is not a background: {icon}"
        );
        assert!(icon.contains(r##"fill="#00ff00""##), "{id}: contents still drawn");
    }
    let info = crate::analysis::node_info(&d, d.find("TF").unwrap());
    assert_eq!(info["style"]["fills"][0]["tint"], true);
}

#[test]
fn page_render_uses_content_bounds() {
    let d = doc();
    let r = render(
        &d,
        d.find("P").unwrap(),
        &RenderOptions {
            format: Format::Svg,
            scale: 1.0,
            max_size: 1000,
        },
    )
    .unwrap();
    assert_eq!((r.width, r.height), (440.0, 100.0));
}

#[test]
fn png_render_respects_max_size() {
    let d = doc();
    let opts = RenderOptions {
        format: Format::Png,
        scale: 2.0,
        max_size: 100,
    };
    let r = render(&d, d.find("A").unwrap(), &opts).unwrap();
    let png = r.png.unwrap();
    assert_eq!((png.width, png.height), (100, 50));
    let decoded = tiny_skia::Pixmap::decode_png(&png.data).unwrap();
    assert_eq!(decoded.width(), 100);
    assert!(r.warnings.iter().any(|w| w.contains("missing.png")), "{:?}", r.warnings);
}

#[test]
fn frames_clip_unless_clip_content_is_off() {
    // A frame with an image larger than itself, as Sketch saves a cropped photo.
    let container = |id: &str, behavior: i64, clipping: Option<i64>| {
        let mut c = json!({"_class": "group", "do_objectID": id, "groupBehavior": behavior,
            "frame": {"x": 0, "y": 0, "width": 100, "height": 50}, "layers": [
                {"_class": "rectangle", "do_objectID": format!("{id}-R"),
                 "frame": {"x": -20, "y": -10, "width": 140, "height": 80},
                 "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": {"red": 1, "alpha": 1}}]}}]});
        if let Some(v) = clipping {
            c["clippingBehavior"] = json!(v);
        }
        c
    };
    let d = load_config(
        &json!({"document": {"pages": [{"_class": "page", "do_objectID": "P", "layers": [
        container("Default", 1, Some(0)), container("Unset", 1, None),
        container("Clip", 1, Some(1)), container("NoClip", 1, Some(2)), container("Group", 0, Some(0))]}]}}),
    )
    .unwrap();
    for (id, clips) in [
        ("Default", Some(true)),
        ("Unset", Some(true)),
        ("Clip", Some(true)),
        ("NoClip", Some(false)),
        ("Group", None),
    ] {
        let s = svg(&d, id);
        assert_eq!(s.contains("clip-path"), clips == Some(true), "{id}: {s}");
        let info = crate::analysis::node_info(&d, d.find(id).unwrap());
        assert_eq!(info.get("clipsContent").and_then(Value::as_bool), clips, "{id}");
        let css = crate::analysis::node_css(&d, d.find(id).unwrap(), 0, 10, false);
        let css = css["css"].as_str().unwrap();
        assert_eq!(css.contains("overflow: hidden"), clips == Some(true), "{id}: {css}");
    }
}

#[test]
fn unsupported_effects_are_reported() {
    let d = load_config(&json!({"document": {"pages": [
        {"_class": "page", "do_objectID": "P", "layers": [
            {"_class": "rectangle", "do_objectID": "R", "frame": {"x": 0, "y": 0, "width": 20, "height": 20},
             "style": {"innerShadows": [{"isEnabled": true, "blurRadius": 3, "spread": 2, "offsetX": 1, "color": {"alpha": 0.5}}]}},
            {"_class": "group", "do_objectID": "G", "frame": {"x": 0, "y": 30, "width": 40, "height": 20},
             "layers": [
                {"_class": "text", "do_objectID": "T", "automaticallyDrawOnUnderlyingPath": true,
                 "frame": {"x": 0, "y": 0, "width": 40, "height": 20}, "attributedString": {"string": "Curved"}}
             ]}
        ]}
    ]}}))
    .unwrap();
    let opts = RenderOptions {
        format: Format::Svg,
        scale: 1.0,
        max_size: 100,
    };
    let r = render(&d, d.find("P").unwrap(), &opts).unwrap();
    assert!(
        !r.warnings.iter().any(|w| w.contains("Inner shadows")),
        "inner shadows render now: {:?}",
        r.warnings
    );
    assert!(
        r.svg.contains(r#"<feFuncA type="table" tableValues="1 0"/>"#)
            && r.svg.contains(r#"<feMorphology"#)
            && r.svg.contains(r#"result="ic0""#),
        "{}",
        r.svg
    );
    assert!(
        r.warnings.iter().any(|w| w.contains("Text on a path")),
        "{:?}",
        r.warnings
    );
    assert!(r.svg.contains("Curved"), "text is still drawn");

    let plain = doc();
    let r = render(&plain, plain.find("A").unwrap(), &opts).unwrap();
    assert!(
        !r.warnings.iter().any(|w| w.contains("Text on a path")),
        "{:?}",
        r.warnings
    );
}

#[test]
fn self_nesting_symbols_terminate() {
    let instance = |id: &str| {
        json!({"_class": "symbolInstance", "do_objectID": id, "symbolID": "S",
        "frame": {"x": 0, "y": 0, "width": 10, "height": 10}})
    };
    let d = load_config(
        &json!({"document": {"pages": [{"_class": "page", "do_objectID": "P", "layers": [
        {"_class": "symbolMaster", "do_objectID": "M", "name": "Loop", "symbolID": "S",
         "frame": {"width": 10, "height": 10},
         "layers": [instance("a"), instance("b"), instance("c"), instance("d")]},
        instance("I")]}]}}),
    )
    .unwrap();
    let started = std::time::Instant::now();
    let r = render(
        &d,
        d.find("I").unwrap(),
        &RenderOptions {
            format: Format::Svg,
            scale: 1.0,
            max_size: 100,
        },
    )
    .unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    assert!(
        r.warnings.iter().any(|w| w.contains("contains an instance of itself")),
        "{:?}",
        r.warnings
    );
}

#[test]
fn config_pages_without_class_render_as_pages() {
    let d = load_config(
        &json!({"document": {"pages": [{"id": "p1", "frame": {"x": 50, "y": 50}, "layers": [
        {"_class": "rectangle", "do_objectID": "R", "frame": {"x": 10, "y": 20, "width": 30, "height": 40}}]}]}}),
    )
    .unwrap();
    let r = render(
        &d,
        d.find("p1").unwrap(),
        &RenderOptions {
            format: Format::Svg,
            scale: 1.0,
            max_size: 100,
        },
    )
    .unwrap();
    assert_eq!((r.width, r.height), (30.0, 40.0));
    assert_eq!(
        d.absolute_position(d.find("R").unwrap()),
        (10.0, 20.0),
        "page frames add no offset"
    );
}

#[test]
fn effect_region_covers_outside_borders() {
    let d = load_config(
        &json!({"document": {"pages": [{"_class": "page", "do_objectID": "P", "layers": [
        {"_class": "rectangle", "do_objectID": "R", "frame": {"width": 20, "height": 20},
         "style": {"borders": [{"isEnabled": true, "thickness": 6, "position": 2}],
                   "shadows": [{"isEnabled": true, "blurRadius": 0}]}}]}]}}),
    )
    .unwrap();
    let svg = render(
        &d,
        d.find("R").unwrap(),
        &RenderOptions {
            format: Format::Svg,
            scale: 1.0,
            max_size: 100,
        },
    )
    .unwrap()
    .svg;
    assert!(svg.contains(r#"filterUnits="userSpaceOnUse" x="-8""#), "{svg}");
}

#[test]
fn zero_size_nodes_are_rejected() {
    let d = load_config(
        &json!({"document": {"pages": [{"_class": "page", "do_objectID": "P", "layers": [
        {"_class": "rectangle", "do_objectID": "Z", "frame": {"width": 0, "height": 10}}]}]}}),
    )
    .unwrap();
    assert!(
        render(
            &d,
            d.find("Z").unwrap(),
            &RenderOptions {
                format: Format::Png,
                scale: 1.0,
                max_size: 100
            }
        )
        .is_err()
    );
}

#[test]
fn wrapping_stacks_start_new_lines_inside_instances() {
    let chip = |id: &str, w: f64| {
        json!({"_class": "rectangle", "do_objectID": id, "name": id, "frame": {"x": 0, "y": 0, "width": w, "height": 20},
               "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": color(0.0, 1.0, 0.0)}]}})
    };
    // Topmost first: C, B, A. 40 + 10 + 40 fits in 100; the third chip wraps.
    let d = page(json!([
        {"_class": "symbolMaster", "do_objectID": "M", "name": "Chips", "symbolID": "S", "groupBehavior": 1,
         "groupLayout": {"_class": "MSImmutableFlexGroupLayout", "flexDirection": 0, "justifyContent": 0, "alignItems": 0,
                         "allGuttersGap": 10, "crossAxisGutterGap": 5, "wrappingEnabled": true},
         "frame": {"x": 0, "y": 0, "width": 100, "height": 45},
         "layers": [chip("A", 40.0), chip("B", 40.0), chip("C", 40.0)]},
        {"_class": "symbolInstance", "do_objectID": "I", "symbolID": "S", "frame": {"x": 0, "y": 100, "width": 100, "height": 45}},
        {"_class": "symbolInstance", "do_objectID": "WIDE", "symbolID": "S", "frame": {"x": 0, "y": 200, "width": 200, "height": 45}}
    ]));
    // C and B share the first line; A wraps below with the cross-axis gap.
    let s = svg(&d, "I");
    assert!(
        s.contains(r#"<g transform="translate(50 0)">"#),
        "B after C and the gap: {s}"
    );
    assert!(
        s.contains(r#"<g transform="translate(0 25)">"#),
        "A on the second line: {s}"
    );
    // Wide enough for all three on one line.
    let s = svg(&d, "WIDE");
    assert!(s.contains(r#"<g transform="translate(100 0)">"#), "{s}");
    assert!(!s.contains("translate(0 25)"), "{s}");
}

#[test]
fn png_output_embeds_images_at_their_drawn_size() {
    let mut pixmap = resvg::tiny_skia::Pixmap::new(400, 200).unwrap();
    pixmap.fill(resvg::tiny_skia::Color::from_rgba8(0, 0, 255, 255));
    let data = base64::engine::general_purpose::STANDARD.encode(pixmap.encode_png().unwrap());
    let d = page(json!([
        {"_class": "bitmap", "do_objectID": "B", "name": "Photo", "frame": {"x": 0, "y": 0, "width": 40, "height": 20},
         "image": {"data": {"_data": data}}}
    ]));
    let embedded = |svg: &str| -> (usize, usize) {
        let start = svg.find("base64,").expect("an embedded image") + "base64,".len();
        let end = start + svg[start..].find('"').unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&svg[start..end])
            .unwrap();
        let size = imagesize::blob_size(&bytes).unwrap();
        (size.width, size.height)
    };
    let png = |scale: f64| {
        let opts = RenderOptions {
            format: Format::Png,
            scale,
            max_size: 1000,
        };
        render(&d, d.find("B").unwrap(), &opts).unwrap()
    };
    assert_eq!(embedded(&png(1.0).svg), (40, 20), "resampled to the pixels it covers");
    assert_eq!(embedded(&png(4.0).svg), (160, 80), "at the render's pixel density");
    assert_eq!(embedded(&png(10.0).svg), (400, 200), "never enlarged");
    let original = svg(&d, "B");
    assert!(
        !original.contains("base64,"),
        "SVG output uses a placeholder, as before: {original}"
    );
}

#[test]
fn stack_children_stay_within_their_maximum_size() {
    // Topmost first: the text, then the square, 10 apart.
    let d = page(json!([
        {"_class": "symbolMaster", "do_objectID": "M", "name": "Row", "symbolID": "S", "groupBehavior": 1,
         "groupLayout": {"_class": "MSImmutableFlexGroupLayout", "flexDirection": 0, "justifyContent": 0, "alignItems": 0, "allGuttersGap": 10},
         "frame": {"x": 0, "y": 0, "width": 300, "height": 20},
         "layers": [
            {"_class": "rectangle", "do_objectID": "SQ", "frame": {"x": 40, "y": 0, "width": 10, "height": 10},
             "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": color(0.0, 1.0, 0.0)}]}},
            {"_class": "text", "do_objectID": "T", "horizontalSizing": 1, "verticalSizing": 0, "maxSize": "{50, 0}",
             "frame": {"x": 0, "y": 0, "width": 30, "height": 20},
             "attributedString": {"string": "abc", "attributes": [{"location": 0, "length": 3, "attributes": {
                 "MSAttributedStringFontAttribute": {"attributes": {"name": "NoSuchFont", "size": 10}}}}]}}
         ]},
        {"_class": "symbolInstance", "do_objectID": "I", "symbolID": "S", "frame": {"x": 0, "y": 100, "width": 300, "height": 20},
         "overrideValues": [{"overrideName": "T_stringValue", "value": "a much longer label than fits"}]}
    ]));
    let s = svg(&d, "I");
    assert!(
        s.contains(r#"<g transform="translate(60 0)">"#),
        "the square follows the capped text: {s}"
    );
}

#[test]
fn regions_cut_the_render() {
    let d = doc();
    let opts = RenderOptions {
        format: Format::Png,
        scale: 1.0,
        max_size: 1000,
    };
    let extras = RenderExtras {
        region: Some(Frame {
            x: 10.0,
            y: 20.0,
            width: 50.0,
            height: 500.0,
        }),
        ..Default::default()
    };
    let r = render_with(&d, d.find("A").unwrap(), &opts, &extras).unwrap();
    // Cut to the artboard's 200 x 100.
    assert_eq!((r.width, r.height), (50.0, 80.0));
    let png = r.png.unwrap();
    assert_eq!((png.width, png.height), (50, 80));
    assert!(r.svg.contains(r#"viewBox="10 20 50 80""#), "{}", r.svg);
    let outside = RenderExtras {
        region: Some(Frame {
            x: 500.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        }),
        ..Default::default()
    };
    let err = render_with(&d, d.find("A").unwrap(), &opts, &outside).err().unwrap();
    assert!(err.contains("outside"), "{err}");
}

#[test]
fn current_color_replaces_tint_filters() {
    let d = load_config(&json!({"document": {"pages": [{"_class": "page", "do_objectID": "P", "layers": [
        {"_class": "symbolMaster", "do_objectID": "Icon", "name": "Icon", "symbolID": "S", "groupBehavior": 2,
         "frame": {"x": 0, "y": 0, "width": 24, "height": 24},
         "style": {"fills": [{"isEnabled": true, "fillType": 0, "layeringType": 1, "color": {"red": 0, "green": 0, "blue": 1, "alpha": 1}}]},
         "layers": [{"_class": "rectangle", "do_objectID": "R", "frame": {"x": 2, "y": 2, "width": 20, "height": 20},
                     "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": {"red": 1, "alpha": 1}}],
                               "borders": [{"isEnabled": true, "thickness": 1, "color": {"green": 1, "alpha": 1}}]}}]}
    ]}]}}))
    .unwrap();
    let opts = RenderOptions {
        format: Format::Svg,
        scale: 1.0,
        max_size: 100,
    };
    let plain = render(&d, d.find("Icon").unwrap(), &opts).unwrap().svg;
    assert!(plain.contains("<feFlood"), "a tint is a filter by default: {plain}");
    let extras = RenderExtras {
        current_color: true,
        ..Default::default()
    };
    let svg = render_with(&d, d.find("Icon").unwrap(), &opts, &extras).unwrap().svg;
    assert!(!svg.contains("<feFlood"), "{svg}");
    assert!(
        svg.contains(r#"fill="currentColor""#) && svg.contains(r#"stroke="currentColor""#),
        "{svg}"
    );
}

#[test]
fn alpha_masks_become_svg_masks() {
    let d = load_config(&json!({"document": {"pages": [{"_class": "page", "do_objectID": "P", "layers": [
        {"_class": "artboard", "do_objectID": "A", "frame": {"x": 0, "y": 0, "width": 100, "height": 100}, "layers": [
            {"_class": "rectangle", "do_objectID": "M", "hasClippingMask": true, "clippingMaskMode": 1,
             "frame": {"x": 0, "y": 0, "width": 100, "height": 100},
             "style": {"fills": [{"isEnabled": true, "fillType": 1, "gradient": {"gradientType": 0, "from": "{0, 0.5}", "to": "{1, 0.5}",
                 "stops": [{"position": 0, "color": {"red": 1, "green": 1, "blue": 1, "alpha": 1}},
                           {"position": 1, "color": {"red": 1, "green": 1, "blue": 1, "alpha": 0}}]}}]}},
            {"_class": "rectangle", "do_objectID": "R", "frame": {"x": 0, "y": 0, "width": 100, "height": 100},
             "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": {"red": 1, "alpha": 1}}]}}
        ]}
    ]}]}}))
    .unwrap();
    let opts = RenderOptions {
        format: Format::Png,
        scale: 1.0,
        max_size: 100,
    };
    let r = render(&d, d.find("A").unwrap(), &opts).unwrap();
    assert!(
        r.svg.contains(r#"mask-type="alpha""#) && r.svg.contains(r#"mask="url(#"#),
        "{}",
        r.svg
    );
    // The red square fades out from left to right.
    let png = r.png.unwrap();
    let pixmap = tiny_skia::Pixmap::decode_png(&png.data).unwrap();
    let red = |x: u32| pixmap.pixel(x, 50).unwrap().demultiply().green();
    assert!(red(5) < 60, "left is red");
    assert!(red(95) > 200, "right is the white base");
}

#[test]
fn mask_layers_are_not_painted_in_the_output() {
    let d = load_config(
        &json!({"document": {"pages": [{"_class": "page", "do_objectID": "P", "layers": [
            {"_class": "artboard", "do_objectID": "A1", "frame": {"x": 0, "y": 0, "width": 100, "height": 100},
             "hasBackgroundColor": true, "backgroundColor": {"red": 0, "green": 1, "blue": 0, "alpha": 1}, "layers": [
                {"_class": "rectangle", "do_objectID": "M1", "hasClippingMask": true, "clippingMaskMode": 1,
                 "frame": {"x": 0, "y": 0, "width": 100, "height": 100},
                 "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": {"blue": 1, "alpha": 1}}]}},
                {"_class": "rectangle", "do_objectID": "R1", "frame": {"x": 0, "y": 0, "width": 50, "height": 50},
                 "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": {"red": 1, "alpha": 1}}]}}
             ]},
            {"_class": "artboard", "do_objectID": "A2", "frame": {"x": 120, "y": 0, "width": 100, "height": 100},
             "hasBackgroundColor": true, "backgroundColor": {"red": 0, "green": 1, "blue": 0, "alpha": 1}, "layers": [
                {"_class": "rectangle", "do_objectID": "M2", "hasClippingMask": true, "clippingMaskMode": 0,
                 "frame": {"x": 0, "y": 0, "width": 100, "height": 100},
                 "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": {"blue": 1, "alpha": 1}}]}},
                {"_class": "rectangle", "do_objectID": "R2", "frame": {"x": 0, "y": 0, "width": 50, "height": 50},
                 "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": {"red": 1, "alpha": 1}}]}}
             ]}
        ]}]}}),
    )
    .unwrap();
    let opts = RenderOptions {
        format: Format::Png,
        scale: 1.0,
        max_size: 100,
    };
    for (id, mask_svg) in [("A1", "mask-type=\"alpha\""), ("A2", "clip-path")] {
        let r = render(&d, d.find(id).unwrap(), &opts).unwrap();
        assert!(r.svg.contains(mask_svg), "{id}: {}", r.svg);
        let png = r.png.unwrap();
        let image = tiny_skia::Pixmap::decode_png(&png.data).unwrap();
        let covered = image.pixel(25, 25).unwrap().demultiply();
        assert!(covered.red() > 200 && covered.green() < 50, "{id} content: {covered:?}");
        let outside = image.pixel(75, 75).unwrap().demultiply();
        assert!(
            outside.green() > 200 && outside.blue() < 50,
            "{id} mask layer stays unpainted, background shows: {outside:?}"
        );
    }
}

#[test]
fn instances_can_override_images() {
    let d = load_config(&json!({"document": {"pages": [{"_class": "page", "do_objectID": "P", "layers": [
        {"_class": "symbolMaster", "do_objectID": "M", "symbolID": "S", "frame": {"x": 0, "y": 0, "width": 10, "height": 10},
         "layers": [{"_class": "bitmap", "do_objectID": "Img", "image": {"_ref": "images/master.png"},
                     "frame": {"x": 0, "y": 0, "width": 10, "height": 10}}]},
        {"_class": "symbolInstance", "do_objectID": "I", "symbolID": "S", "frame": {"x": 20, "y": 0, "width": 10, "height": 10},
         "overrideValues": [{"overrideName": "Img_image",
                             "value": {"_class": "MSJSONFileReference", "_ref_class": "MSImageData", "_ref": "images/override.png"}}]}
    ]}]}}))
    .unwrap();
    let opts = RenderOptions {
        format: Format::Png,
        scale: 1.0,
        max_size: 100,
    };
    let r = render(&d, d.find("I").unwrap(), &opts).unwrap();
    assert!(
        r.warnings.iter().any(|w| w.contains("images/override.png")),
        "{:?}",
        r.warnings
    );
    assert!(
        !r.warnings.iter().any(|w| w.contains("images/master.png")),
        "{:?}",
        r.warnings
    );
}

#[test]
fn image_overrides_paint_the_overridden_image() {
    let png = |red: u8, blue: u8| {
        let mut pm = tiny_skia::Pixmap::new(1, 1).unwrap();
        pm.fill(tiny_skia::Color::from_rgba8(red, 0, blue, 255));
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, pm.encode_png().unwrap())
    };
    let d = load_config(
        &json!({"document": {"pages": [{"_class": "page", "do_objectID": "P", "layers": [
            {"_class": "symbolMaster", "do_objectID": "M", "symbolID": "S",
             "frame": {"x": 0, "y": 0, "width": 10, "height": 10}, "layers": [
                {"_class": "bitmap", "do_objectID": "Img", "frame": {"x": 0, "y": 0, "width": 10, "height": 10},
                 "image": {"data": {"_data": png(0, 255)}}}
             ]},
            {"_class": "symbolInstance", "do_objectID": "I", "symbolID": "S",
             "frame": {"x": 20, "y": 0, "width": 10, "height": 10},
             "overrideValues": [{"overrideName": "Img_image",
                                 "value": {"data": {"_data": png(255, 0)}}}]}
        ]}]}}),
    )
    .unwrap();
    let opts = RenderOptions {
        format: Format::Png,
        scale: 1.0,
        max_size: 100,
    };
    let r = render(&d, d.find("I").unwrap(), &opts).unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let image = tiny_skia::Pixmap::decode_png(&r.png.unwrap().data).unwrap();
    let px = image.pixel(5, 5).unwrap().demultiply();
    assert!(px.red() > 200 && px.blue() < 50, "overridden image is red: {px:?}");
    let master = render(&d, d.find("M").unwrap(), &opts).unwrap();
    let image = tiny_skia::Pixmap::decode_png(&master.png.unwrap().data).unwrap();
    let px = image.pixel(5, 5).unwrap().demultiply();
    assert!(px.blue() > 200 && px.red() < 50, "master image stays blue: {px:?}");
}

#[test]
fn instance_children_follow_pins_and_relative_sizing() {
    let d = page(json!([
        {"_class": "symbolMaster", "do_objectID": "M", "name": "Box", "symbolID": "S",
         "frame": {"x": 0, "y": 0, "width": 100, "height": 100}, "layers": [
            {"_class": "rectangle", "do_objectID": "Stretch", "name": "Stretch",
             "horizontalPins": 5, "verticalPins": 5, "horizontalSizing": 0, "verticalSizing": 0,
             "frame": {"x": 10, "y": 10, "width": 80, "height": 20},
             "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": color(1.0, 0.0, 0.0)}]}},
            {"_class": "rectangle", "do_objectID": "Rel", "name": "Rel",
             "horizontalPins": 0, "verticalPins": 0, "horizontalSizing": 3, "verticalSizing": 3,
             "percentageSize": "{0.5, 0.25}",
             "frame": {"x": 10, "y": 20, "width": 50, "height": 25},
             "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": color(0.0, 0.0, 1.0)}]}}
         ]},
        {"_class": "symbolInstance", "do_objectID": "I", "name": "Big", "symbolID": "S",
         "frame": {"x": 0, "y": 0, "width": 200, "height": 100}}
    ]));
    let s = svg(&d, "I");
    // Both horizontal pins stretch the fixed-width layer with the instance.
    assert!(s.contains(r#"transform="translate(10 10)""#), "{s}");
    assert!(s.contains("M0 0H180V20H0Z"), "stretched shape: {s}");
    // Relative sizing with no pins scales size and position proportionally.
    assert!(s.contains(r#"transform="translate(20 20)""#), "{s}");
    assert!(s.contains("M0 0H100V25H0Z"), "relative shape: {s}");
}

#[test]
fn text_is_aligned_vertically_in_its_frame() {
    let d = load_config(
        &json!({"document": {"pages": [{"_class": "page", "do_objectID": "P", "layers": [
            json!({"_class": "text", "do_objectID": "Top", "name": "Top", "textBehaviour": 2,
                   "frame": {"x": 0, "y": 0, "width": 100, "height": 100},
                   "attributedString": {"string": "Hi", "attributes": [{"location": 0, "length": 2, "attributes": {
                       "MSAttributedStringFontAttribute": {"attributes": {"name": "Arial", "size": 16}},
                       "paragraphStyle": {"maximumLineHeight": 20},
                       "textStyleVerticalAlignmentKey": 0}}]}}),
            json!({"_class": "text", "do_objectID": "Mid", "name": "Mid", "textBehaviour": 2,
                   "frame": {"x": 0, "y": 0, "width": 100, "height": 100},
                   "attributedString": {"string": "Hi", "attributes": [{"location": 0, "length": 2, "attributes": {
                       "MSAttributedStringFontAttribute": {"attributes": {"name": "Arial", "size": 16}},
                       "paragraphStyle": {"maximumLineHeight": 20},
                       "textStyleVerticalAlignmentKey": 1}}]}}),
            json!({"_class": "text", "do_objectID": "Bottom", "name": "Bottom", "textBehaviour": 2,
                   "frame": {"x": 0, "y": 0, "width": 100, "height": 100},
                   "attributedString": {"string": "Hi", "attributes": [{"location": 0, "length": 2, "attributes": {
                       "MSAttributedStringFontAttribute": {"attributes": {"name": "Arial", "size": 16}},
                       "paragraphStyle": {"maximumLineHeight": 20},
                       "textStyleVerticalAlignmentKey": 2}}]}})
        ]}]}}),
    )
    .unwrap();
    let top = svg(&d, "Top");
    let mid = svg(&d, "Mid");
    let bottom = svg(&d, "Bottom");
    assert!(top.contains(r#"y="15.6""#), "top baseline: {top}");
    assert!(mid.contains(r#"y="55.6""#), "middle baseline: {mid}");
    assert!(bottom.contains(r#"y="95.6""#), "bottom baseline: {bottom}");
}

#[test]
fn blend_modes_markers_and_color_controls_reach_svg() {
    let d = page(json!([
        {"_class": "rectangle", "do_objectID": "Blend", "name": "Blend",
         "frame": {"x": 0, "y": 0, "width": 20, "height": 20},
         "style": {"contextSettings": {"blendMode": 2, "opacity": 1},
                   "fills": [{"isEnabled": true, "fillType": 0, "color": color(1.0, 0.0, 0.0)}]}},
        {"_class": "shapePath", "do_objectID": "Arrow", "name": "Arrow", "isClosed": false,
         "frame": {"x": 0, "y": 40, "width": 100, "height": 20},
         "points": [{"point": "{0, 0}"}, {"point": "{1, 1}"}],
         "style": {"startMarkerType": 1, "endMarkerType": 2, "miterLimit": 5,
                   "borders": [{"isEnabled": true, "thickness": 2, "position": 0, "color": color(0.0, 0.0, 0.0)}]}},
        {"_class": "rectangle", "do_objectID": "Photo", "name": "Photo",
         "frame": {"x": 0, "y": 80, "width": 20, "height": 20},
         "style": {"colorControls": {"isEnabled": true, "hue": 90, "saturation": 0.5, "brightness": 0.1, "contrast": 1.2},
                   "fills": [{"isEnabled": true, "fillType": 0, "color": color(0.0, 1.0, 0.0)}]}}
    ]));
    let blend = svg(&d, "Blend");
    assert!(blend.contains(r#"style="mix-blend-mode:multiply""#), "{blend}");
    let arrow = svg(&d, "Arrow");
    assert!(arrow.contains("<marker "), "{arrow}");
    assert!(arrow.contains("marker-start=\"url(#k"), "{arrow}");
    assert!(arrow.contains("marker-end=\"url(#k"), "{arrow}");
    assert!(arrow.contains(r#"stroke-miterlimit="5""#), "{arrow}");
    let photo = svg(&d, "Photo");
    assert!(photo.contains(r#"type="hueRotate""#), "{photo}");
    assert!(photo.contains(r#"type="saturate""#), "{photo}");
    assert!(photo.contains("<feComponentTransfer"), "{photo}");
    assert!(photo.contains(r#"slope="1.2""#), "{photo}");
}

#[test]
fn background_and_motion_blur_are_approximated() {
    let d = page(json!([
        {"_class": "artboard", "do_objectID": "A", "name": "Screen",
         "frame": {"x": 0, "y": 0, "width": 100, "height": 100}, "layers": [
            {"_class": "rectangle", "do_objectID": "R1", "frame": {"x": 0, "y": 0, "width": 60, "height": 60},
             "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": color(1.0, 0.0, 0.0)}]}},
            {"_class": "rectangle", "do_objectID": "R2", "frame": {"x": 20, "y": 20, "width": 60, "height": 60},
             "style": {"blurs": [{"isEnabled": true, "type": 3, "radius": 8, "saturation": 0.5}],
                       "fills": [{"isEnabled": true, "fillType": 0, "color": {"red": 0, "green": 0, "blue": 1, "alpha": 0.4}}]}},
            {"_class": "rectangle", "do_objectID": "R3", "frame": {"x": 0, "y": 70, "width": 20, "height": 20},
             "style": {"blurs": [{"isEnabled": true, "type": 1, "radius": 10, "motionAngle": 0}],
                       "fills": [{"isEnabled": true, "fillType": 0, "color": color(0.0, 1.0, 0.0)}]}}
         ]}
    ]));
    let s = svg(&d, "A");
    assert!(s.contains(r#"filter="url(#b"#), "background blur filter: {s}");
    assert!(s.contains(r#"stdDeviation="4""#), "background blur radius: {s}");
    assert!(
        s.contains(r#"type="saturate" values="0.5""#),
        "background saturation: {s}"
    );
    assert!(
        s.contains(r#"stdDeviation="5 0.01""#),
        "motion blur follows the angle: {s}"
    );
    assert!(
        s.contains(r#"clip-path="url(#c"#),
        "background blur is clipped to its layer: {s}"
    );
}

#[test]
fn angular_gradients_are_drawn_as_wedges() {
    let d = page(json!([
        {"_class": "artboard", "do_objectID": "A", "name": "Screen",
         "frame": {"x": 0, "y": 0, "width": 100, "height": 100}, "layers": [
            {"_class": "rectangle", "do_objectID": "R", "name": "Wheel",
             "frame": {"x": 0, "y": 0, "width": 100, "height": 100},
             "style": {"fills": [{"isEnabled": true, "fillType": 1, "gradient": {
                 "gradientType": 2, "from": "{0.5, 0.5}", "to": "{1, 0.5}",
                 "stops": [{"position": 0, "color": color(1.0, 0.0, 0.0)},
                           {"position": 1, "color": color(0.0, 0.0, 1.0)}]}}]}}
         ]}
    ]));
    let opts = RenderOptions {
        format: Format::Png,
        scale: 1.0,
        max_size: 1000,
    };
    let r = render(&d, d.find("A").unwrap(), &opts).unwrap();
    assert!(
        !r.warnings.iter().any(|w| w.contains("Angular gradients")),
        "{:?}",
        r.warnings
    );
    assert!(r.svg.matches("<path d=\"M50 50L").count() > 50, "wedge fan: {}", r.svg);
    let png = r.png.unwrap();
    let image = tiny_skia::Pixmap::decode_png(&png.data).unwrap();
    let right = image.pixel(90, 50).unwrap();
    assert!(right.red() > right.blue(), "right side is the start colour: {right:?}");
    let end = image.pixel(90, 40).unwrap();
    assert!(
        end.blue() > end.red(),
        "just before the start is the end colour: {end:?}"
    );
}

#[test]
fn text_on_a_path_uses_text_path() {
    let d = page(json!([
        {"_class": "shapePath", "do_objectID": "Path", "name": "Wave", "isClosed": false,
         "frame": {"x": 0, "y": 0, "width": 100, "height": 20},
         "points": [{"point": "{0, 0.5}"}, {"point": "{1, 0.5}"}]},
        {"_class": "text", "do_objectID": "T", "name": "On path", "automaticallyDrawOnUnderlyingPath": true,
         "frame": {"x": 0, "y": 0, "width": 100, "height": 20},
         "attributedString": {"string": "Along", "attributes": [{"location": 0, "length": 5, "attributes": {
             "MSAttributedStringFontAttribute": {"attributes": {"name": "Helvetica", "size": 12}}}}]}}
    ]));
    let opts = RenderOptions {
        format: Format::Svg,
        scale: 1.0,
        max_size: 1000,
    };
    let r = render(&d, d.find("T").unwrap(), &opts).unwrap();
    assert!(
        !r.warnings.iter().any(|w| w.contains("Text on a path")),
        "{:?}",
        r.warnings
    );
    assert!(r.svg.contains("<textPath "), "{}", r.svg);
    assert!(r.svg.contains(r##"d="M0 10L100 10""##), "underlying path: {}", r.svg);
    assert!(r.svg.contains("Along"), "{}", r.svg);
}

#[test]
fn combined_shapes_use_masks_for_booleans_and_rotation() {
    let d = page(json!([
        {"_class": "shapeGroup", "do_objectID": "G", "frame": {"x": 0, "y": 0, "width": 100, "height": 100},
         "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": color(1.0, 0.0, 0.0)}]},
         "layers": [
            {"_class": "rectangle", "do_objectID": "A", "frame": {"x": 0, "y": 0, "width": 60, "height": 60}},
            {"_class": "rectangle", "do_objectID": "B", "frame": {"x": 30, "y": 30, "width": 60, "height": 60},
             "booleanOperation": 2}
         ]},
        {"_class": "shapeGroup", "do_objectID": "G2", "frame": {"x": 120, "y": 0, "width": 100, "height": 100},
         "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": color(0.0, 0.0, 1.0)}]},
         "layers": [
            {"_class": "rectangle", "do_objectID": "C", "frame": {"x": 0, "y": 0, "width": 60, "height": 60}},
            {"_class": "rectangle", "do_objectID": "D", "frame": {"x": 30, "y": 30, "width": 60, "height": 60},
             "booleanOperation": 1}
         ]},
        {"_class": "shapeGroup", "do_objectID": "G3", "frame": {"x": 240, "y": 0, "width": 100, "height": 100},
         "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": color(0.0, 1.0, 0.0)}]},
         "layers": [
            {"_class": "rectangle", "do_objectID": "E", "frame": {"x": 0, "y": 0, "width": 20, "height": 20},
             "rotation": 45}
         ]}
    ]));
    let opts = RenderOptions {
        format: Format::Png,
        scale: 1.0,
        max_size: 1000,
    };
    let extras = RenderExtras {
        transparent: true,
        ..Default::default()
    };
    let r = render_with(&d, d.find("G").unwrap(), &opts, &extras).unwrap();
    assert!(r.svg.contains("<mask id=\"bm"), "{}", r.svg);
    let image = tiny_skia::Pixmap::decode_png(&r.png.as_ref().unwrap().data).unwrap();
    assert_eq!(image.pixel(10, 10).unwrap().alpha(), 0, "outside the intersection");
    let hit = image.pixel(45, 45).unwrap();
    assert!(hit.alpha() > 200 && hit.red() > 200, "inside the intersection: {hit:?}");
    assert_eq!(image.pixel(75, 75).unwrap().alpha(), 0, "outside the intersection");

    let s2 = svg(&d, "G2");
    assert!(s2.contains("fill=\"black\""), "subtract uses a cut-out mask: {s2}");
    let s3 = svg(&d, "G3");
    assert!(
        s3.contains("rotate(-45 10 10)"),
        "rotated parts keep their rotation: {s3}"
    );
    assert!(s3.contains("<mask id=\"bm"), "{s3}");
}
