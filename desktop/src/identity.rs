use crate::{Studio, controls::Icon, theme::Colors};
use rune::{El, icon};
use std::path::Path;

#[path = "../../assets/marks.rs"]
mod marks;

impl Studio {
    pub fn provider_mark(&self, name: &str, size: f32) -> El {
        let command = self
            .data
            .profiles
            .iter()
            .find(|p| p.name == name)
            .and_then(|p| Path::new(&p.command).file_name()?.to_str());
        let c = self.data.colors;
        let command = match command.unwrap_or(name) {
            "tasto" | "omarchycode" | "pbraincode" if name == "ChatGPT" => "codex",
            "bs" | "brainshell" | "pbrainshell" => return Icon::Terminal.draw(size, c.text),
            other => other,
        };
        marks::logo(command, c.dark()).map_or_else(
            || monogram(name, size, c),
            |symbol| icon(symbol, size).color(c.text),
        )
    }
}

/// The logo of an agent, and the color it is known by when it has one.
pub struct Artwork {
    pub icon: Option<&'static rune::Icon>,
    pub logo: Option<u32>,
}

pub fn artwork(command: &str, dark: bool) -> Artwork {
    Artwork {
        icon: marks::logo(command, dark),
        logo: match command {
            "claude" => Some(0x00d9_7757),
            "agy" | "antigravity" => Some(0x005b_87bf),
            _ => None,
        },
    }
}

pub fn monogram(name: &str, size: f32, c: Colors) -> El {
    marks::monogram(name, size, c.dark())
}

/// The color a project's name has everywhere.
pub fn tone(name: &str, c: Colors) -> rune::Color {
    marks::readable(marks::hue(name), c.dark())
}

/// Keep initials legible at thread size when a checkout has no artwork.
pub fn project_initials(name: &str, size: f32, c: Colors) -> El {
    let letters = marks::initials(name, size);
    let scale = if letters.chars().count() == 1 {
        0.70
    } else {
        0.50
    };
    let ink = if c.dark() {
        rune::Color::WHITE
    } else {
        rune::Color::BLACK
    };
    rune::el()
        .w(size)
        .h(size)
        .radius(c.soft(size * 0.25))
        .fill(marks::hue(name).alpha(0.24))
        .center()
        .child(
            rune::text(letters)
                .font(rune::TextStyle::new(size * scale, 700.))
                .color(ink)
                .truncate(),
        )
}
