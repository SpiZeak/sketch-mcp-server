//! Writing a document's assets to disk, for building from the design: the original images
//! (bitmap layers, image fills and image overrides) exactly as the document stores them, and
//! layers with Sketch export presets rendered as each preset says.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use base64::Engine;
use serde_json::{Value, json};

use crate::analysis::{self, content};
use crate::render::{self, Format, RenderExtras, RenderOptions};
use crate::sketch::document::{Document, NodeIdx};
use crate::sketch::loader::AssetReader;
use crate::sketch::raw::ImageRef;
use crate::sketch::style::{self, Style};

#[derive(Debug, Clone)]
pub struct ExportOptions {
    pub directory: PathBuf,
    /// Only assets below this node (and inside the instances there); default every page.
    pub root: Option<NodeIdx>,
    pub images: bool,
    pub presets: bool,
    /// Replace files that already exist; otherwise they are skipped.
    pub overwrite: bool,
}

/// One stored image and the layers that show it.
struct Image {
    image: Value,
    users: Vec<NodeIdx>,
    seen: HashSet<NodeIdx>,
}

/// A key that is the same for every use of one stored image.
fn image_key(image: &Value) -> Option<String> {
    let r: ImageRef = serde_json::from_value(image.clone()).unwrap_or_default();
    if let Some(reference) = r.reference {
        return Some(reference);
    }
    r.data
        .and_then(|d| d.data)
        .map(|d| format!("inline:{}", &d[..d.len().min(64)]))
}

fn sniff(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(b"\x89PNG") {
        Some(("png", "png"))
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(("jpeg", "jpg"))
    } else if bytes.starts_with(b"GIF8") {
        Some(("gif", "gif"))
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(("webp", "webp"))
    } else if bytes.starts_with(b"%PDF") {
        Some(("pdf", "pdf"))
    } else if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        Some(("tiff", "tiff"))
    } else {
        None
    }
}

/// A file name stem from a layer name: `Audience Image` → `audience-image`.
fn stem(name: &str) -> String {
    let s = analysis::css_name(name);
    let s: String = s.chars().take(60).collect();
    if s.is_empty() { "asset".into() } else { s }
}

/// Writes `bytes` as `name` in `dir` unless a file is there and `overwrite` is off.
fn write(dir: &Path, name: &str, bytes: &[u8], overwrite: bool) -> Result<bool, String> {
    let path = dir.join(name);
    if path.exists() && !overwrite {
        return Ok(false);
    }
    std::fs::write(&path, bytes).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    Ok(true)
}

/// Gives every file a name not used before in this export: `name.png`, `name-2.png`, ...
fn unique(used: &mut HashSet<String>, stem: &str, ext: &str) -> String {
    let mut name = format!("{stem}.{ext}");
    let mut n = 2;
    while !used.insert(name.clone()) {
        name = format!("{stem}-{n}.{ext}");
        n += 1;
    }
    name
}

fn collect_images(doc: &Document, roots: &[NodeIdx]) -> BTreeMap<String, Image> {
    let mut images: BTreeMap<String, Image> = BTreeMap::new();
    let mut add = |image: Value, user: NodeIdx| {
        let Some(key) = image_key(&image) else { return };
        let entry = images.entry(key).or_insert_with(|| Image {
            image,
            users: Vec::new(),
            seen: HashSet::new(),
        });
        if entry.seen.insert(user) {
            entry.users.push(user);
        }
    };
    for &root in roots {
        let mut visit = |n: &content::ShownNode| {
            let node = doc.node(n.idx);
            let id = node.id_str().unwrap_or("");
            if node.class() == "bitmap" {
                let image = n.ov.get(id, "image").cloned().unwrap_or_else(|| {
                    node.layer
                        .image
                        .as_ref()
                        .and_then(|r| serde_json::from_str(r.get()).ok())
                        .unwrap_or(Value::Null)
                });
                add(image, n.idx);
            }
            let style: Style = style::parse_raw(&node.layer.style);
            for fill in style.enabled_fills().filter(|f| f.fill_type == 4) {
                if let Some(image) = &fill.image {
                    add(image.clone(), n.idx);
                }
            }
        };
        visit(&content::ShownNode::root(root));
        content::walk(doc, root, true, |n, _| visit(n));
    }
    images
}

pub fn export_assets(doc: &Document, opts: &ExportOptions) -> Result<Value, String> {
    std::fs::create_dir_all(&opts.directory).map_err(|e| format!("Cannot create {}: {e}", opts.directory.display()))?;
    let dir = opts.directory.canonicalize().unwrap_or_else(|_| opts.directory.clone());
    let roots: Vec<NodeIdx> = match opts.root {
        Some(r) => vec![r],
        None => doc.pages.clone(),
    };
    let mut used = HashSet::new();
    let mut skipped = Vec::new();

    let mut images_out = Vec::new();
    if opts.images {
        let mut reader =
            AssetReader::open(&doc.source).map_err(|e| format!("Cannot read the document's images: {e:#}"))?;
        for (key, img) in collect_images(doc, &roots) {
            let r: ImageRef = serde_json::from_value(img.image.clone()).unwrap_or_default();
            let bytes = match (r.data.and_then(|d| d.data), &r.reference) {
                (Some(data), _) => base64::engine::general_purpose::STANDARD.decode(data.trim()).ok(),
                (None, Some(reference)) => reader.read(reference).ok().flatten(),
                (None, None) => None,
            };
            let Some(bytes) = bytes else {
                skipped.push(json!({"image": key, "reason": "missing from the document"}));
                continue;
            };
            let (format, ext) = sniff(&bytes).unwrap_or_else(|| {
                let ext = Path::new(&key).extension().and_then(|e| e.to_str()).unwrap_or("bin");
                ("unknown", if ext.len() <= 5 { ext } else { "bin" })
            });
            let first = img.users[0];
            let hash: String = Path::new(&key)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .take(8)
                .collect();
            let stem = if hash.is_empty() {
                stem(doc.node(first).name())
            } else {
                format!("{}-{hash}", stem(doc.node(first).name()))
            };
            let file = unique(&mut used, &stem, ext);
            if !write(&dir, &file, &bytes, opts.overwrite)? {
                skipped.push(json!({"file": file, "reason": "exists (set overwrite to replace it)"}));
                continue;
            }
            let mut v = json!({"file": file, "format": format, "bytes": bytes.len(), "uses": img.users.len()});
            if let Ok(size) = imagesize::blob_size(&bytes) {
                v["width"] = json!(size.width);
                v["height"] = json!(size.height);
            }
            v["usedBy"] = img
                .users
                .iter()
                .take(5)
                .map(|&u| json!({"id": doc.node(u).id_str(), "name": doc.node(u).name()}))
                .collect();
            images_out.push(v);
        }
    }

    let mut exports_out = Vec::new();
    if opts.presets {
        let nodes: Vec<NodeIdx> = roots
            .iter()
            .flat_map(|&r| std::iter::once(r).chain(doc.descendants(r)))
            .collect();
        for idx in nodes {
            let node = doc.node(idx);
            let options: Value = style::parse_raw(&node.layer.export_options);
            let Some(formats) = options["exportFormats"].as_array().filter(|f| !f.is_empty()) else {
                continue;
            };
            let f = node.frame();
            for preset in formats {
                let format = preset["fileFormat"].as_str().unwrap_or("png").to_lowercase();
                let suffix: String = preset["name"]
                    .as_str()
                    .unwrap_or("")
                    .chars()
                    .filter(|c| !matches!(c, '/' | '\\' | ':'))
                    .collect();
                let mut scale = preset["scale"].as_f64().filter(|s| *s > 0.0).unwrap_or(1.0);
                if let Some(size) = preset["absoluteSize"].as_f64().filter(|s| *s > 0.0) {
                    match preset["visibleScaleType"].as_i64() {
                        Some(1) if f.width > 0.0 => scale = size / f.width,
                        Some(2) if f.height > 0.0 => scale = size / f.height,
                        _ => {}
                    }
                }
                let base = format!("{}{suffix}", stem(node.name()));
                let render_opts = RenderOptions {
                    format: if format == "svg" { Format::Svg } else { Format::Png },
                    scale,
                    max_size: 8192,
                };
                if format != "png" && format != "svg" {
                    skipped.push(json!({"nodeId": node.id_str(), "name": node.name(), "format": format, "reason": "only png and svg presets can be rendered"}));
                    continue;
                }
                let rendered = match render::render_with(doc, idx, &render_opts, &RenderExtras::default()) {
                    Ok(r) => r,
                    Err(e) => {
                        skipped
                            .push(json!({"nodeId": node.id_str(), "name": node.name(), "format": format, "reason": e}));
                        continue;
                    }
                };
                let (bytes, width, height) = match &rendered.png {
                    Some(png) => (png.data.clone(), f64::from(png.width), f64::from(png.height)),
                    None => (rendered.svg.clone().into_bytes(), rendered.width, rendered.height),
                };
                let file = unique(&mut used, &base, &format);
                if !write(&dir, &file, &bytes, opts.overwrite)? {
                    skipped.push(json!({"file": file, "reason": "exists (set overwrite to replace it)"}));
                    continue;
                }
                let mut v = json!({
                    "file": file, "nodeId": node.id_str(), "name": node.name(),
                    "format": format, "scale": scale, "width": width, "height": height,
                });
                if !rendered.warnings.is_empty() {
                    v["warnings"] = json!(rendered.warnings);
                }
                exports_out.push(v);
            }
        }
    }

    let mut v = json!({"directory": dir.display().to_string()});
    if opts.images {
        v["images"] = Value::Array(images_out);
    }
    if opts.presets {
        v["exports"] = Value::Array(exports_out);
    }
    if !skipped.is_empty() {
        v["skipped"] = Value::Array(skipped);
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sketch::loader;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sketch-mcp-export-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn writes_stored_images_once_and_keeps_existing_files() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/test.sketch");
        let doc = loader::load_path(&path).unwrap();
        let dir = temp_dir("images");
        let opts = ExportOptions {
            directory: dir.clone(),
            root: None,
            images: true,
            presets: false,
            overwrite: false,
        };
        let v = export_assets(&doc, &opts).unwrap();
        let images = v["images"].as_array().unwrap();
        assert_eq!(images.len(), 1, "{v}");
        assert_eq!(images[0]["format"], "png");
        let written = std::fs::read(dir.join(images[0]["file"].as_str().unwrap())).unwrap();
        let mut reader = AssetReader::open(&doc.source).unwrap();
        let stored = reader
            .read("images/cad6fb64d22198023b327f7a0946b1c3faa71193.png")
            .unwrap()
            .unwrap();
        assert_eq!(written, stored, "byte for byte the stored image");
        let again = export_assets(&doc, &opts).unwrap();
        assert!(
            again["skipped"][0]["reason"].as_str().unwrap().contains("exists"),
            "{again}"
        );
        assert!(
            export_assets(
                &doc,
                &ExportOptions {
                    overwrite: true,
                    ..opts
                }
            )
            .unwrap()
            .get("skipped")
            .is_none()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn presets_render_at_their_scale() {
        let doc = loader::load_config(&json!({"document": {"pages": [{"_class": "page", "do_objectID": "P", "layers": [
            {"_class": "rectangle", "do_objectID": "R", "name": "Logo Mark", "frame": {"x": 0, "y": 0, "width": 20, "height": 10},
             "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": {"red": 1, "alpha": 1}}]},
             "exportOptions": {"exportFormats": [
                {"fileFormat": "png", "scale": 2, "name": "@2x"},
                {"fileFormat": "svg", "scale": 1, "name": ""},
                {"fileFormat": "jpg", "scale": 1, "name": ""}]}}
        ]}]}}))
        .unwrap();
        let dir = temp_dir("presets");
        let v = export_assets(
            &doc,
            &ExportOptions {
                directory: dir.clone(),
                root: None,
                images: false,
                presets: true,
                overwrite: false,
            },
        )
        .unwrap();
        let exports = v["exports"].as_array().unwrap();
        assert_eq!(exports[0]["file"], "logo-mark@2x.png");
        assert_eq!(
            (exports[0]["width"].as_f64(), exports[0]["height"].as_f64()),
            (Some(40.0), Some(20.0))
        );
        assert_eq!(exports[1]["file"], "logo-mark.svg");
        assert!(
            std::fs::read_to_string(dir.join("logo-mark.svg"))
                .unwrap()
                .starts_with("<svg")
        );
        assert!(
            v["skipped"][0]["reason"].as_str().unwrap().contains("png and svg"),
            "{v}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
