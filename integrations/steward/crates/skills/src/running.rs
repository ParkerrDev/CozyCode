//! Which agents have a process running now, from `/proc/<pid>/comm`.
//!
//! One short read per process and nothing started. A process can call itself
//! anything, so this says which agent is likely being paid for, and nothing
//! that matters more than that.

use crate::model::Agent;
use std::io::Read as _;
use std::path::Path;

/// The most processes looked at.
pub const MAX_PROCESSES: usize = 65_536;

/// The agents with a live process, in [`Agent::ALL`] order.
#[must_use]
pub fn running(proc_root: &Path) -> Vec<Agent> {
    let Ok(listing) = std::fs::read_dir(proc_root) else {
        return Vec::new();
    };
    let mut live: Vec<Agent> = Vec::new();
    for entry in listing.flatten().take(MAX_PROCESSES) {
        let name = entry.file_name();
        let is_pid = name
            .to_str()
            .is_some_and(|text| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()));
        if !is_pid {
            continue;
        }
        let Some(comm) = comm(&entry.path().join("comm")) else {
            continue;
        };
        if let Some(agent) = Agent::ALL.into_iter().find(|agent| agent.comm() == comm)
            && !live.contains(&agent)
        {
            live.push(agent);
        }
        if live.len() == Agent::ALL.len() {
            break;
        }
    }
    live.sort();
    live
}

fn comm(path: &Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut text = String::new();
    file.take(64).read_to_string(&mut text).ok()?;
    Some(text.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_agents_by_their_process_name() {
        let proc_root = tempfile::tempdir().unwrap();
        for (pid, comm) in [
            ("1", "systemd\n"),
            ("20", "codex\n"),
            ("31", "claude\n"),
            ("self", "claude\n"),
        ] {
            std::fs::create_dir_all(proc_root.path().join(pid)).unwrap();
            std::fs::write(proc_root.path().join(pid).join("comm"), comm).unwrap();
        }
        assert_eq!(running(proc_root.path()), [Agent::Claude, Agent::Codex]);
        assert_eq!(running(&proc_root.path().join("none")), Vec::<Agent>::new());
    }
}
