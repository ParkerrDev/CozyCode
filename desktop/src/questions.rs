//! One draft per ticket. Inspecting an example never selects or submits it.
use crate::{
    Action, Pane, Studio,
    controls::{CAPTION, Icon, LABEL, TITLE, button, primary},
    pictures::{self, Source, media},
    settings::rows::outline,
};
use omarchycode::questions::{Answer, OptionCard, Question, Record};
use rune::{El, ScrollSpec, SurfaceFit, TextEdit, Tx, col, el, row, text, text_input};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub struct State {
    drafts: BTreeMap<String, Draft>,
    expanded: BTreeSet<String>,
}

#[derive(Default)]
struct Draft {
    picks: BTreeSet<usize>,
    note: TextEdit,
}

#[derive(Clone)]
pub enum Input {
    Pick(String, usize),
    Submit(String, bool),
    Review(String),
    Preview(Gallery, usize),
}

#[derive(Clone)]
pub struct Gallery {
    ticket: String,
    items: Vec<(usize, Source)>,
}

impl Gallery {
    fn new(ticket: &str, q: &Question) -> Self {
        let items = q
            .options
            .iter()
            .enumerate()
            .filter_map(|(i, o)| {
                Some((i, Source::Local(media::resolve(o.media.as_deref()?, None)?)))
            })
            .collect();
        Self {
            ticket: ticket.to_owned(),
            items,
        }
    }
}

fn act(input: Input) -> Action {
    Action::Question(input)
}

impl Studio {
    fn pending_question(&self, key: &str) -> Option<(i64, Question)> {
        self.panes().find_map(|pane| {
            let id = pane.target.thread?;
            let p = self.waiting_on(id)?;
            (p.ticket == key && self.origin(id).is_none()).then_some(())?;
            Some((id, p.question()?))
        })
    }

    pub fn question_input(&mut self, input: Input, tx: &mut Tx) {
        match input {
            Input::Pick(key, index) => {
                let Some((_, q)) = self.pending_question(&key) else {
                    return;
                };
                let draft = self.questions.drafts.entry(key).or_default();
                if !draft.picks.remove(&index) {
                    if !q.multiple {
                        draft.picks.clear();
                    }
                    draft.picks.insert(index);
                }
            }
            Input::Submit(key, skip) => {
                let Some((id, _)) = self.pending_question(&key) else {
                    return;
                };
                let mut answer = Answer {
                    skipped: skip,
                    ..Answer::default()
                };
                if !skip && let Some(draft) = self.questions.drafts.get(&key) {
                    answer.selected.clone_from(&draft.picks);
                    draft.note.text.trim().clone_into(&mut answer.text);
                }
                self.write(crate::Change::Answer(id, key, answer));
            }
            Input::Review(key) => {
                if !self.questions.expanded.remove(&key) {
                    self.questions.expanded.insert(key);
                }
            }
            Input::Preview(gallery, at) => {
                let group = gallery.items.iter().map(|(_, s)| s.clone()).collect();
                self.picture_input(pictures::Input::Open(group, at), tx);
                self.pictures.gallery(gallery);
            }
        }
    }

    pub fn clear_questions(&mut self) {
        self.questions.drafts.retain(|key, _| {
            self.jobs
                .values()
                .any(|j| j.permission.as_ref().is_some_and(|p| p.ticket == *key))
        });
    }

    pub fn gallery_pick(&self, gallery: &Gallery, at: usize) -> Option<El> {
        let (_, q) = self.pending_question(&gallery.ticket)?;
        let (index, _) = gallery.items.get(at)?;
        let option = q.options.get(*index)?;
        let picked = self
            .questions
            .drafts
            .get(&gallery.ticket)
            .is_some_and(|d| d.picks.contains(index));
        let label = if picked { "Selected" } else { "Select" };
        let action = act(Input::Pick(gallery.ticket.clone(), *index));
        let c = self.data.colors;
        Some(
            outline("gallery-select", label, c, action)
                .help(option.label.clone())
                .fill(if picked { c.tint } else { c.surface }),
        )
    }

    /// Reserve the limited preview cache for pending choices before older replies.
    pub fn reserve_choices(&self) {
        for id in self.panes().filter_map(|pane| pane.target.thread) {
            if self.origin(id).is_none()
                && let Some(q) = self
                    .waiting_on(id)
                    .and_then(omarchycode::Permission::question)
            {
                for o in q.options {
                    if let Some(path) = o.media.as_deref().and_then(|p| media::resolve(p, None)) {
                        let _preview = self.pictures.preview(&path);
                    }
                }
            }
        }
    }

    pub fn pending_card(&self, pane: &Pane) -> Option<El> {
        let id = pane.target.thread?;
        let p = self.waiting_on(id)?;
        let Some(q) = p.question() else {
            return Some(self.decisions(id, p));
        };
        let c = self.data.colors;
        if self.origin(id).is_some() {
            return Some(
                text("Answer on the computer running this thread")
                    .font(LABEL)
                    .color(c.muted),
            );
        }
        let key = &p.ticket;
        let blank = Draft::default();
        let draft = self.questions.drafts.get(key).unwrap_or(&blank);
        let head = self.question_heading(&q);
        let gallery = Gallery::new(key, &q);
        let list =
            col()
                .key(format!("options-{key}"))
                .w_full()
                .gap(6.)
                .max_h(
                    self.stages
                        .get(&pane.number)
                        .map_or(285., |h| (h * 0.40).clamp(105., 285.)),
                )
                .scroll(ScrollSpec::default())
                .child(
                    text(q.question.clone())
                        .font(TITLE)
                        .color(c.text)
                        .wrap_anywhere(),
                )
                .children(q.options.iter().enumerate().map(|(i, o)| {
                    self.option_card(&gallery, (i, o), draft.picks.contains(&i), true)
                }));
        Some(
            col()
                .key(format!("ask-{key}"))
                .w_full()
                .max_w(self.column_width())
                .padding(12.)
                .gap(9.)
                .radius(c.round(14.))
                .fill(c.surface)
                .border(1., c.edge)
                .child(head)
                .child(list)
                .child(self.answer_bar(key, draft)),
        )
    }

    fn answer_bar(&self, key: &str, draft: &Draft) -> El {
        let c = self.data.colors;
        let ticket = key.to_owned();
        let submit = act(Input::Submit(key.to_owned(), false));
        let disabled = draft.picks.is_empty() && draft.note.text.trim().is_empty();
        let field = text_input(&draft.note, LABEL)
            .on_submit(move |s: &mut Self, tx| {
                if !disabled {
                    s.act(submit.clone(), tx);
                }
            })
            .key(format!("answer-{key}"))
            .single_line()
            .label("Your answer")
            .placeholder("Type an answer or add a note", c.muted)
            .color(c.text)
            .min_w(0.)
            .grow(1.)
            .on_edit(move |s: &mut Self| {
                &mut s.questions.drafts.entry(ticket.clone()).or_default().note
            });
        let send = act(Input::Submit(key.to_owned(), false));
        let skip = act(Input::Submit(key.to_owned(), true));
        row()
            .w_full()
            .center_y()
            .gap(6.)
            .flex_wrap()
            .child(
                row()
                    .h(34.)
                    .grow(1.)
                    .min_w(105.)
                    .px(9.)
                    .center_y()
                    .radius(c.round(8.))
                    .border(1., c.line)
                    .child(field),
            )
            .child(
                button(format!("skip-{key}"), "Skip", c, skip)
                    .child(text("Skip").font(LABEL).color(c.muted)),
            )
            .child(primary(format!("send-{key}"), "Send answer", c, send).disabled(disabled))
    }

    fn option_card(
        &self,
        gallery: &Gallery,
        (i, o): (usize, &OptionCard),
        picked: bool,
        live: bool,
    ) -> El {
        let c = self.data.colors;
        let color = if picked { c.accent } else { c.line };
        let mut mark = el()
            .fill(if picked { c.accent } else { c.background })
            .w(17.)
            .h(17.)
            .center()
            .border(1., color)
            .radius(c.round(5.));
        if picked {
            mark = mark.child(Icon::Check.draw(13., c.ink()));
        }
        let label = self.option_label(o);
        let mut select = row()
            .min_h(if o.media.is_some() { 72. } else { 40. })
            .grow(1.)
            .min_w(0.)
            .gap(9.)
            .center_y()
            .padding(9.)
            .child(mark)
            .child(label);
        if live {
            let ticket = gallery.ticket.clone();
            let action = act(Input::Pick(ticket.clone(), i));
            select = select
                .key(format!("pick-{ticket}-{i}"))
                .role("button")
                .label(format!(
                    "{}{}",
                    o.label,
                    if picked { ", selected" } else { "" }
                ))
                .focusable(true)
                .hover(c.text.alpha(0.05))
                .on_press(move |s: &mut Self, tx: &mut Tx| s.act(action.clone(), tx));
        }
        row()
            .w_full()
            .center_y()
            .radius(c.round(9.))
            .border(1., color)
            .fill(if picked {
                c.accent.alpha(0.08)
            } else {
                c.background.alpha(0.32)
            })
            .children(self.example(gallery, i, &o.label))
            .child(select)
    }

    fn option_label(&self, o: &OptionCard) -> El {
        let c = self.data.colors;
        col()
            .grow(1.)
            .min_w(0.)
            .shrink()
            .child(
                text(o.label.clone())
                    .font(TITLE)
                    .color(c.text)
                    .wrap_anywhere(),
            )
            .children((!o.description.is_empty()).then(|| {
                text(o.description.clone())
                    .font(CAPTION)
                    .color(c.muted)
                    .wrap_anywhere()
            }))
    }

    fn example(&self, gallery: &Gallery, i: usize, label: &str) -> Option<El> {
        let (at, (_, Source::Local(path))) =
            gallery.items.iter().enumerate().find(|(_, v)| v.0 == i)?
        else {
            return None;
        };
        let c = self.data.colors;
        let action = act(Input::Preview(gallery.clone(), at));
        let mut tile = row()
            .w(128.)
            .h(65.)
            .center()
            .radius(c.round(6.))
            .fill(c.background)
            .key(format!("preview-{}-{i}", gallery.ticket))
            .focusable(true)
            .role("button")
            .label(format!("Preview {label}"))
            .help(format!("Preview {label}"))
            .on_press(move |s: &mut Self, tx: &mut Tx| s.act(action.clone(), tx));
        if let Some(image) = self.pictures.preview(path) {
            tile = tile.pixels_fit(image.pixels(), SurfaceFit::Fit);
        } else {
            tile = tile.child(Icon::Expand.draw(18., c.muted));
        }
        if media::video(path) {
            tile = tile.child(
                el().padding(4.)
                    .radius(12.)
                    .fill(c.surface)
                    .child(Icon::Play.draw(15., c.text)),
            );
        }
        Some(el().padding(5.).child(tile))
    }
}

impl Studio {
    fn answer_heading(&self, key: &str, record: &Record) -> El {
        let c = self.data.colors;
        let q = &record.question;
        let a = &record.answer;
        let open = self.questions.expanded.contains(key);
        let status = if q.approval {
            a.text.as_str()
        } else if a.skipped {
            "Skipped"
        } else {
            "Answered"
        };
        let icon = match status {
            "Denied" => Icon::X,
            "Skipped" => Icon::Forward,
            _ => Icon::Check,
        };
        let mut head = row()
            .w_full()
            .gap(6.)
            .center_y()
            .child(icon.draw(15., c.signal))
            .child(text(status.to_owned()).font(CAPTION).color(c.muted))
            .child(el().grow(1.));
        if !q.options.is_empty() {
            let label = if open {
                "Hide choices".to_owned()
            } else {
                format!("All choices ({})", q.options.len())
            };
            head = head.child(
                button(
                    format!("review-{key}"),
                    label.clone(),
                    c,
                    act(Input::Review(key.to_owned())),
                )
                .h(24.)
                .child(text(label).font(CAPTION).color(c.muted))
                .child(crate::controls::turning(open, 14., c.muted)),
            );
        }
        head
    }

    pub fn answer_card(&self, key: &str, record: &Record) -> El {
        let c = self.data.colors;
        let q = &record.question;
        let a = &record.answer;
        let open = self.questions.expanded.contains(key);
        let head = self.answer_heading(key, record);
        let mut card = col()
            .key(format!("decision-{key}"))
            .w_full()
            .max_w(self.column_width())
            .gap(6.)
            .padding(12.)
            .radius(c.round(12.))
            .fill(c.surface)
            .border(1., c.line)
            .child(head)
            .child(
                text(q.question.clone())
                    .font(TITLE)
                    .color(c.text)
                    .wrap_anywhere(),
            );
        let gallery = Gallery::new(key, q);
        if open {
            card =
                card.children(q.options.iter().enumerate().map(|(i, o)| {
                    self.option_card(&gallery, (i, o), a.selected.contains(&i), false)
                }));
        } else if !a.selected.is_empty() {
            card = card.child(self.chosen(&gallery, record));
        }
        if !q.approval && !a.text.is_empty() {
            card = card.child(
                text(a.text.clone())
                    .font(LABEL)
                    .color(c.text)
                    .wrap_anywhere(),
            );
        }
        card
    }

    fn chosen(&self, gallery: &Gallery, record: &Record) -> El {
        let c = self.data.colors;
        let picks = record.answer.selected.iter().filter_map(|&i| {
            let o = record.question.options.get(i)?;
            Some(
                row()
                    .center_y()
                    .gap(6.)
                    .px(8.)
                    .py(4.)
                    .radius(c.round(8.))
                    .fill(c.signal.alpha(0.09))
                    .children(self.example(gallery, i, &o.label))
                    .child(Icon::Check.draw(14., c.signal))
                    .child(
                        text(o.label.clone())
                            .font(LABEL)
                            .color(c.text)
                            .shrink()
                            .wrap_anywhere(),
                    ),
            )
        });
        row().w_full().gap(6.).flex_wrap().children(picks)
    }
}

impl Studio {
    fn question_heading(&self, q: &Question) -> El {
        let c = self.data.colors;
        let hint = match (q.options.is_empty(), q.multiple) {
            (true, _) => "Your answer",
            (_, true) => "Choose one or more",
            _ => "Choose one",
        };
        row()
            .gap(7.)
            .center_y()
            .child(Icon::Talk.draw(16., c.signal))
            .child(text(hint).font(CAPTION).color(c.muted))
    }
}
