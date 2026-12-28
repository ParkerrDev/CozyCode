//! Save only image parts from structured tool results. The activity log
//! keeps short references. The bytes expire with the thread's scratch space.
use crate::{Tool, ToolState};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::Value;
use std::{io::Write, path::Path};

const PER_TURN: usize = 32 * 1024 * 1024;
const ENCODED: usize = 12 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Captures {
    used: usize,
    count: usize,
}

fn encoded(part: &Value) -> Option<&str> {
    let part = part
        .get("content")
        .filter(|v| v.is_object())
        .unwrap_or(part);
    match part.get("type")?.as_str()? {
        "image" => part
            .get("data")
            .or_else(|| part.pointer("/source/data"))?
            .as_str(),
        "inputImage" | "input_image" | "image_url" | "file" => {
            let url = ["/imageUrl", "/image_url/url", "/image_url", "/url"]
                .iter()
                .find_map(|key| part.pointer(key)?.as_str())?;
            url.strip_prefix("data:image/")?
                .split_once(";base64,")
                .map(|(_, data)| data)
        }
        _ => None,
    }
}

impl Captures {
    pub(super) fn keep(&mut self, tool: &mut Tool, content: Option<&Value>, dir: Option<&Path>) {
        let (Some(parts), Some(dir)) = (content.and_then(Value::as_array), dir) else {
            return;
        };
        if tool.state != ToolState::Completed {
            return;
        }
        for data in parts.iter().take(64).filter_map(encoded).take(4) {
            if let Some(name) = self.save(data, dir)
                && !tool.body.captures.contains(&name)
            {
                tool.body.captures.push(name);
            }
        }
    }

    fn save(&mut self, data: &str, dir: &Path) -> Option<String> {
        if data.len() > ENCODED || self.count >= 64 || self.used >= PER_TURN {
            return None;
        }
        let bytes = STANDARD.decode(data).ok()?;
        let ext = match crate::files::attachment_type::image_type(&bytes)? {
            "image/png" => "png",
            "image/jpeg" => "jpg",
            "image/webp" => "webp",
            "image/gif" => "gif",
            _ => return None,
        };
        let used = self
            .used
            .checked_add(bytes.len())
            .filter(|n| *n <= PER_TURN)?;
        let name = format!("capture-{}.{ext}", blake3::hash(&bytes).to_hex());
        let mut file = tempfile::NamedTempFile::new_in(dir).ok()?;
        file.write_all(&bytes).ok()?;
        if let Err(e) = file.persist_noclobber(dir.join(&name))
            && e.error.kind() != std::io::ErrorKind::AlreadyExists
        {
            return None;
        }
        self.count = self.count.saturating_add(1);
        self.used = used;
        Some(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bounded_image_results_are_private_and_deduplicated() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut captures = Captures::default();
        let mut tool = Tool::new("browser_screenshot", ToolState::Completed).carry("page", "text");
        let png = include_bytes!("../../website/images/icon.png");
        let data = STANDARD.encode(png);
        let parts = json!([
            {"type":"image","data":data},
            {"type":"inputImage","imageUrl":format!("data:image/png;base64,{data}")},
            {"type":"image","source":{"data":data}},
            {"type":"image","data":STANDARD.encode(b"not a picture")},
            {"type":"text","text":"![image](/example.png)"}
        ]);
        captures.keep(&mut tool, Some(&parts), Some(dir.path()));
        assert_eq!(tool.body.captures.len(), 1);
        let Some(name) = tool.body.captures.first() else {
            anyhow::bail!("missing image")
        };
        assert_eq!(std::fs::read(dir.path().join(name))?, png);
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
        assert_eq!(tool.body.output, "text");
        captures.used = PER_TURN;
        assert!(captures.save(&data, dir.path()).is_none());
        Ok(())
    }
}
