//! The app's own updates: check GitHub, download with real progress, verify,
//! install, restart. One step never starts the next without being asked.
mod checkout;
mod pill;
mod shared;
pub(crate) use checkout::record_running;
pub(crate) mod handoff;
pub(crate) mod retry;
mod view;
use crate::{Event, Panel, Studio, fresh::Turn};
use anyhow::{Context, Result, bail, ensure};
use omarchycode::setup::Earlier;
use rune::Tx;
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

const REPO: &str = "github.com/ParkerrDev/CozyCode";
const EVERY: Duration = Duration::from_hours(4);
/// How often to see whether this program was replaced on disk.
const LOOK: Duration = Duration::from_secs(10);
const TICK: Duration = Duration::from_millis(120);
/// Ticks a download may take, half an hour.
const PATIENCE: u32 = 18_000;

/// Where releases come from and go to. Tests point it at a fixture.
#[derive(Clone)]
pub struct Source {
    gh: PathBuf,
    home: Option<PathBuf>,
}

impl Default for Source {
    fn default() -> Self {
        Self {
            gh: "gh".into(),
            home: std::env::var_os("HOME").map(PathBuf::from),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Check,
    Download,
    Install,
    /// Build the checkout this app came from.
    Build,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Idle,
    Checking,
    /// The newest release is not newer than this build.
    Current,
    Available,
    Downloading,
    /// Verified and unpacked, waiting to be installed.
    Downloaded,
    Installing,
    /// The checkout is being built, which takes a few minutes.
    Building,
    Preparing,
    /// In place. This window still runs the build before it.
    Installed,
    Failed(Step, String),
}

/// What the newest release says about itself.
#[derive(Clone, Debug, Default)]
pub struct Offer {
    pub tag: String,
    published: Option<String>,
    url: String,
    notes: Vec<String>,
    size: u64,
    /// Where the app was built, when that is what moved on.
    checkout: Option<PathBuf>,
    shared: Option<shared::Shared>,
    settling: bool,
}

#[derive(Default)]
struct Meter {
    done: AtomicU64,
    stop: AtomicBool,
}

#[derive(Default)]
pub struct State {
    pub stage: Stage,
    offer: Option<Offer>,
    source: Source,
    meter: Arc<Meter>,
    package: Option<tempfile::TempDir>,
    checked: Option<Instant>,
    /// Whether a person asked for the running check.
    asked: bool,
    hover: view::Hover,
    motion: pill::Motion,
    /// The build that is in place, waiting for a restart.
    ready: Option<PathBuf>,
    looked: Option<Instant>,
    /// The build to start once this one has closed.
    next: Option<handoff::Prepared>,
    /// Start again from nothing, or undo that, after this process ends.
    pub turn: Option<Turn>,
    /// The setups from before a reset.
    pub earlier: Vec<Earlier>,
    /// Whether one of them can come back without anything new being lost.
    pub untouched: bool,
}

#[derive(Clone, Copy)]
pub enum Input {
    Check,
    Download,
    Ask,
    Install,
    Restart,
    Notes,
}

pub enum Reply {
    Checked(Result<(Offer, bool), String>),
    Downloaded(Result<tempfile::TempDir, String>),
    Installed(Result<PathBuf, String>),
    Built(Result<PathBuf, String>),
    Prepared(Result<handoff::Prepared, String>),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Release {
    tag_name: String,
    is_immutable: bool,
    is_prerelease: bool,
    is_draft: bool,
    assets: Vec<Asset>,
    #[serde(default)]
    body: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    url: String,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
}

fn asset() -> String {
    format!(
        "p3code-{}-{}.tar.gz",
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

/// Check the same pairings and signatures as About without opening a window,
/// downloading a package or falling back to a different release source.
pub(crate) fn check_shared_update() -> Result<String> {
    ensure!(
        shared::SIGNER.is_some(),
        "This desktop has no shared build key."
    );
    let (offer, newer) = Source::default()
        .shared(true)?
        .context("No paired computer offered a signed desktop build.")?;
    Ok(if newer {
        format!("Verified signed update {}", offer.tag)
    } else {
        "Verified signed desktop feed. No newer build.".into()
    })
}

fn version(tag: &str) -> Result<[u32; 3]> {
    let mut fields = tag.strip_prefix('v').unwrap_or(tag).split('.');
    let mut parsed = [0u32; 3];
    for part in &mut parsed {
        let digits = fields.next().context("Invalid release version")?;
        *part = digits.parse()?;
        ensure!(part.to_string() == digits, "Invalid release version");
    }
    ensure!(fields.next().is_none(), "Expected a stable version");
    Ok(parsed)
}

fn available(release: &Release) -> Result<bool> {
    let candidate = version(&release.tag_name)?;
    ensure!(
        release.tag_name.starts_with('v') && !release.is_prerelease && !release.is_draft,
        "Expected a published stable release"
    );
    if candidate <= version(env!("CARGO_PKG_VERSION"))? {
        return Ok(false);
    }
    ensure!(release.is_immutable, "The latest release is not immutable.");
    ensure!(
        release
            .assets
            .iter()
            .any(|a| a.name == asset() && (1..=536_870_912).contains(&a.size)),
        "No compatible update package."
    );
    Ok(true)
}

impl Source {
    fn gh(&self, dir: &Path) -> Command {
        let mut cmd = Command::new(&self.gh);
        cmd.current_dir(dir)
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_HOST", "github.com")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .stdin(Stdio::null())
            .arg("release");
        cmd
    }

    /// The newest release, or nothing when none was ever published.
    fn latest(&self) -> Result<Option<Release>> {
        let dir = tempfile::tempdir()?;
        let result = self
            .gh(dir.path())
            .args([
                "view",
                "--repo",
                REPO,
                "--json",
                "tagName,isImmutable,isPrerelease,isDraft,assets,body,publishedAt,url",
            ])
            .output()
            .context("Install GitHub CLI to check for updates.")?;
        if !result.status.success() {
            let why = String::from_utf8_lossy(&result.stderr);
            ensure!(
                why.contains("release not found"),
                "GitHub could not be reached, or this account cannot see the releases."
            );
            return Ok(None);
        }
        Ok(Some(serde_json::from_slice(&result.stdout)?))
    }

    fn check(&self, asked: bool) -> Result<(Offer, bool)> {
        let checkout = self.checkout(asked)?;
        if checkout
            .as_ref()
            .is_some_and(|(offer, newer)| *newer || offer.settling)
        {
            return checkout.context("Missing checkout");
        }
        if let Some(found) = self.shared(asked)? {
            return Ok(found);
        }
        if let Some(found) = checkout {
            return Ok(found);
        }
        let Some(release) = self.latest()? else {
            return Ok((Offer::default(), false));
        };
        let newer = available(&release)?;
        Ok((Offer::from(release), newer))
    }

    /// Fetch and verify the package. `meter` follows the bytes on disk.
    fn download(&self, offer: &Offer, meter: &Meter) -> Result<tempfile::TempDir> {
        if let Some(build) = &offer.shared {
            let dir = tempfile::Builder::new()
                .prefix("cozycode-build")
                .tempdir()?;
            build.download(&dir.path().join(asset()), meter)?;
            return Self::unpack(dir);
        }
        let release = self.latest()?.context("The release is gone.")?;
        ensure!(
            release.tag_name == offer.tag && available(&release)?,
            "The release changed. Check for updates again."
        );
        let dir = tempfile::Builder::new()
            .prefix("cozycode-update")
            .tempdir()?;
        let file = asset();
        let child = self
            .gh(dir.path())
            .args(["download", &offer.tag, "--repo", REPO, "--pattern", &file])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        follow(child, dir.path(), meter)?;
        let path = dir.path().join(&file);
        ensure!(path.symlink_metadata()?.is_file(), "Invalid package.");
        let verified = self
            .gh(dir.path())
            .args(["verify-asset", &offer.tag, &file, "--repo", REPO])
            .output()?;
        ensure!(
            verified.status.success(),
            "GitHub could not verify this release asset. Nothing was installed."
        );
        Self::unpack(dir)
    }

    fn unpack(dir: tempfile::TempDir) -> Result<tempfile::TempDir> {
        let file = asset();
        let unpack = Command::new("tar")
            .args(["-xzf", &file])
            .current_dir(dir.path())
            .output()?;
        ensure!(
            unpack.status.success(),
            "Could not unpack the verified release."
        );
        ensure!(
            dir.path().join("install").symlink_metadata()?.is_file(),
            "Missing package installer."
        );
        Ok(dir)
    }

    /// Run the package's installer and name the desktop it put in place.
    fn install(&self, package: &Path) -> Result<PathBuf> {
        let home = self.home.as_ref().context("Missing home folder")?;
        ensure!(
            checkout::replaced().is_none(),
            "A different build is already installed. Restart CozyCode first."
        );
        let result = Command::new(package.join("install"))
            .current_dir(package)
            .env("HOME", home)
            .stdin(Stdio::null())
            .output()?;
        ensure!(
            result.status.success(),
            "Installer stopped. {}",
            String::from_utf8_lossy(&result.stderr)
                .lines()
                .last()
                .unwrap_or("Check the installation.")
                .chars()
                .take(260)
                .collect::<String>()
        );
        Ok(installed_desktop(home))
    }
}

/// Only the same installation may replace the running worker. A preview,
/// release checkout or test program must never pick up a different install.
pub(crate) fn worker_candidate() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    let path = checkout::replaced()?;
    (path == installed_desktop(&home)).then_some(path)
}

fn installed_desktop(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Applications/Tasto.app/Contents/MacOS/omarchycode-desktop")
    } else {
        home.join(".local/bin/omarchycode-desktop")
    }
}

/// Wait for a download, reporting how much of it is on disk.
fn follow(mut child: std::process::Child, dir: &Path, meter: &Meter) -> Result<()> {
    for _ in 0..PATIENCE {
        let ended = child.try_wait()?;
        let size = std::fs::read_dir(dir)?
            .take(16)
            .filter_map(|entry| entry.ok()?.metadata().ok())
            .fold(0u64, |sum, file| sum.saturating_add(file.len()));
        meter.done.store(size, Ordering::Relaxed);
        if let Some(status) = ended {
            ensure!(status.success(), "Download failed.");
            return Ok(());
        }
        if meter.stop.load(Ordering::Relaxed) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
    bail!("Download stopped.")
}

impl From<Release> for Offer {
    fn from(release: Release) -> Self {
        let notes = release
            .body
            .lines()
            .filter_map(|line| {
                let line = line.trim();
                line.strip_prefix("- ").or_else(|| line.strip_prefix("* "))
            })
            .filter(|line| !line.trim().is_empty())
            .take(8)
            .map(|line| line.trim().chars().take(240).collect())
            .collect();
        let size = release
            .assets
            .iter()
            .find(|a| a.name == asset())
            .map_or(0, |a| a.size);
        Self {
            tag: release.tag_name,
            published: release.published_at,
            url: release.url,
            notes,
            size,
            checkout: None,
            shared: None,
            settling: false,
        }
    }
}

/// Starts `program` once process `old` is gone, for at most a minute.
fn restart(program: &Path, old: u32) -> Command {
    let mut cmd = Command::new("sh");
    cmd.args([
        "-c",
        r#"n=0; while kill -0 "$1" 2>/dev/null && [ "$n" -lt 600 ]; do sleep 0.1; n=$((n+1)); done; if kill -0 "$1" 2>/dev/null; then exit 1; fi; shift; exec "$@""#,
        "sh",
    ])
    .arg(old.to_string())
    .arg(program)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    clean(&mut cmd);
    cmd
}

fn clean(cmd: &mut Command) {
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    for name in [
        "OMARCHYCODE_DRAFT",
        "OMARCHYCODE_THREAD",
        "TASTO_AGENTS",
        "PBRAINCODE_UPSTREAM",
        "PBRAINCODE_INBOX",
    ] {
        cmd.env_remove(name);
    }
    std::os::unix::process::CommandExt::process_group(cmd, 0);
}

impl State {
    /// The newer release nobody downloaded yet.
    pub fn waiting(&self) -> Option<&str> {
        let offer = self.offer.as_ref().filter(|o| o.checkout.is_none())?;
        (self.stage == Stage::Available).then_some(offer.tag.as_str())
    }

    fn busy(&self) -> bool {
        matches!(
            self.stage,
            Stage::Checking
                | Stage::Downloading
                | Stage::Installing
                | Stage::Building
                | Stage::Preparing
        )
    }

    /// Whether a verified package is waiting to be installed.
    fn stage_installs(&self) -> bool {
        self.package.is_some()
            && matches!(
                self.stage,
                Stage::Downloaded | Stage::Failed(Step::Install, _)
            )
    }

    /// The offered version without its `v`.
    fn version(&self) -> &str {
        self.offer
            .as_ref()
            .map_or("", |o| o.tag.strip_prefix('v').unwrap_or(&o.tag))
    }

    /// Whole percent of the package on disk.
    fn percent(&self) -> Option<u64> {
        let size = self.offer.as_ref().map(|o| o.size).filter(|n| *n > 0)?;
        let done = self.meter.done.load(Ordering::Relaxed).min(size);
        done.saturating_mul(100).checked_div(size)
    }

    fn download_percent(&self) -> u8 {
        self.percent()
            .and_then(|n| u8::try_from(n).ok())
            .unwrap_or_default()
    }

    /// Release notes of the version offered or running.
    pub fn changes(&self) -> Option<&[String]> {
        let offer = self.offer.as_ref()?;
        let shown = offer.shared.is_some()
            || version(&offer.tag).ok()? >= version(env!("CARGO_PKG_VERSION")).ok()?;
        (shown && !offer.notes.is_empty()).then_some(&offer.notes)
    }

    /// Start the installed build after this process ends.
    pub fn close(&mut self) {
        self.meter.stop.store(true, Ordering::Relaxed);
        if let Some(next) = self.next.take() {
            next.commit();
        } else if let Some(turn) = self.turn.take()
            && let Some(program) = checkout::replaced().or_else(|| std::env::current_exe().ok())
        {
            let _ = restart(&program, std::process::id())
                .args(turn.words())
                .spawn();
        }
    }

    /// A made-up release for the render check.
    pub fn sample(&mut self, stage: Stage, percent: u64) {
        self.offer = Some(Offer {
            tag: "v1.1.0".into(),
            published: None,
            url: "https://github.com/".into(),
            notes: vec![
                "Search, reorder and copy threads from the sidebar".into(),
                "Pair another computer with a code".into(),
            ],
            size: 100,
            checkout: None,
            shared: None,
            settling: false,
        });
        self.meter.done.store(percent, Ordering::Relaxed);
        self.hover.pin();
        self.stage = stage;
    }

    #[cfg(test)]
    pub fn from_fixture(gh: PathBuf, home: PathBuf) -> Self {
        Self {
            source: Source {
                gh,
                home: Some(home),
            },
            ..Self::default()
        }
    }
}

impl Studio {
    fn update_task(
        &mut self,
        stage: Stage,
        step: Step,
        task: impl FnOnce() -> Reply + Send + 'static,
    ) {
        let Some(worker) = &self.worker else { return };
        self.update.motion.start(Instant::now());
        self.update.stage = match worker.task(move |_| Event::Update(task())) {
            Ok(()) => stage,
            Err(e) => Stage::Failed(step, e.to_string()),
        };
    }

    pub fn check_update(&mut self, asked: bool) {
        if self.update.busy() || matches!(self.update.stage, Stage::Downloaded | Stage::Installed) {
            return;
        }
        self.update.checked = Some(Instant::now());
        self.update.asked = asked;
        let source = self.update.source.clone();
        self.update_task(Stage::Checking, Step::Check, move || {
            Reply::Checked(source.check(asked).map_err(|e| e.to_string()))
        });
    }

    pub fn update_input(&mut self, input: Input, tx: &mut Tx) {
        match input {
            Input::Check => {
                self.check_update(true);
                tx.wake_after(pill::FRAME);
            }
            Input::Download => self.download_update(tx),
            Input::Ask if self.update.stage_installs() => {
                if self.panel != Some(Panel::Update) {
                    self.prior = self.panel;
                }
                self.update.hover = view::Hover::default();
                self.panel = Some(Panel::Update);
            }
            Input::Ask => (),
            Input::Install => self.install_update(),
            Input::Restart => self.restart_update(),
            Input::Notes => {
                let url = self.update.offer.as_ref().map(|o| o.url.clone());
                if let Some(url) = url.filter(|u| u.starts_with("https://github.com/"))
                    && let Err(error) = tx.open_url(&url)
                {
                    self.note = Some(format!("Could not open the release page. {error}"));
                }
            }
        }
    }

    fn download_update(&mut self, tx: &mut Tx) {
        let Some(offer) = self.update.offer.clone().filter(|_| !self.update.busy()) else {
            return;
        };
        let source = self.update.source.clone();
        if let Some(path) = offer.checkout {
            return self.update_task(Stage::Building, Step::Build, move || {
                Reply::Built(source.build(&path).map_err(|e| e.to_string()))
            });
        }
        self.update.package = None;
        self.update.meter = Arc::default();
        let meter = self.update.meter.clone();
        self.update_task(Stage::Downloading, Step::Download, move || {
            Reply::Downloaded(source.download(&offer, &meter).map_err(|e| e.to_string()))
        });
        tx.wake_after(TICK);
    }

    fn install_update(&mut self) {
        if self.update.busy() {
            return;
        }
        if self.pending.write || self.pictures.busy() {
            self.panel = self.prior.take();
            self.note = Some("Wait for the pending edit to finish before updating.".into());
            return;
        }
        let Some(path) = self.update.package.as_ref().map(|p| p.path().to_owned()) else {
            return;
        };
        self.panel = self.prior.take();
        let source = self.update.source.clone();
        self.update_task(Stage::Installing, Step::Install, move || {
            Reply::Installed(source.install(&path).map_err(|e| e.to_string()))
        });
    }

    pub fn update_reply(&mut self, reply: Reply, tx: &mut Tx) {
        if matches!(reply, Reply::Checked(_)) && self.animate_update() {
            self.update.motion.finish(Instant::now());
            tx.wake_after(pill::FRAME);
        }
        let failed = |step| move |e: String| Stage::Failed(step, e);
        self.update.stage = match reply {
            Reply::Checked(Ok((offer, newer))) => {
                self.update.offer = Some(offer);
                if newer {
                    Stage::Available
                } else {
                    Stage::Current
                }
            }
            Reply::Downloaded(Ok(package)) => {
                self.update.package = Some(package);
                Stage::Downloaded
            }
            Reply::Installed(Ok(program)) => {
                self.update.package = None;
                self.update.ready = Some(program);
                self.update.stage = Stage::Installed;
                self.restart_update();
                return;
            }
            // The build ran beside work in this window, so it waits for a yes.
            Reply::Built(Ok(program)) => {
                self.update.ready = Some(program);
                Stage::Installed
            }
            Reply::Prepared(result) => {
                match result {
                    Ok(next) if self.can_restart() => {
                        self.finish_quit(tx);
                        if self.pending.quit {
                            self.update.next = Some(next);
                        }
                    }
                    Ok(_) => (),
                    Err(error) => self.note = Some(format!("Restart cancelled. {error}")),
                }
                Stage::Installed
            }
            Reply::Built(Err(e)) => failed(Step::Build)(e),
            Reply::Checked(Err(e)) => {
                if self.update.asked {
                    self.note = Some(format!("Could not check for updates. {e}"));
                }
                failed(Step::Check)(e)
            }
            Reply::Downloaded(Err(e)) => failed(Step::Download)(e),
            Reply::Installed(Err(e)) => failed(Step::Install)(e),
        };
        self.post_changes();
    }

    /// The installer can finish while the person is editing or sending.
    fn can_restart(&mut self) -> bool {
        if self.pending.quit {
            return false;
        }
        if self.pending.write
            || self.pictures.busy()
            || self.form_open()
            || self.editing_unsaved()
            || self.forge.unsent()
        {
            self.note = Some("Finish the pending edit before restarting.".into());
            return false;
        }
        if self
            .jobs
            .iter()
            .any(|(id, job)| !job.independent && !self.data.copies.threads.contains_key(id))
        {
            self.note =
                Some("This action needs the current window. Restart when it finishes.".into());
            return false;
        }
        true
    }

    fn restart_update(&mut self) {
        let Some(program) = self.update.ready.clone() else {
            return;
        };
        if self.update.busy() || !self.can_restart() {
            return;
        }
        let (Some(session), Some(store)) = (&self.session, &self.store) else {
            self.note = Some("Restore the workspace before restarting.".into());
            return;
        };
        let slot = session.slot;
        let home = store.directory().to_owned();
        if let Err(error) = self.save_workspace() {
            self.note = Some(format!("Could not save before restarting. {error}"));
            return;
        }
        self.update_task(Stage::Preparing, Step::Install, move || {
            Reply::Prepared(
                handoff::Prepared::start(&program, slot, &home).map_err(|e| format!("{e:#}")),
            )
        });
    }

    pub(crate) fn cancel_restart(&mut self) {
        self.update.next = None;
    }

    /// Whether another program put a new build where this one started from.
    fn find_new_build(&mut self) -> bool {
        let state = &mut self.update;
        let recent = state.looked.is_some_and(|at| at.elapsed() < LOOK);
        if recent || state.busy() || state.stage == Stage::Installed {
            return false;
        }
        state.looked = Some(Instant::now());
        let Some(program) = checkout::replaced() else {
            return false;
        };
        state.ready = Some(program);
        state.stage = Stage::Installed;
        true
    }

    fn animate_update(&self) -> bool {
        self.library_ui.interactive && self.pictures.animate_icons.get()
    }

    fn poll_pill(&mut self, tx: &mut Tx) -> bool {
        let now = Instant::now();
        let animate = self.animate_update();
        let motion = &mut self.update.motion;
        let ended = motion.expire(now, animate);
        let turning = self.update.stage == Stage::Checking || motion.finishing(now);
        if self.update.stage == Stage::Downloading {
            let percent = self.update.download_percent();
            let easing = animate && self.update.motion.advance(now, percent);
            tx.wake_after(if easing { pill::FRAME } else { TICK });
            return true;
        }
        if turning && animate {
            tx.wake_after(pill::FRAME);
            return true;
        }
        if self.update.busy() && animate {
            tx.wake_after(crate::controls::SPIN);
            return true;
        }
        ended
    }

    /// Keep progress moving and schedule the next check for this channel.
    pub fn poll_update(&mut self, tx: &mut Tx) -> bool {
        let closed = self.update.hover.expire(tx)
            | (self.library_ui.interactive && self.find_new_build())
            | self.poll_pill(tx);
        if self.update.busy() {
            return closed;
        }
        if !self.library_ui.interactive || self.update.stage == Stage::Installed {
            return closed;
        }
        // Watching for a local replacement never contacts a server.
        tx.wake_after(LOOK);
        if !self.options.now.check_updates || self.update.stage == Stage::Downloaded {
            return closed;
        }
        let interval = if self.update.offer.as_ref().is_some_and(|o| o.settling) {
            Duration::from_secs(60)
        } else if shared::SIGNER.is_some() {
            Duration::from_secs(300)
        } else {
            EVERY
        };
        let wait = self
            .update
            .checked
            .map_or(Duration::ZERO, |at| interval.saturating_sub(at.elapsed()));
        if !wait.is_zero() {
            tx.wake_after(wait.min(LOOK));
            return closed;
        }
        self.check_update(false);
        tx.wake_after(pill::FRAME);
        true
    }
}

#[cfg(test)]
mod tests;
