//! A thread in which nothing was said yet.
use super::{View, title};
use crate::draw::{Area, Canvas, Ink, columns};

const WORDS: &str = "What should we work on?";

/// Cortado in half blocks. Unpainted cells show the terminal underneath.
const CUP: [&str; 12] = [
    "...wwwwwww......",
    ".wwaaaaaaaww....",
    "waccacccaccaw...",
    "wacaaacaaacawww.",
    "waccacaaaccaw..w",
    ".wwaaaaaaawws..w",
    ".wcpwwwwppps..ps",
    ".wccwpppppss.ps.",
    "..wcpwpppsssss..",
    "...wpppppss.....",
    "....ppppss......",
    ".....ssss.......",
];

fn color(dot: u8) -> Option<u32> {
    Some(match dot {
        b'w' => 0x00ff_fbf5,
        b'p' => 0x00ef_ded4,
        b's' => 0x00bd_a39e,
        b'a' => 0x00b9_571d,
        b'c' => 0x00ff_f4d6,
        _ => return None,
    })
}

fn cup(canvas: &mut Canvas, area: Area) {
    for (y, rows) in (0_u16..).zip(CUP.chunks(2)) {
        let [high, low] = rows else { continue };
        for (x, (high, low)) in (0_u16..).zip(high.bytes().zip(low.bytes())) {
            let place = area.line(y).left(x).1.left(1).0;
            match (color(high), color(low)) {
                (Some(high), Some(low)) => canvas.put(place, "▀", Ink::new(high).on(low)),
                (Some(high), None) => canvas.put(place, "▀", Ink::new(high)),
                (None, Some(low)) => canvas.put(place, "▄", Ink::new(low)),
                (None, None) => continue,
            };
        }
    }
}

/// The part of a line in the middle that is this wide.
fn middle(line: Area, wide: u16) -> Area {
    let wide = wide.min(line.w);
    let left = line.w.saturating_sub(wide) / 2;
    line.left(left).1.left(wide).0
}

/// Fills the place where a conversation will be. What can be chosen stands on
/// the box below. False when something was said already.
pub fn draw(canvas: &mut Canvas, area: Area, view: &View<'_>) -> bool {
    if !title::blank(view.pane) {
        return false;
    }
    let look = view.look;
    let high: u16 = if area.h >= 12 && area.w >= 24 { 7 } else { 0 };
    let used = high.saturating_add(1);
    if area.h < used || area.w < columns(WORDS) {
        return true;
    }
    let (_, mut room) = area.top(area.h.saturating_sub(used) / 2);
    if high > 0 {
        cup(canvas, middle(room.top(6).0, 16));
        room = room.top(high).1;
    }
    let line = middle(room.line(0), columns(WORDS));
    canvas.put(line, WORDS, Ink::new(look.text).bold());
    true
}
