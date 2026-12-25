//! A desktop notification when a publish does not go as it should. The publish runs from a timer, so its output only
//! reaches the user journal; packages that did not build went unseen for four days (2026-11-18 to 2026-11-21, LAB-53).
//! A publish tells one notification, when it is over, and that one stays until it is closed: nobody saw the two of 2026-12-24,
//! and three packages stayed behind for a day (LAB-226). `notify-send` without actions returns at once. Nothing is shown when there
//! is no desktop session (no session bus).
//! `LABYRINTH_PUBLISH_NOTIFY` names another program to call the same way (the tests' stand-in).

use crate::build::Failure;
use crate::publish::{Held, Left};
use std::process::Command;

/// At most this many packages are named; the rest are counted.
const NAMED: usize = 8;

/// The title and text for a publish that was not as it should be, None when it was: `stopped` says why it did not get to its end;
/// `left` has the packages that did not build, each named with the line of its log that says why, and those held back because of them.
pub fn text(stopped: Option<&str>, left: &Left) -> Option<(String, String)> {
    let (failed, held) = (&left.failed[..], &left.held[..]);
    let all_well = stopped.is_none() && failed.is_empty() && held.is_empty();
    (!all_well).then(|| left_text(stopped, failed, held))
}

fn short(line: &str) -> String {
    if line.chars().count() > 160 {
        line.chars().take(159).collect::<String>() + "…"
    } else {
        line.into()
    }
}

fn left_text(stopped: Option<&str>, failed: &[Failure], held: &[Held]) -> (String, String) {
    let title = match (failed, held) {
        _ if stopped.is_some() => "Labyrinth packages: the publish stopped".into(),
        ([], [one]) => format!("Labyrinth packages: {} held back", one.name),
        ([], _) => format!("Labyrinth packages: {} held back", held.len()),
        ([one], _) => format!("Labyrinth packages: {} did not build", one.name),
        _ => format!("Labyrinth packages: {} did not build", failed.len()),
    };
    let why = stopped.map(|s| s.lines().next().unwrap_or_default().trim_start_matches("error: ").to_string());
    let did_not = if why.is_some() { " did not build" } else { "" };
    let causes = failed.iter().map(|f| {
        let cause = f.lines.iter().map(|l| l.trim()).find(|l| !l.is_empty()).unwrap_or(f.why.trim());
        format!("{}{did_not}: {cause}", f.name)
    });
    let all = causes.chain(held.iter().map(|h| format!("{}: held back, {}", h.name, h.why)));
    let mut lines: Vec<String> = why.iter().cloned().chain(all.take(NAMED)).map(|line| short(&line)).collect();
    let count = failed.len() + held.len();
    if count > NAMED {
        lines.push(format!("and {} more", count - NAMED));
    }
    if why.is_none() {
        lines.push("All others are online; of these the last good build stays.".into());
    }
    lines.push(match failed.first().and_then(|f| f.log.parent()) {
        Some(logs) if !logs.as_os_str().is_empty() => format!("Logs: {}", logs.display()),
        _ => "Log: journalctl --user -u labyrinth-publish".into(),
    });
    (title, lines.join("\n"))
}

/// Shows a notification (or tells the stand-in), one that `stays` until it is closed. False when nothing could be shown.
pub fn send(title: &str, body: &str, stays: bool) -> bool {
    let program = match std::env::var_os("LABYRINTH_PUBLISH_NOTIFY") {
        Some(p) => p,
        None if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() => return false,
        None => "notify-send".into(),
    };
    Command::new(program)
        .args(["--app-name=Labyrinth packages", "--icon=dialog-warning"])
        .arg(if stays { "--urgency=critical" } else { "--urgency=normal" })
        .args(["--", title, body])
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failure(name: &str, why: &str, lines: &[&str]) -> Failure {
        Failure {
            name: name.into(),
            why: why.into(),
            lines: lines.iter().map(|s| s.to_string()).collect(),
            log: format!("/w/repo/logs/{name}.log").into(),
        }
    }

    #[test]
    fn each_failed_package_is_named_with_its_cause() {
        let one = [failure("argus-git", "A failure occurred in prepare().", &["", "fatal: unable to access 'https://...': 403"])];
        let (t, b) = left_text(None, &one, &[]);
        assert_eq!(t, "Labyrinth packages: argus-git did not build");
        assert!(b.starts_with("argus-git: fatal: unable to access") && b.ends_with("\nLogs: /w/repo/logs"), "{b}");
        // one notification when it stopped as well
        let (t, b) = left_text(Some("error: GitHub does not say what is online: HTTP 502\nmore"), &one, &[]);
        assert_eq!(t, "Labyrinth packages: the publish stopped");
        assert!(b.starts_with("GitHub does not say what is online: HTTP 502\nargus-git did not build: fatal: unable"), "{b}");
        assert!(!b.contains("online;"), "{b}");
        assert_eq!(text(None, &Left::default()), None);
        assert!(text(Some("error: no key"), &Left::default()).is_some_and(|(_, b)| b.starts_with("no key\nLog: journalctl")));
        let many: Vec<Failure> = (0..10).map(|i| failure(&format!("p{i}"), "A failure occurred in build().", &[])).collect();
        let (t, b) = left_text(None, &many, &[]);
        assert_eq!(t, "Labyrinth packages: 10 did not build");
        assert!(b.contains("p7: A failure occurred in build().") && !b.contains("p8:") && b.contains("and 2 more"), "{b}");
    }

    #[test]
    fn what_is_held_back_is_named_with_what_it_needs() {
        let held = |name: &str, needs: &str| Held { name: name.into(), why: format!("needs {needs}, which was not built"), kept: true };
        let stub = [failure("labyrinth-boot-stub", "makepkg: missing build dependencies: meson", &[])];
        let (t, b) = left_text(None, &stub, &[held("labyrinth-tools", "labyrinth-boot-stub")]);
        assert_eq!(t, "Labyrinth packages: labyrinth-boot-stub did not build");
        assert!(b.contains("\nlabyrinth-tools: held back, needs labyrinth-boot-stub, which was not built\n"), "{b}");
        let (t, _) = left_text(None, &[], &[held("a", "b")]);
        assert_eq!(t, "Labyrinth packages: a held back");
    }

    #[test]
    fn the_notification_goes_to_the_stand_in_with_title_and_text() {
        let t = std::env::temp_dir().join(format!("lab53-{}", std::process::id()));
        std::fs::create_dir_all(&t).unwrap();
        let script = t.join("notify");
        let out = t.join("args");
        crate::cmd::stand_in(&script, &format!("printf '%s\\n' \"$@\" > '{}'", out.display()));
        // SAFETY: this test is the only one in this crate that sets the variable
        unsafe { std::env::set_var("LABYRINTH_PUBLISH_NOTIFY", &script) };
        let shown = send("Labyrinth packages: argus-git did not build", "argus-git: fatal: 403", true);
        unsafe { std::env::remove_var("LABYRINTH_PUBLISH_NOTIFY") };
        let args = std::fs::read_to_string(&out).unwrap();
        std::fs::remove_dir_all(&t).unwrap();
        assert!(shown);
        assert!(
            args.contains("--app-name=Labyrinth packages\n")
                && args.ends_with("--urgency=critical\n--\nLabyrinth packages: argus-git did not build\nargus-git: fatal: 403\n"),
            "{args}"
        );
    }
}
