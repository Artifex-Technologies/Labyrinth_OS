//! labyrinth-rollback: puts the whole system back to a snapshot in one command, and undoes that. It took over from a bash script
//! of the same name with the same commands, options, output, log lines, calls and exit codes; its help is
//! src/doc/labyrinth-rollback.txt.
//!
//! The layout is flat: the top of the btrfs partition holds @ (the system, mounted at /), @home, @cache and @log. @ holds two
//! nested subvolumes that no snapshot of it covers: the snapshot collection (.snapshots) and the swap file's subvolume (swap, for
//! hibernation). The boot loader and /etc/fstab name "@" directly, so `snapper rollback` (which changes the default subvolume)
//! does not work here: the subvolumes are renamed by hand, and both nested ones move into the @ that is put back.
//!
//! The system that starts next is made ready while it still has a name of its own, on both loaders (a rollback's copy of the
//! snapshot is @labyrinth-rollback-next, an undo's system keeps its @broken-* name): what can fail there leaves the system as it
//! is (`let_go`). Only then, back to back, does it become @ and do the nested subvolumes move in (`switch`); when a step of that
//! fails, the previous system is put back (`put_back`). What the system does not need to start (the swap file, the note that
//! `status` shows) never stops a run: it goes on and says what is left (LAB-145).
//!
//! The boot files follow the loader the system starts with (boot::Loader). With GRUB they are in @ (/boot), so they come with it;
//! only GRUB's modules are carried over when grub-install ran after the snapshot. With systemd-boot they are on the boot
//! partition, outside the subvolumes, so the system that starts next gets its own (rollback/boot_files.rs): its unified kernel
//! images and kernel copies are made from its files before the switch, inside it (arch-chroot, with the boot partition its
//! /etc/fstab names mounted at its /boot), signed by its own sbctl when it has sbctl's keys, with the boot partition locked
//! against the keeper, and flushed to the disk. After it, once the btrfs is on the disk, the boot files take their places and
//! are flushed again, before anything else; the ones they replace go to /boot/rollback/<the subvolume set aside>/, and the
//! keeper (labyrinth-boot-keeper sync, in the same chroot) brings the menu's older versions up to date. It never leaves an
//! unsigned image where the system signs them, and a system whose kernel is not its own only when a rename on /boot fails and
//! cannot be undone either, or the previous system cannot be put back, which it says with the way out (the keeper does not run
//! then, `keeper_sync`). Until the restart the running system and the one that starts next share /boot, so a package
//! transaction waits for it (`PENDING`, labyrinth-boot-keeper hold). From an older version started from the boot menu
//! (systemd.volatile, where /boot is read-only) it does not run on systemd-boot. From the rescue stick it runs the same way,
//! signing with the installed system's keys. After the "yes", Ctrl+C, a closed terminal or a kill no longer ends it midway
//! (`sh::catch_signals`): it stops with nothing changed before the renames and finishes once they have begun; btrfs, mount and
//! cp run in a process group of their own, which the terminal's signals do not reach, and what btrfs did is read from the
//! subvolumes, never from its exit code alone; a write to a terminal that is gone never stops it. What it does through programs (btrfs,
//! mount, sbctl) and the renames go through `Ops`, so the tests run both loaders' halves on folders.
//!
//! Before the partition is mounted read-write, a hibernated system's image is looked for (hibernation.rs, LAB-146): while one
//! waits, or when that cannot be checked, the command refuses and says what to do.
//!
//! mount, umount, btrfs, findmnt, lsblk, logger, cp and arch-chroot are still those programs (each started with its
//! arguments, never through a shell); the rest is done here: reading snapper's info.xml (the script's sed), the snapshot list's
//! order (ls | grep | sort -n), comparing GRUB's modules (diff -rq), the renames (mv), the log lines (date) and sync.
//!
//! Not 1:1:
//!   - Every rename refuses to replace or enter anything already there (renameat2 with RENAME_NOREPLACE): `mv A B` moved A into B
//!     when B was a folder. The script's `undo` did not check that its @rolled-back-DATE name was free (fixed in both: it says so
//!     and stops), and a check made before the "yes" question could be stale after it.
//!   - `--device` with no value is a usage error (exit code 2); the script stopped silently with exit code 1 (fixed in both).
//!   - A snapshot's date is read in snapper's own form (YYYY-MM-DD HH:MM:SS, UTC), also with one-digit fields, a two-digit year,
//!     a fraction of a second or without the seconds or the time; GNU date took many more forms. Anything else is shown as written
//!     (as the script did when date could not read it).
//!   - At the "yes" question, end of input (Ctrl+D) stops with "stopped; nothing was changed" (the script ended silently, exit 1).
//!   - When /var/log cannot be written the log line is skipped quietly (bash printed its redirection error).
//!
//! Fixed in both: a snapshot without info.xml (an interrupted snapper run leaves one) made `N` and `N --dry-run` stop silently
//! with exit code 2 (sed's failure reached `set -e` through pipefail); its date and description are unknown now, as in `list`.

use crate::boot::{self, at, Loader};
use crate::hibernation::{self, Found, Looked};
use crate::sh::{self, Io};
use crate::update_end::{self, End, PROBLEM};
use std::fs;
use std::io::Write;

mod boot_files;

pub const DOC: &str = include_str!("doc/labyrinth-rollback.txt");
const LOG: &str = "/var/log/labyrinth-rollback.log";
/// The note in a system made by a rollback that says so (`status` shows it).
const MARK: &str = ".labyrinth-rollback";
/// The swap subvolume directly under @: labyrinth-install-bootfinish makes it for the hibernation swap file, which fstab names
/// as /swap/swapfile and whose place on the disk the kernel line's resume_offset= gives.
const SWAP: &str = "swap";

#[derive(Default)]
struct St {
    device: String,
    dry: bool,
    yes: bool,
    /// --swap-unchecked: go on although it cannot be checked whether the system is hibernated
    unchecked: bool,
    cmd: String,
    arg: String,
    top: String,
    mounted: bool,
    /// on systemd-boot: the system that starts next, mounted for a chroot with its boot partition (`Ops::mount`)
    root: String,
    /// its boot partition, locked (flock) while its boot files are made and put in place (`lock_boot`)
    lock: Option<fs::File>,
    /// on systemd-boot: why the system that starts next has only part of its boot files, and the way out (`switch_boot`); the
    /// run does its other steps but the keeper's, then ends with this
    unfinished: Option<String>,
    ops: Box<dyn Ops>,
}

/// The name a rollback's copy of a snapshot has at the top of the partition while it is made ready (on systemd-boot its boot
/// files too), before it becomes @: until then the system is not changed. One left by a run cut short (a power cut) is deleted at the next
/// rollback.
pub const NEXT: &str = "@labyrinth-rollback-next";

/// While this file is there (in /run: the restart removes it), a rollback or its undo on systemd-boot waits for the restart. The
/// running system and the one that starts next share /boot until then, so an update here would write the running system's
/// kernel and start-up images over the other's: labyrinth-boot-keeper hold, run by a pacman hook before every package
/// transaction, refuses while it is there. It says what waits.
pub const PENDING: &str = "/run/labyrinth-rollback-pending";

/// What a rollback does through programs and to the running system, apart from renames and plain files: `Real` on the
/// computer, a stand-in in the tests.
trait Ops {
    /// Whether P is a btrfs subvolume.
    fn is_subvol(&self, p: &str) -> bool;
    /// A writable snapshot of the subvolume FROM made at TO: whether the program says it did.
    fn snapshot(&mut self, from: &str, to: &str) -> bool;
    /// The subvolume P deleted: whether the program says it went.
    fn delete(&mut self, p: &str) -> bool;
    /// FROM renamed to TO, which must not be there (`sh::rename_new`): a subvolume at the top, or a boot file.
    fn rename(&self, from: &str, to: &str) -> std::io::Result<()>;
    /// The folder FROM copied with all it holds to TO, which is not there: whether it went.
    fn copy(&self, from: &str, to: &str) -> bool;
    /// What was written to the file system that holds P flushed to the disk (`boot::sync_fs`).
    fn flush(&self, p: &str) -> std::io::Result<()>;
    /// The system at SYS (the new @) mounted for a chroot, with its boot partition: Ok(its root), Err why not.
    fn mount(&mut self, sys: &str) -> Result<String, String>;
    /// What `mount` mounted undone, and its folder removed.
    fn unmount(&mut self);
    /// A folder that is not on /boot and where `sign` finds its files: images are made there that have to be signed.
    fn work(&self) -> String;
    /// INPUT signed into OUT inside the system at ROOT, with its own keys (`boot::sign_inside`).
    fn sign(&self, root: &str, input: &str, out: &str) -> Result<(), String>;
    /// The keeper's `sync` inside the system at ROOT: its exit code.
    fn keeper(&mut self, root: &str) -> i32;
    /// Package transactions made to wait for the restart when the running system is SET_ASIDE (`waiting`): whether they do.
    fn hold(&mut self, next: &str, set_aside: &str, what: &str) -> bool;
    /// What the system at ROOT misses to start (`update_end::misses`), with TOP for its log.
    fn misses(&self, root: &str, top: &str) -> Vec<String>;
    /// The note that an update left (`problem`), after a switch to NEXT, WELL when that one can start.
    fn problem(&mut self, next: &str, set_aside: &str, well: bool) -> Option<bool>;
    /// Whether a Ctrl+C, a closed terminal or a kill came since the "yes" (`sh::catch_signals`).
    fn interrupted(&self) -> bool;
    /// A line in the log (on @log, so it survives the rollback) and the journal.
    fn note(&mut self, msg: &str);
    /// Whether the system on the btrfs DEV is hibernated (`hibernation::look`).
    fn hibernated(&mut self, dev: &str) -> Looked;
}

impl Default for Box<dyn Ops> {
    fn default() -> Self {
        Box::<Real>::default()
    }
}

/// Err(code): stop with that exit code (after the clean-up).
type Res<T> = Result<T, i32>;

fn die<T>(msg: &str) -> Res<T> {
    warn(msg);
    Err(1)
}

fn usage<T>(code: i32) -> Res<T> {
    print!("{DOC}");
    Err(code)
}

/// A line on standard output. A write that fails (the terminal is gone) is let go: the run must still finish or put the
/// previous system back, where a failed println! would end it.
fn say(msg: &str) {
    let _ = writeln!(std::io::stdout(), "{msg}");
}

/// The same on standard error, after the program's name.
fn warn(msg: &str) {
    let _ = writeln!(std::io::stderr(), "labyrinth-rollback: {msg}");
}

pub fn main(args: &[String]) -> i32 {
    sh::set_prog("labyrinth-rollback");
    let mut st = St::default();
    let code = match run(&mut st, args) {
        Ok(()) => 0,
        Err(c) => c,
    };
    cleanup(&mut st);
    code
}

fn cleanup(st: &mut St) {
    unmount_root(st);
    unmount_top(st);
}

/// The partition's top level unmounted (`mount_top`) and its folder removed.
fn unmount_top(st: &mut St) {
    if st.mounted && !sh::quiet(&["umount", &st.top]) {
        sh::quiet(&["umount", "-l", &st.top]);
    }
    st.mounted = false;
    if !st.top.is_empty() {
        let _ = fs::remove_dir(&st.top);
        st.top.clear();
    }
}

fn run(st: &mut St, args: &[String]) -> Res<()> {
    let mut i = 1;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--device" => {
                if i + 1 >= args.len() {
                    return usage(2);
                }
                st.device = args[i + 1].clone();
                i += 1;
            }
            _ if a.starts_with("--device=") => st.device = a["--device=".len()..].to_string(),
            "--dry-run" => st.dry = true,
            "--yes" | "-y" => st.yes = true,
            "--swap-unchecked" => st.unchecked = true,
            "-h" | "--help" => return usage(0),
            "list" | "status" | "undo" | "last-update" | "discard-hibernation" => {
                if !st.cmd.is_empty() {
                    return usage(2);
                }
                st.cmd = a.to_string();
            }
            _ => {
                if !st.cmd.is_empty() || !sh::digits(a) {
                    return usage(2);
                }
                st.cmd = "rollback".into();
                st.arg = a.to_string();
            }
        }
        i += 1;
    }
    if st.cmd.is_empty() {
        return usage(2);
    }
    if sh::euid() != 0 {
        return die(&sh::needs_root());
    }
    match st.cmd.as_str() {
        "list" => list(st),
        "status" => status(st),
        "rollback" => rollback(st),
        "discard-hibernation" => discard_hibernation(st),
        "last-update" => {
            st.arg = before_last_update(st)?;
            rollback(st)
        }
        _ => undo(st),
    }
}

// ---- the partition

/// Does this partition's top level hold @/.snapshots?
fn has_layout(dev: &str) -> bool {
    let m = match sh::mkdtemp("/run/labyrinth-rollback-probe.XXXXXX") {
        Ok(m) => m,
        Err(_) => return false,
    };
    let mut ok = false;
    if sh::run(&["mount", "-o", &format!("{},subvolid=5", hibernation::read_only(dev)), dev, &m], Io::Inherit, Io::Null) == 0 {
        ok = sh::is_dir(&format!("{m}/@/.snapshots"));
        sh::status(&["umount", &m]);
    }
    if let Err(e) = fs::remove_dir(&m) {
        eprintln!("rmdir: failed to remove '{m}': {}", crate::py::strerror(e.raw_os_error().unwrap_or(0)));
    }
    ok
}

/// --device, else the btrfs that holds /home (also when booted into a snapshot, where / is an overlay), else /, else the one
/// btrfs partition on this computer that has @/.snapshots (the USB stick case).
fn find_device() -> Res<String> {
    for mp in ["/home", "/"] {
        let src = sh::output(&["findmnt", "-no", "SOURCE", mp]);
        let fs = sh::output(&["findmnt", "-no", "FSTYPE", mp]);
        if fs == "btrfs" && !src.is_empty() {
            return Ok(src.split('[').next().unwrap_or("").to_string());
        }
    }
    let (_, out) = sh::capture(&["lsblk", "-rpno", "NAME,FSTYPE"], Io::Inherit);
    let mut found = vec![];
    // `while read -r name fstype`: whole lines only (read gives up on a last line without its newline)
    let mut rest = &out[..];
    while let Some(n) = rest.iter().position(|&c| c == b'\n') {
        let line = String::from_utf8_lossy(&rest[..n]).into_owned();
        rest = &rest[n + 1..];
        let line = line.trim_matches(|c| c == ' ' || c == '\t');
        let (name, fstype) = match line.find([' ', '\t']) {
            Some(k) => (&line[..k], line[k..].trim_matches(|c| c == ' ' || c == '\t')),
            None => (line, ""),
        };
        if fstype == "btrfs" && has_layout(name) {
            found.push(name.to_string());
        }
    }
    if found.len() != 1 {
        let list = if found.is_empty() { "none".to_string() } else { found.join(" ") };
        return die(&format!("found {} btrfs partitions with snapshots ({list}); say which with --device", found.len()));
    }
    Ok(found.remove(0))
}

/// The partition named with --device, else the one found.
fn device(st: &mut St) -> Res<()> {
    if st.device.is_empty() {
        st.device = find_device()?;
    }
    if !sh::is_block(&st.device) {
        return die(&format!("{} is not a disk partition", st.device));
    }
    Ok(())
}

/// Before the partition is mounted read-write: the command stops when the system on it is hibernated (`hibernation::refusal`),
/// and when that cannot be checked, unless --swap-unchecked was given or the partition is mounted read-write already (the
/// running system's own: this mount is not the first to change it). Both ways it says why it could not be checked.
fn awake(st: &mut St) -> Res<()> {
    let Looked { found, in_use } = st.ops.hibernated(&st.device);
    match found {
        Found::Nothing => Ok(()),
        Found::Image(area, _) => die(&format!("{}; nothing was changed", hibernation::refusal(&st.device, &area, in_use))),
        Found::Unknown(why) => {
            let why = hibernation::unknown(&st.device, &why);
            if st.unchecked || in_use {
                warn(&format!("{why}; going on"));
                return Ok(());
            }
            die(&format!(
                "{why}. When you know that it was shut down and not hibernated, add --swap-unchecked to go on; nothing was changed"
            ))
        }
    }
}

/// The top level of the partition (`device`) mounted, `open_top`.
fn mount_top(st: &mut St, how: &str) -> Res<()> {
    device(st)?;
    open_top(st, how)
}

/// The partition's top level (subvolid=5) mounted at a new folder in /run: read-only ("ro") or, with any other options, only
/// once `awake` lets it.
fn open_top(st: &mut St, how: &str) -> Res<()> {
    let how = if how == "ro" {
        hibernation::read_only(&st.device)
    } else {
        awake(st)?;
        how
    };
    st.top = match sh::mkdtemp("/run/labyrinth-rollback.XXXXXX") {
        Ok(t) => t,
        Err(e) => return die(&format!("could not make a folder in /run: {e}")),
    };
    if sh::status(&["mount", "-o", &format!("{how},subvolid=5"), &st.device, &st.top]) != 0 {
        return die(&format!("could not open the top of {}", st.device));
    }
    st.mounted = true;
    if !sh::is_dir(&format!("{}/@", st.top)) {
        return die(&format!("{} has no @ subvolume: not Labyrinth's layout", st.device));
    }
    Ok(())
}

// ---- snapper's info.xml

/// The script's `sed -n "s:.*<TAG>\(.*\)</TAG>.*:\1:p" FILE | head -1`: on the first line that has <TAG> before a </TAG>, what
/// lies between the last such <TAG> and the last </TAG> (sed's longest matches). A line that is not UTF-8 never matched.
pub fn xml(path: &str, tag: &str) -> String {
    let b = match fs::read(path) {
        Ok(b) => b,
        Err(_) => return String::new(),
    };
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    for line in sh::lines(&b) {
        let line = match std::str::from_utf8(line) {
            Ok(l) => l,
            Err(_) => continue,
        };
        if let Some(j) = line.rfind(&close) {
            if let Some(i) = line[..j].rfind(&open) {
                return line[i + open.len()..j].to_string();
            }
        }
    }
    String::new()
}

/// Snapper's time (UTC) as local "YYYY-MM-DD HH:MM", or None when it is not a date written as snapper writes one.
pub fn local_time(d: &str) -> Option<String> {
    let d = d.trim_matches(|c: char| c == ' ' || c == '\t');
    let (day, time) = match d.find(' ') {
        Some(k) => (&d[..k], d[k..].trim_start_matches(' ')),
        None => (d, ""),
    };
    let num = |s: &str, max_len: usize| -> Option<i64> {
        if s.is_empty() || s.len() > max_len || !s.bytes().all(|c| c.is_ascii_digit()) {
            None
        } else {
            s.parse().ok()
        }
    };
    let ymd: Vec<&str> = day.split('-').collect();
    if ymd.len() != 3 {
        return None;
    }
    let mut year = num(ymd[0], 4)?;
    if ymd[0].len() == 2 {
        year += if year >= 69 { 1900 } else { 2000 };
    }
    let (mon, mday) = (num(ymd[1], 2)?, num(ymd[2], 2)?);
    let (mut h, mut mi, mut s) = (0, 0, 0);
    if !time.is_empty() {
        let hms: Vec<&str> = time.split(':').collect();
        if hms.len() < 2 || hms.len() > 3 {
            return None;
        }
        h = num(hms[0], 2)?;
        mi = num(hms[1], 2)?;
        if hms.len() == 3 {
            let sec = hms[2];
            let whole = match sec.find('.') {
                Some(k) if k > 0 && sec[k + 1..].bytes().all(|c| c.is_ascii_digit()) && sec.len() > k + 1 => &sec[..k],
                Some(_) => return None,
                None => sec,
            };
            s = num(whole, 2)?;
        }
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let dim = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if !(1970..=9999).contains(&year)
        || !(1..=12).contains(&mon)
        || mday < 1
        || mday > dim[(mon - 1) as usize]
        || h > 23
        || mi > 59
        || s > 59
    {
        return None;
    }
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = (year - 1900) as i32;
    tm.tm_mon = (mon - 1) as i32;
    tm.tm_mday = mday as i32;
    tm.tm_hour = h as i32;
    tm.tm_min = mi as i32;
    tm.tm_sec = s as i32;
    let t = unsafe { libc::timegm(&mut tm) };
    Some(crate::py::strftime_at("%Y-%m-%d %H:%M", t as i64))
}

/// The script's `when`: the snapshot's date in local time, or as written when it cannot be read as one.
fn when(info: &str) -> String {
    let d = xml(info, "date");
    if d.is_empty() {
        return d;
    }
    local_time(&d).unwrap_or(d)
}

// ---- GRUB's modules

/// `diff -rq A B` finds no difference: the same names, folders in the same places, files with the same bytes (links followed);
/// anything that cannot be read, or that is neither a folder nor a file, counts as a difference.
pub fn same_tree(a: &str, b: &str) -> bool {
    fn names(d: &str) -> Option<Vec<std::ffi::OsString>> {
        let mut v: Vec<_> = fs::read_dir(d).ok()?.map(|e| e.map(|e| e.file_name())).collect::<Result<_, _>>().ok()?;
        v.sort();
        Some(v)
    }
    let (na, nb) = match (names(a), names(b)) {
        (Some(x), Some(y)) => (x, y),
        _ => return false,
    };
    if na != nb {
        return false;
    }
    na.iter().all(|n| {
        let (pa, pb) = (format!("{a}/{}", n.to_string_lossy()), format!("{b}/{}", n.to_string_lossy()));
        match (fs::metadata(&pa), fs::metadata(&pb)) {
            (Ok(x), Ok(y)) if x.is_dir() && y.is_dir() => same_tree(&pa, &pb),
            (Ok(x), Ok(y)) if x.is_file() && y.is_file() => {
                x.len() == y.len() && matches!((fs::read(&pa), fs::read(&pb)), (Ok(p), Ok(q)) if p == q)
            }
            _ => false,
        }
    })
}

/// GRUB's modules in `now` (the system now) and `next` (the one that will boot) are not the same.
fn grub_differs(now: &str, next: &str) -> bool {
    let (a, b) = (format!("{now}/boot/grub/x86_64-efi"), format!("{next}/boot/grub/x86_64-efi"));
    sh::is_dir(&a) && sh::is_dir(&format!("{next}/boot/grub")) && !same_tree(&a, &b)
}

fn confirm(st: &St, what: &str) -> Res<()> {
    if st.yes {
        return Ok(());
    }
    if !sh::stdin_is_terminal() {
        return die("not confirmed: add --yes (or run it in a terminal); nothing was changed");
    }
    eprint!("{what} Type yes to go ahead: ");
    let mut a = String::new();
    match std::io::stdin().read_line(&mut a) {
        Ok(n) if n > 0 && a.trim_matches([' ', '\t', '\n']) == "yes" => Ok(()),
        _ => die("stopped; nothing was changed"),
    }
}

/// A writable copy of the snapshot FROM made at TO (which is not there): whether it is there. A btrfs ended (a kill, a
/// shutdown) once its work was done says it failed, so the subvolume itself decides.
fn copied(ops: &mut dyn Ops, from: &str, to: &str) -> bool {
    ops.snapshot(from, to) || ops.is_subvol(to)
}

/// pacman's lock file: while it is there, pacman refuses every transaction ("unable to lock database").
pub(crate) const PACMAN_LOCK: &str = "/var/lib/pacman/db.lck";

/// pacman's lock removed from the copy of a snapshot at SYS before it becomes the system. snap-pac takes its snapshots inside
/// a package transaction, while pacman holds the lock, so every pre and post snapshot holds the file; nothing runs in a copy
/// that has not started, so the lock is nobody's. The snapshot (read-only) and the system set aside keep theirs. Err: why not.
fn unlock_pacman(sys: &str) -> Result<(), String> {
    let p = at(sys, PACMAN_LOCK);
    sh::rm_f(&p).map_err(|e| format!("could not remove {p}: {e}"))
}

/// The nested subvolume `name` (directly under @) from `from` into `to`, by a rename: its files keep their place on the disk. A
/// snapshot of @ holds an empty folder where a nested subvolume was; that folder is removed first. When `from` has no such
/// subvolume (nothing there, or only such an empty folder), nothing moves. Err: why it did not move; it is still in `from`.
fn move_nested(ops: &dyn Ops, from: &str, to: &str, name: &str) -> Result<(), String> {
    let src = format!("{from}/{name}");
    if !ops.is_subvol(&src) {
        return Ok(());
    }
    let dst = format!("{to}/{name}");
    if sh::exists(&dst) {
        // rmdir on an empty subvolume deletes it: only a plain empty folder is removed
        if ops.is_subvol(&dst) {
            return Err(format!("{dst} is already a subvolume"));
        }
        if let Err(e) = fs::remove_dir(&dst) {
            return Err(format!("{dst} could not be removed: {}", crate::py::strerror(e.raw_os_error().unwrap_or(0))));
        }
    }
    ops.rename(&src, &dst).map_err(|e| format!("could not move {src} to {dst}: {e}"))
}

/// The swap subvolume from `from` (the system set aside as `kept` on `dev`) into `to`. The kernel renames a subvolume whose
/// swap file is in use (it refuses only to snapshot or delete one), so on the running system the file moves while it is on and
/// stays in use until the restart. A rename keeps the file's extents, so the resume offset on the kernel line still fits, unless
/// the file was made anew after the snapshot (docs/RESCUE.md). The
/// swap file is not needed to start, so when it cannot move the command goes on: it says where the file stays and how to move it.
fn carry_swap(ops: &mut dyn Ops, from: &str, to: &str, kept: &str, dev: &str) {
    if let Err(e) = move_nested(ops, from, to, SWAP) {
        warn(&e);
        let _ = write!(std::io::stderr(), "{}", swap_left(kept, dev));
        ops.note(&format!("the swap subvolume stays in {kept}: {e}"));
    }
}

/// Where the swap file stays when its subvolume is in `kept` (on `dev`) and not in @, and how to move it by hand.
fn swap_left(kept: &str, dev: &str) -> String {
    format!(
        "The swap file stays in {kept}/{SWAP}/swapfile.\n\
         The system starts without it and cannot hibernate until it is moved into @, and deleting {kept} would delete it too.\n\
         {}\
         Move it; never copy it. A copy lies elsewhere on the disk, so the resume offset on the kernel line would not fit it.\n\
         Once it is moved, the next start turns it on.\n",
        move_by_hand(SWAP, kept, dev)
    )
}

/// The same for the snapshot collection, which a run that failed could not put back into @ (`put_back`).
fn collection_left(kept: &str, dev: &str) -> String {
    format!(
        "The snapshot collection stays in {kept}/.snapshots.\n\
         The system has no snapshots until it is moved into @, and deleting {kept} would delete them all too.\n\
         {}",
        move_by_hand(".snapshots", kept, dev)
    )
}

/// How to move the nested subvolume NAME from KEPT (on DEV) into @ by hand. The steps are commands alone on their lines, so
/// they can be pasted as shown. `mv -T` renames onto @/NAME itself: it replaces an empty folder and fails on one that is not
/// empty, where a plain `mv` would move the subvolume into that folder.
fn move_by_hand(name: &str, kept: &str, dev: &str) -> String {
    format!(
        "To move it:\n\
         \x20 mount -o subvolid=5 {dev} /mnt\n\
         \x20 rmdir /mnt/@/{name}\n\
         \x20 mv -T /mnt/{kept}/{name} /mnt/@/{name}\n\
         \x20 umount /mnt\n\
         rmdir removes the empty folder a snapshot holds in place of /{name}; when there is none, it says so, and that is fine.\n\
         When rmdir or mv says the folder is not empty, /mnt/@/{name} holds something else and nothing moves: look at it first.\n"
    )
}

/// The snapshot collection and the swap file when @ does not have them and one of the subvolumes PLACES (at the top) does:
/// where they stay and how to move them, else nothing.
fn left_behind(st: &St, places: &[&str]) -> String {
    let nested = |sys: &str, name: &str| st.ops.is_subvol(&format!("{}/{sys}/{name}", st.top));
    let mut out = String::new();
    for (name, left) in [(".snapshots", collection_left as fn(&str, &str) -> String), (SWAP, swap_left)] {
        if !nested("@", name) {
            out.extend(places.iter().filter(|p| nested(p, name)).map(|p| left(p, &st.device)));
        }
    }
    out
}

/// When the system set aside as `kept` can be deleted, as the end of a rollback says it. `swap`: the swap file stayed in it,
/// so it must move out first; deleting `kept` would delete it too.
fn deletable(kept: &str, swap: bool) -> String {
    let when = if swap { "everything works and the swap file is moved out of it as said above" } else { "everything works" };
    format!("When {when}, {kept} can be deleted to free space (see the recovery guide); until then it is the way back.")
}

/// What moves into the system that boots next besides it, as the plan says it: the snapshot collection, and the swap
/// subvolume when @ has one.
fn carried(swap: bool) -> &'static str {
    if swap {
        "snapshot collection and the swap subvolume (/swap, for hibernation) move"
    } else {
        "snapshot collection moves"
    }
}

/// The steps of a rollback to snapshot `n`, as they are shown before the question: `swap` when @ has the swap subvolume,
/// `fourth` the step for the boot files when there is one (`GRUB_STEP`, or `boot_step` on systemd-boot).
fn plan(n: &str, kept: &str, swap: bool, fourth: Option<String>) -> Vec<String> {
    let mut steps = vec![
        format!("  1. the current system is kept as {kept}"),
        format!("  2. a writable copy of snapshot {n} becomes the system"),
        format!("  3. the {} into it", carried(swap)),
    ];
    steps.extend(fourth);
    steps
}

/// The fourth step when GRUB's modules must be carried over.
const GRUB_STEP: &str = "  4. GRUB was reinstalled after this snapshot: the current GRUB files go into it";

/// GRUB's boot loader on the EFI partition (in no snapshot) loads its modules from @/boot/grub: if grub-install ran after the
/// snapshot, the system that boots must have the current modules, or the boot menu may not start. They are copied beside their
/// place first, so a copy that fails (a full disk) leaves the modules TO has. Err: why not.
fn carry_grub(ops: &mut dyn Ops, from: &str, to: &str) -> Result<(), String> {
    if grub_differs(from, to) {
        let dst = format!("{to}/boot/grub/x86_64-efi");
        let new = format!("{dst}.labyrinth-new");
        sh::rm_rf(&new).map_err(|e| format!("could not remove {new}: {e}"))?;
        if !ops.copy(&format!("{from}/boot/grub/x86_64-efi"), &new) {
            let _ = sh::rm_rf(&new);
            return Err(format!("could not copy GRUB's modules into {dst}"));
        }
        sh::rm_rf(&dst).map_err(|e| format!("could not remove {dst}: {e}"))?;
        ops.rename(&new, &dst).map_err(|e| format!("could not move {new} to {dst}: {e}"))?;
        ops.note("carried GRUB's x86_64-efi modules over from the previous system");
    }
    Ok(())
}

// ---- the boot files on systemd-boot

/// The kernel command line this runs under.
fn proc_cmdline() -> String {
    fs::read_to_string("/proc/cmdline").unwrap_or_default()
}

/// Before a rollback or an undo on systemd-boot changes anything: it does not run in an older version started from the boot
/// menu (systemd.volatile on CMDLINE, the running kernel's, where /boot is read-only), and the system that would start next
/// (at ROOT, WHAT in the messages) starts through systemd-boot and holds a kernel. Its kernels, and whether it has sbctl's
/// keys (its images are then signed); Err why not.
fn boot_check(cmdline: &str, root: &str, what: &str) -> Result<(Vec<(String, String)>, bool), String> {
    if boot::volatile_session(cmdline) {
        return Err("this is an older version started from the boot menu, where the boot files are read-only: start the system \
                    normally (or from the rescue stick) and run it there; nothing was changed"
            .into());
    }
    if Loader::of(root) != Loader::SystemdBoot {
        return Err(format!(
            "{what} is from before the system started through systemd-boot (it has no {}), so it could not start; nothing was changed",
            boot::CMDLINE
        ));
    }
    let kernels = boot::kernels(root);
    if kernels.is_empty() {
        return Err(format!("{what} holds no kernel, so it could not start; nothing was changed"));
    }
    Ok((kernels, sh::is_dir(&at(root, crate::sbctl::KEYS))))
}

/// How a system's images are made, as the plan says it.
fn signing(signed: bool) -> &'static str {
    if signed {
        "signed with its Secure Boot keys"
    } else {
        "not signed: it has no Secure Boot keys"
    }
}

/// A rollback's fourth step on systemd-boot, as the plan says it: the KERNELS of the system that starts next, whether their
/// images are SIGNED, and where the boot files there now are kept (KEPT, the system set aside).
fn boot_step(kernels: &[(String, String)], signed: bool, kept: &str) -> String {
    let list = kernels.iter().map(|(base, ver)| format!("{base} {ver}")).collect::<Vec<_>>().join(", ");
    format!(
        "  4. its boot files go onto /boot: a unified kernel image and a copy of each of its kernels ({list}), the images {}; \
         the ones there now are kept in {}/{kept}",
        signing(signed),
        boot::ROLLBACK
    )
}

/// The same for an undo: LAST comes back with its images from its folder (one not there is built from it, SIGNED or not; where
/// they are signed, also one there that is not), and ASIDE keeps the boot files there now.
fn undo_boot_line(last: &str, signed: bool, aside: &str) -> String {
    format!(
        "Its boot files go back onto /boot from {r}/{last} (an image not there{} is built from it, {}), and the ones there now \
         are kept in {r}/{aside}.",
        if signed { ", or one there that is not signed," } else { "" },
        signing(signed),
        r = boot::ROLLBACK
    )
}

/// The computer's own programs and files.
#[derive(Default)]
struct Real {
    /// the chroot's folder, and whether the system is mounted there
    root: String,
    mounted: bool,
}

/// btrfs, mount and umount run in a process group of their own (`sh::run_alone`): the terminal's Ctrl+C and SIGHUP reach this
/// program only, which then stops at the next step (`interrupted`), never in the middle of one of theirs.
impl Ops for Real {
    fn is_subvol(&self, p: &str) -> bool {
        sh::run_alone(&["btrfs", "subvolume", "show", p], Io::Null, Io::Null) == 0
    }

    fn snapshot(&mut self, from: &str, to: &str) -> bool {
        sh::run_alone(&["btrfs", "subvolume", "snapshot", from, to], Io::Null, Io::Inherit) == 0
    }

    fn delete(&mut self, p: &str) -> bool {
        sh::run_alone(&["btrfs", "subvolume", "delete", p], Io::Null, Io::Inherit) == 0
    }

    fn rename(&self, from: &str, to: &str) -> std::io::Result<()> {
        sh::rename_new(from, to)
    }

    fn copy(&self, from: &str, to: &str) -> bool {
        sh::run_alone(&["cp", "-a", "--", from, to], Io::Inherit, Io::Inherit) == 0
    }

    fn flush(&self, p: &str) -> std::io::Result<()> {
        boot::sync_fs(p)
    }

    /// The system that starts next (@) for a chroot: mounted at a folder of its own in /run, with the boot partition its
    /// /etc/fstab names mounted at its /boot by the device fstab names, as at its start. Its own sbctl and keeper run in it,
    /// and only its own boot partition is written, also from the rescue stick.
    fn mount(&mut self, sys: &str) -> Result<String, String> {
        let root = sh::mkdtemp("/run/labyrinth-rollback-root.XXXXXX").map_err(|e| format!("could not make a folder in /run: {e}"))?;
        self.root = root.clone();
        if sh::run_alone(&["mount", "--bind", sys, &root], Io::Inherit, Io::Inherit) != 0 {
            return Err("the system that starts next could not be mounted".into());
        }
        self.mounted = true;
        let m = boot_files::boot_mount(&fs::read_to_string(at(&root, "/etc/fstab")).unwrap_or_default())
            .ok_or(format!("its /etc/fstab names no {}", boot::BOOT))?;
        let dir = at(&root, boot::BOOT);
        if sh::mkdir_p(&dir).is_err() || sh::run_alone(&boot_files::mount_argv(&m, &dir), Io::Inherit, Io::Inherit) != 0 {
            return Err(format!("its {} ({}) could not be mounted", boot::BOOT, m[0]));
        }
        Ok(root)
    }

    /// The chroot's mounts undone (its boot partition, anything arch-chroot left, the system itself) and its folder removed.
    fn unmount(&mut self) {
        let umount = |argv: &[&str]| sh::run_alone(argv, Io::Null, Io::Null) == 0;
        if self.mounted && !umount(&["umount", "-R", &self.root]) {
            umount(&["umount", "-R", "-l", &self.root]);
        }
        self.mounted = false;
        if !self.root.is_empty() {
            let _ = fs::remove_dir(&self.root);
            self.root.clear();
        }
    }

    fn work(&self) -> String {
        // (in memory: nothing of it stays when the power goes)
        format!("{}.boot", self.root)
    }

    fn sign(&self, root: &str, input: &str, out: &str) -> Result<(), String> {
        boot::sign_inside(root, input, out)
    }

    fn keeper(&mut self, root: &str) -> i32 {
        sh::status(&["arch-chroot", root, "labyrinth-boot-keeper", "sync"])
    }

    fn misses(&self, root: &str, top: &str) -> Vec<String> {
        update_end::misses(root, &format!("{top}/@log/pacman.log"))
    }

    fn problem(&mut self, next: &str, set_aside: &str, well: bool) -> Option<bool> {
        problem(PROBLEM, "/", next, set_aside, well, &|| update_end::look("", End::Unbegun, &[], Some(PROBLEM)))
    }

    fn hold(&mut self, next: &str, set_aside: &str, what: &str) -> bool {
        waiting(PENDING, "/", next, set_aside, what)
    }

    fn interrupted(&self) -> bool {
        sh::interrupted()
    }

    fn note(&mut self, msg: &str) {
        let _ = sh::append(LOG, format!("{} {msg}\n", sh::date("%Y-%m-%d %H:%M:%S")).as_bytes());
        sh::run(&["logger", "-t", "labyrinth-rollback", "-p", "user.warning", "--", msg], Io::Inherit, Io::Null);
    }

    fn hibernated(&mut self, dev: &str) -> Looked {
        hibernation::look(dev)
    }
}

/// The chroot of the system that starts next undone (`Ops::unmount`), its boot partition's lock first.
fn unmount_root(st: &mut St) {
    st.lock = None;
    st.ops.unmount();
    st.root.clear();
}

/// The boot partition at ROOT/boot locked as labyrinth-boot-keeper locks it (flock on its top folder; both mounts of the
/// partition share it), so that the running system's keeper, which snapper or its path unit may start at any snapshot, never
/// removes or adds files while the boot files are made and put in place. When the keeper has it, this waits for it. Err: why
/// not, also when the run was stopped while it waited.
fn lock_boot(ops: &dyn Ops, root: &str) -> Result<fs::File, String> {
    use std::os::fd::AsRawFd;
    let dir = at(root, boot::BOOT);
    let f = fs::File::open(&dir).map_err(|e| format!("{dir}: {e}"))?;
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(f);
    }
    say("Waiting for labyrinth-boot-keeper, which is changing the boot menu ...");
    loop {
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } == 0 {
            return Ok(f);
        }
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() != Some(libc::EINTR) {
            return Err(format!("{dir} could not be locked: {e}"));
        }
        if ops.interrupted() {
            return Err(STOPPED.into());
        }
    }
}

/// What the system that starts next is while a rollback or an undo works, for putting the previous system back.
enum Now {
    /// a copy of a snapshot (a rollback): it is deleted
    Copy,
    /// the system an undo put back, by the name it had: it gets that name again
    Was(String),
}

/// The reason the systems are put back after a Ctrl+C, a closed terminal or a kill.
const STOPPED: &str = "stopped (Ctrl+C, a closed terminal or a kill) before the system that starts next was complete";

/// Before @ changed: the chroot undone, the copy made for a rollback (NEXT, as NOW is `Copy`) deleted, and the command stops
/// with WHY. An undo's system keeps its name. /boot is as it was: what was made for it is gone.
fn let_go<T>(st: &mut St, next: &str, now: &Now, why: &str) -> Res<T> {
    unmount_root(st);
    let copy = format!("{}/{next}", st.top);
    // what is there decides: a delete ended after its work says it failed
    if matches!(now, Now::Copy) && !st.ops.delete(&copy) && sh::exists(&copy) {
        st.ops.note(&format!("{why}; nothing was changed, but the unfinished copy {copy} could not be deleted"));
        return die(&format!(
            "{why}; nothing was changed, but the unfinished copy {copy} could not be deleted (the next rollback deletes it)"
        ));
    }
    st.ops.note(&format!("{why}; nothing was changed"));
    die(&format!("{why}; nothing was changed"))
}

/// The system that starts next, ready as the subvolume NEXT at the top, made @, back to back: @ becomes ASIDE and NEXT @, the
/// snapshot collection and the swap subvolume move in from ASIDE, and the btrfs is flushed to the disk. When one of these
/// fails, DISCARD removes what was made for it outside the subvolumes, the previous system is put back (NOW says what NEXT is),
/// and the command stops; only the swap subvolume may stay behind (`carry_swap`).
fn switch(st: &mut St, next: &str, aside: &str, now: &Now, discard: &dyn Fn()) -> Res<()> {
    let (top, dev) = (st.top.clone(), st.device.clone());
    let (cur, sys, set) = (format!("{top}/@"), format!("{top}/{next}"), format!("{top}/{aside}"));
    if let Err(e) = st.ops.rename(&cur, &set) {
        discard();
        return let_go(st, next, now, &format!("could not move {cur} to {set}: {e}"));
    }
    if let Err(e) = st.ops.rename(&sys, &cur) {
        discard();
        let why = format!("could not move {sys} to {cur}: {e}");
        if let Err(e) = st.ops.rename(&set, &cur) {
            unmount_root(st);
            st.ops.note(&format!("{why}; and {set} could not go back to {cur}: {e}"));
            return die(&format!(
                "{why}; and {set} could not go back to {cur}: {e}. The system is {aside} on {dev}: rename it to @ (see the recovery guide)"
            ));
        }
        return let_go(st, next, now, &why);
    }
    if let Err(e) = move_nested(&*st.ops, &set, &cur, ".snapshots") {
        discard();
        return put_back(st, aside, now, &e);
    }
    carry_swap(&mut *st.ops, &set, &cur, aside, &dev);
    if let Err(e) = st.ops.flush(&top) {
        discard();
        return put_back(st, aside, now, &format!("the change could not be written to {dev}: {e}"));
    }
    Ok(())
}

/// After a step failed (WHY) once the system that starts next is @: the systems put back as they were, and the command stops.
/// The chroot is unmounted, the snapshot collection and the swap subvolume go back into BEFORE (the subvolume that was @) when
/// they had moved, the current @ gets a name of its own again (`Now`) and BEFORE is @ again, a rollback's copy is deleted, and
/// the btrfs is flushed to the disk. /boot is as it was: the failed step left it so. A nested subvolume that cannot go back
/// does not keep the previous system from being put back (its kernel is the one on /boot): it stays where it is, with the copy
/// that holds it, and where that is is said. When a rename of the systems themselves fails, the partition keeps an @ with the
/// snapshot collection in it, whenever the renames back still work.
fn put_back<T>(st: &mut St, before: &str, now: &Now, why: &str) -> Res<T> {
    unmount_root(st);
    let (top, dev) = (st.top.clone(), st.device.clone());
    let away = match now {
        Now::Copy => NEXT,
        Now::Was(name) => name,
    };
    let (cur, was, off) = (format!("{top}/@"), format!("{top}/{before}"), format!("{top}/{away}"));
    let ops = &mut *st.ops;
    let mut left: Vec<String> = vec![];
    for name in [".snapshots", SWAP] {
        if let Err(e) = move_nested(ops, &cur, &was, name) {
            left.push(format!("{e}, so it stays in {away}: at the top of {dev} (subvolid=5), move {away}/{name} to @/{name}"));
        }
    }
    let renamed = match ops.rename(&cur, &off) {
        Err(e) => Err(format!("could not move {cur} back to {off}: {e}")),
        Ok(()) => ops.rename(&was, &cur).map_err(|e| {
            let e = format!("could not move {was} back to {cur}: {e}");
            // never a partition without @
            match ops.rename(&off, &cur) {
                Ok(()) => e,
                Err(e2) => format!("{e}; and {off} could not go back to {cur}: {e2}, so the partition has no @: rename {before} to @"),
            }
        }),
    };
    if let Err(e) = renamed {
        // the system that starts next is @ still, and keeps what moved into it
        let mut why = format!("{why}; putting the previous system back failed too: {e}. The previous system is {before} on {dev}");
        for name in [".snapshots", SWAP] {
            if let Err(e) = move_nested(ops, &was, &cur, name) {
                why += &format!("; {e}, so it stays in {before}");
            }
        }
        if Loader::of(&was) == Loader::SystemdBoot {
            why += ", and /boot still holds its boot files";
        }
        let _ = ops.flush(&top);
        ops.note(&why);
        return die(&format!("{why} (see the recovery guide)"));
    }
    // a copy that still holds a nested subvolume is not deleted (btrfs would refuse); what is there decides, as in `let_go`
    if matches!(now, Now::Copy) && left.is_empty() && !ops.delete(&off) && sh::exists(&off) {
        left.push(format!("the unfinished copy {off} could not be deleted (the next rollback deletes it)"));
    }
    if let Err(e) = ops.flush(&top) {
        left.push(format!("this could not be written to {dev}, which may be failing: {e}"));
    }
    let end = if left.is_empty() {
        "the system was put back as it was".into()
    } else {
        format!("the previous system was put back, but {}", left.join("; "))
    };
    ops.note(&format!("{why}; {end}"));
    die(&format!("{why}; {end}"))
}

/// On systemd-boot: the system that starts next, the subvolume NEXT at the top (a rollback's copy of a snapshot, or the system
/// an undo puts back, by its own name), made @ with its own boot files. First, while nothing a start reads has changed: it is
/// mounted for a chroot with its boot partition, the boot partition is locked (`lock_boot`), and its boot files are made
/// beside their places (`boot_files::stage`) and flushed to the disk. When that fails or the run is stopped, nothing changes
/// (`let_go`). Then it becomes @ (`switch`; the system now becomes ASIDE), and the boot files are put in place and flushed
/// (`Staged::commit`), so /boot changes only once the subvolumes it belongs to are on the disk. When one of these fails, the previous system is put back (`put_back`;
/// NOW says what @ is then), unless /boot holds part of the new files and cannot be put back itself: the systems then stay as
/// they are and the run does its other steps (`St::unfinished`). BACK: the folder in /boot/rollback of the system an undo puts
/// back. Ok: its boot files, in words; the lock is let go.
fn switch_boot(st: &mut St, next: &str, aside: &str, now: &Now, back: Option<&str>) -> Res<String> {
    let root = match st.ops.mount(&format!("{}/{next}", st.top)) {
        Ok(r) => r,
        Err(e) => return let_go(st, next, now, &format!("its boot files could not be made: {e}")),
    };
    st.root = root.clone();
    if st.ops.interrupted() {
        return let_go(st, next, now, STOPPED);
    }
    match lock_boot(&*st.ops, &root) {
        Ok(l) => st.lock = Some(l),
        Err(e) if e == STOPPED => return let_go(st, next, now, STOPPED),
        Err(e) => return let_go(st, next, now, &format!("its boot files could not be made: {e}")),
    }
    let id = match boot::os_id(&root) {
        Ok(id) => id,
        Err(e) => return let_go(st, next, now, &format!("its boot files could not be made: its os-release: {e}")),
    };
    // its own keys, inside it: never the keys (or the lack of them) of the system this runs on
    let keys = sh::is_dir(&at(&root, crate::sbctl::KEYS));
    let plan = boot_files::plan(&root, &id, &boot::kernels(&root), back, keys);
    say("Making its boot files (this takes a while) ...");
    let staged = {
        let ops = &*st.ops;
        let sign = |input: &str, out: &str| ops.sign(&root, input, out);
        let work = ops.work();
        let signer: Option<(&str, boot::Signer)> = if keys { Some((&work, &sign)) } else { None };
        boot_files::stage(&root, &plan, aside, back, signer, &boot::free_bytes, &|| ops.interrupted())
    };
    let staged = match staged {
        Ok(s) if st.ops.interrupted() => {
            s.discard();
            return let_go(st, next, now, STOPPED);
        }
        // on the disk before anything changes: a start after a power cut finds them whole, or as it was
        Ok(s) => match st.ops.flush(&at(&root, boot::BOOT)) {
            Ok(()) => s,
            Err(e) => {
                s.discard();
                return let_go(st, next, now, &format!("its boot files could not be written to the disk: {e}"));
            }
        },
        // a Ctrl+C also ends the signing (it runs in the terminal's group), whose failure is then the stop's
        Err(_) if st.ops.interrupted() => return let_go(st, next, now, STOPPED),
        Err(e) => return let_go(st, next, now, &format!("its boot files could not be made: {e}")),
    };
    switch(st, next, aside, now, &|| staged.discard())?;
    let ops = &*st.ops;
    match staged.commit(&|from, to| ops.rename(from, to), &|p| ops.flush(p)) {
        Ok(()) => {}
        Err((e, true)) => return put_back(st, aside, now, &format!("its boot files could not be put in place: {e}")),
        Err((e, false)) => {
            // an undo has no undo of its own
            let undo = if matches!(now, Now::Copy) { "before restarting, try 'labyrinth-rollback undo'; else " } else { "" };
            let left = back.map_or(String::new(), |name| keep_images(ops, &root, name, aside));
            let why = format!(
                "its boot files could not be put in place: {e}. /boot holds part of them, so the systems are left as they are: the \
                 previous one is {aside}, and the one that starts next may not start: {undo}repair the boot loader with \
                 labyrinth-rescue from the USB stick, which makes its boot files again (see the recovery guide){left}"
            );
            st.ops.note(&why);
            st.unfinished = Some(why);
        }
    }
    st.lock = None;
    Ok(boot_files::described(&plan, keys))
}

/// After an undo that left /boot (at ROOT) half changed: the folder in /boot/rollback of the system it put back, NAME, which
/// holds the images that are not in place, moved into that of the system set aside, ASIDE. No subvolume is called NAME now, so
/// the running system's keeper, which the undo itself starts when it put that system back, would remove it; there it stays as
/// long as ASIDE does. Where the images are, as the end of the message.
fn keep_images(ops: &dyn Ops, root: &str, name: &str, aside: &str) -> String {
    let (from, dir) = (boot_files::folder(root, name), boot_files::folder(root, aside));
    if !sh::is_dir(&from) {
        return String::new();
    }
    let moved = sh::mkdir_p(&dir).is_ok() && ops.rename(&from, &format!("{dir}/{name}")).is_ok();
    let place = if moved { format!("{aside}/{name}") } else { format!("{name}, until this system's boot keeper removes them") };
    format!(". The images kept for it that are not in place are still in {}/{place}", boot::ROLLBACK)
}

/// The same on GRUB, whose files are in the system itself: NEXT gets the current GRUB modules when it needs them (`carry_grub`),
/// then becomes @ (`switch`). Until then nothing changes when a step fails or the run is stopped.
fn switch_grub(st: &mut St, next: &str, aside: &str, now: &Now) -> Res<()> {
    let (cur, sys) = (format!("{}/@", st.top), format!("{}/{next}", st.top));
    if let Err(e) = carry_grub(&mut *st.ops, &cur, &sys) {
        return let_go(st, next, now, &e);
    }
    if st.ops.interrupted() {
        return let_go(st, next, now, STOPPED);
    }
    switch(st, next, aside, now, &|| ())
}

/// Whether A and B are the same subvolume: btrfs gives each its own device number, whatever the mount it is seen through.
fn same(a: &str, b: &str) -> bool {
    use std::os::unix::fs::MetadataExt;
    matches!((fs::metadata(a), fs::metadata(b)), (Ok(x), Ok(y)) if x.dev() == y.dev() && x.ino() == y.ino())
}

/// The note that this computer may not start again (update_end.rs) is about the system that runs, its root at RUNNING. When that
/// is set aside (as SET_ASIDE, or by a rollback before this one, on the same btrfs) and the next one can start (WELL), the restart is
/// right now: the note, at PATH, is put away, and until then nobody writes one. When an undo puts that system back as NEXT, the note
/// is back, and LOOK looks at the system anew: Some says so, and whether it can start.
fn problem(path: &str, running: &str, next: &str, set_aside: &str, well: bool, look: &dyn Fn() -> bool) -> Option<bool> {
    let away = update_end::put_away(path);
    let beside = std::path::Path::new(set_aside).parent().and_then(|top| fs::read_dir(top).ok());
    if same(running, next) {
        let had_one = fs::metadata(&away).is_ok_and(|m| m.len() > 0);
        let _ = if had_one { fs::rename(&away, path) } else { sh::rm_f(&away) };
        return Some(look());
    }
    if well && beside.into_iter().flatten().flatten().any(|e| same(running, &e.path().to_string_lossy())) {
        // (one that is put away already stays)
        if fs::rename(path, &away).is_err() && !sh::exists(&away) {
            let _ = fs::write(&away, "");
        }
    }
    None
}

/// What the end of a rollback or an undo says when the system that starts next MISSES something; OR what else can be done.
fn beware(misses: &[String], or: &str) -> String {
    format!(
        "Done, but that system may not start either. {}. Please do not restart. Take another snapshot (labyrinth-rollback list){or}.",
        misses.join("; ")
    )
}

/// After a rollback or an undo on systemd-boot: the mark that the restart is awaited (`PENDING`, at MARK), saying WHAT, written
/// when the system running (its root at RUNNING) is the one set aside (SET_ASIDE), removed when it is the system that starts
/// next (NEXT: an undo put it back), and left as it is when it is neither (the rescue stick, a system on another disk). Whether
/// the running system now waits for the restart.
fn waiting(mark: &str, running: &str, next: &str, set_aside: &str, what: &str) -> bool {
    if same(running, next) {
        let _ = sh::rm_f(mark);
        return false;
    }
    if !same(running, set_aside) {
        return false;
    }
    if let Err(e) = sh::write(mark, format!("{what}\n").as_bytes()) {
        warn(&format!("could not write {mark}: {e}"));
    }
    true
}

/// What the end of a rollback or an undo says when the running system waits for the restart (`waiting`).
const RESTART_FIRST: &str = "Restart before installing or updating anything: until then this system and the one that starts \
                             next share /boot, and package installs and updates wait for the restart.";

/// The note in the system that starts next that says where it came from (`MARK`), written with TEXT after a rollback and removed
/// after an undo. Nothing needs it to start, so when that fails the run goes on: only what `status` says is wrong then.
fn mark(st: &mut St, text: Option<&str>) {
    let p = format!("{}/@/{MARK}", st.top);
    let (done, m) = match text {
        Some(t) => (sh::write(&p, t.as_bytes()), "could not write"),
        None => (sh::rm_f(&p), "could not remove"),
    };
    if let Err(e) = done {
        let says =
            if text.is_some() { "does not say that this rollback was made" } else { "still says that the system was made by a rollback" };
        let m = format!("{m} {p}: {e}; only 'labyrinth-rollback status' reads it, and it {says}");
        warn(&m);
        st.ops.note(&m);
    }
}

/// The keeper, in the chroot of the system that starts next: the boot menu's older versions made to match the snapshots it now
/// holds, signed with its keys. It says what it did; when it could not run, that is said too, and the menu follows at the
/// keeper's next run (each snapshot starts one). While /boot is half changed (`St::unfinished`) it does not run: after an
/// undo it could remove the images that did not go back (`keep_images`, when they could not be moved).
fn keeper_sync(st: &mut St) {
    if st.unfinished.is_some() {
        return;
    }
    let code = st.ops.keeper(&st.root);
    if code != 0 {
        let m = format!(
            "labyrinth-boot-keeper sync did not do its work in the system that starts next (exit code {code}): the boot menu's older \
             versions follow at its next run"
        );
        warn(&m);
        st.ops.note(&m);
    }
}

// ---- the commands

/// `discard-hibernation`: the image of a hibernated system discarded on purpose (`hibernation::discard`), after a yes.
fn discard_hibernation(st: &mut St) -> Res<()> {
    device(st)?;
    let area = match st.ops.hibernated(&st.device).found {
        Found::Image(area, _) => area,
        Found::Nothing => {
            say(&format!("The system on {} is not hibernated: there is no image to discard.", st.device));
            return Ok(());
        }
        Found::Unknown(why) => return die(&format!("{}; nothing was changed", hibernation::unknown(&st.device, &why))),
    };
    say(&format!("The system on {} is hibernated: {area} holds what was open when it was.", st.device));
    say("Discarding the image writes the swap signature back and changes nothing else. What was open and not saved is lost, and");
    say("the next start is a normal one, as after a power cut.");
    if st.dry {
        say("Dry run: nothing was changed.");
        return Ok(());
    }
    confirm(st, "This cannot be undone.")?;
    match hibernation::discard(&st.device) {
        Ok(area) => {
            st.ops.note(&format!("discarded the hibernated system's image in {area} on {}", st.device));
            say("Done: the image is discarded.");
            Ok(())
        }
        Err(e) => die(&format!("the image could not be discarded: {e}")),
    }
}

/// The snapshots in a snapshot collection, by number.
fn numbers(dir: &str) -> Vec<String> {
    let mut nums: Vec<String> = match fs::read_dir(dir) {
        Ok(rd) => rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| sh::digits(n)).collect(),
        Err(_) => vec![],
    };
    // sort -n: by value (leading zeros do not count), then by the bytes
    nums.sort_by(|a, b| {
        let (x, y) = (a.trim_start_matches('0'), b.trim_start_matches('0'));
        x.len().cmp(&y.len()).then_with(|| x.cmp(y)).then_with(|| a.cmp(b))
    });
    nums.retain(|f| sh::is_dir(&format!("{dir}/{f}/snapshot")));
    nums
}

/// Whether a command line is pacman's update of the whole system: -S with -u, in one word or several, or their long names (a prefix
/// that names only them will do: pacman takes one too, and snap-pac cuts the line). None: the cut hides it. snap-pac keeps 72
/// characters, and yay writes its options in any order, `--ignore NAME` for each package that is held back, so "-u" can lie behind
/// them.
fn updates_all(command: &str) -> Option<bool> {
    let is = |word: &str, long: &str, least: &str| word.starts_with(least) && long.starts_with(word);
    let mut words = command.split_whitespace().skip(1).peekable();
    let (mut sync, mut all, mut only_options) = (false, false, true);
    while let Some(word) = words.next_if(|w| *w != "--") {
        let short = word.starts_with('-') && !word.starts_with("--");
        sync |= short && word.contains('S') || is(word, "--sync", "--syn");
        all |= short && word.contains('u') || is(word, "--sysupgrade", "--sysu");
        // the word after a long option can be its value
        if word.starts_with("--") {
            words.next_if(|w| !w.starts_with('-'));
        }
        only_options &= word.starts_with('-');
    }
    // a "--" at the very end can be the beginning of an option
    let cut = command.chars().count() >= 72 && words.nth(1).is_none();
    if sync && !all && only_options && cut {
        None
    } else {
        Some(sync && all)
    }
}

/// What the snapshot for the last update is from before.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Before {
    Update,
    /// as far as its description goes
    PerhapsUpdate,
    /// no snapshot is from before an update: any change of the packages
    Change,
}

impl Before {
    /// Said about the snapshots, not about the updates: one can have been made without a snapshot, or by a program that does not say
    /// what it does.
    fn words(self, n: &str) -> String {
        match self {
            Before::Update => format!("Snapshot {n} is the newest one that says it is from before an update of the whole system."),
            Before::PerhapsUpdate => format!(
                "Snapshot {n} may be from before the last update of the whole system: its description is cut off before it could say so. \
                 Look at its date; labyrinth-rollback list shows the others."
            ),
            Before::Change => format!(
                "No snapshot says it is from before an update of the whole system. Snapshot {n} is the newest one from before a change of \
                 the packages."
            ),
        }
    }
}

/// The snapshot in a collection to go back to for the last update, and what it is from before. snap-pac, snapper's
/// pacman hook on every install, takes one of the kind "pre" before every package transaction and describes it with pacman's
/// command line: the newest one of an update of the whole system, or of what can be one as far as the line goes (going further back
/// would undo more than asked), and only without any the newest of them all.
pub fn last_pre(dir: &str) -> Option<(String, Before)> {
    let says = |n: &String, tag: &str| xml(&format!("{dir}/{n}/info.xml"), tag);
    let pre: Vec<String> = numbers(dir).into_iter().rev().filter(|n| says(n, "type") == "pre").collect();
    let update = pre.iter().find_map(|n| match updates_all(&says(n, "description")) {
        Some(true) => Some((n, Before::Update)),
        Some(false) => None,
        None => Some((n, Before::PerhapsUpdate)),
    });
    update.or(pre.first().map(|n| (n, Before::Change))).map(|(n, before)| (n.clone(), before))
}

/// `last-update`: the number of the snapshot from before the last update, said with what it is (the rollback then says its date and
/// description and asks, as for a number given by hand).
/// The partition is unmounted again: the rollback mounts it the way it needs.
fn before_last_update(st: &mut St) -> Res<String> {
    mount_top(st, "ro")?;
    let found = last_pre(&format!("{}/@/.snapshots", st.top));
    unmount_top(st);
    let Some((n, before)) = found else {
        return die(&format!("no snapshot from before an update on {} (see: labyrinth-rollback list)", st.device));
    };
    say(&before.words(&n));
    Ok(n)
}

fn list(st: &mut St) -> Res<()> {
    mount_top(st, "ro")?;
    let dir = format!("{}/@/.snapshots", st.top);
    if !sh::is_dir(&dir) {
        return die(&format!("no snapshots on {}", st.device));
    }
    println!("{} {} {} Description", sh::pad("Number", 6), sh::pad("Date", 17), sh::pad("Kind", 8));
    for f in numbers(&dir) {
        let info = format!("{dir}/{f}/info.xml");
        println!("{} {} {} {}", sh::pad(&f, 6), sh::pad(&when(&info), 17), sh::pad(&xml(&info, "type"), 8), xml(&info, "description"));
    }
    Ok(())
}

fn status(st: &mut St) -> Res<()> {
    mount_top(st, "ro")?;
    say(&format!("Partition: {}", st.device));
    let mark = format!("{}/@/{MARK}", st.top);
    if sh::is_file(&mark) {
        say(&format!("The system (@) was made by a rollback: {}", sh::cat(&mark).unwrap_or_default()));
    } else {
        say("The system (@) has not been rolled back.");
    }
    let mut kept: Vec<String> = sh::glob(&st.top, |n| n.starts_with("@broken-"));
    kept.extend(sh::glob(&st.top, |n| n.starts_with("@rolled-back-")));
    let kept: Vec<&str> = kept.iter().filter(|k| sh::exists(k)).map(|k| sh::base(k)).collect();
    if kept.is_empty() {
        say("No earlier systems are kept.");
    } else {
        say(&format!("Earlier systems kept (delete them when sure; see the recovery guide): {}", kept.join(" ")));
    }
    // what could not move into @ stays in a kept system, or in the copy of a rollback that failed, until it is moved by hand
    print!("{}", left_behind(st, &[&kept[..], &[NEXT]].concat()));
    Ok(())
}

fn rollback(st: &mut St) -> Res<()> {
    let n = st.arg.clone();
    mount_top(st, if st.dry { "ro" } else { "rw" })?;
    let top = st.top.clone();
    let info = format!("{top}/@/.snapshots/{n}/info.xml");
    let snap = format!("{top}/@/.snapshots/{n}/snapshot");
    if !st.ops.is_subvol(&snap) {
        return die(&format!("snapshot {n} does not exist on {} (see: labyrinth-rollback list)", st.device));
    }
    let desc = xml(&info, "description");
    let date = when(&info);
    let kept = format!("@broken-{}", sh::date("%Y-%m-%d-%H%M%S"));
    if sh::exists(&format!("{top}/{kept}")) {
        return die(&format!("{kept} already exists"));
    }
    let sd = Loader::of(&format!("{top}/@")) == Loader::SystemdBoot;
    let fourth = if sd {
        let (kernels, signed) = boot_check(&proc_cmdline(), &snap, &format!("snapshot {n}")).or_else(|e| die(&e))?;
        Some(boot_step(&kernels, signed, &kept))
    } else {
        grub_differs(&format!("{top}/@"), &snap).then(|| GRUB_STEP.to_string())
    };
    let swap = st.ops.is_subvol(&format!("{top}/@/{SWAP}"));
    let or = |s: &str, d: &str| if s.is_empty() { d.to_string() } else { s.to_string() };
    say(&format!(
        "Roll the system on {} back to snapshot {n} ({}, {}):",
        st.device,
        or(&date, "unknown date"),
        or(&desc, "no description")
    ));
    for step in plan(&n, &kept, swap, fourth) {
        say(&step);
    }
    say("Your home folder, /var/cache and /var/log are not touched. 'labyrinth-rollback undo' reverses this.");
    for miss in st.ops.misses(&snap, &top) {
        say(&format!("This snapshot may not start. {miss}. An older one may be better: labyrinth-rollback list"));
    }
    if st.dry {
        say("Dry run: nothing was changed.");
        return Ok(());
    }
    confirm(st, "It takes effect at the next restart.")?;
    sh::catch_signals();
    for line in roll_to_the_end(st, &n, &format!("snapshot {n} ({date}, {desc})"), &kept, sd)? {
        say(&line);
    }
    Ok(())
}

/// A rollback to snapshot N (FROM: with its date and description) once it is confirmed, the system now set aside as KEPT: the
/// switch (`roll`), then the note, the keeper and the hold on package transactions. Ok: what to say at the end. Err also when
/// /boot was left half changed (`St::unfinished`), once those steps are done.
fn roll_to_the_end(st: &mut St, n: &str, from: &str, kept: &str, sd: bool) -> Res<Vec<String>> {
    let top = st.top.clone();
    st.ops.note(&format!("rollback to {from} on {}; the previous system is kept as {kept}", st.device));
    let rolled = roll(st, n, kept, sd);
    let at_now = sh::date("%Y-%m-%d %H:%M:%S");
    // also when the previous system could not be put back: the copy is @ then, and `status` must say so
    if rolled.is_ok() || [kept, "@"].iter().all(|s| sh::exists(&format!("{top}/{s}"))) {
        mark(st, Some(&format!("from {from} at {at_now}; previous system: {kept}\n")));
    }
    let files = rolled?;
    let misses = st.ops.misses(&format!("{top}/@"), &top);
    let well = st.unfinished.is_none() && misses.is_empty();
    st.ops.problem(&format!("{top}/@"), &format!("{top}/{kept}"), well);
    let wait = sd && {
        keeper_sync(st);
        let what = format!("the rollback to snapshot {n} on {} at {at_now}", st.device);
        st.ops.hold(&format!("{top}/@"), &format!("{top}/{kept}"), &what)
    };
    unsafe { libc::sync() };
    if let Some(why) = st.unfinished.take() {
        return die(&why);
    }
    st.ops.note(&format!("rollback to snapshot {n} done"));
    let mut done = vec![if well {
        format!("Done. Restart to start the system as it was in snapshot {n}.")
    } else {
        beware(&misses, ", or go back: labyrinth-rollback undo")
    }];
    if let Some(files) = files {
        done.push(format!("Its boot files: {files}; the ones they replaced are kept in {}/{kept}.", boot::ROLLBACK));
    }
    if wait && well {
        done.push(RESTART_FIRST.into());
    }
    done.push(deletable(kept, st.ops.is_subvol(&format!("{top}/{kept}/{SWAP}"))));
    Ok(done)
}

/// A rollback to snapshot N once it is confirmed, the system now set aside as KEPT: the copy is made as `NEXT` and pacman's lock
/// goes from it (`unlock_pacman`), then it becomes @ with the boot files it needs, on systemd-boot (SD: `switch_boot`) or on
/// GRUB (`switch_grub`). Ok: on systemd-boot, the boot files of the system that starts next, in words.
fn roll(st: &mut St, n: &str, kept: &str, sd: bool) -> Res<Option<String>> {
    let (cur, next) = (format!("{}/@", st.top), format!("{}/{NEXT}", st.top));
    if st.ops.is_subvol(&next) {
        // a run cut short (a power cut) before its copy became @: the system was not changed then
        if !st.ops.delete(&next) && sh::exists(&next) {
            return die(&format!("{next}, the copy an earlier rollback did not finish, could not be deleted; nothing was changed"));
        }
        st.ops.note(&format!("deleted {next}, the copy an earlier rollback did not finish"));
    }
    if sh::exists(&next) {
        return die(&format!("{next} is in the way and is not a subvolume; nothing was changed"));
    }
    if !copied(&mut *st.ops, &format!("{cur}/.snapshots/{n}/snapshot"), &next) {
        st.ops.note(&format!("copying snapshot {n} failed; nothing was changed"));
        return die(&format!("could not copy snapshot {n}; nothing was changed"));
    }
    if let Err(e) = unlock_pacman(&next) {
        return let_go(st, NEXT, &Now::Copy, &e);
    }
    if sd {
        return switch_boot(st, NEXT, kept, &Now::Copy, None).map(Some);
    }
    switch_grub(st, NEXT, kept, &Now::Copy).map(|()| None)
}

fn undo(st: &mut St) -> Res<()> {
    mount_top(st, if st.dry { "ro" } else { "rw" })?;
    let top = st.top.clone();
    let last = match sh::glob(&top, |n| n.starts_with("@broken-")).pop() {
        Some(l) => l,
        None => return die("there is no earlier system to put back (no @broken-*)"),
    };
    let aside = format!("@rolled-back-{}", sh::date("%Y-%m-%d-%H%M%S"));
    let name = sh::base(&last).to_string();
    let sd = Loader::of(&format!("{top}/@")) == Loader::SystemdBoot;
    let boot_line = if sd {
        let (_, signed) = boot_check(&proc_cmdline(), &last, &name).or_else(|e| die(&e))?;
        Some(undo_boot_line(&name, signed, &aside))
    } else {
        None
    };
    let swap = st.ops.is_subvol(&format!("{top}/@/{SWAP}"));
    say(&format!("Put back {name} as the system on {}; the current one is kept as {aside}.", st.device));
    say(&format!("The {} back into {name}.", carried(swap)));
    if let Some(l) = &boot_line {
        say(l);
    }
    if st.dry {
        say("Dry run: nothing was changed.");
        return Ok(());
    }
    if sh::exists(&format!("{top}/{aside}")) {
        return die(&format!("{aside} already exists"));
    }
    confirm(st, "It takes effect at the next restart.")?;
    sh::catch_signals();
    for line in undo_to_the_end(st, &name, &aside, sd)? {
        say(&line);
    }
    Ok(())
}

/// The same for an undo (`put_last`): NAME becomes the system again, the current one is set aside as ASIDE.
fn undo_to_the_end(st: &mut St, name: &str, aside: &str, sd: bool) -> Res<Vec<String>> {
    let top = st.top.clone();
    st.ops.note(&format!("undo: {name} becomes the system again; the current one is kept as {aside}"));
    let files = put_last(st, name, aside, sd)?;
    mark(st, None);
    let misses = st.ops.misses(&format!("{top}/@"), &top);
    let well = st.unfinished.is_none() && misses.is_empty();
    let runs = st.ops.problem(&format!("{top}/@"), &format!("{top}/{aside}"), well);
    let wait = sd && {
        keeper_sync(st);
        let what = format!("the undo on {} at {}, which puts back {name}", st.device, sh::date("%Y-%m-%d %H:%M:%S"));
        st.ops.hold(&format!("{top}/@"), &format!("{top}/{aside}"), &what)
    };
    unsafe { libc::sync() };
    if let Some(why) = st.unfinished.take() {
        return die(&why);
    }
    st.ops.note("undo done");
    let first = match runs {
        None if !well => beware(&misses, ""),
        None => "Done. Restart to start the system that was set aside.".to_string(),
        Some(true) => "Done. That is the system that runs now, so no restart is needed.".into(),
        Some(false) => format!("Done. That is the system that runs now. Do not restart before it is repaired: {}", update_end::command()),
    };
    let mut done = vec![first];
    if let Some(files) = files {
        done.push(format!("Its boot files: {files}; the ones they replaced are kept in {}/{aside}.", boot::ROLLBACK));
    }
    if wait && well {
        done.push(RESTART_FIRST.into());
    }
    Ok(done)
}

/// An undo once it is confirmed: the system set aside as NAME becomes @ again, the current one is set aside as ASIDE, on
/// systemd-boot (SD: `switch_boot`, with NAME's boot files made while it still has its name) or on GRUB (`switch_grub`). Ok: on
/// systemd-boot, its boot files, in words.
fn put_last(st: &mut St, name: &str, aside: &str, sd: bool) -> Res<Option<String>> {
    let was = Now::Was(name.to_string());
    if sd {
        return switch_boot(st, name, aside, &was, Some(name)).map(Some);
    }
    switch_grub(st, name, aside, &was).map(|()| None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_signed_is_made_where_the_chroot_sees_it() {
        let real = Real { root: "/run/labyrinth-rollback-root.1".into(), mounted: false };
        let file = format!("{}/signed.efi", real.work());
        // arch-chroot shows this system's /run there, so a file below the folder of the system itself has another path inside
        assert!(boot::sign_inside_argv(&real.root, &file, &file).is_ok() && !file.starts_with(&format!("{}/", real.root)), "{file}");
    }

    #[test]
    fn xml_takes_what_sed_took() {
        let t = crate::testutil::TempDir::new();
        let p = t.p("info.xml");
        fs::write(&p, "<snapshot>\n  <date>2026-10-26 22:00:01</date>\n  <description>a <b> c</description>\n</snapshot>\n").unwrap();
        assert_eq!(xml(&p, "date"), "2026-10-26 22:00:01");
        assert_eq!(xml(&p, "description"), "a <b> c");
        assert_eq!(xml(&p, "type"), "");
        fs::write(&p, "<d>a</d><d>b</d>\n<d>c</d>\n").unwrap();
        assert_eq!(xml(&p, "d"), "b");
        fs::write(&p, b"<d>\xff</d>\n<d>ok</d>\n").unwrap();
        assert_eq!(xml(&p, "d"), "ok");
        assert_eq!(xml(&t.p("none"), "d"), "");
    }

    /// A snapshot collection as snapper keeps it: (number, kind, description) each.
    fn collection(snaps: &[(&str, &str, &str)]) -> crate::testutil::TempDir {
        let t = crate::testutil::TempDir::new();
        for (n, kind, description) in snaps {
            fs::create_dir_all(t.p(&format!("{n}/snapshot"))).unwrap();
            let info = format!(
                "<?xml version=\"1.0\"?>\n<snapshot>\n  <type>{kind}</type>\n  <num>{n}</num>\n  <date>2026-12-20 18:00:01</date>\n  \
                 <description>{description}</description>\n  <cleanup>number</cleanup>\n</snapshot>\n"
            );
            fs::write(t.p(&format!("{n}/info.xml")), info).unwrap();
        }
        t
    }

    #[test]
    fn the_snapshot_from_before_the_last_update() {
        let last = |snaps: &[(&str, &str, &str)]| last_pre(&collection(snaps).p(""));
        let update = "pacman -Syu --noconfirm --config /etc/pacman.conf --";
        let hour = ("1", "single", "timeline");
        // the update, what came to the system with it, and an app: each a transaction of its own
        let mut snaps =
            vec![hour, ("7", "pre", update), ("8", "post", "mesa systemd"), ("9", "pre", "pacman -S --needed --noconfirm gparted")];
        assert_eq!(last(&snaps), Some(("7".into(), Before::Update)));
        snaps.extend([("10", "post", "gparted"), ("11", "single", update), ("12", "pre", "pacman -Rs krita"), ("13", "post", "krita")]);
        assert_eq!(last(&snaps), Some(("7".into(), Before::Update)));
        snaps.push(("20", "pre", "pacman -Syu"));
        assert_eq!(last(&snaps), Some(("20".into(), Before::Update)), "the newest update, by number");
        // none from before an update: the newest from before any change, and it says so
        assert_eq!(
            last(&[hour, ("7", "pre", "pacman -S krita"), ("9", "pre", "before NVIDIA drivers")]),
            Some(("9".into(), Before::Change))
        );
        // yay's own order, which changes from one update to the next: "-u" lies behind the cut in some
        let cut = "pacman -S --ignore linux-cachyos --ignore linux-cachyos-lts --ignore nvi";
        let app = "pacman -S --needed --noconfirm --config /etc/pacman.conf -- ttf-lexend g";
        let snaps = [("7", "pre", update), ("9", "pre", cut), ("11", "pre", app)];
        assert_eq!((cut.len(), app.len()), (72, 72));
        assert_eq!(last(&snaps), Some(("9".into(), Before::PerhapsUpdate)));
        assert_eq!(last(&[hour, ("2", "", "")]), None);
        assert_eq!(last(&[]), None);
    }

    /// What it says is about what the snapshots say, so it holds also when an update left none, or one that does not tell.
    #[test]
    fn the_words_for_the_last_update_claim_no_more_than_the_snapshots_say() {
        assert_eq!(Before::Update.words("7"), "Snapshot 7 is the newest one that says it is from before an update of the whole system.");
        let perhaps = Before::PerhapsUpdate.words("9");
        assert!(perhaps.starts_with("Snapshot 9 may be from before the last update of the whole system: "), "{perhaps}");
        assert!(perhaps.contains("cut off") && perhaps.contains("labyrinth-rollback list"), "{perhaps}");
        let none = "No snapshot says it is from before an update of the whole system. Snapshot 2 is the newest one from before a change of the packages.";
        assert_eq!(Before::Change.words("2"), none);
    }

    #[test]
    fn an_update_of_the_whole_system_by_its_command_line() {
        // snap-pac cuts the line to 72 characters
        let cut = &"pacman --sync --refresh --noconfirm --config /etc/pacman.conf --sysupgrade --needed"[..72];
        assert!(cut.ends_with(" --sysupgra"), "{cut}");
        for yes in [
            "pacman -Syu",
            "/usr/bin/pacman -Su krita",
            "pacman -Syyuu --noconfirm",
            "pacman --noconfirm -uyS",
            "pacman -Syu --noconfirm --config /etc/pacman.conf --", // Agora's
            "pacman -S -y -u --config /etc/pacman.conf --",         // yay's
            "pacman --sync --refresh --sysupgrade",
            cut,
        ] {
            assert_eq!(updates_all(yes), Some(true), "{yes}");
        }
        for no in [
            "pacman -S --needed --noconfirm uucp",
            "pacman -Sy uucp",
            "pacman -Rsu krita",
            "pacman -U --config /etc/pacman.conf -- /home/me/.cache/yay/x/x-1-1-x86_64.pkg.tar.zst",
            "pacman -S --sysroot /mnt krita",
            "pacman -S -- -u",
            "-Syu",
            "pacman",
            "before NVIDIA drivers",
            "",
        ] {
            assert_eq!(updates_all(no), Some(false), "{no}");
        }
        // 72 characters with only options so far: the cut can hide the "-u"
        for cut in [
            "pacman -S --ignore linux-cachyos --ignore linux-cachyos-lts --ignore nvi",
            "pacman -S -y --noconfirm --overwrite /opt/a-long-folder/of-something --c",
            "pacman --sync --refresh --noconfirm --config /etc/pacman.conf --needed -",
            "pacman -S -y --ignore linux-cachyos --ignore linux-lts --ignore foo12 --", // of the next --ignore
        ] {
            assert_eq!((cut.len(), updates_all(cut)), (72, None), "{cut}");
        }
        for app in [
            "pacman -S --needed --noconfirm krita gimp inkscape blender darktable obs",
            "pacman -S --noconfirm --needed --config /etc/pacman.conf -- ttf-lexend g",
            "pacman -U --noconfirm --overwrite /opt/a-long-folder/of-something/x --co",
            "pacman -R --noconfirm --config /etc/pacman.conf --dbpath /var/lib/pacman",
        ] {
            assert_eq!((app.len(), updates_all(app)), (72, Some(false)), "{app}");
        }
        // shorter, so not cut
        assert_eq!(updates_all("pacman -S --ignore linux-cachyos --noconfirm --config /etc/pacman.conf"), Some(false));
    }

    #[test]
    fn the_snapshots_of_a_collection_in_number_order() {
        let t = crate::testutil::TempDir::new();
        for n in ["10", "9", "2", "x", "3"] {
            fs::create_dir_all(format!("{}/{n}/snapshot", t.p(""))).unwrap();
        }
        fs::create_dir_all(format!("{}/4", t.p(""))).unwrap();
        assert_eq!(numbers(&t.p("")), ["2", "3", "9", "10"], "by value; a number without its snapshot is none");
    }

    #[test]
    fn snapper_dates() {
        let _g = crate::testutil::env_lock();
        std::env::set_var("TZ", "America/Denver");
        assert_eq!(local_time("2026-10-26 22:00:01").as_deref(), Some("2026-10-26 16:00"));
        assert_eq!(local_time("2026-10-26").as_deref(), Some("2026-10-25 18:00"));
        assert_eq!(local_time("2026-1-2 3:04:05").as_deref(), Some("2026-01-01 20:04"));
        assert_eq!(local_time("26-10-26 22:00:01").as_deref(), Some("2026-10-26 16:00"));
        assert_eq!(local_time("2026-10-26 22:00:01.5").as_deref(), Some("2026-10-26 16:00"));
        for bad in ["2026-02-30 10:00:00", "2026-10-26 24:00:00", "2026-10-26 23:59:60", "yesterday", "", "2026-10-26 22"] {
            assert_eq!(local_time(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_plan_names_the_swap_subvolume_when_there_is_one() {
        assert_eq!(
            plan("7", "@broken-X", false, None),
            [
                "  1. the current system is kept as @broken-X",
                "  2. a writable copy of snapshot 7 becomes the system",
                "  3. the snapshot collection moves into it",
            ]
        );
        let p = plan("7", "@broken-X", true, Some(GRUB_STEP.into()));
        assert_eq!(p.len(), 4);
        assert_eq!(p[2], "  3. the snapshot collection and the swap subvolume (/swap, for hibernation) move into it");
        assert!(p[3].starts_with("  4. GRUB was reinstalled"), "{}", p[3]);
    }

    #[test]
    fn on_systemd_boot_the_plan_names_the_kernels_their_signing_and_where_the_old_files_stay() {
        let kernels = [("linux-cachyos".to_string(), "6.18.1-2-cachyos".to_string()), ("linux-cachyos-lts".into(), "6.12.9-1-lts".into())];
        assert_eq!(
            boot_step(&kernels, true, "@broken-X"),
            "  4. its boot files go onto /boot: a unified kernel image and a copy of each of its kernels (linux-cachyos \
             6.18.1-2-cachyos, linux-cachyos-lts 6.12.9-1-lts), the images signed with its Secure Boot keys; the ones there now \
             are kept in /boot/rollback/@broken-X"
        );
        assert!(boot_step(&kernels[..1], false, "@broken-X")
            .contains("(linux-cachyos 6.18.1-2-cachyos), the images not signed: it has no Secure Boot keys;"));
        assert_eq!(
            undo_boot_line("@broken-X", true, "@rolled-back-Y"),
            "Its boot files go back onto /boot from /boot/rollback/@broken-X (an image not there, or one there that is not signed, \
             is built from it, signed with its Secure Boot keys), and the ones there now are kept in /boot/rollback/@rolled-back-Y."
        );
        assert!(undo_boot_line("@broken-X", false, "@rolled-back-Y")
            .contains("(an image not there is built from it, not signed: it has no Secure Boot keys)"));
    }

    #[test]
    fn a_swap_file_left_behind_is_said_with_the_way_to_move_it() {
        let m = swap_left("@broken-2026-12-16-101500", "/dev/mapper/labyrinth-root");
        assert!(m.starts_with("The swap file stays in @broken-2026-12-16-101500/swap/swapfile.\n"), "{m}");
        assert!(m.contains("deleting @broken-2026-12-16-101500 would delete it too"), "{m}");
        // the steps are the indented lines, each a command alone, so they paste as shown; mv -T never moves into a folder
        let steps: Vec<&str> = m.lines().filter(|l| l.starts_with("  ")).collect();
        assert_eq!(
            steps,
            [
                "  mount -o subvolid=5 /dev/mapper/labyrinth-root /mnt",
                "  rmdir /mnt/@/swap",
                "  mv -T /mnt/@broken-2026-12-16-101500/swap /mnt/@/swap",
                "  umount /mnt",
            ]
        );
        assert!(m.contains("never copy it"), "{m}");
        assert!(m.ends_with('\n'));
    }

    #[test]
    fn a_kept_system_that_holds_the_swap_file_is_deletable_only_after_it_moves_out() {
        assert_eq!(
            deletable("@broken-X", false),
            "When everything works, @broken-X can be deleted to free space (see the recovery guide); until then it is the way back."
        );
        assert_eq!(
            deletable("@broken-X", true),
            "When everything works and the swap file is moved out of it as said above, @broken-X can be deleted to free space \
             (see the recovery guide); until then it is the way back."
        );
    }

    #[test]
    fn only_a_subvolume_moves() {
        // plain folders, as a snapshot's empty folder in place of a subvolume is none: nothing moves and nothing is removed
        let t = crate::testutil::TempDir::new();
        fs::create_dir_all(t.p("old/swap")).unwrap();
        fs::write(t.p("old/swap/swapfile"), "").unwrap();
        fs::create_dir_all(t.p("new/swap")).unwrap();
        assert_eq!(move_nested(&Real::default(), &t.p("old"), &t.p("new"), "swap"), Ok(()));
        assert!(sh::is_file(&t.p("old/swap/swapfile")));
        assert!(sh::is_dir(&t.p("new/swap")));
    }

    #[test]
    fn trees() {
        let t = crate::testutil::TempDir::new();
        for (d, body) in [("a", "x"), ("b", "x")] {
            fs::create_dir_all(t.p(&format!("{d}/sub"))).unwrap();
            fs::write(t.p(&format!("{d}/sub/m.mod")), body).unwrap();
        }
        assert!(same_tree(&t.p("a"), &t.p("b")));
        fs::write(t.p("b/sub/m.mod"), "y").unwrap();
        assert!(!same_tree(&t.p("a"), &t.p("b")));
        fs::write(t.p("b/sub/m.mod"), "x").unwrap();
        fs::write(t.p("b/extra"), "").unwrap();
        assert!(!same_tree(&t.p("a"), &t.p("b")));
        assert!(!same_tree(&t.p("a"), &t.p("missing")));
    }

    // ---- the boot files on systemd-boot, and putting the previous system back, on plain folders

    use std::cell::{Cell, RefCell};
    use std::os::fd::AsRawFd;
    use std::path::Path;
    use std::rc::Rc;

    /// A folder that holds this file stands for a subvolume.
    const SUBVOLUME: &str = ".subvolume";
    const KEPT: &str = "@broken-2026-12-17-101500";
    const ASIDE: &str = "@rolled-back-2026-12-17-110000";

    /// What `Fake::snapshot` does.
    #[derive(Clone, Copy, Default, PartialEq)]
    enum Snap {
        #[default]
        Works,
        /// nothing is made
        Fails,
        /// the copy is made, but the program says it failed (it was ended once its work was done)
        MadeButFails,
    }

    /// The files under a folder with their bytes (`contents`).
    type Files = Vec<(String, Vec<u8>)>;

    /// What the stand-in saw, shared with the test.
    #[derive(Default)]
    struct Seen {
        log: RefCell<Vec<String>>,
        /// at each flush: what a start reads on /boot then (no temporary file), and whether the copy was @ by then, with the
        /// snapshot collection in it
        flushes: RefCell<Vec<(Files, bool)>>,
        /// whether /boot was locked while an image was signed
        locked: Cell<Option<bool>>,
    }

    /// The rollback's programs on plain folders: a folder with `SUBVOLUME` in it is a subvolume, a snapshot is `cp -a`, the system
    /// that starts next is its own chroot (its /boot links to the boot partition's folder; a mount follows it through renames, as a
    /// bind mount does), signing marks a copy as signed.
    #[derive(Default)]
    struct Fake {
        top: String,
        boot: String,
        sign_fails: bool,
        snap: Snap,
        /// `delete` removes the folder but says it failed (it was ended once its work was done)
        delete_says_no: bool,
        /// `delete` does nothing and says so
        delete_fails: bool,
        copy_fails: bool,
        /// renames that fail: (a part of FROM, the end of TO)
        rename_fails: Vec<(String, String)>,
        /// flushes that fail: (the end of the path, which one of that path's: 1 the first)
        flush_fails: Vec<(&'static str, usize)>,
        /// `interrupted` says yes from this question on (1: the first); 0: never
        stop_at: usize,
        asked: Cell<usize>,
        mounted: Option<fs::File>,
        hibernated: Looked,
        /// what `problem` says
        runs: Option<bool>,
        /// what `misses` says
        misses: Vec<String>,
        seen: Rc<Seen>,
    }

    impl Fake {
        fn log(&self, m: String) {
            self.seen.log.borrow_mut().push(m);
        }
    }

    /// Whether the boot partition of the system at ROOT is locked: another opening of it locks it only when nobody else has.
    fn locked(root: &str) -> bool {
        let probe = fs::File::open(format!("{root}/boot")).unwrap();
        unsafe { libc::flock(probe.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) != 0 }
    }

    impl Ops for Fake {
        fn is_subvol(&self, p: &str) -> bool {
            Path::new(&format!("{p}/{SUBVOLUME}")).is_file()
        }

        fn snapshot(&mut self, from: &str, to: &str) -> bool {
            self.log(format!("snapshot {from} {to}"));
            if self.snap != Snap::Fails {
                assert_eq!(sh::status(&["cp", "-a", "--", from, to]), 0);
            }
            self.snap == Snap::Works
        }

        fn delete(&mut self, p: &str) -> bool {
            self.log(format!("delete {p}"));
            // btrfs refuses a subvolume that holds another
            if self.delete_fails || [".snapshots", SWAP].iter().any(|n| self.is_subvol(&format!("{p}/{n}"))) {
                return false;
            }
            fs::remove_dir_all(p).is_ok() && !self.delete_says_no
        }

        fn rename(&self, from: &str, to: &str) -> std::io::Result<()> {
            // no rename on the boot partition (reached through the mounted system) without its lock: the running system's keeper
            // waits for it, and would remove what is on its way. GRUB's files are in the system itself
            if let Some((root, _)) = from.split_once("/boot/").filter(|(root, _)| root.starts_with("/proc/self/fd/")) {
                assert!(locked(root), "{from} is moved while /boot is not locked");
            }
            if self.rename_fails.iter().any(|(f, t)| from.contains(f.as_str()) && to.ends_with(t.as_str())) {
                return Err(std::io::Error::from_raw_os_error(libc::EIO));
            }
            sh::rename_new(from, to)
        }

        fn copy(&self, from: &str, to: &str) -> bool {
            !self.copy_fails && sh::status(&["cp", "-a", "--", from, to]) == 0
        }

        fn flush(&self, p: &str) -> std::io::Result<()> {
            // the boot partition is reached through the mounted system
            let what = format!("flush {}", if p.starts_with("/proc/self/fd/") { &p[p.find("/boot").unwrap()..] } else { p });
            self.log(what.clone());
            let nth = self.seen.log.borrow().iter().filter(|l| **l == what).count();
            let system = fs::read_to_string(format!("{}/@/which", self.top)).unwrap_or_default();
            let moved = system == "copy" && Path::new(&format!("{}/@/.snapshots/1/info.xml", self.top)).is_file();
            let boot = contents(&self.boot).into_iter().filter(|(p, _)| !sh::base(p).starts_with('.')).collect();
            self.seen.flushes.borrow_mut().push((boot, moved));
            if self.flush_fails.iter().any(|(end, n)| p.ends_with(end) && *n == nth) {
                return Err(std::io::Error::from_raw_os_error(libc::EIO));
            }
            Ok(())
        }

        fn mount(&mut self, sys: &str) -> Result<String, String> {
            self.log(format!("mount {sys}"));
            let f = fs::File::open(sys).map_err(|e| e.to_string())?;
            let root = format!("/proc/self/fd/{}", f.as_raw_fd());
            self.mounted = Some(f);
            Ok(root)
        }

        fn unmount(&mut self) {
            if self.mounted.take().is_some() {
                self.log("unmount".into());
            }
        }

        fn work(&self) -> String {
            format!("{}.work", self.top)
        }

        fn sign(&self, root: &str, input: &str, out: &str) -> Result<(), String> {
            self.log("sign".into());
            self.seen.locked.set(Some(locked(root)));
            if self.sign_fails {
                return Err("sbctl sign failed (exit code 1): no keys".into());
            }
            let mut b = fs::read(input).map_err(|e| e.to_string())?;
            boot::pe::tests::sign(&mut b);
            fs::write(out, b).map_err(|e| e.to_string())
        }

        fn keeper(&mut self, _root: &str) -> i32 {
            self.log("keeper".into());
            0
        }

        fn misses(&self, _root: &str, _top: &str) -> Vec<String> {
            self.misses.clone()
        }

        fn problem(&mut self, next: &str, set_aside: &str, well: bool) -> Option<bool> {
            assert!(self.is_subvol(next) && self.is_subvol(set_aside), "{next} {set_aside}");
            self.log(format!("note about an update, {}", if well { "it is well" } else { "half changed" }));
            self.runs
        }

        fn hold(&mut self, _next: &str, _set_aside: &str, what: &str) -> bool {
            self.log(format!("hold {what}"));
            true
        }

        fn interrupted(&self) -> bool {
            self.asked.set(self.asked.get() + 1);
            self.stop_at != 0 && self.asked.get() >= self.stop_at
        }

        fn note(&mut self, msg: &str) {
            self.log(format!("note {msg}"));
        }

        fn hibernated(&mut self, dev: &str) -> Looked {
            self.log(format!("hibernated {dev}"));
            self.hibernated.clone()
        }
    }

    fn put(path: &str, text: &str) {
        fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// A system at DIR (a subvolume) with KERNELS, the WHICH file naming it, /etc/kernel/cmdline, sbctl's keys when KEYS, and
    /// its /boot a link to BOOT.
    fn system(dir: &str, which: &str, kernels: &[(&str, &str)], keys: bool, boot: &str) {
        boot::test_system(dir, "labyrinth", kernels);
        put(&format!("{dir}/{SUBVOLUME}"), "");
        put(&format!("{dir}/which"), which);
        put(&format!("{dir}{}", boot::CMDLINE), "quiet root=UUID=1 rootflags=subvol=@ rw\n");
        if keys {
            fs::create_dir_all(at(dir, crate::sbctl::KEYS)).unwrap();
        }
        std::os::unix::fs::symlink(boot, format!("{dir}/boot")).unwrap();
    }

    /// The nested subvolume NAME of DIR, holding FILE.
    fn nested(dir: &str, name: &str, file: &str) {
        put(&format!("{dir}/{name}/{SUBVOLUME}"), "");
        put(&format!("{dir}/{name}/{file}"), file);
    }

    /// Every file under DIR (links followed) with its bytes, as paths from it.
    fn contents(dir: &str) -> Files {
        fn walk(base: &Path, p: &Path, out: &mut Files) {
            for e in fs::read_dir(p).into_iter().flatten().flatten() {
                if e.path().is_dir() {
                    walk(base, &e.path(), out);
                } else {
                    out.push((e.path().strip_prefix(base).unwrap().to_string_lossy().into_owned(), fs::read(e.path()).unwrap()));
                }
            }
        }
        let mut out = vec![];
        walk(Path::new(dir), Path::new(dir), &mut out);
        out.sort();
        out
    }

    /// /boot as a system with two kernels left it.
    fn boot_partition(t: &crate::testutil::TempDir) -> String {
        let boot = t.p("boot");
        for (f, text) in [
            ("EFI/Linux/labyrinth-linux-cachyos.efi", "uki 6.19"),
            ("EFI/Linux/labyrinth-linux-cachyos-lts.efi", "uki lts 6.12"),
            ("vmlinuz-linux-cachyos", "kernel 6.19"),
            ("vmlinuz-linux-cachyos-lts", "kernel lts 6.12"),
            ("loader/loader.conf", "timeout 2\n"),
        ] {
            put(&format!("{boot}/{f}"), text);
        }
        boot
    }

    /// The top of the partition before a rollback to snapshot 1: @ is the system now (two kernels) with the snapshot collection
    /// and the swap subvolume; snapshot 1 holds the main kernel only, and an empty folder where the snapshot collection is.
    /// FAKE stands in for the programs.
    fn before(t: &crate::testutil::TempDir, keys: bool, fake: Fake) -> (St, Rc<Seen>) {
        let (top, boot) = (t.p("top"), boot_partition(t));
        let cur = format!("{top}/@");
        system(&cur, "previous", &[("linux-cachyos", "6.19.0-1-cachyos"), ("linux-cachyos-lts", "6.12.9-1-lts")], keys, &boot);
        nested(&cur, ".snapshots", "1/info.xml");
        nested(&cur, SWAP, "swapfile");
        let snap = format!("{cur}/.snapshots/1/snapshot");
        system(&snap, "copy", &[("linux-cachyos", "6.18.1-2-cachyos")], keys, &boot);
        fs::create_dir_all(format!("{snap}/.snapshots")).unwrap();
        let seen = fake.seen.clone();
        let fake = Fake { top: top.clone(), boot, ..fake };
        (St { top, device: "/dev/test".into(), ops: Box::new(fake), ..St::default() }, seen)
    }

    /// The names at the top of the partition.
    fn names(top: &str) -> Vec<String> {
        let mut n: Vec<String> = fs::read_dir(top).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        n.sort();
        n
    }

    /// The previous system is @, whole: its own files, the snapshot collection and the swap file.
    fn previous_is_back(top: &str) {
        assert_eq!(fs::read_to_string(format!("{top}/@/which")).unwrap(), "previous");
        assert_eq!(fs::read_to_string(format!("{top}/@/.snapshots/1/info.xml")).unwrap(), "1/info.xml", "the snapshot collection");
        assert_eq!(fs::read_to_string(format!("{top}/@/swap/swapfile")).unwrap(), "swapfile", "the swap file");
    }

    /// Whether the folder DIR can be locked now (nobody holds its lock). A program another test starts holds a copy of every
    /// open file for a moment (between fork and exec), so a lock let go may take that long to be free.
    fn unlocked(dir: &str) -> bool {
        let f = fs::File::open(dir).unwrap();
        (0..100).any(|_| {
            let free = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 };
            if !free {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            free
        })
    }

    #[test]
    fn a_rollback_on_systemd_boot_makes_the_boot_files_before_the_copy_becomes_the_system() {
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, true, Fake::default());
        let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
        assert_eq!(roll(&mut st, "1", KEPT, true).unwrap().unwrap(), "linux-cachyos 6.18.1-2-cachyos (built and signed)");
        assert_eq!(names(&top), ["@", KEPT]);
        assert_eq!(fs::read_to_string(format!("{top}/@/which")).unwrap(), "copy");
        assert_eq!(fs::read_to_string(format!("{top}/@/.snapshots/1/info.xml")).unwrap(), "1/info.xml");
        assert_eq!(fs::read_to_string(format!("{top}/@/swap/swapfile")).unwrap(), "swapfile");
        let uki = fs::read(t.p("boot/EFI/Linux/labyrinth-linux-cachyos.efi")).unwrap();
        assert!(boot::pe::signed(&uki));
        assert_eq!(boot::pe::tests::section(&uki, ".linux"), b"kernel 6.18.1-2-cachyos");
        assert_eq!(fs::read_to_string(t.p(&format!("boot/rollback/{KEPT}/labyrinth-linux-cachyos.efi"))).unwrap(), "uki 6.19");
        // the copy is made under its own name and gets its files there; only then is it @
        assert_eq!(
            *seen.log.borrow(),
            [
                format!("snapshot {top}/@/.snapshots/1/snapshot {top}/{NEXT}"),
                format!("mount {top}/{NEXT}"),
                "sign".into(),
                "flush /boot".into(),
                format!("flush {top}"),
                "flush /boot".into()
            ]
        );
        assert_eq!(seen.locked.get(), Some(true), "/boot is locked against the keeper while the images are made");
        assert!(unlocked(&t.p("boot")), "and let go before the keeper runs");
        // the images are on the disk before the subvolumes change, the subvolumes before /boot does, and then /boot itself
        assert_eq!(*seen.flushes.borrow(), [(boot.clone(), false), (boot, true), (contents(&t.p("boot")), true)]);
        assert_eq!(fs::read_to_string(format!("{}/which", st.root)).unwrap(), "copy", "the keeper runs in it next");
    }

    #[test]
    fn a_disk_that_cannot_be_written_leaves_the_previous_system() {
        for undo in [false, true] {
            // the images before anything changed; the subvolumes; the boot files in their places
            for (fails, why) in [
                (("/boot", 1), "its boot files could not be written to the disk: "),
                (("/top", 1), "the change could not be written to /dev/test: "),
                (("/boot", 2), "its boot files could not be put in place: "),
            ] {
                let t = crate::testutil::TempDir::new();
                let fake = Fake { flush_fails: vec![fails], ..Fake::default() };
                let (mut st, seen) = if undo {
                    let (st, seen, _, _) = rolled_back(&t, true, fake);
                    (st, seen)
                } else {
                    before(&t, true, fake)
                };
                let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
                let (which, there) = (fs::read_to_string(format!("{top}/@/which")).unwrap(), names(&top));
                let end = if undo { put_last(&mut st, KEPT, ASIDE, true) } else { roll(&mut st, "1", KEPT, true) };
                assert_eq!(end, Err(1), "{fails:?}");
                assert_eq!(names(&top), there, "{fails:?}");
                assert_eq!(fs::read_to_string(format!("{top}/@/which")).unwrap(), which, "{fails:?}");
                assert_eq!(fs::read_to_string(format!("{top}/@/.snapshots/1/info.xml")).unwrap(), "1/info.xml");
                assert_eq!(fs::read_to_string(format!("{top}/@/swap/swapfile")).unwrap(), "swapfile");
                assert_eq!(contents(&t.p("boot")), boot, "{fails:?}: nothing made for it is left on /boot");
                let log = seen.log.borrow();
                assert!(log.last().unwrap().starts_with(&format!("note {why}")), "{log:?}");
                assert!(log.last().unwrap().contains("Input/output error"), "{log:?}");
                // the images could not be written: nothing was moved
                assert_eq!(log.iter().any(|l| l.starts_with("flush /") && !l.ends_with("/boot")), fails != ("/boot", 1), "{log:?}");
            }
        }
        // nor can the way back be written: the last words say so
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, false, Fake { flush_fails: vec![("/top", 1), ("/top", 2)], ..Fake::default() });
        assert_eq!(roll(&mut st, "1", KEPT, true), Err(1));
        previous_is_back(&st.top);
        assert!(seen.log.borrow().last().unwrap().contains("which may be failing"), "{:?}", seen.log.borrow());
    }

    #[test]
    fn a_failed_signing_changes_nothing() {
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, true, Fake { sign_fails: true, ..Fake::default() });
        let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
        assert_eq!(roll(&mut st, "1", KEPT, true), Err(1));
        assert_eq!(names(&top), ["@"], "the copy is gone, and the system was never moved");
        previous_is_back(&top);
        assert_eq!(contents(&t.p("boot")), boot, "/boot as it was: no unsigned image, nothing left behind");
        assert_eq!(
            seen.log.borrow()[1..],
            [
                format!("mount {top}/{NEXT}"),
                "sign".into(),
                "unmount".into(),
                format!("delete {top}/{NEXT}"),
                "note its boot files could not be made: sbctl sign failed (exit code 1): no keys; nothing was changed".into()
            ]
        );
    }

    #[test]
    fn stopped_before_the_boot_files_are_in_place_nothing_changes() {
        // asked after the mount (nothing made), before each file (the image, then the kernel copy), and once all are made
        for (stop_at, signed) in [(1, false), (2, false), (3, true), (4, true)] {
            let t = crate::testutil::TempDir::new();
            let (mut st, seen) = before(&t, true, Fake { stop_at, ..Fake::default() });
            let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
            assert_eq!(roll(&mut st, "1", KEPT, true), Err(1));
            assert_eq!(names(&top), ["@"]);
            previous_is_back(&top);
            assert_eq!(contents(&t.p("boot")), boot, "the files made are gone again");
            assert_eq!(seen.log.borrow().last().unwrap(), &format!("note {STOPPED}; nothing was changed"));
            assert_eq!(seen.log.borrow().contains(&"sign".to_string()), signed, "{stop_at}");
        }
    }

    #[test]
    fn a_copy_left_by_a_run_cut_short_goes_first() {
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, false, Fake::default());
        let top = st.top.clone();
        put(&format!("{top}/{NEXT}/{SUBVOLUME}"), "");
        put(&format!("{top}/{NEXT}/which"), "half");
        roll(&mut st, "1", KEPT, true).unwrap();
        assert_eq!(names(&top), ["@", KEPT]);
        assert_eq!(seen.log.borrow()[0], format!("delete {top}/{NEXT}"));
        // a folder of that name that is not a subvolume is not ours: nothing happens
        let t = crate::testutil::TempDir::new();
        let (mut st, _) = before(&t, false, Fake::default());
        let top = st.top.clone();
        fs::create_dir(format!("{top}/{NEXT}")).unwrap();
        assert_eq!(roll(&mut st, "1", KEPT, true), Err(1));
        assert_eq!(names(&top), ["@", NEXT]);
        previous_is_back(&top);
    }

    #[test]
    fn a_copy_the_program_says_failed_counts_by_what_is_there() {
        // on both loaders: a btrfs ended after its work says it failed, but the copy is there and is used
        for sd in [true, false] {
            let t = crate::testutil::TempDir::new();
            let (mut st, _) = before(&t, false, Fake { snap: Snap::MadeButFails, ..Fake::default() });
            let top = st.top.clone();
            roll(&mut st, "1", KEPT, sd).unwrap();
            assert_eq!(names(&top), ["@", KEPT], "{sd}");
            assert_eq!(fs::read_to_string(format!("{top}/@/which")).unwrap(), "copy");
            assert_eq!(fs::read_to_string(format!("{top}/@/.snapshots/1/info.xml")).unwrap(), "1/info.xml");
        }
        // one that is not there: nothing changed
        for sd in [true, false] {
            let t = crate::testutil::TempDir::new();
            let (mut st, _) = before(&t, false, Fake { snap: Snap::Fails, ..Fake::default() });
            let top = st.top.clone();
            assert_eq!(roll(&mut st, "1", KEPT, sd), Err(1));
            assert_eq!(names(&top), ["@"], "{sd}");
            previous_is_back(&top);
        }
    }

    #[test]
    fn the_new_system_never_carries_pacman_s_lock() {
        // snap-pac takes its snapshots while pacman holds its lock, so snapshot 1 holds the lock file, as every pre and post
        // snapshot does; @ holds one too (a transaction cut short). On both loaders the system made from the snapshot has none
        // and keeps the rest of pacman's database; the snapshot and the system set aside keep theirs.
        for sd in [true, false] {
            let t = crate::testutil::TempDir::new();
            let (mut st, _) = before(&t, false, Fake::default());
            let top = st.top.clone();
            let snap = format!("{top}/@/.snapshots/1/snapshot");
            put(&format!("{snap}/var/lib/pacman/db.lck"), "");
            put(&format!("{snap}/var/lib/pacman/local/ALPM_DB_VERSION"), "9\n");
            put(&format!("{top}/@/var/lib/pacman/db.lck"), "");
            roll(&mut st, "1", KEPT, sd).unwrap();
            assert_eq!(names(&top), ["@", KEPT], "{sd}");
            assert_eq!(fs::read_to_string(format!("{top}/@/which")).unwrap(), "copy");
            assert!(!Path::new(&format!("{top}/@/var/lib/pacman/db.lck")).exists(), "the new system is locked ({sd})");
            assert_eq!(fs::read_to_string(format!("{top}/@/var/lib/pacman/local/ALPM_DB_VERSION")).unwrap(), "9\n");
            assert!(Path::new(&format!("{top}/@/.snapshots/1/snapshot/var/lib/pacman/db.lck")).is_file(), "the snapshot ({sd})");
            assert!(Path::new(&format!("{top}/{KEPT}/var/lib/pacman/db.lck")).is_file(), "the system set aside ({sd})");
        }
    }

    #[test]
    fn a_lock_that_cannot_be_removed_changes_nothing() {
        // something at pacman's lock that is not a file: the copy is not made the system, and the previous one stays
        for sd in [true, false] {
            let t = crate::testutil::TempDir::new();
            let (mut st, seen) = before(&t, false, Fake::default());
            let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
            put(&format!("{top}/@/.snapshots/1/snapshot/var/lib/pacman/db.lck/x"), "");
            assert_eq!(roll(&mut st, "1", KEPT, sd), Err(1));
            assert_eq!(names(&top), ["@"], "{sd}");
            previous_is_back(&top);
            assert_eq!(contents(&t.p("boot")), boot);
            let last = seen.log.borrow().last().unwrap().clone();
            assert!(last.starts_with("note could not remove ") && last.contains("/var/lib/pacman/db.lck"), "{sd}: {last}");
        }
    }

    #[test]
    fn on_grub_a_stop_before_the_copy_becomes_the_system_changes_nothing() {
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, false, Fake { stop_at: 1, ..Fake::default() });
        let top = st.top.clone();
        assert_eq!(roll(&mut st, "1", KEPT, false), Err(1));
        assert_eq!(names(&top), ["@"]);
        previous_is_back(&top);
        assert_eq!(seen.log.borrow().last().unwrap(), &format!("note {STOPPED}; nothing was changed"));
    }

    #[test]
    fn a_rename_on_boot_that_fails_puts_the_collection_back_with_the_previous_system() {
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, false, Fake::default());
        // a folder where the new image goes: the last rename fails, and those done before it are undone
        let uki = t.p("boot/EFI/Linux/labyrinth-linux-cachyos.efi");
        fs::remove_file(&uki).unwrap();
        fs::create_dir(&uki).unwrap();
        let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
        assert_eq!(roll(&mut st, "1", KEPT, true), Err(1));
        assert_eq!(names(&top), ["@"]);
        previous_is_back(&top);
        assert_eq!(contents(&t.p("boot")), boot);
        assert!(Path::new(&uki).is_dir());
        assert_eq!(seen.log.borrow().iter().filter(|l| *l == &format!("flush {top}")).count(), 2, "before the commit, and once put back");
    }

    #[test]
    fn a_copy_that_goes_although_its_delete_says_no_is_gone() {
        // the delete of the copy is ended after its work: it says it failed, but the copy is gone, so the previous system is put
        // back all the same (before @ changed: nothing is said about a copy left)
        let t = crate::testutil::TempDir::new();
        let (mut st, _) = before(&t, false, Fake { delete_says_no: true, ..Fake::default() });
        let uki = t.p("boot/EFI/Linux/labyrinth-linux-cachyos.efi");
        fs::remove_file(&uki).unwrap();
        fs::create_dir(&uki).unwrap();
        let top = st.top.clone();
        assert_eq!(roll(&mut st, "1", KEPT, true), Err(1));
        assert_eq!(names(&top), ["@"]);
        previous_is_back(&top);
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, true, Fake { delete_says_no: true, sign_fails: true, ..Fake::default() });
        assert_eq!(roll(&mut st, "1", KEPT, true), Err(1));
        assert!(seen.log.borrow().last().unwrap().ends_with("; nothing was changed"), "{:?}", seen.log.borrow());
    }

    #[test]
    fn a_collection_that_cannot_move_in_puts_the_previous_system_back_and_boot_as_it_was() {
        // the copy's folder in place of the snapshot collection is not empty, so the collection cannot take its place
        let t = crate::testutil::TempDir::new();
        let (mut st, _) = before(&t, true, Fake::default());
        let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
        put(&format!("{top}/@/.snapshots/1/snapshot/.snapshots/x"), "x");
        assert_eq!(roll(&mut st, "1", KEPT, true), Err(1));
        assert_eq!(names(&top), ["@"]);
        previous_is_back(&top);
        assert_eq!(contents(&t.p("boot")), boot, "no image made for it is left");
    }

    #[test]
    fn boot_files_half_in_place_leave_the_systems_as_they_are() {
        // the main kernel's copy cannot go aside, and its image (aside already) cannot come back
        let rename_fails = vec![
            ("/boot/vmlinuz-linux-cachyos".to_string(), format!("/rollback/{KEPT}/vmlinuz-linux-cachyos")),
            (format!("/rollback/{KEPT}/labyrinth-linux-cachyos.efi"), "/EFI/Linux/labyrinth-linux-cachyos.efi".to_string()),
        ];
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, false, Fake { rename_fails, ..Fake::default() });
        let top = st.top.clone();
        // the run goes on with its other steps, and ends with what is left (LAB-145)
        assert!(roll(&mut st, "1", KEPT, true).is_ok());
        let why = st.unfinished.take().unwrap();
        assert!(why.contains(&format!("the previous one is {KEPT}")) && why.contains("labyrinth-rollback undo"), "{why}");
        assert_eq!(seen.log.borrow().last().unwrap(), &format!("note {why}"));
        assert_eq!(names(&top), ["@", KEPT], "the copy stays the system: /boot holds part of its files");
        assert_eq!(fs::read_to_string(format!("{top}/@/which")).unwrap(), "copy");
        assert!(!seen.log.borrow().iter().any(|l| l.starts_with("delete")), "{:?}", seen.log.borrow());
        // the undo it names, once the disk works again: the previous system, and its own kernel's files
        unmount_root(&mut st);
        st.ops = Box::new(Fake { top: top.clone(), boot: t.p("boot"), ..Fake::default() });
        put_last(&mut st, KEPT, ASIDE, true).unwrap();
        previous_is_back(&top);
        let uki = fs::read(t.p("boot/EFI/Linux/labyrinth-linux-cachyos.efi")).unwrap();
        assert_eq!(boot::pe::tests::section(&uki, ".linux"), b"kernel 6.19.0-1-cachyos");
        assert_eq!(fs::read_to_string(t.p("boot/vmlinuz-linux-cachyos")).unwrap(), "kernel 6.19.0-1-cachyos");
    }

    /// What the log says of the steps after the switch: the keeper, the hold on package transactions, the end.
    fn after_the_switch(seen: &Seen) -> Vec<String> {
        let log = seen.log.borrow();
        let first = |l: &String| l.split(" on /dev/test").next().unwrap().to_string();
        let step = |l: &&String| *l == "keeper" || ["hold ", "note about"].iter().any(|s| l.starts_with(s)) || l.ends_with(" done");
        log.iter().filter(step).map(first).collect()
    }

    #[test]
    fn a_run_that_finishes_does_every_step_and_says_done() {
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, false, Fake::default());
        let note = format!("{}/@/{MARK}", st.top);
        let done = roll_to_the_end(&mut st, "1", "snapshot 1 (then, update)", KEPT, true).unwrap();
        assert_eq!(done[0], "Done. Restart to start the system as it was in snapshot 1.");
        assert!(done[1].ends_with(&format!("are kept in /boot/rollback/{KEPT}.")) && done[2] == RESTART_FIRST, "{done:?}");
        assert!(fs::read_to_string(&note).unwrap().starts_with("from snapshot 1 (then, update) at "));
        let well = "note about an update, it is well";
        assert_eq!(after_the_switch(&seen), [well, "keeper", "hold the rollback to snapshot 1", "note rollback to snapshot 1 done"]);
        unmount_root(&mut st);
        seen.log.borrow_mut().clear();
        let done = undo_to_the_end(&mut st, KEPT, ASIDE, true).unwrap();
        assert_eq!(done[0], "Done. Restart to start the system that was set aside.");
        assert!(done[1].ends_with(&format!("are kept in /boot/rollback/{ASIDE}.")) && done[2] == RESTART_FIRST, "{done:?}");
        assert!(!Path::new(&note).exists());
        assert_eq!(after_the_switch(&seen), [well, "keeper", "hold the undo", "note undo done"]);
        // an undo before the restart: the system put back is the one that runs, and an update may have left it unfinished
        for (well, says) in [(true, "no restart is needed."), (false, "repaired: run0 labyrinth-package-hold repair")] {
            let t = crate::testutil::TempDir::new();
            let (mut st, _) = before(&t, false, Fake { runs: Some(well), ..Fake::default() });
            roll_to_the_end(&mut st, "1", "snapshot 1 (then, update)", KEPT, true).unwrap();
            unmount_root(&mut st);
            let done = undo_to_the_end(&mut st, KEPT, ASIDE, true).unwrap();
            assert!(done[0].ends_with(says) && !done[0].contains("Restart to"), "{done:?}");
        }
    }

    #[test]
    fn a_system_that_may_not_start_is_not_called_done() {
        let t = crate::testutil::TempDir::new();
        let miss = "linux-cachyos: /var/lib/labyrinth/boot/initramfs-linux-cachyos.img is not finished";
        let (mut st, seen) = before(&t, false, Fake { misses: vec![miss.into()], ..Fake::default() });
        let done = roll_to_the_end(&mut st, "1", "snapshot 1 (then, update)", KEPT, true).unwrap();
        let either = format!("Done, but that system may not start either. {miss}. Please do not restart. Take another snapshot");
        assert_eq!(done[0], format!("{either} (labyrinth-rollback list), or go back: labyrinth-rollback undo."));
        unmount_root(&mut st);
        let undone = undo_to_the_end(&mut st, KEPT, ASIDE, true).unwrap();
        assert_eq!(undone[0], format!("{either} (labyrinth-rollback list)."));
        assert!(done.iter().chain(&undone).all(|l| l != RESTART_FIRST), "{done:?} {undone:?}");
        assert_eq!(after_the_switch(&seen).iter().filter(|l| *l == "note about an update, half changed").count(), 2);
    }

    #[test]
    fn a_boot_left_half_changed_ends_with_exit_code_1_once_the_other_steps_are_done() {
        // a rollback: the main kernel's copy cannot go aside, and its image (aside already) cannot come back
        let copy = format!("/rollback/{KEPT}/vmlinuz-linux-cachyos");
        let image = format!("/rollback/{KEPT}/labyrinth-linux-cachyos.efi");
        let rename_fails = failing(&[("/boot/vmlinuz-linux-cachyos", &copy), (&image, "/EFI/Linux/labyrinth-linux-cachyos.efi")]);
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, false, Fake { rename_fails, ..Fake::default() });
        let note = format!("{}/@/{MARK}", st.top);
        assert_eq!(roll_to_the_end(&mut st, "1", "snapshot 1 (then, update)", KEPT, true), Err(1), "never 'Done'");
        assert!(fs::read_to_string(&note).unwrap().starts_with("from snapshot 1 (then, update) at "));
        let half = "note about an update, half changed";
        assert_eq!(after_the_switch(&seen), [half, "hold the rollback to snapshot 1"], "no keeper, and it is not logged as done");

        // an undo: the LTS image cannot come back, and the system's main image (aside already) cannot go back; the folder with the
        // images it did not put back moves into that of the system set aside, or cannot move either
        for moves in [true, false] {
            let lts = "/EFI/Linux/labyrinth-linux-cachyos-lts.efi";
            let image = format!("/rollback/{ASIDE}/labyrinth-linux-cachyos.efi");
            let mut rename_fails = failing(&[(KEPT, lts), (&image, "/EFI/Linux/labyrinth-linux-cachyos.efi")]);
            if !moves {
                rename_fails.extend(failing(&[(KEPT, &format!("/{ASIDE}/{KEPT}"))]));
            }
            let t = crate::testutil::TempDir::new();
            let (mut st, seen, main_uki, lts_uki) = rolled_back(&t, false, Fake { rename_fails, ..Fake::default() });
            let top = st.top.clone();
            put(&format!("{top}/@/{MARK}"), "from snapshot 1\n");
            assert_eq!(undo_to_the_end(&mut st, KEPT, ASIDE, true), Err(1), "never 'Done'");
            assert_eq!((which(&format!("{top}/@")).as_str(), names(&top)), ("previous", vec!["@".into(), ASIDE.to_string()]));
            assert!(!Path::new(&format!("{top}/@/{MARK}")).exists());
            assert_eq!(after_the_switch(&seen), [half, "hold the undo"], "no keeper, and it is not logged as done");
            assert!(unlocked(&t.p("boot")));
            let place = if moves { format!("boot/rollback/{ASIDE}/{KEPT}") } else { format!("boot/rollback/{KEPT}") };
            assert_eq!(fs::read(t.p(&format!("{place}/labyrinth-linux-cachyos.efi"))).unwrap(), main_uki);
            assert_eq!(fs::read(t.p(&format!("{place}/labyrinth-linux-cachyos-lts.efi"))).unwrap(), lts_uki);
            if moves {
                assert_eq!(names(&t.p("boot/rollback")), [ASIDE], "a keeper removes a folder no subvolume has the name of");
            }
            let log = seen.log.borrow();
            let why = log.iter().find(|l| l.contains("/boot holds part of them")).unwrap();
            assert!(why.contains("repair the boot loader with labyrinth-rescue") && !why.contains("labyrinth-rollback undo"), "{why}");
            let until = if moves { "" } else { ", until this system's boot keeper removes them" };
            assert!(why.ends_with(&format!("that are not in place are still in /{place}{until}")), "{why}");
        }
    }

    #[test]
    fn the_keeper_s_lock_is_waited_for() {
        let t = crate::testutil::TempDir::new();
        let (mut st, _) = before(&t, false, Fake::default());
        let held = fs::File::open(t.p("boot")).unwrap();
        assert_eq!(unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_EX) }, 0);
        let start = std::time::Instant::now();
        let keeper = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            drop(held);
        });
        roll(&mut st, "1", KEPT, true).unwrap();
        assert!(start.elapsed() >= std::time::Duration::from_millis(300));
        keeper.join().unwrap();
    }

    /// The top after a rollback to snapshot 1 (as `before` and `roll` leave it), with the images the previous system had kept in
    /// its folder as it built them, for an undo; the images there and their kernels.
    fn rolled_back(t: &crate::testutil::TempDir, keys: bool, fake: Fake) -> (St, Rc<Seen>, Vec<u8>, Vec<u8>) {
        let (mut st, _) = before(t, keys, Fake::default());
        roll(&mut st, "1", KEPT, true).unwrap();
        unmount_root(&mut st);
        let (top, folder) = (st.top.clone(), t.p(&format!("boot/rollback/{KEPT}")));
        let line = "quiet root=UUID=1 rootflags=subvol=@ rw";
        let mut built = vec![];
        for base in ["linux-cachyos", "linux-cachyos-lts"] {
            let f = format!("{folder}/{}", sh::base(&boot::main_uki("labyrinth", base)));
            fs::remove_file(&f).unwrap();
            let mut b = vec![];
            boot::Uki::of(&format!("{top}/{KEPT}"), base, line).unwrap().write(&f).unwrap();
            if keys {
                b = fs::read(&f).unwrap();
                boot::pe::tests::sign(&mut b);
                fs::write(&f, &b).unwrap();
            }
            built.push(fs::read(&f).unwrap());
        }
        let seen = fake.seen.clone();
        let fake = Fake { top: top.clone(), boot: t.p("boot"), ..fake };
        st.ops = Box::new(fake);
        let lts = built.pop().unwrap();
        (st, seen, built.pop().unwrap(), lts)
    }

    #[test]
    fn an_undo_puts_the_previous_system_and_its_images_back() {
        let t = crate::testutil::TempDir::new();
        let (mut st, seen, main, lts) = rolled_back(&t, true, Fake::default());
        let top = st.top.clone();
        assert_eq!(
            put_last(&mut st, KEPT, ASIDE, true).unwrap().unwrap(),
            "linux-cachyos 6.19.0-1-cachyos (put back), linux-cachyos-lts 6.12.9-1-lts (put back)"
        );
        assert_eq!(names(&top), ["@", ASIDE]);
        previous_is_back(&top);
        assert_eq!(fs::read(t.p("boot/EFI/Linux/labyrinth-linux-cachyos.efi")).unwrap(), main);
        assert_eq!(fs::read(t.p("boot/EFI/Linux/labyrinth-linux-cachyos-lts.efi")).unwrap(), lts);
        assert_eq!(fs::read_to_string(t.p("boot/vmlinuz-linux-cachyos")).unwrap(), "kernel 6.19.0-1-cachyos");
        assert!(!Path::new(&t.p(&format!("boot/rollback/{KEPT}"))).exists());
        assert!(boot::pe::signed(&fs::read(t.p(&format!("boot/rollback/{ASIDE}/labyrinth-linux-cachyos.efi"))).unwrap()));
        // its files are made while it has its own name
        assert_eq!(seen.log.borrow()[0], format!("mount {top}/{KEPT}"));
    }

    #[test]
    fn an_undo_that_fails_changes_nothing() {
        // the folder holds an image that is not signed, so it is built and signed again, and the signing fails
        let t = crate::testutil::TempDir::new();
        let (mut st, seen, _, _) = rolled_back(&t, true, Fake { sign_fails: true, ..Fake::default() });
        fs::write(t.p(&format!("boot/rollback/{KEPT}/labyrinth-linux-cachyos.efi")), boot::pe::tests::stub()).unwrap();
        let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
        assert_eq!(put_last(&mut st, KEPT, ASIDE, true), Err(1));
        assert_eq!(names(&top), ["@", KEPT]);
        assert_eq!(fs::read_to_string(format!("{top}/@/which")).unwrap(), "copy");
        assert_eq!(fs::read_to_string(format!("{top}/{KEPT}/which")).unwrap(), "previous", "its own name still");
        assert_eq!(contents(&t.p("boot")), boot);
        assert!(!seen.log.borrow().iter().any(|l| l.starts_with("delete")), "{:?}", seen.log.borrow());
    }

    #[test]
    fn an_undo_after_its_renames_that_fails_gives_both_systems_their_names_back() {
        // a folder where the main kernel's copy goes, after the renames
        let t = crate::testutil::TempDir::new();
        let (mut st, _, _, _) = rolled_back(&t, false, Fake::default());
        let copy = t.p("boot/vmlinuz-linux-cachyos");
        fs::remove_file(&copy).unwrap();
        fs::create_dir(&copy).unwrap();
        let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
        assert_eq!(put_last(&mut st, KEPT, ASIDE, true), Err(1));
        assert_eq!(names(&top), ["@", KEPT]);
        assert_eq!(fs::read_to_string(format!("{top}/@/which")).unwrap(), "copy");
        assert_eq!(fs::read_to_string(format!("{top}/@/.snapshots/1/info.xml")).unwrap(), "1/info.xml");
        assert_eq!(fs::read_to_string(format!("{top}/{KEPT}/which")).unwrap(), "previous");
        assert_eq!(contents(&t.p("boot")), boot);
    }

    #[test]
    fn on_grub_an_undo_never_leaves_the_partition_without_its_system() {
        let t = crate::testutil::TempDir::new();
        let (mut st, _, _, _) = rolled_back(&t, false, Fake { rename_fails: vec![(KEPT.into(), "/@".into())], ..Fake::default() });
        let top = st.top.clone();
        assert_eq!(put_last(&mut st, KEPT, ASIDE, false), Err(1));
        assert_eq!(names(&top), ["@", KEPT]);
        assert_eq!(fs::read_to_string(format!("{top}/@/which")).unwrap(), "copy");
        // stopped before its renames: nothing changes
        let t = crate::testutil::TempDir::new();
        let (mut st, _, _, _) = rolled_back(&t, false, Fake { stop_at: 1, ..Fake::default() });
        let top = st.top.clone();
        assert_eq!(put_last(&mut st, KEPT, ASIDE, false), Err(1));
        assert_eq!(names(&top), ["@", KEPT]);
        assert_eq!(fs::read_to_string(format!("{top}/@/which")).unwrap(), "copy");
    }

    // ---- each step of the switch failing in turn, on both loaders (LAB-145)

    /// The collection (.snapshots) and the swap subvolume are in the system at DIR.
    fn holds_both(dir: &str) {
        assert_eq!(fs::read_to_string(format!("{dir}/.snapshots/1/info.xml")).unwrap(), "1/info.xml", "the snapshot collection");
        assert_eq!(fs::read_to_string(format!("{dir}/swap/swapfile")).unwrap(), "swapfile", "the swap file");
    }

    fn which(dir: &str) -> String {
        fs::read_to_string(format!("{dir}/which")).unwrap()
    }

    /// The renames FROM (a part of it) to TO (its end) that fail.
    fn failing(renames: &[(&str, &str)]) -> Vec<(String, String)> {
        renames.iter().map(|(f, t)| (f.to_string(), t.to_string())).collect()
    }

    /// A folder where the main kernel's image goes: putting the boot files in place fails, and is undone.
    fn block_the_image(t: &crate::testutil::TempDir) {
        let uki = t.p("boot/EFI/Linux/labyrinth-linux-cachyos.efi");
        fs::remove_file(&uki).unwrap();
        fs::create_dir(&uki).unwrap();
    }

    /// GRUB's modules in the system at DIR (its /boot a folder of its own).
    fn modules(dir: &str, text: &str) {
        let _ = fs::remove_file(format!("{dir}/boot"));
        put(&format!("{dir}/boot/grub/x86_64-efi/normal.mod"), text);
    }

    #[test]
    fn a_rollback_whose_switch_fails_puts_the_previous_system_back() {
        for sd in [true, false] {
            for rename in [("/top/@", KEPT), (NEXT, "/@"), ("/.snapshots", "/@/.snapshots")] {
                let t = crate::testutil::TempDir::new();
                let (mut st, seen) = before(&t, false, Fake { rename_fails: failing(&[rename]), ..Fake::default() });
                let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
                assert_eq!(roll(&mut st, "1", KEPT, sd), Err(1), "{sd} {rename:?}");
                assert_eq!(names(&top), ["@"], "{sd} {rename:?}");
                previous_is_back(&top);
                assert_eq!(contents(&t.p("boot")), boot, "{sd} {rename:?}");
                let last = seen.log.borrow().last().unwrap().clone();
                assert!(last.ends_with("nothing was changed") || last.ends_with("the system was put back as it was"), "{last}");
            }
            // the collection's place is taken in the snapshot, as in the row
            let t = crate::testutil::TempDir::new();
            let (mut st, _) = before(&t, false, Fake::default());
            let top = st.top.clone();
            put(&format!("{top}/@/.snapshots/1/snapshot/.snapshots/x"), "x");
            assert_eq!(roll(&mut st, "1", KEPT, sd), Err(1));
            assert_eq!(names(&top), ["@"], "{sd}");
            previous_is_back(&top);
        }
    }

    #[test]
    fn an_undo_whose_switch_fails_gives_both_systems_their_names_back() {
        for sd in [true, false] {
            for rename in [("/top/@", ASIDE), (KEPT, "/@"), ("/.snapshots", "/@/.snapshots")] {
                let t = crate::testutil::TempDir::new();
                let (mut st, _, _, _) = rolled_back(&t, false, Fake { rename_fails: failing(&[rename]), ..Fake::default() });
                let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
                assert_eq!(put_last(&mut st, KEPT, ASIDE, sd), Err(1), "{sd} {rename:?}");
                assert_eq!(names(&top), ["@", KEPT], "{sd} {rename:?}");
                assert_eq!((which(&format!("{top}/@")).as_str(), which(&format!("{top}/{KEPT}")).as_str()), ("copy", "previous"));
                holds_both(&format!("{top}/@"));
                assert_eq!(contents(&t.p("boot")), boot, "{sd} {rename:?}");
            }
        }
    }

    #[test]
    fn on_grub_the_modules_are_carried_before_the_switch_and_a_failure_changes_nothing() {
        let new = "x86_64-efi.labyrinth-new";
        for fake in
            [Fake::default(), Fake { copy_fails: true, ..Fake::default() }, Fake { rename_fails: failing(&[(new, "")]), ..Fake::default() }]
        {
            let works = !fake.copy_fails && fake.rename_fails.is_empty();
            let t = crate::testutil::TempDir::new();
            let (mut st, _) = before(&t, false, fake);
            let top = st.top.clone();
            modules(&format!("{top}/@"), "now");
            modules(&format!("{top}/@/.snapshots/1/snapshot"), "then");
            let module = |sys: &str| fs::read_to_string(format!("{top}/{sys}/boot/grub/x86_64-efi/normal.mod")).unwrap();
            assert_eq!(roll(&mut st, "1", KEPT, false).is_ok(), works);
            assert_eq!(module("@"), "now");
            assert_eq!(module("@/.snapshots/1/snapshot"), "then", "the snapshot keeps its own");
            if works {
                assert_eq!(names(&top), ["@", KEPT]);
                assert_eq!(which(&format!("{top}/@")), "copy");
                assert!(!Path::new(&format!("{top}/@/boot/grub/{new}")).exists());
            } else {
                assert_eq!(names(&top), ["@"]);
                previous_is_back(&top);
            }
        }
        // an undo: the system set aside keeps its own modules when they cannot be copied, and its name
        let t = crate::testutil::TempDir::new();
        let (mut st, _, _, _) = rolled_back(&t, false, Fake { copy_fails: true, ..Fake::default() });
        let top = st.top.clone();
        modules(&format!("{top}/@"), "now");
        modules(&format!("{top}/{KEPT}"), "then");
        assert_eq!(put_last(&mut st, KEPT, ASIDE, false), Err(1));
        assert_eq!(names(&top), ["@", KEPT]);
        assert_eq!(fs::read_to_string(format!("{top}/{KEPT}/boot/grub/x86_64-efi/normal.mod")).unwrap(), "then");
        holds_both(&format!("{top}/@"));
    }

    #[test]
    fn a_swap_subvolume_that_cannot_move_stays_behind_and_the_run_finishes() {
        for sd in [true, false] {
            let t = crate::testutil::TempDir::new();
            let (mut st, seen) = before(&t, false, Fake { rename_fails: failing(&[("/swap", "/@/swap")]), ..Fake::default() });
            let top = st.top.clone();
            assert!(roll(&mut st, "1", KEPT, sd).is_ok(), "{sd}");
            assert_eq!(names(&top), ["@", KEPT]);
            assert_eq!(which(&format!("{top}/@")), "copy");
            assert!(Path::new(&format!("{top}/@/.snapshots/1/info.xml")).is_file());
            assert!(Path::new(&format!("{top}/{KEPT}/swap/swapfile")).is_file());
            assert!(seen.log.borrow().iter().any(|l| l.starts_with(&format!("note the swap subvolume stays in {KEPT}"))), "{sd}");
        }
    }

    #[test]
    fn a_nested_subvolume_that_cannot_go_back_does_not_keep_the_previous_system_away() {
        for name in [".snapshots", SWAP] {
            let t = crate::testutil::TempDir::new();
            let back = (format!("/@/{name}"), format!("/{KEPT}/{name}"));
            let (mut st, seen) = before(&t, false, Fake { rename_fails: vec![back], ..Fake::default() });
            block_the_image(&t);
            let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
            assert_eq!(roll(&mut st, "1", KEPT, true), Err(1));
            assert_eq!(names(&top), ["@", NEXT], "the copy that holds {name} is not deleted");
            assert_eq!(which(&format!("{top}/@")), "previous", "the system whose kernel is on /boot");
            assert_eq!(contents(&t.p("boot")), boot);
            assert!(Path::new(&format!("{top}/{NEXT}/{name}/{SUBVOLUME}")).is_file());
            let last = seen.log.borrow().last().unwrap().clone();
            assert!(last.contains(&format!("move {NEXT}/{name} to @/{name}")), "{last}");
            // `status` says it again
            let left = left_behind(&st, &[NEXT]);
            assert!(left.contains(&format!(" stays in {NEXT}/{name}")), "{left}");
            assert!(left.contains(&format!("deleting {NEXT} would delete ")), "{left}");
            assert!(left.contains(&format!("\n  mv -T /mnt/{NEXT}/{name} /mnt/@/{name}\n")), "{left}");
            assert_eq!(left.matches("To move it:").count(), 1, "only what @ does not have: {left}");
            // moved by hand, nothing is left to say
            sh::rename_new(&format!("{top}/{NEXT}/{name}"), &format!("{top}/@/{name}")).unwrap();
            assert_eq!(left_behind(&st, &[NEXT]), "");
        }
    }

    #[test]
    fn status_knows_of_a_rollback_whose_previous_system_could_not_be_put_back() {
        let note = |st: &St, sys: &str| fs::read_to_string(format!("{}/{sys}/{MARK}", st.top)).ok();
        let collection = ("/.snapshots", "/@/.snapshots");
        // the copy stays @: the note is in it
        for back in [("/top/@", NEXT), (KEPT, "/@")] {
            let t = crate::testutil::TempDir::new();
            let (mut st, _) = before(&t, false, Fake { rename_fails: failing(&[collection, back]), ..Fake::default() });
            assert_eq!(roll_to_the_end(&mut st, "1", "snapshot 1 (then, update)", KEPT, false), Err(1));
            assert_eq!(which(&format!("{}/@", st.top)), "copy");
            let text = note(&st, "@").unwrap();
            assert!(
                text.starts_with("from snapshot 1 (then, update) at ") && text.ends_with(&format!("previous system: {KEPT}\n")),
                "{text}"
            );
            assert_eq!(note(&st, KEPT), None);
        }
        // the previous system is @ again, or was never moved, or there is no @: no note
        for (fails, names_now) in
            [(vec![collection], vec!["@"]), (vec![("/top/@", KEPT)], vec!["@"]), (vec![(NEXT, "/@"), (KEPT, "/@")], vec![KEPT, NEXT])]
        {
            let t = crate::testutil::TempDir::new();
            let (mut st, seen) = before(&t, false, Fake { rename_fails: failing(&fails), ..Fake::default() });
            assert_eq!(roll_to_the_end(&mut st, "1", "snapshot 1 (then, update)", KEPT, false), Err(1));
            assert_eq!(names(&st.top), names_now);
            assert!(names_now.iter().all(|n| note(&st, n).is_none()), "{names_now:?}");
            assert!(!seen.log.borrow().iter().any(|l| l.contains("could not write")), "{:?}", seen.log.borrow());
        }
    }

    #[test]
    fn when_the_previous_system_cannot_be_put_back_the_partition_keeps_a_whole_system() {
        // @ cannot get its own name back, or the previous system cannot become @: the copy stays @, with what it needs
        for rename in [("/top/@", NEXT), (KEPT, "/@")] {
            for sd in [true, false] {
                let t = crate::testutil::TempDir::new();
                let mut rename_fails = failing(&[rename]);
                if !sd {
                    // on GRUB only the collection's move can fail once @ changed
                    rename_fails.extend(failing(&[("/.snapshots", "/@/.snapshots")]));
                }
                let (mut st, seen) = before(&t, false, Fake { rename_fails, ..Fake::default() });
                if sd {
                    block_the_image(&t);
                }
                let top = st.top.clone();
                if !sd {
                    // what a system on GRUB does not have
                    fs::remove_file(format!("{top}/@{}", boot::CMDLINE)).unwrap();
                }
                assert_eq!(roll(&mut st, "1", KEPT, sd), Err(1));
                assert_eq!(names(&top), ["@", KEPT], "{sd} {rename:?}");
                assert_eq!((which(&format!("{top}/@")).as_str(), which(&format!("{top}/{KEPT}")).as_str()), ("copy", "previous"));
                holds_swap_and(&top, sd);
                let last = seen.log.borrow().last().unwrap().clone();
                assert!(last.contains(&format!("The previous system is {KEPT} on /dev/test")), "{last}");
                assert_eq!(last.contains("/boot still holds its boot files"), sd, "{last}");
                assert_eq!(last.contains(&format!("so it stays in {KEPT}")), !sd, "{last}");
            }
        }
        // the first renames themselves: the copy cannot become @ and the previous system cannot go back
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, false, Fake { rename_fails: failing(&[(NEXT, "/@"), (KEPT, "/@")]), ..Fake::default() });
        let top = st.top.clone();
        assert_eq!(roll(&mut st, "1", KEPT, false), Err(1));
        assert_eq!(names(&top), [KEPT, NEXT]);
        holds_both(&format!("{top}/{KEPT}"));
        assert!(seen.log.borrow().last().unwrap().contains("could not go back to"), "{:?}", seen.log.borrow());
    }

    /// After a putting back that failed: the swap subvolume, and on systemd-boot (SD) the collection, are in @ again; on GRUB
    /// the collection is where it could not leave.
    fn holds_swap_and(top: &str, sd: bool) {
        if sd {
            holds_both(&format!("{top}/@"));
        } else {
            assert!(Path::new(&format!("{top}/{KEPT}/.snapshots/1/info.xml")).is_file());
        }
    }

    #[test]
    fn a_copy_that_cannot_be_deleted_is_said_and_the_previous_system_is_back() {
        for sd in [true, false] {
            let t = crate::testutil::TempDir::new();
            let rename_fails = failing(&[("/.snapshots", "/@/.snapshots")]);
            let (mut st, seen) = before(&t, false, Fake { rename_fails, delete_fails: true, ..Fake::default() });
            let top = st.top.clone();
            assert_eq!(roll(&mut st, "1", KEPT, sd), Err(1));
            assert_eq!(names(&top), ["@", NEXT], "{sd}");
            previous_is_back(&top);
            assert!(seen.log.borrow().last().unwrap().contains("could not be deleted (the next rollback deletes it)"));
        }
    }

    #[test]
    fn a_note_that_cannot_be_written_or_removed_is_said_and_the_run_goes_on() {
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, false, Fake::default());
        let p = format!("{}/@/{MARK}", st.top);
        mark(&mut st, Some("from snapshot 1\n"));
        assert_eq!(fs::read_to_string(&p).unwrap(), "from snapshot 1\n");
        mark(&mut st, None);
        assert!(!Path::new(&p).exists() && seen.log.borrow().is_empty());
        // a folder in its place
        fs::create_dir(&p).unwrap();
        mark(&mut st, Some("from snapshot 1\n"));
        mark(&mut st, None);
        let log = seen.log.borrow();
        assert!(log[0].starts_with("note could not write ") && log[0].contains("does not say"), "{log:?}");
        assert!(log[1].starts_with("note could not remove ") && log[1].contains("still says"), "{log:?}");
    }

    #[test]
    fn nothing_is_mounted_read_write_while_an_image_waits_or_cannot_be_ruled_out() {
        let image = || Found::Image("the swap file /swap/swapfile".into(), hibernation::Place::File("/x".into()));
        let unknown = || Found::Unknown("the swap file cannot be read".into());
        // (what is found, the partition is mounted read-write already, --swap-unchecked): may it go on
        for (found, in_use, unchecked, goes_on) in [
            (Found::Nothing, false, false, true),
            (image(), false, false, false),
            (image(), true, true, false),
            (unknown(), false, false, false),
            (unknown(), false, true, true),
            (unknown(), true, false, true),
        ] {
            let ops = Box::new(Fake { hibernated: Looked { found: found.clone(), in_use }, ..Fake::default() });
            let mut st = St { device: "/dev/test".into(), unchecked, ops, ..St::default() };
            assert_eq!(awake(&mut st).is_ok(), goes_on, "{found:?} {in_use} {unchecked}");
        }
        // the mount asks first, whatever its options but a plain "ro", and makes nothing when it is refused
        for how in ["rw", "rw ", "rw,noatime", "noatime", "ro,remount,rw", ""] {
            let fake = Fake { hibernated: Looked { found: image(), in_use: false }, ..Fake::default() };
            let seen = fake.seen.clone();
            let mut st = St { device: "/dev/test".into(), ops: Box::new(fake), ..St::default() };
            assert_eq!(open_top(&mut st, how), Err(1));
            assert_eq!(*seen.log.borrow(), ["hibernated /dev/test"], "{how:?}");
            assert!(st.top.is_empty() && !st.mounted, "{how:?}");
        }
    }

    #[test]
    fn the_restart_is_awaited_only_by_the_system_set_aside() {
        let t = crate::testutil::TempDir::new();
        let (running, next, other, mark) = (t.p("running"), t.p("next"), t.p("other"), t.p("pending"));
        for d in [&running, &next, &other] {
            fs::create_dir(d).unwrap();
        }
        // a rollback on the running system: it was set aside
        assert!(waiting(&mark, &running, &next, &running, "the rollback to snapshot 7"));
        assert_eq!(fs::read_to_string(&mark).unwrap(), "the rollback to snapshot 7\n");
        // one on another disk, or from the rescue stick: the mark is not this system's to change
        assert!(!waiting(&mark, &other, &next, &running, "an undo"));
        assert_eq!(fs::read_to_string(&mark).unwrap(), "the rollback to snapshot 7\n");
        // an undo that puts the running system back: nothing waits any more
        assert!(!waiting(&mark, &running, &running, &next, "an undo"));
        assert!(!Path::new(&mark).exists());
    }

    #[test]
    fn the_note_about_the_system_set_aside_goes_with_it() {
        let t = crate::testutil::TempDir::new();
        let (running, next, note) = (t.p("running"), t.p("next"), t.p("problem.json"));
        for d in [&running, &next] {
            fs::create_dir(d).unwrap();
        }
        let after = |next: &str, set_aside: &str, well: bool| {
            let looked = problem(&note, &running, next, set_aside, well, &|| false);
            (fs::read_to_string(&note).ok(), looked == Some(false))
        };
        let text = "about the system that runs";
        let there = Some(text.to_string());
        fs::write(&note, text).unwrap();
        assert_eq!(after(&next, &t.p(""), true), (there.clone(), false), "from the stick, or on another disk");
        assert_eq!(after(&next, &running, false), (there.clone(), false), "the next one may not start either");
        assert!(!Path::new(&update_end::put_away(&note)).exists());
        assert_eq!(after(&next, &running, true), (None, false));
        // a second rollback after that changes nothing about it
        let third = t.p("third");
        fs::create_dir(&third).unwrap();
        assert_eq!(after(&third, &next, true), (None, false));
        // an undo puts the running system back, with what the update left undone in it
        assert_eq!(after(&running, &next, true), (there.clone(), true));
        // the first rollback ended badly and the second one well
        assert_eq!(after(&next, &running, false), (there.clone(), false));
        assert_eq!(after(&third, &next, true), (None, false));
        assert_eq!(after(&running, &third, true), (there, true));
        fs::remove_dir(&third).unwrap();
        fs::remove_file(&note).unwrap();
        // and nobody writes one meanwhile when there was none
        assert_eq!(after(&next, &running, true), (None, false));
        assert!(Path::new(&update_end::put_away(&note)).exists());
        assert_eq!(after(&running, &next, false), (None, true));
        assert_eq!(fs::read_dir(t.p("")).unwrap().count(), 2, "nothing of it is left");
    }

    #[test]
    fn on_systemd_boot_it_refuses_before_anything_changes() {
        let t = crate::testutil::TempDir::new();
        let root = t.p("snap");
        let line = "quiet root=UUID=1 rootflags=subvol=@ rw";
        assert_eq!(
            boot_check(line, &root, "snapshot 7").unwrap_err(),
            "snapshot 7 is from before the system started through systemd-boot (it has no /etc/kernel/cmdline), so it could \
             not start; nothing was changed"
        );
        put(&format!("{root}{}", boot::CMDLINE), line);
        assert_eq!(
            boot_check(line, &root, "snapshot 7").unwrap_err(),
            "snapshot 7 holds no kernel, so it could not start; nothing was changed"
        );
        boot::test_system(&root, "labyrinth", &[("linux-cachyos", "6.18.1-2-cachyos")]);
        assert_eq!(boot_check(line, &root, "snapshot 7"), Ok((vec![("linux-cachyos".into(), "6.18.1-2-cachyos".into())], false)));
        fs::create_dir_all(at(&root, crate::sbctl::KEYS)).unwrap();
        assert!(boot_check(line, &root, "snapshot 7").unwrap().1, "its images are signed");
        // an older version started from the boot menu: /boot is read-only there
        let older = "root=UUID=1 rootflags=subvol=@/.snapshots/5/snapshot quiet ro systemd.volatile=overlay noresume";
        assert!(boot_check(older, &root, "snapshot 7").unwrap_err().starts_with("this is an older version started from the boot menu"));
    }
}
