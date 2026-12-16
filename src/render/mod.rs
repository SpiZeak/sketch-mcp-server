//! Renders layers to SVG, and rasterises that SVG to PNG with resvg.

pub(crate) mod fonts;
mod geometry;
mod images;
mod layout;
mod paint;
mod symbols;
mod text;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

use base64::Engine;
use resvg::{tiny_skia, usvg};
use serde_json::Value;

use crate::analysis;
use crate::sketch::document::{Document, NodeIdx, is_shape};
use crate::sketch::loader::AssetReader;
use crate::sketch::raw::{Frame, ImageRef, Layer};
use crate::sketch::style::{self, Style};
use fonts::{FontFace, FontSet};
use geometry::n;
use paint::solid_rect;
use symbols::Overrides;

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
    pub x: f64,
    pub y: f64,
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

/// Options beyond [`RenderOptions`] that most renders leave at their defaults.
#[derive(Debug, Clone, Default)]
pub struct RenderExtras {
    /// Only this part of the node: a rectangle measured from the top-left of what [`render`]
    /// would show, cut to it. A tall screen can so be seen in full-size slices.
    pub region: Option<Frame>,
    /// SVG only: tints become `currentColor` fills and strokes instead of a filter, so CSS
    /// `color` sets an icon's colour.
    pub current_color: bool,
    /// Leave the background transparent instead of filling the PNG with white.
    pub transparent: bool,
    /// Only draw these layers (and the layers inside them, plus their ancestors).
    pub only_layers: Option<Vec<String>>,
}

/// Recomputes layer frames the way an instance is drawn, for the analysis tools.
pub(crate) struct LayoutEngine<'a> {
    ctx: Ctx<'a>,
}

impl<'a> LayoutEngine<'a> {
    pub(crate) fn new(doc: &'a Document) -> Self {
        Self {
            ctx: Ctx {
                doc,
                embed_images: false,
                current_color: false,
                raster_scale: None,
                resampled: HashMap::new(),
                defs: String::new(),
                next_id: 0,
                assets: None,
                assets_failed: false,
                fonts: None,
                measure_fonts: None,
                text_widths: HashMap::new(),
                font_cache: HashMap::new(),
                warnings: BTreeSet::new(),
                symbol_depth: 0,
                active_masters: Vec::new(),
                emitted: 0,
                only_layers: None,
            },
        }
    }

    /// Frames of `parent`'s children when an instance lays it out from `old` to `new` size.
    pub(crate) fn child_frames(
        &mut self,
        parent: NodeIdx,
        old: (f64, f64),
        new: (f64, f64),
        ov: &Overrides,
    ) -> Vec<Frame> {
        self.ctx.child_frames(parent, old, new, ov, true)
    }
}

pub fn render(doc: &Document, idx: NodeIdx, opts: &RenderOptions) -> Result<Rendered, String> {
    render_with(doc, idx, opts, &RenderExtras::default())
}

pub fn render_with(
    doc: &Document,
    idx: NodeIdx,
    opts: &RenderOptions,
    extras: &RenderExtras,
) -> Result<Rendered, String> {
    let region = extras.region;
    let node = doc.node(idx);
    // A slice is a rectangle over its parent: exporting it renders the parent's content
    // under the slice's frame, with the slice's own background behind it.
    let (target, slice_frame, background) = if node.class() == "slice" {
        let parent = node
            .parent
            .ok_or_else(|| format!("Slice {} has no parent to render", node.id_str().unwrap_or("")))?;
        (parent, Some(node.frame()), analysis::background_color(doc, idx))
    } else {
        (idx, None, None)
    };
    let target_node = doc.node(target);
    let (view, body_frame) = if let Some(sf) = slice_frame {
        // A slice frame is always in the parent's coordinates, which are the render's own.
        let f = target_node.frame();
        (
            sf,
            Frame {
                x: 0.0,
                y: 0.0,
                width: f.width,
                height: f.height,
            },
        )
    } else if doc.is_page(target) {
        let bbox = page_bounds(doc, target).ok_or("This page has no visible layers to render")?;
        // The page keeps its own size so its children are not re-laid-out.
        let f = target_node.frame();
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
        let f = target_node.frame();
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
            doc.node(idx).id_str().unwrap_or("This node")
        ));
    }
    let view = match region {
        None => view,
        Some(r) => {
            let x0 = view.x + r.x.max(0.0);
            let y0 = view.y + r.y.max(0.0);
            let x1 = (view.x + r.x + r.width).min(view.x + view.width);
            let y1 = (view.y + r.y + r.height).min(view.y + view.height);
            if !(x1 > x0 && y1 > y0) {
                return Err(format!(
                    "The region lies outside the node, which is {} x {}",
                    n(view.width),
                    n(view.height)
                ));
            }
            Frame {
                x: x0,
                y: y0,
                width: x1 - x0,
                height: y1 - y0,
            }
        }
    };

    let fonts = (opts.format == Format::Png).then(|| fonts::document_fonts(doc));
    let mut ctx = Ctx {
        doc,
        embed_images: opts.format == Format::Png,
        current_color: extras.current_color && opts.format == Format::Svg,
        raster_scale: (opts.format == Format::Png).then(|| raster_scale(view.width, view.height, opts)),
        resampled: HashMap::new(),
        defs: String::new(),
        next_id: 0,
        assets: None,
        assets_failed: false,
        fonts: fonts.clone(),
        measure_fonts: None,
        text_widths: HashMap::new(),
        font_cache: HashMap::new(),
        warnings: BTreeSet::new(),
        symbol_depth: 0,
        active_masters: Vec::new(),
        emitted: 0,
        only_layers: extras.only_layers.as_ref().and_then(|ids| {
            let mut set = HashSet::new();
            for id in ids {
                let Some(i) = doc.find(id) else { continue };
                set.insert(id.clone());
                for d in doc.descendants(i) {
                    if let Some(di) = doc.node(d).id_str() {
                        set.insert(di.to_string());
                    }
                }
                let mut cur = doc.node(i).parent;
                while let Some(p) = cur {
                    if let Some(pi) = doc.node(p).id_str() {
                        set.insert(pi.to_string());
                    }
                    cur = doc.node(p).parent;
                }
            }
            (!set.is_empty()).then_some(set)
        }),
    };
    let mut body = String::new();
    ctx.emit(target, body_frame, &Overrides::default(), true, &mut body);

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
    if let Some(bg) = background {
        svg.push_str(&solid_rect(
            Frame {
                x: view.x,
                y: view.y,
                width: view.width,
                height: view.height,
            },
            &bg,
        ));
    }
    svg.push_str(&body);
    svg.push_str("</svg>");

    let png = match fonts {
        Some(fonts) => Some(rasterize(
            &svg,
            view.width,
            view.height,
            opts,
            fonts,
            extras.transparent,
        )?),
        None => None,
    };
    Ok(Rendered {
        x: view.x,
        y: view.y,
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

/// Pixels per unit of a `w`×`h` render: the requested scale, reduced to fit `max_size`.
fn raster_scale(w: f64, h: f64, opts: &RenderOptions) -> f64 {
    let mut scale = if opts.scale.is_finite() {
        opts.scale.clamp(0.01, 16.0)
    } else {
        1.0
    };
    let longest = w.max(h);
    if longest * scale > f64::from(opts.max_size) {
        scale = f64::from(opts.max_size) / longest;
    }
    scale
}

fn rasterize(
    svg: &str,
    w: f64,
    h: f64,
    opts: &RenderOptions,
    fonts: Arc<FontSet>,
    transparent: bool,
) -> Result<Png, String> {
    let scale = raster_scale(w, h, opts);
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
    if !transparent {
        pixmap.fill(tiny_skia::Color::WHITE);
    }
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

/// Whether a container paints its own fills, borders and corners: artboards, and groups and
/// symbol masters from Sketch 2025 on (which have `groupBehavior`). In older files a fill
/// on a group or master is a tint, so they paint nothing of their own.
fn is_frame(layer: &Layer, class: &str) -> bool {
    match class {
        "artboard" => true,
        "group" | "symbolMaster" => layer.group_behavior.is_some(),
        _ => false,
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
    /// Tints as `currentColor` instead of a filter (SVG for code).
    current_color: bool,
    /// Pixels per unit of the PNG being rendered; `None` for SVG output.
    raster_scale: Option<f64>,
    /// Resampled images by (archive reference, width, height), for this render.
    resampled: HashMap<(String, u32, u32), Arc<str>>,
    defs: String,
    next_id: usize,
    assets: Option<AssetReader>,
    assets_failed: bool,
    fonts: Option<Arc<FontSet>>,
    /// Fonts for measuring text when `fonts` is not loaded (SVG output), loaded on demand.
    measure_fonts: Option<Arc<FontSet>>,
    /// Measured widths by (font, axis weight, size bits, text), without letter spacing.
    text_widths: HashMap<(String, Option<u16>, u64, String), f64>,
    font_cache: HashMap<String, FontFace>,
    warnings: BTreeSet<String>,
    symbol_depth: usize,
    /// Masters currently being expanded, to detect symbols that contain themselves.
    active_masters: Vec<NodeIdx>,
    emitted: usize,
    only_layers: Option<HashSet<String>>,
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
        let key = image.get("_ref").and_then(Value::as_str);
        let uri = self.image_uri(key, mime, &bytes, w, h, aspect);
        Some(format!(
            r#"<image width="{}" height="{}" preserveAspectRatio="{aspect}" xlink:href="{uri}"/>"#,
            n(w),
            n(h)
        ))
    }

    fn metric_fonts(&mut self) -> Arc<FontSet> {
        if let Some(f) = &self.fonts {
            return f.clone();
        }
        let doc = self.doc;
        self.measure_fonts
            .get_or_insert_with(|| fonts::document_fonts(doc))
            .clone()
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
        if (!root && !self.is_visible(idx, ov)) || matches!(class, "slice" | "MSImmutableHotspotLayer") {
            return;
        }
        if !root
            && let Some(filter) = &self.only_layers
            && !node.id_str().is_some_and(|id| filter.contains(id))
        {
            return;
        }
        let style = ov.style_for(doc, idx);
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
        let blend = style.blend_mode();
        if blend != 0 {
            let name = style::blend_mode_name(blend);
            let _ = write!(attrs, r#" style="mix-blend-mode:{name}""#);
            if blend == 16 {
                self.warn("Plus darker blend mode is not supported when rasterising; drawn as normal");
            }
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
                // No background colour means a transparent one, as in Sketch's own export.
                // PNGs still get an opaque white base in `rasterize`.
                let mut base = String::new();
                if let Some(bg) = analysis::background_color(doc, idx) {
                    let rect = solid_rect(local, &bg);
                    body.push_str(&rect);
                    base.push_str(&rect);
                }
                let mut kids = String::new();
                self.emit_children(idx, (original.width, original.height), (w, h), ov, &base, &mut kids);
                let own = if is_frame(layer, class) {
                    &style
                } else {
                    &Style::default()
                };
                self.emit_frame(own, local, &kids, analysis::clips_content(layer, class), &mut body);
            }
            _ if is_frame(layer, class) => {
                let mut kids = String::new();
                let base = if self.children_have_background_blur(idx, ov) {
                    self.frame_fills(&style, local)
                } else {
                    String::new()
                };
                self.emit_children(idx, (original.width, original.height), (w, h), ov, &base, &mut kids);
                self.emit_frame(&style, local, &kids, analysis::clips_content(layer, class), &mut body);
            }
            "shapeGroup" => {
                if self.shape_group_uses_mask(idx) {
                    self.emit_shape_group_mask(idx, local, &style, &mut body);
                } else {
                    let (d, rule) = self.compound_path(idx, local);
                    if !d.is_empty() {
                        self.paint(&d, rule, &style, local, true, &mut body);
                    }
                }
            }
            c if is_shape(c) => {
                let (d, closed) = self.shape_path(idx, local);
                let rule = if style.winding_rule == 1 { "evenodd" } else { "nonzero" };
                self.paint(&d, rule, &style, local, closed, &mut body);
            }
            "text" => self.emit_text(idx, local, &style, ov, &mut body),
            "bitmap" => self.emit_bitmap(idx, local, ov, &mut body),
            "symbolInstance" => self.emit_instance(idx, local, ov, &mut body),
            _ => self.emit_children(idx, (original.width, original.height), (w, h), ov, "", &mut body),
        }
        if body.is_empty() {
            return;
        }
        // Instances resolve their tint in `emit_instance`, where the master is known.
        if matches!(class, "group" | "symbolMaster") {
            let tint = node
                .id_str()
                .and_then(|id| ov.get_color(id, "fillColor"))
                .map(|c| (c, 1.0))
                .or_else(|| symbols::tint_in(doc, idx, &style));
            if let Some((color, opacity)) = tint {
                body = self.tinted(&body, color, opacity, local);
            }
        }
        if attrs.is_empty() {
            out.push_str(&body);
        } else {
            let _ = write!(out, "<g{attrs}>{body}</g>");
        }
    }

    /// Children of `parent`, re-laid-out from `old` to `new` parent size, with clipping masks
    /// applied to the siblings above each mask layer.
    fn emit_children(
        &mut self,
        parent: NodeIdx,
        old: (f64, f64),
        new: (f64, f64),
        ov: &Overrides,
        backdrop_base: &str,
        out: &mut String,
    ) {
        let doc = self.doc;
        let frames = self.child_frames(parent, old, new, ov, self.symbol_depth > 0);
        // The mask in effect for the siblings above a mask layer: a clip path for an outline
        // mask, an SVG mask for an alpha mask.
        let mut clip: Option<(String, bool)> = None;
        for (slot, &c) in doc.node(parent).children.iter().enumerate() {
            let node = doc.node(c);
            if node.layer.should_break_mask_chain {
                clip = None;
            }
            let frame = frames[slot];
            let is_mask = node.layer.has_clipping_mask && self.is_visible(c, ov);
            let child_style = ov.style_for(doc, c);
            if !is_mask
                && self.is_visible(c, ov)
                && child_style
                    .layer_blur()
                    .is_some_and(|b| b.is_enabled && b.blur_type == 3 && b.radius.unwrap_or(10.0) > 0.0)
                && (!out.is_empty() || !backdrop_base.is_empty())
            {
                let source = format!("{backdrop_base}{out}");
                let backdrop = self.backdrop_blur(&source, frame, &node.layer, &child_style);
                out.push_str(&backdrop);
            }
            let mut s = String::new();
            self.emit(c, frame, ov, false, &mut s);
            if is_mask {
                // A mask layer defines the mask for the layers above it; it is not painted itself.
                clip = Some(if node.layer.clipping_mask_mode == Some(1) {
                    // An alpha mask lets the layers above show through as much as the mask
                    // layer itself is opaque, gradients included.
                    let id = self.id("m");
                    let _ = write!(
                        self.defs,
                        r#"<mask id="{id}" mask-type="alpha" maskUnits="userSpaceOnUse" x="-1000000" y="-1000000" width="2000000" height="2000000">{s}</mask>"#
                    );
                    (id, true)
                } else {
                    (self.mask_clip(c, frame), false)
                });
                continue;
            }
            match &clip {
                Some((id, false)) if !s.is_empty() => {
                    let _ = write!(out, r#"<g clip-path="url(#{id})">{s}</g>"#);
                }
                Some((id, true)) if !s.is_empty() => {
                    let _ = write!(out, r#"<g mask="url(#{id})">{s}</g>"#);
                }
                _ => out.push_str(&s),
            }
        }
    }

    /// Whether any child asks for background blur (so the frame's own fills are painted for
    /// the backdrop snapshot).
    fn children_have_background_blur(&self, parent: NodeIdx, ov: &Overrides) -> bool {
        let doc = self.doc;
        doc.node(parent).children.iter().any(|&c| {
            self.is_visible(c, ov)
                && ov
                    .style_for(doc, c)
                    .layer_blur()
                    .is_some_and(|b| b.is_enabled && b.blur_type == 3 && b.radius.unwrap_or(10.0) > 0.0)
        })
    }

    /// The frame's own background fills, as painted under its children.
    fn frame_fills(&mut self, style: &Style, f: Frame) -> String {
        let radii = style.corner_radii().unwrap_or([0.0; 4]);
        let outline = match style.corner_smoothing() {
            Some(s) => geometry::smooth_rect_path(f, radii, s),
            None => geometry::rect_path(f, radii),
        };
        let fills = Style {
            fills: style.fills.iter().filter(|fill| !fill.is_tint()).cloned().collect(),
            borders: Vec::new(),
            ..style.clone()
        };
        let mut out = String::new();
        self.paint(&outline, "nonzero", &fills, f, true, &mut out);
        out
    }

    /// Background blur has no SVG primitive, so the layers already drawn underneath are cloned,
    /// blurred and clipped to this layer's frame. This is an approximation for static output:
    /// what is behind is blurred where the layer sits, with the requested saturation.
    fn backdrop_blur(&mut self, source: &str, frame: Frame, layer: &Layer, style: &Style) -> String {
        let Some(b) = style
            .layer_blur()
            .filter(|b| b.is_enabled && b.blur_type == 3 && b.radius.unwrap_or(10.0) > 0.0)
        else {
            return String::new();
        };
        if source.is_empty() {
            return String::new();
        }
        let radius = b.radius.unwrap_or(10.0) / 2.0;
        let local = Frame {
            x: 0.0,
            y: 0.0,
            width: frame.width,
            height: frame.height,
        };
        let radii = style.corner_radii().unwrap_or([0.0; 4]);
        let outline = match style.corner_smoothing() {
            Some(s) => geometry::smooth_rect_path(local, radii, s),
            None => geometry::rect_path(local, radii),
        };
        let t = transform_attr(frame, layer);
        let transform = if t.is_empty() {
            String::new()
        } else {
            format!(r#" transform="{t}""#)
        };
        let clip_id = self.clip_path(&outline, "nonzero", &transform);
        let filter_id = self.id("b");
        let reach = radius * 2.0 + frame.width.max(frame.height) + 2.0;
        let mut fx = format!(
            r#"<filter id="{filter_id}" filterUnits="userSpaceOnUse" x="{}" y="{}" width="{}" height="{}" color-interpolation-filters="sRGB"><feGaussianBlur stdDeviation="{}"/>"#,
            n(frame.x - reach),
            n(frame.y - reach),
            n(frame.width + reach * 2.0),
            n(frame.height + reach * 2.0),
            n(radius)
        );
        let saturation = b.saturation.unwrap_or(1.0);
        if (saturation - 1.0).abs() > 1e-9 {
            let _ = write!(
                fx,
                r#"<feColorMatrix type="saturate" values="{}"/>"#,
                n(saturation.max(0.0))
            );
        }
        fx.push_str("</filter>");
        self.defs.push_str(&fx);
        format!(r#"<g clip-path="url(#{clip_id})"><g filter="url(#{filter_id})">{source}</g></g>"#)
    }

    /// Frames for `parent`'s children after a resize from `old` to `new`: re-laid-out stacks
    /// inside instances, else the layer's resizing constraints.
    fn child_frames(
        &mut self,
        parent: NodeIdx,
        old: (f64, f64),
        new: (f64, f64),
        ov: &Overrides,
        allow_stacks: bool,
    ) -> Vec<Frame> {
        let doc = self.doc;
        let stacked = if allow_stacks && let Some(layout) = layout::stack_layout(self, parent) {
            self.stack_frames(parent, &layout, new, ov)
        } else {
            Vec::new()
        };
        doc.node(parent)
            .children
            .iter()
            .enumerate()
            .map(|(slot, &c)| {
                let node = doc.node(c);
                stacked
                    .get(slot)
                    .copied()
                    .flatten()
                    .unwrap_or_else(|| geometry::constrain_layer(node.frame(), &node.layer, old, new))
            })
            .collect()
    }

    /// A layer's visibility, after any `isVisible` override.
    fn is_visible(&self, idx: NodeIdx, ov: &Overrides) -> bool {
        let node = self.doc.node(idx);
        node.id_str()
            .and_then(|id| ov.get_bool(id, "isVisible"))
            .unwrap_or(node.layer.is_visible)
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

    /// A frame's own fills under `kids` and its borders over them, with the style's corner
    /// radii. Tints are skipped: they recolour the contents rather than paint a background.
    /// With `clip`, `kids` are clipped to the frame's outline.
    fn emit_frame(&mut self, style: &Style, f: Frame, kids: &str, clip: bool, out: &mut String) {
        let radii = style.corner_radii().unwrap_or([0.0; 4]);
        let outline = match style.corner_smoothing() {
            Some(s) => geometry::smooth_rect_path(f, radii, s),
            None => geometry::rect_path(f, radii),
        };
        let fills = Style {
            fills: style.fills.iter().filter(|fill| !fill.is_tint()).cloned().collect(),
            borders: Vec::new(),
            ..style.clone()
        };
        self.paint(&outline, "nonzero", &fills, f, true, out);
        if !kids.is_empty() {
            if clip {
                let id = self.clip_path(&outline, "nonzero", "");
                let _ = write!(out, r#"<g clip-path="url(#{id})">{kids}</g>"#);
            } else {
                out.push_str(kids);
            }
        }
        let borders = Style {
            fills: Vec::new(),
            ..style.clone()
        };
        self.paint(&outline, "nonzero", &borders, f, true, out);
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
                Some(r) => [r.iter().copied().fold(0.0, f64::max); 4],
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

    /// One path for a shape group: its child shapes offset into the group's space and scaled
    /// with it when the group is drawn at another size. Rotated children are drawn unrotated,
    /// and boolean operations are approximated by fill rule.
    fn compound_path(&mut self, idx: NodeIdx, f: Frame) -> (String, &'static str) {
        let doc = self.doc;
        let original = doc.node(idx).frame();
        let ratio = |new: f64, old: f64| if old > 0.0 { new / old } else { 1.0 };
        let (sx, sy) = (ratio(f.width, original.width), ratio(f.height, original.height));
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
                x: f.x + cf.x * sx,
                y: f.y + cf.y * sy,
                width: cf.width * sx,
                height: cf.height * sy,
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

    /// Whether a shape group needs its boolean operations or rotations drawn through masks.
    fn shape_group_uses_mask(&self, idx: NodeIdx) -> bool {
        let doc = self.doc;
        doc.node(idx).children.iter().any(|&c| {
            let child = doc.node(c);
            child.layer.is_visible
                && (child.layer.rotation != 0.0 || matches!(child.layer.boolean_operation, Some(1..=3)))
        })
    }

    /// A shape group with subtract, intersection, difference or rotated parts. The group's
    /// children are combined into one luminance mask with nested masks for each operation, then
    /// the group's own style is painted through it. This works in vector SVG without flattening
    /// the paths themselves, so shapes can overlap at any angle.
    fn emit_shape_group_mask(&mut self, idx: NodeIdx, f: Frame, style: &Style, out: &mut String) {
        let doc = self.doc;
        let original = doc.node(idx).frame();
        let ratio = |new: f64, old: f64| if old > 0.0 { new / old } else { 1.0 };
        let (sx, sy) = (ratio(f.width, original.width), ratio(f.height, original.height));
        let mut parts: Vec<(String, String, Option<i64>)> = Vec::new();
        for &c in &doc.node(idx).children {
            let child = doc.node(c);
            if !child.layer.is_visible {
                continue;
            }
            let cf = child.frame();
            let placed = Frame {
                x: f.x + cf.x * sx,
                y: f.y + cf.y * sy,
                width: cf.width * sx,
                height: cf.height * sy,
            };
            let d = if child.class() == "shapeGroup" {
                self.compound_path(c, placed).0
            } else {
                self.shape_path(c, placed).0
            };
            if d.is_empty() {
                continue;
            }
            let rotation = child.layer.rotation;
            let transform = if rotation != 0.0 {
                let cx = placed.x + placed.width / 2.0;
                let cy = placed.y + placed.height / 2.0;
                format!(r#" transform="rotate({} {} {})""#, n(-rotation), n(cx), n(cy))
            } else {
                String::new()
            };
            let operation = child.layer.boolean_operation;
            parts.push((d, transform, operation));
        }
        if parts.is_empty() {
            return;
        }
        let region = r#"x="-1000000" y="-1000000" width="2000000" height="2000000""#;
        let mut content = String::new();
        for (i, (d, transform, operation)) in parts.iter().enumerate() {
            let path = format!(r#"<path d="{d}"{transform}/>"#);
            if i == 0 || matches!(operation, None | Some(-1 | 0)) {
                content.push_str(&path);
                continue;
            }
            match operation {
                Some(1) => {
                    // Subtract: a white area with the child cut out in black.
                    let id = self.id("bm");
                    let _ = write!(
                        self.defs,
                        r#"<mask id="{id}" maskUnits="userSpaceOnUse" {region}><rect {region} fill="white"/><path d="{d}"{transform} fill="black"/></mask>"#
                    );
                    content = format!(r#"<g mask="url(#{id})">{content}</g>"#);
                }
                Some(2) => {
                    // Intersection: keep only what falls inside the child.
                    let id = self.id("bm");
                    let _ = write!(
                        self.defs,
                        r#"<mask id="{id}" maskUnits="userSpaceOnUse" {region}><path d="{d}"{transform} fill="white"/></mask>"#
                    );
                    content = format!(r#"<g mask="url(#{id})">{content}</g>"#);
                }
                Some(3) => {
                    // Difference (XOR): current minus child, plus child minus current.
                    let neg = self.id("bm");
                    let _ = write!(
                        self.defs,
                        r#"<mask id="{neg}" maskUnits="userSpaceOnUse" {region}><rect {region} fill="white"/><path d="{d}"{transform} fill="black"/></mask>"#
                    );
                    let minus = format!(r#"<g mask="url(#{neg})">{content}</g>"#);
                    let inv = self.id("bm");
                    let _ = write!(
                        self.defs,
                        r#"<mask id="{inv}" maskUnits="userSpaceOnUse" {region}><rect {region} fill="white"/><g fill="black">{content}</g></mask>"#
                    );
                    let other = format!(r#"<g mask="url(#{inv})">{path}</g>"#);
                    content = format!("{minus}{other}");
                }
                _ => content.push_str(&path),
            }
        }
        let mask_id = self.id("bm");
        let _ = write!(
            self.defs,
            r#"<mask id="{mask_id}" maskUnits="userSpaceOnUse" {region}><g fill="white">{content}</g></mask>"#
        );
        let mut painted = String::new();
        for (d, transform, _) in &parts {
            let mut part = String::new();
            self.paint(d, "nonzero", style, f, true, &mut part);
            if transform.is_empty() {
                painted.push_str(&part);
            } else {
                let _ = write!(painted, r#"<g{transform}>{part}</g>"#);
            }
        }
        let _ = write!(out, r#"<g mask="url(#{mask_id})">{painted}</g>"#);
    }

    fn emit_bitmap(&mut self, idx: NodeIdx, f: Frame, ov: &Overrides, out: &mut String) {
        let node = self.doc.node(idx);
        // An instance can replace the image (`<layer id>_image`).
        let image: Value = node
            .id_str()
            .and_then(|id| ov.get(id, "image"))
            .cloned()
            .or_else(|| {
                node.layer
                    .image
                    .as_ref()
                    .and_then(|r| serde_json::from_str(r.get()).ok())
            })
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
}

#[cfg(test)]
mod tests;
