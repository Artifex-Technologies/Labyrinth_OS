//! labyrinth-package-hold: no restart, shutdown or sleep while pacman changes packages (LAB-197). Its help is
//! src/doc/labyrinth-package-hold.txt.
//!
//! A kernel's update takes the old kernel off /boot early and brings the new one late (four minutes in a system's first
//! update), so a restart in between left a computer that did not start. The hold covers every transaction, whoever started
//! pacman: a pacman hook (01-labyrinth-package-hold.hook, before any package changes and before snap-pac's snapshot) runs
//! `begin`, which starts labyrinth-package-hold@PID-COUNT.service and returns once logind holds; COUNT packages are changed by
//! the pacman with process number PID. The service is `wait`, which has logind hold (`Hold`: `WHAT`, `WHO`, `WHY`, mode block).
//! A service of the system, not a child of pacman: it is there when pacman is killed, and it lets go by itself then. Mode block
//! and not block-weak, which root passes: `sudo reboot` is held too.
//!
//! `wait` lets go when pacman's process has ended (a pidfd, so never another process with its number). A program that uses
//! pacman's library may go on running afterwards: there it is the lock's end as well, but not for pacman itself, which goes on
//! when somebody removes its lock, as its own message about a locked database proposes. Meanwhile `wait` writes how far pacman
//! is into `STATE`, from pacman's log.
//!
//! Two things logind does not ask the hold about. A restart planned earlier (`shutdown -r 23:00`) comes at its time whatever
//! holds, so `wait` cancels it; logind plans no new one meanwhile. And UPower puts a computer with an empty battery to sleep or
//! off with logind's skip flag, which its own polkit rule allows: without that the battery ends the same update a minute later.
//!
//! logind does not hold a sign-out, which ends the programs of the session after a few seconds, a pacman among them. The desktop
//! looks for the hold before it signs out (docs/CONTRACTS.md, "The hold while packages change"), and the update at the first
//! sign-in runs as a system service (first_components.rs). After a sign-out in the middle of an update of the graphics
//! libraries the login screen cannot start, and systemd gives it up after a few tries: `wait` starts it again at the end.
//! Ctrl+Alt+Del on such a screen goes through logind too (ctrl-alt-del.target in the system files).
//!
//! pacman goes on when there is no hold, with one exception. A restart or shutdown that is under way already can be held back no
//! more, and it would end pacman somewhere between the old kernel and the new one. Nothing has changed yet when the hook runs,
//! so `begin` stops the transaction there (`STOP`). The hook looks for that one exit code itself: a fault of this program, or a
//! file of it that a power cut left empty, must not stop the update that repairs it. Sleep that is under way is waited for: it
//! ends, and then the hold can be had.
//!
//! Where systemd is not running (a chroot: the image's build, the installer) it does nothing; in a chroot that shares /run with
//! the system around it (arch-chroot) systemctl does nothing, and what it says of that is not shown. The hold does not cover
//! the update that installs this package: pacman reads its hooks before.

use crate::sh;
use serde_json::json;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::{SocketAddr, UnixDatagram};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

pub const DOC: &str = include_str!("doc/labyrinth-package-hold.txt");
const PROG: &str = "labyrinth-package-hold";

/// The hold as logind lists it. The desktop knows it by `WHO` (docs/CONTRACTS.md).
pub const WHAT: &str = "shutdown:sleep:handle-lid-switch";
pub const WHO: &str = "Software update";
pub const WHY: &str = "Programs are being installed, updated or removed. Switching off now can leave this computer unable to start.";

/// How far the update is, for the desktop: `packages` and `done`, and the same in words as a bar item's JSON (Yggdrasil's
/// docs/INTEGRATIONS.md; labyrinth-update.conf names the file). It goes with the hold.
pub const STATE: &str = "/run/labyrinth-update/state.json";
/// There while systemd runs the system (sd_booted).
const BOOTED: &str = "/run/systemd/system";
const LOGIN_SCREEN: &str = "greetd.service";
/// The exit code with which a hook's program stops pacman before the first change: `begin` here (01-labyrinth-package-hold.hook), and
/// labyrinth-boot-keeper hold (00-labyrinth-rollback-hold.hook). No fault ends a program with it.
pub const STOP: i32 = 75;

/// What the computer is about to do.
#[derive(Clone, Copy, PartialEq)]
pub enum Going {
    /// It restarts or switches off.
    Down,
    Asleep,
    Nowhere,
}

/// The hook's part, for the pacman with process number PID: NAMES are the packages, one a line; START starts a unit and says
/// whether it did, GOING is asked when it did not.
fn begin(booted: &str, pid: i32, mut names: impl Read, start: &mut dyn FnMut(&str) -> bool, going: &mut dyn FnMut() -> Going) -> i32 {
    let mut text = vec![];
    let _ = names.read_to_end(&mut text);
    if !sh::is_dir(booted) {
        return 0;
    }
    let count = text.split(|&b| b == b'\n').filter(|l| !l.is_empty()).count();
    let unit = format!("{PROG}@{pid}-{count}.service");
    if start(&unit) {
        return 0;
    }
    let mut now = going();
    if now == Going::Asleep {
        // the seconds before it sleeps, and those after it woke up
        let until = Instant::now() + Duration::from_secs(60);
        while now == Going::Asleep && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(500));
            now = going();
        }
        if start(&unit) {
            return 0;
        }
        now = going();
    }
    if now == Going::Down {
        println!("this computer is switching off or restarting: nothing has been changed, please start this again afterwards");
        return STOP;
    }
    println!("a restart is not held back meanwhile: do not switch off or restart until this is done");
    0
}

/// What logind and systemd say of it. logind is asked first: a restart it still waits with goes on to systemd, so none is missed
/// between the two answers. A program that does not answer is not waited for long.
pub fn going() -> Going {
    let said = |argv: &[&str]| sh::output(&[&["timeout", "5"], argv].concat());
    let manager = ["org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager"];
    let logind = said(&[&["busctl", "get-property"], &manager[..], &["PreparingForShutdown", "PreparingForSleep"]].concat());
    heading(&logind, &said(&["systemctl", "is-system-running"]))
}

/// LOGIND is busctl's answer for its two properties, SYSTEMD what systemctl calls the system's state.
fn heading(logind: &str, systemd: &str) -> Going {
    let mut preparing = logind.lines().map(|l| l.trim() == "b true");
    let (down, asleep) = (preparing.next() == Some(true), preparing.next() == Some(true));
    match systemd.trim() {
        _ if down => Going::Down,
        "stopping" => Going::Down,
        _ if asleep => Going::Asleep,
        _ => Going::Nowhere,
    }
}

/// The process that made the pair of sockets SOCKET belongs to: pacman gives a hook its targets through one. None when it is
/// something else.
fn maker(socket: BorrowedFd) -> Option<i32> {
    let mut who: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let to = &mut who as *mut _ as *mut libc::c_void;
    let end = unsafe { libc::getsockopt(socket.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, to, &mut len) };
    (end == 0 && who.pid > 0).then_some(who.pid)
}

/// The process above SHELL, the hook's own (its `Exec` line).
fn above(shell: u32) -> i32 {
    let status = fs::read_to_string(format!("/proc/{shell}/status")).unwrap_or_default();
    status.lines().find_map(|l| l.strip_prefix("PPid:")?.trim().parse().ok()).unwrap_or(shell as i32)
}

/// PID and COUNT of a unit's instance name.
fn instance(what: &str) -> Option<(i32, usize)> {
    let (pid, count) = what.split_once('-')?;
    Some((pid.parse().ok().filter(|p| *p > 0)?, count.parse().ok()?))
}

/// A handle on the process PID: None when it has ended.
fn process(pid: i32) -> Option<OwnedFd> {
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

/// Whether the process ended within MS milliseconds.
fn ended(process: &OwnedFd, ms: i32) -> bool {
    let mut p = libc::pollfd { fd: process.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    unsafe { libc::poll(&mut p, 1, ms) == 1 }
}

/// logind's hold, through systemd-inhibit, which holds as long as the program it runs. That program is `cat`: a line that comes
/// back from it says that the hold is in place, and it ends with its standard input, so also when this program is killed.
struct Hold {
    inhibit: Child,
    open: Option<ChildStdin>,
}

impl Hold {
    /// None when logind does not hold.
    fn take(systemd_inhibit: &str) -> Option<Hold> {
        let mut c = Command::new(systemd_inhibit);
        c.args([format!("--what={WHAT}"), "--mode=block".into(), format!("--who={WHO}"), format!("--why={WHY}"), "cat".into()]);
        let mut inhibit = c.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().ok()?;
        let (mut open, mut back) = (inhibit.stdin.take()?, inhibit.stdout.take()?);
        let held = open.write_all(b"\n").is_ok() && matches!(back.read(&mut [0]), Ok(1));
        let hold = Hold { inhibit, open: Some(open) };
        held.then_some(hold)
    }

    /// Whether it ended by itself (somebody killed it).
    fn lost(&mut self) -> bool {
        !matches!(self.inhibit.try_wait(), Ok(None))
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.open = None;
        let _ = self.inhibit.wait();
    }
}

/// What pacman has logged since a place in its log.
struct Log {
    path: String,
    at: u64,
    /// packages done since then; None while the log cannot be read
    done: Option<usize>,
}

impl Log {
    fn from_its_end(path: &str) -> Log {
        let len = fs::metadata(path).map(|m| m.len());
        Log { path: path.into(), at: *len.as_ref().unwrap_or(&0), done: len.is_ok().then_some(0) }
    }

    /// The lines written since the last look, counted; a line still being written waits for the next.
    fn read(&mut self) {
        let new = (|| -> io::Result<Vec<u8>> {
            let mut f = fs::File::open(&self.path)?;
            f.seek(SeekFrom::Start(self.at))?;
            let mut b = vec![];
            f.read_to_end(&mut b)?;
            Ok(b)
        })();
        let Ok(new) = new else { return };
        let whole = new.iter().rposition(|&b| b == b'\n').map_or(0, |n| n + 1);
        self.at += whole as u64;
        self.done = Some(self.done.unwrap_or(0) + new[..whole].split(|&b| b == b'\n').filter(|l| changes(l)).count());
    }
}

/// Whether a line of pacman's log says that a package was changed: `[TIME] [ALPM] upgraded NAME (1-1 -> 2-1)`.
fn changes(line: &[u8]) -> bool {
    let line = String::from_utf8_lossy(line);
    let Some((_, said)) = line.split_once("] [ALPM] ") else { return false };
    ["installed", "upgraded", "reinstalled", "downgraded", "removed"].contains(&said.split(' ').next().unwrap_or_default())
}

/// `STATE`'s text while COUNT packages are changed and DONE of them are.
fn state(count: usize, done: Option<usize>) -> String {
    let mut line = json!({
        "title": "Installing, updating, removing programs",
        "note": "Leave the computer on. Restart, shut down and sleep wait until this is done."
    });
    let mut v = json!({ "packages": count, "title": WHO });
    v["text"] = match done.map(|d| d.min(count)) {
        None => "Updating".into(),
        Some(d) => {
            let percent = d * 100 / count.max(1);
            v["done"] = d.into();
            v["ring"] = percent.into();
            line["percent"] = percent.into();
            line["value"] = format!("{d} of {count}").into();
            // pacman's own last steps: the hooks, the start-up images among them
            if d == count {
                "Updating: last steps".into()
            } else {
                format!("Updating {d}/{count}").into()
            }
        }
    };
    v["lines"] = json!([line]);
    format!("{v}\n")
}

/// `STATE` for a program that is still downloading what it will install: nothing is held yet, a restart breaks nothing.
pub fn downloading() -> String {
    let line = json!({ "title": "Downloading programs and updates", "note": "This can take a while. You can go on working." });
    format!("{}\n", json!({ "title": WHO, "text": "Downloading updates", "lines": [line] }))
}

/// Written whole; a desktop that cannot show it is no reason to stop.
pub fn show(path: &str, text: &str) {
    if let Err(e) = sh::replace_file(path, text.as_bytes(), 0o644, None) {
        eprintln!("{PROG}: {path}: {e}");
    }
}

/// systemd told that the hold is in place (sd_notify's READY=1).
fn ready(socket: Option<std::ffi::OsString>) {
    let Some(name) = socket else { return };
    let address = match name.as_bytes() {
        [b'@', name @ ..] => SocketAddr::from_abstract_name(name),
        _ => SocketAddr::from_pathname(&name),
    };
    let told = address.and_then(|a| UnixDatagram::unbound()?.send_to_addr(b"READY=1", &a));
    if let Err(e) = told {
        eprintln!("{PROG}: systemd could not be told: {e}");
    }
}

/// What `wait` looks at and runs.
struct Around<'a> {
    systemd_inhibit: &'a str,
    /// there while logind has a restart or shutdown planned
    planned: &'a str,
    lock: &'a str,
    log: &'a str,
    shown: &'a str,
    /// runs a program and says whether it went well
    run: &'a dyn Fn(&[&str]) -> bool,
    ready: &'a dyn Fn(),
}

/// The service's part: until the pacman of the instance WHAT is done.
fn wait(what: &str, a: &Around) -> i32 {
    let Some((pid, count)) = instance(what) else {
        eprintln!("{PROG}: not PID-COUNT: {what}");
        return 2;
    };
    // pacman goes on when `ready` is said: it waits for `begin`, which waits for that
    let mut hold = Hold::take(a.systemd_inhibit);
    if hold.is_none() {
        eprintln!("{PROG}: logind does not hold a restart back");
        return 1;
    }
    if sh::exists(a.planned) {
        eprintln!("{PROG}: a restart or shutdown was planned; cancelled, as it could come in the middle of this");
        (a.run)(&["shutdown", "-c"]);
    }
    let gave_up = || (a.run)(&["systemctl", "--quiet", "is-failed", LOGIN_SCREEN]);
    let gave_up_before = gave_up();
    let (pacman, is_pacman) = (process(pid), fs::read(format!("/proc/{pid}/comm")).is_ok_and(|n| n == b"pacman\n"));
    // a lock that is not there now (another database folder) says nothing
    let by_lock = !is_pacman && sh::exists(a.lock);
    let mut log = Log::from_its_end(a.log);
    let mut last = state(count, log.done);
    show(a.shown, &last);
    (a.ready)();
    if let Some(pacman) = pacman {
        while !ended(&pacman, 1000) && !(by_lock && !sh::exists(a.lock)) {
            if hold.as_mut().is_some_and(Hold::lost) {
                eprintln!("{PROG}: the hold has ended before pacman; it is taken again");
                hold = None;
            }
            if hold.is_none() {
                hold = Hold::take(a.systemd_inhibit);
            }
            log.read();
            let now = state(count, log.done);
            // missing: the hold of the transaction before this one took it away after this one began
            if now != last || !sh::exists(a.shown) {
                show(a.shown, &now);
                last = now;
            }
        }
    }
    drop(hold);
    let _ = fs::remove_file(a.shown);
    if !gave_up_before && gave_up() {
        (a.run)(&["systemctl", "reset-failed", LOGIN_SCREEN]);
        (a.run)(&["systemctl", "start", LOGIN_SCREEN]);
    }
    0
}

pub fn main(args: &[String]) -> i32 {
    match args {
        [c] if c == "begin" => {
            let stdin = io::stdin().lock();
            let pid = maker(std::os::fd::AsFd::as_fd(&stdin)).unwrap_or_else(|| above(std::os::unix::process::parent_id()));
            // longer than the unit has for its start; systemctl itself would wait 90 s for a systemd that does not answer
            begin(BOOTED, pid, stdin, &mut |unit| sh::quiet(&["timeout", "20", "systemctl", "start", unit]), &mut going)
        }
        [c, what] if c == "wait" => {
            let around = Around {
                systemd_inhibit: "systemd-inhibit",
                planned: "/run/systemd/shutdown/scheduled",
                lock: crate::rollback::PACMAN_LOCK,
                log: "/var/log/pacman.log",
                shown: STATE,
                run: &|argv| sh::quiet(argv),
                ready: &|| ready(std::env::var_os("NOTIFY_SOCKET")),
            };
            wait(what, &around)
        }
        [h] if h == "-h" || h == "--help" => {
            print!("{DOC}");
            0
        }
        _ => {
            eprint!("{DOC}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{script, TempDir};
    use serde_json::Value;
    use std::sync::{mpsc, Mutex};

    fn repo(p: &str) -> String {
        fs::read_to_string(format!("{}/../../{p}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    /// A stand-in for the process a hold is for, called NAME.
    fn process_called(d: &TempDir, name: &str) -> Child {
        script(&d.p(name), "read -r _");
        let c = Command::new(d.p(name)).stdin(Stdio::piped()).spawn().unwrap();
        // the name is the new program's from its start on
        let until = Instant::now() + SOON;
        while fs::read_to_string(format!("/proc/{}/comm", c.id())).unwrap().trim() != name && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        c
    }

    /// A stand-in for systemd-inhibit: `held` is there while it runs. Like the real one it keeps systemd's socket from the
    /// program it runs.
    fn inhibit(d: &TempDir) {
        script(
            &d.p("inhibit"),
            &format!("echo \"$*\" > {0}asked; echo $$ > {0}holder; shift 4; unset NOTIFY_SOCKET; : > {0}held; \"$@\"; rm {0}held", d.p("")),
        );
    }

    struct Waiting {
        ready: mpsc::Receiver<()>,
        over: mpsc::Receiver<i32>,
        ran: std::sync::Arc<Mutex<Vec<String>>>,
    }

    impl Waiting {
        fn ran(&self) -> Vec<String> {
            self.ran.lock().unwrap().clone()
        }
    }

    /// `wait` on a thread for the process PID, with everything around it in D: `failed` there stands for a login screen that
    /// systemd gave up.
    fn waiting(d: &TempDir, pid: u32, count: usize) -> Waiting {
        let (ready, is_ready) = mpsc::channel();
        let (over, is_over) = mpsc::channel();
        let ran = std::sync::Arc::new(Mutex::new(vec![]));
        let (dir, noted) = (d.p(""), ran.clone());
        std::thread::spawn(move || {
            let p = |f: &str| format!("{dir}{f}");
            let run = |argv: &[&str]| {
                if argv.contains(&"is-failed") {
                    return sh::exists(&p("failed"));
                }
                noted.lock().unwrap().push(argv.join(" "));
                true
            };
            let around = Around {
                systemd_inhibit: &p("inhibit"),
                planned: &p("planned"),
                lock: &p("db.lck"),
                log: &p("pacman.log"),
                shown: &p("state.json"),
                run: &run,
                ready: &|| {
                    assert!(sh::exists(&p("held")), "pacman goes on once it is held");
                    ready.send(()).unwrap();
                },
            };
            let _ = over.send(wait(&format!("{pid}-{count}"), &around));
        });
        Waiting { ready: is_ready, over: is_over, ran }
    }

    fn shown(d: &TempDir) -> Value {
        // it is replaced whole, but may be away for a moment in one test
        fs::read_to_string(d.p("state.json")).map_or(Value::Null, |t| serde_json::from_str(&t).unwrap())
    }

    /// A look at the bar until it says TEXT.
    fn says(d: &TempDir, text: &str) {
        let until = Instant::now() + SOON;
        while shown(d)["text"] != text {
            assert!(Instant::now() < until, "never {text}: {}", shown(d));
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    const SOON: Duration = Duration::from_secs(20);
    const STILL: Duration = Duration::from_millis(1500);

    #[test]
    fn the_hook_starts_the_hold_for_the_pacman_that_runs_it() {
        let d = TempDir::new();
        let mut started = vec![];
        let mut start = |u: &str| {
            started.push(u.to_string());
            true
        };
        let end = begin(&d.p(""), 4711, &b"linux-cachyos\nmesa\nzlib-ng-compat\n"[..], &mut start, &mut || panic!("it holds"));
        assert_eq!((end, started), (0, vec!["labyrinth-package-hold@4711-3.service".to_string()]));
        // no systemd (a chroot): nothing to ask, and pacman goes on
        assert_eq!(begin(&d.p("none"), 4711, &b"mesa\n"[..], &mut |u| panic!("{u}"), &mut || panic!()), 0);
        // a hold that cannot be had does not stop pacman
        assert_eq!(begin(&d.p(""), 4711, &b"mesa\n"[..], &mut |_| false, &mut || Going::Nowhere), 0);
        // pacman is who made the hook's standard input, also when the hook has another parent by now
        use std::os::fd::AsFd;
        let (ours, _) = std::os::unix::net::UnixStream::pair().unwrap();
        assert_eq!(maker(ours.as_fd()), Some(std::process::id() as i32));
        assert_eq!(maker(fs::File::open("/dev/null").unwrap().as_fd()), None);
        // and else the one that runs the hook's shell
        let mut shell = process_called(&d, "shell");
        assert_eq!(above(shell.id()), std::process::id() as i32);
        shell.kill().unwrap();
        shell.wait().unwrap();
    }

    #[test]
    fn it_holds_until_a_killed_pacman_whose_lock_stays_is_gone() {
        let d = TempDir::new();
        inhibit(&d);
        fs::write(d.p("db.lck"), "").unwrap();
        fs::write(d.p("pacman.log"), "").unwrap();
        let mut child = process_called(&d, "pacman");
        let w = waiting(&d, child.id(), 2);
        w.ready.recv_timeout(SOON).unwrap();
        assert_eq!(fs::read_to_string(d.p("asked")).unwrap(), format!("--what={WHAT} --mode=block --who={WHO} --why={WHY} cat\n"));
        assert!(w.over.recv_timeout(STILL).is_err() && sh::exists(&d.p("held")));
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(w.over.recv_timeout(SOON), Ok(0));
        assert!(sh::exists(&d.p("db.lck")), "the lock is not the hold's to remove");
        assert!(!sh::exists(&d.p("held")) && !sh::exists(&d.p("state.json")));
        assert!(w.ran().is_empty(), "{:?}", w.ran());
    }

    #[test]
    fn it_ends_with_the_lock_of_another_program_that_goes_on_but_not_of_pacman() {
        let d = TempDir::new();
        inhibit(&d);
        fs::write(d.p("db.lck"), "").unwrap();
        let mut child = process_called(&d, "store");
        let w = waiting(&d, child.id(), 1);
        w.ready.recv_timeout(SOON).unwrap();
        assert_eq!(shown(&d)["text"], "Updating", "no log: how far is not known");
        assert!(shown(&d).get("done").is_none());
        fs::remove_file(d.p("db.lck")).unwrap();
        assert_eq!(w.over.recv_timeout(SOON), Ok(0));
        assert!(child.try_wait().unwrap().is_none(), "the program still runs");
        // without a lock at the start only the process counts
        let w = waiting(&d, child.id(), 1);
        w.ready.recv_timeout(SOON).unwrap();
        assert!(w.over.recv_timeout(STILL).is_err());
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(w.over.recv_timeout(SOON), Ok(0));
        // one that is gone already: ready all the same, so that nothing waits for it, and over at once
        let w = waiting(&d, child.id(), 1);
        w.ready.recv_timeout(SOON).unwrap();
        assert_eq!(w.over.recv_timeout(SOON), Ok(0));
        // pacman's own lock taken away by hand: it goes on, and so does the hold
        fs::write(d.p("db.lck"), "").unwrap();
        let mut child = process_called(&d, "pacman");
        let w = waiting(&d, child.id(), 1);
        w.ready.recv_timeout(SOON).unwrap();
        fs::remove_file(d.p("db.lck")).unwrap();
        assert!(w.over.recv_timeout(STILL).is_err());
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(w.over.recv_timeout(SOON), Ok(0));
    }

    /// `begin` where the hold is had at the start number HELD, and the computer is about to do what NEXT says, one after the
    /// other: its exit code and how often it tried.
    fn hook(held: usize, next: &[Going]) -> (i32, usize) {
        let (d, mut tried, mut next) = (TempDir::new(), 0, next.iter());
        let mut start = |_: &str| {
            tried += 1;
            tried == held
        };
        let end = begin(&d.p(""), 4711, &b"mesa\n"[..], &mut start, &mut || *next.next().unwrap());
        (end, tried)
    }

    #[test]
    fn a_restart_under_way_stops_pacman_before_it_changes_anything() {
        assert_eq!(hook(0, &[Going::Down]), (STOP, 1));
        // the seconds around sleep are waited for
        assert_eq!(hook(2, &[Going::Asleep, Going::Asleep, Going::Nowhere]), (0, 2));
        assert_eq!(hook(0, &[Going::Asleep, Going::Nowhere, Going::Nowhere]), (0, 2));
        assert_eq!(hook(0, &[Going::Asleep, Going::Down, Going::Down]), (STOP, 2));
        // it woke up, and is switched off just then
        assert_eq!(hook(0, &[Going::Asleep, Going::Nowhere, Going::Down]), (STOP, 2));
    }

    #[test]
    fn what_the_computer_is_about_to_do() {
        assert!(heading("b true\nb false", "running") == Going::Down, "logind waits for a program first");
        assert!(heading("b false\nb false", "stopping\n") == Going::Down && heading("", "stopping") == Going::Down);
        assert!(heading("b false\nb true", "degraded") == Going::Asleep);
        for systemd in ["running", "degraded", "starting", "maintenance", "offline", ""] {
            for logind in ["b false\nb false", "", "what this program does not know\nb"] {
                assert!(heading(logind, systemd) == Going::Nowhere, "{logind} {systemd}");
            }
        }
    }

    #[test]
    fn a_hold_that_somebody_ends_is_taken_again() {
        let d = TempDir::new();
        inhibit(&d);
        let mut child = process_called(&d, "pacman");
        let w = waiting(&d, child.id(), 1);
        w.ready.recv_timeout(SOON).unwrap();
        fs::remove_file(d.p("held")).unwrap();
        let holder: i32 = fs::read_to_string(d.p("holder")).unwrap().trim().parse().unwrap();
        assert_eq!(unsafe { libc::kill(holder, libc::SIGKILL) }, 0);
        let until = Instant::now() + SOON;
        while !sh::exists(&d.p("held")) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(sh::exists(&d.p("held")) && w.over.recv_timeout(STILL).is_err());
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(w.over.recv_timeout(SOON), Ok(0));
        assert!(!sh::exists(&d.p("held")));
    }

    #[test]
    fn no_hold_is_said_and_not_waited_for() {
        let d = TempDir::new();
        let mut child = process_called(&d, "pacman");
        script(&d.p("inhibit"), "exit 1");
        for _ in 0..2 {
            let w = waiting(&d, child.id(), 1);
            assert_eq!(w.over.recv_timeout(SOON), Ok(1));
            assert!(w.ready.try_recv().is_err() && !sh::exists(&d.p("state.json")));
            // and none there at all
            let _ = fs::remove_file(d.p("inhibit"));
        }
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn a_planned_restart_is_cancelled() {
        let d = TempDir::new();
        inhibit(&d);
        fs::write(d.p("planned"), "MODE=reboot\n").unwrap();
        let mut child = process_called(&d, "pacman");
        let w = waiting(&d, child.id(), 1);
        w.ready.recv_timeout(SOON).unwrap();
        assert_eq!(w.ran(), ["shutdown -c"], "before pacman goes on");
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(w.over.recv_timeout(SOON), Ok(0));
    }

    #[test]
    fn a_login_screen_given_up_meanwhile_is_started_again() {
        let again = ["systemctl reset-failed greetd.service", "systemctl start greetd.service"];
        for (before, after, wants) in [(false, true, &again[..]), (true, true, &[]), (false, false, &[])] {
            let d = TempDir::new();
            inhibit(&d);
            let set = |on: bool| {
                if on {
                    fs::write(d.p("failed"), "").unwrap()
                }
            };
            set(before);
            let mut child = process_called(&d, "pacman");
            let w = waiting(&d, child.id(), 1);
            w.ready.recv_timeout(SOON).unwrap();
            set(after);
            child.kill().unwrap();
            child.wait().unwrap();
            assert_eq!(w.over.recv_timeout(SOON), Ok(0));
            assert_eq!(w.ran(), wants, "{before} {after}");
        }
    }

    #[test]
    fn the_bar_follows_pacmans_log() {
        let d = TempDir::new();
        inhibit(&d);
        let log = |t: &str| sh::append(&d.p("pacman.log"), t.as_bytes()).unwrap();
        log("[2026-12-22T18:00:00+0000] [ALPM] upgraded before (1-1 -> 2-1)\n");
        fs::write(d.p("db.lck"), "").unwrap();
        let mut child = process_called(&d, "pacman");
        let w = waiting(&d, child.id(), 3);
        w.ready.recv_timeout(SOON).unwrap();
        assert_eq!((&shown(&d)["text"], &shown(&d)["packages"], &shown(&d)["done"]), (&"Updating 0/3".into(), &3.into(), &0.into()));
        log("[2026-12-22T18:00:01+0000] [ALPM] transaction started\n[2026-12-22T18:00:02+0000] [ALPM] upgraded mesa (1-1 -> 2-1)\n");
        log("[2026-12-22T18:00:02+0000] [ALPM-SCRIPTLET] installed by hand (no package)\n[2026-12-22T18:00:03+0000] [ALPM] remo");
        says(&d, "Updating 1/3");
        assert_eq!((&shown(&d)["ring"], &shown(&d)["lines"][0]["value"]), (&33.into(), &"1 of 3".into()));
        log("ved zlib (1-1)\n");
        says(&d, "Updating 2/3");
        // the hold before this one took the file away late
        fs::remove_file(d.p("state.json")).unwrap();
        says(&d, "Updating 2/3");
        log("[2026-12-22T18:00:04+0000] [ALPM] installed zlib-ng (1-1)\n[2026-12-22T18:00:05+0000] [ALPM] transaction completed\n");
        says(&d, "Updating: last steps");
        assert_eq!(shown(&d)["done"], 3);
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(w.over.recv_timeout(SOON), Ok(0));
    }

    #[test]
    fn systemd_hears_that_the_hold_is_in_place() {
        let d = TempDir::new();
        let path = d.p("notify");
        let socket = UnixDatagram::bind(&path).unwrap();
        socket.set_read_timeout(Some(SOON)).unwrap();
        ready(Some(path.into()));
        let mut b = [0; 32];
        let n = socket.recv(&mut b).unwrap();
        assert_eq!(&b[..n], b"READY=1");
        let name = format!("labyrinth-package-hold-test-{}", std::process::id());
        let socket = UnixDatagram::bind_addr(&SocketAddr::from_abstract_name(&name).unwrap()).unwrap();
        socket.set_read_timeout(Some(SOON)).unwrap();
        ready(Some(format!("@{name}").into()));
        let n = socket.recv(&mut b).unwrap();
        assert_eq!(&b[..n], b"READY=1");
        ready(None);
    }

    #[test]
    fn an_instance_is_a_process_and_a_number() {
        assert_eq!(instance("4711-290"), Some((4711, 290)));
        for bad in ["", "4711", "-1-2", "0-2", "x-2", "4711-", "4711-2-3"] {
            assert_eq!(instance(bad), None, "{bad}");
        }
    }

    /// The unit, the hook, the bar item and the contract say what this module does.
    #[test]
    fn the_files_around_it_fit() {
        let unit = repo("packages/tools/units/system/labyrinth-package-hold@.service");
        let has = |line: &str| assert!(unit.lines().any(|l| l == line), "{line}\n{unit}");
        for line in ["Type=notify", "ExecStart=/usr/bin/labyrinth-package-hold wait %i", "RuntimeDirectoryPreserve=yes"] {
            has(line);
        }
        // in the emergency shell it must not start sysinit.target, which ends that shell; and `systemctl isolate` must not end it
        for line in ["DefaultDependencies=no", "Conflicts=shutdown.target", "Before=shutdown.target", "IgnoreOnIsolate=yes"] {
            has(line);
        }
        has(&format!("ExecStopPost=-/usr/bin/rm -f {STATE}"));
        has(&format!("RuntimeDirectory={}", sh::base(STATE.rsplit_once('/').unwrap().0)));
        let hook = repo("packages/tools/hooks/01-labyrinth-package-hold.hook");
        let exec = format!("Exec = /usr/bin/sh -c '/usr/bin/labyrinth-package-hold begin; test $? != {STOP}'");
        for line in ["When = PreTransaction", exec.as_str(), "AbortOnFail", "NeedsTargets", "Target = *", "Type = Package"] {
            assert!(hook.lines().any(|l| l == line), "{line}");
        }
        for what in ["Install", "Upgrade", "Remove"] {
            assert!(hook.contains(&format!("\nOperation = {what}\n")), "{what}");
        }
        let bar = repo("profile/airootfs/usr/share/yggdrasil/integrations/labyrinth-update.conf");
        assert!(bar.contains("\nkind = bar-item\n") && bar.contains(&format!("\nfile = {STATE}\n")));
        assert!(!bar.lines().any(|l| l.starts_with("icon")), "with an icon of its own the item would always be there");
        // Ctrl+Alt+Del asks logind; neither unit may conflict with the restart it asks for
        let key = repo("profile/airootfs/usr/local/lib/systemd/system/ctrl-alt-del.target");
        let restart = repo("profile/airootfs/usr/lib/systemd/system/labyrinth-ctrl-alt-del.service");
        for (unit, line) in [
            (&key, "Wants=labyrinth-ctrl-alt-del.service"),
            (&key, "DefaultDependencies=no"),
            (&restart, "ExecStart=/usr/bin/systemctl reboot"),
            (&restart, "DefaultDependencies=no"),
            (&restart, "SuccessExitStatus=1"),
        ] {
            assert!(unit.lines().any(|l| l == line), "{line}\n{unit}");
        }
        // systemd's preset would put its own link before that unit
        let preset = repo("profile/airootfs/usr/lib/systemd/system-preset/50-labyrinth.preset");
        assert!(preset.lines().any(|l| l == "disable reboot.target"), "{preset}");
        let contract = repo("docs/CONTRACTS.md");
        for said in [WHAT, WHO, WHY, STATE] {
            assert!(contract.contains(&format!("`{said}`")), "{said}");
        }
        let pkgbuild = repo("packages/pkgbuilds/labyrinth-tools/PKGBUILD");
        for f in ["labyrinth-package-hold", "labyrinth-package-hold@.service", "01-labyrinth-package-hold.hook"] {
            assert!(pkgbuild.split([' ', '"', ';', '\n', '/']).any(|w| w == f), "{f}");
        }
    }

    #[test]
    fn what_the_bar_shows_fits_into_it() {
        let v: Value = serde_json::from_str(&downloading()).unwrap();
        assert_eq!(v["text"], "Downloading updates");
        assert!(v.get("packages").is_none() && v.get("done").is_none(), "nothing is changed yet");
        // more lines in the log than packages (another program's), and a transaction without any
        let of = |count, done| serde_json::from_str::<Value>(&state(count, Some(done))).unwrap();
        assert_eq!((&of(3, 5)["done"], &of(3, 5)["ring"], &of(3, 5)["text"]), (&3.into(), &100.into(), &"Updating: last steps".into()));
        assert_eq!(of(0, 0)["ring"], 0);
        // Yggdrasil's panel cuts a line's title at 40 characters and its note at 80 (packages/panel/src/addons.rs)
        for v in [v, serde_json::from_str(&state(3, Some(1))).unwrap()] {
            let line = |key: &str| v["lines"][0][key].as_str().unwrap().chars().count();
            assert!(line("title") <= 40 && line("note") <= 80, "{v}");
        }
    }
}
