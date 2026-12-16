//! Fills, borders, gradients and effects.

use std::fmt::Write;

use serde_json::Value;

use super::Ctx;
use super::geometry::{self, n};
use crate::sketch::raw::Frame;
use crate::sketch::style::{self, Border, BorderSides, Color, Gradient, Style};

impl Ctx<'_> {
    pub(super) fn gradient(&mut self, g: &Gradient, f: Frame) -> String {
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
            if g.gradient_type == 2 && !g.stops.is_empty() {
                self.warn("Angular gradients in strokes are drawn as linear gradients");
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

    /// An angular (conic) gradient as a fan of coloured wedges clipped to the shape. SVG has no
    /// conic gradient standard and resvg does not support the CSS one, so the fan approximates
    /// the stops around the centre at 96 samples.
    pub(super) fn angular_gradient(
        &mut self,
        g: &Gradient,
        f: Frame,
        d: &str,
        rule: &str,
        fill_opacity: f64,
    ) -> String {
        let mut stops: Vec<_> = g.stops.iter().collect();
        stops.sort_by(|a, b| a.position.total_cmp(&b.position));
        if stops.is_empty() {
            return String::new();
        }
        let (fx, fy) = g.from_point();
        let (tx, ty) = g.to_point();
        let (cx, cy) = (f.x + fx * f.width, f.y + fy * f.height);
        let (dx, dy) = ((tx - fx) * f.width, (ty - fy) * f.height);
        let start = if dx == 0.0 && dy == 0.0 { 0.0 } else { dy.atan2(dx) };
        let corners = [
            (f.x, f.y),
            (f.x + f.width, f.y),
            (f.x, f.y + f.height),
            (f.x + f.width, f.y + f.height),
        ];
        let radius = corners
            .iter()
            .map(|(x, y)| (x - cx).hypot(y - cy))
            .fold(0.0, f64::max)
            .max(1.0)
            + 1.0;
        let sample = |t: f64| -> Color {
            let t = t.rem_euclid(1.0);
            if t <= stops[0].position {
                return stops[0].color.unwrap_or_default();
            }
            let last = stops[stops.len() - 1];
            if t >= last.position {
                return last.color.unwrap_or_default();
            }
            for pair in stops.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                if t >= a.position && t <= b.position && (b.position - a.position).abs() > 1e-12 {
                    let k = (t - a.position) / (b.position - a.position);
                    let lerp = |x: f64, y: f64| x + (y - x) * k;
                    let ca = a.color.unwrap_or_default();
                    let cb = b.color.unwrap_or_default();
                    return Color {
                        red: lerp(ca.red, cb.red),
                        green: lerp(ca.green, cb.green),
                        blue: lerp(ca.blue, cb.blue),
                        alpha: lerp(ca.alpha, cb.alpha),
                        swatch: None,
                    };
                }
            }
            last.color.unwrap_or_default()
        };
        let clip = self.clip_path(d, rule, "");
        let count = 96usize;
        let mut wedges = String::new();
        for i in 0..count {
            let t0 = i as f64 / count as f64;
            let t1 = (i + 1) as f64 / count as f64;
            let a0 = start + t0 * std::f64::consts::TAU;
            let a1 = start + t1 * std::f64::consts::TAU + 0.001;
            let x0 = cx + radius * a0.cos();
            let y0 = cy + radius * a0.sin();
            let x1 = cx + radius * a1.cos();
            let y1 = cy + radius * a1.sin();
            let c = sample((t0 + t1) / 2.0);
            let alpha = (c.alpha * fill_opacity).clamp(0.0, 1.0);
            let _ = write!(
                wedges,
                r#"<path d="M{} {}L{} {}L{} {}Z" fill="{}" fill-opacity="{}"/>"#,
                n(cx),
                n(cy),
                n(x0),
                n(y0),
                n(x1),
                n(y1),
                c.hex_rgb(),
                n(alpha)
            );
        }
        format!(r#"<g clip-path="url(#{clip})">{wedges}</g>"#)
    }

    /// `(paint, opacity)` for a solid or gradient fill/border.
    pub(super) fn paint_server(
        &mut self,
        fill_type: i64,
        color: Option<Color>,
        gradient: Option<&Gradient>,
        opacity: f64,
        f: Frame,
    ) -> (String, f64) {
        if let (1, Some(g)) = (fill_type, gradient) {
            (format!("url(#{})", self.gradient(g, f)), opacity)
        } else {
            let c = color.unwrap_or_default();
            (c.hex_rgb(), c.alpha * opacity)
        }
    }

    pub(super) fn paint(&mut self, d: &str, rule: &str, style: &Style, f: Frame, closed: bool, out: &mut String) {
        for fill in style.enabled_fills() {
            match fill.fill_type {
                0 | 1 => {
                    if let Some(g) = fill
                        .gradient
                        .as_ref()
                        .filter(|g| fill.fill_type == 1 && g.gradient_type == 2)
                    {
                        out.push_str(&self.angular_gradient(g, f, d, rule, fill.opacity()));
                    } else {
                        let (paint, opacity) =
                            self.paint_server(fill.fill_type, fill.color, fill.gradient.as_ref(), fill.opacity(), f);
                        let _ = write!(out, r#"<path d="{d}" fill="{paint}" fill-rule="{rule}""#);
                        if opacity < 1.0 {
                            let _ = write!(out, r#" fill-opacity="{}""#, n(opacity.max(0.0)));
                        }
                        out.push_str("/>");
                    }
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
        for border in style.enabled_borders() {
            let svg = match &border.sides {
                Some(sides) => self.side_border(border, sides, f),
                None => self.stroke(d, rule, border, f, closed, style),
            };
            out.push_str(&svg);
        }
    }

    /// An SVG `<marker>` for a Sketch line ending (`startMarkerType`/`endMarkerType`).
    fn marker(&mut self, kind: i64, paint: &str, opacity: f64) -> Option<String> {
        let body = match kind {
            1 => format!(
                r#"<path d="M-5 -2L0 0L-5 2" fill="none" stroke="{paint}" stroke-width="1" stroke-linejoin="round" stroke-linecap="round"/>"#
            ),
            2 => format!(r#"<path d="M-5 -2.5L0 0L-5 2.5Z" fill="{paint}"/>"#),
            3 => format!(r#"<path d="M0 -2.5L0 2.5" fill="none" stroke="{paint}" stroke-width="1"/>"#),
            4 => format!(r#"<circle cx="0" cy="0" r="2" fill="none" stroke="{paint}" stroke-width="1"/>"#),
            5 => format!(r#"<circle cx="0" cy="0" r="2" fill="{paint}"/>"#),
            6 => format!(r#"<rect x="-2" y="-2" width="4" height="4" fill="none" stroke="{paint}" stroke-width="1"/>"#),
            7 => format!(r#"<rect x="-2" y="-2" width="4" height="4" fill="{paint}"/>"#),
            _ => return None,
        };
        let id = self.id("k");
        let op = if opacity < 1.0 {
            format!(r#" opacity="{}""#, n(opacity.max(0.0)))
        } else {
            String::new()
        };
        let _ = write!(
            self.defs,
            r#"<marker id="{id}" viewBox="-6 -3 6 6" markerWidth="6" markerHeight="6" markerUnits="strokeWidth" refX="0" refY="0" orient="auto-start-reverse"{op}>{body}</marker>"#
        );
        Some(id)
    }

    /// A border with its own thickness per side (Sketch 2025+, rectangular layers only),
    /// drawn as strips along the edges of the frame `f`.
    fn side_border(&mut self, border: &Border, sides: &BorderSides, f: Frame) -> String {
        let [top, right, bottom, left] = sides.widths();
        // How far a strip of width `w` reaches outside the edge.
        let reach = |w: f64| match border.position {
            1 => 0.0,
            2 => w,
            _ => w / 2.0,
        };
        let (x0, y0, x1, y1) = (f.x, f.y, f.x + f.width, f.y + f.height);
        let (outer_x0, outer_x1) = (x0 - reach(left), x1 + reach(right));
        let (outer_y0, outer_y1) = (y0 - reach(top), y1 + reach(bottom));
        let strips = [
            (outer_x0, outer_y0, outer_x1 - outer_x0, top),
            (x1 - right + reach(right), outer_y0, right, outer_y1 - outer_y0),
            (outer_x0, y1 - bottom + reach(bottom), outer_x1 - outer_x0, bottom),
            (outer_x0, outer_y0, left, outer_y1 - outer_y0),
        ];
        let d: String = strips
            .into_iter()
            .filter(|(_, _, w, h)| *w > 0.0 && *h > 0.0)
            .map(|(x, y, width, height)| geometry::rect_path(Frame { x, y, width, height }, [0.0; 4]))
            .collect();
        if d.is_empty() {
            return String::new();
        }
        let (paint, opacity) = self.paint_server(
            border.fill_type,
            border.color,
            border.gradient.as_ref(),
            border.opacity(),
            f,
        );
        // One path, so strips overlapping at the corners are not painted twice.
        let mut out = format!(r#"<path d="{d}" fill="{paint}""#);
        if opacity < 1.0 {
            let _ = write!(out, r#" fill-opacity="{}""#, n(opacity.max(0.0)));
        }
        out.push_str("/>");
        out
    }

    /// SVG for one border of the shape `d`, positioned inside, centred or outside.
    pub(super) fn stroke(
        &mut self,
        d: &str,
        rule: &str,
        border: &Border,
        f: Frame,
        closed: bool,
        layer_style: &Style,
    ) -> String {
        let mut out = String::new();
        let empty_options = style::BorderOptions::default();
        let options = layer_style.border_options.as_ref().unwrap_or(&empty_options);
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
        if let Some(limit) = layer_style.miter_limit.filter(|v| v.is_finite() && *v > 0.0) {
            let _ = write!(attrs, r#" stroke-miterlimit="{}""#, n(limit));
        }
        if !closed {
            if layer_style.start_marker_type != 0
                && let Some(id) = self.marker(layer_style.start_marker_type, &paint, opacity)
            {
                let _ = write!(attrs, r#" marker-start="url(#{id})""#);
            }
            if layer_style.end_marker_type != 0
                && let Some(id) = self.marker(layer_style.end_marker_type, &paint, opacity)
            {
                let _ = write!(attrs, r#" marker-end="url(#{id})""#);
            }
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
    pub(super) fn effects(&mut self, style: &Style, f: Frame) -> Option<String> {
        let shadows: Vec<_> = style.shadows.iter().filter(|s| s.is_enabled).collect();
        let inner_shadows: Vec<_> = style.inner_shadows.iter().filter(|s| s.is_enabled).collect();
        let color_controls = style.color_controls.as_ref().filter(|c| c.is_active());
        let layer_blur = style.layer_blur();
        let mut blur: Option<(f64, f64)> = None;
        if let Some(b) = layer_blur {
            let r = b.radius.unwrap_or(10.0) / 2.0;
            if r > 0.0 {
                match b.blur_type {
                    0 => blur = Some((r, r)),
                    // Motion blur is directional. A Gaussian with one standard deviation per
                    // axis follows the angle on the axes it can, and averages the rest.
                    1 => {
                        let angle = b.motion_angle.unwrap_or(0.0).to_radians();
                        blur = Some(((r * angle.cos().abs()).max(0.01), (r * angle.sin().abs()).max(0.01)));
                    }
                    2 => {
                        self.warn("Zoom blur is approximated as a Gaussian blur");
                        blur = Some((r, r));
                    }
                    // Background blur is painted by the parent from what is behind the layer.
                    3 => {}
                    _ => self.warn("Unknown blur type is not rendered"),
                }
            }
        }
        if shadows.is_empty() && inner_shadows.is_empty() && blur.is_none() && color_controls.is_none() {
            return None;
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
            .chain(inner_shadows.iter())
            .map(|s| s.blur_radius * 2.0 + s.offset_x.abs().max(s.offset_y.abs()) + s.spread.abs())
            .fold(blur.map_or(0.0, |(x, y)| x.max(y)) * 2.0, f64::max)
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
        let mut source = String::from("SourceGraphic");
        if let Some(cc) = color_controls {
            let mut step = 0;
            let next = |n: &mut usize| {
                *n += 1;
                format!("cc{n}")
            };
            if cc.hue.abs() > 1e-9 {
                let r = next(&mut step);
                let _ = write!(
                    fx,
                    r#"<feColorMatrix in="{source}" type="hueRotate" values="{}" result="{r}"/>"#,
                    n(cc.hue)
                );
                source = r;
            }
            if (cc.saturation - 1.0).abs() > 1e-9 {
                let r = next(&mut step);
                let _ = write!(
                    fx,
                    r#"<feColorMatrix in="{source}" type="saturate" values="{}" result="{r}"/>"#,
                    n(cc.saturation.max(0.0))
                );
                source = r;
            }
            if cc.brightness.abs() > 1e-9 || (cc.contrast - 1.0).abs() > 1e-9 {
                let r = next(&mut step);
                let intercept = 0.5 * (1.0 - cc.contrast) + cc.brightness;
                let _ = write!(fx, r#"<feComponentTransfer in="{source}" result="{r}">"#);
                for ch in ["R", "G", "B"] {
                    let _ = write!(
                        fx,
                        r#"<feFunc{ch} type="linear" slope="{}" intercept="{}"/>"#,
                        n(cc.contrast),
                        n(intercept)
                    );
                }
                fx.push_str("</feComponentTransfer>");
                source = r;
            }
        }
        if let Some((sx, sy)) = blur {
            let _ = write!(
                fx,
                r#"<feGaussianBlur in="{source}" stdDeviation="{} {}" result="blurred"/>"#,
                n(sx),
                n(sy)
            );
            source = "blurred".into();
        }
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
        let mut inner_merge = String::new();
        for (i, s) in inner_shadows.iter().enumerate() {
            let c = s.color.unwrap_or_default();
            let _ = write!(
                fx,
                r#"<feComponentTransfer in="SourceAlpha" result="inv{i}"><feFuncA type="table" tableValues="1 0"/></feComponentTransfer>"#
            );
            let mut alpha_in = format!("inv{i}");
            if s.spread.abs() > 1e-9 {
                let operator = if s.spread > 0.0 { "dilate" } else { "erode" };
                let _ = write!(
                    fx,
                    r#"<feMorphology in="{alpha_in}" operator="{operator}" radius="{}" result="morph{i}"/>"#,
                    n(s.spread.abs())
                );
                alpha_in = format!("morph{i}");
            }
            let _ = write!(
                fx,
                r#"<feGaussianBlur in="{alpha_in}" stdDeviation="{}" result="iblur{i}"/><feOffset dx="{}" dy="{}" result="ioff{i}"/><feFlood flood-color="{}" flood-opacity="{}" result="ifc{i}"/><feComposite in="ifc{i}" in2="ioff{i}" operator="in" result="is{i}"/><feComposite in="is{i}" in2="SourceAlpha" operator="in" result="ic{i}"/>"#,
                n(s.blur_radius / 2.0),
                n(s.offset_x),
                n(s.offset_y),
                c.hex_rgb(),
                n(c.alpha)
            );
            let _ = write!(inner_merge, r#"<feMergeNode in="ic{i}"/>"#);
        }
        if !shadows.is_empty() || !inner_shadows.is_empty() {
            let _ = write!(
                fx,
                r#"<feMerge>{merge}<feMergeNode in="{source}"/>{inner_merge}</feMerge>"#
            );
        }
        fx.push_str("</filter>");
        self.defs.push_str(&fx);
        Some(id)
    }
}

impl Ctx<'_> {
    /// `body` recoloured with a tint: every painted pixel takes the tint colour and keeps
    /// its own coverage, as Sketch tints do. The filter region allows for content that
    /// spills outside the frame `f`.
    pub(super) fn tinted(&mut self, body: &str, color: Color, opacity: f64, f: Frame) -> String {
        if self.current_color {
            // A tint paints everything in one colour, keeping each part's own opacity: the
            // same as solid fills and strokes in `currentColor`.
            let body = current_color(body);
            let alpha = (color.alpha * opacity).clamp(0.0, 1.0);
            return if alpha < 1.0 {
                format!(r#"<g opacity="{}">{body}</g>"#, n(alpha))
            } else {
                body
            };
        }
        let id = self.id("t");
        let (w, h) = (f.width.max(1.0), f.height.max(1.0));
        let _ = write!(
            self.defs,
            r#"<filter id="{id}" filterUnits="userSpaceOnUse" x="{}" y="{}" width="{}" height="{}" color-interpolation-filters="sRGB"><feFlood flood-color="{}" flood-opacity="{}"/><feComposite in2="SourceGraphic" operator="in"/></filter>"#,
            n(f.x - w),
            n(f.y - h),
            n(w * 3.0),
            n(h * 3.0),
            color.hex_rgb(),
            n((color.alpha * opacity).clamp(0.0, 1.0))
        );
        format!(r#"<g filter="url(#{id})">{body}</g>"#)
    }
}

pub(super) fn solid_rect(f: Frame, c: &Color) -> String {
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

/// `body` with every solid `fill` and `stroke` colour (`#rrggbb`) set to `currentColor`.
fn current_color(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(i) = rest.find("=\"#") {
        let attr_start = rest[..i].rfind(' ').map_or(0, |s| s + 1);
        let attr = &rest[attr_start..i];
        let value_end = rest[i + 2..].find('"').map(|e| i + 2 + e);
        match value_end {
            Some(end) if matches!(attr, "fill" | "stroke") => {
                out.push_str(&rest[..i]);
                out.push_str("=\"currentColor\"");
                rest = &rest[end + 1..];
            }
            _ => {
                out.push_str(&rest[..i + 3]);
                rest = &rest[i + 3..];
            }
        }
    }
    out.push_str(rest);
    out
}
