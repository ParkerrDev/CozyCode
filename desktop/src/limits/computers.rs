//! Read-only quota snapshots from paired computers. Only the host can change
//! its accounts. These readings never enter local routing or reset requests.
use super::{
    Input, Pace,
    groups::ticket,
    view::{FIGURE, MEDIUM, act, badge, pace_mark},
};
use crate::{
    Event, Panel, Studio,
    controls::{CAPTION, TITLE, button},
    settings::Page,
};
use num_traits::ToPrimitive;
use omarchycode_remote::{Computer, Limits, Quota, Speed, SyncProfile};
use rune::{El, Tx, col, el, row, text};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Reading {
    profile: PathBuf,
    started: Option<Instant>,
    pending: bool,
    limits: Option<Vec<Limits>>,
}

impl Reading {
    fn due(&self, interval: Duration) -> Duration {
        self.started
            .map_or(Duration::ZERO, |at| interval.saturating_sub(at.elapsed()))
    }
}

pub(crate) struct Answer {
    id: String,
    started: Instant,
    limits: Option<Vec<Limits>>,
}

fn read(computer: &Computer) -> Option<Vec<Limits>> {
    let profile = SyncProfile::inspect(&computer.path).ok()?;
    if profile.workspace() != computer.id {
        return None;
    }
    let mut groups = profile.visit().ok()?.limits().ok()?;
    groups.truncate(64);
    for group in &mut groups {
        group.quotas.truncate(32);
        for quota in &mut group.quotas {
            quota.accounts.truncate(32);
            if !(0.0..=100.0).contains(&quota.left)
                || quota
                    .accounts
                    .iter()
                    .any(|a| !(0.0..=100.0).contains(&a.left))
            {
                return None;
            }
        }
    }
    Some(groups)
}

impl Studio {
    pub(crate) fn poll_peer_limits(&mut self, tx: &mut Tx, force: bool) {
        let Some(worker) = self.worker.as_ref() else {
            return;
        };
        if self.pending.quit || !self.library_ui.interactive {
            return;
        }
        let visible = self.accounts.limits.open
            || (self.panel == Some(Panel::Settings) && self.section == Page::Usage);
        let peers = &self.devices.computers;
        let readings = &mut self.accounts.limits.peers;
        readings.retain(|id, r| peers.get(id).is_some_and(|c| c.path == r.profile));
        let mut busy = readings.values().filter(|r| r.pending).count();
        let interval = Duration::from_secs(if visible { 60 } else { 300 });
        for peer in &peers.list {
            if !(force || visible || peer.auto) {
                if readings
                    .get(&peer.id)
                    .is_some_and(|r| !r.pending && r.due(interval).is_zero())
                {
                    readings.remove(&peer.id);
                }
                continue;
            }
            let reading = readings.entry(peer.id.clone()).or_default();
            if reading.pending || busy >= 4 {
                continue;
            }
            let wait = reading.due(interval);
            if !force && !wait.is_zero() {
                tx.wake_after(wait);
                continue;
            }
            let peer = peer.clone();
            reading.profile.clone_from(&peer.path);
            let started = Instant::now();
            reading.started = Some(started);
            reading.pending = worker
                .task(move |_| {
                    let limits = read(&peer);
                    Event::PeerLimits(Answer {
                        id: peer.id,
                        started,
                        limits,
                    })
                })
                .is_ok();
            busy = busy.saturating_add(usize::from(reading.pending));
            tx.wake_after(interval);
        }
    }

    pub(crate) fn received_peer_limits(&mut self, answer: Answer) {
        let Some(reading) = self.accounts.limits.peers.get_mut(&answer.id) else {
            return;
        };
        if reading.started == Some(answer.started) {
            reading.pending = false;
            reading.limits = answer.limits;
        }
    }

    /// Put readings above setup prompts on a computer with no local quotas.
    pub(super) fn limit_sections(
        &self,
        mut list: El,
        groups: &[super::groups::Group],
        section: impl Fn(&super::groups::Group) -> El,
    ) -> El {
        let peers = !self.devices.computers.list.is_empty();
        let local_first = groups.iter().any(|g| g.measured().next().is_some());
        if peers && !local_first {
            list = self.peer_limits(list);
        }
        if peers && !groups.is_empty() {
            list = list.child(
                text("This computer")
                    .font(TITLE)
                    .color(self.data.colors.text),
            );
        }
        list = list.children(groups.iter().take(16).map(section));
        if peers && local_first {
            list = self.peer_limits(list);
        }
        list
    }

    fn peer_limits(&self, mut list: El) -> El {
        let c = self.data.colors;
        for peer in &self.devices.computers.list {
            let read = self.accounts.limits.peers.get(&peer.id);
            let mut section = col()
                .key(format!("limits-device-{}", peer.id))
                .gap(10.)
                .child(text(peer.name.clone()).font(TITLE).color(c.text).truncate());
            let note = match read.and_then(|r| r.limits.as_deref()) {
                Some([]) => Some("No limits reported yet"),
                Some(groups) => {
                    for group in groups {
                        section = section.child(self.peer_group(group));
                    }
                    None
                }
                None if read.is_none_or(|r| r.pending) => Some("Checking limits…"),
                None => {
                    Some("Limits unavailable. Check the connection and access on this computer.")
                }
            };
            list = list
                .child(section.children(note.map(|n| text(n).font(CAPTION).color(c.muted).wrap())));
        }
        list
    }

    fn peer_group(&self, group: &Limits) -> El {
        let c = self.data.colors;
        let head = row()
            .gap(8.)
            .center_y()
            .child(self.provider_mark(&group.title, 18.))
            .child(
                text(group.title.clone())
                    .font(MEDIUM)
                    .color(c.text)
                    .truncate(),
            )
            .child(el().grow(1.))
            .children((group.credits > 0).then(|| ticket(c, group.credits)));
        let mut section = col().gap(8.).child(head);
        if group.quotas.is_empty() {
            let note = if group.note.is_empty() {
                "No reading yet"
            } else {
                &group.note
            };
            section = section.child(text(note.to_owned()).font(CAPTION).color(c.muted));
        }
        section.children(group.quotas.iter().map(|q| self.peer_window(q)))
    }

    fn peer_window(&self, quota: &Quota) -> El {
        let c = self.data.colors;
        let head = row()
            .gap(8.)
            .center_y()
            .child(
                text(quota.label.clone())
                    .font(MEDIUM)
                    .color(c.text)
                    .truncate(),
            )
            .child(el().grow(1.))
            .children(quota.returns.as_ref().map(|(gain, when)| {
                text(format!("↻ +{gain:.0}% in {when}"))
                    .font(CAPTION)
                    .color(c.muted)
            }));
        let figure = row()
            .gap(8.)
            .center_y()
            .child(
                text(format!("{:.0}%", quota.left))
                    .font(FIGURE)
                    .color(c.text),
            )
            .child(text("left").font(MEDIUM).color(c.muted))
            .children(quota.speed.map(|speed| {
                pace_mark(
                    c,
                    match speed {
                        Speed::Ahead => Pace::Ahead,
                        Speed::Even => Pace::On,
                        Speed::Under => Pace::Under,
                    },
                )
            }));
        let (bars, rows) = self.peer_accounts(quota);
        col()
            .gap(9.)
            .padding(12.)
            .radius(c.soft(10.))
            .border(1., c.line.alpha(0.6))
            .child(head)
            .child(figure)
            .child(bars)
            .child(rows)
    }

    fn peer_accounts(&self, quota: &Quota) -> (El, El) {
        let c = self.data.colors;
        let mut bars = row().w_full().gap(4.);
        let mut rows = col().gap(4.);
        for (index, account) in quota.accounts.iter().enumerate() {
            let gone = (1. - account.left / 100.).to_f32().unwrap_or(1.);
            bars = bars.child(
                el().grow(1.)
                    .w(0.)
                    .h(10.)
                    .radius(3.)
                    .fill(c.text.alpha(0.1))
                    .child(
                        el().pin_frac(Some(0.), Some(0.), Some(gone), Some(0.))
                            .radius(3.)
                            .fill(c.text.alpha(0.5)),
                    ),
            );
            rows = rows.child(
                row()
                    .center_y()
                    .gap(7.)
                    .h(24.)
                    .child(badge(c, index))
                    .child(
                        text(account.name.clone())
                            .font(MEDIUM)
                            .color(c.text)
                            .min_w(0.)
                            .truncate()
                            .shrink(),
                    )
                    .child(
                        text(format!("{:.0}%", account.left))
                            .font(MEDIUM)
                            .color(c.text),
                    )
                    .child(el().grow(1.))
                    .children(
                        account
                            .resets
                            .as_ref()
                            .map(|r| text(format!("↻ {r}")).font(CAPTION).color(c.muted)),
                    ),
            );
        }
        (bars, rows)
    }

    pub(super) fn peer_quota_rows(&self, mut rail: El, room: usize) -> El {
        let c = self.data.colors;
        let groups = self.devices.computers.list.iter().flat_map(|peer| {
            self.accounts
                .limits
                .peers
                .get(&peer.id)
                .and_then(|r| r.limits.as_deref())
                .unwrap_or_default()
                .iter()
                .filter_map(move |group| Some((peer, group, remaining(group)?)))
        });
        for (peer, group, left) in groups.take(room) {
            let label = format!("{} · {}", group.title, peer.name);
            let title = format!("{label}: {left:.0}% left");
            rail = rail.child(
                button(
                    format!("quota-{}-{}", peer.id, group.title),
                    title.clone(),
                    c,
                    act(Input::Toggle),
                )
                .h(25.)
                .help(title)
                .child(self.provider_mark(&group.title, 14.))
                .child(
                    text(label)
                        .font(CAPTION)
                        .color(c.text)
                        .grow(1.)
                        .min_w(0.)
                        .truncate(),
                )
                .child(text(format!("{left:.0}%")).font(CAPTION).color(c.muted)),
            );
        }
        rail
    }
}

/// As on the host, average each account's tightest window.
fn remaining(group: &Limits) -> Option<f64> {
    let mut shares = BTreeMap::new();
    for account in group.quotas.iter().flat_map(|q| &q.accounts) {
        let left = shares.entry(&account.name).or_insert(account.left);
        *left = left.min(account.left);
    }
    let n = u32::try_from(shares.len()).ok().filter(|n| *n > 0)?;
    Some((shares.values().sum::<f64>() / f64::from(n)).round())
}

#[cfg(test)]
impl Studio {
    pub(crate) fn peer_share(&self, id: &str, title: &str) -> Option<u8> {
        let groups = self.accounts.limits.peers.get(id)?.limits.as_ref()?;
        remaining(groups.iter().find(|g| g.title == title)?)?.to_u8()
    }
}
