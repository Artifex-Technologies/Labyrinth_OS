//! The user units every account's service manager starts run only in people's accounts (LAB-159). labyrinth-install-bootfinish
//! enables them for every account (systemctl --global), the login screen's greeter too (a system account whose home is /):
//! there the scan's watch failed to make /.local and was restarted every 20 s.

use std::process::Command;

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/units/user/");

/// Every unit here that can be enabled (it has an [Install] section; bootfinish enables each for every account), and the
/// drop-in for OpenRazer's daemon, which bootfinish enables too.
const GUARDED: &[&str] = &[
    "labyrinth-appnet-ask-agent.service",
    "labyrinth-appnet-prepare.service",
    "labyrinth-scan-full.timer",
    "labyrinth-scan-watch.service",
    "labyrinth-scan.timer",
    "openrazer-daemon.service.d/10-labyrinth.conf",
];

fn read(name: &str) -> String {
    std::fs::read_to_string(format!("{DIR}{name}")).unwrap()
}

/// The condition lines of a unit's `[Unit]` section.
fn conditions(unit: &str) -> Vec<String> {
    let mut section = "";
    let mut out = vec![];
    for l in unit.lines().map(str::trim) {
        if l.starts_with('[') {
            section = l;
        } else if section == "[Unit]" && l.starts_with("Condition") {
            out.push(l.to_string());
        }
    }
    out
}

#[test]
fn every_unit_enabled_for_every_account_starts_only_for_people() {
    let mut enabled: Vec<String> = std::fs::read_dir(DIR)
        .unwrap()
        .flatten()
        .filter(|e| e.path().is_file())
        .map(|e| e.file_name().into_string().unwrap())
        .filter(|n| read(n).lines().any(|l| l.trim() == "[Install]"))
        .collect();
    enabled.push("openrazer-daemon.service.d/10-labyrinth.conf".into());
    enabled.sort();
    assert_eq!(enabled, GUARDED);
    for u in GUARDED {
        assert_eq!(conditions(&read(u)), ["ConditionUser=!@system"], "{u}");
    }
}

/// systemd's own answer to the condition as `uid` (a user namespace maps this test's account to it), or None where that cannot
/// be asked here (no systemd-analyze, or no user namespaces).
fn holds_as(uid: u32) -> Option<bool> {
    let mut args = vec![format!("--map-user={uid}"), format!("--map-group={uid}"), "systemd-analyze".into(), "condition".into()];
    args.extend(conditions(&read("labyrinth-scan-watch.service")));
    let o = Command::new("unshare").args(&args).output().ok()?;
    let said = String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
    if said.contains("Conditions succeeded.") {
        Some(true)
    } else if said.contains("Conditions failed.") {
        Some(false)
    } else {
        None
    }
}

#[test]
fn systemd_skips_them_for_a_system_account_and_starts_them_for_a_person() {
    // 955: greetd's greeter on a Labyrinth install (the 2026-12-18 VM run); 1000 and 60000: the first account and one near the
    // top of the range
    match (holds_as(955), holds_as(1000), holds_as(60000)) {
        (Some(greeter), Some(first), Some(high)) => assert_eq!((greeter, first, high), (false, true, true)),
        _ => eprintln!("skipped: systemd-analyze in a user namespace is not available here"),
    }
}
