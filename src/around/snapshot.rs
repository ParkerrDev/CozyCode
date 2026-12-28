//! Expensive observations stay outside the transaction that starts a turn.
use super::{brief, shell, span};
use crate::{Result, Store, check, mcp, run::Request, switches::Switch};
use rusqlite::Connection;
use std::{fmt::Write as _, time::Duration};

pub(super) fn personal(db: &Connection, id: i64) -> Result<bool> {
    Ok(Switch::Aware.on(db)?
        && Store::agent_control_in(db)?
        && Store::thread_reach_in(db, id)?.free()
        && db.query_row("SELECT parent IS NULL FROM threads WHERE id=?", [id], |r| {
            r.get(0)
        })?)
}

pub(super) fn roots(db: &Connection, id: i64) -> Result<Vec<String>> {
    let project = db.query_row("SELECT project FROM threads WHERE id=?", [id], |row| {
        row.get(0)
    })?;
    Store::context_roots(db, project, id)
}

impl Store {
    /// Refresh a local agent's context using the same scope as MCP.
    /// # Errors
    /// Rejects unknown sections or unavailable agent access.
    pub fn awareness(&self, id: i64, view: &str) -> Result<serde_json::Value> {
        check(
            self.agent_control()? && self.switch(Switch::Aware)? != 0,
            "Agent awareness is off.",
        )?;
        match view {
            "overview" => self.around(Some(id)).map(Into::into),
            "capabilities" => self.capabilities(id),
            "history" => self.recent_shell(id),
            _ => Err(crate::rpc::invalid(
                "Choose overview, capabilities or history",
            )),
        }
    }

    pub(crate) fn recent_shell(&self, id: i64) -> Result<serde_json::Value> {
        let db = self.db()?;
        check(
            personal(&db, id)? && Switch::ShellHistory.on(&db)?,
            "Shell history needs an enabled, full-access parent thread and both awareness switches.",
        )?;
        Ok(
            serde_json::json!({"commands":shell::read(&roots(&db,id)?,24),
            "note":"Background only. Arguments omitted. Times are Unix seconds where known."}),
        )
    }

    pub(crate) fn surroundings(&self, req: &Request) -> Result<Option<String>> {
        self.observe_input(req, false)
    }
    pub(crate) fn observe_input(&self, req: &Request, preview: bool) -> Result<Option<String>> {
        let Some(control) = req.control.as_ref() else {
            return Ok(None);
        };
        if !control.builtin {
            return Ok(None);
        }
        let db = self.db()?;
        let id = req.thread;
        let connected = mcp::reaches(&req.profile.command);
        let aware = Switch::Aware.on(&db)? && Self::agent_control_in(&db)?;
        let private = aware && !req.delegated && req.reach.free() && personal(&db, id)?;
        // Plain stdin providers have historically received the exact prompt.
        if !(connected
            || private
                && (matches!(req.profile.command.as_str(), "bs" | "actionshell")
                    || Switch::ShellHistory.on(&db)?))
        {
            return Ok(None);
        }
        let mut out = if aware {
            let commands = self
                .commands(Duration::from_millis(120))
                .unwrap_or_default();
            if preview {
                let mut writer = self.writer()?;
                let tx = writer.transaction()?;
                let note = brief(&tx, id, &commands, connected)?;
                tx.rollback()?;
                note
            } else {
                self.write(|db| brief(db, id, &commands, connected))?
            }
        } else {
            super::scratch_note(Switch::ScratchDays.read(&db)?)
        };
        if aware {
            let _ = self.observations(&mut out, &db, id);
            if private {
                let catalog = self.inventory(
                    id,
                    (&req.profile, &req.roots),
                    (control, &req.without),
                    req.lean,
                );
                catalog.describe(&mut out, connected);
                if Switch::ShellHistory.on(&db)? {
                    shell::describe(&mut out, &req.roots, connected);
                }
            }
        }
        Ok(Some(format!("\n\n<around-you>\n{out}\n</around-you>")))
    }

    pub(super) fn observations(&self, out: &mut String, db: &Connection, id: i64) -> Result<()> {
        #[cfg(target_os = "macos")]
        mac_resources(out);
        let places = roots(db, id)?;
        let path = places.first().map_or(self.directory(), |p| p.as_ref());
        if let Ok(stat) = rustix::fs::statvfs(path) {
            let bytes = stat.f_bavail.saturating_mul(stat.f_frsize);
            let _ = write!(
                out,
                "\nWorking disk: {} GB available.",
                crate::machine::gigabytes(bytes)
            );
        }
        if personal(db, id)? {
            crashes(out, db)?;
        }
        Ok(())
    }
}

#[derive(Debug)]
struct Crash {
    at: i64,
    pid: u32,
    program: String,
    signal: String,
}

fn crashes(out: &mut String, db: &Connection) -> Result<()> {
    let end = mcp::now();
    let mut query = db.prepare(
        "SELECT last_seen,pid,component,substr(symptom,30) FROM incidents
        WHERE pid IS NOT NULL AND symptom LIKE 'Process terminated by signal %'
        AND last_seen>=unixepoch()-86400 ORDER BY last_seen DESC LIMIT 8",
    )?;
    let rows = query.query_map([], |r| {
        Ok(Crash {
            at: r.get(0)?,
            pid: r.get(1)?,
            program: r.get(2)?,
            signal: r.get(3)?,
        })
    })?;
    let mut recent = rows.flatten().collect::<Vec<_>>();
    #[cfg(target_os = "linux")]
    recent.extend(journal());
    recent.sort_by_key(|c| std::cmp::Reverse(c.at));
    let mut seen = std::collections::BTreeSet::new();
    for crash in recent.iter().filter(|c| seen.insert(c.pid)).take(4) {
        let _ = write!(
            out,
            "\nCrash: {} (pid {}, {}, {} ago)",
            crash.program,
            crash.pid,
            crash.signal,
            span(end.saturating_sub(crash.at))
        );
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn journal() -> Vec<Crash> {
    let mut cmd = std::process::Command::new("/usr/bin/journalctl");
    cmd.env_clear()
        .stdin(std::process::Stdio::null())
        .args([
            "--no-pager",
            "--quiet",
            "--since=24 hours ago",
            "-n",
            "8",
            "-o",
            "json",
            "--output-fields=COREDUMP_COMM,COREDUMP_PID,COREDUMP_SIGNAL_NAME",
            "MESSAGE_ID=fc2e22bc6ee647b6b90729ab34a250b1",
        ])
        .arg(format!(
            "COREDUMP_UID={}",
            rustix::process::getuid().as_raw()
        ));
    let Ok((true, text)) = crate::actionshell::finish(cmd, Duration::from_millis(180)) else {
        return vec![];
    };
    text.lines().take(8).filter_map(from_json).collect()
}

#[cfg(target_os = "linux")]
fn from_json(raw: &str) -> Option<Crash> {
    let row: serde_json::Value = serde_json::from_str(raw).ok()?;
    let field = |key: &str| row.get(key)?.as_str();
    let program = field("COREDUMP_COMM")?;
    let signal = field("COREDUMP_SIGNAL_NAME")?;
    if !super::inventory::valid(program)
        || !signal.starts_with("SIG")
        || !signal
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        || signal.len() > 16
    {
        return None;
    }
    Some(Crash {
        at: field("__REALTIME_TIMESTAMP")?
            .parse::<i64>()
            .ok()?
            .div_euclid(1_000_000),
        pid: field("COREDUMP_PID")?.parse().ok()?,
        program: program.into(),
        signal: signal.into(),
    })
}

#[cfg(target_os = "macos")]
fn mac_resources(out: &mut String) {
    let read = |path: &str, args: &[&str]| {
        let mut cmd = std::process::Command::new(path);
        cmd.env_clear()
            .stdin(std::process::Stdio::null())
            .args(args);
        let (ok, reply) = crate::actionshell::finish(cmd, Duration::from_millis(150)).ok()?;
        ok.then_some(reply)
    };
    if let Some(info) = read("/usr/sbin/sysctl", &["-n", "vm.loadavg", "hw.memsize"])
        && let Some(pages) = read("/usr/bin/vm_stat", &[])
        && let Some(summary) = mac_summary(&info, &pages)
    {
        out.push_str(&summary);
    }
}

#[cfg(any(target_os = "macos", test))]
fn mac_summary(info: &str, pages: &str) -> Option<String> {
    let mut lines = info.lines();
    let load = lines
        .next()?
        .split_whitespace()
        .find_map(|n| n.parse::<f64>().ok())?;
    let total = crate::machine::gigabytes(lines.next()?.trim().parse().ok()?);
    let size = pages
        .lines()
        .next()?
        .split_whitespace()
        .find_map(|s| s.parse::<u64>().ok())?;
    let count = |key: &str| {
        pages.lines().take(64).find_map(|line| {
            line.strip_prefix(key)?
                .trim()
                .trim_end_matches('.')
                .parse::<u64>()
                .ok()
        })
    };
    let available = count("Pages free:")?.checked_add(count("Pages inactive:")?)?;
    let free = crate::machine::gigabytes(available.checked_mul(size)?);
    Some(format!(
        "\nComputer: one-minute load {load:.2}, {free} of {total} GB memory free or inactive."
    ))
}

#[cfg(test)]
#[test]
fn mac_load_and_memory_use_the_actual_page_size() {
    let stats = "Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages free: 50000.\nPages inactive: 50000.";
    let info = "{ 2.61 2.53 2.48 }\n17179869184";
    assert!(mac_summary(info, stats).is_some_and(|s| s.contains("load 2.61, 1.6 of 17.2")));
    assert!(mac_summary(info, "").is_none());
}
