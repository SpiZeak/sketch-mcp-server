//! Renders layers to SVG, and rasterises that SVG to PNG with resvg.

pub mod fonts;
pub mod geometry;

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write;
use std::sync::Arc;

use base64::Engine;
use resvg::{tiny_skia, usvg};
use serde::Deserialize;
use serde_json::Value;

use crate::analysis;
use crate::sketch::document::{Document, NodeIdx};
use crate::sketch::loader::AssetReader;
use crate::sketch::raw::{Frame, Layer};
use crate::sketch::style::{self, Border, Color, Gradient, Style, TextInfo, TextRun};
use fonts::{FontFace, FontSet};
use geometry::n;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Png,
    Svg,
}

#[derive(Debug, Clone, Copy)]
pub struct RenderOptions {
    pub format: Format,
    pub scale: f64,
    /// Longest side of the PNG in pixels; the scale is reduced to fit.
    pub max_size: u32,
}

pub struct Png {
    pub data: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub scale: f64,
}

pub struct Rendered {
    pub width: f64,
    pub height: f64,
    pub svg: String,
    pub png: Option<Png>,
    pub warnings: Vec<String>,
}

const MAX_SYMBOL_DEPTH: usize = 16;
/// Upper bound on layers emitted per render, so pathological symbol nesting stays bounded.
const MAX_EMITTED_LAYERS: usize = 200_000;
const MAX_PIXELS: u64 = 64_000_000;

pub fn render(doc: &Document, idx: NodeIdx, opts: &RenderOptions) -> Result<Rendered, String> {
    let node = doc.node(idx);
    let (view, body_frame) = if doc.is_page(idx) {
        let bbox = page_bounds(doc, idx).ok_or("This page has no visible layers to render")?;
        // The page keeps its own size so its children are not re-laid-out.
        let f = node.frame();
        (
            bbox,
            Frame {
                x: 0.0,
                y: 0.0,
                width: f.width,
                height: f.height,
            },
        )
    } else {
        let f = node.frame();
        let local = Frame {
            x: 0.0,
            y: 0.0,
            width: f.width,
            height: f.height,
        };
        (local, local)
    };
    if view.width <= 0.0 || view.height <= 0.0 {
        return Err(format!(
            "{} has zero size and cannot be rendered",
            node.id_str().unwrap_or("This node")
        ));
    }

    let fonts = (opts.format == Format::Png).then(|| fonts::document_fonts(doc));
    let mut ctx = Ctx {
        doc,
        embed_images: opts.format == Format::Png,
        defs: String::new(),
        next_id: 0,
        assets: None,
        assets_failed: false,
        fonts: fonts.clone(),
        font_cache: HashMap::new(),
        warnings: BTreeSet::new(),
        symbol_depth: 0,
        active_masters: Vec::new(),
        emitted: 0,
    };
    let mut body = String::new();
    ctx.emit(idx, body_frame, &Overrides::default(), true, &mut body);

    let mut svg = String::with_capacity(body.len() + ctx.defs.len() + 256);
    let _ = write!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{}" height="{}" viewBox="{} {} {} {}">"#,
        n(view.width),
        n(view.height),
        n(view.x),
        n(view.y),
        n(view.width),
        n(view.height)
    );
    if !ctx.defs.is_empty() {
        let _ = write!(svg, "<defs>{}</defs>", ctx.defs);
    }
    svg.push_str(&body);
    svg.push_str("</svg>");

    let png = match fonts {
        Some(fonts) => Some(rasterize(&svg, view.width, view.height, opts, fonts)?),
        None => None,
    };
    Ok(Rendered {
        width: view.width,
        height: view.height,
        svg,
        png,
        warnings: ctx.warnings.into_iter().collect(),
    })
}

fn page_bounds(doc: &Document, page: NodeIdx) -> Option<Frame> {
    let mut bounds: Option<(f64, f64, f64, f64)> = None;
    for &c in &doc.node(page).children {
        let node = doc.node(c);
        let f = node.frame();
        if !node.layer.is_visible || f.width <= 0.0 || f.height <= 0.0 {
            continue;
        }
        let b = (f.x, f.y, f.x + f.width, f.y + f.height);
        bounds = Some(match bounds {
            None => b,
            Some(a) => (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)),
        });
    }
    bounds.map(|(x0, y0, x1, y1)| Frame {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    })
}

fn rasterize(svg: &str, w: f64, h: f64, opts: &RenderOptions, fonts: Arc<FontSet>) -> Result<Png, String> {
    let mut scale = if opts.scale.is_finite() {
        opts.scale.clamp(0.01, 16.0)
    } else {
        1.0
    };
    let longest = w.max(h);
    if longest * scale > f64::from(opts.max_size) {
        scale = f64::from(opts.max_size) / longest;
    }
    let pw = ((w * scale).round() as u32).max(1);
    let ph = ((h * scale).round() as u32).max(1);
    if u64::from(pw) * u64::from(ph) > MAX_PIXELS {
        return Err(format!(
            "Requested image of {pw}x{ph} pixels is too large; lower scale or maxSize"
        ));
    }
    let font_resolver = fonts::Resolver::new(fonts);
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_data: usvg::ImageHrefResolver::default_data_resolver(),
            // Only embedded data URIs are allowed; never read files referenced by the SVG.
            resolve_string: Box::new(|_, _, _| None),
        },
        font: &font_resolver,
    };
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default(), &resolvers)
        .map_err(|e| format!("Failed to build SVG for rasterising: {e}"))?;
    let mut pixmap = tiny_skia::Pixmap::new(pw, ph).ok_or("Failed to allocate image")?;
    // Opaque base: some image pipelines composite transparency onto black, hiding dark layers.
    pixmap.fill(tiny_skia::Color::WHITE);
    let size = tree.size();
    let transform = tiny_skia::Transform::from_scale(pw as f32 / size.width(), ph as f32 / size.height());
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let data = pixmap.encode_png().map_err(|e| format!("Failed to encode PNG: {e}"))?;
    Ok(Png {
        data,
        width: pw,
        height: ph,
        scale,
    })
}

// ---------------------------------------------------------------------------------------
// Symbol overrides

/// Override values keyed by (layer path relative to the current master, property).
#[derive(Debug, Default, Clone)]
struct Overrides(HashMap<(String, String), Value>);

impl Overrides {
    fn from_instance(doc: &Document, idx: NodeIdx) -> Self {
        let mut map = HashMap::new();
        for o in style::parse_overrides(&doc.node(idx).layer.override_values) {
            if let Some((path, prop)) = o.override_name.rsplit_once('_') {
                map.insert((path.to_string(), prop.to_string()), o.value);
            }
        }
        Self(map)
    }

    /// Overrides from an outer instance that target the layer `id`'s subtree, re-rooted at
    /// that layer, layered on top of `self`.
    fn with_outer(mut self, outer: &Overrides, id: &str) -> Self {
        let prefix = format!("{id}/");
        for ((path, prop), v) in &outer.0 {
            if let Some(rest) = path.strip_prefix(&prefix) {
                self.0.insert((rest.to_string(), prop.clone()), v.clone());
            }
        }
        self
    }

    fn get(&self, id: &str, prop: &str) -> Option<&Value> {
        self.0.get(&(id.to_string(), prop.to_string()))
    }
}

// ---------------------------------------------------------------------------------------
// SVG emission

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // Control characters are not allowed in XML 1.0.
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

fn is_shape(class: &str) -> bool {
    matches!(
        class,
        "rectangle" | "oval" | "shapePath" | "triangle" | "star" | "polygon"
    )
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ImageRef {
    #[serde(rename = "_ref")]
    reference: Option<String>,
    data: Option<InlineData>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct InlineData {
    #[serde(rename = "_data")]
    data: Option<String>,
}

fn sniff_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF8") {
        Some("image/gif")
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

fn transform_attr(frame: Frame, layer: &Layer) -> String {
    let mut t = String::new();
    if frame.x != 0.0 || frame.y != 0.0 {
        let _ = write!(t, "translate({} {})", n(frame.x), n(frame.y));
    }
    let flip = layer.is_flipped_horizontal || layer.is_flipped_vertical;
    if layer.rotation != 0.0 || flip {
        let (cx, cy) = (frame.width / 2.0, frame.height / 2.0);
        let _ = write!(t, " translate({} {})", n(cx), n(cy));
        if layer.rotation != 0.0 {
            // Sketch rotation is counter-clockwise; SVG's is clockwise.
            let _ = write!(t, " rotate({})", n(-layer.rotation));
        }
        if flip {
            let sx = if layer.is_flipped_horizontal { -1 } else { 1 };
            let sy = if layer.is_flipped_vertical { -1 } else { 1 };
            let _ = write!(t, " scale({sx} {sy})");
        }
        let _ = write!(t, " translate({} {})", n(-cx), n(-cy));
    }
    t.trim().to_string()
}

struct Ctx<'a> {
    doc: &'a Document,
    embed_images: bool,
    defs: String,
    next_id: usize,
    assets: Option<AssetReader>,
    assets_failed: bool,
    fonts: Option<Arc<FontSet>>,
    font_cache: HashMap<String, FontFace>,
    warnings: BTreeSet<String>,
    symbol_depth: usize,
    /// Masters currently being expanded, to detect symbols that contain themselves.
    active_masters: Vec<NodeIdx>,
    emitted: usize,
}

impl Ctx<'_> {
    fn id(&mut self, prefix: &str) -> String {
        self.next_id += 1;
        format!("{prefix}{}", self.next_id)
    }

    fn warn(&mut self, msg: impl Into<String>) {
        self.warnings.insert(msg.into());
    }

    fn read_asset(&mut self, reference: &str) -> Option<Vec<u8>> {
        if self.assets.is_none() && !self.assets_failed {
            match AssetReader::open(&self.doc.source) {
                Ok(r) => self.assets = Some(r),
                Err(e) => {
                    self.assets_failed = true;
                    self.warn(format!("Cannot read document assets: {e:#}"));
                }
            }
        }
        match self.assets.as_mut()?.read(reference) {
            Ok(bytes) => bytes,
            Err(e) => {
                self.warn(format!("{e:#}"));
                None
            }
        }
    }

    /// Bytes of an image reference (`{"_ref": "images/.."}` or inline `{"data": {"_data": base64}}`).
    fn image_bytes(&mut self, image: &Value) -> Option<Vec<u8>> {
        let r: ImageRef = serde_json::from_value(image.clone()).unwrap_or_default();
        if let Some(data) = r.data.and_then(|d| d.data) {
            return base64::engine::general_purpose::STANDARD.decode(data.trim()).ok();
        }
        let reference = r.reference?;
        let bytes = self.read_asset(&reference);
        if bytes.is_none() {
            self.warn(format!("Image {reference} is missing from the document"));
        }
        bytes
    }

    fn image_element(&mut self, image: &Value, w: f64, h: f64, aspect: &str) -> Option<String> {
        if !self.embed_images {
            return None;
        }
        let bytes = self.image_bytes(image)?;
        let Some(mime) = sniff_mime(&bytes) else {
            self.warn("Skipped an image in an unsupported format (only PNG, JPEG, GIF and WebP render)");
            return None;
        };
        let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
        Some(format!(
            r#"<image width="{}" height="{}" preserveAspectRatio="{aspect}" xlink:href="data:{mime};base64,{data}"/>"#,
            n(w),
            n(h)
        ))
    }

    fn font(&mut self, ps_name: &str) -> FontFace {
        if let Some(f) = self.font_cache.get(ps_name) {
            return f.clone();
        }
        let face = fonts::resolve_font(self.fonts.as_deref(), ps_name);
        self.font_cache.insert(ps_name.to_string(), face.clone());
        face
    }

    fn emit(&mut self, idx: NodeIdx, frame: Frame, ov: &Overrides, root: bool, out: &mut String) {
        self.emitted += 1;
        if self.emitted > MAX_EMITTED_LAYERS {
            if self.emitted == MAX_EMITTED_LAYERS + 1 {
                self.warn("Rendering stopped early: the layer tree (with symbols expanded) is too large");
            }
            return;
        }
        let doc = self.doc;
        let node = doc.node(idx);
        let layer = &node.layer;
        let class = node.class();
        if (!root && !layer.is_visible) || matches!(class, "slice" | "MSImmutableHotspotLayer") {
            return;
        }
        let style = analysis::node_style(doc, idx);
        let mut attrs = String::new();
        if !root {
            let t = transform_attr(frame, layer);
            if !t.is_empty() {
                let _ = write!(attrs, r#" transform="{t}""#);
            }
        }
        let opacity = style.opacity();
        if opacity < 1.0 {
            let _ = write!(attrs, r#" opacity="{}""#, n(opacity.max(0.0)));
        }
        if let Some(filter) = self.effects(&style, frame) {
            let _ = write!(attrs, r#" filter="url(#{filter})""#);
        }

        let (w, h) = (frame.width, frame.height);
        let local = Frame {
            x: 0.0,
            y: 0.0,
            width: w,
            height: h,
        };
        let original = node.frame();
        let mut body = String::new();
        match class {
            "artboard" | "symbolMaster" => {
                match analysis::background_color(doc, idx) {
                    Some(bg) => body.push_str(&solid_rect(local, &bg)),
                    None if root => body.push_str(&solid_rect(
                        local,
                        &Color {
                            red: 1.0,
                            green: 1.0,
                            blue: 1.0,
                            alpha: 1.0,
                        },
                    )),
                    None => {}
                }
                let mut kids = String::new();
                self.emit_children(idx, (original.width, original.height), (w, h), ov, &mut kids);
                if !kids.is_empty() {
                    let clip = self.clip_path(&geometry::rect_path(local, [0.0; 4]), "nonzero", "");
                    let _ = write!(body, r#"<g clip-path="url(#{clip})">{kids}</g>"#);
                }
            }
            "shapeGroup" => {
                let (d, rule) = self.compound_path(idx, local);
                if !d.is_empty() {
                    self.paint(&d, rule, &style, local, true, &mut body);
                }
            }
            c if is_shape(c) => {
                let (d, closed) = self.shape_path(idx, local);
                let rule = if style.winding_rule == 1 { "evenodd" } else { "nonzero" };
                self.paint(&d, rule, &style, local, closed, &mut body);
            }
            "text" => self.emit_text(idx, local, &style, ov, &mut body),
            "bitmap" => self.emit_bitmap(idx, local, &mut body),
            "symbolInstance" => self.emit_instance(idx, local, ov, &mut body),
            _ => self.emit_children(idx, (original.width, original.height), (w, h), ov, &mut body),
        }
        if body.is_empty() {
            return;
        }
        if attrs.is_empty() {
            out.push_str(&body);
        } else {
            let _ = write!(out, "<g{attrs}>{body}</g>");
        }
    }

    /// Children of `parent`, re-laid-out from `old` to `new` parent size, with clipping masks
    /// applied to the siblings above each mask layer.
    fn emit_children(&mut self, parent: NodeIdx, old: (f64, f64), new: (f64, f64), ov: &Overrides, out: &mut String) {
        let doc = self.doc;
        let mut clip: Option<String> = None;
        for &c in &doc.node(parent).children {
            let node = doc.node(c);
            if node.layer.should_break_mask_chain {
                clip = None;
            }
            let frame = geometry::constrain(node.frame(), node.layer.resizing_constraint, old, new);
            let mut s = String::new();
            self.emit(c, frame, ov, false, &mut s);
            match &clip {
                Some(id) if !s.is_empty() => {
                    let _ = write!(out, r#"<g clip-path="url(#{id})">{s}</g>"#);
                }
                _ => out.push_str(&s),
            }
            if node.layer.has_clipping_mask && node.layer.is_visible {
                clip = Some(self.mask_clip(c, frame));
            }
        }
    }

    fn mask_clip(&mut self, idx: NodeIdx, frame: Frame) -> String {
        let doc = self.doc;
        let node = doc.node(idx);
        let local = Frame {
            x: 0.0,
            y: 0.0,
            width: frame.width,
            height: frame.height,
        };
        let (d, rule) = match node.class() {
            "shapeGroup" => self.compound_path(idx, local),
            c if is_shape(c) => {
                let (d, _) = self.shape_path(idx, local);
                (d, "nonzero")
            }
            _ => (geometry::rect_path(local, [0.0; 4]), "nonzero"),
        };
        let t = transform_attr(frame, &node.layer);
        let t = if t.is_empty() {
            String::new()
        } else {
            format!(r#" transform="{t}""#)
        };
        self.clip_path(&d, rule, &t)
    }

    fn clip_path(&mut self, d: &str, rule: &str, transform: &str) -> String {
        let id = self.id("c");
        let _ = write!(
            self.defs,
            r#"<clipPath id="{id}"><path d="{d}" clip-rule="{rule}"{transform}/></clipPath>"#
        );
        id
    }

    fn shape_path(&self, idx: NodeIdx, f: Frame) -> (String, bool) {
        let doc = self.doc;
        let node = doc.node(idx);
        let layer = &node.layer;
        let class = node.class();
        let legacy = style::parse_legacy_path(&layer.path);
        let closed = layer.is_closed.or(legacy.is_closed).unwrap_or(class != "shapePath");
        if class == "rectangle" {
            let radii = match analysis::corner_radii(doc, idx) {
                Some(r) if r.len() == 4 => [r[0], r[1], r[2], r[3]],
                Some(r) => [r.iter().cloned().fold(0.0, f64::max); 4],
                None => [0.0; 4],
            };
            return (geometry::rect_path(f, radii), true);
        }
        let points = style::parse_points(&layer.points, &layer.path);
        if !points.is_empty() {
            return (geometry::points_path(&points, closed, f), closed);
        }
        if let Some(d) = legacy.path_data.as_deref().and_then(geometry::sanitize_path_data) {
            return (d, closed);
        }
        if class == "oval" {
            return (geometry::ellipse_path(f), true);
        }
        (geometry::rect_path(f, [0.0; 4]), true)
    }

    /// One path for a shape group: its child shapes offset into the group's space. Rotated
    /// children are drawn unrotated, and boolean operations are approximated by fill rule.
    fn compound_path(&mut self, idx: NodeIdx, f: Frame) -> (String, &'static str) {
        let doc = self.doc;
        let mut d = String::new();
        let mut evenodd = false;
        let mut approximated = false;
        for (i, &c) in doc.node(idx).children.iter().enumerate() {
            let child = doc.node(c);
            if !child.layer.is_visible {
                continue;
            }
            let cf = child.frame();
            let placed = Frame {
                x: f.x + cf.x,
                y: f.y + cf.y,
                width: cf.width,
                height: cf.height,
            };
            let path = if child.class() == "shapeGroup" {
                self.compound_path(c, placed).0
            } else {
                self.shape_path(c, placed).0
            };
            d.push_str(&path);
            if i > 0 {
                match child.layer.boolean_operation.unwrap_or(-1) {
                    1 | 3 => evenodd = true,
                    2 => approximated = true,
                    _ => {}
                }
            }
            approximated |= child.layer.rotation != 0.0;
        }
        if approximated {
            self.warn("Some combined shapes (intersections or rotated parts) are approximated");
        }
        (d, if evenodd { "evenodd" } else { "nonzero" })
    }

    fn gradient(&mut self, g: &Gradient, f: Frame) -> String {
        let id = self.id("g");
        let mut stops: Vec<_> = g.stops.iter().collect();
        stops.sort_by(|a, b| a.position.total_cmp(&b.position));
        let mut stop_xml = String::new();
        for s in stops {
            let c = s.color.unwrap_or_default();
            let _ = write!(
                stop_xml,
                r#"<stop offset="{}" stop-color="{}" stop-opacity="{}"/>"#,
                n(s.position.clamp(0.0, 1.0)),
                c.hex_rgb(),
                n(c.alpha)
            );
        }
        let (fx, fy) = g.from_point();
        let (tx, ty) = g.to_point();
        let (x1, y1) = (f.x + fx * f.width, f.y + fy * f.height);
        let (x2, y2) = (f.x + tx * f.width, f.y + ty * f.height);
        if g.gradient_type == 1 {
            let r = ((x2 - x1).powi(2) + (y2 - y1).powi(2)).sqrt().max(0.001);
            let _ = write!(
                self.defs,
                r#"<radialGradient id="{id}" gradientUnits="userSpaceOnUse" cx="{}" cy="{}" r="{}">{stop_xml}</radialGradient>"#,
                n(x1),
                n(y1),
                n(r)
            );
        } else {
            if g.gradient_type == 2 {
                self.warn("Angular gradients are drawn as linear gradients");
            }
            let _ = write!(
                self.defs,
                r#"<linearGradient id="{id}" gradientUnits="userSpaceOnUse" x1="{}" y1="{}" x2="{}" y2="{}">{stop_xml}</linearGradient>"#,
                n(x1),
                n(y1),
                n(x2),
                n(y2)
            );
        }
        id
    }

    /// `(paint, opacity)` for a solid or gradient fill/border.
    fn paint_server(
        &mut self,
        fill_type: i64,
        color: Option<Color>,
        gradient: Option<&Gradient>,
        opacity: f64,
        f: Frame,
    ) -> (String, f64) {
        match (fill_type, gradient) {
            (1, Some(g)) => (format!("url(#{})", self.gradient(g, f)), opacity),
            _ => {
                let c = color.unwrap_or_default();
                (c.hex_rgb(), c.alpha * opacity)
            }
        }
    }

    fn paint(&mut self, d: &str, rule: &str, style: &Style, f: Frame, closed: bool, out: &mut String) {
        for fill in style.enabled_fills() {
            match fill.fill_type {
                0 | 1 => {
                    let (paint, opacity) =
                        self.paint_server(fill.fill_type, fill.color, fill.gradient.as_ref(), fill.opacity(), f);
                    let _ = write!(out, r#"<path d="{d}" fill="{paint}" fill-rule="{rule}""#);
                    if opacity < 1.0 {
                        let _ = write!(out, r#" fill-opacity="{}""#, n(opacity.max(0.0)));
                    }
                    out.push_str("/>");
                }
                4 => {
                    let aspect = match fill.pattern_fill_type {
                        2 => "none",
                        3 => "xMidYMid meet",
                        _ => "xMidYMid slice",
                    };
                    let image = fill.image.clone().unwrap_or(Value::Null);
                    if let Some(img) = self.image_element(&image, f.width, f.height, aspect) {
                        let clip = self.clip_path(d, rule, "");
                        let op = fill.opacity();
                        let op = if op < 1.0 {
                            format!(r#" opacity="{}""#, n(op))
                        } else {
                            String::new()
                        };
                        let _ = write!(
                            out,
                            r#"<g clip-path="url(#{clip})"{op}><g transform="translate({} {})">{img}</g></g>"#,
                            n(f.x),
                            n(f.y)
                        );
                    } else if !self.embed_images {
                        let _ = write!(out, r##"<path d="{d}" fill="#d9d9d9" fill-rule="{rule}"/>"##);
                    }
                }
                _ => {}
            }
        }
        let options = style.border_options.clone().unwrap_or_default();
        for border in style.enabled_borders() {
            let svg = self.stroke(d, rule, border, &options, f, closed);
            out.push_str(&svg);
        }
    }

    /// SVG for one border of the shape `d`, positioned inside, centred or outside.
    fn stroke(
        &mut self,
        d: &str,
        rule: &str,
        border: &Border,
        options: &style::BorderOptions,
        f: Frame,
        closed: bool,
    ) -> String {
        let mut out = String::new();
        let t = border.thickness();
        if t <= 0.0 {
            return out;
        }
        let (paint, opacity) = self.paint_server(
            border.fill_type,
            border.color,
            border.gradient.as_ref(),
            border.opacity(),
            f,
        );
        let mut attrs = format!(r#" fill="none" stroke="{paint}""#);
        if opacity < 1.0 {
            let _ = write!(attrs, r#" stroke-opacity="{}""#, n(opacity.max(0.0)));
        }
        if !options.dash_pattern.is_empty() {
            let dash: Vec<String> = options.dash_pattern.iter().map(|v| n(*v)).collect();
            let _ = write!(attrs, r#" stroke-dasharray="{}""#, dash.join(" "));
        }
        match options.line_cap_style {
            1 => attrs.push_str(r#" stroke-linecap="round""#),
            2 => attrs.push_str(r#" stroke-linecap="square""#),
            _ => {}
        }
        match options.line_join_style {
            1 => attrs.push_str(r#" stroke-linejoin="round""#),
            2 => attrs.push_str(r#" stroke-linejoin="bevel""#),
            _ => {}
        }
        match (closed, border.position) {
            // Inside: a double-width stroke clipped to the shape.
            (true, 1) => {
                let clip = self.clip_path(d, rule, "");
                let _ = write!(
                    &mut out,
                    r#"<g clip-path="url(#{clip})"><path d="{d}"{attrs} stroke-width="{}"/></g>"#,
                    n(t * 2.0)
                );
            }
            // Outside: a double-width stroke masked to everything but the shape.
            (true, 2) => {
                let id = self.id("m");
                let pad = t * 2.0 + 1.0;
                let _ = write!(
                    self.defs,
                    r#"<mask id="{id}" maskUnits="userSpaceOnUse" x="{x}" y="{y}" width="{w}" height="{h}"><rect x="{x}" y="{y}" width="{w}" height="{h}" fill="white"/><path d="{d}" fill="black" fill-rule="{rule}"/></mask>"#,
                    x = n(f.x - pad),
                    y = n(f.y - pad),
                    w = n(f.width + pad * 2.0),
                    h = n(f.height + pad * 2.0),
                );
                let _ = write!(
                    &mut out,
                    r#"<g mask="url(#{id})"><path d="{d}"{attrs} stroke-width="{}"/></g>"#,
                    n(t * 2.0)
                );
            }
            _ => {
                let _ = write!(out, r#"<path d="{d}"{attrs} stroke-width="{}"/>"#, n(t));
            }
        }
        out
    }

    /// A filter for drop shadows and gaussian layer blur, sized to the layer plus the
    /// effects' reach so zero-height layers (lines) still render.
    fn effects(&mut self, style: &Style, f: Frame) -> Option<String> {
        let shadows: Vec<_> = style.shadows.iter().filter(|s| s.is_enabled).collect();
        let blur = style
            .blur
            .as_ref()
            .filter(|b| b.is_enabled && b.blur_type == 0)
            .map(|b| b.radius.unwrap_or(10.0))
            .filter(|r| *r > 0.0);
        if shadows.is_empty() && blur.is_none() {
            return None;
        }
        if style.blur.as_ref().is_some_and(|b| b.is_enabled && b.blur_type != 0) {
            self.warn("Background and motion blurs are not rendered");
        }
        let border_reach = style
            .enabled_borders()
            .map(|b| match b.position {
                1 => 0.0,
                2 => b.thickness(),
                _ => b.thickness() / 2.0,
            })
            .fold(0.0, f64::max);
        let reach = shadows
            .iter()
            .map(|s| s.blur_radius * 2.0 + s.offset_x.abs().max(s.offset_y.abs()) + s.spread.abs())
            .fold(blur.unwrap_or(0.0) * 2.0, f64::max)
            + border_reach
            + 2.0;
        let id = self.id("f");
        let mut fx = format!(
            r#"<filter id="{id}" filterUnits="userSpaceOnUse" x="{}" y="{}" width="{}" height="{}" color-interpolation-filters="sRGB">"#,
            n(-reach),
            n(-reach),
            n(f.width + reach * 2.0),
            n(f.height + reach * 2.0)
        );
        let source = match blur {
            Some(r) => {
                let _ = write!(
                    fx,
                    r#"<feGaussianBlur in="SourceGraphic" stdDeviation="{}" result="blurred"/>"#,
                    n(r / 2.0)
                );
                "blurred"
            }
            None => "SourceGraphic",
        };
        let mut merge = String::new();
        for (i, s) in shadows.iter().enumerate() {
            let c = s.color.unwrap_or_default();
            let _ = write!(
                fx,
                r#"<feGaussianBlur in="SourceAlpha" stdDeviation="{}"/><feOffset dx="{}" dy="{}" result="o{i}"/><feFlood flood-color="{}" flood-opacity="{}"/><feComposite in2="o{i}" operator="in" result="s{i}"/>"#,
                n(s.blur_radius / 2.0),
                n(s.offset_x),
                n(s.offset_y),
                c.hex_rgb(),
                n(c.alpha)
            );
            let _ = write!(merge, r#"<feMergeNode in="s{i}"/>"#);
        }
        if !shadows.is_empty() {
            let _ = write!(fx, r#"<feMerge>{merge}<feMergeNode in="{source}"/></feMerge>"#);
        }
        fx.push_str("</filter>");
        self.defs.push_str(&fx);
        Some(id)
    }

    fn emit_bitmap(&mut self, idx: NodeIdx, f: Frame, out: &mut String) {
        let image: Value = self
            .doc
            .node(idx)
            .layer
            .image
            .as_ref()
            .and_then(|r| serde_json::from_str(r.get()).ok())
            .unwrap_or(Value::Null);
        match self.image_element(&image, f.width, f.height, "none") {
            Some(img) => out.push_str(&img),
            None => {
                let _ = write!(
                    out,
                    r##"<rect width="{}" height="{}" fill="#d9d9d9"/><path d="M0 0L{} {}M{} 0L0 {}" stroke="#a6a6a6"/>"##,
                    n(f.width),
                    n(f.height),
                    n(f.width),
                    n(f.height),
                    n(f.width),
                    n(f.height)
                );
            }
        }
    }

    fn emit_instance(&mut self, idx: NodeIdx, f: Frame, ov: &Overrides, out: &mut String) {
        let doc = self.doc;
        let node = doc.node(idx);
        let id = node.id_str().unwrap_or("");
        let symbol_id = match ov.get(id, "symbolID") {
            Some(Value::String(s)) => s.clone(),
            _ => node.layer.symbol_id.clone().unwrap_or_default(),
        };
        // An empty symbolID override hides the nested symbol.
        if symbol_id.is_empty() {
            return;
        }
        let Some(master) = doc.master_for_symbol(&symbol_id) else {
            self.warn(format!(
                "Symbol master {symbol_id} is not in this document; drawn as a placeholder"
            ));
            let _ = write!(
                out,
                r##"<rect width="{}" height="{}" fill="#eeeeee" stroke="#999999" stroke-dasharray="3 3"/>"##,
                n(f.width),
                n(f.height)
            );
            return;
        };
        if self.active_masters.contains(&master) {
            self.warn(format!(
                "Symbol {} contains an instance of itself; the nested copy was skipped",
                doc.node(master).name()
            ));
            return;
        }
        if self.symbol_depth >= MAX_SYMBOL_DEPTH {
            self.warn("Symbol nesting is too deep; inner symbols were skipped");
            return;
        }
        let inner = Overrides::from_instance(doc, idx).with_outer(ov, id);
        let mf = doc.node(master).frame();
        let master_layer = &doc.node(master).layer;
        if master_layer.include_background_color_in_instance
            && let Some(bg) = analysis::background_color(doc, master)
        {
            out.push_str(&solid_rect(f, &bg));
        }
        // A scaled instance lays the master out at size/scale, then scales the result up.
        let scale = node.layer.scale.filter(|s| s.is_finite() && *s > 0.0).unwrap_or(1.0);
        self.active_masters.push(master);
        self.symbol_depth += 1;
        let mut kids = String::new();
        self.emit_children(
            master,
            (mf.width, mf.height),
            (f.width / scale, f.height / scale),
            &inner,
            &mut kids,
        );
        self.active_masters.pop();
        self.symbol_depth -= 1;
        if !kids.is_empty() {
            if scale != 1.0 {
                kids = format!(r#"<g transform="scale({})">{kids}</g>"#, n(scale));
            }
            let clip = self.clip_path(&geometry::rect_path(f, [0.0; 4]), "nonzero", "");
            let _ = write!(out, r#"<g clip-path="url(#{clip})">{kids}</g>"#);
        }
    }

    fn emit_text(&mut self, idx: NodeIdx, f: Frame, style: &Style, ov: &Overrides, out: &mut String) {
        let node = self.doc.node(idx);
        let mut info = TextInfo::parse(&node.layer.attributed_string, style);
        if let Some(Value::String(s)) = node.id_str().and_then(|id| ov.get(id, "stringValue")) {
            let mut run = info.primary().cloned().unwrap_or_else(|| default_run(0));
            run.start = 0;
            run.end = s.len();
            info.content = s.clone();
            info.runs = vec![run];
        }
        if info.runs.is_empty() && !info.content.is_empty() {
            info.runs.push(default_run(info.content.len()));
        }
        let wraps = matches!(node.layer.text_behaviour, Some(1) | Some(2));
        let lines = layout_lines(&info, wraps, f.width);
        let (anchor, x) = match info.alignment {
            1 => ("end", f.width),
            2 => ("middle", f.width / 2.0),
            _ => ("start", 0.0),
        };
        let mut body = String::new();
        let mut y = 0.0;
        for line in &lines {
            let size = line.iter().map(|(_, r)| info.runs[*r].font_size).fold(0.0, f64::max);
            let size = if size > 0.0 { size } else { style::DEFAULT_FONT_SIZE };
            let lh = info.line_height.unwrap_or(size * 1.2);
            let baseline = y + lh / 2.0 + size * 0.35;
            y += lh;
            if line.iter().all(|(t, _)| t.trim().is_empty()) {
                continue;
            }
            let _ = write!(body, r#"<tspan x="{}" y="{}">"#, n(x), n(baseline));
            for (text, r) in line {
                let run = &info.runs[*r];
                let face = self.font(&run.font_name);
                let text = match info.text_transform {
                    1 => text.to_uppercase(),
                    2 => text.to_lowercase(),
                    _ => text.clone(),
                };
                let mut families = vec![face.family.clone()];
                // A missing CJK font would otherwise fall back to a Latin face first.
                if !face.exact
                    && fonts::has_cjk(&text)
                    && let Some(cjk) = self.fonts.as_ref().and_then(|f| f.cjk_family.clone())
                {
                    families.push(cjk);
                }
                let family_list: String = families
                    .iter()
                    .map(|f| format!("'{}', ", esc(&f.replace(['\'', '"'], ""))))
                    .collect();
                let _ = write!(
                    body,
                    r#"<tspan font-family="{family_list}sans-serif" font-size="{}" fill="{}""#,
                    n(run.font_size),
                    run.color.hex_rgb()
                );
                if face.weight != 400 {
                    let _ = write!(body, r#" font-weight="{}""#, face.weight);
                }
                if face.italic {
                    body.push_str(r#" font-style="italic""#);
                }
                if run.color.alpha < 1.0 {
                    let _ = write!(body, r#" fill-opacity="{}""#, n(run.color.alpha));
                }
                if let Some(k) = run.kerning {
                    let _ = write!(body, r#" letter-spacing="{}""#, n(k));
                }
                let _ = write!(body, ">{}</tspan>", esc(&text));
            }
            body.push_str("</tspan>");
        }
        if body.is_empty() {
            return;
        }
        let mut deco = String::new();
        if info.underline {
            deco.push_str("underline ");
        }
        if info.strikethrough {
            deco.push_str("line-through");
        }
        let deco = if deco.is_empty() {
            String::new()
        } else {
            format!(r#" text-decoration="{}""#, deco.trim())
        };
        let _ = write!(
            out,
            r#"<text xml:space="preserve" text-anchor="{anchor}"{deco}>{body}</text>"#
        );
    }
}

fn default_run(end: usize) -> TextRun {
    TextRun {
        start: 0,
        end,
        font_name: style::DEFAULT_FONT.into(),
        font_size: style::DEFAULT_FONT_SIZE,
        color: Color::default(),
        kerning: None,
    }
}

fn solid_rect(f: Frame, c: &Color) -> String {
    let mut s = format!(
        r#"<rect x="{}" y="{}" width="{}" height="{}" fill="{}""#,
        n(f.x),
        n(f.y),
        n(f.width),
        n(f.height),
        c.hex_rgb()
    );
    if c.alpha < 1.0 {
        let _ = write!(s, r#" fill-opacity="{}""#, n(c.alpha));
    }
    s.push_str("/>");
    s
}

/// Rough advance width used only to wrap fixed-width text; real metrics need shaping.
fn estimate_width(text: &str, size: f64) -> f64 {
    text.chars()
        .map(|c| {
            if c.is_ascii() {
                0.55
            } else if c.len_utf8() >= 3 {
                1.0
            } else {
                0.6
            }
        })
        .sum::<f64>()
        * size
}

/// Splits text at line-break opportunities: after spaces, and around CJK characters,
/// which may break anywhere.
fn break_tokens(text: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let end = i + c.len_utf8();
        let next_is_cjk = chars
            .peek()
            .is_some_and(|(_, n)| fonts::has_cjk(n.encode_utf8(&mut [0; 4])));
        let is_cjk = fonts::has_cjk(c.encode_utf8(&mut [0; 4]));
        let next_is_space = chars.peek().is_some_and(|(_, n)| *n == ' ');
        if (c == ' ' && !next_is_space) || is_cjk || next_is_cjk {
            tokens.push(&text[start..end]);
            start = end;
        }
    }
    if start < text.len() {
        tokens.push(&text[start..]);
    }
    tokens
}

/// Splits text into lines of `(segment, run index)`, breaking at newlines and, for
/// fixed-width text with a single style per line, wrapping greedily.
fn layout_lines(info: &TextInfo, wrap: bool, width: f64) -> Vec<Vec<(String, usize)>> {
    let mut lines: Vec<Vec<(String, usize)>> = vec![Vec::new()];
    for (i, run) in info.runs.iter().enumerate() {
        let text = info.content.get(run.start..run.end).unwrap_or("");
        let mut first = true;
        for piece in text.split(['\n', '\u{2028}', '\u{2029}']) {
            if !first {
                lines.push(Vec::new());
            }
            first = false;
            let piece = piece.trim_end_matches('\r');
            if !piece.is_empty() {
                lines.last_mut().expect("non-empty").push((piece.to_string(), i));
            }
        }
    }
    if !wrap || width <= 0.0 {
        return lines;
    }
    let mut out = Vec::new();
    for line in lines {
        if line.len() != 1 {
            out.push(line);
            continue;
        }
        let (text, r) = &line[0];
        let size = info.runs[*r].font_size;
        let mut current = String::new();
        for token in break_tokens(text) {
            let candidate = format!("{current}{token}");
            if !current.is_empty() && estimate_width(candidate.trim_end(), size) > width {
                out.push(vec![(current.trim_end().to_string(), *r)]);
                current = token.trim_start().to_string();
            } else {
                current = candidate;
            }
        }
        out.push(vec![(current, *r)]);
    }
    out
}

#[cfg(test)]
mod tests {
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
    fn wrapping() {
        let info = TextInfo::parse(&None, &Style::default());
        let mut info = info;
        info.content = "aaaa bbbb cccc".into();
        info.runs = vec![TextRun {
            font_size: 10.0,
            ..default_run(14)
        }];
        let lines = layout_lines(&info, true, 30.0);
        assert_eq!(lines.len(), 3);
        assert_eq!(layout_lines(&info, false, 30.0).len(), 1);
        assert_eq!(break_tokens("ab cd"), vec!["ab ", "cd"]);
        assert_eq!(break_tokens("车主ab"), vec!["车", "主", "ab"]);
        info.content = "已成功提交注册车主信息审核中".into();
        info.runs = vec![TextRun {
            font_size: 10.0,
            ..default_run(info.content.len())
        }];
        let lines = layout_lines(&info, true, 100.0);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(lines[0][0].0.chars().count(), 10);
    }
}
