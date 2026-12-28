//! Zed's agent panel: `~/.local/share/zed/threads/threads.db`, table
//! `threads` (`id`, `summary`, `updated_at`, `created_at`, `folder_paths`,
//! and `data`, the thread compressed in a format named by `data_type`). The
//! threads are listed from the other columns and are report-only: they live
//! in one database Zed holds open, and the transcript is not read.

use crate::db;
use crate::model::{ContextSize, Conversation, Listing, Removal, Tool};
use crate::util;
use std::path::Path;

const MAX_ROWS: i64 = 50_000;

/// Lists Zed's threads.
pub fn read(data_home: &Path, out: &mut Listing) {
    let path = data_home.join("zed/threads/threads.db");
    if !path.is_file() {
        return;
    }
    if let Err(error) = read_db(&path, out) {
        out.notes.push(format!("Zed threads not read: {error}"));
    }
}

fn read_db(path: &Path, out: &mut Listing) -> Result<(), db::DbError> {
    let db = db::open(path)?;
    let mut statement = db
        .conn
        .prepare(
            "SELECT id, summary, updated_at, created_at, folder_paths, length(data) \
             FROM threads ORDER BY id LIMIT ?1",
        )
        .map_err(|error| db.error(error))?;
    let rows = statement
        .query_map([MAX_ROWS], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })
        .map_err(|error| db.error(error))?;
    for (id, summary, updated, created, folders, bytes) in rows.flatten() {
        let bytes: u64 = bytes.try_into().unwrap_or(0);
        out.conversations.push(Conversation {
            tool: Tool::Zed,
            id,
            title: util::title(Some(&summary), &util::Prompts::default()),
            project: folders.and_then(|text| text.lines().next().map(str::to_owned)),
            created: created.as_deref().and_then(util::parse_time),
            last_activity: util::parse_time(&updated),
            messages: 0,
            partial: true,
            bytes,
            context: ContextSize {
                tokens: util::estimate_tokens(bytes.saturating_mul(4)),
                estimated: true,
            },
            parent: None,
            files: Vec::new(),
            database: Some(path.to_path_buf()),
            removal: Removal::ReportOnly {
                why: "Zed keeps its threads compressed in one database it holds open; delete the thread in Zed".to_owned(),
            },
            prompts: String::new(),
        });
    }
    Ok(())
}
