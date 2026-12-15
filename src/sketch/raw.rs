//! Serde models for the Sketch file format (`document.json`, `meta.json`, `pages/*.json`).
//!
//! Only the fields needed to build the layer tree are decoded eagerly. Bulky, rarely used
//! fields (`style`, `attributedString`, `points`, ...) are kept as raw JSON and parsed on
//! demand, which keeps loading fast and memory low on large documents.

use serde::Deserialize;
use serde_json::value::RawValue;

pub type Raw = Option<Box<RawValue>>;

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

fn yes() -> bool {
    true
}

/// One layer of the tree: a page, artboard, group, shape, text, symbol, ...
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Layer {
    #[serde(rename = "do_objectID", default)]
    pub object_id: Option<String>,
    /// Non-Sketch configs (and the original TypeScript server) use `id`; it wins over `do_objectID`.
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(rename = "_class", default)]
    pub class: Option<String>,
    #[serde(default)]
    pub frame: Option<Frame>,
    #[serde(default)]
    pub rotation: f64,
    #[serde(default = "yes")]
    pub is_visible: bool,
    #[serde(default)]
    pub is_locked: bool,
    #[serde(default)]
    pub is_flipped_horizontal: bool,
    #[serde(default)]
    pub is_flipped_vertical: bool,
    #[serde(default)]
    pub has_clipping_mask: bool,
    #[serde(default)]
    pub should_break_mask_chain: bool,
    #[serde(rename = "symbolID", default)]
    pub symbol_id: Option<String>,
    #[serde(default)]
    pub fixed_radius: Option<f64>,
    #[serde(default)]
    pub is_closed: Option<bool>,
    #[serde(default)]
    pub point_radius_behaviour: Option<i64>,
    #[serde(default)]
    pub boolean_operation: Option<i64>,
    #[serde(default)]
    pub has_background_color: bool,
    #[serde(default)]
    pub include_background_color_in_export: bool,
    #[serde(default)]
    pub include_background_color_in_instance: bool,
    #[serde(default)]
    pub text_behaviour: Option<i64>,
    /// Symbol instance scale factor (Sketch 69+).
    #[serde(default)]
    pub scale: Option<f64>,
    /// Sketch resizing bitmask; a cleared bit pins that edge/dimension. 63 = fully flexible.
    #[serde(default)]
    pub resizing_constraint: Option<i64>,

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

    #[serde(default, deserialize_with = "null_as_empty")]
    pub layers: Vec<Layer>,
}

fn null_as_empty<'de, D, T>(de: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Vec<T>>::deserialize(de)?.unwrap_or_default())
}

/// Reference to another file inside the archive, e.g. `{"_ref": "pages/<uuid>"}`.
#[derive(Debug, Deserialize)]
pub struct FileRef {
    #[serde(rename = "_ref", default)]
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
    #[serde(rename = "do_objectID", default)]
    pub object_id: Option<String>,
    #[serde(default)]
    pub pages: Vec<FileRef>,
    #[serde(default)]
    pub foreign_symbols: Vec<ForeignSymbol>,
    #[serde(default)]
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
    #[serde(default)]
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
