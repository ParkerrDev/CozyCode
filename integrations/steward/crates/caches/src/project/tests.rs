use super::*;
use crate::git::tests::{repo, sh_git};
use reclaim::Scanner;

fn now() -> i64 {
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    i64::try_from(since.as_secs()).unwrap()
}

struct Setup {
    _dir: tempfile::TempDir,
    home: PathBuf,
    app: PathBuf,
    proc_root: PathBuf,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let home = std::fs::canonicalize(dir.path()).unwrap().join("home");
    let app = home.join("Dev/app");
    repo(&app, "target/\nnode_modules/\ndist/\nbuild/\n");
    std::fs::write(app.join("Cargo.toml"), "").unwrap();
    std::fs::write(app.join("package.json"), "{}").unwrap();
    for file in [
        "target/debug/a",
        "node_modules/left-pad/index.js",
        "dist/.git/HEAD",
        "build/x",
    ] {
        let path = app.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, vec![7_u8; 5_000]).unwrap();
    }
    let proc_root = home.join("fake-proc");
    std::fs::create_dir_all(&proc_root).unwrap();
    Setup {
        _dir: dir,
        home,
        app,
        proc_root,
    }
}

fn scanner(setup: &Setup) -> ProjectScanner {
    let mut scanner = ProjectScanner::new(Rules::defaults().unwrap(), vec![setup.home.join("Dev")]);
    scanner.use_mise = false;
    scanner.proc_root = setup.proc_root.clone();
    scanner.claude_projects = Some(setup.home.join("no-claude"));
    scanner.codex_sessions = Some(setup.home.join("no-codex"));
    scanner
}

fn context(setup: &Setup, now: i64) -> Context {
    Context::under(&setup.home, now).unwrap()
}

#[test]
fn a_quiet_project_offers_its_ignored_caches() {
    let setup = setup();
    let later = now() + 3 * 86_400;
    let findings = scanner(&setup).scan(&context(&setup, later));
    assert_eq!(findings.candidates.len(), 1, "{findings:?}");
    let candidate = &findings.candidates[0];
    assert_eq!(
        candidate.id,
        format!("caches.project:{}", setup.app.display())
    );
    assert_eq!(candidate.kind, Kind::ProjectCache);
    let keys: Vec<&str> = candidate
        .items
        .iter()
        .map(|item| item.key.as_str())
        .collect();
    assert_eq!(keys, vec!["node_modules", "target"]);
    assert!(candidate.items.iter().all(|item| item.bytes >= 5_000));
    assert_eq!(candidate.bytes, candidate.item_bytes());
    assert!(
        findings
            .refused
            .iter()
            .any(|refused| refused.what.ends_with("/dist") && refused.why.contains("Git")),
        "{:?}",
        findings.refused
    );
    // build is ignored but has no project file beside it, so no rule matches.
    assert!(
        !findings
            .refused
            .iter()
            .any(|refused| refused.what.ends_with("/build"))
    );

    let again = scanner(&setup).scan(&context(&setup, later));
    assert_eq!(again.candidates, findings.candidates);
}

#[test]
fn an_active_project_is_refused_with_the_reason() {
    let setup = setup();
    let findings = scanner(&setup).scan(&context(&setup, now()));
    assert_eq!(findings.candidates.len(), 0);
    let refused = findings
        .refused
        .iter()
        .find(|refused| refused.what == setup.app.display().to_string())
        .unwrap();
    assert!(
        refused
            .why
            .starts_with("active: last activity 0 hours ago, in the Git HEAD log"),
        "{}",
        refused.why
    );
}

#[test]
fn a_tracked_file_or_a_running_process_keeps_a_cache() {
    let setup = setup();
    sh_git(&setup.app, &["add", "-f", "node_modules/left-pad/index.js"]);
    let fake = setup.proc_root.join("4312");
    std::fs::create_dir_all(&fake).unwrap();
    std::fs::write(fake.join("comm"), "cargo\n").unwrap();
    std::os::unix::fs::symlink(setup.app.join("target/debug"), fake.join("cwd")).unwrap();
    let findings = scanner(&setup).scan(&context(&setup, now() + 3 * 86_400));
    assert_eq!(findings.candidates.len(), 0, "{:?}", findings.candidates);
    let target = findings
        .refused
        .iter()
        .find(|refused| refused.what.ends_with("/target"))
        .unwrap();
    assert_eq!(
        target.why,
        "in use by cargo (PID 4312), which works in debug"
    );
}

#[test]
fn a_root_with_no_repository_is_refused() {
    let setup = setup();
    let empty = setup.home.join("Work");
    std::fs::create_dir_all(&empty).unwrap();
    let mut scanner = scanner(&setup);
    scanner.roots = vec![empty.clone(), setup.home.join("missing")];
    let findings = scanner.scan(&context(&setup, now()));
    assert_eq!(findings.candidates.len(), 0);
    assert_eq!(findings.refused.len(), 1);
    assert_eq!(findings.refused[0].what, empty.display().to_string());
    assert_eq!(findings.notes.len(), 1);
}

#[test]
fn claude_transcripts_make_a_project_active() {
    let setup = setup();
    let later = now() + 3 * 86_400;
    let claude = setup.home.join("claude-projects");
    let folder = claude.join(
        setup
            .app
            .display()
            .to_string()
            .replace(['/', '.', '_'], "-"),
    );
    std::fs::create_dir_all(&folder).unwrap();
    let transcript = folder.join("t.jsonl");
    std::fs::write(&transcript, "{}").unwrap();
    let file = std::fs::File::options()
        .write(true)
        .open(&transcript)
        .unwrap();
    let moment =
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(u64::try_from(later - 60).unwrap());
    file.set_modified(moment).unwrap();
    let mut scanner = scanner(&setup);
    scanner.claude_projects = Some(claude);
    let findings = scanner.scan(&context(&setup, later));
    assert_eq!(findings.candidates.len(), 0);
    assert!(
        findings
            .refused
            .iter()
            .any(|refused| refused.why.contains("Claude Code"))
    );
}
