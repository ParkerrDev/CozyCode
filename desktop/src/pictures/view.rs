//! Small images, the menu on one, and one enlarged.
use super::{Input, Menu, Small, Source};
use crate::{
    Action, Pane, PaneAction, Studio,
    controls::{CAPTION, Icon, LABEL, small},
    files,
};
use omarchycode::Message;
use rune::{El, ImageMenu, SurfaceFit, Tx, col, el, row, text};

/// A small image in the prompt, as large as T3 Code's.
const TILE: f32 = 64.;
const HEAD: f32 = 44.;

fn act(input: Input) -> Action {
    Action::Picture(input)
}

/// The largest size with this shape that fits, never larger than drawn.
pub(super) fn inside((w, h): (f32, f32), (most_w, most_h): (f32, f32)) -> (f32, f32) {
    let scale = (most_w / w.max(1.)).min(most_h / h.max(1.)).min(1.);
    ((w * scale).max(1.), (h * scale).max(1.))
}

impl Studio {
    pub(crate) fn stash_thumbnail(&self, file: &omarchycode::DraftFile) -> El {
        if let Some(source) = Source::draft(file)
            && let Small::Here(image) = self.pictures.small(&source)
        {
            return el()
                .w(20.)
                .h(20.)
                .radius(4.)
                .pixels_fit(image.pixels(), SurfaceFit::Fill);
        }
        rune::icon(
            crate::chips::file_icon(&file.name, self.data.colors.dark()),
            16.,
        )
        .color(self.data.colors.muted)
    }

    /// One image, cut to `size`. Nothing when it cannot be drawn, and then
    /// its name stands there as for any other file.
    fn tile(&self, menu: Menu, (w, h): (f32, f32)) -> Option<El> {
        let c = self.data.colors;
        let source = menu.group.get(menu.at)?;
        let image = match self.pictures.small(source) {
            Small::Name => return None,
            Small::Soon => None,
            Small::Here(image) => Some(image),
        };
        let name = source.name().to_owned();
        let around = format!("{}-around", menu.anchor);
        let open = act(Input::Open(menu.group.clone(), menu.at));
        let mut face = el()
            .key(menu.anchor.clone())
            .role("button")
            .label(format!("Enlarge {name}"))
            .help(name)
            .focusable(true)
            .w(w)
            .h(h)
            .radius(c.soft(8.))
            .fill(c.text.alpha(0.06))
            .border(1., c.line)
            .on_press(move |s: &mut Self, tx: &mut Tx| s.act(open.clone(), tx))
            .on_secondary_press(move |s: &mut Self, _, tx| {
                s.act(act(Input::Menu(Some(menu.clone()))), tx);
            });
        if let Some(image) = image {
            face = face.pixels_fit(image.pixels(), SurfaceFit::Fill);
        }
        let tile = row().key(around).shrink_by(0.).w(w).h(h);
        Some(tile.hover_group().child(face))
    }

    /// A small button on an image, readable over any of them.
    fn on_tile(&self, button: El) -> El {
        let c = self.data.colors;
        let button = button
            .w(22.)
            .h(22.)
            .radius(c.round(7.))
            .fill(c.surface.alpha(0.9))
            .hover(c.surface.mix(c.text, 0.12));
        row().child(button).pin(None, Some(4.), Some(4.), None)
    }

    /// The images of a draft, and which of its files they are.
    pub fn draft_pictures(&self, pane: &Pane) -> Vec<(usize, El)> {
        let n = pane.number;
        let found: Vec<(usize, Source)> = pane
            .files
            .iter()
            .enumerate()
            .filter_map(|(i, file)| Some((i, Source::draft(file)?)))
            .collect();
        let group: Vec<Source> = found.iter().map(|(_, s)| s.clone()).collect();
        let tile = |(at, (i, _)): (usize, &(usize, Source))| {
            let menu = Menu {
                pane: n,
                anchor: format!("pane-{n}/picture-{i}"),
                group: group.clone(),
                at,
                draft: Some(*i),
            };
            let remove = small(
                format!("pane-{n}/remove-{i}"),
                "Remove image",
                Icon::X,
                self.data.colors,
                Action::InPane(n, PaneAction::File(files::Input::Remove(*i))),
            );
            let tile = self.tile(menu, (TILE, TILE))?;
            Some((*i, tile.child(self.on_tile(remove))))
        };
        found.iter().enumerate().filter_map(tile).collect()
    }

    /// Reserve the thumbnail slots while a paste is being decoded.
    pub fn preparing_images(&self, pane: &Pane) -> Vec<El> {
        let c = self.data.colors;
        let n = pane.number;
        self.pictures
            .arriving
            .iter()
            .filter(|a| {
                pane.incoming.contains(&a.ticket)
                    && super::intake::same_place(pane, a.target)
                    && a.since.elapsed() < super::PATIENCE
            })
            .flat_map(|a| (0..a.images).map(move |i| (a.ticket, i)))
            .take(omarchycode::MAX_FILES)
            .map(|(ticket, i)| {
                row()
                    .key(format!("pane-{n}/preparing-{ticket}-{i}"))
                    .label("Preparing image")
                    .w(TILE)
                    .h(TILE)
                    .shrink_by(0.)
                    .center()
                    .radius(c.soft(8.))
                    .fill(c.text.alpha(0.06))
                    .border(1., c.line)
                    .child(Icon::Image.draw(18., c.muted))
            })
            .collect()
    }

    /// The images of a message, larger when it has only one.
    pub fn sent_pictures(&self, n: u8, message: &Message) -> Vec<(i64, El)> {
        let files = message.attachments.iter();
        let group: Vec<Source> = files.filter_map(Source::sent).collect();
        let size = if group.len() == 1 {
            (240., 160.)
        } else {
            (132., 88.)
        };
        let tile = |(at, source): (usize, &Source)| {
            let Source::Sent(id, _) = source else {
                return None;
            };
            let menu = Menu {
                pane: n,
                anchor: format!("pane-{n}/picture-sent-{id}"),
                group: group.clone(),
                at,
                draft: None,
            };
            let copy = small(
                format!("copy-picture-{id}"),
                "Copy image",
                Icon::Copy,
                self.data.colors,
                act(Input::Copy(source.clone())),
            );
            let copy = self.on_tile(copy).group_opacity(0., 1.);
            Some((*id, self.tile(menu, size)?.child(copy)))
        };
        group.iter().enumerate().filter_map(tile).collect()
    }

    /// The menu of the image that was right clicked.
    fn picture_menu(&self) -> Option<El> {
        let menu = self.pictures.menu.as_ref()?;
        let source = menu.group.get(menu.at)?;
        let file = |input| Action::InPane(menu.pane, PaneAction::File(input));
        let rest = match (source, menu.draft) {
            (Source::Sent(id, _), _) => vec![
                ("save", "Save a copy", file(files::Input::Save(*id))),
                ("reuse", "Attach again", file(files::Input::Reuse(*id))),
            ],
            (_, Some(i)) => vec![("remove", "Remove", file(files::Input::Remove(i)))],
            _ => Vec::new(),
        };
        let open = act(Input::Open(menu.group.clone(), menu.at));
        let mut lines = vec![
            ("copy", "Copy image", act(Input::Copy(source.clone()))),
            ("open", "Enlarge", open),
        ];
        lines.extend(rest);
        Some(self.short_menu("picture-menu", "Image actions", &menu.anchor, lines))
    }

    /// The menu and the enlarged image, over everything else.
    pub fn with_pictures(&self, root: El, width: f32, height: f32) -> El {
        root.children(self.picture_menu())
            .children(self.picture_scrim(width, height))
            .children(self.picture_viewer(width, height))
    }

    fn picture_scrim(&self, width: f32, height: f32) -> Option<El> {
        self.pictures.shown.as_ref()?;
        Some(
            self.animate_panel(
                el().key("picture-scrim")
                    .w(width)
                    .h(height)
                    .pin(Some(0.), Some(0.), None, None)
                    .fill(self.data.colors.background.alpha(0.92)),
            ),
        )
    }

    /// The enlarged image, with its name and what can be done with it.
    fn picture_viewer(&self, width: f32, height: f32) -> Option<El> {
        let c = self.data.colors;
        let shown = self.pictures.shown.as_ref()?;
        let source = shown.source()?;
        let whole = shown.whole.as_ref().filter(|(image, _)| image.is_ready());
        let small = || match self.pictures.small(source) {
            Small::Here(image) => Some(image),
            _ => None,
        };
        let image = whole.map(|(image, _)| image).or_else(small);
        let room = (width * 0.92, height * 0.9 - HEAD);
        let density = self.selector.web.scale.get().max(1.);
        let (w, h) = match (whole, image.and_then(rune::Image::size)) {
            (Some(_), Some([w, h])) => {
                let points = |n: u32| f32::from(u16::try_from(n).unwrap_or(u16::MAX)) / density;
                inside((points(w), points(h)), room)
            }
            // The small one has the shape but not the size.
            (None, Some([w, h])) => {
                let points = |n: u32| f32::from(u16::try_from(n).unwrap_or(u16::MAX)) * 8.;
                inside((points(w), points(h)), room)
            }
            _ => inside((640., 400.), room),
        };
        let (w, h) = (w * shown.zoom, h * shown.zoom);
        let mut face = el()
            .key("picture-whole")
            .shrink_by(0.)
            .w(w)
            .h(h)
            .radius(c.soft(10.));
        if let Some(image) = image {
            face = face.pixels_fit(image.pixels(), SurfaceFit::Fit);
        }
        if let Some((image, bytes)) = whole {
            let menu = ImageMenu::new(image).save_bytes(bytes.clone());
            face = face.image_menu(menu.file_name(source.name()));
        }
        let wide = w.max(500_f32.min(width - 16.)).min(room.0);
        let tall = h.min(room.1).max(1.);
        let stage = col()
            .key(format!("picture-stage-{}-{}", shown.at, shown.zoom))
            .w(wide)
            .h(tall)
            .scroll_xy()
            .child(row().w(w.max(wide)).h(h).shrink_by(0.).center().child(face));
        let panel = col()
            .key("picture-viewer")
            .role("dialog")
            .label(source.name().to_owned())
            .w(wide)
            .h(tall + HEAD)
            .pin(
                Some((width - wide) / 2.),
                Some((height - tall - HEAD) / 2.),
                None,
                None,
            )
            .modal_tx(true, |s: &mut Self, tx| s.picture_input(Input::Close, tx))
            .child(self.picture_head(source, shown))
            .child(stage);
        Some(self.pop_centred(panel))
    }

    fn zoom_buttons(&self, shown: &super::Shown) -> El {
        let c = self.data.colors;
        let zoom = shown.zoom;
        let mut tools = row()
            .gap(2.)
            .center_y()
            .child(
                small(
                    "picture-minus",
                    "Zoom out",
                    Icon::Minus,
                    c,
                    act(Input::Zoom(zoom / 1.5)),
                )
                .disabled(zoom <= 1.),
            )
            .child(small(
                "picture-fit",
                "Fit image",
                Icon::Expand,
                c,
                act(Input::Zoom(1.)),
            ))
            .child(
                small(
                    "picture-plus",
                    "Zoom in",
                    Icon::Add,
                    c,
                    act(Input::Zoom(zoom * 1.5)),
                )
                .disabled(zoom >= 8.),
            );
        if let Some(Source::Local(path)) = shown
            .source()
            .filter(|v| matches!(v,Source::Local(p) if super::media::video(p)))
        {
            let file = path.clone();
            tools = tools.child(
                row()
                    .key("picture-play")
                    .w(28.)
                    .h(28.)
                    .center()
                    .role("button")
                    .label("Play video")
                    .focusable(true)
                    .help("Play video")
                    .on_press(move |s: &mut Self| s.play_file(file.clone()))
                    .child(Icon::Play.draw(16., c.text)),
            );
        }
        tools.children(
            shown
                .gallery
                .as_ref()
                .and_then(|g| self.gallery_pick(g, shown.at)),
        )
    }

    fn picture_head(&self, source: &Source, shown: &super::Shown) -> El {
        let (at, of) = (shown.at, shown.group.len());
        let c = self.data.colors;
        let name = text(source.name().to_owned())
            .font(LABEL)
            .color(c.text)
            .truncate()
            .min_w(0.)
            .shrink();
        let mut head = row()
            .w_full()
            .h(HEAD)
            .gap(4.)
            .center_y()
            .child(name)
            .child(el().grow(1.));
        if of > 1 {
            let place = format!("{} of {of}", at.saturating_add(1));
            let next = at.saturating_add(1);
            head = head
                .child(
                    small(
                        "picture-back",
                        "Previous image",
                        Icon::Back,
                        c,
                        act(Input::Go(at.saturating_sub(1))),
                    )
                    .disabled(at == 0),
                )
                .child(text(place).font(CAPTION).color(c.muted))
                .child(
                    small(
                        "picture-next",
                        "Next image",
                        Icon::Forward,
                        c,
                        act(Input::Go(next)),
                    )
                    .disabled(next >= of),
                )
                .child(el().w(8.));
        }
        head.child(self.zoom_buttons(shown))
            .child(small(
                "picture-copy",
                "Copy image",
                Icon::Copy,
                c,
                act(Input::Copy(source.clone())),
            ))
            .child(small(
                "picture-close",
                "Close",
                Icon::X,
                c,
                act(Input::Close),
            ))
    }
}
