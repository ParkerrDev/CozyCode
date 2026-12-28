use rune::{AnimationControl, Color, El, Image, ImageCache, Pixels, el, row};
use std::sync::{Arc, OnceLock};

fn porcelain(height: f32) -> El {
    static CUP: OnceLock<Pixels> = OnceLock::new();
    let pixels =
        CUP.get_or_init(|| Pixels::from_rgba(192, 192, include_bytes!("icon.rgba").to_vec()));
    el().w(height).h(height).pixels(pixels)
}

pub fn cup(height: f32) -> El {
    porcelain(height).label_static("CozyCode")
}

// Rune notifies every view using these pixels on decode. Playback runs on
// the image clock, without polling or rebuilding the conversation.
fn steam() -> &'static Image {
    static STEAM: OnceLock<Image> = OnceLock::new();
    STEAM.get_or_init(|| {
        ImageCache::new(Arc::new(|| {})).load(include_bytes!("steam.png").as_slice())
    })
}

fn vapor(height: f32, dark: bool, animate: bool, key: &'static str) -> El {
    static STILL: OnceLock<Pixels> = OnceLock::new();
    let pixels = if animate {
        steam().pixels()
    } else {
        STILL.get_or_init(|| {
            let control = AnimationControl::new();
            control.pause();
            steam().controlled(&control)
        })
    };
    let tint = if dark {
        Color::srgb(0x00ff_f4e8).alpha(0.65)
    } else {
        Color::srgb(0x005d_514b).alpha(0.72)
    };
    // The coffee is centered at x=107 in icon.svg's 256-unit view box.
    // The handle sits to its right. Let the mist fade out above the foam.
    let scale = height / 30.;
    el().key(key)
        .w(24. * scale)
        .h(16. * scale)
        .pin(Some(0.5 * scale), Some(-7. * scale), None, None)
        .pixels(pixels)
        .pixels_tint(tint)
}

/// The new thread uses the same image clock and rim alignment as the header.
pub fn steaming_cup(key: &'static str, height: f32, dark: bool, animate: bool) -> El {
    porcelain(height).child(vapor(height, dark, animate, key))
}

/// The desktop sidebar and phone thread list share this header.
pub fn brand(color: Color, dark: bool, animate: bool) -> El {
    const HEIGHT: f32 = 30.;
    static NAME: OnceLock<Pixels> = OnceLock::new();
    let lettering =
        NAME.get_or_init(|| Pixels::from_rgba(336, 96, include_bytes!("wordmark.rgba").to_vec()));
    row()
        .center_y()
        .gap(HEIGHT * 0.08)
        .label_static("CozyCode")
        .child(steaming_cup("cup-steam", HEIGHT, dark, animate))
        .child(
            el().h(HEIGHT * 0.8)
                .w(HEIGHT * 2.8)
                .pixels(lettering)
                .pixels_tint(color),
        )
}

#[cfg(test)]
mod tests {
    use rune::{Color, Cx, El, Env, Runtime, row};
    use std::cell::Cell;

    #[test]
    fn only_the_steam_needs_an_image_clock() {
        fn header(views: &Cell<u32>, cx: &mut Cx<Cell<u32>>) -> El {
            views.set(views.get().saturating_add(1));
            row().center().w_full().h_full().child(super::brand(
                Color::WHITE,
                true,
                !cx.is_reduced_motion(),
            ))
        }

        let steam = super::steam();
        assert_eq!(steam.wait(), Ok([72, 48]));
        assert!(steam.is_animated());
        assert!(steam.decoded_bytes() < 3 * 1024 * 1024);
        let mut rt = Runtime::new(Cell::new(0), header, (144., 44.), Env::new(true, 1.));
        rt.frame(0.);
        let position = rt.find("cup-steam");
        assert!(position.is_some());
        let views = rt.state.get();
        for _ in 0..20 {
            assert!(rt.wake_deadline().is_some());
            rt.frame(0.05);
        }
        assert_eq!(rt.state.get(), views);
        rt.set_system_reduced_motion(true);
        rt.frame(0.);
        assert_eq!(rt.find("cup-steam"), position);
        assert!(rt.wake_deadline().is_none());
        rt.set_system_reduced_motion(false);
        rt.frame(0.);
        assert!(rt.wake_deadline().is_some());
    }

    #[test]
    fn standalone_cup_is_still() {
        let mut rt = Runtime::new((), |(), _| super::cup(48.), (48., 48.), Env::new(true, 1.));
        rt.frame(0.);
        assert!(rt.find("cup-steam").is_none());
        assert!(rt.wake_deadline().is_none());
    }

    #[test]
    fn cup_and_wordmark_have_clear_margins() {
        for (pixels, width, height) in [
            (include_bytes!("icon.rgba").as_slice(), 192, 192),
            (include_bytes!("wordmark.rgba").as_slice(), 336, 96),
        ] {
            assert_eq!(pixels.len(), width * height * 4);
            let mut solid = 0;
            for (i, [_, _, _, alpha]) in pixels.as_chunks::<4>().0.iter().enumerate() {
                let (x, y) = (i % width, i / width);
                if x == 0 || y == 0 || x + 1 == width || y + 1 == height {
                    assert_eq!(*alpha, 0);
                }
                if *alpha == 255 {
                    solid += 1;
                }
            }
            assert!(solid > width * height / 10);
        }
    }
}
