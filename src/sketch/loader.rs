//! Loads Sketch documents from `.sketch` archives, unpacked directories, JSON files, or
//! in-memory config objects. Archives are read in place: only the JSON entries are
//! decompressed, nothing is written to disk.

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use serde::de::DeserializeOwned;

use super::document::{Document, DocumentParts, ForeignInput, Source};
use super::raw::{ArchiveDocument, InlineConfig, Layer, Meta};

/// Largest JSON entry we will decompress (guards against zip bombs).
const MAX_JSON_ENTRY_BYTES: u64 = 1 << 30;
/// Largest image/font asset we will read when rendering.
const MAX_ASSET_BYTES: u64 = 256 << 20;

pub fn load_path(path: &Path) -> Result<Document> {
    let meta = std::fs::metadata(path).with_context(|| format!("Path not found: {}", path.display()))?;
    if meta.is_dir() {
        return load_directory(path);
    }
    // Devices and FIFOs would block or never end; only plain files are loaded.
    if !meta.is_file() {
        bail!("{} is not a regular file or directory", path.display());
    }
    if is_zip(path)? {
        return load_archive(path);
    }
    if meta.len() > MAX_JSON_ENTRY_BYTES {
        bail!("{} is too large ({} bytes)", path.display(), meta.len());
    }
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|f| f.take(MAX_JSON_ENTRY_BYTES + 1).read_to_end(&mut bytes))
        .with_context(|| format!("Failed to read {}", path.display()))?;
    if bytes.len() as u64 > MAX_JSON_ENTRY_BYTES {
        bail!("{} is too large", path.display());
    }
    load_json_bytes(&bytes, file_stem(path))
}

/// Loads the object passed to `loadSketchByConfig`.
pub fn load_config(value: &serde_json::Value) -> Result<Document> {
    // `RawValue` fields can only be filled from serde_json's own text parser, so round-trip.
    let text = serde_json::to_vec(value)?;
    load_json_bytes(&text, None)
}

fn load_json_bytes(bytes: &[u8], fallback_name: Option<String>) -> Result<Document> {
    let config_err = match serde_json::from_slice::<InlineConfig>(bytes) {
        Ok(config) => return Ok(from_inline(config, fallback_name)),
        Err(e) => e,
    };
    // Also accept a bare page (`pages/<uuid>.json`).
    if let Ok(page) = serde_json::from_slice::<Layer>(bytes)
        && page.class.as_deref() == Some("page")
    {
        let name = fallback_name.unwrap_or_else(|| "Sketch".into());
        return Ok(Document::build(DocumentParts {
            id: "doc".into(),
            name,
            pages: vec![page],
            foreign: vec![],
            meta: None,
            source: Source::Inline,
            font_refs: vec![],
        }));
    }
    Err(anyhow!(config_err)
        .context("Expected a Sketch config object {\"document\": {\"pages\": [...]}} or a Sketch page JSON"))
}

fn from_inline(config: InlineConfig, fallback_name: Option<String>) -> Document {
    let doc = config.document;
    Document::build(DocumentParts {
        id: doc.id.or(doc.object_id).unwrap_or_else(|| "doc".into()),
        name: doc.name.or(fallback_name).unwrap_or_else(|| "Sketch".into()),
        pages: doc.pages,
        foreign: vec![],
        meta: config.meta,
        source: Source::Inline,
        font_refs: vec![],
    })
}

fn is_zip(path: &Path) -> Result<bool> {
    let mut magic = [0u8; 4];
    let mut f = File::open(path).with_context(|| format!("Failed to open {}", path.display()))?;
    let n = f.read(&mut magic)?;
    Ok(n == 4 && &magic == b"PK\x03\x04")
}

fn file_stem(path: &Path) -> Option<String> {
    path.file_stem().map(|s| s.to_string_lossy().into_owned())
}

/// Read access to the files of an archive or unpacked directory.
trait Container {
    fn read(&mut self, name: &str, limit: u64) -> Result<Option<Vec<u8>>>;
    fn page_entries(&mut self) -> Result<Vec<String>>;
}

struct ZipContainer(zip::ZipArchive<BufReader<File>>);

impl Container for ZipContainer {
    fn read(&mut self, name: &str, limit: u64) -> Result<Option<Vec<u8>>> {
        let mut entry = match self.0.by_name(name) {
            Ok(e) => e,
            Err(zip::result::ZipError::FileNotFound) => return Ok(None),
            Err(e) => return Err(e).with_context(|| format!("Failed to read {name} from archive")),
        };
        if entry.size() > limit {
            bail!("{name} is too large ({} bytes)", entry.size());
        }
        // The declared size comes from the archive itself, so don't trust it for allocation.
        let mut buf = Vec::with_capacity(entry.size().min(16 << 20) as usize);
        entry.by_ref().take(limit + 1).read_to_end(&mut buf)?;
        if buf.len() as u64 > limit {
            bail!("{name} is too large");
        }
        Ok(Some(buf))
    }

    fn page_entries(&mut self) -> Result<Vec<String>> {
        Ok(self
            .0
            .file_names()
            .filter_map(Result::ok)
            .filter(|n| n.starts_with("pages/") && n.ends_with(".json"))
            .map(std::borrow::Cow::into_owned)
            .collect())
    }
}

struct DirContainer(PathBuf);

impl Container for DirContainer {
    fn read(&mut self, name: &str, limit: u64) -> Result<Option<Vec<u8>>> {
        let path = self.0.join(name);
        match std::fs::metadata(&path) {
            Ok(m) if m.is_file() => {
                if m.len() > limit {
                    bail!("{name} is too large ({} bytes)", m.len());
                }
                Ok(Some(std::fs::read(&path)?))
            }
            Ok(_) => Ok(None),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).with_context(|| format!("Failed to read {}", path.display())),
        }
    }

    fn page_entries(&mut self) -> Result<Vec<String>> {
        let dir = self.0.join("pages");
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return Ok(vec![]);
        };
        let mut out = Vec::new();
        for entry in entries {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if has_json_extension(&name) {
                out.push(format!("pages/{name}"));
            }
        }
        Ok(out)
    }
}

fn load_archive(path: &Path) -> Result<Document> {
    let file = File::open(path).with_context(|| format!("Failed to open {}", path.display()))?;
    let zip = zip::ZipArchive::new(BufReader::new(file))
        .with_context(|| format!("{} is not a valid Sketch archive", path.display()))?;
    load_container(ZipContainer(zip), Source::Archive(path.to_path_buf()), file_stem(path))
}

fn load_directory(path: &Path) -> Result<Document> {
    load_container(
        DirContainer(path.to_path_buf()),
        Source::Directory(path.to_path_buf()),
        file_stem(path),
    )
}

fn parse<T: DeserializeOwned>(bytes: &[u8], name: &str) -> Result<T> {
    serde_json::from_slice(bytes).with_context(|| format!("Failed to parse {name}"))
}

fn load_container(mut c: impl Container, source: Source, name: Option<String>) -> Result<Document> {
    let doc_bytes = c
        .read("document.json", MAX_JSON_ENTRY_BYTES)?
        .ok_or_else(|| anyhow!("document.json not found; is this a Sketch file?"))?;
    let document: ArchiveDocument = parse(&doc_bytes, "document.json")?;
    drop(doc_bytes);

    let meta: Option<Meta> = match c.read("meta.json", MAX_JSON_ENTRY_BYTES)? {
        // meta.json is informational; a malformed one must not block loading.
        Some(bytes) => serde_json::from_slice(&bytes).ok(),
        None => None,
    };

    // Pages in the order document.json lists them, then any unreferenced page files.
    let mut order: Vec<String> = document
        .pages
        .iter()
        // References come from the file; never let them point outside `pages/`.
        .filter(|r| r.reference.starts_with("pages/") && is_safe_asset_ref(&r.reference))
        .map(|r| {
            if has_json_extension(&r.reference) {
                r.reference.clone()
            } else {
                format!("{}.json", r.reference)
            }
        })
        .collect();
    let mut seen: HashSet<String> = order.iter().cloned().collect();
    let mut extra = c.page_entries()?;
    extra.sort();
    for e in extra {
        if seen.insert(e.clone()) {
            order.push(e);
        }
    }

    let mut pages = Vec::with_capacity(order.len());
    for entry in &order {
        let Some(bytes) = c.read(entry, MAX_JSON_ENTRY_BYTES)? else {
            tracing::warn!("document.json references missing page {entry}");
            continue;
        };
        pages.push(parse::<Layer>(&bytes, entry)?);
    }

    let font_refs = document
        .font_references
        .iter()
        .filter_map(|f| f.font_data.as_ref())
        .map(|r| r.reference.clone())
        .filter(|r| is_safe_asset_ref(r))
        .collect();

    Ok(Document::build(DocumentParts {
        id: document.object_id.unwrap_or_else(|| "doc".into()),
        name: name.unwrap_or_else(|| "Sketch".into()),
        pages,
        foreign: document
            .foreign_symbols
            .into_iter()
            .map(|f| ForeignInput {
                library: f.source_library_name,
                master: f.symbol_master,
            })
            .collect(),
        meta,
        source,
        font_refs,
    }))
}

/// Asset references come from the file itself, so only allow plain relative paths inside
/// the document (e.g. `images/<hash>.png`), never `..` or absolute paths.
fn has_json_extension(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("json"))
}

pub fn is_safe_asset_ref(reference: &str) -> bool {
    let p = Path::new(reference);
    !reference.is_empty() && p.components().all(|c| matches!(c, Component::Normal(_)))
}

/// Reads assets such as `images/<hash>.png` from the document's source, keeping the
/// archive open across reads.
pub struct AssetReader {
    container: Option<Box<dyn Container>>,
}

impl AssetReader {
    pub fn open(source: &Source) -> Result<Self> {
        let container: Option<Box<dyn Container>> = match source {
            Source::Archive(path) => {
                let file = File::open(path).with_context(|| format!("Failed to open {}", path.display()))?;
                Some(Box::new(ZipContainer(zip::ZipArchive::new(BufReader::new(file))?)))
            }
            Source::Directory(dir) => Some(Box::new(DirContainer(dir.clone()))),
            Source::Inline => None,
        };
        Ok(Self { container })
    }

    pub fn read(&mut self, reference: &str) -> Result<Option<Vec<u8>>> {
        if !is_safe_asset_ref(reference) {
            bail!("Refusing unsafe asset reference {reference:?}");
        }
        let Some(c) = self.container.as_mut() else {
            return Ok(None);
        };
        if let Some(bytes) = c.read(reference, MAX_ASSET_BYTES)? {
            return Ok(Some(bytes));
        }
        // Image refs are stored with and without extensions depending on the Sketch version.
        for ext in ["png", "jpg"] {
            if let Some(bytes) = c.read(&format!("{reference}.{ext}"), MAX_ASSET_BYTES)? {
                return Ok(Some(bytes));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_refs() {
        assert!(is_safe_asset_ref("images/abc.png"));
        assert!(!is_safe_asset_ref("../etc/passwd"));
        assert!(!is_safe_asset_ref("/etc/passwd"));
        assert!(!is_safe_asset_ref("images/../../x"));
        assert!(!is_safe_asset_ref(""));
    }

    #[test]
    fn json_extension_ignores_case() {
        assert!(has_json_extension("pages/abc.json"));
        assert!(has_json_extension("pages/ABC.JSON"));
        assert!(!has_json_extension("pages/abc"));
        assert!(!has_json_extension("pages/json"));
    }

    #[test]
    fn loads_inline_config_with_legacy_ids() {
        let cfg = serde_json::json!({"document": {"id": "d", "name": "Doc", "pages": [
            {"id": "p1", "name": "One", "layers": [{"id": "l1", "name": "Layer"}]}
        ]}});
        let doc = load_config(&cfg).unwrap();
        assert_eq!(doc.name, "Doc");
        assert_eq!(doc.pages.len(), 1);
        assert!(doc.find("l1").is_some());
    }

    #[test]
    fn rejects_devices_and_fifos() {
        let err = load_path(Path::new("/dev/null")).unwrap_err();
        assert!(format!("{err:#}").contains("not a regular file"), "{err:#}");
    }

    #[test]
    fn page_refs_cannot_escape_the_directory() {
        let root = std::env::temp_dir().join(format!("sketch-mcp-ref-test-{}", std::process::id()));
        let dir = root.join("doc");
        std::fs::create_dir_all(dir.join("pages")).unwrap();
        std::fs::write(root.join("secret.json"), r#"{"name": "SECRET", "do_objectID": "S"}"#).unwrap();
        std::fs::write(
            dir.join("document.json"),
            format!(
                r#"{{"pages": [{{"_ref": "../secret"}}, {{"_ref": "{}"}}, {{"_ref": "pages/../../secret"}}]}}"#,
                root.join("secret").display()
            ),
        )
        .unwrap();
        let doc = load_path(&dir).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(doc.pages, [] as [u32; 0]);
        assert!(doc.find("S").is_none());
    }

    #[test]
    fn rejects_non_sketch_json() {
        let err = load_config(&serde_json::json!({"hello": 1})).unwrap_err();
        assert!(format!("{err:#}").contains("Expected a Sketch config"));
    }
}
