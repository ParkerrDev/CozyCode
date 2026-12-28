//! Show the exact result the provider supplied. The current file is a
//! separate, explicitly requested view, confined to the local checkout.
use super::words::Sort;
use crate::{
    Studio,
    controls::{CAPTION, Icon},
    threads::Tone,
};
use omarchycode::{Error, Result, Tool};
use rune::{El, Tx, col, row, text};
use std::{
    io::Read,
    path::{Path, PathBuf},
};

const LINES: usize = 200;
const BYTES: u64 = 64 * 1024;

#[derive(Default)]
pub(super) struct Current {
    key: String,
    text: String,
}

fn read(root: &Path, file: &Path) -> Result<String> {
    let root = root.canonicalize()?;
    let path = root.join(file).canonicalize()?;
    if !path.starts_with(&root) || !path.is_file() {
        return Err(Error::Invalid(
            "This file is outside the checkout or unavailable.".into(),
        ));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(BYTES)
        .read_to_end(&mut bytes)?;
    if bytes.contains(&0) {
        return Err(Error::Invalid("This is a binary file.".into()));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn location(path: &str, root: Option<&str>) -> Option<PathBuf> {
    if path.is_empty() || path.contains(['\n', '\0']) || path.starts_with(['{', '$']) {
        return None;
    }
    let path = Path::new(path);
    let path = if path.is_absolute() {
        path.strip_prefix(root?).ok()?
    } else {
        path
    };
    path.components()
        .all(|c| {
            matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        })
        .then(|| path.to_owned())
}

fn line_number(line: &str) -> Option<(&str, &str)> {
    let (n, code) = line.trim_start().split_once(['\t', '→'])?;
    n.trim().parse::<u64>().ok()?;
    Some((n.trim(), code))
}

impl Studio {
    fn toggle_current(&mut self, key: String, root: PathBuf, file: PathBuf) {
        if self.work.current.key == key {
            self.work.current = Current::default();
            return;
        }
        self.work.current = Current {
            key: key.clone(),
            text: "Loading…".into(),
        };
        self.ask_still(
            move |_| read(&root, &file),
            move |s, result, _| {
                if s.work.current.key == key {
                    s.work.current.text = result.unwrap_or_else(|e| e.to_string());
                }
            },
        );
    }

    fn path_line(&self, key: &str, root: Option<&str>, path: &str) -> El {
        let c = self.data.colors;
        let shown = root
            .and_then(|r| Path::new(path).strip_prefix(r).ok()?.to_str())
            .unwrap_or(path);
        let (parent, name) = shown
            .rsplit_once('/')
            .map_or((String::new(), shown), |(p, n)| (format!("{p}/"), n));
        let mut line = row()
            .w_full()
            .min_w(0.)
            .h(24.)
            .center_y()
            .child(
                text(parent)
                    .font(CAPTION)
                    .color(c.muted)
                    .min_w(0.)
                    .shrink()
                    .truncate(),
            )
            .child(
                text(name.to_owned())
                    .font(CAPTION)
                    .color(c.text)
                    .min_w(0.)
                    .truncate(),
            );
        let (Some(root), Some(file)) = (root, location(path, root)) else {
            return line;
        };
        let key = format!("{key}-current");
        let current = self.work.current.key == key;
        let root = PathBuf::from(root);
        let label = if current {
            "Hide current file"
        } else {
            "Show current file"
        };
        line = line
            .key(key.clone())
            .role("button")
            .focusable(true)
            .expanded(current)
            .help(format!("{label} · {path}"))
            .label(format!("{label} {name}"))
            .gap(0.)
            .hover(c.text.alpha(0.06))
            .child(row().pl(6.).child(Icon::Eye.draw(14., c.muted)))
            .on_press(move |s: &mut Self, _: &mut Tx| {
                s.toggle_current(key.clone(), root.clone(), file.clone());
            });
        if current {
            col()
                .w_full()
                .child(line)
                .child(self.code_lines(&self.work.current.text, false, true))
        } else {
            line
        }
    }

    fn code_lines(&self, source: &str, diff: bool, numbered: bool) -> El {
        let c = self.data.colors;
        let style = self.code_style();
        let mut lines = col().w_full().min_w(0.);
        for (index, line) in source.lines().take(LINES).enumerate() {
            let (ink, tint) = match line {
                _ if !diff => (c.text, false),
                s if s.starts_with("+++") || s.starts_with("---") => (c.text, false),
                s if s.starts_with('+') => (Tone::Success.ink(c), true),
                s if s.starts_with('-') => (c.error, true),
                s if s.starts_with("@@") => (c.signal, false),
                _ => (c.muted, false),
            };
            let (num, code) = if numbered {
                (index.saturating_add(1).to_string(), line)
            } else if !diff && let Some((n, body)) = line_number(line) {
                (n.to_owned(), body)
            } else {
                (String::new(), line)
            };
            let mut entry = row().w_full().min_w(0.).gap(12.);
            if tint {
                entry = entry.fill(ink.alpha(0.10));
            }
            if !num.is_empty() {
                entry = entry.child(text(format!("{num:>4}")).font(style).color(c.muted));
            }
            let words = text(code.to_owned())
                .font(style)
                .color(ink)
                .selectable(true)
                .wrap_anywhere();
            lines = lines.child(entry.child(words.shrink().min_w(0.)));
        }
        if source.lines().nth(LINES).is_some() || source.len() >= 65_536 {
            lines = lines.child(text("Preview truncated").font(CAPTION).color(c.muted));
        }
        lines
    }

    pub(super) fn file_details(&self, thread: i64, key: &str, sort: Sort, tool: &Tool) -> El {
        let root = self
            .thread_root(thread)
            .filter(|_| self.origin(thread).is_none());
        let mut block = self.detail_box(key).radius(self.data.colors.round(6.));
        let input = &tool.body.input;
        let output = &tool.body.output;
        if sort == Sort::Read
            && !input.starts_with('/')
            && input.contains(' ')
            && !tool.detail.is_empty()
        {
            block = block.child(
                text(input.clone())
                    .font(self.code_style())
                    .color(self.data.colors.muted)
                    .wrap_anywhere()
                    .selectable(true),
            );
        } else {
            for (i, path) in input.lines().take(32).enumerate() {
                block = block.child(self.path_line(&format!("{key}-{i}"), root.as_deref(), path));
            }
        }
        if !output.is_empty() {
            block = block.child(self.code_lines(output, tool.body.lines.is_some(), false));
        }
        block
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_file_view_checks_the_real_checkout_and_rejects_binary_data() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("src");
        std::fs::create_dir(&root)?;
        std::fs::write(root.join("source"), "contents")?;
        std::fs::write(root.join("data"), b"a\0b")?;
        std::fs::write(dir.path().join("outside"), "other")?;
        std::os::unix::fs::symlink("../outside", root.join("link"))?;
        assert_eq!(read(&root, Path::new("source"))?, "contents");
        for name in ["link", "../outside", "data"] {
            assert!(read(&root, Path::new(name)).is_err());
        }
        assert_eq!(line_number("  74→hello"), Some(("74", "hello")));
        Ok(())
    }
}
