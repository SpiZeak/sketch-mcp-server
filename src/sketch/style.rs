//! Lazily parsed style, text and shape data, plus their JSON summaries for tools.

use serde::Deserialize;
use serde_json::{Value, json};

use super::raw::{Raw, parse_point};

/// Parses an optional raw JSON field, falling back to `T::default()` if it is missing or
/// malformed. Malformed sub-objects must not make a whole node unreadable.
pub fn parse_raw<T: for<'de> Deserialize<'de> + Default>(raw: &Raw) -> T {
    match raw {
        Some(r) => serde_json::from_str(r.get()).unwrap_or_else(|e| {
            tracing::debug!("ignoring malformed field: {e}");
            T::default()
        }),
        None => T::default(),
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(default)]
pub struct Color {
    pub red: f64,
    pub green: f64,
    pub blue: f64,
    pub alpha: f64,
    /// The colour variable this colour comes from (`swatchID`), as a UUID.
    #[serde(rename = "swatchID", deserialize_with = "uuid_or_none")]
    pub swatch: Option<u128>,
}

impl Default for Color {
    fn default() -> Self {
        Self {
            red: 0.0,
            green: 0.0,
            blue: 0.0,
            alpha: 1.0,
            swatch: None,
        }
    }
}

/// Parses `8-4-4-4-12` hex UUIDs (any case); anything else is `None`.
pub fn parse_uuid(s: &str) -> Option<u128> {
    let hex: String = s.chars().filter(|c| *c != '-').collect();
    (hex.len() == 32).then(|| u128::from_str_radix(&hex, 16).ok()).flatten()
}

/// A UUID in Sketch's form: upper case, hyphenated.
pub fn format_uuid(id: u128) -> String {
    let h = format!("{id:032X}");
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

fn uuid_or_none<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<u128>, D::Error> {
    Ok(Option::<Value>::deserialize(de)?
        .as_ref()
        .and_then(Value::as_str)
        .and_then(parse_uuid))
}

fn channel(v: f64) -> u8 {
    (v * 255.0).round().clamp(0.0, 255.0) as u8
}

impl Color {
    pub fn rgb8(&self) -> (u8, u8, u8) {
        (channel(self.red), channel(self.green), channel(self.blue))
    }

    /// `#rrggbb`, or `#rrggbbaa` when not fully opaque.
    pub fn hex(&self) -> String {
        let (r, g, b) = self.rgb8();
        if self.alpha < 1.0 {
            format!("#{r:02x}{g:02x}{b:02x}{:02x}", channel(self.alpha))
        } else {
            format!("#{r:02x}{g:02x}{b:02x}")
        }
    }

    /// `#rrggbb` without alpha, for SVG attributes that take opacity separately.
    pub fn hex_rgb(&self) -> String {
        let (r, g, b) = self.rgb8();
        format!("#{r:02x}{g:02x}{b:02x}")
    }

    /// `hex` and `rgba`, plus `swatchID` when the colour comes from a colour variable; the
    /// analysis layer replaces that id with the variable's name.
    pub fn to_json(&self) -> Value {
        let (r, g, b) = self.rgb8();
        let mut v = json!({"hex": self.hex(), "rgba": {"r": r, "g": g, "b": b, "a": self.alpha}});
        if let Some(id) = self.swatch {
            v["swatchID"] = json!(format_uuid(id));
        }
        v
    }
}

pub fn color_json(c: Option<&Color>) -> Value {
    c.copied().unwrap_or_default().to_json()
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ContextSettings {
    pub opacity: Option<f64>,
    pub blend_mode: i64,
}

/// CSS/SVG name of a Sketch blend mode (`style.contextSettings.blendMode`).
pub fn blend_mode_name(mode: i64) -> &'static str {
    match mode {
        1 => "darken",
        2 => "multiply",
        3 => "color-burn",
        4 => "lighten",
        5 => "screen",
        6 => "color-dodge",
        7 => "overlay",
        8 => "soft-light",
        9 => "hard-light",
        10 => "difference",
        11 => "exclusion",
        12 => "hue",
        13 => "saturation",
        14 => "color",
        15 => "luminosity",
        16 => "plus-darker",
        17 => "plus-lighter",
        _ => "normal",
    }
}

/// Name of a Sketch line marker (`startMarkerType`/`endMarkerType`).
pub fn marker_name(kind: i64) -> &'static str {
    match kind {
        1 => "openArrow",
        2 => "filledArrow",
        3 => "line",
        4 => "openCircle",
        5 => "filledCircle",
        6 => "openSquare",
        7 => "filledSquare",
        _ => "none",
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct GradientStop {
    pub color: Option<Color>,
    pub position: f64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Gradient {
    pub gradient_type: i64,
    pub from: Option<String>,
    pub to: Option<String>,
    pub stops: Vec<GradientStop>,
    pub elipse_length: f64,
}

impl Gradient {
    pub fn kind(&self) -> &'static str {
        match self.gradient_type {
            1 => "radial",
            2 => "angular",
            _ => "linear",
        }
    }

    pub fn from_point(&self) -> (f64, f64) {
        self.from.as_deref().and_then(parse_point).unwrap_or((0.5, 0.0))
    }

    pub fn to_point(&self) -> (f64, f64) {
        self.to.as_deref().and_then(parse_point).unwrap_or((0.5, 1.0))
    }

    fn to_json(&self) -> Value {
        let (fx, fy) = self.from_point();
        let (tx, ty) = self.to_point();
        json!({
            "type": self.kind(),
            "from": {"x": fx, "y": fy},
            "to": {"x": tx, "y": ty},
            "stops": self.stops.iter().map(|s| json!({
                "color": color_json(s.color.as_ref()),
                "position": s.position,
            })).collect::<Vec<_>>(),
        })
    }
}

fn yes() -> bool {
    true
}

fn fill_type_name(t: i64) -> &'static str {
    match t {
        1 => "gradient",
        4 => "pattern",
        5 => "noise",
        _ => "color",
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fill {
    #[serde(default = "yes")]
    pub is_enabled: bool,
    #[serde(default)]
    pub fill_type: i64,
    #[serde(default)]
    pub color: Option<Color>,
    #[serde(default)]
    pub context_settings: Option<ContextSettings>,
    #[serde(default)]
    pub gradient: Option<Gradient>,
    #[serde(default)]
    pub image: Option<Value>,
    /// 0 tile, 1 fill, 2 stretch, 3 fit.
    #[serde(default)]
    pub pattern_fill_type: i64,
    /// Sketch 2025+: 1 marks a tint, which recolours the layer's contents instead of
    /// painting it; 0 is an ordinary fill. Older files leave it out, and there a fill on a
    /// group, symbol master or instance is a tint.
    #[serde(default)]
    pub layering_type: Option<i64>,
}

impl Fill {
    pub fn opacity(&self) -> f64 {
        self.context_settings.as_ref().and_then(|c| c.opacity).unwrap_or(1.0)
    }

    pub fn is_tint(&self) -> bool {
        self.layering_type == Some(1)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Border {
    #[serde(default = "yes")]
    pub is_enabled: bool,
    #[serde(default)]
    pub fill_type: i64,
    #[serde(default)]
    pub color: Option<Color>,
    #[serde(default)]
    pub context_settings: Option<ContextSettings>,
    #[serde(default)]
    pub gradient: Option<Gradient>,
    #[serde(default)]
    pub position: i64,
    #[serde(default)]
    pub thickness: Option<f64>,
    /// Per-side borders (Sketch 2025+) on rectangular layers.
    #[serde(default)]
    pub sides: Option<BorderSides>,
}

/// Per-side border thicknesses (`MSImmutableStyleBorderSides`). The file format is not
/// published, so the insets are read as Sketch's plugin API (2026.1) and help describe a
/// border's `sides`: one thickness per side in points, 0 turning a side off, and the
/// border's `thickness` being the largest side when the sides are reset. Every file seen so
/// far has a thickness of 1, so absolute values and multiples of `thickness` cannot be told
/// apart; absolute values follow the API.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BorderSides {
    pub top_inset: f64,
    pub right_inset: f64,
    pub bottom_inset: f64,
    pub left_inset: f64,
}

impl BorderSides {
    /// Thicknesses as `[top, right, bottom, left]`.
    pub fn widths(&self) -> [f64; 4] {
        [self.top_inset, self.right_inset, self.bottom_inset, self.left_inset]
            .map(|w| if w.is_finite() { w.max(0.0) } else { 0.0 })
    }
}

impl Border {
    pub fn opacity(&self) -> f64 {
        self.context_settings.as_ref().and_then(|c| c.opacity).unwrap_or(1.0)
    }

    pub fn thickness(&self) -> f64 {
        self.thickness.unwrap_or(1.0)
    }

    pub fn position_name(&self) -> &'static str {
        match self.position {
            1 => "inside",
            2 => "outside",
            _ => "center",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Shadow {
    #[serde(default = "yes")]
    pub is_enabled: bool,
    #[serde(default)]
    pub color: Option<Color>,
    #[serde(default)]
    pub offset_x: f64,
    #[serde(default)]
    pub offset_y: f64,
    #[serde(default)]
    pub blur_radius: f64,
    #[serde(default)]
    pub spread: f64,
}

impl Shadow {
    fn to_json(&self) -> Value {
        json!({
            "color": color_json(self.color.as_ref()),
            "offsetX": self.offset_x,
            "offsetY": self.offset_y,
            "blurRadius": self.blur_radius,
            "spread": self.spread,
        })
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Blur {
    pub is_enabled: bool,
    #[serde(rename = "type")]
    pub blur_type: i64,
    pub radius: Option<f64>,
    /// For motion blur, the angle in degrees (0 is horizontal).
    pub motion_angle: Option<f64>,
    /// For zoom blur, the centre it radiates from.
    pub center: Option<String>,
    /// For background blur, how much to saturate the blurred backdrop.
    pub saturation: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ColorControls {
    pub is_enabled: bool,
    /// Added to each channel (-1..1; 0 leaves the image unchanged).
    pub brightness: f64,
    /// Multiplier around mid-grey (1 leaves the image unchanged).
    pub contrast: f64,
    /// Hue rotation in degrees (0 leaves the image unchanged).
    pub hue: f64,
    /// Multiplier (1 leaves the image unchanged, 0 is greyscale).
    pub saturation: f64,
}

impl Default for ColorControls {
    fn default() -> Self {
        Self {
            is_enabled: false,
            brightness: 0.0,
            contrast: 1.0,
            hue: 0.0,
            saturation: 1.0,
        }
    }
}

impl ColorControls {
    /// Whether the controls are on and change the image.
    pub fn is_active(&self) -> bool {
        self.is_enabled
            && ((self.brightness - 0.0).abs() > 1e-9
                || (self.contrast - 1.0).abs() > 1e-9
                || (self.saturation - 1.0).abs() > 1e-9
                || self.hue.abs() > 1e-9)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BorderOptions {
    pub dash_pattern: Vec<f64>,
    pub line_cap_style: i64,
    pub line_join_style: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TextStyle {
    pub encoded_attributes: Option<TextAttributes>,
    /// 0 top, 1 middle, 2 bottom.
    pub vertical_alignment: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Style {
    pub fills: Vec<Fill>,
    pub borders: Vec<Border>,
    pub shadows: Vec<Shadow>,
    pub inner_shadows: Vec<Shadow>,
    pub blur: Option<Blur>,
    /// Sketch 2025+ keeps blurs in a list; older files use `blur`.
    pub blurs: Vec<Blur>,
    pub context_settings: Option<ContextSettings>,
    pub border_options: Option<BorderOptions>,
    pub color_controls: Option<ColorControls>,
    pub start_marker_type: i64,
    pub end_marker_type: i64,
    pub miter_limit: Option<f64>,
    pub text_style: Option<TextStyle>,
    pub winding_rule: i64,
    /// Corner radii of a frame or symbol master (Sketch 2025+): `{"radii": [tl, tr, br, bl]}`.
    /// Kept as JSON so an unexpected shape cannot discard the rest of the style.
    pub corners: Option<Value>,
}

impl Style {
    /// `style.corners` radii as four corners; `None` when absent, malformed or all zero.
    pub fn corner_radii(&self) -> Option<[f64; 4]> {
        let radii: Vec<f64> = self
            .corners
            .as_ref()?
            .get("radii")?
            .as_array()?
            .iter()
            .map(|r| r.as_f64().filter(|r| r.is_finite()).unwrap_or(0.0).max(0.0))
            .collect();
        let radii = match *radii.as_slice() {
            [r] => [r; 4],
            [a, b, c, d] => [a, b, c, d],
            _ => return None,
        };
        radii.iter().any(|r| *r > 0.0).then_some(radii)
    }

    /// Corner smoothing (0..1) when `style.corners` asks for smooth corners (`style: 1`).
    pub fn corner_smoothing(&self) -> Option<f64> {
        let corners = self.corners.as_ref()?;
        if corners.get("style")?.as_i64()? != 1 {
            return None;
        }
        let s = corners.get("smoothing").and_then(Value::as_f64).unwrap_or(0.6);
        (s.is_finite() && s > 0.0).then_some(s.min(1.0))
    }

    /// The layer's blur: the first enabled entry of `blurs`, else the legacy `blur`.
    pub fn layer_blur(&self) -> Option<&Blur> {
        self.blurs
            .iter()
            .find(|b| b.is_enabled)
            .or(self.blur.as_ref().filter(|b| b.is_enabled))
    }

    pub fn opacity(&self) -> f64 {
        self.context_settings.as_ref().and_then(|c| c.opacity).unwrap_or(1.0)
    }

    pub fn blend_mode(&self) -> i64 {
        self.context_settings.as_ref().map_or(0, |c| c.blend_mode)
    }

    pub fn enabled_fills(&self) -> impl Iterator<Item = &Fill> {
        self.fills.iter().filter(|f| f.is_enabled)
    }

    pub fn enabled_borders(&self) -> impl Iterator<Item = &Border> {
        self.borders.iter().filter(|b| b.is_enabled)
    }

    pub fn to_json(&self) -> Value {
        let blur = self
            .layer_blur()
            .or(self.blurs.first())
            .or(self.blur.as_ref())
            .cloned()
            .unwrap_or_default();
        let mut out = json!({
            "fills": self.enabled_fills().map(|f| {
                let mut v = json!({
                    "type": fill_type_name(f.fill_type),
                    "color": color_json(f.color.as_ref()),
                    "opacity": f.opacity(),
                });
                if f.fill_type == 1 && let Some(g) = &f.gradient {
                    v["gradient"] = g.to_json();
                }
                if f.is_tint() {
                    v["tint"] = json!(true);
                }
                v
            }).collect::<Vec<_>>(),
            "borders": self.enabled_borders().map(|b| {
                let mut v = json!({
                    "color": color_json(b.color.as_ref()),
                    "thickness": b.thickness(),
                    "position": b.position_name(),
                    "opacity": b.opacity(),
                });
                if b.fill_type == 1 && let Some(g) = &b.gradient {
                    v["gradient"] = g.to_json();
                }
                if let Some(sides) = &b.sides {
                    let [top, right, bottom, left] = sides.widths();
                    v["sides"] = json!({"top": top, "right": right, "bottom": bottom, "left": left});
                }
                v
            }).collect::<Vec<_>>(),
            "shadows": self.shadows.iter().filter(|s| s.is_enabled).map(Shadow::to_json).collect::<Vec<_>>(),
            "innerShadows": self.inner_shadows.iter().filter(|s| s.is_enabled).map(Shadow::to_json).collect::<Vec<_>>(),
            "blur": {
                "type": blur.blur_type,
                "radius": blur.radius.unwrap_or(10.0),
                "isEnabled": blur.is_enabled,
            },
        });
        if let Some(angle) = blur.motion_angle {
            out["blur"]["motionAngle"] = json!(angle);
        }
        if let Some(center) = blur.center.as_deref() {
            out["blur"]["center"] = json!(center);
        }
        if let Some(saturation) = blur.saturation {
            out["blur"]["saturation"] = json!(saturation);
        }
        if let Some(dash) = self
            .border_options
            .as_ref()
            .map(|o| &o.dash_pattern)
            .filter(|d| !d.is_empty())
        {
            out["dashPattern"] = json!(dash);
        }
        if let Some(radii) = self.corner_radii() {
            out["cornerRadii"] = json!(radii);
        }
        if self.start_marker_type != 0 {
            out["startMarker"] = json!(marker_name(self.start_marker_type));
        }
        if self.end_marker_type != 0 {
            out["endMarker"] = json!(marker_name(self.end_marker_type));
        }
        if let Some(limit) = self.miter_limit.filter(|v| v.is_finite() && *v > 0.0) {
            out["miterLimit"] = json!(limit);
        }
        if let Some(cc) = self.color_controls.as_ref().filter(|c| c.is_enabled) {
            out["colorControls"] = json!({
                "hue": cc.hue,
                "saturation": cc.saturation,
                "brightness": cc.brightness,
                "contrast": cc.contrast,
            });
        }
        out["blendMode"] = json!(blend_mode_name(self.blend_mode()));
        out
    }
}

// ---------------------------------------------------------------------------------------
// Text

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct FontAttributes {
    pub name: Option<String>,
    pub size: Option<f64>,
    /// Variable font axis values, keyed by the axis tag's four bytes read as a big-endian
    /// integer in decimal (`wght` is `2003265652`). Values are kept raw so one malformed
    /// entry cannot drop the whole font.
    pub variation: std::collections::HashMap<String, Value>,
}

/// The `wght` axis tag as Sketch keys it in [`FontAttributes::variation`].
const WGHT_AXIS: &str = "2003265652";

impl FontAttributes {
    /// The weight set on the variable font's `wght` axis, if any.
    pub fn variation_weight(&self) -> Option<u16> {
        let w = self.variation.get(WGHT_AXIS)?.as_f64()?;
        (w.is_finite() && w > 0.0).then(|| w.round().min(1000.0) as u16)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct FontDescriptor {
    pub attributes: FontAttributes,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ParagraphStyle {
    pub alignment: Option<i64>,
    pub maximum_line_height: Option<f64>,
    pub minimum_line_height: Option<f64>,
    pub paragraph_spacing: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TextAttributes {
    #[serde(rename = "MSAttributedStringFontAttribute")]
    pub font: Option<FontDescriptor>,
    #[serde(rename = "MSAttributedStringColorAttribute")]
    pub color: Option<Color>,
    pub paragraph_style: Option<ParagraphStyle>,
    pub kerning: Option<f64>,
    #[serde(rename = "MSAttributedStringTextTransformAttribute")]
    pub text_transform: Option<i64>,
    pub underline_style: Option<i64>,
    pub strikethrough_style: Option<i64>,
    /// 0 top, 1 middle, 2 bottom.
    pub text_style_vertical_alignment_key: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct StringAttribute {
    pub location: usize,
    pub length: usize,
    pub attributes: TextAttributes,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AttributedString {
    pub string: String,
    pub attributes: Vec<StringAttribute>,
}

/// A styled span of text with its byte range resolved from Sketch's UTF-16 offsets.
#[derive(Debug, Clone)]
pub struct TextRun {
    pub start: usize,
    pub end: usize,
    pub font_name: String,
    pub font_size: f64,
    /// Weight set on a variable font's `wght` axis. It wins over the weight the font name
    /// implies: Sketch stores Medium in a variable font as the family name plus this axis.
    pub weight: Option<u16>,
    pub color: Color,
    pub kerning: Option<f64>,
}

impl TextRun {
    /// The run's weight: the variable font axis value, else the one its name implies.
    pub fn font_weight(&self) -> u16 {
        self.weight
            .unwrap_or_else(|| crate::render::fonts::weight_from_name(&self.font_name))
    }
}

#[derive(Debug, Clone)]
pub struct TextInfo {
    pub content: String,
    pub runs: Vec<TextRun>,
    pub alignment: i64,
    /// 0 top, 1 middle, 2 bottom.
    pub vertical_alignment: i64,
    pub line_height: Option<f64>,
    pub text_transform: i64,
    pub underline: bool,
    pub strikethrough: bool,
}

pub const DEFAULT_FONT: &str = "Arial";
pub const DEFAULT_FONT_SIZE: f64 = 12.0;

/// Byte offset of the `units`-th UTF-16 code unit of `s` (clamped to the string end).
fn utf16_to_byte(s: &str, units: usize) -> usize {
    let mut seen = 0;
    for (byte, ch) in s.char_indices() {
        if seen >= units {
            return byte;
        }
        seen += ch.len_utf16();
    }
    s.len()
}

impl TextInfo {
    pub fn parse(attributed: &Raw, style: &Style) -> Self {
        let attributed: AttributedString = parse_raw(attributed);
        let fallback = style
            .text_style
            .as_ref()
            .and_then(|t| t.encoded_attributes.clone())
            .unwrap_or_default();
        let content = attributed.string;
        let mut runs = Vec::new();
        let mut alignment = None;
        let mut vertical_alignment = None;
        let mut line_height = None;
        let mut transform = None;
        let mut underline = false;
        let mut strike = false;
        let mut sources: Vec<(usize, usize, &TextAttributes)> = attributed
            .attributes
            .iter()
            .map(|a| (a.location, a.length, &a.attributes))
            .collect();
        if sources.is_empty() {
            sources.push((0, content.encode_utf16().count(), &fallback));
        }
        for (location, length, attrs) in sources {
            let font = attrs.font.as_ref().or(fallback.font.as_ref());
            let start = utf16_to_byte(&content, location);
            let end = utf16_to_byte(&content, location + length).max(start);
            runs.push(TextRun {
                start,
                end,
                font_name: font
                    .and_then(|f| f.attributes.name.clone())
                    .unwrap_or_else(|| DEFAULT_FONT.into()),
                font_size: font.and_then(|f| f.attributes.size).unwrap_or(DEFAULT_FONT_SIZE),
                weight: font.and_then(|f| f.attributes.variation_weight()),
                color: attrs.color.or(fallback.color).unwrap_or_default(),
                kerning: attrs.kerning.or(fallback.kerning).filter(|k| *k != 0.0),
            });
            let para = attrs.paragraph_style.as_ref().or(fallback.paragraph_style.as_ref());
            alignment = alignment.or(para.and_then(|p| p.alignment));
            vertical_alignment = vertical_alignment.or(attrs
                .text_style_vertical_alignment_key
                .or(fallback.text_style_vertical_alignment_key));
            line_height = line_height.or(para.and_then(|p| p.maximum_line_height.or(p.minimum_line_height)));
            transform = transform.or(attrs.text_transform.or(fallback.text_transform));
            underline |= attrs.underline_style.or(fallback.underline_style).unwrap_or(0) != 0;
            strike |= attrs.strikethrough_style.or(fallback.strikethrough_style).unwrap_or(0) != 0;
        }
        Self {
            content,
            runs,
            alignment: alignment.unwrap_or(0),
            vertical_alignment: vertical_alignment
                .or_else(|| style.text_style.as_ref().and_then(|t| t.vertical_alignment))
                .unwrap_or(0),
            line_height: line_height.filter(|h| *h > 0.0),
            text_transform: transform.unwrap_or(0),
            underline,
            strikethrough: strike,
        }
    }

    /// The run covering the most text; its font is reported as the text's font.
    pub fn primary(&self) -> Option<&TextRun> {
        self.runs.iter().max_by_key(|r| r.end - r.start)
    }

    pub fn alignment_name(&self) -> &'static str {
        match self.alignment {
            1 => "right",
            2 => "center",
            3 => "justified",
            _ => "left",
        }
    }

    pub fn vertical_alignment_name(&self) -> &'static str {
        match self.vertical_alignment {
            1 => "center",
            2 => "bottom",
            _ => "top",
        }
    }

    pub fn to_json(&self) -> Value {
        let primary = self.primary();
        let mut out = json!({
            "content": self.content,
            "fontSize": primary.map_or(DEFAULT_FONT_SIZE, |r| r.font_size),
            "fontFamily": primary.map_or(DEFAULT_FONT, |r| r.font_name.as_str()),
            "fontWeight": primary.map_or(400, TextRun::font_weight),
            "color": primary.map_or_else(|| "#000000".to_string(), |r| r.color.hex()),
            "alignment": self.alignment_name(),
            "verticalAlignment": self.vertical_alignment_name(),
        });
        if let Some(h) = self.line_height {
            out["lineHeight"] = json!(h);
        }
        if let Some(k) = primary.and_then(|r| r.kerning) {
            out["letterSpacing"] = json!(k);
        }
        match self.text_transform {
            1 => out["textTransform"] = json!("uppercase"),
            2 => out["textTransform"] = json!("lowercase"),
            _ => {}
        }
        if self.underline {
            out["underline"] = json!(true);
        }
        if self.strikethrough {
            out["strikethrough"] = json!(true);
        }
        let distinct = self.runs.windows(2).any(|w| {
            w[0].font_name != w[1].font_name
                || w[0].font_size != w[1].font_size
                || w[0].weight != w[1].weight
                || w[0].color.hex() != w[1].color.hex()
        });
        if distinct {
            out["runs"] = self
                .runs
                .iter()
                .map(|r| {
                    json!({
                        "text": &self.content[r.start..r.end],
                        "fontFamily": r.font_name,
                        "fontWeight": r.font_weight(),
                        "fontSize": r.font_size,
                        "color": r.color.hex(),
                    })
                })
                .collect();
        }
        out
    }
}

// ---------------------------------------------------------------------------------------
// Shapes

/// A vertex of a shape path. Coordinates are normalised to the layer's frame (0..1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CurvePoint {
    pub point: (f64, f64),
    pub curve_from: (f64, f64),
    pub curve_to: (f64, f64),
    pub has_curve_from: bool,
    pub has_curve_to: bool,
    pub corner_radius: f64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawCurvePoint {
    point: Option<Value>,
    curve_from: Option<Value>,
    curve_to: Option<Value>,
    has_curve_from: bool,
    has_curve_to: bool,
    corner_radius: f64,
    x: Option<f64>,
    y: Option<f64>,
}

/// Accepts `"{x, y}"` strings (the Sketch format) and `{"x": .., "y": ..}` objects.
fn point_value(v: &Value) -> Option<(f64, f64)> {
    match v {
        Value::String(s) => parse_point(s),
        Value::Object(o) => Some((o.get("x")?.as_f64()?, o.get("y")?.as_f64()?)),
        _ => None,
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LegacyPath {
    pub is_closed: Option<bool>,
    pub point_radius_behaviour: Option<i64>,
    pub path_data: Option<String>,
    points: Vec<RawCurvePoint>,
}

pub fn parse_legacy_path(raw: &Raw) -> LegacyPath {
    parse_raw(raw)
}

/// Shape vertices from `points`, or from the legacy `path.points`.
pub fn parse_points(points: &Raw, legacy_path: &Raw) -> Vec<CurvePoint> {
    let raw: Vec<RawCurvePoint> = if points.is_some() {
        parse_raw(points)
    } else {
        parse_legacy_path(legacy_path).points
    };
    raw.into_iter()
        .filter_map(|p| {
            let point = p.point.as_ref().and_then(point_value).or(match (p.x, p.y) {
                (Some(x), Some(y)) => Some((x, y)),
                _ => None,
            })?;
            Some(CurvePoint {
                point,
                curve_from: p.curve_from.as_ref().and_then(point_value).unwrap_or(point),
                curve_to: p.curve_to.as_ref().and_then(point_value).unwrap_or(point),
                has_curve_from: p.has_curve_from,
                has_curve_to: p.has_curve_to,
                corner_radius: p.corner_radius,
            })
        })
        .collect()
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OverrideValue {
    pub override_name: String,
    pub value: Value,
}

pub fn parse_overrides(raw: &Raw) -> Vec<OverrideValue> {
    parse_raw(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::value::RawValue;

    #[test]
    fn corner_radii_from_style_corners() {
        let radii = |corners: &str| {
            parse_raw::<Style>(&raw(&format!(
                r#"{{"fills": [{{"isEnabled": true}}], "corners": {corners}}}"#
            )))
            .corner_radii()
        };
        assert_eq!(radii(r#"{"radii": [4, 4, 0, 2]}"#), Some([4.0, 4.0, 0.0, 2.0]));
        assert_eq!(radii(r#"{"radii": [6]}"#), Some([6.0; 4]));
        assert_eq!(radii(r#"{"radii": []}"#), None);
        assert_eq!(radii(r#"{"radii": [0, 0, 0, 0]}"#), None);
        assert_eq!(radii("null"), None);
        let malformed = parse_raw::<Style>(&raw(r#"{"fills": [{"isEnabled": true}], "corners": {"radii": "x"}}"#));
        assert_eq!(malformed.corner_radii(), None);
        assert_eq!(
            malformed.fills.len(),
            1,
            "a malformed corners value keeps the rest of the style"
        );
    }

    fn raw(s: &str) -> Raw {
        Some(RawValue::from_string(s.to_string()).unwrap())
    }

    #[test]
    fn hex_includes_alpha_only_when_translucent() {
        let c = Color {
            red: 1.0,
            green: 0.5,
            blue: 0.0,
            ..Color::default()
        };
        assert_eq!(c.hex(), "#ff8000");
        let c = Color { alpha: 0.5, ..c };
        assert_eq!(c.hex(), "#ff800080");
    }

    #[test]
    fn colours_keep_their_swatch_reference() {
        let c: Color = serde_json::from_str(
            r#"{"red": 1, "green": 1, "blue": 1, "alpha": 1, "swatchID": "9a2130e1-239d-413e-960f-587cf6e4cd45"}"#,
        )
        .unwrap();
        assert_eq!(c.to_json()["swatchID"], "9A2130E1-239D-413E-960F-587CF6E4CD45");
        let c: Color = serde_json::from_str(r#"{"red": 1, "swatchID": "not-a-uuid"}"#).unwrap();
        assert!(c.swatch.is_none());
        assert_eq!(parse_uuid("00000000-0000-0000-0000-00000000000A"), Some(10));
    }

    #[test]
    fn style_keeps_explicit_zero_opacity_and_thickness() {
        let style: Style = parse_raw(&raw(
            r#"{"fills":[{"isEnabled":true,"fillType":0,"color":{"red":1},"contextSettings":{"opacity":0}},
                         {"isEnabled":false}],
                "borders":[{"isEnabled":true,"thickness":0,"position":1}]}"#,
        ));
        let v = style.to_json();
        assert_eq!(v["fills"].as_array().unwrap().len(), 1);
        assert_eq!(v["fills"][0]["opacity"], 0.0);
        assert_eq!(v["borders"][0]["thickness"], 0.0);
        assert_eq!(v["borders"][0]["position"], "inside");
    }

    #[test]
    fn malformed_style_falls_back_to_default() {
        let style: Style = parse_raw(&raw(r#"{"fills":"nope"}"#));
        assert!(style.fills.is_empty());
    }

    #[test]
    fn text_runs_use_utf16_offsets() {
        // "é" is one UTF-16 unit, "😀" is two.
        let attributed = raw(r#"{"string":"é😀ab","attributes":[
                {"location":0,"length":3,"attributes":{"MSAttributedStringFontAttribute":{"attributes":{"name":"A","size":10}}}},
                {"location":3,"length":2,"attributes":{"MSAttributedStringFontAttribute":{"attributes":{"name":"B","size":20}},
                    "paragraphStyle":{"alignment":2}}}]}"#);
        let info = TextInfo::parse(&attributed, &Style::default());
        assert_eq!(&info.content[info.runs[0].start..info.runs[0].end], "é😀");
        assert_eq!(&info.content[info.runs[1].start..info.runs[1].end], "ab");
        let v = info.to_json();
        assert_eq!(v["alignment"], "center");
        assert_eq!(v["runs"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn text_falls_back_to_style_text_style() {
        let style: Style = parse_raw(&raw(
            r#"{"textStyle":{"encodedAttributes":{"MSAttributedStringFontAttribute":{"attributes":{"name":"Inter","size":16}}}}}"#,
        ));
        let info = TextInfo::parse(&raw(r#"{"string":"Hi"}"#), &style);
        assert_eq!(info.to_json()["fontFamily"], "Inter");
        assert_eq!(info.to_json()["fontSize"], 16.0);
        assert_eq!(info.to_json()["fontWeight"], 400);
    }

    #[test]
    fn variable_font_weight_comes_from_the_wght_axis() {
        // Sketch 2025 stores Medium in a variable font as the family plus a `wght` value.
        let style: Style = parse_raw(&raw(
            r#"{"textStyle":{"encodedAttributes":{"MSAttributedStringFontAttribute":{"attributes":{"name":"Open Sans","size":14,"variation":{"2003265652":500}}}}}}"#,
        ));
        let info = TextInfo::parse(&None, &style);
        assert_eq!(info.runs[0].weight, Some(500));
        assert_eq!(info.to_json()["fontWeight"], 500);

        // Named weights still come from the PostScript name.
        let style: Style = parse_raw(&raw(
            r#"{"textStyle":{"encodedAttributes":{"MSAttributedStringFontAttribute":{"attributes":{"name":"OpenSansRoman-SemiBold","size":24}}}}}"#,
        ));
        assert_eq!(TextInfo::parse(&None, &style).to_json()["fontWeight"], 600);

        // A malformed axis value is ignored, not fatal.
        let style: Style = parse_raw(&raw(
            r#"{"textStyle":{"encodedAttributes":{"MSAttributedStringFontAttribute":{"attributes":{"name":"Inter","size":14,"variation":{"2003265652":"x"}}}}}}"#,
        ));
        let info = TextInfo::parse(&None, &style);
        assert_eq!(info.runs[0].font_name, "Inter");
        assert_eq!(info.runs[0].weight, None);
    }

    #[test]
    fn points_accept_strings_objects_and_legacy_paths() {
        let pts = parse_points(
            &raw(r#"[{"point":"{0, 0}"},{"point":{"x":1,"y":0}},{"x":1,"y":1}]"#),
            &None,
        );
        assert_eq!(
            pts.iter().map(|p| p.point).collect::<Vec<_>>(),
            vec![(0.0, 0.0), (1.0, 0.0), (1.0, 1.0)]
        );
        let legacy = parse_points(&None, &raw(r#"{"isClosed":true,"points":[{"point":"{0.5, 0.5}"}]}"#));
        assert_eq!(legacy[0].point, (0.5, 0.5));
    }
}
