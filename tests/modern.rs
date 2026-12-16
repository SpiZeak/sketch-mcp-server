//! Sketch 2025+ documents: frames and graphics, stack layout, colour variables, shared
//! styles, variants and per-side borders, against the unpacked `tests/fixtures/modern`
//! document (hand-written in the format Sketch 2026.4 saves).

use std::path::PathBuf;

use serde_json::{Value, json};
use sketch_mcp_server::analysis::{self, GroupBy, TokenKind};
use sketch_mcp_server::render::{self, Format, RenderOptions};
use sketch_mcp_server::sketch::document::Document;
use sketch_mcp_server::sketch::loader;

fn doc() -> Document {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/modern");
    loader::load_path(&path).expect("modern fixture loads")
}

fn info(d: &Document, id: &str) -> Value {
    analysis::node_info(d, d.find(id).unwrap_or_else(|| panic!("{id} exists")))
}

#[test]
fn load_summary_counts_design_tokens_and_library_variants() {
    let d = doc();
    let v = analysis::load_summary(&d);
    assert_eq!(v["librarySymbols"], 2, "both variants of the library Button set");
    assert_eq!(
        v["designTokens"],
        json!({"swatches": 2, "textStyles": 1, "layerStyles": 1})
    );
    assert_eq!(d.meta.as_ref().unwrap().app_version.as_deref(), Some("2026.4.2"));
}

#[test]
fn frames_report_kind_stack_layout_and_sizing() {
    let d = doc();
    let screen = info(&d, "F0000000-0000-4000-8000-000000000001");
    assert_eq!(screen["type"], "group");
    assert_eq!(screen["kind"], "frame");
    assert_eq!(
        screen["layout"],
        json!({"type": "stack", "direction": "vertical", "gap": 8.0, "justify": "start", "align": "start",
               "padding": {"top": 16.0, "right": 16.0, "bottom": 16.0, "left": 16.0}})
    );
    assert_eq!(screen["sizing"], json!({"horizontal": "fixed", "vertical": "fit"}));
    assert!(screen.get("minSize").is_none(), "a zero minimum size is left out");
    assert_eq!(screen["sharedStyle"]["name"], "Card/Default");
    assert_eq!(screen["sharedStyle"]["library"], "Fixture DS");
    let border = &screen["style"]["borders"][0];
    assert_eq!(
        border["sides"],
        json!({"top": 0.0, "right": 0.0, "bottom": 1.0, "left": 0.0})
    );

    let icon = info(&d, "G0000000-0000-4000-8000-000000000001");
    assert_eq!(icon["kind"], "graphic");
    assert_eq!(icon["clipsContent"], true);
    assert_eq!(icon["style"]["fills"][0]["tint"], true);

    let badge_set = info(&d, "V0000000-0000-4000-8000-000000000001");
    assert_eq!(badge_set["kind"], "variantSet");
}

#[test]
fn colours_name_their_swatch() {
    let d = doc();
    let screen = info(&d, "F0000000-0000-4000-8000-000000000001");
    // The frame uses the library swatch by its local id.
    assert_eq!(screen["style"]["fills"][0]["color"]["swatch"], "Surface/Default");
    assert!(screen["style"]["fills"][0]["color"].get("swatchID").is_none());
    let master = analysis::symbol_master_by_symbol_id(&d, "B5000000-0000-4000-8000-000000000001").unwrap();
    assert_eq!(master["style"]["fills"][0]["color"]["swatch"], "Brand/Primary");
    assert_eq!(master["style"]["cornerRadii"], json!([4.0, 4.0, 4.0, 4.0]));
    assert_eq!(master["minSize"], json!({"width": 0.0, "height": 40.0}));
}

#[test]
fn text_reports_its_shared_style() {
    let d = doc();
    let title = info(&d, "T0000000-0000-4000-8000-000000000001");
    assert_eq!(
        title["sharedStyle"],
        json!({"id": "57000000-0000-4000-8000-000000000001", "name": "Body/Default", "type": "text"})
    );
    assert_eq!(title["text"]["content"], "Hello");
    // The family, as in CSS, not the PostScript name Sketch stores.
    assert!(
        !title["text"]["fontFamily"].as_str().unwrap().contains('-'),
        "{}",
        title["text"]
    );
}

#[test]
fn design_tokens_list_the_fonts_in_use() {
    let d = doc();
    let v = analysis::design_tokens(&d, Some(TokenKind::Fonts), None);
    let fonts = v["fonts"].as_array().unwrap();
    let open_sans = fonts.iter().find(|f| f["family"] == "Open Sans").unwrap();
    assert!(
        open_sans["weights"].as_array().unwrap().contains(&json!(400)),
        "{open_sans}"
    );
    assert!(
        open_sans["fontNames"]
            .as_array()
            .unwrap()
            .contains(&json!("OpenSans-Regular")),
        "{open_sans}"
    );
    assert!(open_sans["uses"].as_u64().unwrap() >= 1);
    assert!(v.get("swatches").is_none());
    assert!(analysis::tokens_css(&d, None).starts_with("/* Fonts used: "));
}

#[test]
fn variants_on_masters_and_instances() {
    let d = doc();
    let masters = analysis::symbol_masters(&d, 10, 0);
    let by_name = |name: &str| {
        masters["masters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["name"] == name)
            .cloned()
            .unwrap_or_else(|| panic!("{name} listed"))
    };
    assert_eq!(
        by_name("Primary/Medium")["variant"],
        json!({"set": "Button", "properties": {"Type": "Primary", "Size": "Medium"}})
    );
    assert_eq!(
        by_name("Secondary/Medium")["variant"]["properties"]["Type"],
        "Secondary"
    );
    // A variant set drawn on a page: the set is the master's parent.
    assert_eq!(
        by_name("Default")["variant"],
        json!({"set": "Badge", "properties": {"State": "Default"}})
    );

    let instances = analysis::symbol_instances(&d, None, 10, 0);
    assert_eq!(instances["instances"][0]["variant"]["properties"]["Type"], "Primary");
    let instance = info(&d, "I0000000-0000-4000-8000-000000000001");
    assert_eq!(instance["symbol"]["master"]["variant"]["set"], "Button");
}

#[test]
fn list_filters_and_summaries_understand_kinds() {
    let d = doc();
    // The frame, and the symbol master that is a frame.
    let frames = analysis::list_nodes(&d, Some("frame"), None, 10, 0);
    assert_eq!(frames["total"], 2);
    assert_eq!(
        frames["nodes"][0],
        json!({"id": "F0000000-0000-4000-8000-000000000001", "name": "Screen", "type": "group", "kind": "frame"})
    );
    assert_eq!(frames["nodes"][1]["type"], "symbolMaster");
    assert_eq!(frames["nodes"][1]["kind"], "frame");
    assert_eq!(analysis::list_nodes(&d, Some("graphic"), None, 10, 0)["total"], 1);
    assert_eq!(
        analysis::list_nodes(&d, Some("group"), None, 10, 0)["total"],
        3,
        "type still matches the class"
    );
    let summary = analysis::nodes_summary(&d, None, GroupBy::Type, false, 1);
    assert_eq!(summary["groups"]["frame"]["count"], 1);
    assert_eq!(summary["groups"]["graphic"]["count"], 1);
    assert_eq!(summary["groups"]["variantSet"]["count"], 1);
}

#[test]
fn design_tokens_list_swatches_and_styles() {
    let d = doc();
    let all = analysis::design_tokens(&d, None, None);
    assert_eq!(
        all["swatches"],
        json!([
            {"id": "5A000000-0000-4000-8000-000000000001", "name": "Brand/Primary", "color": {"hex": "#002341", "rgba": {"r": 0, "g": 35, "b": 65, "a": 1.0}}},
            {"id": "5A000000-0000-4000-8000-000000000002", "name": "Surface/Default", "color": {"hex": "#ffffff", "rgba": {"r": 255, "g": 255, "b": 255, "a": 1.0}}, "library": "Fixture DS"}
        ])
    );
    let text = &all["textStyles"][0];
    assert_eq!(text["name"], "Body/Default");
    // The family the PostScript name stands for, as CSS uses it; the stored name stays.
    assert_eq!(text["text"]["fontFamily"], "Open Sans");
    assert_eq!(text["text"]["fontName"], "OpenSans-Regular");
    assert_eq!(text["text"]["fontSize"], 14.0);
    assert_eq!(text["text"]["lineHeight"], 20.0);
    assert!(text["text"].get("content").is_none());
    // The library layer style's colour refers to the swatch by its library id.
    assert_eq!(
        all["layerStyles"][0]["style"]["fills"][0]["color"]["swatch"],
        "Surface/Default"
    );

    let only = analysis::design_tokens(&d, Some(TokenKind::Swatches), Some("brand/"));
    assert_eq!(only["swatches"].as_array().unwrap().len(), 1);
    assert!(only.get("textStyles").is_none());
}

#[test]
fn renders_frames_instances_tints_and_side_borders() {
    let d = doc();
    let opts = RenderOptions {
        format: Format::Svg,
        scale: 1.0,
        max_size: 2000,
    };
    let screen = d.find("F0000000-0000-4000-8000-000000000001").unwrap();
    let r = render::render(&d, screen, &opts).unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    assert!(r.svg.contains(">Buy<"), "instance text override");
    assert!(
        r.svg.contains(r##"fill="#002341""##),
        "button fill from the library variant"
    );
    assert!(r.svg.contains(r##"flood-color="#002341""##), "graphic tint");
    // Only the bottom side of the frame's border, inside the frame.
    assert!(
        r.svg.contains(r##"<path d="M0 131H375V132H0Z" fill="#cc3333"/>"##),
        "{}",
        r.svg
    );

    let png = render::render(
        &d,
        screen,
        &RenderOptions {
            format: Format::Png,
            ..opts
        },
    )
    .unwrap();
    assert_eq!(png.png.map(|p| (p.width, p.height)), Some((375, 132)));
}

#[test]
fn node_css_maps_stacks_tokens_and_borders() {
    let d = doc();
    let v = analysis::node_css(
        &d,
        d.find("F0000000-0000-4000-8000-000000000001").unwrap(),
        2,
        50,
        false,
    );
    let css = v["css"].as_str().unwrap();
    assert_eq!(v["rules"], 5, "the frame, its three children and the dot in the icon");
    assert_eq!(v["truncated"], false);
    for expected in [
        ".screen {\n",
        "  display: flex;\n  flex-direction: column;\n  gap: 8px;\n",
        "  padding: 16px 16px 16px 16px;\n",
        "  background-color: var(--surface-default);\n",
        "  border-bottom: 1px solid #cc3333;\n",
        "/* layer style: Card/Default (.style-card-default) */",
        // The title fills the column's width; its colour is a colour variable.
        ".title {\n  align-self: stretch;\n",
        "  color: var(--brand-primary);\n",
        "/* text style: Body/Default (.text-body-default) */",
        "/* instance of Button (Type=Primary, Size=Medium) */",
        "/* tint: colour the content with currentColor */",
    ] {
        assert!(css.contains(expected), "missing {expected:?} in:\n{css}");
    }
    // Only the dot, inside a graphic without a stack, is placed absolutely.
    assert_eq!(css.matches("position: absolute").count(), 1, "{css}");
    assert!(
        css.contains(".dot {\n  position: absolute;\n  left: 0;\n  top: 0;\n"),
        "{css}"
    );
}

#[test]
fn component_spec_separates_shared_and_differing_css() {
    let d = doc();
    let spec = analysis::component_spec(&d, Some("B5000000-0000-4000-8000-000000000002"), None, 3).unwrap();
    assert_eq!(spec["set"], "Button");
    assert_eq!(spec["library"], "Fixture DS");
    assert_eq!(
        spec["properties"],
        json!({"Type": ["Primary", "Secondary"], "Size": ["Medium"]})
    );
    assert_eq!(spec["variants"].as_array().unwrap().len(), 2);
    let primary = &spec["variants"][0];
    assert_eq!(primary["properties"]["Type"], "Primary");
    assert_eq!(
        primary["differences"]["(root)"]["background-color"],
        "var(--brand-primary)"
    );
    assert_eq!(primary["differences"]["Label"]["color"], "#ffffff");
    assert!(
        spec["variants"][1]["differences"].get("Label").is_none(),
        "Secondary has no label"
    );
    assert!(analysis::component_spec(&d, None, Some("Nope"), 3).is_err());
    assert!(analysis::component_spec(&d, None, None, 3).is_err());
}

#[test]
fn design_tokens_as_css() {
    let d = doc();
    let css = analysis::tokens_css(&d, None);
    assert!(
        css.starts_with(
            "/* Fonts used: Open Sans 400 */\n:root {\n  --brand-primary: #002341;\n  --surface-default: #ffffff;\n}\n"
        ),
        "{css}"
    );
    assert!(css.contains(".text-body-default {\n  font-family: \"Open Sans\";\n  font-size: 14px;\n  color: var(--brand-primary);\n  line-height: 20px;\n}"), "{css}");
    assert!(
        css.contains(
            "/* Card/Default from Fixture DS */\n.style-card-default {\n  background: var(--surface-default);\n}"
        ),
        "{css}"
    );
    assert!(!analysis::tokens_css(&d, Some("card")).contains(":root"));
}
