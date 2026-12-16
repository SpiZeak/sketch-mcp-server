//! Font selection for rasterising: system fonts plus fonts embedded in the document, with a
//! bounded fallback search.
//!
//! usvg's default resolver looks for a fallback face by scanning every installed font for
//! each missing character, which takes about a second per text-heavy artboard on machines
//! with thousands of fonts. Here the fallback only considers a short list of likely faces,
//! and the result per character is memoised.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use resvg::usvg::{self, FontKey, fontdb};

use crate::sketch::document::Document;
use crate::sketch::loader::{self, AssetReader};

/// Preferred fallback families, most useful first: CJK (common in Sketch files), general
/// sans, then emoji and symbols.
const CJK_FAMILIES: &[&str] = &[
    "PingFang SC",
    "Noto Sans CJK SC",
    "Noto Sans SC",
    "Source Han Sans SC",
    "Source Han Sans CN",
    "Hiragino Sans GB",
    "Microsoft YaHei",
    "WenQuanYi Micro Hei",
    "WenQuanYi Zen Hei",
    "Noto Sans CJK JP",
    "Noto Sans CJK KR",
    "Noto Sans CJK TC",
];
const SANS_FAMILIES: &[&str] = &[
    "Helvetica",
    "Arial",
    "Liberation Sans",
    "DejaVu Sans",
    "Noto Sans",
    "Inter",
];
const SYMBOL_FAMILIES: &[&str] = &[
    "Noto Color Emoji",
    "Apple Color Emoji",
    "Segoe UI Emoji",
    "Twemoji",
    "Noto Sans Symbols",
    "Noto Sans Symbols2",
    "Segoe UI Symbol",
    "DejaVu Sans",
];

pub(crate) struct FontSet {
    pub db: Arc<fontdb::Database>,
    /// PostScript name → index in `db.faces()` (which is also the usvg font key).
    by_ps_name: HashMap<String, usize>,
    /// Lower-cased family name → family name as installed.
    families: HashMap<String, String>,
    /// An installed family that covers Chinese/Japanese/Korean, if any.
    pub cjk_family: Option<String>,
    fallback: Vec<(FontKey, fontdb::ID)>,
    memo: Mutex<HashMap<char, Option<FontKey>>>,
    /// Faces prepared for shaping, by face; `None` when a face cannot be parsed.
    shaping: Mutex<HashMap<fontdb::ID, Option<harfrust::Font>>>,
    /// The face that best matches (family, weight, italic): a fontdb query scans every face.
    matches: Mutex<HashMap<(String, u16, bool), Option<fontdb::ID>>>,
    /// PostScript name of a variable font's named instance → (index in `db.faces()`, the
    /// instance's weight). fontdb only knows a variable face by its default instance's name.
    instances: Mutex<HashMap<String, Option<(usize, u16)>>>,
}

impl std::fmt::Debug for FontSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontSet")
            .field("faces", &self.db.len())
            .field("cjk_family", &self.cjk_family)
            .finish()
    }
}

impl FontSet {
    fn new(db: fontdb::Database) -> Self {
        let mut by_ps_name = HashMap::new();
        let mut families = HashMap::new();
        for (i, face) in db.faces().enumerate() {
            by_ps_name.entry(face.post_script_name.clone()).or_insert(i);
            for (name, _) in &face.families {
                families.entry(name.to_lowercase()).or_insert_with(|| name.clone());
            }
        }
        let installed = |wanted: &[&str]| -> Vec<String> {
            wanted
                .iter()
                .filter_map(|w| families.get(&w.to_lowercase()).cloned())
                .collect()
        };
        let cjk = installed(CJK_FAMILIES);
        let sans = installed(SANS_FAMILIES);
        let mut db = db;
        if let Some(s) = sans.first() {
            db.set_sans_serif_family(s.clone());
        }

        // One regular face per preferred family, after any embedded fonts.
        let mut fallback = Vec::new();
        for (i, face) in db.faces().enumerate() {
            if matches!(face.source, fontdb::Source::Binary(_)) {
                fallback.push((FontKey(i as u64), face.id));
            }
        }
        for family in cjk.iter().chain(&sans).chain(&installed(SYMBOL_FAMILIES)) {
            let best = db
                .faces()
                .enumerate()
                .filter(|(_, f)| f.families.iter().any(|(n, _)| n == family))
                .min_by_key(|(_, f)| (f.style != fontdb::Style::Normal, f.weight.0.abs_diff(400)));
            if let Some((i, f)) = best
                && !fallback.iter().any(|(_, id)| *id == f.id)
            {
                fallback.push((FontKey(i as u64), f.id));
            }
        }
        Self {
            db: Arc::new(db),
            by_ps_name,
            families,
            cjk_family: cjk.first().cloned(),
            fallback,
            memo: Mutex::new(HashMap::new()),
            shaping: Mutex::new(HashMap::new()),
            matches: Mutex::new(HashMap::new()),
            instances: Mutex::new(HashMap::new()),
        }
    }

    /// The face and weight of the variable font named instance called `ps_name`
    /// (`OpenSansRoman-Bold` → Open Sans at 700). Only faces whose family name starts the
    /// PostScript name are opened, so a miss does not read every installed font.
    fn named_instance(&self, ps_name: &str) -> Option<(usize, u16)> {
        if let Some(hit) = self
            .instances
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(ps_name)
        {
            return *hit;
        }
        let base = squash(ps_name.split('-').next().unwrap_or(ps_name));
        let found = self
            .db
            .faces()
            .enumerate()
            .filter(|(_, f)| {
                f.families.iter().any(|(name, _)| {
                    let name = squash(name);
                    !name.is_empty() && base.starts_with(&name)
                })
            })
            .find_map(|(i, f)| {
                self.db
                    .with_face_data(f.id, |data, index| instance_weight(data, index, ps_name))
                    .flatten()
                    .map(|w| (i, w))
            });
        self.instances
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(ps_name.to_string(), found);
        found
    }

    /// The face `id` ready for shaping, parsed once per font set.
    fn shaping_font(&self, id: fontdb::ID) -> Option<harfrust::Font> {
        let mut cache = self.shaping.lock().unwrap_or_else(PoisonError::into_inner);
        cache
            .entry(id)
            .or_insert_with(|| {
                self.db
                    .with_face_data(id, |data, index| {
                        let bytes: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(data.to_vec());
                        harfrust::Font::new(bytes, index)
                    })
                    .flatten()
            })
            .clone()
    }

    fn has_family(&self, name: &str) -> Option<&String> {
        self.families.get(&name.to_lowercase())
    }
}

/// Extra font folders, separated like `PATH` entries.
pub(crate) const FONT_DIRS_ENV: &str = "SKETCH_MCP_FONT_DIRS";

static SYSTEM_FONTS: LazyLock<Arc<fontdb::Database>> = LazyLock::new(|| {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    if let Some(dirs) = std::env::var_os(FONT_DIRS_ENV) {
        for dir in std::env::split_paths(&dirs) {
            db.load_fonts_dir(dir);
        }
    }
    tracing::debug!("loaded {} system font faces", db.len());
    Arc::new(db)
});

static SYSTEM_SET: LazyLock<Arc<FontSet>> = LazyLock::new(|| Arc::new(FontSet::new((**SYSTEM_FONTS).clone())));

/// System fonts plus the fonts embedded in the document and in its libraries' `.sketch`
/// files next to it (see [`loader::sibling_libraries`]), built on first use.
pub(crate) fn document_fonts(doc: &Document) -> Arc<FontSet> {
    doc.fonts
        .get_or_init(|| {
            let libraries = loader::sibling_libraries(doc);
            if doc.font_refs.is_empty() && libraries.is_empty() {
                return SYSTEM_SET.clone();
            }
            let mut db = (**SYSTEM_FONTS).clone();
            if !doc.font_refs.is_empty() {
                match AssetReader::open(&doc.source) {
                    Ok(mut reader) => {
                        for r in &doc.font_refs {
                            match reader.read(r) {
                                Ok(Some(bytes)) => db.load_font_data(bytes),
                                Ok(None) => tracing::debug!("embedded font {r} missing"),
                                Err(e) => tracing::warn!("failed to read embedded font {r}: {e:#}"),
                            }
                        }
                    }
                    Err(e) => tracing::warn!("cannot read embedded fonts: {e:#}"),
                }
            }
            for library in libraries {
                match loader::archive_fonts(&library) {
                    Ok(fonts) => fonts.into_iter().for_each(|bytes| db.load_font_data(bytes)),
                    Err(e) => tracing::warn!("cannot read fonts from {}: {e:#}", library.display()),
                }
            }
            Arc::new(FontSet::new(db))
        })
        .clone()
}

/// Lower-case letters and digits only, to compare family and PostScript names.
fn squash(s: &str) -> String {
    s.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// The weight of the named instance whose PostScript name is `ps_name`, read from the
/// font's `fvar` table: its `wght` coordinate, else the weight its name implies.
fn instance_weight(data: &[u8], index: u32, ps_name: &str) -> Option<u16> {
    use skrifa::{MetadataProvider, Tag};

    let font = skrifa::FontRef::from_index(data, index).ok()?;
    let wght = font.axes().iter().position(|a| a.tag() == Tag::new(b"wght"));
    font.named_instances().iter().find_map(|instance| {
        let name = font
            .localized_strings(instance.postscript_name_id()?)
            .english_or_first()?;
        if !name.chars().eq(ps_name.chars()) {
            return None;
        }
        let weight = wght
            .and_then(|i| instance.user_coords().nth(i))
            .filter(|w| w.is_finite() && *w > 0.0)
            .map_or_else(|| weight_from_name(ps_name), |w| w.round().min(1000.0) as u16);
        Some(weight)
    })
}

fn has_char(db: &fontdb::Database, id: fontdb::ID, c: char) -> bool {
    db.with_face_data(id, |data, index| {
        let font = skrifa::FontRef::from_index(data, index).ok()?;
        skrifa::charmap::Charmap::new(&font).map(c)
    })
    .flatten()
    .is_some()
}

/// usvg font resolver: normal selection from the database, bounded fallback.
pub(crate) struct Resolver {
    inner: usvg::FontdbResolver,
    set: Arc<FontSet>,
}

impl Resolver {
    pub(crate) fn new(set: Arc<FontSet>) -> Self {
        let db = set.db.clone();
        Self {
            inner: usvg::FontdbResolver::new(move || db),
            set,
        }
    }
}

impl usvg::FontResolver for Resolver {
    fn select_font(&self, font: &usvg::Font) -> Option<FontKey> {
        self.inner.select_font(font)
    }

    fn select_fallback(&self, c: char, _font: &usvg::Font, used: &[FontKey]) -> Option<FontKey> {
        let cached = self
            .set
            .memo
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&c)
            .copied();
        match cached {
            Some(None) => return None,
            Some(Some(key)) if !used.contains(&key) => return Some(key),
            _ => {}
        }
        let mut found = None;
        let mut constrained = false;
        for (key, id) in &self.set.fallback {
            if !has_char(&self.set.db, *id, c) {
                continue;
            }
            if used.contains(key) {
                constrained = true;
                continue;
            }
            found = Some(*key);
            break;
        }
        // `used` differs per text span, so only an answer it did not shape is valid for
        // later calls; the memo is shared by every render using this font set.
        if !constrained {
            self.set
                .memo
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(c, found);
        }
        found
    }

    fn load(&self, key: FontKey) -> Option<usvg::FontData> {
        self.inner.load(key)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct FontFace {
    pub family: String,
    pub weight: u16,
    pub italic: bool,
    /// Whether the requested font itself is available.
    pub exact: bool,
}

pub(crate) fn weight_from_name(name: &str) -> u16 {
    const WEIGHTS: &[(&str, u16)] = &[
        ("extralight", 200),
        ("ultralight", 200),
        ("semibold", 600),
        ("demibold", 600),
        ("extrabold", 800),
        ("ultrabold", 800),
        ("hairline", 100),
        ("thin", 100),
        ("light", 300),
        ("medium", 500),
        ("bold", 700),
        ("heavy", 800),
        ("black", 900),
    ];
    let lower = name.to_lowercase();
    let suffix = lower.rsplit(['-', ' ']).next().unwrap_or(&lower);
    WEIGHTS
        .iter()
        .find(|(k, _)| suffix.contains(k))
        .map_or(400, |(_, w)| *w)
}

/// Family names a PostScript base name may correspond to: `HelveticaNeue` →
/// `Helvetica Neue`, `PingFangSC` → `PingFang SC` / `Ping Fang SC`, `SFProText` → `SF Pro Text`.
pub(crate) fn family_candidates(base: &str) -> Vec<String> {
    let chars: Vec<char> = base.chars().collect();
    let mut split = String::new();
    for (i, &c) in chars.iter().enumerate() {
        let prev = i.checked_sub(1).map(|p| chars[p]);
        let next = chars.get(i + 1).copied();
        let boundary = c.is_uppercase()
            && prev.is_some_and(|p| p.is_lowercase() || (p.is_uppercase() && next.is_some_and(char::is_lowercase)));
        if boundary {
            split.push(' ');
        }
        split.push(c);
    }
    let trailing = chars.iter().rev().take_while(|c| c.is_uppercase()).count();
    let mut out = vec![base.to_string(), split];
    if trailing > 0 && trailing < chars.len() && chars[chars.len() - trailing - 1].is_lowercase() {
        let cut = chars.len() - trailing;
        out.push(format!(
            "{} {}",
            chars[..cut].iter().collect::<String>(),
            chars[cut..].iter().collect::<String>()
        ));
    }
    out.dedup();
    out
}

/// Maps a PostScript font name (what Sketch stores) to a family, weight and style.
pub(crate) fn resolve_font(fonts: Option<&FontSet>, ps_name: &str) -> FontFace {
    let lower = ps_name.to_lowercase();
    let italic = lower.contains("italic") || lower.contains("oblique");
    let base = ps_name.split('-').next().unwrap_or(ps_name);
    if let Some(set) = fonts {
        if let Some(face) = set.by_ps_name.get(ps_name).and_then(|&i| set.db.faces().nth(i))
            && let Some((family, _)) = face.families.first()
        {
            return FontFace {
                family: family.clone(),
                weight: face.weight.0,
                italic: face.style != fontdb::Style::Normal,
                exact: true,
            };
        }
        if let Some((i, weight)) = set.named_instance(ps_name)
            && let Some(face) = set.db.faces().nth(i)
            && let Some((family, _)) = face.families.first()
        {
            return FontFace {
                family: family.clone(),
                weight,
                italic: italic || face.style != fontdb::Style::Normal,
                exact: true,
            };
        }
        for candidate in family_candidates(base) {
            if let Some(family) = set.has_family(&candidate) {
                return FontFace {
                    family: family.clone(),
                    weight: weight_from_name(ps_name),
                    italic,
                    exact: true,
                };
            }
        }
    }
    FontFace {
        family: base.to_string(),
        weight: weight_from_name(ps_name),
        italic,
        exact: false,
    }
}

/// Width of `text` at `size` in the installed face closest to `face`: shaped, so kerning,
/// ligatures and contextual forms count as they do when the text renders, falling back to
/// the font's plain advances. `None` when no face matches.
pub(crate) fn advance_width(set: &FontSet, face: &FontFace, text: &str, size: f64) -> Option<f64> {
    use skrifa::MetadataProvider;
    use skrifa::instance::{LocationRef, Size};

    let id = matching_face(set, face)?;
    if let Some(width) = shaped_width(set, id, text, size) {
        return Some(width);
    }
    set.db
        .with_face_data(id, |data, index| {
            let font = skrifa::FontRef::from_index(data, index).ok()?;
            let charmap = font.charmap();
            let metrics = font.glyph_metrics(Size::new(size as f32), LocationRef::default());
            let width: f32 = text
                .chars()
                .map(|c| metrics.advance_width(charmap.map(c).unwrap_or_default()).unwrap_or(0.0))
                .sum();
            Some(f64::from(width))
        })
        .flatten()
}

/// Shaped width of `text` in face `id`; harfrust works in font units, scaled here to `size`.
fn shaped_width(set: &FontSet, id: fontdb::ID, text: &str, size: f64) -> Option<f64> {
    let font = set.shaping_font(id)?;
    let upem = f64::from(font.units_per_em());
    if upem <= 0.0 {
        return None;
    }
    let shaper = harfrust::ShaperFont::new(&font);
    let mut buffer = harfrust::Buffer::new();
    buffer.push_str(text);
    buffer.guess_segment_properties();
    harfrust::shape(&shaper, &mut buffer, harfrust::ShapeOptions::new()).ok()?;
    let units: i64 = buffer.glyph_positions().iter().map(|p| i64::from(p.x_advance)).sum();
    Some(units as f64 * size / upem)
}

fn matching_face(set: &FontSet, face: &FontFace) -> Option<fontdb::ID> {
    let key = (face.family.clone(), face.weight, face.italic);
    if let Some(id) = set.matches.lock().unwrap_or_else(PoisonError::into_inner).get(&key) {
        return *id;
    }
    let id = query_face(set, face);
    set.matches
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(key, id);
    id
}

fn query_face(set: &FontSet, face: &FontFace) -> Option<fontdb::ID> {
    let families = [fontdb::Family::Name(&face.family)];
    set.db.query(&fontdb::Query {
        families: &families,
        weight: fontdb::Weight(face.weight),
        stretch: fontdb::Stretch::Normal,
        style: if face.italic {
            fontdb::Style::Italic
        } else {
            fontdb::Style::Normal
        },
    })
}

pub(crate) fn has_cjk(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(c as u32,
            0x3000..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn family_name_candidates() {
        assert!(family_candidates("HelveticaNeue").iter().any(|c| c == "Helvetica Neue"));
        assert!(family_candidates("PingFangSC").iter().any(|c| c == "PingFang SC"));
        assert!(family_candidates("SFProText").iter().any(|c| c == "SF Pro Text"));
        assert_eq!(family_candidates("Arial"), vec!["Arial".to_string()]);
    }

    #[test]
    fn measures_text_by_shaping_embedded_fonts() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/test.sketch");
        let doc = crate::sketch::loader::load_path(&path).unwrap();
        let set = document_fonts(&doc);
        let (id, family) = set
            .db
            .faces()
            .find(|f| matches!(f.source, fontdb::Source::Binary(_)))
            .map(|f| (f.id, f.families[0].0.clone()))
            .expect("the fixture embeds fonts");
        let shaped = shaped_width(&set, id, "Hello", 20.0).expect("embedded face shapes");
        assert!(shaped > 20.0 && shaped < 100.0, "{shaped}");
        assert_eq!(shaped_width(&set, id, "", 20.0), Some(0.0));
        let face = FontFace {
            family,
            weight: 400,
            italic: false,
            exact: true,
        };
        let measured = advance_width(&set, &face, "Hello", 20.0).unwrap();
        assert!(measured > 0.0);
        // Twice the size, twice the width.
        let double = shaped_width(&set, id, "Hello", 40.0).unwrap();
        assert!((double - 2.0 * shaped).abs() < 1e-6);
    }

    #[test]
    fn weights_and_scripts() {
        assert_eq!(weight_from_name("PingFangSC-Semibold"), 600);
        assert_eq!(weight_from_name("Inter-ExtraLight"), 200);
        assert_eq!(weight_from_name("Helvetica"), 400);
        assert!(has_cjk("\u{4E00} abc"));
        assert!(!has_cjk("plain"));
    }
}
