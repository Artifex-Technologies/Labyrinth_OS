//! labyrinth-rollback: puts the whole system back to a snapshot in one command, and undoes that. It took over from a bash script
//! of the same name with the same commands, options, output, log lines, calls and exit codes; its help is
//! src/doc/labyrinth-rollback.txt.
//!
//! The layout is flat: the top of the btrfs partition holds @ (the system, mounted at /), @home, @cache and @log. @ holds three
//! nested subvolumes that no snapshot of it covers: the snapshot collection (.snapshots), the swap file's subvolume (swap, for
//! hibernation) and the Secure Boot keys (sbctl/keys.rs). The boot loader and /etc/fstab name "@" directly, so `snapper rollback`
//! (which changes the default subvolume) does not work here: the subvolumes are renamed by hand. The first two nested ones move into
//! the @ that is put back, and of the keys it gets a copy.
//!
//! The system that starts next is made ready while it still has a name of its own, on both loaders (a rollback's copy of the
//! snapshot is @labyrinth-rollback-next, an undo's system keeps its @broken-* name): what can fail there leaves the system as it
//! is (`let_go`). Only then, back to back, does it become @ and do the nested subvolumes move in (`switch`); when a step of that
//! fails, the previous system is put back (`put_back`). Two names are exchanged for that, so there is an @ at every moment, also
//! when the power goes. What the system does not need to start (the swap file, the note that `status` shows) never stops a run: it
//! goes on and says what is left (LAB-145).
//!
//! The boot files follow the loader the system starts with (boot::Loader). With GRUB they are in @ (/boot), so they come with
//! it; only GRUB's modules are carried over when grub-install ran after the snapshot. With systemd-boot they are on the boot
//! partition, outside the subvolumes, so the system that starts next gets its own (rollback/boot_files.rs): its unified kernel
//! images and kernel copies are made from its files before the switch, inside it (arch-chroot, with the boot partition its
//! /etc/fstab names mounted at its /boot), signed by its own sbctl when there are keys for Secure Boot, with the boot partition
//! locked against the keeper, and flushed to the disk. Those keys are the present system's, which it gets before that
//! (sbctl/keys.rs): what a snapshot still has of its own may be keys that the firmware does not take any more. After it, once
//! the btrfs is on the disk, the boot files take their places and are flushed again, before anything else, and the keeper
//! (labyrinth-boot-keeper sync, in the same chroot) brings the menu's older versions up to date. It never leaves an unsigned
//! image where the system signs them, and a system whose kernel is not its own only when the power goes between the two
//! (docs/HARDENING.md), when an exchange on /boot fails and cannot be undone either, or when the previous system cannot be put
//! back, which it says with the way out (the keeper does not run then, `keeper_sync`). From the switch until the restart the
//! running system and the one that starts next share /boot, so a package transaction waits for it (`PENDING`,
//! labyrinth-boot-keeper hold). From an older version started from the boot menu (systemd.volatile, where /boot is read-only)
//! it does not run on systemd-boot. From the rescue stick it runs the same way, never with keys of the stick's. After the
//! "yes", Ctrl+C, a closed terminal or a kill no longer ends it midway (`sh::catch_signals`): it stops with nothing changed
//! before the renames and finishes once they have begun; btrfs, mount and cp run in a process group of their own, which the
//! terminal's signals do not reach, and what btrfs did is read from the subvolumes, never from its exit code alone; a write to
//! a terminal that is gone never stops it. What it does through programs (btrfs, mount, sbctl) and the renames go through
//! `Ops`, so the tests run both loaders' halves on folders.
//!
//! Before the partition is mounted read-write, a hibernated system's image is looked for (hibernation.rs, LAB-146): while one
//! waits, or when that cannot be checked, the command refuses and says what to do.
//!
//! mount, umount, btrfs, findmnt, lsblk, logger, cp, arch-chroot, timeout, swapoff and systemctl are still those programs (each started with its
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

use crate::boot::fat::{self, Disk};
use crate::boot::{self, at, Loader};
use crate::boot_keeper::{self, once};
use crate::first_components;
use crate::hibernation::{self, Found, Looked};
use crate::own_disk;
use crate::sbctl::{self, keys};
use crate::sh::{self, Io};
use crate::snapshot;
use crate::update_end::{self, in_words, End, PROBLEM};
use std::fs;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::rc::Rc;

mod boot_files;
mod left;
mod swap;
use boot_files::Secure;
pub use left::{is_other, lacks, FINISH};

pub const DOC: &str = include_str!("doc/labyrinth-rollback.txt");
const LOG: &str = "/var/log/labyrinth-rollback.log";
/// The note in a system made by a rollback that says so (`status` shows it), and which system was set aside for it (`own_copy`).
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
    /// --at-start: what `finish` does without a question (`left::at_start`)
    at_start: bool,
    cmd: String,
    arg: String,
    top: String,
    /// on systemd-boot: the system that starts next, mounted for a chroot with its boot partition (`Ops::mount`)
    root: String,
    /// its boot partition, locked (flock) while its boot files are made and put in place (`lock_boot`)
    lock: Option<fs::File>,
    /// on systemd-boot: why the system that starts next has only part of its boot files, and the way out (`switch_boot`); the
    /// run does its other steps but the keeper's, then ends with this
    unfinished: Option<String>,
    /// on systemd-boot: why no undo can reverse this rollback (`starts`)
    one_way: Option<String>,
    /// open for as long as no other one may begin (`only_one`)
    only: Option<fs::File>,
    ops: Box<dyn Ops>,
}

/// Where `only_one` locks others out.
const LOCK: &str = "/run/labyrinth-rollback.lock";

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
    /// FROM renamed to TO, which must not be there (`sh::rename_new`): a subvolume, or GRUB's modules.
    fn rename(&self, from: &str, to: &str) -> std::io::Result<()>;
    /// The subvolumes A and B, each under the other's name (`sh::rename_exchange`).
    fn exchange(&self, a: &str, b: &str) -> std::io::Result<()>;
    /// The folder FROM copied with all it holds to TO, which is not there: whether it went.
    fn copy(&self, from: &str, to: &str) -> bool;
    /// What was written to the btrfs that holds P flushed to the disk (`boot::sync_fs`).
    fn flush(&self, p: &str) -> std::io::Result<()>;
    /// What the boot partition is written with (`fat::Real`).
    fn disk(&self) -> Rc<dyn Disk>;
    /// Whether this computer starts signed programs only (`boot::secure_boot`).
    fn secure_boot(&self) -> bool;
    /// Whether its firmware is known not to take what the keys in the folder DIR sign (`sbctl::takes`).
    fn refuses(&self, dir: &str) -> bool;
    /// What tells the disk of the systems from others in a signed image. MAKE: something may be written for that.
    fn own_disk(&self, make: bool) -> own_disk::Find;
    /// What the subvolumes with the Secure Boot keys are made and deleted with (`keys::Real`).
    fn keys(&self) -> &dyn keys::Btrfs;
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
    /// Whether the running system is one of those beside SYSTEM (`runs_beside`).
    fn runs_beside(&self, system: &str) -> bool;
    /// Whether pacman is at work in the running system, when that is one of those beside NEXT (`busy`).
    fn busy(&self, next: &str) -> bool;
    /// Package transactions made to wait for the restart because of WHAT (`hold`), when the running system is one of those beside NEXT.
    fn hold(&mut self, next: &str, what: &str);
    /// The same undone: they wait when they did before.
    fn unhold(&mut self);
    /// Whether they wait now that the system at NEXT starts next (`waits`).
    fn waits(&mut self, next: &str) -> bool;
    /// What the system at ROOT misses to start (`update_end::misses`), with TOP for its log.
    fn misses(&self, root: &str, top: &str) -> Vec<String>;
    /// The note that an update left (`problem`), after a switch to NEXT, WELL when that one can start.
    fn problem(&mut self, next: &str, set_aside: &str, well: bool) -> Option<bool>;
    /// The older version that systemd-boot would start next, and only then, taken back (`once::rolled_back`). What to say, when there was one.
    fn take_back(&mut self) -> Option<String>;
    /// The swap files that moved into the system at SYSTEM while they were on switched off (`swap::Swap::off`).
    fn swap_off(&mut self, system: &str) -> Result<(), String>;
    /// Those of the system at SYSTEM switched on again, when it is the one that runs (`swap::Swap::on`).
    fn swap_on(&mut self, system: &str) -> Result<(), String>;
    /// Whether a Ctrl+C, a closed terminal or a kill came since the "yes" (`sh::catch_signals`).
    fn interrupted(&self) -> bool;
    /// The top of the partition is mounted at TOP: from now on `note` writes into the log of the system there (`installed_log`).
    fn log_at(&mut self, top: &str);
    /// A line in the log (on @log, so it survives the rollback) and the journal. (Before a mount to change something, the log is the
    /// running system's: `discard-hibernation` mounts nothing, and changes nothing else on the disk.)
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
    let _ = write!(std::io::stdout(), "{DOC}");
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
    // From now on a Ctrl+C, a closed terminal or a kill ends it where it asks (`confirm`) or looks (`Ops::interrupted`), and what it has
    // mounted never stays.
    sh::catch_signals();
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
    if !st.top.is_empty() {
        unmount("", &st.top);
        st.top.clear();
    }
}

/// What is mounted at DIR (with "-R" as HOW: below it too) unmounted, and the folder removed.
pub fn unmount(how: &str, dir: &str) {
    let umount = |lazy: &str| {
        let argv: Vec<&str> = ["umount", how, lazy, dir].into_iter().filter(|a| !a.is_empty()).collect();
        sh::run_alone(&argv, Io::Null, Io::Null) == 0
    };
    if !umount("") {
        umount("-l");
    }
    let _ = fs::remove_dir(dir);
}

/// The command and the options in ARGS, into ST.
fn words(st: &mut St, args: &[String]) -> Res<()> {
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
            "--at-start" => st.at_start = true,
            "-h" | "--help" => return usage(0),
            "list" | "status" | "undo" | "last-update" | "finish" | "discard-hibernation" => {
                if !st.cmd.is_empty() {
                    return usage(2);
                }
                st.cmd = a.to_string();
            }
            _ if st.cmd == "finish" && st.arg.is_empty() && is_other(a) => st.arg = a.to_string(),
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
    if st.cmd.is_empty() || st.at_start && (st.cmd != "finish" || !st.arg.is_empty() || st.dry) {
        return usage(2);
    }
    Ok(())
}

fn run(st: &mut St, args: &[String]) -> Res<()> {
    words(st, args)?;
    if sh::euid() != 0 {
        return die(&sh::needs_root());
    }
    match st.cmd.as_str() {
        "list" => list(st),
        "status" => status(st),
        "rollback" => rollback(st),
        "discard-hibernation" => discard_hibernation(st),
        "finish" if st.at_start => left::at_start(st),
        "finish" => left::finish(st),
        "last-update" => {
            st.arg = before_last_update(st)?;
            rollback(st)
        }
        _ => undo(st),
    }
}

// ---- the partition

/// What LOOK sees at the top level of the btrfs on DEV, which is mounted read-only for it; None when it cannot be, without a word.
fn peek<T>(dev: &str, look: impl Fn(&str) -> T) -> Option<T> {
    let m = sh::mkdtemp("/run/labyrinth-rollback-probe.XXXXXX").ok()?;
    let how = format!("{},subvolid=5", hibernation::read_only(dev));
    let seen = (sh::run_alone(&["mount", "-o", &how, dev, &m], Io::Inherit, Io::Null) == 0).then(|| look(&m));
    unmount("", &m);
    seen
}

/// Does this partition's top level hold @/.snapshots?
fn has_layout(dev: &str) -> bool {
    peek(dev, |top| sh::is_dir(&format!("{top}/@/.snapshots"))).unwrap_or(false)
}

/// The name of the system on DEV that was set aside by the last rollback (`last_set_aside`), for the rescue.
pub fn set_aside(dev: &str) -> Option<String> {
    peek(dev, last_set_aside)?
}

/// The name of the system at TOP that the last rollback set aside, when an undo would put that one back: not an older one that is
/// still kept (`an_older_one`), nor any when @ was made by no rollback.
fn last_set_aside(top: &str) -> Option<String> {
    let last = earlier(top).filter(|last| previous(top).as_ref() == Some(last))?;
    Some(sh::base(&last).to_string())
}

/// The device of the running system's btrfs; None when / is something else (in an older version from the boot menu it is an overlay).
fn root_device() -> Option<String> {
    let of = |what: &str| sh::output(&["findmnt", "-no", what, "/"]);
    let source = of("SOURCE");
    (of("FSTYPE") == "btrfs" && !source.is_empty()).then(|| source.split('[').next().unwrap_or("").to_string())
}

/// The btrfs partition that V names (as `root=` on the kernel's command line does), by the name findmnt has for it. A disk and its copy
/// have one name, and udev's link of that name can lead to either, so it is the one that the kernel has mounted under that UUID (`mounted`):
/// the root came first, and a copy that is mounted beside it gets a UUID of its own from btrfs.
fn named_btrfs(v: &str) -> Option<String> {
    let out = sh::output(&["lsblk", "-dnrpo", "FSTYPE,UUID", v]);
    let uuid = out.strip_prefix("btrfs ")?;
    let devices = fs::read_dir(format!("/sys/fs/btrfs/{uuid}/devices")).ok()?;
    let node = fs::canonicalize(v).ok()?;
    let mut names: Vec<String> = devices.flatten().map(|d| d.file_name().to_string_lossy().replace('!', "/")).collect();
    let name = sh::output(&["lsblk", "-dnrpo", "NAME", &mounted(&node.to_string_lossy(), &mut names)?]);
    (!name.is_empty()).then_some(name)
}

/// Of the devices with these NAMES in the kernel, which one btrfs is mounted from: NODE when it is one of them (a btrfs can have several).
fn mounted(node: &str, names: &mut [String]) -> Option<String> {
    names.sort();
    let of = |name: &String| format!("/dev/{name}");
    names.iter().map(of).find(|dev| dev == node).or_else(|| names.first().map(of))
}

/// Without --device: the btrfs that is / (ROOT); else, in an older version started from the boot menu, where / is an overlay, the btrfs that
/// its kernel's LINE names as the root (NAMED); else (the USB stick) the one btrfs partition on this computer that has @/.snapshots, of those that SCAN gives. Err: why
/// it is not clear. What holds /home says nothing: it can be a btrfs on another disk (LAB-269), also one of another system.
fn which_device(
    root: Option<String>,
    line: &str,
    named: impl Fn(&str) -> Option<String>,
    scan: impl FnOnce() -> Vec<String>,
) -> Result<String, String> {
    if let Some(device) = root.or_else(|| named(&boot_keeper::root_device(line)?)) {
        return Ok(device);
    }
    let mut found = scan();
    if found.len() != 1 {
        let list = if found.is_empty() { "none".to_string() } else { found.join(" ") };
        return Err(format!("found {} btrfs partitions with restore points ({list}); name the right one with --device", found.len()));
    }
    Ok(found.remove(0))
}

fn find_device() -> Res<String> {
    which_device(root_device(), &fs::read_to_string("/proc/cmdline").unwrap_or_default(), named_btrfs, scan).or_else(|why| die(&why))
}

/// The btrfs partitions on this computer that have @/.snapshots.
fn scan() -> Vec<String> {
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
    found
}

/// The partition named with --device, else the one found.
fn device(st: &mut St) -> Res<()> {
    if st.device.is_empty() {
        st.device = find_device()?;
    }
    if !sh::is_block(&st.device) {
        return die(&format!("{} isn't a disk partition", st.device));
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
                warn(&format!("{why}; continuing"));
                return Ok(());
            }
            die(&format!(
                "{why}. If you know that it was shut down and not hibernated, add --swap-unchecked to continue; nothing was changed"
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
    mount_with(st, how)
}

/// The partition's top level mounted at a new folder in /run with the options HOW.
fn mount_with(st: &mut St, how: &str) -> Res<()> {
    st.top = match sh::mkdtemp("/run/labyrinth-rollback.XXXXXX") {
        Ok(t) => t,
        Err(e) => return die(&format!("couldn't make a folder in /run: {e}")),
    };
    if sh::run_alone(&["mount", "-o", &format!("{how},subvolid=5"), &st.device, &st.top], Io::Inherit, Io::Inherit) != 0 {
        return die(&format!("couldn't open the top of {}", st.device));
    }
    if !sh::is_dir(&format!("{}/@", st.top)) {
        // (a power cut during a rollback by version 1.1.0 or an earlier one leaves it so)
        let aside = sh::glob(&st.top, |n| n.starts_with("@broken-") || n.starts_with("@rolled-back-"));
        let why = match aside.is_empty() {
            true => "not Labyrinth's layout".into(),
            false => format!(
                "a rollback was interrupted. Its systems are still there ({}). To put the previous one back by hand, see the recovery \
                 guide (docs/RESCUE.md, \"When the previous system could not be put back\")",
                aside.iter().map(|p| sh::base(p)).collect::<Vec<_>>().join(", ")
            ),
        };
        return die(&format!("{} has no @ subvolume: {why}", st.device));
    }
    st.ops.log_at(&st.top);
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
    if !st.yes {
        if !sh::stdin_is_terminal() {
            return die("not confirmed: add --yes (or run it in a terminal); nothing was changed");
        }
        let _ = write!(std::io::stderr(), "{what} Type yes to go ahead: ");
        let answer = sh::answer();
        if answer.is_none() {
            let _ = writeln!(std::io::stderr());
        }
        if answer.as_deref() != Some("yes") {
            return die("stopped; nothing was changed");
        }
    }
    // (one that came while the partition was looked at)
    if st.ops.interrupted() {
        return die("stopped; nothing was changed");
    }
    Ok(())
}

/// No other rollback or undo begins while the file that this gives is open: one would delete the copy that the other has made
/// (`NEXT`). Err: why this one may not.
fn only_one(lock: &str) -> Result<fs::File, String> {
    use std::os::fd::AsRawFd;
    let end = "; nothing was changed";
    let f = fs::File::options().create(true).append(true).open(lock).map_err(|e| format!("{lock}: {e}{end}"))?;
    match unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } {
        0 => Ok(f),
        _ => Err(format!("another labyrinth-rollback is running: try again when it's finished{end}")),
    }
}

/// `mount_top` for a rollback or an undo: to be changed, and by this one only, unless it is a dry run.
fn mount_to_change(st: &mut St) -> Res<()> {
    if st.dry {
        return mount_top(st, "ro");
    }
    st.only = Some(only_one(LOCK).or_else(|e| die(&e))?);
    mount_top(st, "rw")
}

/// A writable copy of the snapshot FROM made at TO (which is not there): whether it is there. A btrfs ended (a kill, a
/// shutdown) once its work was done says it failed, so the subvolume itself decides.
fn copied(ops: &mut dyn Ops, from: &str, to: &str) -> bool {
    ops.snapshot(from, to) || ops.is_subvol(to)
}

/// pacman's lock file: while it is there, pacman refuses every transaction ("unable to lock database").
pub(crate) const PACMAN_LOCK: &str = "/var/lib/pacman/db.lck";

/// pacman's lock removed from the copy of a snapshot at SYS before it becomes the system. labyrinth-snapshot takes
/// them inside a package transaction, while pacman holds the lock, so every pre and post snapshot holds the file; nothing runs in a copy
/// that has not started, so the lock is nobody's. The snapshot (read-only) keeps its own. Err: why not.
fn unlock_pacman(sys: &str) -> Result<(), String> {
    let p = at(sys, PACMAN_LOCK);
    sh::rm_f(&p).map_err(|e| format!("couldn't remove {p}: {e}"))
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
            return Err(format!("{dst} couldn't be removed: {}", crate::py::strerror(e.raw_os_error().unwrap_or(0))));
        }
    }
    ops.rename(&src, &dst).map_err(|e| format!("couldn't move {src} to {dst}: {e}"))
}

/// Whether the systems at A and B have a swap subvolume each: both keep theirs then, on the way there and on the way back.
fn each_has_one(ops: &dyn Ops, a: &str, b: &str) -> bool {
    [a, b].iter().all(|system| ops.is_subvol(&format!("{system}/{SWAP}")))
}

/// The nested subvolume NAME back from FROM into TO, when the switch between them failed.
fn give_back(ops: &dyn Ops, from: &str, to: &str, name: &str) -> Result<(), String> {
    if name == SWAP && each_has_one(ops, from, to) {
        return Ok(());
    }
    move_nested(ops, from, to, name)
}

/// The swap subvolume from `from` (the system set aside as `kept`) into `to`. The kernel renames a subvolume whose
/// swap file is in use (it refuses only to snapshot or delete one), so on the running system the file moves while it is on; it is
/// switched off at the end (`swap_follows`). A rename keeps the file's extents, so the resume offset on the kernel line still fits, unless
/// the file was made anew after the snapshot (docs/RESCUE.md). The
/// swap file is not needed to start, so when it cannot move the command goes on: it says where the file stays and how to move it.
/// A system that has one of its own keeps that: hibernation was set up again in it.
fn carry_swap(st: &mut St, from: &str, to: &str, kept: &str) {
    if each_has_one(&*st.ops, from, to) {
        let why = format!("the system has its own swap file. The one in {kept} stays there until you delete {kept}");
        warn(&why);
        st.ops.note(&why);
    } else if let Err(e) = move_nested(&*st.ops, from, to, SWAP) {
        let e = plain(&st.top, &e);
        warn(&e);
        let _ = write!(std::io::stderr(), "{}", left::stays(SWAP, kept, to, &left::command(st)));
        st.ops.note(&format!("the swap subvolume stays in {kept}: {e}"));
    }
}

/// The last step on the running system, once everything is on the disk: the swap file that moved out of it is switched off, and after an
/// undo that made it @ again (BACK), on again (swap.rs). When that fails the command has done its work all the same: the log says it.
fn swap_follows(st: &mut St, back: bool) {
    let system = format!("{}/@", st.top);
    if back {
        if let Err(why) = st.ops.swap_on(&system) {
            let why = format!("the swap file is off until you restart: {why}");
            warn(&why);
            st.ops.note(&why);
        }
    } else if let Err(why) = st.ops.swap_off(&system) {
        st.ops.note(&format!("the swap file stays on until the restart: {why}"));
    }
}

/// When the system set aside as `kept` can be deleted, as the end of a rollback says it. `swap`: the swap file stayed in it,
/// so it must move out first; deleting `kept` would delete it too. `back`: an undo can put it back.
fn deletable(kept: &str, swap: bool, back: bool) -> String {
    let when = if swap { "everything works and the swap file has been moved out of it (see above)" } else { "everything works" };
    let until = if back { " Until then, you can use it to go back." } else { "" };
    format!("When {when}, you can delete {kept} to free up space (see the recovery guide).{until}")
}

/// What the question of a rollback says of its undo; ONE_WAY as in `St`.
fn way_back(one_way: Option<&str>) -> String {
    match one_way {
        None => "To undo this afterwards: labyrinth-rollback undo".into(),
        Some(why) => format!("You can't undo this afterwards: {why}."),
    }
}

/// What moves into the system that boots next besides it, as the plan says it: the snapshot collection, and the swap
/// subvolume when @ has one.
fn carried(swap: bool) -> &'static str {
    if swap {
        "restore points and the swap subvolume (/swap, for hibernation) move"
    } else {
        "restore points move"
    }
}

/// The steps of a rollback to snapshot `n`, as they are shown before the question: `swap` when @ has the swap subvolume,
/// `fourth` the step for the boot files when there is one (`GRUB_STEP`, or `boot_step` on systemd-boot).
fn plan(n: &str, kept: &str, swap: bool, fourth: Option<String>) -> Vec<String> {
    let mut steps = vec![
        format!("  1. the current system is kept as {kept}"),
        format!("  2. a writable copy of restore point {n} becomes the system"),
        format!("  3. the {} into it", carried(swap)),
    ];
    steps.extend(fourth);
    steps
}

/// The fourth step when GRUB's modules must be carried over.
const GRUB_STEP: &str = "  4. GRUB was reinstalled after this restore point: the current GRUB files go into it";

/// GRUB's boot loader on the EFI partition (in no snapshot) loads its modules from @/boot/grub: if grub-install ran after the
/// snapshot, the system that boots must have the current modules, or the boot menu may not start. They are copied beside their
/// place first, so a copy that fails (a full disk) leaves the modules TO has. Err: why not.
fn carry_grub(ops: &mut dyn Ops, from: &str, to: &str) -> Result<(), String> {
    if grub_differs(from, to) {
        let dst = format!("{to}/boot/grub/x86_64-efi");
        let new = format!("{dst}.labyrinth-new");
        sh::rm_rf(&new).map_err(|e| format!("couldn't remove {new}: {e}"))?;
        if !ops.copy(&format!("{from}/boot/grub/x86_64-efi"), &new) {
            let _ = sh::rm_rf(&new);
            return Err(format!("couldn't copy GRUB's modules into {dst}"));
        }
        sh::rm_rf(&dst).map_err(|e| format!("couldn't remove {dst}: {e}"))?;
        ops.rename(&new, &dst).map_err(|e| format!("couldn't move {new} to {dst}: {e}"))?;
        ops.note("carried GRUB's x86_64-efi modules over from the previous system");
    }
    Ok(())
}

// ---- the boot files on systemd-boot

/// The kernel command line this runs under.
fn proc_cmdline() -> String {
    fs::read_to_string("/proc/cmdline").unwrap_or_default()
}

/// What Secure Boot asks of the images that are made now: the next system gets the keys of the present one, or of one that was set aside.
fn secure(st: &St) -> Secure {
    let keys = keys::find(&st.top);
    let others = keys.as_ref().is_some_and(|dir| st.ops.refuses(dir));
    Secure { on: st.ops.secure_boot(), keys: keys.is_some(), others, own: st.ops.own_disk(!st.dry) }
}

/// What WHAT, the system at ROOT, gets on /boot to start through systemd-boot, when it has all that this is made of
/// (`boot_files::look`). Err: why it could not start.
fn starts(root: &str, what: &str, secure: Secure) -> Result<boot_files::Plan, String> {
    if Loader::of(root) != Loader::SystemdBoot {
        return Err(format!(
            "{what} is from before the system started through systemd-boot (it has no {}), so it can't start",
            boot::CMDLINE
        ));
    }
    boot_files::look(root, "", secure).map_err(|e| format!("{what} can't start: {e}"))
}

/// Why no undo could reverse a rollback on systemd-boot (`St::one_way`): the boot files of the present system go, and an undo makes them
/// again.
fn one_way(st: &St) -> Option<String> {
    starts(&format!("{}/@", st.top), "the current system", secure(st)).err()
}

/// Before a rollback or an undo on systemd-boot changes anything, and before its question: it does not run in an older version
/// started from the boot menu (systemd.volatile on CMDLINE, the running kernel's, where /boot is read-only), and the system that
/// would start next (at ROOT, WHAT in the messages) `starts`. Err: why not, and what there is INSTEAD of a system that could not start.
fn boot_check(cmdline: &str, root: &str, what: &str, instead: &str, secure: Secure) -> Result<boot_files::Plan, String> {
    if boot::volatile_session(cmdline) {
        return Err("you're using a restore point, where the boot files are read-only. Start your computer normally (or from the rescue \
                    stick) and run this there; nothing was changed"
            .into());
    }
    starts(root, what, secure).map_err(|e| format!("{e}; nothing was changed{instead}"))
}

/// The same on this computer, whose refusal ends the run; and so does a pacman that is at work (`Ops::busy`).
fn checked(st: &St, root: &str, what: &str, instead: &str) -> Res<boot_files::Plan> {
    if !st.dry && st.ops.busy(&format!("{}/@", st.top)) {
        return die(&format!("{}; nothing was changed", update_end::BUSY));
    }
    boot_check(&proc_cmdline(), root, what, instead, secure(st)).or_else(|e| die(&e))
}

/// Whether the boot files have to change too when the system at NEXT takes the place of the one at CUR: this computer starts through
/// systemd-boot. The one that is broken can have lost the file that says so. (One with GRUB's menu starts through GRUB, whatever somebody
/// has tried in the other one.)
fn through_boot(cur: &str, next: &str) -> bool {
    let sd = |root| Loader::of(root) == Loader::SystemdBoot;
    sd(cur) || sd(next) && !sh::exists(&at(cur, "/boot/grub/grub.cfg"))
}

/// What a rollback or an undo does on the /boot of the system at ROOT, as the plan says it. FREE: the bytes free there, when the running
/// system has it mounted.
fn boot_step(plan: &boot_files::Plan, root: &str, free: Option<u64>) -> String {
    let check = ". /boot isn't mounted, so it's checked first, and repaired if possible";
    let check = if unchecked(root).is_some() { check } else { "" };
    let room = plan.tight(free).map(|why| format!(". They might not fit, and then nothing is changed: {why}")).unwrap_or_default();
    format!("boot files replace the ones on /boot: {}{check}{room}", plan.made())
}

/// The device of the /boot that the /etc/fstab at ROOT names, when it is FAT and nothing has it mounted. The system may not have started
/// since the power went then, and only a start makes the file check.
fn unchecked(root: &str) -> Option<String> {
    let m = boot_files::boot_mount(&boot::fstab(root).ok()?)?;
    let device = crate::boot_keeper::device(&m[0])?;
    (m[1] == "vfat" && !fat::in_use(&device)).then_some(device)
}

/// The end of an undo's refusal: where the boot files are that an earlier version of this program kept for the system NAME, so that
/// somebody can start it by hand. HERE: the /boot of the running system, its root at RUNNING, is this one's.
fn kept_files(running: &str, name: &str, here: bool) -> String {
    let folder = format!("{}/{name}", boot::ROLLBACK);
    match (here, sh::is_dir(&at(running, &folder))) {
        (true, true) => format!(". Its old boot files are still in {folder} (see the recovery guide)"),
        (true, false) => String::new(),
        _ => format!(". Its boot partition might still have its old boot files in {folder} (see the recovery guide)"),
    }
}

/// The swap of this computer, as `Real` looks at it.
const SWAPS: swap::Swap =
    swap::Swap { running: "/", swaps: "/proc/swaps", meminfo: "/proc/meminfo", was_on: "/run/labyrinth-rollback-swap" };

/// The computer's own programs and files.
#[derive(Default)]
struct Real {
    /// the chroot's folder, where the system is mounted
    root: String,
    /// what `hold` found
    held: Option<Held>,
    /// what `log_at` found
    log: Option<String>,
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

    fn exchange(&self, a: &str, b: &str) -> std::io::Result<()> {
        sh::rename_exchange(a, b)
    }

    fn copy(&self, from: &str, to: &str) -> bool {
        sh::run_alone(&["cp", "-a", "--", from, to], Io::Inherit, Io::Inherit) == 0
    }

    fn flush(&self, p: &str) -> std::io::Result<()> {
        boot::sync_fs(p)
    }

    fn disk(&self) -> Rc<dyn Disk> {
        Rc::new(fat::Real)
    }

    fn secure_boot(&self) -> bool {
        boot::secure_boot("")
    }

    fn refuses(&self, dir: &str) -> bool {
        sbctl::takes("", dir) == Some(false)
    }

    fn own_disk(&self, make: bool) -> own_disk::Find {
        if make {
            own_disk::find
        } else {
            own_disk::look
        }
    }

    fn keys(&self) -> &dyn keys::Btrfs {
        &keys::Real
    }

    /// The system that starts next (@) for a chroot: mounted at a folder of its own in /run, with the boot partition its
    /// /etc/fstab names mounted at its /boot by the device fstab names, as at its start. Its own sbctl and keeper run in it,
    /// and only its own boot partition is written, also from the rescue stick. One that is not mounted anywhere gets the file check of a
    /// start first (`unchecked`).
    fn mount(&mut self, sys: &str) -> Result<String, String> {
        let root = sh::mkdtemp("/run/labyrinth-rollback-root.XXXXXX").map_err(|e| format!("couldn't make a folder in /run: {e}"))?;
        self.root = root.clone();
        if sh::run_alone(&["mount", "--bind", sys, &root], Io::Inherit, Io::Inherit) != 0 {
            return Err("couldn't mount the system that starts next".into());
        }
        let m = boot_files::boot_mount(&boot::fstab(&root).map_err(|e| format!("its {e}"))?)
            .ok_or(format!("its /etc/fstab names no {}", boot::BOOT))?;
        let dir = at(&root, boot::BOOT);
        if let Some(device) = unchecked(&root) {
            // (damage that it leaves is found again before anything is written: `fat::sound`)
            let look = &mut || fat::check(&device, "-n").0;
            if fat::repair(&device, look, &mut |argv| sh::run_alone(argv, Io::Inherit, Io::Inherit)) == fat::NO_END {
                return Err(fat::not_ended(boot::BOOT));
            }
        }
        if sh::mkdir_p(&dir).is_err() || sh::run_alone(&boot_files::mount_argv(&m, &dir), Io::Inherit, Io::Inherit) != 0 {
            return Err(format!("its {} ({}) couldn't be mounted", boot::BOOT, m[0]));
        }
        Ok(root)
    }

    /// The chroot's mounts undone (its boot partition, anything arch-chroot left, the system itself) and its folder removed.
    fn unmount(&mut self) {
        if !self.root.is_empty() {
            unmount("-R", &self.root);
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
        update_end::misses(root, "", &format!("{top}/@log/pacman.log"))
    }

    fn problem(&mut self, next: &str, set_aside: &str, well: bool) -> Option<bool> {
        problem(PROBLEM, "/", next, set_aside, well, &|| update_end::look("", End::Unbegun, &[], Some(PROBLEM)))
    }

    fn runs_beside(&self, system: &str) -> bool {
        runs_beside("/", system)
    }

    fn busy(&self, next: &str) -> bool {
        busy("/", next)
    }

    fn hold(&mut self, next: &str, what: &str) {
        self.held = hold(PENDING, "/", next, what);
    }

    fn unhold(&mut self) {
        unhold(PENDING, self.held.take());
    }

    fn waits(&mut self, next: &str) -> bool {
        waits(PENDING, "/", next)
    }

    fn take_back(&mut self) -> Option<String> {
        once::rolled_back()
    }

    fn swap_off(&mut self, system: &str) -> Result<(), String> {
        SWAPS.off(system)
    }

    fn swap_on(&mut self, system: &str) -> Result<(), String> {
        SWAPS.on(system)
    }

    fn interrupted(&self) -> bool {
        sh::interrupted()
    }

    fn log_at(&mut self, top: &str) {
        self.log = installed_log("/", top);
    }

    fn note(&mut self, msg: &str) {
        write_log(self.log.as_deref(), LOG, msg);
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

/// The boot partition at ROOT/boot locked (`boot::lock`), so that the running system's keeper, which snapper or its path unit may start
/// at any snapshot, never removes or adds files while the boot files are made and put in place. Err: why not, also when the run was
/// stopped while it waited.
fn lock_boot(ops: &dyn Ops, root: &str) -> Result<fs::File, String> {
    let mut wait = || say("Waiting for labyrinth-boot-keeper to finish changing /boot ...");
    boot::lock(root, &mut wait, &|| ops.interrupted())?.ok_or_else(|| STOPPED.into())
}

/// What the system that starts next is while a rollback or an undo works, for putting the previous system back.
enum Now {
    /// a copy of a snapshot (a rollback): it is deleted
    Copy,
    /// the system an undo put back, by the name it had: it gets that name again
    Was(String),
}

/// The reason the systems are put back after a Ctrl+C, a closed terminal or a kill.
const STOPPED: &str = "stopped (Ctrl+C, a closed terminal, or a kill) before the system that starts next was complete";

/// The system at P, a subvolume, deleted; first the one with its Secure Boot keys, which btrfs would not delete it with. Whether it is
/// gone. (What is there decides: a delete that was ended after its work says it failed.)
fn deleted(ops: &mut dyn Ops, p: &str) -> bool {
    let _ = keys::drop_with(ops.keys(), p);
    ops.delete(p) || !sh::exists(p)
}

/// What to do with a rollback's copy that could not be deleted, by its NAME.
fn undeleted(name: &str) -> &'static str {
    if name == NEXT {
        "the next rollback deletes it"
    } else {
        "it isn't an earlier system, so you can delete it"
    }
}

/// TEXT without the folder TOP, where the partition is mounted for this run only: `@/.snapshots` says where that is.
fn plain(top: &str, text: &str) -> String {
    text.replace(&format!("{top}/"), "")
}

/// Before @ changed: the chroot undone, the copy made for a rollback (NOW is `Copy`; its name is COPY) deleted, and the command stops
/// with WHY. An undo's system keeps its name. /boot is as it was: what was made for it is gone.
fn let_go<T>(st: &mut St, copy: &str, now: &Now, why: &str) -> Res<T> {
    let_go_with(st, copy, now, why, "")
}

/// `let_go`, with the end KEPT (`kept_files`).
fn let_go_with<T>(st: &mut St, copy: &str, now: &Now, why: &str, kept: &str) -> Res<T> {
    unmount_root(st);
    st.ops.unhold();
    let path = format!("{}/{copy}", st.top);
    let mut end = "nothing was changed".to_string();
    if matches!(now, Now::Copy) && !deleted(&mut *st.ops, &path) {
        end += &format!(", but the unfinished copy {copy} couldn't be deleted ({})", undeleted(copy));
    }
    let why = plain(&st.top, &format!("{why}; {end}{kept}"));
    st.ops.note(&why);
    die(&why)
}

/// The system that starts next, ready as the subvolume NEXT at the top, made @, back to back: the two names are exchanged, so that
/// there is an @ at every moment, and the one that was @ gets the name ASIDE. Then the snapshot collection and the swap subvolume
/// move in from there, and the btrfs is flushed to the disk. When one of these fails, DISCARD removes what was made for it outside
/// the subvolumes, the previous system is put back (NOW says what NEXT is), and the command stops; only the swap subvolume may stay
/// behind (`carry_swap`).
fn switch(st: &mut St, next: &str, aside: &str, now: &Now, discard: &dyn Fn()) -> Res<()> {
    let (top, dev) = (st.top.clone(), st.device.clone());
    let (cur, sys, set) = (format!("{top}/@"), format!("{top}/{next}"), format!("{top}/{aside}"));
    // the system that starts next is on the disk first; and btrfs writes by itself only after half a minute then
    if let Err(e) = st.ops.flush(&top) {
        discard();
        return let_go(st, next, now, &format!("can't write to {dev}: {e}"));
    }
    let moved = |a: &str, b: &str, e: std::io::Error| format!("couldn't move {a} to {b}: {e}");
    let exchanged = |a: &str, b: &str, e: std::io::Error| format!("couldn't exchange {a} and {b}: {e}");
    match now {
        // The copy gets the name for the system set aside before that one does: with the copy's (`NEXT`) the next rollback would
        // delete it. Between the two steps the copy's note says what it is (`own_copy`), and so it does in an undo.
        Now::Copy => {
            if let Err(e) = st.ops.rename(&sys, &set) {
                discard();
                return let_go(st, next, now, &moved(&sys, &set, e));
            }
            if let Err(e) = st.ops.exchange(&cur, &set) {
                discard();
                let copy = if st.ops.rename(&set, &sys).is_ok() { next } else { aside };
                return let_go(st, copy, now, &exchanged(&cur, &set, e));
            }
        }
        Now::Was(_) => {
            if let Err(e) = st.ops.exchange(&cur, &sys) {
                discard();
                return let_go(st, next, now, &exchanged(&cur, &sys, e));
            }
            if let Err(e) = st.ops.rename(&sys, &set) {
                discard();
                return put_back(st, next, now, &moved(&sys, &set, e), false);
            }
        }
    }
    if let Err(e) = move_nested(&*st.ops, &set, &cur, ".snapshots") {
        discard();
        return put_back(st, aside, now, &e, false);
    }
    carry_swap(st, &set, &cur, aside);
    if let Err(e) = st.ops.flush(&top) {
        discard();
        return put_back(st, aside, now, &format!("the change couldn't be written to {dev}: {e}"), false);
    }
    Ok(())
}

/// After a step failed (WHY) once the system that starts next is @: the systems put back as they were, and the command stops.
/// The chroot is unmounted, the snapshot collection and the swap subvolume go back into BEFORE (the subvolume that was @) when
/// they had moved, the two are exchanged again, an undo's system has its own name again (`Now`), the btrfs is flushed to the disk, and
/// then a rollback's copy is deleted. /boot is as it was: the failed step left it so. A nested subvolume that cannot go back
/// does not keep the previous system from being put back (its kernel is the one on /boot): it stays where it is, with the copy
/// that holds it, and where that is is said. When the exchange itself fails, the partition keeps the @ it has, with the snapshot
/// collection in it. But a disk that takes no more writes (EROFS) has nothing of what was done since its last flush: that is all of the
/// switch when it is WRITTEN, and none of it before (`switch` begins with a flush).
fn put_back<T>(st: &mut St, before: &str, now: &Now, why: &str, written: bool) -> Res<T> {
    unmount_root(st);
    let (top, dev, finish) = (st.top.clone(), st.device.clone(), left::command(st));
    let path = |name: &str| format!("{top}/{name}");
    let own = match now {
        Now::Copy => NEXT,
        Now::Was(name) => name,
    };
    let (cur, ops) = (path("@"), &mut *st.ops);
    // what a restart finds when nothing of this gets to the disk
    let then = if written {
        "after a restart, your computer uses the system that was meant to start next, and it might not start"
    } else {
        "after a restart, the system should be as it was before"
    };
    let unwritten = |e: std::io::Error| format!("couldn't write this to {dev}, which might be failing: {e}");
    let nested = [".snapshots", SWAP].map(|name| give_back(ops, &cur, &path(before), name));
    // (an undo's system gets its name before the exchange, as `switch` gave it away after that)
    let named = matches!(now, Now::Was(_)) && before != own && ops.rename(&path(before), &path(own)).is_ok();
    let mut other = if named { own } else { before };
    if let Err(e) = ops.exchange(&cur, &path(other)) {
        // the system that starts next is @ still, and keeps what moved into it
        let ended = e.raw_os_error() == Some(libc::EROFS);
        let but = match (ended, written) {
            (false, _) => "The".to_string(),
            (true, true) => format!("The disk can't be written to anymore, and this change is on it: {then}. The"),
            (true, false) => format!("The disk can't be written to anymore, and this change isn't on it: {then}. If it isn't, the"),
        };
        // (as the disk has it)
        let named = if ended && written { before } else { other };
        let mut why = format!(
            "{why}; putting the previous system back didn't work either: couldn't exchange {cur} and {}: {e}. {but} previous system is \
             {named} on {dev}",
            path(other)
        );
        for name in [".snapshots", SWAP] {
            if let Err(e) = if ended { Ok(()) } else { give_back(ops, &path(other), &cur, name) } {
                why += &format!("; {e}, so it stays in {other}");
            }
        }
        if Loader::of(&path(other)) == Loader::SystemdBoot {
            why += ", and /boot still holds its boot files";
        }
        if let Err(e) = if ended { Ok(()) } else { ops.flush(&top) } {
            why += &format!("; {}", unwritten(e));
        }
        let why = plain(&top, &why);
        ops.note(&why);
        return die(&format!("{why} (see the recovery guide)"));
    }
    let mut left: Vec<String> = vec![];
    if other != own {
        match ops.rename(&path(other), &path(own)) {
            Ok(()) => other = own,
            Err(e) if matches!(now, Now::Was(_)) => left.push(format!("couldn't move {} back to {}: {e}", path(other), path(own))),
            Err(_) => {}
        }
    }
    for e in nested.iter().filter_map(|moved| moved.as_ref().err()) {
        left.push(format!("{e}, so it stays in {other}; '{finish}' moves it into the system"));
    }
    // A copy that still holds a nested subvolume is not deleted (btrfs would refuse), nor what is still the previous system on the disk.
    let copy = path(other);
    if let Err(e) = ops.flush(&top) {
        let named = if written { format!(" (the previous one is {before} then)") } else { String::new() };
        left.push(format!("{}. If so, {then}{named}", unwritten(e)));
    } else if matches!(now, Now::Copy) && left.is_empty() && !deleted(ops, &copy) {
        left.push(format!("the unfinished copy {other} couldn't be deleted ({})", undeleted(other)));
    }
    ops.unhold();
    let end = if left.is_empty() {
        "the system was put back as it was".into()
    } else {
        format!("the previous system was put back, but not everything worked: {}", left.join("; "))
    };
    let why = plain(&top, &format!("{why}; {end}"));
    ops.note(&why);
    die(&why)
}

/// On systemd-boot: the system that starts next, the subvolume NEXT at the top (a rollback's copy of a snapshot, or the system an
/// undo puts back, by its own name), made @ with its own boot files. First, while nothing a start reads has changed: it is mounted
/// for a chroot with its boot partition, the boot partition is locked (`lock_boot`) and has to be sound (`fat::sound`), and its
/// boot files are made beside their places (`boot_files::stage`), on the disk. When that fails or the run is stopped, nothing
/// changes (`let_go`). Then package transactions wait for the restart, saying WHAT (`Ops::hold`), and when none is at work it
/// becomes @ (`switch`; the system now becomes ASIDE), and the boot files are put in place (`Staged::commit`), so /boot changes
/// only once the subvolumes it belongs to are on the disk. When one of these fails, the previous system is put back (`put_back`;
/// NOW says what @ is then), unless /boot holds part of the new files and cannot be put back itself: the systems then stay as they
/// are and the run does its other steps (`St::unfinished`). Ok: what its boot files are made of; the lock is let go.
fn switch_boot(st: &mut St, next: &str, aside: &str, now: &Now, what: &str) -> Res<String> {
    let top = st.top.clone();
    // (it is mounted at its root for this run only: its files are named as it has them)
    let own = |st: &St, e: String| e.replace(&st.root, "");
    let not_made = |st: &mut St, e: String| {
        let kept = match now {
            Now::Was(name) => kept_files(&st.root, name, !st.root.is_empty()),
            Now::Copy => String::new(),
        };
        let why = format!("couldn't make its boot files: {}", own(st, e));
        let_go_with(st, next, now, &why, &kept)
    };
    let root = match st.ops.mount(&format!("{top}/{next}")) {
        Ok(r) => r,
        Err(e) => return not_made(st, e),
    };
    st.root = root.clone();
    if st.ops.interrupted() {
        return let_go(st, next, now, STOPPED);
    }
    match lock_boot(&*st.ops, &root) {
        Ok(l) => st.lock = Some(l),
        Err(e) if e == STOPPED => return let_go(st, next, now, STOPPED),
        Err(e) => return not_made(st, e),
    }
    say("Making its boot files (this takes a while) ...");
    // the keys are the present system's: a snapshot has none, or some from before they were changed. (Both have them until the next
    // start, `keys::tidy`. The lock keeps that away.)
    // One that an undo puts back can have newer ones: made between the rollback and the restart.
    let secure = secure(st);
    let (from, there) = (keys::find(&top), at(&format!("{top}/{next}"), keys::DIR));
    let newer = matches!(now, Now::Was(_)) && keys::whole(&there) && from.as_ref().is_some_and(|from| !keys::same_pair(from, &there));
    let carried = match from {
        Some(_) if newer => {
            say("It keeps its own Secure Boot keys, which are different from the current system's.");
            Ok(())
        }
        Some(from) => keys::carry(st.ops.keys(), &from, &format!("{top}/{next}")),
        None => Ok(()),
    };
    if let Err(e) = carried {
        return not_made(st, e);
    }
    let disk = st.ops.disk();
    let staged = {
        let ops = &*st.ops;
        // inside it: never the keys (or the lack of them) of the system this runs on
        let sign = |input: &str, out: &str| ops.sign(&root, input, out);
        fat::sound(&*disk, &root, boot::BOOT).and_then(|sound| {
            let plan = boot_files::look(&root, "", secure)?;
            // the system that is set aside, and the earlier ones that a rollback or an undo kept
            let ours = |n: &str| n == "@" || n != next && ["@broken-", "@rolled-back-"].iter().any(|kept| n.starts_with(kept));
            let (old, work) = (sh::glob(&top, ours), ops.work());
            let staged = boot_files::stage(sound, &root, &old, &plan, (&work, &sign), &boot::free_bytes, &|| ops.interrupted())?;
            Ok((staged, plan.made()))
        })
    };
    let (staged, mut made) = match staged {
        Ok((s, _)) if st.ops.interrupted() => {
            s.discard();
            return let_go(st, next, now, STOPPED);
        }
        Ok(s) => s,
        // a Ctrl+C also ends the signing (it runs in the terminal's group), whose failure is then the stop's
        Err(_) if st.ops.interrupted() => return let_go(st, next, now, STOPPED),
        Err(e) => return not_made(st, e),
    };
    let path = format!("{top}/{next}");
    st.ops.hold(&path, what);
    // (one that has begun before that does not wait)
    if st.ops.busy(&path) {
        staged.discard();
        return let_go(st, next, now, update_end::BUSY);
    }
    switch(st, next, aside, now, &|| staged.discard())?;
    match staged.commit().map_err(|(e, back)| (own(st, e), back)) {
        Ok(left) if left.is_empty() => {}
        Ok(left) => {
            let left: Vec<String> = left.iter().map(|path| path.replacen(&root, "", 1)).collect();
            made += &format!(
                ". These boot files of the previous system couldn't be deleted: {}. Delete them before you restart, because your computer \
                 might start from them",
                left.join(" and ")
            );
        }
        Err((e, true)) => return put_back(st, aside, now, &format!("couldn't put its boot files in place: {e}"), true),
        Err((e, false)) => {
            // an undo has no undo of its own
            let undo = matches!(now, Now::Copy) && st.one_way.is_none();
            let undo = if undo { "Before you restart, try 'labyrinth-rollback undo'. If that doesn't work, repair" } else { "Repair" };
            let why = format!(
                "couldn't put its boot files in place: {e}. /boot has only some of them, so the systems stay as they are. The previous \
                 one is {aside}, and the one that starts next might not start. {undo} the boot loader with labyrinth-rescue from the USB \
                 stick, which makes its boot files again (see the recovery guide)"
            );
            st.ops.note(&why);
            st.unfinished = Some(why);
        }
    }
    st.lock = None;
    Ok(made)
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

/// A restore point that was chosen for the next start and only then (boot_keeper/once.rs) taken back, at the end of a run that did not fail:
/// what starts next is what this run says. On systemd-boot (SD) that is a word to the firmware. On GRUB its entry goes, from the
/// system that is @ now (a snapshot can have been taken while it was chosen) and from the one that was set ASIDE, which an undo puts back.
/// Without the entry the number on the EFI partition starts nothing, so this does not need that one, which is not mounted on the USB stick.
/// What to say, when there was one in the system until now.
fn take_back(st: &mut St, sd: bool, aside: &str) -> Option<String> {
    let said = if sd {
        st.ops.take_back()?
    } else {
        let entries = [aside, "@"].map(|system| at(&format!("{}/{system}", st.top), once::ENTRY));
        let was = sh::exists(&entries[0]);
        let failed = entries.each_ref().map(|entry| sh::rm_f(entry).err().map(|e| format!("Couldn't remove {entry}: {e}")));
        match failed.into_iter().flatten().next() {
            // (GRUB clears the number at a start and leaves the entry, so there may have been no choice any more)
            None if was => "No restore point is set to start once anymore.".into(),
            None => return None,
            Some(why) => plain(&st.top, &format!("{why}. If a restore point was set to start once, it might still be set.")),
        }
    };
    st.ops.note(&said);
    Some(said)
}

/// Whether A and B are the same subvolume: btrfs gives each its own device number, whatever the mount it is seen through.
fn same(a: &str, b: &str) -> bool {
    use std::os::unix::fs::MetadataExt;
    matches!((fs::metadata(a), fs::metadata(b)), (Ok(x), Ok(y)) if x.dev() == y.dev() && x.ino() == y.ino())
}

/// The log of the system on the partition whose top level is at TOP, when none of the systems there is the one that runs, its root at
/// RUNNING: started from the USB stick, whose own log is gone at the restart. (An older version from the boot menu counts as well: its
/// root lies in memory. Its /var/log is that same subvolume.) None: the running system's own log is the one, or there is no @log.
fn installed_log(running: &str, top: &str) -> Option<String> {
    let logs = format!("{top}/@log");
    (!runs_beside(running, &format!("{top}/@")) && sh::is_dir(&logs)).then(|| format!("{logs}/{}", sh::base(LOG)))
}

/// MSG in the log INSTALLED (`installed_log`), with the time zone, since the stick's is seldom the system's; in OWN when there is no
/// such log or it cannot be written.
fn write_log(installed: Option<&str>, own: &str, msg: &str) {
    let line = |when: &str| format!("{} {msg}\n", sh::date(when));
    if installed.is_some_and(|log| sh::append(log, line("%Y-%m-%d %H:%M:%S %z").as_bytes()).is_ok()) {
        return;
    }
    let _ = sh::append(own, line("%Y-%m-%d %H:%M:%S").as_bytes());
}

/// The note that this computer may not start again (update_end.rs) is about the system that runs, its root at RUNNING. When that
/// is set aside (as SET_ASIDE, or by a rollback before this one, on the same btrfs) and the next one can start (WELL), the restart is
/// right now: the note, at PATH, is put away, and until then nobody writes one. When an undo puts that system back as NEXT, the note
/// is back, and LOOK looks at the system anew: Some says so, and whether it can start.
fn problem(path: &str, running: &str, next: &str, set_aside: &str, well: bool, look: &dyn Fn() -> bool) -> Option<bool> {
    let away = update_end::put_away(path);
    if same(running, next) {
        let had_one = fs::metadata(&away).is_ok_and(|m| m.len() > 0);
        let _ = if had_one { fs::rename(&away, path) } else { sh::rm_f(&away) };
        return Some(look());
    }
    if well && runs_beside(running, set_aside) {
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
        "Done, but that system might not start either. {}. Don't restart. Choose another restore point (labyrinth-rollback list){or}.",
        misses.join("; ")
    )
}

/// Whether the running system, its root at RUNNING, is one of those beside the subvolume SYSTEM. (Not on the rescue stick, nor for a
/// system on another disk.)
fn runs_beside(running: &str, system: &str) -> bool {
    let top = std::path::Path::new(system).parent().and_then(|top| fs::read_dir(top).ok());
    top.into_iter().flatten().flatten().any(|e| same(running, &e.path().to_string_lossy()))
}

/// Whether pacman is at work in the running system, its root at RUNNING, which is one of those beside the subvolume NEXT. What it
/// installs a kernel's files with writes them to the /boot that they share. (One that was killed can have left its lock.)
fn busy(running: &str, next: &str) -> bool {
    let lock = at(running, PACMAN_LOCK);
    runs_beside(running, next) && {
        first_components::let_go_of(&lock);
        sh::exists(&lock)
    }
}

/// What the mark said before `hold`, when it was there.
type Held = Option<Vec<u8>>;

/// The mark that the restart is awaited (`PENDING`, at MARK), saying WHAT, when the running system, its root at RUNNING, is one of those
/// beside the subvolume NEXT.
fn hold(mark: &str, running: &str, next: &str, what: &str) -> Option<Held> {
    if !runs_beside(running, next) {
        return None;
    }
    let before = fs::read(mark).ok();
    if let Err(e) = sh::write(mark, format!("{what}\n").as_bytes()) {
        warn(&format!("couldn't write {mark}: {e}"));
    }
    Some(before)
}

/// MARK as it was before `hold`, which gave HELD.
fn unhold(mark: &str, held: Option<Held>) {
    let Some(before) = held else { return };
    let _ = match before {
        Some(text) => sh::write(mark, &text),
        None => sh::rm_f(mark),
    };
}

/// Whether the running system, its root at RUNNING, waits for the restart: not when it is the one that starts next (NEXT: an undo
/// put it back), and then MARK goes, nor when it is none of those beside that.
fn waits(mark: &str, running: &str, next: &str) -> bool {
    if same(running, next) {
        let _ = sh::rm_f(mark);
        return false;
    }
    runs_beside(running, next)
}

/// Why nobody builds start-up images in the running system while a rollback waits for the restart, as the mark at PENDING says.
pub fn restart_first(pending: &str) -> Option<String> {
    let what = fs::read_to_string(pending).ok()?;
    let what = what.trim();
    Some(format!(
        "restart first: {what} is waiting for a restart, and startup images built now would replace the next \
                  system's"
    ))
}

/// What the end of a rollback or an undo says when the running system waits for the restart (`Ops::waits`).
const RESTART_FIRST: &str = "Restart before you install or update anything. Until then, this system and the next one share /boot.";

/// The note (`MARK`) in a rollback's copy, before that becomes @, with TEXT. Nothing needs it to start, so when that fails the run goes
/// on. An undo leaves it alone: the system that it puts back has its own one, when a rollback made that too.
fn mark(st: &mut St, text: &str) {
    let p = format!("{}/{NEXT}/{MARK}", st.top);
    if let Err(e) = sh::write(&p, text.as_bytes()) {
        // (one that came with the snapshot is about another rollback)
        let _ = sh::rm_f(&p);
        let m = format!(
            "couldn't write {NEXT}/{MARK}: {e}; 'labyrinth-rollback status' won't show this rollback, and undo will go by the dates in \
             the names"
        );
        warn(&m);
        st.ops.note(&m);
    }
}

/// Whether the subvolume NAME at TOP is what a rollback made, and not the system that this set aside, although it is called like that
/// one: its note says so. It is between two steps of `switch` and of `put_back`, and stays so when the power goes there.
fn own_copy(top: &str, name: &str) -> bool {
    let note = fs::read_to_string(format!("{top}/{name}/{MARK}")).unwrap_or_default();
    note.trim_end().ends_with(&format!("; previous system: {name}"))
}

/// The system at TOP that was set aside when @ was made, as the note in @ says. It can be gone. None when a system that was set aside has
/// the same note: it came with the snapshot, and a rollback of version 1.1.0, which wrote its own at the end, was cut short.
fn previous(top: &str) -> Option<String> {
    let of = |system: &str| fs::read_to_string(format!("{system}/{MARK}")).unwrap_or_default();
    let note = of(&format!("{top}/@"));
    if sh::glob(top, |n| n.starts_with("@broken-")).iter().any(|kept| of(kept) == note) {
        return None;
    }
    note.trim_end().rsplit_once("; previous system: ").map(|(_, name)| format!("{top}/{name}"))
}

/// The system at TOP that an undo puts back: `previous`; without that the last one by its name. (The names have the local time, and that
/// of the rescue stick is another one than the installed system's.)
fn earlier(top: &str) -> Option<String> {
    let mut kept = sh::glob(top, |n| n.starts_with("@broken-") && !own_copy(top, n));
    previous(top).filter(|name| kept.contains(name)).or_else(|| kept.pop())
}

/// What an undo that puts back LAST says before its question when that is not the system that the last rollback set aside.
fn an_older_one(top: &str, last: &str) -> Option<String> {
    let gone = previous(top).filter(|name| name != last)?;
    Some(format!("{}, which the last rollback set aside, isn't there anymore. {} is an older one.", sh::base(&gone), sh::base(last)))
}

/// What `status` says of the systems KEPT at TOP that are a rollback's copy (`own_copy`), a line for each.
fn copies(top: &str, kept: &[&str]) -> Vec<String> {
    let copies = kept.iter().filter(|name| own_copy(top, name));
    let why = "was made by a rollback that was interrupted, so undo doesn't put it back.";
    copies.map(|name| format!("{name} {why}")).collect()
}

/// The keeper, in the chroot of the system that starts next: the boot menu's older versions made to match the snapshots it now
/// holds, signed with its keys. It says what it did; when it could not run, that is said too, and the menu follows at the
/// keeper's next run (each snapshot starts one). While /boot is half changed (`St::unfinished`), on a disk that did not do what it
/// was asked, it does not run.
fn keeper_sync(st: &mut St) {
    if st.unfinished.is_some() {
        return;
    }
    let code = st.ops.keeper(&st.root);
    if code != 0 {
        let m = format!(
            "labyrinth-boot-keeper sync didn't work in the system that starts next (exit code {code}): the restore points in the boot \
             menu are updated the next time it runs"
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
            say(&format!("The system on {} isn't hibernated, so there's nothing to discard.", st.device));
            return Ok(());
        }
        Found::Unknown(why) => return die(&format!("{}; nothing was changed", hibernation::unknown(&st.device, &why))),
    };
    say(&format!("The system on {} is hibernated: {area} has an image of everything that was open.", st.device));
    say("If you discard that image, everything that wasn't saved is lost, and your computer starts normally next time, as after");
    say("a power cut. Only the swap signature is written back. Nothing else is changed.");
    if st.dry {
        say("Dry run: nothing was changed.");
        return Ok(());
    }
    confirm(st, "You can't undo this.")?;
    match hibernation::discard(&st.device) {
        Ok(area) => {
            st.ops.note(&format!("discarded the hibernated system's image in {area} on {}", st.device));
            say("Done. The image was discarded.");
            Ok(())
        }
        Err(e) => die(&format!("couldn't discard the image: {e}")),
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
/// that names only them will do: pacman takes one too, and labyrinth-snapshot cuts the line). None: the cut hides it. It keeps 72
/// characters, and yay writes its options in any order, `--ignore NAME` for each package that is held back, so "-u" can lie behind
/// them.
pub(crate) fn updates_all(command: &str) -> Option<bool> {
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
            Before::Update => format!("Restore point {n} is the newest one marked as made before a full update."),
            Before::PerhapsUpdate => format!(
                "Restore point {n} might be from before the last full update, but its description is cut off before it says so. Check its \
                 date. To see the others: labyrinth-rollback list"
            ),
            Before::Change => format!(
                "No restore point is marked as made before a full update. Restore point {n} is the newest one made right before \
                 packages were changed."
            ),
        }
    }
}

/// The snapshot in a collection to go back to for the last update, and what it is from before. labyrinth-snapshot,
/// a pacman hook, takes one of the kind "pre" before every package transaction and describes it with pacman's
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
    let snapshots = format!("{}/@/.snapshots", st.top);
    let found = last_pre(&snapshots);
    let missing = missing(&format!("{}/@", st.top), found.as_ref());
    let device = if st.ops.runs_beside(&format!("{}/@", st.top)) { String::new() } else { format!("--device {} ", st.device) };
    let Some((n, before)) = found else {
        let why = missing.map(|m| m.0).unwrap_or_else(|| "no restore point from before an update".into());
        return die(&format!("{why} on {} (see: labyrinth-rollback list){}", st.device, left::elsewhere(st)));
    };
    let of = when(&format!("{snapshots}/{n}/info.xml"));
    unmount_top(st);
    if let Some((missing, after)) = missing {
        let what = if after { "but that update stays" } else { "which also undoes everything that changed since then" };
        let missing = format!("{missing}. You can go back to restore point {n} from {of}, {what}");
        // (nobody is asked then, and what was asked for is not what would be done)
        if st.yes && !st.dry {
            return die(&format!("{missing}. To do that: labyrinth-rollback {device}{n} --yes"));
        }
        warn(&format!("{missing}."));
    }
    say(&before.words(&n));
    Ok(n)
}

/// Said when the last update of the system at ROOT has no snapshot from before it, and whether the one FOUND is from after that update: an
/// app's, or one of an update that was stopped before it changed anything, or that this system has not had since a rollback.
fn missing(root: &str, found: Option<&(String, Before)>) -> Option<(String, bool)> {
    let update = snapshot::without(root)?;
    let after = |n: &str| !update.is_empty() && xml(&format!("{root}/.snapshots/{n}/info.xml"), "date") > update;
    let of = local_time(&update).map(|of| format!(" ({of})")).unwrap_or_default();
    Some((format!("there's no restore point from before the last full update{of}"), found.is_some_and(|(n, _)| after(n))))
}

fn list(st: &mut St) -> Res<()> {
    mount_top(st, "ro")?;
    listed(st)
}

/// `list` once the partition is mounted.
fn listed(st: &St) -> Res<()> {
    let dir = format!("{}/@/.snapshots", st.top);
    // (a copy of a snapshot has an empty folder there)
    let elsewhere = left::elsewhere(st);
    if !sh::is_dir(&dir) || !elsewhere.is_empty() {
        return die(&format!("no restore points on {}{elsewhere}", st.device));
    }
    let line = |number: &str, date: &str, kind: &str, what: &str| {
        say(&format!("{} {} {} {what}", sh::pad(number, 6), sh::pad(date, 17), sh::pad(kind, 8)));
    };
    line("Number", "Date", "Kind", "Description");
    for f in numbers(&dir) {
        let info = format!("{dir}/{f}/info.xml");
        line(&f, &when(&info), &xml(&info, "type"), &xml(&info, "description"));
    }
    Ok(())
}

/// What the status says of a rollback or an undo that ended between the systems and their boot files (`boot_files::of_another_system`).
const OTHER_KERNELS: &str = "The boot menu has no image for a kernel of this system (@), because a rollback or an undo was interrupted \
                             before the boot files were changed. Before you restart, roll back again or undo it (labyrinth-rollback \
                             undo). That makes the boot files again.\n";

/// It, when that is so for the system (@) that starts next, seen from the system at RUNNING, and else nothing. From the stick nobody
/// knows: /boot is not mounted there. Where @ is the system that runs, no rollback waits for the restart: the update of a kernel was cut
/// short or has failed then, and labyrinth-update-look says what helps.
fn other_kernels(st: &St, running: &str) -> &'static str {
    let system = format!("{}/@", st.top);
    if st.ops.runs_beside(&system) && !same(&at(running, "/"), &system) && boot_files::of_another_system(running, &system) {
        OTHER_KERNELS
    } else {
        ""
    }
}

fn status(st: &mut St) -> Res<()> {
    mount_top(st, "ro")?;
    say(&format!("Partition: {}", st.device));
    let mark = format!("{}/@/{MARK}", st.top);
    if sh::is_file(&mark) {
        say(&format!("The system (@) was made by a rollback: {}", sh::cat(&mark).unwrap_or_default()));
    } else {
        say("The system (@) hasn't been rolled back.");
    }
    let mut kept: Vec<String> = sh::glob(&st.top, |n| n.starts_with("@broken-"));
    kept.extend(sh::glob(&st.top, |n| n.starts_with("@rolled-back-")));
    let kept: Vec<&str> = kept.iter().filter(|k| sh::exists(k)).map(|k| sh::base(k)).collect();
    if kept.is_empty() {
        say("No earlier systems are kept.");
    } else {
        say(&format!("Earlier systems that are kept (delete them when you're sure; see the recovery guide): {}", kept.join(" ")));
    }
    for line in copies(&st.top, &kept) {
        say(&line);
    }
    // what could not move into @ stays in a kept system, or in the copy of a rollback that failed
    let _ = write!(std::io::stdout(), "{}{}", other_kernels(st, ""), left::behind(st));
    Ok(())
}

/// The lines, as fields, by which the fstab of the system at ROOT mounts something on a folder but / for which IS says yes. Err: why it
/// cannot be read.
fn mounts(root: &str, is: impl Fn(&Path) -> bool) -> Result<Vec<Vec<String>>, String> {
    let fstab = boot::fstab(root)?;
    Ok(boot::fstab_fields(&fstab).filter(|f| Path::new(&f[1]) != Path::new("/") && is(Path::new(&f[1]))).collect())
}

/// The folder of a line of fstab, for a message.
fn folder(line: &[String]) -> String {
    line[1].trim_end_matches('/').to_string()
}

/// The lines by which the system at ROOT mounts something on the folder of pacman's database or on one above it.
fn over_packages(root: &str) -> Result<Vec<Vec<String>>, String> {
    mounts(root, |dir| Path::new(update_end::LOCAL).starts_with(dir))
}

/// The same by a unit of the administrator's own (systemd.mount(5)) and not by fstab: that folder. (One that leads to /dev/null is off.)
pub fn packages_unit(root: &str) -> Option<String> {
    let units =
        [("/var", "var"), ("/var/lib", "var-lib"), ("/var/lib/pacman", "var-lib-pacman"), (update_end::LOCAL, "var-lib-pacman-local")];
    let on = |name: &str| {
        let unit = at(root, &format!("/etc/systemd/system/{name}.mount"));
        fs::symlink_metadata(&unit).is_ok() && fs::read_link(&unit).ok().as_deref() != Some(Path::new("/dev/null"))
    };
    units.into_iter().find(|(_, name)| on(name)).map(|(dir, _)| dir.to_string())
}

/// Where pacman's database of the system at ROOT is not in the system itself, since that mounts something on its folder or on one above
/// it: that mount point. A snapshot has none from its time then.
pub fn packages_apart(root: &str) -> Result<Option<String>, String> {
    Ok(over_packages(root)?.first().map(|line| folder(line)).or_else(|| packages_unit(root)))
}

/// The same for the system at ROOT with all of it mounted there, where a folder that is a subvolume of its own shows too: no snapshot of
/// the system has that one.
pub fn packages_outside(root: &str) -> Result<Option<String>, String> {
    let device = |dir: &str| fs::metadata(at(root, dir)).map(|m| m.dev()).ok();
    let own = || {
        let dir = ["/var", "/var/lib", "/var/lib/pacman", update_end::LOCAL]
            .into_iter()
            .find(|dir| device(dir).is_some_and(|d| Some(d) != device("/")));
        dir.map(str::to_string)
    };
    Ok(packages_apart(root)?.or_else(own))
}

/// Whether the system at ROOT has pacman's database in itself, with packages in it: a folder that is a subvolume of its own leaves an empty
/// one in a snapshot. A link is followed as that system follows it, and not into the one that runs.
fn has_packages(root: &str) -> bool {
    let device = |dir: &str| fs::metadata(dir).map(|m| m.dev()).ok();
    let found = hibernation::place(root, update_end::LOCAL);
    found.is_ok_and(|dir| device(&dir) == device(&at(root, "/")) && update_end::holds_packages(&dir))
}

/// Why snapshot N, at SNAP, is not rolled back to, since the system in it would run with a package database that is not its own; None when it
/// has one. CUR is the present system.
fn no_packages(n: &str, snap: &str, cur: &str) -> Option<String> {
    let why = match packages_apart(snap) {
        Err(why) => return Some(format!("can't tell whether restore point {n} has its package database: its {why}; nothing was changed")),
        Ok(Some(dir)) => format!("has no package database from its time: it mounts {dir} from elsewhere"),
        Ok(None) if !has_packages(snap) => "has no package database".to_string(),
        Ok(None) => return None,
    };
    let newer = match packages_outside(cur) {
        Ok(None) if has_packages(cur) => "A newer restore point might have one (labyrinth-rollback list). ",
        _ => "",
    };
    Some(format!(
        "restore point {n} {why}. The older system would use a database that isn't its own, and so would its next update; nothing was \
         changed. {newer}Instead, you can go back to single older packages from /var/cache/pacman/pkg, or repair the system in the \
         rescue's shell (docs/RESCUE.md, steps 5 and 6)"
    ))
}

/// What does not go back in /opt when the system at SNAP, called NAME, mounts something there: a line for the question.
fn opt_stays(name: &str, snap: &str) -> Option<String> {
    let dirs = mounts(snap, |dir| dir.starts_with("/opt")).ok().filter(|dirs| !dirs.is_empty())?;
    let dirs: Vec<String> = dirs.iter().map(|line| folder(line)).collect();
    let dirs = in_words(&dirs.iter().map(String::as_str).collect::<Vec<_>>());
    Some(format!(
        "What {name} has in {dirs} is mounted from elsewhere, so it stays as it is now. If an app there doesn't run afterwards, install \
         it again: pacman -S --overwrite '/opt/*' PACKAGE"
    ))
}

/// What an undo leaves as it is when the system at LAST, which it puts back, and the present one, CUR, have the same package database from
/// elsewhere: a line for the question.
fn database_stays(last: &str, cur: &str) -> Option<String> {
    // what is mounted where, and which subvolume of it
    let one = |line: Vec<String>| {
        let of = line.get(3).and_then(|o| o.split(',').find(|o| o.starts_with("subvol"))).unwrap_or_default().replace("=/", "=");
        (line[0].clone(), folder(&line), of)
    };
    let [theirs, ours] = [last, cur].map(|root| over_packages(root).unwrap_or_default().into_iter().map(one).collect::<Vec<_>>());
    let (_, dir, _) = theirs.first().filter(|_| theirs == ours)?;
    Some(format!(
        "Both systems use the same package database, because {dir} is mounted from elsewhere. Anything you installed, updated, or removed \
         since the rollback has to be done again."
    ))
}

fn rollback(st: &mut St) -> Res<()> {
    let n = st.arg.clone();
    mount_to_change(st)?;
    let top = st.top.clone();
    let info = format!("{top}/@/.snapshots/{n}/info.xml");
    let snap = format!("{top}/@/.snapshots/{n}/snapshot");
    if !st.ops.is_subvol(&snap) {
        return die(&format!("restore point {n} doesn't exist on {} (see: labyrinth-rollback list){}", st.device, left::elsewhere(st)));
    }
    if let Some(why) = no_packages(&n, &snap, &format!("{top}/@")) {
        return die(&why);
    }
    let desc = xml(&info, "description");
    let date = when(&info);
    let kept = format!("@broken-{}", sh::date("%Y-%m-%d-%H%M%S"));
    if sh::exists(&format!("{top}/{kept}")) {
        return die(&format!("{kept} already exists"));
    }
    let sd = through_boot(&format!("{top}/@"), &snap);
    let fourth = if sd {
        let others = ". Try another restore point (labyrinth-rollback list)";
        let plan = checked(st, &snap, &format!("restore point {n}"), others)?;
        st.one_way = one_way(st);
        let free = boot::free_bytes(boot::BOOT).filter(|_| st.ops.runs_beside(&format!("{top}/@")));
        Some(format!("  4. its {}", boot_step(&plan, &snap, free)))
    } else {
        grub_differs(&format!("{top}/@"), &snap).then(|| GRUB_STEP.to_string())
    };
    let swap = st.ops.is_subvol(&format!("{top}/@/{SWAP}"));
    let or = |s: &str, d: &str| if s.is_empty() { d.to_string() } else { s.to_string() };
    say(&format!(
        "Roll the system on {} back to restore point {n} ({}, {}):",
        st.device,
        or(&date, "unknown date"),
        or(&desc, "no description")
    ));
    for step in plan(&n, &kept, swap, fourth) {
        say(&step);
    }
    say(&format!("Your home folder, /var/cache, and /var/log stay as they are. {}", way_back(st.one_way.as_deref())));
    if let Some(line) = opt_stays(&format!("restore point {n}"), &snap) {
        say(&line);
    }
    for miss in st.ops.misses(&snap, &top) {
        say(&format!("This restore point might not start. {miss}. Try an older one: labyrinth-rollback list"));
    }
    if st.dry {
        say("Dry run: nothing was changed.");
        return Ok(());
    }
    confirm(st, "It takes effect when you restart.")?;
    for line in
        roll_to_the_end(st, &n, &format!("restore point {n} ({}, {})", or(&date, "unknown date"), or(&desc, "no description")), &kept, sd)?
    {
        say(&line);
    }
    Ok(())
}

/// A rollback to snapshot N (FROM: with its date and description) once it is confirmed, the system now set aside as KEPT: the
/// switch (`roll`), then the keeper. Ok: what to say at the end. Err also when /boot was left half changed (`St::unfinished`), once
/// that is done.
fn roll_to_the_end(st: &mut St, n: &str, from: &str, kept: &str, sd: bool) -> Res<Vec<String>> {
    let top = st.top.clone();
    st.ops.note(&format!("rollback to {from} on {}; the previous system is kept as {kept}", st.device));
    let files = roll(st, n, from, kept, sd)?;
    let misses = st.ops.misses(&format!("{top}/@"), &top);
    let well = st.unfinished.is_none() && misses.is_empty();
    st.ops.problem(&format!("{top}/@"), &format!("{top}/{kept}"), well);
    let wait = sd && {
        keeper_sync(st);
        st.ops.waits(&format!("{top}/@"))
    };
    let chosen = if st.unfinished.is_none() { take_back(st, sd, kept) } else { None };
    unsafe { libc::sync() };
    swap_follows(st, false);
    if let Some(why) = st.unfinished.take() {
        return die(&why);
    }
    st.ops.note(&format!("rollback to restore point {n} done"));
    let mut done = vec![if well {
        format!("Done. Restart to go back to restore point {n}.")
    } else {
        beware(&misses, if st.one_way.is_none() { ", or undo this: labyrinth-rollback undo" } else { "" })
    }];
    done.extend(chosen);
    done.extend(files.map(|made| format!("Its boot files are in place, {made}.")));
    if wait && well {
        done.push(RESTART_FIRST.into());
    }
    let [stays, own] = [kept, "@"].map(|system| st.ops.is_subvol(&format!("{top}/{system}/{SWAP}")));
    done.push(deletable(kept, stays && !own, st.one_way.is_none()));
    Ok(done)
}

/// A rollback to snapshot N (FROM) once it is confirmed, the system now set aside as KEPT: the copy is made as `NEXT`, pacman's lock
/// goes from it (`unlock_pacman`) and it gets its note (`mark`), then it becomes @ with the boot files it needs, on systemd-boot (SD:
/// `switch_boot`) or on GRUB (`switch_grub`). Ok: on systemd-boot, what the boot files are made of.
fn roll(st: &mut St, n: &str, from: &str, kept: &str, sd: bool) -> Res<Option<String>> {
    let (cur, next) = (format!("{}/@", st.top), format!("{}/{NEXT}", st.top));
    if st.ops.is_subvol(&next) {
        // a run cut short (a power cut) before its copy became @: the system was not changed then
        if !deleted(&mut *st.ops, &next) {
            return die(&format!("couldn't delete {NEXT}, the unfinished copy of an earlier rollback; nothing was changed"));
        }
        st.ops.note(&format!("deleted {NEXT}, the unfinished copy of an earlier rollback"));
    }
    if sh::exists(&next) {
        return die(&format!("{NEXT} is in the way and isn't a subvolume; nothing was changed"));
    }
    if !copied(&mut *st.ops, &format!("{cur}/.snapshots/{n}/snapshot"), &next) {
        st.ops.note(&format!("copying restore point {n} failed; nothing was changed"));
        return die(&format!("couldn't copy restore point {n}; nothing was changed"));
    }
    if let Err(e) = unlock_pacman(&next) {
        return let_go(st, NEXT, &Now::Copy, &e);
    }
    let at_now = sh::date("%Y-%m-%d %H:%M:%S");
    mark(st, &format!("from {from} at {at_now}; previous system: {kept}\n"));
    if sd {
        let what = format!("the rollback to restore point {n} on {} at {at_now}", st.device);
        return switch_boot(st, NEXT, kept, &Now::Copy, &what).map(Some);
    }
    switch_grub(st, NEXT, kept, &Now::Copy).map(|()| None)
}

fn undo(st: &mut St) -> Res<()> {
    mount_to_change(st)?;
    let top = st.top.clone();
    let Some(last) = earlier(&top) else {
        let copies = !sh::glob(&top, |n| n.starts_with("@broken-")).is_empty();
        let why = if copies { "see: labyrinth-rollback status" } else { "no @broken-*" };
        return die(&format!("there's no earlier system to put back ({why})"));
    };
    let aside = format!("@rolled-back-{}", sh::date("%Y-%m-%d-%H%M%S"));
    let name = sh::base(&last).to_string();
    let sd = through_boot(&format!("{top}/@"), &last);
    let boot_line = if sd {
        let here = st.ops.runs_beside(&last);
        let plan = checked(st, &last, &name, &kept_files("", &name, here))?;
        Some(format!("Its {}.", boot_step(&plan, &last, boot::free_bytes(boot::BOOT).filter(|_| here))))
    } else {
        None
    };
    // (`carry_swap`)
    let swap = st.ops.is_subvol(&format!("{top}/@/{SWAP}")) && !st.ops.is_subvol(&format!("{last}/{SWAP}"));
    if let Some(l) = an_older_one(&top, &last) {
        say(&l);
    }
    say(&format!("Put back {name} as the system on {}; the current one is kept as {aside}.", st.device));
    say(&format!("The {} back into {name}.", carried(swap)));
    if let Some(l) = &boot_line {
        say(l);
    }
    if let Some(line) = database_stays(&last, &format!("{top}/@")) {
        say(&line);
    }
    if let Ok(Some(dir)) = packages_apart(&last) {
        say(&format!("Can't check whether {name} has everything it needs to start: its package database is on {dir}, which isn't in it."));
    }
    if let Some(line) = opt_stays(&name, &last) {
        say(&line);
    }
    for miss in st.ops.misses(&last, &top) {
        say(&format!("{name} might not start. {miss}. A restore point might be better: labyrinth-rollback list"));
    }
    if st.dry {
        say("Dry run: nothing was changed.");
        return Ok(());
    }
    if sh::exists(&format!("{top}/{aside}")) {
        return die(&format!("{aside} already exists"));
    }
    confirm(st, "It takes effect when you restart.")?;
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
    let misses = st.ops.misses(&format!("{top}/@"), &top);
    let well = st.unfinished.is_none() && misses.is_empty();
    let runs = st.ops.problem(&format!("{top}/@"), &format!("{top}/{aside}"), well);
    let wait = sd && {
        keeper_sync(st);
        st.ops.waits(&format!("{top}/@"))
    };
    let chosen = if st.unfinished.is_none() { take_back(st, sd, aside) } else { None };
    unsafe { libc::sync() };
    swap_follows(st, runs.is_some());
    if let Some(why) = st.unfinished.take() {
        return die(&why);
    }
    st.ops.note("undo done");
    let first = match runs {
        None if !well => beware(&misses, ""),
        None => "Done. Restart to go back to the system that was set aside.".to_string(),
        Some(true) => "Done. You're already using that system, so you don't need to restart.".into(),
        Some(false) => {
            format!("Done. You're already using that system. Don't restart until it's fixed. To fix it: {}", update_end::command())
        }
    };
    let mut done = vec![first];
    done.extend(chosen);
    done.extend(files.map(|made| format!("Its boot files are in place, {made}.")));
    if wait && well {
        done.push(RESTART_FIRST.into());
    }
    Ok(done)
}

/// An undo once it is confirmed: the system set aside as NAME becomes @ again, the current one is set aside as ASIDE, on
/// systemd-boot (SD: `switch_boot`, with NAME's boot files made while it still has its name) or on GRUB (`switch_grub`). Ok: on
/// systemd-boot, what its boot files are made of.
fn put_last(st: &mut St, name: &str, aside: &str, sd: bool) -> Res<Option<String>> {
    let was = Now::Was(name.to_string());
    if sd {
        let what = format!("the undo on {} at {} (puts back {name})", st.device, sh::date("%Y-%m-%d %H:%M:%S"));
        return switch_boot(st, name, aside, &was, &what).map(Some);
    }
    switch_grub(st, name, aside, &was).map(|()| None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// LAB-273: with /var on a partition of its own the older system would get today's package database. The system as Labyrinth installs
    /// it has /var/cache and /var/log apart only.
    #[test]
    fn a_package_database_that_is_not_in_the_snapshots() {
        let t = crate::testutil::TempDir::new();
        fs::create_dir_all(t.p("etc")).unwrap();
        let fstab = |lines: &str| format!("UUID=r / btrfs subvol=/@ 0 0\nUUID=r /var/cache btrfs subvol=/@cache 0 0\n{lines}\n");
        let apart = |lines: &str| {
            fs::write(t.p("etc/fstab"), fstab(lines)).unwrap();
            packages_apart(&t.p("")).unwrap()
        };
        for (line, dir) in [
            ("/dev/mapper/labyrinth-var /var ext4 noatime 0 2", "/var"),
            ("UUID=v /var/ btrfs subvol=@var 0 0", "/var"),
            ("UUID=v /var/lib ext4 noauto,x-systemd.automount 0 2", "/var/lib"),
            ("UUID=v /var/lib/pacman/ ext4 defaults 0 2", "/var/lib/pacman"),
            ("UUID=v /var/lib/pacman/local ext4 defaults 0 2", "/var/lib/pacman/local"),
            ("UUID=v //var ext4 defaults 0 2", "//var"),
            ("UUID=v /./var/ ext4 defaults 0 2", "/./var"),
        ] {
            assert_eq!(apart(line).as_deref(), Some(dir), "{line}");
        }
        for line in [
            "",
            "#UUID=v /var ext4 defaults 0 2",
            "UUID=r /var/log btrfs subvol=/@log 0 0",
            "UUID=d /var/lib/docker ext4 defaults 0 2",
            "UUID=h /home ext4 defaults 0 2",
            "tmpfs /var/lib/pacman/sync tmpfs defaults 0 0",
            "UUID=v /variable ext4 defaults 0 2",
            "UUID=s none swap defaults 0 0",
            "UUID=r // btrfs subvol=/@ 0 0",
        ] {
            assert_eq!(apart(line), None, "{line}");
        }
        assert_eq!(packages_apart(&t.p("none")), Ok(None));
        // a comment in another encoding hides nothing, and what cannot be read is not taken for an empty one
        let latin = [b"# f\xfcr /var\n", fstab("UUID=v /var ext4 defaults 0 2\n/swap/swapfile none swap defaults 0 0").as_bytes()].concat();
        fs::write(t.p("etc/fstab"), latin).unwrap();
        assert_eq!(packages_apart(&t.p("")).unwrap().as_deref(), Some("/var"));
        assert_eq!(super::left::swap_files(&t.p("")).unwrap(), ["/swap/swapfile"]);
        fs::remove_file(t.p("etc/fstab")).unwrap();
        fs::create_dir(t.p("etc/fstab")).unwrap();
        let said = super::left::stays(SWAP, "@old", &t.p(""), "finish");
        assert!(
            said.contains("Can't tell whether it's turned on") && said.contains("can't be read (") && !said.contains("doesn't name it"),
            "{said}"
        );
        assert!(packages_apart(&t.p("")).unwrap_err().contains("can't be read"));
        assert!(no_packages("3", &t.p(""), &t.p("none"))
            .unwrap()
            .starts_with("can't tell whether restore point 3 has its package database"));
    }

    /// What the snapshot itself has counts as well as its fstab, and the words speak of the snapshot.
    #[test]
    fn a_snapshot_without_packages_is_not_rolled_back_to() {
        let t = crate::testutil::TempDir::new();
        let (snap, cur, local) = (t.p("snap"), t.p("cur"), &update_end::LOCAL[1..]);
        fs::create_dir_all(t.p("none/etc")).unwrap();
        let package = |root: &str| fs::create_dir_all(format!("{root}/{local}/pacman-7.1.0-1")).unwrap();
        let why = || no_packages("3", &snap, &cur).unwrap_or_default();
        package(&cur);
        for dir in ["", "var", "var/lib/pacman", local] {
            fs::create_dir_all(format!("{snap}/{dir}")).unwrap();
            assert!(why().starts_with("restore point 3 has no package database. "), "{dir}: {}", why());
        }
        fs::write(format!("{snap}/{local}/ALPM_DB_VERSION"), "9\n").unwrap();
        assert!(why().contains("A newer restore point might have one") && why().contains("/var/cache/pacman/pkg"), "{}", why());
        package(&snap);
        assert_eq!(why(), "");
        // a link is followed inside the snapshot: one into the system that runs leads to nothing there
        for dir in ["var", "var/lib", "var/lib/pacman", local] {
            let (path, moved) = (format!("{snap}/{dir}"), t.p("moved"));
            fs::rename(&path, &moved).unwrap();
            std::os::unix::fs::symlink(&moved, &path).unwrap();
            assert!(why().starts_with("restore point 3 has no package database. "), "{dir}");
            fs::remove_file(&path).unwrap();
            let inside = format!("{snap}/kept");
            fs::rename(&moved, &inside).unwrap();
            for to in ["/kept".to_string(), format!("{}kept", "../".repeat(dir.matches('/').count()))] {
                std::os::unix::fs::symlink(&to, &path).unwrap();
                assert_eq!(why(), "", "{dir} -> {to}");
                fs::remove_file(&path).unwrap();
            }
            fs::rename(&inside, &path).unwrap();
        }
        // a unit mounts it as a line of fstab does, unless it is switched off; what was there before lies below it
        let units = format!("{snap}/etc/systemd/system");
        fs::create_dir_all(&units).unwrap();
        for (unit, dir) in
            [("var", "/var"), ("var-lib", "/var/lib"), ("var-lib-pacman", "/var/lib/pacman"), ("var-lib-pacman-local", update_end::LOCAL)]
        {
            let unit = format!("{units}/{unit}.mount");
            fs::write(&unit, "[Mount]\n").unwrap();
            assert!(why().contains(&format!("from its time: it mounts {dir} from elsewhere. ")), "{}", why());
            fs::remove_file(&unit).unwrap();
            std::os::unix::fs::symlink("/dev/null", &unit).unwrap();
            assert_eq!(why(), "", "{unit} is off");
            fs::remove_file(&unit).unwrap();
        }
        fs::write(format!("{units}/var-lib-docker.mount"), "[Mount]\n").unwrap();
        assert_eq!(why(), "", "another folder");
        // the system is like that as well: no newer snapshot is better
        for root in [&snap, &cur] {
            fs::create_dir_all(format!("{root}/etc")).unwrap();
            fs::write(
                format!("{root}/etc/fstab"),
                "UUID=r /var btrfs subvol=/@var 0 0\nUUID=o /opt/games/ ext4 defaults 0 2\nUUID=p /opt/tools ext4 defaults 0 2\n",
            )
            .unwrap();
        }
        assert!(why().starts_with("restore point 3 has no package database from its time: it mounts /var from elsewhere. "));
        assert!(!why().contains("newer"), "{}", why());
        assert!(database_stays(&snap, &cur).unwrap().contains("because /var is mounted from elsewhere"));
        assert_eq!([database_stays(&snap, &t.p("none")), database_stays(&t.p("none"), &cur)], [None, None], "one has it in itself");
        // the same one only when it is the same place on the same partition, however the line is written
        for (line, same) in [
            ("UUID=r /var/ btrfs noatime,subvol=@var 0 0", true),
            ("UUID=w /var btrfs subvol=/@var 0 0", false),
            ("UUID=r /var btrfs subvol=/@var2 0 0", false),
            ("UUID=r /var/lib btrfs subvol=/@var 0 0", false),
            ("UUID=r /var btrfs subvol=/@var 0 0\nUUID=p /var/lib/pacman ext4 defaults 0 2", false),
        ] {
            fs::write(format!("{}/etc/fstab", t.p("none")), line).unwrap();
            assert_eq!(database_stays(&snap, &t.p("none")).is_some(), same, "{line}");
        }
        assert!(opt_stays("restore point 3", &snap)
            .unwrap()
            .starts_with("What restore point 3 has in /opt/games and /opt/tools is mounted from elsewhere"));
        fs::write(format!("{snap}/etc/fstab"), "UUID=o /optional ext4 defaults 0 2\n").unwrap();
        assert_eq!(opt_stays("restore point 3", &snap), None);
        // in the rescue a folder on another device counts as well, a nested subvolume for one; the snapshot has it empty
        assert_eq!(packages_outside(&snap), Ok(None));
        fs::remove_dir_all(format!("{snap}/var/lib/pacman")).unwrap();
        std::os::unix::fs::symlink("/proc", format!("{snap}/var/lib/pacman")).unwrap();
        assert_eq!((packages_outside(&snap).unwrap().as_deref(), packages_apart(&snap)), (Some("/var/lib/pacman"), Ok(None)));
    }

    /// A copy of the system's disk has its UUID, and udev's link may lead there: the mounted one counts.
    #[test]
    fn a_copy_of_the_disk_is_not_taken_for_it() {
        let of = |node: &str, names: &[&str]| mounted(node, &mut names.iter().map(|n| n.to_string()).collect::<Vec<_>>());
        assert_eq!(of("/dev/sdb2", &["sda2"]).as_deref(), Some("/dev/sda2"));
        assert_eq!(of("/dev/sda2", &["sda2"]).as_deref(), Some("/dev/sda2"));
        assert_eq!(of("/dev/dm-0", &["dm-0"]).as_deref(), Some("/dev/dm-0"));
        // one btrfs on several devices
        assert_eq!(of("/dev/sdc1", &["sdb1", "sdc1"]).as_deref(), Some("/dev/sdc1"));
        assert_eq!(of("/dev/sdd1", &["sdc1", "sdb1"]).as_deref(), Some("/dev/sdb1"));
        assert_eq!(of("/dev/sda2", &[]), None);
    }

    /// LAB-269: in an older version / is an overlay. With a btrfs /home of its own on another disk its partition was taken for the
    /// system's; the kernel's command line names the right one, whichever others have snapshots (another system on this computer, say).
    #[test]
    fn an_older_version_is_on_the_disk_its_kernel_was_started_with() {
        let older = "rootflags=subvol=@/.snapshots/7/snapshot ro systemd.volatile=overlay noresume";
        let named = |v: &str| match v {
            "/dev/mapper/labyrinth-root" => Some("/dev/mapper/labyrinth-root".to_string()),
            "/dev/disk/by-uuid/1" => Some("/dev/sda2".into()),
            _ => None,
        };
        let both = || vec!["/dev/sda2".to_string(), "/dev/sdb2".into()];
        let of = |line: &str, scan: fn() -> Vec<String>| which_device(None, line, named, scan);
        assert_eq!(of(&format!("quiet root=UUID=1 {older}"), both).as_deref(), Ok("/dev/sda2"));
        assert_eq!(of(&format!("root=/dev/mapper/labyrinth-root {older}"), both).as_deref(), Ok("/dev/mapper/labyrinth-root"));
        // the system as it always runs: / itself says it
        assert_eq!(which_device(Some("/dev/sdb2".into()), "root=UUID=1", named, both).as_deref(), Ok("/dev/sdb2"));
        // the stick, whose command line names no root, and a name that no btrfs has: the only one there is, or it refuses
        for line in ["archisobasedir=arch archisosearchuuid=2026-12-25", &format!("root=UUID=9 {older}")] {
            assert_eq!(of(line, || vec!["/dev/sda2".into()]).as_deref(), Ok("/dev/sda2"));
            let said = "found 2 btrfs partitions with restore points (/dev/sda2 /dev/sdb2); name the right one with --device";
            assert_eq!(of(line, both), Err(said.into()));
            assert_eq!(
                of(line, Vec::new),
                Err("found 0 btrfs partitions with restore points (none); name the right one with --device".into())
            );
        }
    }

    mod left;
    mod swap;

    #[test]
    fn what_is_signed_is_made_where_the_chroot_sees_it() {
        let real = Real { root: "/run/labyrinth-rollback-root.1".into(), ..Real::default() };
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

    #[test]
    fn an_update_that_has_no_snapshot_is_named() {
        let t = crate::testutil::TempDir::new();
        let root = t.p("");
        let record = |text: &str| {
            fs::create_dir_all(t.p("var/lib/labyrinth")).unwrap();
            fs::write(at(&root, snapshot::RECORD), text).unwrap();
        };
        fs::create_dir_all(t.p(".snapshots/7")).unwrap();
        fs::write(t.p(".snapshots/7/info.xml"), "<snapshot>\n  <date>2026-12-20 18:00:01</date>\n</snapshot>\n").unwrap();
        let of = |before: Before| missing(&root, Some(&("7".into(), before)));
        assert_eq!(of(Before::Update), None);
        record("{\"date\":\"2026-12-28 18:00:01\"}\n");
        let day = local_time("2026-12-28 18:00:01").unwrap();
        let said = format!("there's no restore point from before the last full update ({day})");
        // going back that far undoes more than was asked for
        for before in [Before::Update, Before::PerhapsUpdate, Before::Change] {
            assert_eq!(of(before), Some((said.clone(), false)), "{before:?}");
        }
        assert_eq!(missing(&root, None), Some((said, false)));
        // one from after it: the update stays
        record("{\"date\":\"2026-12-19 18:00:01\"}\n");
        for before in [Before::Update, Before::PerhapsUpdate, Before::Change] {
            assert!(of(before).unwrap().1, "{before:?}");
        }
        for text in ["", "{\"date\":\"\"}\n"] {
            record(text);
            let said = Some(("there's no restore point from before the last full update".to_string(), false));
            assert_eq!([missing(&root, None), of(Before::Update)], [said.clone(), said], "{text}");
        }
    }

    /// What it says is about what the snapshots say, so it holds also when an update left none, or one that does not tell.
    #[test]
    fn the_words_for_the_last_update_claim_no_more_than_the_snapshots_say() {
        assert_eq!(Before::Update.words("7"), "Restore point 7 is the newest one marked as made before a full update.");
        let perhaps = Before::PerhapsUpdate.words("9");
        assert!(perhaps.starts_with("Restore point 9 might be from before the last full update, but "), "{perhaps}");
        assert!(perhaps.contains("cut off") && perhaps.contains("labyrinth-rollback list"), "{perhaps}");
        let none = "No restore point is marked as made before a full update. Restore point 2 is the newest one made right before \
                    packages were changed.";
        assert_eq!(Before::Change.words("2"), none);
    }

    #[test]
    fn an_update_of_the_whole_system_by_its_command_line() {
        // labyrinth-snapshot cuts the line to 72 characters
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
                "  2. a writable copy of restore point 7 becomes the system",
                "  3. the restore points move into it",
            ]
        );
        let p = plan("7", "@broken-X", true, Some(GRUB_STEP.into()));
        assert_eq!(p.len(), 4);
        assert_eq!(p[2], "  3. the restore points and the swap subvolume (/swap, for hibernation) move into it");
        assert!(p[3].starts_with("  4. GRUB was reinstalled"), "{}", p[3]);
    }

    #[test]
    fn a_refused_undo_names_the_boot_files_that_an_earlier_version_kept() {
        let t = crate::testutil::TempDir::new();
        let running = t.p("running");
        assert_eq!(kept_files(&running, "@broken-X", true), "");
        // from the rescue stick its boot partition is not mounted yet
        let may = ". Its boot partition might still have its old boot files in /boot/rollback/@broken-X (see the recovery guide)";
        assert_eq!(kept_files(&running, "@broken-X", false), may);
        fs::create_dir_all(at(&running, "/boot/rollback/@broken-X")).unwrap();
        let has = ". Its old boot files are still in /boot/rollback/@broken-X (see the recovery guide)";
        assert_eq!(kept_files(&running, "@broken-X", true), has);
        assert_eq!(kept_files(&running, "@broken-X", false), may, "that /boot is not its own");
    }

    #[test]
    fn a_kept_system_that_holds_the_swap_file_is_deletable_only_after_it_moves_out() {
        assert_eq!(
            deletable("@broken-X", false, true),
            "When everything works, you can delete @broken-X to free up space (see the recovery guide). Until then, you can use it to go back."
        );
        assert_eq!(
            deletable("@broken-X", true, true),
            "When everything works and the swap file has been moved out of it (see above), you can delete @broken-X to free up space (see the recovery \
             guide). Until then, you can use it to go back."
        );
    }

    /// Its boot files go with a rollback, and an undo has to make them again.
    #[test]
    fn an_undo_is_promised_only_when_the_present_system_would_start() {
        let t = crate::testutil::TempDir::new();
        let (mut st, _) = before(&t, false, Fake::default());
        let now = format!("{}/@", st.top);
        assert_eq!(one_way(&st), None);
        st.ops = at_work(&t, Fake { secure: true, ..Fake::default() });
        let why = "the current system can't start: Secure Boot is on, and there are no keys to sign its images with";
        assert_eq!(one_way(&st).as_deref(), Some(why));
        st.ops = at_work(&t, Fake::default());
        assert_eq!(way_back(None), "To undo this afterwards: labyrinth-rollback undo");
        put(&at(&now, "/var/lib/labyrinth/boot/initramfs-linux-cachyos.img"), "half");
        let why = "the current system can't start: linux-cachyos: its startup image isn't complete, or can't be unpacked here";
        assert_eq!(one_way(&st).as_deref(), Some(why));
        assert_eq!(way_back(Some(why)), format!("You can't undo this afterwards: {why}."));
        let end = "When everything works, you can delete @broken-X to free up space (see the recovery guide).";
        assert_eq!(deletable("@broken-X", false, false), end);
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

    use crate::boot::fat::tests::Fat;
    use crate::sbctl::keys::tests::{keys_in, number, Folders};
    use crate::sbctl::keys::Btrfs;
    use std::cell::{Cell, RefCell};
    use std::os::fd::AsRawFd;
    use std::path::Path;

    /// A folder that holds this file stands for a subvolume.
    const SUBVOLUME: &str = ".subvolume";
    const KEPT: &str = "@broken-2026-12-17-101500";
    const ASIDE: &str = "@rolled-back-2026-12-17-110000";
    const FROM: &str = "restore point 1 (then, update)";
    /// What the boot files of the system set aside and of the snapshot are made of.
    const PREVIOUS_MADE: &str = "made from its own kernels (linux-cachyos 6.19.0-1-cachyos, linux-cachyos-lts 6.12.9-1-lts) and";
    const COPY_MADE: &str = "made from its own kernels (linux-cachyos 6.18.1-2-cachyos) and";
    const SIGNED: &str = "signed with the Secure Boot keys";
    const UNSIGNED: &str = "not signed, since there are no Secure Boot keys";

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
        /// what was done, in order; a step that changes the top of the partition with the names there
        log: RefCell<Vec<String>>,
        /// each time that the btrfs or /boot is on the disk, when something has changed: what a start reads on /boot (none of the files
        /// that are still being made), and whether the copy is @, with the snapshot collection in it
        flushes: RefCell<Vec<(Files, bool)>>,
    }

    impl Seen {
        /// The partition at TOP, or /boot, which is the folder BOOT, is on the disk now.
        fn flushed(&self, top: &str, boot: &str) {
            let copy = fs::read_to_string(format!("{top}/@/which")).is_ok_and(|w| w == "copy");
            let now = (starts_from(boot), copy && Path::new(&format!("{top}/@/.snapshots/1/info.xml")).is_file());
            let mut flushes = self.flushes.borrow_mut();
            if flushes.last() != Some(&now) {
                flushes.push(now);
            }
        }

        /// How often the log has a line that begins with BEGIN.
        fn count(&self, begin: &str) -> usize {
            self.log.borrow().iter().filter(|l| l.starts_with(begin)).count()
        }

        /// Whether package transactions wait.
        fn held(&self) -> bool {
            self.count("hold ") > self.count("no hold")
        }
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
        /// its boot partition cannot be mounted
        no_boot: bool,
        /// the steps that fail: how they begin in the log, and which one of these (1: the first)
        fails: Vec<(String, usize)>,
        /// the step from which on the disk takes no more writes, in the same way
        ends: Option<(String, usize)>,
        ended: Cell<bool>,
        disk: Rc<Fat>,
        /// pacman is at work from this look on (1: the first); 0: never
        busy_from: usize,
        looked: Cell<usize>,
        /// `interrupted` says yes from this question on (1: the first); 0: never
        stop_at: usize,
        /// The running system is none of those on the partition: the stick
        stick: bool,
        asked: Cell<usize>,
        mounted: Option<fs::File>,
        hibernated: Looked,
        /// what `problem` says
        runs: Option<bool>,
        /// what `misses` says
        misses: Vec<String>,
        /// what `take_back` says
        chosen: Option<&'static str>,
        /// what `secure_boot` says
        secure: bool,
        /// what `refuses` says
        refuses: bool,
        /// why the swap file is not switched off, or on
        swap_stays: Option<&'static str>,
        /// which folders with keys are subvolumes
        keys: Rc<Folders>,
        /// @ had keys at the last step
        keyed: Cell<bool>,
        seen: Rc<Seen>,
    }

    impl Fake {
        fn log(&self, m: String) {
            self.seen.log.borrow_mut().push(m);
        }

        /// The step WHAT that changes the partition, which DO makes, unless it is to fail (`fails`).
        fn step(&self, what: String, make: &dyn Fn() -> std::io::Result<()>) -> std::io::Result<()> {
            self.log(what.replace(&format!("{}/", self.top), ""));
            let now = |(begin, n): &(String, usize)| {
                let last = self.seen.log.borrow().last().is_some_and(|l| l.starts_with(begin.as_str()));
                last && self.seen.count(begin) == *n
            };
            self.ended.set(self.ended.get() || self.ends.as_ref().is_some_and(now));
            if self.ended.get() {
                return Err(std::io::Error::from_raw_os_error(libc::EROFS));
            }
            if self.fails.iter().any(now) {
                return Err(std::io::Error::from_raw_os_error(libc::EIO));
            }
            make()?;
            // The power can go now: there is a system, the next rollback deletes only its copy (`NEXT`), and an undo does not take that
            // for an earlier system.
            let (all, which) = (names(&self.top), |n: &str| fs::read_to_string(format!("{}/{n}/which", self.top)).unwrap_or_default());
            assert!(!which("@").is_empty(), "no system: {all:?}");
            assert_ne!(which(NEXT), "previous", "{all:?}");
            for name in all.iter().filter(|n| n.starts_with("@broken-")) {
                assert!(which(name) == "previous" || own_copy(&self.top, name), "{name} is no earlier system");
            }
            // Once the system that starts has keys, it has them at every moment.
            let keyed = keys::whole(&at(&format!("{}/@", self.top), keys::DIR));
            let had = self.keyed.replace(keyed);
            assert!(keyed || !had, "{all:?}: @ has no keys any more");
            // The system that was there first is @, or an undo finds it. (Not when a second step failed on the way back, nor when somebody
            // set it aside by hand.)
            let failed = self.fails.iter().filter(|(begin, n)| self.seen.count(begin) >= *n).count();
            let found = earlier(&self.top).is_some_and(|last| which(sh::base(&last)) == "previous") || which("@set-aside") == "previous";
            assert!(which("@") == "previous" || found || failed > 1, "{all:?}");
            Ok(())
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
            let holds = [".snapshots", SWAP].iter().any(|n| self.is_subvol(&format!("{p}/{n}"))) || self.keys.is_subvol(&at(p, keys::DIR));
            if self.delete_fails || self.ended.get() || holds {
                return false;
            }
            fs::remove_dir_all(p).is_ok() && !self.delete_says_no
        }

        fn rename(&self, from: &str, to: &str) -> std::io::Result<()> {
            self.step(format!("rename {from} {to}"), &|| sh::rename_new(from, to))
        }

        fn exchange(&self, a: &str, b: &str) -> std::io::Result<()> {
            self.step(format!("exchange {a} {b}"), &|| sh::rename_exchange(a, b))
        }

        fn copy(&self, from: &str, to: &str) -> bool {
            !self.copy_fails && sh::status(&["cp", "-a", "--", from, to]) == 0
        }

        fn flush(&self, p: &str) -> std::io::Result<()> {
            assert_eq!(p, self.top);
            self.step("flush".into(), &|| {
                self.seen.flushed(&self.top, &self.boot);
                Ok(())
            })
        }

        fn disk(&self) -> Rc<dyn Disk> {
            self.disk.clone()
        }

        fn secure_boot(&self) -> bool {
            self.secure
        }

        fn refuses(&self, dir: &str) -> bool {
            assert!(keys::there(dir), "{dir}");
            self.refuses
        }

        fn own_disk(&self, _: bool) -> own_disk::Find {
            |_, _| Ok(None)
        }

        fn keys(&self) -> &dyn Btrfs {
            &*self.keys
        }

        fn mount(&mut self, sys: &str) -> Result<String, String> {
            self.log(format!("mount {sys}"));
            if self.no_boot {
                return Err("its /boot could not be mounted".into());
            }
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
            assert!(keys::whole(&at(root, keys::DIR)), "it is signed inside that system, which has no keys");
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

        fn runs_beside(&self, _system: &str) -> bool {
            !self.stick
        }

        fn busy(&self, _next: &str) -> bool {
            assert!(self.mounted.is_none() || self.seen.held(), "a transaction can begin after this look");
            self.looked.set(self.looked.get() + 1);
            self.busy_from != 0 && self.looked.get() >= self.busy_from
        }

        fn hold(&mut self, _next: &str, what: &str) {
            // (a transaction that began before would write to a /boot that is another system's a moment later)
            assert!(locked(self.boot.trim_end_matches("/boot")), "the keeper can begin before package transactions wait");
            self.log(format!("hold {what}"));
        }

        fn unhold(&mut self) {
            if self.seen.held() {
                self.log("no hold".into());
            }
        }

        fn waits(&mut self, _next: &str) -> bool {
            self.seen.held()
        }

        fn take_back(&mut self) -> Option<String> {
            self.log("choice".into());
            self.chosen.map(String::from)
        }

        fn swap_off(&mut self, system: &str) -> Result<(), String> {
            assert!(self.is_subvol(system), "{system}");
            self.log("swap off".into());
            self.swap_stays.map_or(Ok(()), |why| Err(why.into()))
        }

        fn swap_on(&mut self, system: &str) -> Result<(), String> {
            assert!(self.is_subvol(system), "{system}");
            self.log("swap on".into());
            self.swap_stays.map_or(Ok(()), |why| Err(why.into()))
        }

        fn interrupted(&self) -> bool {
            self.asked.set(self.asked.get() + 1);
            self.stop_at != 0 && self.asked.get() >= self.stop_at
        }

        fn log_at(&mut self, _top: &str) {}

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

    /// A system at DIR (a subvolume) with KERNELS, whose copies are on /boot (`boot::test_earlier_preset`: more files to change there), the
    /// WHICH file naming it, /etc/kernel/cmdline, and its /boot a link to BOOT.
    fn system(dir: &str, which: &str, kernels: &[(&str, &str)], boot: &str) {
        boot::test_system(dir, "labyrinth", kernels);
        boot::test_earlier_presets(dir, "labyrinth", kernels);
        put(&format!("{dir}/{SUBVOLUME}"), "");
        put(&format!("{dir}/which"), which);
        put(&format!("{dir}{}", boot::CMDLINE), "quiet root=UUID=1 rootflags=subvol=@ rw\n");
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

    /// What a start reads on the boot partition BOOT: none of the files that are still being made.
    fn starts_from(boot: &str) -> Files {
        let made = |p: &str| p.starts_with('.') || p.starts_with("FILL");
        contents(boot).into_iter().filter(|(p, text)| !made(sh::base(p)) && !text.is_empty()).collect()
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
    /// and the swap subvolume, and with the subvolume of its Secure Boot keys when KEYS; snapshot 1 holds the main kernel only, and an
    /// empty folder where @ has another subvolume. FAKE stands in for the programs.
    fn before(t: &crate::testutil::TempDir, keys: bool, fake: Fake) -> (St, Rc<Seen>) {
        let (top, boot) = (t.p("top"), boot_partition(t));
        let cur = format!("{top}/@");
        system(&cur, "previous", &[("linux-cachyos", "6.19.0-1-cachyos"), ("linux-cachyos-lts", "6.12.9-1-lts")], &boot);
        if keys {
            keys_in(&at(&cur, keys::DIR), 1);
        }
        nested(&cur, ".snapshots", "1/info.xml");
        nested(&cur, SWAP, "swapfile");
        let snap = format!("{cur}/.snapshots/1/snapshot");
        system(&snap, "copy", &[("linux-cachyos", "6.18.1-2-cachyos")], &boot);
        for empty in ["/.snapshots", keys::DIR] {
            fs::create_dir_all(at(&snap, empty)).unwrap();
        }
        let seen = fake.seen.clone();
        (St { top, device: "/dev/test".into(), ops: at_work(t, fake), ..St::default() }, seen)
    }

    /// FAKE with the partition and the boot partition of T. The keys that a system there has are in a subvolume.
    fn at_work(t: &crate::testutil::TempDir, fake: Fake) -> Box<Fake> {
        let (top, boot, seen) = (t.p("top"), t.p("boot"), fake.seen.clone());
        for dir in names(&top).iter().map(|name| at(&format!("{top}/{name}"), keys::DIR)).filter(|dir| keys::there(dir)) {
            fake.keys.is_one(&dir);
        }
        let fake = Fake { top: top.clone(), boot: boot.clone(), ..fake };
        *fake.disk.watch.borrow_mut() = Box::new(move || {
            assert!(locked(boot.trim_end_matches("/boot")), "/boot is written to and the keeper could do so too");
            seen.flushed(&top, &boot);
        });
        Box::new(fake)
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
        assert_eq!(fs::read_to_string(format!("{top}/@/.snapshots/1/info.xml")).unwrap(), "1/info.xml", "the collection of restore points");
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

    /// The kernel in the image of BASE on the boot partition of T, and whether the image is signed.
    fn image(t: &crate::testutil::TempDir, base: &str) -> (String, bool) {
        let b = fs::read(t.p(&boot::main_uki("labyrinth", base)[1..])).unwrap();
        (boot::test_words(boot::pe::tests::section(&b, ".linux")), boot::pe::signed(&b))
    }

    #[test]
    fn a_rollback_on_systemd_boot_makes_the_boot_files_before_the_copy_becomes_the_system() {
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, true, Fake::default());
        let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
        assert_eq!(roll(&mut st, "1", FROM, KEPT, true).unwrap().unwrap(), format!("{COPY_MADE} {SIGNED}"));
        assert_eq!(names(&top), ["@", KEPT]);
        assert_eq!(which(&format!("{top}/@")), "copy");
        holds_both(&format!("{top}/@"));
        assert_eq!(image(&t, "linux-cachyos"), ("kernel 6.18.1-2-cachyos".into(), true));
        // only the main kernel is in the snapshot; nothing is kept of the files that were replaced
        let files: Vec<String> = contents(&t.p("boot")).into_iter().map(|f| f.0).collect();
        assert_eq!(files, ["EFI/Linux/labyrinth-linux-cachyos.efi", "loader/loader.conf", "vmlinuz-linux-cachyos"]);
        // the copy is made under its own name and gets its files there. Then package transactions wait, and only then is it @
        let log: Vec<String> = seen.log.borrow().iter().map(|l| l.split(" on /dev/test").next().unwrap().to_string()).collect();
        assert_eq!(
            log,
            [
                format!("snapshot {top}/@/.snapshots/1/snapshot {top}/{NEXT}"),
                format!("mount {top}/{NEXT}"),
                "sign".into(),
                "hold the rollback to restore point 1".into(),
                "flush".into(),
                format!("rename {NEXT} {KEPT}"),
                format!("exchange @ {KEPT}"),
                format!("rename {KEPT}/.snapshots @/.snapshots"),
                format!("rename {KEPT}/swap @/swap"),
                "flush".into()
            ]
        );
        assert!(unlocked(&t.p("boot")), "let go before the keeper runs");
        // the new files are on the disk before the subvolumes change, these before /boot does, and then /boot itself; what only the
        // system set aside has a kernel for goes last
        let flushes = seen.flushes.take();
        let old = |f: &&(String, Vec<u8>)| f.0.contains("-lts");
        let mut both: Files = contents(&t.p("boot")).iter().chain(boot.iter().filter(old)).cloned().collect();
        both.sort();
        assert_eq!(flushes, [(boot.clone(), false), (boot, true), (both, true), (contents(&t.p("boot")), true)]);
        assert_eq!(which(&st.root), "copy", "the keeper runs in it next");
    }

    /// Everything that is asked of /boot's disk fails in turn, once or from then on.
    #[test]
    fn whatever_fails_on_boot_the_system_that_starts_has_its_own_files() {
        for undo in [false, true] {
            // FAILS: which one fails, and whether only that one does. How it ended, and how much was asked
            let run = |fails: Option<(usize, bool)>| {
                let (t, disk) = (crate::testutil::TempDir::new(), Rc::new(Fat::new()));
                let fake = Fake { disk: disk.clone(), ..Fake::default() };
                let (mut st, seen) = if undo { rolled_back(&t, true, fake) } else { before(&t, true, fake) };
                let (top, boot) = (st.top.clone(), t.p("boot"));
                let (there, runs, all, starts) = (names(&top), which(&format!("{top}/@")), contents(&boot), starts_from(&boot));
                if let Some((n, once)) = fails {
                    disk.fails.set("");
                    disk.spared.set(n);
                    disk.once.set(once);
                }
                let end = if undo { put_last(&mut st, KEPT, ASIDE, true) } else { roll(&mut st, "1", FROM, KEPT, true) };
                let (now, why) = (which(&format!("{top}/@")), seen.log.borrow().last().unwrap().clone());
                holds_both(&format!("{top}/@"));
                assert!(!why.contains("/proc/self/fd") || end.is_ok() && st.unfinished.is_none(), "{fails:?}: its own folder: {why}");
                if end.is_ok() && st.unfinished.is_none() {
                    // (what was asked last may fail: that only takes room)
                    let kernel = if undo { "kernel 6.19.0-1-cachyos" } else { "kernel 6.18.1-2-cachyos" };
                    assert_eq!((now != runs, image(&t, "linux-cachyos").0.as_str()), (true, kernel), "{fails:?}");
                    assert!(seen.held());
                    return ("done", disk.said().split(", ").count());
                }
                if let Some(why) = &st.unfinished {
                    // part of /boot is the next system's, and cannot be made the old one's again
                    assert!(now != runs && fails.is_some_and(|f| !f.1) && why.contains("; and "), "{fails:?}: {why}");
                    assert!(starts_from(&boot) != starts && seen.held(), "{fails:?}");
                    return ("half", 0);
                }
                assert_eq!((names(&top), now), (there, runs), "{fails:?}");
                assert_eq!(starts_from(&boot), starts, "{fails:?}");
                assert!(why.contains("Input/output error") || why.contains("fsck.fat"), "{fails:?}: {why}");
                assert!(!seen.held(), "{fails:?}: nothing waits for a restart that is not needed");
                if fails.unwrap().1 {
                    assert_eq!(contents(&boot), all, "{fails:?}: nothing made for it is left on /boot");
                }
                let made = !why.starts_with("note couldn't make its boot files: ");
                assert!(!made || why.starts_with("note couldn't put its boot files in place: "), "{why}");
                (if made { "put in place" } else { "made" }, 0)
            };
            let (end, asked) = run(None);
            assert_eq!(end, "done");
            for (once, ends) in [(true, &["done", "made", "put in place"][..]), (false, &["done", "half", "made", "put in place"])] {
                let all: std::collections::BTreeSet<&str> = (0..asked).map(|n| run(Some((n, once))).0).collect();
                assert_eq!(all.into_iter().collect::<Vec<_>>(), ends, "{undo} {once}");
            }
        }
    }

    /// Each step that changes the partition fails in turn, alone or with another one after it (the way back).
    #[test]
    fn whatever_fails_on_the_partition_a_whole_system_is_there() {
        for (sd, undo) in [(false, false), (false, true), (true, false), (true, true)] {
            let run = |fails: &[usize]| {
                let t = crate::testutil::TempDir::new();
                let fake = Fake { fails: fails.iter().map(|&n| (String::new(), n)).collect(), ..Fake::default() };
                let (mut st, seen) = if undo { rolled_back(&t, false, fake) } else { before(&t, false, fake) };
                let (top, there, boot) = (st.top.clone(), names(&st.top), contents(&t.p("boot")));
                let runs = which(&format!("{top}/@"));
                let end = if undo { put_last(&mut st, KEPT, ASIDE, sd) } else { roll(&mut st, "1", FROM, KEPT, sd) };
                let (now, log) = (which(&format!("{top}/@")), seen.log.borrow().clone());
                let failed = fails.iter().filter(|&&n| log.get(n - 1).is_some_and(|l| is_step(l))).count();
                let last = log.last().unwrap();
                // whether the disk has it, and where the snapshot collection is when that is not in the system that starts, is said
                let flush = log.iter().rposition(|l| l == "flush").unwrap() + 1;
                assert!(
                    !fails.contains(&flush)
                        || ["written to /dev/test", "write to /dev/test", "write this to /dev/test"].iter().any(|w| last.contains(w)),
                    "{log:#?}"
                );
                let stays = [NEXT, KEPT, ASIDE].iter().any(|n| last.contains(&format!("so it stays in {n}")));
                assert!(Path::new(&format!("{top}/@/.snapshots/1/info.xml")).is_file() || stays, "{log:#?}");
                if end.is_ok() {
                    // the swap file alone may stay behind
                    assert!(
                        now != runs && failed == log.iter().filter(|l| l.starts_with("note the swap subvolume stays")).count(),
                        "{log:#?}"
                    );
                    assert_eq!(seen.held(), sd);
                    return (log.len(), None);
                }
                assert!(failed > 0 && !last.contains(&top), "{log:#?}");
                assert_eq!(seen.held(), sd && now != runs, "{log:#?}");
                if now != runs {
                    assert!(failed > 1 && last.contains("putting the previous system back didn't work either"), "{log:#?}");
                    let kept = [KEPT, ASIDE].into_iter().find(|n| last.contains(&format!("The previous system is {n} on"))).unwrap();
                    assert_eq!(which(&format!("{top}/{kept}")), runs, "{log:#?}");
                } else {
                    assert_eq!(contents(&t.p("boot")), boot, "{log:#?}");
                    let back = last.ends_with("nothing was changed") || last.ends_with("the system was put back as it was");
                    assert!(back || failed > 1, "{log:#?}");
                    assert!(!back || names(&top) == there, "{log:#?}");
                }
                (0, (now != runs).then_some(flush))
            };
            let (steps, _) = run(&[]);
            for n in 1..=steps {
                run(&[n]);
                for m in 1..12 {
                    // (when the way back failed as well, the disk may not take that either)
                    if let (_, Some(flush)) = run(&[n, n + m]) {
                        run(&[n, n + m, flush]);
                    }
                }
            }
        }
    }

    /// Whether the line L of the log is a step that `Fake::step` made.
    fn is_step(l: &str) -> bool {
        ["flush", "rename ", "exchange "].iter().any(|s| l.starts_with(s))
    }

    #[test]
    fn a_failed_signing_changes_nothing() {
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, true, Fake { sign_fails: true, ..Fake::default() });
        let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
        assert_eq!(roll(&mut st, "1", FROM, KEPT, true), Err(1));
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
                "note couldn't make its boot files: sbctl sign failed (exit code 1): no keys; nothing was changed".into()
            ]
        );
    }

    /// The look before anything changes is made once more when /boot is locked: a snapshot can be deleted while the question waits.
    #[test]
    fn a_system_that_could_not_start_is_not_made_the_next_one() {
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, true, Fake::default());
        let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
        put(&format!("{top}/@/.snapshots/1/snapshot/var/lib/labyrinth/boot/initramfs-linux-cachyos.img"), "half");
        assert_eq!(roll(&mut st, "1", FROM, KEPT, true), Err(1));
        assert_eq!(names(&top), ["@"]);
        previous_is_back(&top);
        assert_eq!(contents(&t.p("boot")), boot);
        let why = "couldn't make its boot files: linux-cachyos: its startup image isn't complete, or can't be unpacked here";
        assert_eq!(seen.log.borrow().last().unwrap(), &format!("note {why}; nothing was changed"));
        assert_eq!(seen.count("sign"), 0);
    }

    /// Nothing is written to a /boot in which the file check finds a fault.
    #[test]
    fn a_boot_partition_with_a_fault_is_left_alone() {
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, false, Fake::default());
        let fake = Fake::default();
        *fake.disk.finds.borrow_mut() = vec!["/EFI/Linux: a fault"; 3];
        let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
        let again = fake.seen.clone();
        st.ops = at_work(&t, fake);
        assert_eq!(roll(&mut st, "1", FROM, KEPT, true), Err(1));
        assert_eq!((names(&top), contents(&t.p("boot"))), (vec!["@".to_string()], boot));
        previous_is_back(&top);
        let log = again.log.borrow();
        assert!(log.last().unwrap().contains("the file check of /boot found a problem (/EFI/Linux: a fault)"), "{log:?}");
        assert!(seen.log.borrow().is_empty());
    }

    #[test]
    fn stopped_before_the_boot_files_are_in_place_nothing_changes() {
        // asked after the mount (nothing made), before each file (the image, then the kernel copy), and once all are made
        for (stop_at, signed) in [(1, false), (2, false), (3, true), (4, true)] {
            let t = crate::testutil::TempDir::new();
            let (mut st, seen) = before(&t, true, Fake { stop_at, ..Fake::default() });
            let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
            assert_eq!(roll(&mut st, "1", FROM, KEPT, true), Err(1));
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
        roll(&mut st, "1", FROM, KEPT, true).unwrap();
        assert_eq!(names(&top), ["@", KEPT]);
        assert_eq!(seen.log.borrow()[0], format!("delete {top}/{NEXT}"));
        // a folder of that name that is not a subvolume is not ours: nothing happens
        let t = crate::testutil::TempDir::new();
        let (mut st, _) = before(&t, false, Fake::default());
        let top = st.top.clone();
        fs::create_dir(format!("{top}/{NEXT}")).unwrap();
        assert_eq!(roll(&mut st, "1", FROM, KEPT, true), Err(1));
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
            roll(&mut st, "1", FROM, KEPT, sd).unwrap();
            assert_eq!(names(&top), ["@", KEPT], "{sd}");
            assert_eq!(fs::read_to_string(format!("{top}/@/which")).unwrap(), "copy");
            assert_eq!(fs::read_to_string(format!("{top}/@/.snapshots/1/info.xml")).unwrap(), "1/info.xml");
        }
        // one that is not there: nothing changed
        for sd in [true, false] {
            let t = crate::testutil::TempDir::new();
            let (mut st, _) = before(&t, false, Fake { snap: Snap::Fails, ..Fake::default() });
            let top = st.top.clone();
            assert_eq!(roll(&mut st, "1", FROM, KEPT, sd), Err(1));
            assert_eq!(names(&top), ["@"], "{sd}");
            previous_is_back(&top);
        }
    }

    #[test]
    fn the_new_system_never_carries_pacman_s_lock() {
        // the snapshots are taken while pacman holds its lock, so snapshot 1 holds the lock file, as every pre and post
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
            roll(&mut st, "1", FROM, KEPT, sd).unwrap();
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
            assert_eq!(roll(&mut st, "1", FROM, KEPT, sd), Err(1));
            assert_eq!(names(&top), ["@"], "{sd}");
            previous_is_back(&top);
            assert_eq!(contents(&t.p("boot")), boot);
            let last = seen.log.borrow().last().unwrap().clone();
            assert!(last.starts_with("note couldn't remove ") && last.contains("/var/lib/pacman/db.lck"), "{sd}: {last}");
        }
    }

    #[test]
    fn on_grub_a_stop_before_the_copy_becomes_the_system_changes_nothing() {
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, false, Fake { stop_at: 1, ..Fake::default() });
        let top = st.top.clone();
        assert_eq!(roll(&mut st, "1", FROM, KEPT, false), Err(1));
        assert_eq!(names(&top), ["@"]);
        previous_is_back(&top);
        assert_eq!(seen.log.borrow().last().unwrap(), &format!("note {STOPPED}; nothing was changed"));
    }

    /// Boot files that cannot be put in place: the exchange of the main kernel's image fails.
    fn no_exchange() -> Fake {
        let fake = Fake::default();
        fake.disk.fails.set("exchange labyrinth-linux-cachyos.efi");
        fake
    }

    /// The same half way: one of them is in place, the next one cannot get there, and the first one's old file cannot come back.
    fn half_way() -> Fake {
        let fake = Fake::default();
        fake.disk.fails.set("exchange");
        fake.disk.spared.set(1);
        fake
    }

    #[test]
    fn boot_files_that_cannot_be_put_in_place_put_the_collection_back_with_the_previous_system() {
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, false, no_exchange());
        let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
        assert_eq!(roll(&mut st, "1", FROM, KEPT, true), Err(1));
        assert_eq!(names(&top), ["@"]);
        previous_is_back(&top);
        assert_eq!(contents(&t.p("boot")), boot);
        assert_eq!(seen.count("flush"), 3, "before the switch, after it, and once put back");
    }

    #[test]
    fn a_copy_that_goes_although_its_delete_says_no_is_gone() {
        // the delete of the copy is ended after its work: it says it failed, but the copy is gone, so the previous system is put
        // back all the same (before @ changed: nothing is said about a copy left)
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, false, Fake { delete_says_no: true, ..no_exchange() });
        let top = st.top.clone();
        assert_eq!(roll(&mut st, "1", FROM, KEPT, true), Err(1));
        assert_eq!(names(&top), ["@"]);
        previous_is_back(&top);
        assert!(seen.log.borrow().last().unwrap().ends_with("; the system was put back as it was"), "{:?}", seen.log.borrow());
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, true, Fake { delete_says_no: true, sign_fails: true, ..Fake::default() });
        assert_eq!(roll(&mut st, "1", FROM, KEPT, true), Err(1));
        assert!(seen.log.borrow().last().unwrap().ends_with("; nothing was changed"), "{:?}", seen.log.borrow());
    }

    #[test]
    fn a_collection_that_cannot_move_in_puts_the_previous_system_back_and_boot_as_it_was() {
        // the copy's folder in place of the snapshot collection is not empty, so the collection cannot take its place
        let t = crate::testutil::TempDir::new();
        let (mut st, _) = before(&t, true, Fake::default());
        let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
        put(&format!("{top}/@/.snapshots/1/snapshot/.snapshots/x"), "x");
        assert_eq!(roll(&mut st, "1", FROM, KEPT, true), Err(1));
        assert_eq!(names(&top), ["@"]);
        previous_is_back(&top);
        assert_eq!(contents(&t.p("boot")), boot, "no image made for it is left");
    }

    #[test]
    fn boot_files_half_in_place_leave_the_systems_as_they_are() {
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, false, half_way());
        let top = st.top.clone();
        // the run goes on with its other steps, and ends with what is left (LAB-145)
        assert!(roll(&mut st, "1", FROM, KEPT, true).is_ok());
        let why = st.unfinished.take().unwrap();
        assert!(why.contains(&format!("The previous one is {KEPT}")) && why.contains("labyrinth-rollback undo"), "{why}");
        assert_eq!(seen.log.borrow().last().unwrap(), &format!("note {why}"));
        assert_eq!(names(&top), ["@", KEPT], "the copy stays the system: /boot holds part of its files");
        assert_eq!(which(&format!("{top}/@")), "copy");
        assert_eq!((seen.count("delete"), seen.held()), (0, true), "{:?}", seen.log.borrow());
        // the undo it names, once the disk works again: the previous system, and its own kernel's files
        unmount_root(&mut st);
        st.ops = at_work(&t, Fake::default());
        put_last(&mut st, KEPT, ASIDE, true).unwrap();
        previous_is_back(&top);
        assert_eq!(image(&t, "linux-cachyos").0, "kernel 6.19.0-1-cachyos");
        assert_eq!(fs::read(t.p("boot/vmlinuz-linux-cachyos")).unwrap(), boot::test_kernel("6.19.0-1-cachyos"));
    }

    /// What the log says of the steps after the switch: the keeper, the hold on package transactions, the swap file, the end.
    fn after_the_switch(seen: &Seen) -> Vec<String> {
        let log = seen.log.borrow();
        let first = |l: &String| l.split(" on /dev/test").next().unwrap().to_string();
        let step =
            |l: &&String| *l == "keeper" || ["hold ", "note about", "swap "].iter().any(|s| l.starts_with(s)) || l.ends_with(" done");
        log.iter().filter(step).map(first).collect()
    }

    #[test]
    fn a_run_that_finishes_does_every_step_and_says_done() {
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, false, Fake::default());
        let note = format!("{}/@/{MARK}", st.top);
        let done = roll_to_the_end(&mut st, "1", FROM, KEPT, true).unwrap();
        assert_eq!(done[0], "Done. Restart to go back to restore point 1.");
        assert_eq!(done[1..3], [format!("Its boot files are in place, {COPY_MADE} {UNSIGNED}."), RESTART_FIRST.into()]);
        let says = fs::read_to_string(&note).unwrap();
        assert!(says.starts_with(&format!("from {FROM} at ")) && says.ends_with(&format!("; previous system: {KEPT}\n")), "{says}");
        let well = "note about an update, it is well";
        assert_eq!(
            after_the_switch(&seen),
            ["hold the rollback to restore point 1", well, "keeper", "swap off", "note rollback to restore point 1 done"]
        );
        unmount_root(&mut st);
        seen.log.borrow_mut().clear();
        let done = undo_to_the_end(&mut st, KEPT, ASIDE, true).unwrap();
        assert_eq!(done[0], "Done. Restart to go back to the system that was set aside.");
        assert_eq!(done[1..], [format!("Its boot files are in place, {PREVIOUS_MADE} {UNSIGNED}."), RESTART_FIRST.into()]);
        assert!(!Path::new(&note).exists(), "no rollback made that one");
        assert_eq!(after_the_switch(&seen), ["hold the undo", well, "keeper", "swap off", "note undo done"]);
        // an undo before the restart: the system put back is the one that runs, and an update may have left it unfinished
        for (well, says) in [(true, "you don't need to restart."), (false, "To fix it: run0 labyrinth-package-hold repair")] {
            let t = crate::testutil::TempDir::new();
            let (mut st, seen) = before(&t, false, Fake { runs: Some(well), ..Fake::default() });
            roll_to_the_end(&mut st, "1", FROM, KEPT, true).unwrap();
            unmount_root(&mut st);
            let done = undo_to_the_end(&mut st, KEPT, ASIDE, true).unwrap();
            assert!(done[0].ends_with(says) && !done[0].contains("Restart to"), "{done:?}");
            assert_eq!((seen.count("swap off"), seen.count("swap on")), (1, 1), "the running system has its swap file back");
        }
    }

    /// What was chosen for the next start only is taken back by a run that comes to its end, and by no other.
    #[test]
    fn a_rollback_and_its_undo_take_back_what_was_chosen_for_the_next_start() {
        let chosen = Some("It was taken back.");
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, false, Fake { chosen, ..Fake::default() });
        for undo in [false, true] {
            let done = if undo { undo_to_the_end(&mut st, KEPT, ASIDE, true) } else { roll_to_the_end(&mut st, "1", FROM, KEPT, true) };
            unmount_root(&mut st);
            assert_eq!(done.unwrap()[1], "It was taken back.");
            let log = seen.log.borrow();
            let last = |what: &str| log.iter().rposition(|l| l.starts_with(what)).unwrap();
            assert!(last("flush") < last("choice") && log[last("choice") + 1] == "note It was taken back.", "{log:#?}");
        }
        assert_eq!(seen.count("choice"), 2);
        for fake in [half_way(), no_exchange(), Fake { no_boot: true, ..Fake::default() }] {
            for undo in [false, true] {
                let t = crate::testutil::TempDir::new();
                let fake = Fake { chosen, fails: fake.fails.clone(), no_boot: fake.no_boot, disk: fake.disk.clone(), ..Fake::default() };
                let (mut st, seen) = if undo { rolled_back(&t, false, fake) } else { before(&t, false, fake) };
                let end = if undo { undo_to_the_end(&mut st, KEPT, ASIDE, true) } else { roll_to_the_end(&mut st, "1", FROM, KEPT, true) };
                assert_eq!((end, seen.count("choice")), (Err(1), 0));
            }
        }
    }

    /// Its entry goes from both systems: the undo would bring the one of the system set aside back, with the number still on the EFI partition,
    /// and a snapshot that was taken while it waited has one too.
    #[test]
    fn on_grub_what_was_chosen_for_the_next_start_goes_from_both_systems() {
        const GONE: &str = "No restore point is set to start once anymore.";
        for undo in [false, true] {
            let (next, aside) = if undo { (KEPT.to_string(), ASIDE) } else { ("@/.snapshots/1/snapshot".to_string(), KEPT) };
            let run = |fake: Fake, entries: &[&str]| {
                let t = crate::testutil::TempDir::new();
                let (mut st, seen) = if undo { rolled_back(&t, false, fake) } else { before(&t, false, fake) };
                let top = st.top.clone();
                for system in ["@", next.as_str()] {
                    modules(&format!("{top}/{system}"), "same");
                }
                for system in entries {
                    put(&format!("{top}/{system}{}", once::ENTRY), "entry");
                }
                let end =
                    if undo { undo_to_the_end(&mut st, KEPT, ASIDE, false) } else { roll_to_the_end(&mut st, "1", FROM, KEPT, false) };
                let has = |system: &str| sh::exists(&format!("{top}/{system}{}", once::ENTRY));
                (end, ["@", aside, next.as_str()].map(has), seen.count(&format!("note {GONE}")))
            };
            let said = |end: &Res<Vec<String>>| end.as_ref().unwrap().iter().any(|l| l == GONE);
            let (end, has, noted) = run(Fake::default(), &["@", &next]);
            assert_eq!((said(&end), &has[..2], noted), (true, &[false; 2][..], 1), "{undo}");
            // (nothing was chosen in the system until now)
            let (end, has, noted) = run(Fake::default(), &[&next]);
            assert_eq!((said(&end), &has[..2], noted), (false, &[false; 2][..], 0), "{undo}");
            // one that changes nothing leaves that as well
            let (end, has, noted) = run(failing(&[("exchange ", 1)]), &["@", &next]);
            assert_eq!((end, has, noted), (Err(1), [true, false, true], 0), "{undo}");
        }
        // one that cannot be removed is said, and the other one goes all the same
        let t = crate::testutil::TempDir::new();
        let (mut st, _) = before(&t, false, Fake::default());
        let top = st.top.clone();
        for system in ["@", "@/.snapshots/1/snapshot"] {
            modules(&format!("{top}/{system}"), "same");
        }
        put(&format!("{top}/@{}/a-folder", once::ENTRY), "");
        put(&format!("{top}/@/.snapshots/1/snapshot{}", once::ENTRY), "entry");
        let done = roll_to_the_end(&mut st, "1", FROM, KEPT, false).unwrap();
        assert!(done[0].starts_with("Done. ") && done[1].starts_with(&format!("Couldn't remove {KEPT}{}: ", once::ENTRY)), "{done:?}");
        assert!(!sh::exists(&format!("{top}/@{}", once::ENTRY)));
    }

    /// The swap file is switched off, or on again, once everything is on the disk; when that fails, the work is done all the same.
    #[test]
    fn a_swap_file_that_stays_as_it_is_ends_in_the_log() {
        for (runs, says) in [(None, "stays on until the restart: too much"), (Some(true), "is off until you restart: too much")] {
            let t = crate::testutil::TempDir::new();
            let (mut st, seen) = before(&t, false, Fake { runs, swap_stays: Some("too much"), ..Fake::default() });
            assert!(roll_to_the_end(&mut st, "1", FROM, KEPT, true).unwrap()[0].starts_with("Done. "));
            unmount_root(&mut st);
            assert!(undo_to_the_end(&mut st, KEPT, ASIDE, true).unwrap()[0].starts_with("Done. "));
            let log = seen.log.borrow();
            let last = |what: &str| log.iter().rposition(|l| l.starts_with(what)).unwrap();
            let swap = last(if runs.is_some() { "swap on" } else { "swap off" });
            assert!(last("flush") < swap && last("rename ") < swap, "{log:#?}");
            assert_eq!(log[swap + 1], format!("note the swap file {says}"));
        }
    }

    #[test]
    fn a_system_that_may_not_start_is_not_called_done() {
        let t = crate::testutil::TempDir::new();
        let miss = "linux-cachyos: /var/lib/labyrinth/boot/initramfs-linux-cachyos.img isn't finished";
        let (mut st, seen) = before(&t, false, Fake { misses: vec![miss.into()], ..Fake::default() });
        let done = roll_to_the_end(&mut st, "1", FROM, KEPT, true).unwrap();
        let either = format!("Done, but that system might not start either. {miss}. Don't restart. Choose another restore point");
        assert_eq!(done[0], format!("{either} (labyrinth-rollback list), or undo this: labyrinth-rollback undo."));
        unmount_root(&mut st);
        let undone = undo_to_the_end(&mut st, KEPT, ASIDE, true).unwrap();
        assert_eq!(undone[0], format!("{either} (labyrinth-rollback list)."));
        assert!(done.iter().chain(&undone).all(|l| l != RESTART_FIRST), "{done:?} {undone:?}");
        assert_eq!(after_the_switch(&seen).iter().filter(|l| *l == "note about an update, half changed").count(), 2);
    }

    /// An undo would be refused (`St::one_way`).
    #[test]
    fn no_way_back_is_offered_where_there_is_none() {
        let offers = |lines: &[String]| lines.iter().any(|l| l.contains("undo") || l.contains("use it to go back"));
        let misses = Fake { misses: vec!["a file is missing".into()], ..Fake::default() };
        for (fake, code) in [(Fake::default(), 0), (misses, 0), (half_way(), 1)] {
            let t = crate::testutil::TempDir::new();
            let (mut st, seen) = before(&t, false, fake);
            st.one_way = Some("the current system can't start".into());
            let end = roll_to_the_end(&mut st, "1", FROM, KEPT, true);
            assert_eq!(end.as_ref().err().copied().unwrap_or(0), code);
            assert!(!offers(&seen.log.borrow()) && !offers(&end.unwrap_or_default()), "{:#?}", seen.log.borrow());
        }
    }

    #[test]
    fn a_boot_left_half_changed_ends_with_exit_code_1_once_the_other_steps_are_done() {
        let half = "note about an update, half changed";
        for undo in [false, true] {
            let t = crate::testutil::TempDir::new();
            let (mut st, seen) = if undo { rolled_back(&t, false, half_way()) } else { before(&t, false, half_way()) };
            let end = if undo { undo_to_the_end(&mut st, KEPT, ASIDE, true) } else { roll_to_the_end(&mut st, "1", FROM, KEPT, true) };
            assert_eq!(end, Err(1), "never 'Done'");
            let (aside, now, hold) =
                if undo { (ASIDE, "previous", "hold the undo") } else { (KEPT, "copy", "hold the rollback to restore point 1") };
            assert_eq!((names(&st.top), which(&format!("{}/@", st.top)).as_str()), (vec!["@".into(), aside.to_string()], now));
            assert_eq!(after_the_switch(&seen), [hold, half, "swap off"], "no keeper, and it is not logged as done");
            assert!(unlocked(&t.p("boot")));
            let log = seen.log.borrow();
            let why = log.iter().find(|l| l.contains("/boot has only some of them")).unwrap();
            // (an undo has no undo of its own)
            assert!(why.to_lowercase().contains("repair the boot loader with labyrinth-rescue"), "{why}");
            assert_eq!(why.contains("labyrinth-rollback undo"), !undo, "{why}");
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
        roll(&mut st, "1", FROM, KEPT, true).unwrap();
        assert!(start.elapsed() >= std::time::Duration::from_millis(300));
        keeper.join().unwrap();
    }

    #[test]
    fn a_rollback_that_waits_for_the_keeper_can_be_stopped() {
        let t = crate::testutil::TempDir::new();
        for dir in ["boot", "top"] {
            fs::create_dir_all(t.p(dir)).unwrap();
        }
        for stops in [false, true] {
            let root = t.p("");
            let (got, before) = boot::tests::with_signals(&root, || {
                let ops = at_work(&t, Fake { stop_at: usize::from(stops), ..Fake::default() });
                lock_boot(&*ops, &root).map(drop)
            });
            assert_eq!((got, before), (if stops { Err(STOPPED.to_string()) } else { Ok(()) }, stops));
        }
    }

    /// The top after a rollback to snapshot 1 (as `before` and `roll` leave it), for an undo.
    fn rolled_back(t: &crate::testutil::TempDir, keys: bool, fake: Fake) -> (St, Rc<Seen>) {
        let (mut st, _) = before(t, keys, Fake::default());
        roll(&mut st, "1", FROM, KEPT, true).unwrap();
        unmount_root(&mut st);
        let seen = fake.seen.clone();
        st.ops = at_work(t, fake);
        (st, seen)
    }

    #[test]
    fn an_undo_puts_the_previous_system_back_with_files_made_from_its_own() {
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = rolled_back(&t, true, Fake::default());
        let top = st.top.clone();
        assert_eq!(put_last(&mut st, KEPT, ASIDE, true).unwrap().unwrap(), format!("{PREVIOUS_MADE} {SIGNED}"));
        assert_eq!(names(&top), ["@", ASIDE]);
        previous_is_back(&top);
        for (base, kernel) in [("linux-cachyos", "kernel 6.19.0-1-cachyos"), ("linux-cachyos-lts", "kernel 6.12.9-1-lts")] {
            assert_eq!(image(&t, base), (kernel.into(), true));
            assert_eq!(boot::test_words(&fs::read(t.p(&format!("boot/vmlinuz-{base}"))).unwrap()), kernel);
        }
        // its files are made while it has its own name, and the name of the one set aside comes after the exchange
        let log: Vec<String> = seen.log.borrow().iter().map(|l| l.split(" on /dev/test").next().unwrap().to_string()).collect();
        assert_eq!(
            log,
            [
                format!("mount {top}/{KEPT}"),
                "sign".into(),
                "sign".into(),
                "hold the undo".into(),
                "flush".into(),
                format!("exchange @ {KEPT}"),
                format!("rename {KEPT} {ASIDE}"),
                format!("rename {ASIDE}/.snapshots @/.snapshots"),
                format!("rename {ASIDE}/swap @/swap"),
                "flush".into()
            ]
        );
    }

    #[test]
    fn an_undo_that_fails_changes_nothing() {
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = rolled_back(&t, true, Fake { sign_fails: true, ..Fake::default() });
        let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
        assert_eq!(put_last(&mut st, KEPT, ASIDE, true), Err(1));
        assert_eq!(names(&top), ["@", KEPT]);
        assert_eq!(which(&format!("{top}/@")), "copy");
        assert_eq!(which(&format!("{top}/{KEPT}")), "previous", "its own name still");
        assert_eq!(contents(&t.p("boot")), boot);
        assert_eq!(seen.count("delete"), 0, "{:?}", seen.log.borrow());
    }

    /// The look before the question knows less: the /boot of a system that does not run is not there yet, and a file can go meanwhile. An
    /// undo that is refused only then names the files that an earlier version kept as well.
    #[test]
    fn an_undo_that_is_refused_at_its_work_names_the_kept_files_too() {
        for kept in [false, true] {
            let t = crate::testutil::TempDir::new();
            let (mut st, seen) = rolled_back(&t, false, Fake::default());
            put(&format!("{}/{KEPT}/var/lib/labyrinth/boot/initramfs-linux-cachyos.img", st.top), "half");
            if kept {
                put(&t.p(&format!("boot/rollback/{KEPT}/labyrinth-linux-cachyos.efi")), "an image");
            }
            assert_eq!(put_last(&mut st, KEPT, ASIDE, true), Err(1));
            let why = "its startup image isn't complete, or can't be unpacked here; nothing was changed";
            let files = format!(". Its old boot files are still in /boot/rollback/{KEPT} (see the recovery guide)");
            let files = if kept { files.as_str() } else { "" };
            assert_eq!(seen.log.borrow().last().unwrap(), &format!("note couldn't make its boot files: linux-cachyos: {why}{files}"));
        }
        // nobody can look for them on a /boot that cannot be mounted
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = rolled_back(&t, false, Fake { no_boot: true, ..Fake::default() });
        assert_eq!(put_last(&mut st, KEPT, ASIDE, true), Err(1));
        let why = format!("its /boot could not be mounted; nothing was changed{}", kept_files("", KEPT, false));
        assert_eq!(seen.log.borrow().last().unwrap(), &format!("note couldn't make its boot files: {why}"));
    }

    #[test]
    fn an_undo_after_its_switch_that_fails_gives_both_systems_their_names_back() {
        let t = crate::testutil::TempDir::new();
        let (mut st, _) = rolled_back(&t, false, no_exchange());
        let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
        assert_eq!(put_last(&mut st, KEPT, ASIDE, true), Err(1));
        assert_eq!(names(&top), ["@", KEPT]);
        assert_eq!(which(&format!("{top}/@")), "copy");
        holds_both(&format!("{top}/@"));
        assert_eq!(which(&format!("{top}/{KEPT}")), "previous");
        assert_eq!(contents(&t.p("boot")), boot);
    }

    #[test]
    fn on_grub_an_undo_stopped_before_its_switch_changes_nothing() {
        let t = crate::testutil::TempDir::new();
        let (mut st, _) = rolled_back(&t, false, Fake { stop_at: 1, ..Fake::default() });
        let top = st.top.clone();
        assert_eq!(put_last(&mut st, KEPT, ASIDE, false), Err(1));
        assert_eq!(names(&top), ["@", KEPT]);
        assert_eq!(which(&format!("{top}/@")), "copy");
    }

    /// The look before the question and the one at the work ask for the same.
    #[test]
    fn a_system_without_keys_is_refused_when_secure_boot_is_on() {
        let first = |st: &St| checked(st, &format!("{}/@/.snapshots/1/snapshot", st.top), "restore point 1", "").is_ok();
        let t = crate::testutil::TempDir::new();
        assert!(first(&before(&t, false, Fake::default()).0));
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, false, Fake { secure: true, ..Fake::default() });
        let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
        assert!(!first(&st));
        assert_eq!(roll(&mut st, "1", FROM, KEPT, true), Err(1));
        assert_eq!(names(&top), ["@"]);
        previous_is_back(&top);
        assert_eq!(contents(&t.p("boot")), boot);
        assert!(seen.log.borrow().last().unwrap().contains("Secure Boot is on"), "{:?}", seen.log.borrow().last());
        // nor one with keys that the firmware does not have
        for (secure, refuses) in [(true, false), (false, true), (true, true)] {
            let t = crate::testutil::TempDir::new();
            let (mut st, _) = before(&t, true, Fake { secure, refuses, ..Fake::default() });
            let done = roll(&mut st, "1", FROM, KEPT, true).is_ok();
            assert_eq!((first(&st), done), (!(secure && refuses), !(secure && refuses)), "{secure} {refuses}");
        }
    }

    /// A snapshot from before the folder was a subvolume has its own keys, which may have been changed since; one from after it has an
    /// empty folder, and one from before sbctl was installed nothing. After a cut of an earlier version's run a system that was set aside
    /// has the only ones.
    #[test]
    fn the_next_system_signs_with_the_present_keys_and_keeps_them() {
        let (cur, kept) = (at("@", keys::DIR), at("@broken-2026-12-01-100000", keys::DIR));
        for (what, own, has) in [
            ("an empty folder", "@", &(|_: &str| ()) as &dyn Fn(&str)),
            ("nothing", "@", &|dir: &str| fs::remove_dir(dir).unwrap()),
            ("keys from before they were changed", "@", &|dir: &str| keys_in(dir, 2)),
            ("nothing in the current system either", "@broken-2026-12-01-100000", &|_: &str| ()),
        ] {
            let t = crate::testutil::TempDir::new();
            let (mut st, _) = before(&t, own == "@", Fake { secure: true, ..Fake::default() });
            let (top, seen) = (st.top.clone(), Rc::new(Seen::default()));
            has(&at(&format!("{top}/@/.snapshots/1/snapshot"), keys::DIR));
            if own != "@" {
                keys_in(&format!("{top}/{kept}"), 1);
                put(&format!("{top}/{own}/which"), "previous");
            }
            let folders: Rc<Folders> = Rc::default();
            st.ops = at_work(&t, Fake { secure: true, keys: folders.clone(), seen: seen.clone(), ..Fake::default() });
            assert!(checked(&st, &format!("{top}/@/.snapshots/1/snapshot"), "restore point 1", "").unwrap().signed, "{what}");
            assert_eq!(roll(&mut st, "1", FROM, KEPT, true).unwrap().unwrap(), format!("{COPY_MADE} {SIGNED}"), "{what}");
            unmount_root(&mut st);
            let now = format!("{top}/{cur}");
            assert!(folders.is_subvol(&now) && keys::whole(&now) && number(&now) == Some(1), "{what}");
            let previous = if own == "@" { at(&format!("{top}/{KEPT}"), keys::DIR) } else { format!("{top}/{kept}") };
            assert!(folders.is_subvol(&previous) && number(&previous) == Some(1), "{what}: a power cut now leaves it as it was");
            // the next start takes them out of the ones that were set aside, and an undo after that gives them back
            assert!(keys::drop_with(&*folders, &format!("{top}/{KEPT}")).is_ok());
            put_last(&mut st, KEPT, ASIDE, true).unwrap();
            assert!(folders.is_subvol(&now) && number(&now) == Some(1) && which(&format!("{top}/@")) == "previous", "{what}");
        }
    }

    /// New keys made between the rollback and the restart are in the system that still runs, and the undo puts that one back.
    #[test]
    fn an_undo_leaves_the_system_that_it_puts_back_its_own_keys() {
        // (and a plain folder becomes a subvolume when it has the present ones)
        for (own, stays, plain) in [(1, 1, false), (1, 1, true), (2, 2, false)] {
            let t = crate::testutil::TempDir::new();
            let (mut st, _) = rolled_back(&t, true, Fake::default());
            let (top, folders) = (st.top.clone(), Rc::<Folders>::default());
            let (now, kept) = (at(&format!("{top}/@"), keys::DIR), at(&format!("{top}/{KEPT}"), keys::DIR));
            for (dir, n, subvolume) in [(&now, 1, true), (&kept, own, !plain)] {
                keys_in(dir, n);
                if subvolume {
                    folders.is_one(dir);
                }
            }
            if own == 1 {
                // the present keys, but not all that is beside them
                fs::write(format!("{kept}/GUID"), "guid 9").unwrap();
            }
            st.ops = at_work(&t, Fake { keys: folders.clone(), ..Fake::default() });
            put_last(&mut st, KEPT, ASIDE, true).unwrap();
            assert_eq!((which(&format!("{top}/@")), number(&now)), ("previous".to_string(), Some(stays)));
            assert!(folders.is_subvol(&now), "{plain}");
            assert_eq!(number(&at(&format!("{top}/{ASIDE}"), keys::DIR)), Some(1));
        }
        // ones that are not whole are no reason to do without the present ones
        let t = crate::testutil::TempDir::new();
        let (mut st, _) = rolled_back(&t, true, Fake::default());
        let (top, folders) = (st.top.clone(), Rc::<Folders>::default());
        let (now, kept) = (at(&format!("{top}/@"), keys::DIR), at(&format!("{top}/{KEPT}"), keys::DIR));
        for (dir, n) in [(&now, 1), (&kept, 2)] {
            keys_in(dir, n);
            folders.is_one(dir);
        }
        fs::remove_file(format!("{kept}/keys/db/db.pem")).unwrap();
        st.ops = at_work(&t, Fake { keys: folders.clone(), ..Fake::default() });
        put_last(&mut st, KEPT, ASIDE, true).unwrap();
        assert_eq!((which(&format!("{top}/@")), number(&now)), ("previous".to_string(), Some(1)));
    }

    #[test]
    fn keys_that_cannot_be_copied_change_nothing_and_a_copy_with_keys_can_be_deleted() {
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, true, Fake::default());
        let (top, boot, folders) = (st.top.clone(), contents(&t.p("boot")), Rc::<Folders>::default());
        folders.fails.set(Some(0));
        st.ops = at_work(&t, Fake { keys: folders.clone(), seen: seen.clone(), ..Fake::default() });
        assert_eq!(roll(&mut st, "1", FROM, KEPT, true), Err(1));
        let why = "couldn't copy the keys in @/var/lib/sbctl; nothing was changed";
        assert_eq!(seen.log.borrow().last().unwrap(), &format!("note couldn't make its boot files: {why}"));
        assert_eq!((names(&top), contents(&t.p("boot"))), (vec!["@".to_string()], boot));
        assert!(unlocked(&t.p("boot")));
        // a run that the power ended had given its copy the keys
        folders.fails.set(None);
        let next = format!("{top}/{NEXT}");
        system(&next, "copy", &[], &t.p("boot"));
        assert_eq!(keys::carry(&*folders, &at(&format!("{top}/@"), keys::DIR), &next), Ok(()));
        roll(&mut st, "1", FROM, KEPT, true).unwrap();
        assert_eq!(names(&top), ["@", KEPT]);
    }

    /// A cut between two steps can leave what a rollback made under the name of the system that it was to set aside. An undo takes the
    /// system before that one, or none.
    #[test]
    fn an_undo_takes_no_copy_for_an_earlier_system() {
        let t = crate::testutil::TempDir::new();
        let (st, _) = rolled_back(&t, false, Fake::default());
        let top = st.top.clone();
        let before = "@broken-2000-01-01-000000";
        fs::create_dir(format!("{top}/{before}")).unwrap();
        assert!(!own_copy(&top, KEPT) && !own_copy(&top, "@") && !own_copy(&top, "@broken-none"));
        assert_eq!((earlier(&top), copies(&top, &[before, KEPT])), (Some(format!("{top}/{KEPT}")), vec![]));
        // the exchange alone, as an undo makes it first; or the copy with its new name, before a rollback's exchange
        sh::rename_exchange(&format!("{top}/@"), &format!("{top}/{KEPT}")).unwrap();
        assert!(own_copy(&top, KEPT) && !own_copy(&top, "@"));
        assert_eq!(earlier(&top), Some(format!("{top}/{before}")));
        let said = copies(&top, &[before, KEPT]);
        assert!(said.len() == 1 && said[0].starts_with(&format!("{KEPT} was made by a rollback that was interrupted")), "{said:?}");
        fs::remove_dir(format!("{top}/{before}")).unwrap();
        assert_eq!(earlier(&top), None);
    }

    /// The names have the time of the clock that the rollback saw. The rescue stick's is not the installed system's.
    #[test]
    fn an_undo_takes_back_the_rollback_that_was_last() {
        let t = crate::testutil::TempDir::new();
        let (st, _) = rolled_back(&t, false, Fake::default());
        let (top, later) = (st.top.clone(), "@broken-2099-01-01-000000");
        fs::create_dir(format!("{top}/{later}")).unwrap();
        let older = || an_older_one(&top, &earlier(&top).unwrap());
        assert_eq!((earlier(&top), older()), (Some(format!("{top}/{KEPT}")), None));
        assert_eq!(last_set_aside(&top).as_deref(), Some(KEPT));
        // the note names none that an undo could take: the last one by name
        let note = format!("{top}/@/{MARK}");
        let gone = "@broken-gone, which the last rollback set aside, isn't there anymore. @broken-2099-01-01-000000 is an older one.";
        for (text, said) in [
            ("", None),
            ("from restore point 1 at 10:00\n", None),
            ("from X; previous system: @broken-gone\n", Some(gone.to_string())),
            ("from X; previous system: @home\n", Some(gone.replace("@broken-gone", "@home"))),
        ] {
            fs::write(&note, text).unwrap();
            assert_eq!((earlier(&top), older()), (Some(format!("{top}/{later}")), said), "{text}");
            assert_eq!(last_set_aside(&top), None, "the rescue does not offer it: {text}");
        }
        fs::remove_file(&note).unwrap();
        assert_eq!((earlier(&top), older()), (Some(format!("{top}/{later}")), None));
    }

    /// A system that is broken may have lost the file that says how it starts.
    #[test]
    fn systemd_boot_is_asked_for_in_both_systems() {
        let t = crate::testutil::TempDir::new();
        let (st, _) = before(&t, false, Fake::default());
        let (cur, snap) = (format!("{}/@", st.top), format!("{}/@/.snapshots/1/snapshot", st.top));
        assert!(through_boot(&cur, &snap));
        fs::remove_file(at(&cur, boot::CMDLINE)).unwrap();
        assert!(through_boot(&cur, &snap) && through_boot(&snap, &cur));
        fs::remove_file(at(&snap, boot::CMDLINE)).unwrap();
        assert!(!through_boot(&cur, &snap));
    }

    // ---- what else may be at work

    #[test]
    fn one_runs_at_a_time() {
        let t = crate::testutil::TempDir::new();
        let lock = t.p("lock");
        let first = only_one(&lock).unwrap();
        assert!(only_one(&lock).unwrap_err().ends_with("; nothing was changed"));
        drop(first);
        soon(&|| only_one(&lock).is_ok());
    }

    /// Whether YES holds within a second: a program that another test starts holds a copy of every open file for a moment (between fork
    /// and exec).
    fn soon(yes: &dyn Fn() -> bool) {
        let mut tries = 0..100;
        while !yes() {
            assert!(tries.next().is_some());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn pacman_is_at_work_while_it_has_its_lock_open() {
        let t = crate::testutil::TempDir::new();
        let (running, next, other) = (t.p("top/@"), t.p("top/next"), t.p("disk2/other"));
        for d in [&running, &next, &other] {
            fs::create_dir_all(d).unwrap();
        }
        assert!(!busy(&running, &next));
        let lock = at(&running, PACMAN_LOCK);
        put(&lock, "");
        let open = fs::File::open(&lock).unwrap();
        assert!(busy(&running, &next) && !busy(&running, &other));
        // one that was killed left it
        drop(open);
        soon(&|| !busy(&running, &next));
        assert!(!sh::exists(&lock));
    }

    /// One that began before package transactions wait would write the running system's files to /boot, whichever system is @ then.
    #[test]
    fn nothing_changes_while_pacman_is_at_work() {
        // before the question. A dry run shows what would be done
        let t = crate::testutil::TempDir::new();
        let (mut st, _) = before(&t, false, Fake { busy_from: 1, ..Fake::default() });
        let look = |st: &St| checked(st, &format!("{}/@/.snapshots/1/snapshot", st.top), "restore point 1", "").is_ok();
        assert!(!look(&st));
        st.dry = true;
        assert!(look(&st));
        // one that has begun since
        for undo in [false, true] {
            let (t, fake) = (crate::testutil::TempDir::new(), Fake { busy_from: 1, ..Fake::default() });
            let (mut st, seen) = if undo { rolled_back(&t, true, fake) } else { before(&t, true, fake) };
            let (there, boot) = (names(&st.top), contents(&t.p("boot")));
            let done = if undo { put_last(&mut st, KEPT, ASIDE, true) } else { roll(&mut st, "1", FROM, KEPT, true) };
            assert_eq!(done, Err(1));
            assert_eq!((names(&st.top), contents(&t.p("boot"))), (there, boot), "{undo}");
            assert!(!seen.held());
            let last = seen.log.borrow().last().unwrap().clone();
            assert_eq!(last, format!("note {}; nothing was changed", update_end::BUSY));
        }
    }

    #[test]
    fn a_stop_before_the_answer_is_a_no() {
        let ask = |stop_at| confirm(&St { yes: true, ops: Box::new(Fake { stop_at, ..Fake::default() }), ..St::default() }, "?");
        assert_eq!((ask(0), ask(1)), (Ok(()), Err(1)));
    }

    // ---- each step of the switch failing in turn, on both loaders (LAB-145)

    /// The collection (.snapshots) and the swap subvolume are in the system at DIR.
    fn holds_both(dir: &str) {
        assert_eq!(fs::read_to_string(format!("{dir}/.snapshots/1/info.xml")).unwrap(), "1/info.xml", "the collection of restore points");
        assert_eq!(fs::read_to_string(format!("{dir}/swap/swapfile")).unwrap(), "swapfile", "the swap file");
    }

    fn which(dir: &str) -> String {
        fs::read_to_string(format!("{dir}/which")).unwrap()
    }

    /// A stand-in in which these steps fail (`Fake::fails`).
    fn failing(steps: &[(&str, usize)]) -> Fake {
        Fake { fails: steps.iter().map(|(begin, n)| (begin.to_string(), *n)).collect(), ..Fake::default() }
    }

    /// The step that moves the subvolume NAME from FROM to TO.
    fn moving(name: &str, from: &str, to: &str) -> String {
        format!("rename {from}/{name} {to}/{name}")
    }

    /// GRUB's modules in the system at DIR (its /boot a folder of its own).
    fn modules(dir: &str, text: &str) {
        let _ = fs::remove_file(format!("{dir}/boot"));
        put(&format!("{dir}/boot/grub/x86_64-efi/normal.mod"), text);
    }

    #[test]
    fn a_rollback_whose_switch_fails_puts_the_previous_system_back() {
        for sd in [true, false] {
            for step in ["flush", &format!("rename {NEXT} "), "exchange ", &moving(".snapshots", KEPT, "@")] {
                let t = crate::testutil::TempDir::new();
                let (mut st, seen) = before(&t, false, failing(&[(step, 1)]));
                let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
                assert_eq!(roll(&mut st, "1", FROM, KEPT, sd), Err(1), "{sd} {step}");
                assert_eq!(names(&top), ["@"], "{sd} {step}");
                previous_is_back(&top);
                assert_eq!(contents(&t.p("boot")), boot, "{sd} {step}");
                let last = seen.log.borrow().last().unwrap().clone();
                assert!(last.ends_with("nothing was changed") || last.ends_with("the system was put back as it was"), "{last}");
            }
            // the collection's place is taken in the snapshot, as in the row
            let t = crate::testutil::TempDir::new();
            let (mut st, _) = before(&t, false, Fake::default());
            let top = st.top.clone();
            put(&format!("{top}/@/.snapshots/1/snapshot/.snapshots/x"), "x");
            assert_eq!(roll(&mut st, "1", FROM, KEPT, sd), Err(1));
            assert_eq!(names(&top), ["@"], "{sd}");
            previous_is_back(&top);
        }
    }

    #[test]
    fn an_undo_whose_switch_fails_gives_both_systems_their_names_back() {
        for sd in [true, false] {
            for step in ["flush", "exchange ", &format!("rename {KEPT} "), &moving(".snapshots", ASIDE, "@")] {
                let t = crate::testutil::TempDir::new();
                let (mut st, _) = rolled_back(&t, false, failing(&[(step, 1)]));
                let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
                assert_eq!(put_last(&mut st, KEPT, ASIDE, sd), Err(1), "{sd} {step}");
                assert_eq!(names(&top), ["@", KEPT], "{sd} {step}");
                assert_eq!((which(&format!("{top}/@")).as_str(), which(&format!("{top}/{KEPT}")).as_str()), ("copy", "previous"));
                holds_both(&format!("{top}/@"));
                assert_eq!(contents(&t.p("boot")), boot, "{sd} {step}");
            }
        }
        // its own name cannot come back: that is said, and the system is back all the same
        let t = crate::testutil::TempDir::new();
        let back = format!("rename {ASIDE} ");
        let (mut st, seen) = rolled_back(&t, false, failing(&[(&moving(".snapshots", ASIDE, "@"), 1), (&back, 1), (&back, 2)]));
        let top = st.top.clone();
        assert_eq!(put_last(&mut st, KEPT, ASIDE, false), Err(1));
        assert_eq!((names(&top), which(&format!("{top}/@"))), (vec!["@".into(), ASIDE.to_string()], "copy".into()));
        assert!(seen.log.borrow().last().unwrap().contains(&format!("couldn't move {ASIDE} back to {KEPT}: ")));
    }

    #[test]
    fn on_grub_the_modules_are_carried_before_the_switch_and_a_failure_changes_nothing() {
        let new = "x86_64-efi.labyrinth-new";
        for fake in
            [Fake::default(), Fake { copy_fails: true, ..Fake::default() }, failing(&[(&format!("rename {NEXT}/boot/grub/{new}"), 1)])]
        {
            let works = !fake.copy_fails && fake.fails.is_empty();
            let t = crate::testutil::TempDir::new();
            let (mut st, _) = before(&t, false, fake);
            let top = st.top.clone();
            modules(&format!("{top}/@"), "now");
            modules(&format!("{top}/@/.snapshots/1/snapshot"), "then");
            let module = |sys: &str| fs::read_to_string(format!("{top}/{sys}/boot/grub/x86_64-efi/normal.mod")).unwrap();
            assert_eq!(roll(&mut st, "1", FROM, KEPT, false).is_ok(), works);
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
        let (mut st, _) = rolled_back(&t, false, Fake { copy_fails: true, ..Fake::default() });
        let top = st.top.clone();
        modules(&format!("{top}/@"), "now");
        modules(&format!("{top}/{KEPT}"), "then");
        assert_eq!(put_last(&mut st, KEPT, ASIDE, false), Err(1));
        assert_eq!(names(&top), ["@", KEPT]);
        assert_eq!(fs::read_to_string(format!("{top}/{KEPT}/boot/grub/x86_64-efi/normal.mod")).unwrap(), "then");
        holds_both(&format!("{top}/@"));
    }

    /// The systems changed places and their boot files did not: @ is the copy already, and /boot has the kernels of the one set aside.
    #[test]
    fn a_rollback_once_more_after_a_power_cut_leaves_no_image_of_a_kernel_that_the_system_lacks() {
        let t = crate::testutil::TempDir::new();
        let (mut st, _) = rolled_back(&t, false, Fake::default());
        boot_partition(&t);
        // (to the stand-in, what a rollback sets aside is the previous system)
        put(&format!("{}/@/which", st.top), "previous");
        // another distribution's system beside it, whose files on the same /boot stay
        system(&format!("{}/@other", st.top), "other", &[("linux-other", "6.18.0-1-other")], &t.p("boot"));
        put(&t.p("boot/vmlinuz-linux-other"), "kernel");
        assert!(roll(&mut st, "1", FROM, "@broken-2026-12-18-101500", true).is_ok());
        let files: Vec<String> = contents(&t.p("boot")).into_iter().map(|f| f.0).collect();
        assert_eq!(files, ["EFI/Linux/labyrinth-linux-cachyos.efi", "loader/loader.conf", "vmlinuz-linux-cachyos", "vmlinuz-linux-other"]);
    }

    /// An undo writes into the kept system itself, so a cut can leave the modules that were still being copied there.
    #[test]
    fn modules_that_an_undo_was_copying_when_the_power_went_are_not_taken_for_whole_ones() {
        let t = crate::testutil::TempDir::new();
        let (mut st, _) = rolled_back(&t, false, Fake::default());
        let top = st.top.clone();
        modules(&format!("{top}/@"), "now");
        modules(&format!("{top}/{KEPT}"), "then");
        put(&format!("{top}/{KEPT}/boot/grub/x86_64-efi.labyrinth-new/half.mod"), "half");
        assert_eq!(put_last(&mut st, KEPT, ASIDE, false), Ok(None));
        assert_eq!(contents(&format!("{top}/@/boot/grub")), [("x86_64-efi/normal.mod".to_string(), b"now".to_vec())]);
    }

    #[test]
    fn a_swap_subvolume_that_cannot_move_stays_behind_and_the_run_finishes() {
        for sd in [true, false] {
            let t = crate::testutil::TempDir::new();
            let (mut st, seen) = before(&t, false, failing(&[(&moving(SWAP, KEPT, "@"), 1)]));
            let top = st.top.clone();
            assert!(roll(&mut st, "1", FROM, KEPT, sd).is_ok(), "{sd}");
            assert_eq!(names(&top), ["@", KEPT]);
            assert_eq!(which(&format!("{top}/@")), "copy");
            assert!(Path::new(&format!("{top}/@/.snapshots/1/info.xml")).is_file());
            assert!(Path::new(&format!("{top}/{KEPT}/swap/swapfile")).is_file());
            assert!(seen.log.borrow().iter().any(|l| l.starts_with(&format!("note the swap subvolume stays in {KEPT}"))), "{sd}");
        }
    }

    /// Version 1.1.0 leaves the swap file in the system that it sets aside; hibernation set up again makes another one.
    #[test]
    fn an_undo_to_a_system_with_a_swap_file_of_its_own_leaves_the_other_one() {
        for (sd, both) in [(true, true), (false, true), (true, false)] {
            let t = crate::testutil::TempDir::new();
            let (mut st, seen) = rolled_back(&t, false, Fake::default());
            let top = st.top.clone();
            let _ = fs::remove_dir(format!("{top}/{KEPT}/{SWAP}"));
            nested(&format!("{top}/{KEPT}"), SWAP, "its-own");
            if !both {
                fs::remove_dir_all(format!("{top}/@/{SWAP}")).unwrap();
            }
            assert!(put_last(&mut st, KEPT, ASIDE, sd).is_ok(), "{sd}");
            assert!(sh::exists(&format!("{top}/@/{SWAP}/its-own")), "{sd}");
            assert_eq!(sh::exists(&format!("{top}/{ASIDE}/{SWAP}/swapfile")), both, "{sd}");
            assert_eq!(super::left::behind(&st), "", "{sd}: @ has one");
            let of_its_own = format!("note the system has its own swap file. The one in {ASIDE} stays there until ");
            assert_eq!((seen.count(&of_its_own), seen.count("note the swap subvolume stays in ")), (usize::from(both), 0), "{sd}");
        }
    }

    /// The same undo when its end fails: each system has its own still, and nothing is said of a file that has to be moved.
    #[test]
    fn an_undo_between_two_systems_with_a_swap_file_each_that_fails_leaves_both_where_they_are() {
        for (sd, steps, place) in
            [(true, &[("flush", 2)][..], "@"), (false, &[("flush", 2)], "@"), (false, &[("flush", 2), ("exchange ", 2)], KEPT)]
        {
            let t = crate::testutil::TempDir::new();
            let (mut st, seen) = rolled_back(&t, false, failing(steps));
            let top = st.top.clone();
            let _ = fs::remove_dir(format!("{top}/{KEPT}/{SWAP}"));
            nested(&format!("{top}/{KEPT}"), SWAP, "its-own");
            assert_eq!(put_last(&mut st, KEPT, ASIDE, sd), Err(1), "{steps:?}");
            let last = seen.log.borrow().last().unwrap().clone();
            assert!(!last.contains(SWAP) && !last.contains("finish"), "{steps:?}: {last}");
            assert!(place != "@" || last.contains("the system was put back as it was"), "{steps:?}: {last}");
            let other = if place == "@" { KEPT } else { "@" };
            assert!(
                sh::exists(&format!("{top}/{place}/{SWAP}/swapfile")) && sh::exists(&format!("{top}/{other}/{SWAP}/its-own")),
                "{steps:?}"
            );
        }
    }

    #[test]
    fn a_nested_subvolume_that_cannot_go_back_does_not_keep_the_previous_system_away() {
        for name in [".snapshots", SWAP] {
            let t = crate::testutil::TempDir::new();
            let (mut st, seen) = before(&t, false, Fake { fails: vec![(moving(name, "@", KEPT), 1)], ..no_exchange() });
            let (top, boot) = (st.top.clone(), contents(&t.p("boot")));
            assert_eq!(roll(&mut st, "1", FROM, KEPT, true), Err(1));
            assert_eq!(names(&top), ["@", NEXT], "the copy that holds {name} is not deleted");
            assert_eq!(which(&format!("{top}/@")), "previous", "the system whose kernel is on /boot");
            assert_eq!(contents(&t.p("boot")), boot);
            assert!(Path::new(&format!("{top}/{NEXT}/{name}/{SUBVOLUME}")).is_file());
            let last = seen.log.borrow().last().unwrap().clone();
            let moves = format!(", so it stays in {NEXT}; 'run0 labyrinth-rollback finish' moves it into the system");
            assert!(last.contains(&moves) && !last.contains("couldn't be deleted"), "{last}");
            // `status` says it again
            let left = super::left::behind(&st);
            assert!(left.contains(&format!(" stays in {NEXT}/{name}")), "{left}");
            assert!(left.contains(&format!("deleting {NEXT} would delete ")), "{left}");
            assert_eq!(left.matches("To move it:").count(), 1, "only what @ does not have: {left}");
            // moved, nothing is left to say
            sh::rename_new(&format!("{top}/{NEXT}/{name}"), &format!("{top}/@/{name}")).unwrap();
            assert_eq!(super::left::behind(&st), "");
        }
    }

    #[test]
    fn status_knows_of_a_rollback_whose_previous_system_could_not_be_put_back() {
        let note = |st: &St, sys: &str| fs::read_to_string(format!("{}/{sys}/{MARK}", st.top)).ok();
        let collection = moving(".snapshots", KEPT, "@");
        // the copy stays @: the note is in it
        let t = crate::testutil::TempDir::new();
        let (mut st, _) = before(&t, false, failing(&[(&collection, 1), ("exchange ", 2)]));
        assert_eq!(roll_to_the_end(&mut st, "1", FROM, KEPT, false), Err(1));
        assert_eq!(which(&format!("{}/@", st.top)), "copy");
        let text = note(&st, "@").unwrap();
        assert!(text.starts_with(&format!("from {FROM} at ")) && text.ends_with(&format!("previous system: {KEPT}\n")), "{text}");
        assert_eq!(note(&st, KEPT), None);
        // the previous system is @ again, or was never moved: no note
        for step in [collection.as_str(), "exchange "] {
            let t = crate::testutil::TempDir::new();
            let (mut st, seen) = before(&t, false, failing(&[(step, 1)]));
            assert_eq!(roll_to_the_end(&mut st, "1", FROM, KEPT, false), Err(1));
            assert_eq!((names(&st.top), note(&st, "@")), (vec!["@".to_string()], None));
            assert_eq!(seen.count("note couldn't write"), 0, "{:?}", seen.log.borrow());
        }
    }

    #[test]
    fn status_says_that_the_menu_has_another_systems_kernels() {
        for stick in [false, true] {
            let t = crate::testutil::TempDir::new();
            let (mut st, _) = before(&t, false, Fake { stick, ..Fake::default() });
            roll_to_the_end(&mut st, "1", FROM, KEPT, true).unwrap();
            let (system, running) = (format!("{}/@", st.top), format!("{}/{KEPT}", st.top));
            assert_eq!(other_kernels(&st, &running), "");
            // the systems change places, and the boot files do not (6.18 is in the menu; the previous one has 6.19 and 6.12)
            sh::rename_exchange(&system, &running).unwrap();
            assert_eq!(other_kernels(&st, &running), if stick { "" } else { OTHER_KERNELS });
            // the same menu, and nobody made a rollback: the system that runs has new kernels, whose images were not made
            assert_eq!(other_kernels(&st, &system), "");
        }
    }

    #[test]
    fn when_the_previous_system_cannot_be_put_back_the_partition_keeps_a_whole_system() {
        // the copy stays @, with what it needs
        for sd in [true, false] {
            let t = crate::testutil::TempDir::new();
            // on GRUB only the collection's move can fail once @ changed
            let fake =
                if sd { no_exchange() } else { failing(&[(&moving(".snapshots", KEPT, "@"), 1), (&moving(".snapshots", KEPT, "@"), 2)]) };
            let mut fails = fake.fails.clone();
            fails.push(("exchange ".into(), 2));
            let (mut st, seen) = before(&t, false, Fake { fails, ..fake });
            let top = st.top.clone();
            if !sd {
                // what a system on GRUB does not have
                fs::remove_file(format!("{top}/@{}", boot::CMDLINE)).unwrap();
            }
            assert_eq!(roll(&mut st, "1", FROM, KEPT, sd), Err(1));
            assert_eq!(names(&top), ["@", KEPT], "{sd}");
            assert_eq!((which(&format!("{top}/@")).as_str(), which(&format!("{top}/{KEPT}")).as_str()), ("copy", "previous"));
            holds_swap_and(&top, sd);
            let last = seen.log.borrow().last().unwrap().clone();
            assert!(last.contains(&format!("The previous system is {KEPT} on /dev/test")), "{last}");
            assert_eq!(last.contains("/boot still holds its boot files"), sd, "{last}");
            assert_eq!(last.contains(&format!("so it stays in {KEPT}")), !sd, "{last}");
        }
    }

    /// After a fault the kernel writes nothing more to a btrfs. What the names were changed to is in memory only then.
    #[test]
    fn once_the_disk_takes_no_more_writes_nothing_can_be_put_back_and_nothing_has_to_be() {
        for (undo, step) in [("flush", 2), ("rename ", 2), ("rename ", 3)].into_iter().flat_map(|s| [(false, s), (true, s)]) {
            let t = crate::testutil::TempDir::new();
            let fake = Fake { ends: Some((step.0.into(), step.1)), ..Fake::default() };
            let (mut st, seen) = if undo { rolled_back(&t, false, fake) } else { before(&t, false, fake) };
            let boot = contents(&t.p("boot"));
            let done = if undo { put_last(&mut st, KEPT, ASIDE, true) } else { roll(&mut st, "1", FROM, KEPT, true) };
            assert_eq!((done, contents(&t.p("boot"))), (Err(1), boot), "{undo} {step:?}");
            let log = seen.log.borrow();
            let last = log.last().unwrap();
            assert!(last.contains("after a restart, the system should be as it was before"), "{last}");
            assert!(last.contains(&format!("the previous system is {}", if undo { ASIDE } else { KEPT })), "{last}");
            assert!(last.contains("/boot still holds its boot files") && !last.contains("stays in"), "{last}");
            assert!(log[log.len() - 2].starts_with("exchange "), "nothing more is tried: {log:?}");
        }
    }

    /// /boot takes none of the new files, and then the whole disk ends while the systems are put back. It has the change by then.
    #[test]
    fn a_disk_that_ends_once_the_change_is_on_it_has_the_other_system() {
        // (nothing can be moved back, nor the name given back, nor the systems exchanged; or all is done, and not written)
        for (undo, step) in
            [("rename ", 4), ("rename ", 6), ("exchange ", 2), ("flush", 3)].into_iter().flat_map(|s| [(false, s), (true, s)])
        {
            let t = crate::testutil::TempDir::new();
            let fake = Fake { ends: Some((step.0.into(), step.1)), ..Fake::default() };
            fake.disk.fails.set("exchange");
            let (mut st, seen) = if undo { rolled_back(&t, false, fake) } else { before(&t, false, fake) };
            let boot = contents(&t.p("boot"));
            let done = if undo { put_last(&mut st, KEPT, ASIDE, true) } else { roll(&mut st, "1", FROM, KEPT, true) };
            assert_eq!((done, contents(&t.p("boot"))), (Err(1), boot), "{undo} {step:?}");
            assert!(seen.flushes.borrow().last().unwrap().1 != undo, "it has the other system");
            let log = seen.log.borrow();
            let last = log.last().unwrap();
            assert!(
                last.contains("after a restart, your computer uses the system that was meant to start next, and it might not start"),
                "{last}"
            );
            let aside = if undo { ASIDE } else { KEPT };
            let named = [format!("The previous system is {aside} on /dev/test"), format!("(the previous one is {aside} then)")];
            assert!(named.iter().any(|n| last.contains(n)), "by the name that the disk has: {last}");
            // on the disk that is the previous system
            assert!(!last.contains("delete") && seen.count("delete ") == 0, "{log:?}");
        }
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
        let collection = moving(".snapshots", KEPT, "@");
        for (sd, step) in [(true, collection.as_str()), (false, &collection), (true, "exchange "), (false, "exchange ")] {
            let t = crate::testutil::TempDir::new();
            let (mut st, seen) = before(&t, false, Fake { delete_fails: true, ..failing(&[(step, 1)]) });
            let top = st.top.clone();
            assert_eq!(roll(&mut st, "1", FROM, KEPT, sd), Err(1));
            // (the name by which the next rollback finds it)
            assert_eq!(names(&top), ["@", NEXT], "{sd} {step}");
            previous_is_back(&top);
            assert!(seen.log.borrow().last().unwrap().contains("couldn't be deleted (the next rollback deletes it)"));
        }
        // nor get its own name again
        let t = crate::testutil::TempDir::new();
        let fake = failing(&[(&moving(".snapshots", KEPT, "@"), 1), (&format!("rename {KEPT} "), 1)]);
        let (mut st, seen) = before(&t, false, Fake { delete_fails: true, ..fake });
        assert_eq!(roll(&mut st, "1", FROM, KEPT, false), Err(1));
        assert_eq!(names(&st.top), ["@", KEPT]);
        previous_is_back(&st.top);
        assert!(own_copy(&st.top, KEPT));
        assert!(seen.log.borrow().last().unwrap().contains("couldn't be deleted (it isn't an earlier system, so you can delete it)"));
    }

    #[test]
    fn a_note_that_cannot_be_written_is_said_and_the_run_goes_on() {
        let t = crate::testutil::TempDir::new();
        let (mut st, seen) = before(&t, false, Fake::default());
        let p = format!("{}/{NEXT}/{MARK}", st.top);
        fs::create_dir(format!("{}/{NEXT}", st.top)).unwrap();
        mark(&mut st, "from restore point 1\n");
        assert_eq!(fs::read_to_string(&p).unwrap(), "from restore point 1\n");
        assert!(seen.log.borrow().is_empty());
        // a folder in its place
        fs::remove_file(&p).unwrap();
        fs::create_dir(&p).unwrap();
        mark(&mut st, "from restore point 1\n");
        let log = seen.log.borrow();
        assert!(log[0].starts_with("note couldn't write ") && log[0].contains("won't show this rollback"), "{log:?}");
        // one that came with the snapshot is about another rollback (nothing can be written to this place)
        fs::remove_dir(&p).unwrap();
        std::os::unix::fs::symlink("/dev/full", &p).unwrap();
        drop(log);
        mark(&mut st, "from restore point 1\n");
        assert_eq!(seen.count("note couldn't write "), 2);
        assert!(fs::symlink_metadata(&p).is_err());
    }

    #[test]
    fn nothing_is_mounted_read_write_while_an_image_waits_or_cannot_be_ruled_out() {
        let image = || Found::Image("the swap file /swap/swapfile".into(), hibernation::Place::File("/x".into()));
        let unknown = || Found::Unknown("the swap file can't be read".into());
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
            assert!(st.top.is_empty(), "{how:?}");
        }
    }

    /// From the USB stick, the lines go into the log of the system on the disk: the stick's own is gone at the restart (LAB-89).
    #[test]
    fn a_rollback_from_the_stick_is_in_the_systems_own_log() {
        let (disk, stick) = (crate::testutil::TempDir::new(), crate::testutil::TempDir::new());
        let (top, own) = (disk.p("top"), stick.p("var/log/labyrinth-rollback.log"));
        fs::create_dir_all(format!("{top}/@/etc")).unwrap();
        fs::create_dir_all(format!("{top}/{KEPT}/etc")).unwrap();
        fs::create_dir_all(stick.p("var/log")).unwrap();
        assert_eq!(installed_log(&stick.p(""), &top), None, "a system without @log");
        put(&format!("{top}/@log/labyrinth-rollback.log"), "2026-12-01 10:00:00 undo done\n");
        let log = installed_log(&stick.p(""), &top).unwrap();
        for running in ["@", KEPT] {
            assert_eq!(installed_log(&format!("{top}/{running}"), &top), None, "it runs: /var/log is @log");
        }
        write_log(Some(&log), &own, "undo: one");
        let text = fs::read_to_string(format!("{top}/@log/labyrinth-rollback.log")).unwrap();
        let line = text.strip_prefix("2026-12-01 10:00:00 undo done\n").unwrap();
        assert!(line.ends_with(&format!(" {} undo: one\n", sh::date("%z"))) && !sh::exists(&own), "{line}");
        // it cannot be written, and the running system's own
        write_log(Some(&format!("{top}/gone/log")), &own, "undo: two");
        write_log(None, &own, "undo: three");
        let lines = fs::read_to_string(&own).unwrap();
        assert!(lines.contains(" undo: two\n") && lines.ends_with(" undo: three\n") && !lines.contains(&sh::date("%z")), "{lines}");
    }

    #[test]
    fn the_restart_is_awaited_only_by_the_system_set_aside() {
        let t = crate::testutil::TempDir::new();
        let (running, next, other, mark) = (t.p("top/running"), t.p("top/next"), t.p("disk2/other"), t.p("pending"));
        for d in [&running, &next, &other] {
            fs::create_dir_all(d).unwrap();
        }
        // not for a rollback on another disk, or from the rescue stick
        assert!(runs_beside(&running, &next) && !runs_beside(&running, &other) && !runs_beside(&other, &next));
        let says = || fs::read_to_string(&mark).ok();
        let hold = |next: &str, what: &str| hold(&mark, &running, next, what);
        assert_eq!((hold(&other, "a rollback there"), says()), (None, None));
        let first = hold(&next, "the rollback to restore point 7").unwrap();
        assert!(waits(&mark, &running, &next));
        assert_eq!(says().unwrap(), "the rollback to restore point 7\n");
        assert!(!waits(&mark, &other, &next), "the mark is not this system's to change");
        // an undo that does not succeed: it is still the rollback that is waited for
        let second = hold(&next, "the undo").unwrap();
        assert_eq!(says().unwrap(), "the undo\n");
        unhold(&mark, None);
        assert_eq!(says().unwrap(), "the undo\n", "one that did not hold them");
        unhold(&mark, Some(second));
        assert_eq!(says().unwrap(), "the rollback to restore point 7\n");
        // one that puts the running system back: nothing waits any more
        hold(&next, "the undo");
        assert!(!waits(&mark, &running, &running));
        assert_eq!(says(), None);
        // and a first rollback that does not succeed
        unhold(&mark, Some(first));
        assert_eq!(says(), None);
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
        let secure = |on: bool, keys: bool| Secure { on, keys, others: false, own: |_, _| Ok(None) };
        let refused = |line: &str, on: bool| boot_check(line, &root, "restore point 7", ". Others", secure(on, false)).unwrap_err();
        assert_eq!(
            refused(line, false),
            "restore point 7 is from before the system started through systemd-boot (it has no /etc/kernel/cmdline), so it can't start; \
             nothing was changed. Others"
        );
        boot::test_system(&root, "labyrinth", &[]);
        put(&format!("{root}{}", boot::CMDLINE), line);
        assert_eq!(refused(line, false), "restore point 7 can't start: it has no kernel; nothing was changed. Others");
        boot::test_system(&root, "labyrinth", &[("linux-cachyos", "6.18.1-2-cachyos")]);
        let why = "restore point 7 can't start: Secure Boot is on, and there are no keys to sign its images with; nothing was changed";
        assert_eq!(refused(line, true), format!("{why}. Others"));
        let step = |plan: &boot_files::Plan| boot_step(plan, &root, None);
        let place = "boot files replace the ones on /boot";
        let checked = |on: bool, keys: bool| step(&boot_check(line, &root, "restore point 7", "", secure(on, keys)).unwrap());
        assert_eq!(checked(false, false), format!("{place}: {COPY_MADE} {UNSIGNED}"));
        // (it has none itself: it gets those of the present system)
        assert_eq!([checked(true, true), checked(false, true)], [(); 2].map(|()| format!("{place}: {COPY_MADE} {SIGNED}")));
        // one that nobody has mounted gets the file check of a start before it is; what is in use, and what cannot be told, does not
        let check = ". /boot isn't mounted, so it's checked first, and repaired if possible";
        for (fstab, gets) in [
            ("/dev/null /boot vfat umask=0077 0 2", true),
            ("/dev/null /boot ext4 rw 0 2", false),
            ("/dev/none /boot vfat umask=0077 0 2", false),
            ("UUID=1 / btrfs subvol=@ 0 0", false),
        ] {
            put(&format!("{root}/etc/fstab"), fstab);
            assert_eq!(unchecked(&root), gets.then(|| "/dev/null".to_string()), "{fstab}");
            assert_eq!(checked(true, true), format!("{place}: {COPY_MADE} {SIGNED}{}", if gets { check } else { "" }), "{fstab}");
        }
        // an older version started from the boot menu: /boot is read-only there
        let older = "root=UUID=1 rootflags=subvol=@/.snapshots/5/snapshot quiet ro systemd.volatile=overlay noresume";
        let said = refused(older, false);
        assert!(said.starts_with("you're using a restore point") && !said.ends_with("Others"), "{said}");
    }
}
