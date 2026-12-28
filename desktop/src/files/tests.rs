//! Files on their way into a prompt, in its text, out of it, and as cards.
use crate::{
    Studio,
    check::click,
    pictures::tests::{desk, names, paste, picture, png},
    tests::pump_until,
};
use anyhow::{Context, Result};
use rune::{ClipboardContent, Key, KeyEvent, Mods, Runtime, TextEdit};
use std::path::PathBuf;

fn give(rt: &mut Runtime<Studio>, files: Vec<PathBuf>, held: usize) -> Result<()> {
    paste(rt, ClipboardContent::default().with_files(files));
    pump_until(rt, |s| {
        s.active.files.len() == held && s.pictures.coming(&s.active) == 0
    })
}

fn chips(s: &Studio) -> usize {
    s.active.draft.pills().count()
}

#[test]
fn a_file_is_named_in_the_text_and_an_image_only_among_words() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_store, mut rt) = desk(&dir, 1)?;
    let image = || Ok::<_, anyhow::Error>(ClipboardContent::default().with_image(picture(40, 30)?));
    paste(&mut rt, image()?);
    pump_until(&mut rt, |s| s.active.files.len() == 1)?;
    assert_eq!(
        rt.state.active.draft.text, "",
        "an image alone needs no name"
    );
    let log = dir.path().join("log.txt");
    std::fs::write(&log, "one line")?;
    give(&mut rt, vec![log], 2)?;
    assert_eq!(rt.state.active.draft.text, "log.txt ");
    // A chip is not a word, so the next image stays out of the text.
    let other = ClipboardContent::default().with_image(picture(41, 30)?);
    paste(&mut rt, other);
    pump_until(&mut rt, |s| s.active.files.len() == 3)?;
    assert_eq!(chips(&rt.state), 1);
    rt.paste("shows");
    rt.frame(0.);
    paste(
        &mut rt,
        ClipboardContent::default().with_image(picture(42, 30)?),
    );
    pump_until(&mut rt, |s| s.active.files.len() == 4)?;
    assert_eq!(rt.state.active.draft.text, "log.txt shows image-3.png ");
    let sent = rt.state.active.composed()?;
    let file = rt.state.active.files.last().context("image")?;
    assert!(sent.contains(&file.link()), "{sent}");
    Ok(())
}

#[test]
fn a_file_lands_where_the_caret_was_unless_the_text_moved_on() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_store, mut rt) = desk(&dir, 1)?;
    let log = dir.path().join("log.txt");
    std::fs::write(&log, "one")?;
    rt.paste("Read then stop");
    rt.frame(0.);
    rt.update(|s, _| s.active.draft.set_caret("Read".len()));
    give(&mut rt, vec![log.clone()], 1)?;
    assert_eq!(rt.state.active.draft.text, "Read log.txt then stop");
    std::fs::write(&log, "two")?;
    paste(&mut rt, ClipboardContent::default().with_files([log]));
    rt.update(|s, _| {
        let end = s.active.draft.text.len();
        s.active.draft.set_caret(end);
        s.active.draft.insert(" now");
    });
    pump_until(&mut rt, |s| s.active.files.len() == 2)?;
    assert_eq!(
        rt.state.active.draft.text,
        "Read log.txt then stop now log.txt "
    );
    Ok(())
}

#[test]
fn an_image_in_the_text_is_only_taken_out_after_a_yes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_store, mut rt) = desk(&dir, 1)?;
    rt.paste("Look at");
    rt.frame(0.);
    paste(
        &mut rt,
        ClipboardContent::default().with_image(picture(40, 30)?),
    );
    pump_until(&mut rt, |s| s.active.files.len() == 1)?;
    assert_eq!(rt.state.active.draft.text, "Look at image.png ");
    let ask = |rt: &mut Runtime<Studio>| {
        rt.update(|s, tx| s.file_action(super::Input::Remove(0), tx));
        rt.settle_all();
        rt.frame(0.);
    };
    ask(&mut rt);
    click(&mut rt, "file-remove-cancel")?;
    rt.settle_all();
    rt.frame(0.);
    assert!(rt.find("file-remove-confirm").is_none());
    assert_eq!((names(&rt.state).len(), chips(&rt.state)), (1, 1));
    ask(&mut rt);
    click(&mut rt, "file-remove-confirm")?;
    pump_until(&mut rt, |s| s.active.files.is_empty())?;
    assert_eq!(rt.state.active.draft.text, "Look at ");
    Ok(())
}

#[test]
fn a_file_whose_chip_is_gone_stands_over_the_text() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_store, mut rt) = desk(&dir, 1)?;
    let log = dir.path().join("log.txt");
    std::fs::write(&log, "one line")?;
    give(&mut rt, vec![log], 1)?;
    assert!(rt.find("pane-1/file-0").is_none(), "it shows twice");
    rt.update(|s, _| s.active.draft = TextEdit::new(""));
    rt.frame(0.);
    assert!(rt.find("pane-1/file-0").is_some());
    click(&mut rt, "pane-1/preview-0")?;
    rt.settle_all();
    rt.frame(0.);
    assert!(rt.find("chip-page").is_some(), "no preview");
    click(&mut rt, "chip-page-close")?;
    click(&mut rt, "pane-1/remove-0")?;
    pump_until(&mut rt, |s| s.active.files.is_empty())
}

#[test]
fn a_second_copy_is_dropped_and_an_edited_one_is_kept() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_store, mut rt) = desk(&dir, 1)?;
    let log = dir.path().join("log.txt");
    std::fs::write(&log, "one")?;
    give(&mut rt, vec![log.clone(), log.clone()], 1)?;
    give(&mut rt, vec![log.clone()], 1)?;
    assert_eq!(chips(&rt.state), 1);
    std::fs::write(&log, "two")?;
    give(&mut rt, vec![log], 2)
}

#[test]
fn long_text_becomes_a_file_unless_shift_is_held() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_store, mut rt) = desk(&dir, 1)?;
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    let long = "words ".repeat(6000);
    clipboard.set_text(&long);
    let press = |rt: &mut Runtime<Studio>, shift| {
        let event = KeyEvent {
            key: Key::Command('v'),
            mods: Mods { shift, ..Mods::CMD },
        };
        // The window hands a chord no field takes to the app.
        if shift {
            rt.update(|s, tx| assert!(s.key(&event, tx)));
        } else {
            rt.key(event);
        }
        rt.frame(0.);
        rt.frame(0.);
    };
    press(&mut rt, false);
    pump_until(&mut rt, |s| s.active.files.len() == 1)?;
    assert_eq!(rt.state.active.draft.text, "pasted-text.txt ");
    let note = rt.state.note.clone().unwrap_or_default();
    assert!(
        note.starts_with("Large paste attached as pasted-text.txt"),
        "{note}"
    );
    clipboard.set_text(&format!("{long}more"));
    press(&mut rt, false);
    pump_until(&mut rt, |s| s.active.files.len() == 2)?;
    assert_eq!(names(&rt.state), ["pasted-text.txt", "pasted-text-2.txt"]);
    press(&mut rt, true);
    assert!(rt.state.active.draft.text.ends_with("more"));
    assert_eq!(names(&rt.state).len(), 2);
    Ok(())
}

#[test]
fn what_cannot_go_along_says_why() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_store, mut rt) = desk(&dir, 1)?;
    let good = dir.path().join("good.png");
    std::fs::write(&good, png(20, 20)?)?;
    let cases = [
        ("none.txt", "", "'none.txt' is empty or could not be read."),
        ("none.png", "", "'none.png' could not be read as an image."),
        (
            "art.psd",
            "8BPS",
            "'art.psd' is not a supported image type. Attach GIF, HEIC, HEIF, JPEG, PNG, or WebP images.",
        ),
    ];
    for (at, (name, words, why)) in cases.into_iter().enumerate() {
        let path = dir.path().join(name);
        std::fs::write(&path, words)?;
        paste(
            &mut rt,
            ClipboardContent::default().with_files([path, good.clone()]),
        );
        pump_until(&mut rt, |s| s.pictures.coming(&s.active) == 0)?;
        assert_eq!(rt.state.note.as_deref(), Some(why));
        assert_eq!(names(&rt.state), ["good.png"], "case {at}");
    }
    Ok(())
}

#[test]
fn sent_files_are_cards_and_many_of_them_fold() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_store, mut rt) = desk(&dir, 1)?;
    let mut files = Vec::new();
    for n in 0..6 {
        let path = dir.path().join(format!("note-{n}.txt"));
        std::fs::write(&path, format!("note {n}"))?;
        files.push(path);
    }
    give(&mut rt, files, 6)?;
    rt.paste("Read these");
    rt.frame(0.);
    click(&mut rt, "pane-1/send")?;
    let thread = rt.state.active.target.thread.context("thread")?;
    pump_until(&mut rt, |s| {
        let page = s.data.histories.get(&thread);
        s.jobs.is_empty() && page.is_some_and(|h| h.messages.len() == 2)
    })?;
    let history = rt.state.data.histories.get(&thread).context("history")?;
    let message = history.messages.first().context("message")?;
    let more = format!("files-more-{}", message.id);
    let cards: Vec<String> = message
        .attachments
        .iter()
        .map(|f| format!("file-card-{}", f.id))
        .collect();
    assert_eq!(cards.len(), 6);
    let drawn = |rt: &Runtime<Studio>| {
        let all = rt.elements();
        cards
            .iter()
            .filter(|key| all.iter().any(|e| e.key.as_deref() == Some(key.as_str())))
            .count()
    };
    rt.settle_all();
    rt.frame(0.);
    assert_eq!(drawn(&rt), 3);
    click(&mut rt, &more)?;
    rt.settle_all();
    rt.frame(0.);
    assert_eq!(drawn(&rt), 6);
    Ok(())
}

#[test]
fn the_paperclip_offers_files_and_a_folder_which_is_only_named() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_store, mut rt) = desk(&dir, 1)?;
    assert!(rt.find("attach-menu").is_none());
    click(&mut rt, "pane-1/attach")?;
    rt.frame(1.);
    assert!(rt.find("attach-0").is_some() && rt.find("attach-1").is_some());
    click(&mut rt, "pane-1/attach")?;
    assert_eq!(rt.state.files_ui.menu, None, "a second press closes it");
    let folder = dir.path().join("plans");
    std::fs::create_dir(&folder)?;
    rt.update(|s, tx| s.name_folder(1, &folder, tx));
    assert_eq!(rt.state.active.draft.text, "plans ");
    assert_eq!(chips(&rt.state), 1);
    assert!(rt.state.active.files.is_empty(), "nothing is copied");
    let sent = rt.state.active.composed()?;
    assert!(sent.contains(&folder.display().to_string()), "{sent}");
    Ok(())
}
