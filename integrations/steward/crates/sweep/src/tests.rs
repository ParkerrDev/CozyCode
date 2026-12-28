//! The scanners against a home folder made in a temporary directory, and a
//! machine whose commands print what the tests say.

use crate::host::fake::FakeHost;
use crate::{ModuleScanner, SweepConfig, System, scan_modules, scanners};
use reclaim::{Action, Context, Kind, Risk, Scanner};
use std::path::{Path, PathBuf};
use std::sync::Arc;

struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn path(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn file(&self, rest: &str, bytes: usize) -> PathBuf {
        let path = self.path().join(rest);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, vec![7_u8; bytes]).unwrap();
        path
    }

    fn context(&self) -> Context {
        std::fs::create_dir_all(self.path()).unwrap();
        let context = Context::under(&self.path(), 1_000).unwrap();
        let guard = crate::protect(context.guard.clone(), &context.cache_home);
        Context { guard, ..context }
    }

    fn system(&self, host: FakeHost) -> Arc<System> {
        let root = self.dir.path().join("root");
        std::fs::create_dir_all(root.join("coredump")).unwrap();
        Arc::new(System {
            host: Box::new(host),
            coredump_dir: root.join("coredump"),
            mount_parents: vec![root.join("media")],
            uid: 1000,
            package_lists: root.join("omarchy"),
        })
    }
}

fn scan(id: &str, home: &Home, host: FakeHost, config: SweepConfig) -> reclaim::Findings {
    let system = home.system(host);
    ModuleScanner::new(id, config, &system)
        .unwrap()
        .scan(&home.context())
}

fn keys(findings: &reclaim::Findings) -> Vec<String> {
    findings
        .candidates
        .iter()
        .flat_map(|candidate| &candidate.items)
        .map(|item| item.key.clone())
        .collect()
}

#[test]
fn user_caches_are_emptied_and_claimed_or_protected_ones_left_alone() {
    let home = Home::new();
    home.file(".cache/chromium/a", 9000);
    home.file(".cache/thumbnails/b", 5000);
    home.file(".cache/pip/c", 5000);
    home.file(".cache/omarchy/d", 5000);
    home.file(".cache/old.bak/e", 5000);
    home.file(".cache/loose-file", 5000);
    std::fs::create_dir_all(home.path().join(".cache/empty")).unwrap();
    let findings = scan(
        "user-cache",
        &home,
        FakeHost::default(),
        SweepConfig::default(),
    );
    let cache = home.path().join(".cache");
    assert_eq!(
        keys(&findings),
        [cache.join("chromium"), cache.join("thumbnails")].map(|path| path.display().to_string())
    );
    let candidate = &findings.candidates[0];
    assert_eq!(candidate.id, "sweep.user-cache:all");
    assert_eq!(candidate.source, "sweep.user-cache");
    assert_eq!(candidate.kind, Kind::Cache);
    assert_eq!(candidate.bytes, candidate.item_bytes());
    assert!(matches!(candidate.items[0].action, Action::EmptyDir { .. }));
    assert_eq!(findings.refused.len(), 2, "{:?}", findings.refused);
}

#[test]
fn a_scan_is_the_same_twice() {
    let home = Home::new();
    home.file(".cache/a/x", 4000);
    home.file(".cache/b/x", 4000);
    let once = scan(
        "user-cache",
        &home,
        FakeHost::default(),
        SweepConfig::default(),
    );
    let twice = scan(
        "user-cache",
        &home,
        FakeHost::default(),
        SweepConfig::default(),
    );
    assert_eq!(once.candidates, twice.candidates);
}

#[test]
fn developer_caches_assets_and_the_aur_cache_are_their_own_modules() {
    let home = Home::new();
    home.file(".cache/pip/x", 4000);
    home.file(".cargo/registry/cache/x", 4000);
    home.file(".cache/huggingface/model", 4000);
    home.file(".cache/yay/pkg/x", 4000);
    let dev = scan(
        "dev-cache",
        &home,
        FakeHost::default(),
        SweepConfig::default(),
    );
    assert_eq!(dev.candidates[0].items.len(), 2);
    assert!(
        dev.candidates[0]
            .items
            .iter()
            .all(|item| item.label.starts_with(".c"))
    );
    let assets = scan(
        "downloaded-assets",
        &home,
        FakeHost::default(),
        SweepConfig::default(),
    );
    assert_eq!(assets.candidates[0].risk, Risk::Medium);
    let no_helper = scan(
        "aur-cache",
        &home,
        FakeHost::default(),
        SweepConfig::default(),
    );
    assert_eq!(no_helper.candidates.len(), 0);
    assert!(no_helper.notes[0].contains("no AUR helper"));
    let aur = scan(
        "aur-cache",
        &home,
        FakeHost::default().with("yay"),
        SweepConfig::default(),
    );
    assert_eq!(aur.candidates[0].items.len(), 1);
}

#[test]
fn the_trash_and_a_drives_trash_outside_the_guard() {
    let home = Home::new();
    home.file(".local/share/Trash/files/old.txt", 3000);
    home.file(".local/share/Trash/info/old.txt.trashinfo", 100);
    let drive = home.dir.path().join("root/media/usb/.Trash-1000/files");
    std::fs::create_dir_all(&drive).unwrap();
    std::fs::write(drive.join("x"), vec![1_u8; 3000]).unwrap();
    let findings = scan("trash", &home, FakeHost::default(), SweepConfig::default());
    assert_eq!(findings.candidates[0].items.len(), 2);
    assert_eq!(
        findings.refused.len(),
        1,
        "the drive is outside the guard's roots"
    );
}

#[test]
fn a_launcher_whose_program_is_gone_goes_to_the_trash() {
    let home = Home::new();
    let broken = home.path().join(".local/share/applications/gone.desktop");
    std::fs::create_dir_all(broken.parent().unwrap()).unwrap();
    std::fs::write(&broken, "[Desktop Entry]\nExec=env A=1 /opt/gone/app %U\n").unwrap();
    std::fs::write(
        home.path().join(".local/share/applications/fine.desktop"),
        "[Desktop Entry]\nExec=gimp %F\n",
    )
    .unwrap();
    let autostart = home.path().join(".config/autostart/missing.desktop");
    std::fs::create_dir_all(autostart.parent().unwrap()).unwrap();
    std::fs::write(&autostart, "Exec=nothere --tray\n").unwrap();
    let findings = scan(
        "broken-entries",
        &home,
        FakeHost::default().with("gimp"),
        SweepConfig::default(),
    );
    let mut found = keys(&findings);
    found.sort();
    let mut want = vec![
        broken.display().to_string(),
        autostart.display().to_string(),
    ];
    want.sort();
    assert_eq!(found, want);
    let item = &findings.candidates[0].items[0];
    assert!(matches!(item.action, Action::Trash { .. }));
    assert!(item.modified.is_some());
}

#[test]
fn large_files_are_found_outside_hidden_folders_and_never_preselected() {
    let home = Home::new();
    let config = SweepConfig {
        large_file_min_mb: 1,
        ..SweepConfig::default()
    };
    let big = home.file("Videos/clip.mkv", 2 * 1024 * 1024);
    home.file("Videos/small.mkv", 1000);
    home.file(".local/share/big.bin", 2 * 1024 * 1024);
    home.file("code/node_modules/big.bin", 2 * 1024 * 1024);
    home.file("code/.git/big.pack", 2 * 1024 * 1024);
    let findings = scan("large-files", &home, FakeHost::default(), config);
    assert_eq!(keys(&findings), [big.display().to_string()]);
    let candidate = &findings.candidates[0];
    assert_eq!(candidate.risk, Risk::High);
    assert_eq!(candidate.kind, Kind::File);
    assert!(candidate.undoable());
    assert!(!crate::defaults().contains(&"large-files"));
}

fn root_host() -> FakeHost {
    FakeHost::default()
        .with("paccache")
        .with("journalctl")
        .with("pacman")
        .with("snapper")
        .with("docker")
        .prints(
            "paccache -d -k 2",
            true,
            "==> finished dry run: 4 candidates (disk space saved: 1 GiB)\n",
        )
        .prints(
            "paccache -d -uk0",
            true,
            "==> finished dry run: 1 candidates (disk space saved: 10 MiB)\n",
        )
        .prints(
            "journalctl --disk-usage",
            true,
            "Archived and active journals take up 1.0G in the file system.\n",
        )
        .prints("pacman -Qdtq", true, "libfoo\nomarchy-thing\nbtop\n")
        .prints(
            "pacman -Qi libfoo",
            true,
            "Name            : libfoo\nInstalled Size  : 2.00 MiB\n",
        )
        .prints("snapper --jsonout -c root list", false, "")
        .prints("docker info", true, "")
        .prints(
            "docker system df --format {{.Type}}\t{{.Reclaimable}}",
            true,
            "Images\t1GB (40%)\nContainers\t5MB (1%)\nLocal Volumes\t9GB\nBuild Cache\t0B\n",
        )
}

#[test]
fn root_modules_carry_their_verbs() {
    let home = Home::new();
    let lists = home.dir.path().join("root/omarchy");
    std::fs::create_dir_all(&lists).unwrap();
    std::fs::write(lists.join("omarchy-base.packages"), "btop\n").unwrap();
    let verb = |id: &str| {
        let findings = scan(id, &home, root_host(), SweepConfig::default());
        findings.candidates[0]
            .items
            .iter()
            .map(|item| match &item.action {
                Action::Root { verb, args } => format!("{verb} {}", args.join(" ")),
                other => format!("{other:?}"),
            })
            .collect::<Vec<String>>()
    };
    assert_eq!(verb("pacman-cache"), ["pacman-cache 2"]);
    assert_eq!(verb("journal"), ["journal 200"]);
    assert_eq!(verb("orphans"), ["remove-packages libfoo"]);
    assert_eq!(verb("snapper"), ["snapper "]);
    let orphans = scan("orphans", &home, root_host(), SweepConfig::default());
    assert_eq!(orphans.candidates[0].bytes, 2 * 1024 * 1024);
    assert_eq!(
        orphans.refused.len(),
        2,
        "omarchy-thing and btop are protected"
    );
    let journal = scan("journal", &home, root_host(), SweepConfig::default());
    assert_eq!(journal.candidates[0].bytes, (1 << 30) - 200 * 1024 * 1024);
    assert!(journal.candidates[0].needs_root());
}

#[test]
fn crash_dumps_are_counted_and_docker_prunes_by_type() {
    let home = Home::new();
    let system = home.system(root_host());
    std::fs::write(system.coredump_dir.join("core.a.zst"), vec![1_u8; 300]).unwrap();
    std::fs::write(system.coredump_dir.join("other"), vec![1_u8; 300]).unwrap();
    let dumps = ModuleScanner::new("coredumps", SweepConfig::default(), &system)
        .unwrap()
        .scan(&home.context());
    assert_eq!(dumps.candidates[0].bytes, 300);
    assert_eq!(dumps.candidates[0].items[0].label, "1 crash dump(s)");
    let docker = scan("docker", &home, root_host(), SweepConfig::default());
    let argv: Vec<String> = docker.candidates[0]
        .items
        .iter()
        .filter_map(|item| match &item.action {
            Action::Run { argv } => Some(argv.join(" ")),
            _ => None,
        })
        .collect();
    assert_eq!(
        argv,
        [
            "docker image prune --force",
            "docker container prune --force"
        ]
    );
    assert_eq!(docker.candidates[0].kind, Kind::Container);
}

#[test]
fn a_missing_tool_is_a_note_and_the_whole_scan_adds_up() {
    let home = Home::new();
    home.file(".cache/a/x", 4000);
    home.file(".local/share/Trash/files/y", 4000);
    let system = home.system(FakeHost::default());
    let all = scanners(SweepConfig::default(), &system);
    assert_eq!(all.len(), 13);
    let names: Vec<&str> = all.iter().map(Scanner::name).collect();
    assert!(names.contains(&"sweep.broken-entries"));
    let docker = all.iter().find(|s| s.name() == "sweep.docker").unwrap();
    let findings = docker.scan(&home.context());
    assert_eq!(findings.candidates.len(), 0);
    assert_eq!(
        findings.notes,
        ["Docker leftovers: docker is not installed"]
    );
    let whole = scan_modules(&home.context(), &all, None);
    assert_eq!(whole.modules.len(), 13);
    let trash = whole
        .modules
        .iter()
        .find(|m| m.module.id == "trash")
        .unwrap();
    assert!(trash.selected && trash.available);
    let pacman = whole
        .modules
        .iter()
        .find(|m| m.module.id == "pacman-cache")
        .unwrap();
    assert!(!pacman.available && pacman.requires_root);
    assert!(whole.selected_bytes > 0 && whole.selected_bytes <= whole.total_bytes);
    let picked = scan_modules(&home.context(), &all, Some(&["trash".to_owned()]));
    assert!(picked.selected_bytes < picked.total_bytes);
    let json = serde_json::to_value(&whole).unwrap();
    assert_eq!(json["modules"][0]["id"], "user-cache");
    assert_eq!(
        json["modules"][0]["findings"]["candidates"][0]["items"][0]["action"]["do"],
        "empty-dir"
    );
}

#[test]
fn nothing_offered_is_outside_the_home() {
    let home = Home::new();
    home.file(".cache/a/x", 4000);
    let context = home.context();
    let system = home.system(root_host());
    for scanner in scanners(SweepConfig::default(), &system) {
        for candidate in scanner.scan(&context).candidates {
            for item in candidate.items {
                if let Some(path) = item.action.path() {
                    assert!(path.starts_with(Path::new(&home.path())), "{path:?}");
                    assert!(context.guard.allows_name(path).is_ok());
                }
            }
        }
    }
}
