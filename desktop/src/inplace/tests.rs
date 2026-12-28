use super::{FIELD, Studio};
use crate::{
    check::click,
    pictures::tests::{paste, picture, png},
    tests::{live_runtime, pump_until, workspace},
};
use anyhow::{Context, Result, ensure};
use omarchycode::Store;
use rune::{ClipboardContent, Runtime};
use std::sync::atomic::AtomicBool;

fn editing(dir: &tempfile::TempDir) -> Result<(Store, Runtime<Studio>)> {
    drop(workspace(dir, 1)?);
    std::fs::write(
        dir.path().join("providers.json"),
        r#"[{"name":"Echo","command":"sh","args":["-c","cat >/dev/null; echo 'I only received notes.txt. Send the other files for comparison.'"]}]"#,
    )?;
    let store = Store::at(dir.path())?;
    let file = store.stage_bytes("notes.txt", b"original")?;
    store.run_with_files(
        1,
        ("Compare these files", &[file]),
        &AtomicBool::new(false),
        (|_| {}, |_| {}),
    )?;
    let mut rt = live_runtime(&store);
    pump_until(&mut rt, |s| s.message_by_id(1).is_some())?;
    click(&mut rt, "pane-1/prompt")?;
    rt.paste("Keep this draft");
    rt.state
        .active
        .files
        .push(store.stage_bytes("later.txt", b"unrelated")?);
    rt.frame(0.);
    click(&mut rt, "edit-1")?;
    ensure!(rt.find("in-place-attach").is_some());
    Ok((store, rt))
}

fn count(s: &Studio, n: usize) -> bool {
    s.inplace
        .as_ref()
        .is_some_and(|e| e.files.selected.len() == n && e.ready())
}

#[test]
fn paste_and_drop_into_edit_send_only_the_selected_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, mut rt) = editing(&dir)?;
    paste(
        &mut rt,
        ClipboardContent::default().with_image(picture(80, 54)?),
    );
    let file = dir.path().join("changes.txt");
    std::fs::write(&file, "changed")?;
    let at = rt.find(FIELD).context("editor")?;
    rt.drop_files(vec![file.clone()], Some(at));
    pump_until(&mut rt, |s| count(s, 3))?;
    std::fs::write(file, "too late")?;
    ensure!(rt.state.editing_unsaved());
    ensure!(rt.find("in-place-preview-1").is_some());
    crate::check::capture_review()(&mut rt, "edit-attachments")?;
    click(&mut rt, "in-place-remove-0")?;
    click(&mut rt, "in-place-again")?;
    pump_until(&mut rt, |s| {
        s.jobs.is_empty() && s.message_by_id(3).is_some()
    })?;
    let attached = store.attachments(3)?;
    ensure!(attached.len() == 2);
    ensure!(store.attachment_content(attached.first().context("image")?.id)? == png(80, 54)?);
    ensure!(store.attachment_content(attached.last().context("file")?.id)? == b"changed");
    ensure!(store.attachments(1)?.first().context("original")?.name == "notes.txt");
    ensure!(rt.state.active.draft.text == "Keep this draft");
    ensure!(rt.state.active.files.first().context("draft file")?.name == "later.txt");
    ensure!(rt.state.active.files.len() == 1);
    Ok(())
}

#[test]
fn save_files_without_resending_and_cancel_a_removal() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, mut rt) = editing(&dir)?;
    let path = dir.path().join("report.txt");
    std::fs::write(&path, "report")?;
    paste(
        &mut rt,
        ClipboardContent::default().with_files([path.clone(), path]),
    );
    pump_until(&mut rt, |s| count(s, 2))?;
    click(&mut rt, "in-place-save")?;
    pump_until(&mut rt, |s| {
        s.inplace.is_none() && s.message_by_id(1).is_some_and(|m| m.version == 1)
    })?;
    ensure!(store.turn_anchors(1)? == [1] && store.attachments(1)?.len() == 2);
    click(&mut rt, "edit-1")?;
    click(&mut rt, "in-place-remove-0")?;
    ensure!(count(&rt.state, 1));
    click(&mut rt, "in-place-cancel")?;
    ensure!(store.attachments(1)?.len() == 2 && rt.state.active.files.len() == 1);
    click(&mut rt, "edit-2")?;
    ensure!(rt.find("in-place-attach").is_none());
    Ok(())
}

#[test]
fn cancelled_paste_cannot_reach_a_reopened_edit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, mut rt) = editing(&dir)?;
    let image = ClipboardContent::default().with_image(picture(76, 40)?);
    rt.update(|s, tx| {
        s.paste_edit_files(&image, tx);
        s.send_in_place(tx);
        s.leave_in_place(tx);
        s.in_place_input(super::Input::Open(1, 0), tx);
    });
    rt.settle_all();
    rt.frame(0.);
    ensure!(
        count(&rt.state, 1),
        "reopened edit must contain the original file"
    );
    click(&mut rt, FIELD)?;
    ensure!(rt.presented_focus_key() == Some(FIELD));
    let path = dir.path().join("new.txt");
    std::fs::write(&path, "new")?;
    paste(&mut rt, ClipboardContent::default().with_files([path]));
    pump_until(&mut rt, |s| count(s, 2)).context("new file in reopened edit")?;
    let edit = rt.state.inplace.as_ref().context("edit")?;
    let new = edit.files.selected.last().context("added")?.clone();
    ensure!(new.name == "new.txt");
    click(&mut rt, "in-place-cancel")?;
    let db = rusqlite::Connection::open(dir.path().join("state.db"))?;
    pump_until(&mut rt, |_| {
        db.query_row("SELECT count(*) FROM draft_files", [], |row| {
            row.get::<_, i64>(0)
        }) == Ok(1)
    })
    .context("release both canceled files, keep the composer file")?;
    ensure!(new.content(&store).is_err());
    ensure!(store.turn_anchors(1)? == [1] && store.attachments(1)?.len() == 1);
    Ok(())
}

#[test]
fn removing_an_inline_file_keeps_other_text_and_allows_an_image_alone() -> Result<()> {
    let dir = tempfile::tempdir()?;
    drop(workspace(&dir, 1)?);
    let store = Store::at(dir.path())?;
    let notes = store.stage_bytes("input.txt", b"hello")?;
    let body = format!("Review {}", notes.link());
    store.run_with_files(
        1,
        (&body, &[notes]),
        &AtomicBool::new(false),
        (|_| {}, |_| {}),
    )?;
    let mut rt = live_runtime(&store);
    pump_until(&mut rt, |s| s.message_by_id(1).is_some())?;
    click(&mut rt, "edit-1")?;
    let edit = rt.state.inplace.as_ref().context("editor")?;
    ensure!(!edit.unsaved() && edit.body() == body);
    click(&mut rt, "in-place-remove-0")?;
    let edit = rt.state.inplace.as_mut().context("editor")?;
    ensure!(edit.body().trim() == "Review");
    edit.text.clear();
    paste(
        &mut rt,
        ClipboardContent::default().with_image(picture(64, 36)?),
    );
    pump_until(&mut rt, |s| count(s, 1))?;
    click(&mut rt, "in-place-again")?;
    pump_until(&mut rt, |s| {
        s.jobs.is_empty() && s.message_by_id(3).is_some()
    })?;
    ensure!(rt.state.message_by_id(3).context("sent")?.body == "Review the attached files.");
    ensure!(store.attachments(3)?.first().context("picture")?.mime == "image/png");
    Ok(())
}
