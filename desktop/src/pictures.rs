//! Images in a prompt and in messages: pasted, dropped or chosen, shown small,
//! enlarged on a click, and copied out again.
//!
//! What counts as an image and what as text follows T3 Code
//! (`composerAttachmentFiles.ts`): Copy Image in a browser brings an image,
//! while Word brings a picture of its text that nobody wants.
pub(crate) mod intake;
pub(crate) mod media;
#[cfg(test)]
pub(crate) mod tests;
mod view;

use crate::{Studio, layout::SLOTS};
pub use intake::{FULL, Incoming, Point};
use omarchycode::{Attachment, DraftFile, Store};
use rune::{ClipboardContent, ClipboardImage, Image, ImageCache, Key, KeyEvent, Tx, Waker};
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};

/// Small images held at once. Older ones show as names.
const HELD: usize = 40;
/// Images one round reads.
const ROUND: usize = 12;
/// The longest side of a small image, in points at twice the density.
const SMALL: f32 = 280.;
/// A send waits this long for files on their way, then goes without them.
const PATIENCE: Duration = Duration::from_secs(20);

/// Where an image is kept.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Draft(DraftFile),
    Sent(i64, String),
    Local(std::path::PathBuf),
}

impl Source {
    /// Only for what is an image and still here.
    fn sent(file: &Attachment) -> Option<Self> {
        (file.available && drawable(&file.mime)).then(|| Self::Sent(file.id, file.name.clone()))
    }

    fn draft(file: &DraftFile) -> Option<Self> {
        drawable(&file.mime).then(|| Self::Draft(file.clone()))
    }

    fn key(&self) -> String {
        match self {
            Self::Draft(file) => file.token().to_owned(),
            Self::Local(path) => format!("media:{}", path.display()),
            Self::Sent(id, _) => format!("sent-{id}"),
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Draft(file) => &file.name,
            Self::Sent(_, name) => name,
            Self::Local(path) => path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("Image"),
        }
    }

    fn read(&self, store: &Store) -> omarchycode::Result<Vec<u8>> {
        match self {
            Self::Draft(file) => file.content(store),
            Self::Sent(id, _) => store.attachment_content(*id),
            Self::Local(path) => media::read(path),
        }
    }
}

/// The images among these files, and which of them `one` is.
fn group<T>(
    files: &[T],
    one: &T,
    source: impl Fn(&T) -> Option<Source>,
) -> Option<(Vec<Source>, usize)> {
    let wanted = source(one)?;
    let all: Vec<Source> = files.iter().filter_map(source).collect();
    let at = all.iter().position(|s| *s == wanted)?;
    Some((all, at))
}

pub fn draft_group(files: &[DraftFile], one: &DraftFile) -> Option<(Vec<Source>, usize)> {
    group(files, one, Source::draft)
}

pub fn sent_group(files: &[Attachment], one: &Attachment) -> Option<(Vec<Source>, usize)> {
    group(files, one, Source::sent)
}

fn drawable(mime: &str) -> bool {
    matches!(
        mime,
        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    )
}

#[derive(Clone)]
pub enum Input {
    /// These images, starting with this one.
    Open(Vec<Source>, usize),
    Go(usize),
    Zoom(f32),
    Close,
    Menu(Option<Menu>),
    Copy(Source),
}

/// The menu of a small image, beside it.
#[derive(Clone)]
pub struct Menu {
    pub pane: u8,
    pub anchor: String,
    pub group: Vec<Source>,
    pub at: usize,
    /// Its place among the files of the draft, to take it out.
    pub draft: Option<usize>,
}

enum Held {
    Asked,
    Gone,
    Here(Image),
}

/// What stands for an image while it is small.
enum Small<'a> {
    /// It cannot be drawn, or its file is gone.
    Name,
    Soon,
    Here(&'a Image),
}

/// The enlarged image and its neighbours.
struct Shown {
    gallery: Option<crate::questions::Gallery>,
    zoom: f32,
    group: Vec<Source>,
    at: usize,
    whole: Option<(Image, Arc<[u8]>)>,
}

impl Shown {
    fn source(&self) -> Option<&Source> {
        self.group.get(self.at)
    }
}

struct Arriving {
    ticket: u64,
    pane: u8,
    target: crate::Target,
    images: usize,
    count: usize,
    since: Instant,
}

#[derive(Default)]
pub struct State {
    pub scale: std::cell::Cell<f32>,
    pub animate_icons: std::cell::Cell<bool>,
    cache: Option<ImageCache>,
    held: BTreeMap<String, Held>,
    media: media::Requests,
    /// How many images could be drawn when last looked at.
    ready: usize,
    shown: Option<Shown>,
    menu: Option<Menu>,
    arriving: Vec<Arriving>,
    /// Files that are here before those of an earlier paste, by ticket.
    early: BTreeMap<u64, intake::Landed>,
    tickets: u64,
    /// When a paste was asked for that stays text, however long.
    inline: Option<Instant>,
}

impl State {
    pub fn gallery(&mut self, gallery: crate::questions::Gallery) {
        if let Some(v) = &mut self.shown {
            v.gallery = Some(gallery);
        }
    }
    pub fn start(&mut self, wake: Waker) {
        self.media.wake = Some(wake.clone());
        self.cache = Some(ImageCache::new(wake));
    }

    /// Files are on their way into a draft.
    pub fn busy(&self) -> bool {
        self.arriving.iter().any(|a| a.since.elapsed() < PATIENCE)
    }

    /// Whether an image became ready to draw since the last look. The window
    /// is only built again when something says so.
    fn arrived(&mut self) -> bool {
        let whole = self.shown.iter().filter_map(|s| s.whole.as_ref());
        let held = self.held.values().filter_map(|held| match held {
            Held::Here(image) => Some(image),
            _ => None,
        });
        let images = held.chain(whole.map(|(image, _)| image));
        let ready = images.filter(|image| image.is_ready()).count();
        std::mem::replace(&mut self.ready, ready) != ready
    }

    /// Whether files of an earlier paste into this pane are still read.
    fn waits_behind(&self, pane: u8, ticket: u64) -> bool {
        let first = |a: &Arriving| a.pane == pane && a.ticket < ticket;
        self.arriving
            .iter()
            .any(|a| first(a) && a.since.elapsed() < PATIENCE)
    }

    pub fn coming(&self, pane: &crate::Pane) -> usize {
        self.arriving
            .iter()
            .filter(|a| pane.incoming.contains(&a.ticket) && a.since.elapsed() < PATIENCE)
            .map(|a| a.count)
            .sum()
    }

    fn small(&self, source: &Source) -> Small<'_> {
        match self.held.get(&source.key()) {
            Some(Held::Asked) => Small::Soon,
            Some(Held::Here(image)) if image.error().is_none() => Small::Here(image),
            _ => Small::Name,
        }
    }
}

/// An image as PNG, which every program can paste.
fn as_png(data: Vec<u8>) -> omarchycode::Result<Vec<u8>> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Ok(data);
    }
    let mut png = std::io::Cursor::new(Vec::new());
    intake::decoded(&data)
        .and_then(|image| image.write_to(&mut png, image::ImageFormat::Png).ok())
        .ok_or_else(|| omarchycode::Error::Invalid("Could not read this image".into()))?;
    Ok(png.into_inner())
}

impl Studio {
    /// The images on screen, newest first.
    fn pictured(&self) -> Vec<Source> {
        let drafts = self
            .panes()
            .take(SLOTS.len())
            .flat_map(|pane| pane.files.iter().filter_map(Source::draft));
        let sent = self
            .panes()
            .take(SLOTS.len())
            .filter_map(|pane| self.data.histories.get(&pane.target.thread?))
            .flat_map(|history| history.messages.iter().rev())
            .flat_map(|message| message.attachments.iter().filter_map(Source::sent));
        let stash = self.visible_stash_files().filter_map(Source::draft);
        let editing = self
            .inplace
            .iter()
            .flat_map(|edit| edit.files.selected.iter().filter_map(Source::draft));
        editing
            .chain(drafts)
            .chain(stash)
            .chain(sent)
            .take(HELD)
            .collect()
    }

    pub fn poll_pictures(&mut self) -> bool {
        self.poll_clip() | self.read_pictures() | self.read_media() | self.pictures.arrived()
    }

    /// Reads the images that came on screen and lets go of the others.
    fn read_pictures(&mut self) -> bool {
        if self.pictures.cache.is_none() {
            return false;
        }
        let wanted: BTreeMap<String, Source> =
            self.pictured().into_iter().map(|s| (s.key(), s)).collect();
        let held = &mut self.pictures.held;
        held.retain(|key, _| key.starts_with("media:") || wanted.contains_key(key));
        let next: Vec<(String, Source)> = wanted
            .into_iter()
            .filter(|(key, _)| !held.contains_key(key))
            .take(ROUND)
            .collect();
        if next.is_empty() {
            return false;
        }
        for (key, _) in &next {
            held.insert(key.clone(), Held::Asked);
        }
        self.ask_still(
            move |store| {
                let read = |(key, source): (String, Source)| (key, source.read(store).ok());
                Ok(next.into_iter().map(read).collect::<Vec<_>>())
            },
            |s, answer, _| {
                let found = answer.unwrap_or_default();
                let state = &mut s.pictures;
                let Some(cache) = &state.cache else { return };
                for (key, bytes) in found {
                    // One that left the screen meanwhile is not wanted back.
                    if let Some(held) = state.held.get_mut(&key) {
                        *held = bytes.map_or(Held::Gone, |bytes| {
                            Held::Here(cache.load_scaled(bytes, SMALL, 2.))
                        });
                    }
                }
            },
        );
        true
    }

    pub fn picture_input(&mut self, input: Input, tx: &mut Tx) {
        match input {
            Input::Open(group, at) => {
                self.pictures.menu = None;
                self.pictures.shown = Some(Shown {
                    gallery: None,
                    zoom: 1.,
                    group,
                    at,
                    whole: None,
                });
                self.enlarge();
            }
            Input::Zoom(value) => {
                if let Some(v) = &mut self.pictures.shown {
                    v.zoom = value.clamp(1., 8.);
                }
            }
            Input::Go(at) => {
                if let Some(shown) = &mut self.pictures.shown
                    && at < shown.group.len()
                    && at != shown.at
                {
                    shown.at = at;
                    shown.zoom = 1.;
                    shown.whole = None;
                    self.enlarge();
                }
            }
            Input::Close => {
                let shown = self.pictures.shown.take();
                let editing = matches!(shown.as_ref().and_then(Shown::source), Some(Source::Draft(f))
                    if self.inplace.as_ref().is_some_and(|e| e.files.selected.contains(f)));
                if editing {
                    tx.focus(crate::inplace::FIELD, false);
                } else {
                    self.focus_editor(tx);
                }
            }
            Input::Menu(menu) => self.pictures.menu = menu,
            Input::Copy(source) => {
                self.pictures.menu = None;
                self.copy_picture(source);
            }
        }
    }

    pub fn close_picture_menu(&mut self) {
        self.pictures.menu = None;
    }

    /// Reads the shown image whole. The small one stands in until then.
    fn enlarge(&mut self) {
        let shown = self.pictures.shown.as_ref();
        let Some(source) = shown.and_then(Shown::source).cloned() else {
            return;
        };
        let wanted = source.clone();
        self.ask_still(
            move |store| wanted.read(store),
            move |s, answer, _| {
                let Some(bytes) = s.got(answer) else {
                    if s.pictures.shown.as_ref().and_then(Shown::source) == Some(&source) {
                        s.pictures.shown = None;
                    }
                    return;
                };
                let bytes: Arc<[u8]> = bytes.into();
                let state = &mut s.pictures;
                if let Some(cache) = &state.cache
                    && let Some(shown) = &mut state.shown
                    && shown.source() == Some(&source)
                {
                    shown.whole = Some((cache.load(bytes.clone()), bytes));
                }
            },
        );
    }

    fn copy_picture(&mut self, source: Source) {
        self.ask_still(
            move |store| as_png(source.read(store)?),
            |s, answer, tx| {
                let Some(png) = s.got(answer) else { return };
                let Some(image) = ClipboardImage::from_png(png) else {
                    s.note = Some("This image is too large to copy.".into());
                    return;
                };
                let content = ClipboardContent::default().with_image(image);
                tx.copy_rich_then(content, |s: &mut Self, done, _| {
                    s.note = Some(match done {
                        Ok(()) => "Image copied".into(),
                        Err(error) => format!("Could not copy the image. {error}"),
                    });
                });
            },
        );
    }

    /// Keys while an image is enlarged.
    pub fn picture_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(shown) = &self.pictures.shown else {
            return false;
        };
        let input = match &event.key {
            Key::Escape => Some(Input::Close),
            Key::Left => shown.at.checked_sub(1).map(Input::Go),
            Key::Right => Some(Input::Go(shown.at.saturating_add(1))),
            _ if event.is_command('c') => shown.source().cloned().map(Input::Copy),
            _ => return false,
        };
        if let Some(input) = input {
            self.picture_input(input, tx);
        }
        true
    }
}
