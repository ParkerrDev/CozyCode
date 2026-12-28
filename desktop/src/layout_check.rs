//! Rehearse an agent's UI edit against a sample conversation. Keep only
//! control keys and bounds in diagnostics, never conversation or input text.
use super::{Studio, samples};
use anyhow::{Context, Result, ensure};
use omarchycode::live_ui::Layout;
use rune::{
    Runtime,
    render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer, write_png},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{collections::BTreeMap, io::Read, path::PathBuf};

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct Case {
    layout: Map<String, Value>,
    visible: Vec<String>,
    hidden: Vec<String>,
}

type Controls = BTreeMap<String, [i32; 4]>;

fn controls(rt: &Runtime<Studio>) -> Controls {
    use num_traits::ToPrimitive;
    rt.elements()
        .into_iter()
        .filter(|e| !e.exiting && e.opacity > 0.)
        .filter_map(|e| {
            Some((
                e.key?,
                e.rect.map(|v| v.round().to_i32().unwrap_or_default()),
            ))
        })
        .take(2000)
        .collect()
}

fn verify(keys: &Controls, case: &Case) -> Result<()> {
    ensure!(
        case.visible.len().saturating_add(case.hidden.len()) <= 512,
        "Too many expectations"
    );
    for name in &case.visible {
        ensure!(keys.contains_key(name), "Missing control {name}");
    }
    for name in &case.hidden {
        ensure!(!keys.contains_key(name), "Unexpected control {name}");
    }
    Ok(())
}

struct Pictures {
    out: PathBuf,
    gpu: Gpu,
    renderer: Renderer,
}

impl Pictures {
    fn open(out: PathBuf) -> Result<Self> {
        let gpu = Gpu::try_new(Gpu::instance(), None).map_err(anyhow::Error::msg)?;
        let renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
        std::fs::create_dir(&out)?;
        Ok(Self { out, gpu, renderer })
    }

    fn save(&mut self, rt: &mut Runtime<Studio>, name: &str) -> Result<()> {
        let gpu = &self.gpu;
        let frame = Offscreen::new(&gpu.device, 1420, 900);
        self.renderer
            .render_runtime_to_offscreen(&gpu.device, &gpu.queue, &frame, rt);
        write_png(&self.out.join(name), 1420, 900, &frame.read(&gpu.device))?;
        Ok(())
    }

    fn record(&self, mut case: Case, before: &Controls, after: &Controls) -> Result<()> {
        let report = json!({"before":before,"after":after});
        std::fs::write(
            self.out.join("controls.json"),
            serde_json::to_vec_pretty(&report)?,
        )?;
        for (keys, other, expected) in [
            (before, after, &mut case.hidden),
            (after, before, &mut case.visible),
        ] {
            for key in keys.keys().filter(|k| !other.contains_key(*k)).take(128) {
                if !expected.contains(key) && expected.len() < 256 {
                    expected.push(key.clone());
                }
            }
        }
        std::fs::write(
            self.out.join("test.json"),
            serde_json::to_vec_pretty(&case)?,
        )?;
        Ok(())
    }
}

pub fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(2);
    let path = args.next().context("Specify a layout test JSON file")?;
    let destination = args.next().map(std::path::absolute).transpose()?;
    ensure!(
        args.next().is_none(),
        "Expected a test and optional new output directory"
    );
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(65_537)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 65_536, "Layout test exceeds 64 KiB");
    let case: Case = serde_json::from_slice(&bytes)?;
    let next = Layout::parse(case.layout.clone())?;
    let dir = tempfile::tempdir()?;
    std::env::set_current_dir(dir.path())?;
    let _ = samples::fixture(&dir, "black")?;
    let mut rt = samples::conversation(&dir, (1420., 900.))?;
    let mut pictures = destination.map(Pictures::open).transpose()?;
    rt.settle_all();
    rt.frame(0.);
    let before = controls(&rt);
    if let Some(pictures) = &mut pictures {
        pictures.save(&mut rt, "before.png")?;
    }
    let draft = rt.state.active.draft.text.clone();
    rt.update(|s, tx| {
        *s.live = next;
        s.recolor();
        tx.settle();
    });
    rt.frame(0.);
    rt.settle_all();
    rt.frame(0.);
    ensure!(
        rt.state.active.draft.text == draft,
        "Draft changed during reload"
    );
    let after = controls(&rt);
    if let Some(mut pictures) = pictures {
        pictures.save(&mut rt, "after.png")?;
        pictures.record(case.clone(), &before, &after)?;
    }
    verify(&after, &case)
}
