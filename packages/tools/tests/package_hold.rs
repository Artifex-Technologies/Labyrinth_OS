//! The two hooks that may stop pacman, 01-labyrinth-package-hold.hook and 00-labyrinth-rollback-hold.hook, in a real transaction:
//! pacman installs a made-up package in a sandbox with this computer's /usr, read-only, and stand-ins for systemctl and busctl.

mod common;

use common::{exists, stub, write, TempDir};
use std::process::{Command, Stdio};

const HOLD: &str = env!("CARGO_BIN_EXE_labyrinth-package-hold");
const KEEPER: &str = env!("CARGO_BIN_EXE_labyrinth-boot-keeper");
/// A hook of ours and the program it names.
const PACKAGE_HOOK: (&str, &str) = ("01-labyrinth-package-hold.hook", "/usr/bin/labyrinth-package-hold");
const ROLLBACK_HOOK: (&str, &str) = ("00-labyrinth-rollback-hold.hook", "/usr/bin/labyrinth-boot-keeper");

/// A sandbox with only a few programs in its /usr/bin: the hook names the real path of its own, which has to be a stand-in's.
fn bwrap() -> Command {
    let mut c = Command::new("bwrap");
    c.args(
        "--unshare-all --die-with-parent --uid 0 --gid 0 --clearenv --setenv PATH /usr/bin --proc /proc --dev /dev --tmpfs /tmp".split(' '),
    );
    c.args("--ro-bind /usr /usr --symlink usr/lib /lib --symlink usr/lib /lib64 --symlink usr/bin /bin".split(' '));
    c.args("--ro-bind /usr/bin /programs --tmpfs /usr/bin --tmpfs /usr/share/libalpm/hooks".split(' '));
    for program in ["pacman", "sh", "timeout", "touch", "true"] {
        c.args(["--symlink", &format!("/programs/{program}"), &format!("/usr/bin/{program}")]);
    }
    c
}

/// How `pacman -U` ends with the HOOK and PROGRAM in its program's place, systemctl and busctl doing what the scripts SYSTEMCTL and
/// BUSCTL say, and with a rollback that waits for the restart if PENDING: whether the package is in, whether a later hook of the
/// same transaction ran, and what was said. None where there is no sandbox (CI's container).
fn transaction(hook: (&str, &str), program: &str, systemctl: &str, busctl: &str, pending: bool) -> Option<(bool, bool, String)> {
    if !bwrap().arg("true").output().is_ok_and(|o| o.status.success()) {
        eprintln!("skipped: bubblewrap cannot make a sandbox here");
        return None;
    }
    let d = TempDir::new();
    for dir in ["bin", "hooks", "db/local", "db/sync", "out"] {
        std::fs::create_dir_all(d.p(dir)).unwrap();
    }
    stub(&d.p("bin"), "systemctl", systemctl);
    stub(&d.p("bin"), "busctl", busctl);
    let file = format!("hooks/{}", hook.0); // pacman runs them in the order of their names
    std::fs::copy(format!("{}/{file}", env!("CARGO_MANIFEST_DIR")), d.p(&file)).unwrap();
    // what mkinitcpio's hook does to a kernel
    let trigger = "[Trigger]\nOperation = Install\nType = Package\nTarget = *\n";
    let action = "[Action]\nWhen = PreTransaction\nExec = /usr/bin/touch /out/kernel-gone\n";
    write(&d.p("hooks/60-kernel.hook"), &format!("{trigger}{action}"));
    write(&d.p("pacman.conf"), "[options]\nSigLevel = Never\nLocalFileSigLevel = Never\nDisableSandbox\nHookDir = /hooks\n");
    write(&d.p("package/opt/made-up/file"), "");
    let info = "pkgname = made-up\npkgbase = made-up\npkgver = 1-1\npkgdesc = a test\nsize = 1\narch = any\n";
    write(&d.p("package/.PKGINFO"), info);
    let package = d.p("made-up-1-1-any.pkg.tar");
    let packed = Command::new("bsdtar").args(["-cf", &package, "-C", &d.p("package"), ".PKGINFO", "opt"]).status();
    assert!(packed.is_ok_and(|s| s.success()));
    let mut c = bwrap();
    for dir in ["/run/systemd/system", "/etc", "/opt", "/var/log", "/var/cache/pacman/pkg"] {
        c.args(["--dir", dir]);
    }
    for (from, to) in [
        (program.to_string(), hook.1),
        (d.p("bin/systemctl"), "/usr/bin/systemctl"),
        (d.p("bin/busctl"), "/usr/bin/busctl"),
        (d.p("hooks"), "/hooks"),
        (d.p("pacman.conf"), "/etc/pacman.conf"),
        (package, "/made-up-1-1-any.pkg.tar"),
    ] {
        c.args(["--ro-bind", &from, to]);
    }
    if pending {
        write(&d.p("pending"), "the rollback to snapshot 7\n");
        c.args(["--ro-bind", &d.p("pending"), "/run/labyrinth-rollback-pending"]);
    }
    c.args(["--bind", &d.p("db"), "/var/lib/pacman", "--bind", &d.p("out"), "/out"]);
    c.args(["/usr/bin/pacman", "-U", "--noconfirm", "/made-up-1-1-any.pkg.tar"]);
    let out = c.stdin(Stdio::null()).output().unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let is_in = exists(&d.p("db/local/made-up-1-1/desc"));
    assert_eq!(out.status.success(), is_in, "{said}");
    assert!(!exists(&d.p("db/db.lck")), "{said}");
    Some((is_in, exists(&d.p("out/kernel-gone")), said))
}

const FAILS: &str = "[ \"$1\" = is-system-running ] && echo running; exit 1";

#[test]
fn a_restart_under_way_stops_the_transaction_before_the_kernel_goes() {
    // systemd is at it already; and logind waits for a program first, and systemd knows nothing yet
    let logind = "for p; do case $p in PreparingForShutdown) echo 'b true';; PreparingForSleep) echo 'b false';; esac; done";
    for (systemctl, busctl) in [("[ \"$1\" = is-system-running ] && echo stopping; exit 1", "exit 1"), (FAILS, logind)] {
        let Some((is_in, gone, said)) = transaction(PACKAGE_HOOK, HOLD, systemctl, busctl, false) else { return };
        assert!(!is_in && !gone, "{said}");
        assert!(said.contains("nothing has been changed, please start this again afterwards"), "{said}");
    }
}

#[test]
fn nothing_else_stops_it() {
    let d = TempDir::new();
    write(&d.p("empty"), "");
    stub(&d.p(""), "crashes", "kill -ABRT $$");
    let no = "echo 'b false'; echo 'b false'";
    // a hold; none to be had; and a program that a power cut or a fault has broken
    for (program, systemctl, says) in [
        (HOLD, "exit 0", None),
        (HOLD, FAILS, Some("a restart is not held back meanwhile")),
        (&d.p("empty"), FAILS, None),
        (&d.p("crashes"), FAILS, None),
    ] {
        let Some((is_in, gone, said)) = transaction(PACKAGE_HOOK, program, systemctl, no, false) else { return };
        assert!(is_in && gone, "{program}: {said}");
        assert_eq!(said.contains("not held back"), says.is_some(), "{program}: {said}");
    }
}

#[test]
fn a_rollback_that_waits_for_the_restart_stops_it_and_a_broken_program_does_not() {
    let d = TempDir::new();
    write(&d.p("empty"), "");
    stub(&d.p(""), "crashes", "kill -ABRT $$");
    stub(&d.p(""), "fails", "exit 1");
    for (program, pending, goes_on) in [
        (KEEPER, true, false),
        (KEEPER, false, true),
        (&d.p("empty"), true, true),
        (&d.p("crashes"), true, true),
        (&d.p("fails"), true, true),
    ] {
        let Some((is_in, gone, said)) = transaction(ROLLBACK_HOOK, program, "exit 1", "exit 1", pending) else { return };
        assert!(is_in == goes_on && gone == goes_on, "{program}: {said}");
        let why = "restart first: the rollback to snapshot 7 waits for the restart";
        assert_eq!(said.contains(why), !goes_on, "{program}: {said}");
    }
}
