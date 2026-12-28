//! Images in activity belong to the call that produced them. Neither its
//! command nor its text result is Markdown. Never scan either for links.
use super::words::Sort;
use crate::{
    Studio,
    controls::{CAPTION, Icon},
    pictures::{Input, Source, media},
};
use omarchycode::{Tool, ToolState};
use rune::{El, ImageMenu, Tx, el, row, text};
use std::path::{Path, PathBuf};

fn capture(name: &str) -> bool {
    let Some((digest, ext)) = name
        .strip_prefix("capture-")
        .and_then(|n| n.split_once('.'))
    else {
        return false;
    };
    matches!(ext, "png" | "jpg" | "webp" | "gif")
        && digest.len() == 64
        && digest.bytes().all(|c| c.is_ascii_hexdigit())
}

fn image_path(path: &str, root: Option<&str>) -> Option<PathBuf> {
    if path.contains(['\n', '\r', '\0']) || path.starts_with("//") || path.contains("://") {
        return None;
    }
    let path = if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        Path::new(root?).join(path)
    };
    (path.is_absolute() && media::picture(&path)).then_some(path)
}

impl Studio {
    pub(super) fn tool_images(&self, thread: i64, tool: &Tool) -> Vec<Source> {
        if tool.state != ToolState::Completed || self.origin(thread).is_some() {
            return Vec::new();
        }
        if !tool.body.captures.is_empty()
            && let Some(store) = &self.store
        {
            let dir = store.work_home().join(thread.to_string());
            return tool
                .body
                .captures
                .iter()
                .take(4)
                .filter(|name| capture(name))
                .map(|name| Source::Local(dir.join(name)))
                .collect();
        }
        let sort = Sort::of(&tool.name);
        if !matches!(sort, Sort::Read | Sort::View | Sort::Shot) {
            return Vec::new();
        }
        let root = self.thread_root(thread);
        image_path(tool.body.input.trim(), root.as_deref())
            .map(Source::Local)
            .into_iter()
            .collect()
    }

    pub(super) fn group_images(&self, thread: i64, run: &[Tool]) -> Vec<Source> {
        let mut gallery = Vec::new();
        for source in run
            .iter()
            .flat_map(|t| self.tool_images(thread, t))
            .take(64)
        {
            if !gallery.contains(&source) {
                gallery.push(source);
            }
        }
        gallery
    }

    pub(super) fn image_strip(
        &self,
        key: &str,
        images: &[Source],
        gallery: &[Source],
        group: bool,
    ) -> El {
        let limit = f32::from(self.options.now.activity_media_size);
        let height = if group { limit.min(160.) } else { limit };
        let mut strip = row().pl(4.).pt(4.).gap(8.).w_full().min_w(0.).flex_wrap();
        for (i, source) in images.iter().enumerate().take(8) {
            let Source::Local(path) = source else {
                continue;
            };
            let at = gallery.iter().position(|s| s == source);
            let (group, at) =
                at.map_or_else(|| (vec![source.clone()], 0), |at| (gallery.to_vec(), at));
            let c = self.data.colors;
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("Image");
            let title = if capture(name) { "Screenshot" } else { name };
            let label = format!("Enlarge {title}");
            let button = row()
                .key(format!("{key}-image-{i}"))
                .focusable(true)
                .role("button")
                .label(label.clone())
                .help(label)
                .min_w(0.)
                .shrink()
                .on_press(move |s: &mut Self, tx: &mut Tx| {
                    s.picture_input(Input::Open(group.clone(), at), tx);
                });
            let Some(image) = self.pictures.activity_preview(path) else {
                strip = strip.child(
                    button
                        .center_y()
                        .h(24.)
                        .gap(6.)
                        .child(Icon::Image.draw(16., c.muted))
                        .child(
                            text(title.to_owned())
                                .font(CAPTION)
                                .color(c.muted)
                                .truncate(),
                        ),
                );
                continue;
            };
            let width = media::fitted_width(&image, f32::from(self.options.now.media_size), height);
            let face = el()
                .w_full()
                .pixels(image.pixels())
                .cursor(rune::Cursor::ZoomIn)
                .image_menu(ImageMenu::new(&image).file_name(name));
            strip = strip.child(button.w(width).child(media::framed(face, width, c)));
        }
        strip
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        check::click,
        tests::{fixture, pump_until},
        worker::Worker,
    };
    use anyhow::{Context, Result, ensure};
    use std::sync::Arc;

    #[test]
    fn shell_text_and_invalid_capture_names_are_not_previews() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let rt = fixture(&dir, 1, 1)?;
        let image = "/tmp/example.png";
        let mut example = Tool::new("Shell", ToolState::Completed).carry(image, image);
        ensure!(rt.state.tool_images(1, &example).is_empty());
        example.body.captures = vec!["../secret.png".into()];
        ensure!(rt.state.tool_images(1, &example).is_empty());
        Ok(())
    }

    #[test]
    fn previews_are_gated_by_the_tool_and_its_disclosure() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut rt = fixture(&dir, 1, 1)?;
        let store = rt.state.store.clone().context("store")?;
        let wake: rune::Waker = Arc::new(|| {});
        rt.state.worker = Some(Worker::new(store.clone(), wake.clone()));
        rt.state.pictures.start(wake);
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../assets/variants/cozycode/coffee/cortado/cortado.png");
        let image = path.to_str().context("name")?;
        let tool = Tool::new("View image", ToolState::Completed).carry(image, "");
        let mut shot = Tool::new("browser_screenshot", ToolState::Completed);
        let name = format!("capture-{}.png", "c".repeat(64));
        let capture = store.work_folder(1)?.join(&name);
        std::fs::write(&capture, include_bytes!("../../../website/images/icon.png"))?;
        shot.body.captures.push(name);
        let edit = Tool::new("Edit file", ToolState::Completed)
            .describe("app.rs")
            .carry("src/app.rs", "")
            .changed("@@ -3,2 +3,2 @@\n-let size = 1200;\n+let size = 480;\n draw(size);");
        let message = rt
            .state
            .data
            .histories
            .get_mut(&1)
            .context("history")?
            .messages
            .last_mut()
            .context("reply")?;
        message.work = Some(omarchycode::Work {
            turn: "t".to_owned(),
            elapsed_ms: 3000,
            tools: 3,
            issues: 0,
            notes: false,
        });
        message.body = "The previews now fit the conversation.".into();
        rt.state.work.show(message.id, vec![tool, shot, edit]);
        rt.update(|_, tx| tx.settle());
        rt.frame(0.);
        ensure!(rt.find("calls-2-0-image-0").is_none());
        ensure!(rt.find("calls-2-0-strip-image-0").is_none());
        click(&mut rt, "calls-2-0-group")?;
        pump_until(&mut rt, |s| {
            s.pictures.activity_preview(&path).is_some()
                && s.pictures.activity_preview(&capture).is_some()
        })?;
        click(&mut rt, "calls-2-2")?;
        ensure!(rt.find("calls-2-2-0-current").is_some());
        crate::check::capture_review()(&mut rt, "activity")?;
        click(&mut rt, "calls-2-0-strip-image-0")?;
        click(&mut rt, "picture-next")?;
        ensure!(rt.find("picture-stage-1-1").is_some());
        click(&mut rt, "picture-close")?;
        click(&mut rt, "calls-2-0")?;
        ensure!(rt.find("calls-2-0-image-0").is_some());
        click(&mut rt, "calls-2-0-group")?;
        ensure!(rt.find("calls-2-0-image-0").is_none());
        Ok(())
    }
}
