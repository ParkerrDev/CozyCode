//! Account-specific usage resets, including accounts without quota windows.
use super::{
    Input, credits_line,
    groups::{Group, ticket},
    now, time_until,
    view::{SMALL, act, outline},
};
use crate::{
    Studio,
    controls::{CAPTION, button},
};
use omarchycode::UsageAccount;
use rune::{El, col, row, text};

impl Studio {
    /// A report from a separate collector cannot establish the login to use.
    fn can_review_reset(&self, a: &UsageAccount) -> bool {
        a.signed_in
            && matches!(a.command.as_str(), "codex" | "claude")
            && self
                .data
                .profiles
                .iter()
                .find(|p| p.name == a.name)
                .map_or(a.added, |p| p.command == a.command && p.can_reset())
    }

    /// Check again once the first credit has expired, even if more were cached.
    pub(crate) fn reset_available(&self, a: &UsageAccount, at: i64) -> bool {
        a.credits.unwrap_or_default() > 0
            && a.credit_expires
                .as_deref()
                .is_none_or(|s| time_until(s, at).is_some())
            && self.can_review_reset(a)
    }

    pub fn ready_resets(&self) -> Vec<UsageAccount> {
        let at = now();
        let mut ready: Vec<_> = self
            .usage_groups()
            .into_iter()
            .flat_map(|g| g.accounts)
            .filter(|a| a.enabled && self.reset_available(a, at))
            .collect();
        ready.sort_by_key(|a| {
            a.credit_expires
                .as_deref()
                .and_then(|s| time_until(s, at))
                .unwrap_or(i64::MAX)
        });
        ready
    }

    /// Open the chooser so an aggregate count never selects a particular login.
    pub fn reset_line(&self) -> Option<El> {
        let c = self.data.colors;
        let ready = self.ready_resets();
        let first = ready.first()?;
        let credits = ready
            .iter()
            .filter_map(|a| a.credits)
            .fold(0, u64::saturating_add);
        let title = if ready.len() == 1 {
            format!("Reset ready on {}", self.account_label(&first.name))
        } else {
            format!("Resets on {} accounts", ready.len())
        };
        let at = now();
        let help = ready
            .iter()
            .take(32)
            .map(|a| format!("{}: {}", self.account_label(&a.name), credits_line(a, at)))
            .collect::<Vec<_>>()
            .join("\n");
        Some(
            button("reset-ready", title.clone(), c, act(Input::Toggle))
                .h(30.)
                .fill(c.signal.alpha(0.12))
                .border(1., c.signal.alpha(0.35))
                .help(help)
                .child(ticket(c, credits))
                .child(
                    text(title)
                        .font(CAPTION)
                        .color(c.text)
                        .grow(1.)
                        .min_w(0.)
                        .shrink()
                        .truncate(),
                )
                .child(text("View").font(CAPTION).color(c.signal)),
        )
    }

    /// The same controls are available on the full page and in the popup.
    pub(super) fn reset_rows(&self, group: &Group, at: i64) -> Option<El> {
        let mut accounts = group
            .accounts
            .iter()
            .filter(|a| self.can_review_reset(a))
            .take(32)
            .peekable();
        accounts.peek()?;
        Some(
            col()
                .gap(4.)
                .children(accounts.map(|a| self.reset_row(a, at))),
        )
    }

    fn reset_row(&self, a: &UsageAccount, at: i64) -> El {
        let c = self.data.colors;
        let ready = self.reset_available(a, at);
        let label = if ready { "Use reset" } else { "Check" };
        let action = if ready {
            "Review reset"
        } else {
            "Check for resets"
        };
        let info = match (a.command.as_str(), ready || a.credits == Some(0)) {
            ("claude", true) => format!("Last reported · {}", credits_line(a, at)),
            ("claude", false) => "No recent reset balance".to_owned(),
            (_, true) => credits_line(a, at),
            (_, false) => "Check for usage resets".to_owned(),
        };
        let name = self.account_label(&a.name);
        let mut details = col()
            .grow(1.)
            .min_w(0.)
            .shrink()
            .child(text(a.name.clone()).font(CAPTION).color(c.text).truncate())
            .child(text(info.clone()).font(SMALL).color(c.muted).wrap());
        if !a.enabled {
            details = details.child(text("Off in model picker").font(SMALL).color(c.muted));
        }
        row()
            .gap(8.)
            .center_y()
            .px(4.)
            .help(format!("{name}: {info}"))
            .children(ready.then(|| ticket(c, a.credits.unwrap_or_default())))
            .child(details)
            .child(
                outline(
                    format!("limits-reset-{}", a.name),
                    label,
                    c,
                    act(Input::Use(a.name.clone())),
                )
                .label(format!("{action} for {name}"))
                .disabled(self.accounts.limits.busy.is_some()),
            )
    }

    pub(super) fn reset_status(&self) -> Option<El> {
        let state = &self.accounts.limits;
        let (name, message) = match (&state.busy, &state.status) {
            (Some(name), _) => (name, "Using reset…"),
            (None, Some((name, message))) => (name, message.as_str()),
            _ => return None,
        };
        let c = self.data.colors;
        Some(
            text(format!("{}: {message}", self.account_label(name)))
                .key("limits-status")
                .role("status")
                .font(CAPTION)
                .color(c.text)
                .wrap(),
        )
    }
}

#[cfg(test)]
mod tests {
    use crate::check::{click, open};
    use anyhow::Result;

    #[test]
    fn a_ready_reset_stands_over_the_usage_until_it_is_used() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut rt = open(&dir, (1420., 900.))?;
        assert!(rt.find("reset-ready").is_none());
        rt.update(|s, _| s.data.usage = crate::limits::sample_accounts());
        rt.frame(0.);
        assert!(rt.find("reset-ready").is_some());
        // The aggregate opens the account chooser. It never spends a reset.
        click(&mut rt, "reset-ready")?;
        assert!(rt.find("usage-popup").is_some());
        assert!(rt.find("limits-reset-Hydronautica").is_some());
        assert!(rt.find("limits-dialog").is_none());
        assert!(
            rt.state
                .ready_resets()
                .first()
                .is_some_and(|a| a.credits > Some(0))
        );
        rt.update(|s, _| s.data.usage.iter_mut().for_each(|a| a.credits = Some(0)));
        rt.frame(0.);
        rt.settle_all();
        assert!(rt.find("reset-ready").is_none());
        Ok(())
    }

    #[test]
    fn both_providers_offer_a_check_even_without_windows() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut rt = open(&dir, (1420., 900.))?;
        rt.update(|s, tx| {
            let account = |name: &str, command: &str| omarchycode::UsageAccount {
                name: name.into(),
                command: command.into(),
                enabled: true,
                signed_in: true,
                ..Default::default()
            };
            s.data.overview.providers.clear();
            s.data.usage = vec![account("Codex", "codex")];
            s.data.accounts = vec![account("Claude", "claude")];
            s.accounts.limits.status = Some(("Claude".into(), "No resets available.".into()));
            s.open_limits(tx);
            tx.settle();
        });
        rt.frame(0.);
        for key in ["limits-reset-Codex", "limits-reset-Claude", "limits-status"] {
            assert!(rt.find(key).is_some(), "{key}");
        }
        assert_eq!(
            rt.state.ready_resets(),
            Vec::<omarchycode::UsageAccount>::new()
        );
        Ok(())
    }

    #[test]
    fn expired_signed_out_and_mapped_reports_do_not_offer_a_reset() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut rt = open(&dir, (1420., 900.))?;
        let mut account = omarchycode::UsageAccount {
            name: "Codex".into(),
            command: "codex".into(),
            enabled: true,
            signed_in: true,
            credits: Some(1),
            credit_expires: Some("2000-01-01T00:00:00Z".into()),
            ..Default::default()
        };
        let at = super::now();
        assert!(!rt.state.reset_available(&account, at));
        account.credit_expires = None;
        assert!(rt.state.reset_available(&account, at));
        account.enabled = false;
        assert!(rt.state.can_review_reset(&account));
        account.signed_in = false;
        assert!(!rt.state.can_review_reset(&account));
        account.signed_in = true;
        rt.update(|s, _| {
            for profile in s.data.profiles.iter_mut().filter(|p| p.name == "Codex") {
                profile.usage_account = Some("Office".into());
            }
        });
        assert!(!rt.state.can_review_reset(&account));
        Ok(())
    }

    #[test]
    fn cancelling_a_review_over_chat_returns_to_usage() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut rt = open(&dir, (1420., 900.))?;
        rt.update(|s, tx| {
            s.accounts.limits.open = true;
            s.accounts.limits.sample_review("Codex");
            tx.settle();
        });
        rt.frame(0.);
        assert!(rt.find("limits-dialog").is_some());
        assert!(rt.find("usage-popup").is_none());
        click(&mut rt, "limits-cancel")?;
        assert!(!rt.state.accounts.limits.reviewing());
        assert!(rt.find("usage-popup").is_some());
        Ok(())
    }
}
