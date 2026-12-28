//! Run the packaged Metal rules only with the matching worker set. An
//! unsupported host, missing worker or invalid response selects Rust.
use std::{
    env,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::OnceLock,
};

const REVISION: &str = include_str!("../kern/metal.rev");

/// A worker in the same installation as this process.
#[must_use]
pub fn worker(name: &str) -> Option<PathBuf> {
    static ROOT: OnceLock<Option<PathBuf>> = OnceLock::new();
    if !cfg!(all(target_os = "linux", target_arch = "x86_64"))
        || !matches!(name, "core" | "cozycode" | "models" | "cozycode-desktop")
    {
        return None;
    }
    let root = ROOT
        .get_or_init(|| {
            if env::var_os("COZYCODE_ENGINE").is_some_and(|v| v == "rust") {
                return None;
            }
            Some(crate::install_dir().ok()?.join("cozycode-metal"))
        })
        .as_ref()?;
    // An update can replace the workers while the desktop stays open.
    let path = root.join(name);
    if !path.is_file() || rustix::fs::access(&path, rustix::fs::Access::EXEC_OK).is_err() {
        return None;
    }
    let revision = std::fs::read_to_string(root.join("revision")).ok()?;
    (revision == REVISION).then_some(path)
}

// The native batch reader consumes the whole input before writing one
// length-prefixed result. Bound both directions and close stdin before waiting.
fn evaluate(rule: &str, input: &[u8]) -> Option<Vec<u8>> {
    let exe = worker("core")?;
    let size = u32::try_from(input.len()).ok().filter(|n| *n <= 131_072)?;
    let mut child = Command::new("/usr/bin/timeout")
        .args(["-k", "1", "1"])
        .arg(exe)
        .arg(rule)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let sent = child.stdin.take().is_some_and(|mut stream| {
        stream
            .write_all(&size.to_le_bytes())
            .and_then(|()| stream.write_all(input))
            .is_ok()
    });
    let result = child.wait_with_output().ok()?;
    if !sent || !result.status.success() {
        return None;
    }
    let (head, body) = result.stdout.split_first_chunk::<4>()?;
    let len = usize::try_from(u32::from_le_bytes(*head)).ok()?;
    (body.len() == len && len <= 8192).then(|| body.to_vec())
}

pub(crate) fn local_prompt(text: &str) -> Option<bool> {
    match evaluate("local_prompt", text.as_bytes())?.as_slice() {
        b"=yes" => Some(true),
        b"=no" => Some(false),
        _ => None,
    }
}

pub(crate) fn image_kind(data: &[u8]) -> Option<&'static str> {
    let header = data.get(..12).unwrap_or(data);
    let result = evaluate("image_type", header)?;
    let mime = result.strip_prefix(b"=")?;
    [
        "image/png",
        "image/jpeg",
        "image/webp",
        "image/gif",
        "image/heic",
        "image/heif",
        "image/avif",
    ]
    .into_iter()
    .find(|name| name.as_bytes() == mime)
}
