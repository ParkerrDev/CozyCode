use super::{Entry, entries};
use crate::{Panel, Studio, check::click, tests::workspace};
use anyhow::{Context, Result, ensure};
use omarchycode::abilities::{Abilities, Command, Origin, Skill};
use rune::{Key, KeyEvent, Mods, Runtime, TextEdit};
use tempfile::TempDir;

fn skill(name: &str, detail: &str) -> Skill {
    Skill {
        name: name.into(),
        title: None,
        detail: detail.into(),
        origin: Origin::Personal,
        path: None,
    }
}

/// A window whose agent offers three skills and two commands.
fn desk(dir: &TempDir) -> Result<Runtime<Studio>> {
    let mut rt = workspace(dir, 2)?;
    let provider = rt.state.active.provider.clone();
    let command = |name: &str| Command {
        name: name.into(),
        detail: String::new(),
    };
    let found = Abilities {
        skills: vec![
            skill("prune", "Find what is unused"),
            Skill {
                title: Some("GitHub Prior Art".into()),
                ..skill("github-prior-art", "Search GitHub first")
            },
            skill("humanizer", "Rewrite prose"),
        ],
        commands: vec![command("compact"), command("prune")],
        ..Abilities::default()
    };
    rt.update(|s, _| {
        s.panel = None;
        let folder = s
            .working_folder()
            .map(str::to_owned)
            .or_else(|| s.project()?.roots.first().cloned())
            .or_else(|| std::env::var("HOME").ok())
            .unwrap_or_default();
        s.accept_abilities((provider, folder), found);
    });
    Ok(rt)
}

fn typed(rt: &mut Runtime<Studio>, words: &str) {
    rt.update(|s, tx| {
        s.active.draft = TextEdit::new("");
        s.focus_editor(tx);
        s.active.draft.insert(words);
        s.sync_suggest();
        tx.settle();
    });
    rt.frame(0.);
}

fn rows(rt: &Runtime<Studio>) -> Vec<String> {
    let items = &rt.state.suggest.items;
    items.iter().map(|i| i.label.clone()).collect()
}

fn key(rt: &mut Runtime<Studio>, key: Key) {
    rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    rt.settle_all();
    rt.frame(0.);
}

#[test]
fn a_known_word_is_a_chip_before_it_is_sent_and_stays_plain_text() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = desk(&dir)?;
    let chips = |rt: &Runtime<Studio>| {
        let draft = &rt.state.active.draft;
        let ids = draft.pills().map(|(range, _)| range);
        ids.filter_map(|r| draft.text.get(r).map(str::to_owned))
            .collect::<Vec<_>>()
    };
    typed(&mut rt, "clean up with $pru");
    key(&mut rt, Key::Enter);
    assert_eq!(rt.state.active.draft.text, "clean up with prune ");
    assert_eq!(chips(&rt), ["prune"]);
    let sent = rt.state.active.composed()?;
    assert_eq!(sent.trim_end(), "clean up with $prune");
    typed(&mut rt, "$");
    assert!(rows(&rt).contains(&"organize-threads".into()));
    typed(&mut rt, "$organize");
    assert_eq!(rows(&rt), ["organize-threads"]);
    key(&mut rt, Key::Down);
    typed(&mut rt, "/organ");
    key(&mut rt, Key::Enter);
    assert_eq!(rt.state.active.draft.text, omarchycode::organize::DRAFT);
    assert_eq!(chips(&rt), ["$organize-threads"]);
    ensure!(rt.state.active.organizing());
    Ok(())
}

#[test]
fn skills_are_offered_as_they_are_typed_and_picked_with_the_keyboard() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = desk(&dir)?;
    typed(&mut rt, "please $");
    assert_eq!(rows(&rt), ["prune", "GitHub Prior Art", "humanizer"]);
    ensure!(rt.find("suggest-menu").is_some(), "no menu");
    typed(&mut rt, "please $pr");
    assert_eq!(rows(&rt), ["prune", "GitHub Prior Art", "humanizer"]);
    key(&mut rt, Key::Down);
    key(&mut rt, Key::Enter);
    assert_eq!(rt.state.active.draft.text, "please GitHub Prior Art ");
    assert_eq!(
        rt.state.active.composed()?.trim_end(),
        "please $github-prior-art"
    );
    ensure!(rt.find("suggest-menu").is_none(), "the menu stayed open");
    typed(&mut rt, "it costs $5");
    ensure!(rt.find("suggest-menu").is_none(), "a price opened the menu");
    Ok(())
}

#[test]
fn a_slash_lists_commands_then_skills_and_only_skills_inside_a_message() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = desk(&dir)?;
    typed(&mut rt, "/");
    let all = rows(&rt);
    ensure!(all.contains(&"/model".into()) && all.contains(&"/compact".into()));
    ensure!(
        !all.contains(&"/prune".into()) && all.contains(&"prune".into()),
        "a skill shows twice: {all:?}"
    );
    assert!(!all.contains(&"/goal".into()) && all.contains(&"/organize-threads".into()));
    typed(&mut rt, "/goal");
    key(&mut rt, Key::Tab);
    assert_eq!(rt.state.active.draft.text, "/goal ");
    rt.update(|s, _| s.options.now.skills_in_slash = false);
    typed(&mut rt, "/");
    let without = rows(&rt);
    ensure!(
        !without.iter().any(|row| row.ends_with("prune")),
        "a skill that is hidden shows: {without:?}"
    );
    typed(&mut rt, "$pru");
    assert_eq!(rows(&rt).first().map(String::as_str), Some("prune"));
    rt.update(|s, _| s.options.now.skills_in_slash = true);
    typed(&mut rt, "then /");
    let inside = rows(&rt);
    ensure!(inside.contains(&"/model".into()) && !inside.contains(&"/compact".into()));
    typed(&mut rt, "/skill:hum");
    assert_eq!(rows(&rt), ["humanizer"]);
    typed(&mut rt, "/mod");
    key(&mut rt, Key::Tab);
    assert_eq!(rt.state.panel, Some(Panel::Picker));
    assert_eq!(rt.state.active.draft.text, "");
    Ok(())
}

#[test]
fn an_at_sign_offers_files_folders_and_threads_and_escape_closes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = desk(&dir)?;
    let root = dir.path().to_string_lossy().into_owned();
    rt.update(|s, _| {
        for project in &mut s.data.overview.projects {
            project.roots = vec![root.clone()];
        }
        s.data.workspace = Some(7);
        s.suggest.root = Some(root.clone());
        s.suggest.entries = entries(vec!["src/main.rs".into(), "read me.md".into()]);
    });
    typed(&mut rt, "see @src");
    assert_eq!(rows(&rt), ["src", "main.rs"]);
    typed(&mut rt, "see @me.md");
    let id = rt.state.suggest.items.first().context("row")?.id.clone();
    click(&mut rt, &super::view::row_key(&id))?;
    assert_eq!(rt.state.active.draft.text, "see read me.md ");
    assert_eq!(
        rt.state.active.composed()?.trim_end(),
        "see [read me.md](read%20me.md)"
    );
    let title = rt
        .state
        .data
        .overview
        .threads
        .iter()
        .find(|t| Some(t.id) != rt.state.active.target.thread)
        .context("thread")?
        .title
        .clone();
    typed(
        &mut rt,
        &format!("@{}", title.split(' ').next().context("word")?),
    );
    ensure!(rows(&rt).contains(&title), "no thread row");
    key(&mut rt, Key::Escape);
    ensure!(rt.find("suggest-menu").is_none(), "Escape left the menu");
    Ok(())
}

#[test]
fn only_an_edit_opens_the_menu_and_a_dismissed_one_stays_shut() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = desk(&dir)?;
    typed(&mut rt, "ask $pr now");
    ensure!(rt.find("suggest-menu").is_none(), "the word is finished");
    rt.update(|s, _| {
        s.active.draft.set_caret("ask $pr".len());
        s.sync_suggest();
    });
    rt.frame(0.);
    ensure!(rt.find("suggest-menu").is_none(), "a caret opened the menu");
    typed(&mut rt, "ask $p");
    ensure!(rt.find("suggest-menu").is_some(), "no menu");
    key(&mut rt, Key::Escape);
    let more = |rt: &mut Runtime<Studio>, words: &str| {
        rt.update(|s, _| {
            s.active.draft.insert(words);
            s.sync_suggest();
        });
        rt.frame(0.);
    };
    more(&mut rt, "r");
    ensure!(rt.find("suggest-menu").is_none(), "Escape did not last");
    more(&mut rt, " $h");
    ensure!(
        rt.find("suggest-menu").is_some(),
        "the next word has no menu"
    );
    Ok(())
}

#[test]
fn the_highlight_wraps_and_starts_over_with_each_letter() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = desk(&dir)?;
    let active = |rt: &Runtime<Studio>| {
        let menu = &rt.state.suggest;
        menu.items
            .iter()
            .position(|i| Some(&i.id) == menu.at.as_ref())
    };
    typed(&mut rt, "please $");
    let last = rows(&rt).len().checked_sub(1);
    key(&mut rt, Key::Up);
    assert_eq!(active(&rt), last);
    key(&mut rt, Key::Down);
    assert_eq!(active(&rt), Some(0));
    key(&mut rt, Key::Down);
    rt.update(|s, _| {
        s.active.draft.insert("p");
        s.sync_suggest();
    });
    assert_eq!(active(&rt), Some(0));
    Ok(())
}

#[test]
fn a_colon_writes_the_words_of_a_skill() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = desk(&dir)?;
    let path = dir.path().join("SKILL.md");
    std::fs::write(&path, "---\nname: tidy\n---\nTidy the desk.\n")?;
    rt.update(|s, _| {
        s.setup(std::sync::Arc::new(|| {}));
        let provider = s.active.provider.clone();
        let folder = s
            .working_folder()
            .map(str::to_owned)
            .or_else(|| s.project()?.roots.first().cloned())
            .or_else(|| std::env::var("HOME").ok())
            .unwrap_or_default();
        let found = Abilities {
            skills: vec![
                Skill {
                    path: Some(path.clone()),
                    ..skill("tidy", "Tidy up")
                },
                skill("prune", "No file"),
            ],
            ..Abilities::default()
        };
        s.accept_abilities((provider, folder), found);
    });
    typed(&mut rt, "First :");
    assert_eq!(rows(&rt), ["tidy"], "a skill without a file is offered");
    key(&mut rt, Key::Enter);
    crate::check::wait_until(&mut rt, |s| s.active.draft.text == "First Tidy the desk.\n")?;
    assert_eq!(rt.state.active.draft.pills().count(), 0);
    Ok(())
}

#[test]
fn files_bring_the_folders_they_stand_in() {
    let made = |path: &str, folder| Entry {
        path: path.into(),
        folder,
    };
    assert_eq!(
        entries(vec!["a/b/c.rs".into(), "d.rs".into()]),
        [
            made("a", true),
            made("a/b", true),
            made("a/b/c.rs", false),
            made("d.rs", false)
        ]
    );
}
