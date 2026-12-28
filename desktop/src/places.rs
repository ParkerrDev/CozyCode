//! Where the panes stand. A pane keeps its own number for as long as it is
//! open, and is shown and reached by its place, so the numbers always run
//! from 1 without a gap. Panes trade places when one is dragged onto another,
//! and each says which project it belongs to.
use crate::{
    Action, Pane, Studio, Target,
    controls::{CAPTION, Icon, TITLE, button},
    identity::tone,
    layout::SLOTS,
};
use rune::{
    DragPayload, El, PayloadHover, PayloadHoverPhase, PointerEvent, Tx, col, el, row, text,
};
use std::{cell::RefCell, collections::BTreeMap};

#[derive(Clone, Copy, Debug)]
pub enum Input {
    Menu(u8),
    Choose(crate::projects::Choice),
}

/// A pane on its way to another place.
struct Moving(u8);

/// A thread on its way from the list to a pane.
pub struct Carried(pub i64);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Aim {
    /// It takes the pane.
    Whole,
    /// It opens beside it.
    Beside,
}

#[derive(Default)]
pub struct State {
    /// Pane numbers from the first place to the last.
    order: Vec<u8>,
    aim: Option<(u8, Aim)>,
    /// How wide each pane is drawn.
    wide: RefCell<BTreeMap<u8, f32>>,
}

impl State {
    pub fn measure(&self, number: u8, width: f32) {
        self.wide.borrow_mut().insert(number, width);
    }

    /// Whether a pane is at least this wide.
    pub fn fits(&self, number: u8, width: f32) -> bool {
        self.wide.borrow().get(&number).is_none_or(|w| *w >= width)
    }

    pub fn set(&mut self, order: Vec<u8>) {
        self.order = order;
    }
}

impl Studio {
    /// Every open pane, in the order they stand.
    pub fn panes(&self) -> impl Iterator<Item = &Pane> {
        let order = &self.places.order;
        let rest = SLOTS.into_iter().filter(|n| !order.contains(n));
        order
            .iter()
            .copied()
            .chain(rest)
            .filter_map(|number| self.pane(number))
    }

    /// Only mounted panes count, including those hidden by tabs or zoom.
    pub fn thread_pane(&self, id: i64) -> Option<u8> {
        self.panes()
            .find(|p| p.target.thread == Some(id))
            .map(|p| p.number)
    }

    pub fn pane_badge(&self, number: u8) -> Option<El> {
        if self.others.is_empty() {
            return None;
        }
        let c = self.data.colors;
        let active = self.active.number == number;
        let place = self.place(number);
        let (fill, ink) = if active {
            (c.signal, c.background)
        } else {
            (c.text.alpha(0.08), c.text)
        };
        Some(
            row()
                .label(format!("Pane {place}"))
                .w(18.)
                .h(18.)
                .center()
                .radius(c.soft(5.))
                .fill(fill)
                .border(1., ink.alpha(0.32))
                .child(text(place.to_string()).font(CAPTION.mono()).color(ink)),
        )
    }

    /// The number a person sees on a pane.
    pub fn place(&self, number: u8) -> usize {
        self.panes()
            .position(|p| p.number == number)
            .unwrap_or_default()
            .saturating_add(1)
    }

    /// The pane at a place, counted from 1.
    pub fn pane_at(&self, place: usize) -> Option<u8> {
        let at = place.checked_sub(1)?;
        self.panes().nth(at).map(|p| p.number)
    }

    fn keep_order(&mut self) {
        self.places.order = self.panes().map(|p| p.number).collect();
    }

    /// Opens a pane in the last place, or puts it where its number already is.
    pub fn add_pane(&mut self, pane: Pane) {
        self.keep_order();
        if !self.places.order.contains(&pane.number) {
            self.places.order.push(pane.number);
        }
        self.others.insert(pane.number, pane);
    }

    fn trade_places(&mut self, one: u8, other: u8, tx: &mut Tx) {
        self.keep_order();
        let order = &mut self.places.order;
        let at = |n: u8| order.iter().position(|p| *p == n);
        if let (Some(a), Some(b)) = (at(one), at(other))
            && a != b
        {
            order.swap(a, b);
            self.pane_moved(one, tx);
        }
    }

    /// Moves the newest pane to right after another one.
    fn stand_after(&mut self, number: u8, before: u8) {
        self.keep_order();
        let order = &mut self.places.order;
        order.retain(|n| *n != number);
        let at = order.iter().position(|n| *n == before);
        let at = at.map_or(order.len(), |at| at.saturating_add(1));
        order.insert(at.min(order.len()), number);
    }

    fn pane_moved(&mut self, number: u8, tx: &mut Tx) {
        self.persist();
        self.draft_changed(tx);
        self.focus_pane(number, tx);
        tx.animated();
    }

    pub fn place_input(&mut self, input: Input, tx: &mut Tx) {
        match input {
            Input::Menu(number) => {
                self.activate(number);
                if self.active.number == number
                    && self.active.target == Target::blank(self.active.target.project)
                {
                    self.show(crate::Panel::NewThread, tx);
                    self.repos.move_draft = true;
                }
            }
            Input::Choose(choice) => self.choose_destination(choice, tx),
        }
    }

    fn drop_thread(&mut self, number: u8, id: i64, aim: Aim, tx: &mut Tx) {
        if self.panel.is_some() {
            return;
        }
        if let Some(open) = self.thread_pane(id) {
            return self.trade_places(open, number, tx);
        }
        let Some(thread) = self.thread(id).cloned() else {
            return;
        };
        if aim == Aim::Beside && self.space() {
            self.open_child(thread, tx);
            let new = self.active.number;
            if new != number {
                self.stand_after(new, number);
                self.pane_moved(new, tx);
            }
            self.refresh();
            return;
        }
        self.activate(number);
        let target = Target {
            project: thread.project,
            thread: Some(id),
            parent: None,
        };
        self.select(target, tx);
    }

    fn aimed(&self, at: Option<PointerEvent>) -> Aim {
        let right = at.is_some_and(|p| p.x > p.w * 0.6);
        if right && self.space() {
            Aim::Beside
        } else {
            Aim::Whole
        }
    }

    fn hovered(&mut self, number: u8, hover: &PayloadHover) {
        let aim = if hover.payload().is::<Carried>() {
            self.aimed(hover.point())
        } else {
            Aim::Whole
        };
        self.places.aim = match hover.phase() {
            PayloadHoverPhase::Leave => self.places.aim.filter(|(n, _)| *n != number),
            _ => Some((number, aim)),
        };
    }

    /// Lets a pane be a place to drop a thread or another pane.
    pub fn landing(&self, pane: &Pane, body: El) -> El {
        let c = self.data.colors;
        let number = pane.number;
        let body = body
            .on_payload_hover(move |s: &mut Self, hover, tx| {
                let before = s.places.aim;
                s.hovered(number, hover);
                if s.places.aim == before {
                    tx.live_only();
                }
            })
            .on_payload_drop_as(move |s: &mut Self, from: &Moving, _, tx| {
                s.places.aim = None;
                s.trade_places(from.0, number, tx);
            })
            .on_payload_drop_as(move |s: &mut Self, thread: &Carried, point, tx| {
                s.places.aim = None;
                let aim = s.aimed(Some(point));
                s.drop_thread(number, thread.0, aim, tx);
            })
            .on_drop_files(move |s: &mut Self, files, tx| {
                s.places.aim = None;
                s.drop_files(number, files, tx);
            })
            .on_drop_hover(move |s: &mut Self, over, _| {
                s.places.aim = over.then_some((number, Aim::Whole));
            });
        let Some((_, aim)) = self.places.aim.filter(|(n, _)| *n == number) else {
            return body;
        };
        let left = if aim == Aim::Beside { 0.6 } else { 0. };
        body.child(
            el().key(format!("pane-{number}/landing"))
                .pin_frac(Some(left), Some(0.), Some(0.), Some(0.))
                .radius(c.soft(14.))
                .fill(c.signal.alpha(0.14))
                .border(1.5, c.signal.alpha(0.6)),
        )
    }

    /// The color a project keeps on every pane that shows it.
    pub fn project_tone(&self, id: i64) -> rune::Color {
        let c = self.data.colors;
        self.any_project(id)
            .filter(|p| !self.scratch(p))
            .map_or(c.muted, |p| tone(&p.name, c))
    }

    /// The project's icon and name on a pane.
    fn project_words(&self, id: i64) -> [El; 2] {
        let name = self.project_name(id).to_owned();
        [
            self.project_mark(id, 14.),
            text(name)
                .font(CAPTION)
                .color(self.project_tone(id))
                .truncate()
                .min_w(0.)
                .shrink(),
        ]
    }

    /// A pane's title: its project above its thread. It is also the handle
    /// that moves the pane.
    pub fn pane_title(&self, pane: &Pane, title: &str) -> El {
        let c = self.data.colors;
        let n = pane.number;
        let name = self.project_name(pane.target.project);
        let words = col()
            .grow(1.)
            .min_w(0.)
            .shrink()
            .gap(1.)
            .child(
                row()
                    .key(format!("pane-{n}/project"))
                    .h(17.)
                    .gap(5.)
                    .center_y()
                    .children(self.project_words(pane.target.project))
                    .children(
                        // Before the first message it is under the prompt.
                        (!self.unsent(pane)).then(|| self.device_mark(self.runs_on(pane).0).pl(3.)),
                    ),
            )
            .child(
                row()
                    .h(18.)
                    .gap(5.)
                    .center_y()
                    .child(self.provider_mark(&pane.provider, 14.))
                    .child(
                        text(title.to_owned())
                            .font(TITLE)
                            .color(c.text)
                            .shrink()
                            .min_w(0.)
                            .truncate(),
                    ),
            );
        let bar = button(
            format!("pane-{n}/title"),
            format!("{title}, {name}"),
            c,
            Action::Focus(n),
        )
        .h(42.)
        .grow(1.)
        .shrink()
        .min_w(0.)
        .children(self.pane_badge(n))
        .child(words);
        if self.others.is_empty() {
            return bar;
        }
        bar.draggable(move |_: &Self| Some(DragPayload::new(Moving(n))))
            .drag_preview_label(title.to_owned())
    }

    /// Which project a new thread goes to, with the others behind it.
    pub fn project_pick(&self, pane: &Pane) -> El {
        let c = self.data.colors;
        let n = pane.number;
        let name = self.project_name(pane.target.project);
        button(
            format!("pane-{n}/project-pick"),
            format!("Project, {name}"),
            c,
            Action::Place(Input::Menu(n)),
        )
        .help("Choose a project")
        .max_w(260.)
        .child(
            text(name.to_owned())
                .font(TITLE)
                .color(c.text)
                .truncate()
                .min_w(0.)
                .shrink(),
        )
        .child(Icon::Down.draw(13., c.muted))
    }
}

#[cfg(test)]
mod tests;
