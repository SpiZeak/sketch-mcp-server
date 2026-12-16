//! Symbol masters, instances and their styles.

use serde_json::{Value, json};

use super::node::{master_ref, node_info, node_style, overrides_json};
use super::tokens::{name_swatches, variant_json};
use super::{QueryResult, id_value};
use crate::sketch::document::{Document, NodeIdx};

pub fn symbol_masters(doc: &Document, limit: usize, offset: usize) -> Value {
    let local = doc.page_nodes().filter(|&i| doc.node(i).class() == "symbolMaster");
    let foreign = doc.foreign_masters.iter().map(|f| f.root);
    let all: Vec<NodeIdx> = local.chain(foreign).collect();
    let masters: Vec<Value> = all
        .iter()
        .skip(offset)
        .take(limit)
        .map(|&i| {
            let node = doc.node(i);
            let mut v = json!({
                "id": id_value(doc, i),
                "name": node.name(),
                "symbolID": node.layer.symbol_id.clone().unwrap_or_default(),
                "layers": node.children.iter().rev().map(|&c| id_value(doc, c)).collect::<Vec<_>>(),
            });
            if let Some(f) = doc.foreign_masters.iter().find(|f| f.root == i) {
                v["library"] = json!(f.library.clone().unwrap_or_else(|| "unknown".into()));
            }
            if let Some(variant) = variant_json(doc, i) {
                v["variant"] = variant;
            }
            v
        })
        .collect();
    json!({"masters": masters, "total": all.len(), "limit": limit, "offset": offset})
}

pub fn symbol_master_by_symbol_id(doc: &Document, symbol_id: &str) -> QueryResult {
    let master = doc
        .master_for_symbol(symbol_id)
        .ok_or_else(|| format!("No symbol master with symbolID {symbol_id}. Use getSymbolMasters to list them."))?;
    let mut v = node_info(doc, master);
    if let Some(f) = doc.foreign_masters.iter().find(|f| f.root == master) {
        v["library"] = json!(f.library.clone().unwrap_or_else(|| "unknown".into()));
    }
    Ok(v)
}

pub fn symbol_instances(doc: &Document, symbol_id: Option<&str>, limit: usize, offset: usize) -> Value {
    let all: Vec<NodeIdx> = doc
        .page_nodes()
        .filter(|&i| {
            let n = doc.node(i);
            n.class() == "symbolInstance" && symbol_id.is_none_or(|s| n.layer.symbol_id.as_deref() == Some(s))
        })
        .collect();
    let instances: Vec<Value> = all
        .iter()
        .skip(offset)
        .take(limit)
        .map(|&i| {
            let node = doc.node(i);
            let sid = node.layer.symbol_id.clone().unwrap_or_default();
            let mut v = json!({
                "id": id_value(doc, i),
                "name": node.name(),
                "symbolID": sid,
                "overrides": overrides_json(doc, i),
            });
            if let Some(m) = doc.master_for_symbol(&sid) {
                v["masterName"] = json!(doc.node(m).name());
                if let Some(variant) = variant_json(doc, m) {
                    v["variant"] = variant;
                }
            }
            v
        })
        .collect();
    json!({"instances": instances, "total": all.len(), "limit": limit, "offset": offset})
}

pub fn symbol_instance_styles(doc: &Document, idx: NodeIdx) -> QueryResult {
    let node = doc.node(idx);
    if node.class() != "symbolInstance" {
        return Err(format!(
            "{} is a {}, not a symbolInstance",
            node.id_str().unwrap_or("node"),
            node.class()
        ));
    }
    let sid = node.layer.symbol_id.clone().unwrap_or_default();
    let mut v = json!({
        "instanceId": id_value(doc, idx),
        "symbolID": sid,
        "style": node_style(doc, idx).to_json(),
        "overrides": overrides_json(doc, idx),
    });
    if let Some(m) = doc.master_for_symbol(&sid) {
        let mut master = master_ref(doc, m);
        master["style"] = node_style(doc, m).to_json();
        v["master"] = master;
    } else {
        v["master"] = Value::Null;
    }
    name_swatches(doc, &mut v);
    Ok(v)
}
