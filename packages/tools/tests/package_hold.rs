//! The two hooks that may stop pacman, 01-labyrinth-package-hold.hook and 00-labyrinth-rollback-hold.hook, in a real transaction:
//! pacman installs a made-up package in a sandbox with this computer's /usr, read-only, and stand-ins for systemctl and busctl.

mod common;

use common::{exists, read, stub, write, TempDir};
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

/// What pacman and its hooks said, the note for the desktop, and whether pacman's lock is left.
struct Left {
    said: String,
    note: String,
    locked: bool,
}

/// Package NAME VERSION in D's folder FOLDER, of what is in the folder CONTENT there: as makepkg does it, INFO being more lines
/// for its .PKGINFO.
fn package(d: &TempDir, folder: &str, content: &str, name: &str, version: &str, info: &str) {
    let content = d.p(content);
    // (as makepkg does: a package without files has no size)
    let files = std::fs::read_dir(&content).unwrap().flatten().any(|f| !f.file_name().to_str().unwrap().starts_with('.'));
    let size = u8::from(files);
    let info = format!("pkgname = {name}\npkgbase = {name}\npkgver = {version}\npkgdesc = a test\nsize = {size}\narch = any\n{info}");
    write(&format!("{content}/.PKGINFO"), &info);
    let pack = "cd \"$1\" && shopt -s nullglob && set -- \"$2\" .PKGINFO .INSTALL* [!.]* && \
                bsdtar --uid 0 --gid 0 -cf - --format=mtree --options='!all,use-set,type,uid,gid,mode,time,size,sha256,link' \"${@:2}\" | \
                gzip -cfn > .MTREE && bsdtar --uid 0 --gid 0 -cf \"$1\" .MTREE \"${@:2}\"";
    let to = d.p(&format!("{folder}/{name}-{version}-any.pkg.tar"));
    let packed = Command::new("bash").args(["-o", "pipefail", "-c", pack, "bash", &content, &to]).output().unwrap();
    assert!(packed.status.success(), "{}", String::from_utf8_lossy(&packed.stderr));
}

/// How an update that brings a kernel ends whose pacman is killed at the place KILLED, or whose images cannot be made ("fails"),
/// and how it is after the repair; "aside": after a rollback, before its restart; OLDER: in an older version started from the boot
/// menu. The kernel's package comes first, with a file that `before` has had, and `new` replaces `old`. The repair's questions are
/// answered with Enter. systemctl is a stand-in that starts the service's program, as systemd does. None where there is no sandbox.
fn kernel_update(killed: &str, older: bool) -> Option<(Left, Left)> {
    if !bwrap().arg("true").output().is_ok_and(|o| o.status.success()) || !exists("/usr/share/mkinitcpio") {
        eprintln!("skipped: bubblewrap cannot make a sandbox here, or there is no mkinitcpio");
        return None;
    }
    let d = TempDir::new();
    for dir in ["bin", "hooks", "db/local", "db/sync", "out", "repo", "old", "empty"] {
        std::fs::create_dir_all(d.p(dir)).unwrap();
    }
    let start =
        "[ \"$1\" = start ] || exit 1\nunit=${2#*@}\nlabyrinth-package-hold wait \"${unit%.service}\" >> /out/said 2>&1 < /dev/null &\n\
                 until [ -e /run/labyrinth-update/state.json ]; do sleep 0.02; done";
    let images = "[ -e /out/images ] && kill -KILL $PPID && exit; [ -e /out/fails ] && exit 1\n\
                  cp /usr/lib/modules/1.0/vmlinuz /boot/vmlinuz-made-up; echo image > /boot/initramfs-made-up.img\n\
                  [ ! -e /out/late ] || kill -KILL $PPID";
    for (name, body) in [("systemctl", start), ("busctl", "exit 1"), ("systemd-inhibit", "shift 4; exec \"$@\""), ("make-images", images)] {
        stub(&d.p("bin"), name, body);
    }
    for hook in ["01-labyrinth-package-hold.hook", "zzzz-labyrinth-package-hold.hook"] {
        std::fs::copy(format!("{}/hooks/{hook}", env!("CARGO_MANIFEST_DIR")), d.p(&format!("hooks/{hook}"))).unwrap();
    }
    let trigger = "[Trigger]\nOperation = Install\nOperation = Upgrade\nType = Path\nTarget = usr/lib/modules/*/vmlinuz\n";
    // where snap-pac takes its snapshot
    let snapshot = "sh -c 'echo \"snapshot: ${SNAP_PAC_SKIP:-taken}\" >> /out/said'";
    let first = "[Trigger]\nOperation = Install\nOperation = Upgrade\nOperation = Remove\nType = Package\nTarget = *\n";
    write(&d.p("hooks/05-snapshot.hook"), &format!("{first}[Action]\nWhen = PreTransaction\nExec = /usr/bin/{snapshot}\n"));
    let action = "[Action]\nWhen = PostTransaction\nExec = /usr/bin/make-images\n";
    write(&d.p("hooks/90-mkinitcpio-install.hook"), &format!("{trigger}{action}"));
    let conf = "[options]\nSigLevel = Never\nLocalFileSigLevel = Never\nDisableSandbox\n[lab]\nServer = file:///repo\n";
    write(&d.p("pacman.conf"), conf);
    let preset = "ALL_kver=\"/boot/vmlinuz-%PKGBASE%\"\nPRESETS=('default')\ndefault_image=\"/boot/initramfs-%PKGBASE%.img\"\n";
    write(&d.p("hook.preset"), preset);
    write(&d.p("problem.json"), "{}\n"); // an earlier update's
    for word in killed.split(' ') {
        write(&d.p(&format!("out/{word}")), "");
    }
    // what comes first is longer than the files that pacman may write in the case "unpacking"
    write(&d.p("package/usr/lib/modules/1.0/a-module"), &"module ".repeat(60_000));
    write(&d.p("package/usr/lib/modules/1.0/vmlinuz"), "a kernel");
    write(&d.p("package/usr/lib/modules/1.0/pkgbase"), "made-up\n");
    write(
        &d.p("package/.INSTALL"),
        "post_install() { [ ! -e /out/unlogged ] || { sleep 2; rm /var/log/pacman.log; }; [ ! -e /out/package ] || kill -KILL $PPID; }\n",
    );
    write(&d.p("package/opt/moved"), "moved: it was of `before`\n");
    package(&d, "repo", "package", "made-up", "1-1", "depend = first\n");
    // `first` takes a file as well, and comes before the kernel's package; `giver` gives one up that `taker` has after it
    for (file, was, now) in [("early", "before", "first"), ("given", "giver", "taker")] {
        write(&d.p(&format!("{was}-1/opt/{file}")), &format!("{file}: it is of `{was}`\n"));
        write(&d.p(&format!("{now}-2/opt/{file}")), &format!("{file}: it was of `{was}`\n"));
    }
    write(&d.p("old-1/.INSTALL"), "post_remove() { [ ! -e /out/removing ] || kill -KILL $PPID; }\n");
    write(&d.p("before-1/opt/moved"), "moved: it is of `before`\n");
    // pacman takes the old version out of its database, and cannot make the folder for the new one
    write(&d.p("taker-2/.INSTALL"), "pre_upgrade() { [ ! -e /out/lost ] || : > /var/lib/pacman/local/taker-2-1; }\n");
    write(&d.p("giver-2/.INSTALL"), "post_upgrade() { [ ! -e /out/given ] || kill -KILL $PPID; }\n");
    for (folder, content, name, version, info) in [
        ("old", "before-1", "before", "1-1", ""),
        ("old", "giver-1", "giver", "1-1", ""),
        ("old", "old-1", "old", "1-1", ""),
        ("old", "empty", "taker", "1-1", ""),
        ("repo", "empty", "before", "2-1", "depend = made-up\n"),
        ("repo", "first-2", "first", "1-1", ""),
        ("repo", "giver-2", "giver", "2-1", "depend = made-up\n"),
        ("repo", "empty", "new", "1-1", "depend = made-up\nreplaces = old\nconflict = old\n"),
        ("repo", "old-1", "old", "1-1", ""),
        ("repo", "taker-2", "taker", "2-1", "depend = giver>=2\n"),
    ] {
        package(&d, folder, content, name, version, info);
    }
    let add = "repo-add -q \"$1/lab.db.tar\" \"$1\"/*.pkg.tar";
    let added = Command::new("bash").args(["-c", add, "bash", &d.p("repo")]).output().unwrap();
    assert!(added.status.success(), "{}", String::from_utf8_lossy(&added.stderr));
    write(
        &d.p("cmdline"),
        if older { "root=UUID=1 rootflags=subvol=@/.snapshots/5/snapshot ro systemd.volatile=overlay\n" } else { "rw\n" },
    );
    let mut c = bwrap();
    for program in ["bash", "cat", "cp", "grep", "gzip", "mv", "rm", "sleep"] {
        c.args(["--symlink", &format!("/programs/{program}"), &format!("/usr/bin/{program}")]);
    }
    c.args(["--tmpfs", "/usr/lib/modules", "--tmpfs", "/usr/share/mkinitcpio"]);
    for dir in ["/run/systemd/system", "/run/labyrinth-update", "/etc", "/boot", "/var/log", "/var/cache/pacman/pkg"] {
        c.args(["--dir", dir]);
    }
    for (from, to) in [
        (HOLD.to_string(), "/usr/bin/labyrinth-package-hold"),
        (d.p("bin/systemctl"), "/usr/bin/systemctl"),
        (d.p("bin/busctl"), "/usr/bin/busctl"),
        (d.p("bin/systemd-inhibit"), "/usr/bin/systemd-inhibit"),
        (d.p("bin/make-images"), "/usr/bin/make-images"),
        (d.p("hook.preset"), "/usr/share/mkinitcpio/hook.preset"),
        (d.p("pacman.conf"), "/etc/pacman.conf"),
        (d.p("problem.json"), "/problem.json"),
        (d.p("repo"), "/repo"),
        (d.p("old"), "/old"),
        (d.p("cmdline"), "/proc/cmdline"),
    ] {
        c.args(["--ro-bind", &from, to]);
    }
    for hook in std::fs::read_dir(d.p("hooks")).unwrap().flatten() {
        let name = hook.file_name().into_string().unwrap();
        c.args(["--ro-bind", &d.p(&format!("hooks/{name}")), &format!("/usr/share/libalpm/hooks/{name}")]);
    }
    c.args(["--bind", &d.p("db"), "/var/lib/pacman", "--bind", &d.p("out"), "/out"]);
    let after = "gone() { while [ -e /run/labyrinth-update/state.json ]; do sleep 0.02; done; }\n\
                 after() {\n\
                     gone\n\
                     [ ! -e /run/labyrinth-update-problem.json ] || cp /run/labyrinth-update-problem.json /out/note$1\n\
                     [ ! -e /var/lib/pacman/db.lck ] || : > /out/locked$1\n\
                     pacman -Q >> /out/said 2>&1\n\
                     mv /out/said /out/said$1\n\
                 }";
    let script = format!(
        "{after}\n\
         pacman -U --noconfirm /old/*.tar > /dev/null 2>&1; gone; pacman -Suyw --noconfirm made-up > /dev/null 2>&1\n\
         cp /problem.json /run/labyrinth-update-problem.json; rm /out/said; sleep 1\n\
         [ ! -e /out/aside ] || : > /run/labyrinth-update-problem.json.before-rollback\n\
         ( [ ! -e /out/unpacking ] || ulimit -f 100; exec pacman -Su --noconfirm made-up ) >> /out/said 2>&1\n\
         after 1; labyrinth-package-hold end >> /out/by-hand; echo \"by hand it is $?\" >> /out/said1; rm -f /out/unpacking /out/package /out/images /out/late /out/fails /out/given /out/removing\n\
         [ ! -e /out/lost ] || rm /out/lost /var/lib/pacman/local/taker-2-1\n\
         [ ! -e /out/restart ] || rm /run/labyrinth-update-problem.json\n\
         while echo; do sleep 0.05; done 2> /dev/null | labyrinth-package-hold repair >> /out/said 2>&1; echo \"it ended with $?\" >> /out/said; after 2\n\
         pacman -Qkk >> /out/said2 2>&1; cat /opt/moved /opt/early /opt/given >> /out/said2; echo /var/lib/pacman/* >> /out/said2"
    );
    let out = c.args(["bash", "-c", &script]).stdin(Stdio::null()).output().unwrap();
    let left = |n: u8| Left {
        said: read(&d.p(&format!("out/said{n}"))) + &String::from_utf8_lossy(&out.stderr),
        note: read(&d.p(&format!("out/note{n}"))),
        locked: exists(&d.p(&format!("out/locked{n}"))),
    };
    Some((left(1), left(2)))
}

#[test]
fn an_update_that_ended_badly_leaves_a_note_and_its_command_repairs_it() {
    let (cannot_start, short) = ("This computer may not start again", "An update was cut short\"");
    let (missing, left) = ("made-up: /boot/initramfs-made-up.img is missing", "Packages of it that still have to be installed again: 6");
    let all = "\nbefore 2-1\nfirst 1-1\ngiver 2-1\nmade-up 1-1\nnew 1-1\ntaker 2-1\n";
    let some = "\nbefore 1-1\nfirst 1-1\ngiver 1-1\nmade-up 1-1\ntaker 1-1\n";
    // (that `new` was to come in place of a package that is gone nobody knows after a restart)
    let without_new = all.replace("new 1-1\n", "");
    for (killed, title, line, there, again, then) in [
        ("nowhere", "", "", all, "there is nothing to do", all),
        // the log is put away meanwhile: that the last hook has run says it
        ("unlogged", "", "", all, "there is nothing to do", all),
        ("unpacking", cannot_start, "made-up: is only half there", some, "\ninstalling made-up", all),
        ("unpacking restart", cannot_start, "made-up: is only half there", some, "\ninstalling made-up", without_new.as_str()),
        // (pacman removes first, and `old` is in the repository as well: asked for by its name, it would stay. No kernel has come yet,
        // and this system had none.)
        (
            "removing",
            cannot_start,
            "Packages of it that still have to be installed again: 7",
            "\nbefore 1-1\ngiver 1-1\nold 1-1\ntaker 1-1\n",
            "\ninstalling made-up",
            all,
        ),
        // (the files that moved would go with the update of `before`, were the packages that have them now only installed again.
        // The two are told apart by their time, in seconds)
        ("package", cannot_start, missing, some, "\ninstalling made-up", all),
        (
            "given",
            cannot_start,
            missing,
            &some.replace("before 1-1", "before 2-1").replace("giver 1-1", "giver 2-1"),
            "\nupgrading taker",
            all,
        ),
        ("lost", cannot_start, missing, &all.replace("new 1-1\n", "").replace("taker 2-1\n", ""), "\ninstalling taker", all),
        ("images", cannot_start, missing, all, "\nreinstalling made-up", all),
        ("late", short, left, all, "\nreinstalling made-up", all),
        ("fails", cannot_start, missing, all, "\nreinstalling made-up", all),
    ] {
        let Some((first, second)) = kernel_update(killed, false) else { return };
        let said = format!("{killed}: {}\n{}\n{}", first.note, first.said, second.said);
        assert!(first.note.contains(title) && first.note.is_empty() == title.is_empty(), "{said}");
        assert!(!first.locked && !second.locked, "{said}");
        assert!(first.said.contains(line) && first.said.contains("Please do not restart") != line.is_empty(), "{said}");
        assert!(first.said.contains(there), "{said}");
        assert_eq!(first.said.contains("by hand it is 0"), title.is_empty(), "{said}");
        // pacman went on after a hook that failed: the last one says it at the terminal
        assert_eq!(
            first.said.contains("Checking that every kernel can start..."),
            ["nowhere", "unlogged", "fails"].contains(&killed),
            "{said}"
        );
        assert_eq!(first.said.contains("command failed to execute correctly"), killed == "fails", "{said}");
        assert!(second.note.is_empty() && second.said.contains(again) && second.said.contains("it ended with 0"), "{said}");
        assert!(first.said.contains("snapshot: taken") && !second.said.contains("snapshot: taken"), "{said}");
        assert!(second.said.contains(then) && !second.said.contains("labyrinth-repair"), "{said}");
        let whole =
            ["moved: it was of `before`", "early: it was of `before`", "given: it was of `giver`", "taker: 3 total files, 0 altered"];
        assert!(whole.iter().all(|w| second.said.contains(w)) && !second.said.contains("No such file"), "{said}");
    }
    // where a restart throws all of it away, and where a rollback has set the system aside: nothing is judged and nothing repaired
    for (killed, older, why) in [("fails", true, "is gone after a restart"), ("fails aside", false, "has set this system aside")] {
        let Some((first, second)) = kernel_update(killed, older) else { return };
        let said = format!("{}\n{}\n{}", first.note, first.said, second.said);
        assert!(first.note == "{}\n" && second.note == first.note && !first.said.contains(missing), "{said}");
        assert!(second.said.contains(why) && second.said.contains("it ended with 1"), "{said}");
    }
}
