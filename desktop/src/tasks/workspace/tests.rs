use crate::{
    Studio,
    check::{click, wait_until},
    goals::tests::desk,
};
use anyhow::{Context, Result};
use omarchycode::{Store, checkout::Script};
use rune::Runtime;

fn card(dir: &tempfile::TempDir) -> Result<Runtime<Studio>> {
    let (mut rt, id) = desk(dir)?;
    let store = Store::at(dir.path())?;
    store.rename_thread(id, "Workspace controls")?;
    let child = store.thread(1, "Agent", Some(id))?;
    store.rename_thread(child, "Review script handling")?;
    super::super::tests::plan(
        &store,
        id,
        &[
            "Read the project",
            "Check the layout",
            "Review workspace controls",
        ],
    )?;
    rt.update(|s, _| s.reload());
    wait_until(&mut rt, |s| {
        s.current_summary().is_some()
            && s.data
                .histories
                .get(&id)
                .is_some_and(|h| !h.family.is_empty())
    })?;
    Ok(rt)
}

#[test]
fn scripts_save_in_the_checkout_and_do_not_run_on_save() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = card(&dir)?;
    let store = Store::at(dir.path())?;
    let folder = rt.state.card_folder().context("folder")?;
    click(&mut rt, "script-add")?;
    assert_eq!(rt.presented_focus_key(), Some("script-name"));
    rt.paste("Check");
    click(&mut rt, "script-command")?;
    rt.paste("cargo check");
    rt.frame(0.);
    click(&mut rt, "script-save")?;
    wait_until(&mut rt, |s| s.tasks.workspace.form.is_none())?;
    let scripts = store.project_scripts(folder.project, &folder.path)?;
    assert_eq!(
        scripts,
        [Script {
            name: "Check".into(),
            command: "cargo check".into()
        }]
    );
    assert!(rt.find("script-run-0").is_some());
    crate::check::act(&mut rt, super::view::action(super::Input::Edit(Some(0))));
    click(&mut rt, "script-delete")?;
    wait_until(&mut rt, |s| s.tasks.workspace.form.is_none())?;
    assert_eq!(
        store.project_scripts(folder.project, &folder.path)?,
        Vec::<Script>::new()
    );
    Ok(())
}

#[test]
fn choosing_a_checkout_for_review_keeps_the_agents_scope() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = card(&dir)?;
    let path = dir.path().to_string_lossy().into_owned();
    rt.update(|s, _| {
        if let Some(p) = s
            .data
            .overview
            .projects
            .iter_mut()
            .find(|p| p.id == s.active.target.project)
        {
            p.roots.push(path.clone());
        }
    });
    rt.frame(0.);
    click(&mut rt, "workspace-folder")?;
    click(&mut rt, "workspace-root-1")?;
    assert_eq!(rt.state.card_path(), Some(path.as_str()));
    assert!(rt.state.current_summary().is_none());
    assert!(rt.state.working_folder().is_none());
    crate::check::act(&mut rt, super::view::action(super::Input::Review));
    assert_eq!(rt.state.review_folder(), Some(path.as_str()));
    click(&mut rt, "close-panel")?;
    assert!(rt.state.review_folder().is_none());
    Ok(())
}

#[test]
fn both_lists_stay_inside_a_short_window() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = card(&dir)?;
    let id = rt.state.active.target.thread.context("thread")?;
    super::super::tests::plan(&Store::at(dir.path())?, id, &["Check"; 40])?;
    rt.set_viewport((1280., 480.), 1.);
    rt.update(|s, _| s.reload());
    wait_until(&mut rt, |s| {
        s.data.tasks.get(&id).is_some_and(|rows| rows.len() > 40)
    })?;
    rt.settle_all();
    rt.frame(0.);
    let bounds = |key: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .map(|e| e.rect)
            .context("missing card")
    };
    let [_, top, _, height] = bounds("workspace-card")?;
    let [_, y, _, h] = bounds("pane-1/tasks")?;
    assert!(
        top >= y + h && top + height <= 480. / rt.zoom(),
        "{top} {height} below {y} {h}"
    );
    click(&mut rt, "workspace-toggle")?;
    assert!(rt.find("workspace-files").is_none());
    Ok(())
}

fn checkout(rt: &mut Runtime<Studio>) -> Result<()> {
    use super::{Comparison, Place, editor::Editor};
    use omarchycode::{checkout::Lines, meter::ReplyMeter};
    let id = rt.state.active.target.thread.context("thread")?;
    wait_until(rt, |s| s.tasks.workspace.usage.load.disk.is_some())?;
    rt.update(|s, _| {
        if let Some(summary) = s.tasks.workspace.summary.as_mut() {
            summary.place = Some(Place {
                branch: "master".into(),
                worktree: false,
            });
            summary.comparison = Some(Comparison {
                base: "origin/master".into(),
                lines: Lines {
                    added: 12,
                    removed: 3,
                },
            });
            summary.editors = vec![Editor::Code, Editor::Zed];
        }
        if let Some(history) = s.data.histories.get_mut(&id) {
            history.metrics.replies.insert(
                1,
                ReplyMeter {
                    context: Some(49_152),
                    window: Some(258_000),
                    ..ReplyMeter::default()
                },
            );
        }
    });
    rt.settle_all();
    rt.frame(0.);
    Ok(())
}

#[test]
fn checkout_menus_and_live_usage_follow_the_visible_card() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = card(&dir)?;
    checkout(&mut rt)?;
    for key in ["context", "cpu", "memory", "disk"] {
        assert!(rt.find(&format!("workspace-{key}-track")).is_some());
    }
    click(&mut rt, "workspace-open-in")?;
    assert!(rt.find("workspace-file-manager").is_some());
    assert!(rt.find("workspace-other-editor").is_some());
    click(&mut rt, "workspace-open-in")?;
    click(&mut rt, "workspace-commit")?;
    assert!(rt.find("workspace-stage").is_some());
    assert!(rt.find("workspace-commit-staged").is_some());
    click(&mut rt, "workspace-branch")?;
    assert!(rt.find("workspace-stage").is_none());
    click(&mut rt, "workspace-branch")?;
    click(&mut rt, "workspace-changes")?;
    assert!(rt.state.comparing_checkout());
    click(&mut rt, "close-panel")?;
    assert!(!rt.state.comparing_checkout());
    click(&mut rt, "workspace-toggle")?;
    assert!(rt.find("workspace-context").is_none());
    Ok(())
}

#[test]
#[ignore = "Offscreen design review"]
fn render_workspace_card() -> Result<()> {
    use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer, write_png};
    let dir = tempfile::tempdir()?;
    let mut rt = card(&dir)?;
    checkout(&mut rt)?;
    rt.settle_all();
    rt.frame(0.);
    let gpu = Gpu::try_new(Gpu::instance(), None).map_err(anyhow::Error::msg)?;
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let target = Offscreen::new(&gpu.device, 1420, 900);
    renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, &mut rt);
    let path = std::path::PathBuf::from(std::env::var("COZYCODE_SCRATCH")?).join("card-render.png");
    write_png(&path, 1420, 900, &target.read(&gpu.device))?;
    Ok(())
}
