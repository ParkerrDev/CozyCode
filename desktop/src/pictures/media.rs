//! Local media referenced by the rendered reply. Only the visible conversations
//! request previews. Reading files and extracting video frames happen off the UI.
use super::{Held, Input, Source, State};
use crate::{Studio, controls::Icon, theme::Colors};
use num_traits::ToPrimitive;
use omarchycode::{Error, Result};
use percent_encoding::percent_decode_str;
use pulldown_cmark::{Event, Parser, Tag};
use rune::{El, Image, Player, PlayerState, SurfaceFit, Tx, Waker, row};
use rune_kit_core::{Markdown, MissingImage};
use std::{
    borrow::Cow,
    cell::RefCell,
    collections::BTreeMap,
    fmt::Write as _,
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

const MAX_BYTES: u64 = 32 * 1024 * 1024;
const PREVIEWS: usize = 16;
const SIDE: f32 = 1280.;

#[derive(Default)]
pub(super) struct Requests {
    pub wake: Option<Waker>,
    paths: RefCell<BTreeMap<String, PathBuf>>,
    order: RefCell<Vec<String>>,
    clip: Option<Clip>,
    reading: bool,
    generation: u64,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Image,
    Video,
}

fn kind(path: &Path) -> Option<Kind> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "bmp" | "avif" => Some(Kind::Image),
        "mp4" | "m4v" | "webm" | "mov" | "mkv" | "avi" => Some(Kind::Video),
        _ => None,
    }
}

pub(crate) fn picture(path: &Path) -> bool {
    kind(path) == Some(Kind::Image)
}

pub(crate) fn video(path: &Path) -> bool {
    kind(path) == Some(Kind::Video)
}

pub(crate) fn resolve(url: &str, folder: Option<&str>) -> Option<PathBuf> {
    let raw = url.split(['?', '#']).next()?;
    let raw = raw
        .strip_prefix("file://")
        .or_else(|| raw.strip_prefix("sandbox:"))
        .map_or(Some(raw), |p| p.starts_with('/').then_some(p))?;
    let path = percent_decode_str(raw).decode_utf8().ok()?;
    if path.starts_with("//") || path.contains(':') || path.chars().any(char::is_control) {
        return None;
    }
    let path = if let Some(rest) = path.strip_prefix("~/") {
        PathBuf::from(std::env::var_os("HOME")?).join(rest)
    } else if path.starts_with('/') {
        PathBuf::from(path.as_ref())
    } else {
        Path::new(folder?).join(path.as_ref())
    };
    kind(&path)?;
    path.is_absolute().then_some(path)
}

fn unavailable() -> Error {
    Error::Invalid("This media file is unavailable or too large to preview.".into())
}

fn checked_file(path: &Path) -> Result<PathBuf> {
    let real = path.canonicalize()?;
    if kind(&real) != kind(path) || !real.is_file() {
        return Err(unavailable());
    }
    Ok(real)
}

pub(super) fn read(path: &Path) -> Result<Vec<u8>> {
    let file = checked_file(path)?;
    if kind(&file) == Some(Kind::Video) {
        return poster(&file);
    }
    let file = std::fs::File::open(file)?;
    if file.metadata()?.len() > MAX_BYTES {
        return Err(unavailable());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() > usize::try_from(MAX_BYTES).unwrap_or_default() {
        return Err(unavailable());
    }
    Ok(bytes)
}

/// One bounded frame from a local container. Never follow playlists or fetch URLs.
fn poster(path: &Path) -> Result<Vec<u8>> {
    let mut cmd = tokio::process::Command::new("ffmpeg");
    cmd.kill_on_drop(true)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .args([
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-format_whitelist",
            "mov,matroska,webm,avi",
            "-threads",
            "2",
            "-i",
        ])
        .arg(path)
        .args([
            "-map",
            "0:v:0",
            "-frames:v",
            "1",
            "-vf",
            "scale=960:540:force_original_aspect_ratio=decrease",
            "-threads",
            "1",
            "-f",
            "image2pipe",
            "-vcodec",
            "png",
            "pipe:1",
        ]);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let output = runtime
        .block_on(async { tokio::time::timeout(Duration::from_secs(6), cmd.output()).await })
        .map_err(|_| unavailable())??;
    if !output.status.success() || output.stdout.is_empty() {
        return Err(unavailable());
    }
    Ok(output.stdout)
}

impl State {
    pub fn begin_media(&self) {
        self.media.paths.borrow_mut().clear();
        self.media.order.borrow_mut().clear();
    }

    pub fn forget_media(&mut self) {
        self.media.generation = self.media.generation.saturating_add(1);
        self.held.retain(|key, _| !key.starts_with("media:"));
    }

    pub(crate) fn preview(&self, path: &Path) -> Option<Image> {
        self.request_preview(path, PREVIEWS)
    }

    // Opening a tool must work even in a conversation full of reply media.
    pub(crate) fn activity_preview(&self, path: &Path) -> Option<Image> {
        self.request_preview(path, PREVIEWS.saturating_add(8))
    }

    fn request_preview(&self, path: &Path, limit: usize) -> Option<Image> {
        let key = Source::Local(path.to_owned()).key();
        let mut wanted = self.media.paths.borrow_mut();
        if wanted.len() >= limit && !wanted.contains_key(&key) {
            return None;
        }
        let new = !wanted.contains_key(&key);
        if new {
            self.media.order.borrow_mut().push(key.clone());
            wanted.insert(key.clone(), path.to_owned());
        }
        match self.held.get(&key) {
            Some(Held::Here(image)) if image.is_ready() && image.error().is_none() => {
                Some(image.clone())
            }
            None if new && !self.media.reading => {
                if let Some(wake) = &self.media.wake {
                    wake();
                }
                None
            }
            _ => None,
        }
    }
}

impl Studio {
    // Bubbles are drawn oldest first. Give fresh replies first claim on
    // the bounded image cache so old and missing files cannot starve them.
    pub(crate) fn reserve_replies(&self) {
        if self.display.chat.plain {
            return;
        }
        for id in self.panes().filter_map(|pane| pane.target.thread) {
            let Some(history) = self.data.histories.get(&id) else {
                continue;
            };
            if self.origin(id).is_some() {
                continue;
            }
            let root = self.thread_root(id);
            for message in history.messages.iter().rev().take(128) {
                let body = &message.body;
                if message.role != "assistant"
                    || !body.contains(['[', '<'])
                    || !crate::find::formatted(body, false)
                {
                    continue;
                }
                for event in Parser::new(body) {
                    if self.pictures.media.paths.borrow().len() >= PREVIEWS {
                        return;
                    }
                    if let Some(url) = destination(&event)
                        && let Some(path) = resolve(url, root.as_deref())
                    {
                        let _preview = self.pictures.preview(&path);
                    }
                }
            }
        }
    }

    pub(super) fn read_media(&mut self) -> bool {
        let state = &mut self.pictures;
        if state.cache.is_none() || state.media.reading || self.worker.is_none() {
            return false;
        }
        let wanted = state.media.paths.get_mut();
        state
            .held
            .retain(|key, _| !key.starts_with("media:") || wanted.contains_key(key));
        let Some((key, path)) = state
            .media
            .order
            .get_mut()
            .iter()
            .filter(|key| !state.held.contains_key(*key))
            .find_map(|key| wanted.get_key_value(key))
        else {
            return false;
        };
        let (key, path) = (key.clone(), path.clone());
        let generation = state.media.generation;
        state.media.reading = true;
        self.ask_still(
            move |_| read(&path),
            move |s, answer, _| {
                let state = &mut s.pictures;
                state.media.reading = false;
                if generation == state.media.generation
                    && let Some(cache) = &state.cache
                {
                    let result = answer.map_or(Held::Gone, |data| {
                        Held::Here(cache.load_scaled(data, SIDE, 1.))
                    });
                    state.held.insert(key, result);
                }
            },
        );
        false
    }

    pub fn open_media(&mut self, thread: Option<i64>, url: &str, tx: &mut Tx) -> bool {
        let Some(id) = thread.filter(|id| self.origin(*id).is_none()) else {
            return false;
        };
        let Some(path) = resolve(url, self.thread_root(id).as_deref()) else {
            return false;
        };
        if kind(&path) == Some(Kind::Video) {
            self.play_file(path);
        } else {
            self.picture_input(Input::Open(vec![Source::Local(path)], 0), tx);
        }
        true
    }

    pub(crate) fn play_file(&mut self, path: PathBuf) {
        self.ask_still(
            move |_| checked_file(&path),
            |s, result, tx| {
                if let Some(file) = s.got(result)
                    && let Err(error) = tx.open_path(file)
                {
                    s.note = Some(error.to_string());
                }
            },
        );
    }
}

#[derive(Clone)]
struct Clip {
    path: PathBuf,
    player: Player,
    state: PlayerState,
}

impl Studio {
    fn play_inline(&mut self, path: &Path) {
        let requests = &mut self.pictures.media;
        if let Some(clip) = requests.clip.as_ref().filter(|clip| clip.path == path) {
            if clip.player.is_playing() {
                clip.player.pause();
            } else {
                clip.player.play();
            }
            return;
        }
        let player = Player::file(path);
        if let Some(wake) = &requests.wake {
            player.set_waker(wake.clone());
        }
        player.set_muted(false);
        player.play();
        requests.clip = Some(Clip {
            path: path.to_owned(),
            player,
            state: PlayerState::Loading,
        });
    }

    pub(super) fn poll_clip(&mut self) -> bool {
        let media = &mut self.pictures.media;
        let Some(clip) = media.clip.as_mut() else {
            return false;
        };
        if !media
            .paths
            .get_mut()
            .values()
            .any(|path| path == &clip.path)
        {
            clip.player.pause();
            media.clip = None;
            return true;
        }
        let state = clip.player.state();
        if matches!(state, PlayerState::Failed(_)) {
            media.clip = None;
            self.note = Some(
                "Playback unavailable. Use the expand button to open the video in your player."
                    .into(),
            );
            return true;
        }
        std::mem::replace(&mut clip.state, state.clone()) != state
    }
}

fn video_frame(face: El, key: &str, path: PathBuf, clip: Option<&Clip>, c: Colors) -> El {
    let clip = clip.filter(|v| v.path == path);
    let playing = clip.is_some_and(|v| v.player.is_playing());
    let (label, icon) = if playing {
        ("Pause video", Icon::Pause)
    } else {
        ("Play video", Icon::Play)
    };
    // Keep the poster as a leaf so its aspect ratio sizes the row during playback.
    let surface = clip.map(|v| {
        rune::el()
            .video(&v.player, SurfaceFit::Fit)
            .pin(Some(0.), Some(0.), Some(0.), Some(0.))
    });
    let control = |icon: Icon| {
        row()
            .center()
            .w(34.)
            .h(34.)
            .radius(17.)
            .fill(c.background.alpha(0.86))
            .child(icon.draw(18., c.text))
    };
    let local = path.clone();
    let area = row()
        .w_full()
        .child(face)
        .children(surface)
        .key(format!("reply-{key}"))
        .role("button")
        .focusable(true)
        .label(label)
        .help(label)
        .on_press(move |s: &mut Studio, _: &mut Tx| s.play_inline(&local));
    let open = control(Icon::Expand)
        .key(format!("external-{key}"))
        .role("button")
        .focusable(true)
        .label("Open in video player")
        .help("Open in video player")
        .on_press(move |s: &mut Studio, _: &mut Tx| s.play_file(path.clone()));
    row()
        .w_full()
        .child(area.child(control(icon).pin(Some(10.), None, None, Some(10.))))
        .child(open.pin(None, None, Some(10.), Some(10.)))
}

#[derive(Default)]
pub(crate) struct Media {
    ready: BTreeMap<String, (PathBuf, Image)>,
    gallery: Vec<Source>,
    clip: Option<Clip>,
}

impl Media {
    pub fn decorate(self, document: Markdown, c: Colors, limit: f32) -> Markdown {
        let document = document.missing_image(MissingImage::AltText);
        if self.ready.is_empty() {
            return document;
        }
        let images = self.ready;
        let gallery = self.gallery;
        let clip = self.clip;
        let paths: BTreeMap<_, _> = images
            .iter()
            .map(|(key, (p, _))| (key.clone(), p.clone()))
            .collect();
        document
            .images(move |src| images.get(src).map(|(_, image)| image.clone()))
            .image_frame(move |face, frame| {
                let Some(path) = paths.get(frame.src).cloned() else {
                    return face;
                };
                let width = fitted_width(frame.image, limit, limit);
                let face = framed(face, width, c);
                if video(&path) {
                    return video_frame(face, frame.src, path, clip.as_ref(), c).max_w(width);
                }
                let name = path.file_name().and_then(|v| v.to_str()).unwrap_or("File");
                let action = "Enlarge";
                let alt = frame.alt.trim();
                let label = format!("{action} {}", if alt.is_empty() { name } else { alt });
                let at = gallery
                    .iter()
                    .position(|s| s == &Source::Local(path.clone()));
                let group = gallery.clone();
                let button = row()
                    .w_full()
                    .max_w(width)
                    .child(face.image_menu(rune::ImageMenu::new(frame.image).file_name(name)))
                    .key(format!("reply-{}", frame.src))
                    .role("button")
                    .focusable(true)
                    .label(label.clone())
                    .help(label)
                    .on_press(move |s: &mut Studio, tx: &mut Tx| {
                        if let Some(at) = at {
                            s.picture_input(Input::Open(group.clone(), at), tx);
                        }
                    });
                row().w_full().child(button)
            })
    }
}

/// Cap both axes. Rune derives height from the decoded aspect ratio and
/// the actual space left in a pane, including in a split window.
pub(crate) fn fitted_width(image: &Image, width: f32, height: f32) -> f32 {
    let [x, y] = image.size().unwrap_or([1, 1]);
    super::view::inside(
        (x.to_f32().unwrap_or(1.), y.to_f32().unwrap_or(1.)),
        (width, height),
    )
    .0
}

pub(crate) fn framed(face: El, width: f32, c: Colors) -> El {
    face.max_w(width)
        .radius(c.round(8.))
        .border(1., c.line.alpha(c.line.a * 0.4))
}

// Links can name downloadable assets or examples. Only an explicit embed
// requests disk access. Preloading and painting use this same predicate.
fn destination<'a>(event: &'a Event<'_>) -> Option<&'a str> {
    match event {
        Event::Start(Tag::Image { dest_url, .. }) => Some(dest_url.as_ref()),
        Event::Html(tag) | Event::InlineHtml(tag) => html_src(tag),
        _ => None,
    }
}

fn html_src(tag: &str) -> Option<&str> {
    let tag = tag.trim();
    let (name, mut rest) = tag.split_once(char::is_whitespace)?;
    if !matches!(name, "<video" | "<img") {
        return None;
    }
    // Do not pick up data-src, a quoted example, or the next element.
    for _ in 0..32 {
        rest = rest.trim_start();
        let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '=' | '>' | '/'))?;
        let (attr, tail) = rest.split_at_checked(end)?;
        if attr.is_empty() {
            return None;
        }
        rest = tail.trim_start();
        let Some(value) = rest.strip_prefix('=') else {
            continue;
        };
        let value = value.trim_start();
        let quote = value.chars().next().filter(|q| matches!(q, '"' | '\''))?;
        let (value, tail) = value.strip_prefix(quote)?.split_once(quote)?;
        if attr == "src" {
            return Some(value);
        }
        rest = tail;
    }
    None
}

impl Studio {
    pub fn reply_media<'a>(&self, thread: Option<i64>, source: &'a str) -> (Cow<'a, str>, Media) {
        let mut media = Media::default();
        let Some(id) =
            thread.filter(|id| source.contains(['[', '<']) && self.origin(*id).is_none())
        else {
            return (Cow::Borrowed(source), media);
        };
        media.clip.clone_from(&self.pictures.media.clip);
        let root = self.thread_root(id);
        let mut text = String::new();
        let mut from = 0;
        let mut extra = String::new();
        let digest = crate::prose::digest(source);
        for (event, range) in Parser::new(source).into_offset_iter() {
            let Some(raw) = source.get(range.clone()).filter(|_| range.start >= from) else {
                continue;
            };
            let Some(url) = destination(&event) else {
                continue;
            };
            let path = resolve(url, root.as_deref());
            if path.is_none() && !url.starts_with("https://") && !url.starts_with("http://") {
                continue;
            }
            let separate = !standalone(source, &range);
            let label = media_label(raw);
            text.push_str(source.get(from..range.start).unwrap_or_default());
            if let Some(path) = path
                && let Some(preview) = self.pictures.preview(&path)
            {
                let key = format!("{id}-{digest}-{}", range.start);
                if separate {
                    // Leave captions, list items and emphasis intact. Rune only
                    // lifts an image outside an open formatting span.
                    text.push_str(label);
                    let _ = write!(extra, "\n\n![{label}]({key})");
                } else {
                    let _ = write!(text, "![{label}]({key})");
                }
                if !video(&path) {
                    media.gallery.push(Source::Local(path.clone()));
                }
                media.ready.insert(key, (path, preview));
            } else {
                let safe = url.replace('<', "%3C").replace('>', "%3E");
                let _ = write!(text, "[{label}](<{safe}>)");
            }
            from = range.end;
        }
        if from == 0 {
            return (Cow::Borrowed(source), media);
        }
        text.push_str(source.get(from..).unwrap_or_default());
        text.push_str(&extra);
        (Cow::Owned(text), media)
    }
}

fn media_label(raw: &str) -> &str {
    raw.split_once('[')
        .and_then(|(_, rest)| rest.split_once(']'))
        .map(|(alt, _)| alt)
        .filter(|alt| !alt.is_empty())
        .unwrap_or("Preview")
}

fn standalone(source: &str, range: &std::ops::Range<usize>) -> bool {
    let before = source
        .get(..range.start)
        .and_then(|s| s.rsplit('\n').next());
    let after = source.get(range.end..).and_then(|s| s.split('\n').next());
    before.is_some_and(|s| s.trim().is_empty()) && after.is_some_and(|s| s.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::{Held, resolve};
    use crate::{
        Studio,
        check::click,
        pictures::tests::png,
        tests::{fixture, pump_until},
        worker::Worker,
    };
    use anyhow::{Context, Result, ensure};
    use rune::Runtime;
    use std::{path::Path, sync::Arc};

    #[test]
    fn resolves_local_media_only() {
        let root = Some("/project");
        for path in [
            "demo%20one.mp4",
            "file:///project/demo%20one.mp4#t=2",
            "/project/demo one.mp4",
        ] {
            assert_eq!(
                resolve(path, root).as_deref(),
                Some(Path::new("/project/demo one.mp4"))
            );
        }
        for path in [
            "//server/file.png",
            "file://host/a.png",
            "https://site/a.png",
            "data:image/png;base64,foo",
            "foo.desktop",
            "a%00.png",
            "ftp://host/a.png",
        ] {
            assert!(resolve(path, root).is_none());
        }
    }

    fn reply(dir: &tempfile::TempDir, source: &str) -> Result<Runtime<Studio>> {
        let mut rt = fixture(dir, 1, 1)?;
        let store = rt.state.store.clone().context("store")?;
        let wake: rune::Waker = Arc::new(|| {});
        rt.state.worker = Some(Worker::new(store, wake.clone()));
        rt.state.pictures.start(wake);
        let page = rt.state.data.histories.get_mut(&1).context("history")?;
        let message = page.messages.last_mut().context("message")?;
        message.body = source.to_owned();
        rt.update(|_, tx| tx.settle());
        rt.frame(0.);
        pump_until(&mut rt, |s| {
            s.pictures.held.values().any(
                |h| matches!(h, Held::Here(image) if image.is_ready() && image.error().is_none()),
            )
        })?;
        rt.settle_all();
        rt.frame(0.);
        Ok(rt)
    }

    #[test]
    fn an_absolute_image_in_a_reply_opens_the_viewer() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let image = dir.path().join("logo sheet.png");
        std::fs::write(&image, png(440, 210)?)?;
        let source = format!("![Logo concepts](<{}>)\n\nChoose a logo.", image.display());
        let mut rt = reply(&dir, &source)?;
        let key = format!("reply-1-{}-0", crate::prose::digest(&source));
        click(&mut rt, &key)?;
        pump_until(&mut rt, |s| {
            s.pictures.shown.as_ref().is_some_and(|v| v.whole.is_some())
        })?;
        ensure!(rt.find("picture-whole").is_some());
        Ok(())
    }

    #[test]
    fn only_explicit_local_embeds_reserve_previews() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let rt = fixture(&dir, 1, 1)?;
        let root = rt.state.thread_root(1).context("folder")?;
        let source = "![Logo](https://example.com/logo.png)\n\n[Full size](/original.png) [Video](/other.mp4) ![Demo](./demo.mp4#t=1)";
        let (body, _) = rt.state.reply_media(Some(1), source);
        assert!(body.contains("[Logo](<https://example.com/logo.png>)"));
        assert!(body.contains("[Full size](/original.png) [Video](/other.mp4)"));
        let paths = rt.state.pictures.media.paths.borrow();
        assert_eq!(paths.len(), 1);
        assert_eq!(
            paths.values().next(),
            Some(&Path::new(&root).join("demo.mp4"))
        );
        Ok(())
    }

    #[test]
    fn media_in_examples_is_never_loaded() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let rt = fixture(&dir, 1, 1)?;
        for source in [
            "`![demo](/sample.png)`",
            "```md\n![demo](/sample.png)\n```",
            "[example](/other.md)",
            "[photo](/other.png)",
            "[film](file:///other.mov)",
            "<img data-src='/other.png'>",
            "<img alt='src=other.png'>",
            "<source src='/other.png'>",
            "/other.png",
            r"\![example](/other.png)",
        ] {
            let (body, _) = rt.state.reply_media(Some(1), source);
            assert_eq!(body, source);
        }
        assert!(rt.state.pictures.media.paths.borrow().is_empty());
        Ok(())
    }

    #[test]
    fn recent_media_wins_even_when_the_history_exceeds_the_budget() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut rt = fixture(&dir, 1, 20)?;
        let page = rt.state.data.histories.get_mut(&1).context("history")?;
        for msg in page.messages.iter_mut().filter(|m| m.role == "assistant") {
            msg.body = format!("![Concept](/render-{}.png)", msg.id);
        }
        rt.state.pictures.begin_media();
        rt.state.reserve_replies();
        let order = rt.state.pictures.media.order.borrow();
        assert_eq!(order.len(), super::PREVIEWS);
        assert_eq!(
            order.first().map(String::as_str),
            Some("media:/render-40.png")
        );
        Ok(())
    }

    #[test]
    fn explicit_images_open_one_gallery_in_reading_order() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let a = dir.path().join("first.png");
        let b = dir.path().join("second.png");
        std::fs::write(&a, png(250, 120)?)?;
        std::fs::write(&b, png(260, 125)?)?;
        let source = format!("![One]({}) · **![Two]({})**", a.display(), b.display());
        let mut rt = reply(&dir, &source)?;
        pump_until(&mut rt, |s| {
            s.reply_media(Some(1), &source).1.ready.len() == 2
        })?;
        rt.settle_all();
        rt.frame(0.);
        click(
            &mut rt,
            &format!("reply-1-{}-0", crate::prose::digest(&source)),
        )?;
        let shown = rt.state.pictures.shown.as_ref().context("gallery")?;
        ensure!(shown.group == [super::Source::Local(a), super::Source::Local(b)]);
        Ok(())
    }

    #[test]
    fn giant_portraits_landscapes_and_small_icons_fit_both_axes() -> Result<()> {
        for (w, h, expected) in [(400, 1200, 160.), (1200, 400, 480.), (24, 24, 24.)] {
            let dir = tempfile::tempdir()?;
            let image = dir.path().join(format!("logo-{w}.png"));
            std::fs::write(&image, png(w, h)?)?;
            let source = format!("![Logo]({})", image.display());
            let rt = reply(&dir, &source)?;
            let preview = rt.state.pictures.preview(&image).context("ready")?;
            ensure!((super::fitted_width(&preview, 480., 480.) - expected).abs() < 0.1);
        }
        Ok(())
    }

    fn external(rt: &mut Runtime<Studio>, path: &Path) -> Result<()> {
        for _ in 0..200 {
            rt.update(|s, tx| {
                s.poll(0., tx);
            });
            rt.frame(0.);
            if rt.take_path_requests().iter().any(|r| r.path == path) {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        anyhow::bail!("video was not opened")
    }

    fn playing(rt: &Runtime<Studio>) -> Option<bool> {
        let clip = rt.state.pictures.media.clip.as_ref()?;
        Some(
            clip.player.is_playing()
                && !matches!(clip.player.state(), super::PlayerState::Failed(_)),
        )
    }

    #[test]
    #[ignore = "renders a supplied local image or video in the conversation"]
    fn render_reply() -> Result<()> {
        use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer, write_png};
        let dir = tempfile::tempdir()?;
        let out =
            std::path::PathBuf::from(std::env::var_os("COZYCODE_PICTURES").context("output")?);
        let path = std::path::PathBuf::from(std::env::var_os("MEDIA_FILE").context("input")?);
        let video = super::kind(&path) == Some(super::Kind::Video);
        let label = if video {
            "Video"
        } else {
            "CozyCode logo concepts"
        };
        let source = match std::env::var_os("MEDIA_REPLY") {
            Some(path) => std::fs::read_to_string(path)?,
            None => format!("![{label}]({})", path.display()),
        };
        let mut rt = reply(&dir, &source)?;
        let gpu = Gpu::try_new(Gpu::instance(), None).map_err(anyhow::Error::msg)?;
        let target = Offscreen::new(&gpu.device, 1420, 900);
        let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
        let mut draw = |rt: &mut Runtime<Studio>, name: &str| -> Result<()> {
            for _ in 0..4 {
                rt.settle_all();
                rt.frame(0.1);
                renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, rt);
            }
            write_png(
                &out.join(format!("{name}.png")),
                1420,
                900,
                &target.read(&gpu.device),
            )?;
            Ok(())
        };
        draw(&mut rt, label)?;
        let offset = source.find("![").context("image label")?;
        let key = format!("reply-1-{}-{offset}", crate::prose::digest(&source));
        let center = rt.find(&key);
        click(&mut rt, &key)?;
        if video {
            ensure!(playing(&rt) == Some(true));
            ensure!(rt.take_path_requests().is_empty());
            draw(&mut rt, "playing")?;
            ensure!(center == rt.find(&key));
            ensure!(playing(&rt) == Some(true));
            click(&mut rt, &key)?;
            ensure!(playing(&rt) == Some(false));
            click(&mut rt, &key.replace("reply-", "external-"))?;
            return external(&mut rt, &path);
        }
        ensure!(rt.find("picture-viewer").is_some());
        crate::check::act(&mut rt, crate::Action::Picture(super::Input::Close));
        click(&mut rt, "new")?;
        draw(&mut rt, "chooser")?;
        click(&mut rt, "start-github")?;
        draw(&mut rt, "github")
    }
}
