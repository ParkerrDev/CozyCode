//! Human output: short, aligned text.
//!
//! These build strings and print nothing. The program prints them.

use crate::limits::Limits;
use crate::names::Names;
use crate::report::{AppsReport, DayReport, WeekReport, seconds};
use crate::status::Status;
use crate::store::AppTotal;
use crate::time::Day;

/// The widest a bar is drawn, in columns.
const BAR_WIDTH: usize = 20;
/// The widest an app's name is shown; longer ones are cut short.
const NAME_WIDTH: usize = 28;
/// The most apps listed before the rest are added up into one line.
const MAX_ROWS: usize = 10;
/// The apps named in the one-line summary of a status.
const SUMMARY_APPS: usize = 3;

/// A length of time as people say it: `3h 12m`, `45m`, `30s`.
#[must_use]
pub fn duration(seconds: u64) -> String {
    let hours = seconds / 3_600;
    let minutes = seconds % 3_600 / 60;
    if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m")
    } else if seconds > 0 {
        format!("{seconds}s")
    } else {
        "0m".to_string()
    }
}

/// A bar `value` out of `max` long, at least one block if there is any value.
fn bar(value: u64, max: u64) -> String {
    if value == 0 || max == 0 {
        return String::new();
    }
    let width = u64::try_from(BAR_WIDTH).unwrap_or(0);
    let blocks = value
        .saturating_mul(width)
        .checked_div(max)
        .unwrap_or(0)
        .clamp(1, width);
    "█".repeat(usize::try_from(blocks).unwrap_or(BAR_WIDTH))
}

fn shortened(name: &str) -> String {
    if name.chars().count() <= NAME_WIDTH {
        return name.to_string();
    }
    let kept: String = name.chars().take(NAME_WIDTH.saturating_sub(1)).collect();
    format!("{kept}…")
}

fn percent(part: u64, whole: u64) -> u64 {
    part.saturating_mul(100).checked_div(whole).unwrap_or(0)
}

/// Rows of (name, seconds) as a table with the share of `total` and a bar.
fn table(rows: &[(String, u64)], total: u64) -> String {
    let (listed, rest) = rows.split_at_checked(MAX_ROWS).unwrap_or((rows, &[]));
    let mut rows: Vec<(String, u64)> = listed.iter().map(|(n, s)| (shortened(n), *s)).collect();
    // Bars are as long as the largest app's; the others added up may be more
    // than that, and stop at full.
    let longest = rows.iter().map(|(_, s)| *s).max().unwrap_or(0);
    let others = rest
        .iter()
        .fold(0_u64, |sum, (_, s)| sum.saturating_add(*s));
    if others > 0 {
        rows.push((format!("{} others", rest.len()), others));
    }
    let name_width = rows
        .iter()
        .map(|(n, _)| n.chars().count())
        .max()
        .unwrap_or(0);
    let time_width = rows
        .iter()
        .map(|(_, s)| duration(*s).len())
        .max()
        .unwrap_or(0);
    let lines: Vec<String> = rows
        .iter()
        .map(|(name, seconds)| {
            let line = format!(
                "  {name:<name_width$}  {:>time_width$}  {:>3}%  {}",
                duration(*seconds),
                percent(*seconds, total),
                bar(*seconds, longest),
            );
            format!("{}\n", line.trim_end())
        })
        .collect();
    lines.concat()
}

fn rows(totals: &[AppTotal], names: &Names) -> Vec<(String, u64)> {
    totals
        .iter()
        .map(|total| (names.display(&total.app), seconds(total.millis)))
        .collect()
}

/// `steward today`.
#[must_use]
pub fn today(report: &DayReport, names: &Names) -> String {
    let total = seconds(report.millis);
    let mut text = format!("Today, {}: {}\n", report.day.label(), duration(total));
    if report.apps.is_empty() {
        text.push_str("\nNothing recorded yet.\n");
    } else {
        text.push('\n');
        text.push_str(&table(&rows(&report.apps, names), total));
    }
    text
}

/// `steward week`.
#[must_use]
pub fn week(report: &WeekReport, today: Day) -> String {
    let total = seconds(report.millis());
    let days = u64::try_from(report.days.len()).unwrap_or(1).max(1);
    let mut text = format!(
        "Last {} days: {}, {} a day\n\n",
        report.days.len(),
        duration(total),
        duration(total.checked_div(days).unwrap_or(0))
    );
    let longest = report
        .days
        .iter()
        .map(|d| seconds(d.millis))
        .max()
        .unwrap_or(0);
    let time_width = report
        .days
        .iter()
        .map(|d| duration(seconds(d.millis)).len())
        .max()
        .unwrap_or(0);
    let lines = report.days.iter().map(|day| {
        let secs = seconds(day.millis);
        let mark = if day.day == today { "  today" } else { "" };
        let line = format!(
            "  {:<10}  {:>time_width$}  {}{mark}",
            day.day.label(),
            duration(secs),
            bar(secs, longest),
        );
        format!("{}\n", line.trim_end())
    });
    text.extend(lines);
    text
}

/// `steward apps`.
#[must_use]
pub fn apps(report: &AppsReport, names: &Names) -> String {
    let total = seconds(report.millis);
    let span = if report.days == 1 {
        "Today".to_string()
    } else {
        format!("Last {} days", report.days)
    };
    let mut text = format!("{span}, by app: {}\n", duration(total));
    if report.apps.is_empty() {
        text.push_str("\nNothing recorded.\n");
    } else {
        text.push('\n');
        text.push_str(&table(&rows(&report.apps, names), total));
    }
    text
}

/// `steward status`.
#[must_use]
pub fn status(status: &Status, names: &Names) -> String {
    let first = match (status.running, status.present, status.app.as_deref()) {
        (false, ..) => {
            "Not running. Start it with: systemctl --user enable --now steward".to_string()
        }
        (true, true, Some(app)) => format!("Running. You are here, in {}.", names.display(app)),
        (true, true, None) => "Running. You are here; no window has focus.".to_string(),
        (true, false, _) => "Running. You are away.".to_string(),
    };
    let tops: Vec<String> = status
        .top_apps
        .iter()
        .take(SUMMARY_APPS)
        .map(|app| format!("{} {}", names.display(&app.app), duration(app.seconds)))
        .collect();
    let when = if status.running {
        "Today"
    } else {
        "Today so far"
    };
    let summary = if tops.is_empty() {
        String::new()
    } else {
        format!(" ({})", tops.join(", "))
    };
    let second = format!("{when}: {}{summary}", duration(status.today_seconds));
    format!("{first}\n{second}\n")
}

/// `steward limits`: each limit beside what has been used today.
#[must_use]
pub fn limits(limits: &Limits, today: &[AppTotal], names: &Names) -> String {
    if limits.is_empty() {
        return "No limits set. Add one with: steward limit APP MINUTES\n".to_string();
    }
    let width = limits
        .iter()
        .map(|(app, _)| names.display(app).chars().count())
        .max()
        .unwrap_or(0);
    let mut text = String::from("Daily limits, and today's time in each:\n\n");
    let lines = limits.iter().map(|(app, minutes)| {
        let used: u64 = today
            .iter()
            .filter(|total| total.app.to_lowercase() == app)
            .fold(0, |sum, total| sum.saturating_add(seconds(total.millis)));
        let allowed = u64::from(minutes).saturating_mul(60);
        let mark = if used >= allowed { ", passed" } else { "" };
        format!(
            "  {:<width$}  {:>7} a day  {} today{mark}\n",
            names.display(app),
            duration(allowed),
            duration(used),
        )
    });
    text.extend(lines);
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::{AppSeconds, SCHEMA};
    use crate::store::DayTotal;
    use crate::time::{HOUR, MINUTE, Millis};

    fn total(app: &str, millis: Millis) -> AppTotal {
        AppTotal {
            app: app.into(),
            millis,
        }
    }

    fn day(text: &str) -> Day {
        Day::parse(text).unwrap()
    }

    #[test]
    fn durations_read_the_way_people_say_them() {
        assert_eq!(duration(0), "0m");
        assert_eq!(duration(9), "9s");
        assert_eq!(duration(59), "59s");
        assert_eq!(duration(60), "1m");
        assert_eq!(duration(3_599), "59m");
        assert_eq!(duration(3_600), "1h 0m");
        assert_eq!(duration(11_520), "3h 12m");
        assert_eq!(duration(360_000), "100h 0m");
    }

    #[test]
    fn a_bar_is_proportional_and_never_empty_for_something() {
        assert_eq!(bar(0, 10), "");
        assert_eq!(bar(5, 0), "");
        assert_eq!(bar(1, 1_000_000).chars().count(), 1);
        assert_eq!(bar(10, 10).chars().count(), BAR_WIDTH);
        assert_eq!(bar(5, 10).chars().count(), BAR_WIDTH / 2);
    }

    #[test]
    fn today_lists_the_apps_aligned_with_their_share() {
        let report = DayReport {
            day: day("2026-10-10"),
            millis: 3 * HOUR + 12 * MINUTE,
            apps: vec![
                total("kitty", 100 * MINUTE),
                total("brave-browser", 62 * MINUTE),
                total("code", 30 * MINUTE),
            ],
        };
        let names = Names::none();
        let expected = "\
Today, Sat 10 Oct: 3h 12m

  kitty          1h 40m   52%  ████████████████████
  brave-browser   1h 2m   32%  ████████████
  code              30m   15%  ██████
";
        assert_eq!(today(&report, &names), expected);
    }

    #[test]
    fn many_apps_are_cut_to_ten_and_the_rest_added_up() {
        let apps: Vec<AppTotal> = (0..14)
            .map(|n| total(&format!("app{n:02}"), 60_000))
            .collect();
        let report = DayReport {
            day: day("2026-10-10"),
            millis: 14 * MINUTE,
            apps,
        };
        let text = today(&report, &Names::none());
        assert_eq!(text.lines().count(), 2 + 10 + 1, "{text}");
        assert!(text.contains("4 others"), "{text}");
    }

    #[test]
    fn a_long_name_is_cut_with_an_ellipsis() {
        let name = "chrome-a-very-long-web-app-name.example.com__-Default";
        let report = DayReport {
            day: day("2026-10-10"),
            millis: MINUTE,
            apps: vec![total(name, MINUTE)],
        };
        let text = today(&report, &Names::none());
        assert!(text.contains("chrome-a-very-long-web-app-…"), "{text}");
        assert!(!text.contains(name), "{text}");
    }

    #[test]
    fn an_empty_day_says_so() {
        let report = DayReport {
            day: day("2026-10-10"),
            millis: 0,
            apps: vec![],
        };
        assert_eq!(
            today(&report, &Names::none()),
            "Today, Sat 10 Oct: 0m\n\nNothing recorded yet.\n"
        );
    }

    #[test]
    fn the_week_marks_today_and_scales_the_bars_to_the_busiest_day() {
        let last = day("2026-10-10");
        let days = (0..7_u32)
            .rev()
            .map(|back| DayTotal {
                day: last.minus_days(back),
                millis: if back == 0 { 3 * HOUR } else { HOUR },
            })
            .collect();
        let text = week(&WeekReport { days }, day("2026-10-10"));
        assert!(
            text.starts_with("Last 7 days: 9h 0m, 1h 17m a day\n\n"),
            "{text}"
        );
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 2 + 7);
        assert!(lines[2].starts_with("  Sun 4 Oct"), "{text}");
        assert!(lines[8].ends_with("today"), "{text}");
        assert_eq!(lines[8].matches('█').count(), BAR_WIDTH);
        assert_eq!(lines[2].matches('█').count(), BAR_WIDTH / 3);
    }

    #[test]
    fn apps_over_a_stretch_say_how_long_a_stretch() {
        let report = AppsReport {
            from: day("2026-10-04"),
            to: day("2026-10-10"),
            days: 7,
            millis: 2 * HOUR,
            apps: vec![total("kitty", 2 * HOUR)],
        };
        assert!(apps(&report, &Names::none()).starts_with("Last 7 days, by app: 2h 0m\n\n  kitty"));
        let one = AppsReport { days: 1, ..report };
        assert!(apps(&one, &Names::none()).starts_with("Today, by app: 2h 0m"));
    }

    fn running(present: bool, app: Option<&str>) -> Status {
        Status {
            schema: SCHEMA,
            running: true,
            present,
            app: app.map(str::to_string),
            today_seconds: 11_520,
            top_apps: vec![
                AppSeconds {
                    app: "kitty".into(),
                    name: "kitty".into(),
                    seconds: 6_000,
                },
                AppSeconds {
                    app: "brave-browser".into(),
                    name: "brave-browser".into(),
                    seconds: 3_720,
                },
            ],
            date: "2026-10-10".into(),
            updated: 0,
        }
    }

    #[test]
    fn the_status_says_where_you_are_and_how_the_day_is_going() {
        let names = Names::none();
        assert_eq!(
            status(&running(true, Some("kitty")), &names),
            "Running. You are here, in kitty.\nToday: 3h 12m (kitty 1h 40m, brave-browser 1h 2m)\n"
        );
        assert!(
            status(&running(true, None), &names).starts_with("Running. You are here; no window")
        );
        assert!(
            status(&running(false, Some("kitty")), &names).starts_with("Running. You are away.")
        );
        let stopped = Status {
            running: false,
            present: false,
            app: None,
            ..running(true, None)
        };
        let text = status(&stopped, &names);
        assert!(
            text.starts_with("Not running. Start it with: systemctl --user enable --now steward\n"),
            "{text}"
        );
        assert!(text.contains("Today so far: 3h 12m"), "{text}");
    }

    #[test]
    fn limits_sit_beside_the_days_use_and_say_when_one_is_passed() {
        let mut set = Limits::default();
        assert!(limits(&set, &[], &Names::none()).starts_with("No limits set."));
        set.set("brave-browser", 60).unwrap();
        set.set("kitty", 30).unwrap();
        let text = limits(
            &set,
            &[
                total("Brave-browser", 42 * MINUTE),
                total("kitty", 35 * MINUTE),
            ],
            &Names::none(),
        );
        assert!(
            text.contains("brave-browser    1h 0m a day  42m today\n"),
            "{text}"
        );
        assert!(
            text.contains("kitty              30m a day  35m today, passed\n"),
            "{text}"
        );
    }
}
