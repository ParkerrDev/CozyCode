use super::*;
use crate::{
    Store,
    check::click,
    tests::{pump_until, workspace},
};
use anyhow::{Context, Result};
use rune::Runtime;

/// A window on a workspace whose phone port is its own.
fn open(dir: &tempfile::TempDir) -> Result<Runtime<Studio>> {
    let store = Store::at(dir.path())?;
    omarchycode_remote::set_door(&store, true)?;
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))?
        .local_addr()?
        .port();
    let path = dir.path().join("phone.json");
    let mut saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    *saved.get_mut("port").context("no port")? = port.into();
    std::fs::write(&path, serde_json::to_vec(&saved)?)?;
    let mut rt = workspace(dir, 1)?;
    rt.update(|s, _| {
        s.setup(std::sync::Arc::new(|| {}));
        s.serve_phones();
    });
    Ok(rt)
}

fn shown(s: &Studio) -> Option<&str> {
    let code = s.devices.scan.code.as_ref();
    code.map(|(_, code)| code.text.as_str())
}

/// What a phone that scanned the code leaves behind.
fn scanned(dir: &tempfile::TempDir) -> Result<()> {
    let db = rusqlite::Connection::open(dir.path().join("pairing.db"))?;
    db.execute("DELETE FROM invitations", [])?;
    Ok(())
}

#[test]
fn the_devices_list_shows_a_code_and_the_next_one_after_a_phone_pairs() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = open(&dir)?;
    assert!(shown(&rt.state).is_none());
    click(&mut rt, "devices-status")?;
    pump_until(&mut rt, |s| shown(s).is_some())?;
    rt.frame(0.);
    assert!(rt.find("qr-code").is_some());
    let first = shown(&rt.state).context("no code")?.to_owned();
    assert!(first.starts_with("cozycode://pair#3~control~"));
    scanned(&dir)?;
    pump_until(&mut rt, |s| {
        s.devices.scan.connected && shown(s).is_some_and(|code| code != first)
    })?;
    rt.update(|s, _| s.devices.computers.menu = false);
    pump_until(&mut rt, |s| shown(s).is_none())
}

#[test]
fn a_newer_code_in_another_window_ends_this_one() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = open(&dir)?;
    click(&mut rt, "devices-status")?;
    pump_until(&mut rt, |s| shown(s).is_some())?;
    omarchycode_remote::invite_phone(&Store::at(dir.path())?, "control", None)?;
    pump_until(&mut rt, |s| shown(s).is_none())?;
    rt.frame(0.);
    // They would take turns forever if this one made another by itself.
    assert!(rt.state.devices.scan.rested && rt.find("pair-phone").is_some());
    click(&mut rt, "pair-phone")?;
    pump_until(&mut rt, |s| shown(s).is_some())
}

#[test]
fn phone_access_stays_off_until_someone_asks_for_a_code() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = open(&dir)?;
    omarchycode_remote::set_door(&Store::at(dir.path())?, false)?;
    click(&mut rt, "settings")?;
    click(&mut rt, "category-access")?;
    pump_until(&mut rt, |s| !s.devices.door.on && s.devices.ready())?;
    rt.frame(0.);
    assert!(shown(&rt.state).is_none() && rt.find("qr-code").is_none());
    click(&mut rt, "pair-phone")?;
    pump_until(&mut rt, |s| shown(s).is_some() && s.devices.ready())?;
    assert!(rt.state.devices.door.on);
    click(&mut rt, "pair-sync")?;
    pump_until(&mut rt, |s| {
        s.devices
            .scan
            .code
            .as_ref()
            .is_some_and(|(_, code)| code.scope == "sync")
    })
}

#[test]
fn the_first_code_ever_needs_no_setting() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = workspace(&dir, 1)?;
    rt.update(|s, _| {
        s.setup(std::sync::Arc::new(|| {}));
        s.serve_phones();
    });
    assert!(!rt.state.devices.door.on);
    click(&mut rt, "devices-status")?;
    pump_until(&mut rt, |s| shown(s).is_some())?;
    let door = rt.state.devices.door;
    assert!(door.on && door.open && door.port >= 1024);
    assert_eq!(door, omarchycode_remote::door(&Store::at(dir.path())?)?);
    rt.update(|s, _| s.devices.door.firewall = omarchycode_remote::Firewall::Enabled);
    rt.frame(0.);
    assert!(rt.find("phone-wall-menu").is_some());
    assert!(rt.find("qr-code").is_some());
    Ok(())
}

#[test]
fn a_lost_firewall_rule_can_be_reapplied_without_replacing_the_code() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = open(&dir)?;
    click(&mut rt, "settings")?;
    click(&mut rt, "category-access")?;
    pump_until(&mut rt, |s| shown(s).is_some() && s.devices.ready())?;
    let code = shown(&rt.state).context("no code")?.to_owned();
    rt.update(|s, _| s.devices.door.firewall = omarchycode_remote::Firewall::RuleRequested);
    rt.frame(0.);
    assert!(rt.find("phone-wall").is_some());
    assert_eq!(shown(&rt.state), Some(code.as_str()));
    Ok(())
}
