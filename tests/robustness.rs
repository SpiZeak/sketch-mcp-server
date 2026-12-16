//! Malformed documents: the Sketch 2025 fixture with values replaced by nulls, wrong types or
//! extreme numbers, and keys removed. Loading may fail, but nothing may panic, and every tool
//! and both render formats must cope with whatever loads.
//!
//! The mutations come from a fixed seed, so a failure names the case that reproduces it.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use sketch_mcp_server::analysis::{self, DocumentStructureOptions, GroupBy, StructureOptions};
use sketch_mcp_server::render::{self, Format, RenderOptions};
use sketch_mcp_server::sketch::document::Document;
use sketch_mcp_server::sketch::loader;

/// Cases per run; `SKETCH_FUZZ_CASES` raises it for a longer search.
fn cases() -> u64 {
    std::env::var("SKETCH_FUZZ_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(250)
}

/// xorshift64*: small, deterministic and good enough to pick mutations.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// JSON pointers to every value below `v`.
fn pointers(v: &Value, at: String, out: &mut Vec<String>) {
    match v {
        Value::Object(map) => {
            for (k, x) in map {
                let p = format!("{at}/{}", k.replace('~', "~0").replace('/', "~1"));
                out.push(p.clone());
                pointers(x, p, out);
            }
        }
        Value::Array(items) => {
            for (i, x) in items.iter().enumerate() {
                let p = format!("{at}/{i}");
                out.push(p.clone());
                pointers(x, p, out);
            }
        }
        _ => {}
    }
}

fn mutate(doc: &mut Value, rng: &mut Rng) {
    let mut all = Vec::new();
    pointers(doc, String::new(), &mut all);
    let target = all[rng.below(all.len())].clone();
    let replacements = [
        Value::Null,
        json!("x"),
        json!(-1),
        json!(0),
        json!(1e300),
        json!(-1e300),
        json!([]),
        json!({}),
        json!(true),
        json!("{1e300, -1e300}"),
        json!([{"_class": "nonsense"}]),
    ];
    if rng.below(5) == 0 {
        // Remove the member or element instead.
        let (parent, key) = target.rsplit_once('/').expect("pointers start with /");
        match doc.pointer_mut(parent) {
            Some(Value::Object(map)) => {
                map.remove(&key.replace("~1", "/").replace("~0", "~"));
            }
            Some(Value::Array(items)) => {
                if let Ok(i) = key.parse::<usize>()
                    && i < items.len()
                {
                    items.remove(i);
                }
            }
            _ => {}
        }
    } else if let Some(slot) = doc.pointer_mut(&target) {
        *slot = replacements[rng.below(replacements.len())].clone();
    }
}

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/modern")
}

fn read(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

/// Every query and render a client could run.
fn exercise(doc: &Document) {
    let _ = analysis::load_summary(doc);
    let _ = analysis::list_pages(doc);
    let _ = analysis::nodes_summary(doc, None, GroupBy::Type, true, 2);
    let _ = analysis::nodes_summary(doc, None, GroupBy::Style, true, 2);
    let _ = analysis::document_structure(
        doc,
        &DocumentStructureOptions {
            structure: StructureOptions {
                max_nodes: 50,
                max_depth: 4,
                include_text: true,
                expand_instances: true,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let _ = analysis::find_nodes_by_text(doc, "a", None, 10, 0);
    let _ = analysis::list_nodes(doc, Some("frame"), Some("a"), 10, 0);
    let _ = analysis::design_tokens(doc, None, None);
    let _ = analysis::tokens_css(doc, None);
    let _ = analysis::symbol_masters(doc, 50, 0);
    let _ = analysis::symbol_instances(doc, None, 50, 0);
    let ids: Vec<String> = doc
        .nodes
        .iter()
        .filter_map(|n| n.id_str().map(str::to_string))
        .collect();
    let _ = analysis::multiple_node_info(doc, &ids);
    for node in &doc.nodes {
        if let Some(symbol_id) = &node.layer.symbol_id {
            let _ = analysis::symbol_master_by_symbol_id(doc, symbol_id);
            let _ = analysis::component_spec(doc, Some(symbol_id), None, 3);
        }
    }
    let svg = RenderOptions {
        format: Format::Svg,
        scale: 1.0,
        max_size: 256,
    };
    let png = RenderOptions {
        format: Format::Png,
        max_size: 64,
        ..svg
    };
    for &page in &doc.pages {
        let _ = analysis::node_css(doc, page, 3, 100, false);
        let _ = analysis::node_css(doc, page, 3, 100, true);
        let _ = render::render(doc, page, &svg);
        for &child in &doc.node(page).children {
            let _ = analysis::node_position(doc, child);
            let _ = render::render(doc, child, &svg);
            let _ = render::render(doc, child, &png);
            if doc.node(child).class() == "symbolInstance" {
                let _ = analysis::symbol_instance_styles(doc, child);
            }
        }
    }
}

#[test]
fn malformed_documents_never_panic() {
    let source = fixture();
    let document = read(&source.join("document.json"));
    let page_name = "A0000000-0000-4000-8000-000000000001.json";
    let page = read(&source.join("pages").join(page_name));
    let meta = std::fs::read(source.join("meta.json")).unwrap();

    let root = std::env::temp_dir().join(format!("sketch-mcp-robustness-{}", std::process::id()));
    let cases = cases();
    let mut loaded = 0;
    for case in 0..cases {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ (case + 1).wrapping_mul(0x1000_0000_01B3));
        let (mut d, mut p) = (document.clone(), page.clone());
        for _ in 0..=rng.below(3) {
            if rng.below(3) == 0 {
                mutate(&mut d, &mut rng);
            } else {
                mutate(&mut p, &mut rng);
            }
        }
        let dir = root.join(format!("case-{case}"));
        std::fs::create_dir_all(dir.join("pages")).unwrap();
        std::fs::write(dir.join("document.json"), serde_json::to_vec(&d).unwrap()).unwrap();
        std::fs::write(dir.join("pages").join(page_name), serde_json::to_vec(&p).unwrap()).unwrap();
        std::fs::write(dir.join("meta.json"), &meta).unwrap();

        let result = std::panic::catch_unwind(|| {
            if let Ok(doc) = loader::load_path(&dir) {
                exercise(&doc);
                true
            } else {
                false
            }
        });
        match result {
            Ok(true) => loaded += 1,
            Ok(false) => {}
            Err(_) => {
                panic!("case {case} panicked; its files are kept in {}", dir.display());
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
    std::fs::remove_dir_all(&root).ok();
    // Wrong types fall back to defaults and bad entries are dropped, so nearly every mutated
    // document loads; only a broken document.json itself may stop it.
    assert!(
        loaded >= cases * 95 / 100,
        "only {loaded} of {cases} mutated documents loaded"
    );
}
