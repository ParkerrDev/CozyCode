//! Sidebar update states and the two clocks used by the button.
use super::{Stage, Step};
use crate::theme::Colors;
use rune::{Color, Easing, El, Shape, canvas, el, icon, row};
use std::time::{Duration, Instant};

const SWEEP: Duration = Duration::from_millis(300);
pub(super) const FRAME: Duration = Duration::from_millis(16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Face {
    Check,
    Retry,
    Available,
    Download,
    Ready,
}

impl Face {
    pub(super) fn for_stage(stage: &Stage, finishing: bool) -> Option<Self> {
        if finishing {
            return Some(Self::Check);
        }
        Some(match stage {
            Stage::Idle | Stage::Current => return None,
            Stage::Checking | Stage::Preparing | Stage::Building | Stage::Installing => Self::Check,
            Stage::Failed(Step::Check, _) => Self::Retry,
            Stage::Available | Stage::Failed(Step::Download | Step::Build, _) => Self::Available,
            Stage::Downloading => Self::Download,
            Stage::Downloaded | Stage::Installed | Stage::Failed(Step::Install, _) => Self::Ready,
        })
    }

    pub(super) fn surface(self) -> bool {
        matches!(self, Self::Available | Self::Download | Self::Ready)
    }

    pub(super) fn draw(self, ink: Color, c: Colors, angle: f32, part: f32) -> El {
        let frame = row().w(32.).h(32.).center();
        match self {
            Self::Check | Self::Retry => frame.child(icon(&REFRESH, 16.).color(ink).rotate(angle)),
            Self::Available => frame
                .child(icon(&DOWNLOAD, 16.).color(ink))
                .child(
                    el().absolute(18., 4.)
                        .w(10.)
                        .h(10.)
                        .radius(5.)
                        .fill(c.surface),
                )
                .child(el().absolute(20., 6.).w(6.).h(6.).radius(3.).fill(ink)),
            Self::Download => frame
                .child(ring(part, ink).absolute(0., 0.))
                .child(icon(&DOWNLOAD, 16.).color(ink)),
            Self::Ready => frame.child(icon(&RESTART, 16.).color(ink)).child(
                row()
                    .absolute(18., 18.)
                    .w(10.)
                    .h(10.)
                    .radius(5.)
                    .center()
                    .fill(ink)
                    .child(icon(&CHECK, 8.).color(c.background)),
            ),
        }
    }
}

// The icon grid is 24 units across. End the restart arc before the check badge.
static REFRESH: rune::Icon = rune::Icon {
    name: "Check for updates",
    view: 24.,
    body: r#"<path d="M3 12a9 9 0 0 1 9-9c2.52 0 4.93 1 6.74 2.74L21 8M21 3v5h-5M21 12a9 9 0 0 1-9 9c-2.52 0-4.93-1-6.74-2.74L3 16M8 16H3v5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
static DOWNLOAD: rune::Icon = rune::Icon {
    name: "Download update",
    view: 24.,
    body: r#"<path d="M12 3v12m-5-5 5 5 5-5M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
static RESTART: rune::Icon = rune::Icon {
    name: "Restart to update",
    view: 24.,
    body: r#"<path d="M11.14 20.96A9 9 0 0 1 12 3c2.52 0 4.93 1 6.74 2.74L21 8M21 3v5h-5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
static CHECK: rune::Icon = rune::Icon {
    name: "Downloaded",
    view: 24.,
    body: r#"<path d="m5 12 4 4L19 6" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

fn ring(part: f32, ink: Color) -> El {
    let arc = |to: f32| {
        (0..=64u8)
            .map(|i| {
                let turn = f32::from(i) / 64. * to * std::f32::consts::TAU;
                [
                    14f32.mul_add(turn.sin(), 16.),
                    (-14f32).mul_add(turn.cos(), 16.),
                ]
            })
            .collect::<Vec<_>>()
    };
    let mut shape = Shape::new().stroke(arc(1.), 1.5, ink.alpha(0.22));
    if part > 0. {
        shape = shape.stroke(arc(part.min(1.)), 1.5, ink);
    }
    canvas(shape).w(32.).h(32.)
}

/// A check which resolves mid-turn finishes its current revolution.
#[derive(Default)]
pub(super) struct Motion {
    start: Option<Instant>,
    until: Option<Instant>,
    sweep: Option<(Instant, f32, u8)>,
}

impl Motion {
    pub(super) fn start(&mut self, now: Instant) {
        *self = Self {
            start: Some(now),
            ..Self::default()
        };
    }

    pub(super) fn finish(&mut self, now: Instant) {
        if let Some(start) = self.start {
            let elapsed = now.saturating_duration_since(start);
            let seconds = elapsed
                .as_secs()
                .saturating_add(u64::from(elapsed.subsec_nanos() > 0));
            self.until = start.checked_add(Duration::from_secs(seconds.max(1)));
        }
    }

    pub(super) fn finishing(&self, now: Instant) -> bool {
        self.until.is_some_and(|until| now < until)
    }

    pub(super) fn expire(&mut self, now: Instant, animate: bool) -> bool {
        if self.until.is_some_and(|until| !animate || now >= until) {
            self.until = None;
            return true;
        }
        false
    }

    pub(super) fn angle(&self, now: Instant) -> f32 {
        let elapsed = self
            .start
            .map_or(Duration::ZERO, |start| now.saturating_duration_since(start));
        Duration::from_nanos(u64::from(elapsed.subsec_nanos())).as_secs_f32()
            * std::f32::consts::TAU
    }

    /// Long local builds can turn on the compositor without polling the workspace every frame.
    pub(super) fn turning(&self, now: Instant, ink: Color) -> El {
        let elapsed = self
            .start
            .map_or(Duration::ZERO, |start| now.saturating_duration_since(start));
        let lead = 0.8;
        icon(&REFRESH, 16.)
            .color(ink)
            .rotate((elapsed.as_secs_f32() + lead) * std::f32::consts::TAU)
            .rotate_motion(rune::Curve::tween(lead, Easing::Linear))
    }

    pub(super) fn progress(&self, now: Instant) -> f32 {
        let Some((start, from, to)) = self.sweep else {
            return 0.;
        };
        let ratio = now.saturating_duration_since(start).as_secs_f32() / SWEEP.as_secs_f32();
        let eased = Easing::cubic(0., 0., 0.2, 1.).eval(ratio.min(1.));
        (f32::from(to) / 100. - from).mul_add(eased, from)
    }

    /// Retarget from the visible arc when the next sample arrives mid-transition.
    pub(super) fn advance(&mut self, now: Instant, percent: u8) -> bool {
        if self.sweep.map_or(0, |(_, _, target)| target) != percent {
            self.sweep = Some((now, self.progress(now), percent));
        }
        self.sweep
            .is_some_and(|(start, _, _)| now.saturating_duration_since(start) < SWEEP)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_is_hidden_and_retry_keeps_the_action_icon() {
        for stage in [Stage::Idle, Stage::Current] {
            assert_eq!(Face::for_stage(&stage, false), None);
            assert_eq!(Face::for_stage(&stage, true), Some(Face::Check));
        }
        for (stage, face) in [
            (Stage::Checking, Face::Check),
            (Stage::Available, Face::Available),
            (Stage::Downloading, Face::Download),
            (Stage::Downloaded, Face::Ready),
            (Stage::Installed, Face::Ready),
            (Stage::Failed(Step::Check, String::new()), Face::Retry),
            (
                Stage::Failed(Step::Download, String::new()),
                Face::Available,
            ),
            (Stage::Failed(Step::Install, String::new()), Face::Ready),
            (Stage::Failed(Step::Build, String::new()), Face::Available),
        ] {
            assert_eq!(Face::for_stage(&stage, false), Some(face));
        }
    }

    #[test]
    fn fast_and_slow_checks_finish_on_a_whole_turn() -> Result<(), &'static str> {
        let start = Instant::now();
        let mut motion = Motion::default();
        for (ms, end) in [(0, 1000u64), (5, 1000), (1000, 1000), (1070, 2000)] {
            motion.start(start);
            motion.finish(at(start, ms)?);
            assert!(motion.finishing(at(start, end.saturating_sub(1))?));
            assert!(!motion.finishing(at(start, end)?));
            assert!(motion.expire(at(start, end)?, true));
            assert!(!motion.expire(at(start, end)?, true));
        }
        assert!((motion.angle(at(start, 250)?) - std::f32::consts::FRAC_PI_2).abs() < 0.001);
        Ok(())
    }

    #[test]
    fn reduced_motion_skips_the_remaining_spin() {
        let now = Instant::now();
        let mut motion = Motion::default();
        motion.start(now);
        motion.finish(now);
        assert!(motion.expire(now, false));
        assert!(!motion.finishing(now));
    }

    #[test]
    fn progress_retargets_without_jumping_and_resets_on_retry() -> Result<(), &'static str> {
        let mut motion = Motion::default();
        let start = Instant::now();
        let mid = at(start, 150)?;
        let end = at(start, 450)?;
        assert!(motion.advance(start, 60));
        let half = motion.progress(mid);
        assert!((0.3..0.6).contains(&half));
        assert!(motion.advance(mid, 100));
        assert!((motion.progress(mid) - half).abs() < 0.001);
        assert!(!motion.advance(end, 100));
        assert!((motion.progress(end) - 1.).abs() < 0.001);
        motion.start(end);
        assert!(motion.progress(end).abs() < 0.001);
        Ok(())
    }

    fn at(start: Instant, ms: u64) -> Result<Instant, &'static str> {
        start
            .checked_add(Duration::from_millis(ms))
            .ok_or("clock overflow")
    }
}
