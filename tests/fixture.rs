//! Exercises every query and the renderer against the real `tests/fixtures/test.sketch` fixture.

use std::path::PathBuf;

use sketch_mcp_server::analysis::{self, DocumentStructureOptions, GroupBy, StructureOptions};
use sketch_mcp_server::render::{self, Format, RenderOptions};
use sketch_mcp_server::sketch::document::Document;
use sketch_mcp_server::sketch::loader;

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/test.sketch")
}

fn fixture() -> Document {
    loader::load_path(&fixture_path()).expect("fixture loads")
}

#[test]
fn loads_pages_in_document_json_order_with_meta_and_library_symbols() {
    let doc = fixture();
    let ids: Vec<&str> = doc.pages.iter().map(|&p| doc.node(p).id_str().unwrap()).collect();
    assert_eq!(
        ids,
        [
            "80154266-0BD3-43C7-A296-1ED08BB40DF6",
            "B9A30699-91C2-40A9-81BF-A6F17317D2AF"
        ]
    );
    assert_eq!(doc.name, "test");
    assert_eq!(doc.foreign_masters.len(), 2);
    // Two font references, one of which is not embedded.
    assert_eq!(doc.font_refs.len(), 1);
    assert_eq!(doc.meta.as_ref().unwrap().app_version.as_deref(), Some("101.6"));
    assert!(doc.layer_count() > 300);
}

#[test]
fn every_node_produces_info_and_position() {
    let doc = fixture();
    let mut texts = 0;
    for idx in doc.page_nodes() {
        let info = analysis::node_info(&doc, idx);
        assert!(info["type"].is_string());
        if info["type"] == "text" {
            texts += 1;
            assert!(info["text"]["content"].is_string());
        }
        let pos = analysis::node_position(&doc, idx);
        assert!(pos["absoluteX"].as_f64().unwrap().is_finite());
    }
    assert!(texts > 0);
}

#[test]
fn structure_summary_and_symbol_queries() {
    let doc = fixture();
    let opts = DocumentStructureOptions {
        structure: StructureOptions {
            max_nodes: 200,
            max_depth: 3,
            ..Default::default()
        },
        ..Default::default()
    };
    let structure = analysis::document_structure(&doc, &opts);
    assert_eq!(structure["totalPages"], 2);
    assert_eq!(structure["metadata"]["version"], 146);

    let summary = analysis::nodes_summary(&doc, None, GroupBy::Type, true, 3);
    assert_eq!(summary["totalNodes"].as_u64().unwrap() as usize, doc.layer_count());
    let summed: u64 = summary["groups"]
        .as_object()
        .unwrap()
        .values()
        .map(|g| g["count"].as_u64().unwrap())
        .sum();
    assert_eq!(summed as usize, doc.layer_count());

    let masters = analysis::symbol_masters(&doc, 1000, 0);
    let total = masters["total"].as_u64().unwrap();
    assert!(total >= 2, "local masters plus two library masters");
    for m in masters["masters"].as_array().unwrap() {
        let sid = m["symbolID"].as_str().unwrap();
        assert!(analysis::symbol_master_by_symbol_id(&doc, sid).is_ok(), "{sid}");
    }
    let instances = analysis::symbol_instances(&doc, None, 1000, 0);
    for i in instances["instances"].as_array().unwrap() {
        let idx = doc.find(i["id"].as_str().unwrap()).unwrap();
        let styles = analysis::symbol_instance_styles(&doc, idx).unwrap();
        assert!(styles["style"]["fills"].is_array());
    }
}

#[test]
fn list_and_find_are_consistent() {
    let doc = fixture();
    let all = analysis::list_nodes(&doc, None, None, usize::MAX, 0);
    assert_eq!(
        all["total"].as_u64().unwrap() as usize,
        doc.layer_count() + doc.pages.len()
    );
    let texts = analysis::list_nodes(&doc, Some("text"), None, 5, 0);
    for n in texts["nodes"].as_array().unwrap() {
        assert_eq!(n["type"], "text");
        let name = n["name"].as_str().unwrap();
        let found = analysis::find_nodes_by_name(&doc, name, true, 100, 0);
        assert!(found["nodes"].as_array().unwrap().iter().any(|f| f["id"] == n["id"]));
    }
}

fn distinct_colors(png: &[u8]) -> usize {
    let pixmap = resvg::tiny_skia::Pixmap::decode_png(png).unwrap();
    let mut seen = std::collections::HashSet::new();
    for px in pixmap.pixels() {
        seen.insert((px.red(), px.green(), px.blue(), px.alpha()));
        if seen.len() > 8 {
            break;
        }
    }
    seen.len()
}

#[test]
fn renders_every_artboard_and_page_to_png() {
    let doc = fixture();
    let opts = RenderOptions {
        format: Format::Png,
        scale: 1.0,
        max_size: 800,
    };
    let targets: Vec<_> = doc
        .page_nodes()
        .filter(|&i| matches!(doc.node(i).class(), "artboard" | "symbolMaster" | "page"))
        .collect();
    assert!(!targets.is_empty());
    for idx in targets {
        let node = doc.node(idx);
        let rendered = match render::render(&doc, idx, &opts) {
            Ok(r) => r,
            Err(e) if node.class() == "page" && e.contains("no visible layers") => continue,
            Err(e) => panic!("{} ({}) failed: {e}", node.name(), node.class()),
        };
        let png = rendered.png.expect("png");
        assert!(png.width <= 800 && png.height <= 800);
        assert!(
            distinct_colors(&png.data) > 1,
            "{} rendered as a flat image",
            node.name()
        );
    }
}

#[test]
fn svg_render_of_every_node_is_well_formed() {
    let doc = fixture();
    let opts = RenderOptions {
        format: Format::Svg,
        scale: 1.0,
        max_size: 800,
    };
    for idx in doc.page_nodes() {
        let node = doc.node(idx);
        let f = node.frame();
        if node.class() == "page" || f.width <= 0.0 || f.height <= 0.0 {
            continue;
        }
        let svg = render::render(&doc, idx, &opts).unwrap().svg;
        resvg::usvg::roxmltree::Document::parse(&svg).unwrap_or_else(|e| panic!("{}: {e}\n{svg}", node.name()));
    }
}

#[test]
fn loads_unzipped_directory_and_page_json() {
    let dir = std::env::temp_dir().join(format!("sketch-mcp-test-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("pages")).unwrap();
    let page = serde_json::json!({"_class": "page", "do_objectID": "P", "name": "Only", "layers": [
        {"_class": "rectangle", "do_objectID": "R", "name": "Box"}]});
    std::fs::write(dir.join("pages/P.json"), page.to_string()).unwrap();
    std::fs::write(dir.join("document.json"), r#"{"pages": [{"_ref": "pages/P"}]}"#).unwrap();
    let doc = loader::load_path(&dir).unwrap();
    assert_eq!(doc.pages.len(), 1);
    assert!(doc.find("R").is_some());
    let doc = loader::load_path(&dir.join("pages/P.json")).unwrap();
    assert_eq!(doc.node(doc.pages[0]).name(), "Only");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn missing_and_invalid_paths_error_cleanly() {
    let err = loader::load_path(&PathBuf::from("/definitely/not/here.sketch")).unwrap_err();
    assert!(format!("{err:#}").contains("Path not found"));
    let err = loader::load_path(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap_err();
    assert!(format!("{err:#}").contains("Expected a Sketch config"), "{err:#}");
}
