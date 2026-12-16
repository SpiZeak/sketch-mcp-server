//! Design tokens in tool results: colour variable names on colours, the shared style a layer
//! uses, variant property values, and the `getDesignTokens` listing.

use std::collections::HashMap;

use serde_json::{Map, Value, json};

use crate::sketch::document::{Document, NodeIdx};
use crate::sketch::style::{self, Style, TextInfo};
use crate::sketch::tokens::{SharedStyle, StyleKind};

/// Replaces every `swatchID` in `v` with `swatch`, the colour variable's name, when the
/// document knows the variable; unknown ids are left as they are.
pub fn name_swatches(doc: &Document, v: &mut Value) {
    match v {
        Value::Object(map) => {
            if let Some(name) = map
                .get("swatchID")
                .and_then(Value::as_str)
                .and_then(|id| doc.tokens.swatch_by_str(id))
                .map(|s| s.name.clone())
            {
                map.remove("swatchID");
                map.insert("swatch".into(), json!(name));
            }
            map.values_mut().for_each(|x| name_swatches(doc, x));
        }
        Value::Array(items) => items.iter_mut().for_each(|x| name_swatches(doc, x)),
        _ => {}
    }
}

fn style_ref(s: &SharedStyle) -> Value {
    let mut v = json!({"id": s.id, "name": s.name, "type": s.kind.name()});
    if let Some(lib) = &s.library {
        v["library"] = json!(lib);
    }
    v
}

/// The shared layer or text style a layer uses, if the document knows it.
pub fn shared_style_json(doc: &Document, idx: NodeIdx) -> Option<Value> {
    let id = doc.node(idx).layer.shared_style_id.as_deref()?;
    doc.tokens.shared_style(id).map(style_ref)
}

/// A symbol master's variant: its set and property values, e.g.
/// `{"set": "Button", "properties": {"Type": "Primary", "Size": "Small"}}`.
pub fn variant_json(doc: &Document, master: NodeIdx) -> Option<Value> {
    let node = doc.node(master);
    let specs: HashMap<String, String> = style::parse_raw(&node.layer.variant_specs);
    if specs.is_empty() {
        return None;
    }
    let set = doc
        .foreign_masters
        .iter()
        .find(|f| f.root == master)
        .and_then(|f| f.variant_set.clone())
        .or_else(|| {
            node.parent
                .filter(|&p| doc.node(p).layer.variant_properties.is_some())
                .map(|p| doc.node(p).name().to_string())
        });
    let properties: Map<String, Value> = doc
        .tokens
        .variant_values(&specs)
        .into_iter()
        .map(|(p, v)| (p.to_string(), json!(v)))
        .collect();
    Some(json!({"set": set, "properties": properties}))
}

/// Which tokens `getDesignTokens` lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TokenKind {
    Swatches,
    TextStyles,
    LayerStyles,
    /// The font families the document's text uses, with their weights.
    Fonts,
}

fn library_field(v: &mut Value, library: Option<&String>) {
    if let Some(lib) = library {
        v["library"] = json!(lib);
    }
}

/// Colour variables and shared text and layer styles, from the document and the libraries it
/// uses, optionally only one kind and only names containing `name_contains`.
pub fn design_tokens(doc: &Document, kind: Option<TokenKind>, name_contains: Option<&str>) -> Value {
    let query = name_contains.map(str::to_lowercase);
    let wanted = |name: &str| query.as_deref().is_none_or(|q| name.to_lowercase().contains(q));
    let mut out = Map::new();
    if kind.is_none_or(|k| k == TokenKind::Swatches) {
        let swatches: Vec<Value> = doc
            .tokens
            .swatches
            .iter()
            .filter(|s| wanted(&s.name))
            .map(|s| {
                let mut color = s.color;
                color.swatch = None;
                let mut v = json!({"id": s.id, "name": s.name, "color": color.to_json()});
                library_field(&mut v, s.library.as_ref());
                v
            })
            .collect();
        out.insert("swatches".into(), Value::Array(swatches));
    }
    for (key, style_kind, token_kind) in [
        ("textStyles", StyleKind::Text, TokenKind::TextStyles),
        ("layerStyles", StyleKind::Layer, TokenKind::LayerStyles),
    ] {
        if kind.is_some_and(|k| k != token_kind) {
            continue;
        }
        let styles: Vec<Value> = doc
            .tokens
            .styles
            .iter()
            .filter(|s| s.kind == style_kind && wanted(&s.name))
            .map(|s| {
                let style: Style = style::parse_raw(&s.style);
                let mut v = json!({"id": s.id, "name": s.name});
                library_field(&mut v, s.library.as_ref());
                if style_kind == StyleKind::Text {
                    let mut text = TextInfo::parse(&None, &style).to_json();
                    super::css::resolve_font_families(doc, &mut text);
                    if let Some(t) = text.as_object_mut() {
                        t.remove("content");
                    }
                    v["text"] = text;
                } else {
                    v["style"] = style.to_json();
                }
                v
            })
            .collect();
        out.insert(key.into(), Value::Array(styles));
    }
    if kind.is_none_or(|k| k == TokenKind::Fonts) {
        let fonts: Vec<Value> = super::css::used_fonts(doc)
            .into_iter()
            .filter(|f| wanted(f["family"].as_str().unwrap_or("")))
            .collect();
        out.insert("fonts".into(), Value::Array(fonts));
    }
    let mut v = Value::Object(out);
    name_swatches(doc, &mut v);
    v
}
