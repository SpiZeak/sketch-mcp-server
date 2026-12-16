//! Writing a document's assets to disk, for building from the design: the original images
//! (bitmap layers, image fills and image overrides) exactly as the document stores them, and
//! layers with Sketch export presets rendered as each preset says.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use base64::Engine;
use resvg::tiny_skia;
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

/// A JSON number or a numeric string.
fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn decode_png(bytes: &[u8]) -> Result<tiny_skia::Pixmap, String> {
    tiny_skia::Pixmap::decode_png(bytes).map_err(|e| format!("Cannot read rendered PNG: {e}"))
}

/// Bounding box of pixels with any opacity, as `(min_x, min_y, width, height)`.
fn content_bounds(pm: &tiny_skia::Pixmap) -> Option<(u32, u32, u32, u32)> {
    let (w, h) = (pm.width(), pm.height());
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (w, h, 0u32, 0u32);
    let mut found = false;
    for y in 0..h {
        for x in 0..w {
            if pm.pixel(x, y).is_some_and(|p| p.alpha() > 0) {
                found = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    found.then(|| (min_x, min_y, max_x - min_x + 1, max_y - min_y + 1))
}

fn crop_pixmap(pm: &tiny_skia::Pixmap, x: u32, y: u32, w: u32, h: u32) -> Result<tiny_skia::Pixmap, String> {
    let mut out = tiny_skia::Pixmap::new(w, h).ok_or("Failed to allocate cropped image")?;
    let src = pm.pixels();
    let dst = out.pixels_mut();
    let pw = pm.width();
    for row in 0..h {
        let from = ((y + row) * pw + x) as usize;
        let to = (row * w) as usize;
        dst[to..to + w as usize].copy_from_slice(&src[from..from + w as usize]);
    }
    Ok(out)
}

fn encode_jpeg(pm: &tiny_skia::Pixmap) -> Result<Vec<u8>, String> {
    let (w, h) = (pm.width(), pm.height());
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for p in pm.pixels() {
        let c = p.demultiply();
        let a = f64::from(c.alpha()) / 255.0;
        // JPEG has no alpha; transparency becomes white.
        for channel in [c.red(), c.green(), c.blue()] {
            rgb.push((f64::from(channel) * a + 255.0 * (1.0 - a)).round() as u8);
        }
    }
    let image = image::RgbImage::from_raw(w, h, rgb).ok_or("Failed to build JPEG image")?;
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90)
        .encode_image(&image)
        .map_err(|e| format!("Failed to encode JPEG: {e}"))?;
    Ok(out)
}

fn encode_webp(pm: &tiny_skia::Pixmap) -> Result<Vec<u8>, String> {
    let (w, h) = (pm.width(), pm.height());
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for p in pm.pixels() {
        let c = p.demultiply();
        rgba.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    let mut out = Vec::new();
    image_webp::WebPEncoder::new(&mut out)
        .encode(&rgba, w, h, image_webp::ColorType::Rgba8)
        .map_err(|e| format!("Failed to encode WebP: {e}"))?;
    Ok(out)
}

/// Replaces the root SVG tag's size and viewBox, cutting the rendered region to a crop rect.
fn trim_svg(svg: &str, x: f64, y: f64, w: f64, h: f64) -> String {
    let n = |v: f64| {
        let s = format!("{v:.3}");
        let s = s.trim_end_matches('0').trim_end_matches('.');
        if s == "-0" { "0".into() } else { s.to_string() }
    };
    let Some(head_end) = svg.find('>') else {
        return svg.to_string();
    };
    let head = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{}" height="{}" viewBox="{} {} {} {}">"#,
        n(w),
        n(h),
        n(x),
        n(y),
        n(w),
        n(h)
    );
    format!("{head}{}", &svg[head_end + 1..])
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
        visit(&content::ShownNode::root_of(doc, root));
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
                if let Some(size) = number(&preset["absoluteSize"]).filter(|s| *s > 0.0) {
                    match number(&preset["visibleScaleType"]) {
                        Some(kind) if (kind - 1.0).abs() < 0.5 && f.width > 0.0 => scale = size / f.width,
                        Some(kind) if (kind - 2.0).abs() < 0.5 && f.height > 0.0 => scale = size / f.height,
                        _ => {}
                    }
                }
                let format = if format == "jpeg" { "jpg".to_string() } else { format };
                let base = format!("{}{suffix}", stem(node.name()));
                if format == "pdf" {
                    skipped.push(json!({"nodeId": node.id_str(), "name": node.name(), "format": format, "reason": "PDF presets are not rendered (no PDF renderer is included)"}));
                    continue;
                }
                if !matches!(format.as_str(), "png" | "svg" | "jpg" | "webp") {
                    skipped.push(json!({"nodeId": node.id_str(), "name": node.name(), "format": format, "reason": "only png, svg, jpg and webp presets can be rendered"}));
                    continue;
                }
                let trim = options["shouldTrim"].as_bool().unwrap_or(false);
                let included: Vec<String> = options["includedLayerIds"]
                    .as_array()
                    .map(|ids| ids.iter().filter_map(Value::as_str).map(str::to_string).collect())
                    .unwrap_or_default();
                let extras = RenderExtras {
                    transparent: trim,
                    only_layers: (!included.is_empty()).then_some(included),
                    ..Default::default()
                };
                let render_opts = RenderOptions {
                    format: if format == "svg" { Format::Svg } else { Format::Png },
                    scale,
                    max_size: 8192,
                };
                let rendered = match render::render_with(doc, idx, &render_opts, &extras) {
                    Ok(r) => r,
                    Err(e) => {
                        skipped
                            .push(json!({"nodeId": node.id_str(), "name": node.name(), "format": format, "reason": e}));
                        continue;
                    }
                };
                let (bytes, width, height) = if format == "svg" {
                    if trim {
                        let png_opts = RenderOptions {
                            format: Format::Png,
                            ..render_opts
                        };
                        let trimmed = match render::render_with(doc, idx, &png_opts, &extras) {
                            Ok(r) => r,
                            Err(e) => {
                                skipped.push(json!({"nodeId": node.id_str(), "name": node.name(), "format": format, "reason": e}));
                                continue;
                            }
                        };
                        let png = trimmed.png.as_ref().expect("PNG format rendered a raster");
                        let pm = decode_png(&png.data)?;
                        let Some((min_x, min_y, cw, ch)) = content_bounds(&pm) else {
                            skipped.push(json!({"nodeId": node.id_str(), "name": node.name(), "format": format, "reason": "nothing visible to trim"}));
                            continue;
                        };
                        let px_to_view = rendered.width / f64::from(pm.width());
                        let py_to_view = rendered.height / f64::from(pm.height());
                        let x = rendered.x + f64::from(min_x) * px_to_view;
                        let y = rendered.y + f64::from(min_y) * py_to_view;
                        let w = f64::from(cw) * px_to_view;
                        let h = f64::from(ch) * py_to_view;
                        (trim_svg(&rendered.svg, x, y, w, h).into_bytes(), w, h)
                    } else {
                        (rendered.svg.clone().into_bytes(), rendered.width, rendered.height)
                    }
                } else {
                    let png = rendered.png.as_ref().expect("PNG format rendered a raster");
                    let pm = decode_png(&png.data)?;
                    let cropped;
                    let (source, width, height) = if trim {
                        let Some((min_x, min_y, cw, ch)) = content_bounds(&pm) else {
                            skipped.push(json!({"nodeId": node.id_str(), "name": node.name(), "format": format, "reason": "nothing visible to trim"}));
                            continue;
                        };
                        cropped = crop_pixmap(&pm, min_x, min_y, cw, ch)?;
                        (&cropped, png.width, png.height)
                    } else {
                        (&pm, png.width, png.height)
                    };
                    let (bytes, width, height) = if trim {
                        let (cw, ch) = (source.width(), source.height());
                        let data = match format.as_str() {
                            "png" => source.encode_png().map_err(|e| format!("Failed to encode PNG: {e}"))?,
                            "jpg" => encode_jpeg(source)?,
                            _ => encode_webp(source)?,
                        };
                        (data, f64::from(cw), f64::from(ch))
                    } else {
                        let data = match format.as_str() {
                            "png" => png.data.clone(),
                            "jpg" => encode_jpeg(source)?,
                            _ => encode_webp(source)?,
                        };
                        (data, f64::from(width), f64::from(height))
                    };
                    (bytes, width, height)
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
    use resvg::tiny_skia;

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
                {"fileFormat": "tiff", "scale": 1, "name": ""}]}}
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
            v["skipped"][0]["reason"]
                .as_str()
                .unwrap()
                .contains("png, svg, jpg and webp"),
            "{v}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn jpg_webp_trim_and_included_layers_are_honoured() {
        let doc = loader::load_config(
            &json!({"document": {"pages": [{"_class": "page", "do_objectID": "P", "layers": [
                {"_class": "artboard", "do_objectID": "A", "name": "Sheet",
                 "frame": {"x": 0, "y": 0, "width": 100, "height": 100},
                 "exportOptions": {"shouldTrim": true, "exportFormats": [
                    {"fileFormat": "png", "scale": 1, "name": "-trim"},
                    {"fileFormat": "pdf", "scale": 1, "name": ""},
                    {"fileFormat": "webp", "scale": 1, "name": "-web"}]},
                 "layers": [
                    {"_class": "rectangle", "do_objectID": "R1", "name": "One",
                     "frame": {"x": 10, "y": 20, "width": 30, "height": 15},
                     "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": {"red": 1, "alpha": 1}}]}},
                    {"_class": "rectangle", "do_objectID": "R2", "name": "Two",
                     "frame": {"x": 60, "y": 60, "width": 20, "height": 20},
                     "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": {"blue": 1, "alpha": 1}}]}}
                 ]},
                {"_class": "artboard", "do_objectID": "B", "name": "Only One",
                 "frame": {"x": 200, "y": 0, "width": 100, "height": 100},
                 "exportOptions": {"shouldTrim": true, "includedLayerIds": ["B1"], "exportFormats": [
                    {"fileFormat": "jpg", "scale": 1, "name": ""}]},
                 "layers": [
                    {"_class": "rectangle", "do_objectID": "B1", "name": "One",
                     "frame": {"x": 10, "y": 20, "width": 30, "height": 15},
                     "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": {"red": 1, "alpha": 1}}]}},
                    {"_class": "rectangle", "do_objectID": "B2", "name": "Two",
                     "frame": {"x": 60, "y": 60, "width": 20, "height": 20},
                     "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": {"blue": 1, "alpha": 1}}]}}
                 ]}
            ]}]}}),
        )
        .unwrap();
        let dir = temp_dir("formats");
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
        let sheet: Vec<_> = exports.iter().filter(|e| e["nodeId"] == "A").collect();
        assert_eq!(sheet.len(), 2, "{v}");
        let png_entry = sheet.iter().find(|e| e["format"] == "png").unwrap();
        assert_eq!(png_entry["file"], "sheet-trim.png");
        assert_eq!(
            (png_entry["width"].as_f64(), png_entry["height"].as_f64()),
            (Some(70.0), Some(60.0))
        );
        let png = std::fs::read(dir.join("sheet-trim.png")).unwrap();
        let image = tiny_skia::Pixmap::decode_png(&png).unwrap();
        assert!(image.pixel(0, 0).unwrap().red() > 200, "content starts at the crop");
        assert_eq!(image.pixel(40, 30).unwrap().alpha(), 0, "gap stays transparent");
        let webp = std::fs::read(dir.join("sheet-web.webp")).unwrap();
        assert!(
            webp.starts_with(b"RIFF") && &webp[8..12] == b"WEBP",
            "webp: {:?}",
            &webp[..12]
        );
        let jpg_entry = exports.iter().find(|e| e["nodeId"] == "B").unwrap();
        assert_eq!(
            (jpg_entry["width"].as_f64(), jpg_entry["height"].as_f64()),
            (Some(30.0), Some(15.0)),
            "included layers and trim: {v}"
        );
        let jpg = std::fs::read(dir.join("only-one.jpg")).unwrap();
        assert!(jpg.starts_with(&[0xff, 0xd8, 0xff]), "jpeg magic: {:?}", &jpg[..3]);
        assert!(
            v["skipped"].as_array().unwrap().iter().any(|s| s["format"] == "pdf"),
            "{v}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn slices_render_their_parent_under_the_slice_frame() {
        let doc = loader::load_config(
            &json!({"document": {"pages": [{"_class": "page", "do_objectID": "P", "layers": [
                {"_class": "artboard", "do_objectID": "A", "name": "Screen",
                 "frame": {"x": 0, "y": 0, "width": 200, "height": 100}, "layers": [
                    {"_class": "rectangle", "do_objectID": "R", "name": "Card",
                     "frame": {"x": 10, "y": 20, "width": 50, "height": 30},
                     "style": {"fills": [{"isEnabled": true, "fillType": 0, "color": {"red": 1, "alpha": 1}}]}},
                    {"_class": "slice", "do_objectID": "S", "name": "Card Slice",
                     "hasBackgroundColor": true, "backgroundColor": {"red": 0, "green": 0, "blue": 1, "alpha": 1},
                     "frame": {"x": 10, "y": 20, "width": 50, "height": 30},
                     "exportOptions": {"exportFormats": [{"fileFormat": "png", "scale": 1, "name": ""}]}}
                 ]}
            ]}]}}),
        )
        .unwrap();
        let dir = temp_dir("slice");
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
        assert_eq!(exports.len(), 1, "{v}");
        assert_eq!(
            (exports[0]["width"].as_f64(), exports[0]["height"].as_f64()),
            (Some(50.0), Some(30.0))
        );
        let png = std::fs::read(dir.join("card-slice.png")).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        let image = tiny_skia::Pixmap::decode_png(&png).unwrap();
        // The slice's own background is under the card, which fills the slice.
        let px = image.pixel(25, 15).unwrap();
        assert!(px.red() > 200 && px.blue() < 50, "card pixel: {px:?}");

        let svg_doc = render::render(
            &doc,
            doc.find("S").unwrap(),
            &RenderOptions {
                format: Format::Svg,
                scale: 1.0,
                max_size: 1000,
            },
        )
        .unwrap();
        assert_eq!((svg_doc.width, svg_doc.height), (50.0, 30.0));
        assert!(svg_doc.svg.contains(r#"viewBox="10 20 50 30""#), "{}", svg_doc.svg);
        assert!(
            svg_doc.svg.contains(r##"fill="#0000ff""##),
            "slice background: {}",
            svg_doc.svg
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
