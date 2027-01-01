//! labyrinth-grub-snapshots: the older versions in GRUB's snapshot menu start with a root that can be written to.
//!
//! On a system that starts through GRUB, grub-btrfs writes the menu of the snapshots. A snapshot is read-only, and a desktop does not
//! come up on a root that nothing can be written to. systemd puts a layer in memory over it when the kernel's line has
//! `systemd.volatile=overlay` and the start-up image has systemd-volatile-root (mkinitcpio's hook sd-volatile). But grub-btrfs can only
//! give all its entries the same words, and a snapshot whose image has no such program would not start at all with these. So this goes
//! through the menu that grub-btrfs has made, and gives an entry the line of an older version on systemd-boot (`boot::snapshot_line`)
//! only where
//! - it starts a snapshot of the running system, and the files that it names are there: the kernel is one whose modules the snapshot has,
//!   and the start-up image (read from where the entry has it, so the shared one of a /boot on a partition of its own) is started by
//!   systemd and has what such a start needs (`boot::initramfs::starts_older`);
//! - the snapshot is read-only. One that can be written to starts as it is, and keeps what is changed in it;
//! - the snapshot's own guard (labyrinth-boot-guard.service) also runs on GRUB. With `noresume` on its line an older version starts although
//!   the system is hibernated, and only the guard keeps it from changing the file systems that the hibernated system comes back to.
//!
//! Every other entry stays, byte for byte, as grub-btrfs wrote it, and so does the whole menu when anything goes wrong here or when GRUB's
//! own check does not take what was made. The journal has why. A second run over the same menu changes nothing.
//!
//! To read an image takes a tenth of a second or more, and there can be a hundred. So a comment over each line that this has given says which
//! images it was given for (`stamp`; not where they are on a /boot of its own, as those do change), and in the first of the two ways below grub-btrfs' old menu tells which entries had the line already:
//! what was true of an image is still, when it is the same one and nobody has written to it. (In the second way there is no old menu any more.)
//!
//! It runs in two ways:
//! - `labyrinth-grub-snapshots FILE`: grub-btrfs runs a program over its new menu before that takes the old one's place, and
//!   GRUB_BTRFS_SCRIPT_CHECK names it: a drop-in for grub-btrfsd.service names this one. It ends as grub-script-check does on FILE, which is
//!   all that grub-btrfs asks; what this could not do is no reason to keep the old menu, which may have snapshots that are gone.
//! - `labyrinth-grub-snapshots --menu`, run by /etc/grub.d/42_labyrinth-snapshots after grub-btrfs' own 41: grub-mkconfig starts each of
//!   these on its own, and nothing that one of them has in its environment reaches the next. It goes over the menu that 41 has put in its
//!   place, writes nothing to its output, which is a part of grub.cfg, and ends with 0, or there would be no new grub.cfg. It leaves that menu
//!   alone when GRUB_BTRFS_SCRIPT_CHECK in one of grub-btrfs' settings files names another program: somebody has chosen that one, and
//!   grub-btrfs runs it in the place of this one in the first way too.

use crate::boot::{self, at, initramfs};
use crate::{boot_keeper, kernel_modules, rollback, sh};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;

pub const PROG: &str = "labyrinth-grub-snapshots";
/// GRUB's own check of a menu
const CHECK: &str = "grub-script-check";
/// grub-btrfs' settings, in the order in which it reads them
const SETTINGS: [&str; 2] = ["/etc/default/grub-btrfs/config", "/etc/default/grub"];
const GUARD: &str = "/usr/lib/systemd/system/labyrinth-boot-guard.service";
/// What the guard runs, and the places where somebody can have masked it, put a unit of their own in its place, or changed it
const KEEPER: &str = "/usr/bin/labyrinth-boot-keeper";
const OVER_IT: [&str; 2] = ["/etc/systemd/system/labyrinth-boot-guard.service", "/etc/systemd/system/labyrinth-boot-guard.service.d"];
/// What the guard's unit asked for before it ran on GRUB too
const ONLY_SYSTEMD_BOOT: &str = "ConditionPathExists=/etc/kernel/cmdline";

/// The value of NAME in the settings of grub-btrfs at ROOT: of the last line that gives it one.
fn setting(root: &str, name: &str) -> Option<String> {
    let value = |text: String| {
        let of = |l: &str| l.trim().trim_start_matches("export ").strip_prefix(name)?.strip_prefix('=').map(str::to_string);
        text.lines().filter_map(of).next_back()
    };
    let last = SETTINGS.iter().filter_map(|f| value(String::from_utf8_lossy(&fs::read(at(root, f)).ok()?).into_owned())).next_back()?;
    // (what follows the word is a comment)
    let word = match last.chars().next()? {
        q @ ('"' | '\'') => last[1..].split(q).next(),
        _ => last.split_whitespace().next(),
    };
    word.filter(|w| !w.is_empty() && !w.starts_with('#')).map(str::to_string)
}

/// Whether somebody has given grub-btrfs at ROOT another program for its check.
fn another_check(root: &str) -> bool {
    setting(root, "GRUB_BTRFS_SCRIPT_CHECK").is_some_and(|p| sh::base(&p) != PROG)
}

/// The menu that grub-btrfs at ROOT writes.
fn menu(root: &str) -> String {
    let folder = setting(root, "GRUB_BTRFS_GBTRFS_DIRNAME").or_else(|| setting(root, "GRUB_BTRFS_GRUB_DIRNAME"));
    format!("{}/grub-btrfs.cfg", folder.unwrap_or_else(|| "/boot/grub".into()).trim_end_matches('/'))
}

/// Where grub-btrfs puts the old menu aside while it makes a new one for MENU.
fn old(menu: &str) -> String {
    format!("{menu}.bkp")
}

/// The last whole menu that grub-btrfs at ROOT has made. While it makes the next one, which takes long with many snapshots, that is the one
/// that it has put aside: the menu's own file is missing then, and in the end it is there and not yet whole.
pub fn whole_menu(root: &str) -> String {
    let menu = at(root, &menu(root));
    let old = old(&menu);
    // (it can be put aside between the first two looks)
    sh::cat(&old).or_else(|| sh::cat(&menu)).or_else(|| sh::cat(&old)).unwrap_or_default()
}

/// That menu's file, if it is there and this is to go through it.
fn to_go_through(root: &str) -> Option<String> {
    Some(at(root, &menu(root))).filter(|file| sh::is_file(file) && !another_check(root))
}

/// The files that a line of an entry names, WORD "PATH" "PATH"..., and what comes after the last of them.
pub fn named<'a>(line: &'a str, word: &str) -> Option<(Vec<&'a str>, &'a str)> {
    let mut rest = line.trim_start().strip_prefix(word)?.strip_prefix(' ')?;
    let mut files = vec![];
    while let Some((file, after)) = rest.trim_start().strip_prefix('"').and_then(|r| r.split_once('"')) {
        files.push(file);
        rest = after;
    }
    (!files.is_empty()).then_some((files, rest))
}

/// The version of the kernel in DATA, the beginning of its file, as the boot protocol for x86 has it. Signing does not change it.
fn release(data: &[u8]) -> Option<String> {
    let place = data.get(0x202..0x210).filter(|h| h.starts_with(b"HdrS")).map(|h| u16::from_le_bytes([h[12], h[13]]))?;
    let text = data.get(usize::from(place) + 0x200..)?;
    let word: Vec<u8> = text.iter().copied().take_while(|b| b.is_ascii_graphic()).collect();
    String::from_utf8(word).ok().filter(|v| !v.is_empty() && !v.contains('/'))
}

/// Whether GRUB takes the WORDS of an entry apart as `boot::words` does, and the LINE that is made of them too. It knows more signs than
/// the kernel: one of them outside of quotes would end the command, or open quotes of another kind.
fn plain(words: &str, line: &str) -> bool {
    let mut quoted = false;
    let known = words.chars().all(|c| {
        quoted ^= c == '"';
        c != '\\' && (quoted || !"';|&<>#".contains(c))
    });
    // (the name of a subvolume can have any sign, and grub-btrfs puts it in quotes)
    let ours = boot::words(line).into_iter().filter(|w| w.starts_with("rootflags="));
    known && !quoted && ours.flat_map(str::chars).all(|c| c.is_ascii_alphanumeric() || "@._/-:=,+~".contains(c))
}

/// What the image at PATH is: its number, its size, and when it was written and last changed in any way (nobody can set that one by hand).
/// The snapshots share the image of a kernel between two updates, and each of them has it under the same number and with the same times.
fn stamp(path: &str) -> Result<String, String> {
    let m = fs::metadata(path).map_err(|e| format!("{path}: {e}"))?;
    Ok(format!("{}:{}:{}.{}:{}.{}", m.ino(), m.len(), m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec()))
}

/// What was found out about a kernel's version and the stamps of its images.
type Seen = HashMap<String, Result<(), String>>;

/// The word with which the comment over a line that this has given begins; the version and the stamps come after it.
const NOTE: &str = "# labyrinth-grub-snapshots:";

/// An entry that has the line: the name of its snapshot's submenu, which has the time of that one in it, its linux line, its initrd one, and
/// the comment.
type Entry = (String, String, String, String);

/// The NAME of a submenu without what grub-btrfs fills it up with: each column is as wide as its longest entry in the whole menu, so another
/// snapshot can change that of every one.
fn narrow(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Each entry of the menu TEXT with a linux line and an initrd one: the number of the linux line, the name of the submenu, and the initrd line.
fn entries(text: &str) -> Vec<(usize, &str, &str)> {
    let (mut all, mut snapshot, mut linux) = (vec![], "", None);
    for (i, line) in text.split('\n').enumerate() {
        match line.split_whitespace().next().unwrap_or_default() {
            "linux" => linux = Some(i),
            "initrd" => all.extend(linux.take().map(|l| (l, snapshot, line))),
            // (an entry without one has no start-up image, and the next one begins)
            "menuentry" | "submenu" | "}" => {
                linux = None;
                if line.starts_with("submenu") {
                    snapshot = line;
                }
            }
            _ => {}
        }
    }
    all
}

/// The entries of the menu FILE that start an older version that can be written to.
fn have_it(file: &str) -> HashSet<Entry> {
    let text = fs::read_to_string(file).unwrap_or_default();
    let lines: Vec<&str> = text.split('\n').collect();
    let note = |l: usize| lines.get(l.checked_sub(1)?)?.trim_start().strip_prefix(NOTE);
    let all = entries(&text).into_iter().filter(|(l, ..)| boot::volatile_session(lines[*l]));
    all.filter_map(|(l, snapshot, initrd)| Some((narrow(snapshot), lines[l].into(), initrd.into(), note(l)?.trim().into()))).collect()
}

/// Whether the snapshot in FOLDER can be written to. (One that cannot be asked counts as read-only, as grub-btrfs' snapshots are.)
fn writable(folder: &str) -> bool {
    // BTRFS_IOC_SUBVOL_GETFLAGS, BTRFS_SUBVOL_RDONLY
    let mut flags = 0u64;
    fs::File::open(folder).is_ok_and(|f| unsafe { libc::ioctl(f.as_raw_fd(), 0x8008_9419, &mut flags) } == 0) && flags & 2 == 0
}

/// The system whose menu it is.
struct System<'a> {
    root: &'a str,
    writable: &'a dyn Fn(&str) -> bool,
    /// what had the line in the menu before this one
    had: HashSet<Entry>,
    /// its subvolume, without a slash at its ends
    subvolume: String,
    seen: Seen,
}

impl System<'_> {
    /// Where the file is that GRUB has at PATH, for an entry that starts SNAPSHOT (a folder here), which is SUBVOLUME: in the snapshot, or
    /// on a partition of its own, whose files GRUB names from the top of that one.
    fn file(&self, path: &str, subvolume: &str, snapshot: &str) -> String {
        match path.trim_start_matches('/').strip_prefix(subvolume).filter(|rest| rest.starts_with('/')) {
            Some(rest) => format!("{snapshot}{rest}"),
            None => at(self.root, &format!("/boot{path}")),
        }
    }

    /// The number of the snapshot of this system that SUBVOLUME is.
    fn number<'s>(&self, subvolume: &'s str) -> Option<&'s str> {
        let n = subvolume.strip_prefix(&self.subvolume)?.strip_prefix("/.snapshots/")?.strip_suffix("/snapshot")?;
        sh::digits(n).then_some(n)
    }

    /// The line with which an entry in the submenu NAME starts an older version that can be written to, for its LINUX line and its INITRD
    /// one, and the comment over it. None: it starts something else, or can be written to, or has that line. Err: the snapshot's number, and
    /// why it stays as it is.
    fn entry(&mut self, name: &str, linux: &str, initrd: &str) -> Result<Option<String>, (String, String)> {
        let Some((kernel, words)) = named(linux, "linux") else { return Ok(None) };
        let Some(subvolume) = boot::root_subvolume(words).map(|s| s.trim_matches('/').to_string()) else { return Ok(None) };
        let Some(n) = self.number(&subvolume) else { return Ok(None) };
        let mut line = boot::snapshot_line(words, &subvolume);
        // (when it was taken, as on systemd-boot)
        line.extend(boot_keeper::taken(&rollback::xml(&format!("{}/.snapshots/{n}/info.xml", self.root), "date")).map(|w| format!(" {w}")));
        let start = &linux[..linux.len() - words.len()];
        let new = format!("{start} {line}");
        let snapshot = format!("{}/.snapshots/{n}/snapshot", self.root);
        if new == linux || (self.writable)(&snapshot) {
            return Ok(None);
        }
        if !plain(words, &line) {
            return Err((n.to_string(), "its line has signs that GRUB reads in its own way".into()));
        }
        let had = |note: &str| self.had.contains(&(narrow(name), new.clone(), initrd.to_string(), note.to_string()));
        let (known, images, version) = self.starts(&snapshot, &subvolume, kernel[0], initrd).map_err(|why| (n.to_string(), why))?;
        // (only for files in the snapshot itself: those of a /boot on a partition of its own do change, and FAT has no such times)
        let plain = |i: &String| i.starts_with(&snapshot) && fs::symlink_metadata(i).is_ok_and(|m| m.is_file());
        let own = images.iter().all(plain);
        if !(own && had(&known)) {
            self.can(&snapshot, &version, &images, &known, &line).map_err(|why| (n.to_string(), why))?;
        }
        let indent = &linux[..linux.len() - linux.trim_start().len()];
        Ok(Some(if own { format!("{indent}{NOTE} {known}\n{new}") } else { new }))
    }

    /// Whether the SNAPSHOT has what it starts with, its KERNEL, the images of INITRD and a guard; Err: why not. What is known of the images
    /// (the kernel's version and their stamps, from before they are read), where they are, and the version.
    fn starts(&self, snapshot: &str, subvolume: &str, kernel: &str, initrd: &str) -> Result<(String, Vec<String>, String), String> {
        let unit = fs::read_to_string(format!("{snapshot}{GUARD}")).unwrap_or_default();
        if unit.is_empty() || unit.lines().any(|l| l.trim() == ONLY_SYSTEMD_BOOT) {
            return Err("it was made before an older version could look for a hibernated system on GRUB".into());
        }
        let there = |f: &str| fs::symlink_metadata(format!("{snapshot}{f}")).is_ok();
        if OVER_IT.iter().any(|f| there(f)) || !there(KEEPER) {
            return Err("its look for a hibernated system (labyrinth-boot-guard.service) was changed or switched off".into());
        }
        let file = self.file(kernel, subvolume, snapshot);
        let mut head = vec![];
        fs::File::open(&file).and_then(|f| f.take(0x1_0400).read_to_end(&mut head)).map_err(|e| format!("{file}: {e}"))?;
        let version = release(&head).ok_or("the version of the kernel cannot be read")?;
        if !kernel_modules::are_there(snapshot, &version) {
            return Err(format!("the modules of the kernel {version} are not there"));
        }
        let (images, _) = named(initrd, "initrd").ok_or("it has no start-up image")?;
        let images: Vec<String> = images.iter().map(|i| self.file(i, subvolume, snapshot)).collect();
        let stamps = images.iter().map(|i| stamp(i)).collect::<Result<Vec<_>, _>>()?;
        Ok((format!("{version} {}", stamps.join(" ")), images, version))
    }

    /// Whether the IMAGES for the kernel VERSION, KNOWN by their stamps, start the SNAPSHOT with LINE; Err: why not.
    fn can(&mut self, snapshot: &str, version: &str, images: &[String], known: &str, line: &str) -> Result<(), String> {
        if let Some(can) = self.seen.get(known) {
            return can.clone();
        }
        let mut data = vec![];
        for path in images {
            data.extend(fs::read(path).map_err(|e| format!("{path}: {e}"))?);
        }
        let can = initramfs::starts_older(snapshot, version, line, &data).map_err(|why| format!("the start-up image {why}"));
        self.seen.insert(known.to_string(), can.clone());
        can
    }

    /// The menu TEXT with the lines of the entries that can have them, and why others stay as they are: the numbers of the snapshots for each reason.
    fn with_layer(&mut self, text: &str) -> (String, BTreeMap<String, Vec<String>>) {
        let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
        let mut stay: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (l, name, initrd) in entries(text) {
            match self.entry(name, &lines[l], initrd) {
                Ok(Some(new)) => lines[l] = new,
                Ok(None) => {}
                Err((n, why)) => {
                    let of = stay.entry(why).or_default();
                    if !of.contains(&n) {
                        of.push(n);
                    }
                }
            }
        }
        (lines.join("\n"), stay)
    }
}

/// Where grub-btrfs has its menu, and where the old one of that, while FILE is the new one that it has just made.
fn places(file: &str) -> Option<(String, String)> {
    let menu = format!("{}.cfg", file.strip_suffix(".new")?);
    let old = old(&menu);
    Some((menu, old))
}

/// The old menu in its place again, as a copy, while this goes through the new one FILE: grub-btrfs puts it aside before, and a computer
/// that is switched off in between would have no older versions in its boot menu. (grub-btrfs writes over it afterwards, or puts the old one
/// there.)
fn keep_old(file: &str) {
    let Some((menu, old)) = places(file).filter(|(menu, _)| !sh::exists(menu)) else { return };
    if let (Ok(text), Ok(m)) = (fs::read(&old), fs::metadata(&old)) {
        let _ = sh::replace_file(&menu, &text, m.mode() & 0o7777, Some((m.uid(), m.gid())));
    }
}

/// The menu FILE of the system at ROOT gone through. WRITABLE: whether the snapshot in a folder can be written to; TAKES: whether GRUB's own
/// check takes a menu. What to say; Err: why the file is as it was.
fn run(root: &str, file: &str, writable: &dyn Fn(&str) -> bool, takes: &dyn Fn(&str) -> bool) -> Result<Vec<String>, String> {
    let of = |e: io::Error| format!("{file}: {e}");
    // (a name in it can be in any encoding, and the file is written as it was read)
    let text = String::from_utf8(fs::read(file).map_err(of)?).map_err(|_| format!("{file} is no text in UTF-8"))?;
    let (folder, _) = boot::running_root(root).filter(|(_, kind)| kind == "btrfs").ok_or("the system's root is no btrfs subvolume")?;
    let had = places(file).map(|(_, old)| have_it(&old)).unwrap_or_default();
    let subvolume = folder.trim_matches('/').into();
    let mut system = System { root: root.trim_end_matches('/'), writable, had, subvolume, seen: Seen::new() };
    let (new, stay) = system.with_layer(&text);
    if new != text {
        // beside it, so that it takes its place at once, and under a name that neither GRUB nor grub-btrfs has a use for
        let beside = format!("{file}.labyrinth");
        let m = fs::metadata(file).map_err(of)?;
        let put = || {
            sh::replace_file(&beside, new.as_bytes(), m.mode() & 0o7777, Some((m.uid(), m.gid()))).map_err(|e| format!("{beside}: {e}"))?;
            if !takes(&beside) {
                return Err(format!("{CHECK} does not take what was made of {file}"));
            }
            // (grub-btrfs takes no lock: its service can have written a newer one while this read the images. Whoever did that goes over it)
            if fs::read(file).map_err(of)? != text.as_bytes() {
                return Err(format!("{file} was written once more meanwhile"));
            }
            fs::rename(&beside, file).and_then(|()| boot::sync_renamed(file)).map_err(of)
        };
        if let Err(why) = put() {
            let _ = fs::remove_file(&beside);
            return Err(why);
        }
    }
    let line = |(why, n): (String, Vec<String>)| {
        let which = if n.len() == 1 { "snapshot" } else { "snapshots" };
        format!("{which} {}: read-only and without a desktop when started from the boot menu: {why}", n.join(", "))
    };
    Ok(stay.into_iter().map(line).collect())
}

/// M in the journal (as a notice: grub-btrfs' service lets nothing less through), and where somebody sees what this program says.
fn say(m: &str) {
    sh::quiet(&["logger", "-t", PROG, "-p", "user.notice", "--", m]);
    if std::env::var_os("JOURNAL_STREAM").is_none() {
        err(&format!("{PROG}: {m}\n"));
    }
}

/// M to standard error, if anybody takes it: this ends with the code of GRUB's own check, also when nobody does.
fn err(m: &str) {
    let _ = io::stderr().write_all(m.as_bytes());
}

/// GRUB's own check of FILE, whose words are for whoever reads ours; its exit code. Nothing goes to the output.
fn check(file: &str) -> i32 {
    let (code, said) = sh::combined(&[CHECK, file]);
    err(&String::from_utf8_lossy(&said));
    code
}

fn through(file: &str) {
    match run("", file, &writable, &|f| check(f) == 0) {
        Ok(said) => {
            said.into_iter().chain(crate::boot_keeper::once::menu_changed(&[])).for_each(|m| say(&m));
        }
        Err(why) => say(&format!("the older versions in the boot menu stay as grub-btrfs wrote them: {why}")),
    }
}

/// ARGS with the program's own name first.
pub fn main(args: &[String]) -> i32 {
    match &args[1.min(args.len())..] {
        [file] if !file.starts_with('-') => {
            keep_old(file);
            through(file);
            check(file)
        }
        [menu_of] if menu_of == "--menu" => {
            if let Some(file) = to_go_through("") {
                through(&file);
            }
            0
        }
        _ => {
            err(&format!("usage: {PROG} FILE | --menu\n"));
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::initramfs::tests::{cpio, SYSTEMD};
    use crate::testutil::TempDir;
    use std::cell::RefCell;

    const V: &str = "7.4.0-3-cachyos";
    const LTS: &str = "6.18.9-1-cachyos-lts";
    /// What a person and the installer have put on the line, as grub-btrfs writes it, here of an encrypted root
    const WORDS: &str =
        "quiet acpi_osi=\"Windows 2015\" lsm=landlock,bpf rd.luks.name=d1e5=labyrinth-root rd.luks.key=d1e5=/crypto_keyfile.bin \
                         root=/dev/mapper/labyrinth-root";

    /// An entry as grub-btrfs 4.14 writes it: KERNEL and the images, each a path in the snapshot, or with a "/" before it one on a partition of
    /// its own.
    fn entry(n: u64, kernel: &str, images: &[&str], words: &str) -> String {
        let path = |f: &str| if f.starts_with('/') { f.into() } else { format!("/@/.snapshots/{n}/snapshot/boot/{f}") };
        let images: Vec<String> = images.iter().map(|i| format!("\"{}\"", path(i))).collect();
        format!(
            "    menuentry '  {kernel} & x' --class snapshots --class os $menuentry_id_option 'gnulinux-snapshots-16d5' {{\n        \
             if [ x$feature_all_video_module = xy ]; then\n        insmod all_video\n        fi\n        echo 'Loading Kernel: {kernel} ...'\n        \
             linux \"{}\" root=UUID=16d5  {words} rootflags=compress=zstd:1,subvol=\"@/.snapshots/{n}/snapshot\"\n        \
             echo 'Loading Initramfs: x ...'\n        initrd {}\n    }}\n",
            path(kernel),
            images.join(" ")
        )
    }

    /// The line that such an entry has after this.
    fn older(n: u64, kernel: &str, words: &str) -> String {
        format!(
            "        linux \"/@/.snapshots/{n}/snapshot/boot/{kernel}\" root=UUID=16d5 {words} \
             rootflags=subvol=@/.snapshots/{n}/snapshot,compress=zstd:1 ro systemd.volatile=overlay noresume systemd.swap=no"
        )
    }

    fn kernel(version: &str) -> Vec<u8> {
        let mut b = vec![0; 0x3000];
        b[0x202..0x206].copy_from_slice(b"HdrS");
        b[0x20e..0x210].copy_from_slice(&0x2000u16.to_le_bytes());
        let text = format!("{version} (somebody@somewhere) #1 SMP\0");
        b[0x2200..0x2200 + text.len()].copy_from_slice(text.as_bytes());
        b
    }

    /// The start-up image of the kernel VERSION, without the files in LESS.
    fn image(version: &str, less: &[&str]) -> Vec<u8> {
        let modules = ["dep.bin", "alias.bin", "softdep", "devname"].map(|l| format!("usr/lib/modules/{version}/modules.{l}"));
        let kernel = ["btrfs", "overlay", "dm-crypt"].map(|m| format!("usr/lib/modules/{version}/kernel/{m}.ko.zst"));
        let mut files: Vec<(&str, &[u8])> = vec![("init", SYSTEMD), ("usr/lib/systemd/systemd", b"program")];
        files.extend([("usr/lib/systemd/systemd-volatile-root", &b"program"[..]), ("usr/lib/systemd/systemd-cryptsetup", b"program")]);
        files.extend(modules.iter().map(|m| (m.as_str(), &b"list"[..])).chain(kernel.iter().map(|m| (m.as_str(), &b"module"[..]))));
        cpio(&files.into_iter().filter(|(f, _)| !less.iter().any(|l| f.ends_with(l))).collect::<Vec<_>>())
    }

    struct Made {
        t: TempDir,
    }

    impl Made {
        /// A system on the subvolume @ with a menu, and no snapshot yet.
        fn new() -> Made {
            let made = Made { t: TempDir::new() };
            made.put(
                "/proc/self/mountinfo",
                b"1 0 0:1 / / rw - rootfs rootfs rw\n29 1 0:30 /@ / rw,noatime - btrfs /dev/mapper/r rw,subvolid=256\n",
            );
            made
        }

        fn root(&self) -> String {
            self.t.p("")
        }

        fn put(&self, path: &str, data: &[u8]) {
            let p = at(&self.root(), path);
            fs::create_dir_all(p.rsplit_once('/').unwrap().0).unwrap();
            fs::write(p, data).unwrap();
        }

        /// The snapshot N with both kernels, each with an image that has all.
        fn snapshot(&self, n: u64) {
            let of = |path: &str| format!("/.snapshots/{n}/snapshot{path}");
            self.put(&of("/etc/fstab"), b"UUID=16d5 / btrfs compress=zstd:1,subvol=/@ 0 0\n");
            self.put(&of(GUARD), b"[Unit]\nConditionKernelCommandLine=systemd.volatile=overlay\n");
            self.put(&of(KEEPER), b"program");
            for (base, v) in [("linux-cachyos", V), ("linux-cachyos-lts", LTS)] {
                self.put(&of(&format!("/boot/vmlinuz-{base}")), &kernel(v));
                self.put(&of(&format!("/boot/initramfs-{base}.img")), &image(v, &[]));
                for m in ["btrfs", "overlay", "dm-crypt"] {
                    self.put(&of(&format!("/usr/lib/modules/{v}/kernel/{m}.ko.zst")), b"module");
                }
                self.put(
                    &of(&format!("/usr/lib/modules/{v}/modules.dep")),
                    b"kernel/btrfs.ko.zst:\nkernel/overlay.ko.zst:\nkernel/dm-crypt.ko.zst:\n",
                );
                self.put(&of(&format!("/usr/lib/modules/{v}/modules.dep.bin")), b"list");
                self.put(&of(&format!("/usr/lib/modules/{v}/modules.devname")), b"");
            }
        }

        /// What becomes of the menu TEXT, and what is said. GRUB's check takes everything.
        fn run(&self, text: &str) -> (String, Vec<String>) {
            self.put("/boot/grub/grub-btrfs.cfg", text.as_bytes());
            let file = self.t.p("boot/grub/grub-btrfs.cfg");
            let said = run(&self.root(), &file, &|_| false, &|_| true).unwrap();
            let once = fs::read_to_string(&file).unwrap();
            // a second run finds nothing to do, and does not write the file again
            let before = fs::metadata(&file).unwrap().ino();
            assert_eq!(run(&self.root(), &file, &|_| false, &|_| panic!("nothing to check")).unwrap(), said);
            assert_eq!((fs::read_to_string(&file).unwrap(), fs::metadata(&file).unwrap().ino()), (once.clone(), before));
            assert_eq!(fs::read_dir(self.t.p("boot/grub")).unwrap().count(), 1, "nothing is left beside it");
            (once, said)
        }
    }

    fn linux_lines(text: &str) -> Vec<&str> {
        text.lines().filter(|l| l.trim_start().starts_with("linux ")).collect()
    }

    #[test]
    fn each_kernel_of_an_entry_that_can_gets_the_line_of_an_older_version() {
        let made = Made::new();
        made.snapshot(7);
        made.put("/.snapshots/7/snapshot/boot/amd-ucode.img", &cpio(&[("kernel/x86/microcode/AuthenticAMD.bin", b"code")]));
        let resume = format!("{WORDS} resume=UUID=16d5 resume_offset=533");
        let menu = [
            "submenu '| 2027-01-01 | @/.snapshots/7/snapshot |' {\n    submenu '| x |' { echo }\n\n",
            &entry(7, "vmlinuz-linux-cachyos", &["amd-ucode.img", "initramfs-linux-cachyos.img"], &resume),
            "\n",
            &entry(7, "vmlinuz-linux-cachyos-lts", &["initramfs-linux-cachyos-lts.img"], WORDS),
            "}\n",
        ]
        .concat();
        let (new, said) = made.run(&menu);
        assert_eq!(said, Vec::<String>::new());
        let want = [older(7, "vmlinuz-linux-cachyos", WORDS), older(7, "vmlinuz-linux-cachyos-lts", WORDS)];
        assert_eq!(linux_lines(&new), want);
        // nothing else in it has changed
        let ours = |l: &str| ["linux ", NOTE].iter().any(|w| l.trim_start().starts_with(w));
        let rest = |t: &str| t.lines().filter(|l| !ours(l)).map(String::from).collect::<Vec<_>>();
        assert_eq!(rest(&new), rest(&menu));
        assert!(new.ends_with("}\n"));
    }

    /// The line says when the snapshot was taken, as on systemd-boot; a date of another form adds nothing. (`run` counts that a second run
    /// writes nothing.)
    #[test]
    fn the_line_says_when_the_snapshot_was_taken() {
        let made = Made::new();
        let (k, i) = ("vmlinuz-linux-cachyos", "initramfs-linux-cachyos.img");
        for (date, word) in [
            ("2026-12-28 19:05:09", " labyrinth.taken=2026-12-28T19:05:09Z"),
            ("2026-02-30 19:05:09", ""),
            ("2026-12-28 19:05:09; halt", ""),
            ("", ""),
        ] {
            made.snapshot(7);
            made.put(
                "/.snapshots/7/info.xml",
                format!("<?xml version=\"1.0\"?>\n<snapshot>\n  <date>{date}</date>\n</snapshot>\n").as_bytes(),
            );
            let (new, said) = made.run(&entry(7, k, &[i], WORDS));
            assert_eq!((linux_lines(&new), said), (vec![format!("{}{word}", older(7, k, WORDS)).as_str()], vec![]), "{date}");
        }
    }

    #[test]
    fn an_entry_that_would_not_start_with_it_stays_as_it_is() {
        let (k, i) = ("vmlinuz-linux-cachyos", "initramfs-linux-cachyos.img");
        let image_at = "/.snapshots/7/snapshot/boot/initramfs-linux-cachyos.img";
        // what is done to the snapshot, and what is said of it
        type Case<'a> = (&'a dyn Fn(&Made), &'a str);
        let changed = "its look for a hibernated system (labyrinth-boot-guard.service) was changed or switched off";
        let of_it = |path: &str| format!("/.snapshots/7/snapshot{path}");
        let lists = |m: &Made| {
            m.put(&of_it(&format!("/usr/lib/modules/{V}/modules.dep")), b"kernel/btrfs.ko.zst:\nkernel/dm-crypt.ko.zst:\n");
            m.put(image_at, &image(V, &["overlay.ko.zst"]));
        };
        let cases: [Case; 14] = [
            // the guard masked, another in its place, a change to it, and its program gone
            (
                &|m| {
                    fs::create_dir_all(at(&m.root(), &of_it("/etc/systemd/system"))).unwrap();
                    std::os::unix::fs::symlink("/dev/null", at(&m.root(), &of_it(OVER_IT[0]))).unwrap();
                },
                changed,
            ),
            (&|m| m.put(&of_it(OVER_IT[0]), b"[Unit]\n"), changed),
            (&|m| m.put(&of_it(&format!("{}/x.conf", OVER_IT[1])), b"[Unit]\n"), changed),
            (&|m| fs::remove_file(at(&m.root(), &of_it(KEEPER))).unwrap(), changed),
            (&lists, "the start-up image is for a kernel without overlayfs"),
            (&|m| m.put(image_at, &image(V, &["systemd-volatile-root"])), "the start-up image lacks systemd-volatile-root"),
            (&|m| m.put(image_at, &image(V, &["overlay.ko.zst"])), "the start-up image lacks the module overlay"),
            // busybox' own /init: it knows nothing of the word, also where systemd is beside it
            (
                &|m| m.put(image_at, &[image(V, &[]), cpio(&[("init", b"#!/usr/bin/ash")])].concat()),
                "the start-up image is not started by systemd",
            ),
            (&|m| m.put(image_at, &image(V, &[])[..900]), "the start-up image is not whole"),
            (&|m| fs::remove_file(at(&m.root(), image_at)).unwrap(), "initramfs-linux-cachyos.img: No such file"),
            (&|m| m.put("/.snapshots/7/snapshot/boot/vmlinuz-linux-cachyos", b"short"), "the version of the kernel cannot be read"),
            (
                &|m| m.put("/.snapshots/7/snapshot/boot/vmlinuz-linux-cachyos", &kernel("9.9-1")),
                "the modules of the kernel 9.9-1 are not there",
            ),
            (
                &|m| m.put(&format!("/.snapshots/7/snapshot{GUARD}"), format!("[Unit]\n{ONLY_SYSTEMD_BOOT}\n").as_bytes()),
                "it was made before an older version could look for a hibernated system on GRUB",
            ),
            (
                &|m| fs::remove_file(at(&m.root(), &format!("/.snapshots/7/snapshot{GUARD}"))).unwrap(),
                "it was made before an older version could look for a hibernated system on GRUB",
            ),
        ];
        for (change, why) in cases {
            let made = Made::new();
            made.snapshot(7);
            made.snapshot(8);
            change(&made);
            let (odd, good) = (entry(7, k, &[i], WORDS), entry(8, k, &[i], WORDS));
            let (new, said) = made.run(&(odd.clone() + &good));
            assert!(new.starts_with(&odd), "{why}: {new}");
            assert_eq!(linux_lines(&new)[1], older(8, k, WORDS), "the next one has what it needs");
            assert_eq!(said.len(), 1, "{said:?}");
            assert!(said[0].starts_with("snapshot 7: read-only and without a desktop") && said[0].contains(why), "{why}: {said:?}");
        }
    }

    #[test]
    fn what_starts_no_snapshot_of_this_system_stays_and_nothing_is_said() {
        let made = Made::new();
        made.snapshot(7);
        let good = entry(7, "vmlinuz-linux-cachyos", &["initramfs-linux-cachyos.img"], WORDS);
        for other in [
            // another system's on the same disk, the home folder's, another program's, and the system itself
            good.replace("@/.snapshots", "@other/.snapshots"),
            good.replace("@/.snapshots", "@home/.snapshots"),
            good.replace("@/.snapshots/7/snapshot", "timeshift-btrfs/snapshots/7/@"),
            good.replace("@/.snapshots/7/snapshot", "@/.snapshots/7x/snapshot"),
            good.replace("@/.snapshots/7/snapshot", "@"),
            good.replace("rootflags=", "flags="),
            good.replace("linux \"", "linuxefi \""),
            good.replace("linux \"", "linux $x\""),
            "menuentry '| no snapshot |' { echo }\n".into(),
            String::new(),
        ] {
            assert_eq!(made.run(&other), (other.clone(), vec![]));
        }
    }

    /// The kernels of a /boot on a partition of its own are the present ones, for every snapshot.
    #[test]
    fn a_shared_boot_starts_only_the_snapshots_that_have_the_modules_of_its_kernel() {
        let made = Made::new();
        for n in [7, 8] {
            made.snapshot(n);
            fs::remove_dir_all(made.t.p(&format!(".snapshots/{n}/snapshot/boot"))).unwrap();
        }
        made.put("/boot/vmlinuz-linux-cachyos", &kernel(V));
        made.put("/boot/initramfs-linux-cachyos.img", &image(V, &[]));
        fs::rename(
            made.t.p(&format!(".snapshots/8/snapshot/usr/lib/modules/{V}")),
            made.t.p(".snapshots/8/snapshot/usr/lib/modules/7.3-1"),
        )
        .unwrap();
        let of = |n| entry(n, "/vmlinuz-linux-cachyos", &["/initramfs-linux-cachyos.img"], WORDS);
        let (new, said) = made.run(&(of(7) + &of(8)));
        assert!(linux_lines(&new)[0].ends_with(" ro systemd.volatile=overlay noresume systemd.swap=no"), "{new}");
        assert!(new.ends_with(&of(8)));
        let words = "snapshot 8: read-only and without a desktop when started from the boot menu: the modules of the kernel";
        assert!(said.len() == 1 && said[0].starts_with(words), "{said:?}");
    }

    #[test]
    fn a_snapshot_that_can_be_written_to_starts_as_it_is() {
        let made = Made::new();
        made.snapshot(7);
        made.snapshot(8);
        let of = |n| entry(n, "vmlinuz-linux-cachyos", &["initramfs-linux-cachyos.img"], WORDS);
        made.put("/boot/grub/grub-btrfs.cfg", (of(7) + &of(8)).as_bytes());
        let file = made.t.p("boot/grub/grub-btrfs.cfg");
        let seven = made.t.p(".snapshots/7/snapshot");
        assert_eq!(run(&made.root(), &file, &|folder| folder == seven, &|_| true), Ok(vec![]));
        let new = fs::read_to_string(&file).unwrap();
        assert!(new.starts_with(&of(7)), "{new}");
        assert_eq!(linux_lines(&new)[1], older(8, "vmlinuz-linux-cachyos", WORDS));
        // (a folder that is no subvolume cannot be asked)
        assert!(!writable(&seven) && !writable(&made.t.p("none")));
    }

    /// The image of an entry that had the line in the old menu is not read again while it is the same: here the kernel's list has
    /// no overlayfs any more, and no image would do.
    #[test]
    fn what_the_old_menu_had_is_not_asked_again_while_the_image_is_the_same() {
        let (k, i) = ("vmlinuz-linux-cachyos", "initramfs-linux-cachyos.img");
        let menu = |time: &str, entry: &str| {
            format!("submenu '| {time} | @/.snapshots/7/snapshot |' {{\n    submenu '| x |' {{ echo }}\n{entry}}}\n")
        };
        let of = |made: &Made, old: &str, new: &str| {
            made.put("/boot/grub/grub-btrfs.cfg.bkp", old.as_bytes());
            made.put("/boot/grub/grub-btrfs.new", new.as_bytes());
            let file = made.t.p("boot/grub/grub-btrfs.new");
            let said = run(&made.root(), &file, &|_| false, &|_| true).unwrap();
            (fs::read_to_string(&file).unwrap(), said.len())
        };
        let list = format!("/.snapshots/7/snapshot/usr/lib/modules/{V}/modules.dep");
        let at_image = format!("/.snapshots/7/snapshot/boot/{i}");
        let again = |made: &Made| made.put(&list, b"kernel/btrfs.ko.zst:\n");
        let raw = menu("10:00", &entry(7, k, &[i], WORDS));
        let with = |made: &Made| {
            made.snapshot(7);
            let (with, said) = of(made, "", &raw);
            assert_eq!((linux_lines(&with), said), (vec![older(7, k, WORDS).as_str()], 0));
            again(made);
            with
        };
        let made = Made::new();
        let had = with(&made);
        assert_eq!(of(&made, &had, &raw), (had.clone(), 0));
        assert_eq!(of(&made, &had, &had), (had.clone(), 0), "the line is there");
        // (another snapshot has made the columns wider)
        let wide = |menu: &str| menu.replace("| 10:00 |", "| 10:00      |");
        assert_eq!(of(&made, &had, &wide(&raw)), (wide(&had), 0));
        assert_eq!(of(&made, &wide(&had), &raw), (had.clone(), 0));
        // it had not got it; the comment is gone; another snapshot with that number; other words on the line
        let bare: String = had.split_inclusive('\n').filter(|l| !l.contains(NOTE)).collect();
        let other = menu("11:00", &entry(7, k, &[i], WORDS));
        let words = menu("10:00", &entry(7, k, &[i], "quiet"));
        for (old, new) in [(&raw, &raw), (&bare, &raw), (&had, &other), (&had, &words)] {
            assert_eq!(of(&made, old, new), (new.clone(), 1));
        }
        // the image is another one, whatever its times say: written to with its time put back, an older one in its place, a link to one
        let file = at(&made.root(), &at_image);
        let changes: [&dyn Fn(); 3] = [
            &|| {
                let time = fs::metadata(&file).unwrap().modified().unwrap();
                made.put(&at_image, &image(V, &["systemd-volatile-root"]));
                fs::File::options().write(true).open(&file).unwrap().set_modified(time).unwrap();
            },
            &|| fs::rename(made.t.p("older.img"), &file).unwrap(),
            &|| {
                fs::rename(&file, made.t.p("same.img")).unwrap();
                std::os::unix::fs::symlink(made.t.p("same.img"), &file).unwrap();
            },
        ];
        for change in changes {
            let _ = fs::remove_file(&file);
            made.put("/older.img", &image(V, &["systemd-volatile-root"]));
            let had = with(&made);
            change();
            assert_eq!(of(&made, &had, &raw), (raw.clone(), 1));
        }
        fs::remove_file(&file).unwrap();
        assert_eq!(of(&made, &had, &raw), (raw.clone(), 1));
        // nor does the old menu say anything of the guard, or of a shared /boot
        let had = with(&made);
        fs::remove_file(made.t.p(&format!(".snapshots/7/snapshot{GUARD}"))).unwrap();
        assert_eq!(of(&made, &had, &raw), (raw, 1));
        made.snapshot(7);
        made.put("/boot/vmlinuz-linux-cachyos", &kernel(V));
        made.put("/boot/initramfs-linux-cachyos.img", &image(V, &[]));
        let raw = menu("10:00", &entry(7, &format!("/{k}"), &[&format!("/{i}")], WORDS));
        let (had, _) = of(&made, "", &raw);
        assert!(had != raw && !had.contains(NOTE), "{had}");
        again(&made);
        assert_eq!(of(&made, &had, &raw), (raw, 1));
    }

    /// LAB-133: with two kernels the quote that was left of each line joined the two entries, and GRUB's own check took that.
    #[test]
    fn a_blank_between_quotes_ends_no_word_and_what_grub_reads_in_its_own_way_stays() {
        let made = Made::new();
        made.snapshot(7);
        let both = |words: &str| {
            [("vmlinuz-linux-cachyos", "initramfs-linux-cachyos.img"), ("vmlinuz-linux-cachyos-lts", "initramfs-linux-cachyos-lts.img")]
                .map(|(k, i)| entry(7, k, &[i], words))
                .concat()
        };
        let (new, said) = made.run(&both("quiet resume=\"PARTLABEL=Linux swap\" foo=\"a  b rw;c\" splash"));
        assert_eq!(said, Vec::<String>::new());
        let want = ["", "-lts"].map(|k| older(7, &format!("vmlinuz-linux-cachyos{k}"), "quiet foo=\"a  b rw;c\" splash"));
        assert_eq!(linux_lines(&new), want);
        for odd in ["foo='a b'", "foo=a\\ b", "foo=\"a\\$b\"", "quiet #note", "a;b", "a>b", "rootflags=noatime;x", "rootflags=\"a b\""] {
            let menu = both(odd);
            let (new, said) = made.run(&menu);
            assert_eq!(new, menu, "{odd}");
            assert!(said.len() == 1 && said[0].ends_with("its line has signs that GRUB reads in its own way"), "{said:?}");
        }
        // a quote that nothing closes swallows the root's words too: no entry of a snapshot is seen there
        let open = both("foo=\"a");
        assert_eq!(made.run(&open), (open.clone(), vec![]));
        // the root's own subvolume, whose name grub-btrfs puts in quotes
        for name in ["@;x", "my root", "@$x"] {
            let mounts = format!("29 1 0:30 /{} / rw - btrfs /dev/mapper/r rw\n", name.replace(' ', "\\040"));
            made.put("/proc/self/mountinfo", mounts.as_bytes());
            let menu = both(WORDS).replace("@/.snapshots", &format!("{name}/.snapshots"));
            let (new, said) = made.run(&menu);
            assert_eq!((new, said.len()), (menu, 1), "{name}");
        }
    }

    /// grub-btrfs' service can write a menu of its own while this reads the images for an older one.
    #[test]
    fn a_menu_that_was_written_meanwhile_stays() {
        let made = Made::new();
        made.snapshot(7);
        made.put("/boot/grub/grub-btrfs.cfg", entry(7, "vmlinuz-linux-cachyos", &["initramfs-linux-cachyos.img"], WORDS).as_bytes());
        let file = made.t.p("boot/grub/grub-btrfs.cfg");
        let newer = |f: &str| {
            assert_ne!(f, file);
            fs::write(&file, "newer").is_ok()
        };
        assert!(run(&made.root(), &file, &|_| false, &newer).unwrap_err().ends_with("was written once more meanwhile"));
        assert_eq!(fs::read_to_string(&file).unwrap(), "newer");
        assert_eq!(fs::read_dir(made.t.p("boot/grub")).unwrap().count(), 1);
    }

    #[test]
    fn the_old_menu_is_in_its_place_while_the_new_one_is_gone_through() {
        let t = TempDir::new();
        let (menu, old, new) = (t.p("grub-btrfs.cfg"), t.p("grub-btrfs.cfg.bkp"), t.p("grub-btrfs.new"));
        fs::write(&new, "new").unwrap();
        keep_old(&new);
        assert!(!sh::exists(&menu), "there was none");
        fs::write(&old, "old").unwrap();
        keep_old(&menu);
        assert!(!sh::exists(&menu), "not the new one");
        keep_old(&new);
        assert_eq!([&menu, &old, &new].map(|f| fs::read_to_string(f).unwrap()), ["old", "old", "new"]);
        fs::write(&menu, "another").unwrap();
        keep_old(&new);
        assert_eq!(fs::read_to_string(&menu).unwrap(), "another");
    }

    #[test]
    fn the_snapshots_that_stay_are_named_once_for_each_reason() {
        let made = Made::new();
        let mut menu = String::new();
        for n in [9, 8, 7] {
            made.snapshot(n);
            fs::remove_file(made.t.p(&format!(".snapshots/{n}/snapshot{GUARD}"))).unwrap();
            for (k, i) in
                [("vmlinuz-linux-cachyos", "initramfs-linux-cachyos.img"), ("vmlinuz-linux-cachyos-lts", "initramfs-linux-cachyos-lts.img")]
            {
                menu += &entry(n, k, &[i], WORDS);
            }
        }
        let (new, said) = made.run(&menu);
        assert_eq!(new, menu);
        assert!(said.len() == 1 && said[0].starts_with("snapshots 9, 8, 7: read-only"), "{said:?}");
    }

    #[test]
    fn a_menu_that_cannot_be_gone_through_stays_as_it_was() {
        let made = Made::new();
        made.snapshot(7);
        let text = entry(7, "vmlinuz-linux-cachyos", &["initramfs-linux-cachyos.img"], WORDS);
        made.put("/boot/grub/grub-btrfs.cfg", text.as_bytes());
        let file = made.t.p("boot/grub/grub-btrfs.cfg");
        let as_it_was = || {
            assert_eq!(fs::read_to_string(&file).unwrap(), text);
            assert_eq!(fs::read_dir(made.t.p("boot/grub")).unwrap().count(), 1);
        };
        // GRUB's check is asked about the new one, before that is in its place
        let asked = RefCell::new(vec![]);
        let no = |f: &str| {
            asked.borrow_mut().push((f.to_string(), fs::read_to_string(f).unwrap().contains("systemd.volatile=overlay")));
            as_old(&file, &text)
        };
        fn as_old(file: &str, text: &str) -> bool {
            assert_eq!(fs::read_to_string(file).unwrap(), text);
            false
        }
        assert!(run(&made.root(), &file, &|_| false, &no).unwrap_err().starts_with("grub-script-check does not take what was made of"));
        assert_eq!(*asked.borrow(), [(format!("{file}.labyrinth"), true)]);
        as_it_was();
        // an older version, whose root is an overlay, and no root at all
        for mounts in ["29 1 0:30 / / rw - overlay overlay rw\n", ""] {
            made.put("/proc/self/mountinfo", mounts.as_bytes());
            assert_eq!(run(&made.root(), &file, &|_| false, &|_| true), Err("the system's root is no btrfs subvolume".into()));
            as_it_was();
        }
        fs::write(&file, b"menuentry '\xff' { echo }\n").unwrap();
        assert!(run(&made.root(), &file, &|_| false, &|_| true).unwrap_err().ends_with("is no text in UTF-8"));
        assert!(run(&made.root(), &made.t.p("none"), &|_| false, &|_| true).unwrap_err().contains("No such file"));
    }

    #[test]
    fn somebody_s_own_check_and_folder_are_found_in_the_settings() {
        let made = Made::new();
        let root = made.root();
        assert!(!another_check(&root));
        assert_eq!(menu(&root), "/boot/grub/grub-btrfs.cfg");
        for (text, other) in [
            ("#GRUB_BTRFS_SCRIPT_CHECK=grub2-script-check\n", false),
            ("GRUB_BTRFS_SCRIPT_CHECK=\n", false),
            ("GRUB_BTRFS_SCRIPT_CHECK=\"\" # none\n", false),
            ("GRUB_BTRFS_SCRIPT_CHECK=labyrinth-grub-snapshots\n", false),
            ("GRUB_BTRFS_SCRIPT_CHECK=grub2-script-check\n", true),
            ("  export GRUB_BTRFS_SCRIPT_CHECK='my check' # mine\n", true),
            ("GRUB_BTRFS_SCRIPT_CHECK=mine\nGRUB_BTRFS_SCRIPT_CHECK=labyrinth-grub-snapshots # the last one\n", false),
        ] {
            made.put(SETTINGS[0], text.as_bytes());
            assert_eq!(another_check(&root), other, "{text}");
        }
        // the second file is read after the first
        made.put(SETTINGS[1], b"GRUB_TIMEOUT=2\nGRUB_BTRFS_SCRIPT_CHECK=true\nGRUB_BTRFS_GRUB_DIRNAME=\"/boot/grub2\"\n");
        assert!(another_check(&root));
        assert_eq!(menu(&root), "/boot/grub2/grub-btrfs.cfg");
        made.put(SETTINGS[0], b"GRUB_BTRFS_GBTRFS_DIRNAME=/boot/snapshots/\n");
        assert_eq!(menu(&root), "/boot/snapshots/grub-btrfs.cfg");
        // grub-mkconfig's way: only a menu that is there, and only where nobody has chosen another check
        made.put("/boot/snapshots/grub-btrfs.cfg", b"");
        assert_eq!(to_go_through(&root), None);
        made.put(SETTINGS[1], b"");
        assert_eq!(to_go_through(&root), Some(made.t.p("boot/snapshots/grub-btrfs.cfg")));
        fs::remove_file(made.t.p("boot/snapshots/grub-btrfs.cfg")).unwrap();
        assert_eq!(to_go_through(&root), None);
    }

    #[test]
    fn a_kernel_s_version_is_where_the_boot_protocol_has_it() {
        assert_eq!(release(&kernel(V)).as_deref(), Some(V));
        let mut odd = kernel(V);
        odd[0x202] = b'X';
        for data in [&odd[..], &kernel(V)[..0x206], &kernel(V)[..0x2200], &kernel("../../x"), b""] {
            assert_eq!(release(data), None);
        }
    }
}
