//! What each MCP server's tool definitions cost: asked of the server itself
//! with `tools/list`, at most once a day, and kept in steward's data folder.
//!
//! Each stdio server is started the way the first agent that declares it
//! would start it (its command, arguments and environment), in its own
//! process group, told `initialize`, asked `tools/list` (every page), and
//! stopped, all within a timeout. Only each tool's name and the length of
//! its definition are kept; the environment is handed to the server and
//! never written anywhere, and nothing the server prints on its error stream
//! is read. Remote servers are not asked: what the harnesses' transcripts
//! say of them stands in.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use skills::mcp::Launch;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read as _, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// The cache's file in the data folder.
pub const CACHE_FILE: &str = "mcp-tools-v1.json";
/// How long one server has to answer.
pub const TIMEOUT: Duration = Duration::from_secs(20);
/// How old an answer may be before the server is asked again.
pub const MAX_AGE: i64 = 86_400;
/// The most servers asked at once.
const PARALLEL: usize = 8;
/// The most pages of `tools/list` followed.
const MAX_PAGES: u64 = 20;
/// The most tools kept for one server.
const MAX_TOOLS: usize = 2_000;
/// The longest line read from a server.
const MAX_LINE: u64 = 32 * 1024 * 1024;

/// One tool: its name and the length of its definition as JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolDef {
    pub name: String,
    pub chars: u64,
}

/// What one server said, and when.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Listed {
    pub fetched_at: i64,
    pub tools: Vec<ToolDef>,
    pub error: Option<String>,
}

/// Every server's answer, by name.
pub type Cache = BTreeMap<String, Listed>;

/// The cache in `data_dir`.
#[must_use]
pub fn load(data_dir: &Path) -> Cache {
    sessions::util::read_capped(&data_dir.join(CACHE_FILE), 64 * 1024 * 1024)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save(data_dir: &Path, cache: &Cache) -> std::io::Result<()> {
    std::fs::create_dir_all(data_dir)?;
    let file = data_dir.join(CACHE_FILE);
    let partial = file.with_extension("json.partial");
    std::fs::write(
        &partial,
        serde_json::to_string(cache).map_err(std::io::Error::other)?,
    )?;
    std::fs::rename(&partial, &file)
}

/// The cache, with every server whose answer is missing or a day old asked
/// again, and saved, and the error if it could not be saved. Servers no
/// agent declares any more are dropped.
#[must_use]
pub fn refresh(
    data_dir: &Path,
    launches: &[Launch],
    home: &Path,
    now: i64,
) -> (Cache, Option<std::io::Error>) {
    let mut cache = load(data_dir);
    cache.retain(|name, _| launches.iter().any(|launch| &launch.name == name));
    let stale: Vec<&Launch> = launches
        .iter()
        .filter(|launch| {
            cache
                .get(&launch.name)
                .is_none_or(|listed| now.saturating_sub(listed.fetched_at) >= MAX_AGE)
        })
        .collect();
    if stale.is_empty() {
        return (cache, None);
    }
    for chunk in stale.chunks(PARALLEL) {
        let answers: Vec<(String, Listed)> = std::thread::scope(|scope| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|launch| scope.spawn(move || (launch.name.clone(), ask(launch, home, now))))
                .collect();
            handles.into_iter().filter_map(|h| h.join().ok()).collect()
        });
        cache.extend(answers);
    }
    let error = save(data_dir, &cache).err();
    (cache, error)
}

/// Asks one server for its tools.
fn ask(launch: &Launch, home: &Path, now: i64) -> Listed {
    match list(launch, home) {
        Ok(tools) => Listed {
            fetched_at: now,
            tools,
            error: None,
        },
        Err(why) => Listed {
            fetched_at: now,
            tools: Vec::new(),
            error: Some(why),
        },
    }
}

fn start(launch: &Launch, home: &Path) -> Result<Child, String> {
    use std::os::unix::process::CommandExt as _;
    let mut command = Command::new(&launch.program);
    command
        .args(&launch.args)
        .envs(launch.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .current_dir(home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    command
        .spawn()
        .map_err(|error| format!("could not start: {}", error.kind()))
}

/// Stops the server and everything it started.
fn stop(mut child: Child) {
    if let Ok(pid) = i32::try_from(child.id())
        && let Some(group) = rustix::process::Pid::from_raw(pid)
    {
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Lines from the server's output, on a thread of their own so a silent
/// server can be timed out.
fn reader(child: &mut Child) -> Result<mpsc::Receiver<String>, String> {
    let out = child.stdout.take().ok_or("no output")?;
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut lines = BufReader::new(out);
        for _ in 0..1_000_000 {
            let mut line = Vec::new();
            let Ok(read) = lines.by_ref().take(MAX_LINE).read_until(b'\n', &mut line) else {
                break;
            };
            if read == 0
                || send
                    .send(String::from_utf8_lossy(&line).into_owned())
                    .is_err()
            {
                break;
            }
        }
    });
    Ok(receive)
}

/// Every tool the server lists.
fn list(launch: &Launch, home: &Path) -> Result<Vec<ToolDef>, String> {
    let mut child = start(launch, home)?;
    let result = talk(&mut child);
    stop(child);
    result
}

fn talk(child: &mut Child) -> Result<Vec<ToolDef>, String> {
    let deadline = Instant::now().checked_add(TIMEOUT).ok_or("no deadline")?;
    let lines = reader(child)?;
    let mut input = child.stdin.take().ok_or("no input")?;
    let mut send = |message: &Value| -> Result<(), String> {
        writeln!(input, "{message}").map_err(|_| "it stopped reading".to_owned())
    };
    send(
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "steward", "version": env!("CARGO_PKG_VERSION")},
        }}),
    )?;
    answer(&lines, 1, deadline)?;
    send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
    let mut tools = Vec::new();
    let mut cursor: Option<String> = None;
    for page in 0..MAX_PAGES {
        let id = page.saturating_add(2);
        let params = cursor
            .as_ref()
            .map_or_else(|| json!({}), |c| json!({"cursor": c}));
        send(&json!({"jsonrpc": "2.0", "id": id, "method": "tools/list", "params": params}))?;
        let result = answer(&lines, id, deadline)?;
        let listed = result.get("tools").and_then(Value::as_array);
        for tool in listed.into_iter().flatten().take(MAX_TOOLS) {
            if let Some(name) = tool.get("name").and_then(Value::as_str) {
                let chars = u64::try_from(tool.to_string().len()).unwrap_or(u64::MAX);
                tools.push(ToolDef {
                    name: name.chars().take(200).collect(),
                    chars,
                });
            }
        }
        cursor = result
            .get("nextCursor")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if cursor.is_none() || tools.len() >= MAX_TOOLS {
            break;
        }
    }
    Ok(tools)
}

/// The result of request `id`, skipping anything else the server says.
fn answer(lines: &mpsc::Receiver<String>, id: u64, deadline: Instant) -> Result<Value, String> {
    for _ in 0..100_000 {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let line = match lines.recv_timeout(left) {
            Ok(line) => line,
            Err(mpsc::RecvTimeoutError::Timeout) => break,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("it stopped before answering".into());
            }
        };
        let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if message.get("id").and_then(Value::as_u64) != Some(id) {
            continue;
        }
        if let Some(error) = message.get("error") {
            let text = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("an error");
            return Err(format!(
                "it answered with an error: {}",
                text.chars().take(200).collect::<String>()
            ));
        }
        return Ok(message.get("result").cloned().unwrap_or(Value::Null));
    }
    Err(format!("no answer within {} seconds", TIMEOUT.as_secs()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_is_asked_for_its_tools_and_a_dead_one_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("server.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\nread a\necho 'log line'\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}'\nread b\nread c\necho '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"tools\":[{\"name\":\"one\",\"description\":\"d\"}]}}'\nread d\n",
        )
        .unwrap();
        let launch = Launch {
            name: "fake".into(),
            agent: skills::Agent::Claude,
            program: "/bin/sh".into(),
            args: vec![script.display().to_string()],
            env: vec![("SECRET".into(), "VALUE".into())],
        };
        let missing = Launch {
            name: "gone".into(),
            program: "/nonexistent/server".into(),
            args: Vec::new(),
            ..launch.clone()
        };
        let (cache, error) = refresh(dir.path(), &[launch, missing], dir.path(), 1_000);
        assert!(error.is_none());
        let fake = &cache["fake"];
        assert_eq!(fake.tools.len(), 1);
        assert_eq!(fake.tools[0].name, "one");
        assert!(
            cache["gone"]
                .error
                .as_deref()
                .unwrap()
                .starts_with("could not start")
        );
        let saved = std::fs::read_to_string(dir.path().join(CACHE_FILE)).unwrap();
        assert!(!saved.contains("VALUE"));
    }
}
