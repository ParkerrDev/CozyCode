//! Render only text. Reading a captured prompt never fetches links or media.
use super::{Input, Section, Studio, act, segment, segments};
use crate::controls::{CAPTION, CODE, Icon, LABEL, small};
use rune::{El, col, row, text};
use rune_kit_core::Markdown;
use tiktoken_rs::o200k_base_singleton;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mode {
    #[default]
    Read,
    Raw,
    Tokens,
}

const TEXT: usize = 8192;
const TOKENS: usize = 80;

fn markdown(name: &str, body: &str) -> String {
    let mut source = body.trim_matches(['\n', '\r']);
    if let Some(rest) = source.strip_prefix("---\n")
        && let Some((header, rest)) = rest.split_once("\n---\n")
        && header.lines().any(|l| l.starts_with("name:"))
    {
        return rest.trim_start().into();
    }
    for tag in ["task-list", "around-you", "shared-memory", "goal", "inbox"] {
        source = source.strip_prefix(&format!("<{tag}>")).unwrap_or(source);
        source = source.strip_suffix(&format!("</{tag}>")).unwrap_or(source);
    }
    match name {
        "CozyCode tools" | "Tool definitions" | "Tool calls" => format!("```json\n{source}\n```"),
        "Conversation" => source
            .trim_start_matches("Conversation history for context:\n")
            .trim_end_matches("Current request:")
            .lines()
            .map(|line| {
                if let Some(words) = line.strip_prefix("user: ") {
                    format!("\n**You**\n\n{words}")
                } else if let Some(words) = line.strip_prefix("assistant: ") {
                    format!("\n**Assistant**\n\n{words}")
                } else {
                    line.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        "Environment" | "Actions" | "Recent commands" | "Tasks" | "Shared memory" => {
            source.lines().collect::<Vec<_>>().join("  \n")
        }
        "Skill overview" | "MCP overview" | "Action overview" => {
            if let Some((title, list)) = source.split_once(": ") {
                format!(
                    "**{title}**\n\n{}",
                    list.split(", ")
                        .map(|word| format!("- `{word}`"))
                        .collect::<Vec<_>>()
                        .join("\n")
                )
            } else {
                source.to_owned()
            }
        }
        _ => source.to_owned(),
    }
}

impl Section {
    fn boundary(&self, page: usize) -> usize {
        let body = &self.item.body;
        let end = body.floor_char_boundary(page.saturating_mul(TEXT));
        if end == body.len() {
            return end;
        }
        let start = body.ceil_char_boundary(end.saturating_sub(1024));
        let tail = body.get(start..end).unwrap_or_default();
        tail.rfind("\n\n")
            .or_else(|| tail.rfind('\n'))
            .map_or(end, |at| start.saturating_add(at).saturating_add(1))
    }

    pub(super) fn locate(&self, query: &str) -> usize {
        if query.is_empty() {
            return 0;
        }
        let found = self
            .item
            .body
            .to_lowercase()
            .find(query)
            .unwrap_or_default();
        let page = found / TEXT;
        page.saturating_add(usize::from(found >= self.boundary(page.saturating_add(1))))
    }

    pub(super) fn translate(&self, page: usize, from: Mode, to: Mode) -> usize {
        let token = |mode| mode == Mode::Tokens;
        if token(from) == token(to) {
            return page;
        }
        let bpe = o200k_base_singleton();
        if token(to) {
            let prefix = self
                .item
                .body
                .get(..self.boundary(page))
                .unwrap_or_default();
            return bpe.encode_ordinary(prefix).len() / TOKENS;
        }
        let end = page.saturating_mul(TOKENS).min(self.ids.len());
        let byte = bpe
            .decode_bytes(self.ids.get(..end).unwrap_or_default())
            .map_or(0, |s| s.len());
        let at = byte / TEXT;
        at.saturating_add(usize::from(byte >= self.boundary(at.saturating_add(1))))
    }

    pub(super) fn page(&self, mode: Mode, index: usize) -> (String, usize, usize) {
        let tokens = mode == Mode::Tokens;
        let pages = if tokens {
            self.ids.len().div_ceil(TOKENS)
        } else {
            self.item.body.len().div_ceil(TEXT)
        }
        .max(1);
        let page = index.min(pages.saturating_sub(1));
        if tokens {
            let lines = self
                .ids
                .iter()
                .skip(page.saturating_mul(TOKENS))
                .take(TOKENS)
                .map(|&id| {
                    let bytes = o200k_base_singleton()
                        .decode_bytes(&[id])
                        .unwrap_or_default();
                    let piece = std::str::from_utf8(&bytes)
                        .map_or_else(|_| format!("{bytes:02x?}"), |s| format!("{s:?}"));
                    format!("{id:>6}    {piece}")
                })
                .collect::<Vec<_>>();
            return (lines.join("\n"), page, pages);
        }
        let range = self.boundary(page)..self.boundary(page.saturating_add(1));
        let body = self.item.body.get(range).unwrap_or_default();
        (
            if mode == Mode::Read {
                markdown(&self.item.name, body)
            } else {
                body.to_owned()
            },
            page,
            pages,
        )
    }
}

impl Studio {
    fn reader_actions(&self, page: usize, pages: usize) -> El {
        let c = self.data.colors;
        let state = &self.insight;
        let mut tabs = segments("text-mode", c);
        for (mode, label) in [
            (Mode::Read, "Read"),
            (Mode::Raw, "Raw"),
            (Mode::Tokens, "Token IDs"),
        ] {
            tabs = tabs.child(segment(
                format!("input-{label}"),
                label,
                mode == state.mode,
                c,
                act(Input::Mode(mode)),
            ));
        }

        let mut actions = row().center_y().gap(6.).child(tabs);
        if pages > 1 {
            actions = actions
                .child(
                    small(
                        "input-prev",
                        "Previous",
                        Icon::Back,
                        c,
                        act(Input::Page(page.saturating_sub(1))),
                    )
                    .disabled(page == 0),
                )
                .child(
                    text(format!("{} / {pages}", page.saturating_add(1)))
                        .font(CAPTION)
                        .color(c.muted),
                )
                .child(
                    small(
                        "input-next",
                        "Next",
                        Icon::Forward,
                        c,
                        act(Input::Page(page.saturating_add(1))),
                    )
                    .disabled(page.saturating_add(1) >= pages),
                );
        }
        actions
    }

    pub(super) fn input_detail(&self, item: &Section) -> El {
        let c = self.data.colors;
        let state = &self.insight;
        let (words, page, pages) = item.page(state.mode, state.page);
        let actions = self.reader_actions(page, pages);
        let detail = match state.mode {
            Mode::Read => Markdown::new(&words)
                .selectable(true)
                .wrap_code(true)
                .render(&self.prose_style()),
            Mode::Raw | Mode::Tokens => text(words)
                .font(CODE)
                .color(c.text)
                .wrap_anywhere()
                .selectable(true),
        };
        let caption = if state.mode == Mode::Tokens {
            "o200k_base  ·  Token ID and decoded text  ·  Partial UTF-8 shown in hex".to_owned()
        } else {
            item.description()
        };
        col().grow(1.).min_h(0.).gap(10.).child(actions).child(
            crate::controls::scroll(format!("input-content-{:?}-{page}", state.mode))
                .gap(14.)
                .px(10.)
                .py(6.)
                .child(
                    text(caption)
                        .font(LABEL)
                        .color(c.muted)
                        .wrap_anywhere()
                        .selectable(true),
                )
                .child(detail),
        )
    }
}
