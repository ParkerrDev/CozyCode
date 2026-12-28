//! The colors of chips, as T3 Code finds them (`solveOklchLightness`): each
//! kind keeps its hue and strength, and gets as light or as dark as it has to
//! be to read well on everything it can lie on.
use crate::theme::Colors;
use rune::{Color, oklch_mapped};

/// The contrast a chip's words need, and the lightness each kind starts at.
const CONTRAST: f32 = 5.;
const BASE: f32 = 0.62;
/// Under this a surface counts as dark.
const DARK: f32 = 0.179;

/// Strength and hue of a kind.
pub type Hue = (f32, f32);
pub const MENTION: Hue = (0.11, 215.);
pub const SKILL: Hue = (0.16, 322.);
pub const THREAD: Hue = (0.12, 190.);
pub const MACHINE: Hue = (0.11, 145.);
pub const PULL: Hue = (0.16, 277.);
pub const PULL_OPEN: Hue = (0.134, 163.);
pub const PULL_DRAFT: Hue = (0.02, 259.);
pub const PULL_MERGED: Hue = (0.16, 292.);
pub const PULL_CLOSED: Hue = (0.16, 16.);
pub const WORD: Hue = (0.136, 248.);
pub const SHEET: Hue = (0.134, 148.);
pub const SLIDES: Hue = (0.134, 56.);
pub const BOOK: Hue = (0.16, 291.);

fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (a.luminance(), b.luminance());
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// The least contrast `ink` has on any of these.
fn least(ink: Color, on: &[Color]) -> f32 {
    on.iter()
        .map(|surface| contrast(ink, *surface))
        .fold(f32::INFINITY, f32::min)
}

/// Whether a person's own messages are as dark as the page. If not, the chips
/// in them take the color of their words.
pub fn bubble_matches(c: Colors) -> bool {
    (c.bubble.luminance() < DARK) == (c.background.luminance() < DARK)
}

fn surfaces(c: Colors) -> Vec<Color> {
    let mut on = vec![c.background.alpha(1.), c.surface.alpha(1.)];
    if bubble_matches(c) {
        on.push(c.bubble.alpha(1.));
    }
    on
}

/// The color of a kind on this theme.
pub fn ink((chroma, hue): Hue, c: Colors) -> Color {
    let on = surfaces(c);
    let made = |lightness: f32| oklch_mapped(lightness, chroma, hue);
    if least(made(BASE), &on) >= CONTRAST {
        return made(BASE);
    }
    let (black, white) = (least(Color::BLACK, &on), least(Color::WHITE, &on));
    let end = if black >= white { 0. } else { 1. };
    let goal = CONTRAST.min(black.max(white));
    let (mut near, mut far) = (BASE, end);
    for _ in 0..18 {
        let middle = f32::midpoint(near, far);
        if least(made(middle), &on) >= goal {
            far = middle;
        } else {
            near = middle;
        }
    }
    made(far)
}

/// Strength and hue of a logo.
pub fn hue_of(logo: u32) -> Hue {
    let [_, a, b, _] = Color::srgb(logo).to_oklab();
    (a.hypot(b), b.atan2(a).to_degrees().rem_euclid(360.))
}

#[cfg(test)]
mod tests {
    use super::{MENTION, PULL_DRAFT, SKILL, hue_of, ink, least, surfaces};
    use crate::theme::Colors;

    #[test]
    fn every_kind_reads_on_every_theme() {
        for choice in ["black", "dark", "light", "system"] {
            let c = Colors::current(choice);
            for hue in [MENTION, SKILL, PULL_DRAFT, hue_of(0x00d9_7757)] {
                let found = least(ink(hue, c), &surfaces(c));
                assert!(found >= 4.9, "{choice} {hue:?} has {found}");
            }
        }
    }

    #[test]
    fn a_logo_keeps_its_hue() {
        let (chroma, hue) = hue_of(0x00d9_7757);
        assert!((0.1..0.16).contains(&chroma) && (30. ..50.).contains(&hue));
    }
}
