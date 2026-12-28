use super::{Change, Gallery, Subject};
use crate::{Project, Store, identity::Folders};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

struct Fixture {
    store: Store,
    root: PathBuf,
    id: i64,
    thread: i64,
}

fn setup(home: &Path) -> Result<Fixture> {
    let base = home.canonicalize()?;
    let root = base.join("Sample");
    fs::create_dir_all(root.join("art"))?;
    let store = Store::at(base.join("data"))?;
    let id = store.project("Sample", &[root.display().to_string()])?;
    let thread = store.thread(id, "Codex", None)?;
    store.rename_thread(thread, "Original")?;
    Ok(Fixture {
        store,
        root,
        id,
        thread,
    })
}

impl Fixture {
    fn project(&self) -> Result<Project> {
        self.store
            .snapshot()?
            .projects
            .into_iter()
            .find(|p| p.id == self.id)
            .context("project in snapshot")
    }

    fn link(&self, key: Subject, from: &str) -> Result<()> {
        self.store.set_identity(
            key,
            &Change {
                from: Some(from),
                ..Change::default()
            },
        )?;
        Ok(())
    }

    fn icon(&self, key: Subject, path: &str) -> Result<()> {
        self.store.set_identity(
            key,
            &Change {
                icon: Some(path),
                ..Change::default()
            },
        )?;
        Ok(())
    }

    fn picture(&self, key: Subject) -> Result<Option<Vec<u8>>> {
        Ok(self
            .store
            .refresh_identities()?
            .entries
            .get(&key)
            .and_then(super::Details::picture))
    }
}

#[test]
fn linked_names_follow_edits_but_an_inline_rename_wins() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let f = setup(dir.path())?;
    let key = Subject::Project(f.id);
    let item = Subject::Thread(f.thread);
    let file = f.root.join("identity.json");
    fs::write(&file, r#"{"name":"Lighthouse","icon":"art/logo.svg"}"#)?;
    fs::write(f.root.join("art/logo.svg"), "lamp")?;
    symlink("identity.json", f.root.join("current.json"))?;
    f.link(key, "current.json")?;
    f.link(item, "project")?;
    ensure!(f.store.thread_by_id(f.thread)?.title == "Lighthouse");
    ensure!(f.picture(key)?.as_deref() == Some(b"lamp".as_slice()));
    fs::write(&file, "{")?;
    ensure!(!f.store.refresh_identities()?.changed);
    ensure!(f.project()?.name == "Lighthouse");
    fs::write(f.root.join("next.json"), r#"{"name":"Harbor"}"#)?;
    symlink("next.json", f.root.join("temp"))?;
    fs::rename(f.root.join("temp"), f.root.join("current.json"))?;
    let reopened = Store::at(f.store.directory())?;
    ensure!(reopened.refresh_identities()?.changed);
    ensure!(f.project()?.name == "Harbor");
    ensure!(f.store.thread_by_id(f.thread)?.title == "Harbor");
    f.store.rename_thread(f.thread, "Keep this")?;
    fs::write(f.root.join("next.json"), r#"{"name":"Port"}"#)?;
    reopened.refresh_identities()?;
    ensure!(f.project()?.name == "Port");
    ensure!(f.store.thread_by_id(f.thread)?.title == "Keep this");
    ensure!(!reopened.identities()?.entries.contains_key(&item));
    Ok(())
}

#[test]
fn thread_art_overrides_project_art_and_reloads_after_replace_or_reset() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let f = setup(dir.path())?;
    let mut gallery = Gallery::default();
    let project = Subject::Project(f.id);
    let thread = Subject::Thread(f.thread);
    let projects = [f.project()?];
    let scan = |g: &mut Gallery| -> Result<_> { Ok(g.refresh(&f.store, &projects)?.images) };
    ensure!(scan(&mut gallery)?.is_empty());
    fs::write(f.root.join("icon.png"), "first")?;
    ensure!(scan(&mut gallery)?.get(&project) == Some(&Some(b"first".to_vec())));
    ensure!(scan(&mut gallery)?.is_empty());
    let file = f.root.join("art/chosen.png");
    fs::write(&file, "pick")?;
    f.icon(thread, file.to_str().context("path")?)?;
    ensure!(scan(&mut gallery)?.get(&thread) == Some(&Some(b"pick".to_vec())));
    fs::write(f.root.join("art/new.png"), "next")?;
    fs::rename(f.root.join("art/new.png"), &file)?;
    ensure!(scan(&mut gallery)?.get(&thread) == Some(&Some(b"next".to_vec())));
    f.icon(thread, "")?;
    ensure!(scan(&mut gallery)?.get(&thread) == Some(&None));
    fs::remove_file(f.root.join("icon.png"))?;
    ensure!(scan(&mut gallery)?.get(&project) == Some(&None));
    Ok(())
}

#[test]
fn a_detached_thread_keeps_the_chosen_files_across_an_offline_rename() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let f = setup(dir.path())?;
    let key = Subject::Thread(f.thread);
    let meta = r#"{"title":"Chosen","icon":"logo.svg"}"#;
    fs::write(f.root.join("chat.json"), meta)?;
    fs::write(f.root.join("logo.svg"), "first")?;
    f.link(key, "chat.json")?;
    f.store.detach_thread(f.thread)?;
    let chats = f.store.directory().join("scratch");
    fs::write(chats.join("chat.json"), r#"{"title":"Wrong"}"#)?;
    fs::write(chats.join("logo.svg"), "wrong")?;
    ensure!(f.picture(key)? == Some(b"first".to_vec()));
    let new = dir.path().canonicalize()?.join("Moved");
    fs::rename(&f.root, &new)?;
    fs::write(new.join("chat.json"), meta.replace("Chosen", "Updated"))?;
    fs::write(new.join("logo.svg"), "second")?;
    let reopened = Store::at(f.store.directory())?;
    let moved = Folders::default().refresh(&reopened, &[f.project()?])?;
    if new.metadata()?.created().is_ok() {
        ensure!(moved);
    } else {
        reopened.relocate_folder(
            f.id,
            f.root.to_str().context("old")?,
            new.to_str().context("new")?,
        )?;
    }
    ensure!(f.picture(key)? == Some(b"second".to_vec()));
    let t = reopened.thread_by_id(f.thread)?;
    ensure!(t.title == "Updated" && t.project == reopened.scratch()?);
    ensure!(t.folder.is_none());
    Ok(())
}

#[test]
fn a_running_move_uses_the_destination_files_and_rolls_back_invalid_edits() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let f = setup(dir.path())?;
    let project = f.store.scratch()?;
    let thread = f.store.thread(project, "Codex", None)?;
    fs::write(f.root.join("chat.json"), r#"{"title":"New project"}"#)?;
    f.store
        .change("UPDATE threads SET status='running' WHERE id=?", [thread])?;
    let link = Change {
        from: Some("chat.json"),
        ..Change::default()
    };
    f.store.place_thread(thread, Some(f.id), Some(&link))?;
    ensure!(f.store.thread_by_id(thread)?.project == project);
    let bad = Change {
        icon: Some("missing.png"),
        ..Change::default()
    };
    ensure!(
        f.store
            .place_thread(thread, Some(project), Some(&bad))
            .is_err()
    );
    f.store
        .change("UPDATE threads SET status='idle' WHERE id=?", [thread])?;
    let t = f.store.thread_by_id(thread)?;
    ensure!(t.project == f.id && t.title == "New project");
    Ok(())
}

#[test]
fn files_cannot_escape_the_project_or_switch_the_working_folder() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let f = setup(dir.path())?;
    let key = Subject::Thread(f.thread);
    let file = dir.path().join("outside.svg");
    fs::write(&file, "outside")?;
    symlink(&file, f.root.join("art/escape.svg"))?;
    for path in [
        "art/escape.svg",
        "../outside.svg",
        file.to_str().context("path")?,
        "missing.png",
    ] {
        ensure!(f.icon(key, path).is_err());
    }
    let meta = f.root.join("chat.json");
    fs::write(
        &meta,
        r#"{"title":"Chosen", "icon":"../outside.svg", "folder":"/"}"#,
    )?;
    f.link(key, "chat.json")?;
    ensure!(f.picture(key)?.is_none());
    ensure!(f.store.thread_by_id(f.thread)?.title == "Chosen");
    ensure!(f.store.thread_by_id(f.thread)?.folder.is_none());
    fs::write(&meta, r#"{"title":"multi\nline"}"#)?;
    f.store.refresh_identities()?;
    ensure!(f.store.thread_by_id(f.thread)?.title == "Chosen");
    let large = fs::File::create(f.root.join("large.png"))?;
    large.set_len(2_097_153)?;
    ensure!(f.icon(key, "large.png").is_err());
    Ok(())
}

#[test]
fn relocated_projects_keep_pinned_threads_names_files_and_history() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let f = setup(dir.path())?;
    let key = Subject::Thread(f.thread);
    let old = f.root.to_str().context("path")?;
    f.store.set_folder(f.thread, Some(old))?;
    f.store.enable_recovery(f.id, true)?;
    f.link(key, "folder")?;
    fs::write(f.root.join("art/logo.png"), "mark")?;
    f.icon(Subject::Project(f.id), "art/logo.png")?;
    let mut folders = Folders::default();
    ensure!(!folders.refresh(&f.store, &[f.project()?])?);
    let moved = dir.path().canonicalize()?.join("Harbor");
    fs::rename(&f.root, &moved)?;
    ensure!(folders.refresh(&f.store, &[f.project()?])?);
    f.store.refresh_identities()?;
    let project = f.project()?;
    ensure!(project.name == "Harbor");
    ensure!(project.roots == [moved.display().to_string()]);
    let t = f.store.thread_by_id(f.thread)?;
    ensure!(t.project == f.id && t.title == "Harbor" && t.folder.as_deref() == moved.to_str());
    let db = f.store.db()?;
    ensure!(Store::context_roots(&db, f.id, t.id)? == project.roots);
    let root: String = db.query_row(
        "SELECT root FROM recovery_roots WHERE project=?",
        [f.id],
        |r| r.get(0),
    )?;
    ensure!(Path::new(&root) == moved);
    ensure!(f.picture(Subject::Project(f.id))? == Some(b"mark".to_vec()));
    Ok(())
}

#[test]
fn queued_relocation_survives_restart_and_does_not_adopt_a_replacement() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let f = setup(dir.path())?;
    let old = f.root.to_str().context("path")?;
    f.store.edit_project(&f.project()?, "Custom", old)?;
    let parent = dir.path().canonicalize()?.join("new-place");
    let new = parent.join("New");
    fs::create_dir(&parent)?;
    fs::rename(&f.root, &new)?;
    fs::create_dir(&f.root)?;
    ensure!(
        f.store
            .relocate_folder(f.id, old, parent.to_str().context("parent")?)
            .is_err()
    );
    f.store
        .change("UPDATE threads SET status='running' WHERE id=?", [f.thread])?;
    ensure!(
        !f.store
            .relocate_folder(f.id, old, new.to_str().context("new")?)?
    );
    ensure!(f.project()?.roots == [old]);
    ensure!(f.store.verify_directory(f.id, old).is_err());
    f.store
        .change("UPDATE threads SET status='idle' WHERE id=?", [f.thread])?;
    let reopened = Store::at(f.store.directory())?;
    ensure!(Folders::default().refresh(&reopened, &[f.project()?])?);
    ensure!(f.project()?.name == "Custom");
    ensure!(f.project()?.roots == [new.display().to_string()]);
    Ok(())
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn directory_handle_tracks_a_secondary_root_across_parents() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let f = setup(dir.path())?;
    let base = dir.path().canonicalize()?;
    let second = base.join("other");
    let target = f.root.join("sibling");
    fs::create_dir(&second)?;
    f.store.add_root(f.id, second.to_str().context("path")?)?;
    fs::write(second.join("my.svg"), "second")?;
    f.icon(
        Subject::Project(f.id),
        second.join("my.svg").to_str().context("icon")?,
    )?;
    let mut folders = Folders::default();
    folders.refresh(&f.store, &[f.project()?])?;
    fs::rename(&second, &target)?;
    ensure!(folders.refresh(&f.store, &[f.project()?])?);
    ensure!(f.project()?.roots.get(1) == Some(&target.display().to_string()));
    ensure!(f.picture(Subject::Project(f.id))? == Some(b"second".to_vec()));
    Ok(())
}

#[test]
fn artwork_follows_a_live_alias_without_accepting_a_reused_folder() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let f = setup(dir.path())?;
    let key = Subject::Project(f.id);
    fs::write(f.root.join("mark.svg"), "original")?;
    f.icon(key, "mark.svg")?;
    let new = dir.path().canonicalize()?.join("Zebra");
    fs::rename(&f.root, &new)?;
    f.store.add_root(f.id, new.to_str().context("new path")?)?;
    fs::create_dir(&f.root)?;
    fs::write(f.root.join("mark.svg"), "unrelated")?;
    ensure!(f.picture(key)? == Some(b"original".to_vec()));
    f.icon(key, new.join("mark.svg").to_str().context("path")?)?;
    ensure!(f.picture(key)? == Some(b"original".to_vec()));
    Ok(())
}
