//! What a paste or a drop brings into a draft.
use super::Arriving;
use crate::{Action, Event, PaneAction, Studio, Target, chips, layout::Pane};
use image::{DynamicImage, ImageDecoder, ImageReader, codecs::jpeg::JpegEncoder};
use omarchycode::{DraftFile, MAX_FILES, Store};
use rune::{ClipboardContent, Key, KeyEvent, Tx};
use std::{
    io::Cursor,
    ops::Range,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// The largest image a message takes.
const ROOM: usize = 10 * 1024 * 1024;
/// The largest one worth making smaller.
const MOST: u64 = 50 * 1024 * 1024;
/// Formats some programs offer without a PNG beside them.
const OTHERS: [(&str, &str); 3] = [
    ("image/jpeg", "jpg"),
    ("image/webp", "webp"),
    ("image/gif", "gif"),
];

/// Pasted text from this size on becomes a file.
const LONG: usize = 32 * 1024;
pub const FULL: &str = "You can attach up to 100 files per message.";
const INLINE: &str = if cfg!(target_os = "macos") {
    "⌘⇧V"
} else {
    "Ctrl+Shift+V"
};

pub enum Incoming {
    File(PathBuf),
    /// Pasted text that is too long to read in the prompt.
    Text(String),
    /// An image that has no file, with its ending.
    Data(Vec<u8>, &'static str),
}

impl Incoming {
    fn picture(&self) -> bool {
        match self {
            Self::Data(..) => true,
            Self::File(path) => picture_name(path),
            Self::Text(_) => false,
        }
    }
}

/// Where in a prompt files belong that are still being read.
pub struct Point {
    text: String,
    range: Range<usize>,
    /// There were words already, so an image is named among them.
    worded: bool,
}

impl Point {
    pub fn of(pane: &Pane) -> Self {
        let draft = &pane.draft;
        Self {
            text: draft.text.clone(),
            range: draft.anchor.min(draft.focus)..draft.anchor.max(draft.focus),
            worded: chips::worded(draft),
        }
    }
}

impl Pane {
    /// Adds files to the draft and names them in its text: every file, and an
    /// image where there are words around it. Text that was written meanwhile
    /// keeps its place.
    pub fn take_files(&mut self, files: Vec<DraftFile>, point: &Point) {
        let picture = |f: &&DraftFile| f.mime.starts_with("image/");
        let mut named: Vec<DraftFile> = files.iter().filter(|f| !picture(f)).cloned().collect();
        if point.worded {
            named.extend(files.iter().filter(picture).cloned());
        }
        self.files.extend(files);
        if named.is_empty() {
            return;
        }
        let range = if self.draft.text == point.text {
            point.range.clone()
        } else {
            self.draft.focus..self.draft.focus
        };
        chips::place_files(&mut self.draft, range, &named);
    }
}

/// What a paste is.
#[derive(Debug, PartialEq)]
pub(crate) enum Paste {
    Text,
    Files,
    Image,
    /// A message copied with its image: both are wanted.
    Both,
}

/// Where the tag that starts here ends. A `>` in quotes does not end it.
fn tag_end(html: &str) -> usize {
    let mut quote = None;
    for (at, c) in html.char_indices() {
        match (quote, c) {
            (None, '>') => return at,
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if q == c => quote = None,
            _ => (),
        }
    }
    html.len()
}

/// Whether HTML shows an image, and whether it shows words.
pub(super) fn shows(html: &str) -> (bool, bool) {
    let (mut image, mut words) = (false, false);
    let mut hidden: Option<String> = None;
    let mut rest = html;
    while !rest.is_empty() {
        let open = rest.find('<').unwrap_or(rest.len());
        let said = rest.get(..open).unwrap_or_default().replace("&nbsp;", " ");
        words |= hidden.is_none() && !said.trim().is_empty();
        let tag = rest.get(open.saturating_add(1)..).unwrap_or_default();
        let end = tag_end(tag);
        let name: String = tag
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '/')
            .collect::<String>()
            .to_ascii_lowercase();
        rest = tag.get(end.saturating_add(1)..).unwrap_or_default();
        if hidden.is_some() {
            if name.strip_prefix('/') == hidden.as_deref() {
                hidden = None;
            }
        } else if matches!(name.as_str(), "style" | "script" | "title") {
            hidden = Some(name);
        } else {
            image |= name == "img";
        }
    }
    (image, words)
}

/// Copied files bring their names or paths as text as well.
fn only_names(text: &str, files: &[PathBuf]) -> bool {
    text.lines().map(str::trim).all(|line| {
        line.is_empty()
            || line.starts_with("file://")
            || files.iter().any(|file| {
                file.to_str() == Some(line)
                    || file.file_name().and_then(|n| n.to_str()) == Some(line)
            })
    })
}

pub(crate) fn sorted(content: &ClipboardContent) -> Paste {
    let text = content.text();
    if !content.files().is_empty() {
        return if only_names(text, content.files()) {
            Paste::Files
        } else {
            Paste::Text
        };
    }
    if content.image().is_none() {
        return Paste::Text;
    }
    if text.trim().is_empty() {
        return Paste::Image;
    }
    match content.html().map(shows) {
        Some((true, false)) => Paste::Image,
        Some((true, true)) => Paste::Both,
        _ => Paste::Text,
    }
}

/// The image upright, whatever way the camera was held.
pub(super) fn decoded(data: &[u8]) -> Option<DynamicImage> {
    let reader = ImageReader::new(Cursor::new(data)).with_guessed_format();
    let mut decoder = reader.ok()?.into_decoder().ok()?;
    let way = decoder.orientation().ok()?;
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(way);
    Some(image)
}

/// An image over the limit as a smaller JPEG, sharp first and then smaller.
pub(super) fn fitted(data: &[u8]) -> Option<Vec<u8>> {
    let mut image = decoded(data)?;
    for quality in [90, 80, 80, 80, 80] {
        let mut out = Vec::new();
        // JPEG has no transparency. White is what such an image is drawn for.
        let mut page = image::RgbaImage::from_pixel(
            image.width(),
            image.height(),
            image::Rgba([255, 255, 255, 255]),
        );
        image::imageops::overlay(&mut page, &image.to_rgba8(), 0, 0);
        let page = DynamicImage::ImageRgba8(page).to_rgb8();
        JpegEncoder::new_with_quality(&mut out, quality)
            .encode_image(&page)
            .ok()?;
        if out.len() <= ROOM {
            return Some(out);
        }
        let side = image.width().max(image.height()).checked_mul(3)? / 4;
        image = image.resize(side, side, image::imageops::FilterType::Triangle);
    }
    None
}

fn picture_name(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        ["png", "jpg", "jpeg", "webp", "gif"]
            .iter()
            .any(|known| e.eq_ignore_ascii_case(known))
    })
}

/// Images a program shows that no agent reads.
fn foreign_picture(path: &Path) -> bool {
    let ending = path.extension().and_then(|e| e.to_str());
    ending.is_some_and(|e| {
        ["psd", "jxl", "jp2", "tga", "xcf"]
            .iter()
            .any(|known| e.eq_ignore_ascii_case(known))
    })
}

fn refuse(name: &str, why: &str) -> omarchycode::Error {
    omarchycode::Error::Invalid(format!("'{name}' {why}"))
}

const UNREADABLE: &str = "could not be read as an image.";
const TOO_LARGE: &str = "is too large to attach, even after compression.";
const FOREIGN: &str =
    "is not a supported image type. Attach GIF, HEIC, HEIF, JPEG, PNG, or WebP images.";

fn stage_path(store: &Store, path: &Path) -> omarchycode::Result<DraftFile> {
    let size = path.metadata()?.len();
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let picture = picture_name(path);
    if size == 0 {
        let why = if picture {
            UNREADABLE
        } else {
            "is empty or could not be read."
        };
        return Err(refuse(name, why));
    }
    if foreign_picture(path) {
        return Err(refuse(name, FOREIGN));
    }
    if picture && size > MOST {
        return Err(refuse(name, TOO_LARGE));
    }
    if !picture || usize::try_from(size).is_ok_and(|size| size <= ROOM) {
        return store.stage_file(path);
    }
    let data = std::fs::read(path)?;
    decoded(&data).ok_or_else(|| refuse(name, UNREADABLE))?;
    let small = fitted(&data).ok_or_else(|| refuse(name, TOO_LARGE))?;
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("image");
    store.stage_bytes(&format!("{stem}.jpg"), &small)
}

/// `pasted-text.txt`, then `pasted-text-2.txt`.
fn text_name(held: &[DraftFile]) -> String {
    let taken = |name: &str| held.iter().any(|f| f.name.eq_ignore_ascii_case(name));
    let numbered = (2..=MAX_FILES.saturating_add(2)).map(|n| format!("pasted-text-{n}.txt"));
    std::iter::once("pasted-text.txt".to_owned())
        .chain(numbered)
        .find(|name| !taken(name))
        .unwrap_or_else(|| "pasted-text.txt".into())
}

fn stage(
    store: &Store,
    found: Incoming,
    number: usize,
    held: &[DraftFile],
) -> omarchycode::Result<DraftFile> {
    let (data, ending) = match found {
        Incoming::File(path) => return stage_path(store, &path),
        Incoming::Text(text) => return store.stage_bytes(&text_name(held), text.as_bytes()),
        Incoming::Data(data, ending) => (data, ending),
    };
    let name = match number {
        0 => "image".to_owned(),
        n => format!("image-{}", n.saturating_add(1)),
    };
    if data.len() <= ROOM {
        return store.stage_bytes(&format!("{name}.{ending}"), &data);
    }
    let small = fitted(&data).ok_or_else(|| refuse(&name, TOO_LARGE))?;
    store.stage_bytes(&format!("{name}.jpg"), &small)
}

/// Whether the draft has this file already, byte for byte. An image that was
/// pasted got its name here, so only a file's own name counts.
fn repeats(store: &Store, held: &[DraftFile], file: &DraftFile, named: bool) -> bool {
    let mut content = None;
    held.iter()
        .filter(|h| h.bytes == file.bytes && h.mime == file.mime)
        .filter(|h| !named || h.name == file.name)
        .any(|h| {
            let mine = content.get_or_insert_with(|| file.content(store).ok());
            mine.is_some() && *mine == h.content(store).ok()
        })
}

/// What could be kept, and what went wrong first with the rest.
type Staged = (Vec<DraftFile>, Option<String>);

/// Files that were read, and where they go.
pub(super) struct Landed {
    pane: u8,
    target: Target,
    staged: Staged,
    point: Point,
}

/// `before` images have a number already, and `held` is what the draft has.
pub(crate) fn stage_all(
    store: &Store,
    found: Vec<Incoming>,
    before: usize,
    mut held: Vec<DraftFile>,
) -> Staged {
    let mut files = Vec::new();
    let mut trouble = None;
    for (at, item) in found.into_iter().enumerate().take(MAX_FILES) {
        let named = matches!(item, Incoming::File(_));
        match stage(store, item, before.saturating_add(at), &held) {
            Ok(file) if repeats(store, &held, &file, named) => {
                // A copy nobody uses. The sweep takes it when this fails.
                drop(store.discard_file(&file));
            }
            Ok(file) => {
                held.push(file.clone());
                files.push(file);
            }
            Err(error) => {
                trouble.get_or_insert(error.to_string());
            }
        }
    }
    (files, trouble)
}

/// A new thread got its number while the files were read.
pub(super) fn same_place(pane: &Pane, target: Target) -> bool {
    pane.target == target
        || (target.thread.is_none()
            && pane.target.thread.is_some()
            && pane.target.project == target.project)
}

impl Studio {
    /// A paste into the prompt of pane `n`. False when it is only text.
    pub fn paste_files(&mut self, n: u8, content: &ClipboardContent, tx: &mut Tx) -> bool {
        let image = || {
            let data = content.image().map(|image| image.png().to_vec());
            data.map(|data| Incoming::Data(data, "png"))
                .into_iter()
                .collect()
        };
        let inline = self.pictures.inline.take();
        let inline = inline.is_some_and(|at| at.elapsed() < Duration::from_secs(5));
        match sorted(content) {
            Paste::Files => self.take_files(n, content.files(), tx),
            Paste::Image => self.attach_incoming(n, image()),
            Paste::Both => {
                self.attach_incoming(n, image());
                return false;
            }
            Paste::Text if content.text().len() >= LONG && !inline => {
                let text = Incoming::Text(content.text().to_owned());
                self.attach_incoming(n, vec![text]);
            }
            Paste::Text => {
                return Self::paste_other(content, tx, move |s, item| {
                    s.attach_incoming(n, vec![item]);
                });
            }
        }
        true
    }

    /// Ctrl+Shift+V keeps a long text in the prompt.
    pub fn paste_inline(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        let mods = event.mods;
        let asked = event.key == Key::Command('v') && mods.cmd && mods.shift && !mods.alt;
        if asked {
            self.pictures.inline = Some(Instant::now());
            tx.request_paste();
        }
        asked
    }

    /// An image that is not offered as PNG has to be asked for by name.
    pub(crate) fn paste_other(
        content: &ClipboardContent,
        tx: &mut Tx,
        accept: impl Fn(&mut Self, Incoming) + 'static,
    ) -> bool {
        if !content.is_empty() {
            return false;
        }
        let offered = content.offered_types();
        let Some((mime, ending)) = OTHERS
            .into_iter()
            .find(|(mime, _)| offered.iter().any(|o| o == mime))
        else {
            return false;
        };
        tx.read_clipboard_format(mime, move |s: &mut Self, data, _| {
            if let Some(data) = data {
                accept(s, Incoming::Data(data, ending));
            }
        });
        true
    }

    /// A paste while no field has the keys goes to the prompt.
    pub fn paste_anywhere(&mut self, content: &ClipboardContent, tx: &mut Tx) {
        if self.panel.is_some() || self.pictures.shown.is_some() {
            return;
        }
        let n = self.active.number;
        if !self.paste_files(n, content, tx) && !self.paste_threads(n, content, tx) {
            if content.text().is_empty() {
                return;
            }
            self.active.draft.insert(content.text());
            self.draft_changed(tx);
        }
        self.focus_editor(tx);
    }

    /// Files dropped on a pane.
    pub fn drop_files(&mut self, n: u8, files: &[PathBuf], tx: &mut Tx) {
        if self.panel.is_none() && !self.pending.quit {
            self.focus_pane(n, tx);
            self.take_files(n, files, tx);
        }
    }

    /// Files become attachments. A folder is named in the prompt instead.
    fn take_files(&mut self, n: u8, paths: &[PathBuf], tx: &mut Tx) {
        let (folders, files): (Vec<_>, Vec<_>) = paths.iter().cloned().partition(|p| p.is_dir());
        for folder in folders.iter().take(MAX_FILES) {
            self.name_path(n, folder, true);
        }
        if !folders.is_empty() {
            self.draft_changed(tx);
        }
        self.attach_incoming(n, files.into_iter().map(Incoming::File).collect());
    }

    /// Names a file or folder in the prompt of pane `n` without a copy of it.
    /// False when the path cannot be written.
    pub fn name_path(&mut self, n: u8, path: &Path, folder: bool) -> bool {
        let root = self.working_folder();
        let inside = root.and_then(|root| path.strip_prefix(root).ok());
        let shown = inside.filter(|p| !p.as_os_str().is_empty()).unwrap_or(path);
        let shown = shown.to_str().filter(|p| !p.chars().any(char::is_control));
        let Some(shown) = shown.map(str::to_owned) else {
            return false;
        };
        if folder {
            self.saw_folder(&shown);
        }
        let Some(pane) = self.pane_mut(n) else {
            return false;
        };
        let draft = &mut pane.draft;
        let before = draft.text.get(..draft.focus).unwrap_or_default();
        if !before.is_empty() && !before.ends_with(char::is_whitespace) {
            draft.insert(" ");
        }
        let name = omarchycode::mentions::base(&shown).to_owned();
        let range = draft.anchor.min(draft.focus)..draft.anchor.max(draft.focus);
        let kind = omarchycode::mentions::Kind::Path(shown);
        chips::put(draft, range, (&kind, &name), &name);
        true
    }

    /// Keeps copies of the files and puts them in the draft of pane `n`. The
    /// person can go on writing, and a send waits until they are there.
    pub fn attach_incoming(&mut self, n: u8, found: Vec<Incoming>) {
        let Some(pane) = self.pane(n).filter(|_| !found.is_empty()) else {
            return;
        };
        let target = pane.target;
        let (point, held) = (Point::of(pane), pane.files.clone());
        let before = held.len().saturating_add(self.pictures.coming(pane));
        let named = held.iter().filter(|f| f.name.starts_with("image"));
        let named = named.count().saturating_add(self.pictures.coming(pane));
        // What still fits goes along, as in T3 Code.
        let mut found = found;
        if before.saturating_add(found.len()) > MAX_FILES {
            found.truncate(MAX_FILES.saturating_sub(before));
            self.note = Some(FULL.into());
        }
        if found.is_empty() {
            return;
        }
        let count = found.len();
        let images = found.iter().filter(|f| f.picture()).count();
        let long = matches!(found.as_slice(), [Incoming::Text(_)]);
        let ticket = self.pictures.tickets.saturating_add(1);
        let Some(worker) = &self.worker else { return };
        let task = worker.task(move |store| {
            let staged = stage_all(store, found, named, held);
            Event::Then(
                true,
                Box::new(move |s, tx| {
                    if long && let (Some(file), None) = (staged.0.first(), &staged.1) {
                        s.note = Some(format!(
                            "Large paste attached as {} ({}). Use {INLINE} to keep a large paste inline.",
                            file.name,
                            crate::files::size(u64::from(file.bytes)),
                        ));
                    }
                    let landed = Landed {
                        pane: n,
                        target,
                        staged,
                        point,
                    };
                    s.land(ticket, landed, tx);
                }),
            )
        });
        if let Err(error) = task {
            self.note = Some(error.to_string());
            return;
        }
        if let Some(pane) = self.pane_mut(n) {
            pane.incoming.push(ticket);
        }
        self.pictures.tickets = ticket;
        self.pictures.arriving.push(Arriving {
            ticket,
            pane: n,
            images,
            target,
            count,
            since: Instant::now(),
        });
    }

    /// Files keep the order they were pasted in, however long each takes.
    fn land(&mut self, ticket: u64, landed: Landed, tx: &mut Tx) {
        self.pictures.early.insert(ticket, landed);
        for _ in 0..=self.pictures.early.len() {
            let ready = self.pictures.early.iter();
            let mut ready = ready.filter(|(t, l)| !self.pictures.waits_behind(l.pane, **t));
            let Some(ticket) = ready.next().map(|(ticket, _)| *ticket) else {
                return;
            };
            self.pictures.arriving.retain(|a| a.ticket != ticket);
            if let Some(landed) = self.pictures.early.remove(&ticket) {
                self.took_in(ticket, landed, tx);
            }
        }
    }

    fn took_in(&mut self, ticket: u64, landed: Landed, tx: &mut Tx) {
        let Landed {
            pane: n,
            target,
            staged: (files, trouble),
            point,
        } = landed;
        let failed = trouble.is_some();
        if failed {
            self.note = trouble;
        }
        let here = self.pane(n).is_some_and(|p| p.incoming.contains(&ticket));
        let mut pane = std::iter::once(&mut self.active)
            .chain(self.others.values_mut())
            .chain(&mut self.drafts)
            .find(|p| p.incoming.contains(&ticket));
        let mut send = None;
        if let Some(pane) = pane.as_deref_mut() {
            pane.incoming.retain(|t| *t != ticket);
            if !here || failed || !same_place(pane, target) {
                pane.after_files = None;
            } else if self.pictures.coming(pane) == 0 {
                send = pane.after_files.take();
            }
        }
        if let Some(pane) = pane.filter(|p| same_place(p, target)) {
            pane.take_files(files, &point);
            if here && n == self.active.number {
                self.draft_changed(tx);
            }
            if let Err(error) = self.save_workspace() {
                self.note = Some(error.to_string());
            }
        } else if !files.is_empty() {
            self.note = Some("The conversation changed. Attach the files again.".into());
            self.ask_still(
                move |store| files.iter().try_for_each(|file| store.discard_file(file)),
                |_, _, _| (),
            );
        }
        let Some(first) = send else { return };
        if first {
            self.activate(n);
            self.send_now(tx);
        } else {
            self.act(Action::InPane(n, PaneAction::Send), tx);
        }
    }

    /// Whether the active pane's send has to wait for files on their way.
    pub fn waits_for_files(&mut self, first: bool) -> bool {
        let waits = self.pictures.coming(&self.active) > 0;
        if waits {
            self.active.after_files = Some(first);
        }
        waits
    }
}
