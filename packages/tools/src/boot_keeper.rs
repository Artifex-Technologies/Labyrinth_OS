//! labyrinth-boot-keeper: the unified kernel images on a system that starts through systemd-boot (src/boot.rs), its own and
//! those of the boot menu's older versions, and what keeps such a version from changing the system it is older than. Its help
//! is src/doc/labyrinth-boot-keeper.txt. The system's own images (`image`, `check` and `removed`) are in
//! src/boot_keeper/images.rs, systemd-boot and the memory tester (`loader` and `programs`) in src/boot_keeper/programs.rs.
//! `check` also looks after the keys for Secure Boot (src/sbctl/keys.rs) and the memory tester.
//!
//! `sync` gives the two newest snapshots from before an update (snapper's kind "pre", which labyrinth-snapshot takes before every
//! package transaction) an entry in the boot menu each, with one unified kernel image (UKI) per kernel the snapshot holds;
//! the fresh-install snapshot fills in while there are fewer than two. Hourly snapshots and Settings' restore points get
//! none, nor does a kernel whose start-up image could not start (`boot::Uki::starts`).
//! A snapshot's UKI is built from the snapshot's own files: its kernel, its start-up image (/var/lib/labyrinth/boot),
//! its os-release and its own command line; only the stub (`boot::STUB`) and, in a signed one for an encrypted disk, the check of the
//! disk (src/own_disk.rs) are the running system's, so that a fix of either reaches the older versions too. The command line has the root on the snapshot
//! (`rootflags=subvol=@/.snapshots/N/snapshot`), its file system mounted read-only (`ro` in place of `rw`),
//! `systemd.volatile=overlay` (the snapshot stays as it is; what the session writes is lost at shutdown), `noresume` and when it was
//! taken (`taken`, for the desktop to say). Its
//! entry is /boot/loader/entries/snapshot-N-<kernel>.conf with `sort-key <id>-snapshot-older`, so the snapshots follow
//! the system's own UKIs (sort-key <id>) in the menu and never become its default, and `version N`, the newest first and of each the
//! main kernel before the others (`boot::menu_version`). Its title says when the snapshot was taken and what the packages' change after it was (`title`); its file is
//! /boot/snapshots/N-<kernel>.efi, never under /boot/EFI/Linux (systemd-boot lists every file there as an entry of its
//! own). No snapshot has a folder of its own there: a power cut does the most harm while a folder is made or deleted
//! (boot/fat.rs). Yggdrasil's installer relies on that shape (docs/CONTRACTS.md). The UKI is signed with `sbctl sign -o`
//! when sbctl's keys are there, in a folder on the root, and with them no unsigned one gets to /boot (one made before the
//! keys were there is built again, signed). Files are written and deleted as boot/fat.rs does it, on a /boot that the file
//! check finds sound, and an entry never names an image that is not on the disk: the image comes first and the entry goes
//! first. Entries of this system's that are no longer wanted go, and so does one whose UKI is not the one its snapshot
//! gives now, which is then built again: an earlier keeper built it differently, or its number is another snapshot's now.
//! While the stub or the program that checks the disk is missing or incomplete, as for a moment in an update of their packages, that
//! can't be told: then a whole UKI of that snapshot, unchanged since it was signed, stays until the next run. And when an update brought
//! another stub or check, such a UKI stays until the new one has taken its place; where /boot has no room for both, it goes first, and
//! the older snapshot's before the newer one's. So does one that the firmware refuses while Secure Boot is on, if new ones can be signed
//! with keys that it has (`refused`): that one is no way back.
//! snapper numbers a new snapshot after the highest number among its snapshots and the folders in /.snapshots, and with
//! UNIQUE_NUMBERS (on in snapper's default configuration, which the install uses) it keeps the folder of the
//! highest-numbered snapshot it deletes, emptied, until it makes the next one, so a number never comes back; it does when
//! that setting is off or such a folder was removed by hand. Files under /boot/snapshots that no entry names (by any of its
//! file lines) go too. A file is built only when /boot keeps room afterwards for all of the system's own UKIs once more
//! (`boot::reserve`), so that the next kernel update and a rollback still fit. When there is less later on, the older one of the two
//! snapshots leaves the menu (`room`).
//! A folder /boot/rollback/<name> (rollbacks of an earlier version kept the files they replaced there) goes
//! once the subvolume of that name is gone, before that room is reckoned; when it is too little, the keeper says how much
//! such folders still hold.
//!
//! Two things start `sync` (labyrinth-boot-keeper.service). snapper runs the programs in its plugin folder after every
//! snapshot it makes, changes or deletes, the hourly ones and its clean-up's included, and the package links this program
//! there (`PLUGIN`): under that name it asks systemd to start the service, without waiting, and exits 0 (`plugin`). That
//! covers the newest snapshot deleted, which changes no entry of /.snapshots (its folder stays, see above). A path unit
//! starts it when an entry of /.snapshots changes, also when snapper is not the one that changed it (a snapshot's folder
//! removed by hand). `sync` waits for a snapshot snapper is still making (a folder made less than a minute ago without its
//! info.xml or subvolume; a folder kept after a delete is as old as its snapshot), and goes over the snapshots again while
//! they changed during its run (made, deleted, or made again under a number), five times at most. systemd merges a start asked
//! for while the service runs into that run, which may have looked for the last time already. So the plugin leaves a mark first
//! (`CHANGED`), and so do a `sync` whose snapshots still change after the fifth time and `check` at each start: the service takes
//! the mark away before it runs `sync`, and the path unit starts it again when there is one after a run. Without /.snapshots it
//! leaves the entries as they are: a rollback (or its undo) moves the collection out of the running system into the one that
//! starts next and runs the keeper in that one, and the path unit starts the running system's keeper too. When the older version that
//! was chosen for the next start alone (boot_keeper/once.rs) is not in the menu any more, a `sync` cancels that choice at its end.
//!
//! `hide` takes the older versions out of the menu before the system hibernates, and `show` brings them back (boot_keeper/hidden.rs).
//!
//! `preset` writes the preset (boot::uki_preset) for each installed kernel that has none: a pacman hook runs it after a
//! kernel is installed and before mkinitcpio's own hook, which would otherwise write mkinitcpio's stock preset, whose start-up
//! image no main image is made of. With it come the kernel's copy on the root and the script by which mkinitcpio gives each
//! start-up image to `image`. A kernel whose preset mkinitcpio's remove hook saved as <kernel>.preset.pacsave before the
//! transaction (its version changed, or it was removed and is installed again) gets that one back first, as mkinitcpio's own
//! hook would give it: that hook finds a preset once this one ran and would leave the .pacsave behind. A preset that an earlier
//! version wrote becomes the present one; the package's scriptlet runs this for that reason too. One that somebody changed stays.
//! `leave` runs before the package goes: the presets become ones with which mkinitcpio makes both images itself.
//!
//! `guard` is there for an older version that starts although the system is hibernated, because `hide` could not do its
//! work. It runs (from labyrinth-boot-guard.service) at the start of a session from a snapshot entry, before the local file
//! systems are mounted: the session mounts /home, /var/log and /var/cache read-write, on the same file system as the system
//! it is older than. When that system was hibernated, the next normal start would take up a memory image over file systems
//! that changed after it was written. So the guard restarts the computer instead, without writing anything itself (the
//! start-up image has mounted the file system before it, read-only, which replays btrfs' log: that write the guard does not
//! prevent); the hibernated system then comes back from the menu's default, and an older version can be started after it
//! was shut down normally.
//!
//! Two things tell the guard. systemd's note in the firmware names the place it hibernated to (`hibernation::noted`): an image
//! there, or a place that cannot be read, restarts the computer. Neither goes on for ever: the normal start removes the note
//! (systemd-hibernate-clear.service, which the guard's unit comes before, so that the note is there still). The exception is a
//! `resume=` on the system's line that names a disk which is gone: the normal start waits for that one without a limit, and only
//! a start of the USB stick removes the note then, as the words say. Without a note, or with no image at its place, the guard
//! looks in the swap areas that the system's fstab names (`hibernation::look_at`, in the subvolume of the system that the started
//! version belongs to, and unlike the rescue and the rollback in no other one), and an image restarts the computer. When one of those cannot
//! be read, the guard says so and the session goes on: on a system whose swap can never be read no older version could be started
//! otherwise. The older version turns on no swap on a disk that fstab or its line names (`boot::snapshot_line`), which would erase
//! an image.
//!
//! A session with systemd.volatile whose root is no snapshot is the system itself, set up by hand to forget what is written: the
//! guard leaves it alone. An image that such a start did not take up is nothing that another restart would.
//!
//! When the default that the firmware keeps for the menu is not one of the system's own unified kernel images (an older version's
//! entry or another system, made the default with the `d` key, or `@saved`, which starts the entry started last), the guard first
//! points the next start alone at those (`bootctl set-oneshot '<id>-*.efi'`), so it does not restart into the older version again
//! and again. A default written into loader.conf by hand is not seen: /boot is not mounted yet. What the guard says stays on the
//! screen for some seconds, over the boot screen (`show`).
//!
//! `hold` runs from a pacman hook before every package transaction: while a rollback or its undo on systemd-boot waits for the
//! restart (labyrinth-rollback's mark, `rollback::PENDING`, in /run), it says so and exits 75 (`package_hold::STOP`), the one end
//! that stops the transaction. The running system and the one that starts next share /boot until then, and an update here would
//! write the running system's kernel and start-up images over those of the system that starts next. The mark is written on
//! systemd-boot only. It does the same in an older version started from the boot menu, with either boot loader, where
//! pacman's database is mounted from elsewhere (`database_stays`).
//!
//! `mounted` runs from a pacman hook before a transaction that has a kernel's files or other ones for /boot. A start goes on without a
//! /boot that cannot be mounted (`go_on_without`). An update would then take the old kernel away and write into the empty folder below, and
//! the computer would start with an image whose modules are gone. So it exits 75 too, before anything has changed. Every other update goes on.
//!
//! `look` is asked at every start before systemd's file check of /boot and of the EFI partition (labyrinth-boot-generator writes that
//! into the check's service). That check has no time limit and may be writing, so nothing ends it. On the damage that keeps it busy for
//! hours (boot/fat.rs, `LIMIT`) the start would stand still with it. `look` makes the same check without writing, for a minute at most.
//! When that does not come to its end, systemd leaves its own out and mounts the partition as it is, which it also does with damage that
//! its check gives up on. So the computer starts, and everything of ours that writes there finds the damage again (`fat::sound`).
//!
//! On a system that starts through GRUB (no /etc/kernel/cmdline) every command but `look`, `mounted` and `hold` does nothing and exits 0,
//! and `guard` works in an older version there too (grub_snapshots.rs has which ones have it). In a session from
//! a snapshot entry (systemd.volatile on the kernel command line) only `hold`, `mounted`, `guard` and `look` do their work;
//! labyrinth-boot-generator (`generator_main`) mounts /boot, /efi and /boot/efi read-only there, and keeps two of systemd's services
//! from failing for that and for the overlay (`OLDER_SERVICES`). So `image` exits 1 there, and `loader` too. `image` does
//! so whenever it could not make the image that it is asked for, and mkinitcpio ends with an error then; `loader` when
//! bootctl must not copy the systemd-boot that the system has. `check`, `programs` and `removed` exit 1 when something of
//! theirs is not as it should be afterwards. `sync` exits 1 when it could not begin its work, on a damaged /boot for one,
//! so that the rescue and a rollback can say that the older versions are missing (the units take that for a normal end);
//! when only one version could not be made, it says why and exits 0. `hide`, `show` and `guard` exit 0 also when they could
//! not do their work; only when a hibernated system could not be started again does `guard` never return, so that the
//! older version does not go on. `preset` exits 1 when a preset could not be put back or written, which pacman shows.

mod hidden;
mod images;
pub mod new_keys;
pub mod once;
pub mod programs;

use crate::boot::fat::{self, Disk, Sound};
use crate::boot::{self, at, fstab_fields, placed, Loader, Preset};
use crate::bootfinish::MEMTEST_ENTRY;
use crate::hibernation::{self, Found};
use crate::own_disk::{self, Own, Refused};
use crate::package_hold;
use crate::rollback::{local_time, updates_all, xml, PENDING};
use crate::sbctl::{self, keys};
use crate::sh::{self, Io};
use crate::snapshot;
use hidden::shown;
use std::cell::Cell;
use std::collections::HashSet;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::time::{Duration, Instant, SystemTime};

pub const DOC: &str = include_str!("doc/labyrinth-boot-keeper.txt");
const PROG: &str = "labyrinth-boot-keeper";
/// snapper's snapshots of the root
const SNAPSHOTS: &str = "/.snapshots";
const ENTRIES: &str = "/boot/loader/entries";
/// The snapshots' UKIs (an entry names a file as /snapshots/N-<kernel>.efi on its partition)
const FILES: &str = "/boot/snapshots";
/// Where an image is made that has to be signed; there only while that is done.
const WORK: &str = "/var/cache/labyrinth-boot";
const OTHER_KEYS: &str = "it wasn't signed with the current Secure Boot keys";
/// How many snapshots from before an update get an entry
const KEEP: usize = 2;
/// A snapshot folder made less than this ago without its info.xml or subvolume is one snapper is still making
const YOUNG: Duration = Duration::from_secs(60);
/// The longest a title's description may be (characters)
const TITLE_LEN: usize = 60;
/// And the names of packages in it
const NAMES_LEN: usize = 30;

fn say(m: &str) {
    println!("{PROG}: {m}");
}

/// How the system at ROOT was started, by its boot loader and the kernel command line (CMDLINE): what the commands may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Session {
    /// GRUB starts it, a normal start: every command but `look` does nothing
    Grub,
    /// systemd-boot, a normal start: `sync` and `preset` keep the boot files
    Main,
    /// An older version started from the boot menu (systemd.volatile), GRUB's or systemd-boot's: the boot files stay as they are, the
    /// generator makes them read-only and the guard looks for a hibernated system
    Older,
}

pub fn session(root: &str, cmdline: &str) -> Session {
    match (Loader::of(root), boot::volatile_session(cmdline)) {
        (_, true) => Session::Older,
        (Loader::Grub, false) => Session::Grub,
        (Loader::SystemdBoot, false) => Session::Main,
    }
}

/// The kernel command line of the session at ROOT ("" when it cannot be read).
fn proc_cmdline(root: &str) -> String {
    fs::read_to_string(at(root, "/proc/cmdline")).unwrap_or_default()
}

// ---- the snapshots and which of them get an entry

/// One of snapper's snapshots, from its info.xml.
#[derive(Clone, Debug, PartialEq)]
pub struct Snap {
    pub n: u64,
    pub kind: String,
    pub date: String,
    pub description: String,
    /// of one from after a change: the number of the one from before it
    pub before: Option<u64>,
    /// info.xml and the snapshot's subvolume are there
    pub complete: bool,
    /// made less than a minute ago
    pub young: bool,
}

/// XML's five entities, as snapper writes them into info.xml.
fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// The snapshots in DIR (snapper's /.snapshots), by number.
pub fn snapshots(dir: &str, now: SystemTime) -> Vec<Snap> {
    let mut out = vec![];
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(n) = name.parse::<u64>().ok().filter(|_| sh::digits(&name)) else { continue };
        let folder = format!("{dir}/{name}");
        let info = format!("{folder}/info.xml");
        // when the folder was made (its birth time; its last change on a file system that keeps none): a delete changes the
        // folder snapper keeps but makes it no younger, so the keeper does not wait for it as for one being made
        let made = fs::metadata(&folder).and_then(|m| m.created().or_else(|_| m.modified()));
        let young = made.is_ok_and(|t| now.duration_since(t).unwrap_or_default() < YOUNG);
        out.push(Snap {
            n,
            kind: xml(&info, "type"),
            date: xml(&info, "date"),
            description: unescape(&xml(&info, "description")),
            before: xml(&info, "pre_num").parse().ok(),
            complete: sh::is_file(&info) && sh::is_dir(&format!("{folder}/snapshot")),
            young,
        });
    }
    out.sort_by_key(|s| s.n);
    out
}

/// The snapshots that get an entry, newest first: the two newest from before an update, then the fresh-install snapshot while
/// there are fewer.
pub fn keep(snaps: &[Snap]) -> Vec<u64> {
    let mut keep: Vec<u64> = snaps.iter().filter(|s| s.complete && s.kind == "pre").map(|s| s.n).collect();
    keep.sort_unstable_by(|a, b| b.cmp(a));
    keep.truncate(KEEP);
    if keep.len() < KEEP {
        let fresh = snaps.iter().filter(|s| s.complete && s.kind == "single" && s.description == boot::FRESH_INSTALL).map(|s| s.n).min();
        keep.extend(fresh);
    }
    keep
}

/// What the package manager's command LINE was about to do, and with what: labyrinth-snapshot describes a snapshot from before a change
/// with it, cut off somewhere. CHANGED are the packages it changed, by the snapshot from after it (none yet while it runs).
fn change(line: &str, changed: Option<&str>) -> String {
    let removes = |w: &str| w == "--remove" || w.starts_with("-R");
    let (some, of) = match updates_all(line) {
        Some(true) => ("an update", "an update of"),
        _ if line.split_whitespace().skip(1).any(removes) => ("removing packages", "removing"),
        // (an install is as often of a newer version, and can take another package's place; and a cut hides what more there is)
        _ => ("a change of the packages", "a change of"),
    };
    let changed = changed.unwrap_or_default();
    let mut names: Vec<&str> = changed.split_whitespace().collect();
    let all = names.len();
    if changed.chars().count() >= snapshot::DESCRIPTION_LEN {
        // (the last one can be a part of a name)
        names.pop();
    }
    while names.join(", ").chars().count() > NAMES_LEN {
        names.pop();
    }
    match (names.split_last(), names.len() < all) {
        (None, _) => format!("before {some}"),
        (_, true) => format!("before {of} {} and more", names.join(", ")),
        (Some((last, [])), _) => format!("before {of} {last}"),
        (Some((last, others)), _) => format!("before {of} {} and {last}", others.join(", ")),
    }
}

/// The menu's words for a snapshot's entry: when it was taken (local time), what it was taken for, and the kernel. CHANGED as `change` has it.
pub fn title(snap: &Snap, changed: Option<&str>, base: &str) -> String {
    let when = local_time(&snap.date).unwrap_or_else(|| format!("snapshot {}", snap.n));
    let clean: String = snap.description.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let mut what = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    // (somebody can have taken one by hand, with words of their own)
    if snap.kind == "pre" && (what.starts_with("pacman -") || what.starts_with('/')) {
        what = change(&snap.description, changed);
    }
    if what.chars().count() > TITLE_LEN {
        what = what.chars().take(TITLE_LEN - 3).collect::<String>() + "...";
    }
    if what.is_empty() {
        format!("Older version: {when} ({base})")
    } else {
        format!("Older version: {when}, {what} ({base})")
    }
}

/// The word on an older version's command line that says when its snapshot was taken (DATE, in UTC, as snapper's info.xml has it). The
/// session has no other way to know: its root is the snapshot without the folder of snapper's that it is in. None for any other text.
pub fn taken(date: &str) -> Option<String> {
    let like = |s: &str, shape: &str| {
        s.len() == shape.len() && s.bytes().zip(shape.bytes()).all(|(c, w)| if w == b'0' { c.is_ascii_digit() } else { c == w })
    };
    let n = |from: usize, to: usize| date.get(from..to)?.parse::<u32>().ok();
    if !like(date, "0000-00-00 00:00:00") {
        return None;
    }
    let (year, month, day) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 => 28 + u32::from(leap),
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => 0,
    };
    let real = (1..=days).contains(&day) && n(11, 13)? < 24 && n(14, 16)? < 60 && n(17, 19)? < 60;
    real.then(|| format!("labyrinth.taken={}Z", date.replace(' ', "T")))
}

pub fn entry_name(n: u64, base: &str) -> String {
    format!("snapshot-{n}-{base}.conf")
}

/// The entry's file on its partition (/boot), as its `uki` line names it.
pub fn uki_file(n: u64, base: &str) -> String {
    format!("/snapshots/{n}-{base}.efi")
}

/// The entry of snapshot N's kernel BASE (Boot Loader Specification type #1): no options, the UKI holds its command line. systemd-boot
/// lists the entries of one sort-key by their versions, the highest first: the newest snapshot, and of its kernels the main one, which has
/// no VERSION of its own (`boot::menu_version`).
pub fn entry_text(id: &str, n: u64, base: &str, version: Option<&str>, title: &str) -> String {
    let version = version.unwrap_or_default();
    format!("title {title}\nsort-key {id}-snapshot-older\nversion {n}{version}\nuki {}\n", uki_file(n, base))
}

/// The values of an entry's KEY lines (`key value`), read as systemd-boot reads them (`line_get_key_value` of its efi-string.c): a
/// line ends at either of the two line breaks, and quotes around a value go.
pub fn entry_values<'a>(text: &'a str, key: &'a str) -> impl Iterator<Item = &'a str> {
    const BLANK: [char; 2] = [' ', '\t'];
    text.split(['\n', '\r']).filter_map(move |l| {
        let v = l.trim_matches(BLANK).strip_prefix(key)?.strip_prefix(BLANK)?.trim_start_matches(BLANK);
        let bare = ['"', '\''].iter().find_map(|q| v.strip_prefix(*q)?.strip_suffix(*q));
        Some(bare.unwrap_or(v))
    })
}

/// The path of a file on its partition as an entry has it, as "/path" in small letters: the partition is FAT, whose names the
/// firmware finds in any case, and both slashes are one to systemd-boot, and several of them too.
fn path(value: &str) -> String {
    let parts = value.split(['/', '\\']).filter(|p| !p.is_empty() && *p != ".");
    parts.map(|p| format!("/{}", p.to_ascii_lowercase())).collect()
}

/// Whether systemd-boot takes the file NAME in loader/entries for an entry.
fn is_entry(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".conf")
}

/// The text of the file PATH when it is an entry of the keeper's with this NAME, of the system ID: another system on the computer may keep
/// its own on the same partition. (One without content is of a run that was cut short.)
fn ours(id: &str, name: &str, path: &str) -> Option<String> {
    let text = fs::read(path).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let key = format!("{id}-snapshot-");
    let own = !sh::non_empty(path) || entry_values(&text, "sort-key").any(|k| k.starts_with(&key));
    (name.starts_with("snapshot-") && own).then_some(text)
}

/// The names in the folder DIR, in order.
fn names(dir: &str) -> Vec<String> {
    let mut out: Vec<String> =
        fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    out.sort();
    out
}

/// The files an entry names on its partition (`path`), by every key that names one: those of systemd-boot, and `devicetree-overlay`
/// with its list, which only the Boot Loader Specification has.
fn named_files(text: &str) -> Vec<String> {
    let one = ["linux", "initrd", "efi", "devicetree", "uki", "extra"].into_iter().flat_map(|key| entry_values(text, key));
    one.chain(entry_values(text, "devicetree-overlay").flat_map(str::split_whitespace)).map(path).collect()
}

/// What became of a file or a folder that `Sound` was to delete: an error when it is still there.
fn gone(done: io::Result<bool>) -> io::Result<()> {
    match done? {
        true => Ok(()),
        false => Err(io::Error::other("it shares its content with a file that's needed")),
    }
}

/// A top-level subvolume's names from `btrfs subvolume list`'s output (the lines of "top level 5").
pub fn top_subvolumes(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.split_once(" path "))
        .filter(|(head, _)| head.ends_with(" top level 5"))
        .map(|(_, p)| p.trim().trim_start_matches("<FS_TREE>/").to_string())
        .collect()
}

/// A UKI the menu should have.
struct Want {
    n: u64,
    base: String,
    root: String,
    line: String,
    /// the line without the word that says when the snapshot was taken, where it has one (`taken`)
    before: Option<String>,
    /// its entry
    text: String,
}

impl Want {
    fn key(&self) -> (u64, String) {
        (self.n, self.base.clone())
    }
}

/// What the UKI of a `Want` on /boot is.
enum There {
    /// the one that its snapshot gives now
    Right,
    /// that one but for the word that says when its snapshot was taken, as an earlier keeper made it
    WithoutWord,
    /// the snapshot's, whole and as it was signed, but with an earlier stub or an earlier check of the disk
    Earlier,
    /// the same, where nobody can tell at the moment whether these two are the present ones: why
    Unsure(String),
    /// one of a deleted snapshot whose number snapper gave to a new one, one that an earlier keeper built differently, one that somebody has
    /// changed, or none. (The kernel and the startup image are compared by their sizes. So a change inside them is found only when the stub
    /// or the check is another one or is missing, where the signature is looked at: `untouched`)
    Another,
}

/// Why a `Want` has no new UKI.
enum Not {
    /// /boot has less room than it needs: why, and how much is lacking, where that is known
    Room(String, Option<u64>),
    /// a file of this system's own is missing for the moment: why
    Now(String),
    Made(String),
}

/// What came of the UKI and the entry of a `Want` (`Keeper::bring`).
enum Came {
    There,
    /// it has none, or still the old one, and a later run may make it
    Waits,
    /// it has none, and /boot has too little room for it
    NoRoom,
    /// a file of this system's own is missing for the moment, so it has none yet, or the old one stands: why
    Later(String),
}

/// What the journal calls W.
fn named(w: &Want) -> String {
    format!("restore point {} ({})", w.n, w.base)
}

/// The keeper of the snapshot entries of the system at `root` ("" on the running system).
pub struct Keeper<'a> {
    pub root: String,
    /// Some when sbctl's keys are there: then every UKI is signed with it, or not written
    pub sign: Option<boot::Signer<'a>>,
    /// What a signed image gets that tells the system's own disk from others
    pub own: own_disk::Find,
    /// The same where nothing is to be written yet
    pub would_own: own_disk::Find,
    /// The top-level subvolumes' names, None when they cannot be read
    pub subvolumes: &'a dyn Fn() -> Option<Vec<String>>,
    /// The bytes free on the file system of a path
    pub free: &'a dyn Fn(&str) -> Option<u64>,
    /// /boot, as boot/fat.rs writes to it
    pub disk: &'a dyn Disk,
    /// How long to wait for a snapshot snapper is still making
    pub settle: Duration,
    /// Whether a game runs: background work waits then
    pub game: &'a dyn Fn() -> bool,
    /// What it said, in order
    pub said: Vec<String>,
    /// The file check of /boot did not come to its end in this run
    pub no_end: Cell<bool>,
    /// The entries that are to be in the menu and could not be made in the last look, each by how its name begins: a later run may make
    /// them. Not those for which /boot has too little room. With a /boot that cannot be changed, those of every snapshot that is there.
    /// None: the snapshots were not looked at
    pub waiting: Option<Vec<String>>,
    /// A choice for the next start taken back when it can't start any more, but not one of those WAITING (`once::menu_changed`). What it
    /// did, in a sentence. It runs while /boot is locked, so it must not lock it
    pub tidy: &'a dyn Fn(&[String]) -> Option<String>,
}

impl<'a> Keeper<'a> {
    /// `fat::sound` of /boot. A check that did not come to its end is not made again in this run: it takes a minute, and /boot is locked.
    fn sound(&self) -> Result<Sound<'a>, String> {
        let not_ended = fat::not_ended(boot::BOOT);
        if self.no_end.get() {
            return Err(not_ended);
        }
        fat::sound(self.disk, &self.root, boot::BOOT).inspect_err(|why| self.no_end.set(*why == not_ended))
    }

    fn say(&mut self, m: String) {
        say(&m);
        self.said.push(m);
    }

    fn p(&self, path: &str) -> String {
        at(&self.root, path)
    }

    /// The snapshots, once none is still being made (or the wait is over).
    fn settled(&self) -> Vec<Snap> {
        let start = Instant::now();
        loop {
            let snaps = snapshots(&self.p(SNAPSHOTS), SystemTime::now());
            if !snaps.iter().any(|s| !s.complete && s.young) || start.elapsed() >= self.settle {
                return snaps;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// The entries the menu should have, as the snapshots are now.
    fn wanted(&mut self, id: &str, snaps: &[Snap]) -> Vec<Want> {
        let mut want = vec![];
        for n in keep(snaps) {
            let snap = snaps.iter().find(|s| s.n == n).expect("kept from the list");
            let root = format!("{}/{n}/snapshot", self.p(SNAPSHOTS));
            if Loader::of(&root) != Loader::SystemdBoot {
                self.say(format!(
                    "restore point {n} gets no entry in the boot menu: it's from before the system started through \
                                  systemd-boot"
                ));
                continue;
            }
            let line = match boot::cmdline(&root) {
                Ok(l) => l,
                Err(e) => {
                    self.say(format!("restore point {n} gets no entry in the boot menu: its command line can't be read ({e})"));
                    continue;
                }
            };
            let Some(subvolume) = boot::root_subvolume(&line) else {
                self.say(format!(
                    "restore point {n} gets no entry in the boot menu: its command line doesn't name a btrfs subvolume for \
                                  the root"
                ));
                continue;
            };
            let line = boot::snapshot_line(&line, &format!("{subvolume}/.snapshots/{n}/snapshot"));
            let (line, before) = taken(&snap.date).map_or((line.clone(), None), |word| (format!("{line} {word}"), Some(line)));
            let changed = snaps.iter().find(|s| s.kind == "post" && s.before == Some(n)).map(|s| s.description.as_str());
            for (base, version) in boot::kernels(&root) {
                let title = title(snap, changed, &base);
                let text = entry_text(id, n, &base, boot::menu_version(&base, &version).as_deref(), &title);
                want.push(Want { n, base, root: root.clone(), line: line.clone(), before: before.clone(), text });
            }
        }
        want
    }

    /// The UKI of W: its snapshot's files behind this system's own stub.
    fn uki(&self, w: &Want) -> Result<boot::Uki, Refused> {
        let (stub, own) = self.of_this_system(&w.line)?;
        Ok(boot::Uki::with(stub, &w.root, &w.base, &w.line, own.as_ref())?)
    }

    /// What an image with the command line LINE gets for the disk that the system is on, when it is signed: what is not signed can be
    /// changed by whoever changes the disk. Err: no image may be signed.
    fn own_disk(&self, line: &str) -> Result<Option<Own>, Refused> {
        self.sign.map_or(Ok(None), |_| (self.own)(&self.root, line))
    }

    /// What an image with the command line LINE gets from this system: its stub, and what `own_disk` says.
    fn of_this_system(&self, line: &str) -> Result<(Vec<u8>, Option<Own>), Refused> {
        let own = self.own_disk(line)?;
        let (path, for_now) = (self.p(boot::STUB), |why: String| Refused { why, for_now: true });
        let stub = fs::read(&path).map_err(|e| for_now(format!("{path}: {e}")))?;
        if !boot::pe::whole_program(&stub) {
            return Err(for_now(format!("{path} isn't complete")));
        }
        Ok((stub, own))
    }

    fn there(&self, w: &Want) -> There {
        let file = self.file_of(w);
        let lines = || [Some(&w.line), w.before.as_ref()].into_iter().flatten();
        let mut unsure = None;
        for line in lines() {
            match self.of_this_system(line) {
                Ok((stub, own)) => {
                    if boot::Uki::with(stub, &w.root, &w.base, line, own.as_ref()).is_ok_and(|uki| uki.matches(&file)) {
                        return if *line == w.line { There::Right } else { There::WithoutWord };
                    }
                    // (without the keys nobody can tell whether the check belongs in it)
                    if let (None, Err(why)) = (self.sign, self.cannot_sign()) {
                        unsure = Some(why);
                    }
                }
                Err(no) if no.for_now => unsure = Some(no.why),
                // (for a disk like that none is right)
                Err(_) => return There::Another,
            }
        }
        if !(lines().any(|line| boot::Uki::is_of(&w.root, &w.base, line, &file)) && self.untouched(&file)) {
            return There::Another;
        }
        unsure.map_or(There::Earlier, There::Unsure)
    }

    /// Whether the program FILE on /boot is as it was when it was signed with the present keys, as far as its signature's own sum and
    /// certificate tell: this finds damage and careless changes. A made-up signature isn't found here, the firmware refuses that one. Without
    /// keys, or while nothing can be signed with them: signed with any, and one without a signature is there up to its end.
    fn untouched(&self, file: &str) -> bool {
        let by_these_keys = self.sign.is_some() && sbctl::signed(&self.root, file);
        if !(by_these_keys || self.sign.is_none() || self.cannot_sign().is_err()) {
            return false;
        }
        if boot::pe::signed_file(file) {
            boot::pe::as_signed(file)
        } else {
            boot::pe::whole(file)
        }
    }

    /// Whether the program FILE on /boot has the signature that it has to have: that of the present keys, where there are any.
    fn signed(&self, file: &str) -> bool {
        self.sign.is_none() || sbctl::signed(&self.root, file)
    }

    /// Whether it is known that the firmware does not start the image of W, while new ones can be signed with keys that it takes. (Without such
    /// keys it stays: it is all that there is, should somebody turn Secure Boot off.)
    fn refused(&self, w: &Want) -> bool {
        let file = self.file_of(w);
        self.sign.is_some()
            && boot::secure_boot(&self.root)
            && sbctl::enrolled(&self.root) == Some(true)
            && sbctl::firmware_starts(&self.root, &file) == Some(false)
    }

    /// The images that the computer starts from, one for each kernel of each system on /boot.
    fn images(&self) -> Vec<String> {
        let dir = self.p("/boot/EFI/Linux");
        fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| format!("{dir}/{}", e.file_name().to_string_lossy())).collect()
    }

    /// One look at the snapshots and the menu, and the menu made to match on the SOUND /boot.
    fn pass(&mut self, sound: &Sound, id: &str) {
        let images = self.images();
        let snaps = self.settled();
        let want = self.wanted(id, &snaps);
        let all_of = |n: u64| format!("snapshot-{n}-");
        // (all of them, should this not come to its end)
        self.waiting = Some(keep(&snaps).into_iter().map(all_of).collect());
        let entries = self.p(ENTRIES);
        // the entries: ours that are not wanted, or whose image is not the snapshot's now, go
        let mut alone = true;
        let mut have: HashSet<(u64, String)> = HashSet::new();
        // those that start as they are, and get the word that says when they were taken when all else is done
        let mut no_word: Vec<&Want> = vec![];
        // those that stand until the one with the present stub and check of the disk is there, and not any longer
        let mut earlier: HashSet<(u64, String)> = HashSet::new();
        // those of which nobody can tell, each with the reason
        let mut unsure: Vec<(&Want, String)> = vec![];
        for name in names(&entries) {
            let path = format!("{entries}/{name}");
            if name.starts_with(".snapshot-") {
                // a hidden file of ours that a run left which was cut short
                let _ = sound.remove(&path, &images);
                continue;
            }
            if !is_entry(shown(&name)) {
                continue;
            }
            let Some(text) = ours(id, &name, &path) else {
                alone &= sh::base(MEMTEST_ENTRY) == name;
                continue;
            };
            // (one that could not come back into the menu: the next run tries again)
            if shown(&name) != name {
                continue;
            }
            // (another order in the menu, as earlier versions had it, or another title is written over below: its image is right)
            let fits = want.iter().find(|w| entry_name(w.n, &w.base) == name && entry_values(&text, "uki").eq([uki_file(w.n, &w.base)]));
            let fits = fits.map(|w| (w, self.there(w)));
            let refused = fits.as_ref().is_some_and(|(w, _)| self.refused(w));
            // (one that is gone or was cut short has another reason)
            let by_key = refused && fits.as_ref().is_some_and(|(w, _)| boot::pe::whole(&self.file_of(w)));
            match fits {
                Some((w, There::Unsure(why))) => {
                    have.insert(w.key());
                    unsure.push((w, why));
                }
                Some((w, there @ (There::Right | There::WithoutWord | There::Earlier))) if !refused => {
                    let file = uki_file(w.n, &w.base);
                    if text != w.text {
                        if let Err(e) = sound.put(&path, w.text.as_bytes()) {
                            self.say(e);
                        }
                    }
                    // one made before the keys were there, or with others, is built again, signed, over it, when it can be
                    if self.signed(&self.p(&format!("{}{file}", boot::BOOT))) || self.cannot_sign().is_err() {
                        have.insert(w.key());
                        match there {
                            There::WithoutWord => no_word.push(w),
                            There::Earlier => drop(earlier.insert(w.key())),
                            _ => {}
                        }
                    }
                }
                // (the firmware refuses it, so it is no way back: it is made again like one that is missing, with the room that this one had)
                _ => match gone(sound.remove(&path, &images)) {
                    Ok(()) if by_key => self.say(format!(
                        "removed the entry {name}: Secure Boot is on, and its image isn't signed with a key that the firmware has"
                    )),
                    Ok(()) => self.say(format!("removed the entry {name}")),
                    Err(e) => self.say(format!("couldn't remove {path}: {e}")),
                },
            }
        }
        // (on the disk before the images go: no entry may ever name one that is gone)
        if let Err(e) = sound.settle() {
            return self.say(format!("can't write to /boot: {e}"));
        }
        self.unnamed(sound, &images);
        // (a rollback and the rescue write to the folders in EFI)
        for dir in [boot::BOOT, "/boot/EFI", "/boot/EFI/BOOT", "/boot/EFI/systemd", "/boot/EFI/Linux", "/boot/loader", ENTRIES, FILES] {
            for path in sound.left(&self.p(dir)) {
                let _ = sound.remove(&path, &images);
            }
        }
        if alone {
            self.pieces(sound, id, &images);
        }
        self.rollback_folders(sound, &images);
        // (nor has it a name still that comes back now in another place: a cut would leave both)
        let kernels = boot::kernels(&self.root);
        let kernels: Vec<&str> = kernels.iter().map(|(base, _)| base.as_str()).collect();
        if let Err(e) = placed::sweep(sound, &self.root, id, &kernels, &[]) {
            return self.say(format!("can't write to /boot: {e}"));
        }
        self.room(sound, id, &want, &mut have);
        // (`room` may have taken some out of the menu. And what nobody can tell of one is so of all: these files are being replaced now. The
        // next run sees all of them alike; until then none gives way to another)
        earlier.retain(|one| have.contains(one));
        let stay = !earlier.is_empty() || unsure.iter().any(|(w, _)| have.contains(&w.key()));
        if let Some((_, why)) = unsure.first().filter(|_| stay) {
            self.say(format!("can't check the restore points in the boot menu right now, so their entries stay as they are: {why}"));
        }
        if !unsure.is_empty() {
            earlier.clear();
        }
        // what is missing and what has to be made again, the newest snapshot first
        let mut waiting: Vec<String> = keep(&snaps).into_iter().filter(|n| !want.iter().any(|w| w.n == *n)).map(all_of).collect();
        let make: Vec<&Want> = want.iter().filter(|w| !have.contains(&w.key()) || earlier.contains(&w.key())).collect();
        let mut missing: Option<String> = None;
        for (i, w) in make.iter().enumerate() {
            // (`hide` waits for the end of this run)
            if self.put_off() {
                return;
            }
            // (so do all after one that has to wait: none takes the room of one that comes before it)
            let came = match &missing {
                Some(why) => Came::Later(why.clone()),
                None => self.bring(sound, id, w, &make[i + 1..], &mut have),
            };
            match came {
                Came::There | Came::NoRoom => {}
                Came::Waits => waiting.push(entry_name(w.n, &w.base)),
                Came::Later(why) => {
                    if !have.contains(&w.key()) {
                        waiting.push(entry_name(w.n, &w.base));
                    }
                    let what = if self.in_menu(w) { "keeps its current image" } else { "gets no entry in the boot menu" };
                    self.say(format!("{} {what} for now: {why}", named(w)));
                    missing = Some(why);
                }
            }
        }
        self.waiting = Some(waiting);
        for w in no_word.into_iter().filter(|w| have.contains(&w.key())) {
            if self.put_off() {
                return;
            }
            // (that one starts as it is: it stays for good where there is no room or nothing to sign with)
            if self.cannot_sign().is_err() {
                continue;
            }
            if let Err(Not::Now(why) | Not::Made(why)) = self.new_uki(w).and_then(|uki| self.make(sound, id, w, &uki, true)) {
                self.say(format!("{} keeps its current image for now: {why}", named(w)));
            }
        }
    }

    /// The next update and a rollback need room for the system's own images beside those that are there (`boot::reserve`), and the newest
    /// of the snapshots of WANT for its images that are still missing. While there is less, the older one leaves the menu, one kernel after
    /// the other, and then HAVE. Never the newest one, which is the way back from the last update, or the newest that has an entry where
    /// that one gets none; nor while an update runs, which that entry may be for, or a game.
    fn room(&mut self, sound: &Sound, id: &str, want: &[Want], have: &mut HashSet<(u64, String)>) {
        let boot_dir = self.p(boot::BOOT);
        let (newest, there) = (want.first().map(|w| w.n), |w: &&Want| have.contains(&w.key()));
        let size = |w: &Want| self.uki(w).ok()?.size().ok();
        let mut new: Vec<(&Want, u64)> =
            want.iter().filter(|w| Some(w.n) == newest && !there(w)).filter_map(|w| Some((w, size(w)?))).collect();
        let needed = |new: &[(&Want, u64)]| {
            let sizes = new.iter().map(|(_, size)| *size);
            sizes.clone().map(|size| size + boot::MORE).sum::<u64>() + boot::reserve(&self.root, id, sizes.max().unwrap_or_default())
        };
        let mut need = needed(&new);
        if let Some(free) = (self.free)(&boot_dir).filter(|free| *free < need) {
            // (one that has too little room when all that can go is gone gets no entry, and needs none; nor does one that does not start, or
            // can't be made and signed: that is tried only where others would go for it now)
            let older: u64 = want
                .iter()
                .filter(|w| Some(w.n) != newest && there(w))
                .filter_map(|w| Some(fs::metadata(self.file_of(w)).ok()?.len()))
                .sum();
            let none_fits =
                |new: &[(&Want, u64)]| new.iter().all(|(_, size)| free + older < size + boot::MORE + boot::reserve(&self.root, id, *size));
            if older == 0 || none_fits(&new) {
                new.clear();
            }
            let held = sh::exists(&self.p(package_hold::STATE)) || (self.game)();
            new.retain(|(w, _)| {
                self.cannot_sign().is_ok() && self.uki(w).is_ok_and(|uki| uki.starts(&w.root).is_ok() && (held || self.signs(&uki).is_ok()))
            });
            if none_fits(&new) {
                new.clear();
            }
            need = needed(&new);
        }
        let stays = new.first().map(|(w, _)| *w).or_else(|| want.iter().find(there)).map(|w| w.n);
        let what = if new.is_empty() { "" } else { "the newest restore point and " };
        for w in want.iter().rev().filter(|w| Some(w.n) != stays) {
            let free = (self.free)(&boot_dir);
            if !have.contains(&w.key()) || free.is_none_or(|free| free >= need) {
                continue;
            }
            if sh::exists(&self.p(package_hold::STATE)) || (self.game)() {
                return;
            }
            let name = entry_name(w.n, &w.base);
            match self.drop_entry(sound, w, have) {
                Ok(()) => {
                    let why = boot::no_room(&self.root, free, need);
                    self.say(format!("removed the entry {name} to make room for {what}the next update or a rollback: {why}"));
                }
                Err(e) => return self.say(e),
            }
        }
        let free = (self.free)(&boot_dir);
        if new.is_empty() && free.is_some_and(|free| free < need) {
            self.say(format!(
                "there might not be enough room for the next update or a rollback: {}",
                boot::no_room(&self.root, free, need)
            ));
        }
    }

    /// The files that the entries on /boot name, in small letters; also those out of the menu, which come back into it.
    fn named(&self) -> io::Result<HashSet<String>> {
        let mut named = HashSet::new();
        for (name, _) in
            self.disk.names(&self.p(ENTRIES)).or_else(|e| if e.kind() == io::ErrorKind::NotFound { Ok(vec![]) } else { Err(e) })?
        {
            let path = self.p(&format!("{ENTRIES}/{name}"));
            if is_entry(shown(&name)) && !sh::is_dir(&path) {
                named.extend(named_files(&String::from_utf8_lossy(&fs::read(path)?)));
            }
        }
        Ok(named)
    }

    /// The files in /boot/snapshots that no entry names go.
    fn unnamed(&mut self, sound: &Sound, images: &[String]) {
        let named = match self.named() {
            Ok(named) => named,
            Err(e) => return self.say(format!("can't read {ENTRIES} ({e}), so the files in {FILES} stay")),
        };
        for (name, _) in self.disk.names(&self.p(FILES)).unwrap_or_default() {
            let path = self.p(&format!("{FILES}/{name}"));
            if sh::is_dir(&path) || named.contains(&format!("/snapshots/{name}").to_ascii_lowercase()) {
                continue;
            }
            match gone(sound.remove(&path, images)) {
                Ok(()) if !name.starts_with('.') => self.say(format!("removed {FILES}/{name}")),
                Ok(()) => {}
                Err(err) => self.say(format!("couldn't remove {FILES}/{name}: {err}")),
            }
        }
    }

    /// Why no image can be made that this computer starts: the firmware wants a signature, and nothing here gives one that it takes. Where
    /// the keys are only not mounted none is made either: they are there, and the next start may want one.
    fn cannot_sign(&self) -> Result<(), String> {
        let on = boot::secure_boot(&self.root);
        match self.sign {
            None => match keys::not_mounted(&self.root) {
                Some(why) => Err(why),
                None if on => {
                    Err("Secure Boot is on, but there are no keys to sign with. Turn off Secure Boot in the firmware's settings, then \
                         update again"
                        .into())
                }
                None => Ok(()),
            },
            Some(_) if on && sbctl::enrolled(&self.root) == Some(false) => Err(sbctl::NOT_ENROLLED.into()),
            _ => Ok(()),
        }
    }

    /// Whether UKI can be made and signed; its room on the root is part of that. For one that can't be made nothing else may go.
    fn signs(&self, uki: &boot::Uki) -> Result<(), String> {
        let Some(sign) = self.sign else { return Ok(()) };
        let work = self.p(WORK);
        let (unsigned, signed) = (format!("{work}/unsigned.efi"), format!("{work}/signed.efi"));
        let _ = fs::remove_dir_all(&work);
        let made = sh::mkdir_p_mode(&work, 0o700).map_err(|e| format!("{work}: {e}")).and_then(|()| uki.write(&unsigned));
        let done = made.and_then(|_| sign(&unsigned, &signed)).and_then(|()| {
            if boot::pe::signed_file(&signed) && self.signed(&signed) {
                Ok(())
            } else {
                Err(OTHER_KEYS.into())
            }
        });
        let _ = fs::remove_dir_all(&work);
        done
    }

    /// The UKI and the entry of W, which is missing, or is one of HAVE and has an earlier stub or check of the disk. That old one stands until
    /// the new one is whole on the disk; where there can be no new one it goes all the same, but for a file of this system's own that is
    /// missing for the moment, or while packages change and it can't be made or signed just then. BEHIND are those whose turn is later,
    /// which may have to go first (`give_way`). What went is not in HAVE any more, and what came is.
    fn bring(&mut self, sound: &Sound, id: &str, w: &Want, behind: &[&Want], have: &mut HashSet<(u64, String)>) -> Came {
        let had = have.contains(&w.key());
        // (the way back from the last update: its new image takes the place of its old one, so the next update has as much room as before)
        let newest = had && have.iter().all(|(n, _)| *n <= w.n);
        let made = self.new_uki(w).and_then(|uki| match self.make(sound, id, w, &uki, !newest) {
            Err(Not::Room(why, Some(short))) => {
                let behind: Vec<&Want> = behind.iter().filter(|b| have.contains(&b.key())).copied().collect();
                if !had && behind.is_empty() {
                    return Err(Not::Room(why, Some(short)));
                }
                // (nothing goes for one that would not start, or can't be signed)
                uki.starts(&w.root).and_then(|()| self.signs(&uki)).map_err(Not::Made)?;
                self.give_way(sound, short, w, &behind, have);
                self.make(sound, id, w, &uki, !newest)
            }
            made => made,
        });
        let stands = have.contains(&w.key());
        let for_now = matches!(&made, Err(Not::Made(_))) && sh::exists(&self.p(package_hold::STATE));
        let (why, mut came) = match made {
            // (also where its old one had to go first: it is the newest one in the menu for those after it)
            Ok(()) => {
                have.insert(w.key());
                return Came::There;
            }
            Err(Not::Now(why)) => return Came::Later(why),
            Err(Not::Room(why, Some(_))) => (why, Came::NoRoom),
            Err(Not::Room(why, None) | Not::Made(why)) => (why, Came::Waits),
        };
        if stands && !for_now {
            if let Err(e) = self.drop_entry(sound, w, have) {
                // (`give_way` may have said it)
                if self.said.last() != Some(&e) {
                    self.say(e);
                }
                came = Came::Waits;
            }
        }
        self.say(if self.in_menu(w) {
            format!("{} keeps its current image for now: {why}", named(w))
        } else if had {
            format!("removed the entry {}: there's no new image for it: {why}", entry_name(w.n, &w.base))
        } else {
            format!("{} gets no entry in the boot menu: {why}", named(w))
        });
        came
    }

    /// /boot lacks SHORT bytes for the new UKI of W beside all that is there. Its old one goes, and before that as many of those BEHIND it
    /// as it takes, the last one first: they have to be made again themselves. When all of them are not enough they stay.
    fn give_way(&mut self, sound: &Sound, short: u64, w: &Want, behind: &[&Want], have: &mut HashSet<(u64, String)>) {
        let size = |w: &Want| fs::metadata(self.file_of(w)).map_or(0, |m| m.len());
        let own = if have.contains(&w.key()) { Some((w, size(w))) } else { None };
        let mut lacks = short.saturating_sub(own.map_or(0, |(_, size)| size));
        let others: Vec<(&Want, u64)> = behind.iter().rev().map(|w| (*w, size(w))).collect();
        let enough = others.iter().map(|(_, size)| size).sum::<u64>() >= lacks;
        let mut go = vec![];
        for one in others.into_iter().filter(|_| enough) {
            if lacks > 0 {
                lacks = lacks.saturating_sub(one.1);
                go.push(one);
            }
        }
        for (one, _) in go.into_iter().chain(own) {
            if let Err(e) = self.drop_entry(sound, one, have) {
                return self.say(e);
            }
            if one.key() != w.key() {
                self.say(format!(
                    "removed the entry {} for now, to make room for the new image of {}",
                    entry_name(one.n, &one.base),
                    named(w)
                ));
            }
        }
    }

    /// Whether W has an entry, also one that is not in HAVE, whose image has another signature or none.
    fn in_menu(&self, w: &Want) -> bool {
        sh::non_empty(&self.p(&format!("{ENTRIES}/{}", entry_name(w.n, &w.base))))
    }

    /// The UKI of W on /boot.
    fn file_of(&self, w: &Want) -> String {
        self.p(&format!("{}{}", boot::BOOT, uki_file(w.n, &w.base)))
    }

    /// The entry of W goes, also from HAVE, and then its image: none may ever name one that is gone.
    fn drop_entry(&self, sound: &Sound, w: &Want, have: &mut HashSet<(u64, String)>) -> Result<(), String> {
        let (entry, image) = (self.p(&format!("{ENTRIES}/{}", entry_name(w.n, &w.base))), self.file_of(w));
        gone(sound.remove(&entry, &[])).map_err(|e| format!("couldn't remove {entry}: {e}"))?;
        have.remove(&w.key());
        let images = [image];
        sound.settle().and_then(|()| sound.retire(&images)).map_err(|e| format!("couldn't remove {}: {e}", images[0]))
    }

    /// The UKI that W is to have, not written yet.
    fn new_uki(&self, w: &Want) -> Result<boot::Uki, Not> {
        self.cannot_sign().map_err(Not::Made)?;
        self.uki(w).map_err(|no| if no.for_now { Not::Now(no.why) } else { Not::Made(no.why) })
    }

    /// UKI, that of W, built, signed when it must be, placed on the SOUND /boot, over the one that is there; then the entry. Until the new
    /// one is whole on the disk that one stays. With RESERVE the next update's room has to be left.
    fn make(&mut self, sound: &Sound, id: &str, w: &Want, uki: &boot::Uki, reserve: bool) -> Result<(), Not> {
        let size = uki.size().map_err(Not::Made)?;
        // (and for its entry)
        let need = size + boot::MORE + if reserve { boot::reserve(&self.root, id, size) } else { 0 };
        let free = (self.free)(&self.p(boot::BOOT));
        if free.is_none_or(|free| free < need) {
            return Err(Not::Room(boot::no_room(&self.root, free, need), free.map(|free| need - free)));
        }
        let dest = self.file_of(w);
        let folder = |()| sound.folder(&self.p(FILES)).map_err(|e| format!("{FILES}: {e}"));
        // (one that has to be signed is made and signed in WORK, so that no unsigned one is ever on /boot)
        let work = self.p(WORK);
        let sign = self.sign.map(|sign| (work.as_str(), sign));
        let image = |()| {
            let new = [sound.beside(&dest, &|f| uki.finish(sign, f).map(drop))?];
            // (by other keys than the present ones it would be made again at every run)
            if !self.signed(&new[0].made) {
                sound.leave(&new);
                return Err(OTHER_KEYS.to_string());
            }
            sound.take(&new).map_err(|(why, _)| why)
        };
        uki.starts(&w.root).and_then(folder).and_then(image).map_err(Not::Made)?;
        let (what, entries) = (named(w), self.p(ENTRIES));
        let entry = format!("{entries}/{}", entry_name(w.n, &w.base));
        let folder = sound.folder(&entries).map_err(|e| format!("{entries}: {e}"));
        let written = folder.and_then(|()| sound.put(&entry, w.text.as_bytes()));
        match written {
            Ok(()) => {
                self.say(format!("{what}: entry {} written{}", entry_name(w.n, &w.base), if self.sign.is_some() { ", signed" } else { "" }))
            }
            // (no entry may ever name an image that is gone)
            Err(e) if sh::non_empty(&entry) => self.say(format!("{what}: couldn't write its entry again: {e}")),
            Err(e) => {
                let _ = sound.remove(&dest, &self.images());
                return Err(Not::Made(format!("couldn't write its entry ({e}), so its image was removed")));
            }
        }
        Ok(())
    }

    /// Whether the kernel VERSION is the one in the unified image UKI.
    fn has_kernel(&self, uki: &str, version: &str) -> bool {
        let there = boot::pe::section(&self.p(uki), ".linux");
        let same = |kernel: Vec<u8>| there.is_ok_and(|there| boot::pe::same_or_signed(&kernel, &there));
        fs::read(self.p(&boot::kernel(version))).is_ok_and(same)
    }

    /// What the file check of a start has saved in /boot's top folder goes, on a /boot whose entries are all this system's. But where
    /// another system has a folder or an image, it may be that one's. And what is missing may be in there as long as a program that the
    /// system starts with is not whole, IMAGES among them, or one of its kernels has no image: with that kernel in it, and signed when
    /// it has to be.
    fn pieces(&mut self, sound: &Sound, id: &str, images: &[String]) {
        let pieces = fat::pieces(&self.root);
        if pieces.is_empty() {
            return;
        }
        let files = |dir: &str, begin: &str| {
            let names = self.disk.names(&self.p(dir)).unwrap_or_default().into_iter().map(|(n, _)| n);
            names.filter(|n| n.starts_with(begin)).map(|n| format!("{}/{n}", self.p(dir))).collect::<Vec<_>>()
        };
        let folders = files("/boot/EFI", "").iter().map(|f| sh::base(f).to_string()).collect();
        let own = |image: &String| sh::base(image).starts_with(&format!("{id}-"));
        if !(boot::others(folders, &boot::FOLDERS).is_empty() && images.iter().all(own)) {
            return;
        }
        let programs = [files("/boot/EFI/BOOT", ""), files("/boot/EFI/systemd", ""), files(boot::BOOT, "vmlinuz-")].concat();
        let starts = |image: &String| {
            let read = |b: Vec<u8>| boot::initramfs::whole(&b);
            boot::pe::section(image, ".initrd").is_ok_and(read) && self.signed(image)
        };
        let made = |(base, version): &(String, String)| self.has_kernel(&boot::main_uki(id, base), version);
        let kernels = boot::kernels(&self.root);
        let whole = programs.iter().chain(images).all(|p| boot::pe::whole(p)) && images.iter().all(starts);
        if !whole || kernels.is_empty() || !kernels.iter().all(made) {
            return;
        }
        for (name, size) in pieces {
            match gone(sound.remove(&self.p(&format!("{}/{name}", boot::BOOT)), images)) {
                Ok(()) => {
                    self.say(format!("removed /boot/{name} ({size} bytes): pieces of files that the file check saved after a power cut"))
                }
                Err(e) => self.say(format!("couldn't remove /boot/{name}: {e}")),
            }
        }
    }

    /// /boot/rollback/<name> goes once the subvolume <name> (a system a rollback kept aside) is gone, but for a file that has the
    /// content of one of IMAGES.
    fn rollback_folders(&mut self, sound: &Sound, images: &[String]) {
        let dir = self.p(boot::ROLLBACK);
        let mut kept: Vec<String> = fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("@broken-") || n.starts_with("@rolled-back-"))
            .collect();
        if kept.is_empty() {
            return;
        }
        kept.sort();
        let Some(subvolumes) = (self.subvolumes)() else {
            return self.say("couldn't list the subvolumes, so /boot/rollback stays as it is".into());
        };
        for name in kept.into_iter().filter(|n| !subvolumes.contains(n)) {
            match gone(sound.remove_all(&format!("{dir}/{name}"), images)) {
                Ok(()) => self.say(format!("removed /boot/rollback/{name}: the subvolume {name} is gone")),
                Err(e) => self.say(format!("couldn't remove /boot/rollback/{name}: {e}")),
            }
        }
    }

    /// The menu's snapshot entries made to match the snapshots (see the top of this file). Writes nothing on a system that
    /// starts through GRUB, or in a session from a snapshot entry. False: it could not begin.
    pub fn sync(&mut self) -> bool {
        match session(&self.root, &proc_cmdline(&self.root)) {
            Session::Grub => return true,
            Session::Older => {
                self.say("you're using a restore point, so the boot files aren't changed".into());
                return true;
            }
            Session::Main => {}
        }
        let done = self.follow();
        done.map_err(|why| self.say(why)).is_ok()
    }

    fn follow(&mut self) -> Result<(), String> {
        let id = boot::os_id(&self.root).map_err(|e| format!("the system's ID can't be read: {e}"))?;
        // one keeper at a time (the service, which snapper's plugin and the path unit start, and the finishing step or a
        // rollback may start one each)
        let _locked = boot::lock(&self.root, &mut || {}, &|| false)?;
        self.waiting = None;
        let done = self.look(&id);
        // (before another keeper can change the menu: WAITING is what this one saw. That lock first and then the one of the choice, as in a
        // rollback: one that waits for the second never has what the other one waits for)
        if let Some(said) = self.waiting.as_ref().and_then(|waiting| (self.tidy)(waiting)) {
            self.say(said);
        }
        done
    }

    /// The same with /boot locked, for the system ID.
    fn look(&mut self, id: &str) -> Result<(), String> {
        if self.put_off() {
            self.say("your computer is hibernating. The restore points in the boot menu are updated after it resumes".into());
            return Ok(());
        }
        // (left by a hibernation whose system was not taken up again)
        self.bring_back(id);
        // a rollback (or its undo) moves the collection out of the running system into the one that starts next, and runs the
        // keeper in that one; the path unit then starts this one too, which must not take the entries for gone. A system
        // without snapper's configuration has none either.
        if !sh::is_dir(&self.p(SNAPSHOTS)) {
            self.say(format!(
                "there's no {SNAPSHOTS} (snapper isn't configured, or a rollback moved it into the system that starts next), so the \
                 entries in the boot menu stay as they are"
            ));
            return Ok(());
        }
        // (a /boot that cannot be changed keeps the entries of a snapshot that is gone, and those can't start. Of the others nobody knows.
        // snapper leaves the newest number's folder behind, with nothing in it)
        let there = snapshots(&self.p(SNAPSHOTS), SystemTime::now()).into_iter().filter(|s| s.complete);
        self.waiting = Some(there.map(|s| format!("snapshot-{}-", s.n)).collect());
        let sound = self.sound().map_err(|why| format!("nothing was changed: {why}"))?;
        // a snapshot made, completed, deleted, or deleted and made again under its number (its date tells)
        let state =
            |k: &Self| snapshots(&k.p(SNAPSHOTS), SystemTime::now()).into_iter().map(|s| (s.n, s.complete, s.date)).collect::<Vec<_>>();
        for _ in 0..5 {
            let before = state(self);
            self.pass(&sound, id);
            if state(self) == before {
                return Ok(());
            }
        }
        // they change still: another run, since a start asked for meanwhile went into this one
        mark(&self.root).unwrap_or_else(|why| self.say(why));
        Ok(())
    }
}

// ---- the preset of a new kernel

/// `preset` on the system at ROOT started with CMDLINE, by root (AS_ROOT) or not: every kernel gets its preset with all that this
/// needs (`boot::uki_preset`), on systemd-boot and outside an older version only. One that mkinitcpio saved as <kernel>.preset.pacsave
/// comes back first. A preset that these programs wrote earlier is written anew; one that somebody changed stays as it is, which is
/// said when it was ASKED. The lines to say, and the exit code: 1 when it must run as root and does not, or a preset could not be put
/// back or written.
pub fn presets(root: &str, cmdline: &str, as_root: bool, asked: bool) -> (Vec<String>, i32) {
    match session(root, cmdline) {
        Session::Grub => return (vec![], 0),
        Session::Older => return (vec!["you're using a restore point, so no preset is written".into()], 0),
        Session::Main if !as_root => return (vec![sh::needs_root()], 1),
        Session::Main => {}
    }
    let id = match boot::os_id(root) {
        Ok(id) => id,
        Err(e) => return (vec![format!("the system's ID can't be read: {e}")], 1),
    };
    let mut said = vec![];
    let mut code = 0;
    for (base, version) in boot::kernels(root) {
        let preset = at(root, &format!("{}/{base}.preset", boot::PRESETS));
        // mkinitcpio's remove hook saved the kernel's own preset before the transaction (its version changed, or it was
        // removed and is installed again): back in place, as mkinitcpio's install hook would put it, which then finds a
        // preset and leaves the .pacsave
        let saved = format!("{preset}.pacsave");
        if !sh::exists(&preset) && sh::exists(&saved) {
            // the folder synced too, as boot::write_synced does, so that the rename is on the disk with the image built from it
            match fs::rename(&saved, &preset).and_then(|()| boot::sync_dir(&at(root, boot::PRESETS))) {
                Ok(()) => said.push(format!("put back the preset mkinitcpio saved for {base} ({base}.preset.pacsave)")),
                Err(e) => {
                    said.push(format!("couldn't put back the preset for {base} from {base}.preset.pacsave: {e}"));
                    code = 1;
                    continue;
                }
            }
        }
        let theirs = match fs::read(&preset) {
            Ok(text) => Some(String::from_utf8_lossy(&text).into_owned()).filter(|text| !boot::is_our_preset(&id, &base, text)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => {
                said.push(format!("can't read {base}.preset, so it stays as it is: {e}"));
                code = 1;
                continue;
            }
        };
        let written = match theirs.map(|text| Preset::read(&id, &base, &text)) {
            None => boot::uki_preset(root, &base, &version),
            // somebody's own, whose start-up image the keeper makes the main image of all the same
            Some(preset) if preset.keeper => {
                let copy = if preset.copy == Some(boot::kernel_copy(&base)) { boot::copy_kernel(root, &base, &version) } else { Ok(()) };
                copy.and_then(|()| boot::post_hook(root)).map(|_| false)
            }
            Some(_) => {
                said.extend(asked.then(|| {
                    format!(
                        "{base}.preset isn't one of Labyrinth's, so it stays as it is, and its images are made \
                                                   the way it says"
                    )
                }));
                Ok(false)
            }
        };
        match written {
            Ok(false) => {}
            Ok(true) => said.push(format!("wrote the preset for {base}")),
            Err(e) => {
                said.push(format!("couldn't write the preset for {base}: {e}"));
                code = 1;
            }
        }
    }
    (said, code)
}

/// `leave` on the system at ROOT, by root (AS_ROOT) or not, before the package goes: mkinitcpio makes the unified images itself from then
/// on (`boot::preset_alone`), and `boot::SCRIPT` goes. The lines to say, and the exit code: 1 when a preset makes none then.
pub fn leave(root: &str, as_root: bool) -> (Vec<String>, i32) {
    if Loader::of(root) == Loader::Grub {
        return (vec![], 0);
    }
    if !as_root {
        return (vec![sh::needs_root()], 1);
    }
    // What to say of the preset at PATH.
    let alone = |path: &str| -> io::Result<Option<String>> {
        let (id, text) = (boot::os_id(root)?, String::from_utf8_lossy(&fs::read(path)?).into_owned());
        let base = sh::base(path).trim_end_matches(".pacsave").trim_end_matches(".preset");
        if text == boot::preset_text(base) {
            return boot::write_synced(path, boot::preset_alone(&id, base).as_bytes(), 0o644).map(|()| None);
        }
        // somebody has changed it
        let line = format!("default_uki=\"{}\"", boot::main_uki(&id, base));
        let words = format!(
            "from now on, {path} won't make a unified kernel image. To have mkinitcpio make one, add this line to it: \
                             {line}"
        );
        Ok(Preset::read(&id, base, &text).keeper.then_some(words))
    };
    // (also those that mkinitcpio keeps for a kernel that is not there now)
    let presets = sh::glob(&at(root, boot::PRESETS), |n| n.ends_with(".preset") || n.ends_with(".preset.pacsave"));
    let cannot = |path: &str, e| format!("couldn't change {path}: {e}. From now on, it won't make a unified kernel image");
    let mut said: Vec<String> = presets.iter().filter_map(|path| alone(path).unwrap_or_else(|e| Some(cannot(path, e)))).collect();
    let script = at(root, boot::SCRIPT);
    let gone = boot::is_our_script(&script).and_then(|ours| if ours == Some(true) { fs::remove_file(&script) } else { Ok(()) });
    said.extend(gone.err().map(|e| format!("couldn't remove {script}: {e}")));
    let code = i32::from(!said.is_empty());
    (said, code)
}

// ---- the session from a snapshot entry: /boot read-only, and the hibernated system's guard

/// The mount units of /boot and of the EFI partition in fstab, each with its options made read-only.
pub fn read_only_mounts(fstab: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    for f in fstab_fields(fstab) {
        let point = f[1].trim_end_matches('/');
        let unit = match point {
            "/boot" => "boot.mount",
            "/efi" => "efi.mount",
            "/boot/efi" => "boot-efi.mount",
            _ => continue,
        };
        let mut options: Vec<&str> =
            f.get(3).map_or("defaults", |o| o.as_str()).split(',').filter(|o| !o.is_empty() && *o != "rw" && *o != "ro").collect();
        options.push("ro");
        out.push((unit.to_string(), options.join(",")));
    }
    out
}

/// The first line of each of the generator's drop-ins for an older version, whose second one goes on with it
const OLDER_VERSION: &str =
    "# labyrinth-boot-generator: an older version started from the boot menu (systemd.volatile on the kernel command line)\n";

/// The drop-in that makes a mount read-only.
pub fn read_only_drop_in(options: &str) -> String {
    format!("{OLDER_VERSION}# reads the boot files but never changes them\n[Mount]\nOptions={options}\n")
}

/// systemd's services that cannot do their work in an older version, as (service, its drop-in without the first line): without
/// these every older version would start with two failed services.
const OLDER_SERVICES: [(&str, &str); 2] = [
    // the next normal start renews the seed
    (
        "systemd-boot-random-seed.service",
        "# cannot write the boot loader's random seed, since /boot is read-only\n\
         [Unit]\n\
         ConditionKernelCommandLine=!systemd.volatile\n",
    ),
    // it runs all the same: what fstab says of /proc and the like it applies here too, and the failure for / comes at the end
    (
        "systemd-remount-fs.service",
        "# cannot give its root the options that fstab has for it, since that root is an overlay\n\
         [Service]\n\
         SuccessExitStatus=1\n",
    ),
];

/// What systemd asks before the file check of a start, which has no time limit and which its mount waits for (`look`). Where that ends
/// with 1, the check is left out and the mount goes on. The shell is there for every other end: systemd leaves the check out for a
/// program that is missing too, and for one that crashed the check fails, and with it the mount and the start.
const LOOK_FIRST: &str = "# labyrinth-boot-generator: a file check that would not come to its end is left out at this start\n\
    [Service]\n\
    ExecCondition=/bin/sh -c '/usr/bin/labyrinth-boot-keeper look \"$$1\"; [ $$? -ne 1 ]' sh %f\n";

/// The services with which systemd checks the partitions that the computer starts from at a start, as FSTAB names them: those on FAT, and
/// those whose file system FSTAB leaves open (`look` lets the check of any other one run).
pub fn checks(fstab: &str) -> Vec<String> {
    let boot = |f: &Vec<String>| boot::STARTS_FROM.contains(&f[1].trim_end_matches('/'));
    let checked = |f: &Vec<String>| {
        f.get(2).is_some_and(|t| ["vfat", "msdos", "auto"].contains(&t.as_str())) && f.get(5).is_some_and(|pass| pass != "0")
    };
    let device = |f: Vec<String>| hibernation::udev_link(&f[0]);
    fstab_fields(fstab)
        .filter(|f| boot(f) && checked(f))
        .filter_map(device)
        .map(|d| format!("systemd-fsck@{}.service", escaped(&d)))
        .collect()
}

/// PATH as systemd has it in the name of a unit (`systemd-escape --path`).
pub fn escaped(path: &str) -> String {
    let path = path.split('/').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("/");
    let letter = |(n, b): (usize, u8)| match b {
        b'/' => "-".to_string(),
        b'.' if n == 0 => "\\x2e".into(),
        b if b.is_ascii_alphanumeric() || b":_.".contains(&b) => (b as char).to_string(),
        b => format!("\\x{b:02x}"),
    };
    path.bytes().enumerate().map(letter).collect()
}

/// `look`: whether the file check of the FAT on DEVICE comes to its end, as systemd asks it (`LOOK_FIRST`). 1: it does not. Whatever else
/// is wrong is for the check itself.
fn look(device: &str) -> i32 {
    if fat::check(device, "-n").0 != fat::NO_END {
        return 0;
    }
    // (`eprintln!` panics where nothing can be written, and then the check would run)
    let _ = writeln!(
        io::stderr(),
        "{PROG}: the file check of {device}: {}. It was skipped this time, and the damage stays. Don't write anything there: start your \
         computer from the Labyrinth USB stick, whose boot loader repair can create a new file system",
        fat::NOT_ENDED
    );
    1
}

/// The drop-ins the generator writes for the system at ROOT started with CMDLINE, as (path in its output folder, text): `LOOK_FIRST`; and
/// in an older version started from the boot menu, read-only options for /boot and the EFI partition as fstab mounts them, and
/// `OLDER_SERVICES`. At the start that gives the firmware the Secure Boot keys the keeper's service waits for
/// that. (Nothing for the mounts when fstab cannot be read: systemd makes none then either.)
pub fn generator_drop_ins(root: &str, cmdline: &str) -> Vec<(String, String)> {
    let fstab = boot::fstab(root).unwrap_or_default();
    // (systemd's own word for a start without file checks: then its check ends at once, and nothing is to be asked before it)
    let mode = cmdline.split_whitespace().filter_map(|w| w.strip_prefix("fsck.mode=")).next_back();
    let checks = if mode == Some("skip") { vec![] } else { checks(&fstab) };
    let mut all: Vec<_> = checks.iter().map(|unit| (format!("{unit}.d/50-labyrinth-look.conf"), LOOK_FIRST.into())).collect();
    if session(root, cmdline) == Session::Older {
        let mounts = read_only_mounts(&fstab)
            .into_iter()
            .map(|(unit, options)| (format!("{unit}.d/50-labyrinth-read-only.conf"), read_only_drop_in(&options)));
        let services = OLDER_SERVICES
            .iter()
            .map(|(unit, text)| (format!("{unit}.d/50-labyrinth-older-version.conf"), format!("{OLDER_VERSION}{text}")));
        all.extend(mounts.chain(services));
    }
    if session(root, cmdline) == Session::Main && sh::exists(&at(root, new_keys::MARKER)) {
        let text = format!("# labyrinth-boot-generator: no image is half written while this looks at them\n[Unit]\nAfter={ENROLL}\n");
        all.push((format!("{SERVICE}.d/50-labyrinth-enroll.conf"), text));
    }
    all
}

/// Yggdrasil's unit that enrolls the Secure Boot keys at the first start.
const ENROLL: &str = "yggdrasil-secure-boot-enroll.service";

/// The start goes on to the login when a partition that the computer starts from cannot be mounted. For systemd every line of fstab is one
/// that the start cannot do without: where its mount fails, it ends in a text screen at which nobody can sign in. But nothing of what runs
/// is on these. What is wrong is in the desktop's note (update_end.rs), and what writes there finds it out by itself.
///
/// For the mount unit of each of them: in the output folder EARLY, which goes before systemd's own, a link to /dev/null takes the place of the one
/// with which systemd's generator has local-fs.target require the mount; in the folder NORMAL a link has it want the mount. All else that
/// fstab says of them stays, the order too. Where a link cannot be made, the mount is required as before.
///
/// Before that, a drop-in for the unit of Yggdrasil's installer that enrolls the Secure Boot keys: it has one try, takes its mark away
/// first, and needs what is on these partitions (DIRS, where they are mounted).
fn go_on_without(dirs: &[&str], normal: &str, early: &str) -> io::Result<()> {
    if dirs.is_empty() {
        return Ok(());
    }
    let (enroll, mounted) = (format!("{normal}/{ENROLL}.d"), dirs.iter().map(|dir| format!("ConditionPathIsMountPoint={dir}\n")));
    fs::create_dir_all(&enroll)?;
    let text =
        format!("# labyrinth-boot-generator: it has one try, which waits for a start with these\n[Unit]\n{}", mounted.collect::<String>());
    fs::write(format!("{enroll}/50-labyrinth-mounted.conf"), text)?;
    let link =
        |to: &str, dir: String, unit: &str| fs::create_dir_all(&dir).and_then(|()| std::os::unix::fs::symlink(to, format!("{dir}/{unit}")));
    for unit in dirs.iter().map(|dir| format!("{}.mount", escaped(dir))) {
        link(&format!("../{unit}"), format!("{normal}/local-fs.target.wants"), &unit)?;
        link("/dev/null", format!("{early}/local-fs.target.requires"), &unit)?;
    }
    Ok(())
}

/// labyrinth-boot-generator: systemd runs it at every start and reload with its three output folders (systemd.generator(7));
/// it writes `generator_drop_ins` into the first, and `go_on_without` the first two. Always exit 0 for systemd.
pub fn generator_main(args: &[String]) -> i32 {
    let Some(out) = args.get(1) else {
        eprintln!("usage: labyrinth-boot-generator NORMAL-DIR [EARLY-DIR LATE-DIR] (systemd runs it at start)");
        return 2;
    };
    for (file, text) in generator_drop_ins("", &proc_cmdline("")) {
        let path = std::path::Path::new(out).join(file);
        if let Err(e) = path.parent().map_or(Ok(()), fs::create_dir_all).and_then(|()| fs::write(&path, text)) {
            eprintln!("labyrinth-boot-generator: {}: {e}", path.display());
        }
    }
    let fstab = boot::fstab("").unwrap_or_else(|why| {
        eprintln!("labyrinth-boot-generator: {why}");
        String::new()
    });
    let dirs = boot::needed(&fstab);
    if let Some(Err(e)) = args.get(2).map(|early| go_on_without(&dirs, out, early)) {
        eprintln!("labyrinth-boot-generator: the mounts of the boot partitions: {e}");
    }
    0
}

/// The device of `root=` on a kernel command line (the last one), as udev names it.
pub fn root_device(cmdline: &str) -> Option<String> {
    device(cmdline.split_whitespace().filter_map(|w| w.strip_prefix("root=")).next_back()?)
}

/// The device that V names (UUID=, PARTUUID=, LABEL=, PARTLABEL=, ID= or a path), as udev names it.
pub fn device(v: &str) -> Option<String> {
    let link = |dir: &str, v: &str| (!v.is_empty()).then(|| format!("/dev/disk/{dir}/{}", udev_name(v)));
    // (only a label may have a slash in it)
    let id = |dir: &str, v: &str| link(dir, v).filter(|_| !v.contains('/'));
    if let Some(u) = v.strip_prefix("UUID=") {
        id("by-uuid", u)
    } else if let Some(u) = v.strip_prefix("PARTUUID=") {
        id("by-partuuid", &u.to_ascii_lowercase())
    } else if let Some(l) = v.strip_prefix("LABEL=") {
        link("by-label", l)
    } else if let Some(l) = v.strip_prefix("PARTLABEL=") {
        link("by-partlabel", l)
    } else if let Some(i) = v.strip_prefix("ID=") {
        id("by-id", i)
    } else {
        v.starts_with("/dev/").then(|| v.to_string())
    }
}

/// A label in the name of udev's link to its device: what is not a letter, a digit or one of a few signs is written as \\xNN
/// (systemd's encode_devnode_name; a label that is no UTF-8 cannot come from a text file here).
fn udev_name(label: &str) -> String {
    let plain = |c: char| !c.is_ascii() || c.is_ascii_alphanumeric() || "#+-.:=@_".contains(c);
    label.chars().map(|c| if plain(c) { c.to_string() } else { format!("\\x{:02x}", c as u32) }).collect()
}

/// The subvolume of the system that the older version started with CMDLINE belongs to (the snapshot's own is
/// SUBVOLUME/.snapshots/N/snapshot). None: the root is no snapshot, so this is no older version.
pub fn system_of(cmdline: &str) -> Option<String> {
    let (system, _) = boot::root_subvolume(cmdline)?.split_once("/.snapshots/").map(|(s, n)| (s.to_string(), n.to_string()))?;
    Some(system.trim_matches('/').to_string())
}

/// systemd-boot's EFI variables (LoaderEntryDefault and the others) as efivarfs names them: <name>-<this vendor id>.
const LOADER_VARIABLES: &str = "/sys/firmware/efi/efivars";
const LOADER_VENDOR: &str = "4a67b082-0a4c-41cf-b6c7-440b29bb8c4f";

/// A string variable of systemd-boot's or systemd's as efivarfs gives it (four bytes of attributes, then UTF-16LE up to a NUL).
pub fn efi_string(raw: &[u8]) -> Option<String> {
    let units: Vec<u16> = raw.get(4..)?.as_chunks::<2>().0.iter().map(|&c| u16::from_le_bytes(c)).take_while(|&u| u != 0).collect();
    String::from_utf16(&units).ok()
}

/// The variables of these with an entry that systemd-boot starts before loader.conf's default: set in the firmware
/// (LoaderEntryDefault, from the menu's `d` key or `bootctl set-default`; LoaderEntryPreferred, from `bootctl set-preferred`), or
/// started last, which systemd-boot keeps only for `@saved` (LoaderEntryLastBooted, before every other default).
const CHOSEN: [&str; 3] = ["LoaderEntryDefault", "LoaderEntryPreferred", "LoaderEntryLastBooted"];

/// The entry in systemd-boot's variable NAME, from the firmware of the computer whose system is at ROOT, in small letters: systemd-boot
/// compares the names of entries without case.
fn chosen(root: &str, name: &str) -> Option<String> {
    let raw = fs::read(at(root, &format!("{LOADER_VARIABLES}/{name}-{LOADER_VENDOR}"))).ok()?;
    Some(efi_string(&raw)?.to_ascii_lowercase())
}

/// What systemd-boot starts by itself on the computer whose system is at ROOT, where its loader.conf has the text CONF: names of entries
/// or patterns, in small letters. It takes the first one that fits an entry which is there.
pub fn starts_first(root: &str, conf: &str) -> Vec<String> {
    let value = |key: &str| boot::loader_value(conf, key).map(|e| e.to_ascii_lowercase());
    let order = [chosen(root, "LoaderEntryPreferred"), value("preferred"), chosen(root, "LoaderEntryDefault"), value("default")];
    order.into_iter().flatten().filter_map(|e| if e == "@saved" { chosen(root, "LoaderEntryLastBooted") } else { Some(e) }).collect()
}

/// Whether the next start could be something else than the system with this ID: an older version again, which the guard would
/// restart for ever, or another system on the computer. One of the CHOSEN entries, those of `CHOSEN`, is not one of the system's own
/// unified kernel images (ID-*.efi). Without any of them loader.conf's default starts.
pub fn starts_something_else(id: &str, chosen: &[String]) -> bool {
    let ours = |e: &String| e.strip_prefix(id).is_some_and(|rest| rest.starts_with('-') && rest.ends_with(".efi"));
    !chosen.iter().all(ours)
}

/// How long the guard waits for the disk of a swap area that is not there yet
const PATIENCE: Duration = Duration::from_secs(10);
/// How long its words stay on the screen: before a restart, and before an older version goes on that a person may have to stop
const TO_READ: Duration = Duration::from_secs(10);
const TO_ACT: Duration = Duration::from_secs(20);

/// The guard (see the top of this file) of the session at `root` ("" on the running system).
pub struct Guard<'a> {
    pub root: String,
    /// How long it waits for the disk that systemd's note names
    pub patience: Duration,
    /// What is found of a hibernated system on a btrfs' device, in a subvolume (`hibernation::look_at`)
    pub look: &'a dyn Fn(&str, &str) -> Found,
    /// A program run: its exit code
    pub run: &'a mut dyn FnMut(&[&str]) -> i32,
    /// Words on the screen, for a time (`show`)
    pub show: &'a mut dyn FnMut(&str, Duration),
}

impl Guard<'_> {
    fn say(&mut self, words: &str, time: Duration) {
        say(words);
        (self.show)(words, time);
    }

    /// The next start pointed at the system itself when it could be something else (`starts_something_else`), one firmware variable
    /// for that start alone. False: it could be something else, and that did not work.
    fn system_next(&mut self) -> bool {
        // (a default of GRUB's can have been set by hand to something else, and that is not in this snapshot)
        if Loader::of(&self.root) == Loader::Grub {
            return false;
        }
        let Ok(id) = boot::os_id(&self.root) else { return false };
        let chosen: Vec<String> = CHOSEN.into_iter().filter_map(|name| chosen(&self.root, name)).collect();
        !starts_something_else(&id, &chosen) || (self.run)(&["bootctl", "set-oneshot", &format!("{id}-*.efi")]) == 0
    }

    pub fn guard(&mut self) {
        let line = proc_cmdline(&self.root);
        if session(&self.root, &line) != Session::Older {
            return;
        }
        let Some(system) = system_of(&line) else { return };
        let choose = match Loader::of(&self.root) {
            Loader::SystemdBoot => "choose your normal system in the boot menu, not an entry that begins with \"Older version\"",
            Loader::Grub => "choose your normal system in the boot menu, not one of its snapshots",
        };
        let hibernated = match hibernation::noted(&self.root, self.patience) {
            Some(Ok(true)) => "Your normal system is hibernated: its swap has an image of everything that was open".to_string(),
            Some(Err(why)) => format!("Your normal system was hibernated, according to a note from systemd in the firmware, but {why}"),
            Some(Ok(false)) | None => match root_device(&line).map_or_else(
                || Found::Unknown("the kernel's command line doesn't name the disk of the root (root=)".into()),
                |device| (self.look)(&device, &system),
            ) {
                Found::Nothing => return,
                Found::Image(area, _) => format!("Your normal system is hibernated: {area} has an image of everything that was open"),
                Found::Unknown(why) => {
                    self.say(
                        &format!(
                            "Couldn't check whether your computer was hibernated: {why}. The restore point starts anyway. If you \
                             hibernated your computer and haven't shut it down since, turn it off now and start it again ({choose}): \
                             using the restore point could damage your files."
                        ),
                        TO_ACT,
                    );
                    // a password the boot screen was asking for when the words ended it: systemd's agent on the console, which
                    // stood back for the boot screen, asks for it again, or the start would wait for it for ever
                    (self.run)(&["systemctl", "--no-block", "start", "systemd-ask-password-console.path"]);
                    return;
                }
            },
        };
        let mut words = format!(
            "{hibernated}. Starting that system again instead of the restore point, so that nothing is lost. To start a restore point, \
             shut down your computer normally first."
        );
        if !self.system_next() {
            words += &format!(" If something else starts, restart your computer and {choose}.");
        }
        self.say(&words, TO_READ);
        // nothing is mounted read-write yet, so the second way, at once and past every service, loses nothing
        if (self.run)(&["systemctl", "--no-block", "reboot"]) != 0 && (self.run)(&["systemctl", "--force", "--force", "reboot"]) != 0 {
            self.say(&format!("Couldn't restart your computer. Turn it off now and start it again ({choose})."), Duration::MAX);
        }
    }
}

/// TEXT in lines of WIDTH characters at most, broken between words.
fn lines(text: &str, width: usize) -> String {
    let mut out = String::new();
    let mut len = 0;
    for word in text.split_whitespace() {
        let n = word.chars().count();
        if len > 0 && len + 1 + n > width {
            out.push('\n');
            len = 0;
        } else if len > 0 {
            out.push(' ');
            len += 1;
        }
        out.push_str(word);
        len += n;
    }
    out
}

/// WORDS on the console for TIME. The boot screen (Plymouth), which covers the console, ends first; nothing brings it back in
/// this start.
fn show(words: &str, time: Duration) {
    for c in [["plymouth", "quit"], ["plymouth", "--wait"]] {
        sh::run(&c, Io::Null, Io::Null);
    }
    if let Ok(mut console) = fs::OpenOptions::new().write(true).custom_flags(libc::O_NOCTTY).open("/dev/console") {
        let _ = write!(console, "\r\n\r\n{}\r\n\r\n", lines(words, 78).replace('\n', "\r\n"));
    }
    std::thread::sleep(time);
}

fn guard() -> i32 {
    let mut guard = Guard {
        root: String::new(),
        patience: PATIENCE,
        look: &|device, system| hibernation::look_at(device, system, PATIENCE),
        run: &mut |argv| sh::run(argv, Io::Inherit, Io::Inherit),
        show: &mut show,
    };
    guard.guard();
    0
}

// ---- the program

/// The names of the root btrfs's top-level subvolumes.
fn subvolumes() -> Option<Vec<String>> {
    let (code, out) = sh::capture(&["btrfs", "subvolume", "list", "/"], Io::Null);
    (code == 0).then(|| top_subvolumes(&String::from_utf8_lossy(&out)))
}

/// Whether a game runs, by Yggdrasil's gametime where that is installed. (No code of its own that could not be told: 0 is a game.)
fn game() -> bool {
    const GAMETIME: &str = "/usr/bin/yggdrasil-gametime";
    sh::exists(GAMETIME) && sh::run(&[GAMETIME, "status"], Io::Null, Io::Null) == 0
}

/// What there is to do for the Secure Boot keys at a start of the system at ROOT (`keys::at_a_start`), before `check` looks at the images
/// that are signed with them. The lines to say.
fn keys_first(root: &str, on: &dyn keys::Btrfs) -> Vec<String> {
    if session(root, &proc_cmdline(root)) != Session::Main {
        return vec![];
    }
    let mut wait = || say("waiting for another program to finish changing /boot");
    // (a rollback or an undo has it from before it gives the next system its keys until its mark is there)
    match boot::lock(root, &mut wait, &|| false) {
        Ok(_locked) if held(&at(root, PENDING)).1 == 0 => keys::at_a_start(on, root),
        _ => vec![],
    }
}

fn check() -> i32 {
    match sh::euid() {
        0 => a_start("", &keys::Real, &with_keeper),
        _ => with_keeper(&|_| 1),
    }
}

/// What a keeper is made for; its exit code.
type Work<'a> = &'a dyn Fn(&mut Keeper) -> i32;

/// The look of each start at the system at ROOT: at its keys first, which can come back by it, and then by WITH what the computer starts.
fn a_start(root: &str, on: &dyn keys::Btrfs, with: &dyn Fn(Work) -> i32) -> i32 {
    print_all((keys_first(root, on), 0));
    with(&|k| k.check().max(k.memory_tester()))
}

/// WORK by the keeper of this system, which root alone may have do anything; its exit code.
fn with_keeper(work: Work) -> i32 {
    keeper_with(keys::there(keys::DIR), work)
}

/// The same with KEYS: whether there are some to sign with.
fn keeper_with(keys: bool, work: Work) -> i32 {
    if Loader::of("/") != Loader::SystemdBoot {
        return 0;
    }
    if sh::euid() != 0 {
        eprintln!("{PROG}: {}", sh::needs_root());
        return 1;
    }
    let sign = |input: &str, out: &str| boot::sign(input, out);
    work(&mut Keeper {
        root: String::new(),
        sign: if keys { Some(&sign) } else { None },
        own: own_disk::find,
        would_own: own_disk::would,
        subvolumes: &subvolumes,
        free: &boot::free_bytes,
        disk: &fat::Real,
        settle: Duration::from_secs(10),
        game: &game,
        said: vec![],
        no_end: Cell::new(false),
        waiting: None,
        tidy: &once::menu_changed,
    })
}

fn new_keys() -> i32 {
    // (`with_keeper` has nothing to do there, and whoever asks for this has to hear it)
    if Loader::of("/") != Loader::SystemdBoot {
        say("this system starts through GRUB, and nothing here signs what GRUB starts, so the keys weren't changed");
        return 1;
    }
    let run = |argv: &[&str]| {
        let (code, said) = sh::combined(argv);
        (code, String::from_utf8_lossy(&said).into_owned())
    };
    // (this makes some where there are none)
    keeper_with(true, &|k| k.new_keys(&run, &sh::ask))
}

/// `show`, and the `sync` that was put off while the system hibernated.
fn show_again(k: &mut Keeper) -> i32 {
    if k.show() {
        sh::run(&START, Io::Inherit, Io::Inherit);
    }
    0
}

/// `image` with mkinitcpio's ARGS for its post hooks (the kernel, the start-up image, and the unified image when it made one) and what it
/// has in the environment.
fn image(args: &[String]) -> i32 {
    if sh::euid() != 0 {
        // one that somebody makes for himself: nobody else could write where the system's are
        return 0;
    }
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let made = images::Made {
        image: args.get(1).cloned().unwrap_or_default(),
        uki: args.get(2).cloned(),
        kernel: var("KERNELDESTINATION"),
        version: var("KERNELVERSION").unwrap_or_default(),
        preset: var("MKINITCPIO_PROCESS_PRESET").is_some(),
    };
    with_keeper(&|k| k.image(&made))
}

fn preset() -> i32 {
    print_all(presets("", &proc_cmdline(""), sh::euid() == 0, true))
}

fn print_all((said, code): (Vec<String>, i32)) -> i32 {
    for l in said {
        say(&l);
    }
    code
}

/// `hold` with the mark at MARK (`rollback::PENDING`): while it is there, what to say and the one exit code with which pacman's
/// hook stops the transaction (`package_hold::STOP`); else nothing and 0.
pub fn held(mark: &str) -> (Option<String>, i32) {
    match fs::read_to_string(mark) {
        Ok(what) => (
            Some(format!(
                "restart first: {} is waiting for a restart. Until then, this system and the next one share /boot, and an update here \
                 would replace the next system's kernel and startup images with this system's",
                what.trim()
            )),
            crate::package_hold::STOP,
        ),
        Err(_) => (None, 0),
    }
}

/// `hold` in the system at ROOT when what is changed there is THROWN_AWAY at the restart, as in an older version started from the boot menu:
/// what to say and `package_hold::STOP` when pacman's database is mounted from elsewhere, by fstab or by a unit of its own. That one would
/// keep the change for good, and the packages' files would be gone. Else nothing and 0, also when fstab cannot be read, and in a container,
/// whose / is an overlay as well.
pub fn database_stays(root: &str, thrown_away: bool) -> (Option<String>, i32) {
    let container = ["/run/systemd/container", "/run/.containerenv", "/.dockerenv"].iter().any(|mark| sh::exists(&at(root, mark)));
    let Some(dir) = crate::rollback::packages_outside(root).ok().flatten().filter(|_| thrown_away && !container) else { return (None, 0) };
    let said = format!(
        "you're using a restore point, so nothing was installed, updated, or removed. Changes to the packages' files would be gone after \
         a restart, but {dir} is mounted from elsewhere, and the package database there would keep the change for good. Start your \
         computer normally first. If it doesn't start, use the rescue on the Labyrinth USB stick to repair it"
    );
    (Some(said), crate::package_hold::STOP)
}

/// `mounted` for the system at ROOT: what to say and `package_hold::STOP` when its fstab names /boot, or cannot be read, and nothing is
/// mounted there; else nothing and 0. (Whoever has no such line has /boot in the system itself, as in a container, or in one that is being installed.)
/// RUNS: it is the system that runs, and not one in the rescue's shell, where there is no run0.
pub fn mounted(root: &str, runs: bool) -> (Option<String>, i32) {
    if crate::update_end::boot_is_there(root) {
        return (None, 0);
    }
    let (before, rescue) = match runs {
        true => (format!("{} ", sh::AS_ROOT), "use the rescue on the Labyrinth USB stick to repair it"),
        false => (String::new(), "leave this shell with `exit` and let the rescue repair the boot loader"),
    };
    let said = match boot::fstab(root) {
        Ok(_) => format!(
            "/boot isn't mounted, so nothing was changed: the new files wouldn't reach the partition that your computer starts from. \
             Mount it with `{before}mount /boot` and try again. If it can't be mounted, {rescue}"
        ),
        Err(why) => format!(
            "{why}, and nothing is mounted at /boot, so nothing was changed: the new files might not reach the partition that your \
             computer starts from. {}",
            boot::FSTAB_AGAIN
        ),
    };
    (Some(said), crate::package_hold::STOP)
}

fn stop((said, code): (Option<String>, i32)) -> i32 {
    if let Some(l) = said {
        say(&l);
    }
    code
}

// ---- snapper's plugin

/// Where the package links this program for snapper (0.13.2), which runs every program in that folder whose name starts with
/// a digit, in the order of their names, before and after each change it makes, and waits for each. It does so in snapperd
/// for its D-Bus clients (the snapper command, the hourly snapshot and the clean-up) and in snapper itself with
/// `--no-dbus`. Under this name the program is `plugin`.
pub const PLUGIN: &str = "/usr/lib/snapper/plugins/50-labyrinth-boot-keeper";
/// The service that runs `sync`
pub const SERVICE: &str = "labyrinth-boot-keeper.service";
/// systemd asked to start it, without waiting for it
const START: [&str; 5] = ["systemctl", "start", "--no-block", "--no-ask-password", SERVICE];
/// There when the snapshots have changed and no run of `SERVICE` has begun since: its path unit starts it while this is there,
/// and each run takes it away first. In memory: `check` makes it at each start, for a run that was cut short. One that fails or
/// is ended while the system runs is made up for by the next change or the next start.
pub const CHANGED: &str = "/run/labyrinth-boot-keeper.changed";
/// snapper's actions after which the menu may have to change, each run once the change is on the disk: a snapshot made, its
/// description changed (an entry's title), a snapshot deleted. The deprecated names without `-post` run at the same moments
/// and are left to these.
const PLUGIN_ACTIONS: [&str; 3] = ["create-snapshot-post", "modify-snapshot-post", "delete-snapshot-post"];

/// What snapper's call of the plugin with ARGS asks for (the action, the configuration's subvolume, its file system and the
/// snapshot's number; snapper may add more): systemd starting the keeper's service, without waiting for it, after a snapshot
/// of the root's btrfs was made, changed or deleted; nothing for any other action or configuration.
pub fn plugin_command(args: &[String]) -> Option<[&'static str; 5]> {
    match args {
        [action, subvolume, fs, ..] if PLUGIN_ACTIONS.contains(&action.as_str()) && subvolume == "/" && fs == "btrfs" => Some(START),
        _ => None,
    }
}

/// `CHANGED` in the system at ROOT.
fn mark(root: &str) -> Result<(), String> {
    fs::write(at(root, CHANGED), "").map_err(|e| format!("{CHANGED}: {e}"))
}

/// snapper's plugin in the system at ROOT: ARGS as snapper gives them (after the program's name), START runs a command and gives its
/// exit code. The mark comes first: a run that ends just now does not take the start for one of its own.
/// Always 0: snapper makes or deletes the snapshot whatever a plugin returns, but any other code makes its command fail and
/// say so. The service's own conditions decide whether the keeper runs (on systemd-boot only, never in an older version).
pub fn plugin(root: &str, args: &[String], start: &mut dyn FnMut(&[&str]) -> i32) -> i32 {
    if let Some(argv) = plugin_command(args) {
        // (without it the start is asked for all the same)
        if let Err(why) = mark(root) {
            let _ = writeln!(std::io::stderr(), "{PROG}: {why}");
        }
        let code = start(&argv);
        if code != 0 {
            // snapper keeps what a plugin says in its log; never eprintln!, which ends the program when snapper's end is gone
            let _ = writeln!(
                std::io::stderr(),
                "{PROG}: `{}` failed (exit code {code}): the boot menu follows the snapshots at the keeper's next run",
                argv.join(" ")
            );
        }
    }
    0
}

/// Whether the program was started as snapper's plugin: by the name of `PLUGIN` (snapper gives its whole path).
fn as_plugin(arg0: &str) -> bool {
    arg0.rsplit('/').next() == PLUGIN.rsplit('/').next()
}

/// ARGS as the program got them (its own name first).
pub fn main(args: &[String]) -> i32 {
    sh::set_prog(PROG);
    if args.first().is_some_and(|a| as_plugin(a)) {
        return plugin("", &args[1..], &mut |argv| sh::run(argv, Io::Inherit, Io::Inherit));
    }
    match args.get(1..).unwrap_or_default() {
        [c] if c == "sync" => with_keeper(&|k| i32::from(!k.sync())),
        [c] if c == "hide" => with_keeper(&|k| {
            k.hide();
            0
        }),
        [c] if c == "show" => with_keeper(&show_again),
        [c, made @ ..] if c == "image" && (2..=3).contains(&made.len()) => image(made),
        [c] if c == "check" => check(),
        [c] if c == "removed" => with_keeper(&|k| k.removed()),
        [c] if c == "loader" => with_keeper(&|k| k.loader()),
        [c] if c == "programs" => with_keeper(&|k| k.programs()),
        [c] if c == "new-keys" => new_keys(),
        [c] if c == "preset" => preset(),
        [c] if c == "leave" => print_all(leave("", sh::euid() == 0)),
        [c] if c == "guard" => guard(),
        [c] if c == "hold" => match held(crate::rollback::PENDING) {
            (None, _) => stop(database_stays("", crate::kernel_modules::running_system() && crate::package_hold::thrown_away())),
            waits => stop(waits),
        },
        [c] if c == "mounted" => stop(mounted("", crate::kernel_modules::running_system())),
        [c, device] if c == "look" => look(device),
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
mod tests;
