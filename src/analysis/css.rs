//! CSS for design-to-code: a layer's styles and layout as CSS declarations, design tokens as
//! custom properties and classes, and the shared and differing CSS of a variant set.
//!
//! Stacks map to flexbox, sizing to widths or `flex`, and colours from colour variables to
//! `var(--name)`. The output is a faithful starting point, not pixel-exact CSS: vector
//! shapes, masks and multiple borders are noted in comments instead.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;

use serde_json::{Map, Value, json};

use super::content::ShownNode;
use super::{QueryResult, id_value, tokens};
use crate::render::LayoutEngine;
use crate::render::fonts::{FontFace, document_fonts, family_candidates, resolve_font};
use crate::sketch::document::{Document, NodeIdx, is_shape};
use crate::sketch::overrides::Overrides;
use crate::sketch::raw::{FlexItem, GroupLayout, parse_point};
use crate::sketch::style::{self, Color, Fill, Gradient, Style, TextInfo, TextRun};
use crate::sketch::tokens::StyleKind;

/// A CSS identifier from a layer or token name: `Brand/Primary` → `brand-primary`.
pub fn css_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        let mapped = match c {
            'å' | 'ä' | 'á' | 'à' | 'â' => "a",
            'ö' | 'ø' | 'ó' | 'ò' | 'ô' => "o",
            'æ' => "ae",
            'é' | 'è' | 'ê' | 'ë' => "e",
            'ü' | 'ú' | 'ù' => "u",
            c if c.is_ascii_alphanumeric() => {
                out.push(c);
                continue;
            }
            _ => "-",
        };
        out.push_str(mapped);
    }
    let collapsed: Vec<&str> = out.split('-').filter(|s| !s.is_empty()).collect();
    let name = collapsed.join("-");
    match name.chars().next() {
        None => "layer".into(),
        Some(c) if c.is_ascii_digit() => format!("l-{name}"),
        Some(_) => name,
    }
}

fn px(v: f64) -> String {
    let r = (v * 100.0).round() / 100.0;
    if r == 0.0 { "0".into() } else { format!("{r}px") }
}

fn num(v: f64) -> String {
    let r = (v * 1000.0).round() / 1000.0;
    format!("{r}")
}

/// A colour as CSS: `var(--swatch)` for colour variables the document knows, else hex or rgba.
fn color_css(doc: &Document, c: &Color, opacity: f64) -> String {
    let alpha = c.alpha * opacity;
    if let Some(s) = c.swatch.and_then(|id| doc.tokens.swatch(id))
        && (opacity - 1.0).abs() < 1e-6
    {
        return format!("var(--{})", css_name(&s.name));
    }
    let (r, g, b) = c.rgb8();
    if alpha < 1.0 {
        format!("rgba({r}, {g}, {b}, {})", num(alpha.max(0.0)))
    } else {
        c.hex_rgb()
    }
}

fn gradient_css(doc: &Document, g: &Gradient, w: f64, h: f64, opacity: f64) -> String {
    let stops: Vec<String> = g
        .stops
        .iter()
        .map(|s| {
            format!(
                "{} {}%",
                color_css(doc, &s.color.unwrap_or_default(), opacity),
                num(s.position * 100.0)
            )
        })
        .collect();
    let stops = stops.join(", ");
    match g.gradient_type {
        1 => format!("radial-gradient(circle, {stops})"),
        2 => {
            let (fx, fy) = g.from_point();
            let (tx, ty) = g.to_point();
            let angle = ((tx - fx) * w).atan2(-(ty - fy) * h).to_degrees().rem_euclid(360.0);
            format!(
                "conic-gradient(from {}deg at {}% {}%, {stops})",
                num(angle),
                num(fx * 100.0),
                num(fy * 100.0)
            )
        }
        _ => {
            let (fx, fy) = g.from_point();
            let (tx, ty) = g.to_point();
            let angle = ((tx - fx) * w).atan2(-(ty - fy) * h).to_degrees().rem_euclid(360.0);
            format!("linear-gradient({}deg, {stops})", num(angle))
        }
    }
}

fn fill_css(doc: &Document, f: &Fill, w: f64, h: f64) -> Option<String> {
    match f.fill_type {
        0 => Some(color_css(doc, &f.color.unwrap_or_default(), f.opacity())),
        1 => f.gradient.as_ref().map(|g| gradient_css(doc, g, w, h, f.opacity())),
        4 => {
            let reference = f.image.as_ref().and_then(|i| i.get("_ref")).and_then(Value::as_str);
            Some(format!("url(\"{}\")", reference.unwrap_or("image")))
        }
        _ => None,
    }
}

/// Ordered CSS declarations, with comments for what CSS cannot express directly.
#[derive(Debug, Default, Clone)]
pub struct Rule {
    pub decls: Vec<(String, String)>,
    pub notes: Vec<String>,
}

impl Rule {
    fn set(&mut self, prop: &str, value: impl Into<String>) {
        let value = value.into();
        match self.decls.iter_mut().find(|(p, _)| p == prop) {
            Some(d) => d.1 = value,
            None => self.decls.push((prop.to_string(), value)),
        }
    }

    fn note(&mut self, note: impl Into<String>) {
        self.notes.push(note.into());
    }

    fn remove(&mut self, prop: &str) {
        self.decls.retain(|(p, _)| p != prop);
    }
}

fn sizing_of(doc: &Document, idx: NodeIdx, ov: &Overrides) -> (i64, i64) {
    let layer = &doc.node(idx).layer;
    let id = doc.node(idx).id_str().unwrap_or("");
    (
        ov.get_sizing(id, "horizontalSizing")
            .or(layer.horizontal_sizing)
            .unwrap_or(0),
        ov.get_sizing(id, "verticalSizing")
            .or(layer.vertical_sizing)
            .unwrap_or(0),
    )
}

/// The CSS for one layer. `root` leaves out its position, which only matters on the canvas.
fn rule_for(
    doc: &Document,
    idx: NodeIdx,
    root: bool,
    ov: &Overrides,
    f: crate::sketch::raw::Frame,
    parent_size: Option<(f64, f64)>,
) -> Rule {
    let node = doc.node(idx);
    let layer = &node.layer;
    let class = node.class();
    let style: Style = ov.style_for(doc, idx);
    let mut r = Rule::default();
    let id = node.id_str().unwrap_or("");
    let visible = ov.get_bool(id, "isVisible").unwrap_or(layer.is_visible);

    if !visible {
        r.set("display", "none");
    }

    // Place: by the parent's stack, else absolutely.
    let parent = node.parent.filter(|&p| !doc.is_page(p) && !root);
    let parent_layout: Option<GroupLayout> = parent
        .map(|p| style::parse_raw::<GroupLayout>(&doc.node(p).layer.group_layout))
        .filter(GroupLayout::is_flex);
    let item: FlexItem = style::parse_raw(&layer.flex_item);
    let in_stack = parent_layout.is_some() && !item.ignore_layout;
    if parent.is_some() && !in_stack {
        r.set("position", "absolute");
        if layer.horizontal_pins.is_none() {
            r.set("left", px(f.x));
        }
        if layer.vertical_pins.is_none() {
            r.set("top", px(f.y));
        }
    }

    // Size.
    let (ws, hs) = sizing_of(doc, idx, ov);
    let horizontal_parent = parent_layout.as_ref().map(|l| l.flex_direction == 0);
    let parent_size = parent_size.or_else(|| {
        parent.map(|p| {
            let f = doc.node(p).frame();
            (f.width, f.height)
        })
    });
    for (axis, sizing, len, main_if_horizontal) in [("width", ws, f.width, true), ("height", hs, f.height, false)] {
        match sizing {
            2 if in_stack => {
                if horizontal_parent == Some(main_if_horizontal) {
                    r.set("flex", "1 1 0");
                    r.set(if main_if_horizontal { "min-width" } else { "min-height" }, "0");
                } else {
                    r.set("align-self", "stretch");
                }
            }
            2 => r.set(axis, "100%"),
            1 => {
                if class == "text" && axis == "width" {
                    r.set("white-space", "nowrap");
                }
            }
            3 => match parent_size {
                Some((pw, ph)) if (if main_if_horizontal { pw } else { ph }) > 0.0 => {
                    let whole = if main_if_horizontal { pw } else { ph };
                    r.set(axis, format!("{}%", num(len / whole * 100.0)));
                }
                _ => r.set(axis, px(len)),
            },
            _ => {
                // Text without Sketch 2025 sizing keeps its frame only when it wraps.
                let fixed =
                    layer.horizontal_sizing.is_some() || class != "text" || matches!(layer.text_behaviour, Some(1 | 2));
                if fixed || axis == "height" && class != "text" {
                    r.set(axis, px(len));
                }
            }
        }
    }
    // Pins: place each axis against the edges it is pinned to. Two pins on a fixed axis
    // stretch it, so its fixed size is removed.
    if parent.is_some() && !in_stack {
        let place = |r: &mut Rule,
                     pins: i64,
                     sizing: i64,
                     pos: f64,
                     size: f64,
                     dim: Option<f64>,
                     start_prop: &str,
                     end_prop: &str,
                     size_prop: &str| {
            let start_pinned = pins & 1 != 0;
            let end_pinned = pins & 4 != 0;
            let relative = sizing == 3;
            if start_pinned && end_pinned && !relative {
                r.set(start_prop, px(pos));
                if let Some(d) = dim {
                    r.set(end_prop, px((d - pos - size).max(0.0)));
                }
                r.remove(size_prop);
            } else if end_pinned && !start_pinned {
                if let Some(d) = dim {
                    r.set(end_prop, px((d - pos - size).max(0.0)));
                } else {
                    r.set(start_prop, px(pos));
                }
            } else if start_pinned {
                r.set(start_prop, px(pos));
            } else if relative {
                if let Some(d) = dim.filter(|d| *d > 0.0) {
                    r.set(start_prop, format!("{}%", num(pos / d * 100.0)));
                } else {
                    r.set(start_prop, px(pos));
                }
            } else {
                r.set(start_prop, px(pos));
            }
        };
        if let Some(pins) = layer.horizontal_pins {
            place(
                &mut r,
                pins,
                ws,
                f.x,
                f.width,
                parent_size.map(|p| p.0),
                "left",
                "right",
                "width",
            );
        }
        if let Some(pins) = layer.vertical_pins {
            place(
                &mut r,
                pins,
                hs,
                f.y,
                f.height,
                parent_size.map(|p| p.1),
                "top",
                "bottom",
                "height",
            );
        }
    }
    if let Some((w, h)) = layer.min_size.as_deref().and_then(parse_point) {
        if w > 0.0 {
            r.set("min-width", px(w));
        }
        if h > 0.0 {
            r.set("min-height", px(h));
        }
    }
    if let Some((w, h)) = layer.max_size.as_deref().and_then(parse_point) {
        if w > 0.0 {
            r.set("max-width", px(w));
        }
        if h > 0.0 {
            r.set("max-height", px(h));
        }
    }

    // Own layout.
    let layout: GroupLayout = style::parse_raw(&layer.group_layout);
    if layout.is_flex() {
        r.set("display", if visible { "flex" } else { "none" });
        r.set(
            "flex-direction",
            if layout.flex_direction == 0 { "row" } else { "column" },
        );
        if layout.wrapping_enabled {
            r.set("flex-wrap", "wrap");
            r.set(
                "row-gap",
                px(if layout.flex_direction == 0 {
                    layout.cross_axis_gutter_gap
                } else {
                    layout.all_gutters_gap
                }),
            );
            r.set(
                "column-gap",
                px(if layout.flex_direction == 0 {
                    layout.all_gutters_gap
                } else {
                    layout.cross_axis_gutter_gap
                }),
            );
        } else if layout.all_gutters_gap != 0.0 {
            r.set("gap", px(layout.all_gutters_gap));
        }
        let justify = match layout.justify_content {
            1 => "center",
            2 => "flex-end",
            3 => "space-between",
            _ => "flex-start",
        };
        r.set("justify-content", justify);
        let align = match layout.align_items {
            1 => "center",
            2 => "flex-end",
            3 => "stretch",
            _ => "flex-start",
        };
        r.set("align-items", align);
    } else if !node.children.is_empty()
        && class != "shapeGroup"
        && class != "symbolInstance"
        && !r.decls.iter().any(|(p, _)| p == "position")
    {
        r.set("position", "relative");
    }
    let pad = [
        layer.top_padding,
        layer.right_padding,
        layer.bottom_padding,
        layer.left_padding,
    ];
    if pad.iter().any(|p| *p != 0.0) {
        r.set("padding", pad.map(px).join(" "));
    }
    if super::layout::reported_clipping(layer, class) == Some(true) {
        r.set("overflow", "hidden");
    }

    // Appearance.
    if class == "text" {
        let info = text_decls(doc, idx, &style, ov, &mut r);
        if visible {
            match info.vertical_alignment {
                1 => {
                    r.set("display", "flex");
                    r.set("flex-direction", "column");
                    r.set("justify-content", "center");
                }
                2 => {
                    r.set("display", "flex");
                    r.set("flex-direction", "column");
                    r.set("justify-content", "flex-end");
                }
                _ => {}
            }
        }
    } else {
        let fills: Vec<&Fill> = style.enabled_fills().filter(|fl| !fl.is_tint()).collect();
        let legacy_tint = layer.group_behavior.is_none() && matches!(class, "group" | "symbolMaster");
        if !fills.is_empty() && !legacy_tint && class != "symbolInstance" {
            let values: Vec<String> = fills
                .iter()
                .rev()
                .filter_map(|fl| fill_css(doc, fl, f.width, f.height))
                .collect();
            if fills.len() == 1 && fills[0].fill_type == 0 {
                r.set("background-color", values.join(", "));
            } else {
                r.set("background", values.join(", "));
                if fills.iter().any(|fl| fl.fill_type == 4) {
                    r.set("background-size", "cover");
                }
            }
        }
        let tint = style
            .enabled_fills()
            .find(|fl| fl.is_tint() || (fl.layering_type.is_none() && (legacy_tint || class == "symbolInstance")));
        if let Some(c) = ov
            .get_color(id, "fillColor")
            .filter(|_| matches!(class, "group" | "symbolMaster" | "symbolInstance"))
        {
            r.set("color", color_css(doc, &c, 1.0));
            r.note("tint: colour the content with currentColor");
        } else if let Some(t) = tint.filter(|t| t.fill_type == 0) {
            r.set("color", color_css(doc, &t.color.unwrap_or_default(), t.opacity()));
            r.note("tint: colour the content with currentColor");
        }
        borders(doc, &style, &mut r);
        if class == "oval" {
            r.set("border-radius", "50%");
        } else if let Some(radii) = style.corner_radii().or_else(|| {
            (class == "rectangle")
                .then(|| super::corner_radii(doc, idx))
                .flatten()
                .filter(|v| v.len() == 4)
                .map(|v| [v[0], v[1], v[2], v[3]])
        }) {
            if radii.iter().all(|x| *x == radii[0]) {
                r.set("border-radius", px(radii[0]));
            } else {
                r.set("border-radius", radii.map(px).join(" "));
            }
        }
        if is_shape(class) && !matches!(class, "rectangle" | "oval") || class == "shapeGroup" {
            r.note("vector shape: export it as SVG");
        }
        if class == "bitmap" {
            r.note("bitmap: export the image");
        }
    }
    shadows(doc, &style, class == "text", &mut r);
    let opacity = style.opacity();
    if opacity < 1.0 {
        r.set("opacity", num(opacity));
    }
    if style.blend_mode() != 0 {
        r.set("mix-blend-mode", style::blend_mode_name(style.blend_mode()));
    }
    let mut filters: Vec<String> = Vec::new();
    if let Some(cc) = style.color_controls.as_ref().filter(|c| c.is_active()) {
        if cc.hue.abs() > 1e-9 {
            filters.push(format!("hue-rotate({}deg)", num(cc.hue)));
        }
        if (cc.saturation - 1.0).abs() > 1e-9 {
            filters.push(format!("saturate({})", num(cc.saturation.max(0.0))));
        }
        if cc.brightness.abs() > 1e-9 {
            filters.push(format!("brightness({})", num((1.0 + cc.brightness).max(0.0))));
        }
        if (cc.contrast - 1.0).abs() > 1e-9 {
            filters.push(format!("contrast({})", num(cc.contrast)));
        }
        r.note("image color controls: approximated as CSS filters");
    }
    if let Some(b) = style.layer_blur() {
        let radius = b.radius.unwrap_or(10.0) / 2.0;
        match b.blur_type {
            0 => filters.push(format!("blur({})", px(radius))),
            1 => {
                filters.push(format!("blur({})", px(radius)));
                r.note(format!(
                    "motion blur approximated as a uniform blur (angle {} deg)",
                    num(b.motion_angle.unwrap_or(0.0))
                ));
            }
            2 => {
                filters.push(format!("blur({})", px(radius)));
                r.note("zoom blur approximated as a uniform blur");
            }
            3 => {
                let mut backdrop = format!("blur({})", px(radius));
                if let Some(s) = b.saturation.filter(|s| (*s - 1.0).abs() > 1e-9) {
                    backdrop.push_str(&format!(" saturate({})", num(s.max(0.0))));
                }
                r.set("backdrop-filter", backdrop.clone());
                r.set("-webkit-backdrop-filter", backdrop);
            }
            _ => r.note("unknown blur type"),
        }
    }
    if !filters.is_empty() {
        r.set("filter", filters.join(" "));
    }
    let mut transform = Vec::new();
    if layer.rotation != 0.0 {
        transform.push(format!("rotate({}deg)", num(-layer.rotation)));
    }
    if layer.is_flipped_horizontal {
        transform.push("scaleX(-1)".into());
    }
    if layer.is_flipped_vertical {
        transform.push("scaleY(-1)".into());
    }
    if !transform.is_empty() {
        r.set("transform", transform.join(" "));
    }
    if layer.is_fixed_to_viewport {
        r.note("fixed to the viewport in prototypes: position: fixed or sticky");
    }
    let grid: Value = style::parse_raw(&layer.layout);
    if grid["isEnabled"].as_bool() == Some(true) {
        let n = |k: &str| grid[k].as_f64().map(num).unwrap_or_default();
        r.note(format!(
            "layout grid: {} columns of {}px, {}px gutters, {}px margins",
            n("numberOfColumns"),
            n("columnWidth"),
            n("gutterWidth"),
            n("horizontalOffset")
        ));
    }
    if layer.has_clipping_mask {
        r.note("mask: clips the layers above it");
    }
    if let Some(s) = layer
        .shared_style_id
        .as_deref()
        .and_then(|id| doc.tokens.shared_style(id))
    {
        r.note(format!(
            "{} style: {} (.{})",
            s.kind.name(),
            s.name,
            style_class(s.kind, &s.name)
        ));
    }
    if class == "symbolInstance"
        && let Some(master) = layer.symbol_id.as_deref().and_then(|s| doc.master_for_symbol(s))
    {
        let mut note = format!("instance of {}", doc.node(master).name());
        if let Some(v) = tokens::variant_json(doc, master)
            && let Some(props) = v["properties"].as_object()
            && !props.is_empty()
        {
            let props: Vec<String> = props
                .iter()
                .map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or("")))
                .collect();
            note = format!(
                "instance of {} ({})",
                v["set"].as_str().unwrap_or(doc.node(master).name()),
                props.join(", ")
            );
        }
        r.note(note);
    }
    r
}

fn borders(doc: &Document, style: &Style, r: &mut Rule) {
    let borders: Vec<_> = style
        .enabled_borders()
        .filter(|b| b.thickness() > 0.0 || b.sides.is_some())
        .collect();
    let Some(b) = borders.first() else {
        return;
    };
    let color = match (b.fill_type, &b.gradient) {
        (1, Some(g)) => {
            r.note("gradient border: drawn with its first colour");
            color_css(
                doc,
                &g.stops.first().and_then(|s| s.color).unwrap_or_default(),
                b.opacity(),
            )
        }
        _ => color_css(doc, &b.color.unwrap_or_default(), b.opacity()),
    };
    let dashed = style
        .border_options
        .as_ref()
        .is_some_and(|o| !o.dash_pattern.is_empty());
    let line = if dashed { "dashed" } else { "solid" };
    match (&b.sides, b.position) {
        (Some(sides), _) => {
            let [top, right, bottom, left] = sides.widths();
            for (side, w) in [("top", top), ("right", right), ("bottom", bottom), ("left", left)] {
                if w > 0.0 {
                    r.set(&format!("border-{side}"), format!("{} {line} {color}", px(w)));
                }
            }
        }
        (None, 2) => {
            r.set("outline", format!("{} {line} {color}", px(b.thickness())));
            r.set("outline-offset", "0");
        }
        (None, _) => r.set("border", format!("{} {line} {color}", px(b.thickness()))),
    }
    if borders.len() > 1 {
        r.note(format!("{} more borders", borders.len() - 1));
    }
}

fn shadows(doc: &Document, style: &Style, text: bool, r: &mut Rule) {
    let mut out: Vec<String> = Vec::new();
    for s in style.shadows.iter().filter(|s| s.is_enabled) {
        let c = color_css(doc, &s.color.unwrap_or_default(), 1.0);
        if text {
            out.push(format!(
                "{} {} {} {c}",
                px(s.offset_x),
                px(s.offset_y),
                px(s.blur_radius)
            ));
        } else {
            out.push(format!(
                "{} {} {} {} {c}",
                px(s.offset_x),
                px(s.offset_y),
                px(s.blur_radius),
                px(s.spread)
            ));
        }
    }
    if !text {
        for s in style.inner_shadows.iter().filter(|s| s.is_enabled) {
            let c = color_css(doc, &s.color.unwrap_or_default(), 1.0);
            out.push(format!(
                "inset {} {} {} {} {c}",
                px(s.offset_x),
                px(s.offset_y),
                px(s.blur_radius),
                px(s.spread)
            ));
        }
    }
    if !out.is_empty() {
        r.set(if text { "text-shadow" } else { "box-shadow" }, out.join(", "));
    }
}

/// The family, weight and style a PostScript font name (what Sketch stores) stands for: the
/// installed or embedded font's own family when one matches the name (a variable font's
/// `OpenSansRoman-Bold` is "Open Sans"), else a family guessed from the name.
pub(crate) fn font_face(doc: &Document, ps_name: &str) -> FontFace {
    let mut face = resolve_font(Some(&document_fonts(doc)), ps_name);
    if !face.exact {
        let base = ps_name.split('-').next().unwrap_or(ps_name);
        let mut candidates = family_candidates(base);
        face.family = candidates.swap_remove(if candidates.len() > 1 { 1 } else { 0 });
    }
    face
}

/// Replaces the PostScript names that [`TextInfo::to_json`] reports as `fontFamily`, on the
/// text and on each of its runs, with the family they stand for, as CSS uses. The name Sketch
/// stores is kept as `fontName` where it differs.
pub(crate) fn resolve_font_families(doc: &Document, text: &mut Value) {
    let resolve = |v: &mut Value| {
        let Some(ps_name) = v.get("fontFamily").and_then(Value::as_str).map(str::to_string) else {
            return;
        };
        let face = font_face(doc, &ps_name);
        if face.family != ps_name {
            v["fontName"] = json!(ps_name);
        }
        v["fontFamily"] = json!(face.family);
        if face.italic {
            v["italic"] = json!(true);
        }
    };
    resolve(text);
    if let Some(runs) = text.get_mut("runs").and_then(Value::as_array_mut) {
        runs.iter_mut().for_each(resolve);
    }
}

/// The font families the document's text uses (text layers on pages, in library symbols and
/// in text styles), most used first: each with its weights, whether any text is italic, the
/// PostScript names Sketch stores, how many text runs use it, and whether every one of those
/// fonts is installed or embedded where the server runs.
pub(crate) fn used_fonts(doc: &Document) -> Vec<Value> {
    struct Family {
        weights: std::collections::BTreeSet<u16>,
        names: std::collections::BTreeSet<String>,
        italic: bool,
        uses: usize,
        available: bool,
    }
    // Uses per (PostScript name, weight set on a variable font's axis).
    let mut runs: BTreeMap<(String, Option<u16>), usize> = BTreeMap::new();
    let mut add = |info: &TextInfo| {
        for r in &info.runs {
            *runs.entry((r.font_name.clone(), r.weight)).or_default() += 1;
        }
    };
    let foreign = doc
        .foreign_masters
        .iter()
        .flat_map(|f| std::iter::once(f.root).chain(doc.descendants(f.root)));
    for i in doc.page_nodes().chain(foreign) {
        let node = doc.node(i);
        if node.class() == "text" {
            add(&TextInfo::parse(
                &node.layer.attributed_string,
                &style::parse_raw(&node.layer.style),
            ));
        }
    }
    for s in doc.tokens.styles.iter().filter(|s| s.kind == StyleKind::Text) {
        add(&TextInfo::parse(&None, &style::parse_raw(&s.style)));
    }
    let mut families: BTreeMap<String, Family> = BTreeMap::new();
    for ((name, weight), uses) in runs {
        let face = font_face(doc, &name);
        let f = families.entry(face.family.clone()).or_insert(Family {
            weights: Default::default(),
            names: Default::default(),
            italic: false,
            uses: 0,
            available: true,
        });
        f.weights.insert(weight.unwrap_or(face.weight));
        f.names.insert(name);
        f.italic |= face.italic;
        f.uses += uses;
        f.available &= face.exact;
    }
    let mut out: Vec<(usize, Value)> = families
        .into_iter()
        .map(|(family, f)| {
            let mut v = json!({
                "family": family,
                "weights": f.weights,
                "fontNames": f.names,
                "uses": f.uses,
                "available": f.available,
            });
            if f.italic {
                v["italic"] = json!(true);
            }
            (f.uses, v)
        })
        .collect();
    out.sort_by_key(|o| std::cmp::Reverse(o.0));
    out.into_iter().map(|(_, v)| v).collect()
}

/// `font-family`, `font-weight` and `font-style` for a run, from [`font_face`].
fn font_decls(doc: &Document, run: &TextRun, r: &mut Rule) {
    let face = font_face(doc, &run.font_name);
    let family = &face.family;
    r.set("font-family", format!("\"{family}\""));
    let weight = run.weight.unwrap_or(face.weight);
    if weight != 400 {
        r.set("font-weight", weight.to_string());
    }
    if face.italic {
        r.set("font-style", "italic");
    }
}

fn text_info_decls(doc: &Document, info: &TextInfo, r: &mut Rule) {
    if let Some(run) = info.primary() {
        font_decls(doc, run, r);
        r.set("font-size", px(run.font_size));
        r.set("color", color_css(doc, &run.color, 1.0));
        if let Some(k) = run.kerning {
            r.set("letter-spacing", px(k));
        }
    }
    if let Some(h) = info.line_height {
        r.set("line-height", px(h));
    }
    match info.alignment {
        1 => r.set("text-align", "right"),
        2 => r.set("text-align", "center"),
        3 => r.set("text-align", "justify"),
        _ => {}
    }
    match info.text_transform {
        1 => r.set("text-transform", "uppercase"),
        2 => r.set("text-transform", "lowercase"),
        _ => {}
    }
    let mut deco = Vec::new();
    if info.underline {
        deco.push("underline");
    }
    if info.strikethrough {
        deco.push("line-through");
    }
    if !deco.is_empty() {
        r.set("text-decoration", deco.join(" "));
    }
}

fn text_decls(doc: &Document, idx: NodeIdx, style: &Style, ov: &Overrides, r: &mut Rule) -> TextInfo {
    let info = ov.text_info(doc, idx, style);
    text_info_decls(doc, &info, r);
    let mixed = info.runs.windows(2).any(|w| {
        w[0].font_name != w[1].font_name || w[0].font_size != w[1].font_size || w[0].color.hex() != w[1].color.hex()
    });
    if mixed {
        r.note("mixed text styles: the most used run is shown");
    }
    info
}

fn style_class(kind: StyleKind, name: &str) -> String {
    match kind {
        StyleKind::Text => format!("text-{}", css_name(name)),
        StyleKind::Layer => format!("style-{}", css_name(name)),
    }
}

fn write_rule(out: &mut String, selector: &str, comment: &str, rule: &Rule) {
    let _ = writeln!(out, "/* {comment} */");
    for note in &rule.notes {
        let _ = writeln!(out, "/* {note} */");
    }
    let _ = writeln!(out, "{selector} {{");
    for (p, v) in &rule.decls {
        let _ = writeln!(out, "  {p}: {v};");
    }
    out.push_str("}\n");
}

/// CSS rules for a layer and its descendants down to `max_depth`, at most `max_nodes` rules.
/// Instances are not expanded: their master's CSS comes from `getComponentSpec`.
/// CSS rules for `idx` and its descendants, in reading order. With `expand`, the layers
/// inside symbol instances follow each instance, as the instance shows them: layers its
/// overrides hide are left out, and layers they show lose `display: none`.
pub fn node_css(doc: &Document, idx: NodeIdx, max_depth: usize, max_nodes: usize, expand: bool) -> Value {
    let mut css = String::new();
    let mut used: HashSet<String> = HashSet::new();
    let mut count = 0usize;
    let mut truncated = false;
    let mut layout = LayoutEngine::new(doc);
    let mut stack = vec![(ShownNode::root_of(doc, idx), 0usize)];
    while let Some((shown, depth)) = stack.pop() {
        if count >= max_nodes {
            truncated = true;
            break;
        }
        let i = shown.idx;
        let inside_instance = shown.symbol_depth > 0;
        if inside_instance && !shown.is_visible(doc) {
            continue;
        }
        let node = doc.node(i);
        let mut class = css_name(node.name());
        if !used.insert(class.clone()) {
            let mut n = 2;
            while !used.insert(format!("{class}-{n}")) {
                n += 1;
            }
            class = format!("{class}-{n}");
        }
        let comment = format!("{} ({})", node.name(), node.id_str().unwrap_or(""));
        let mut rule = rule_for(
            doc,
            i,
            i == idx && !inside_instance,
            &shown.ov,
            shown.display_frame(),
            shown.parent_size,
        );
        if inside_instance {
            rule.decls.retain(|(p, v)| !(p == "display" && v == "none"));
        }
        write_rule(&mut css, &format!(".{class}"), &comment, &rule);
        count += 1;
        let opens = match node.class() {
            "shapeGroup" => false,
            "symbolInstance" => expand,
            _ => true,
        };
        if opens {
            // The topmost layer comes first in a stack and in reading order, so it is pushed last.
            let kids = shown.children(doc, expand, &mut layout);
            if depth < max_depth {
                stack.extend(kids.into_iter().rev().map(|c| (c, depth + 1)));
            } else if !kids.is_empty() {
                truncated = true;
            }
        }
    }
    json!({"nodeId": id_value(doc, idx), "css": css, "rules": count, "truncated": truncated})
}

/// Design tokens as CSS: colour variables as custom properties on `:root`, text styles as
/// `.text-*` classes and layer styles as `.style-*` classes.
pub fn tokens_css(doc: &Document, name_contains: Option<&str>) -> String {
    let query = name_contains.map(str::to_lowercase);
    let wanted = |name: &str| query.as_deref().is_none_or(|q| name.to_lowercase().contains(q));
    let mut css = String::new();
    let fonts: Vec<String> = used_fonts(doc)
        .iter()
        .filter(|f| wanted(f["family"].as_str().unwrap_or("")))
        .map(|f| {
            let weights: Vec<String> = f["weights"]
                .as_array()
                .into_iter()
                .flatten()
                .map(ToString::to_string)
                .collect();
            format!("{} {}", f["family"].as_str().unwrap_or(""), weights.join(", "))
        })
        .collect();
    if !fonts.is_empty() {
        let _ = writeln!(css, "/* Fonts used: {} */", fonts.join("; "));
    }
    let swatches: Vec<_> = doc.tokens.swatches.iter().filter(|s| wanted(&s.name)).collect();
    if !swatches.is_empty() {
        css.push_str(":root {\n");
        let mut seen = HashSet::new();
        for s in swatches {
            let name = css_name(&s.name);
            if seen.insert(name.clone()) {
                let mut color = s.color;
                color.swatch = None;
                let _ = writeln!(css, "  --{name}: {};", color_css(doc, &color, 1.0));
            }
        }
        css.push_str("}\n");
    }
    for s in doc.tokens.styles.iter().filter(|s| wanted(&s.name)) {
        let style: Style = style::parse_raw(&s.style);
        let mut r = Rule::default();
        match s.kind {
            StyleKind::Text => text_info_decls(doc, &TextInfo::parse(&None, &style), &mut r),
            StyleKind::Layer => {
                let fills: Vec<String> = style
                    .enabled_fills()
                    .filter(|f| !f.is_tint())
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .filter_map(|f| fill_css(doc, f, 100.0, 100.0))
                    .collect();
                if !fills.is_empty() {
                    r.set("background", fills.join(", "));
                }
                borders(doc, &style, &mut r);
                shadows(doc, &style, false, &mut r);
                if let Some(radii) = style.corner_radii() {
                    r.set("border-radius", radii.map(px).join(" "));
                }
            }
        }
        let mut comment = s.name.clone();
        if let Some(lib) = &s.library {
            let _ = write!(comment, " from {lib}");
        }
        write_rule(&mut css, &format!(".{}", style_class(s.kind, &s.name)), &comment, &r);
    }
    css
}

/// CSS of every layer in a master, keyed by its path of names below the master (`""` for
/// the master itself). Instances inside are not expanded.
fn master_rules(doc: &Document, master: NodeIdx, max_depth: usize) -> BTreeMap<String, BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![(master, String::new(), 0usize)];
    while let Some((i, path, depth)) = stack.pop() {
        let rule = rule_for(
            doc,
            i,
            i == master,
            &Overrides::default(),
            doc.node(i).frame(),
            doc.node(i).parent.map(|p| {
                let f = doc.node(p).frame();
                (f.width, f.height)
            }),
        );
        out.entry(path.clone())
            .or_insert_with(|| rule.decls.into_iter().collect());
        let node = doc.node(i);
        if depth < max_depth && node.class() != "symbolInstance" && node.class() != "shapeGroup" {
            for &c in &node.children {
                let name = doc.node(c).name();
                let child = if path.is_empty() {
                    name.to_string()
                } else {
                    format!("{path} / {name}")
                };
                stack.push((c, child, depth + 1));
            }
        }
    }
    out
}

/// The masters of the variant set that `symbol_id` belongs to, or of the set named `name`.
/// The variant set a symbolID or name belongs to, with its masters. A symbol outside any
/// variant set is a set of its own (`false` as the third value).
fn variant_set(
    doc: &Document,
    symbol_id: Option<&str>,
    name: Option<&str>,
) -> Result<(String, Vec<NodeIdx>, bool), String> {
    let set_of = |m: NodeIdx| -> Option<String> {
        doc.foreign_masters
            .iter()
            .find(|f| f.root == m)
            .and_then(|f| f.variant_set.clone())
            .or_else(|| {
                doc.node(m)
                    .parent
                    .filter(|&p| doc.node(p).layer.variant_properties.is_some())
                    .map(|p| doc.node(p).name().to_string())
            })
    };
    let all: Vec<NodeIdx> = doc
        .page_nodes()
        .filter(|&i| doc.node(i).class() == "symbolMaster")
        .chain(doc.foreign_masters.iter().map(|f| f.root))
        .collect();
    let set = match (symbol_id, name) {
        (Some(id), _) => {
            let master = doc
                .master_for_symbol(id)
                .ok_or_else(|| format!("No symbol master with symbolID {id}."))?;
            match set_of(master) {
                Some(set) => set,
                None => return Ok((doc.node(master).name().to_string(), vec![master], false)),
            }
        }
        (None, Some(n)) => n.to_string(),
        (None, None) => return Err("Give a symbolID or a variant set name.".into()),
    };
    let masters: Vec<NodeIdx> = all
        .iter()
        .copied()
        .filter(|&m| set_of(m).as_deref() == Some(set.as_str()))
        .collect();
    if masters.is_empty() {
        if let Some(&m) = all.iter().find(|&&m| doc.node(m).name() == set) {
            return Ok((set, vec![m], false));
        }
        return Err(format!(
            "No variant set or symbol named {set}. getSymbolMasters lists symbols and the variant set of each variant."
        ));
    }
    Ok((set, masters, true))
}

/// A variant set as a component spec: its properties and values, the CSS every variant
/// shares, and per variant only the CSS that differs, by layer path. A symbol outside any
/// variant set is a component with one variant (`standalone`): all its CSS is `shared`.
pub fn component_spec(doc: &Document, symbol_id: Option<&str>, name: Option<&str>, max_depth: usize) -> QueryResult {
    let (set, masters, is_set) = variant_set(doc, symbol_id, name)?;
    let rules: Vec<_> = masters.iter().map(|&m| master_rules(doc, m, max_depth)).collect();

    // Shared: declarations present with the same value in every variant.
    let mut base: BTreeMap<String, BTreeMap<String, String>> = rules[0].clone();
    for r in &rules[1..] {
        base.retain(|path, decls| match r.get(path) {
            Some(other) => {
                decls.retain(|p, v| other.get(p) == Some(v));
                true
            }
            None => false,
        });
    }
    base.retain(|_, d| !d.is_empty());

    let mut properties: Map<String, Value> = Map::new();
    let mut variants = Vec::new();
    for (&m, r) in masters.iter().zip(&rules) {
        let variant = tokens::variant_json(doc, m).unwrap_or(Value::Null);
        if let Some(props) = variant["properties"].as_object() {
            for (k, v) in props {
                let values = properties.entry(k.clone()).or_insert_with(|| json!([]));
                if let Some(list) = values.as_array_mut()
                    && !list.contains(v)
                {
                    list.push(v.clone());
                }
            }
        }
        let mut diff = Map::new();
        for (path, decls) in r {
            let shared = base.get(path);
            let own: Map<String, Value> = decls
                .iter()
                .filter(|(p, v)| shared.and_then(|s| s.get(*p)) != Some(*v))
                .map(|(p, v)| (p.clone(), json!(v)))
                .collect();
            if !own.is_empty() {
                diff.insert(
                    if path.is_empty() { "(root)".into() } else { path.clone() },
                    Value::Object(own),
                );
            }
        }
        let node = doc.node(m);
        let f = node.frame();
        variants.push(json!({
            "name": node.name(),
            "symbolID": node.layer.symbol_id,
            "properties": variant["properties"],
            "size": {"width": f.width, "height": f.height},
            "differences": diff,
        }));
    }
    let base: Map<String, Value> = base
        .into_iter()
        .map(|(path, decls)| {
            let key = if path.is_empty() { "(root)".to_string() } else { path };
            (key, json!(decls))
        })
        .collect();
    let mut v = json!({"set": set, "properties": properties, "shared": base, "variants": variants});
    if !is_set {
        v["standalone"] = json!(true);
    }
    if let Some(lib) = doc
        .foreign_masters
        .iter()
        .find(|f| f.root == masters[0])
        .and_then(|f| f.library.as_ref())
    {
        v["library"] = json!(lib);
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn css_names() {
        assert_eq!(css_name("Brand/Primary"), "brand-primary");
        assert_eq!(css_name("Snabbbeställning / Rad"), "snabbbestallning-rad");
        assert_eq!(css_name("01 – Hero"), "l-01-hero");
        assert_eq!(css_name("///"), "layer");
    }
}
