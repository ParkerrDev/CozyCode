//! Pictures of prompts and messages with chips, to look at.
use crate::{
    Studio,
    check::click,
    pictures::tests::{desk, paste, picture},
    tests::pump_until,
};
use anyhow::{Context, Result};
use omarchycode::abilities::{Abilities, Command, Origin, Skill};
use rune::{ClipboardContent, Runtime, TextEdit};
use std::path::PathBuf;
use tempfile::TempDir;

fn skill(name: &str, title: Option<&str>, detail: &str, path: Option<PathBuf>) -> Skill {
    Skill {
        name: name.into(),
        title: title.map(str::to_owned),
        detail: detail.into(),
        origin: Origin::Personal,
        path,
    }
}

fn furnish(rt: &mut Runtime<Studio>, dir: &TempDir) -> Result<()> {
    let path = dir.path().join("SKILL.md");
    std::fs::write(
        &path,
        "---\nname: tidy\n---\n# Tidy\n\nPut every tool back.\n",
    )?;
    let root = dir.path().join("harbor");
    std::fs::create_dir_all(root.join("src"))?;
    std::fs::write(root.join("src/main.rs"), "fn main() {}\n")?;
    let root = root.display().to_string();
    let command = |name: &str, detail: &str| Command {
        name: name.into(),
        detail: detail.into(),
    };
    let found = Abilities {
        skills: vec![
            skill(
                "tidy",
                None,
                "Put every tool back where it belongs",
                Some(path.clone()),
            ),
            skill(
                "github-prior-art",
                Some("GitHub Prior Art"),
                "Search every project before starting one",
                Some(path),
            ),
            skill(
                "humanizer",
                None,
                "Rewrite prose so it reads like a person wrote it",
                None,
            ),
        ],
        commands: vec![
            command("compact", "Summarize the conversation"),
            command("review", "Review the current diff"),
        ],
        ..Abilities::default()
    };
    rt.update(|s, _| {
        for project in &mut s.data.overview.projects {
            project.roots = vec![root.clone()];
        }
        let provider = s.active.provider.clone();
        s.accept_abilities((provider, root.clone()), found);
        s.suggest_files(
            &root,
            &["src/main.rs", "src/view.rs", "README.md", "assets/logo.png"],
        );
    });
    Ok(())
}

fn typed(rt: &mut Runtime<Studio>, words: &str) {
    rt.update(|s, tx| {
        s.active.draft = TextEdit::new("");
        s.focus_editor(tx);
        s.sync_suggest();
        s.active.draft.insert(words);
        s.draft_changed(tx);
        tx.settle();
    });
    rt.frame(0.);
}

const PROMPT: &str = "Use $github-prior-art and [main.rs](src/main.rs), look in [src](src/) and at \
    [#42](https://github.com/o/r/pull/42), then $tidy up. ";

/// Draws what a window shows into a folder.
struct Booth {
    gpu: rune::render::Gpu,
    target: rune::render::Offscreen,
    renderer: rune::render::Renderer,
    out: PathBuf,
    light: bool,
}

impl Booth {
    fn open() -> Result<Self> {
        use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
        let gpu = Gpu::try_new(Gpu::instance(), None).map_err(anyhow::Error::msg)?;
        Ok(Self {
            target: Offscreen::new(&gpu.device, 1420, 900),
            renderer: Renderer::new(&gpu.device, OFFSCREEN_FORMAT),
            out: PathBuf::from(std::env::var_os("COZYCODE_PICTURES").context("no folder")?),
            light: std::env::var_os("COZYCODE_LIGHT").is_some(),
            gpu,
        })
    }

    fn draw(&mut self, rt: &mut Runtime<Studio>, name: &str) -> Result<()> {
        let (device, queue) = (&self.gpu.device, &self.gpu.queue);
        for _ in 0..4 {
            rt.settle_all();
            rt.frame(0.1);
            self.renderer
                .render_runtime_to_offscreen(device, queue, &self.target, rt);
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        let kind = if self.light { "light" } else { "dark" };
        let path = self.out.join(format!("chips-{kind}-{name}.png"));
        rune::render::write_png(&path, 1420, 900, &self.target.read(device))?;
        Ok(())
    }
}

/// Sends the prompt and waits until the active thread holds so many messages.
fn send(rt: &mut Runtime<Studio>, held: usize) -> Result<()> {
    click(rt, "pane-1/send")?;
    pump_until(rt, |s| {
        let page = s
            .active
            .target
            .thread
            .and_then(|id| s.data.histories.get(&id));
        s.jobs.is_empty() && page.is_some_and(|h| h.messages.len() == held)
    })
}

fn wait(rt: &mut Runtime<Studio>) -> Result<()> {
    for _ in 0..20 {
        pump_until(rt, |_| true)?;
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    Ok(())
}

fn menus(rt: &mut Runtime<Studio>, booth: &mut Booth) -> Result<()> {
    for (name, words) in [
        ("menu-slash", "/"),
        ("menu-skill", "Use $"),
        ("menu-words", "Use :"),
        ("menu-at", "See @"),
        ("menu-none", "See @zzzz"),
    ] {
        typed(rt, words);
        booth.draw(rt, name)?;
    }
    typed(rt, PROMPT);
    booth.draw(rt, "draft")?;
    wait(rt)?;
    hovered(rt, FILE)?;
    booth.draw(rt, "hover")?;
    click(rt, "pane-1/attach")?;
    booth.draw(rt, "attach")?;
    rt.update(|s, _| s.files_ui.menu = None);
    Ok(())
}

fn attachments(rt: &mut Runtime<Studio>, dir: &TempDir, booth: &mut Booth) -> Result<()> {
    let mut files = Vec::new();
    for name in [
        "report.pdf",
        "numbers.csv",
        "main.rs",
        "notes.md",
        "plan.txt",
    ] {
        let path = dir.path().join(name);
        std::fs::write(&path, name.repeat(300))?;
        files.push(path);
    }
    paste(rt, ClipboardContent::default().with_files(files));
    pump_until(rt, |s| s.active.files.len() == 5)?;
    let image = ClipboardContent::default().with_image(picture(300, 200)?);
    paste(rt, image);
    pump_until(rt, |s| s.active.files.len() == 6)?;
    wait(rt)?;
    booth.draw(rt, "draft-files")?;
    rt.update(|s, tx| s.file_action(crate::files::Input::Remove(5), tx));
    booth.draw(rt, "remove")?;
    click(rt, "file-remove-cancel")?;
    let whole = rt.state.active.draft.clone();
    typed(rt, PROMPT);
    booth.draw(rt, "draft-rows")?;
    rt.update(|s, _| s.active.draft = whole);
    rt.frame(0.);
    send(rt, 4)?;
    wait(rt)?;
    furnish(rt, dir)?;
    rt.update(|s, _| s.active.fresh = true);
    booth.draw(rt, "sent")
}

fn cards(rt: &mut Runtime<Studio>, booth: &mut Booth) -> Result<()> {
    let spot = [500., 600., 16., 20.];
    rt.update(|s, tx| {
        s.chip_input(super::Input::Press(1, None, "skill:tidy".into(), spot), tx);
    });
    booth.draw(rt, "card")?;
    click(rt, "chip-instructions")?;
    wait(rt)?;
    booth.draw(rt, "page")?;
    click(rt, "chip-page-close")?;
    typed(rt, "/side what does tidy do?");
    send(rt, 2)?;
    booth.draw(rt, "side")
}

/// What the pointer brings up over a chip of the prompt.
fn hovered(rt: &mut Runtime<Studio>, id: &str) -> Result<Option<String>> {
    rt.pointer_move(1., 1.);
    rt.frame(1.);
    let (x, y) = rt.find(id).with_context(|| format!("no chip {id}"))?;
    rt.pointer_move(x, y);
    for _ in 0..4 {
        rt.frame(1.);
    }
    Ok(rt.help_tooltip().map(|(words, _)| words.to_owned()))
}

const FILE: &str = "file:src/main.rs";

#[test]
fn a_chip_in_the_prompt_says_what_it_names() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_store, mut rt) = desk(&dir, 1)?;
    furnish(&mut rt, &dir)?;
    let path = dir.path().join("harbor/src/main.rs").display().to_string();
    typed(&mut rt, &format!("Use $tidy on [main.rs]({path}) now "));
    wait(&mut rt)?;
    let file = &format!("file:{path}");
    let said = hovered(&mut rt, file)?;
    assert_eq!(said, Some(format!("{path} · 13 B")));
    assert!(
        rt.find("skill:tidy").is_none(),
        "a skill has a card instead"
    );
    let text = rt.state.active.draft.text.clone();
    let caret = rt.state.active.draft.focus;
    rt.key(rune::KeyEvent {
        key: rune::Key::Tab,
        mods: rune::Mods::default(),
    });
    rt.frame(0.);
    rt.update(Studio::focus_editor);
    rt.frame(0.);
    assert_eq!(rt.state.active.draft.text, text, "Tab writes nothing");
    assert_eq!(rt.state.active.draft.focus, caret);
    click(&mut rt, file)?;
    assert!(rt.state.chips.page.is_some(), "a press opens the file");
    Ok(())
}

#[test]
#[ignore = "draws pictures to look at"]
fn pictures() -> Result<()> {
    let mut booth = Booth::open()?;
    let light = booth.light;
    let dir = tempfile::tempdir()?;
    let (store, mut rt) = desk(&dir, 1)?;
    store.save_settings(&omarchycode::Settings {
        theme: if light { "light" } else { "black" }.into(),
        ..store.settings()?
    })?;
    rt.update(|s, _| s.reload());
    pump_until(&mut rt, |s| s.data.colors.dark() != light)?;
    furnish(&mut rt, &dir)?;
    typed(&mut rt, "Build the harbor");
    send(&mut rt, 2)?;
    furnish(&mut rt, &dir)?;
    menus(&mut rt, &mut booth)?;
    attachments(&mut rt, &dir, &mut booth)?;
    typed(&mut rt, "Start again");
    send(&mut rt, 6)?;
    furnish(&mut rt, &dir)?;
    booth.draw(&mut rt, "fresh-line")?;
    cards(&mut rt, &mut booth)
}

#[test]
fn a_new_mention_finds_files_created_after_the_last_one() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_store, mut rt) = desk(&dir, 1)?;
    furnish(&mut rt, &dir)?;
    typed(&mut rt, "Read @main.rs");
    pump_until(&mut rt, |s| !s.suggest_reading())?;
    click(&mut rt, "suggest-path:src/main.rs")?;
    std::fs::write(dir.path().join("harbor/src/added.rs"), "fn added() {}")?;
    rt.paste("and @added.rs");
    pump_until(&mut rt, |s| !s.suggest_reading())?;
    click(&mut rt, "suggest-path:src/added.rs")?;
    assert_eq!(
        rt.state.active.composed()?.trim_end(),
        "Read [main.rs](src/main.rs) and [added.rs](src/added.rs)"
    );
    Ok(())
}
