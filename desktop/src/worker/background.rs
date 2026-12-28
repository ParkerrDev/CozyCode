//! A desktop turn owns its provider until it settles. Windows only subscribe.
//! The initial request goes over an inherited socket, never argv or disk.
//! The private reconnect socket can only replay an existing turn.
pub(crate) mod upgrade;
use super::{Event, Inbox, Job, Submission, Worker};
use crate::{
    Studio,
    work::{Live, Part, Update},
};
use anyhow::{Result, ensure};
use omarchycode::{Permission, Store};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    os::{
        fd::AsFd,
        unix::{
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

const TICK: Duration = Duration::from_millis(100);
const LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Start {
    home: PathBuf,
    // Installed workers can serve older windows that do not decode meter updates.
    #[serde(default)]
    stream_context: bool,
    slot: u8,
    id: i64,
    input: Submission,
    // Deliberately skipped by the workspace serializer.
    target: Option<Box<omarchycode::DeliveryTarget>>,
}

#[derive(Serialize, Deserialize)]
enum Frame {
    Joined {
        input: Box<Submission>,
        #[serde(default)]
        target: Option<Box<omarchycode::DeliveryTarget>>,
        seconds: u64,
        turn: Option<String>,
        permission: Option<Permission>,
    },
    Stream(Update),
    Ask(Option<Permission>),
    Done(Option<String>),
}

fn send(socket: &mut UnixStream, frame: &impl Serialize) -> Result<()> {
    let mut bytes = serde_json::to_vec(frame)?;
    bytes.push(b'\n');
    ensure!(
        u64::try_from(bytes.len())? <= LIMIT,
        "Agent message too large"
    );
    socket.write_all(&bytes)?;
    Ok(())
}

// Leave room for one day of idle ticks plus the maximum reply broken
// down to individual bytes, tool events and progress reports.
const MAX_EVENTS: usize = 8 * 1024 * 1024;

// Unix socket names have a short platform limit. An alias only needs to
// exist during bind or connect, including for deep custom workspace paths.
fn endpoint<T>(dir: &Path, open: impl FnOnce(PathBuf) -> io::Result<T>) -> io::Result<T> {
    if dir.as_os_str().len() < 100 {
        return open(dir.join("s"));
    }
    let short = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")?;
    let link = short.path().join("r");
    std::os::unix::fs::symlink(dir, &link)?;
    open(link.join("s"))
}

fn socket_dir(store: &Store, slot: u8) -> PathBuf {
    store.directory().join(format!("runs-{slot}"))
}

/// The new process has no window and exits with this one turn.
pub(crate) fn serve() -> Result<()> {
    let fd = io::stdin().as_fd().try_clone_to_owned()?;
    let socket = UnixStream::from(fd);
    let mut line = Vec::new();
    BufReader::new(&socket)
        .take(LIMIT)
        .read_until(b'\n', &mut line)?;
    ensure!(line.last() == Some(&b'\n'), "Incomplete agent request");
    let mut start: Start = serde_json::from_slice(&line)?;
    start.input.first_target = start.target.take();
    let store = Store::at(&start.home)?;
    omarchycode::manifest::load(store.directory());
    let root = socket_dir(&store, start.slot);
    fs::create_dir_all(&root)?;
    let dir = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .prefix(&format!("{}-", start.id))
        .tempdir_in(root)?;
    let listener = endpoint(dir.path(), UnixListener::bind)?;
    listener.set_nonblocking(true)?;
    socket.set_write_timeout(Some(Duration::from_secs(3)))?;
    let (out, events) = mpsc::sync_channel(64);
    let id = start.id;
    let input = start.input;
    thread::scope(|scope| {
        scope.spawn(|| {
            run(&store, id, &input, &out, start.stream_context);
            drop(out);
        });
        let mut broadcast = Broadcast {
            socket: Some(socket),
            live: Live::new(),
            permission: None,
        };
        broadcast.follow(&listener, &input, &events);
        drop(events);
    });
    Ok(())
}

fn run(
    store: &Store,
    id: i64,
    input: &Submission,
    out: &mpsc::SyncSender<Frame>,
    stream_context: bool,
) {
    let cancel = AtomicBool::new(false);
    let started = |turn| {
        let _ = out.send(Frame::Stream(Update::Start(turn)));
    };
    let emit = |chunk: omarchycode::Output<'_>| {
        if !stream_context && matches!(chunk, omarchycode::Output::Meter(_)) {
            return;
        }
        let frame = match Update::event(id, chunk) {
            Some(Event::Stream(_, update)) => Frame::Stream(update),
            Some(Event::Permission(_, request)) => Frame::Ask(request),
            _ => return,
        };
        let _ = out.send(frame);
    };
    let result = input.provide(store, id, &cancel, (started, emit));
    let _ = out.send(Frame::Done(result.err().map(|e| e.to_string())));
}

struct Broadcast {
    socket: Option<UnixStream>,
    live: Live,
    permission: Option<Permission>,
}

impl Broadcast {
    fn follow(
        &mut self,
        listener: &UnixListener,
        input: &Submission,
        events: &mpsc::Receiver<Frame>,
    ) {
        for _ in 0..MAX_EVENTS {
            if let Ok((mut socket, _)) = listener.accept()
                && self.replay(&mut socket, input).is_ok()
            {
                self.socket = Some(socket);
            }
            let frame = match events.recv_timeout(TICK) {
                Ok(frame) => frame,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
            if let Some(socket) = &mut self.socket
                && send(socket, &frame).is_err()
            {
                self.socket = None;
            }
            match frame {
                Frame::Stream(update) => {
                    self.live.apply(update);
                }
                Frame::Ask(ask) => self.permission = ask,
                Frame::Done(_) | Frame::Joined { .. } => break,
            }
        }
    }

    fn replay(&self, socket: &mut UnixStream, input: &Submission) -> Result<()> {
        socket.set_write_timeout(Some(Duration::from_secs(3)))?;
        send(
            socket,
            &Frame::Joined {
                input: Box::new(input.clone()),
                target: input.first_target.clone(),
                seconds: self.live.seconds(),
                turn: self.live.turn.clone(),
                permission: self.permission.clone(),
            },
        )?;
        let mut emit = |update| send(socket, &Frame::Stream(update));
        if let Some(limit) = self.live.window {
            emit(Update::Window(limit))?;
        }
        if let Some(used) = self.live.context {
            emit(Update::Context(used))?;
        }
        for part in self.live.parts() {
            match part {
                Part::Said(words) => {
                    emit(Update::NextMessage)?;
                    emit(Update::Text(words.clone()))?;
                }
                Part::Calls(calls) => {
                    for tool in calls {
                        emit(Update::Tool(tool.clone()))?;
                    }
                }
            }
        }
        if self.live.between_messages() {
            emit(Update::NextMessage)?;
        }
        if let Some(note) = &self.live.recent {
            emit(Update::Progress(note.clone()))?;
        }
        Ok(())
    }
}

fn program() -> Result<Command> {
    // Linux keeps the executable available here even during replacement.
    let mut cmd = Command::new(if cfg!(target_os = "linux") {
        PathBuf::from("/proc/self/exe")
    } else {
        std::env::current_exe()?
    });
    #[cfg(not(test))]
    cmd.arg("--agent-turn");
    #[cfg(test)]
    cmd.args(["--exact", "worker::background::agent_process", "--ignored"]);
    Ok(cmd)
}

#[cfg(test)]
#[test]
#[ignore = "spawned by the desktop's turn launcher with a private socket"]
fn agent_process() -> Result<()> {
    serve()
}

pub(super) struct Client {
    pub store: Store,
    pub id: i64,
    pub inbox: Inbox,
    pub cancel: Arc<AtomicBool>,
    pub leave: Arc<AtomicBool>,
}

impl Client {
    pub(super) fn launch(&self, slot: u8, mut input: Submission) {
        let id = self.id;
        let connect = || -> Result<()> {
            let (mut socket, mut process) = upgrade::connect(self.store.directory())?;
            let target = input.first_target.take();
            let request = Start {
                home: self.store.directory().to_owned(),
                stream_context: true,
                slot,
                id,
                input,
                target,
            };
            let result = send(&mut socket, &request).and_then(move |()| self.listen(socket));
            let _ = process.wait();
            result
        };
        if let Err(error) = connect() {
            self.inbox.send(Event::Finished(
                id,
                Some(format!("Could not run the agent. {error}")),
            ));
        }
    }

    fn listen(&self, socket: UnixStream) -> Result<()> {
        let Self {
            store,
            id,
            inbox,
            cancel,
            leave,
        } = self;
        let id = *id;
        socket.set_read_timeout(Some(TICK))?;
        let mut reader = BufReader::new(socket);
        let mut line = Vec::new();
        let mut turn: Option<String> = None;
        let mut stopped = false;
        for _ in 0..MAX_EVENTS {
            if !stopped
                && cancel.load(Ordering::Acquire)
                && let Some(ref key) = turn
            {
                stopped = store.stop_turn(id, key, omarchycode::Origin::Local).is_ok();
            }
            if leave.load(Ordering::Acquire) && (!cancel.load(Ordering::Acquire) || stopped) {
                return Ok(());
            }
            let room = LIMIT.saturating_sub(u64::try_from(line.len())?);
            match reader.by_ref().take(room).read_until(b'\n', &mut line) {
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(e) => return Err(e.into()),
                Ok(0) => anyhow::bail!("Lost the connection to the running agent."),
                Ok(_) => (),
            }
            let mut frame: Frame = serde_json::from_slice(&line)?;
            frame.check_ticket(store, id);
            line.clear();
            let Some(event) = frame.event(id, inbox, &mut turn) else {
                return Ok(());
            };
            if !inbox.send(event) {
                return Ok(());
            }
        }
        Ok(())
    }
}
impl Frame {
    // A reconnect can race an answer, expiry or access change. The socket
    // snapshot may be older than the current turn's pending ticket.
    fn check_ticket(&mut self, store: &Store, id: i64) {
        let (Self::Joined { permission, .. } | Self::Ask(permission)) = self else {
            return;
        };
        if let Some(shown) = permission
            && let Ok(current) = store.permission(id)
            && current.is_none_or(|asked| asked.ticket != shown.ticket)
        {
            *permission = None;
        }
    }

    fn event(self, id: i64, inbox: &Inbox, turn: &mut Option<String>) -> Option<Event> {
        Some(match self {
            Frame::Joined {
                mut input,
                target,
                seconds,
                turn: saved,
                permission,
            } => {
                input.first_target = target;
                turn.clone_from(&saved);
                Event::Then(
                    false,
                    Box::new(move |s, _| {
                        if let Some(job) = s.jobs.get_mut(&id) {
                            job.input = *input;
                            job.live.turn = saved;
                            job.live.restore_time(seconds);
                            job.permission = permission;
                            s.recover_queue(id);
                        }
                    }),
                )
            }
            Frame::Stream(update) => {
                if let Update::Start(key) = &update {
                    *turn = Some(key.clone());
                }
                Event::Stream(id, update)
            }
            Frame::Ask(ask) => Event::Permission(id, ask),
            Frame::Done(error) => {
                inbox.send(Event::Finished(id, error));
                return None;
            }
        })
    }
}

impl Worker {
    fn reconnect(&self, id: i64, socket: UnixStream) -> io::Result<Job> {
        let store = self.store.clone();
        let inbox = self.inbox.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let leave = Arc::new(AtomicBool::new(false));
        let client = Client {
            store,
            id,
            inbox,
            cancel: cancel.clone(),
            leave: leave.clone(),
        };
        let handle = thread::Builder::new()
            .name(format!("follow-{id}"))
            .spawn(move || {
                if let Err(error) = client.listen(socket) {
                    client.inbox.send(Event::Then(
                        false,
                        Box::new(move |s, _| {
                            s.disconnected_agent(id);
                            s.note = Some(error.to_string());
                            s.refresh();
                        }),
                    ));
                }
            })?;
        Ok(Job {
            independent: true,
            gate: None,
            cancel,
            leave,
            handle,
            permission: None,
            live: Live::new(),
            input: Submission::plain(String::new(), crate::guests::nowhere()),
        })
    }
}

impl Studio {
    pub(crate) fn connect_agents(&mut self) {
        let (Some(worker), Some(session)) = (&mut self.worker, &self.session) else {
            return;
        };
        worker.slot = Some(session.slot);
        let dirs = fs::read_dir(socket_dir(&worker.store, session.slot));
        for entry in dirs.into_iter().flatten().take(4096).flatten() {
            if self.jobs.len() >= 16 {
                break;
            }
            let name = entry.file_name();
            let Some(id) = name
                .to_str()
                .and_then(|s| s.split_once('-')?.0.parse::<i64>().ok())
            else {
                continue;
            };
            if self.jobs.contains_key(&id) || !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let Ok(socket) = endpoint(&entry.path(), UnixStream::connect) else {
                continue;
            };
            match worker.reconnect(id, socket) {
                Ok(job) => {
                    self.jobs.insert(id, job);
                }
                Err(e) => self.note = Some(format!("Could not reconnect to thread {id}. {e}")),
            }
        }
        self.recover_queues();
    }
}
