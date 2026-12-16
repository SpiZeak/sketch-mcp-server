//! Text layers: runs, line breaking and wrapping.

use std::fmt::Write;

use super::geometry::n;
use super::symbols::Overrides;
use super::{Ctx, esc, fonts};
use crate::analysis;
use crate::sketch::document::{NodeIdx, is_shape};
use crate::sketch::raw::Frame;
use crate::sketch::style::{self, Style, TextInfo};
#[cfg(test)]
use crate::sketch::style::{Color, TextRun};

impl Ctx<'_> {
    pub(super) fn emit_text(&mut self, idx: NodeIdx, f: Frame, style: &Style, ov: &Overrides, out: &mut String) {
        let info = ov.text_info(self.doc, idx, style);
        if self.doc.node(idx).layer.automatically_draw_on_underlying_path {
            if let Some((d, _)) = self.underlying_text_path(idx, f) {
                let anchor = self.anchor_name(&info);
                self.emit_text_on_path(&info, out, anchor, &d);
                return;
            }
            self.warn("Text on a path has no underlying shape; drawn as ordinary text");
        }
        let wraps = self.text_wraps(idx, ov);
        let lines = self.wrap_lines(&info, wraps.then_some(f.width));
        let (anchor, x) = match info.alignment {
            1 => ("end", f.width),
            2 => ("middle", f.width / 2.0),
            _ => ("start", 0.0),
        };
        let mut body = String::new();
        let line_height = |info: &TextInfo, line: &[(String, usize)]| {
            let size = line_font_size(info, line);
            info.line_height.unwrap_or(size * 1.2)
        };
        let total: f64 = lines.iter().map(|line| line_height(&info, line)).sum();
        let mut y = match info.vertical_alignment {
            1 => ((f.height - total) / 2.0).max(0.0),
            2 => (f.height - total).max(0.0),
            _ => 0.0,
        };
        for line in &lines {
            let size = line_font_size(&info, line);
            let lh = line_height(&info, line);
            let baseline = y + lh / 2.0 + size * 0.35;
            y += lh;
            if line.iter().all(|(t, _)| t.trim().is_empty()) {
                continue;
            }
            let _ = write!(body, r#"<tspan x="{}" y="{}">"#, n(x), n(baseline));
            for (text, r) in line {
                let run = &info.runs[*r];
                let mut face = self.font(&run.font_name);
                if let Some(w) = run.weight {
                    face.weight = w;
                }
                let text = transform(&info, text);
                let mut families = vec![face.family.clone()];
                // A missing CJK font would otherwise fall back to a Latin face first.
                if !face.exact
                    && fonts::has_cjk(&text)
                    && let Some(cjk) = self.fonts.as_ref().and_then(|f| f.cjk_family.clone())
                {
                    families.push(cjk);
                }
                let family_list = families.iter().fold(String::new(), |mut s, f| {
                    let _ = write!(s, "'{}', ", esc(&f.replace(['\'', '"'], "")));
                    s
                });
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

    /// The shape below a text layer, as path data in the text layer's own coordinate space.
    fn underlying_text_path(&mut self, idx: NodeIdx, text_frame: Frame) -> Option<(String, bool)> {
        let doc = self.doc;
        let parent = doc.node(idx).parent?;
        let siblings = &doc.node(parent).children;
        let pos = siblings.iter().position(|&c| c == idx)?;
        for &c in siblings[..pos].iter().rev() {
            let node = doc.node(c);
            let class = node.class();
            if matches!(class, "shapeGroup") || is_shape(class) {
                let sf = node.frame();
                let f = Frame {
                    x: sf.x - text_frame.x,
                    y: sf.y - text_frame.y,
                    width: sf.width,
                    height: sf.height,
                };
                let (d, closed) = if class == "shapeGroup" {
                    let (d, _) = self.compound_path(c, f);
                    (d, false)
                } else {
                    self.shape_path(c, f)
                };
                if !d.is_empty() {
                    return Some((d, closed));
                }
            }
        }
        None
    }

    fn emit_text_on_path(&mut self, info: &TextInfo, out: &mut String, anchor: &str, d: &str) {
        let pid = self.id("tp");
        let _ = write!(self.defs, r#"<path id="{pid}" d="{d}"/>"#);
        let start = match info.alignment {
            1 => "100%",
            2 => "50%",
            _ => "0%",
        };
        let mut runs = String::new();
        for run in &info.runs {
            let mut face = self.font(&run.font_name);
            if let Some(w) = run.weight {
                face.weight = w;
            }
            let slice = info.content.get(run.start..run.end).unwrap_or(&info.content);
            let text = transform(info, slice);
            let mut families = vec![face.family.clone()];
            if !face.exact
                && fonts::has_cjk(&text)
                && let Some(cjk) = self.fonts.as_ref().and_then(|f| f.cjk_family.clone())
            {
                families.push(cjk);
            }
            let family_list = families.iter().fold(String::new(), |mut s, f| {
                let _ = write!(s, "'{}', ", esc(&f.replace(['\'', '"'], "")));
                s
            });
            let _ = write!(
                runs,
                r#"<tspan font-family="{family_list}sans-serif" font-size="{}" fill="{}""#,
                n(run.font_size),
                run.color.hex_rgb()
            );
            if face.weight != 400 {
                let _ = write!(runs, r#" font-weight="{}""#, face.weight);
            }
            if face.italic {
                runs.push_str(r#" font-style="italic""#);
            }
            if run.color.alpha < 1.0 {
                let _ = write!(runs, r#" fill-opacity="{}""#, n(run.color.alpha));
            }
            if let Some(k) = run.kerning {
                let _ = write!(runs, r#" letter-spacing="{}""#, n(k));
            }
            let _ = write!(runs, ">{}</tspan>", esc(&text));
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
            r##"<text xml:space="preserve" text-anchor="{anchor}"{deco}><textPath xlink:href="#{pid}" startOffset="{start}">{runs}</textPath></text>"##
        );
    }

    fn anchor_name(&self, info: &TextInfo) -> &'static str {
        match info.alignment {
            1 => "end",
            2 => "middle",
            _ => "start",
        }
    }

    /// Size of a text layer's content after overrides: wrapped at `width` when given and the
    /// layer wraps, else on its own lines. Used to size text in stack layouts.
    pub(super) fn text_size(&mut self, idx: NodeIdx, ov: &Overrides, width: Option<f64>) -> (f64, f64) {
        let style = analysis::node_style(self.doc, idx);
        let info = ov.text_info(self.doc, idx, &style);
        let wraps = self.text_wraps(idx, ov);
        let lines = self.wrap_lines(&info, width.filter(|_| wraps));
        let mut w: f64 = 0.0;
        let mut h = 0.0;
        for line in &lines {
            let size = line_font_size(&info, line);
            h += info.line_height.unwrap_or(size * 1.2);
            let lw: f64 = line.iter().map(|(t, r)| self.run_width(&info, t, *r)).sum();
            w = w.max(lw);
        }
        (w, h)
    }

    /// Whether a text layer wraps at its frame width. Older files say so with
    /// `textBehaviour` (1 fixed width, 2 fixed size); Sketch 2025+ leaves that out and uses
    /// the layer's horizontal sizing instead, where only "fit" (1) keeps text on one line.
    pub(super) fn text_wraps(&self, idx: NodeIdx, ov: &Overrides) -> bool {
        let layer = &self.doc.node(idx).layer;
        if let Some(behaviour) = layer.text_behaviour {
            return matches!(behaviour, 1 | 2);
        }
        let id = self.doc.node(idx).id_str().unwrap_or("");
        matches!(
            ov.get_i64(id, "horizontalSizing").or(layer.horizontal_sizing),
            Some(0 | 2)
        )
    }

    /// Width of a segment of run `r`, with the run's letter spacing.
    fn run_width(&mut self, info: &TextInfo, text: &str, r: usize) -> f64 {
        if text.is_empty() {
            return 0.0;
        }
        let run = &info.runs[r];
        let text = transform(info, text);
        let spacing = run.kerning.unwrap_or(0.0) * text.chars().count() as f64;
        let key = (run.font_name.clone(), run.weight, run.font_size.to_bits(), text);
        if let Some(w) = self.text_widths.get(&key) {
            return w + spacing;
        }
        let set = self.metric_fonts();
        let mut face = fonts::resolve_font(Some(&set), &run.font_name);
        if let Some(w) = run.weight {
            face.weight = w;
        }
        let w = fonts::advance_width(&set, &face, &key.3, run.font_size)
            .unwrap_or_else(|| estimate_width(&key.3, run.font_size));
        self.text_widths.insert(key, w);
        w + spacing
    }

    fn wrap_lines(&mut self, info: &TextInfo, width: Option<f64>) -> Vec<Vec<(String, usize)>> {
        layout_lines(info, width, &mut |text, r| self.run_width(info, text, r))
    }
}

#[cfg(test)]
pub(super) fn default_run(end: usize) -> TextRun {
    TextRun {
        start: 0,
        end,
        font_name: style::DEFAULT_FONT.into(),
        font_size: style::DEFAULT_FONT_SIZE,
        weight: None,
        color: Color::default(),
        kerning: None,
    }
}

/// Rough advance width used only to wrap fixed-width text; real metrics need shaping.
pub(super) fn estimate_width(text: &str, size: f64) -> f64 {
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
pub(super) fn break_tokens(text: &str) -> Vec<&str> {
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

fn transform(info: &TextInfo, text: &str) -> String {
    match info.text_transform {
        1 => text.to_uppercase(),
        2 => text.to_lowercase(),
        _ => text.to_string(),
    }
}

/// The largest font size on a line, for its line height.
fn line_font_size(info: &TextInfo, line: &[(String, usize)]) -> f64 {
    let size = line.iter().map(|(_, r)| info.runs[*r].font_size).fold(0.0, f64::max);
    if size > 0.0 { size } else { style::DEFAULT_FONT_SIZE }
}

/// Splits text into lines of `(segment, run index)`, breaking at newlines and, given a wrap
/// `width`, wrapping lines with a single style greedily. `measure` gives the width of a
/// segment of a run.
pub(super) fn layout_lines(
    info: &TextInfo,
    width: Option<f64>,
    measure: &mut dyn FnMut(&str, usize) -> f64,
) -> Vec<Vec<(String, usize)>> {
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
    let Some(width) = width.filter(|w| *w > 0.0) else {
        return lines;
    };
    let mut out = Vec::new();
    for line in lines {
        if line.len() != 1 {
            out.push(line);
            continue;
        }
        let (text, r) = &line[0];
        // Line widths add up word by word: measuring each candidate line from its start
        // would cost time quadratic in the paragraph's length. Kerning across a space is
        // negligible.
        let mut current = String::new();
        let mut current_width = 0.0;
        for token in break_tokens(text) {
            let candidate_width = current_width + measure(token.trim_end(), *r);
            // Half a pixel of slack: Sketch sizes fixed-width text to its exact width.
            if !current.is_empty() && candidate_width > width + 0.5 {
                out.push(vec![(current.trim_end().to_string(), *r)]);
                current = token.trim_start().to_string();
                current_width = measure(&current, *r);
            } else {
                current.push_str(token);
                current_width += measure(token, *r);
            }
        }
        out.push(vec![(current, *r)]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapping() {
        let info = TextInfo::parse(&None, &Style::default());
        let mut info = info;
        info.content = "aaaa bbbb cccc".into();
        info.runs = vec![TextRun {
            font_size: 10.0,
            ..default_run(14)
        }];
        let mut estimate = |t: &str, _: usize| estimate_width(t, 10.0);
        let lines = layout_lines(&info, Some(30.0), &mut estimate);
        assert_eq!(lines.len(), 3);
        assert_eq!(layout_lines(&info, None, &mut estimate).len(), 1);
        assert_eq!(break_tokens("ab cd"), vec!["ab ", "cd"]);
        // CJK text is written as code points: CI keeps CJK characters out of the repository.
        assert_eq!(break_tokens("\u{4E00}\u{4E8C}ab"), vec!["\u{4E00}", "\u{4E8C}", "ab"]);
        info.content = "\u{4E00}".repeat(14);
        info.runs = vec![TextRun {
            font_size: 10.0,
            ..default_run(info.content.len())
        }];
        let lines = layout_lines(&info, Some(100.0), &mut estimate);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(lines[0][0].0.chars().count(), 10);
    }
}
