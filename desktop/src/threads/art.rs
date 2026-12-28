//! Project and thread icons share the same small, theme-aware thumbnail.
use rune::{Image, ImageCache, Pixels};
use std::sync::OnceLock;

pub(crate) struct Thumbnail {
    image: Image,
    contrast: OnceLock<Contrast>,
}

enum Contrast {
    Empty,
    Original,
    Alternate { dark: bool, pixels: Pixels },
}

impl Thumbnail {
    pub(crate) fn load(cache: &ImageCache, bytes: Vec<u8>) -> Self {
        Self {
            image: cache.load_scaled(bytes, 24., 2.),
            contrast: OnceLock::new(),
        }
    }

    pub(crate) fn pixels(&self, dark: bool) -> Option<&Pixels> {
        if !self.image.is_ready() || self.image.error().is_some() {
            return None;
        }
        match self.contrast.get_or_init(|| {
            self.image
                .mip_to_rgba(0)
                .map_or(Contrast::Original, |(w, h, rgba)| contrast(w, h, rgba))
        }) {
            Contrast::Empty => None,
            Contrast::Alternate {
                dark: theme,
                pixels,
            } if *theme == dark => Some(pixels),
            _ => Some(self.image.pixels()),
        }
    }
}

// Embedded SVG media queries don't follow the desktop theme. Only recolor
// silhouettes. Keep contrasting detail, brand colors and antialiased edges.
fn contrast(width: u32, height: u32, mut rgba: Vec<u8>) -> Contrast {
    // A text-only SVG badge can decode as a solid tile when the font is
    // missing. Show the project initials in that case.
    if flat_tile(&rgba) {
        return Contrast::Empty;
    }
    let mut min = u8::MAX;
    let mut max = u8::MIN;
    let mut visible = false;
    for &[r, g, b, a] in rgba.as_chunks::<4>().0.iter().take(48 * 48) {
        if a < 24 {
            continue;
        }
        visible = true;
        min = min.min(r).min(g).min(b);
        max = max.max(r).max(g).max(b);
        // Preserve gradients as well as distinct hues.
        if max.abs_diff(min) > 28 {
            return Contrast::Original;
        }
    }
    if !visible {
        return Contrast::Empty;
    }
    let dark = max <= 112;
    if !dark && min < 160 {
        return Contrast::Original;
    }
    let ink = if dark { 255 } else { 0 };
    for [r, g, b, _] in rgba.as_chunks_mut::<4>().0.iter_mut().take(48 * 48) {
        (*r, *g, *b) = (ink, ink, ink);
    }
    Contrast::Alternate {
        dark,
        pixels: Pixels::from_rgba(width, height, rgba),
    }
}

fn flat_tile(rgba: &[u8]) -> bool {
    let pixels = rgba.as_chunks::<4>().0.iter();
    let count = pixels.len();
    if count < 16 {
        return false;
    }
    let mut opaque = pixels
        .take(48 * 48)
        .filter(|pixel| pixel.last() == Some(&255));
    let Some(first) = opaque.next() else {
        return false;
    };
    let mut solid = 1usize;
    for pixel in opaque {
        if pixel != first {
            return false;
        }
        solid = solid.saturating_add(1);
    }
    solid > count.saturating_mul(9) / 10
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn neutral_art_tracks_the_theme_without_losing_transparency() {
        let cache = ImageCache::new(Arc::new(|| {}));
        for (ink, dark, expected) in [(9, true, 255), (255, false, 0)] {
            let image = cache.rgba(2, 1, vec![ink, ink, ink, 255, ink, ink, ink, 128]);
            assert_eq!(image.wait(), Ok([2, 1]));
            let thumb = Thumbnail {
                image,
                contrast: OnceLock::new(),
            };
            let original = thumb.image.mip_to_rgba(0);
            assert_eq!(
                thumb.pixels(dark).and_then(Pixels::to_rgba),
                Some((
                    2,
                    1,
                    vec![
                        expected, expected, expected, 255, expected, expected, expected, 128
                    ]
                ))
            );
            assert_eq!(thumb.pixels(!dark).and_then(Pixels::to_rgba), original);
        }
    }

    #[test]
    fn black_svg_with_theme_css_is_white_only_in_dark_mode() {
        let cache = ImageCache::new(Arc::new(|| {}));
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16">
          <style>path{fill:black}@media (prefers-color-scheme:dark){path{fill:white}}</style>
          <path d="M0 0H8V16H0Z"/></svg>"#;
        let thumb = Thumbnail::load(&cache, svg.to_vec());
        assert_eq!(thumb.image.wait(), Ok([48, 48]));
        for (dark, ink) in [(true, 255), (false, 0), (true, 255)] {
            let first = thumb
                .pixels(dark)
                .and_then(Pixels::to_rgba)
                .and_then(|(_, _, bytes)| bytes.first().copied());
            assert_eq!(first, Some(ink));
        }
    }

    #[test]
    fn colored_and_two_tone_logos_survive_and_blank_images_fall_back() {
        assert!(matches!(
            contrast(8, 8, [37, 99, 235, 255].repeat(64)),
            Contrast::Empty
        ));
        assert!(matches!(
            contrast(1, 1, vec![0, 42, 99, 255]),
            Contrast::Original
        ));
        assert!(matches!(
            contrast(2, 1, vec![0, 0, 0, 255, 255, 255, 255, 255]),
            Contrast::Original
        ));
        assert!(matches!(
            contrast(2, 1, vec![180, 180, 180, 255, 242, 242, 242, 255]),
            Contrast::Original
        ));
        assert!(matches!(contrast(1, 1, vec![0, 0, 0, 0]), Contrast::Empty));
    }
}
