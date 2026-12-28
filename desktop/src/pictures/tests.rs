use super::{
    intake::{Paste, fitted, shows, sorted},
    view::inside,
};
use crate::{
    Studio,
    check::click,
    tests::{live_runtime, pump_until, workspace},
};
use anyhow::{Context, Result};
use omarchycode::Store;
use rune::{ClipboardContent, ClipboardImage, Key, KeyEvent, Mods, Runtime};
use std::{io::Cursor, path::PathBuf};
use tempfile::TempDir;

pub(crate) fn desk(dir: &TempDir, threads: usize) -> Result<(Store, Runtime<Studio>)> {
    drop(workspace(dir, threads)?);
    let store = Store::at(dir.path())?;
    let mut rt = live_runtime(&store);
    pump_until(&mut rt, |s| s.data.sidebar.threads.len() == threads)?;
    click(&mut rt, "pane-1/prompt")?;
    Ok((store, rt))
}

/// A picture with a sky and a hill, so a wrong crop or turn shows.
fn drawn(width: u32, height: u32) -> image::DynamicImage {
    image::RgbImage::from_fn(width, height, |x, y| {
        let slope = x.abs_diff(width / 2) / 3;
        if y > slope.saturating_add(height / 2) {
            return image::Rgb([64, 128, 80]);
        }
        let light = y.saturating_mul(90).checked_div(height).unwrap_or(0);
        let light = u8::try_from(light).unwrap_or(90);
        image::Rgb([light.saturating_add(90), light.saturating_add(150), 230])
    })
    .into()
}

fn bytes(width: u32, height: u32, format: image::ImageFormat) -> Result<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    drawn(width, height).write_to(&mut out, format)?;
    Ok(out.into_inner())
}

pub(crate) fn png(width: u32, height: u32) -> Result<Vec<u8>> {
    bytes(width, height, image::ImageFormat::Png)
}

pub(crate) fn picture(width: u32, height: u32) -> Result<ClipboardImage> {
    ClipboardImage::from_png(png(width, height)?).context("no image")
}

pub(crate) fn paste(rt: &mut Runtime<Studio>, content: ClipboardContent) {
    rt.paste_content(content);
    rt.frame(0.);
}

fn press(rt: &mut Runtime<Studio>, key: Key, cmd: bool) {
    let event = KeyEvent {
        key,
        mods: Mods {
            cmd,
            ..Mods::default()
        },
    };
    rt.update(|s, tx| {
        s.key(&event, tx);
        tx.settle();
    });
    rt.frame(0.);
}

pub(crate) fn names(s: &Studio) -> Vec<&str> {
    s.active.files.iter().map(|f| f.name.as_str()).collect()
}

fn tile(rt: &mut Runtime<Studio>, id: &str) -> Result<()> {
    for _ in 0..300 {
        pump_until(rt, |_| true)?;
        if rt.find(id).is_some() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    anyhow::bail!("no tile {id}. {:?}", rt.state.note)
}

#[test]
fn html_is_read_for_images_and_words() {
    assert_eq!(shows("<img src='a.png' alt='1 > 0'>"), (true, false));
    assert_eq!(
        shows("<style>p{}</style><p>&nbsp;</p><IMG src=a>"),
        (true, false)
    );
    assert_eq!(shows("<p>Look</p><img src=a>"), (true, true));
    assert_eq!(shows("<b>Only words</b>"), (false, true));
    assert_eq!(shows("<img src=\"never closed"), (true, false));
    assert_eq!(shows(""), (false, false));
}

#[test]
fn a_paste_is_what_was_copied() -> Result<()> {
    let image = || picture(4, 4);
    let alone = ClipboardContent::default().with_image(image()?);
    assert_eq!(sorted(&alone), Paste::Image);
    let browser = ClipboardContent::new("https://example.com/a.png")
        .with_html("<img src='https://example.com/a.png'>")
        .with_image(image()?);
    assert_eq!(sorted(&browser), Paste::Image);
    let word = ClipboardContent::new("A paragraph")
        .with_html("<p>A paragraph</p>")
        .with_image(image()?);
    assert_eq!(sorted(&word), Paste::Text);
    let chat = ClipboardContent::new("Look at this")
        .with_html("<p>Look at this</p><img src=a>")
        .with_image(image()?);
    assert_eq!(sorted(&chat), Paste::Both);
    let file = PathBuf::from("/tmp/a b.png");
    let files = ClipboardContent::new("/tmp/a b.png").with_files([file.clone()]);
    assert_eq!(sorted(&files), Paste::Files);
    let cells = ClipboardContent::new("Total 12").with_files([file]);
    assert_eq!(sorted(&cells), Paste::Text);
    assert_eq!(sorted(&ClipboardContent::new("words")), Paste::Text);
    Ok(())
}

#[test]
fn an_image_too_large_for_a_message_is_made_smaller() -> Result<()> {
    let mut seed = 7_u32;
    let noise = image::RgbImage::from_fn(2600, 2000, |_, _| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let [a, b, c, _] = seed.to_be_bytes();
        image::Rgb([a, b, c])
    });
    let mut out = Cursor::new(Vec::new());
    noise.write_to(&mut out, image::ImageFormat::Png)?;
    let large = out.into_inner();
    assert!(large.len() > 10 * 1024 * 1024);
    let small = fitted(&large).context("not fitted")?;
    assert!(small.len() <= 10 * 1024 * 1024);
    assert_eq!(
        image::guess_format(&small)?,
        image::ImageFormat::Jpeg,
        "a photo is smallest as JPEG"
    );
    assert!(fitted(b"not an image").is_none());
    Ok(())
}

#[test]
fn an_enlarged_image_keeps_its_shape() {
    assert_eq!(inside((400., 200.), (1000., 1000.)), (400., 200.));
    assert_eq!(inside((4000., 2000.), (1000., 1000.)), (1000., 500.));
    assert_eq!(inside((0., 0.), (10., 10.)), (1., 1.));
}

#[test]
fn a_pasted_image_is_attached_and_goes_with_the_prompt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, mut rt) = desk(&dir, 1)?;
    paste(
        &mut rt,
        ClipboardContent::default().with_image(picture(640, 360)?),
    );
    paste(
        &mut rt,
        ClipboardContent::default().with_image(picture(300, 300)?),
    );
    rt.paste("What is this?");
    rt.frame(0.);
    // Sent before the files are there: it waits for both.
    assert!(rt.state.pictures.busy());
    assert_eq!(rt.state.preparing_images(&rt.state.active).len(), 2);
    assert!(rt.find("pane-1/files").is_some());
    click(&mut rt, "pane-1/send")?;
    assert_eq!(rt.state.active.draft.text, "What is this?");
    pump_until(&mut rt, |s| s.active.draft.text.is_empty())?;
    pump_until(&mut rt, |s| {
        s.data
            .histories
            .get(&1)
            .is_some_and(|h| h.messages.iter().any(|m| m.attachments.len() == 2))
    })?;
    let history = rt.state.data.histories.get(&1).context("history")?;
    let sent = history
        .messages
        .iter()
        .find(|m| !m.attachments.is_empty())
        .context("no message")?;
    let kept: Vec<_> = sent.attachments.iter().map(|a| a.name.clone()).collect();
    assert_eq!(kept, ["image.png", "image-2.png"]);
    let id = sent.attachments.first().context("first")?.id;
    assert_eq!(store.attachment_content(id)?, png(640, 360)?);
    tile(&mut rt, &format!("pane-1/picture-sent-{id}"))
}

#[test]
fn small_images_can_be_removed_enlarged_and_copied() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_store, mut rt) = desk(&dir, 1)?;
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    let one = dir.path().join("one.png");
    let two = dir.path().join("two.jpg");
    std::fs::write(&one, png(640, 360)?)?;
    std::fs::write(&two, bytes(200, 400, image::ImageFormat::Jpeg)?)?;
    let files = ClipboardContent::new(format!("{}\n{}", one.display(), two.display()))
        .with_files([one, two]);
    paste(&mut rt, files);
    pump_until(&mut rt, |s| s.active.files.len() == 2)?;
    assert_eq!(names(&rt.state), ["one.png", "two.jpg"]);
    assert_eq!(rt.state.active.draft.text, "");
    tile(&mut rt, "pane-1/picture-1")?;
    click(&mut rt, "pane-1/picture-0")?;
    pump_until(&mut rt, |s| {
        s.pictures.shown.as_ref().is_some_and(|v| v.whole.is_some())
    })?;
    assert!(rt.find("picture-whole").is_some());
    press(&mut rt, Key::Right, false);
    press(&mut rt, Key::Right, false);
    assert_eq!(rt.state.pictures.shown.as_ref().map(|v| v.at), Some(1));
    press(&mut rt, Key::Command('c'), true);
    pump_until(&mut rt, |s| s.note.as_deref() == Some("Image copied"))?;
    let copied = clipboard.content().context("empty clipboard")?;
    let image = copied.image().context("nothing copied")?;
    assert_eq!(image.size(), (200, 400), "a JPEG is copied as PNG");
    press(&mut rt, Key::Escape, false);
    assert!(rt.state.pictures.shown.is_none());
    click(&mut rt, "pane-1/remove-0")?;
    pump_until(&mut rt, |s| s.active.files.len() == 1)?;
    assert_eq!(names(&rt.state), ["two.jpg"]);
    // What was copied here can be pasted here.
    paste(&mut rt, copied);
    pump_until(&mut rt, |s| s.active.files.len() == 2)
}

#[test]
fn a_decoded_image_builds_the_window_again() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_store, mut rt) = desk(&dir, 1)?;
    let image = picture(1200, 800)?;
    paste(&mut rt, ClipboardContent::default().with_image(image));
    tile(&mut rt, "pane-1/picture-0")?;
    click(&mut rt, "pane-1/picture-0")?;
    let state = &mut rt.state.pictures;
    let _ = state.arrived();
    let bytes: std::sync::Arc<[u8]> = png(1200, 800)?.into();
    let image = state.cache.as_ref().context("cache")?.load(bytes.clone());
    let shown = state.shown.as_mut().context("viewer")?;
    shown.whole = Some((image, bytes));
    let start = std::time::Instant::now();
    while !rt.state.pictures.arrived() {
        anyhow::ensure!(start.elapsed().as_secs() < 5, "nothing asked for it");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!rt.state.pictures.arrived(), "once is enough");
    Ok(())
}

#[test]
fn the_menu_of_an_image_copies_it() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_store, mut rt) = desk(&dir, 1)?;
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    paste(
        &mut rt,
        ClipboardContent::default().with_image(picture(64, 48)?),
    );
    tile(&mut rt, "pane-1/picture-0")?;
    rt.settle_all();
    rt.frame(0.);
    let (x, y) = rt.find("pane-1/picture-0").context("tile")?;
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    rt.frame(0.);
    click(&mut rt, "thread-menu-copy")?;
    assert!(rt.state.pictures.menu.is_none());
    pump_until(&mut rt, |s| s.note.as_deref() == Some("Image copied"))?;
    let copied = clipboard.content().context("empty clipboard")?;
    assert_eq!(copied.image().context("image")?.size(), (64, 48));
    Ok(())
}

#[test]
fn an_image_offered_only_as_jpeg_is_pasted_too() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_store, mut rt) = desk(&dir, 1)?;
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    let data = bytes(80, 60, image::ImageFormat::Jpeg)?;
    clipboard.set_content(ClipboardContent::default().with_type("image/jpeg", data));
    let offered = ClipboardContent::default()
        .with_offered_types(vec!["image/jpeg".into()])
        .into_offered_only();
    paste(&mut rt, offered);
    pump_until(&mut rt, |s| !s.active.files.is_empty())?;
    assert_eq!(names(&rt.state), ["image.jpg"]);
    Ok(())
}

#[test]
fn dropped_files_go_to_the_pane_under_them() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_store, mut rt) = desk(&dir, 2)?;
    let file = dir.path().join("plan.png");
    std::fs::write(&file, png(90, 90)?)?;
    let folder = dir.path().join("some folder");
    std::fs::create_dir(&folder)?;
    rt.settle_all();
    rt.frame(0.);
    let at = rt.find("pane-2/prompt").context("second prompt")?;
    rt.drop_files(vec![file, folder.clone()], Some(at));
    rt.frame(0.);
    pump_until(&mut rt, |s| !s.active.files.is_empty())?;
    assert_eq!(rt.state.active.number, 2);
    assert_eq!(names(&rt.state), ["plan.png"]);
    assert_eq!(rt.state.active.draft.text, "some folder ");
    let (_, id) = rt.state.active.draft.pills().next().context("chip")?;
    assert_eq!(id, format!("file:{}", folder.display()));
    Ok(())
}

#[test]
fn a_paste_with_no_field_focused_goes_to_the_prompt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_store, mut rt) = desk(&dir, 1)?;
    rt.update(|_, tx| tx.blur());
    rt.frame(0.);
    paste(
        &mut rt,
        ClipboardContent::default().with_image(picture(50, 50)?),
    );
    pump_until(&mut rt, |s| s.active.files.len() == 1)
}

#[test]
fn an_image_stays_with_the_thread_it_was_pasted_in() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_store, mut rt) = desk(&dir, 1)?;
    paste(
        &mut rt,
        ClipboardContent::default().with_image(picture(900, 900)?),
    );
    click(&mut rt, "new")?;
    click(&mut rt, "project-pick-1")?;
    assert!(rt.state.home(1).is_some());
    pump_until(&mut rt, |s| !s.pictures.busy())?;
    assert_eq!(rt.state.active.files.len(), 0);
    click(&mut rt, "thread-1")?;
    pump_until(&mut rt, |s| s.active.target.thread == Some(1))?;
    assert_eq!(names(&rt.state), ["image.png"]);
    Ok(())
}

/// Puts `count` images and a text file in the prompt.
fn fill(rt: &mut Runtime<Studio>, dir: &TempDir, count: usize) -> Result<()> {
    for size in [(1600, 900), (500, 900), (700, 700)].iter().take(count) {
        let image = picture(size.0, size.1)?;
        paste(rt, ClipboardContent::default().with_image(image));
    }
    let note = dir.path().join("notes for the review.txt");
    std::fs::write(&note, "notes")?;
    rt.drop_files(vec![note], rt.find("pane-1/prompt"));
    pump_until(rt, |s| s.active.files.len() > count)?;
    for i in 0..count {
        tile(rt, &format!("pane-1/picture-{i}"))?;
    }
    std::thread::sleep(std::time::Duration::from_millis(200));
    Ok(())
}

fn whole(rt: &mut Runtime<Studio>) -> Result<()> {
    pump_until(rt, |s| {
        s.pictures.shown.as_ref().is_some_and(|v| v.whole.is_some())
    })?;
    std::thread::sleep(std::time::Duration::from_millis(200));
    Ok(())
}

/// Pictures of images in the window, into the folder in `COZYCODE_PICTURES`.
#[test]
#[ignore = "draws pictures to look at"]
fn pictures() -> Result<()> {
    use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer, write_png};
    let out = PathBuf::from(std::env::var_os("COZYCODE_PICTURES").context("no folder")?);
    let gpu = Gpu::try_new(Gpu::instance(), None).map_err(anyhow::Error::msg)?;
    let target = Offscreen::new(&gpu.device, 1420, 900);
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let mut draw = |rt: &mut Runtime<Studio>, name: &str| -> Result<()> {
        // A large image takes a few frames to reach the screen.
        for _ in 0..4 {
            rt.settle_all();
            rt.frame(0.1);
            renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, rt);
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        let path = out.join(format!("images-{name}.png"));
        write_png(&path, 1420, 900, &target.read(&gpu.device))?;
        Ok(())
    };
    let dir = tempfile::tempdir()?;
    let (_store, mut rt) = desk(&dir, 1)?;
    for count in [1, 3] {
        fill(&mut rt, &dir, count)?;
        rt.paste("Make the hill greener");
        draw(&mut rt, &format!("draft-{count}"))?;
        click(&mut rt, "pane-1/send")?;
        pump_until(&mut rt, |s| {
            let sent = |m: &omarchycode::Message| m.attachments.len() > count;
            let history = s.data.histories.get(&1);
            s.jobs.is_empty() && history.is_some_and(|h| h.messages.iter().any(sent))
        })?;
    }
    let history = rt.state.data.histories.get(&1).context("history")?;
    let sent = history.messages.iter().flat_map(|m| &m.attachments);
    let id = sent.map(|a| a.id).max().context("sent")?.saturating_sub(2);
    let id = format!("pane-1/picture-sent-{id}");
    for _ in 0..30 {
        tile(&mut rt, &id)?;
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    rt.settle_all();
    rt.frame(0.1);
    let (x, y) = rt.find(&id).context("sent image")?;
    rt.pointer_move(x, y);
    draw(&mut rt, "sent")?;
    fill(&mut rt, &dir, 3)?;
    let (x, y) = rt.find("pane-1/picture-1").context("tile")?;
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    draw(&mut rt, "menu")?;
    click(&mut rt, "thread-menu-open")?;
    whole(&mut rt)?;
    draw(&mut rt, "large-tall")?;
    press(&mut rt, Key::Left, false);
    whole(&mut rt)?;
    draw(&mut rt, "large")
}
