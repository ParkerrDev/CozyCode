//! How each kind of mention looks: T3 Code's icon, color and tooltip.
use super::tone::{self, Hue};
use crate::{
    Pane, Studio,
    controls::Icon,
    files::size,
    forge,
    identity::{Artwork, artwork},
    theme::Colors,
};
use omarchycode::{
    Thread,
    github::forge::Phase,
    mentions::{Kind, base, chip::shortened},
    thread_link::ThreadLink,
};
use rune::{Color, PillStyle, Pixels};
use std::path::Path;

#[path = "../../../assets/file_icons.rs"]
mod file_icons;
pub use file_icons::file_icon;

/// Where a chip lies: in the prompt, or in a message that was sent.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Prompt,
    Bubble,
}

/// What a chip draws and says.
#[derive(Clone)]
pub struct Look {
    pub icon: Option<&'static rune::Icon>,
    /// A project's own image, in place of the icon.
    pub image: Option<Pixels>,
    pub ink: Color,
    pub label: String,
    /// What the pointer brings up. A chip that opens a card has none.
    pub help: String,
}

impl Look {
    /// A chip has no ground of its own, only its icon and its color.
    pub fn style(&self) -> PillStyle {
        let style = PillStyle::new()
            .bg(Color::TRANSPARENT)
            .fg(self.ink)
            .pad_x(0.)
            .margin_x(0.);
        match self.icon {
            Some(icon) => style.icon(icon),
            None => style,
        }
    }
}

/// Whether a file keeps the color of the text.
fn uncolored(name: &str) -> bool {
    let ending = name.rsplit_once('.').map_or("", |(_, ending)| ending);
    ending.eq_ignore_ascii_case("pdf")
}

/// The color of a document's own kind.
fn document(name: &str) -> Option<Hue> {
    let ending = name.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ending.as_str() {
        "doc" | "docx" | "odt" | "rtf" => tone::WORD,
        "csv" | "ods" | "tsv" | "xls" | "xlsx" => tone::SHEET,
        "odp" | "ppt" | "pptx" => tone::SLIDES,
        "epub" => tone::BOOK,
        _ => return None,
    })
}

const fn pull_hue(phase: Option<Phase>) -> Hue {
    match phase {
        None => tone::PULL,
        Some(Phase::Open) => tone::PULL_OPEN,
        Some(Phase::Draft) => tone::PULL_DRAFT,
        Some(Phase::Merged) => tone::PULL_MERGED,
        Some(_) => tone::PULL_CLOSED,
    }
}

pub const fn pull_words(phase: Phase) -> &'static str {
    match phase {
        Phase::Open => "Open",
        Phase::Draft => "Draft",
        Phase::Merged => "Merged",
        _ => "Closed",
    }
}

/// `#12` from the address of a pull request.
pub fn pull_label(url: &str) -> String {
    let number: String = url
        .rsplit_once("/pull/")
        .map_or_default(|(_, rest)| rest.chars().take_while(char::is_ascii_digit).collect());
    if number.is_empty() {
        "Pull request".into()
    } else {
        format!("#{number}")
    }
}

impl Studio {
    /// The folder paths in a pane are read from.
    pub fn chip_folder(&self, pane: &Pane) -> Option<String> {
        if pane.number == self.active.number {
            return self.working_folder().map(str::to_owned);
        }
        if let Some(id) = pane.target.thread.or(pane.target.parent)
            && let Some(folder) = self.thread(id).and_then(|t| t.folder.as_ref())
        {
            return Some(folder.clone());
        }
        let project = self.any_project(pane.target.project)?;
        project.roots.first().cloned()
    }

    /// How a mention looks. `name` is what it was called when it was written.
    pub fn chip_look(&self, kind: &Kind, name: &str, pane: &Pane, place: Place) -> Look {
        let c = self.data.colors;
        let mut look = match kind {
            Kind::Path(path) => self.path_look(path, pane),
            Kind::Skill(skill) => Look {
                icon: Some(Icon::Skill.symbol()),
                image: None,
                ink: tone::ink(tone::SKILL, c),
                label: self
                    .pane_skill(pane, skill)
                    .map_or(skill.as_str(), |s| s.shown())
                    .to_owned(),
                help: String::new(),
            },
            Kind::Model(account, model) => self.model_look(account, model),
            Kind::Thread(link) => self.thread_look(*link, name),
            Kind::Pull(url) => self.pull_look(url, name),
            Kind::Machine(machine) => Look {
                icon: Some(Icon::Server.symbol()),
                image: None,
                ink: tone::ink(tone::MACHINE, c),
                label: machine.clone(),
                help: if self.knows_machine(machine) {
                    "CozyCode computer".into()
                } else {
                    "Computer not in this app".into()
                },
            },
            Kind::Image(id) => attachment(Icon::Image, name, staged(pane, id), c),
            Kind::File(id) => attachment(file_mark(name), name, staged(pane, id), c),
        };
        if place == Place::Bubble && !tone::bubble_matches(c) {
            look.ink = c.text;
        }
        look
    }

    fn path_look(&self, path: &str, pane: &Pane) -> Look {
        let c = self.data.colors;
        let name = base(path);
        let seen = self.seen(path, self.chip_folder(pane).as_deref());
        let folder = seen.folder;
        let icon = if folder {
            Icon::Folder.symbol()
        } else {
            file_icon(name, c.dark())
        };
        let ink = if !folder && uncolored(name) {
            c.text
        } else {
            let own = document(name).filter(|_| !folder);
            tone::ink(own.unwrap_or(tone::MENTION), c)
        };
        Look {
            icon: Some(icon),
            image: None,
            ink,
            label: name.to_owned(),
            help: seen.bytes.map_or_else(
                || path.to_owned(),
                |bytes| format!("{path} · {}", size(bytes)),
            ),
        }
    }

    fn model_look(&self, account: &str, model: &str) -> Look {
        let c = self.data.colors;
        let Artwork { icon, logo } = artwork(self.agent_of(account), c.dark());
        let label = self.short_model(account, model);
        Look {
            icon: icon.or_else(|| Some(Icon::Models.symbol())),
            image: None,
            ink: logo.map_or(c.text, |logo| {
                let (chroma, hue) = tone::hue_of(logo);
                tone::ink((chroma, hue), c)
            }),
            help: String::new(),
            label,
        }
    }

    fn thread_look(&self, link: ThreadLink, name: &str) -> Look {
        let here = Some(link.workspace) == self.data.workspace;
        let thread = self.thread(link.thread).filter(|_| here);
        let title = thread.map_or(name, |t| self.display_title(t)).to_owned();
        Look {
            icon: Some(Icon::Chats.symbol()),
            image: thread.and_then(|t| self.threads.marks.pixels(t, self.data.colors.dark())),
            ink: tone::ink(tone::THREAD, self.data.colors),
            help: thread.map_or_else(|| title.clone(), |t| self.thread_words(t, &title)),
            label: title,
        }
    }

    /// A thread's title, project, branch and model, a line each.
    fn thread_words(&self, thread: &Thread, title: &str) -> String {
        let mut lines = vec![title.to_owned()];
        if let Some(project) = self.any_project(thread.project) {
            lines.push(project.name.clone());
        }
        if let Some(place) = self.thread_place(thread.id) {
            lines.push(place.branch.clone());
        }
        if let Some(model) = &thread.model {
            lines.push(self.short_model(&thread.provider, model));
        }
        lines.retain(|line| !line.trim().is_empty());
        lines.join("\n")
    }

    fn pull_look(&self, url: &str, name: &str) -> Look {
        let row = self.known_pull(url);
        if row.is_none() {
            self.want_pull(url);
        }
        let icon = row.map_or_else(|| Icon::Pull.symbol(), |row| forge::phase_icon(row.phase));
        let label = if name.is_empty() {
            pull_label(url)
        } else {
            name.to_owned()
        };
        Look {
            icon: Some(icon),
            image: None,
            ink: tone::ink(pull_hue(row.map(|r| r.phase)), self.data.colors),
            help: row.map_or_else(|| url.to_owned(), pull_help),
            label,
        }
    }

    /// The program behind an account, which has the logo.
    pub fn agent_of<'a>(&'a self, account: &'a str) -> &'a str {
        let profile = self.data.profiles.iter().find(|p| p.name == account);
        profile
            .and_then(|p| Path::new(&p.command).file_name()?.to_str())
            .unwrap_or(account)
    }

    pub fn knows_machine(&self, name: &str) -> bool {
        self.devices.computers.list.iter().any(|m| m.name == name)
    }
}

/// `Pull request #42 Open`, its title and where it goes, a line each.
fn pull_help(row: &omarchycode::github::forge::Item) -> String {
    let mut lines = vec![
        format!("Pull request #{} {}", row.number, pull_words(row.phase)),
        row.title.clone(),
    ];
    if !row.head.is_empty() && !row.base.is_empty() {
        lines.push(format!("{} → {}", row.head, row.base));
    }
    lines.join("\n")
}

/// How large a file of the draft is.
fn staged(pane: &Pane, reference: &str) -> Option<u64> {
    let file = pane.files.iter().find(|f| f.reference() == reference)?;
    Some(u64::from(file.bytes))
}

/// The whole name of an attachment, and its size under it.
pub fn attached_help(name: &str, bytes: Option<u64>) -> String {
    bytes.map_or_else(
        || name.to_owned(),
        |bytes| format!("{name}\n{}", size(bytes)),
    )
}

/// An image or a file that goes along: its name in the color of the text.
fn attachment(icon: Icon, name: &str, bytes: Option<u64>, c: Colors) -> Look {
    Look {
        icon: Some(icon.symbol()),
        image: None,
        ink: c.text,
        label: shortened(name),
        help: attached_help(name, bytes),
    }
}

fn file_mark(name: &str) -> Icon {
    let ending = name.rsplit_once('.').map(|(_, end)| end.to_lowercase());
    let film = ["mp4", "mov", "m4v", "webm", "mkv", "avi", "ogv"];
    if ending.is_some_and(|end| film.contains(&end.as_str())) {
        Icon::Film
    } else {
        Icon::Clip
    }
}
