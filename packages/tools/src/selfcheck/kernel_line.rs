//! labyrinth-selfcheck's line about what the start takes from outside, and `labyrinth-selfcheck --fix-kernel-line`.
//!
//! The installer puts [`WORDS`] on the kernel's command line, and a `resume=` that names the opened disk, or `noresume` (LAB-180,
//! docs/HARDENING.md, "The kernel command line"). Updates do not touch that line, so a system from before keeps the one it was
//! installed with (LAB-187). The line of the check says so, and as root the fix adds what is missing and says to restart.
//!
//! On systemd-boot the words go into a drop-in of their own, [`DROP_IN`], `noresume` into the one that
//! `labyrinth-install-bootfinish hibernation` writes anew, and a `resume=` is changed in the file that has it; then `mkinitcpio -P`
//! makes the images, each of which must carry the whole line. On GRUB all of it is on GRUB_CMDLINE_LINUX_DEFAULT in
//! /etc/default/grub (a `resume=` also on GRUB_CMDLINE_LINUX), and grub-mkconfig writes the menu. When that fails, the line is
//! again what it was. One that was cut short (a power cut) is finished by the next: the files have the words, what starts has not.
//!
//! Nothing is changed where the system would lose something by it: a file system or a swap partition that is in use only because its
//! type says what it is ([`by_type`]), or a root that is found that way; and credentials that this start took go only after a yes
//! ([`credentials`]). A word of somebody's own that says otherwise (`systemd.gpt_auto=yes`) stays and counts as their choice.

use super::apparmor::{grub_value, menuentry, replace, words, Ask, Run};
use super::Status;
use crate::boot::{self, at, Loader};
use crate::bootfinish::{NO_RESUME_TEXT, RESUME};
use crate::{hibernation, rollback, sh};
use std::fs;
use std::path::Path;

/// What the installer puts on the line (kernel_options in labyrinth-installer.conf) so that the start takes nothing from outside:
/// no credentials, no cloud's metadata, no partition because of its type.
pub const WORDS: [&str; 3] = ["systemd.import_credentials=no", "systemd.imds=no", "systemd.gpt_auto=no"];
const CREDENTIALS: &str = WORDS[0];
const BY_TYPE: &str = WORDS[2];

/// The command that puts them on an installed system's kernel command line.
pub const FIX: &str = "run0 labyrinth-selfcheck --fix-kernel-line";

/// The fix's drop-in on systemd-boot, in /etc/cmdline.d.
pub const DROP_IN: &str = "labyrinth-start.conf";

const DEFAULT: &str = "GRUB_CMDLINE_LINUX_DEFAULT";
const LINUX: &str = "GRUB_CMDLINE_LINUX";
const GRUB_CFG: &str = "/boot/grub/grub.cfg";

/// How many bytes are free where a path is (None: unknown).
pub type Free<'a> = &'a dyn Fn(&str) -> Option<u64>;

/// LINE's words as the kernel has them, without their quotes.
fn bare(line: &str) -> Vec<String> {
    words(line.as_bytes()).into_iter().map(|w| line[w].replace('"', "")).collect()
}

/// A word's name as systemd compares it: - and _ are one.
fn key(word: &str) -> String {
    word.split('=').next().unwrap_or_default().replace('-', "_")
}

/// The last word of LINE with the name of WORD, which is the one that counts.
fn set(line: &str, word: &str) -> Option<String> {
    bare(line).into_iter().rfind(|w| key(w) == key(word))
}

/// Whether WORD switches something off, as systemd reads it.
fn says_no(word: &str) -> bool {
    word.split_once('=').is_some_and(|(_, v)| ["0", "no", "n", "false", "f", "off"].iter().any(|no| v.eq_ignore_ascii_case(no)))
}

/// What a line needs.
#[derive(Debug, Default, PartialEq, Eq)]
struct Want {
    /// those of [`WORDS`] that are not there
    words: Vec<&'static str>,
    /// `noresume`
    no_resume: bool,
    /// these `resume=` words (without quotes), and the one that takes their place
    resume: Option<(Vec<String>, String)>,
}

impl Want {
    fn nothing(&self) -> bool {
        *self == Want::default()
    }

    /// What is to be added.
    fn added(&self) -> Vec<&'static str> {
        self.words.iter().copied().chain(self.no_resume.then_some("noresume")).collect()
    }

    /// The words, and "resume=NEW in the place of resume=OLD".
    fn said(&self) -> String {
        let mut all = vec![];
        if !self.added().is_empty() {
            all.push(self.added().join(" "));
        }
        if let Some((old, new)) = &self.resume {
            all.push(format!("{new} in the place of {}", old.join(" and ")));
        }
        all.join(", and ")
    }

    /// LINE with the new `resume=` in the place of each old one; every other byte stays.
    fn resumed(&self, line: &[u8]) -> Vec<u8> {
        let mut out = line.to_vec();
        let Some((old, new)) = &self.resume else { return out };
        for w in words(line).into_iter().rev() {
            if old.contains(&String::from_utf8_lossy(&line[w.clone()]).replace('"', "")) {
                out.splice(w, new.bytes());
            }
        }
        out
    }
}

/// The disk that / of the system at ROOT is on when cryptsetup opened it: the kernel's name for it (dm-0) and its name in /dev/mapper,
/// which is also its name in the start-up image, where it was opened.
fn opened(root: &str) -> Option<(String, String)> {
    let mounts = fs::read_to_string(at(root, "/proc/self/mountinfo")).ok()?;
    let source = mounts.lines().rev().find_map(|l| {
        let (place, what) = l.split_once(" - ")?;
        (place.split(' ').nth(4)? == "/").then(|| what.split(' ').nth(1))?
    })?;
    let disk = device(root, &boot::unoctal(source))?;
    let about = |what: &str| fs::read_to_string(at(root, &format!("/sys/class/block/{disk}/dm/{what}"))).ok();
    let name = about("name")?.trim_end().to_string();
    let plain = !name.is_empty() && name.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c));
    (plain && about("uuid")?.starts_with("CRYPT-")).then_some((disk, name))
}

/// The kernel's name for the disk or partition that PATH (in /dev) of the system at ROOT leads to.
fn device(root: &str, path: &str) -> Option<String> {
    Some(fs::canonicalize(at(root, path)).ok()?.file_name()?.to_string_lossy().into_owned())
}

/// Whether the word `resume=` (without quotes) names the file system on the opened disk DISK by its UUID, which any drive can carry.
fn by_uuid(root: &str, disk: &str, word: &str) -> bool {
    let value = word.strip_prefix("resume=").unwrap_or_default();
    let Some(uuid) = value.strip_prefix("UUID=").or_else(|| value.strip_prefix("/dev/disk/by-uuid/")) else { return false };
    if !crate::bootfinish::uuid_ok(uuid) {
        return false;
    }
    let uuid = uuid.to_lowercase();
    // (the link is udev's, and can lead to another drive with this UUID; btrfs itself knows which disks it is on)
    Path::new(&at(root, &format!("/sys/fs/btrfs/{uuid}/devices/{disk}"))).exists()
        || device(root, &format!("/dev/disk/by-uuid/{uuid}")).as_deref() == Some(disk)
}

/// The swap areas in use on the system at ROOT, but those in memory, as the kernel names them.
fn swaps(root: &str) -> Vec<String> {
    let all = fs::read_to_string(at(root, "/proc/swaps")).unwrap_or_default();
    let names = all.lines().skip(1).filter_map(|l| l.split_whitespace().next()).map(boot::unoctal);
    names.filter(|n| !n.starts_with("/dev/zram")).collect()
}

/// Whether the system at ROOT may have a swap area that a hibernated system's memory fits into: one in use or in its fstab.
fn swap_on_disk(root: &str) -> bool {
    let in_fstab = |fstab: &str| boot::fstab_fields(fstab).any(|f| f.get(2).is_some_and(|t| t == "swap") && !f[0].starts_with("/dev/zram"));
    !swaps(root).is_empty() || boot::fstab(root).map_or(true, |f| in_fstab(&f))
}

/// What LINE, the kernel line of the system at ROOT, needs. `noresume` only where there is no swap area on a disk: with one and without
/// either word the system may hibernate by systemd's own note in the firmware, and that is not taken away here.
fn wanted(root: &str, line: &str) -> Want {
    let resume: Vec<String> = bare(line).into_iter().filter(|w| w == "noresume" || w.starts_with("resume=")).collect();
    let moved = opened(root).and_then(|(disk, name)| {
        let old: Vec<String> = resume.iter().filter(|w| by_uuid(root, &disk, w)).cloned().collect();
        (!old.is_empty()).then(|| (old, format!("resume=/dev/mapper/{name}")))
    });
    Want {
        words: WORDS.into_iter().filter(|w| set(line, w).is_none()).collect(),
        no_resume: resume.is_empty() && !swap_on_disk(root),
        resume: moved,
    }
}

/// /etc/default/grub's `text` as the line that it gives the kernel: GRUB_CMDLINE_LINUX, then GRUB_CMDLINE_LINUX_DEFAULT. Err: why it
/// cannot be read for certain.
fn grub_line(text: &[u8]) -> Result<String, String> {
    let lines: Vec<&[u8]> = text.split_inclusive(|&c| c == b'\n').collect();
    let value = |name: &str| grub_value(&lines, name).map(|(i, at)| String::from_utf8_lossy(&lines[i][at]).into_owned());
    let set = lines.iter().any(|l| sh::lstrip(l).starts_with(format!("{LINUX}=").as_bytes()));
    Ok(format!("{} {}", if set { value(LINUX)? } else { String::new() }, value(DEFAULT)?))
}

/// The same text with what WANT says.
fn edit_grub(text: &[u8], want: &Want) -> Result<Vec<u8>, String> {
    let lines: Vec<&[u8]> = text.split_inclusive(|&c| c == b'\n').collect();
    let mut new: Vec<Vec<u8>> = lines.iter().map(|l| l.to_vec()).collect();
    for (name, read) in [(LINUX, grub_value(&lines, LINUX).ok()), (DEFAULT, Some(grub_value(&lines, DEFAULT)?))] {
        let Some((i, at)) = read else { continue };
        let mut value = want.resumed(&lines[i][at.clone()]);
        for w in want.added().into_iter().filter(|_| name == DEFAULT) {
            if value.last().is_some_and(|&c| !sh::space(c)) {
                value.push(b' ');
            }
            value.extend_from_slice(w.as_bytes());
        }
        new[i].splice(at, value);
    }
    Ok(new.concat())
}

/// Whether the running system at ROOT, started with LINE, is an older version from the boot menu: one in memory over a snapshot, or a
/// snapshot itself (GRUB's entries have no word for it, and the start-up image decides which of the two it is).
pub(super) fn older(root: &str, line: &str) -> bool {
    let snapshot = |s: String| s.trim_matches('/').split('/').any(|part| part == ".snapshots");
    let overlay = || running_root(root).is_some_and(|(_, kind)| kind == "overlay");
    boot::volatile_session(line) || boot::root_subvolume(line).is_some_and(snapshot) || overlay()
}

/// The folder (or subvolume) that is / in the file system it is on, and that file system's type.
fn running_root(root: &str) -> Option<(String, String)> {
    let mounts = fs::read_to_string(at(root, "/proc/self/mountinfo")).ok()?;
    mounts.lines().rev().find_map(|l| {
        let (place, what) = l.split_once(" - ")?;
        let mut place = place.split(' ').skip(3);
        let (folder, on) = (place.next()?, place.next()?);
        (on == "/").then(|| Some((boot::unoctal(folder), what.split(' ').next()?.to_string())))?
    })
}

/// Whether the subvolume that this system was started from, by LINE, has another name by now: a rollback or an undo has put another in
/// its place, and that one starts next. (On systemd-boot `rollback::PENDING` says so too, and what waits.)
fn set_aside(root: &str, line: &str) -> bool {
    let started = boot::root_subvolume(line);
    started.zip(running_root(root)).is_some_and(|(s, (now, kind))| kind == "btrfs" && s.trim_matches('/') != now.trim_matches('/'))
}

/// Why neither this fix nor the one for AppArmor changes anything in the system at ROOT now: another one starts next, and both write
/// what starts.
pub(super) fn not_now(root: &str) -> Option<String> {
    let started = fs::read_to_string(at(root, "/proc/cmdline")).unwrap_or_default();
    if older(root, &started) {
        return Some("this is an older version started from the boot menu. Start the system itself first".into());
    }
    let aside = "restart first: a rollback has put another system in the place of this one, and that one starts next";
    rollback::restart_first(&at(root, rollback::PENDING)).or_else(|| set_aside(root, &started).then(|| aside.into()))
}

/// The check's line for the system at ROOT; None where there is nothing to say: an older version from the boot menu (its line is its
/// own), or no installed system (the live medium).
pub fn kernel_line(root: &str) -> Option<(Status, String)> {
    let started = fs::read_to_string(at(root, "/proc/cmdline")).ok()?;
    if older(root, &started) {
        return None;
    }
    // (where the files cannot be read for certain, this start's line says what is missing, and the fix says why it cannot add it)
    let line = match Loader::of(root) {
        Loader::SystemdBoot => boot::cmdline(root).unwrap_or_else(|_| started.clone()),
        Loader::Grub => grub_line(&fs::read(at(root, "/etc/default/grub")).ok()?).unwrap_or_else(|_| started.clone()),
    };
    let want = wanted(root, &line);
    if !want.nothing() {
        return Some((
            Status::Warn,
            format!("lacks words that keep the start from taking things from outside: {FIX} puts {} on it", want.said()),
        ));
    }
    if !wanted(root, &started).nothing() {
        return Some((
            Status::Warn,
            format!("this start was without what the kernel's command line has now: restart; if this line is still here then, {FIX}"),
        ));
    }
    let own: Vec<String> = WORDS.iter().filter_map(|w| set(&line, w)).filter(|w| !says_no(w)).collect();
    let mut but = if own.is_empty() { String::new() } else { format!(", but for {}, which somebody has set", own.join(" and ")) };
    if !bare(&line).iter().any(|w| w == "noresume" || w.starts_with("resume=")) {
        but.push_str(", but for the place of a hibernated system's memory, which the firmware says: resume= or noresume would settle it");
    }
    Some((Status::Ok, format!("the start takes nothing from outside{but}")))
}

/// What the system at ROOT uses only because of a partition's type, by the units that systemd-gpt-auto-generator made at this start: a
/// file system that is mounted (or its automount), and swap that is on, unless the fstab names it by now.
fn by_type(root: &str) -> Result<Vec<String>, String> {
    let fstab = boot::fstab(root)?;
    let mounts = fs::read_to_string(at(root, "/proc/self/mountinfo")).unwrap_or_default();
    let mounted: Vec<String> = mounts.lines().filter_map(|l| l.split(' ').nth(4)).map(boot::unoctal).collect();
    let swaps: Vec<String> = swaps(root).iter().filter_map(|s| device(root, s)).collect();
    let named: Vec<String> = boot::fstab_fields(&fstab)
        .filter(|f| f.get(2).is_some_and(|t| t == "swap"))
        .filter_map(|f| device(root, &hibernation::udev_link(&f[0])?))
        .collect();
    let mut found = vec![];
    for e in fs::read_dir(at(root, "/run/systemd/generator.late")).into_iter().flatten().flatten() {
        let Ok(unit) = fs::read_to_string(e.path()) else { continue };
        if !unit.starts_with("# Automatically generated by systemd-gpt-auto-generator") {
            continue;
        }
        // (a path in a unit has its % doubled)
        let field = |name: &str| unit.lines().find_map(|l| l.strip_prefix(name)).map(|v| v.replace("%%", "%"));
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".swap") {
            let Some(what) = field("What=") else { continue };
            // (the unit has a name of this start, by-diskseq)
            if let Some(disk) = device(root, &what).filter(|d| swaps.contains(d) && !named.contains(d)) {
                found.push(format!("the swap on /dev/{disk}"));
            }
        } else if name.ends_with(".mount") || name.ends_with(".automount") {
            let Some(place) = field("Where=") else { continue };
            if mounted.contains(&place) && !boot::fstab_fields(&fstab).any(|f| f[1].trim_end_matches('/') == place) {
                found.push(format!("what is mounted on {place}"));
            }
        }
    }
    found.sort();
    found.dedup();
    Ok(found)
}

/// The names of the credentials that this start took from the firmware, the boot partition or a virtual machine's host.
fn credentials(root: &str) -> Vec<String> {
    let of = |dir| fs::read_dir(at(root, dir)).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned());
    let mut all: Vec<String> = ["/run/credentials/@system", "/run/credentials/@encrypted"].into_iter().flat_map(of).collect();
    all.sort();
    all.dedup();
    all
}

/// Whether LINE lets systemd find / or /usr by a partition's type.
fn root_by_type(line: &str) -> bool {
    let bare = bare(line);
    let root = bare.iter().rfind(|w| w.starts_with("root="));
    let typed = |w: &String| w.split_once('=').is_some_and(|(_, v)| v.starts_with("gpt-auto") || v.starts_with("dissect"));
    root.is_none_or(typed) || bare.iter().any(|w| w.starts_with("mount.usr=") && typed(w))
}

/// Why the words cannot be put on LINE, or that the one who runs this does not want them, when the system at ROOT would lose something.
fn would_lose(root: &str, line: &str, want: &Want, ask: Ask) -> Result<(), String> {
    if want.words.contains(&BY_TYPE) {
        if root_by_type(line) {
            return Err(format!(
                "this system finds its own partitions by their type, which {BY_TYPE} would end. To keep that, put systemd.gpt_auto=yes on \
                 the kernel's command line yourself, then run this again for the other words"
            ));
        }
        let found = by_type(root)?;
        if !found.is_empty() {
            return Err(format!(
                "{} is there only because of the partition's type, and would be gone with {BY_TYPE}. What you want to keep needs a line in \
                 /etc/fstab; let go of the rest with umount or swapoff. Then run this again",
                found.join(" and ")
            ));
        }
    }
    let taken = if want.words.contains(&CREDENTIALS) { credentials(root) } else { vec![] };
    let question = format!(
        "This start took credentials from the firmware, the boot partition or a virtual machine's host:\n{}\
         With {CREDENTIALS} none of them is taken any more. Go on? [y/N] ",
        taken.iter().map(|c| format!("  {c}\n")).collect::<String>()
    );
    if taken.is_empty() || ask(&question) {
        return Ok(());
    }
    Err(format!(
        "{} would stop working, and that takes a yes in a terminal. To keep them, put systemd.import_credentials=yes on the kernel's \
         command line yourself, then run this again for the other words",
        taken.join(", ")
    ))
}

/// Err unless /boot has room for what is written beside the old one, before it takes its place: the largest start-up image (they are
/// made one after the other), or GRUB's menu.
fn room(root: &str, loader: Loader, free: Free) -> Result<(), String> {
    let size = |path: &str| fs::metadata(at(root, path)).map(|m| m.len());
    let need = match loader {
        Loader::SystemdBoot => boot::main_images(root)?.iter().filter_map(|(_, uki)| size(uki).ok()).max().unwrap_or_default(),
        Loader::Grub => {
            size(GRUB_CFG).map_err(|_| format!("there is no {GRUB_CFG}: this system's boot menu is not GRUB's at the usual place"))?
        }
    } + boot::MORE;
    match free(&at(root, boot::BOOT)) {
        Some(free) if free >= need => Ok(()),
        free => Err(boot::no_room(root, free, need)),
    }
}

/// The fix on the system under ROOT ("" for this one), with RUN starting mkinitcpio or grub-mkconfig, ASK putting the question about
/// credentials, and FREE for the room on /boot. Ok: what was done (or that nothing was needed); Err: why nothing was changed, or what
/// is left to do.
pub fn fix(root: &str, run: Run, ask: Ask, free: Free) -> Result<String, String> {
    let nothing = |why: String| format!("{why}; nothing changed");
    if let Some(why) = not_now(root) {
        return Err(nothing(why));
    }
    let started = fs::read_to_string(at(root, "/proc/cmdline")).unwrap_or_default();
    let grub = at(root, "/etc/default/grub");
    let loader = Loader::of(root);
    let (line, starts) = match loader {
        Loader::SystemdBoot => {
            let line = boot::cmdline(root).map_err(|e| nothing(format!("the kernel's command line cannot be read ({e})")))?;
            (line.clone(), line)
        }
        Loader::Grub => {
            let text = fs::read(&grub).map_err(|e| nothing(format!("cannot read {grub} ({e})")))?;
            // (grub-mkconfig writes the root= itself)
            (grub_line(&text).map_err(|why| nothing(format!("{grub}: {why}")))?, started.clone())
        }
    };
    let mut want = wanted(root, &line);
    // (the files have it all: what starts has to have it too, or an earlier run was cut short, or somebody wrote them by hand)
    let only_build = want.nothing();
    if only_build {
        want = wanted(root, &started);
        let built = match loader {
            // (of two kernels the one that started may have its image, and the other not)
            Loader::SystemdBoot => boot::ukis_carry_cmdline(root).is_ok(),
            Loader::Grub => want.nothing() || menu_has_it(root, &at(root, GRUB_CFG)),
        };
        if built {
            let restart = if want.nothing() { "" } else { " Restart, so that it counts." };
            return Ok(format!("the kernel's command line has the words already; nothing changed.{restart}"));
        }
    }
    let away = boot::away(root).map_err(|e| nothing(format!("{e}. {}", boot::FSTAB_AGAIN)))?;
    if !away.is_empty() {
        return Err(nothing(format!("{} is not mounted: mount it first", away.join(" and "))));
    }
    room(root, loader, free).map_err(nothing)?;
    would_lose(root, &starts, &want, ask).map_err(nothing)?;
    let done = match (loader, only_build) {
        (Loader::SystemdBoot, false) => fix_drop_ins(root, &want, run)?,
        (Loader::SystemdBoot, true) => match (run(&["mkinitcpio", "-P"]), boot::ukis_carry_cmdline(root)) {
            (0, Ok(_)) => "the kernel's command line has the words already; built the start-up images again (mkinitcpio -P)".into(),
            (0, Err(e)) => return Err(format!("after mkinitcpio -P, {e}")),
            (code, Ok(_)) => return Err(ended_badly(code)),
            (code, Err(e)) => return Err(format!("mkinitcpio -P failed (exit code {code}), and {e}: {AGAIN}")),
        },
        (Loader::Grub, false) => fix_grub(root, &want, run)?,
        (Loader::Grub, true) => {
            write_menu(root, run, &|new| has_all(root, new))
                .map_err(|e| format!("{} was not written ({e}); it is as it was", at(root, GRUB_CFG)))?;
            format!("{grub} has the words already; wrote {} again", at(root, GRUB_CFG))
        }
    };
    Ok(format!("{done}. Restart, so that it counts."))
}

const AGAIN: &str = "put right what mkinitcpio said, then run sudo mkinitcpio -P before you restart";

/// What there is to say when mkinitcpio ended with CODE and each image has the whole line all the same. (An image of somebody's own
/// preset that nothing signs is such an error at every build; after any other one an image may lack something else.)
fn ended_badly(code: i32) -> String {
    format!(
        "the words are on the kernel's command line and in each start-up image, but mkinitcpio -P ended with an error (exit code {code}): \
         {AGAIN}. An image that it only calls not signed is to be signed as it says instead"
    )
}

/// Puts back each file with the text it had (None: it was not there); those that are another one now.
fn put_back(files: &[(String, Option<Vec<u8>>)]) -> Vec<&str> {
    let back = |(path, old): &&(String, Option<Vec<u8>>)| match old {
        Some(old) => replace(path, old),
        None => sh::rm_f(path),
    };
    // (the last one first: a file can be there twice, and its first text is the old one; where nothing could be written, putting back
    // fails too, and nothing is lost)
    files.iter().rev().filter(|f| back(f).is_err() && fs::read(&f.0).ok() != f.1).map(|(path, _)| path.as_str()).collect()
}

/// The fix on systemd-boot.
fn fix_drop_ins(root: &str, want: &Want, run: Run) -> Result<String, String> {
    let mut was: Vec<(String, Option<Vec<u8>>)> = vec![];
    let written = (|| {
        for name in boot::cmdline_files(root)? {
            let path = at(root, &name);
            let old = fs::read(&path)?;
            let line = |l: &[u8]| if l.starts_with(b"#") { l.to_vec() } else { want.resumed(l) };
            let new = old.split_inclusive(|&c| c == b'\n').map(line).collect::<Vec<_>>().concat();
            if new != old {
                was.push((path.clone(), Some(old)));
                replace(&path, &new)?;
            }
        }
        let words = (DROP_IN, want.words.join(" "), "# labyrinth-selfcheck --fix-kernel-line: the start takes nothing from outside\n");
        let none = (RESUME, if want.no_resume { "noresume".to_string() } else { String::new() }, NO_RESUME_TEXT);
        for (name, add, first) in [words, none].into_iter().filter(|(_, add, _)| !add.is_empty()) {
            let path = at(root, &format!("{}/{name}", boot::CMDLINE_D));
            let old = fs::read(&path).ok();
            // (somebody may have put more into it)
            let text = match &old {
                Some(old) => format!("{}\n{add}\n", String::from_utf8_lossy(old).trim_end()),
                None if first == NO_RESUME_TEXT => first.to_string(),
                None => format!("{first}{add}\n"),
            };
            was.push((path, old));
            boot::cmdline_drop_in(root, name, &text)?;
        }
        Ok::<(), std::io::Error>(())
    })();
    let back = |why: String| match put_back(&was)[..] {
        [] => Ok(why),
        ref lost => {
            Err(format!("{why}, and {} could not be put back: see to the kernel's command line before you restart", lost.join(" and ")))
        }
    };
    if let Err(e) = written {
        let why = back(format!("the kernel's command line cannot be written ({e})"))?;
        return Err(format!("{why}; it is as it was"));
    }
    let code = run(&["mkinitcpio", "-P"]);
    let why = match boot::ukis_carry_cmdline(root) {
        Ok(_) if code == 0 => {
            return Ok(format!(
                "put {} on the kernel's command line in {} and built the start-up images again (mkinitcpio -P)",
                want.said(),
                boot::CMDLINE_D
            ))
        }
        // (built with the old line again they would meet the same error)
        Ok(_) => return Err(ended_badly(code)),
        Err(e) if code == 0 => format!("after mkinitcpio -P, {e}"),
        _ => format!("mkinitcpio -P failed (exit code {code})"),
    };
    let why = back(why)?;
    // (an image that was made before it failed has the new line)
    let code = if boot::ukis_carry_cmdline(root).is_ok() { 0 } else { run(&["mkinitcpio", "-P"]) };
    Err(match boot::ukis_carry_cmdline(root) {
        Ok(_) if code == 0 => format!("{why}. The kernel's command line is as it was, in each start-up image too"),
        Ok(_) => {
            format!("{why}. The kernel's command line is as it was, in each start-up image too, but the images were made again: {AGAIN}")
        }
        Err(e) => format!("{why}. The kernel's command line is as it was, but {e}: {AGAIN}"),
    })
}

/// Err unless an entry of the menu CFG needs nothing more.
fn has_all(root: &str, cfg: &str) -> Result<(), String> {
    let why = "no entry of the new menu has all of it: see what the files in /etc/default/grub.d set";
    menu_has_it(root, cfg).then_some(()).ok_or_else(|| why.into())
}

/// Whether an entry of the menu CFG needs nothing more.
fn menu_has_it(root: &str, cfg: &str) -> bool {
    let text = fs::read(cfg).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let mut kernels = text.lines().map(str::trim_start).filter(|l| l.starts_with("linux ") || l.starts_with("linux\t"));
    kernels.any(|l| wanted(root, l).nothing())
}

/// GRUB's menu, written to grub.cfg.new and put in place only when it has menu entries and GOOD finds nothing wrong in that file.
pub(super) fn write_menu(root: &str, run: Run, good: &dyn Fn(&str) -> Result<(), String>) -> Result<(), String> {
    let cfg = at(root, GRUB_CFG);
    let new = format!("{cfg}.new");
    let placed = if run(&["grub-mkconfig", "-o", new.as_str()]) != 0 {
        Err("grub-mkconfig failed".to_string())
    } else if !sh::grep(&new, menuentry) {
        Err("grub-mkconfig wrote no menu entries".to_string())
    } else {
        good(&new).and_then(|()| fs::rename(&new, &cfg).map_err(|e| e.to_string()))
    };
    if placed.is_err() {
        // (grub-mkconfig writes beside that one too, and leaves it there when it fails)
        let _ = sh::rm_f(&new);
        let _ = sh::rm_f(&format!("{new}.new"));
    }
    placed
}

/// The fix on GRUB; /etc/default/grub goes back to what it was when the menu cannot be written.
fn fix_grub(root: &str, want: &Want, run: Run) -> Result<String, String> {
    let nothing = |why: String| format!("{why}; nothing changed");
    let (grub, cfg) = (at(root, "/etc/default/grub"), at(root, GRUB_CFG));
    let old = fs::read(&grub).map_err(|e| nothing(format!("cannot read {grub} ({e})")))?;
    let text = edit_grub(&old, want).map_err(|why| nothing(format!("{grub}: {why}")))?;
    replace(&grub, &text).map_err(|e| nothing(format!("cannot write {grub} ({e})")))?;
    if let Err(e) = write_menu(root, run, &|new| has_all(root, new)) {
        let back = if replace(&grub, &old).is_err() { "is changed, and could not be put back" } else { "is as it was" };
        return Err(format!("{cfg} was not written ({e}); {grub} {back}"));
    }
    Ok(format!("put {} on the kernel's command line in {grub} and wrote {cfg}", want.said()))
}

/// Whether somebody at a terminal answers QUESTION with yes. (For a program that has called `sh::catch_signals`: a Ctrl+C is a no.)
pub(super) fn yes(question: &str) -> bool {
    sh::stdin_is_terminal() && {
        eprint!("{question}");
        sh::answer().is_some_and(|a| matches!(a.to_ascii_lowercase().as_str(), "y" | "yes"))
    }
}

/// `labyrinth-selfcheck --fix-kernel-line`: the fix on this system, as root only.
pub fn fix_main() -> i32 {
    if crate::py::geteuid() != 0 {
        eprintln!("labyrinth-selfcheck: --fix-kernel-line changes the kernel's command line and the boot files: {FIX}");
        return 1;
    }
    // (a Ctrl+C or a closed terminal ends mkinitcpio or grub-mkconfig, and then the old line is put back)
    sh::catch_signals();
    super::told(fix("", &mut |argv: &[&str]| sh::status(argv), &mut yes, &boot::free_bytes))
}

#[cfg(test)]
mod tests;
