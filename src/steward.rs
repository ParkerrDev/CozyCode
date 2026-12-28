//! Read a short local summary from the packaged Linux helper on demand.
use crate::{Result, install_dir, rpc};
use serde::Deserialize;
use std::{path::Path, time::Duration};

#[derive(Deserialize)]
pub struct ScreenTime {
    pub running: bool,
    pub today_seconds: u64,
    pub top_apps: Vec<App>,
}

#[derive(Deserialize)]
pub struct App {
    pub name: String,
    pub seconds: u64,
}

#[derive(Deserialize)]
pub struct Suggestions {
    pub total: u64,
    pub proposals: Vec<Suggestion>,
}

#[derive(Deserialize)]
pub struct Suggestion {
    pub title: String,
    pub detail: String,
    pub bytes: u64,
    pub risk: String,
    pub last_seen: i64,
}

pub struct Summary {
    pub time: Option<ScreenTime>,
    pub cleanup: Option<Suggestions>,
}

async fn read<T: serde::de::DeserializeOwned>(program: &Path, args: &[&str]) -> Result<T> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args).arg("--json");
    let text = rpc::bounded(cmd, None, Duration::from_secs(3)).await?;
    Ok(serde_json::from_str(&text)?)
}

/// Run on a worker thread. A missing report must never look like zero usage.
/// # Errors
/// Returns an error if the bundled program or both reports are unavailable.
pub fn summary() -> Result<Summary> {
    let program = install_dir()?.join("../share/omarchycode/integrations/bin/steward");
    crate::check(
        program.is_file(),
        "Steward is missing from this installation.",
    )?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let time = read(&program, &["status"]).await.ok();
            let cleanup = read(
                &program,
                &["prune", "list", "--status", "open", "--limit", "5"],
            )
            .await
            .ok();
            crate::check(
                time.is_some() || cleanup.is_some(),
                "Could not read Steward reports.",
            )?;
            Ok(Summary { time, cleanup })
        })
}
