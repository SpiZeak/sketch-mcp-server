//! Node counts and samples grouped by type, style, position or size.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{brief, id_value};
use crate::sketch::document::{Document, NodeIdx};
use crate::sketch::style;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum GroupBy {
    Type,
    Style,
    Position,
    Size,
}

#[derive(Deserialize)]
struct Toggle {
    #[serde(rename = "isEnabled", default = "yes")]
    is_enabled: bool,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct StyleCounts {
    fills: Vec<Toggle>,
    borders: Vec<Toggle>,
    shadows: Vec<Toggle>,
}

fn group_key(doc: &Document, idx: NodeIdx, by: GroupBy) -> String {
    let node = doc.node(idx);
    match by {
        // Frames, graphics, variant sets and sections are counted apart from plain groups;
        // symbol masters stay symbol masters, whatever kind of container they are.
        GroupBy::Type => match node.class() {
            "group" => super::layout::distinct_kind(doc, idx).unwrap_or("group").to_string(),
            class => class.to_string(),
        },
        GroupBy::Style => {
            if node.layer.style.is_none() {
                return "no-style".into();
            }
            let s: StyleCounts = style::parse_raw(&node.layer.style);
            let n = |v: &[Toggle]| v.iter().filter(|t| t.is_enabled).count();
            format!(
                "fills:{}-borders:{}-shadows:{}",
                n(&s.fills),
                n(&s.borders),
                n(&s.shadows)
            )
        }
        GroupBy::Position => match node.layer.frame {
            None => "no-position".into(),
            Some(f) => format!(
                "x:{}-y:{}",
                (f.x / 100.0).floor() * 100.0,
                (f.y / 100.0).floor() * 100.0
            ),
        },
        GroupBy::Size => match node.layer.frame {
            None => "no-size".into(),
            Some(f) if f.width < 50.0 && f.height < 50.0 => "small".into(),
            Some(f) if f.width < 200.0 && f.height < 200.0 => "medium".into(),
            Some(f) if f.width < 500.0 && f.height < 500.0 => "large".into(),
            Some(_) => "xlarge".into(),
        },
    }
}

#[derive(Default)]
struct Group {
    count: usize,
    samples: Vec<NodeIdx>,
    pages: Vec<NodeIdx>,
}

/// Groups in first-seen order, with a key index.
#[derive(Default)]
struct Groups {
    list: Vec<(String, Group)>,
    index: HashMap<String, usize>,
}

fn collect_groups(doc: &Document, root: NodeIdx, by: GroupBy, max_samples: usize, groups: &mut Groups) -> usize {
    let mut total = 0;
    for idx in doc.descendants(root) {
        total += 1;
        let key = group_key(doc, idx, by);
        let pos = if let Some(&p) = groups.index.get(&key) {
            p
        } else {
            groups.index.insert(key.clone(), groups.list.len());
            groups.list.push((key, Group::default()));
            groups.list.len() - 1
        };
        let g = &mut groups.list[pos].1;
        g.count += 1;
        if g.samples.len() < max_samples {
            g.samples.push(idx);
        }
        if g.pages.last() != Some(&root) {
            g.pages.push(root);
        }
    }
    total
}

fn pct(count: usize, total: usize) -> f64 {
    if total == 0 {
        0.0
    } else {
        (count as f64 * 1000.0 / total as f64).round() / 10.0
    }
}

fn statistics(groups: &[(String, Group)], total: usize) -> Value {
    let mut sorted: Vec<&(String, Group)> = groups.iter().collect();
    sorted.sort_by_key(|(_, g)| std::cmp::Reverse(g.count));
    let entry = |(k, g): &&(String, Group)| json!({"key": k, "count": g.count, "percentage": pct(g.count, total)});
    json!({
        "totalGroups": groups.len(),
        "largestGroup": sorted.first().map(entry),
        "distribution": sorted.iter().take(5).map(entry).collect::<Vec<_>>(),
    })
}

fn groups_json(doc: &Document, groups: &[(String, Group)], with_pages: bool) -> Value {
    let mut out = Map::new();
    for (key, g) in groups {
        let mut v = json!({
            "count": g.count,
            "samples": g.samples.iter().map(|&i| brief(doc, i)).collect::<Vec<_>>(),
        });
        if with_pages {
            v["pages"] = Value::Array(g.pages.iter().map(|&p| id_value(doc, p)).collect());
        }
        out.insert(key.clone(), v);
    }
    Value::Object(out)
}

pub fn nodes_summary(
    doc: &Document,
    page: Option<NodeIdx>,
    by: GroupBy,
    include_stats: bool,
    max_samples: usize,
) -> Value {
    if let Some(page) = page {
        let mut groups = Groups::default();
        let total = collect_groups(doc, page, by, max_samples, &mut groups);
        let mut v = json!({
            "pageId": id_value(doc, page),
            "pageName": doc.node(page).name(),
            "totalNodes": total,
            "groups": groups_json(doc, &groups.list, false),
        });
        if include_stats {
            v["statistics"] = statistics(&groups.list, total);
        }
        return v;
    }
    let mut groups = Groups::default();
    let mut total = 0;
    let mut pages = Vec::new();
    for &p in &doc.pages {
        let mut page_groups = Groups::default();
        let count = collect_groups(doc, p, by, max_samples, &mut page_groups);
        total += count;
        let mut sorted: Vec<&(String, Group)> = page_groups.list.iter().collect();
        sorted.sort_by_key(|(_, g)| std::cmp::Reverse(g.count));
        pages.push(json!({
            "pageId": id_value(doc, p),
            "pageName": doc.node(p).name(),
            "nodeCount": count,
            "topGroups": sorted.iter().take(3).map(|(k, g)| json!({"key": k, "count": g.count})).collect::<Vec<_>>(),
        }));
        collect_groups(doc, p, by, max_samples, &mut groups);
    }
    let mut v = json!({
        "totalPages": doc.pages.len(),
        "totalNodes": total,
        "groups": groups_json(doc, &groups.list, true),
        "pages": pages,
    });
    if include_stats {
        v["statistics"] = statistics(&groups.list, total);
    }
    v
}
