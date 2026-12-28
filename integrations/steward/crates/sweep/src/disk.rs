//! The modules that look at the person's own folders: caches, the Trash,
//! broken launchers and large files.

use crate::catalog::Mode;
use crate::config::SweepConfig;
use crate::host::{System, is_executable};
use crate::scanner::{Draft, protected_cache_name};
use reclaim::{Action, Context, Item};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// Cache folders a more specific module claims, so the user-cache module
/// never counts them twice.
pub const DEV_CACHE_NAMES: [&str; 18] = [
    "pip",
    "uv",
    "pypoetry",
    "go-build",
    "gopls",
    "goimports",
    "pnpm",
    "yarn",
    "node-gyp",
    "composer",
    "deno",
    ".bun",
    "mise",
    "typescript",
    "ccache",
    "sccache",
    "zig",
    "bazel",
];
/// The AUR helpers' build caches.
pub const AUR_CACHE_NAMES: [&str; 2] = ["yay", "paru"];
/// Large assets tools can fetch again.
pub const ASSET_CACHE_NAMES: [&str; 14] = [
    "huggingface",
    "ms-playwright",
    "ms-playwright-mcp",
    "ms-playwright-go",
    "puppeteer",
    "Cypress",
    "electron",
    "electron-builder",
    "argos-translate",
    "lm-studio",
    "lm-studio-updater",
    "chrome-devtools-mcp",
    "torch",
    "whisper",
];

/// The most entries of one folder that are looked at.
const MAX_ENTRIES: usize = 4096;
/// The most entries the large-file walk visits.
pub const MAX_WALK: usize = 1_000_000;
/// The deepest the large-file walk goes.
const MAX_DEPTH: usize = 32;
/// The most large files offered.
pub const MAX_LARGE_FILES: usize = 500;

fn claimed(name: &str) -> bool {
    DEV_CACHE_NAMES.contains(&name)
        || AUR_CACHE_NAMES.contains(&name)
        || ASSET_CACHE_NAMES.contains(&name)
}

/// A folder's entries, sorted by name, at most [`MAX_ENTRIES`] of them.
fn entries(folder: &Path) -> std::io::Result<Vec<std::fs::DirEntry>> {
    let mut found: Vec<std::fs::DirEntry> = std::fs::read_dir(folder)?
        .take(MAX_ENTRIES)
        .flatten()
        .collect();
    found.sort_by_key(std::fs::DirEntry::file_name);
    Ok(found)
}

/// Whether `path` is a folder and not a link to one.
fn plain_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

fn label_in_home(context: &Context, path: &Path) -> String {
    path.strip_prefix(&context.home)
        .unwrap_or(path)
        .display()
        .to_string()
}

/// Every folder in the cache folder that no other module claims and no rule
/// protects, each emptied.
pub(crate) fn user_cache(context: &Context, draft: &mut Draft) {
    let found = match entries(&context.cache_home) {
        Ok(found) => found,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            draft.notes.push(format!(
                "{} could not be read: {error}",
                context.cache_home.display()
            ));
            return;
        }
    };
    for entry in found {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if protected_cache_name(&name) {
            draft.refuse(
                &path,
                "Omarchy's, the shell's, or a backup somebody kept: never touched",
            );
            continue;
        }
        if claimed(&name) || !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        draft.offer_path(context, &path, &name, Mode::Contents);
    }
}

/// Package managers' and toolchains' caches.
pub(crate) fn dev_cache(context: &Context, draft: &mut Draft) {
    let home = &context.home;
    let mut paths: Vec<PathBuf> = DEV_CACHE_NAMES
        .iter()
        .map(|name| context.cache_home.join(name))
        .collect();
    paths.extend(
        [
            ".npm/_cacache",
            ".bun/install/cache",
            ".cargo/registry/cache",
            ".cargo/registry/src",
            ".cargo/git/checkouts",
            ".gradle/caches",
        ]
        .iter()
        .map(|rest| home.join(rest)),
    );
    paths.push(context.data_home.join("pnpm/store"));
    for path in paths.iter().filter(|path| plain_dir(path)) {
        draft.offer_path(context, path, &label_in_home(context, path), Mode::Contents);
    }
}

/// yay's and paru's clone and build folders.
pub(crate) fn aur_cache(context: &Context, draft: &mut Draft) {
    for name in AUR_CACHE_NAMES {
        let path = context.cache_home.join(name);
        if plain_dir(&path) {
            draft.offer_path(context, &path, name, Mode::Contents);
        }
    }
}

/// Models, browsers and binaries tools fetch again.
pub(crate) fn downloaded_assets(context: &Context, draft: &mut Draft) {
    for name in ASSET_CACHE_NAMES {
        let path = context.cache_home.join(name);
        if plain_dir(&path) {
            draft.offer_path(context, &path, name, Mode::Contents);
        }
    }
    if !draft.items.is_empty() {
        draft.confidence = Some(reclaim::Confidence::Medium);
    }
}

/// The home Trash, and the `.Trash-<uid>` folders at the top of mounted
/// drives. A drive's trash is offered only when the guard has the drive as a
/// root; otherwise it is refused, with why.
pub(crate) fn trash(context: &Context, system: &System, draft: &mut Draft) {
    let home_trash = context.trash();
    for sub in ["files", "info", "expunged"] {
        let path = home_trash.join(sub);
        if plain_dir(&path) {
            draft.offer_path(context, &path, &format!("Trash ({sub})"), Mode::Contents);
        }
    }
    let trash_name = format!(".Trash-{}", system.uid);
    for parent in system.mount_parents.iter().take(8) {
        let Ok(drives) = entries(parent) else {
            continue;
        };
        for drive in drives.iter().take(64) {
            let drive_trash = drive.path().join(&trash_name);
            if !plain_dir(&drive_trash) {
                continue;
            }
            let name = drive.file_name().to_string_lossy().into_owned();
            for sub in ["files", "info", "expunged"] {
                let path = drive_trash.join(sub);
                if plain_dir(&path) {
                    draft.offer_path(
                        context,
                        &path,
                        &format!("{name} trash ({sub})"),
                        Mode::Contents,
                    );
                }
            }
        }
    }
    draft.evidence.push(reclaim::Evidence::fact(
        "What is emptied from the Trash cannot be put back",
    ));
}

/// Launchers and autostart entries whose program is not installed.
pub(crate) fn broken_entries(context: &Context, system: &System, draft: &mut Draft) {
    let folders = [
        context.data_home.join("applications"),
        context.config_home.join("autostart"),
    ];
    for folder in &folders {
        let Ok(found) = entries(folder) else {
            continue;
        };
        for entry in found {
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "desktop") {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let Some(program) = read_small(&path)
                .as_deref()
                .and_then(crate::parse::desktop_program)
            else {
                continue;
            };
            let present = if program.starts_with('/') {
                is_executable(Path::new(&program))
            } else {
                system.host.find(&program).is_some()
            };
            if present {
                continue;
            }
            offer_file(context, draft, &path, &meta, &program);
        }
    }
}

fn offer_file(
    context: &Context,
    draft: &mut Draft,
    path: &Path,
    meta: &std::fs::Metadata,
    program: &str,
) {
    if let Err(refusal) = context.guard.allows_name(path) {
        draft.refuse(path, refusal.to_string());
        return;
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    draft.items.push(Item {
        key: path.display().to_string(),
        label: format!("{name} runs {program}, which is not installed"),
        bytes: meta.len(),
        modified: Some(meta.mtime()),
        action: Action::Trash {
            path: path.to_path_buf(),
        },
    });
}

fn read_small(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(256 * 1024)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

/// Files over the threshold in the home folder's visible folders, never
/// inside a hidden top-level folder, `node_modules` or `.git`, and never on
/// another filesystem. Review only: each goes to the Trash on its own.
pub(crate) fn large_files(context: &Context, config: &SweepConfig, draft: &mut Draft) {
    let minimum = config.large_file_min_bytes();
    let Ok(top) = std::fs::symlink_metadata(&context.home) else {
        return;
    };
    let mut found: Vec<(PathBuf, std::fs::Metadata)> = Vec::new();
    let mut pending = vec![(context.home.clone(), 0_usize)];
    let mut visited = 0_usize;
    for _ in 0..MAX_WALK {
        let Some((folder, depth)) = pending.pop() else {
            break;
        };
        let Ok(children) = std::fs::read_dir(&folder) else {
            continue;
        };
        for child in children.flatten() {
            visited = visited.saturating_add(1);
            if visited > MAX_WALK {
                draft.notes.push(format!(
                    "The home folder has more than {MAX_WALK} entries; large files past them were not looked for"
                ));
                pending.clear();
                break;
            }
            let name = child.file_name();
            let name = name.to_string_lossy();
            if (depth == 0 && name.starts_with('.')) || name == "node_modules" || name == ".git" {
                continue;
            }
            let Ok(meta) = child.metadata() else {
                continue;
            };
            if meta.dev() != top.dev() {
                continue;
            }
            if meta.is_dir() && depth < MAX_DEPTH {
                pending.push((child.path(), depth.saturating_add(1)));
            } else if meta.is_file() && meta.len() > minimum {
                found.push((child.path(), meta));
            }
        }
    }
    found.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));
    for (path, meta) in found.into_iter().take(MAX_LARGE_FILES) {
        offer_large(context, draft, &path, &meta);
    }
    draft.evidence.push(reclaim::Evidence::fact(
        "These are your own files and might be the only copy: look at each before it goes",
    ));
}

fn offer_large(context: &Context, draft: &mut Draft, path: &Path, meta: &std::fs::Metadata) {
    if let Err(refusal) = context.guard.allows_name(path) {
        draft.refuse(path, refusal.to_string());
        return;
    }
    draft.items.push(Item {
        key: path.display().to_string(),
        label: label_in_home(context, path),
        bytes: meta.blocks().saturating_mul(512),
        modified: Some(meta.mtime()),
        action: Action::Trash {
            path: path.to_path_buf(),
        },
    });
}
