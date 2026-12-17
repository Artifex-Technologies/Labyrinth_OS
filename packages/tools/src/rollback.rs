//! labyrinth-rollback: puts the whole system back to a snapshot in one command, and undoes that. It took over from a bash script
//! of the same name with the same commands, options, output, log lines, calls and exit codes; its help is
//! src/doc/labyrinth-rollback.txt.
//!
//! The layout is flat: the top of the btrfs partition holds @ (the system, mounted at /), @home, @cache and @log. @ holds two
//! nested subvolumes that no snapshot of it covers: the snapshot collection (.snapshots) and the swap file's subvolume (swap, for
//! hibernation). The boot loader and /etc/fstab name "@" directly, so `snapper rollback` (which changes the default subvolume)
//! does not work here: the subvolumes are renamed by hand, and both nested ones move into the @ that is put back.
//!
//! mount, umount, btrfs, findmnt, lsblk, logger and cp are still those programs (each started with its arguments, never through a
//! shell); the rest is done here: reading snapper's info.xml (the script's sed), the snapshot list's order (ls | grep | sort -n),
//! comparing GRUB's modules (diff -rq), the renames (mv), the log lines (date) and sync.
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

use crate::sh::{self, Io};
use std::fs;

pub const DOC: &str = include_str!("doc/labyrinth-rollback.txt");
const LOG: &str = "/var/log/labyrinth-rollback.log";
/// The swap subvolume directly under @: labyrinth-install-bootfinish makes it for the hibernation swap file, which fstab names
/// as /swap/swapfile and whose place on the disk the kernel line's resume_offset= gives.
const SWAP: &str = "swap";

#[derive(Default)]
struct St {
    device: String,
    dry: bool,
    yes: bool,
    cmd: String,
    arg: String,
    top: String,
    mounted: bool,
}

/// Err(code): stop with that exit code (after the clean-up).
type Res<T> = Result<T, i32>;

fn die<T>(msg: &str) -> Res<T> {
    eprintln!("labyrinth-rollback: {msg}");
    Err(1)
}

fn usage<T>(code: i32) -> Res<T> {
    print!("{DOC}");
    Err(code)
}

fn say(msg: &str) {
    println!("{msg}");
}

/// A line in the log (on @log, so it survives the rollback) and the journal.
fn note(msg: &str) {
    let _ = sh::append(LOG, format!("{} {msg}\n", sh::date("%Y-%m-%d %H:%M:%S")).as_bytes());
    sh::run(&["logger", "-t", "labyrinth-rollback", "-p", "user.warning", "--", msg], Io::Inherit, Io::Null);
}

pub fn main(args: &[String]) -> i32 {
    sh::set_prog("labyrinth-rollback");
    let mut st = St::default();
    let code = match run(&mut st, args) {
        Ok(()) => 0,
        Err(c) => c,
    };
    cleanup(&st);
    code
}

fn cleanup(st: &St) {
    if st.mounted && !sh::quiet(&["umount", &st.top]) {
        sh::quiet(&["umount", "-l", &st.top]);
    }
    if !st.top.is_empty() {
        let _ = fs::remove_dir(&st.top);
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
            "-h" | "--help" => return usage(0),
            "list" | "status" | "undo" | "last-update" => {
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
        return die("needs root: run it with sudo");
    }
    match st.cmd.as_str() {
        "list" => list(st),
        "status" => status(st),
        "rollback" => rollback(st),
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
    if sh::run(&["mount", "-o", "ro,subvolid=5", dev, &m], Io::Inherit, Io::Null) == 0 {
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

/// The partition's top level (subvolid=5) mounted at a new folder in /run, read-only or not.
fn mount_top(st: &mut St, how: &str) -> Res<()> {
    if st.device.is_empty() {
        st.device = find_device()?;
    }
    if !sh::is_block(&st.device) {
        return die(&format!("{} is not a disk partition", st.device));
    }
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

fn is_subvol(p: &str) -> bool {
    sh::quiet(&["btrfs", "subvolume", "show", p])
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

fn mv(from: &str, to: &str) -> Res<()> {
    sh::rename_new(from, to).or_else(|e| die(&format!("could not move {from} to {to}: {e}")))
}

/// The nested subvolume `name` (directly under @) from `from` into `to`, by a rename: its files keep their place on the disk. A
/// snapshot of @ holds an empty folder where a nested subvolume was; that folder is removed first. When `from` has no such
/// subvolume (nothing there, or only such an empty folder), nothing moves. Err: why it did not move; it is still in `from`.
fn move_nested(from: &str, to: &str, name: &str) -> Result<(), String> {
    let src = format!("{from}/{name}");
    if !is_subvol(&src) {
        return Ok(());
    }
    let dst = format!("{to}/{name}");
    if sh::exists(&dst) {
        // rmdir on an empty subvolume deletes it: only a plain empty folder is removed
        if is_subvol(&dst) {
            return Err(format!("{dst} is already a subvolume"));
        }
        if let Err(e) = fs::remove_dir(&dst) {
            return Err(format!("{dst} could not be removed: {}", crate::py::strerror(e.raw_os_error().unwrap_or(0))));
        }
    }
    sh::rename_new(&src, &dst).map_err(|e| format!("could not move {src} to {dst}: {e}"))
}

/// The snapshot collection from `from` into `to`; when it cannot move, the command stops.
fn move_snapshots(from: &str, to: &str) -> Res<()> {
    move_nested(from, to, ".snapshots").or_else(|e| die(&format!("{e}; stopping before anything is mixed up")))
}

/// The swap subvolume from `from` (the system set aside as `kept` on `dev`) into `to`. The kernel renames a subvolume whose
/// swap file is in use (it refuses only to snapshot or delete one), so on the running system the file moves while it is on and
/// stays in use until the restart. A rename keeps the file's extents, so the resume offset on the kernel line still fits. The
/// swap file is not needed to start, so when it cannot move the command goes on: it says where the file stays and how to move it.
fn carry_swap(from: &str, to: &str, kept: &str, dev: &str) {
    if let Err(e) = move_nested(from, to, SWAP) {
        eprintln!("labyrinth-rollback: {e}");
        eprint!("{}", swap_left(kept, dev));
        note(&format!("the swap subvolume stays in {kept}: {e}"));
    }
}

/// Where the swap file stays when its subvolume is in `kept` (on `dev`) and not in @, and how to move it by hand. The steps
/// are commands alone on their lines, so they can be pasted as shown. `mv -T` renames onto @/swap itself: it replaces an empty
/// folder and fails on one that is not empty, where a plain `mv` would move the subvolume into that folder.
fn swap_left(kept: &str, dev: &str) -> String {
    format!(
        "The swap file stays in {kept}/{SWAP}/swapfile.\n\
         The system starts without it and cannot hibernate until it is moved into @, and deleting {kept} would delete it too.\n\
         To move it:\n\
         \x20 mount -o subvolid=5 {dev} /mnt\n\
         \x20 rmdir /mnt/@/{SWAP}\n\
         \x20 mv -T /mnt/{kept}/{SWAP} /mnt/@/{SWAP}\n\
         \x20 umount /mnt\n\
         rmdir removes the empty folder a snapshot holds in place of /{SWAP}; when there is none, it says so, and that is fine.\n\
         When rmdir or mv says the folder is not empty, /mnt/@/{SWAP} holds something else and nothing moves: look at it first.\n\
         Move it; never copy it. A copy lies elsewhere on the disk, so the resume offset on the kernel line would not fit it.\n\
         Once it is moved, the next start turns it on.\n"
    )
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
/// `grub` when GRUB's modules must be carried over.
fn plan(n: &str, kept: &str, swap: bool, grub: bool) -> Vec<String> {
    let mut steps = vec![
        format!("  1. the current system is kept as {kept}"),
        format!("  2. a writable copy of snapshot {n} becomes the system"),
        format!("  3. the {} into it", carried(swap)),
    ];
    if grub {
        steps.push("  4. GRUB was reinstalled after this snapshot: the current GRUB files go into it".into());
    }
    steps
}

/// GRUB's boot loader on the EFI partition (in no snapshot) loads its modules from @/boot/grub: if grub-install ran after the
/// snapshot, the system that boots must have the current modules, or the boot menu may not start.
fn carry_grub(from: &str, to: &str) -> Res<()> {
    if grub_differs(from, to) {
        let dst = format!("{to}/boot/grub/x86_64-efi");
        if let Err(e) = sh::rm_rf(&dst) {
            return die(&format!("could not remove {dst}: {e}"));
        }
        if sh::status(&["cp", "-a", "--", &format!("{from}/boot/grub/x86_64-efi"), &dst]) != 0 {
            return die(&format!("could not copy GRUB's modules into {dst}"));
        }
        note("carried GRUB's x86_64-efi modules over from the previous system");
    }
    Ok(())
}

// ---- the commands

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

/// The snapshot taken right before the last update: the newest of snapper's kind "pre" (snap-pac, snapper's pacman hook on
/// every install, takes one before every package transaction), from the snapshots' (number, kind) in ascending order.
pub fn last_pre(snaps: &[(String, String)]) -> Option<&str> {
    snaps.iter().rev().find(|(_, kind)| kind == "pre").map(|(n, _)| n.as_str())
}

/// `last-update`: the number of the snapshot from before the last update (the rollback then says its date and description
/// and asks, as for a number given by hand).
fn before_last_update(st: &mut St) -> Res<String> {
    mount_top(st, "ro")?;
    let dir = format!("{}/@/.snapshots", st.top);
    let snaps: Vec<(String, String)> =
        numbers(&dir).into_iter().map(|n| (n.clone(), xml(&format!("{dir}/{n}/info.xml"), "type"))).collect();
    match last_pre(&snaps) {
        Some(n) => Ok(n.to_string()),
        None => die(&format!("no snapshot from before an update on {} (see: labyrinth-rollback list)", st.device)),
    }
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
    let mark = format!("{}/@/.labyrinth-rollback", st.top);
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
        // a swap subvolume that could not move stays in a kept system until it is moved by hand
        if !is_subvol(&format!("{}/@/{SWAP}", st.top)) {
            for k in kept.iter().filter(|k| is_subvol(&format!("{}/{k}/{SWAP}", st.top))) {
                print!("{}", swap_left(k, &st.device));
            }
        }
    }
    Ok(())
}

fn rollback(st: &mut St) -> Res<()> {
    let n = st.arg.clone();
    mount_top(st, if st.dry { "ro" } else { "rw" })?;
    let top = st.top.clone();
    let info = format!("{top}/@/.snapshots/{n}/info.xml");
    let snap = format!("{top}/@/.snapshots/{n}/snapshot");
    if !is_subvol(&snap) {
        return die(&format!("snapshot {n} does not exist on {} (see: labyrinth-rollback list)", st.device));
    }
    let desc = xml(&info, "description");
    let date = when(&info);
    let kept = format!("@broken-{}", sh::date("%Y-%m-%d-%H%M%S"));
    if sh::exists(&format!("{top}/{kept}")) {
        return die(&format!("{kept} already exists"));
    }
    let grub = grub_differs(&format!("{top}/@"), &snap);
    let swap = is_subvol(&format!("{top}/@/{SWAP}"));
    let or = |s: &str, d: &str| if s.is_empty() { d.to_string() } else { s.to_string() };
    say(&format!(
        "Roll the system on {} back to snapshot {n} ({}, {}):",
        st.device,
        or(&date, "unknown date"),
        or(&desc, "no description")
    ));
    for step in plan(&n, &kept, swap, grub) {
        say(&step);
    }
    say("Your home folder, /var/cache and /var/log are not touched. 'labyrinth-rollback undo' reverses this.");
    if st.dry {
        say("Dry run: nothing was changed.");
        return Ok(());
    }
    confirm(st, "It takes effect at the next restart.")?;
    note(&format!("rollback to snapshot {n} ({date}, {desc}) on {}; the previous system is kept as {kept}", st.device));
    mv(&format!("{top}/@"), &format!("{top}/{kept}"))?;
    let copied = sh::run(
        &["btrfs", "subvolume", "snapshot", &format!("{top}/{kept}/.snapshots/{n}/snapshot"), &format!("{top}/@")],
        Io::Null,
        Io::Inherit,
    );
    if copied != 0 {
        mv(&format!("{top}/{kept}"), &format!("{top}/@"))?;
        note(&format!("copying snapshot {n} failed; the previous system was put back"));
        return die(&format!("could not copy snapshot {n}; the system was put back as it was"));
    }
    move_snapshots(&format!("{top}/{kept}"), &format!("{top}/@"))?;
    carry_swap(&format!("{top}/{kept}"), &format!("{top}/@"), &kept, &st.device);
    carry_grub(&format!("{top}/{kept}"), &format!("{top}/@"))?;
    let mark = format!("from snapshot {n} ({date}, {desc}) at {}; previous system: {kept}\n", sh::date("%Y-%m-%d %H:%M:%S"));
    if let Err(e) = sh::write(&format!("{top}/@/.labyrinth-rollback"), mark.as_bytes()) {
        return die(&format!("could not write {top}/@/.labyrinth-rollback: {e}"));
    }
    unsafe { libc::sync() };
    note(&format!("rollback to snapshot {n} done"));
    say(&format!("Done. Restart to start the system as it was in snapshot {n}."));
    say(&deletable(&kept, is_subvol(&format!("{top}/{kept}/{SWAP}"))));
    Ok(())
}

fn undo(st: &mut St) -> Res<()> {
    mount_top(st, if st.dry { "ro" } else { "rw" })?;
    let top = st.top.clone();
    let last = match sh::glob(&top, |n| n.starts_with("@broken-")).pop() {
        Some(l) => l,
        None => return die("there is no earlier system to put back (no @broken-*)"),
    };
    let aside = format!("@rolled-back-{}", sh::date("%Y-%m-%d-%H%M%S"));
    let swap = is_subvol(&format!("{top}/@/{SWAP}"));
    say(&format!("Put back {} as the system on {}; the current one is kept as {aside}.", sh::base(&last), st.device));
    say(&format!("The {} back into {}.", carried(swap), sh::base(&last)));
    if st.dry {
        say("Dry run: nothing was changed.");
        return Ok(());
    }
    if sh::exists(&format!("{top}/{aside}")) {
        return die(&format!("{aside} already exists"));
    }
    confirm(st, "It takes effect at the next restart.")?;
    note(&format!("undo: {} becomes the system again; the current one is kept as {aside}", sh::base(&last)));
    mv(&format!("{top}/@"), &format!("{top}/{aside}"))?;
    mv(&last, &format!("{top}/@"))?;
    move_snapshots(&format!("{top}/{aside}"), &format!("{top}/@"))?;
    carry_swap(&format!("{top}/{aside}"), &format!("{top}/@"), &aside, &st.device);
    carry_grub(&format!("{top}/{aside}"), &format!("{top}/@"))?;
    if let Err(e) = sh::rm_f(&format!("{top}/@/.labyrinth-rollback")) {
        return die(&format!("could not remove {top}/@/.labyrinth-rollback: {e}"));
    }
    unsafe { libc::sync() };
    note("undo done");
    say("Done. Restart to start the system that was set aside.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn the_snapshot_from_before_the_last_update() {
        let s = |v: &[(&str, &str)]| v.iter().map(|(n, k)| (n.to_string(), k.to_string())).collect::<Vec<_>>();
        assert_eq!(
            last_pre(&s(&[("1", "single"), ("7", "pre"), ("8", "post"), ("9", "pre"), ("10", "post"), ("11", "single")])),
            Some("9")
        );
        assert_eq!(last_pre(&s(&[("1", "single"), ("2", "")])), None);
        assert_eq!(last_pre(&[]), None);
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
            plan("7", "@broken-X", false, false),
            [
                "  1. the current system is kept as @broken-X",
                "  2. a writable copy of snapshot 7 becomes the system",
                "  3. the snapshot collection moves into it",
            ]
        );
        let p = plan("7", "@broken-X", true, true);
        assert_eq!(p.len(), 4);
        assert_eq!(p[2], "  3. the snapshot collection and the swap subvolume (/swap, for hibernation) move into it");
        assert!(p[3].starts_with("  4. GRUB was reinstalled"), "{}", p[3]);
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
        assert_eq!(move_nested(&t.p("old"), &t.p("new"), "swap"), Ok(()));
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
}
