//! Serde models for the Sketch file format (`document.json`, `meta.json`, `pages/*.json`).
//!
//! Only the fields needed to build the layer tree are decoded eagerly. Bulky, rarely used
//! fields (`style`, `attributedString`, `points`, ...) are kept as raw JSON and parsed on
//! demand, which keeps loading fast and memory low on large documents.

use serde::Deserialize;
use serde_json::value::RawValue;

use super::lenient;

pub type Raw = Option<Box<RawValue>>;

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Frame {
    #[serde(deserialize_with = "lenient::f64")]
    pub x: f64,
    #[serde(deserialize_with = "lenient::f64")]
    pub y: f64,
    #[serde(deserialize_with = "lenient::f64")]
    pub width: f64,
    #[serde(deserialize_with = "lenient::f64")]
    pub height: f64,
}

fn yes() -> bool {
    true
}

/// One layer of the tree: a page, artboard, group, shape, text, symbol, ...
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Layer {
    #[serde(rename = "do_objectID", default, deserialize_with = "lenient::opt_string")]
    pub object_id: Option<String>,
    /// Non-Sketch configs (and the original TypeScript server) use `id`; it wins over `do_objectID`.
    #[serde(default, deserialize_with = "lenient::opt_string")]
    pub id: Option<String>,
    #[serde(default, deserialize_with = "lenient::opt_string")]
    pub name: Option<String>,
    #[serde(rename = "_class", default, deserialize_with = "lenient::opt_string")]
    pub class: Option<String>,
    #[serde(default, deserialize_with = "lenient::opt_object")]
    pub frame: Option<Frame>,
    #[serde(default, deserialize_with = "lenient::f64")]
    pub rotation: f64,
    #[serde(default = "yes", deserialize_with = "lenient::bool_true")]
    pub is_visible: bool,
    #[serde(default, deserialize_with = "lenient::bool")]
    pub is_locked: bool,
    #[serde(default, deserialize_with = "lenient::bool")]
    pub is_flipped_horizontal: bool,
    #[serde(default, deserialize_with = "lenient::bool")]
    pub is_flipped_vertical: bool,
    #[serde(default, deserialize_with = "lenient::bool")]
    pub has_clipping_mask: bool,
    #[serde(default, deserialize_with = "lenient::bool")]
    pub should_break_mask_chain: bool,
    #[serde(rename = "symbolID", default, deserialize_with = "lenient::opt_string")]
    pub symbol_id: Option<String>,
    #[serde(default, deserialize_with = "lenient::opt_f64")]
    pub fixed_radius: Option<f64>,
    #[serde(default, deserialize_with = "lenient::opt_bool")]
    pub is_closed: Option<bool>,
    #[serde(default, deserialize_with = "lenient::opt_i64")]
    pub point_radius_behaviour: Option<i64>,
    #[serde(default, deserialize_with = "lenient::opt_i64")]
    pub boolean_operation: Option<i64>,
    #[serde(default, deserialize_with = "lenient::bool")]
    pub has_background_color: bool,
    #[serde(default, deserialize_with = "lenient::bool")]
    pub include_background_color_in_export: bool,
    #[serde(default, deserialize_with = "lenient::bool")]
    pub include_background_color_in_instance: bool,
    #[serde(default, deserialize_with = "lenient::opt_i64")]
    pub text_behaviour: Option<i64>,
    /// Text set along the path of the shape below it.
    #[serde(default, deserialize_with = "lenient::bool")]
    pub automatically_draw_on_underlying_path: bool,
    /// Container kind in Sketch 2025+: 0 = group, 1 = frame, 2 = graphic.
    #[serde(default, deserialize_with = "lenient::opt_i64")]
    pub group_behavior: Option<i64>,
    /// Sizing in a stack layout (Sketch 2025+): 0 fixed, 1 fit content, 2 fill, 3 relative.
    #[serde(default, deserialize_with = "lenient::opt_i64")]
    pub horizontal_sizing: Option<i64>,
    #[serde(default, deserialize_with = "lenient::opt_i64")]
    pub vertical_sizing: Option<i64>,
    #[serde(default, deserialize_with = "lenient::f64")]
    pub left_padding: f64,
    #[serde(default, deserialize_with = "lenient::f64")]
    pub right_padding: f64,
    #[serde(default, deserialize_with = "lenient::f64")]
    pub top_padding: f64,
    #[serde(default, deserialize_with = "lenient::f64")]
    pub bottom_padding: f64,
    /// `"{w, h}"`; zero means no minimum.
    #[serde(default, deserialize_with = "lenient::opt_string")]
    pub min_size: Option<String>,
    /// Stack layout of a container (`MSImmutableFlexGroupLayout`, ...), parsed on demand.
    #[serde(default)]
    pub group_layout: Raw,
    /// A child's options within its parent's stack layout, parsed on demand.
    #[serde(default)]
    pub flex_item: Raw,
    #[serde(default, deserialize_with = "lenient::opt_string")]
    pub max_size: Option<String>,
    /// Sketch 2025+: 0 the default for the kind of layer, 1 clips its content, 2 does not.
    #[serde(default, deserialize_with = "lenient::opt_i64")]
    pub clipping_behavior: Option<i64>,
    /// The shared layer or text style the layer uses.
    #[serde(rename = "sharedStyleID", default, deserialize_with = "lenient::opt_string")]
    pub shared_style_id: Option<String>,
    /// On a variant set: its properties and their values (`[VariantProperty]`).
    #[serde(default)]
    pub variant_properties: Raw,
    /// On a variant: property id → value id.
    #[serde(default)]
    pub variant_specs: Raw,
    /// Symbol instance scale factor (Sketch 69+).
    #[serde(default, deserialize_with = "lenient::opt_f64")]
    pub scale: Option<f64>,
    /// Sketch resizing bitmask; a cleared bit pins that edge/dimension. 63 = fully flexible.
    #[serde(default, deserialize_with = "lenient::opt_i64")]
    pub resizing_constraint: Option<i64>,
    /// Sketch 2025+ pinning along each axis: bit 1 = left/top, bit 4 = right/bottom.
    #[serde(default, deserialize_with = "lenient::opt_i64")]
    pub horizontal_pins: Option<i64>,
    #[serde(default, deserialize_with = "lenient::opt_i64")]
    pub vertical_pins: Option<i64>,
    /// Relative size (`"{w, h}"`, fractions of the parent) for a relatively sized layer.
    #[serde(default, deserialize_with = "lenient::opt_string")]
    pub percentage_size: Option<String>,
    #[serde(default, deserialize_with = "lenient::opt_bool")]
    pub has_explicit_constraints: Option<bool>,
    /// On a mask (`hasClippingMask`): 0 masks by the layer's outline, 1 by its alpha.
    #[serde(default, deserialize_with = "lenient::opt_i64")]
    pub clipping_mask_mode: Option<i64>,
    /// An artboard's or frame's layout grid (`layoutGrid`: columns and gutters).
    #[serde(default)]
    pub layout: Raw,
    /// An artboard's or frame's square grid (`simpleGrid`).
    #[serde(default)]
    pub grid: Raw,
    /// A prototype link to another screen (`MSImmutableFlowConnection`).
    #[serde(default)]
    pub flow: Raw,
    /// The screen a prototype starts on.
    #[serde(default, deserialize_with = "lenient::bool")]
    pub is_flow_home: bool,
    /// Stays in place while the prototype scrolls (a sticky header or bar).
    #[serde(default, deserialize_with = "lenient::bool")]
    pub is_fixed_to_viewport: bool,
    /// A screen's prototype scrolling setting, as Sketch stores it.
    #[serde(default, deserialize_with = "lenient::opt_i64")]
    pub prototype_scrolling: Option<i64>,
    /// The scrolling area setting, as Sketch stores it.
    #[serde(default, deserialize_with = "lenient::opt_i64")]
    pub prototype_scrolling_area: Option<i64>,
    /// Prototype overlay presentation, as Sketch stores it (enums are not documented).
    #[serde(default, deserialize_with = "lenient::opt_i64")]
    pub presentation_style: Option<i64>,
    #[serde(default, deserialize_with = "lenient::opt_i64")]
    pub overlay_background_interaction: Option<i64>,
    #[serde(default)]
    pub overlay_settings: Raw,
    /// The device size a screen is previewed at (`MSImmutablePrototypeViewport`).
    #[serde(default)]
    pub prototype_viewport: Raw,
    /// Export presets: `exportFormats` with format, scale and file name suffix.
    #[serde(default)]
    pub export_options: Raw,

    #[serde(default)]
    pub style: Raw,
    #[serde(default)]
    pub attributed_string: Raw,
    #[serde(default)]
    pub points: Raw,
    /// Legacy (pre-v43) shape path object.
    #[serde(default)]
    pub path: Raw,
    #[serde(default)]
    pub override_values: Raw,
    #[serde(default)]
    pub image: Raw,
    #[serde(default)]
    pub background_color: Raw,

    #[serde(default, deserialize_with = "lenient::objects")]
    pub layers: Vec<Layer>,
}

/// A container's stack layout (Sketch 2025+). Enum values were checked against the frames
/// Sketch itself saved: direction 0 is horizontal; justify 0 start, 1 center, 2 end,
/// 3 space between; align 0 start, 1 center, 2 end, 3 stretch.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GroupLayout {
    #[serde(rename = "_class")]
    pub class: String,
    pub flex_direction: i64,
    pub justify_content: i64,
    pub align_items: i64,
    pub all_gutters_gap: f64,
    pub cross_axis_gutter_gap: f64,
    pub wrapping_enabled: bool,
}

impl GroupLayout {
    pub fn is_flex(&self) -> bool {
        self.class == "MSImmutableFlexGroupLayout"
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FlexItem {
    pub ignore_layout: bool,
    pub preserve_space_when_hidden: bool,
}

/// Reference to another file inside the archive, e.g. `{"_ref": "pages/<uuid>"}`.
#[derive(Debug, Deserialize)]
pub struct FileRef {
    #[serde(rename = "_ref", default, deserialize_with = "lenient::string")]
    pub reference: String,
}

/// A layer's `image`: an archive reference (`{"_ref": "images/.."}`) or inline data
/// (`{"data": {"_data": base64}}`).
#[derive(Debug, Deserialize, Default)]
#[serde(default)]
pub struct ImageRef {
    #[serde(rename = "_ref")]
    pub reference: Option<String>,
    pub data: Option<InlineData>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
pub struct InlineData {
    #[serde(rename = "_data")]
    pub data: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForeignSymbol {
    #[serde(default)]
    pub source_library_name: Option<String>,
    pub symbol_master: Layer,
}

/// A library component with variants (Sketch 2025+). `variantSet` is the document's copy:
/// a group whose layers are the variant symbol masters that instances refer to.
/// `originalVariantSet` holds the library's own IDs and is not needed.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForeignVariantSet {
    #[serde(default)]
    pub source_library_name: Option<String>,
    pub variant_set: Layer,
}

/// A colour variable (`swatch`).
#[derive(Debug, Clone, Deserialize)]
pub struct RawSwatch {
    #[serde(rename = "do_objectID", default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub value: Option<crate::sketch::style::Color>,
}

/// A shared layer or text style; `value` is a style object.
#[derive(Debug, Deserialize)]
pub struct RawSharedStyle {
    #[serde(rename = "do_objectID", default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub value: Raw,
}

/// A `swatchContainer` or `sharedStyleContainer`.
#[derive(Debug, Deserialize)]
pub struct Container<T> {
    #[serde(default = "Vec::new")]
    pub objects: Vec<T>,
}

impl<T> Default for Container<T> {
    fn default() -> Self {
        Self { objects: Vec::new() }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForeignSwatch {
    #[serde(default)]
    pub source_library_name: Option<String>,
    #[serde(rename = "remoteSwatchID", default)]
    pub remote_id: Option<String>,
    pub local_swatch: RawSwatch,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForeignStyle {
    #[serde(default)]
    pub source_library_name: Option<String>,
    #[serde(rename = "remoteStyleID", default)]
    pub remote_id: Option<String>,
    pub local_shared_style: RawSharedStyle,
}

/// A property of a variant set (`Size`) and its values (`Small`, `Medium`, ...).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct VariantProperty {
    #[serde(rename = "do_objectID")]
    pub id: String,
    pub name: String,
    pub values: Vec<VariantValue>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct VariantValue {
    #[serde(rename = "do_objectID")]
    pub id: String,
    pub name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FontReference {
    #[serde(default)]
    pub font_data: Option<FileRef>,
}

/// `document.json` inside a `.sketch` archive.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveDocument {
    #[serde(rename = "do_objectID", default, deserialize_with = "lenient::opt_string")]
    pub object_id: Option<String>,
    // Lists are decoded entry by entry: a malformed entry is dropped, not the document.
    #[serde(default, deserialize_with = "lenient::entries")]
    pub pages: Vec<FileRef>,
    #[serde(default, deserialize_with = "lenient::entries")]
    pub foreign_symbols: Vec<ForeignSymbol>,
    #[serde(default, deserialize_with = "lenient::entries")]
    pub foreign_variant_sets: Vec<ForeignVariantSet>,
    // Design tokens, kept raw and parsed leniently so a malformed entry cannot stop the
    // document from loading (see `tokens::Tokens::build`).
    #[serde(default)]
    pub shared_swatches: Raw,
    #[serde(default)]
    pub layer_styles: Raw,
    #[serde(default)]
    pub layer_text_styles: Raw,
    #[serde(default)]
    pub foreign_swatches: Raw,
    #[serde(default)]
    pub foreign_layer_styles: Raw,
    #[serde(default)]
    pub foreign_text_styles: Raw,
    #[serde(default, deserialize_with = "lenient::entries")]
    pub font_references: Vec<FontReference>,
}

/// `meta.json` inside a `.sketch` archive.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Meta {
    #[serde(default)]
    pub version: Option<serde_json::Value>,
    #[serde(default)]
    pub app_version: Option<String>,
    #[serde(default)]
    pub created: Option<serde_json::Value>,
}

/// The in-memory config shape accepted by `loadSketchByConfig` and plain `.json` files:
/// `{"document": {"name": ..., "pages": [<page layer>, ...]}, "meta": {...}}`.
#[derive(Debug, Deserialize)]
pub struct InlineConfig {
    pub document: InlineDocument,
    #[serde(default)]
    pub meta: Option<Meta>,
}

#[derive(Debug, Deserialize)]
pub struct InlineDocument {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(rename = "do_objectID", default)]
    pub object_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "lenient::objects")]
    pub pages: Vec<Layer>,
}

/// Parses a Sketch point string such as `"{0.5, 1}"` or `"{1.2e-05, 0.5}"`.
pub fn parse_point(s: &str) -> Option<(f64, f64)> {
    let inner = s.trim().trim_start_matches('{').trim_end_matches('}');
    let mut parts = inner.split(',');
    let x = parts.next()?.trim().parse().ok()?;
    let y = parts.next()?.trim().parse().ok()?;
    Some((x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_point_strings() {
        assert_eq!(parse_point("{0.5, 1}"), Some((0.5, 1.0)));
        assert_eq!(parse_point("{-0.25,0.75}"), Some((-0.25, 0.75)));
        assert_eq!(parse_point("{1.2e-05, 0.5}"), Some((1.2e-05, 0.5)));
        assert_eq!(parse_point("garbage"), None);
    }

    #[test]
    fn layer_defaults_and_lazy_fields() {
        let json = r#"{"_class":"rectangle","do_objectID":"A","name":"Box",
            "frame":{"x":1,"y":2,"width":3,"height":4},
            "style":{"fills":[{"isEnabled":true}]},"isLocked":true}"#;
        let layer: Layer = serde_json::from_str(json).unwrap();
        assert_eq!(layer.object_id.as_deref(), Some("A"));
        assert!(layer.is_visible);
        assert!(layer.is_locked);
        assert_eq!(layer.frame.unwrap().height, 4.0);
        assert_eq!(layer.style.unwrap().get(), r#"{"fills":[{"isEnabled":true}]}"#);
        assert!(layer.attributed_string.is_none());
    }

    #[test]
    fn null_lazy_fields_are_none() {
        let layer: Layer = serde_json::from_str(r#"{"style":null,"layers":[]}"#).unwrap();
        assert!(layer.style.is_none());
    }
}
