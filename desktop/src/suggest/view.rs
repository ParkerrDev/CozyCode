//! The menu itself: a drawer over the composer, as wide as it.
use super::{Input, Item, What};
use crate::{
    Action, Studio,
    chips::file_icon,
    controls::{BADGE, CAPTION, Icon, button, scroll},
    theme::Colors,
};
use omarchycode::{abilities::Origin, suggest::Kind};
use rune::{Align, El, Side, col, el, icon, row, text};

const ROW: f32 = 28.;
/// The tallest the list gets before it scrolls.
const TALL: f32 = 288.;
/// How far the drawer stands in from the sides of the composer.
const INSET: f32 = 22.;
const MARK: f32 = 16.;

pub(super) fn row_key(id: &str) -> String {
    format!("suggest-{id}")
}

const fn origin_mark(origin: Origin) -> Icon {
    match origin {
        Origin::Personal => Icon::Person,
        Origin::Project => Icon::Folder,
        Origin::App => Icon::Blocks,
        Origin::System => Icon::Settings,
        Origin::Provider => Icon::Skill,
    }
}

/// Where a skill comes from, as T3 Code's badge. Among commands the word
/// "Skill" goes without saying.
pub fn origin_badge(origin: Origin, whole: bool, c: Colors) -> El {
    let words = origin.label();
    let words = if whole {
        words
    } else {
        words.trim_end_matches(" Skill")
    };
    source_badge(origin, words, c)
}

fn source_badge(origin: Origin, words: &str, c: Colors) -> El {
    row()
        .center()
        .gap(4.)
        .h(18.)
        .px(4.)
        .shrink_by(0.)
        .radius(c.soft(4.))
        .fill(c.text.alpha(if c.dark() { 0.08 } else { 0.05 }))
        .child(origin_mark(origin).draw(12., c.text.alpha(0.8)))
        .child(text(words.to_owned()).font(BADGE).color(c.text))
}

const fn list_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Path => "Files and folders",
        Kind::Pull => "Pull requests",
        Kind::Slash => "Commands",
        Kind::Skill => "Skills",
    }
}

impl Studio {
    /// Only what `@` and `#` offer has a mark of its own.
    fn suggest_mark(&self, what: &What) -> Option<El> {
        let c = self.data.colors;
        Some(match what {
            What::Path(_, true) => Icon::Folder.draw(MARK, c.muted),
            What::Path(path, _) => icon(file_icon(path, c.dark()), MARK).color(c.muted),
            What::Thread(_) => Icon::Talk.draw(MARK, c.muted),
            What::Machine(_) => Icon::Server.draw(MARK, c.muted),
            What::Mention(account, _) => self.provider_mark(account, MARK),
            What::Pull(_, phase) => crate::forge::phase_mark(*phase, MARK, c),
            _ => return None,
        })
    }

    fn suggest_name(&self, item: &Item, slash: bool) -> El {
        let c = self.data.colors;
        let [_, _, width, _] = self.suggest.card;
        let prefix = (slash && matches!(item.what, What::Skill(..)))
            .then(|| text("/skill:").font(BADGE).color(c.muted));
        row()
            .center_y()
            .shrink_by(0.)
            .max_w((width - 2. * INSET) * 0.45)
            .children(prefix)
            .child(
                text(item.label.clone())
                    .font(BADGE)
                    .color(c.text)
                    .min_w(0.)
                    .shrink()
                    .truncate(),
            )
    }

    fn suggest_row(&self, item: &Item, kind: Kind) -> El {
        let c = self.data.colors;
        let current = self.suggest.at.as_ref() == Some(&item.id);
        let id = item.id.clone();
        let detail = text(item.detail.replace('\n', " "))
            .font(CAPTION)
            .color(c.muted)
            .grow(1.)
            .min_w(0.)
            .shrink()
            .truncate();
        let detail = if current {
            detail
                .help_when_truncated(item.detail.clone())
                .help_open(true)
        } else {
            detail
        };
        let badge = match item.what {
            What::Skill(ref name, origin) => Some(
                self.known_abilities(&self.active.provider)
                    .and_then(|a| a.sources.get(name))
                    .map_or_else(
                        || origin_badge(origin, kind == Kind::Skill, c),
                        |label| source_badge(origin, label, c),
                    ),
            ),
            _ => None,
        };
        button(
            row_key(&item.id),
            format!("{}, {}", item.label, item.detail),
            c,
            Action::Suggest(Input::Pick(item.id.clone())),
        )
        .h(ROW)
        .px(8.)
        .shrink_by(0.)
        .focusable(false)
        .role("option")
        .hover(c.text.alpha(0.))
        .fill(c.text.alpha(if current { 0.08 } else { 0. }))
        .on_hover_change(move |s: &mut Self, inside, _| {
            if inside {
                s.suggest.at = Some(id.clone());
            }
        })
        .children(self.suggest_mark(&item.what))
        .child(self.suggest_name(item, kind == Kind::Slash))
        .child(detail)
        .children(badge)
    }

    /// Why the list is empty: still reading, or nothing fits.
    fn suggest_empty(&self, kind: Kind, query: &str) -> String {
        match kind {
            Kind::Path if self.suggest.reading => "Searching workspace files...".into(),
            Kind::Path => "No matching files or folders.".into(),
            Kind::Pull if self.finding_pulls() => "Finding pull request...".into(),
            Kind::Pull => self.no_pulls(query),
            Kind::Skill | Kind::Slash if self.known_abilities(&self.active.provider).is_none() => {
                "Searching workspace skills...".into()
            }
            Kind::Skill => "No skills found. Try / to browse provider commands.".into(),
            Kind::Slash => "No matching command.".into(),
        }
    }

    /// A surface that comes out from under the top of the composer.
    pub fn drawer(&self, surface: El) -> El {
        let c = self.data.colors;
        let round = c.round(16.);
        let edge = c.text.alpha(if c.dark() { 0.09 } else { 0.1 });
        c.frost(surface)
            .corners([round, round, 0., 0.])
            .border_sides([1., 1., 0., 1.], edge)
    }

    pub fn suggest_menu(&self) -> Option<El> {
        let trigger = self.suggesting()?;
        let kind = trigger.kind;
        let c = self.data.colors;
        let count = u16::try_from(self.suggest.items.len()).unwrap_or(u16::MAX);
        let body = if count == 0 {
            el().px(20.).pt(14.).pb(11.).child(
                text(self.suggest_empty(kind, &trigger.query))
                    .font(CAPTION)
                    .color(c.muted)
                    .wrap(),
            )
        } else {
            let rows = self.suggest.items.iter();
            col().h((f32::from(count) * ROW + 16.).min(TALL)).child(
                scroll("suggest-list")
                    .padding(8.)
                    .children(rows.map(|item| self.suggest_row(item, kind))),
            )
        };
        let [_, _, width, _] = self.suggest.card;
        let drawer = col()
            .key("suggest-menu")
            .role("listbox")
            .label(list_name(kind))
            .w((width - 2. * INSET).max(240.))
            .on_any_press(|s: &mut Self, _, press, _| {
                let beside = press.x < 0. || press.y < 0. || press.x > press.w || press.y > press.h;
                if beside {
                    s.left_suggest((press.window_x, press.window_y));
                }
            })
            .child(body);
        // It follows the composer, which grows as the prompt does.
        Some(self.follow_anchor(
            self.drawer(drawer),
            // A tall composer has no room above it, only above its tools.
            if self.is_tall(&self.active) {
                format!("pane-{}/tools", self.active.number)
            } else {
                format!("pane-{}/card", self.active.number)
            },
            (Side::Top, Align::Center, 0.),
        ))
    }
}
