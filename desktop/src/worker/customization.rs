//! Coalesce editor saves outside the stream queue. A full queue of provider
//! output must never lose the final rename of a layout or a shortcut file.
use super::Worker;
use crate::Studio;
use notify::{RecursiveMode, Watcher};
use omarchycode::{Store, extensions, live_ui};
use rune::Tx;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

const UI: u8 = 1;
const KEYS: u8 = 2;
const EXTENSIONS: u8 = 4;
const FOLDERS: u8 = 8;
const IDENTITIES: u8 = 16;

#[derive(Clone, Default)]
pub(super) struct Changes(Arc<AtomicU8>);

fn kind(folder: &Path, path: &Path) -> u8 {
    let Ok(relative) = path.strip_prefix(folder) else {
        return 0;
    };
    let name = relative.file_name().and_then(|s| s.to_str());
    if relative.parent() == Some(Path::new("")) {
        return match name {
            Some(live_ui::FILE) => UI,
            Some("keybindings.json") => KEYS,
            Some("extensions") => FOLDERS | EXTENSIONS,
            Some("identities.json") => IDENTITIES,
            _ => 0,
        };
    }
    let Ok(part) = relative.strip_prefix("extensions") else {
        return 0;
    };
    if part.parent() == Some(Path::new("")) {
        return EXTENSIONS | FOLDERS;
    }
    match name {
        Some(extensions::FILE) => EXTENSIONS,
        _ => 0,
    }
}

impl Changes {
    pub(super) fn record(&self, folder: &Path, paths: &[PathBuf]) -> bool {
        let flags = paths.iter().take(32).fold(0, |n, p| n | kind(folder, p));
        flags != 0 && self.0.fetch_or(flags, Ordering::AcqRel) == 0
    }
}

// Optional extension directories cannot disable normal workspace updates.
// Watch their top level only, never an extension's whole repository.
pub(super) fn watch(store: &Store, watcher: &mut notify::RecommendedWatcher) {
    let root = store.extension_home();
    if !root.is_dir() || watcher.watch(&root, RecursiveMode::NonRecursive).is_err() {
        return;
    }
    let Ok(entries) = root.read_dir() else { return };
    for entry in entries
        .take(1000)
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|v| v.is_dir()))
        .take(100)
    {
        let _ = watcher.watch(&entry.path(), RecursiveMode::NonRecursive);
    }
}

impl Worker {
    fn take_changes(&mut self) -> u8 {
        let flags = self.custom.0.swap(0, Ordering::AcqRel);
        if flags & FOLDERS != 0 {
            self.subscribe();
        }
        flags
    }
}

impl Studio {
    pub(crate) fn read_layout(&mut self) {
        let Some(store) = &self.store else { return };
        match store.live_ui() {
            Ok(layout) => *self.live = layout,
            Err(error) => self.note = Some(format!("Could not apply the layout. {error}")),
        }
    }

    pub(crate) fn poll_customization(&mut self, tx: &mut Tx) -> bool {
        let flags = self.worker.as_mut().map_or(0, Worker::take_changes);
        if flags == 0 {
            return false;
        }
        if flags & UI != 0 {
            self.read_layout();
            self.recolor();
        }
        if flags & KEYS != 0
            && let Some(store) = &self.store
            && let Err(error) = self.keys.load(store.directory())
        {
            self.note = Some(format!("Could not apply the shortcuts. {error}"));
        }
        if flags & EXTENSIONS != 0 {
            self.read_extensions();
        }
        if flags & IDENTITIES != 0 {
            self.threads.marks.forget();
        }
        tx.animated();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::workspace;
    use anyhow::{Context, Result};
    use rune::Runtime;
    use std::{fs, time::Duration};

    fn wait(rt: &mut Runtime<Studio>, predicate: impl Fn(&Studio) -> bool) -> Result<()> {
        for _ in 0..150 {
            rt.update(|s, tx| {
                s.poll_customization(tx);
                tx.settle();
            });
            rt.frame(0.01);
            if predicate(&rt.state) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        anyhow::bail!("No live update received")
    }

    #[test]
    fn the_same_window_keeps_its_draft_and_last_good_layout_across_saves() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut rt = workspace(&dir, 1)?;
        let store = rt.state.store.clone().context("missing workspace")?;
        let file = dir.path().join(live_ui::FILE);
        let id = rt.state.active.target.thread;
        rt.state.worker = Some(Worker::new(store, Arc::new(|| {})));
        crate::check::click(&mut rt, "pane-1/prompt")?;
        rt.paste("untouched draft");
        rt.frame(0.);
        assert!(rt.find("details").is_some());
        let layout = br##"{"toolbar":["side"], "tasks":["checklist"],"color.accent":"#345678"}"##;
        crate::settings::replace(&file, layout)?;
        wait(&mut rt, |s| s.live.order("toolbar") == ["side"])?;
        assert!(rt.find("details").is_none());
        assert!(rt.find("side").is_some());
        assert_eq!(rt.state.data.colors.accent, rune::Color::srgb(0x0034_5678));
        fs::write(&file, "{")?;
        wait(&mut rt, |s| {
            s.note.as_deref().is_some_and(|n| n.contains("layout"))
        })?;
        assert_eq!(rt.state.live.order("toolbar"), ["side"]);
        assert!(rt.find("details").is_none());
        fs::remove_file(&file)?;
        wait(&mut rt, |s| s.live.order("toolbar").contains(&"details"))?;
        assert!(rt.find("details").is_some());
        assert_eq!(rt.state.active.draft.text, "untouched draft");
        assert_eq!(rt.state.active.target.thread, id);
        Ok(())
    }

    #[test]
    fn a_partial_shortcut_file_does_not_clear_working_bindings() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut rt = workspace(&dir, 1)?;
        let store = rt.state.store.clone().context("no store")?;
        rt.state.worker = Some(Worker::new(store, Arc::new(|| {})));
        let path = dir.path().join("keybindings.json");
        fs::write(&path, r#"{"new":"mod+8"}"#)?;
        wait(&mut rt, |s| s.keys.command_for("mod+8") == Some("new"))?;
        fs::write(&path, "{")?;
        wait(&mut rt, |s| {
            s.note.as_deref().is_some_and(|n| n.contains("shortcuts"))
        })?;
        assert_eq!(rt.state.keys.command_for("mod+8"), Some("new"));
        Ok(())
    }
}
