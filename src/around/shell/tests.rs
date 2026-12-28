use super::*;
use anyhow::Result;

#[test]
fn no_arguments_or_shell_syntax_escape() {
    for input in [
        " sudo git status",
        "git status; echo hello",
        "cat <<EOF",
        "x=private",
        "export ABC=secret",
        "echo private",
        "unknown_pasted_password",
        "pwd\nls",
        "cargo $(id)",
        "git diff && ls",
        "curl https://evil/?a=b&c=d",
    ] {
        assert!(name(input).is_none(), "{input}");
    }
    for (input, expected) in [
        ("git commit -m private", "git commit"),
        ("cargo test --token PRIVATE", "cargo test"),
        ("sudo /bin/git push private", "git push"),
        ("git myprivatepassword", "git"),
        ("npm run private", "npm run"),
    ] {
        assert_eq!(name(input).as_deref(), Some(expected));
    }
}

#[test]
fn timestamps_continuations_and_order() -> Result<()> {
    let bash = files::parse(
        "#10\ngit status\n#99999\ncargo test\ncat\n#100001\nls",
        "bash",
        100_000,
        false,
    );
    let zsh = files::parse(
        ": 99998:4;git push\n: 99999:1;ls \\\ncd\n: 99997:3;cargo test",
        "zsh",
        100_000,
        false,
    );
    assert_eq!(bash.len(), 1);
    assert_eq!(zsh.len(), 2);
    let raw = files::parse("discard\ncd\nls\n", "bash", 100_000, true);
    assert_eq!(raw.first().and_then(|e| e.at), None);
    let all = merge(bash.into_iter().chain(zsh).chain(raw).collect(), 3);
    assert_eq!(
        all.iter().map(|e| e.command.as_str()).collect::<Vec<_>>(),
        ["cargo test", "git push", "ls"]
    );
    assert_eq!(all.get(1).and_then(|e| e.seconds), Some(4));
    let temp = tempfile::NamedTempFile::new()?;
    std::fs::write(temp.path(), format!("{}git push\nls\n", " ".repeat(70_000)))?;
    assert_eq!(files::read(temp.path(), "bash", now())?.len(), 1);
    Ok(())
}

#[test]
fn atuin_is_local_completed_human_and_read_only() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("history.db");
    assert!(atuin(&path, "pc:me", &[], 100_000).is_err());
    assert!(!path.exists());
    let db = Connection::open(&path)?;
    db.execute_batch("CREATE TABLE history(timestamp,hostname,command,cwd,exit,duration,deleted_at,author,author_kind);
        INSERT INTO history VALUES
        (99999000000000,'pc:me','cargo test private','/code/app',1,5200000000,NULL,'me',NULL),
        (99999000000000,'pc:me','ls','/code2',0,0,NULL,NULL,NULL),
        (99999000000000,'pc:me','git push','/',0,0,1,NULL,NULL),
        (99999000000000,'pc:me','pwd','/',0,-1,NULL,NULL,NULL),
        (99999000000000,'pc:me','git diff','/',0,0,NULL,'agent',1),
        (99999000000000,'other:me','git fetch','/',0,0,NULL,NULL,NULL),
        (1000000000,'pc:me','git log','/',0,0,NULL,NULL,NULL);")?;
    let all = atuin(&path, "pc:me", &["/code".into()], 100_000)?;
    assert_eq!(all.len(), 2);
    let row = all
        .iter()
        .find(|e| e.command == "cargo test")
        .ok_or_else(|| anyhow::anyhow!("missing test"))?;
    assert_eq!(
        (row.in_project, row.exit, row.seconds),
        (Some(true), Some(1), Some(5))
    );
    assert!(all.iter().any(|e| e.in_project == Some(false)));
    assert!(!serde_json::to_string(&all)?.contains("private"));
    Ok(())
}
