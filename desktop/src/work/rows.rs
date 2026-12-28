//! Rows of the conversation's work log: one quiet line per tool call, runs of
//! the same kind folded into one, and what was asked and answered below it.
use super::words::{Sort, summary};
use crate::{
    Action, Studio,
    controls::{CAPTION, CODE, Icon, LABEL, button, turning},
    find::Marks,
    pictures::Source,
    threads::Tone,
};
use omarchycode::{Tool, ToolState};
use rune::{El, ScrollSpec, col, el, row, text};

/// Rows one opened group shows.
const MOST: usize = 512;

fn duration(ms: u32) -> String {
    match ms {
        0 => "<1 ms".to_owned(),
        1..1000 => format!("{ms} ms"),
        1000..60000 => format!("{}.{:01}s", ms / 1000, ms % 1000 / 100),
        _ => super::view::time(u64::from(ms) / 1000),
    }
}

/// How far a call went, when it did not simply finish.
fn trouble(tool: &Tool) -> Option<String> {
    let exit = tool
        .detail
        .rsplit(" · ")
        .next()
        .and_then(|last| last.strip_prefix("Exit "))
        .filter(|code| *code != "0");
    match (tool.state, exit) {
        (ToolState::Failed, Some(code)) => Some(format!("exit {code}")),
        (ToolState::Failed, None) => Some("failed".into()),
        (ToolState::Declined, _) => Some("declined".into()),
        (ToolState::Interrupted, _) => Some("interrupted".into()),
        _ => None,
    }
}

fn state(tool: &Tool) -> &'static str {
    match tool.state {
        ToolState::Running => "Running",
        ToolState::Completed => "Completed",
        ToolState::Failed => "Failed",
        ToolState::Declined => "Declined",
        ToolState::Interrupted => "Interrupted",
    }
}

impl Studio {
    /// A 24 px line with an icon. With `fold`, it opens and closes on click.
    pub(crate) fn log_row(
        &self,
        key: String,
        (icon, label): (Icon, &str),
        fold: bool,
        words: El,
    ) -> El {
        let c = self.data.colors;
        let glyph = row()
            .w(24.)
            .h(24.)
            .center()
            .child(icon.draw(16., c.muted.alpha(0.7)));
        let base = if fold {
            let open = self.work.folds.contains(&key);
            button(key.clone(), label.to_owned(), c, Action::WorkRow(key))
                .expanded(open)
                .hover(c.text.alpha(0.))
                .child(glyph)
                .child(words)
                .hover_group()
                .child(turning(open, 12., c.muted).group_opacity(if open { 1. } else { 0. }, 1.))
        } else {
            row()
                .key(key)
                .label(label.to_owned())
                .center_y()
                .child(glyph)
                .child(words)
        };
        base.help(label.to_owned())
            .min_w(0.)
            .shrink()
            .h(24.)
            .px(0.)
            .gap(6.)
    }

    /// What a call was about and how it went, and the same for a reader.
    fn call_words(&self, sort: Sort, tool: &Tool) -> (El, String) {
        let c = self.data.colors;
        let (verb, object) = sort.words(tool);
        let elapsed = tool.elapsed_ms.map(duration);
        let trouble = trouble(tool);
        let accessible = format!(
            "{verb} {object}, {} {}",
            state(tool),
            elapsed.as_deref().unwrap_or_default()
        );
        let mut words = row()
            .center_y()
            .gap(6.)
            .min_w(0.)
            .shrink()
            .child(text(verb).font(LABEL).color(c.muted));
        if !object.is_empty() {
            words = words.child(line(object, c.text));
        }
        if let Some((added, removed)) = tool.body.lines {
            words = words.child(self.line_counts(added, removed));
        }
        if let Some(trouble) = trouble {
            words = words.child(text(trouble).font(CAPTION).color(c.error));
        }
        if tool.state == ToolState::Running {
            words = words.child(el().w(5.).h(5.).radius(3.).fill(c.signal));
        }
        if let Some(elapsed) = elapsed {
            words = words.child(text(elapsed).font(CAPTION).color(c.muted));
        }
        (words, accessible)
    }

    fn call_row(&self, thread: i64, key: &str, tool: &Tool, gallery: &[Source]) -> El {
        let sort = Sort::of(&tool.name);
        let (words, accessible) = self.call_words(sort, tool);
        let body = &tool.body;
        let images = self.tool_images(thread, tool);
        let file = matches!(sort, Sort::Read | Sort::Edit | Sort::Create | Sort::Delete)
            && !body.input.is_empty()
            && images.is_empty();
        let more = file
            || !images.is_empty()
            || !body.output.is_empty()
            || body.input.len() > 80
            || body.input.contains('\n');
        let icon = if images.is_empty() {
            sort.icon()
        } else {
            Icon::Eye
        };
        let head = row().w_full().min_w(0.).child(self.log_row(
            key.to_owned(),
            (icon, &accessible),
            more,
            words,
        ));
        if !more || !self.work.folds.contains(key) {
            return head;
        }
        let mut block = col().w_full().min_w(0.).gap(4.).child(head);
        if !images.is_empty() {
            let gallery = if gallery.is_empty() { &images } else { gallery };
            block = block.child(self.image_strip(key, &images, gallery, false));
            if body.output.is_empty() {
                return block;
            }
        }
        if file || body.lines.is_some() {
            return block.child(self.file_details(thread, key, sort, tool));
        }
        block.child(self.call_body(key, sort, tool))
    }

    pub(super) fn line_counts(&self, added: u32, removed: u32) -> El {
        let c = self.data.colors;
        row()
            .gap(4.)
            .child(
                text(format!("+{added}"))
                    .font(CAPTION)
                    .color(Tone::Success.ink(c)),
            )
            .child(text(format!("-{removed}")).font(CAPTION).color(c.error))
    }

    /// The command or arguments, then the output or the changed lines.
    fn call_body(&self, key: &str, sort: Sort, tool: &Tool) -> El {
        let c = self.data.colors;
        let body = &tool.body;
        let mut block = self.detail_box(key);
        if !body.input.is_empty() {
            let input = if sort == Sort::Run {
                format!("$ {}", body.input)
            } else {
                body.input.clone()
            };
            block = block.child(text(input).font(CODE).color(c.text).wrap_anywhere());
        }
        if !body.output.is_empty() {
            let output = text(body.output.clone()).font(CODE).color(c.muted);
            block = block.child(output.selectable(true).wrap_anywhere());
        }
        block
    }

    /// The bordered block below an opened line.
    pub(crate) fn detail_box(&self, key: &str) -> El {
        let c = self.data.colors;
        col()
            .key(format!("{key}-body"))
            .w_full()
            .min_w(0.)
            .max_h(384.)
            .scroll(ScrollSpec::default())
            .gap(2.)
            .px(12.)
            .py(8.)
            .fill(c.rail)
            .radius(c.round(8.))
            .border(1., c.line)
    }

    /// A turn's messages and calls in the order they came. What one message
    /// led to stands below it, folded into a line.
    pub(super) fn sequence(&self, thread: i64, key: &str, lines: &[Tool], calls: bool) -> El {
        let mut list = col().key(key.to_owned()).w_full().min_w(0.).gap(10.);
        let mut first = 0_usize;
        let said = |tool: &Tool| tool.name == omarchycode::NOTE;
        for run in lines.chunk_by(|a, b| !said(a) && !said(b)).take(4096) {
            match run {
                [note] if said(note) => {
                    let words = if note.body.output.is_empty() {
                        &note.detail
                    } else {
                        &note.body.output
                    };
                    let body = self.prose(Some(thread), words, false, Marks::default());
                    list = list.child(body.key(format!("{key}-said-{first}")));
                }
                _ if calls => list = list.child(self.calls(thread, (key, first), run, false)),
                _ => (),
            }
            first = first.saturating_add(run.len());
        }
        list
    }

    /// The calls between two messages. `now` says the agent is at them: then
    /// the line names the one that runs, and otherwise what they were.
    pub(super) fn calls(
        &self,
        thread: i64,
        (key, first): (&str, usize),
        run: &[Tool],
        now: bool,
    ) -> El {
        let row_key = |(at, tool): (usize, &Tool)| {
            let index = tool.number.checked_sub(1);
            let index = index.and_then(|n| usize::try_from(n).ok());
            format!("{key}-{}", index.unwrap_or(first.saturating_add(at)))
        };
        let (Some(lead), Some(last)) = (run.first(), run.last()) else {
            return el();
        };
        if run.len() == 1 {
            return self.call_row(thread, &row_key((0, lead)), lead, &[]);
        }
        let group = format!("{}-group", row_key((0, lead)));
        let open = self.work.folds.contains(&group);
        let runs = run.iter().rev().find(|t| t.state == ToolState::Running);
        let head = match runs.filter(|_| now) {
            Some(tool) => self.now_row(group, tool),
            None => self.run_row(group, run, last.state.problem()),
        };
        let gap = self.live.size("activity_gap");
        let mut block = col().w_full().min_w(0.).gap(gap).child(head);
        if open {
            let skip = run.len().saturating_sub(MOST);
            let mut rows = col()
                .w_full()
                .min_w(0.)
                .pl(self.live.size("activity_indent"))
                .gap(gap);
            if skip > 0 {
                let note = format!("Latest {MOST} calls");
                let color = self.data.colors.muted;
                rows = rows.child(text(note).font(CAPTION).color(color));
            }
            let gallery = self.group_images(thread, run);
            if gallery.len() > 1 {
                rows = rows.child(self.image_strip(
                    &format!("{key}-{first}-strip"),
                    &gallery,
                    &gallery,
                    true,
                ));
            }
            let shown = run.iter().enumerate().skip(skip);
            let shown =
                shown.map(|(at, tool)| self.call_row(thread, &row_key((at, tool)), tool, &gallery));
            block = block.child(rows.children(shown));
        }
        block
    }

    /// The line of a group while one of its calls runs.
    fn now_row(&self, key: String, tool: &Tool) -> El {
        let sort = Sort::of(&tool.name);
        let (words, label) = self.call_words(sort, tool);
        row()
            .w_full()
            .min_w(0.)
            .child(self.log_row(key, (sort.icon(), &label), true, words))
    }

    fn run_row(&self, key: String, run: &[Tool], failed: bool) -> El {
        let c = self.data.colors;
        let (icon, label) = summary(run);
        let words = row()
            .center_y()
            .gap(6.)
            .min_w(0.)
            .shrink()
            .child(line(label.clone(), c.muted));
        let sum = run.iter().filter_map(|t| t.body.lines).fold(
            None,
            |sum: Option<(u32, u32)>, (added, removed)| {
                let (a, r) = sum.unwrap_or_default();
                Some((a.saturating_add(added), r.saturating_add(removed)))
            },
        );
        let mut words = words.children(sum.map(|(a, r)| self.line_counts(a, r)));
        if failed {
            words = words.child(text("failed").font(CAPTION).color(c.error));
        }
        row()
            .w_full()
            .min_w(0.)
            .child(self.log_row(key, (icon, &label), true, words))
    }
}

fn line(words: String, color: rune::Color) -> El {
    let words = text(words).font(LABEL).color(color);
    words.min_w(0.).shrink().truncate()
}
