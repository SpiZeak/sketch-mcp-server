//! Design tokens: colour variables (swatches), shared layer and text styles, and the
//! properties of variant sets, from the document itself and the libraries it uses.
//!
//! Layers refer to library tokens by the id of the document's local copy, but copies of
//! library symbols keep the library's own ids, so both are indexed.

use std::collections::HashMap;

use super::raw::{
    ArchiveDocument, Container, ForeignStyle, ForeignSwatch, Raw, RawSharedStyle, RawSwatch, VariantProperty,
};
use super::style::{self, Color, parse_uuid};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleKind {
    Layer,
    Text,
}

impl StyleKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Layer => "layer",
            Self::Text => "text",
        }
    }
}

#[derive(Debug)]
pub struct Swatch {
    pub id: String,
    pub name: String,
    /// The library the swatch comes from; `None` for the document's own.
    pub library: Option<String>,
    pub color: Color,
}

#[derive(Debug)]
pub struct SharedStyle {
    pub id: String,
    pub name: String,
    pub library: Option<String>,
    pub kind: StyleKind,
    /// The style object, parsed on demand with [`style::parse_raw`].
    pub style: Raw,
}

#[derive(Debug, Default)]
pub struct Tokens {
    pub swatches: Vec<Swatch>,
    pub styles: Vec<SharedStyle>,
    swatch_index: HashMap<u128, usize>,
    style_index: HashMap<String, usize>,
    /// Property id → (definition order, property).
    variant_properties: HashMap<String, (usize, VariantProperty)>,
}

impl Tokens {
    /// Tokens defined in or copied into `document.json`.
    pub fn from_document(doc: &ArchiveDocument) -> Self {
        let mut t = Self::default();
        let local: Container<RawSwatch> = style::parse_raw(&doc.shared_swatches);
        for s in local.objects {
            t.add_swatch(s, None, None);
        }
        let foreign: Vec<ForeignSwatch> = style::parse_raw(&doc.foreign_swatches);
        for f in foreign {
            t.add_swatch(f.local_swatch, f.source_library_name, f.remote_id.as_deref());
        }
        for (raw, kind) in [
            (&doc.layer_styles, StyleKind::Layer),
            (&doc.layer_text_styles, StyleKind::Text),
        ] {
            let local: Container<RawSharedStyle> = style::parse_raw(raw);
            for s in local.objects {
                t.add_style(s, kind, None, None);
            }
        }
        for (raw, kind) in [
            (&doc.foreign_layer_styles, StyleKind::Layer),
            (&doc.foreign_text_styles, StyleKind::Text),
        ] {
            let foreign: Vec<ForeignStyle> = style::parse_raw(raw);
            for f in foreign {
                t.add_style(
                    f.local_shared_style,
                    kind,
                    f.source_library_name,
                    f.remote_id.as_deref(),
                );
            }
        }
        t
    }

    fn add_swatch(&mut self, s: RawSwatch, library: Option<String>, remote_id: Option<&str>) {
        let i = self.swatches.len();
        for id in [Some(s.id.as_str()), remote_id].into_iter().flatten() {
            if let Some(key) = parse_uuid(id) {
                self.swatch_index.entry(key).or_insert(i);
            }
        }
        self.swatches.push(Swatch {
            id: s.id,
            name: s.name,
            library,
            color: s.value.unwrap_or_default(),
        });
    }

    fn add_style(&mut self, s: RawSharedStyle, kind: StyleKind, library: Option<String>, remote_id: Option<&str>) {
        let i = self.styles.len();
        for id in [Some(s.id.as_str()), remote_id].into_iter().flatten() {
            if !id.is_empty() {
                self.style_index.entry(id.to_string()).or_insert(i);
            }
        }
        self.styles.push(SharedStyle {
            id: s.id,
            name: s.name,
            library,
            kind,
            style: s.value,
        });
    }

    /// Registers the properties of a variant set (its `variantProperties`).
    pub fn add_variant_properties(&mut self, raw: &Raw) {
        let props: Vec<VariantProperty> = style::parse_raw(raw);
        for p in props {
            let order = self.variant_properties.len();
            self.variant_properties.entry(p.id.clone()).or_insert((order, p));
        }
    }

    pub fn swatch(&self, id: u128) -> Option<&Swatch> {
        self.swatch_index.get(&id).map(|&i| &self.swatches[i])
    }

    pub fn swatch_by_str(&self, id: &str) -> Option<&Swatch> {
        parse_uuid(id).and_then(|k| self.swatch(k))
    }

    pub fn shared_style(&self, id: &str) -> Option<&SharedStyle> {
        self.style_index.get(id).map(|&i| &self.styles[i])
    }

    /// A variant's property values as `(property, value)` names in definition order, from its
    /// `variantSpecs` (property id → value id). Unknown ids are skipped.
    pub fn variant_values(&self, specs: &HashMap<String, String>) -> Vec<(&str, &str)> {
        let mut out: Vec<(usize, &str, &str)> = specs
            .iter()
            .filter_map(|(prop, value)| {
                let (order, p) = self.variant_properties.get(prop)?;
                let v = p.values.iter().find(|v| &v.id == value)?;
                Some((*order, p.name.as_str(), v.name.as_str()))
            })
            .collect();
        out.sort_by_key(|(order, _, _)| *order);
        out.into_iter().map(|(_, p, v)| (p, v)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexes_local_and_library_ids() {
        let doc: ArchiveDocument = serde_json::from_value(serde_json::json!({
            "sharedSwatches": {"objects": [{"do_objectID": "11111111-1111-1111-1111-111111111111", "name": "Brand/Primary",
                                            "value": {"red": 0, "green": 0, "blue": 1, "alpha": 1}}]},
            "foreignSwatches": [{"sourceLibraryName": "DS", "remoteSwatchID": "22222222-2222-2222-2222-222222222222",
                                 "localSwatch": {"do_objectID": "33333333-3333-3333-3333-333333333333", "name": "Surface"}}],
            "layerTextStyles": {"objects": [{"do_objectID": "T1", "name": "Heading/H1", "value": {}}]},
            "foreignLayerStyles": [{"sourceLibraryName": "DS", "remoteStyleID": "R1",
                                    "localSharedStyle": {"do_objectID": "L1", "name": "Card"}}],
            "foreignTextStyles": "not a list"
        }))
        .unwrap();
        let t = Tokens::from_document(&doc);
        assert_eq!(t.swatches.len(), 2);
        assert_eq!(
            t.swatch_by_str("11111111-1111-1111-1111-111111111111").unwrap().name,
            "Brand/Primary"
        );
        let s = t.swatch_by_str("22222222-2222-2222-2222-222222222222").unwrap();
        assert_eq!((s.name.as_str(), s.library.as_deref()), ("Surface", Some("DS")));
        assert_eq!(
            t.swatch_by_str("33333333-3333-3333-3333-333333333333").unwrap().name,
            "Surface"
        );
        assert_eq!(t.shared_style("T1").unwrap().kind, StyleKind::Text);
        assert_eq!(t.shared_style("R1").unwrap().name, "Card");
        assert_eq!(t.shared_style("L1").unwrap().library.as_deref(), Some("DS"));
    }

    #[test]
    fn variant_values_follow_definition_order() {
        let mut t = Tokens::default();
        let raw = serde_json::value::RawValue::from_string(
            r#"[{"do_objectID": "P1", "name": "Type", "values": [{"do_objectID": "V1", "name": "Primary"}]},
                {"do_objectID": "P2", "name": "Size", "values": [{"do_objectID": "V2", "name": "Small"}]}]"#
                .into(),
        )
        .unwrap();
        t.add_variant_properties(&Some(raw));
        let specs = HashMap::from([
            ("P2".to_string(), "V2".to_string()),
            ("P1".to_string(), "V1".to_string()),
            ("P9".to_string(), "V9".to_string()),
        ]);
        assert_eq!(t.variant_values(&specs), vec![("Type", "Primary"), ("Size", "Small")]);
    }
}
