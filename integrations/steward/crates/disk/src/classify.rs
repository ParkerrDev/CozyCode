//! What a folder is, and whether its space can be had back, from its name.
//!
//! Ported from disktree's `disktree-core/src/classify.rs` (MIT, Tobi Lütke) at
//! commit be79d03b: the two lookups `category_of_name` and `reclaim_of`, with
//! their names and their lists unchanged, so a report here puts a folder in the
//! same category the disktree app colours it. The crate itself is not a
//! dependency: it brings chrono, which `cargo deny` refuses as unmaintained.

use serde::{Deserialize, Serialize};

/// A kind of data, as disktree colours it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Category {
    /// Source code and checkouts.
    Code,
    /// Space agents write into: worktrees, sandboxes, experiments.
    AgentScratch,
    /// Compilers, package managers and their installs.
    Toolchain,
    /// Folders a sync client owns.
    Synced,
    /// Version-control object stores.
    Git,
    /// Pictures, music, video, games and models.
    Media,
    /// Documents, downloads and the desktop.
    Documents,
    /// Caches and other regenerable state.
    Cache,
    /// Nothing recognisable.
    #[default]
    Other,
}

/// Why a folder's space can be had back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reclaim {
    /// A cache: whatever wrote it will write it again.
    Regenerable,
    /// A sync client's old versions of files.
    SyncHistory,
    /// A package manager's content store.
    PackageStore,
    /// Compiler or bundler output beside its sources.
    BuildOutput,
    /// Installed dependencies beside their manifest.
    Reinstallable,
    /// Container or sandbox image layers.
    SandboxLayers,
    /// Sandbox or VM snapshots.
    Snapshots,
    /// Already deleted, still on disk.
    Trash,
    /// Scratch space meant to be thrown away.
    Temporary,
}

/// The category a folder's name announces on its own, if any.
#[must_use]
pub fn category_of_name(name: &str) -> Option<Category> {
    let lower = name.to_ascii_lowercase();
    if lower.starts_with("onedrive - ") || lower.starts_with("dropbox (") {
        return Some(Category::Synced);
    }
    let category = match lower.as_str() {
        "src" | "code" | "projects" | "repos" | "dev" | "work" | "workspace" | "workspaces"
        | "github.com" | "gitlab.com" | "sites" | "development" => Category::Code,
        ".codex" | ".claude" | ".herdr" | ".pi" | ".cursor" | ".aider" | ".gemini"
        | ".continue" | ".windsurf" | ".microsandbox" | ".omp" | ".agents" | ".openai"
        | "tries" | "worktrees" | "experiments" | "scratch" | "playground" => {
            Category::AgentScratch
        }
        ".cargo" | ".rustup" | ".local" | ".npm" | ".pnpm-store" | "pnpm" | ".bun" | ".deno"
        | "go" | ".gradle" | ".m2" | ".platformio" | "mise" | ".mise" | ".pyenv" | ".nvm"
        | ".gem" | "gem" | ".rbenv" | ".espressif" | ".arduino15" | ".config" | ".vscode"
        | ".zig" | ".rye" | ".conda" | "anaconda3" | "miniconda3" | ".opam" | ".ghcup"
        | ".stack" | ".julia" | ".dotnet" | ".android" | ".sdkman" | ".volta" | ".yarn"
        | ".java" | ".nuget" | "xcode" | "coresimulator" => Category::Toolchain,
        "sync" | "dropbox" | "nextcloud" | "google drive" | "onedrive" | "pclouddrive" | "mega"
        | ".stversions" | "mobile documents" | "cloudstorage" | "iclouddrive" => Category::Synced,
        ".git" => Category::Git,
        "pictures" | "photos" | "music" | "videos" | "movies" | "steam" | "steamlibrary"
        | "steamapps" | "emulation" | "models" | ".ollama" | ".lmstudio" | "games"
        | "wineprefix" => Category::Media,
        "documents" | "desktop" | "downloads" | "books" | "notes" | "obsidian" | "public"
        | "templates" => Category::Documents,
        ".cache"
        | "cache"
        | "caches"
        | ".ccache"
        | ".sccache"
        | "_cacache"
        | "__pycache__"
        | "node_modules"
        | "trash"
        | ".trash"
        | "tmp"
        | ".tmp"
        | "deriveddata"
        | "ios devicesupport"
        | "watchos devicesupport"
        | "temp"
        | "$recycle.bin"
        | "npm-cache"
        | "v3-cache"
        | "inetcache"
        | "d3dscache"
        | "dxcache"
        | "glcache"
        | "crashdumps" => Category::Cache,
        _ => return None,
    };
    Some(category)
}

/// Whether a folder's space can be had back, judged from its name, the
/// category of the folder holding it, and its siblings' names.
#[must_use]
pub fn reclaim_of(
    name: &str,
    parent: Category,
    has_sibling: impl Fn(&str) -> bool,
) -> Option<Reclaim> {
    let lower = name.to_ascii_lowercase();
    let reclaim = match lower.as_str() {
        ".cache"
        | "cache"
        | "caches"
        | ".ccache"
        | ".sccache"
        | "_cacache"
        | "npm-cache"
        | "v3-cache"
        | "inetcache"
        | "d3dscache"
        | "dxcache"
        | "glcache"
        | "ios devicesupport"
        | "watchos devicesupport" => Reclaim::Regenerable,
        ".stversions" => Reclaim::SyncHistory,
        ".pnpm-store" | "pnpm" => Reclaim::PackageStore,
        "__pycache__" | ".pytest_cache" | ".mypy_cache" | ".ruff_cache" | ".next" | ".turbo"
        | ".parcel-cache" | "deriveddata" => Reclaim::BuildOutput,
        "logs" if has_sibling("Application Support") => Reclaim::Temporary,
        "target" if has_sibling("Cargo.toml") => Reclaim::BuildOutput,
        "node_modules" if has_sibling("package.json") => Reclaim::Reinstallable,
        "layers" if parent == Category::AgentScratch => Reclaim::SandboxLayers,
        "snapshots" if parent == Category::AgentScratch => Reclaim::Snapshots,
        "trash" | ".trash" | "$recycle.bin" => Reclaim::Trash,
        "tmp" | ".tmp" | "temp" | "crashdumps" => Reclaim::Temporary,
        _ => return None,
    };
    Some(reclaim)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_announce_their_category_whatever_their_case() {
        assert_eq!(category_of_name("Downloads"), Some(Category::Documents));
        assert_eq!(category_of_name(".git"), Some(Category::Git));
        assert_eq!(
            category_of_name("OneDrive - Contoso"),
            Some(Category::Synced)
        );
        assert_eq!(category_of_name("holiday"), None);
    }

    #[test]
    fn a_target_folder_is_build_output_only_beside_a_manifest() {
        let beside = |wanted: &str| wanted == "Cargo.toml";
        assert_eq!(
            reclaim_of("target", Category::Code, beside),
            Some(Reclaim::BuildOutput)
        );
        assert_eq!(reclaim_of("target", Category::Code, |_| false), None);
        assert_eq!(
            reclaim_of("layers", Category::AgentScratch, |_| false),
            Some(Reclaim::SandboxLayers)
        );
    }
}
