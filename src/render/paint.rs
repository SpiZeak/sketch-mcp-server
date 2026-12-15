//! Fills, borders, gradients and effects.

use std::fmt::Write;

use serde_json::Value;

use super::Ctx;
use super::geometry::n;
use crate::sketch::raw::Frame;
use crate::sketch::style::{self, Border, Color, Gradient, Style};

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
    pub(super) fn paint_server(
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

    pub(super) fn paint(&mut self, d: &str, rule: &str, style: &Style, f: Frame, closed: bool, out: &mut String) {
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
    pub(super) fn stroke(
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
    pub(super) fn effects(&mut self, style: &Style, f: Frame) -> Option<String> {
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
