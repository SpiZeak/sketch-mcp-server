//! Stack (flex) layout of Sketch 2025 containers inside symbol instances.
//!
//! Sketch saves every layer on a page already laid out, but an instance stores only its own
//! frame: the layers of its master are laid out again for the instance's size and overrides
//! (other text, shown or hidden layers, swapped symbols). This module repeats that layout.
//! The rules were checked against the frames Sketch saved for its own stacks.

use super::Ctx;
use super::symbols::Overrides;
use crate::sketch::document::NodeIdx;
use crate::sketch::raw::{FlexItem, Frame, GroupLayout, parse_point};
use crate::sketch::style;

const FIT: i64 = 1;
const FILL: i64 = 2;
const RELATIVE: i64 = 3;

/// A child placed by the stack, in layout order.
struct Item {
    slot: usize,
    idx: NodeIdx,
    width: Option<f64>,
    height: Option<f64>,
    fill_main: bool,
}

/// A layer's minimum and maximum size as `((min_w, min_h), (max_w, max_h))`; zero means
/// no limit.
fn limits(doc: &crate::sketch::document::Document, idx: NodeIdx) -> ((f64, f64), (f64, f64)) {
    let layer = &doc.node(idx).layer;
    let size = |s: Option<&str>| s.and_then(parse_point).unwrap_or((0.0, 0.0));
    (size(layer.min_size.as_deref()), size(layer.max_size.as_deref()))
}

/// `v` kept between `min` and `max`, where a zero `max` is no limit.
fn clamp_axis(v: f64, min: f64, max: f64) -> f64 {
    let v = if max > 0.0 { v.min(max) } else { v };
    v.max(min)
}

/// The stack layout of a container, when it has one that this module lays out.
pub(super) fn stack_layout(ctx: &Ctx<'_>, idx: NodeIdx) -> Option<GroupLayout> {
    let layout: GroupLayout = style::parse_raw(&ctx.doc.node(idx).layer.group_layout);
    layout.is_flex().then_some(layout)
}

impl Ctx<'_> {
    /// Frames for the children of the stack container `parent` laid out at `size`, by child
    /// slot. Children outside the layout (ignoring it) get `None` and keep their constraints;
    /// hidden children that do not keep their space get `None` too and are not drawn.
    pub(super) fn stack_frames(
        &mut self,
        parent: NodeIdx,
        layout: &GroupLayout,
        size: (f64, f64),
        ov: &Overrides,
    ) -> Vec<Option<Frame>> {
        if layout.wrapping_enabled {
            return self.wrapped_frames(parent, layout, size, ov);
        }
        let doc = self.doc;
        let p = &doc.node(parent).layer;
        let horizontal = layout.flex_direction == 0;
        let (w, h) = size;
        let parent_old = doc.node(parent).frame();
        let relative_width = |c: NodeIdx, stored: f64| {
            let layer = &doc.node(c).layer;
            let pct = layer
                .percentage_size
                .as_deref()
                .and_then(parse_point)
                .map(|p| p.0)
                .filter(|p| *p > 0.0)
                .unwrap_or_else(|| {
                    if parent_old.width > 0.0 {
                        stored / parent_old.width
                    } else {
                        1.0
                    }
                });
            pct * w
        };
        let inner_w = (w - p.left_padding - p.right_padding).max(0.0);
        let inner_h = (h - p.top_padding - p.bottom_padding).max(0.0);
        let children = doc.node(parent).children.clone();
        let mut frames = vec![None; children.len()];

        // The topmost layer in the layer list comes first.
        let mut items = Vec::new();
        for (slot, &c) in children.iter().enumerate().rev() {
            if !self.takes_part(c, ov) {
                continue;
            }
            let (ws, hs) = self.sizing(c, ov);
            let stored = doc.node(c).frame();
            let ((min_w, _), (max_w, _)) = limits(doc, c);
            let width = match ws {
                FILL if !horizontal => Some(inner_w),
                FILL => None,
                FIT => Some(self.fit_size(c, ov, None, 0).0),
                RELATIVE => Some(relative_width(c, stored.width)),
                _ => Some(stored.width),
            }
            .map(|w| clamp_axis(w, min_w, max_w));
            items.push(Item {
                slot,
                idx: c,
                width,
                height: None,
                fill_main: if horizontal { ws == FILL } else { hs == FILL },
            });
        }
        let gaps = layout.all_gutters_gap * items.len().saturating_sub(1) as f64;

        // Widths of horizontal fills share what the fixed and fitted children leave.
        if horizontal {
            let used: f64 = items.iter().filter_map(|i| i.width).sum();
            let fills = items.iter().filter(|i| i.width.is_none()).count();
            let share = if fills > 0 {
                ((inner_w - used - gaps) / fills as f64).max(0.0)
            } else {
                0.0
            };
            for item in items.iter_mut().filter(|i| i.width.is_none()) {
                let ((min_w, _), (max_w, _)) = limits(doc, item.idx);
                item.width = Some(clamp_axis(share, min_w, max_w));
            }
        }
        // Heights, now that widths (and so text wrapping) are known.
        for item in &mut items {
            let (_, hs) = self.sizing(item.idx, ov);
            let layer = &doc.node(item.idx).layer;
            let stored = doc.node(item.idx).frame();
            let ((_, min_h), (_, max_h)) = limits(doc, item.idx);
            item.height = match hs {
                FILL if horizontal => Some(inner_h),
                FILL => None,
                FIT => Some(self.fit_size(item.idx, ov, item.width, 0).1),
                RELATIVE => Some(
                    layer
                        .percentage_size
                        .as_deref()
                        .and_then(parse_point)
                        .map(|p| p.1)
                        .filter(|p| *p > 0.0)
                        .unwrap_or_else(|| {
                            if parent_old.height > 0.0 {
                                stored.height / parent_old.height
                            } else {
                                1.0
                            }
                        })
                        * h,
                ),
                _ => Some(stored.height),
            }
            .map(|h| clamp_axis(h, min_h, max_h));
        }
        if !horizontal {
            let used: f64 = items.iter().filter_map(|i| i.height).sum();
            let fills = items.iter().filter(|i| i.height.is_none()).count();
            let share = if fills > 0 {
                ((inner_h - used - gaps) / fills as f64).max(0.0)
            } else {
                0.0
            };
            for item in items.iter_mut().filter(|i| i.height.is_none()) {
                let ((_, min_h), (_, max_h)) = limits(doc, item.idx);
                item.height = Some(clamp_axis(share, min_h, max_h));
            }
        }

        let main_len = |i: &Item| if horizontal { i.width } else { i.height }.unwrap_or(0.0);
        let cross_len = |i: &Item| if horizontal { i.height } else { i.width }.unwrap_or(0.0);
        let (inner_main, inner_cross) = if horizontal {
            (inner_w, inner_h)
        } else {
            (inner_h, inner_w)
        };
        let (start_main, start_cross) = if horizontal {
            (p.left_padding, p.top_padding)
        } else {
            (p.top_padding, p.left_padding)
        };
        let total: f64 = items.iter().map(main_len).sum::<f64>() + gaps;
        let free = if items.iter().any(|i| i.fill_main) {
            0.0
        } else {
            inner_main - total
        };
        let (mut pos, step) = match layout.justify_content {
            1 => (start_main + free / 2.0, layout.all_gutters_gap),
            2 => (start_main + free, layout.all_gutters_gap),
            3 if items.len() > 1 => (
                start_main,
                layout.all_gutters_gap + free.max(0.0) / (items.len() - 1) as f64,
            ),
            _ => (start_main, layout.all_gutters_gap),
        };
        for item in &items {
            let (main, cross) = (main_len(item), cross_len(item));
            let cross_pos = match layout.align_items {
                1 => start_cross + (inner_cross - cross) / 2.0,
                2 => start_cross + inner_cross - cross,
                _ => start_cross,
            };
            frames[item.slot] = Some(if horizontal {
                Frame {
                    x: pos,
                    y: cross_pos,
                    width: main,
                    height: cross,
                }
            } else {
                Frame {
                    x: cross_pos,
                    y: pos,
                    width: cross,
                    height: main,
                }
            });
            pos += main + step;
        }
        frames
    }

    /// A stack that wraps: children fill a line until the next does not fit, each line is
    /// justified on its own, and lines follow each other with the cross-axis gap. Children
    /// keep their own size (fitted to their content where they fit it); filling is not
    /// spread across a wrapping line. This reproduces all 49 wrapping stacks Sketch saved in
    /// the files it was checked against.
    fn wrapped_frames(
        &mut self,
        parent: NodeIdx,
        layout: &GroupLayout,
        size: (f64, f64),
        ov: &Overrides,
    ) -> Vec<Option<Frame>> {
        let doc = self.doc;
        let p = &doc.node(parent).layer;
        let horizontal = layout.flex_direction == 0;
        let inner_main = if horizontal {
            size.0 - p.left_padding - p.right_padding
        } else {
            size.1 - p.top_padding - p.bottom_padding
        }
        .max(0.0);
        let (start_main, start_cross) = if horizontal {
            (p.left_padding, p.top_padding)
        } else {
            (p.top_padding, p.left_padding)
        };
        let parent_old = doc.node(parent).frame();
        let children = doc.node(parent).children.clone();
        let mut frames = vec![None; children.len()];
        let gap = layout.all_gutters_gap;

        // (slot, main, cross), topmost layer first.
        let mut items = Vec::new();
        for (slot, &c) in children.iter().enumerate().rev() {
            if !self.takes_part(c, ov) {
                continue;
            }
            let (ws, hs) = self.sizing(c, ov);
            let stored = doc.node(c).frame();
            let fitted = (ws == FIT || hs == FIT).then(|| self.fit_size(c, ov, None, 0));
            let pct = doc.node(c).layer.percentage_size.as_deref().and_then(parse_point);
            let w = if ws == FIT {
                fitted.map_or(stored.width, |f| f.0)
            } else if ws == RELATIVE {
                pct.map(|p| p.0).filter(|p| *p > 0.0).unwrap_or_else(|| {
                    if parent_old.width > 0.0 {
                        stored.width / parent_old.width
                    } else {
                        1.0
                    }
                }) * size.0
            } else {
                stored.width
            };
            let h = if hs == FIT {
                fitted.map_or(stored.height, |f| f.1)
            } else if hs == RELATIVE {
                pct.map(|p| p.1).filter(|p| *p > 0.0).unwrap_or_else(|| {
                    if parent_old.height > 0.0 {
                        stored.height / parent_old.height
                    } else {
                        1.0
                    }
                }) * size.1
            } else {
                stored.height
            };
            let ((min_w, min_h), (max_w, max_h)) = limits(doc, c);
            let (w, h) = (clamp_axis(w, min_w, max_w), clamp_axis(h, min_h, max_h));
            let (main, cross) = if horizontal { (w, h) } else { (h, w) };
            items.push((slot, main, cross));
        }

        let mut lines: Vec<Vec<(usize, f64, f64)>> = Vec::new();
        let mut used = 0.0;
        for item in items {
            let fits = lines
                .last()
                .is_some_and(|line| !line.is_empty() && used + gap + item.1 <= inner_main + 0.5);
            if fits {
                used += gap + item.1;
                lines.last_mut().expect("a line").push(item);
            } else {
                used = item.1;
                lines.push(vec![item]);
            }
        }

        let mut cross_pos = start_cross;
        for line in &lines {
            let total: f64 = line.iter().map(|i| i.1).sum::<f64>() + gap * line.len().saturating_sub(1) as f64;
            let free = inner_main - total;
            let (mut pos, step) = match layout.justify_content {
                1 => (start_main + free / 2.0, gap),
                2 => (start_main + free, gap),
                3 if line.len() > 1 => (start_main, gap + free.max(0.0) / (line.len() - 1) as f64),
                _ => (start_main, gap),
            };
            let line_cross = line.iter().map(|i| i.2).fold(0.0, f64::max);
            for &(slot, main, cross) in line {
                let offset = match layout.align_items {
                    1 => (line_cross - cross) / 2.0,
                    2 => line_cross - cross,
                    _ => 0.0,
                };
                frames[slot] = Some(if horizontal {
                    Frame {
                        x: pos,
                        y: cross_pos + offset,
                        width: main,
                        height: cross,
                    }
                } else {
                    Frame {
                        x: cross_pos + offset,
                        y: pos,
                        width: cross,
                        height: main,
                    }
                });
                pos += main + step;
            }
            cross_pos += line_cross + layout.cross_axis_gutter_gap;
        }
        frames
    }

    /// Whether a child is placed by its parent's stack: not set to ignore the layout, and
    /// visible or keeping its space while hidden.
    fn takes_part(&self, idx: NodeIdx, ov: &Overrides) -> bool {
        let node = self.doc.node(idx);
        let item: FlexItem = style::parse_raw(&node.layer.flex_item);
        if item.ignore_layout {
            return false;
        }
        let preserve = node
            .id_str()
            .and_then(|id| ov.get_bool(id, "preservesSpaceWhenHidden"))
            .unwrap_or(item.preserve_space_when_hidden);
        preserve || self.is_visible(idx, ov)
    }

    /// Horizontal and vertical sizing, after `horizontalSizing`/`verticalSizing` overrides.
    fn sizing(&self, idx: NodeIdx, ov: &Overrides) -> (i64, i64) {
        let node = self.doc.node(idx);
        let id = node.id_str().unwrap_or("");
        (
            ov.get_sizing(id, "horizontalSizing")
                .or(node.layer.horizontal_sizing)
                .unwrap_or(0),
            ov.get_sizing(id, "verticalSizing")
                .or(node.layer.vertical_sizing)
                .unwrap_or(0),
        )
    }

    /// Whether an override reaches the layer or anything inside it.
    fn touched(&self, idx: NodeIdx, ov: &Overrides) -> bool {
        if ov.is_empty() {
            return false;
        }
        let doc = self.doc;
        std::iter::once(idx)
            .chain(doc.descendants(idx))
            .filter_map(|i| doc.node(i).id_str())
            .any(|id| ov.targets(id))
    }

    /// The size a layer takes when sized to fit its content, given its width when that is
    /// already decided (for wrapping text). Layers no override reaches keep the size Sketch
    /// saved, so measuring differences cannot move them.
    fn fit_size(&mut self, idx: NodeIdx, ov: &Overrides, width: Option<f64>, depth: usize) -> (f64, f64) {
        let doc = self.doc;
        let node = doc.node(idx);
        let stored = node.frame();
        let same_width = width.is_none_or(|w| (w - stored.width).abs() < 0.5);
        if (same_width && !self.touched(idx, ov)) || depth > super::MAX_SYMBOL_DEPTH {
            return (stored.width, stored.height);
        }
        match node.class() {
            "text" => {
                let wraps = self.text_wraps(idx, ov);
                let (w, h) = self.text_size(idx, ov, width);
                (if wraps { width.unwrap_or(stored.width) } else { w }, h)
            }
            "symbolInstance" => {
                let id = node.id_str().unwrap_or("");
                let Some(master) = self.instance_master(idx, ov) else {
                    return (stored.width, stored.height);
                };
                let inner = Overrides::from_instance(doc, idx).with_outer(ov, id);
                match stack_layout(self, master) {
                    Some(layout) => {
                        self.content_size(master, &layout, &inner, (stored.width, stored.height), depth + 1)
                    }
                    None => (stored.width, stored.height),
                }
            }
            _ => match stack_layout(self, idx) {
                Some(layout) => self.content_size(idx, &layout, ov, (stored.width, stored.height), depth + 1),
                None => (stored.width, stored.height),
            },
        }
    }

    /// Size of a stack container fitted to its children: per axis, the content plus padding
    /// where the container fits its content, else `stored`; never below its minimum size.
    fn content_size(
        &mut self,
        idx: NodeIdx,
        layout: &GroupLayout,
        ov: &Overrides,
        stored: (f64, f64),
        depth: usize,
    ) -> (f64, f64) {
        let doc = self.doc;
        if layout.wrapping_enabled {
            // Wrapped at its own width or height: the content is where the lines end up.
            let layer = &doc.node(idx).layer;
            let (right, bottom) = self
                .wrapped_frames(idx, layout, stored, ov)
                .into_iter()
                .flatten()
                .fold((0.0_f64, 0.0_f64), |(r, b), f| {
                    (r.max(f.x + f.width), b.max(f.y + f.height))
                });
            let (ws, hs) = (layer.horizontal_sizing.unwrap_or(0), layer.vertical_sizing.unwrap_or(0));
            let ((min_w, min_h), (max_w, max_h)) = limits(doc, idx);
            return (
                if ws == FIT {
                    clamp_axis(right + layer.right_padding, min_w, max_w)
                } else {
                    stored.0
                },
                if hs == FIT {
                    clamp_axis(bottom + layer.bottom_padding, min_h, max_h)
                } else {
                    stored.1
                },
            );
        }
        let horizontal = layout.flex_direction == 0;
        let mut main: f64 = 0.0;
        let mut cross: f64 = 0.0;
        let mut count = 0usize;
        for c in doc.node(idx).children.clone() {
            if !self.takes_part(c, ov) {
                continue;
            }
            let (ws, hs) = self.sizing(c, ov);
            let saved = doc.node(c).frame();
            let fitted = (ws == FIT || hs == FIT).then(|| self.fit_size(c, ov, None, depth));
            let w = if ws == FIT {
                fitted.map_or(saved.width, |f| f.0)
            } else {
                saved.width
            };
            let h = if hs == FIT {
                fitted.map_or(saved.height, |f| f.1)
            } else {
                saved.height
            };
            let (m, x) = if horizontal { (w, h) } else { (h, w) };
            main += m;
            cross = cross.max(x);
            count += 1;
        }
        main += layout.all_gutters_gap * count.saturating_sub(1) as f64;
        let layer = &doc.node(idx).layer;
        let pad_w = layer.left_padding + layer.right_padding;
        let pad_h = layer.top_padding + layer.bottom_padding;
        let (content_w, content_h) = if horizontal {
            (main + pad_w, cross + pad_h)
        } else {
            (cross + pad_w, main + pad_h)
        };
        let (ws, hs) = (layer.horizontal_sizing.unwrap_or(0), layer.vertical_sizing.unwrap_or(0));
        let ((min_w, min_h), (max_w, max_h)) = limits(doc, idx);
        (
            if ws == FIT {
                clamp_axis(content_w, min_w, max_w)
            } else {
                stored.0
            },
            if hs == FIT {
                clamp_axis(content_h, min_h, max_h)
            } else {
                stored.1
            },
        )
    }
}
