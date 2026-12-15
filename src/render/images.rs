//! Images for PNG output, embedded at the size they are drawn at.
//!
//! Designs often repeat large photos many times at small sizes (product grids, listings). The
//! rasteriser decodes every embedded image at full size for each occurrence, which dominated
//! the time to render such pages. Images are therefore resampled once per render to the
//! pixels they cover and embedded as small PNGs. SVG output does not embed images.

use std::sync::Arc;

use base64::Engine;
use resvg::{tiny_skia, usvg};

use super::Ctx;

/// Only resample when it saves real work: the image is drawn at most at this fraction of its
/// own size in both directions.
const RESAMPLE_BELOW: f64 = 0.75;

fn data_uri(mime: &str, bytes: &[u8]) -> String {
    format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

/// Pixel size an image of `iw`×`ih` covers when drawn into `w`×`h` user units at `scale`
/// pixels per unit, for the SVG `preserveAspectRatio` value `aspect`.
fn drawn_size(iw: f64, ih: f64, w: f64, h: f64, aspect: &str, scale: f64) -> (u32, u32) {
    let (sx, sy) = match aspect {
        "none" => (w / iw, h / ih),
        a if a.ends_with("meet") => {
            let s = (w / iw).min(h / ih);
            (s, s)
        }
        _ => {
            let s = (w / iw).max(h / ih);
            (s, s)
        }
    };
    let px = |v: f64| (v * scale).ceil().clamp(1.0, f64::from(u32::MAX)) as u32;
    (px(iw * sx), px(ih * sy))
}

/// `bytes` (PNG, JPEG, GIF or WebP) resampled to `tw`×`th`, as PNG.
fn resample(mime: &str, bytes: &[u8], iw: usize, ih: usize, tw: u32, th: u32) -> Option<Vec<u8>> {
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{tw}" height="{th}" viewBox="0 0 {iw} {ih}"><image width="{iw}" height="{ih}" preserveAspectRatio="none" xlink:href="{}"/></svg>"#,
        data_uri(mime, bytes)
    );
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_data: usvg::ImageHrefResolver::default_data_resolver(),
            // Only the embedded data URI; never read files.
            resolve_string: Box::new(|_, _, _| None),
        },
        ..usvg::Resolvers::default()
    };
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default(), &resolvers).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(tw, th)?;
    let size = tree.size();
    let transform = tiny_skia::Transform::from_scale(tw as f32 / size.width(), th as f32 / size.height());
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    pixmap.encode_png().ok()
}

impl Ctx<'_> {
    /// The `data:` URI to embed for an image drawn into `w`×`h` units. When rendering a PNG,
    /// an image drawn well below its own size is resampled to the pixels it covers, once per
    /// render for each `key` (its archive reference) and size.
    pub(super) fn image_uri(
        &mut self,
        key: Option<&str>,
        mime: &str,
        bytes: &[u8],
        w: f64,
        h: f64,
        aspect: &str,
    ) -> Arc<str> {
        let original = || Arc::<str>::from(data_uri(mime, bytes));
        let Some(scale) = self.raster_scale else {
            return original();
        };
        let Ok(size) = imagesize::blob_size(bytes) else {
            return original();
        };
        let (iw, ih) = (size.width, size.height);
        if iw == 0 || ih == 0 || w <= 0.0 || h <= 0.0 {
            return original();
        }
        let (tw, th) = drawn_size(iw as f64, ih as f64, w, h, aspect, scale);
        if f64::from(tw) > iw as f64 * RESAMPLE_BELOW || f64::from(th) > ih as f64 * RESAMPLE_BELOW {
            return original();
        }
        let cache_key = key.map(|k| (k.to_string(), tw, th));
        if let Some(uri) = cache_key.as_ref().and_then(|k| self.resampled.get(k)) {
            return uri.clone();
        }
        let uri = match resample(mime, bytes, iw, ih, tw, th) {
            Some(png) => Arc::<str>::from(data_uri("image/png", &png)),
            None => original(),
        };
        if let Some(k) = cache_key {
            self.resampled.insert(k, uri.clone());
        }
        uri
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawn_sizes_follow_the_aspect_mode() {
        // A 1000×500 photo in a 100×100 box at 2 px per unit.
        assert_eq!(drawn_size(1000.0, 500.0, 100.0, 100.0, "none", 2.0), (200, 200));
        assert_eq!(
            drawn_size(1000.0, 500.0, 100.0, 100.0, "xMidYMid slice", 2.0),
            (400, 200)
        );
        assert_eq!(
            drawn_size(1000.0, 500.0, 100.0, 100.0, "xMidYMid meet", 2.0),
            (200, 100)
        );
        assert_eq!(drawn_size(10.0, 10.0, 0.01, 0.01, "none", 1.0), (1, 1));
    }

    #[test]
    fn resamples_to_the_requested_size() {
        let mut pixmap = tiny_skia::Pixmap::new(40, 20).unwrap();
        pixmap.fill(tiny_skia::Color::from_rgba8(255, 0, 0, 255));
        let png = pixmap.encode_png().unwrap();
        let small = resample("image/png", &png, 40, 20, 8, 4).expect("resampled");
        let size = imagesize::blob_size(&small).unwrap();
        assert_eq!((size.width, size.height), (8, 4));
        let decoded = tiny_skia::Pixmap::decode_png(&small).unwrap();
        assert_eq!(decoded.pixel(4, 2).map(|p| (p.red(), p.alpha())), Some((255, 255)));
    }
}
