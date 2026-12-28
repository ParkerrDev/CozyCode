//! Usage for the active conversation and the machine doing the work.
use super::{Event, Studio};
use crate::{
    controls::{BADGE, CAPTION},
    storage::{grouped, share},
    theme::Colors,
};
use omarchycode::{Store, leftovers::Room};
use rune::{El, Tx, el, row, text};
use std::time::{Duration, Instant};
use sysinfo::System;

const REFRESH: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(super) struct State {
    system: Option<Box<System>>,
    loading: bool,
    measured: Option<Instant>,
    pub(super) load: Load,
}

impl State {
    pub(super) fn pause(&mut self) {
        self.measured = None;
        self.system = None;
    }
}

#[derive(Default)]
pub(super) struct Load {
    pub(super) cpu: Option<f32>,
    pub(super) memory: Option<Room>,
    pub(super) disk: Option<Room>,
}

impl Load {
    fn read(store: &Store, source: &mut Option<Box<System>>) -> Self {
        let mut load = Self {
            disk: store.room().ok(),
            ..Self::default()
        };
        if source.is_none()
            && let Ok(mut system) = System::new()
        {
            // CPU is a delta. The first read just establishes a baseline.
            system.refresh_cpu_usage();
            *source = Some(Box::new(system));
            std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
        }
        if let Some(system) = source {
            system.refresh_cpu_usage();
            system.refresh_memory();
            let percent = system.global_cpu_usage();
            if !system.cpus().is_empty() && percent.is_finite() {
                load.cpu = Some(percent.clamp(0., 100.));
            }
            load.memory = Some(Room {
                total: system.total_memory(),
                free: system.available_memory(),
            });
        }
        load
    }
}

impl Studio {
    pub(super) fn poll_load(&mut self, tx: &mut Tx) {
        let Some(worker) = &self.worker else { return };
        let state = &mut self.tasks.workspace.usage;
        if state.loading {
            return;
        }
        if let Some(left) = state
            .measured
            .and_then(|t| REFRESH.checked_sub(t.elapsed()))
        {
            tx.wake_after(left);
            return;
        }
        let mut system = state.system.take();
        state.loading = worker
            .task(move |store| {
                let load = Load::read(store, &mut system);
                Event::Then(
                    false,
                    Box::new(move |s, tx| {
                        s.tasks.workspace.usage = State {
                            system,
                            load,
                            measured: Some(Instant::now()),
                            loading: false,
                        };
                        tx.wake_after(REFRESH);
                    }),
                )
            })
            .is_ok();
        if !state.loading {
            state.measured = Some(Instant::now());
            tx.wake_after(REFRESH);
        }
    }

    fn context_usage(&self, thread: i64) -> Option<(u64, Option<u64>)> {
        if let Some(live) = self.jobs.get(&thread).map(|j| &j.live)
            && let Some(used) = live.context
        {
            return Some((used, live.window));
        }
        let metrics = &self.data.histories.get(&thread)?.metrics;
        let (_, last) = metrics.replies.last_key_value()?;
        Some((last.context?, last.window.filter(|n| *n > 0)))
    }

    pub(super) fn workspace_usage(&self, list: El, thread: i64, local: bool) -> El {
        let c = self.data.colors;
        let context = self.context_usage(thread).map(|(used, limit)| {
            let (value, info) = match limit {
                Some(max) => (
                    format!("{} / {}", tokens(used), tokens(max)),
                    format!("{} of {}", grouped(used), grouped(max)),
                ),
                None => (tokens(used), grouped(used)),
            };
            Gauge {
                value,
                detail: format!("{info} tokens in context"),
                fraction: limit.map(|max| share(used, max)),
            }
        });
        let list = list.child(self.workspace_rule()).child(gauge(
            c,
            "workspace-context",
            "Context",
            context,
            false,
        ));
        if !local {
            return list;
        }
        let load = &self.tasks.workspace.usage.load;
        let cpu = load.cpu.map(|percent| Gauge {
            value: format!("{percent:.0}%"),
            detail: format!("{percent:.1}% CPU use across all cores"),
            fraction: Some(percent / 100.),
        });
        let memory = capacity(load.memory, "memory available");
        let disk = capacity(load.disk, "free on the CozyCode data volume");
        list.child(self.workspace_rule())
            .child(gauge(c, "workspace-cpu", "CPU", cpu, true))
            .child(gauge(c, "workspace-memory", "Memory", memory, true))
            .child(gauge(c, "workspace-disk", "Disk", disk, true))
    }
}

struct Gauge {
    value: String,
    detail: String,
    fraction: Option<f32>,
}

fn capacity(room: Option<Room>, description: &str) -> Option<Gauge> {
    let Room { total, free } = room.filter(|r| r.total > 0 && r.free <= r.total)?;
    let used = total.saturating_sub(free);
    Some(Gauge {
        value: format!("{} / {}", size(used), size(total)),
        detail: format!("{} {description}", size(free)),
        fraction: Some(share(used, total)),
    })
}

fn tokens(count: u64) -> String {
    match count {
        0..1000 => count.to_string(),
        1000..1_000_000 => format!("{}k", count.saturating_add(500) / 1000),
        _ => format!("{}M", decimal(count, 1_000_000)),
    }
}

fn decimal(bytes: u64, unit: u64) -> String {
    let value = u128::from(bytes);
    let unit = u128::from(unit);
    let factor = if value >= 100 * unit {
        1
    } else if value >= 10 * unit {
        10
    } else {
        100
    };
    let scaled = value
        .saturating_mul(factor)
        .saturating_add(unit / 2)
        .checked_div(unit)
        .unwrap_or_default();
    let digits = match factor {
        100 => format!("{}.{:02}", scaled / 100, scaled % 100),
        10 => format!("{}.{}", scaled / 10, scaled % 10),
        _ => return scaled.to_string(),
    };
    digits
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

fn size(bytes: u64) -> String {
    for (unit, label) in [
        (1_000_000_000_000, "TB"),
        (1_000_000_000, "GB"),
        (1_000_000, "MB"),
        (1000, "KB"),
    ] {
        if bytes >= unit {
            return format!("{} {label}", decimal(bytes, unit));
        }
    }
    format!("{bytes} B")
}

fn track(c: Colors, key: &str, fraction: Option<f32>) -> El {
    let mut track = el()
        .key(format!("{key}-track"))
        .h(3.)
        .grow(1.)
        .min_w(24.)
        .radius(2.);
    if let Some(share) = fraction {
        track = track.fill(c.muted.alpha(if c.dark() { 0.20 } else { 0.30 }));
        if share > 0. {
            track = track.child(
                el().pin_frac(Some(0.), Some(0.), Some(1. - share), Some(0.))
                    .min_w(2.)
                    .radius(2.)
                    .fill(c.muted),
            );
        }
    }
    track
}

fn gauge(c: Colors, key: &str, title: &str, measured: Option<Gauge>, machine: bool) -> El {
    let known = measured.is_some();
    let Gauge {
        value,
        detail,
        fraction,
    } = measured.unwrap_or_else(|| Gauge {
        value: "Unavailable".into(),
        detail: if machine {
            "Waiting for a system reading"
        } else {
            "Waiting for the provider to report context use"
        }
        .into(),
        fraction: None,
    });
    let number =
        text(value.clone())
            .font(BADGE)
            .color(if known { c.text.alpha(0.88) } else { c.muted });
    let end = if machine {
        row()
            .w(108.)
            .shrink_by(0.)
            .child(el().grow(1.))
            .child(number)
    } else {
        number.shrink_by(0.)
    };
    row()
        .key(key)
        .h(24.)
        .px(10.)
        .center_y()
        .gap(12.)
        .shrink_by(0.)
        .role("img")
        .label(format!("{title}, {value}, {detail}"))
        .help(detail)
        .focusable(true)
        .radius(c.round(8.))
        .hover(c.text.alpha(0.06))
        .child(text(title.to_owned()).w(46.).font(CAPTION).color(c.muted))
        .child(track(c, key, fraction))
        .child(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gauges_round_and_skip_invalid_readings() {
        assert_eq!(tokens(42), "42");
        assert_eq!(tokens(49_152), "49k");
        assert_eq!(tokens(1_500_000), "1.5M");
        assert_eq!(size(61_100_000_000), "61.1 GB");
        assert_eq!(size(3_440_000_000_000), "3.44 TB");
        assert_eq!(size(u64::MAX), "18446744 TB");
        assert!(capacity(Some(Room { total: 1, free: 2 }), "free").is_none());
        assert!(capacity(Some(Room::default()), "free").is_none());
    }
}
