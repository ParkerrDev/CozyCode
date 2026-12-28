use super::{field, selected, summarize, usage_file};
use crate::{Profile, Provider, Result, Store, quota};
use serde_json::{Value, json};
use std::collections::HashSet;

impl Profile {
    /// A collector selector alone does not identify a login we can use.
    #[must_use]
    pub fn can_reset(&self) -> bool {
        matches!(self.command.as_str(), "codex" | "claude")
            && self.usage_account.is_none()
            && (self.home.is_some() || self.usage_file.is_none())
    }
}

impl Store {
    /// Render the enabled subscriptions without exporting account paths, secrets or model logs.
    /// # Errors
    /// Returns configuration errors.
    pub fn usage_panel(&self) -> Result<Value> {
        let enabled = self.profiles()?;
        let (profiles, readings) = views(&enabled);
        let groups = quota::groups(
            (&self.codex_usage()?, &self.other_usage()?),
            &readings,
            &enabled,
        );
        let groups: Vec<_> = groups.iter().filter_map(panel_group).collect();
        Ok(json!({"profiles":profiles,"groups":groups,"files":self.watched_files()?}))
    }

    pub(crate) fn usage_profiles(&self) -> Result<Vec<Value>> {
        Ok(views(&self.profiles()?).0)
    }
}

// Keep the account rows for launch, reset and old widgets. Only the shared
// quota code decides which readings contribute to the summary.
fn panel_group(group: &quota::Group) -> Option<Value> {
    let accounts: Vec<_> = group
        .accounts
        .iter()
        .filter(|a| a.enabled)
        .take(64)
        .map(|account| &account.name)
        .collect();
    if accounts.is_empty() {
        return None;
    }
    let segments: Vec<_> = group
        .measured()
        .map(|(a, w)| {
            json!({
                "name":a.name,"left":quota::left(w),"label":w.label,"end":w.resets_at,
                "credits":a.credits.unwrap_or_default()
            })
        })
        .collect();
    Some(
        json!({"title":group.title,"accounts":accounts,"segments":segments,
                "left":group.remaining(),"credits":group.credits()}),
    )
}

fn views(enabled: &[Profile]) -> (Vec<Value>, Vec<Provider>) {
    let mut seen = HashSet::new();
    let mut readings = Vec::new();
    let mut profiles = Vec::new();
    for profile in enabled.iter().take(64) {
        let file = usage_file(profile);
        let reading = file
            .as_ref()
            .ok_or("Unsupported")
            .and_then(|path| selected(path, profile));
        let row = reading.as_ref().ok().map(|(data, _)| data);
        let tier = row
            .and_then(|data| field(data, "tierLabel"))
            .map(str::to_owned);
        let today = row.and_then(|data| {
            let stamp = field(data, "updatedAt")?;
            let tokens = data.get("todayTotalTokens")?.as_u64()?;
            let id = field(data, "id").or(profile.usage_account.as_deref());
            seen.insert((file.as_ref()?.clone(), id.map(str::to_owned)))
                .then(|| json!({"tokens":tokens,"stamp":stamp}))
        });
        let reset = profile.command == "codex" && profile.can_reset();
        let summary = summarize(profile.name.clone(), reading);
        let mut view = json!(summary);
        if let Some(values) = view.as_object_mut() {
            values.insert("limits".into(), json!(summary.limits));
            values.insert("tier".into(), json!(tier));
            values.insert("today".into(), json!(today));
            values.insert("canReset".into(), json!(reset));
            let icon = match profile.command.as_str() {
                "omarchycode" | "cozycode" | "boocode" | "p3code" | "tasto" | "pbraincode"
                    if profile.args.first().is_some_and(|a| a == "tool") =>
                {
                    "chatgpt"
                }
                name if name.len() <= 32
                    && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') =>
                {
                    name
                }
                _ => "",
            };
            values.insert("icon".into(), json!(icon));
        }
        readings.push(summary);
        profiles.push(view);
    }
    (profiles, readings)
}
