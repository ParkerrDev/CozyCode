mod abilities;
mod access;
mod accounts;
mod actions;
mod activity;
mod aside;
mod ask;
mod auto;
#[cfg(test)]
mod auto_tests;
mod branches;
mod check;
mod chips;
mod citations;
mod clock;
mod control;
mod controls;
mod cues;
mod devices;
mod dictation;
mod drafts;
mod effects;
mod experiments;
mod expert;
mod extend;
mod fallback;
mod families;
mod files;
mod find;
mod forge;
mod frame;
mod fresh;
mod github;
mod goals;
mod grid;
mod guests;
mod habits;
mod handoff;
mod harness;
mod identity;
mod inbox;
mod inline;
mod inplace;
mod insight;
mod inspector;
mod instep;
mod keep;
mod keys;
mod lab;
mod layout;
mod layout_check;
mod library;
mod limits;
mod market;
mod meters;
mod minimap;
mod models;
mod notices;
mod outbox;
mod panels;
mod picker;
mod pictures;
mod places;
mod popout;
mod popup;
mod presets;
mod profiles;
mod projects;
mod prose;
mod questions;
mod reading;
mod recovery;
mod references;
mod refine;
mod samples;
mod search;
mod session;
mod settings;
mod side;
mod sidebar;
mod speech;
mod statistics;
mod storage;
mod story;
mod strip;
mod suggest;
mod sync;
mod talk;
mod tall;
mod unsend;
mod update;
use layout::{Pane, PaneAction};
#[cfg(test)]
mod beside_tests;
mod recall;
#[cfg(test)]
mod steady_tests;
mod tasks;
#[cfg(test)]
mod tests;
mod theme;
mod threads;
mod top;
mod twofa;
mod typed;
mod typography;
mod view;
mod welcome;
mod work;
mod worker;

use omarchycode::{Project, Store, Thread};
use rune::{App, AppSpec, Key, KeyEvent, TextEdit, Tx, Waker};
use std::collections::BTreeMap;
use worker::{Change, Data, Done, Event, Job, Worker};

use omarchycode::Target;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Panel {
    NewThread,
    Import,
    Manage,
    Organize,
    Combine,
    Actions,
    Welcome,
    Catalog,
    Stash,
    Insight,
    Providers,
    Picker,
    Presets,
    /// Who takes over when an account runs out.
    Fallback,
    /// How far the thread's agents go.
    Access,
    AddProfile,
    Settings,
    Navigation,
    Project,
    Folder,
    Plans,
    Changes,
    Recovery,
    Github,
    Pulls,
    Issues,
    /// A project's goals, open tasks and everything it finished.
    Tasks,
    /// What agents left on the disk.
    Storage,
    /// What agents say to each other.
    Talk,
    Market,
    /// Every version of what was typed.
    Typed,
    Refine,
    Inbox,
    Tree,
    Help,
    Quit,
    Discard,
    Update,
    /// Whether to start over from nothing.
    Fresh,
}

#[derive(Clone)]
enum Action {
    Queue(i64, outbox::Tag, outbox::Input),
    ShowQueue(i64),
    InPlace(inplace::Input),
    Withdraw(i64, String),
    DeleteMessage(i64, i64, i64, Option<i64>),
    ConfirmDelete(Option<i64>),
    RestoreMessage(i64),
    Work(i64, i64),
    WorkRow(String),
    Speech(speech::Input),
    Dictate(dictation::Input),
    Limits(limits::Input),
    Notice(notices::Input),
    Fallback(fallback::Input),
    Statistics(statistics::Input),
    Harness(String, bool),
    Citation(citations::Input),
    Reference(references::Input),
    Thread(threads::Input),
    StopTurn(i64, String),
    Place(places::Input),
    /// To the terminal app, or back from it.
    Popout(popout::Input),
    Find(find::Input),
    Update(update::Input),
    Option(settings::OptionInput),
    Keys(keys::Input),
    ChatWidth(settings::Width, bool),
    SendWith(bool, bool),
    Experiment(experiments::Input),
    Use(actions::Use),
    Library(library::Input),
    Show(Panel),
    Page(Panel),
    Github(github::Action),
    Forge(forge::Input),
    Inbox(inbox::Action),
    Evidence(u64),
    InspectRevision(String),
    ReloadActions,
    Account(accounts::Input),
    Drafts(drafts::Input),
    Suggest(suggest::Input),
    Abilities(abilities::Input),
    Reach(omarchycode::Reach),
    Access(access::Input),
    Question(questions::Input),
    Goal(goals::Input),
    Task(tasks::Input),
    Lab(lab::Input),
    Insight(insight::Input),
    Storage(storage::Input),
    Welcome(welcome::Input),
    Activity(activity::Input),
    Talk(talk::Input),
    Typed(typed::Input),
    Refine(refine::Input),
    Extend(extend::Input),
    Market(market::Input),
    /// The menu of places at the foot of the sidebar.
    More(bool),
    /// Lets the model follow the prompt, or stops that.
    Auto,
    Sync(sync::Input),
    InStep(instep::Input),
    Control(bool),
    Keep(keep::Input),
    Twofa(twofa::Input),
    Habits(habits::Input),
    Device(devices::Input),
    Computers(devices::computers::Act),
    /// Threads on a paired computer.
    Guest(guests::Input),
    Files(recovery::Input),
    /// An image in a prompt or a message, near by or enlarged.
    Picture(pictures::Input),
    /// Something a prompt or a message points to.
    Chip(chips::Input),
    /// Take back that the next message of a pane begins a new session.
    KeepSession(u8),
    Dismiss,
    ToggleSidebar,
    Fold(i64),
    FoldAll(Box<sidebar::Groups>, bool),
    Section(settings::Page),
    Display(settings::Display),
    Look(settings::Look),
    /// The bar over the conversation and the panel beside it.
    Bar(top::Input),
    New,
    ReadPage(i64, Option<i64>),
    Select(Target),
    Split,
    Focus(u8),
    Close(u8),
    InPane(u8, PaneAction),
    Collect(i64, i64, i64, i64),
    Choose(String),
    Fill(String),
    Reuse(usize),
    Submit,
    Undo(i64, i64),
    Redo(i64, i64),
    TreePage(i64),
    PastPage(i64),
    Copy(i64),
    SwitchNow(i64, String),
    Pick(picker::Input),
    Preset(presets::Input),
    Template(usize),
    EditProfile(String),
    ProfileOptions,
    TestProfile,
    Enabled(String, bool),
    Inspect,
    Launch(worker::App),
    Scope(Option<String>),
    Clear,
    Decide(i64, String, bool),
    Quit,
    ConfirmQuit,
    Turn(fresh::Turn),
    Refresh,
    Preferences(omarchycode::Settings),
    Source(projects::Source),
    Browse,
}

#[derive(Default)]
struct Studio {
    live: Box<omarchycode::live_ui::Layout>,
    source: projects::Source,
    repos: projects::Repos,
    remote_url: TextEdit,
    work: work::State,
    speech: speech::State,
    citing: citations::State,
    references: references::State,
    threads: threads::State,
    update: update::State,
    retry: Option<update::retry::Retry>,
    accounts: accounts::Accounts,
    welcome: welcome::State,
    instep: instep::State,
    devices: devices::PanelState,
    guests: guests::State,
    selector: picker::Selector,
    prefs: picker::Preferences,
    presets: presets::State,
    shell: actions::ShellState,
    /// The message on show, since when.
    noted: Option<(String, std::time::Instant)>,
    experiments: experiments::State,
    library: actions::Library,
    store: Option<Store>,
    worker: Option<Worker>,
    data: Data,
    active: Pane,
    others: BTreeMap<u8, Pane>,
    places: places::State,
    popout: popout::State,
    expanded: bool,
    session: Option<session::Session>,
    splits: grid::Splits,
    library_ui: library::Library,
    drafts: Vec<Pane>,
    top: top::State,
    shelf: drafts::Shelf,
    tree: branches::Tree,
    files_history: recovery::History,
    editing: TextEdit,
    jobs: BTreeMap<i64, Job>,
    reports: BTreeMap<i64, String>,
    panel: Option<Panel>,
    field: TextEdit,
    name: TextEdit,
    profile_form: profiles::Form,
    review: Option<String>,
    github: github::Browser,
    forge: Box<forge::State>,
    inbox: inbox::Inbox,
    matches: Option<Vec<String>>,
    finding: Box<search::threads::State>,
    searching: search::State,
    /// A message being changed where it stands.
    inplace: Option<inplace::InPlace>,
    /// A thread whose whole line of waiting messages is in sight.
    queue_open: Option<i64>,
    prior: Option<Panel>,
    note: Option<String>,
    sidebar: bool,
    reviewed: Option<(i64, Option<String>, bool)>,
    display: settings::Display,
    collapsed: std::collections::BTreeSet<i64>,
    section: settings::Page,
    settings_filter: TextEdit,
    system_colors: theme::Colors,
    pending: Pending,
    reading: BTreeMap<i64, reading::Reading>,
    find: find::State,
    /// The height of each pane's composer, which lies over its timeline.
    docks: BTreeMap<u8, f32>,
    /// Usable height below the pane header and search bar.
    stages: BTreeMap<u8, f32>,
    /// The theme whose fonts and window glass are in place.
    dressed: String,
    /// Tells this window from others in the process.
    serial: u64,
    suggest: suggest::State,
    files_ui: files::State,
    inline: inline::State,
    abilities: abilities::State,
    keep: Box<keep::State>,
    access: access::State,
    questions: questions::State,
    sync: sync::State,
    tasks: Box<tasks::State>,
    auto: auto::State,
    lab: lab::State,
    insight: Box<insight::State>,
    upkeep: ask::Upkeep,
    storage: storage::State,
    activity: Box<activity::State>,
    talk: Box<talk::State>,
    typed: Box<typed::State>,
    recall: recall::State,
    tall: tall::State,
    cues: cues::State,
    refine: Box<refine::State>,
    extend: Box<extend::State>,
    market: Box<market::State>,
    goal_menu: Option<goals::Menu>,
    /// Goals are left alone until then.
    goals_wait: Option<std::time::Instant>,
    twofa: Box<twofa::State>,
    habits: habits::State,
    options: settings::Options,
    keys: keys::Bindings,
    effects: effects::State,
    /// When the quit shortcut was first pressed, while it needs a second press.
    leaving: Option<std::time::Instant>,
    notices: notices::State,
    fallback: fallback::State,
    holds: popup::Holds,
    pictures: Box<pictures::State>,
    chips: Box<chips::State>,
}

static WINDOWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[derive(Default, PartialEq)]
enum RequestState {
    #[default]
    Idle,
    Active,
    Stale,
}

#[derive(Default)]
struct Pending {
    delete_message: Option<i64>,
    deletions: BTreeMap<i64, omarchycode::Deletion>,
    draft_save: omarchycode::DraftSave,
    read: RequestState,
    layout: RequestState,
    write: bool,
    /// Presses that came while `write` was under way.
    later: Vec<Action>,
    search: bool,
    review: Option<i64>,
    quit: bool,
    sending: Option<unsend::Stage>,
    copied: Option<(i64, std::time::Instant)>,
    code: prose::Copied,
    /// The thread `cozycode open LINK` named, opened once the window runs.
    open: Option<i64>,
}

fn main() -> anyhow::Result<()> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--version")) {
        use std::io::Write;
        writeln!(
            std::io::stdout().lock(),
            "CozyCode {} build {}",
            env!("CARGO_PKG_VERSION"),
            env!("COZYCODE_BUILD")
        )?;
        return Ok(());
    }
    update::record_running();
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--check-shared-update"))
    {
        use std::io::Write;
        writeln!(
            std::io::stdout().lock(),
            "{}",
            update::check_shared_update()?
        )?;
        return Ok(());
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--agent-turn")) {
        return worker::background::serve();
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--check-workspace")) {
        if std::env::args_os().nth(2).as_deref() == Some(std::ffi::OsStr::new("--prepare-turn")) {
            return worker::background::upgrade::accept();
        }
        return Ok(Store::check_update()?);
    }
    omarchycode::incidents::watch_panics("desktop");
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--check-ui")) {
        if std::env::args().nth(2).as_deref() == Some("--resume-window") {
            update::handoff::receive()?;
        } else {
            return check::check_ui();
        }
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--check-layout")) {
        return layout_check::run();
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--check-render")) {
        let destination = std::env::args_os().nth(2).map(std::path::PathBuf::from);
        return check::render(destination.as_deref());
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--check-voice")) {
        return speech::check_voice();
    }
    run_window();
    Ok(())
}

fn run_window() {
    rune::set_app_id("omarchycode");
    let spec = AppSpec {
        min_size: Some((540., 420.)),
        setup: Some(Studio::setup),
        poll: Some(Studio::poll),
        on_key: Some(Studio::key),
        fonts: typography::FONTS,
        families: typography::FAMILIES,
        ..AppSpec::new("CozyCode", (1220., 790.), Studio::init, Studio::view)
    };
    let app = App::new(spec)
        .font_smoothing(typography::SMOOTHING)
        .titlebar(frame::titlebar(1.));
    app.on_close_request(|s, tx| {
        s.quit(tx);
        rune::CloseResponse::Defer
    })
    .on_quit_request(|s, tx| {
        s.quit(tx);
        rune::QuitResponse::Defer
    })
    .on_modifiers(Studio::modifiers)
    .on_key_capture(Studio::cue_key)
    .on_close(Studio::shutdown)
    .on_quit(Studio::shutdown)
    .run();
}

impl Studio {
    fn init() -> Self {
        let initial = std::env::var("OMARCHYCODE_DRAFT").unwrap_or_default();
        let trouble = fresh::begin();
        Self::open(Self::open_store(), initial).launch_workspace(trouble)
    }

    fn open_store() -> omarchycode::Result<Store> {
        let store = Store::open();
        if let Ok(s) = &store {
            // Before the list is read. It can wait for the next start.
            let _tidied = s.gather_loose();
            omarchycode::manifest::load(s.directory());
        }
        store
    }

    fn launch_workspace(self, trouble: Option<String>) -> Self {
        let mut app = self;
        app.library_ui.interactive = true;
        let Some(store) = &app.store else {
            return app;
        };
        store.monitor_actions();
        app.note = trouble.or(app.note);
        if app.session.as_ref().is_some_and(|s| s.primary) {
            app.serve_phones();
        }
        app.pending.open = std::env::var("OMARCHYCODE_THREAD")
            .ok()
            .and_then(|id| id.parse().ok());
        if let Ok(provider) = std::env::var("TASTO_AGENTS") {
            app.launch_agent(provider);
        } else if let Ok(id) = std::env::var("PBRAINCODE_INBOX") {
            app.panel = Some(Panel::Inbox);
            app.inbox.launch = id.parse().ok();
        } else if app.data.overview.threads.is_empty()
            && !app.active.has_draft()
            && app.note.is_none()
            && app.session.as_ref().is_some_and(|s| s.primary)
            && app
                .store
                .as_ref()
                .is_some_and(|s| !s.directory().join("desktop-1.json").exists())
        {
            app.panel = Some(Panel::Welcome);
        }
        app
    }

    fn open(store: omarchycode::Result<Store>, initial: String) -> Self {
        let (store, data, note) = match store.and_then(|s| Ok((Data::read(&s, &[])?, s))) {
            Ok((data, store)) => (Some(store), data, None),
            Err(error) => (None, Data::default(), Some(error.to_string())),
        };

        let mut app = Self::new_workspace(store, data, note);
        app.restore(initial);
        app.load_options();
        app.load_computers();
        app
    }

    fn new_workspace(store: Option<Store>, data: Data, note: Option<String>) -> Self {
        Self {
            store,
            active: Pane::new(1, data.blank_target(), data.default_provider()),
            data,
            note,
            sidebar: true,
            system_colors: theme::Colors::current("system"),
            serial: WINDOWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            ..Self::default()
        }
    }

    fn setup(&mut self, wake: Waker) {
        // Rune re-enters setup when it applies a patch to the existing window.
        if self.worker.is_some() {
            return;
        }
        self.speech.wake = Some(wake.clone());
        if self.store.is_none() {
            return;
        }
        self.forge.pictures.start(wake.clone());
        self.threads.marks.start(wake.clone());
        self.pictures.start(wake.clone());
        self.chips.start(wake.clone());
        self.speech.dictation.discover();
        self.worker = self.store.clone().map(|s| Worker::new(s, wake));
        if self.library_ui.interactive {
            self.connect_agents();
        }
        if self.speech.enabled() {
            self.discover_voices();
        }
        self.sweep_blanks();
        self.start_upkeep();
        self.fetch_marks();
        self.read_catalog();
        if self.panel == Some(Panel::Inbox) {
            self.open_inbox();
        }
        if self.panel == Some(Panel::Welcome) {
            self.open_welcome();
        }
        if !self.ids().is_empty() {
            self.refresh();
        }
    }

    fn poll(&mut self, _: f64, tx: &mut Tx) -> bool {
        if self.store.is_none() {
            return self.poll_reopen();
        }
        let mut changed = self.expire_code(tx)
            | self.check_dictation()
            | self.poll_update(tx)
            | self.poll_computers(tx);
        self.keep_awake();
        changed |= self.expire_note(tx);
        self.sync_stash();
        self.sync_goal_menu();
        self.sync_suggest();
        self.predict_prompt();
        changed |= self.poll_side_chat(tx) | self.style_drafts();
        self.sync_notices();
        if self.pending.open.is_some() {
            self.open_requested(tx);
            changed = true;
        }
        let now = std::time::Instant::now();
        if self.pending.copied.is_some_and(|(_, until)| until <= now) {
            self.pending.copied = None;
            changed = true;
        }
        changed |= self.read_events(tx) | self.poll_reset(tx) | self.poll_customization(tx);
        if self.pending.quit {
            self.quit_if_ready(tx);
            return changed;
        }
        changed |= self.dress(tx);
        if self.reviewing()
            && self.panel.is_none()
            && !self.review_matches()
            && self.pending.review.is_none()
        {
            self.inspect();
        }
        self.poll_peer_limits(tx, false);
        self.poll_marks(tx);
        self.refresh_limits(tx);
        self.refresh_plans(tx);
        self.poll_turns(tx)
            | self.poll_draft_save(tx)
            | self.poll_speech()
            | self.poll_finders(tx)
            | self.poll_shell(tx)
            | self.sync_task_page()
            | self.poll_auto(tx)
            | self.poll_lab(tx)
            | self.poll_beside(tx)
            | self.poll_vaults(tx)
            | self.poll_forge()
            | self.expire_usage(tx)
            | changed
    }

    fn read_events(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        let note = self.note.clone();
        for _ in 0..64 {
            let Some(worker) = &self.worker else { break };
            let Ok(event) = worker.events.try_recv() else {
                break;
            };
            if self.glides(&event) {
                tx.animated();
            }
            self.receive(event, tx);
            changed = true;
        }
        if self.note != note {
            tx.animated();
        }
        changed
    }

    fn poll_beside(&mut self, tx: &mut Tx) -> bool {
        self.poll_workspace_card(tx)
            | self.poll_typed(tx)
            | self.poll_cues(tx)
            | self.poll_upkeep(tx)
            | self.poll_activity(tx)
            | self.poll_extend(tx)
            | self.poll_welcome(tx)
            | self.poll_in_step(tx)
            | self.poll_guests(tx)
            | self.poll_popout(tx)
            | self.poll_pictures()
            | self.poll_chips()
    }

    fn poll_turns(&mut self, tx: &mut Tx) -> bool {
        self.drive_queues()
            | self.drive_goals(tx)
            | self.drive_tasks(tx)
            | self.poll_threads(tx)
            | self.tick_work(tx)
    }

    fn poll_finders(&mut self, tx: &mut Tx) -> bool {
        self.poll_find(tx) | self.poll_search() | self.poll_thread_search()
    }

    fn poll_vaults(&mut self, tx: &mut Tx) -> bool {
        self.poll_keep(tx) | self.poll_twofa(tx)
    }

    /// Takes a message away once it had time to be read.
    fn expire_note(&mut self, tx: &mut Tx) -> bool {
        const READ: std::time::Duration = std::time::Duration::from_secs(9);
        if !self.library_ui.interactive || self.store.is_none() {
            return false;
        }
        let Some(note) = &self.note else {
            self.noted = None;
            return false;
        };
        let since = match &self.noted {
            Some((text, at)) if text == note => at.elapsed(),
            _ => {
                self.noted = Some((note.clone(), std::time::Instant::now()));
                std::time::Duration::ZERO
            }
        };
        if since < READ {
            tx.wake_after(READ.saturating_sub(since));
            return false;
        }
        self.note = None;
        tx.animated();
        true
    }

    /// Whether what an event brings moves into place instead of appearing.
    /// Replies are left alone: text that is being written must not lag.
    fn glides(&self, event: &Event) -> bool {
        match event {
            Event::Stream(..)
            | Event::Tools(..)
            | Event::Outside(..)
            | Event::Preview(..)
            | Event::History(..)
            | Event::Dictated(..)
            | Event::Suggest(..)
            | Event::Abilities(..)
            | Event::Habits(..)
            | Event::QuoteLocation(..)
            | Event::Finished(..)
            | Event::Report(..)
            | Event::Voices(_)
            | Event::Refresh
            | Event::Sources
            | Event::Persisted(_)
            | Event::Then(false, _) => false,
            Event::Loaded(Ok(data)) => {
                let ends = |d: &Data| -> Vec<_> {
                    d.histories
                        .iter()
                        .take(layout::SLOTS.len())
                        .map(|(id, h)| (*id, h.messages.last().map(|m| (m.id, m.body.len()))))
                        .collect()
                };
                ends(data) == ends(&self.data)
            }
            _ => true,
        }
    }

    /// Puts the theme's fonts and window glass in place once it changes.
    fn dress(&mut self, tx: &mut Tx) -> bool {
        if self.dressed == self.data.settings.theme {
            return false;
        }
        self.dressed.clone_from(&self.data.settings.theme);
        let (sans, mono) = self.font_families();
        tx.set_font_families(sans, mono);
        let glass = self.data.colors.window == theme::Window::Glass;
        tx.set_window_transparent(glass);
        tx.set_window_backdrop(if glass {
            rune::WindowBackdrop::Blur
        } else {
            rune::WindowBackdrop::None
        });
        true
    }

    fn expire_usage(&mut self, tx: &mut Tx) -> bool {
        use std::time::{Duration, SystemTime, UNIX_EPOCH};
        let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
            return false;
        };
        let mut deadline = None;
        let mut due = false;
        for profile in &mut self.data.overview.providers {
            let Some(until) = profile.valid_until else {
                continue;
            };
            if until <= now.as_secs() {
                profile.usage_status = "Stale".into();
                profile.valid_until = None;
                profile.usage = None;
                profile.peak = None;
                profile.limits.clear();
                profile.reset = None;
                due = true;
            } else {
                deadline = Some(until.min(deadline.unwrap_or(until)));
            }
        }
        if let Some(at) = deadline {
            tx.wake_after(Duration::from_secs(at).saturating_sub(now));
        }
        if due {
            self.refresh_presets();
            self.refresh();
        }
        due
    }

    fn local_shortcut(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        self.citation_key(event, tx)
            || self.usage_shortcut(event, tx)
            || self.picker_shortcut(event, tx)
            || self.resize_key(event, tx)
    }

    fn key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        if self.stash_key(event, tx) || self.reset_key(event, tx) {
            return true;
        }
        if self.record_key(event) || self.picture_key(event, tx) || self.local_shortcut(event, tx) {
            return true;
        }
        let action = match event.key {
            Key::Escape if self.panel.is_none() && self.pending.delete_message.take().is_some() => {
                return true;
            }
            Key::Escape
                if self.panel.is_none()
                    && event.mods == rune::Mods::default()
                    && self.dismiss_turn_preview() =>
            {
                return true;
            }
            Key::Escape if self.panel.is_none() && self.find.open_in(self.active.target.thread) => {
                Action::Find(find::Input::Close)
            }
            Key::Escape if self.panel.is_none() && self.speech.dictation.recording() => {
                Action::Dictate(dictation::Input::Discard)
            }
            Key::Escape if self.shrink_first(tx) => return true,
            Key::Escape if self.panel.is_none() && self.escape_send(tx) => return true,
            Key::Escape => Action::Dismiss,
            _ => match self.shortcut_action(event) {
                Some(Action::Quit) if self.quit_again(tx) => return true,
                Some(action) => action,
                None => return self.paste_inline(event, tx),
            },
        };
        self.act(action, tx);
        true
    }

    fn project(&self) -> Option<&Project> {
        self.data
            .overview
            .projects
            .iter()
            .find(|p| p.id == self.active.target.project)
    }

    fn thread(&self, id: i64) -> Option<&Thread> {
        self.data
            .overview
            .threads
            .iter()
            .chain(self.tree.past.iter().filter_map(|item| item.link.as_ref()))
            .find(|t| t.id == id)
    }

    fn folder(&self) -> Option<&str> {
        let target = self.active.target;
        self.thread(target.thread.or(target.parent)?)
            .and_then(|t| t.folder.as_deref())
    }

    fn working_folder(&self) -> Option<&str> {
        if let Some(root) = self.folder() {
            return Some(root);
        }
        let roots = &self.project()?.roots;
        match roots.as_slice() {
            [path] => Some(path),
            _ => None,
        }
    }

    fn busy(&self) -> bool {
        self.active.target.thread.is_some_and(|id| {
            self.switching_account(id)
                || self.jobs.contains_key(&id)
                || self.thread(id).is_some_and(|t| t.status == "running")
        })
    }

    fn copy_message(&mut self, id: i64, tx: &mut Tx) {
        if let Some(message) = self.message_by_id(id) {
            tx.copy(self.message_copy_text(message));
            let delay = std::time::Duration::from_millis(1500);
            self.pending.copied = std::time::Instant::now()
                .checked_add(delay)
                .map(|end| (id, end));
            tx.wake_after(delay);
        }
    }

    fn show_display(&mut self, options: settings::Display) {
        self.display = options;
        self.change_interface();
    }

    /// Only the thread's own actions keep the menu on a title open.
    fn leave_title_menu(&mut self, action: &Action) {
        let own = matches!(
            action,
            Action::Thread(_) | Action::Reference(_) | Action::Bar(_)
        );
        if !own && self.top.menu.is_some() {
            self.close_thread_menus();
        }
    }

    fn act(&mut self, action: Action, tx: &mut Tx) {
        if self.pending.quit {
            return;
        }
        self.leave_title_menu(&action);
        let Some(action) = self.own_action(action, tx) else {
            return;
        };
        // Dragging a provider only draws, so it need not wait.
        let draws = matches!(action, Action::Fallback(fallback::Input::Carry(..)));
        if self.pending.write && !draws {
            return self.keep_for_later(action);
        }
        self.dispatch_action(action, tx);
    }

    fn dispatch_action(&mut self, action: Action, tx: &mut Tx) {
        match action {
            Action::Update(input) => self.update_input(input, tx),
            Action::Experiment(op) => self.experiment_input(op, tx),
            Action::Use(op) => self.use_action(&op, tx),
            Action::Library(input) => self.library_input(input, tx),
            Action::Drafts(input) => self.draft_input(input, tx),
            Action::Account(event) => self.account_input(event, tx),
            Action::Queue(id, tag, input) => self.queue_input(id, tag, input, tx),
            Action::SwitchNow(id, turn) => self.switch_now(id, &turn, tx),
            Action::ShowQueue(id) => self.queue_open = Some(id),
            Action::InPlace(input) => self.in_place_input(input, tx),
            Action::ReloadActions => self.load_actions(),
            Action::ToggleSidebar => self.sidebar = !self.sidebar,
            Action::Fold(id) => self.fold_project(id),
            Action::FoldAll(groups, collapse) => self.fold_all(*groups, collapse),
            Action::Section(section) => self.go_to_section(section, tx),
            Action::Look(look) => self.apply_look(look),
            Action::Display(options) => self.show_display(options),
            Action::Bar(input) => self.bar_input(input, tx),
            Action::New => self.show(Panel::NewThread, tx),
            Action::Select(target) => self.select(target, tx),
            Action::ReadPage(id, before) => self.read_page(id, before),
            Action::Split => self.split(None, self.data.default_provider(), tx),
            Action::Focus(number) => self.focus_pane(number, tx),
            Action::Close(number) => self.close_pane(number, tx),
            Action::InPane(slot, action) => self.pane_action(slot, action, tx),
            Action::Collect(parent, child, id, version) => {
                self.write(Change::Collect(parent, child, id, version));
            }
            Action::Choose(provider) => self.choose(provider, tx),
            Action::Files(input) => self.file_input(input),
            Action::Device(input) => self.device_input(input, tx),
            Action::Inbox(action) => self.inbox_action(action, tx),
            Action::Github(action) => self.github_action(action, tx),
            Action::Forge(input) => self.forge_input(input, tx),
            Action::Find(input) => self.thread_find(input, tx),
            Action::Work(thread, reply) => self.toggle_work(thread, reply),
            Action::WorkRow(key) => self.work.fold(key),
            Action::Speech(input) => self.voice_input(input, tx),
            Action::Citation(input) => self.citation_input(input, tx),
            Action::Reference(input) => self.reference_input(input, tx),
            Action::Thread(input) => self.thread_input(input, tx),
            Action::StopTurn(id, turn) => self.stop_turn(id, turn),
            Action::Place(input) => self.place_input(input, tx),
            Action::Show(panel) => self.show(panel, tx),
            Action::Dismiss => self.dismiss(tx),
            Action::Fill(value) => self.fill(&value, tx),
            Action::Reuse(index) => self.reuse(index, tx),
            Action::Submit => self.submit(),
            Action::Inspect => self.inspect(),
            rest => self.edit_action(rest, tx),
        }
    }
    /// What does not wait for a change that is being saved.
    fn own_action(&mut self, action: Action, tx: &mut Tx) -> Option<Action> {
        match action {
            Action::Storage(input) => self.storage_input(input, tx),
            Action::Welcome(input) => self.welcome_input(input, tx),
            Action::Activity(input) => self.activity_input(input),
            Action::Talk(input) => self.talk_input(input, tx),
            Action::Typed(input) => self.typed_input(input, tx),
            Action::Refine(input) => self.refine_input(input, tx),
            Action::Extend(input) => self.extend_input(input, tx),
            Action::Market(input) => self.market_input(input, tx),
            Action::Guest(input) => self.guest_input(input, tx),
            Action::Popout(input) => self.popout_input(input, tx),
            Action::Picture(input) => self.picture_input(input, tx),
            Action::Chip(input) => self.chip_input(input, tx),
            Action::KeepSession(n) => self.keep_session(n),
            Action::More(open) => {
                self.close_menus();
                self.notices.more = open;
            }
            other => return Some(other),
        }
        None
    }

    /// Holds what was pressed while a change is being saved, which takes a
    /// moment, so the press is not lost. Sends and deletes are not repeated.
    fn keep_for_later(&mut self, action: Action) {
        let sliding = matches!(
            action,
            Action::Preset(presets::Input::Slide(..) | presets::Input::Carry(..))
        );
        let safe = matches!(
            action,
            Action::Show(_)
                | Action::Dismiss
                | Action::Page(_)
                | Action::Section(_)
                | Action::Look(_)
                | Action::Display(_)
                | Action::Fold(_)
                | Action::FoldAll(..)
                | Action::ToggleSidebar
                | Action::Bar(_)
                | Action::New
                | Action::Select(_)
                | Action::Focus(_)
                | Action::Option(_)
                | Action::Preferences(_)
                | Action::Enabled(..)
                | Action::Harness(..)
                | Action::Pick(_)
                | Action::Preset(_)
                | Action::Limits(_)
                | Action::Notice(_)
                | Action::Fallback(_)
                | Action::Statistics(_)
                | Action::Keys(_)
                | Action::Account(_)
                | Action::Find(_)
                | Action::Work(..)
                | Action::WorkRow(_)
                | Action::Clear
        );
        if safe && !sliding && self.pending.later.len() < 16 {
            self.pending.later.push(action);
        }
    }

    /// Puts a chosen value into the draft and closes the panel that offered it.
    fn fill(&mut self, value: &str, tx: &mut Tx) {
        self.active.draft.insert(value);
        self.draft_changed(tx);
        self.dismiss(tx);
    }

    /// Reads everything again, project icons included.
    fn reload(&mut self) {
        if self.store.is_none() {
            self.retry_open(Self::open_store);
            return;
        }
        self.threads.marks.forget();
        self.pictures.forget_media();
        self.refresh();
    }

    fn edit_action(&mut self, action: Action, tx: &mut Tx) {
        match action {
            Action::Launch(app) => self.launch(app),
            Action::Evidence(rev) => self.inspect_evidence(rev),
            Action::InspectRevision(name) => self.pick_action(name),
            Action::RestoreMessage(thread) => self.undo_delete(thread),
            Action::Withdraw(id, turn) => self.withdraw_send(id, turn),
            Action::ConfirmDelete(id) => self.pending.delete_message = id,
            Action::DeleteMessage(thread, id, version, branch) => {
                self.confirm_removal(thread, id, version, branch);
            }
            Action::Option(input) => self.option_input(input, tx),
            Action::Keys(input) => self.key_input(input, tx),
            Action::ChatWidth(width, wide) => self.set_chat_width(width, wide, tx),
            Action::SendWith(command, several) => self.send_with(command, several, tx),
            Action::Computers(act) => self.computer_act(act, tx),
            Action::Dictate(input) => self.dictate(input, tx),
            Action::Limits(input) => self.limits(input, tx),
            Action::Notice(input) => self.notice_input(&input, tx),
            Action::Fallback(input) => self.fallback_input(input, tx),
            Action::Statistics(input) => self.statistics(input),
            Action::Undo(id, version) => self.write(Change::Revise(id, version, None)),
            Action::Redo(id, version) => self.write(Change::Redo(id, version)),
            Action::TreePage(after) => self.load_tree(after),
            Action::PastPage(id) => self.load_past(id),
            Action::Copy(id) => self.copy_message(id, tx),
            Action::Scope(path) => self.write(Change::Scope(
                self.active.target,
                self.active.provider.clone(),
                path,
            )),
            Action::Template(index) => self.provider_template(index, tx),
            Action::EditProfile(name) => self.edit_profile(&name, tx),
            Action::ProfileOptions => {
                self.profile_form.more = !self.profile_form.more;
                if self.profile_form.more {
                    tx.scroll_to_bottom("profile-form");
                }
            }
            Action::TestProfile => self.write(Change::Test(self.profile_from_form())),
            Action::Enabled(name, value) => self.switch_account(name, value),
            Action::Pick(event) => self.handle_pick(event, tx),
            Action::Preset(event) => self.handle_preset(event, tx),
            Action::Page(panel) => {
                self.show(panel, tx);
                self.library_ui.page_mode = self.panel == Some(panel);
            }
            Action::Decide(id, ticket, allow) => self.decide(id, ticket, allow),
            Action::Clear => self.note = None,
            Action::Preferences(settings) => self.prefer(settings, tx),
            Action::Quit => self.quit(tx),
            Action::ConfirmQuit => self.finish_quit(tx),
            Action::Turn(turn) => self.turn(turn, tx),
            Action::Refresh => self.reload(),
            Action::Source(mode) => self.project_mode(mode, tx),
            Action::Browse => self.browse(tx),
            rest => self.agent_action(rest, tx),
        }
    }

    /// What agents can do, are told and may use.
    fn agent_action(&mut self, action: Action, tx: &mut Tx) {
        match action {
            Action::Suggest(input) => self.suggest_input(input, tx),
            Action::Abilities(input) => self.abilities_input(input, tx),
            Action::Habits(input) => self.habits_input(input),
            Action::Keep(input) => self.keep_input(input, tx),
            Action::Twofa(input) => self.twofa_input(input, tx),
            Action::Harness(command, lean) => self.write(Change::Harness(command, lean)),
            Action::Access(input) => self.access_input(input),
            Action::Question(input) => self.question_input(input, tx),
            Action::Goal(input) => self.goal_input(input),
            Action::Task(input) => self.task_input(input, tx),
            Action::Lab(input) => self.write(Change::Lab(input)),
            Action::Insight(input) => self.insight_input(input, tx),
            Action::Auto => self.toggle_auto(tx),
            Action::Sync(input) => self.sync_input(input),
            Action::InStep(input) => self.t3_link_input(input),
            Action::Reach(reach) => self.write(Change::Reach(reach)),
            Action::Control(on) => self.write(Change::Control(on)),
            _ => (),
        }
    }

    /// Shows a setting at once and saves it behind the scenes.
    fn prefer(&mut self, settings: omarchycode::Settings, tx: &mut Tx) {
        self.data.settings = settings.clone();
        self.recolor();
        tx.color_motion(rune::Spring::new(0.4, 0.));
        self.dress(tx);
        // A read that began before this would bring the old setting back.
        if self.pending.read == RequestState::Active {
            self.pending.read = RequestState::Stale;
        }
        self.write(Change::Settings(settings));
    }

    fn launch(&mut self, app: worker::App) {
        if let Some(root) = self.review_folder().or_else(|| self.working_folder()) {
            self.write(Change::Launch(
                app,
                self.active.target.project,
                root.to_owned(),
            ));
        } else {
            self.note = Some("Choose a working folder in Project folders.".into());
        }
    }

    fn reuse(&mut self, index: usize, tx: &mut Tx) {
        if let Some(value) = self
            .matches
            .as_ref()
            .unwrap_or(&self.data.overview.prompts)
            .get(index)
        {
            self.active.draft.insert(value);
            self.draft_changed(tx);
            self.dismiss(tx);
        }
    }
    fn message_by_id(&self, id: i64) -> Option<&omarchycode::Message> {
        self.data
            .histories
            .values()
            .take(layout::SLOTS.len())
            .flat_map(|page| &page.messages)
            .find(|m| m.id == id)
    }

    fn quit(&mut self, tx: &mut Tx) {
        if self.pending.write || self.pictures.busy() {
            self.note = Some("Wait for the pending edit to finish before closing.".into());
            return;
        }
        if self.panel == Some(Panel::Discard) {
            return;
        }
        if self.jobs.is_empty()
            && !self.form_open()
            && !self.editing_unsaved()
            && !self.forge.unsent()
        {
            self.finish_quit(tx);
        } else {
            if self.panel != Some(Panel::Quit) {
                self.prior = self.panel;
            }
            self.panel = Some(Panel::Quit);
        }
    }

    fn finish_quit(&mut self, tx: &mut Tx) {
        if self.switching_now() {
            self.note = Some("Wait for the new agent to start before closing.".into());
            return;
        }
        self.finish_typing();
        if self.panel != Some(Panel::Discard)
            && self.store.is_some()
            && let Err(error) = self.save_workspace()
        {
            self.note = Some(format!("Could not save desktop session. {error}"));
            if self.panel != Some(Panel::Quit) {
                self.prior = self.panel;
            }
            self.panel = Some(Panel::Discard);
            return;
        }
        self.pending.quit = true;
        self.quit_if_ready(tx);
    }

    // Let a just-dispatched request reach its provider process, and let a
    // deliberate Stop settle before the window releases its session.
    fn quit_if_ready(&self, tx: &mut Tx) {
        let waiting = self
            .jobs
            .values()
            .any(|job| job.independent && (job.live.turn.is_none() || job.stopping()));
        if self.pending.quit && self.pending.layout == RequestState::Idle && !waiting {
            tx.quit();
        }
    }

    fn shutdown(&mut self, _: &mut Tx) {
        self.effects.release();
        self.speech = speech::State::default();
        self.accounts.stop();
        self.forge.account.stop();
        self.pending.quit = true;
        self.settle_post();
        let away = &self.data.copies.threads;
        // Local provider processes and remote agents outlive the window.
        for (_, job) in self
            .jobs
            .extract_if(.., |id, job| job.independent || away.contains_key(id))
        {
            job.leave();
        }
        for job in self.jobs.values_mut().take(16) {
            job.gate = None;
            job.stop();
        }
        let open = self.worker.take().is_some();
        for (_, job) in std::mem::take(&mut self.jobs).into_iter().take(16) {
            if job.handle.join().is_err() {
                self.note = Some("An agent stopped unexpectedly.".into());
            }
        }
        if open {
            self.part_in_step();
        }
        self.session = None;
        self.update.close();
    }

    fn refresh(&mut self) {
        if self.pending.read != RequestState::Idle {
            self.pending.read = RequestState::Stale;
            return;
        }
        let Some(worker) = &self.worker else { return };
        match worker.refresh(self.windows(), self.interrupted_work()) {
            Ok(()) => self.pending.read = RequestState::Active,
            Err(e) => self.note = Some(e.to_string()),
        }
    }

    fn write(&mut self, change: Change) {
        let Some(worker) = &self.worker else { return };
        self.note = None;
        let start = matches!(
            &change,
            Change::Start(..) | Change::Fallback(_) | Change::Auto(..)
        );
        match worker.write(change) {
            Ok(()) => {
                self.pending.write = true;
                if start {
                    self.pending.sending = Some(unsend::Stage::Preparing);
                }
            }
            Err(e) => self.note = Some(e.to_string()),
        }
    }

    fn sources_changed(&mut self) {
        if let Some(worker) = &mut self.worker {
            worker.subscribe();
        }
        self.refresh();
    }

    fn accept_write(&mut self, result: Result<Done, String>, tx: &mut Tx) {
        self.pending.write = false;
        let cancelled = matches!(self.pending.sending.take(), Some(unsend::Stage::Cancelled));
        if let Ok(Done::Switched(_, account, _)) = &result {
            self.active.provider.clone_from(account);
        }
        if cancelled && let Ok(Done::Start(id, _) | Done::Switched(id, ..)) = &result {
            self.configured(*id);
            self.refresh();
            self.focus_editor(tx);
            return;
        }
        match result {
            Ok(done) => self.changed(done, tx),
            Err(error) => {
                self.landed();
                self.refused_in_place();
                self.note = Some(error);
                self.refresh();
            }
        }
        for action in std::mem::take(&mut self.pending.later) {
            self.act(action, tx);
        }
    }

    /// Lets go of what was shown ahead of the store.
    fn landed(&mut self) {
        if !self.presets.dragging() {
            self.presets.thumb = None;
        }
        self.presets.fast = None;
        self.accounts.limits.switching.clear();
    }

    fn receive(&mut self, event: Event, tx: &mut Tx) {
        match event {
            Event::Voices(result) => self.speech.voices(result),
            Event::Dictated(pane, text) => self.dictated(pane, text, tx),
            Event::Update(reply) => self.update_reply(reply, tx),
            Event::Fallback(reply) => self.fallback_reply(*reply, tx),
            Event::Library(reply) => self.library_reply(reply),
            Event::Files(reply) => self.file_reply(*reply),
            Event::Devices(response) => self.device_result(*response),
            Event::Lab(thread, preview) => self.lab_read(thread, preview),
            Event::Checkout(reply) => self.checkout_read(*reply),
            Event::Tasks(project, all) => self.tasks_read(project, *all),
            Event::Scores(result) => self.accept_scores(result),
            Event::Discovery(profile, models) => self.discovery_result(&profile, models),
            Event::Challenge(flag, event) => self.handle_challenge(&flag, event, tx),
            Event::Drafts(reply) => self.draft_reply(reply, tx),
            Event::Suggest(found) => self.accept_suggest(found),
            Event::Habits(counted) => self.accept_habits(*counted),
            Event::Abilities(key, found, stamp) => self.received_catalog(key, *found, stamp),
            Event::Keep(reply) => self.keep_reply(reply, tx),
            Event::Sync(reply) => self.sync_reply(reply),
            Event::Root(reply) => self.access_reply(reply, tx),
            Event::Twofa(reply) => self.twofa_reply(reply, tx),
            Event::Account(flag, response) => self.account_result(&flag, *response),
            Event::Catalog(all, found, defaults) => self.accept_catalog(&all, found, defaults),
            Event::Experiment(reply) => self.experiments.receive(*reply),
            Event::Actions(response) => self.action_result(*response),
            Event::Skills(response) => self.skills_loaded(*response, tx),
            Event::Inbox(response) => self.inbox_result(*response, tx),
            Event::Github(response) => self.github_result(*response),
            Event::GithubViews(reply) => self.view_reply(*reply),
            Event::Forge(reply) => self.forge_reply(*reply, tx),
            Event::Review(id, root, base, diff) => self.update_review(id, root, base, diff),
            Event::Loaded(result) => self.loaded(result, tx),
            Event::ThreadMatches(result) => self.thread_matches(result, tx),
            Event::Changed(result) => self.accept_write(result, tx),
            Event::Access(name, status) => self.accounts.learned(name, status),
            Event::Stream(id, update) => self.stream_update(id, update),
            Event::Tools(id, items) => self.accept_tools(id, items),
            Event::Thread(reply) => self.thread_reply(reply, tx),
            Event::Outside(id, running) => self.accept_outside(id, running),
            Event::QuoteLocation(seq, location) => self.quote_location(seq, location, tx),
            Event::Permission(id, request) => self.permission_changed(id, request),
            Event::Report(id, report) => self.report(id, report, tx),
            Event::Finished(id, error) => self.finished(id, error, tx),
            Event::Preview(id, anchor, preview) => self.accept_preview(id, anchor, preview),
            Event::History(id, version, result) => self.accept_history(id, version, result),
            Event::Found(found) => self.found_threads(found),
            Event::Matches(found) => {
                self.matches = self.search_result(found).or(self.matches.take());
            }
            Event::Failed(error) => self.note = Some(error),
            Event::PeerLimits(answer) => self.received_peer_limits(answer),
            Event::Usage => self.received_usage(),
            Event::Reset(reply) => self.reset_reply(reply),
            Event::Statistics(range, report) => self.statistics_loaded(range, *report),
            Event::Sources => self.sources_changed(),
            Event::Refresh => self.refresh(),
            Event::Persisted(error) => self.persisted(error, tx),
            Event::Then(_, work) => work(self, tx),
        }
    }

    fn dictated(&mut self, pane: u8, text: std::result::Result<String, String>, tx: &mut Tx) {
        self.accept_dictation(pane, text);
        self.focus_editor(tx);
    }

    fn report(&mut self, id: i64, report: String, tx: &mut Tx) {
        self.reports
            .retain(|key, _| self.data.histories.contains_key(key));
        self.reports.insert(id, report);
        self.finished(id, None, tx);
    }

    fn finished(&mut self, id: i64, error: Option<String>, tx: &mut Tx) {
        self.pictures.forget_media();
        let Some(mut job) = self.jobs.remove(&id) else {
            return;
        };
        if job.input.listens {
            return self.listened(id, &job, error.is_none());
        }
        if job.input.way.stand() == omarchycode_remote::Stand::Arrived {
            return self.answered(id, &job, error);
        }
        if self.finish_selection(id, job.live.turn.as_deref(), job.stopping()) {
            self.refresh();
            return;
        }
        let success = !job.stopping() && error.is_none() && job.live.turn.is_some();
        if let Some(text) = error.as_deref().filter(|_| !job.stopping())
            && self.continue_elsewhere(id, &job, text)
        {
            self.refresh();
            return;
        }
        if (job.stopping() || error.is_some()) && job.live.began() && job.live.turn.is_some() {
            self.work.retain_stream(id, &mut job.live);
        }
        self.finished_switches(id);
        let goal = self.goal_after_turn(id);
        if !job.stopping() && !job.input.local() && goal.is_none() {
            self.post_turn(id, error.as_deref());
        }
        self.turn_ended(id, success);
        if let Some(error) = error
            && goal.is_none()
        {
            self.recover_failed(id, job, error, tx);
        }
        self.refresh();
    }

    fn recover_failed(&mut self, id: i64, job: Job, error: String, tx: &mut Tx) {
        let unsent = job.live.turn.is_none() && !job.input.local();
        if job.stopping() && !unsent {
            return;
        }
        if job.input.resume.is_some() {
            self.note = Some(error);
            return;
        }
        let workspace = self.data.workspace;
        let retry = layout::SLOTS.into_iter().find(|n| {
            self.pane(*n)
                .is_some_and(|p| p.target.thread == Some(id) && !p.composing())
        });
        if unsent && self.restore_edit(id, &job.input, tx) {
            self.note = Some(format!("{error} Your edit is still open."));
        } else if unsent && (job.input.delivery.is_some() || retry.is_none()) {
            self.return_to_queue(id, job.input, error);
        } else if let Some(number) = retry
            && let Some(pane) = self.pane_mut(number)
        {
            let reviewed = job.input.reviewed.is_some();
            pane.recover_input(job.input, workspace);
            self.note = Some(if reviewed || unsent {
                format!("{error} Draft restored in pane {number}.")
            } else {
                "Your message is back in the composer.".into()
            });
            if unsent && let Err(e) = self.save_workspace() {
                self.note = Some(format!("{error} Draft is only in this window. {e}"));
            }
            if self.active.number == number && self.panel.is_none() {
                self.focus_editor(tx);
            }
        } else {
            self.note = Some(error);
        }
    }

    fn update_accounts(&mut self, data: &Data) {
        if self.data.profiles != data.profiles {
            self.selector.available.clear();
            self.selector.catalog_at = None;
            self.selector.failed.clear();
            self.accounts.forget();
        }
    }

    fn loaded(&mut self, result: Result<Box<Data>, String>, tx: &mut Tx) {
        if std::mem::take(&mut self.pending.read) == RequestState::Stale {
            self.refresh();
            return;
        }
        match result {
            Ok(mut data) => {
                if data.default_provider() != self.data.default_provider()
                    && self.active.target.thread.is_none()
                    && self.active.target.parent.is_none()
                    && !self.active.has_draft()
                {
                    self.active.provider = data.default_provider();
                }
                self.update_accounts(&data);
                let revision = |d: &Data| d.interface.as_ref().ok().map(|p| p.revision);
                let updated = revision(&data) > revision(&self.data);
                if !updated {
                    std::mem::swap(&mut data.interface, &mut self.data.interface);
                }
                self.reread_options();
                self.options.now.apply(&mut data.colors);
                self.extend.dress(&mut data.colors, &self.live.look);
                if let Some(id) = self.active.target.thread {
                    self.find.invalidate(id);
                }
                self.data = *data;
                self.reconcile_deletions();
                self.follow_selections();
                self.tasks.stale();
                self.lab.stale();
                self.talk_stale();
                self.read_extensions();
                self.check_web_chat();
                if !self.pending.write {
                    self.landed();
                }
                self.sync_projects();
                self.fetch_marks();
                self.leave_missing();
                self.check_reading_source();
                self.read_message_skills();
                self.resume_quote(true);
                self.reconcile_live_source();
                self.work.refreshed();
                if updated {
                    self.restore_interface();
                }
                self.refresh_presets();
                self.post_changes();
                self.follow_agents(tx);
            }
            Err(error) => {
                self.landed();
                self.note = Some(error);
            }
        }
    }
    fn configured(&mut self, id: i64) {
        self.active.target.thread = Some(id);
        self.active.target.parent = None;
        self.persist();
    }
    /// Whether the open panel is still wanted after a change.
    fn stays(&self, done: &Done) -> bool {
        match done {
            Done::Tree(_) | Done::GithubLinks(..) | Done::Preferences => true,
            Done::Picked(..) => {
                self.panel == Some(Panel::Presets)
                    || self.panel == Some(Panel::Picker) && self.selector.keep_open
            }
            Done::Configured(_) => self.panel == Some(Panel::Access),
            _ => false,
        }
    }
    fn changed(&mut self, done: Done, tx: &mut Tx) {
        let move_draft = self.panel == Some(Panel::Project) && self.repos.move_draft;
        if !self.stays(&done) {
            self.panel = None;
        }
        self.edited_in_place(&done);
        match done {
            Done::Open(id) => {
                self.start_in(id, move_draft, tx);
                return;
            }
            Done::Tree(rows) => {
                if self.panel == Some(Panel::Tree) && self.active.target.thread == Some(rows.thread)
                {
                    self.tree = rows;
                }
                return;
            }
            Done::Files(applied) => self.files_applied(applied),
            Done::Withdrawn(thread, input) => self.restore_send(thread, *input),
            Done::DeletedMessage(thread, deletion) => self.removed_message(thread, deletion),
            Done::RestoredMessage(thread) => self.restored_message(thread),
            Done::Branch(t, start) => self.open_branch(*t, start, tx),
            Done::Organizer(t, draft) => self.open_organizer(*t, draft, tx),
            Done::Collected(project, reply) => self.use_reply(project, &reply, tx),
            Done::SelectedVersion(thread, next, before) => {
                self.selected_version(thread, next, before, tx);
            }
            Done::Saved => (),
            Done::GithubLinks(thread, rows) => {
                if self.panel == Some(Panel::Github) && self.active.target.thread == Some(thread) {
                    self.show_github_links(rows);
                }
                return;
            }
            Done::Published(note) => self.note = Some(note),
            Done::Picked(pick) => self.selection_changed(*pick),
            Done::Configured(id) => self.configured(id),
            Done::Tested(profile) => return self.tested_profile(&profile),
            // A form that saved goes back to Settings. A switch stays put.
            Done::Preferences => {
                if self
                    .panel
                    .is_some_and(|p| self.popup(p) && !p.over_composer())
                {
                    self.panel = Some(Panel::Settings);
                }
            }
            Done::Imported(names) => self.linked_accounts(&names),
            Done::Account(profile) => self.created_account(profile),
            Done::Start(id, prompt) | Done::Switched(id, _, prompt) => {
                self.launch_turn(id, prompt, tx);
            }
        }
        self.refresh();
        if self.panel.is_none() && !self.writing_in_place() {
            self.focus_editor(tx);
        }
    }

    fn launch_turn(&mut self, id: i64, submission: worker::Submission, tx: &mut Tx) {
        let Some(worker) = &self.worker else { return };
        if !submission.local() && self.active.queue.recovery_full() {
            self.note = Some("Queue full. Review a paused message before sending.".into());
            return;
        }
        let editing = submission.edit.is_some();
        let unchanged = !editing
            && self
                .active
                .composed()
                .is_ok_and(|text| text == submission.original_prompt());
        let same_quotes = self.active.citations() == submission.quotes;
        match worker.run(id, submission) {
            Ok(job) => {
                let attached = !self.active.files.is_empty()
                    || !self.active.quotes.is_empty()
                    || self.active.organizer;
                if !editing {
                    self.active.files.clear();
                    if same_quotes {
                        self.active.quotes.clear();
                    }
                    self.active.organizer = false;
                    self.active.fresh = false;
                }
                self.reports.remove(&id);
                let waits = job.gate.is_some();
                self.jobs.insert(id, job);
                self.find.invalidate(id);
                if unchanged {
                    self.typed_left(self.active.number, omarchycode::typed::End::Sent);
                    self.active.draft.clear();
                }
                self.active.target.thread = Some(id);
                self.active.target.parent = None;
                self.follow(id, tx);
                self.persist();
                if waits {
                    self.dispatch(id);
                } else if attached && let Err(error) = self.save_workspace() {
                    self.note = Some(error.to_string());
                }
            }
            Err(error) => self.note = Some(error.to_string()),
        }
    }
}
