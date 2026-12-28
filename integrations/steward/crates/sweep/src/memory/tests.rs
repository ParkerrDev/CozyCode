use super::*;
use crate::host::fake::FakeHost;

const MEMINFO: &str = "MemTotal:       16000000 kB\nMemFree:         2000000 kB\n\
MemAvailable:    9000000 kB\nBuffers:          100000 kB\nCached:          5000000 kB\n\
SReclaimable:     400000 kB\nShmem:            500000 kB\nSwapTotal:       8000000 kB\n\
SwapFree:        7000000 kB\n";

struct FakeProc {
    dir: tempfile::TempDir,
}

impl FakeProc {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("meminfo"), MEMINFO).unwrap();
        Self { dir }
    }

    fn add(&self, (pid, comm, state): (u32, &str, char), unit: &str, pss_kb: Option<u64>) -> &Self {
        let path = self.dir.path().join(pid.to_string());
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("comm"), format!("{comm}\n")).unwrap();
        std::fs::write(
            path.join("stat"),
            format!("{pid} ({comm} with) spaces) {state} 1 2 3\n"),
        )
        .unwrap();
        std::fs::write(
            path.join("cgroup"),
            format!("0::/user.slice/user-1000.slice/user@1000.service/app.slice/{unit}\n"),
        )
        .unwrap();
        if let Some(kb) = pss_kb {
            std::fs::write(
                path.join("smaps_rollup"),
                format!("Rss:  {kb} kB\nPss:  {kb} kB\n"),
            )
            .unwrap();
        }
        self
    }

    fn proc(&self, self_pid: u32) -> Proc {
        Proc {
            root: self.dir.path().to_path_buf(),
            uid: rustix::process::getuid().as_raw(),
            self_pid,
            parent_pid: 1,
        }
    }
}

fn machine() -> FakeProc {
    let fake = FakeProc::new();
    fake.add(
        (100, "firefox", 'S'),
        "app-Hyprland-firefox-1234.scope",
        Some(500_000),
    )
    .add(
        (101, "Isolated Web Co", 'S'),
        "app-Hyprland-firefox-1234.scope",
        Some(300_000),
    )
    .add(
        (200, "kitty", 'S'),
        "app-Hyprland-kitty-ab12cd34.scope",
        Some(100_000),
    )
    .add(
        (201, "cargo", 'T'),
        "app-Hyprland-kitty-ab12cd34.scope",
        Some(50_000),
    )
    .add(
        (300, "Hyprland", 'S'),
        "wayland-wm@hyprland.desktop.service",
        Some(200_000),
    )
    .add(
        (400, "uwsm-app", 'Z'),
        "app-Hyprland-uwsm\\x2dapp-9.scope",
        None,
    )
    .add(
        (500, "nautilus", 'S'),
        "app-Hyprland-org.gnome.Nautilus-77.scope",
        Some(1000),
    )
    .add((600, "sleeper", 'S'), "app-x-1.scope", None);
    fake
}

#[test]
fn units_are_named_as_cleaner_names_them() {
    assert_eq!(
        unit_name("app-Hyprland-google\\x2dchrome\\x2dstable-ea0af70c.scope"),
        "google-chrome-stable"
    );
    assert_eq!(
        unit_name("app-Hyprland-org.gnome.Nautilus-12.scope"),
        "Nautilus"
    );
    assert_eq!(unit_name("app-gtk-launch-42.scope"), "gtk-launch");
    assert_eq!(unit_name("app-foo@autostart.service"), "foo");
    assert_eq!(unit_name("pipewire.service"), "");
    assert!(!is_app_unit("app-.scope"));
}

#[test]
fn ram_swap_and_cache_come_from_meminfo() {
    let fake = machine();
    let report = fake.proc(200).report(10, 7).unwrap();
    assert_eq!(report.generated_at, 7);
    assert_eq!(report.ram.total_bytes, 16_000_000 * 1024);
    assert_eq!(report.ram.used_bytes, 7_000_000 * 1024);
    assert_eq!(report.ram.cache_bytes, 5_000_000 * 1024);
    assert_eq!(report.swap.used_bytes, 1_000_000 * 1024);
}

#[test]
fn apps_are_grouped_by_unit_and_the_session_and_this_terminal_are_never_quittable() {
    let fake = machine();
    let report = fake.proc(200).report(10, 0).unwrap();
    assert_eq!(report.apps_total, 4);
    let names: Vec<&str> = report.apps.iter().map(|app| app.name.as_str()).collect();
    assert_eq!(names, ["firefox", "Hyprland", "kitty", "Nautilus"]);
    let firefox = &report.apps[0];
    assert_eq!(firefox.process_count, 2);
    assert_eq!(firefox.bytes, 800_000 * 1024);
    assert!(firefox.quittable);
    assert_eq!(firefox.main_process, "firefox");
    let hyprland = &report.apps[1];
    assert!(!hyprland.quittable);
    assert_eq!(hyprland.reason, "part of the desktop session");
    let kitty = &report.apps[2];
    assert_eq!(kitty.reason, "this terminal");
    assert_eq!(
        kitty.processes.len(),
        2,
        "the terminal's commands are listed"
    );
    let limited = fake.proc(200).report(1, 0).unwrap();
    assert_eq!(limited.apps.len(), 1);
    assert_eq!(limited.apps_total, 4);
}

#[test]
fn stuck_processes_are_explained_and_only_stopped_ones_can_be_killed() {
    let report = machine().proc(200).report(10, 0).unwrap();
    let states: Vec<(&str, bool)> = report
        .stuck
        .iter()
        .map(|stuck| (stuck.state.as_str(), stuck.can_kill))
        .collect();
    assert_eq!(states, [("T", true), ("Z", false)]);
    assert!(report.stuck[1].state_label.contains("zombie"));
}

#[test]
fn a_quit_is_checked_against_a_fresh_listing_and_sent_through_systemctl() {
    let fake = machine();
    let proc = fake.proc(200);
    let host = FakeHost::default().prints(
        "systemctl --user kill --signal=SIGTERM -- app-Hyprland-firefox-1234.scope",
        true,
        "",
    );
    let quit = quit_with("app-Hyprland-firefox-1234.scope", false, &proc, &host).unwrap();
    assert_eq!(quit.signal, "SIGTERM");
    assert_eq!(quit.name, "firefox");
    let refused = |unit: &str| quit_with(unit, true, &proc, &host).unwrap_err();
    assert!(matches!(
        refused("pipewire.service"),
        MemoryError::NotAnApp(_)
    ));
    assert!(matches!(
        refused("app-$(rm).scope"),
        MemoryError::NotAnApp(_)
    ));
    assert!(matches!(
        refused("app-gone-1.scope"),
        MemoryError::NoSuchApp(_)
    ));
    assert!(matches!(
        refused("app-Hyprland-kitty-ab12cd34.scope"),
        MemoryError::Refused { .. }
    ));
}

#[test]
fn a_kill_is_refused_for_this_program_the_session_and_what_is_not_there() {
    let fake = machine();
    let proc = fake.proc(200);
    assert_eq!(check_kill(&proc, 100).unwrap(), "firefox");
    assert!(matches!(check_kill(&proc, 200), Err(MemoryError::Itself)));
    assert!(matches!(
        check_kill(&proc, 300),
        Err(MemoryError::Refused { .. })
    ));
    assert!(matches!(
        check_kill(&proc, 999),
        Err(MemoryError::NoSuchProcess(999))
    ));
    let other = Proc {
        uid: proc.uid.wrapping_add(1),
        ..proc
    };
    assert!(matches!(
        check_kill(&other, 100),
        Err(MemoryError::NotOwned(100))
    ));
}
