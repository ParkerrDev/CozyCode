//! The update pill of the sidebar, its release notes, and Settings' version row.
use super::{Input, Stage, State, Step, pill::Face};
use crate::{
    Action, Studio,
    controls::{BODY, CAPTION, Icon, LABEL, TITLE, button, named, primary},
    settings::rows::{Line, outline},
    theme::Colors,
};
use rune::{Align, Cursor, Curve, Easing, El, Side, Tx, col, el, row, text};
use std::time::{Duration, Instant};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

const LINGER: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Focus {
    #[default]
    None,
    Button,
    Link,
    Returning,
}

/// Whether the pointer is over the pill or its card. Leaving waits a moment,
/// so the pointer can cross from one to the other.
#[derive(Default)]
pub struct Hover {
    shown: bool,
    focus: Focus,
    until: Option<Instant>,
}

impl Hover {
    fn over(&mut self, inside: bool, tx: &mut Tx) {
        if inside {
            self.shown = true;
            self.until = None;
        } else {
            self.until = Instant::now().checked_add(LINGER);
            tx.wake_after(LINGER);
        }
    }

    fn focus(&mut self, target: Focus, on: bool, tx: &Tx) {
        if on {
            self.focus = if tx.focus_visible() && self.focus != Focus::Returning {
                target
            } else {
                Focus::None
            };
        } else if self.focus == target {
            self.focus = Focus::None;
        }
    }

    fn visible(&self) -> bool {
        self.shown || matches!(self.focus, Focus::Button | Focus::Link)
    }

    pub fn pin(&mut self) {
        self.shown = true;
    }

    pub fn expire(&mut self, tx: &mut Tx) -> bool {
        let Some(until) = self.until else {
            return false;
        };
        let wait = until.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            tx.wake_after(wait);
            return false;
        }
        self.shown = false;
        self.until = None;
        true
    }
}

/// How long ago a release came out, in days.
fn age(published: &str, now: OffsetDateTime) -> Option<String> {
    let then = OffsetDateTime::parse(published, &Rfc3339).ok()?;
    let days = now
        .unix_timestamp()
        .saturating_sub(then.unix_timestamp())
        .div_euclid(86_400);
    Some(match days {
        ..0 => return None,
        0 => "Released today".into(),
        1 => "Released yesterday".into(),
        _ => format!("Released {days} days ago"),
    })
}

impl State {
    /// What the pill says, as T3 Code words it.
    fn tip(&self) -> String {
        let v = self.version();
        match &self.stage {
            Stage::Idle => "Check for updates".into(),
            Stage::Current if self.offer.as_ref().is_some_and(|o| o.settling) => {
                "Source files changed recently. Check now to build them.".into()
            }
            Stage::Current => {
                format!("CozyCode {} is up to date", env!("CARGO_PKG_VERSION"))
            }
            Stage::Preparing => "Checking the installed desktop and workspace…".into(),
            Stage::Building => "Building the new version. This takes a few minutes…".into(),
            Stage::Available if self.local() => "Build and install local changes".into(),
            Stage::Failed(Step::Build, _) => {
                "The build failed. This version still runs. Click to retry.".into()
            }
            Stage::Checking => "Checking for updates…".into(),
            Stage::Available => format!("Update {v} ready to download"),
            Stage::Downloading => match self.percent() {
                Some(100) => "Verifying update…".into(),
                Some(n) => format!("Downloading update ({n}%)"),
                None => "Downloading update…".into(),
            },
            Stage::Downloaded => {
                format!("Update {v} downloaded. Click to restart and install.")
            }
            Stage::Installing => format!("Installing update {v}…"),
            Stage::Installed => "Restart for desktop changes. New turns try the installed worker. Running agents reconnect.".into(),
            Stage::Failed(Step::Check, _) => "Could not check for updates. Click to retry.".into(),
            Stage::Failed(Step::Download, _) => format!("Download failed for {v}. Click to retry."),
            Stage::Failed(Step::Install, _) => format!("Install failed for {v}. Click to retry."),
        }
    }

    fn local(&self) -> bool {
        self.offer.as_ref().is_some_and(|o| o.checkout.is_some())
    }

    /// What pressing the pill or the Settings button does next.
    fn next_step(&self) -> Option<(&'static str, Input)> {
        Some(match &self.stage {
            Stage::Idle | Stage::Current => ("Check for updates", Input::Check),
            Stage::Available if self.local() => ("Install the new build", Input::Download),
            Stage::Available => ("Download update", Input::Download),
            Stage::Installed => ("Restart CozyCode", Input::Restart),
            Stage::Failed(Step::Build, _) => ("Try again", Input::Download),
            Stage::Downloaded => ("Restart to update", Input::Ask),
            Stage::Failed(Step::Check, _) => ("Try again", Input::Check),
            Stage::Failed(Step::Download, _) => ("Retry download", Input::Download),
            Stage::Failed(Step::Install, _) => ("Retry install", Input::Ask),
            _ => return None,
        })
    }

    fn detail(&self) -> String {
        match &self.stage {
            Stage::Current if self.local() => self.tip(),
            Stage::Current => "Up to date".into(),
            Stage::Checking => "Checking for updates…".into(),
            Stage::Failed(step, why) => {
                let lead = match step {
                    Step::Check => "Could not check for updates",
                    Step::Download => "Download failed",
                    Step::Install => "Install failed",
                    Step::Build => "The build failed",
                };
                format!("{lead}. {why}")
            }
            Stage::Idle => "Current version of the application.".into(),
            _ => self.tip(),
        }
    }
}

impl Studio {
    /// Hide the sidebar control when current. Manual checks stay in About.
    pub fn update_pill(&self) -> Option<El> {
        let state = &self.update;
        let now = Instant::now();
        let animate = self.animate_update();
        let finishing = animate && state.motion.finishing(now);
        let face = Face::for_stage(&state.stage, finishing)?;
        let tip = if finishing {
            "Checking for updates…".into()
        } else {
            state.tip()
        };
        let next = state.next_step().filter(|_| !finishing);
        let c = self.data.colors;
        let hover = c.rail.mix(c.text, 0.08);
        let mut pill = row()
            .key("update-pill")
            .role("button")
            .label(tip.clone())
            .focusable(true)
            .focus_ring(2., -2., c.accent)
            .w(32.)
            .h(32.)
            .center()
            .radius(16.)
            .aria_disabled(next.is_none())
            .on_focus_change(|s: &mut Self, on, tx| s.update.hover.focus(Focus::Button, on, tx))
            .on_key(|s: &mut Self, e, tx| s.update_key(e, tx))
            .on_hover_change(|s: &mut Self, inside, tx| s.update.hover.over(inside, tx))
            .child(self.update_glyph(face, now));
        if face.surface() {
            pill = pill.fill(c.surface);
        }
        if let Some((_, input)) = next {
            pill = pill
                .cursor(Cursor::Pointer)
                .hover(hover)
                .press(hover)
                .on_press(move |s: &mut Self, tx: &mut Tx| s.act(Action::Update(input), tx));
            if animate {
                let curve = Curve::tween(0.15, Easing::cubic(0.4, 0., 0.2, 1.));
                pill = pill.hover_motion(curve, curve);
            }
        } else {
            pill = pill.cursor(Cursor::NotAllowed);
        }
        Some(if state.offered() && !finishing {
            pill
        } else {
            pill.help(tip)
        })
    }

    fn update_key(&mut self, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
        let hover = &self.update.hover;
        if !self.update.offered() || !hover.visible() {
            return false;
        }
        match event.key {
            rune::Key::Escape => {
                let returning = hover.focus == Focus::Link;
                self.update.hover = Hover::default();
                if returning {
                    self.update.hover.focus = Focus::Returning;
                    tx.focus("update-pill", true);
                }
            }
            rune::Key::Tab
                if !event.mods.shift
                    && hover.focus != Focus::Link
                    && self
                        .update
                        .offer
                        .as_ref()
                        .is_some_and(|o| !o.url.is_empty()) =>
            {
                tx.focus("update-notes", true);
            }
            rune::Key::Tab if event.mods.shift && hover.focus == Focus::Link => {
                tx.focus("update-pill", true);
            }
            _ => return false,
        }
        true
    }

    fn update_glyph(&self, face: Face, now: Instant) -> El {
        let state = &self.update;
        let c = self.data.colors;
        let animate = self.animate_update();
        let muted = c.muted.mix(c.rail, 0.15);
        let ink = match face {
            Face::Check => muted.alpha(0.6),
            Face::Retry if !state.hover.shown => muted,
            _ => c.text,
        };
        let angle = if animate && face == Face::Check {
            state.motion.angle(now)
        } else {
            0.
        };
        let part = if animate {
            state.motion.progress(now)
        } else {
            f32::from(state.download_percent()) / 100.
        };
        if animate
            && matches!(
                state.stage,
                Stage::Building | Stage::Preparing | Stage::Installing
            )
        {
            return state.motion.turning(now, ink);
        }
        face.draw(ink, c, angle, part)
    }

    /// The release card over the pill.
    pub fn update_card(&self) -> Option<El> {
        let state = &self.update;
        if !state.hover.visible()
            || !state.offered()
            || (self.animate_update() && state.motion.finishing(Instant::now()))
            || self.panel.is_some()
        {
            return None;
        }
        let c = self.data.colors;
        let offer = state.offer.as_ref()?;
        let title = match state.stage {
            Stage::Available => "Update ready to download".to_owned(),
            Stage::Downloaded => "Update ready to install".to_owned(),
            _ => state.tip(),
        };
        let mut meta = format!("Version {}", state.version());
        if let Some(age) = offer
            .published
            .as_deref()
            .and_then(|at| age(at, OffsetDateTime::now_utc()))
        {
            meta = format!("{meta} · {age}");
        }
        let mut card = c
            .popover(col().w(320.).padding(14.).gap(10.))
            .child(text(title).font(TITLE).color(c.text).wrap())
            .child(text(meta).font(CAPTION).color(c.muted));
        if let Stage::Failed(_, why) = &state.stage {
            card = card.child(text(why.clone()).font(LABEL).color(c.error).wrap());
        }
        card = card.child(
            col()
                .gap(6.)
                .max_h(320.)
                .scroll(rune::ScrollSpec::default())
                .children(offer.notes.iter().map(|note| bullet(note, c))),
        );
        if !offer.url.is_empty() {
            card = card.child(Self::update_link(c));
        }
        // The space under the card belongs to it, so the pointer can cross.
        Some(
            self.follow_anchor(
                col()
                    .key("update-card")
                    .pb(8.)
                    .on_hover_change(|s: &mut Self, inside, tx| s.update.hover.over(inside, tx))
                    .child(card),
                "update-pill",
                (Side::Top, Align::Center, 0.),
            ),
        )
    }

    fn update_link(c: Colors) -> El {
        row().child(
            named(
                "update-notes",
                "View release on GitHub",
                Icon::Link,
                c,
                Action::Update(Input::Notes),
            )
            .on_focus_change(|s: &mut Self, on, tx| s.update.hover.focus(Focus::Link, on, tx))
            .on_key(|s: &mut Self, e, tx| s.update_key(e, tx)),
        )
    }

    pub fn version_row(&self) -> El {
        let c = self.data.colors;
        let state = &self.update;
        let mut control = row().center_y().gap(8.);
        if state.stage == Stage::Downloading {
            control = control.child(bar(f32::from(state.download_percent()), c));
        }
        if state.offer.as_ref().is_some_and(|o| !o.url.is_empty()) {
            control = control.child(outline(
                "release-notes",
                "Changelog",
                c,
                Action::Update(Input::Notes),
            ));
        }
        if let Some((label, input)) = state.next_step() {
            control = control.child(if matches!(input, Input::Check) {
                outline("check-update", label, c, Action::Update(input))
            } else {
                primary("check-update", label, c, Action::Update(input))
            });
        }
        let detail = format!(
            "{} · Build {} · {}",
            env!("CARGO_PKG_VERSION"),
            env!("COZYCODE_BUILD"),
            state.detail()
        );
        Line::new("version", "Version", &detail).show(c, control)
    }

    /// T3 Code's question before it restarts into the new version.
    pub fn update_question(&self) -> El {
        let c = self.data.colors;
        let question = format!(
            "Install update {} and restart CozyCode? Active agents keep working. Your drafts and layout are saved first.",
            self.update.version()
        );
        col()
            .gap(20.)
            .child(text(question).font(BODY).color(c.muted).wrap())
            .child(
                row()
                    .gap(12.)
                    .child(
                        button("cancel", "Not now", c, Action::Dismiss)
                            .child(text("Not now").font(LABEL).color(c.text)),
                    )
                    .child(primary(
                        "install-update",
                        "Restart to update",
                        c,
                        Action::Update(Input::Install),
                    )),
            )
    }
}

fn bullet(note: &str, c: Colors) -> El {
    row()
        .gap(7.)
        .child(text("•").font(LABEL).color(c.muted))
        .child(
            text(note.to_owned())
                .font(LABEL)
                .color(c.text)
                .shrink()
                .min_w(0.)
                .wrap(),
        )
}

fn bar(percent: f32, c: Colors) -> El {
    row()
        .w(120.)
        .h(4.)
        .radius(2.)
        .fill(c.text.alpha(0.14))
        .child(el().w(percent * 1.2).h(4.).radius(2.).fill(c.accent))
}

impl State {
    /// Whether the pill stands for a release rather than for checking.
    fn offered(&self) -> bool {
        self.offer
            .as_ref()
            .is_some_and(|o| o.checkout.is_none() && !o.notes.is_empty())
            && !matches!(
                self.stage,
                Stage::Idle
                    | Stage::Current
                    | Stage::Checking
                    | Stage::Preparing
                    | Stage::Installing
                    | Stage::Installed
                    | Stage::Failed(Step::Check, _)
            )
    }
}
