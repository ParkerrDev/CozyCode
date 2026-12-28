//! Suggestions are never part of the automatic cleanup selection.
use super::{Input, act, grouped, size};
use crate::{
    Studio,
    controls::{CAPTION, Icon, LABEL, TITLE, small},
    settings::rows::{card, outline},
    threads::clock::age,
};
use omarchycode::steward::{ScreenTime, Suggestion, Suggestions, Summary};
use rune::{El, col, row, text};

#[derive(Default)]
pub(super) struct Reports {
    pub open: bool,
    pub busy: bool,
    pub summary: Option<Summary>,
}

fn duration(seconds: u64) -> String {
    let minutes = seconds / 60;
    if minutes >= 60 {
        format!("{}h {}m", minutes / 60, minutes % 60)
    } else if seconds > 0 && minutes == 0 {
        "<1 min".into()
    } else {
        format!("{minutes} min")
    }
}

impl Studio {
    pub(super) fn steward_report(&mut self, refresh: bool) {
        let reports = &mut self.storage.reports;
        reports.open = refresh || !reports.open;
        if !reports.open || reports.busy {
            return;
        }
        reports.busy = true;
        reports.summary = None;
        self.ask_still(
            |_| omarchycode::steward::summary(),
            |s, answer, _| {
                s.storage.reports.busy = false;
                s.storage.reports.summary = s.got(answer);
            },
        );
    }

    pub(super) fn steward_section(&self) -> El {
        let c = self.data.colors;
        let reports = &self.storage.reports;
        let mut line = row()
            .w_full()
            .center_y()
            .gap(6.)
            .child(text("Steward").font(TITLE).color(c.text).grow(1.));
        if reports.open && !reports.busy {
            line = line.child(small(
                "steward-refresh",
                "Refresh Steward",
                Icon::Refresh,
                c,
                act(Input::RefreshSteward),
            ));
        }
        let label = if reports.open {
            "Hide"
        } else {
            "Screen time and cleanup"
        };
        line = line.child(outline("steward-open", label, c, act(Input::Steward)));
        let mut list = col().w_full().gap(8.).child(line);
        if !reports.open {
            return list;
        }
        let Some(report) = &reports.summary else {
            let state = if reports.busy {
                "Reading reports…"
            } else {
                "Reports unavailable"
            };
            return list.child(text(state).font(LABEL).color(c.muted));
        };
        list = list.child(self.steward_time(report.time.as_ref()));
        match &report.cleanup {
            Some(found) => list.child(self.steward_suggestions(found)),
            None => list.child(text("Suggestions unavailable").font(LABEL).color(c.muted)),
        }
    }

    fn steward_time(&self, time: Option<&ScreenTime>) -> El {
        let c = self.data.colors;
        let mut list = col().w_full().gap(6.);
        if let Some(time) = time {
            let mut today = format!("{} today", duration(time.today_seconds));
            if !time.running {
                today.push_str(" · Recorder off");
            }
            list = list.child(text(today).font(LABEL).color(c.text));
            for app in time.top_apps.iter().take(3) {
                list = list.child(
                    row()
                        .w_full()
                        .gap(8.)
                        .child(
                            text(app.name.clone())
                                .font(LABEL)
                                .color(c.muted)
                                .grow(1.)
                                .truncate(),
                        )
                        .child(text(duration(app.seconds)).font(LABEL).color(c.text)),
                );
            }
        } else {
            list = list.child(text("Screen time unavailable").font(LABEL).color(c.muted));
        }
        list
    }

    fn steward_row(&self, item: &Suggestion) -> El {
        let c = self.data.colors;
        let when = match age(self.now(), item.last_seen).as_str() {
            "now" => "just now".to_owned(),
            t => format!("{t} ago"),
        };
        let detail = format!("{} risk · seen {when}", item.risk);
        row()
            .w_full()
            .px(12.)
            .h(52.)
            .gap(8.)
            .center_y()
            .help(item.detail.clone())
            .child(
                col()
                    .grow(1.)
                    .shrink()
                    .min_w(0.)
                    .child(
                        text(item.title.clone())
                            .font(LABEL)
                            .color(c.text)
                            .truncate(),
                    )
                    .child(text(detail).font(CAPTION).color(c.muted).truncate()),
            )
            .child(text(size(item.bytes)).font(LABEL).color(c.muted))
    }

    fn steward_suggestions(&self, found: &Suggestions) -> El {
        let c = self.data.colors;
        let headline = match found.total {
            0 => "No saved suggestions".to_owned(),
            1 => "1 cleanup suggestion".to_owned(),
            n if n > 5 => format!("5 largest of {} suggestions", grouped(n)),
            n => format!("{n} cleanup suggestions"),
        };
        let list = col()
            .w_full()
            .gap(8.)
            .child(text(headline).font(LABEL).color(c.text));
        if found.total == 0 {
            return list;
        }
        let rows = found
            .proposals
            .iter()
            .take(5)
            .map(|item| self.steward_row(item));
        list.child(card(c, rows)).child(
            row()
                .w_full()
                .gap(8.)
                .center_y()
                .flex_wrap()
                .child(
                    text("Suggestions only · sizes may overlap")
                        .font(CAPTION)
                        .color(c.muted)
                        .grow(1.),
                )
                .child(outline(
                    "steward-review",
                    "Ask about cleanup",
                    c,
                    act(Input::AskSteward),
                )),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::duration;
    #[test]
    fn readable_time() {
        assert_eq!(duration(0), "0 min");
        assert_eq!(duration(1), "<1 min");
        assert_eq!(duration(120), "2 min");
        assert_eq!(duration(3780), "1h 3m");
    }
}
