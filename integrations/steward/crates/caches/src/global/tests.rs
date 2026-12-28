use super::*;
use reclaim::Scanner;
use std::os::unix::fs::PermissionsExt;

struct Setup {
    _dir: tempfile::TempDir,
    home: PathBuf,
    bin: PathBuf,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    let home = base.join("home");
    let bin = base.join("bin");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    Setup {
        _dir: dir,
        home,
        bin,
    }
}

fn tool(setup: &Setup, name: &str, script: &str) {
    let path = setup.bin.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn fill(path: &Path, bytes: usize) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, vec![3_u8; bytes]).unwrap();
}

fn scanner(setup: &Setup, rules: &str, env: &[(&str, &Path)]) -> GlobalScanner {
    let mut scanner = GlobalScanner::new(Rules::with_text(rules).unwrap());
    scanner.tmp_dir = None;
    let mut vars = vec![("PATH".to_owned(), setup.bin.display().to_string())];
    vars.extend(
        env.iter()
            .map(|(name, value)| ((*name).to_owned(), value.display().to_string())),
    );
    scanner.env = Some(vars);
    scanner
}

#[test]
fn a_command_rule_runs_the_tool_from_home() {
    let setup = setup();
    let cache = setup.home.join(".cache/uv");
    fill(&cache.join("wheels/a.whl"), 20_000);
    tool(
        &setup,
        "uv",
        &format!("[ \"$1 $2\" = \"cache dir\" ] && echo {}", cache.display()),
    );
    let findings = scanner(&setup, "", &[]).scan(&Context::under(&setup.home, 0).unwrap());
    let uv = findings
        .candidates
        .iter()
        .find(|c| c.id == "caches.global:uv")
        .unwrap();
    assert_eq!(uv.kind, Kind::DevCache);
    assert_eq!(uv.risk, Risk::Low);
    assert!(uv.bytes >= 20_000);
    assert_eq!(
        uv.items[0].action,
        Action::Run {
            argv: vec![
                setup.bin.join("uv").display().to_string(),
                "cache".into(),
                "prune".into()
            ]
        }
    );
    assert!(
        findings
            .notes
            .iter()
            .any(|note| note.starts_with("npm is not installed"))
    );
}

#[test]
fn a_delete_contents_rule_empties_its_folder_after_the_checks() {
    let setup = setup();
    let cargo_home = setup.home.join("cargo-home");
    fill(&cargo_home.join("registry/cache/x.crate"), 30_000);
    fill(&cargo_home.join("bin/keep"), 10);
    tool(&setup, "cargo", "exit 0");
    let context = Context::under(&setup.home, 0).unwrap();
    let findings = scanner(&setup, "", &[("CARGO_HOME", &cargo_home)]).scan(&context);
    let cargo = findings
        .candidates
        .iter()
        .find(|c| c.id == "caches.global:cargo-registry")
        .unwrap();
    assert_eq!(cargo.risk, Risk::Medium);
    assert_eq!(
        cargo.items[0].action,
        Action::EmptyDir {
            path: cargo_home.join("registry")
        }
    );
    assert!(cargo.bytes >= 30_000 && cargo.bytes < 100_000);

    std::fs::create_dir_all(cargo_home.join("registry/src/dep/.git")).unwrap();
    let findings = scanner(&setup, "", &[("CARGO_HOME", &cargo_home)]).scan(&context);
    assert_eq!(findings.candidates.len(), 0);
    let refused = findings
        .refused
        .iter()
        .find(|r| r.what == "rule cargo-registry")
        .unwrap();
    assert_eq!(refused.why, "contains a Git repository at src/dep");
}

#[test]
fn keep_names_offer_each_other_entry_on_its_own() {
    let setup = setup();
    let gemdir = setup.home.join(".gem/ruby");
    fill(&gemdir.join("cache/a.gem"), 9_000);
    fill(&gemdir.join("cache/bundler/git/x/HEAD"), 10);
    tool(&setup, "gem", &format!("echo {}", gemdir.display()));
    let findings = scanner(&setup, "", &[]).scan(&Context::under(&setup.home, 0).unwrap());
    let gems = findings
        .candidates
        .iter()
        .find(|c| c.id == "caches.global:rubygems-cache")
        .unwrap();
    let keys: Vec<&str> = gems.items.iter().map(|item| item.key.as_str()).collect();
    assert_eq!(keys, vec!["a.gem"]);
}

#[test]
fn unsafe_folders_and_failed_checks_are_refused() {
    let setup = setup();
    let context = Context::under(&setup.home, 0).unwrap();
    assert_eq!(
        delete_refusal(&setup.home, &setup.home),
        Err("the path is the home folder".into())
    );
    assert_eq!(
        delete_refusal(setup.home.parent().unwrap(), &setup.home),
        Err("the path holds the home folder".into())
    );
    let link = setup.home.join("link");
    std::os::unix::fs::symlink(&setup.bin, &link).unwrap();
    assert_eq!(
        delete_refusal(&link, &setup.home),
        Err("the path is a symbolic link".into())
    );

    tool(
        &setup,
        "bun",
        "[ \"$1\" = \"--version\" ] && echo 1.2.0; [ \"$1 $2\" = \"pm cache\" ] && echo /x; exit 0",
    );
    let findings = scanner(&setup, "", &[]).scan(&context);
    let refused = findings
        .refused
        .iter()
        .find(|r| r.what == "rule bun")
        .unwrap();
    assert!(
        refused.why.starts_with("Bun before 1.4.4"),
        "{}",
        refused.why
    );
}
