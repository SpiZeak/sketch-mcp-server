//! Shape geometry: Sketch curve points to SVG path data, rounded rectangles, and
//! resizing-constraint layout for resized symbol instances.

use std::fmt::Write;

use crate::sketch::raw::{Frame, Layer, parse_point};
use crate::sketch::style::CurvePoint;

/// Formats a coordinate compactly (at most 3 decimals, no trailing zeros).
pub(super) fn n(v: f64) -> String {
    if !v.is_finite() {
        return "0".into();
    }
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_string() }
}

/// SVG path for Sketch curve points normalised to the frame `f` (drawn at `f.x`, `f.y`).
///
/// Sketch stores the outgoing control point of a vertex in `curveFrom` and the incoming one
/// in `curveTo`, so the segment A→B is `C A.curveFrom B.curveTo B`.
pub(super) fn points_path(points: &[CurvePoint], closed: bool, f: Frame) -> String {
    let mut d = String::new();
    let Some(first) = points.first() else { return d };
    let p = |(x, y): (f64, f64)| format!("{} {}", n(f.x + x * f.width), n(f.y + y * f.height));
    let _ = write!(d, "M{}", p(first.point));
    let segment = |d: &mut String, a: &CurvePoint, b: &CurvePoint| {
        if a.has_curve_from || b.has_curve_to {
            let c1 = if a.has_curve_from { a.curve_from } else { a.point };
            let c2 = if b.has_curve_to { b.curve_to } else { b.point };
            let _ = write!(d, "C{} {} {}", p(c1), p(c2), p(b.point));
        } else {
            let _ = write!(d, "L{}", p(b.point));
        }
    };
    for pair in points.windows(2) {
        segment(&mut d, &pair[0], &pair[1]);
    }
    if closed && points.len() > 1 {
        segment(&mut d, &points[points.len() - 1], first);
        d.push('Z');
    }
    d
}

/// Rounded rectangle filling frame `f`, with per-corner radii
/// (top-left, top-right, bottom-right, bottom-left).
pub(super) fn rect_path(f: Frame, radii: [f64; 4]) -> String {
    let (x0, y0, w, h) = (f.x, f.y, f.width, f.height);
    let (x1, y1) = (x0 + w, y0 + h);
    let max = (w.min(h) / 2.0).max(0.0);
    let [tl, tr, br, bl] = radii.map(|r| r.clamp(0.0, max));
    if tl == 0.0 && tr == 0.0 && br == 0.0 && bl == 0.0 {
        return format!("M{} {}H{}V{}H{}Z", n(x0), n(y0), n(x1), n(y1), n(x0));
    }
    let arc = |r: f64, x: f64, y: f64| {
        if r > 0.0 {
            format!("A{} {} 0 0 1 {} {}", n(r), n(r), n(x), n(y))
        } else {
            String::new()
        }
    };
    format!(
        "M{} {}H{}{}V{}{}H{}{}V{}{}Z",
        n(x0 + tl),
        n(y0),
        n(x1 - tr),
        arc(tr, x1, y0 + tr),
        n(y1 - br),
        arc(br, x1 - br, y1),
        n(x0 + bl),
        arc(bl, x0, y1 - bl),
        n(y0 + tl),
        arc(tl, x0 + tl, y0),
    )
}

/// A rectangle with smooth ("squircle") corners, approximated with one cubic per corner:
/// the curve starts `radius * (1 + smoothing)` from the corner instead of `radius`, while
/// its control points stay where a circular arc's would be.
pub(super) fn smooth_rect_path(f: Frame, radii: [f64; 4], smoothing: f64) -> String {
    const K: f64 = 1.0 - 0.552_284_75;
    let (x0, y0, w, h) = (f.x, f.y, f.width, f.height);
    let (x1, y1) = (x0 + w, y0 + h);
    let max = (w.min(h) / 2.0).max(0.0);
    let s = smoothing.clamp(0.0, 1.0);
    // (extent along each edge, control distance from the corner)
    let [tl, tr, br, bl] = radii.map(|r| {
        let r = r.clamp(0.0, max);
        let extent = (r * (1.0 + s)).min(max);
        (extent, (r * K).min(extent))
    });
    let mut d = format!("M{} {}", n(x0 + tl.0), n(y0));
    let _ = write!(d, "H{}", n(x1 - tr.0));
    if tr.0 > 0.0 {
        let _ = write!(
            d,
            "C{} {} {} {} {} {}",
            n(x1 - tr.1),
            n(y0),
            n(x1),
            n(y0 + tr.1),
            n(x1),
            n(y0 + tr.0)
        );
    }
    let _ = write!(d, "V{}", n(y1 - br.0));
    if br.0 > 0.0 {
        let _ = write!(
            d,
            "C{} {} {} {} {} {}",
            n(x1),
            n(y1 - br.1),
            n(x1 - br.1),
            n(y1),
            n(x1 - br.0),
            n(y1)
        );
    }
    let _ = write!(d, "H{}", n(x0 + bl.0));
    if bl.0 > 0.0 {
        let _ = write!(
            d,
            "C{} {} {} {} {} {}",
            n(x0 + bl.1),
            n(y1),
            n(x0),
            n(y1 - bl.1),
            n(x0),
            n(y1 - bl.0)
        );
    }
    let _ = write!(d, "V{}", n(y0 + tl.0));
    if tl.0 > 0.0 {
        let _ = write!(
            d,
            "C{} {} {} {} {} {}",
            n(x0),
            n(y0 + tl.1),
            n(x0 + tl.1),
            n(y0),
            n(x0 + tl.0),
            n(y0)
        );
    }
    d.push('Z');
    d
}

/// Ellipse inscribed in frame `f`.
pub(super) fn ellipse_path(f: Frame) -> String {
    let (rx, ry) = (f.width / 2.0, f.height / 2.0);
    let cy = f.y + ry;
    format!(
        "M{x0} {cy}A{rx} {ry} 0 1 1 {x1} {cy}A{rx} {ry} 0 1 1 {x0} {cy}Z",
        x0 = n(f.x),
        x1 = n(f.x + f.width),
        cy = n(cy),
        rx = n(rx),
        ry = n(ry),
    )
}

/// Allows only path-data characters, so legacy `pathData` cannot inject markup.
pub(super) fn sanitize_path_data(d: &str) -> Option<String> {
    let ok = d
        .chars()
        .all(|c| c.is_ascii_digit() || " \t\n,.-+eEMmLlHhVvCcSsQqTtAaZz".contains(c));
    (ok && d.chars().any(|c| c.is_ascii_alphabetic())).then(|| d.to_string())
}

const FIX_RIGHT: i64 = 1;
const FIX_WIDTH: i64 = 2;
const FIX_LEFT: i64 = 4;
const FIX_BOTTOM: i64 = 8;
const FIX_HEIGHT: i64 = 16;
const FIX_TOP: i64 = 32;

fn axis(pos: f64, size: f64, old: f64, new: f64, fix_start: bool, fix_end: bool, fix_size: bool) -> (f64, f64) {
    let ratio = if old > 0.0 { new / old } else { 1.0 };
    let end_margin = old - pos - size;
    let (p, s) = match (fix_start, fix_end, fix_size) {
        (true, true, _) => (pos, size + new - old),
        (true, false, true) => (pos, size),
        (false, true, true) => (pos + new - old, size),
        (true, false, false) => (pos, new - end_margin * ratio - pos),
        (false, true, false) => {
            let p = pos * ratio;
            (p, new - end_margin - p)
        }
        (false, false, true) => ((pos + size / 2.0) * ratio - size / 2.0, size),
        (false, false, false) => (pos * ratio, size * ratio),
    };
    (p, s.max(0.0))
}

/// New frame of a child when its parent is resized from `old` to `new`, following Sketch's
/// resizing constraints (`resizingConstraint`, where a cleared bit means "fixed").
pub(super) fn constrain(child: Frame, constraint: Option<i64>, old: (f64, f64), new: (f64, f64)) -> Frame {
    if (old.0 - new.0).abs() < 1e-6 && (old.1 - new.1).abs() < 1e-6 {
        return child;
    }
    let c = constraint.unwrap_or(63);
    let fixed = |bit: i64| c & bit == 0;
    let (x, width) = axis(
        child.x,
        child.width,
        old.0,
        new.0,
        fixed(FIX_LEFT),
        fixed(FIX_RIGHT),
        fixed(FIX_WIDTH),
    );
    let (y, height) = axis(
        child.y,
        child.height,
        old.1,
        new.1,
        fixed(FIX_TOP),
        fixed(FIX_BOTTOM),
        fixed(FIX_HEIGHT),
    );
    Frame { x, y, width, height }
}

const PIN_MIN: i64 = 1;
const PIN_MAX: i64 = 4;
const SIZING_RELATIVE: i64 = 3;

/// One axis of the Sketch 2025+ sizing and pinning model.
///
/// Fixed and fit layers keep their size, pinned to both edges they stretch, pinned to one
/// edge they keep that margin, and unpinned layers stay centred proportionally. Relative
/// layers scale by `percentageSize` (or their old share of the parent) and follow their pins.
fn pinned_axis(pos: f64, size: f64, old: f64, new: f64, pins: i64, sizing: i64, percentage: Option<f64>) -> (f64, f64) {
    let ratio = if old > 0.0 { new / old } else { 1.0 };
    let end_margin = old - pos - size;
    let start_pinned = pins & PIN_MIN != 0;
    let end_pinned = pins & PIN_MAX != 0;
    if sizing == SIZING_RELATIVE {
        let new_size = percentage
            .filter(|p| p.is_finite() && *p > 0.0)
            .map(|p| p * new)
            .unwrap_or(size * ratio)
            .max(0.0);
        let new_pos = if start_pinned && end_pinned {
            // Both edges cannot stay fixed while the size is relative; keep the centre.
            (pos + size / 2.0) * ratio - new_size / 2.0
        } else if start_pinned {
            pos
        } else if end_pinned {
            new - end_margin - new_size
        } else {
            pos * ratio
        };
        return (new_pos, new_size);
    }
    if start_pinned && end_pinned {
        (pos, (size + new - old).max(0.0))
    } else if start_pinned {
        (pos, size)
    } else if end_pinned {
        (new - end_margin - size, size)
    } else {
        ((pos + size / 2.0) * ratio - size / 2.0, size)
    }
}

/// New frame of a child when its parent is resized from `old` to `new`, using Sketch 2025+
/// pins and sizing when the layer has them and the older `resizingConstraint` bits otherwise.
pub(super) fn constrain_layer(child: Frame, layer: &Layer, old: (f64, f64), new: (f64, f64)) -> Frame {
    if (old.0 - new.0).abs() < 1e-6 && (old.1 - new.1).abs() < 1e-6 {
        return child;
    }
    if layer.horizontal_pins.is_none() && layer.vertical_pins.is_none() {
        return constrain(child, layer.resizing_constraint, old, new);
    }
    let legacy = constrain(child, layer.resizing_constraint, old, new);
    let percentage = layer.percentage_size.as_deref().and_then(parse_point);
    let (x, width) = match layer.horizontal_pins {
        Some(pins) => pinned_axis(
            child.x,
            child.width,
            old.0,
            new.0,
            pins,
            layer.horizontal_sizing.unwrap_or(0),
            percentage.map(|p| p.0),
        ),
        None => (legacy.x, legacy.width),
    };
    let (y, height) = match layer.vertical_pins {
        Some(pins) => pinned_axis(
            child.y,
            child.height,
            old.1,
            new.1,
            pins,
            layer.vertical_sizing.unwrap_or(0),
            percentage.map(|p| p.1),
        ),
        None => (legacy.y, legacy.height),
    };
    Frame { x, y, width, height }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(x: f64, y: f64, width: f64, height: f64) -> Frame {
        Frame { x, y, width, height }
    }

    fn pt(x: f64, y: f64) -> CurvePoint {
        CurvePoint {
            point: (x, y),
            curve_from: (x, y),
            curve_to: (x, y),
            has_curve_from: false,
            has_curve_to: false,
            corner_radius: 0.0,
        }
    }

    #[test]
    fn smooth_corners_start_further_along_the_edge() {
        let d = smooth_rect_path(frame(0.0, 0.0, 100.0, 40.0), [4.0; 4], 0.5);
        assert!(d.starts_with("M6 0H94C"), "{d}");
        assert_eq!(d.matches('C').count(), 4);
        // Extents are clamped to half the shorter side.
        let d = smooth_rect_path(frame(0.0, 0.0, 10.0, 10.0), [5.0; 4], 1.0);
        assert!(d.starts_with("M5 0H5C"), "{d}");
    }

    #[test]
    fn number_formatting() {
        assert_eq!(n(1.0), "1");
        assert_eq!(n(1.23456), "1.235");
        assert_eq!(n(-0.0001), "0");
        assert_eq!(n(f64::NAN), "0");
    }

    #[test]
    fn straight_closed_path() {
        let d = points_path(
            &[pt(0.0, 0.0), pt(1.0, 0.0), pt(1.0, 1.0)],
            true,
            frame(0.0, 0.0, 10.0, 20.0),
        );
        assert_eq!(d, "M0 0L10 0L10 20L0 0Z");
        let d = points_path(&[pt(0.0, 0.0), pt(1.0, 1.0)], false, frame(5.0, 5.0, 10.0, 10.0));
        assert_eq!(d, "M5 5L15 15");
    }

    #[test]
    fn curves_use_outgoing_and_incoming_controls() {
        let mut a = pt(0.0, 0.0);
        a.has_curve_from = true;
        a.curve_from = (0.0, 0.5);
        let mut b = pt(1.0, 1.0);
        b.has_curve_to = true;
        b.curve_to = (0.5, 1.0);
        let d = points_path(&[a, b], false, frame(0.0, 0.0, 100.0, 100.0));
        assert_eq!(d, "M0 0C0 50 50 100 100 100");
    }

    #[test]
    fn rect_radii_are_clamped() {
        assert_eq!(rect_path(frame(0.0, 0.0, 10.0, 4.0), [0.0; 4]), "M0 0H10V4H0Z");
        let d = rect_path(frame(0.0, 0.0, 10.0, 4.0), [99.0; 4]);
        assert_eq!(
            d,
            "M2 0H8A2 2 0 0 1 10 2V2A2 2 0 0 1 8 4H2A2 2 0 0 1 0 2V2A2 2 0 0 1 2 0Z"
        );
        assert_eq!(
            ellipse_path(frame(1.0, 1.0, 4.0, 2.0)),
            "M1 2A2 1 0 1 1 5 2A2 1 0 1 1 1 2Z"
        );
    }

    #[test]
    fn sanitizes_legacy_path_data() {
        assert!(sanitize_path_data("M0 0 L1 1 Z").is_some());
        assert!(sanitize_path_data("M0 0\"/><script>").is_none());
    }

    #[test]
    fn constraints() {
        let child = Frame {
            x: 10.0,
            y: 10.0,
            width: 80.0,
            height: 20.0,
        };
        // Pinned left+right: stretches with the parent.
        let pinned = 63 & !FIX_LEFT & !FIX_RIGHT & !FIX_TOP & !FIX_HEIGHT;
        let f = constrain(child, Some(pinned), (100.0, 40.0), (200.0, 40.0));
        assert_eq!((f.x, f.width, f.y, f.height), (10.0, 180.0, 10.0, 20.0));
        // Fixed width, no edges: stays centred.
        let f = constrain(child, Some(63 & !FIX_WIDTH), (100.0, 40.0), (200.0, 40.0));
        assert_eq!((f.x, f.width), (60.0, 80.0));
        // Unconstrained: scales.
        let f = constrain(child, None, (100.0, 40.0), (200.0, 80.0));
        assert_eq!((f.x, f.width, f.y, f.height), (20.0, 160.0, 20.0, 40.0));
        // Pinned right with fixed width.
        let f = constrain(child, Some(63 & !FIX_RIGHT & !FIX_WIDTH), (100.0, 40.0), (150.0, 40.0));
        assert_eq!((f.x, f.width), (60.0, 80.0));
    }

    #[test]
    fn pins_and_sizing_place_children_of_a_resized_frame() {
        let layer = |pins: &str, sizing: i64, percentage: Option<&str>| {
            let json = serde_json::json!({
                "horizontalPins": 1, "verticalPins": 1, "horizontalSizing": 0, "verticalSizing": 0,
            });
            let mut layer: Layer = serde_json::from_value(json).unwrap();
            layer.horizontal_pins = Some(pins.parse().unwrap());
            layer.vertical_pins = Some(pins.parse().unwrap());
            layer.horizontal_sizing = Some(sizing);
            layer.vertical_sizing = Some(sizing);
            layer.percentage_size = percentage.map(str::to_string);
            layer
        };
        let child = Frame {
            x: 10.0,
            y: 10.0,
            width: 80.0,
            height: 20.0,
        };
        // Left/top pinned: stays put, keeps its size.
        let f = constrain_layer(child, &layer("1", 0, None), (100.0, 40.0), (200.0, 80.0));
        assert_eq!((f.x, f.y, f.width, f.height), (10.0, 10.0, 80.0, 20.0));
        // Right/bottom pinned: keeps the margin to the far edge.
        let f = constrain_layer(child, &layer("4", 0, None), (100.0, 40.0), (200.0, 80.0));
        assert_eq!((f.x, f.y, f.width, f.height), (110.0, 50.0, 80.0, 20.0));
        // Both edges pinned: stretches.
        let f = constrain_layer(child, &layer("5", 0, None), (100.0, 40.0), (200.0, 80.0));
        assert_eq!((f.x, f.y, f.width, f.height), (10.0, 10.0, 180.0, 60.0));
        // Unpinned: stays centred proportionally.
        let f = constrain_layer(child, &layer("0", 0, None), (100.0, 40.0), (200.0, 80.0));
        assert_eq!((f.x, f.width), (60.0, 80.0));
        // Relative size, unpinned: size and position scale with the parent.
        let f = constrain_layer(child, &layer("0", 3, None), (100.0, 40.0), (200.0, 80.0));
        assert_eq!((f.x, f.y, f.width, f.height), (20.0, 20.0, 160.0, 40.0));
        // Relative with an explicit percentage size.
        let f = constrain_layer(child, &layer("1", 3, Some("{0.25, 0.5}")), (100.0, 40.0), (200.0, 80.0));
        assert_eq!((f.x, f.y, f.width, f.height), (10.0, 10.0, 50.0, 40.0));
        // Relative pinned right keeps the right margin.
        let f = constrain_layer(child, &layer("4", 3, Some("{0.25, 0.5}")), (100.0, 40.0), (200.0, 80.0));
        assert_eq!((f.x, f.y), (140.0, 30.0));
    }
}
