use crate::{
    Action, Pane, PaneAction, Panel, Studio,
    controls::{
        BODY, CAPTION, Icon, LABEL, button, named, queue_circle, send_circle, small, steaming_cup,
        stop_circle, tool, tool_frame,
    },
    keys::followup::Intent,
};
use rune::{
    Curve, Cx, Easing, Edge, El, Key, ScrollSpec, TextStyle, Transition, col, el, row, text,
    text_input,
};

use crate::find::{Marks, Row};
use crate::frame::{Frame, HEIGHT as TOOLBAR_HEIGHT};
use omarchycode::extensions::Place;
/// Prompt shortcuts in the order shown in the empty composer.
const PROMPT_HINT: &str = "Ask anything. @ files, $ skills, / commands, ! actions";
/// The start screen's heading, as T3 Code sets it.
const HEADING: TextStyle = TextStyle::new(30., 400.).tracking(-0.75);
/// Panes from this width on also show the fallback order.
const ROOMY: f32 = 515.;

/// What a conversation without a title is called.
pub const fn unsent(target: crate::Target) -> &'static str {
    if target.parent.is_some() {
        "Side chat"
    } else {
        "New thread"
    }
}

impl Studio {
    pub fn view(&self, cx: &mut Cx<Self>) -> El {
        let c = self.data.colors;
        let scale = self.options.now.scale();
        cx.zoom(scale);
        cx.set_titlebar(crate::frame::titlebar(scale));
        crate::clock::follow(cx.uses_24_hour_time());
        crate::clock::place(self.data.sidebar.offset);
        let (width, height) = cx.window_size();
        self.pictures.scale.set(cx.env().scale);
        self.observe_prompt_edges(cx);
        self.pictures.begin_media();
        self.reserve_choices();
        self.reserve_replies();
        self.holds.begin((width, height), scale);
        let frame = Frame::read(cx);
        self.pictures
            .animate_icons
            .set(!frame.reduced_motion && !self.effects.away && self.options.now.panel_ms > 0);
        let layout = self.workspace(width, height - frame.top, frame);
        frame
            .finish(self.with_part(self.with_selection(layout, cx), cx), c)
            .on_window_focus(Self::window_focused)
            .on_paste_content(Self::paste_anywhere)
    }

    /// The database may still be busy during an upgrade.
    fn no_store(&self, root: El) -> El {
        let c = self.data.colors;
        let pending = self.retry.is_some();
        let why = self
            .note
            .clone()
            .unwrap_or_else(|| "The workspace is unavailable.".into());
        let label = if pending { "Opening…" } else { "Retry" };
        root.center().padding(32.).child(
            col()
                .max_w(440.)
                .shrink()
                .gap(12.)
                .child(
                    text("Could not open CozyCode")
                        .font(crate::controls::TITLE)
                        .color(c.text),
                )
                .child(text(why).color(c.muted).font(BODY).wrap())
                .child(
                    row().child(
                        crate::controls::primary("retry-workspace", label, c, Action::Refresh)
                            .disabled(pending),
                    ),
                ),
        )
    }

    fn workspace(&self, width: f32, height: f32, frame: Frame) -> El {
        let c = self.data.colors;
        let mut root = row()
            .key("workspace")
            .w_full()
            .h_full()
            .pt(frame.top)
            .hover_motion_within(
                Curve::tween(0.09, Easing::EASE_OUT),
                Curve::tween(0.18, Easing::EASE_OUT),
            )
            .fill(c.canvas);
        if self.store.is_none() {
            return self.no_store(frame.band(root));
        }
        let settings = matches!(self.panel, Some(Panel::Settings | Panel::Welcome));
        let rail = !settings && self.sidebar && width >= 900.;
        if rail {
            root = root.child(
                self.paced(
                    self.sidebar(frame, self.rail_width(frame))
                        .key("project-sidebar"),
                    Transition::move_edge(Edge::Leading),
                ),
            );
        }
        let page = self.panel.filter(|p| !self.popup(*p));
        let available = width - if rail { self.rail_width(frame) } else { 0. };
        let side = self.side_panel(frame, available, page.is_none());
        let taken = side.as_ref().map_or(0., |_| self.splits.inspector());
        let tiled = page.is_none() && self.show_tiles(available - taken, height);
        self.finding.narrow.set(width < 900.);
        let (main, content_frame) = if tiled {
            let column = col().key("main").grow(1.).shrink().min_w(0.).h_full();
            (
                column
                    .pl(if rail { 0. } else { frame.leading })
                    .pr(frame.trailing),
                frame,
            )
        } else {
            self.window_header(width, rail, page, frame)
        };
        let bar = if tiled { 0. } else { TOOLBAR_HEIGHT };
        let content = if let Some(panel) = page {
            self.panel_view(panel, available, content_frame)
        } else {
            self.grid(available - taken, height - bar)
        };
        let layout = root.child(main.child(content)).children(side);
        let rows = rail || page == Some(Panel::Navigation);
        self.workspace_popups(
            layout,
            (width, height),
            rows,
            (width - available, frame.top + bar + 8.),
        )
    }

    fn workspace_popups(
        &self,
        layout: El,
        (width, height): (f32, f32),
        rows: bool,
        (left, top): (f32, f32),
    ) -> El {
        let popups = self
            .with_popup(layout, width, height)
            .children(self.stash_menu())
            .children(self.settings_menu())
            .children(self.update_card())
            .children(self.computers_menu())
            .children(self.models_menu().or_else(|| self.attach_menu()))
            .children(self.details_card())
            .children(self.suggest_menu())
            .children(self.goal_options())
            .children(self.usage_popup().filter(|_| rows))
            .children(self.notice_popup().filter(|_| rows))
            .children(self.tools_menu().filter(|_| rows));
        let popups = self.thread_popups(popups, rows, (width, height));
        self.with_pictures(self.with_chips(popups, width, height), width, height)
            .children(self.password_card(top).or_else(|| self.twofa_card(top)))
            .children(self.holds.finish())
            .children(self.cue_badges())
            .children(self.toast(left, top))
    }

    /// What just happened, over the page and any dialog. Nothing makes room
    /// for it, so it can come and go without moving what is being read.
    fn toast(&self, left: f32, top: f32) -> Option<El> {
        let note = self.note.clone()?;
        let c = self.data.colors;
        let card = c
            .popover(row().key("notice").max_w(560.).shrink().min_w(0.))
            .center_y()
            .gap(8.)
            .pl(14.)
            .pr(6.)
            .py(6.)
            .child(
                text(note)
                    .font(LABEL)
                    .color(c.text)
                    .wrap()
                    .shrink()
                    .min_w(0.),
            )
            .child(small("clear", "Dismiss", Icon::X, c, Action::Clear));
        Some(
            row()
                .key("notice-place")
                .pin(Some(left), Some(top), Some(0.), None)
                .px(16.)
                .center()
                .child(self.paced(card, Transition::move_edge(Edge::Top))),
        )
    }

    fn window_header(
        &self,
        width: f32,
        rail: bool,
        page: Option<Panel>,
        frame: Frame,
    ) -> (El, Frame) {
        let mut main = col().key("main").grow(1.).shrink().min_w(0.).h_full();
        let mut content_frame = frame;
        if page.is_none() {
            main = main.child(self.toolbar(width, frame));
        } else if page == Some(Panel::Welcome) {
            main = main.child(self.welcome_header(frame));
        } else if frame.custom && !rail && page != Some(Panel::Settings) {
            main = main.child(frame.page_bar(self.data.colors));
            content_frame.leading = 0.;
            content_frame.trailing = 0.;
        }
        (main, content_frame)
    }

    pub fn blank_draft(&self, pane: &Pane) -> bool {
        let Some(id) = pane.target.thread else {
            return true;
        };
        self.thread(id)
            .is_some_and(|t| t.status == "idle" && t.title == "New thread")
            && self.unsent(pane)
    }

    /// Whether nothing was sent in a pane yet, whatever its thread is called.
    pub fn unsent(&self, pane: &Pane) -> bool {
        let Some(id) = pane.target.thread else {
            return true;
        };
        self.thread(id).is_some_and(|t| t.parent.is_none())
            && self
                .data
                .histories
                .get(&id)
                .is_some_and(|h| h.messages.is_empty() && h.before.is_none() && h.story.is_empty())
            && !self.jobs.contains_key(&id)
            && pane.queue.is_empty()
            && !self.reports.contains_key(&id)
    }

    pub fn pane_view(&self, pane: &Pane, multiple: bool) -> El {
        let c = self.data.colors;
        let number = pane.number;
        let active = number == self.active.number;
        let mut body = col()
            .key(format!("pane-{number}"))
            .w(0.)
            .min_w(0.)
            .shrink()
            .h_full()
            .on_background_press(move |s: &mut Self, tx: &mut rune::Tx| s.focus_pane(number, tx))
            .on_any_press(move |s: &mut Self, _, p, _| {
                if p.x >= 0. && p.y >= 0. && p.x < p.w && p.y < p.h {
                    s.activate(number);
                }
            });
        if multiple {
            body = body.radius(c.soft(15.)).border(
                1.,
                if active {
                    c.signal.alpha(0.44)
                } else {
                    c.line.alpha(0.72)
                },
            );
        }
        if multiple || !self.others.is_empty() {
            body = body.child(self.pane_header(pane, multiple));
        }
        self.landing(pane, self.pane_inside(pane, multiple, body))
    }

    /// Everything in a pane below its title.
    fn pane_inside(&self, pane: &Pane, multiple: bool, mut body: El) -> El {
        let number = pane.number;
        let blank = self.blank_draft(pane);
        let timeline = if let Some(id) = pane.target.thread.filter(|_| !blank) {
            self.history(pane, id)
        } else {
            self.welcome(pane, multiple).key("welcome")
        };
        if self.is_tall(pane) {
            return body.child(self.composer(pane, multiple));
        }
        if !multiple && blank {
            return body.child(self.beside_tasks(pane, self.draft_page(pane, timeline)));
        }
        if number == self.active.number && self.find.open_in(pane.target.thread) {
            body = body.child(self.thread_find_bar());
        }
        if blank || pane.target.thread.is_none() {
            return body.child(timeline).child(self.composer(pane, multiple));
        }
        let stage = col()
            .key(format!("pane-{number}/stage"))
            .on_layout_tx(move |s: &mut Self, [_, _, w, h], tx| {
                let lane = (w - 2. * s.live.size("chat_padding")).min(s.column_width());
                let changed = s
                    .pane(number)
                    .and_then(|p| p.target.thread)
                    .is_some_and(|id| {
                        let side = &mut s.reading.entry(id).or_default().side_actions;
                        std::mem::replace(side, lane >= 592.) != *side
                    });
                let kept = s.stages.entry(number).or_default();
                if !changed && (*kept - h).abs() < 0.5 {
                    tx.live_only();
                } else {
                    *kept = h;
                }
            })
            .grow(1.)
            .min_h(0.)
            .w_full()
            .child(timeline)
            .child(self.dock(pane, multiple));
        body.child(self.beside_tasks(pane, stage))
    }

    /// A new thread: the welcome, the composer and what extensions add.
    fn draft_page(&self, pane: &Pane, welcome: El) -> El {
        let below = if pane.organizing() {
            text("Choose a model and send when ready. You can review every change before applying.")
                .font(LABEL)
                .color(self.data.colors.muted)
                .wrap()
        } else {
            let buttons = self.extension_buttons(Place::Home);
            col()
                .center()
                .gap(12.)
                .children(
                    (!buttons.is_empty())
                        .then(|| row().center().gap(7.).flex_wrap().children(buttons)),
                )
                .children(
                    self.extension_panels(Place::Home)
                        .map(|panels| col().w_full().max_w(560.).pt(10.).child(panels)),
                )
        };
        col()
            .key("draft")
            .grow(1.)
            .min_h(0.)
            .center()
            .gap(6.)
            .child(welcome)
            .child(self.composer(pane, false))
            .child(below)
    }

    /// The composer over the foot of the timeline, so messages pass behind
    /// its glass. The timeline keeps the dock's height clear below the last
    /// message.
    fn dock(&self, pane: &Pane, multiple: bool) -> El {
        let number = pane.number;
        let c = self.data.colors;
        let dock = self.composer(pane, multiple);
        // Messages fade out below the card rather than showing under it.
        let dock = if c.window == crate::theme::Window::Solid {
            dock.linear_gradient(
                std::f32::consts::PI,
                [
                    (0., c.background.alpha(0.)),
                    (0.55, c.background.alpha(0.)),
                    (1., c.background),
                ],
            )
        } else {
            dock
        };
        dock.key(format!("pane-{number}/dock"))
            .pin(Some(0.), None, Some(0.), Some(0.))
            .wheel_passes_below()
            .on_layout_tx(move |s: &mut Self, [_, _, _, h], tx| {
                let kept = s.docks.entry(number).or_default();
                if (*kept - h).abs() < 0.5 {
                    tx.live_only();
                } else {
                    *kept = h;
                }
            })
    }

    /// How much of a pane's foot the composer covers.
    pub fn dock_height(&self, number: u8) -> f32 {
        self.docks.get(&number).copied().unwrap_or(112.)
    }

    fn pane_header(&self, pane: &Pane, multiple: bool) -> El {
        let c = self.data.colors;
        let n = pane.number;
        let tone = self.project_tone(pane.target.project);
        let mut header = self
            .title_bar(pane)
            .radius(c.soft(if multiple { 11. } else { 8. }))
            .fill(tone.alpha(if c.dark() { 0.1 } else { 0.13 }));
        header = header.child(self.title_button(n, None));
        header = header.children(self.tasks_button(pane));
        if !self.others.is_empty() {
            let (label, icon) = if self.expanded {
                ("Restore panes", Icon::Restore)
            } else {
                ("Maximize", Icon::Expand)
            };
            header = header
                .child(self.popout_button(n))
                .child(small(
                    format!("pane-{n}/maximize"),
                    label,
                    icon,
                    c,
                    Action::InPane(n, PaneAction::Zoom),
                ))
                .child(small(
                    format!("pane-{n}/close"),
                    "Close pane",
                    Icon::X,
                    c,
                    Action::Close(n),
                ));
        }
        let header = if multiple {
            header.window_drag()
        } else {
            header
        };
        col().w_full().padding(4.).child(header)
    }

    fn title_bar(&self, pane: &Pane) -> El {
        let n = pane.number;
        let thread = pane.target.thread.and_then(|id| self.thread(id));
        let title = thread.map_or(unsent(pane.target), |t| self.display_title(t));
        row()
            .key(format!("pane-{n}/head"))
            .px(6.)
            .h(46.)
            .center_y()
            .gap(3.)
            .child(self.pane_title(pane, title))
            .child(self.status(pane))
            .child(el().w(4.))
    }

    fn status(&self, pane: &Pane) -> El {
        let c = self.data.colors;
        let thread = pane.target.thread.and_then(|id| self.thread(id));
        let running = pane
            .target
            .thread
            .is_some_and(|id| self.jobs.contains_key(&id));
        let status = if running {
            "running"
        } else {
            thread.map_or("new", |t| t.status.as_str())
        };
        let (state, color) = match status {
            "running" => ("Working", c.signal),
            "failed" => ("Failed", c.muted),
            "stopped" => ("Stopped", c.muted),
            "new" => ("Draft", c.muted),
            _ => ("Idle", c.muted),
        };
        text(state).font(CAPTION).color(color)
    }

    fn welcome(&self, pane: &Pane, multiple: bool) -> El {
        let c = self.data.colors;
        if multiple {
            // On another computer the project was chosen with it.
            let project = if self.is_away(pane) {
                text(self.project_name(pane.target.project).to_owned())
                    .font(BODY)
                    .color(c.text)
            } else {
                self.project_pick(pane)
            };
            return col()
                .grow(1.)
                .min_h(0.)
                .center()
                .gap(8.)
                .child(self.target_mark(pane.target, 30.))
                .child(project);
        }
        if pane.organizing() {
            return col()
                .center()
                .gap(14.)
                .child(Icon::Organize.draw(40., c.signal))
                .child(text("Organize threads").font(HEADING).color(c.text));
        }
        let title = if pane.target.parent.is_some() {
            "Ask a side question"
        } else {
            "What should we work on?"
        };
        col()
            .center()
            .gap(15.)
            .child(
                steaming_cup(
                    "new-thread-steam",
                    46.,
                    c.dark(),
                    self.pictures.animate_icons.get(),
                )
                .label_static("CozyCode"),
            )
            .child(text(title).font(HEADING).color(c.text))
            .children(
                (pane.target == crate::Target::blank(pane.target.project))
                    .then(|| self.project_pick(pane)),
            )
    }

    /// What extensions show over the prompt that is in use.
    fn prompt_panels(&self, pane: &Pane) -> Option<El> {
        if pane.number != self.active.number {
            return None;
        }
        let panels = self.extension_panels(Place::Prompt)?;
        Some(panels.max_w(self.column_width()).px(8.))
    }

    /// Names a file in the prompt without attaching a copy of it.
    pub fn choose_path(&self, tx: &mut rune::Tx) {
        let (n, target) = (self.active.number, self.active.target);
        tx.open_file(
            rune::FileDialogOptions::default(),
            move |s: &mut Self, result, tx| match result {
                Ok(Some(path)) => {
                    if s.active.number != n || s.active.target != target || s.panel.is_some() {
                        s.note = Some("Conversation changed. Choose the file again.".into());
                        return;
                    }
                    if !s.name_path(n, &path, false) {
                        s.note = Some("This file path cannot be inserted as text.".into());
                        return;
                    }
                    s.draft_changed(tx);
                    s.focus_editor(tx);
                }
                Ok(None) => (),
                Err(error) => s.note = Some(error.to_string()),
            },
        );
    }

    fn page_bar(&self, id: i64, older: Option<i64>, reading: &crate::reading::Reading) -> El {
        let c = self.data.colors;
        let link = |key: &str, label: &str, before| {
            button(
                format!("{key}-{id}"),
                label,
                c,
                Action::ReadPage(id, before),
            )
            .child(text(label.to_owned()).font(CAPTION).color(c.muted))
        };
        let mut bar = row().w_full().px(10.).h(34.).center_y().gap(4.);
        if older.is_some() {
            bar = bar.child(link("more", "Older", older));
        }
        if reading.before.is_some() {
            bar = bar.child(el().grow(1.));
            if let Some(cursor) = reading.newer.back() {
                bar = bar.child(link("newer", "Newer", Some(*cursor)));
            }
            bar = bar.child(link("latest", "Latest", None));
        }
        bar
    }

    fn history(&self, pane: &Pane, id: i64) -> El {
        let c = self.data.colors;
        let Some(batch) = self.data.histories.get(&id) else {
            return el().grow(1.);
        };
        let reading = self.reading.get(&id).cloned().unwrap_or_default();
        if reading.before != batch.before {
            return el()
                .grow(1.)
                .center()
                .child(text("Loading messages…").font(LABEL).color(c.muted));
        }
        let messages = &batch.messages;
        let mut stream = col()
            .h(0.)
            .grow(1.)
            .min_h(0.)
            .shrink()
            .gap(self.live.size("message_gap"))
            .px(self.live.size("chat_padding"))
            .py(12.)
            .center_y();
        let job = self.jobs.get(&id);
        let busy = job.is_some() || self.thread(id).is_some_and(|t| t.status == "running");
        stream = stream.children(self.saved_rows(pane, id, batch, busy));
        if batch.before.is_none() {
            stream = stream.children(self.finishing_work(pane, id));
            if !busy {
                stream = self.collect_button(id, messages.last(), stream);
            }
        }
        if let Some(job) = job.filter(|_| batch.before.is_none()) {
            stream = self.live_messages(pane, job, messages.last(), stream);
        } else if busy
            && batch.before.is_none()
            && let Some(work) = self.outside_work(id)
        {
            stream = stream.child(work);
        }
        if let Some(report) = self.reports.get(&id).filter(|_| batch.before.is_none()) {
            stream = stream.child(self.knowledge_report(id, report));
        }
        if batch.before.is_none() {
            stream = stream.children(self.queued_rows(pane));
        }
        let stream = stream.child(self.dock_space(pane.number, id));
        let stream = self.with_minimap(pane.number, id, batch, reading.observe(id, stream));
        if batch.before.is_some() || batch.older.is_some() {
            col()
                .h(0.)
                .grow(1.)
                .w_full()
                .min_h(0.)
                .child(self.page_bar(id, batch.older, &reading))
                .child(stream)
        } else {
            stream
        }
    }

    /// Reserve the entire overlay plus the normal gap between rows.
    fn dock_space(&self, number: u8, id: i64) -> El {
        let clear = self.dock_height(number).ceil();
        el().key(format!("dock-space-{id}"))
            .w_full()
            .h(clear)
            .min_h(clear)
    }

    /// The page's messages with everything that happened around them.
    fn saved_rows(
        &self,
        pane: &Pane,
        id: i64,
        batch: &crate::worker::History,
        busy: bool,
    ) -> Vec<El> {
        let mut rows = Vec::new();
        rows.extend(self.story_start(id, &batch.messages, batch.older));
        if batch.older.is_none() {
            rows.extend(self.switches_after(id, 0));
        }
        let mut prompts = Vec::new();
        for message in batch.messages.iter().take(128) {
            let mut before = self.compaction_rows(id, message.id);
            before.extend(self.fresh_row(id, message.id));
            let mark = self
                .goal_mark(message)
                .or_else(|| self.task_mark_line(message));
            let plain = mark.is_none() && self.groups_prompt(batch, message);
            if !plain || !before.is_empty() {
                rows.extend(self.prompt_group(pane, id, &mut prompts, busy));
            }
            rows.extend(before);
            if plain {
                prompts.push(message);
            } else {
                let bubble = mark.unwrap_or_else(|| self.bubble(pane, message, busy));
                rows.push(Self::observe_message(id, message.id, bubble));
            }
            let mut after = Vec::new();
            if let Some(transfer) = batch.transfers.get(&message.id)
                && self.shows_handoff(transfer)
            {
                after.push(self.handoff_row(message.id, transfer));
            }
            after.extend(self.story_rows(id, Some(message.id)));
            after.extend(
                batch
                    .decisions
                    .iter()
                    .filter(|(prompt, _, _)| *prompt == message.id)
                    .map(|(_, ticket, record)| self.answer_card(ticket, record)),
            );
            after.extend(self.switches_after(id, message.id));
            if !after.is_empty() {
                rows.extend(self.prompt_group(pane, id, &mut prompts, busy));
                rows.extend(after);
            }
        }
        rows.extend(self.prompt_group(pane, id, &mut prompts, busy));
        rows
    }

    fn groups_prompt(
        &self,
        history: &crate::worker::History,
        message: &omarchycode::Message,
    ) -> bool {
        message.role == "user"
            && message.citations.is_empty()
            && message.attachments.is_empty()
            && self.inplace.is_none()
            && !message.edited
            && !message.can_redo
            && !history.versions.contains_key(&message.id)
            && self.model_switch_note(history, message).is_none()
    }

    /// Only adjacent prompts share the tighter inside corners and four point gap.
    fn prompt_group(
        &self,
        pane: &Pane,
        id: i64,
        prompts: &mut Vec<&omarchycode::Message>,
        busy: bool,
    ) -> Option<El> {
        let count = prompts.len();
        if count < 2 {
            let message = prompts.pop()?;
            return Some(Self::observe_message(
                id,
                message.id,
                self.bubble(pane, message, busy),
            ));
        }
        let c = self.data.colors;
        let side = self.reading.get(&id).is_some_and(|r| r.side_actions);
        let mut group = col().w_full().max_w(self.column_width()).gap(4.);
        for (at, m) in prompts.drain(..).enumerate().take(128) {
            let next = at.saturating_add(1) < count;
            let round = c.round(16.);
            let join = c.round(6.);
            let corners = [
                round,
                if at == 0 { round } else { join },
                if next { join } else { round },
                round,
            ];
            let marks = self.find.marks(Row::Saved(m.id), m.version);
            let words = self.said_words(&m.body, marks, pane, Some(m.id));
            let body = self.user_surface(words).corners(corners);
            let mut line = col()
                .key(format!("message-{}", m.id))
                .hover_group()
                .w_full()
                .gap(4.);
            let tools = self.turn_actions(pane, m, busy);
            let right = || row().w_full().justify_end().center_y();
            line = if side && next {
                line.child(right().gap(8.).child(tools).child(body))
            } else {
                line.child(right().child(el().w(28.)).child(body))
                    .child(right().h(26.).child(tools))
            };
            group = group.child(Self::observe_message(id, m.id, line));
        }
        Some(group)
    }

    fn live_messages(
        &self,
        pane: &Pane,
        job: &crate::Job,
        last: Option<&omarchycode::Message>,
        mut stream: El,
    ) -> El {
        let Some(id) = pane.target.thread else {
            return stream;
        };
        if let Some(saved) = last.and_then(|m| m.work.as_ref())
            && job.live.turn.as_ref() == Some(&saved.turn)
        {
            return stream;
        }
        let live = |row| {
            if self.find.open_in(Some(id)) {
                self.find.marks(row, 0)
            } else {
                Marks::default()
            }
        };
        if self.unseen(id, job, last) {
            let prompt = self
                .user_bubble(&job.input.prompt, live(Row::Prompt), pane, None)
                .key(format!("live-prompt-{id}"));
            stream = stream.child(prompt);
        }
        stream = stream.child(self.working(pane, id, job));
        stream
    }

    /// Whether the prompt that runs is not yet among the messages above.
    fn unseen(&self, id: i64, job: &crate::Job, last: Option<&omarchycode::Message>) -> bool {
        if self.origin(id).is_none() {
            return last.is_none_or(|m| m.role != "user" || m.body != job.input.prompt);
        }
        // There the message comes back with what was attached to it, and the
        // answer may be here before the turn is over.
        let recent = self.data.histories.get(&id).map(|h| h.messages.iter());
        let asked = omarchycode::mentions::plain(&job.input.prompt);
        let sent = recent.is_some_and(|all| {
            all.rev().take(2).any(|m| {
                m.role == "user" && omarchycode::mentions::plain(&m.body).starts_with(&asked)
            })
        });
        !job.input.listens && !sent
    }

    fn collect_button(&self, id: i64, last: Option<&omarchycode::Message>, stream: El) -> El {
        if let Some(parent) = self.thread(id).and_then(|t| t.parent)
            && let Some(reply) = last.filter(|m| m.role == "assistant")
        {
            return stream.child(named(
                format!("collect-{id}"),
                "Add reply to parent draft",
                Icon::Back,
                self.data.colors,
                Action::Collect(parent, id, reply.id, reply.version),
            ));
        }
        stream
    }

    fn knowledge_report(&self, id: i64, report: &str) -> El {
        let c = self.data.colors;
        let (title, body) = report.split_once('\n').unwrap_or(("pbrain", report));
        let mut block = col()
            .key(format!("pbrain-{id}"))
            .max_w(self.column_width())
            .w_full()
            .gap(4.)
            .child(text(title.to_owned()).font(LABEL).color(c.signal));
        for (position, line) in body.lines().take(128).enumerate() {
            let answer = matches!(title, "pbrain · run" | "pbrain · pick")
                && position == 1
                && line.parse::<u64>().is_ok();
            let (font, color) = if answer {
                (TextStyle::new(24., 610.), c.text)
            } else if line.starts_with("Reused ") || line.starts_with("Review with /brain") {
                (CAPTION, c.muted)
            } else {
                (BODY, c.text)
            };
            block = block.child(
                text(line.to_owned())
                    .font(font)
                    .color(color)
                    .wrap_anywhere(),
            );
        }
        block
    }

    fn bubble_files(&self, n: u8, message: &omarchycode::Message, editing: bool) -> Option<El> {
        if message.attachments.is_empty() {
            return None;
        }
        if !editing {
            return Some(self.sent_files(n, message));
        }
        // Imported records may only have archive metadata, without a local snapshot.
        let archived = |a: &omarchycode::Attachment| !a.editable();
        if !message.attachments.iter().any(archived) {
            return None;
        }
        let mut archive = message.clone();
        archive.attachments.retain(archived);
        Some(self.sent_files(n, &archive))
    }

    fn bubble(&self, pane: &Pane, message: &omarchycode::Message, busy: bool) -> El {
        let id = message.id;
        let user = message.role == "user";
        let error = message.role == "error";
        // T3 Code names nobody at the top of a reply, and neither does this.
        let mut head = row().center_y().gap(4.).h(26.).w_full();
        let mut actions = Some(self.turn_actions(pane, message, busy));
        if user && let Some(tools) = actions.take() {
            head = head.child(el().grow(1.)).child(tools);
            let note = pane
                .target
                .thread
                .and_then(|id| self.data.histories.get(&id))
                .and_then(|h| self.model_switch_note(h, message));
            if let Some(note) = note {
                head = head.gap(8.).child(note);
            }
        }
        let line = col()
            .key(format!("message-{id}"))
            .hover_group()
            .max_w(self.column_width())
            .w_full()
            .gap(if user { 4. } else { 6. });
        let editor = self.message_editor(message);
        let line = line.children(self.bubble_files(pane.number, message, user && editor.is_some()));
        if let Some(editor) = editor {
            line.child(editor)
        } else if user {
            self.quoted_bubble(line, pane, message).child(head)
        } else if error && message.body == "Stopped" {
            let line = self
                .saved_work(line, pane.target.thread, message, actions)
                .children(self.reply_readout(pane.target.thread, id));
            self.with_review_button(line, pane, message)
        } else {
            let historical = self.historical_limit(pane, message);
            let body = self.prose(
                pane.target.thread,
                historical.as_deref().unwrap_or(&message.body),
                error,
                self.response_marks(pane.target.thread, message),
            );
            let line = self
                .saved_work(line, pane.target.thread, message, None)
                .child(Self::selectable_reply(body, pane, message))
                .children(self.sign_in_again(pane, message))
                .child(actions.unwrap_or_else(el))
                .children(self.reply_readout(pane.target.thread, id));
            self.with_review_button(line, pane, message)
        }
    }

    fn turn_actions(&self, pane: &Pane, message: &omarchycode::Message, busy: bool) -> El {
        if self.is_away(pane) {
            return self.guest_actions(pane, message);
        }
        let Some(thread) = pane.target.thread else {
            return el();
        };
        let id = message.id;
        let branch = self
            .data
            .histories
            .get(&thread)
            .and_then(|h| h.versions.get(&id))
            .map(|v| v.through);
        if !busy
            && self.pending.delete_message == Some(id)
            && let Some(through) = branch
        {
            return self.confirm_delete(thread, message, through);
        }
        let mut actions = self.message_actions(pane, message, busy);
        if !busy && self.inplace.is_none() {
            let (label, action) = if branch.is_some() {
                ("Delete version", Action::ConfirmDelete(Some(id)))
            } else {
                (
                    "Delete message",
                    Action::DeleteMessage(thread, id, message.version, None),
                )
            };
            actions = actions.child(tool(
                format!("delete-message-{id}"),
                label,
                Icon::Trash,
                self.data.colors,
                action,
            ));
        }
        if self.is_latest(pane, id) && !busy && message.work.is_some() {
            actions = self.review_reply(actions, pane, message);
        }
        actions
    }

    /// Keep undo reachable while the last reply scrolls out of view.
    pub(crate) fn conversation_undo(&self) -> Option<El> {
        let pane = &self.active;
        let thread = pane.target.thread?;
        if self.is_away(pane) || self.inplace.is_some() {
            return None;
        }
        let busy = self.thread_running(thread);
        if !busy && self.pending.deletions.contains_key(&thread) {
            return Some(named(
                format!("undo-delete-{thread}"),
                "Undo delete",
                Icon::UndoEdit,
                self.data.colors,
                Action::RestoreMessage(thread),
            ));
        }
        let turn = if busy {
            self.active_send(thread)?
        } else {
            self.data.histories.get(&thread)?.undo_turn.as_deref()?
        };
        Some(self.withdraw_button(thread, turn, busy))
    }

    fn active_send(&self, thread: i64) -> Option<&str> {
        if let Some(job) = self.jobs.get(&thread) {
            return job.live.turn.as_deref().filter(|_| !job.stopping());
        }
        self.facts(thread)?.turn.as_deref()
    }

    fn withdraw_button(&self, thread: i64, turn: &str, busy: bool) -> El {
        let label = if busy {
            "Stop and undo last send"
        } else {
            "Undo last send"
        };
        small(
            format!("undo-send-{thread}"),
            label,
            Icon::UndoEdit,
            self.data.colors,
            Action::Withdraw(thread, turn.to_owned()),
        )
        .help(format!(
            "{label}. Restore the prompt to your draft and remove this turn. File changes remain."
        ))
    }

    fn confirm_delete(&self, thread: i64, message: &omarchycode::Message, through: i64) -> El {
        let id = message.id;
        let c = self.data.colors;
        let label = "Delete version and following messages";
        row()
            .center_y()
            .flex_wrap()
            .gap(6.)
            .child(
                button(
                    "cancel-delete-message",
                    "Cancel",
                    c,
                    Action::ConfirmDelete(None),
                )
                .h(26.)
                .child(text("Cancel").font(CAPTION).color(c.text)),
            )
            .child(
                button(
                    format!("confirm-delete-{id}"),
                    label,
                    c,
                    Action::DeleteMessage(thread, id, message.version, Some(through)),
                )
                .help(label)
                .h(26.)
                .child(Icon::Trash.draw(13., c.error))
                .child(
                    text("Delete version and all that follows")
                        .font(CAPTION)
                        .color(c.error),
                ),
            )
    }

    /// T3 Code's row: ghost buttons 2 apart, revealed on hover, kept for the latest reply.
    fn message_actions(&self, pane: &Pane, message: &omarchycode::Message, busy: bool) -> El {
        let user = message.role == "user";
        let steps = self.prompt_steps(pane, message.id, busy);
        let shown = (busy && user && self.is_latest(pane, message.id))
            || steps.is_some()
            || message.edited
            || message.can_redo
            || (!user && self.is_latest(pane, message.id));
        let mut head = row()
            .center_y()
            .gap(2.)
            .group_opacity(if shown { 1. } else { 0. }, 1.);
        head = self.edit_history(head.children(steps), message, busy);
        if user {
            head = head.children(self.written_at(pane, message.id));
            head = self.edit_button(head, message, busy);
            head = head.child(self.copy_button(message.id));
            self.fork_button(head, pane.number, message)
        } else {
            head = head.child(self.copy_button(message.id));
            head = self.fork_button(head, pane.number, message);
            head = self.response_tools(head, pane.number, message);
            self.edit_button(head, message, busy)
                .children(self.written_at(pane, message.id))
        }
    }

    /// What can be done with a message of another computer's thread. It is
    /// changed there only.
    fn guest_actions(&self, pane: &Pane, message: &omarchycode::Message) -> El {
        let shown = message.role != "user" && self.is_latest(pane, message.id);
        let head = row()
            .center_y()
            .gap(2.)
            .group_opacity(if shown { 1. } else { 0. }, 1.)
            .child(self.copy_button(message.id));
        self.response_tools(head, pane.number, message)
    }

    fn is_latest(&self, pane: &Pane, id: i64) -> bool {
        pane.target
            .thread
            .and_then(|thread| self.data.histories.get(&thread))
            .is_some_and(|page| {
                page.before.is_none() && page.messages.last().is_some_and(|m| m.id == id)
            })
    }

    fn edit_history(&self, mut head: El, message: &omarchycode::Message, busy: bool) -> El {
        let id = message.id;
        let c = self.data.colors;
        if message.edited {
            head = head.child(
                text("Edited")
                    .key(format!("edited-{id}"))
                    .font(CAPTION)
                    .color(c.muted),
            );
            if !busy {
                head = head.child(tool(
                    format!("undo-{id}"),
                    "Undo edit",
                    Icon::Back,
                    c,
                    Action::Undo(id, message.version),
                ));
            }
        }
        if !busy && message.can_redo {
            head = head.child(tool(
                format!("redo-{id}"),
                "Redo edit",
                Icon::Refresh,
                c,
                Action::Redo(id, message.version),
            ));
        }
        head
    }

    fn edit_button(&self, head: El, message: &omarchycode::Message, busy: bool) -> El {
        if busy {
            return head;
        }
        let id = message.id;
        head.child(tool(
            format!("edit-{id}"),
            "Edit",
            Icon::Edit,
            self.data.colors,
            Action::InPlace(crate::inplace::Input::Open(id, message.version)),
        ))
    }

    /// Copy turns into an accent check until the copy expires, as in T3 Code.
    fn copy_button(&self, id: i64) -> El {
        let c = self.data.colors;
        let key = format!("copy-{id}");
        if self.pending.copied.is_some_and(|(copy, _)| copy == id) {
            tool_frame(key, "Copied", c, Action::Copy(id)).child(Icon::Check.draw(12., c.accent))
        } else {
            tool(key, "Copy message", Icon::Copy, c, Action::Copy(id))
        }
    }

    fn fork_button(&self, head: El, number: u8, message: &omarchycode::Message) -> El {
        if message.role == "error" {
            return head;
        }
        let id = message.id;
        let title = if message.role == "user" {
            "Fork from this prompt"
        } else {
            "Fork from this response"
        };
        head.child(tool(
            format!("fork-{id}"),
            title,
            Icon::Branch,
            self.data.colors,
            Action::InPane(number, PaneAction::Fork(id, message.version)),
        ))
    }

    fn response_tools(&self, head: El, number: u8, message: &omarchycode::Message) -> El {
        if message.role != "assistant" || message.body.trim().is_empty() {
            return head;
        }
        let id = message.id;
        let head = head.child(tool(
            format!("reply-{id}"),
            "Reply to this response",
            Icon::Reply,
            self.data.colors,
            Action::InPane(number, PaneAction::Reply(id, message.version)),
        ));
        if self.speech.enabled() {
            head.child(self.speech_button(number, message))
        } else {
            head
        }
    }

    pub fn user_bubble(
        &self,
        source: &str,
        marks: Marks<'_>,
        pane: &Pane,
        message: Option<i64>,
    ) -> El {
        row()
            .w_full()
            .max_w(self.column_width())
            .justify_end()
            .child(el().w(28.))
            .child(self.user_surface(self.said_words(source, marks, pane, message)))
    }

    fn user_surface(&self, words: El) -> El {
        let c = self.data.colors;
        col()
            .shrink()
            .min_w(0.)
            .max_w((self.column_width() * 0.8).min(900.))
            .padding(12.)
            .radius(c.round(16.))
            .fill(c.bubble)
            .child(words)
    }

    /// Only the focused prompt handles follow-up shortcuts.
    fn prompt_key(&mut self, n: u8, ev: &rune::KeyEvent, tx: &mut rune::Tx) -> bool {
        if self.active.number == n && self.suggest_key(ev, tx) {
            return true;
        }
        if self.active.number == n && self.recall_key(ev) {
            return true;
        }
        self.typed_undo(n, ev, tx);
        if matches!(&ev.key, Key::Text(ch) if ch=="!")
            && self.active.number == n
            && self.active.draft.text.is_empty()
        {
            self.show(Panel::Actions, tx);
            return true;
        }
        if ev.key != Key::Enter {
            return false;
        }
        let Some(pane) = self.pane(n) else {
            return false;
        };
        let keys = self.send_keys(n);
        let draft = pane.composing() || !pane.incoming.is_empty();
        let intent = keys.enter(ev.mods.cmd, ev.mods.shift, draft && self.can_queue(pane));
        match intent {
            Intent::Submit | Intent::Now if tx.key_repeat() || ev.mods.alt => (),
            Intent::Now => self.act(Action::InPane(n, PaneAction::SendNow), tx),
            Intent::Submit => self.act(Action::InPane(n, PaneAction::Send), tx),
            Intent::Line => {
                if let Some(pane) = self.pane_mut(n) {
                    pane.draft.insert("\n");
                    self.draft_changed(tx);
                }
            }
        }
        true
    }

    /// Leave room to read the conversation when a draft grows in a short pane.
    pub(crate) fn stage_height(&self, pane: &Pane) -> f32 {
        if self.is_tall(pane) || self.blank_draft(pane) {
            return f32::INFINITY;
        }
        self.stages
            .get(&pane.number)
            .copied()
            .unwrap_or(f32::INFINITY)
    }

    fn prompt_editor(&self, pane: &Pane, multiple: bool) -> El {
        let c = self.data.colors;
        let n = pane.number;
        let prompt = text_input(&pane.draft, self.prompt_style())
            .key(pane.prompt())
            .label("Prompt")
            .placeholder(
                self.predicted_placeholder(pane)
                    .or(self.live.look.placeholder.as_deref())
                    .or_else(|| self.extend.hint())
                    .unwrap_or(PROMPT_HINT)
                    .to_owned(),
                c.muted,
            )
            .color(c.text)
            .wrap_anywhere()
            .w_full()
            .on_edit_opt(move |s: &mut Self| s.pane_mut(n).map(|p| &mut p.draft))
            .on_input_change(Self::draft_changed)
            .on_input_key(move |s: &mut Self, ev, tx| s.prompt_key(n, ev, tx));
        let prompt = prompt.spans(self.draft_spans(pane));
        let prompt = self.chip_field(prompt, pane);
        let mark = self.shows_action(pane).then(|| {
            let bolt = Icon::Actions
                .draw(15., crate::inline::acting(c))
                .key(format!("pane-{n}/runs-action"))
                .shrink_by(0.)
                .mt(2.);
            self.paced(bolt, Transition::opacity())
        });
        let field = col()
            .key(format!("pane-{n}/input"))
            .scroll(ScrollSpec::default())
            .px(6.);
        let field = if self.is_tall(pane) {
            field.h(0.).min_h(0.).grow(1.).shrink().pt(26.)
        } else {
            field
                .min_h(if multiple { 30. } else { 50. })
                .max_h((self.stage_height(pane) / 4.).clamp(50., if multiple { 84. } else { 208. }))
                .pr(26.)
        };
        field.child(
            row()
                .w_full()
                .gap(6.)
                .children(mark)
                .child(prompt.min_w(0.).shrink())
                .children(self.prompt_hint(pane)),
        )
    }

    pub fn effective_selection<'a>(&'a self, pane: &'a Pane) -> (Option<&'a str>, Option<&'a str>) {
        // A side chat goes on with the model of the thread it is beside.
        let beside = |id| self.thread(id).filter(|t| t.provider == pane.provider);
        let current = match pane.target.thread {
            Some(id) => self.thread(id),
            None => pane.target.parent.and_then(beside),
        };
        let defaults = self.selector.defaults.get(&pane.provider);
        // Another computer's accounts have defaults of their own.
        let defaults = defaults.filter(|_| !self.is_away(pane));
        let model = current
            .and_then(|t| t.model.as_deref())
            .or_else(|| defaults.map(|v| v.0.as_str()).filter(|v| !v.is_empty()));
        let level = current
            .and_then(|t| t.effort.as_deref())
            .or_else(|| defaults.map(|v| v.1.as_str()).filter(|v| !v.is_empty()))
            .or_else(|| {
                let id = model?;
                self.selector
                    .available
                    .get(&pane.provider)?
                    .iter()
                    .find(|c| c.id == id && c.levels.contains(&c.default))
                    .map(|c| c.default.as_str())
            });
        (model, level)
    }

    /// The model a pane will use and its effort, named as the composer shows them.
    pub fn model_label(&self, pane: &Pane) -> (String, Option<String>) {
        let (model, level) = self.effective_selection(pane);
        let Some(id) = model else {
            return (
                format!("{} default", pane.provider),
                level.map(crate::picker::effort_label),
            );
        };
        let (base, level) = self.selection_parts(&pane.provider, id, level);
        (
            self.short_model(&pane.provider, base),
            level.map(crate::picker::effort_label),
        )
    }

    fn model_trigger(&self, pane: &Pane) -> El {
        let c = self.data.colors;
        let n = pane.number;
        let chosen = self.chosen_stop(pane);
        let preview = chosen.as_ref();
        let provider = preview.map_or(pane.provider.as_str(), |p| &p.provider);
        let (name, effort) = preview.map_or_else(
            || self.model_label(pane),
            |p| {
                let (base, level) = self.selection_parts(provider, &p.model, p.effort.as_deref());
                (
                    self.short_model(provider, base),
                    level.map(crate::picker::effort_label),
                )
            },
        );
        let model_id = preview
            .map(|p| p.model.as_str())
            .or_else(|| self.effective_selection(pane).0);
        let model = model_id.map_or_else(
            || "Provider default".to_owned(),
            |id| self.model_name(provider, id),
        );
        let mut trigger = button(
            format!("pane-{n}/providers"),
            "Choose a model or provider",
            c,
            match pane.target.thread.filter(|_| self.is_away(pane)) {
                Some(id) => Action::Guest(crate::guests::Input::Models(id)),
                None => Action::InPane(n, PaneAction::Show(Panel::Presets)),
            },
        )
        .help(format!("{provider} · {model}"))
        .hover_group()
        .gap(6.)
        .shrink()
        .min_w(0.)
        .child(self.provider_mark(provider, 16.))
        .child(
            text(name)
                .font(LABEL)
                .color(c.text)
                .truncate()
                .min_w(0.)
                .shrink(),
        );
        if let Some(effort) = effort {
            trigger = trigger.child(self.effort_mark(provider, model_id, effort));
        }
        if provider == pane.provider && self.fast_on(pane) {
            trigger = trigger.child(Icon::Bolt.draw(14., c.accent));
        }
        trigger
            .children(self.auto_mark(pane))
            .child(Icon::Down.draw(14., c.muted))
    }

    fn prompt_tools(&self, pane: &Pane) -> El {
        let n = pane.number;
        let roomy = self.places.fits(n, ROOMY);
        let start = if pane.organizing() {
            self.organizer_options()
        } else {
            self.insert_tools(pane)
        };
        let mut tools = start.key(format!("pane-{n}/tools")).child(el().grow(1.));
        for part in self.live.order("model_tools") {
            tools = match part {
                "model" => tools.child(self.model_trigger(pane)),
                "fallback" if roomy && !self.is_away(pane) => {
                    tools.child(self.fallback_trigger(pane))
                }
                "voice" if !self.extend.hides("voice") => tools.children(self.dictation_button(n)),
                _ => tools,
            };
        }
        tools.child(el().w(4.)).child(self.send_button(pane))
    }

    fn send_button(&self, pane: &Pane) -> El {
        let c = self.data.colors;
        let n = pane.number;
        if let Some(id) = pane.target.thread
            && let Some(job) = self.jobs.get(&id)
        {
            let worker = job.handle.thread().id();
            let stop = row().key(format!("stop-{worker:?}")).child(stop_circle(
                format!("pane-{n}/stop"),
                c,
                Action::InPane(n, PaneAction::Stop(worker)),
            ));
            if self.can_queue(pane) && pane.composing() {
                row()
                    .center_y()
                    .gap(8.)
                    .child(stop)
                    .child(self.follow_up_button(n))
            } else {
                stop
            }
        } else if let Some(id) = pane.target.thread.filter(|&id| self.thread_running(id)) {
            let action = self
                .facts(id)
                .and_then(|f| f.turn.clone())
                .map_or(Action::Thread(crate::threads::Input::Stop(id)), |turn| {
                    Action::StopTurn(id, turn)
                });
            stop_circle(format!("pane-{n}/stop"), c, action)
        } else {
            self.idle_send_button(pane)
        }
    }

    fn follow_up_button(&self, n: u8) -> El {
        let c = self.data.colors;
        let keys = self.send_keys(n);
        let queue = Action::InPane(n, PaneAction::Send);
        let now = Action::InPane(n, PaneAction::SendNow);
        let modifier = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl"
        };
        let primary = crate::keys::parts(keys.submit()).join("+");
        let alternate = crate::keys::parts(keys.alternate()).join("+");
        let (button, other, help) = if keys.now_first {
            (
                send_circle(format!("pane-{n}/now"), true, c, now).label("Send now"),
                queue,
                format!(
                    "Send now ({primary}) stops the reply. Queue with {alternate} or {modifier}+click."
                ),
            )
        } else {
            (
                queue_circle(format!("pane-{n}/queue"), c, queue),
                now,
                format!(
                    "Queue ({primary}). Send now with {alternate} or {modifier}+click to stop the reply."
                ),
            )
        };
        button
            .help(help)
            .on_press_with(rune::Mods::CMD, move |s: &mut Self, tx: &mut rune::Tx| {
                s.act(other.clone(), tx);
            })
    }

    fn idle_send_button(&self, pane: &Pane) -> El {
        let c = self.data.colors;
        let n = pane.number;
        let shortcut = crate::keys::parts(self.send_keys(n).submit()).join("+");
        send_circle(
            format!("pane-{n}/send"),
            pane.composing(),
            c,
            Action::InPane(n, PaneAction::Send),
        )
        .help(format!("Send ({shortcut})"))
    }

    /// The composer's glass, with its outline.
    fn prompt_card(&self, pane: &Pane, multiple: bool) -> El {
        let c = self.data.colors;
        let outline = if c.corner.is_none() {
            c.text.alpha(if c.dark() { 0.05 } else { 0.08 })
        } else if pane.draft.focused {
            c.accent
        } else {
            c.text.alpha(0.4)
        };
        let card = c
            .frost(col().key(format!("pane-{}/card", pane.number)))
            .max_w(self.column_width())
            .w_full()
            .gap(self.live.size("composer_gap") * if multiple { 0.5 } else { 1. })
            .px(8.)
            .pt(if multiple { 8. } else { 12. })
            .pb(8.)
            .radius(c.round(self.live.size("composer_corner")))
            .border(1., outline);
        if pane.number == self.active.number {
            let card = card.on_layout_tx(|s: &mut Self, now, tx| {
                // Only its width changes what the menu draws.
                let [_, _, before, _] = std::mem::replace(&mut s.suggest.card, now);
                let [_, _, width, _] = now;
                if (before - width).abs() < 0.5 {
                    tx.live_only();
                }
            });
            self.with_player(card, multiple)
        } else {
            card
        }
    }

    fn composer(&self, pane: &Pane, multiple: bool) -> El {
        let n = pane.number;
        let card = self.prompt_card(pane, multiple);
        let card = card.children(self.draft_files(pane));
        let card = if pane.quotes.is_empty() {
            card
        } else {
            card.child(self.draft_quotes(pane))
        };
        let card = if pane.organizing() {
            card.child(
                self.organizer_scope(pane)
                    .key(format!("pane-{}/organizer", pane.number)),
            )
        } else {
            card
        };
        let card = self
            .goal_strip(pane, card)
            .children(self.selection_row(pane, false));
        let card = self
            .action_hint(pane, card)
            .on_key_preview(move |s: &mut Self, e, tx| {
                s.stash_key(e, tx)
                    || (s.active.number == n && s.hint_key(e, tx))
                    || s.composer_escape(e, tx)
            })
            .child(
                self.stretched(pane, col().w_full())
                    .child(self.prompt_editor(pane, multiple))
                    .child(self.tall_button(pane)),
            )
            .child(self.prompt_tools(pane));
        self.composer_dock(pane, multiple, self.stretched(pane, card))
    }

    fn composer_dock(&self, pane: &Pane, multiple: bool, card: El) -> El {
        let mut stash = self.stash_tab(pane).filter(|_| !self.extend.hides("stash"));
        let tasks = self.task_strip(pane, &mut stash);
        let stash = stash.map(|tab| tab.pin(None, Some(0.), Some(18.), None));
        let inset = if stash.is_none() {
            0.
        } else if multiple {
            16.
        } else {
            14.
        };
        self.stretched(pane, col())
            .center_y()
            .w_full()
            .px(if multiple { 10. } else { 18. })
            .pt(if multiple { 4. } else { 8. })
            .pb(if multiple { 10. } else { 16. })
            .gap(5.)
            .children(tasks)
            .children(self.prompt_panels(pane))
            .children(self.pending_card(pane))
            .child(
                self.stretched(pane, col())
                    .center_y()
                    .w_full()
                    .max_w(self.column_width())
                    .pt(inset)
                    .child(self.under_banner(pane, card))
                    .children(stash),
            )
            .children(self.place_strip(pane))
    }
}

impl Panel {
    /// A choice that belongs to the composer, which a saved change leaves open.
    pub(crate) fn over_composer(self) -> bool {
        matches!(
            self,
            Self::Fallback | Self::Presets | Self::Picker | Self::Access
        )
    }
}

impl Studio {
    pub fn popup(&self, panel: Panel) -> bool {
        !matches!(
            panel,
            Panel::Welcome
                | Panel::Settings
                | Panel::Navigation
                | Panel::Pulls
                | Panel::Issues
                | Panel::Tasks
                | Panel::Storage
                | Panel::Talk
                | Panel::Market
        ) && (!matches!(panel, Panel::Actions | Panel::Catalog) || !self.library_ui.page_mode)
    }

    fn with_popup(&self, layout: El, width: f32, height: f32) -> El {
        if let Some(dialog) = self.reset_dialog(width, height) {
            return layout
                .children(self.reset_scrim(width, height))
                .child(dialog);
        }
        if self.panel == Some(Panel::Actions) && self.experiments.open {
            return layout.child(self.pop_centred(self.experiment_panel(width, height)));
        }
        let Some(panel) = self.panel.filter(|p| self.popup(*p)) else {
            return layout;
        };
        if panel.over_composer() {
            let shown = layout.child(self.choice_panel(panel, (width, height)));
            let menu = (panel == Panel::Presets).then(|| self.preset_menu());
            return shown.children(menu.flatten());
        }
        let c = self.data.colors;
        let (anchor, mw, mut mh) = panel_size(panel);
        match panel {
            Panel::NewThread => mh = self.chooser_height(),
            Panel::Project => mh = self.project_height(),
            Panel::Actions => mh = self.action_menu_height(),
            Panel::Stash if !self.editing_draft() => mh = self.stash_height(),
            Panel::Catalog if !self.editing_draft() => mh = self.catalog_height(),
            _ => (),
        }
        let w = (width - 24.).min(mw);
        let h = (height - if anchor.is_empty() { 60. } else { 106. }).min(mh);
        let mut overlay = col().key("quick-panel").w(w).h(h);
        overlay = c.popover(overlay);
        overlay = overlay.modal_tx(true, |s: &mut Self, tx| s.dismiss(tx));
        let overlay = overlay.child(self.panel_view(panel, w, Frame::default()));
        // A search stays where it opened, whatever it finds.
        let searches = panel == Panel::Stash && !self.editing_draft();
        let top = (height - h) / 2.;
        let top = if searches {
            top.min(height * 0.13)
        } else {
            top
        };
        layout.child(if anchor.is_empty() {
            self.pop_centred(overlay.pin(Some((width - w) / 2.), Some(top), None, None))
        } else {
            self.attach(
                overlay,
                format!("pane-{}/{anchor}", self.active.number),
                (rune::Side::Top, rune::Align::Center, 6.),
            )
        })
    }
}

/// The open thread's name. A double-click opens it for writing.
fn panel_size(panel: Panel) -> (&'static str, f32, f32) {
    match panel {
        Panel::Catalog => ("prompts", 300., 340.),
        Panel::Actions => ("actions", 320., 340.),
        Panel::Quit | Panel::Discard | Panel::Update | Panel::Fresh => ("", 400., 208.),
        Panel::NewThread => ("", 490., 510.),
        Panel::Project => ("", 520., 480.),
        Panel::Folder => ("", 490., 330.),
        Panel::Stash => ("", 620., 400.),
        Panel::Insight => ("", 720., 644.),
        Panel::Typed => ("", 900., 600.),
        Panel::Refine => ("", 960., 620.),
        Panel::Manage => ("", 520., 300.),
        Panel::Providers => ("", 490., 396.),
        Panel::Help => ("", 530., 460.),
        Panel::Combine | Panel::Organize => ("", 590., 444.),
        Panel::AddProfile | Panel::Import => ("", 620., 540.),
        _ => ("", 728., 560.),
    }
}

impl Studio {
    fn insert_tools(&self, pane: &Pane) -> El {
        let n = pane.number;
        let away = self.is_away(pane);
        let own = n == self.active.number;
        let mut tools = row().center_y().gap(3.);
        for part in self.live.order("composer") {
            tools = match part {
                "attach" => tools.child(self.attach_button(pane)),
                "prompts" if !self.extend.hides(part) => tools.child(self.prompt_tool(
                    pane,
                    ("prompts", "Prompt catalog"),
                    Icon::Catalog,
                    Action::InPane(n, PaneAction::Show(Panel::Catalog)),
                )),
                "actions" if !self.extend.hides(part) && !away => tools.child(self.prompt_tool(
                    pane,
                    ("actions", "Actions  !"),
                    Icon::Actions,
                    Action::InPane(n, PaneAction::Show(Panel::Actions)),
                )),
                "access" => tools.children(self.access_tool(pane)),
                "history" if own && !self.extend.hides(part) => {
                    tools.children(self.typed_button(n))
                }
                "extensions" if own => tools.children(self.extension_buttons(Place::Prompt)),
                _ => tools,
            };
        }
        tools
    }
}

#[cfg(test)]
mod dock_tests {
    use crate::tests::fixture;
    use anyhow::{Context, Result};

    #[test]
    fn the_last_reply_ends_above_the_composer() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut rt = fixture(&dir, 1, 5)?;
        let check = |rt: &mut rune::Runtime<crate::Studio>| -> Result<()> {
            for _ in 0..6 {
                rt.frame(0.04);
            }
            let rect = |rt: &rune::Runtime<crate::Studio>, key: &str| {
                rt.elements()
                    .into_iter()
                    .find(|e| e.key.as_deref() == Some(key))
                    .map(|e| e.rect)
            };
            let [_, y, _, h] = rect(rt, "response-10").context("reply")?;
            let [_, top, _, tall] = rect(rt, "pane-1/dock").context("dock")?;
            assert!(
                y + h + 16. <= top + 1.,
                "reply {y}+{h}, dock {top}+{tall}, kept {:?}",
                rt.state.docks
            );
            Ok(())
        };
        check(&mut rt)?;
        rt.paste("A line in the draft\n".repeat(16));
        check(&mut rt)?;
        rt.set_viewport((760., 480.), 1.);
        check(&mut rt)?;
        rt.update(|s, _| s.active.draft.clear());
        check(&mut rt)
    }
}
