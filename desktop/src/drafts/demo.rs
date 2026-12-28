//! Render the same key and pointer path a person takes in the desktop.
use crate::{Studio, check::click, samples, tests::pump_until};
use anyhow::{Context, Result, ensure};
use rune::{
    Key, KeyEvent, Mods, Runtime,
    render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer, write_png},
};
use std::path::PathBuf;

struct Film {
    gpu: Gpu,
    target: Offscreen,
    renderer: Renderer,
    out: PathBuf,
    index: u32,
}

impl Film {
    fn start() -> Result<Self> {
        let gpu = Gpu::try_new(Gpu::instance(), None).map_err(anyhow::Error::msg)?;
        Ok(Self {
            target: Offscreen::new(&gpu.device, 1280, 800),
            renderer: Renderer::new(&gpu.device, OFFSCREEN_FORMAT),
            gpu,
            out: std::env::var_os("COZYCODE_FILM")
                .context("set COZYCODE_FILM")?
                .into(),
            index: 0,
        })
    }

    fn record(&mut self, rt: &mut Runtime<Studio>, frames: u16) -> Result<()> {
        for _ in 0..frames {
            rt.frame(1. / 15.);
            self.renderer.render_runtime_to_offscreen(
                &self.gpu.device,
                &self.gpu.queue,
                &self.target,
                rt,
            );
            let name = format!("frame-{:04}.png", self.index);
            write_png(
                &self.out.join(name),
                1280,
                800,
                &self.target.read(&self.gpu.device),
            )?;
            self.index = self.index.saturating_add(1);
        }
        Ok(())
    }

    fn type_line(&mut self, rt: &mut Runtime<Studio>, line: &str) -> Result<()> {
        for letter in line.chars().take(120) {
            rt.paste(letter.to_string());
            self.record(rt, 1)?;
        }
        self.record(rt, 19)
    }
}

#[test]
#[ignore = "Offscreen recording for the product page"]
fn record_stash_walkthrough() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, _) = samples::fixture(&dir, "black")?;
    let mut rt = samples::conversation(&dir, (1280., 800.))?;
    rt.state.worker = Some(crate::worker::Worker::new(
        store.clone(),
        std::sync::Arc::new(|| {}),
    ));
    rt.update(|s, _| s.sync_stash());
    pump_until(&mut rt, Studio::shelf_ready)?;
    let mut film = Film::start()?;
    click(&mut rt, "pane-1/prompt")?;
    film.record(&mut rt, 12)?;
    let first = "Test recovery after a power cut.";
    film.type_line(&mut rt, first)?;
    click(&mut rt, "pane-1/save-draft")?;
    pump_until(&mut rt, Studio::shelf_ready)?;
    ensure!(rt.state.active.draft.text.is_empty());
    film.record(&mut rt, 18)?;
    let second = "Keep the selection in both panes.";
    film.type_line(&mut rt, second)?;
    click(&mut rt, "pane-1/stashed")?;
    film.record(&mut rt, 36)?;
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::NONE,
    });
    pump_until(&mut rt, Studio::shelf_ready)?;
    ensure!(
        rt.state.active.draft.text == format!("{second}\n\n{first}"),
        "restore did not append to the draft"
    );
    ensure!(
        store
            .project_drafts(rt.state.active.target.project, 0)?
            .is_empty()
    );
    film.record(&mut rt, 38)
}
