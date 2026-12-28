use crate::{Result, Store, check};
use rusqlite::params;

#[derive(Clone)]
pub struct TurnPreview {
    pub prompt: String,
    pub reply: Option<String>,
    pub before: Option<i64>,
}

impl Store {
    /// Find the next distinct sent prompt without loading replies or files.
    /// # Errors
    /// Reports a storage error while walking the thread.
    pub fn recall_prompt(
        &self,
        thread: i64,
        at: Option<i64>,
        current: &str,
        older: bool,
    ) -> Result<Option<(i64, String)>> {
        use crate::mentions::{Kind, replaced};
        let db = self.db()?;
        let direction = if older {
            "id < ?2 ORDER BY id DESC"
        } else {
            "id > ?2 ORDER BY id ASC"
        };
        let mut query = db.prepare_cached(&format!(
            "SELECT id,body FROM current_messages WHERE thread=?1 AND role='user'
             AND body!=?3 AND {direction} LIMIT 4096"
        ))?;
        let mut rows = query.query(params![thread, at.unwrap_or(i64::MAX), crate::goal::GO_ON])?;
        for _ in 0..4096 {
            let Some(row) = rows.next()? else { break };
            let body: String = row.get(1)?;
            let body = body
                .strip_suffix(crate::fallback::RESUME)
                .unwrap_or(&body)
                .trim();
            let body = body.strip_prefix("Ultrathink:\n").unwrap_or(body);
            let text = replaced(body, |m| {
                matches!(m.kind, Kind::Image(_) | Kind::File(_)).then(String::new)
            });
            let text = text.trim();
            if !text.is_empty()
                && text != current
                && text != "Review the attached files."
                && !text.starts_with("PLEASE IMPLEMENT THIS PLAN:\n")
                && !text.starts_with("[User attached one or more files without additional text.")
                && text != crate::goal::GO_ON
            {
                return Ok(Some((row.get(0)?, text.to_owned())));
            }
        }
        Ok(None)
    }

    /// Prompt anchors for navigation across desktop pages, in conversation order.
    /// # Errors
    /// Reports storage errors.
    pub fn turn_anchors(&self, thread: i64) -> Result<Vec<i64>> {
        let db = self.db()?;
        let mut query = db.prepare(
            "SELECT id FROM current_messages WHERE thread=? AND role='user' ORDER BY id DESC LIMIT 4096",
        )?;
        let mut ids = query
            .query_map([thread], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ids.reverse();
        Ok(ids)
    }

    /// Fetch just the hovered turn and a page cursor that keeps the prompt in view.
    /// # Errors
    /// Rejects stale, foreign or non-user anchors.
    pub fn turn_preview(&self, thread: i64, anchor: i64) -> Result<TurnPreview> {
        let mut db = self.db()?;
        let tx = db.transaction()?;
        let (prompt,reply)=tx.query_row(
            "SELECT substr(body,1,1500),
             (SELECT substr(body,1,1500) FROM current_messages WHERE thread=?1 AND id>?2
                AND id<coalesce((SELECT min(id) FROM current_messages WHERE thread=?1 AND role='user' AND id>?2),9223372036854775807)
                AND role='assistant' AND length(trim(body,char(9,10,13,32)))>0 ORDER BY id DESC LIMIT 1)
             FROM current_messages WHERE thread=?1 AND role='user' AND id=?2",
            params![thread,anchor],|r| Ok((r.get(0)?,r.get(1)?)))?;
        let mut q = tx.prepare(
            "SELECT id,length(cast(body AS blob)) FROM current_messages
             WHERE thread=? AND id>=? ORDER BY id LIMIT 33",
        )?;
        let range = q.query_map(params![thread, anchor], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        })?;
        let mut bytes = 0i64;
        let mut before = None;
        for (i, row) in range.enumerate().take(33) {
            let (id, len) = row?;
            bytes = bytes.saturating_add(len);
            if i == 32 || bytes > 32 * 1024 * 1024 {
                check(i > 0, "Message exceeds the desktop page limit")?;
                before = Some(id);
                break;
            }
        }
        Ok(TurnPreview {
            prompt,
            reply,
            before,
        })
    }
}
