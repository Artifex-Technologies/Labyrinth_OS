//! labyrinth-package-hold: no restart, shutdown or sleep while pacman changes packages (LAB-197). Its help is
//! src/doc/labyrinth-package-hold.txt.
//!
//! A kernel's update takes the old kernel off /boot early and brings the new one late (four minutes in a system's first
//! update), so a restart in between left a computer that did not start. The hold covers every transaction, whoever started
//! pacman: a pacman hook (01-labyrinth-package-hold.hook, before any package changes and before the snapshot) runs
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
//! A logind that hangs is waited for a few seconds. Then pacman goes on, and `wait` with it: it takes the hold as soon as logind
//! answers, and looks at the end all the same.
//!
//! pacman goes on when there is no hold, with one exception. A restart or shutdown that is under way already can be held back no
//! more, and it would end pacman somewhere between the old kernel and the new one. Nothing has changed yet when the hook runs,
//! so `begin` stops the transaction there (`STOP`). The hook looks for that one exit code itself: a fault of this program, or a
//! file of it that a power cut left empty, must not stop the update that repairs it. Sleep that is under way is waited for: it
//! ends, and then the hold can be had.
//!
//! How it went is said before the hold goes, so that a desktop that waits for that finds the note (update_end.rs). A hook of ours is
//! the last of all (`LAST_HOOK`): it runs `end hook`, which looks, and tells the person at the terminal too. When pacman's log says
//! that this hook has not run, or the hook was killed before it left its mark (`LOOKED`), `wait` looks. Not otherwise: with
//! `pacman -Syu && reboot` nothing may hold a moment longer than pacman runs. (The mark counts alone when somebody took the log away
//! meanwhile.) A pacman that was killed while it changed packages leaves its lock, with which nothing could be repaired: `wait` takes
//! that away.
//!
//! A power cut ends pacman, the hold and all of `/run` together, and so does a restart in spite of the note. So `begin` writes down
//! which packages are about to change, on the disk (unfinished.rs), and the last look takes that away or leaves in it what is still to
//! be repaired. `start` looks once at each start (labyrinth-update-look.service) and leaves the note again.
//!
//! Where systemd is not running (a chroot: the image's build, the installer) it does nothing; in a chroot that shares /run with
//! the system around it (arch-chroot) systemctl does nothing, and what it says of that is not shown. The hold does not cover
//! the update that installs this package: pacman reads its hooks before.

use crate::boot::{self, at, placed};
use crate::unfinished::{self, Open, Unfinished};
use crate::update_end::{self, End, Listed, Offer};
use crate::{first_components, kernel_modules};
use crate::{sh, snapshot};
use serde_json::json;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::{SocketAddr, UnixDatagram};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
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

/// The last hook of every transaction, which shows in pacman's log that it came to its end.
const LAST_HOOK: &str = "zzzz-labyrinth-package-hold.hook";
/// There when that hook has looked how the transaction ended (`end hook`), which pacman can be killed in.
const LOOKED: &str = "/run/labyrinth-update/looked";
/// The packages of the transaction, one a line, from its first hook on (`begin`): pacman's log names each only once it is done.
const TARGETS: &str = "/run/labyrinth-update/packages";
const LOG: &str = "/var/log/pacman.log";

/// What the computer is about to do.
#[derive(Clone, Copy, PartialEq)]
pub enum Going {
    /// It restarts or switches off.
    Down,
    Asleep,
    Nowhere,
}

/// The hook's part, for the pacman with process number PID: NAMES are the packages, one a line, for the file KEPT too; START starts
/// a unit and says whether it did, GOING is asked when it did not.
fn begin(
    booted: &str,
    kept: &str,
    pid: i32,
    mut names: impl Read,
    start: &mut dyn FnMut(&str) -> bool,
    going: &mut dyn FnMut() -> Going,
) -> i32 {
    let mut text = vec![];
    let _ = names.read_to_end(&mut text);
    if !sh::is_dir(booted) {
        return 0;
    }
    let count = text.split(|&b| b == b'\n').filter(|l| !l.is_empty()).count();
    let folder = kept.rsplit_once('/').map_or("", |k| k.0);
    if let Err(e) = sh::mkdir_p(folder).and_then(|_| sh::write(kept, &text)) {
        eprintln!("{PROG}: {kept}: {e}");
    }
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

/// The packages in the file at PATH (`TARGETS`).
fn targets(path: &str) -> Vec<String> {
    fs::read_to_string(path).unwrap_or_default().lines().map(String::from).collect()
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

/// Whether there is something to read from FD, or its end, within MS milliseconds. For a process: whether it has ended.
fn readable(fd: BorrowedFd, ms: i32) -> bool {
    let mut p = libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    unsafe { libc::poll(&mut p, 1, ms) == 1 }
}

/// logind's hold, through systemd-inhibit, which holds as long as the program it runs. That program is `cat`: a line that comes
/// back from it says that the hold is in place, and it ends with its standard input, so also when this program is killed. A logind
/// that hangs answers late or not at all, and nothing here waits for it.
struct Hold {
    inhibit: Child,
    open: Option<ChildStdin>,
    back: ChildStdout,
    held: bool,
}

#[derive(PartialEq)]
enum Held {
    Yes,
    /// logind has not answered yet
    Asked,
    /// logind refused, or somebody ended the hold
    No,
}

impl Hold {
    /// logind asked to hold. None when that cannot even be asked.
    fn ask(systemd_inhibit: &str) -> Option<Hold> {
        let mut c = Command::new(systemd_inhibit);
        c.args([format!("--what={WHAT}"), "--mode=block".into(), format!("--who={WHO}"), format!("--why={WHY}"), "cat".into()]);
        let mut inhibit = c.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().ok()?;
        let (mut open, back) = (inhibit.stdin.take()?, inhibit.stdout.take()?);
        let _ = open.write_all(b"\n"); // when it has ended already, `state` says so
        Some(Hold { inhibit, open: Some(open), back, held: false })
    }

    /// How it is with it. An answer that has not come is waited for MS milliseconds.
    fn state(&mut self, ms: i32) -> Held {
        if !self.held && readable(self.back.as_fd(), ms) {
            self.held = matches!(self.back.read(&mut [0]), Ok(1));
            if !self.held {
                return Held::No;
            }
        }
        match self.inhibit.try_wait() {
            Ok(None) if self.held => Held::Yes,
            Ok(None) => Held::Asked,
            _ => Held::No,
        }
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.open = None;
        if !self.held {
            let _ = self.inhibit.kill(); // it may wait for logind for long
        }
        let _ = self.inhibit.wait();
    }
}

/// What pacman has logged since a place in its log.
struct Log {
    path: String,
    at: u64,
    /// packages done since then; None while the log cannot be read
    done: Option<usize>,
    /// a transaction has begun to change packages
    begun: bool,
    /// its last hook has run
    ended: bool,
    /// the packages that it has removed
    removed: Vec<String>,
}

impl Log {
    fn from_its_end(path: &str) -> Log {
        let len = fs::metadata(path).map(|m| m.len());
        Log { done: len.is_ok().then_some(0), ..Log::from(path, len.unwrap_or(0)) }
    }

    fn from(path: &str, at: u64) -> Log {
        Log { path: path.into(), at, done: None, begun: false, ended: false, removed: vec![] }
    }

    /// The lines written since the last look; one still being written waits for the next.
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
        for line in new[..whole].split(|&b| b == b'\n').map(String::from_utf8_lossy) {
            let said = line.split_once("] [ALPM] ").map_or("", |l| l.1);
            if changes(said) {
                self.done = Some(self.done.unwrap_or(0) + 1);
                self.removed.extend(said.strip_prefix("removed ").and_then(|s| s.split(' ').next()).map(String::from));
            } else if said == "transaction started" {
                (self.begun, self.ended) = (true, false);
                self.removed.clear();
            } else if said.starts_with(&format!("running '{LAST_HOOK}'")) {
                self.ended = true;
            }
        }
        self.done = self.done.or(Some(0));
    }

    /// Whether what was read is not there any more: the log was put away or emptied, and pacman writes on where nobody sees it.
    fn lost(&self) -> bool {
        fs::metadata(&self.path).map_or(true, |m| m.len() < self.at)
    }
}

/// Whether pacman's log SAID that a package was changed: `[TIME] [ALPM] upgraded NAME (1-1 -> 2-1)`.
fn changes(said: &str) -> bool {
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

/// Whether this is an overlay (the live medium, an older version started from the boot menu): what is changed here goes with the
/// restart, and /boot is another system's.
pub fn thrown_away() -> bool {
    kernel_modules::on_overlay(kernel_modules::MODULES) || boot::volatile_session(&sh::cat("/proc/cmdline").unwrap_or_default())
}

/// Whether a rollback has set this system aside: what is wrong with it is no reason against the restart it waits for.
fn set_aside() -> bool {
    sh::exists(&update_end::put_away(update_end::PROBLEM))
}

/// Whether it is judged here how a transaction ends. Not where all is thrown away or a rollback has set the system aside, and not in a
/// chroot, which shares /run with the running system but is another one.
fn judged() -> bool {
    kernel_modules::running_system() && !thrown_away() && !set_aside()
}

/// The note for the desktop about a transaction with the packages TARGETS that ended so. It is under way no more then.
fn look(end: End, targets: &[String]) {
    if judged() {
        look_at("", end, targets, update_end::PROBLEM);
    }
}

/// `look` at the system at ROOT, with the note at PATH.
fn look_at(root: &str, end: End, targets: &[String], path: &str) {
    // The log can be elsewhere (`LogFile` in pacman.conf), or on a disk that was full: a pacman that was killed seems to have changed
    // nothing then.
    let left = if end == End::Unbegun && changed(root) { settle(root) } else { vec![] };
    let (end, targets) = if left.is_empty() { (end, targets) } else { (End::Cut, &left[..]) };
    snapshot::over(root, end != End::Unbegun);
    update_end::look(root, end, targets, Some(path));
    close(root, end);
}

/// Asks pacman what the repositories say of the packages NAMES, in English whatever the person's language is: `offers` reads it.
fn about(names: &[&str]) -> Command {
    let mut pacman = Command::new("pacman");
    pacman.arg("-Si").args(names).env("LC_ALL", "C");
    pacman
}

/// Of each package that `pacman -Si` SAID something about, in English: what it replaces, and what it cannot be installed beside.
fn offers(said: &str) -> Vec<Offer> {
    let mut all: Vec<Offer> = vec![];
    for (key, value) in said.lines().filter_map(|l| l.split_once(':')) {
        let names = value.split_whitespace();
        match (key.trim_end(), all.last_mut()) {
            ("Name", _) => all.push(Offer { name: value.trim().into(), ..Offer::default() }),
            ("Replaces", Some(o)) => o.replaces = names.filter_map(|n| n.split(['<', '>', '=']).next()).map(String::from).collect(),
            // (with some versions only: it can be there in another one)
            ("Conflicts With", Some(o)) => o.conflicts = names.filter(|n| !n.contains(['<', '>', '='])).map(String::from).collect(),
            _ => {}
        }
    }
    all
}

/// The files of the packages NAMES in the versions that the lists have (`update_end::Around::files`). They are in the packages themselves,
/// which come into pacman's cache for that, as they do for the update right after. Without what they need: that is the update's to find.
fn brought(names: &[&str]) -> Option<Listed> {
    println!("Fetching the packages first, to see which files they have...");
    if sh::status(&[&["pacman", "-Swdd", "--noconfirm", "--"], names].concat()) != 0 {
        return None;
    }
    let ask = |argv: &[&str]| {
        let (code, said) = sh::capture(argv, sh::Io::Inherit);
        (code == 0).then(|| String::from_utf8_lossy(&said).into_owned())
    };
    let places = ask(&[&["pacman", "-Spdd", "--noconfirm", "--"], names].concat())?;
    // (one that is not in the cache has the address of its server)
    let places: Option<Vec<&str>> = places.lines().map(|l| l.strip_prefix("file://")).collect();
    let said = ask(&[&["pacman", "-Qlp", "--"], &places?[..]].concat())?;
    Some(files_of(&said))
}

/// What `pacman -Ql` SAID: the files and folders, each with its package and without the first slash.
fn files_of(said: &str) -> Listed {
    said.lines().filter_map(|l| l.split_once(" /")).map(|(name, f)| (name.to_string(), f.to_string())).collect()
}

/// What is left of a transaction that was cut short, which was to change the packages BEFORE, each with whether it was installed then:
/// those that have to be installed again, and those of them that were lost. THERE tells which are installed now, and REMOVED are those
/// that pacman says it has removed.
fn cut(before: &[(String, bool)], there: &dyn Fn(&String) -> bool, removed: &[String]) -> (Vec<String>, Vec<String>) {
    // One that is gone was to go when pacman says that it has removed it. Without that it was lost between its old version and its new
    // one: pacman takes the old one out of its database first. One that was not there before was to come, and may be all that is left
    // of the one it replaces.
    let left: Vec<_> = before.iter().filter(|(name, _)| there(name) || !removed.contains(name)).collect();
    let lost = left.iter().filter(|(name, was)| *was && !there(name)).map(|p| p.0.clone()).collect();
    (left.into_iter().map(|p| p.0.clone()).collect(), lost)
}

/// KEPT for the system at ROOT. When that cannot be written (a full disk), the note in /run still names the packages, until a restart, but
/// nothing says which of them were lost: `repair` takes such a one for one that was still to come.
fn keep(root: &str, kept: &Unfinished) {
    if let Err(e) = kept.write(root) {
        eprintln!("{PROG}: {}: {e}", at(root, unfinished::FILE));
    }
}

/// Whether pacman's database at ROOT is another one than before the transaction that is under way.
fn changed(root: &str) -> bool {
    Unfinished::read(root).open.is_some_and(|open| open.changed(&update_end::known(root)))
}

/// The transaction that was under way at ROOT has ended so, and what is left of it is written down. Only for the one that it was: a look
/// for another reason (a start, an undo) can end while a pacman is at work, and a power cut would go unnoticed.
fn close(root: &str, end: End) {
    let mut kept = Unfinished::read(root);
    if kept.open.take().is_none() {
        return;
    }
    if end == End::Whole {
        // What it wrote is on the disk before nothing there says any more that it was under way. A power cut leaves empty files else.
        for path in ["/", "/boot"].map(|p| at(root, p)) {
            // (a person can have /boot mounted read-only: then nothing was written there)
            let nothing = |e: &io::Error| matches!(e.raw_os_error(), Some(libc::ENOENT | libc::EROFS));
            if let Some(e) = boot::sync_fs(&path).err().filter(|e| !nothing(e)) {
                eprintln!("{PROG}: {path}: {e}"); // (the next start judges it)
                return;
            }
        }
    }
    keep(root, &kept);
}

/// The transaction at ROOT that nobody saw the end of, when there was one: the power went, or its pacman was killed with the hold. When
/// it had begun to change its packages, these have to be installed again. (One of them can have missed a file for a long time. Then they
/// are named also when it was cut off before its first change, and `repair` does no harm.)
fn settle(root: &str) -> Vec<String> {
    let Some(open) = Unfinished::read(root).open else { return vec![] };
    let (mut left, mut lost, now) = (vec![], vec![], update_end::known(root));
    let mut log = Log::from(&at(root, LOG), open.log);
    log.read();
    // (each of these can be on the disk without the others when the power goes)
    let names: Vec<_> = open.packages.iter().map(|p| p.0.clone()).collect();
    if log.begun || open.changed(&now) || update_end::misses_a_file(root, &names) {
        let before: Vec<_> = open.packages.iter().map(|(name, was)| (name.clone(), was.is_some())).collect();
        (left, lost) = cut(&before, &|name| now.contains_key(name), &log.removed);
    }
    settled(root, &open, &left, lost);
    left
}

/// Written down: of the transaction OPEN at ROOT, which is over, these are LEFT, and these of them LOST. That took a while to find out. A
/// pacman that began meanwhile has done the same before it wrote down its own, which stays.
fn settled(root: &str, open: &Open, left: &[String], lost: Vec<String>) {
    let mut kept = Unfinished::read(root);
    if kept.open.as_ref() != Some(open) {
        return;
    }
    kept.open = None;
    kept.left.extend(left.iter().cloned());
    kept.lost.extend(lost);
    keep(root, &kept);
}

/// Written down before pacman goes on: it is about to change the packages NAMES at ROOT.
fn open(root: &str, names: &[String]) {
    settle(root);
    let (mut kept, known) = (Unfinished::read(root), update_end::known(root));
    let packages = names.iter().map(|name| (name.clone(), known.get(name).cloned())).collect();
    kept.open = Some(Open { packages, log: fs::metadata(at(root, LOG)).map_or(0, |m| m.len()) });
    keep(root, &kept);
}

/// At each start: whether an update was cut short before it, and whether the installed kernels have what they start with.
fn start() -> i32 {
    if sh::euid() != 0 {
        eprintln!("{PROG}: {}", sh::needs_root());
        return 1;
    }
    if !judged() {
        return 0;
    }
    first_components::let_go_of(crate::rollback::PACMAN_LOCK);
    at_start("", update_end::PROBLEM, sh::exists(crate::rollback::PACMAN_LOCK));
    0
}

/// The look at the start of the system at ROOT, with the note at PATH, unless pacman is BUSY already: what that changes is looked at when
/// it ends. `labyrinth-boot-keeper check` comes right before this and has read the images on /boot, which is not done twice.
fn at_start(root: &str, path: &str, busy: bool) {
    let checked = placed::take_checked(root);
    if busy {
        return;
    }
    let open = Unfinished::read(root).open;
    let left = settle(root);
    let (end, targets) = match open {
        _ if !left.is_empty() => (End::Cut, left),
        // None of its packages had changed, but mkinitcpio's hook before it can have taken a start-up image away.
        Some(open) => (End::Unbegun, open.packages.into_iter().map(|p| p.0).collect()),
        // What is spare was said after the update that did not finish it.
        None => (End::Repaired, left),
    };
    snapshot::ended(root, end != End::Unbegun);
    let there = |uki: &str| match &checked {
        Some(bad) => !bad.iter().any(|b| b == uki),
        None => placed::is_there(root, uki),
    };
    update_end::look_with(root, end, &targets, Some(path), &there);
}

/// `end` by hand, or `repair`: what is wrong with this system, or its REPAIR. The exit code is 0 when it can be restarted.
fn by_hand(repair: bool) -> i32 {
    let refused = if sh::euid() != 0 {
        sh::needs_root()
    } else if thrown_away() {
        "what is changed here is gone after a restart. Start the system itself and run this there. When it does not start: \
         labyrinth-rescue, on the USB stick, puts it back to how it was before the update"
            .into()
    } else if set_aside() {
        "a rollback has set this system aside: please restart (labyrinth-rollback undo keeps it instead, if it can still start)".into()
    } else {
        String::new()
    };
    if !refused.is_empty() {
        eprintln!("{PROG}: {refused}");
        return 1;
    }
    // In the rescue's shell the note is another system's, the stick's: there it is only said.
    let note = kernel_modules::running_system().then_some(update_end::PROBLEM);
    let look = |end, targets: &[String]| update_end::look("", end, targets, note);
    first_components::let_go_of(crate::rollback::PACMAN_LOCK);
    if sh::exists(crate::rollback::PACMAN_LOCK) {
        eprintln!("{PROG}: {}", update_end::BUSY);
        return 1;
    }
    let left = settle("");
    if !repair {
        return i32::from(!look(if left.is_empty() { End::Unbegun } else { End::Cut }, &left));
    }
    let names = |argv: &[&str]| {
        let (_, names) = sh::capture(&[&["pacman"], argv].concat(), sh::Io::Inherit);
        String::from_utf8_lossy(&names).lines().map(String::from).collect()
    };
    // Ctrl+C ends pacman after the package it is at, unless this program ends before it: then pacman loses its terminal and is
    // killed in the middle of the package.
    sh::catch_signals();
    let around = update_end::Around {
        known: &|| names(&["-Slq"]),
        brings: &|of| names(&[&["-Su", "--print-format", "%n", "--noconfirm", "--"], of].concat()),
        offers: &|names| {
            let said = about(names).output().map(|o| o.stdout).unwrap_or_default();
            offers(&String::from_utf8_lossy(&said))
        },
        files: &brought,
        run: &|argv, snapshot| sh::status_with(argv, if snapshot { &[] } else { &[("SNAP_PAC_SKIP", "y")] }),
        stopped: &sh::interrupted,
        again: &|| {
            eprint!("That did not work with the lists of packages as they are. Fetch new ones and try once more? [y/N] ");
            matches!(sh::answer().as_deref(), Some("y" | "Y" | "yes"))
        },
        look: &look,
        say: &|line| println!("{line}"),
    };
    update_end::repair("", note.unwrap_or_default(), &around)
}

/// What `wait` looks at and runs.
struct Around<'a> {
    systemd_inhibit: &'a str,
    /// there while logind has a restart or shutdown planned
    planned: &'a str,
    lock: &'a str,
    log: &'a str,
    shown: &'a str,
    looked: &'a str,
    targets: &'a str,
    /// writes down which packages were lost
    lose: &'a dyn Fn(Vec<String>),
    /// whether pacman runs `LAST_HOOK`; without it nobody can tell that a transaction was cut short
    last_hook: &'a dyn Fn() -> bool,
    /// the names of the installed packages
    installed: &'a dyn Fn() -> Vec<String>,
    /// looks at what pacman left, and is told how it ended
    look: &'a dyn Fn(End, &[String]),
    /// runs a program and says whether it went well
    run: &'a dyn Fn(&[&str]) -> bool,
    /// says that logind holds
    ready: &'a dyn Fn(),
    /// how long `begin` surely waits for that
    patience: Duration,
}

/// The service's part: until the pacman of the instance WHAT is done.
fn wait(what: &str, a: &Around) -> i32 {
    let Some((pid, count)) = instance(what) else {
        eprintln!("{PROG}: not PID-COUNT: {what}");
        return 2;
    };
    // All of this before logind is asked: when that takes long, pacman goes on meanwhile.
    let gave_up = || (a.run)(&["systemctl", "--quiet", "is-failed", LOGIN_SCREEN]);
    let gave_up_before = gave_up();
    let (pacman, is_pacman) = (process(pid), fs::read(format!("/proc/{pid}/comm")).is_ok_and(|n| n == b"pacman\n"));
    // a lock that is not there now (another database folder) says nothing
    let by_lock = !is_pacman && sh::exists(a.lock);
    let mut log = Log::from_its_end(a.log);
    let mut last = String::new();
    let _ = fs::remove_file(a.looked);
    let mut targets = targets(a.targets);
    let there = (a.installed)();
    let before: Vec<_> = targets.iter().map(|t| (t.clone(), there.contains(t))).collect();
    let asked = Instant::now();
    let mut hold = Hold::ask(a.systemd_inhibit);
    let mut told = false;
    loop {
        let held = hold.as_mut().map_or(Held::No, |h| h.state(200));
        if held == Held::No {
            if !told && asked.elapsed() < a.patience {
                eprintln!("{PROG}: logind does not hold a restart back");
                return 1; // `begin` finds out why
            }
            if hold.as_ref().is_some_and(|h| h.held) {
                eprintln!("{PROG}: the hold has ended before pacman; it is taken again");
            }
            hold = Hold::ask(a.systemd_inhibit);
        }
        log.read();
        let now = state(count, log.done);
        // missing: the hold of the transaction before this one took it away after this one began
        if now != last || !sh::exists(a.shown) {
            show(a.shown, &now);
            last = now;
        }
        if held == Held::Yes && !told {
            if sh::exists(a.planned) {
                eprintln!("{PROG}: a restart or shutdown was planned; canceled, as it could come in the middle of this");
                (a.run)(&["shutdown", "-c"]);
            }
            // pacman goes on now: it waits for `begin`, which waits for this
            (a.ready)();
            told = true;
            continue;
        }
        let over = |ms| pacman.as_ref().is_none_or(|p| readable(p.as_fd(), ms)) || by_lock && !sh::exists(a.lock);
        if over(if held == Held::Asked { 0 } else { 1000 }) {
            break;
        }
    }
    log.read();
    let looked = fs::remove_file(a.looked).is_ok();
    let whole = log.ended || looked && log.lost();
    let end = match (log.begun, whole) {
        (_, true) => End::Whole,
        (false, _) => End::Unbegun,
        _ if !(a.last_hook)() => End::Whole,
        _ => {
            eprintln!("{PROG}: pacman ended before its last hook");
            let there = (a.installed)();
            let (left, lost) = cut(&before, &|name| there.contains(name), &log.removed);
            targets = left;
            (a.lose)(lost);
            End::Cut
        }
    };
    // Not twice: `pacman -Syu && systemctl reboot` finds the hold gone.
    if !looked || !whole {
        (a.look)(end, &targets);
    }
    // (the next pacman writes down what it is about to do: not before that look is over)
    first_components::let_go_of(a.lock);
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
            // A logind that hangs: pacman goes on after this, and the service goes on trying.
            let start = &mut |unit: &str| sh::quiet(&["timeout", "15", "systemctl", "start", unit]);
            let end = begin(BOOTED, TARGETS, pid, stdin, start, &mut going);
            if end == 0 && sh::is_dir(BOOTED) && judged() {
                open("", &targets(TARGETS));
            }
            end
        }
        [c, what] if c == "wait" => {
            let around = Around {
                systemd_inhibit: "systemd-inhibit",
                planned: "/run/systemd/shutdown/scheduled",
                lock: crate::rollback::PACMAN_LOCK,
                log: LOG,
                shown: STATE,
                looked: LOOKED,
                targets: TARGETS,
                lose: &|lost| {
                    let mut kept = Unfinished::read("");
                    kept.lost.extend(lost);
                    keep("", &kept);
                },
                last_hook: &|| update_end::hook_runs("", LAST_HOOK),
                installed: &|| update_end::installed(""),
                look: &look,
                run: &|argv| sh::quiet(argv),
                ready: &|| ready(std::env::var_os("NOTIFY_SOCKET")),
                patience: Duration::from_secs(8), // less than `begin` has, which starts first
            };
            wait(what, &around)
        }
        [c, h] if c == "end" && h == "hook" => {
            if sh::is_dir(BOOTED) {
                look(End::Whole, &targets(TARGETS));
                let _ = fs::write(LOOKED, "");
            }
            0
        }
        [c] if c == "start" => start(),
        [c] if c == "end" || c == "repair" => by_hand(c == "repair"),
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
    use crate::update_end::tests::{with_unified_images, written_down};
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
        waiting_for(d, pid, count, SOON)
    }

    /// The same where pacman goes on without a hold after PATIENCE.
    fn waiting_for(d: &TempDir, pid: u32, count: usize, patience: Duration) -> Waiting {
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
                looked: &p("looked"),
                targets: &p("targets"),
                lose: &|lost| fs::write(p("lost"), lost.join("\n")).unwrap(),
                last_hook: &|| sh::exists(&p("last.hook")),
                installed: &|| targets(&p("installed")),
                look: &|end, targets| {
                    assert!(sh::exists(&p("held")) || sh::exists(&p("hangs")), "the note is there when the hold goes");
                    if sh::exists(&p("db.lck")) {
                        fs::write(p("locked"), "").unwrap();
                    }
                    fs::write(p("end"), format!("{end:?} {}", targets.join(" "))).unwrap();
                },
                run: &run,
                ready: &|| {
                    assert!(sh::exists(&p("held")), "pacman goes on once it is held");
                    ready.send(()).unwrap();
                },
                patience,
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
    fn what_a_repository_says_of_its_packages() {
        let said = "Repository      : one\nName            : new\nDescription     : Name: it is new\n\
                    Conflicts With  : old  other<2\nReplaces        : old  older<2\nDepends On      : needed\n\n\
                    Name            : last\nConflicts With  : None\nReplaces        : None\n";
        let words = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
        let offer = |name: &str, replaces: &[&str], conflicts: &[&str]| Offer {
            name: name.into(),
            replaces: words(replaces),
            conflicts: words(conflicts),
        };
        assert_eq!(
            offers(said),
            [offer("new", &["old", "older"], &["old"]), offer("last", &["None"], &["None"])],
            "nothing is called None"
        );
        assert!(offers("").is_empty());
        let asked = about(&["mesa", "zlib"]);
        assert_eq!(asked.get_args().collect::<Vec<_>>(), ["-Si", "mesa", "zlib"]);
        assert!(asked.get_envs().any(|e| e == ("LC_ALL".as_ref(), Some("C".as_ref()))), "a person can have pacman in German");
        let listed = files_of("mesa /usr/\nmesa /usr/lib/a b, c /d\nzlib /opt/z\n");
        assert_eq!(listed, [("mesa", "usr/"), ("mesa", "usr/lib/a b, c /d"), ("zlib", "opt/z")].map(|(n, f)| (n.into(), f.into())));
    }

    #[test]
    fn the_hook_starts_the_hold_for_the_pacman_that_runs_it() {
        let d = TempDir::new();
        let mut started = vec![];
        let mut start = |u: &str| {
            started.push(u.to_string());
            true
        };
        let end = begin(&d.p(""), &d.p("run/targets"), 4711, &b"linux-cachyos\nmesa\nzlib-ng-compat\n"[..], &mut start, &mut || {
            panic!("it holds")
        });
        assert_eq!((end, started), (0, vec!["labyrinth-package-hold@4711-3.service".to_string()]));
        assert_eq!(targets(&d.p("run/targets")), ["linux-cachyos", "mesa", "zlib-ng-compat"]);
        // no systemd (a chroot): nothing to ask, and pacman goes on
        assert_eq!(begin(&d.p("none"), &d.p("none/targets"), 4711, &b"mesa\n"[..], &mut |u| panic!("{u}"), &mut || panic!()), 0);
        assert!(!sh::exists(&d.p("none")));
        // a hold that cannot be had does not stop pacman
        assert_eq!(begin(&d.p(""), &d.p("run/targets"), 4711, &b"mesa\n"[..], &mut |_| false, &mut || Going::Nowhere), 0);
        // pacman is who made the hook's standard input, also when the hook has another parent by now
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
        assert!(!sh::exists(&d.p("db.lck")), "nobody else could install anything with it there");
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
        // one that is gone already: over at once, so that nothing waits for it, whether logind has answered by then or not
        fs::write(d.p("hangs"), "").unwrap();
        let w = waiting(&d, child.id(), 1);
        assert_eq!(w.over.recv_timeout(SOON), Ok(0));
        fs::remove_file(d.p("hangs")).unwrap();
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
        let end = begin(&d.p(""), &d.p("run/targets"), 4711, &b"mesa\n"[..], &mut start, &mut || *next.next().unwrap());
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

    /// A logind that hangs for as long as `hangs` is there; what asks it meanwhile gives up after so many SECONDS, as
    /// systemd-inhibit does.
    fn hangs(d: &TempDir, seconds: u32) {
        inhibit(d);
        fs::rename(d.p("inhibit"), d.p("answers")).unwrap();
        fs::write(d.p("hangs"), "").unwrap();
        let body = "for i in $(seq {1}); do [ -e {0}hangs ] || exec {0}answers \"$@\"; sleep 0.1; done; exit 1";
        script(&d.p("inhibit"), &body.replace("{0}", &d.p("")).replace("{1}", &(10 * seconds).to_string()));
    }

    #[test]
    fn a_logind_that_hangs_gets_the_hold_later_and_the_look_is_not_lost() {
        let d = TempDir::new();
        hangs(&d, 1);
        fs::write(d.p("pacman.log"), "").unwrap();
        let mut child = process_called(&d, "pacman");
        let w = waiting_for(&d, child.id(), 1, Duration::from_millis(500));
        // it has given up once by then, and is asked again
        assert!(w.ready.recv_timeout(Duration::from_secs(3)).is_err() && w.over.try_recv().is_err());
        assert_eq!(shown(&d)["text"], "Updating 0/1", "the bar shows it all the same");
        fs::remove_file(d.p("hangs")).unwrap();
        w.ready.recv_timeout(SOON).unwrap();
        assert!(sh::exists(&d.p("held")) && w.over.recv_timeout(STILL).is_err());
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(w.over.recv_timeout(SOON), Ok(0));
        assert!(!sh::exists(&d.p("held")));
        // it never answers: how it ended is looked at nevertheless, and at once
        hangs(&d, 60);
        let mut child = process_called(&d, "pacman");
        let w = waiting_for(&d, child.id(), 1, 3 * SOON);
        assert!(w.ready.recv_timeout(STILL).is_err());
        fs::write(d.p("last.hook"), "").unwrap();
        fs::write(d.p("pacman.log"), "[T] [ALPM] transaction started\n").unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(w.over.recv_timeout(SOON), Ok(0));
        assert!(fs::read_to_string(d.p("end")).unwrap().starts_with("Cut"));
        // one that refuses at once (it is switching off): `begin` waits for the answer, and asks what is going on
        script(&d.p("inhibit"), "exit 1");
        let w = waiting(&d, std::process::id(), 1);
        assert_eq!(w.over.recv_timeout(SOON), Ok(1));
        assert!(!sh::exists(&d.p("state.json")));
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
    fn a_pacman_that_ends_before_its_last_hook_was_cut_short() {
        let begun = "[T] [ALPM] transaction started\n";
        let done = "[T] [ALPM] removed old (1-1)\n[T] [ALPM] upgraded mesa (1-1 -> 2-1)\n[T] [ALPM] transaction completed\n";
        let last = format!("[T] [ALPM] running '{LAST_HOOK}'...\n");
        let other = "[T] [ALPM] running '90-mkinitcpio-install.hook'...\n";
        let whole = [begun, done, other, &last].concat();
        // `new` replaces `old`: one of them is gone already and the other has not come
        let all = "mesa new old zlib";
        for (log, hook, says) in [
            (whole.as_str(), true, format!("Whole {all}")),
            // stopped by a hook before the first change, or killed in one
            ("", true, format!("Unbegun {all}")),
            (&[begun, done, other].concat(), true, "Cut mesa new zlib".into()),
            // nobody has said that `old` was removed: it was lost between its two versions (in the transaction before it was)
            (begun, true, format!("Cut {all}")),
            (&[begun, "[T] [ALPM] removed older (1-1)\n"].concat(), true, format!("Cut {all}")),
            (&[&whole, begun].concat(), true, format!("Cut {all}")),
            // the hook went with its package, in this very transaction
            (&[begun, done, other].concat(), false, format!("Whole {all}")),
        ] {
            let d = TempDir::new();
            inhibit(&d);
            fs::write(d.p("pacman.log"), begun).unwrap(); // from before
            fs::write(d.p("db.lck"), "").unwrap();
            fs::write(d.p("targets"), "mesa\nnew\nold\nzlib\n").unwrap();
            fs::write(d.p("installed"), "bash\nmesa\nold\nzlib\n").unwrap();
            if hook {
                fs::write(d.p("last.hook"), "").unwrap();
            }
            let mut child = process_called(&d, "pacman");
            let w = waiting(&d, child.id(), 1);
            w.ready.recv_timeout(SOON).unwrap();
            fs::write(d.p("installed"), "bash\nmesa\nzlib\n").unwrap();
            // and it ends at once: the last lines are read all the same
            fs::OpenOptions::new().append(true).open(d.p("pacman.log")).unwrap().write_all(log.as_bytes()).unwrap();
            child.kill().unwrap();
            child.wait().unwrap();
            assert_eq!(w.over.recv_timeout(SOON), Ok(0));
            assert_eq!(fs::read_to_string(d.p("end")).unwrap(), says, "{log}");
            // `old` alone: `new` never was there, and the others are
            let lost = match says.split_once(' ').unwrap() {
                ("Cut", names) => Some(if names == all { "old" } else { "" }),
                _ => None,
            };
            assert_eq!(fs::read_to_string(d.p("lost")).ok().as_deref(), lost, "{log}");
            assert!(!sh::exists(&d.p("db.lck")), "a killed pacman's lock stops the repair: {log}");
            assert!(sh::exists(&d.p("locked")), "no other pacman comes before the look is over: {log}");
        }
    }

    #[test]
    fn a_transaction_that_the_power_cut_off_is_known_at_the_next_start() {
        let local = |name: &str| format!("var/lib/pacman/local/{name}/desc");
        let put = |d: &TempDir, path: &str, text: &str| {
            fs::create_dir_all(d.p(path.rsplit_once('/').unwrap().0)).unwrap();
            fs::write(d.p(path), text).unwrap();
        };
        let removed = "[T] [ALPM] transaction started\n[T] [ALPM] removed old (1-1)\n";
        let set = |names: &str| names.split_whitespace().map(String::from).collect();
        // mesa is about to be updated, old to be removed, new to come and zlib to be installed again
        for (what, log, left, lost) in [
            ("nothing", "", "", ""),
            ("nothing", "[T] [ALPM] running '60-mkinitcpio-remove.hook'...\n", "", ""),
            // (a package's script before its first file)
            ("nothing", "[T] [ALPM] transaction started\n", "mesa new old zlib", ""),
            ("a file", "", "mesa new old zlib", ""),
            ("old", removed, "mesa new zlib", ""),
            // the power took the end of the log too
            ("old", "", "mesa new old zlib", "old"),
            ("mesa", removed, "mesa new zlib", "mesa"),
            ("mesa", "", "mesa new old zlib", "mesa old"),
            ("again", "", "mesa new old zlib", ""),
            ("comes", "", "mesa new old zlib", ""),
        ] {
            let d = TempDir::new();
            let root = d.p("");
            for name in ["bash-1-1", "mesa-1-1", "old-1-1", "zlib-1-1"] {
                put(&d, &local(name), "");
            }
            // (an empty folder and a settings file are gone: a person or a cleaner may take them away)
            let files = "%FILES%\nusr/\nusr/lib/\nusr/lib/mesa/\nusr/lib/mesa.so\nusr/lib/mesa.so.1\n\n%BACKUP%\netc/mesa.conf\tabc\n\n";
            put(&d, "var/lib/pacman/local/mesa-1-1/files", files);
            put(&d, "usr/lib/mesa.so.1", "");
            std::os::unix::fs::symlink("mesa.so.0", d.p("usr/lib/mesa.so")).unwrap();
            put(&d, "var/lib/pacman/local/bash-1-1/files", "%FILES%\nusr/bin/bash\n\n");
            put(&d, "var/log/pacman.log", "[T] [ALPM] transaction started\n[T] [ALPM] removed mesa (0-1)\n");
            open(&root, &["mesa", "new", "old", "zlib"].map(String::from));
            assert!(Unfinished::read(&root).open.is_some());
            match what {
                "old" | "mesa" => fs::remove_dir_all(d.p(&format!("var/lib/pacman/local/{what}-1-1"))).unwrap(),
                "again" => {
                    fs::File::options().write(true).open(d.p(&local("zlib-1-1"))).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap()
                }
                "comes" => fs::create_dir(d.p("var/lib/pacman/local/new-1-1")).unwrap(),
                "a file" => fs::remove_file(d.p("usr/lib/mesa.so")).unwrap(),
                _ => {}
            }
            if what == "mesa" {
                fs::remove_dir_all(d.p("var/lib/pacman/local/old-1-1")).unwrap();
            }
            sh::append(&d.p("var/log/pacman.log"), log.as_bytes()).unwrap();
            let after = Unfinished { left: set(left), lost: set(lost), open: None };
            assert_eq!(settle(&root), left.split_whitespace().collect::<Vec<_>>(), "{what} {log}");
            assert_eq!(Unfinished::read(&root), after, "{what} {log}");
            assert!(settle(&root).is_empty());
            // the next transaction adds its own
            open(&root, &["bash".into()]);
            let bash = update_end::known(&root).remove("bash");
            let log = fs::metadata(d.p("var/log/pacman.log")).unwrap().len();
            let open = Some(Open { packages: vec![("bash".into(), bash)], log });
            assert_eq!(Unfinished::read(&root), Unfinished { open, ..after.clone() }, "{what} {log}");
            // no look but its own takes that away
            for end in [End::Repaired, End::Unbegun] {
                update_end::look(&root, end, &[], None);
                assert!(Unfinished::read(&root).open.is_some(), "{what} {log}");
            }
            assert!(!changed(&root));
            close(&root, End::Whole);
            assert_eq!(Unfinished::read(&root), after, "{what} {log}");
        }
    }

    /// (A byte more at its end: only who reads all of it knows.)
    #[test]
    fn a_start_reads_no_image_that_the_check_has_read() {
        let d = with_unified_images();
        written_down(&d);
        fs::create_dir_all(d.p("run")).unwrap();
        let (root, note, uki) = (d.p(""), d.p("problem.json"), boot::main_uki("labyrinth", "linux-one"));
        let is_told = |busy| {
            at_start(&root, &note, busy);
            sh::exists(&note)
        };
        let leave = |bad: &[String]| placed::checked(&root, bad).unwrap();
        assert!(!is_told(false));
        sh::append(&boot::at(&root, &uki), b"x").unwrap();
        leave(&[]);
        assert!(!is_told(false), "it goes by what the check has left");
        assert!(is_told(false), "and by that only once");
        fs::write(&note, "").unwrap();
        leave(&[]);
        assert!(!is_told(false));
        // one that it could not make again; and another kernel's
        leave(&[boot::main_uki("labyrinth", "linux-three")]);
        assert!(!is_told(false));
        leave(&[boot::main_uki("labyrinth", "linux-three"), uki.clone()]);
        assert!(is_told(false));
        // while pacman works there is no look, and none comes later that could go by this
        fs::remove_file(&note).unwrap();
        leave(&[uki]);
        assert!(!is_told(true) && placed::take_checked(&root).is_none());
        assert!(is_told(false));
    }

    /// mkinitcpio's hook deletes the start-up images of all kernels that an update has, before it changes the first package. That of the
    /// second kernel is no reason against a restart, and nobody else would say why the next image of it cannot be made.
    #[test]
    fn a_start_up_image_that_went_before_the_first_change_is_told_once() {
        let d = with_unified_images();
        written_down(&d);
        fs::create_dir_all(d.p("boot/loader")).unwrap();
        fs::write(d.p("boot/loader/loader.conf"), "default labyrinth-linux-one.efi\n").unwrap();
        let (root, note, image) = (d.p(""), d.p("problem.json"), boot::image("linux-two"));
        fs::remove_file(boot::at(&root, &image)).unwrap();
        at_start(&root, &note, false);
        assert!(!sh::exists(&note), "no update was under way");
        open(&root, &["linux-one", "linux-two"].map(String::from));
        at_start(&root, &note, false);
        let (title, text) = update_end::words(&note).unwrap();
        assert_eq!(title, "Some start-up files are not finished");
        assert!(text.contains(&image) && update_end::may_restart(&note), "{text}");
        at_start(&root, &note, false);
        assert!(!sh::exists(&note));
        // one that has nothing to do with it, also where the update before that one could not make the file
        open(&root, &["linux-one".into()]);
        at_start(&root, &note, false);
        assert!(!sh::exists(&note));
        let said = [
            "[ALPM] transaction started",
            "[ALPM] running '90-mkinitcpio-install.hook'...",
            "[ALPM-SCRIPTLET] ==> Building image from preset: /etc/mkinitcpio.d/linux-two.preset: 'default'",
            &format!("[ALPM-SCRIPTLET] ==> Creating zstd-compressed initcpio image: '{image}'"),
            "[ALPM-SCRIPTLET] ==> ERROR: Initcpio image generation FAILED: 'zstd' reported an error",
            "[ALPM] running 'zz-sbctl.hook'...",
        ];
        let earlier = said.map(|l| format!("[2026-12-20T10:00:00-0700] {l}\n")).concat();
        fs::create_dir_all(d.p("var/log")).unwrap();
        fs::write(d.p("var/log/pacman.log"), &earlier).unwrap();
        assert!(update_end::look(&root, End::Whole, &[], Some(&note)) && sh::exists(&note), "that one says so");
        at_start(&root, &note, false);
        assert!(!sh::exists(&note), "once");
        open(&root, &["linux-one".into()]);
        at_start(&root, &note, false);
        assert!(!sh::exists(&note));
    }

    /// The power went while pacman was at work: the start says so, and what it had to do is not done by that.
    #[test]
    fn a_start_after_a_cut_says_that_the_update_was_cut_short() {
        let d = with_unified_images();
        written_down(&d);
        let (root, note) = (d.p(""), d.p("problem.json"));
        open(&root, &["bash".into()]);
        fs::create_dir_all(d.p("var/log")).unwrap();
        fs::write(d.p("var/log/pacman.log"), "[2026-12-20T10:00:00-0700] [ALPM] transaction started\n").unwrap();
        for _ in 0..2 {
            at_start(&root, &note, false);
            assert_eq!(update_end::words(&note).unwrap().0, "An update was cut short");
            assert_eq!(Unfinished::read(&root).left, ["bash".to_string()].into());
        }
    }

    /// An update without a snapshot, as labyrinth-snapshot writes it down before the first change: whether it is one is known here.
    #[test]
    fn an_update_without_a_snapshot_is_one_only_when_it_has_begun() {
        let d = with_unified_images();
        written_down(&d);
        for dir in ["run", "var/lib/labyrinth", "var/log"] {
            fs::create_dir_all(d.p(dir)).unwrap();
        }
        let (root, note) = (d.p(""), d.p("problem.json"));
        let begins = |log: &str| {
            fs::write(d.p("var/log/pacman.log"), "").unwrap();
            open(&root, &["bash".into()]);
            fs::write(d.p("var/log/pacman.log"), log).unwrap();
            fs::write(
                boot::at(&root, snapshot::RECORD),
                "{\"date\":\"2026-12-30 01:02:03\",\"before\":{\"date\":\"2026-12-01 01:02:03\"}}\n",
            )
            .unwrap();
        };
        let has = || snapshot::without(&root).unwrap()[..10].to_string();
        let state = "{\"pacman\":[7,\"100\"],\"failed\":\"no room\"}\n";
        for (end, date, told) in [(End::Unbegun, "2026-12-01", false), (End::Whole, "2026-12-30", true)] {
            begins("");
            fs::write(d.p("run/labyrinth-snapshot.json"), state).unwrap();
            look_at(&root, end, &["bash".into()], &note);
            assert_eq!((has().as_str(), sh::exists(&note)), (date, told));
        }
        fs::remove_file(d.p("run/labyrinth-snapshot.json")).unwrap();
        // after a power cut the start knows
        for (log, date) in [("", "2026-12-01"), ("[2026-12-30T10:00:00-0700] [ALPM] transaction started\n", "2026-12-30")] {
            begins(log);
            at_start(&root, &note, false);
            assert_eq!(has(), date, "{log}");
            at_start(&root, &note, false);
            assert_eq!(has(), date, "{log}");
        }
    }

    #[test]
    fn a_look_that_takes_long_leaves_the_next_pacman_what_it_wrote() {
        let d = TempDir::new();
        let root = d.p("");
        for name in ["bash-1-1", "mesa-1-1"] {
            fs::create_dir_all(d.p(&format!("var/lib/pacman/local/{name}"))).unwrap();
        }
        // cut short, and being looked at when a pacman begins
        open(&root, &["bash".into()]);
        fs::remove_dir(d.p("var/lib/pacman/local/bash-1-1")).unwrap();
        let first = Unfinished::read(&root).open.unwrap();
        open(&root, &["mesa".into()]);
        let now = Unfinished::read(&root);
        assert!(now.left.contains("bash") && now.open.as_ref() != Some(&first), "it judged the first one itself: {now:?}");
        settled(&root, &first, &["bash".into()], vec!["bash".into()]);
        assert_eq!(Unfinished::read(&root), now);
        // (its own look takes it away)
        settled(&root, now.open.as_ref().unwrap(), &[], vec![]);
        assert_eq!(Unfinished::read(&root), Unfinished { open: None, ..now });
    }

    #[test]
    fn the_look_at_a_start_comes_before_what_installs_there() {
        let unit = repo("packages/tools/units/system/labyrinth-update-look.service");
        let before = unit.lines().find_map(|l| l.strip_prefix("Before=")).unwrap();
        assert_eq!(before, "labyrinth-hardware-setup.service labyrinth-first-install.service");
        // and after /boot, also where /etc/fstab says `nofail`: before it is mounted it counts as not mounted
        for line in ["WantsMountsFor=/boot", "After=efi.mount boot-efi.mount"] {
            assert!(unit.lines().any(|l| l == line), "{line}");
        }
        // and labyrinth-tools has the disk write both at once: a power cut in the same update would leave them empty
        let install = repo("packages/pkgbuilds/labyrinth-tools/labyrinth-tools.install");
        let flushed = install.split_once("post_install() {\n").unwrap().1.trim_start();
        assert!(flushed.starts_with("sync -d usr/bin/labyrinth-{package-hold,kernel-modules,snapshot} "), "{flushed}");
    }

    #[test]
    fn what_the_last_hook_has_looked_at_is_not_looked_at_again() {
        let last = format!("[T] [ALPM] running '{LAST_HOOK}'...\n");
        for (log, by_hook, looks) in [(last.as_str(), true, false), (&last, false, true), ("", true, true)] {
            let d = TempDir::new();
            inhibit(&d);
            fs::write(d.p("pacman.log"), "").unwrap();
            fs::write(d.p("looked"), "").unwrap(); // from before
            let mut child = process_called(&d, "pacman");
            let w = waiting(&d, child.id(), 1);
            w.ready.recv_timeout(SOON).unwrap();
            assert!(!sh::exists(&d.p("looked")));
            fs::write(d.p("pacman.log"), log).unwrap();
            if by_hook {
                fs::write(d.p("looked"), "").unwrap();
            }
            child.kill().unwrap();
            child.wait().unwrap();
            assert_eq!(w.over.recv_timeout(SOON), Ok(0));
            assert_eq!((sh::exists(&d.p("end")), sh::exists(&d.p("looked"))), (looks, false), "{log}");
        }
    }

    #[test]
    fn a_log_that_is_taken_away_does_not_make_it_a_cut_one() {
        // put away and begun anew, or emptied: pacman writes on where nobody sees it, and its last hook leaves the mark
        for (new, looked, looks) in [(None, true, None), (Some(""), true, None), (Some(""), false, Some("Cut "))] {
            let d = TempDir::new();
            inhibit(&d);
            fs::write(d.p("last.hook"), "").unwrap();
            fs::write(d.p("pacman.log"), "").unwrap();
            let mut child = process_called(&d, "pacman");
            let w = waiting(&d, child.id(), 1);
            w.ready.recv_timeout(SOON).unwrap();
            fs::write(d.p("pacman.log"), "[T] [ALPM] transaction started\n[T] [ALPM] upgraded mesa (1-1 -> 2-1)\n").unwrap();
            says(&d, "Updating: last steps");
            fs::remove_file(d.p("pacman.log")).unwrap();
            if let Some(new) = new {
                fs::write(d.p("pacman.log"), new).unwrap();
            }
            if looked {
                fs::write(d.p("looked"), "").unwrap();
            }
            child.kill().unwrap();
            child.wait().unwrap();
            assert_eq!(w.over.recv_timeout(SOON), Ok(0));
            assert_eq!(fs::read_to_string(d.p("end")).ok().as_deref(), looks, "{new:?}");
        }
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
        // a logind that hangs may answer after any time
        has("TimeoutStartSec=infinity");
        has("CollectMode=inactive-or-failed");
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
        let last = repo(&format!("packages/tools/hooks/{}", sh::base(LAST_HOOK)));
        let lines = ["When = PostTransaction", "Exec = /usr/bin/labyrinth-package-hold end hook", "Target = *", "Type = Package"];
        for line in lines.into_iter().chain(["Operation = Install", "Operation = Upgrade", "Operation = Remove"]) {
            assert!(last.lines().any(|l| l == line), "{line}");
        }
        let hooks = fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/hooks")).unwrap();
        assert!(hooks.flatten().all(|h| h.file_name().to_str().unwrap() <= sh::base(LAST_HOOK)), "it is the last");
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
        for said in [WHAT, WHO, WHY, STATE, update_end::PROBLEM] {
            assert!(contract.contains(&format!("`{said}`")), "{said}");
        }
        let pkgbuild = repo("packages/pkgbuilds/labyrinth-tools/PKGBUILD");
        for f in ["labyrinth-package-hold", "labyrinth-package-hold@.service", "01-labyrinth-package-hold.hook", sh::base(LAST_HOOK)] {
            assert!(pkgbuild.split([' ', '"', ';', '\n', '/']).any(|w| w == f), "{f}");
        }
        // the look at each start
        let name = "labyrinth-update-look.service";
        let look = repo(&format!("packages/tools/units/system/{name}"));
        for line in ["ExecStart=/usr/bin/labyrinth-package-hold start", "ConditionKernelCommandLine=!systemd.volatile=overlay"] {
            assert!(look.lines().any(|l| l == line), "{line}\n{look}");
        }
        assert!(pkgbuild.contains(&format!(" {name}; do")) && pkgbuild.contains(&format!("/multi-user.target.wants/{name}\"\n")));
        assert!(contract.contains(&format!("`{name}`")) && contract.contains(&format!("`{}`", unfinished::FILE)));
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
