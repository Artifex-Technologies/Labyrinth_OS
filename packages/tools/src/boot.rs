//! The boot files of a system that starts through systemd-boot, in one place for the programs that keep them: the snapshot
//! keeper (labyrinth-boot-keeper, src/boot_keeper.rs), and the clean-up, the finishing step, the rollback and the rescue.
//!
//! The installer's side is Yggdrasil's docs/CONTRACTS.md, "systemd-boot installs": a system starts through systemd-boot when
//! /etc/kernel/cmdline exists (`Loader::of`), which only the installer writes; whatever adds words to the command line writes its own
//! /etc/cmdline.d/<owner>.conf, and both go into each unified kernel image (UKI, `cmdline`). mkinitcpio makes the start-up image alone:
//! a preset written here (`uki_preset`) keeps it inside the root subvolume, in /var/lib/labyrinth/boot, so that every snapshot holds
//! the one that belongs to its kernel. The keeper makes every UKI, the system's own (boot_keeper/images.rs) and a snapshot's from that
//! snapshot's files, with the running system's stub (`STUB`, labyrinth-boot-stub's; `Uki`, with the PE writer in boot/pe.rs: no
//! binutils at run time), once its start-up image has what a start needs (`Uki::starts`, boot/initramfs.rs), and writes every file
//! whole (`write_synced`; on /boot as boot/fat.rs says). A signature comes from `Uki::signed` alone, for an image that was made a
//! moment ago from files on the root, in a folder there or in memory, and never for one read from /boot (`sign`: `sbctl sign -o`, never
//! `-s`, so the file never enters sbctl's list; `sign_inside` signs inside another system with its own keys, as a rollback does). The
//! menu's settings are one file on the EFI partition (`esp`), loader.conf, whose lines the install leaves and a repair writes again
//! (`loader_conf`); a word for the command line goes into a drop-in of its own (`cmdline_drop_in`).

pub mod anew;
pub mod fat;
pub mod initramfs;
pub mod pe;
pub mod placed;
pub mod second;

use crate::own_disk::{self, Own};
use crate::sh;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::fs;
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

/// The command line every UKI carries; the installer's alone (its presence means systemd-boot).
pub const CMDLINE: &str = "/etc/kernel/cmdline";
/// mkinitcpio's other place for it, read when /etc has none.
pub const CMDLINE_USR: &str = "/usr/lib/kernel/cmdline";
/// Every other owner's words: <owner>.conf.
pub const CMDLINE_D: &str = "/etc/cmdline.d";
/// The start-up images, inside the root subvolume, so a snapshot keeps the one of its own kernel (root's alone: 0700).
pub const IMAGES: &str = "/var/lib/labyrinth/boot";
/// mkinitcpio's presets.
pub const PRESETS: &str = "/etc/mkinitcpio.d";
/// The one that its hook writes for a kernel without any; on systemd-boot the keeper is there first, with ours (`uki_preset`).
pub const TEMPLATE: &str = "/usr/share/mkinitcpio/hook.preset";
/// The EFI stub, the start of every UKI: systemd's, built by labyrinth-boot-stub with a patch that leaves out what it takes from
/// outside the signed image (a start-up image a menu entry names, credentials, extension images and add-ons from the EFI
/// partition). It is under /usr/lib/initcpio so that mkinitcpio's pacman hook builds the images again when it changes.
pub const STUB: &str = "/usr/lib/initcpio/labyrinth/linuxx64.efi.stub";
/// systemd's own, which the tests build with where it is installed.
#[cfg(test)]
pub const SYSTEMD_STUB: &str = "/usr/lib/systemd/boot/efi/linuxx64.efi.stub";
/// $BOOT, where the UKIs and the menu's entries are (the EFI partition, or the boot partition beside it).
pub const BOOT: &str = "/boot";
/// The installed system as it was at the end of the install: labyrinth-install-bootfinish's snapshot.
pub const FRESH_INSTALL: &str = "Fresh Labyrinth OS install";
/// systemd-boot's program on the EFI partition (what bootctl installs, and the firmware's boot entry starts).
pub const LOADER: &str = "/EFI/systemd/systemd-bootx64.efi";
/// The same in the system, as its package brings it
pub const PROGRAM: &str = "/usr/lib/systemd/boot/efi/systemd-bootx64.efi";
/// And signed: `bootctl` copies this one when it is there
pub const PROGRAM_SIGNED: &str = "/usr/lib/systemd/boot/efi/systemd-bootx64.efi.signed";
/// The kernel the menu starts by default: loader.conf's `default` names its UKI.
pub const MAIN_KERNEL: &str = "linux-cachyos";
/// What an earlier version of labyrinth-rollback kept of the files that it replaced on /boot, one folder per subvolume it set aside; the
/// keeper removes a folder once its subvolume is gone.
pub const ROLLBACK: &str = "/boot/rollback";

/// ROOT with PATH (absolute) under it; ROOT "" or "/" is the running system.
pub fn at(root: &str, path: &str) -> String {
    format!("{}{path}", root.trim_end_matches('/'))
}

/// How a system starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loader {
    Grub,
    SystemdBoot,
}

impl Loader {
    /// The system at ROOT: systemd-boot when it has /etc/kernel/cmdline, else GRUB (every install from before it).
    pub fn of(root: &str) -> Loader {
        if Path::new(&at(root, CMDLINE)).exists() {
            Loader::SystemdBoot
        } else {
            Loader::Grub
        }
    }
}

/// Whether a kernel command line starts a system whose root is thrown away at shutdown (systemd.volatile, the last one given;
/// the snapshot entries use `overlay`): such a session must never change the boot files.
pub fn volatile_session(cmdline: &str) -> bool {
    let last = cmdline.split_whitespace().rfind(|w| *w == "systemd.volatile" || w.starts_with("systemd.volatile="));
    match last.map(|w| w.split_once('=').map_or("yes", |(_, v)| v)) {
        None => false,
        Some(v) => !matches!(v, "no" | "false" | "0" | "off" | "n" | "f"),
    }
}

// ---- the command line, as mkinitcpio merges it

/// Order of GNU sort -V on two absolute paths (gnulib's filevercmp, whose special cases for names starting with "." never
/// apply to them): the file suffixes (.conf) are left out first, then runs of digits compare as numbers, letters before other
/// characters, "~" before everything.
pub fn version_order(a: &str, b: &str) -> Ordering {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let (pa, pb) = (prefix_len(a), prefix_len(b));
    match verrevcmp(&a[..pa], &b[..pb]) {
        Ordering::Equal if pa != a.len() || pb != b.len() => verrevcmp(a, b),
        r => r,
    }
}

/// gnulib's file_prefixlen: the length before the suffixes (".conf", ".tar.gz": a "." then a letter or "~", then letters,
/// digits and "~") that end the name.
fn prefix_len(s: &[u8]) -> usize {
    let (n, mut i, mut prefix) = (s.len(), 0, 0);
    while i < n {
        i += 1;
        prefix = i;
        while i + 1 < n && s[i] == b'.' && (s[i + 1].is_ascii_alphabetic() || s[i + 1] == b'~') {
            i += 2;
            while i < n && (s[i].is_ascii_alphanumeric() || s[i] == b'~') {
                i += 1;
            }
        }
    }
    prefix
}

fn order(c: u8) -> i32 {
    match c {
        b'0'..=b'9' => 0,
        c if c.is_ascii_alphabetic() => c as i32,
        b'~' => -1,
        c => c as i32 + 256,
    }
}

/// gnulib's verrevcmp (Debian's version order).
fn verrevcmp(a: &[u8], b: &[u8]) -> Ordering {
    let (mut i, mut j) = (0, 0);
    let digit = |s: &[u8], k: usize| k < s.len() && s[k].is_ascii_digit();
    while i < a.len() || j < b.len() {
        while (i < a.len() && !a[i].is_ascii_digit()) || (j < b.len() && !b[j].is_ascii_digit()) {
            let x = if i < a.len() { order(a[i]) } else { 0 };
            let y = if j < b.len() { order(b[j]) } else { 0 };
            if x != y {
                return x.cmp(&y);
            }
            i += 1;
            j += 1;
        }
        while i < a.len() && a[i] == b'0' {
            i += 1;
        }
        while j < b.len() && b[j] == b'0' {
            j += 1;
        }
        let mut first = Ordering::Equal;
        while digit(a, i) && digit(b, j) {
            if first == Ordering::Equal {
                first = a[i].cmp(&b[j]);
            }
            i += 1;
            j += 1;
        }
        if digit(a, i) {
            return Ordering::Greater;
        }
        if digit(b, j) {
            return Ordering::Less;
        }
        if first != Ordering::Equal {
            return first;
        }
    }
    Ordering::Equal
}

/// The files `find DIR -xtype f -name '*.conf'` gives: in every folder below (folders behind links not entered), each name
/// ending in .conf that is a file or a link to one.
fn conf_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            conf_files(&p, out);
        } else if e.file_name().as_encoded_bytes().ends_with(b".conf") && fs::metadata(&p).is_ok_and(|m| m.is_file()) {
            out.push(p);
        }
    }
}

/// The command line mkinitcpio 42 puts into the UKIs of the system at ROOT, byte for byte before the section's own newline
/// and NUL: /etc/kernel/cmdline (else /usr/lib/kernel/cmdline), then /etc/cmdline.d/*.conf in GNU sort -V order of their
/// paths (one of two that order as equal is dropped, as `sort -u` does); of each the lines that do not start with "#" and are
/// not empty, each followed by a space, runs of spaces made one (`grep '^[^#]' | tr -s '\n' ' '`). NotFound when there is no
/// file at all: mkinitcpio would then take the running system's /proc/cmdline, which is never right for an image.
pub fn cmdline(root: &str) -> io::Result<String> {
    cmdline_without(root, "")
}

/// The files `cmdline` merges, in its order, as paths in the system at ROOT. NotFound when there is none.
pub fn cmdline_files(root: &str) -> io::Result<Vec<String>> {
    let is_file = |f: &&str| Path::new(&at(root, f)).exists() && !Path::new(&at(root, f)).is_dir();
    let mut files: Vec<String> = [CMDLINE, CMDLINE_USR].into_iter().find(is_file).map(str::to_string).into_iter().collect();
    let base = at(root, "");
    let mut drop_ins = vec![];
    conf_files(Path::new(&at(root, CMDLINE_D)), &mut drop_ins);
    let mut drop_ins: Vec<String> =
        drop_ins.into_iter().map(|p| p.to_string_lossy().into_owned()).filter_map(|p| p.strip_prefix(&base).map(str::to_string)).collect();
    drop_ins.sort();
    drop_ins.sort_by(|a, b| version_order(a, b));
    drop_ins.dedup_by(|a, b| version_order(a, b) == Ordering::Equal);
    files.append(&mut drop_ins);
    if files.is_empty() {
        return Err(io::Error::new(io::ErrorKind::NotFound, format!("no {CMDLINE}")));
    }
    Ok(files)
}

/// `cmdline` without /etc/cmdline.d/NAME: what every other file says.
pub fn cmdline_without(root: &str, name: &str) -> io::Result<String> {
    let mut files = cmdline_files(root)?;
    files.retain(|f| *f != format!("{CMDLINE_D}/{name}"));
    if files.is_empty() {
        return Err(io::Error::new(io::ErrorKind::NotFound, format!("no {CMDLINE}")));
    }
    let mut text = vec![];
    for f in &files {
        let b = fs::read(at(root, f))?;
        for line in b.split(|&c| c == b'\n') {
            if line.first().is_some_and(|&c| c != b'#') {
                text.extend_from_slice(line);
                text.push(b' ');
            }
        }
    }
    text.dedup_by(|a, b| *a == b' ' && *b == b' ');
    String::from_utf8(text).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "the command line isn't UTF-8"))
}

/// Writes /etc/cmdline.d/NAME of the system at ROOT whole (0644; the folder made when it is missing): an owner's words for
/// the command line, which reach the UKIs at their next build (`mkinitcpio -P`). TEXT is the file's lines; one that starts
/// with "#" is a comment.
pub fn cmdline_drop_in(root: &str, name: &str, text: &str) -> io::Result<()> {
    if name.is_empty() || name.contains('/') || !name.ends_with(".conf") {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("invalid drop-in name '{name}'")));
    }
    let dir = at(root, CMDLINE_D);
    sh::mkdir_p(&dir)?;
    write_synced(&format!("{dir}/{name}"), text.as_bytes(), 0o644)
}

/// The words of a command LINE as the kernel takes it apart: a blank between double quotes ends none. The quotes are still in them.
pub fn words(line: &str) -> Vec<&str> {
    let mut quoted = false;
    let ends = |c: char| {
        quoted ^= c == '"';
        c.is_ascii_whitespace() && !quoted
    };
    line.split(ends).filter(|w| !w.is_empty()).collect()
}

/// The root's btrfs subvolume on a command line: the last subvol= of its rootflags (systemd joins every rootflags= word).
pub fn root_subvolume(line: &str) -> Option<String> {
    // (the quotes in a word are not part of it)
    let flags = words(line).into_iter().filter_map(|w| w.replace('"', "").strip_prefix("rootflags=").map(str::to_string));
    let last = |f: String| f.split(',').filter_map(|o| o.strip_prefix("subvol=")).next_back().map(str::to_string);
    flags.rev().find_map(last).filter(|s| !s.is_empty())
}

/// The folder (or subvolume) that is / in the file system it is on, and that file system's type, of the system at ROOT.
pub fn running_root(root: &str) -> Option<(String, String)> {
    let mounts = fs::read_to_string(at(root, "/proc/self/mountinfo")).ok()?;
    mounts.lines().rev().find_map(|l| {
        let (place, what) = l.split_once(" - ")?;
        let mut place = place.split(' ').skip(3);
        let (folder, on) = (place.next()?, place.next()?);
        (on == "/").then(|| Some((unoctal(folder), what.split(' ').next()?.to_string())))?
    })
}

/// A snapshot's line: LINE (the snapshot's own, merged) with its root on SUBVOLUME (one rootflags word, in the place of the
/// first, its other options kept, subvol and subvolid replaced), no resume words and no `rw`, and at the end `ro` (the root's
/// file system is mounted read-only, so nothing but btrfs' replayed log is written to it before the hibernation guard has
/// looked; the local file systems after it make it writable), `systemd.volatile=overlay` (a root that is thrown away at
/// shutdown, over the read-only snapshot), `noresume` (a hibernated image is never taken up there) and `systemd.swap=no`
/// (no swap on a disk that fstab names is used there: turning one on erases the hibernated image in it, and nothing orders that
/// after the guard; zram stays). The words that asked for such a swap go with the resume words.
pub fn snapshot_line(line: &str, subvolume: &str) -> String {
    let swap = [
        "resume",
        "resume_offset",
        "resumeflags",
        "resumedelay",
        "resumewait",
        "noresume",
        "systemd.swap",
        "systemd.swap-extra",
        "rd.systemd.swap-extra",
        // (the keeper's and the menu's own word, at the end of a line that they have made already)
        "labyrinth.taken",
    ];
    let mut words: Vec<String> = vec![];
    let (mut flags, mut place) = (vec![format!("subvol={subvolume}")], None);
    for w in self::words(line) {
        let bare = w.replace('"', "");
        let key = bare.split_once('=').map_or(bare.as_str(), |(k, _)| k);
        if let Some(f) = bare.strip_prefix("rootflags=") {
            place.get_or_insert(words.len());
            flags.extend(
                f.split(',').filter(|o| !o.is_empty() && !o.starts_with("subvol=") && !o.starts_with("subvolid=")).map(str::to_string),
            );
        } else if !swap.contains(&key) && key != "systemd.volatile" && bare != "rw" && bare != "ro" {
            words.push(w.to_string());
        }
    }
    let flags = flags.join(",");
    let quote = if flags.contains(|c: char| c.is_ascii_whitespace()) { "\"" } else { "" };
    words.insert(place.unwrap_or(words.len()), format!("rootflags={quote}{flags}{quote}"));
    words.extend(["ro", "systemd.volatile=overlay", "noresume", "systemd.swap=no"].map(str::to_string));
    words.join(" ")
}

// ---- the system's kernels and presets

/// os-release of ROOT as mkinitcpio reads it: /etc/os-release, else /usr/lib/os-release; only a plain file (a link may point
/// out of a snapshot).
pub fn os_release(root: &str) -> io::Result<Vec<u8>> {
    for f in ["/etc/os-release", "/usr/lib/os-release"] {
        let p = at(root, f);
        if fs::symlink_metadata(&p).is_ok_and(|m| m.is_file()) {
            return fs::read(&p);
        }
    }
    Err(io::Error::new(io::ErrorKind::NotFound, "no os-release"))
}

/// The value of KEY in the text of an os-release file, without its quotes; None when it has none.
pub fn os_field(text: &str, key: &str) -> Option<String> {
    let value = text.lines().filter_map(|l| l.strip_prefix(key)?.strip_prefix('=')).next_back()?;
    Some(value.trim().trim_matches(|c| c == '"' || c == '\'').to_string()).filter(|v| !v.is_empty())
}

/// The system's ID in os-release (labyrinth): the first part of its UKIs' names and of its snapshot entries' sort-key.
pub fn os_id(root: &str) -> io::Result<String> {
    let id = os_field(&String::from_utf8_lossy(&os_release(root)?), "ID").unwrap_or_default();
    if id.is_empty() || !id.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-')) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "os-release has no usable ID"));
    }
    Ok(id)
}

/// The kernels installed at ROOT: (package base, version) for each /usr/lib/modules/<version> with a pkgbase file and a
/// vmlinuz, by package base. Of several versions of one base only the installed one counts: Arch's kernel-modules-hook puts
/// the old folder of an updated kernel back whole until the restart. All of them count when pacman's database at ROOT (a
/// snapshot holds its own) does not know which one it is.
pub fn kernels(root: &str) -> Vec<(String, String)> {
    let modules = at(root, "/usr/lib/modules");
    let mut out = vec![];
    for e in fs::read_dir(&modules).into_iter().flatten().flatten() {
        let ver = e.file_name().to_string_lossy().into_owned();
        let dir = format!("{modules}/{ver}");
        let base = fs::read_to_string(format!("{dir}/pkgbase")).map(|b| b.trim().to_string()).unwrap_or_default();
        if crate::install_cleanup::pkgbase_ok(&base) && fs::symlink_metadata(format!("{dir}/vmlinuz")).is_ok_and(|m| m.is_file()) {
            out.push((base, ver));
        }
    }
    out.sort();
    if out.windows(2).any(|k| k[0].0 == k[1].0) {
        let owned = owned_kernels(root);
        let known: Vec<String> = out.iter().filter(|(_, v)| owned.contains(v)).map(|(b, _)| b.clone()).collect();
        out.retain(|(b, v)| owned.contains(v) || !known.contains(b));
    }
    out
}

/// The versions whose vmlinuz in /usr/lib/modules a package owns, by the file lists in pacman's database at ROOT.
fn owned_kernels(root: &str) -> Vec<String> {
    let mut out = vec![];
    for e in fs::read_dir(at(root, "/var/lib/pacman/local")).into_iter().flatten().flatten() {
        let files = fs::read(e.path().join("files")).unwrap_or_default();
        for line in files.split(|b| *b == b'\n') {
            if let Some(v) = line.strip_prefix(b"usr/lib/modules/").and_then(|l| l.strip_suffix(b"/vmlinuz")) {
                out.push(String::from_utf8_lossy(v).into_owned());
            }
        }
    }
    out
}

/// The UKI of kernel BASE on a system with the ID, where the menu's default finds it (/boot/EFI/Linux/<id>-*.efi).
pub fn main_uki(id: &str, base: &str) -> String {
    format!("/boot/EFI/Linux/{id}-{base}.efi")
}

/// Kernel BASE's copy, which its preset names: mkinitcpio reads the kernel's version from it, and its pacman hook writes it. On the
/// root, beside the start-up image, so that a kernel update changes nothing on /boot until the new image is whole.
pub fn kernel_copy(base: &str) -> String {
    format!("{IMAGES}/vmlinuz-{base}")
}

/// Where the presets of an earlier version had it.
pub fn copy_on_boot(base: &str) -> String {
    format!("/boot/vmlinuz-{base}")
}

/// The kernel VERSION in its package.
pub fn kernel(version: &str) -> String {
    format!("/usr/lib/modules/{version}/vmlinuz")
}

/// Kernel BASE's start-up image, on the root.
pub fn image(base: &str) -> String {
    format!("{IMAGES}/initramfs-{base}.img")
}

/// The preset of kernel BASE: its start-up image (`image`) and the kernel's copy (`kernel_copy`), both on the root. The unified image
/// on /boot is not mkinitcpio's work any more: that writes one straight to its place, and a power cut there leaves none that starts.
/// The keeper makes it as soon as the start-up image is there (`SCRIPT`).
pub fn preset_text(base: &str) -> String {
    format!(
        "# mkinitcpio preset file for the '{base}' package on a system that starts through systemd-boot (labyrinth-tools, boot.rs).\n\
         # mkinitcpio makes the start-up image; labyrinth-boot-keeper makes the unified kernel image on /boot from it.\n\
         \n\
         ALL_kver=\"{}\"\n\
         \n\
         PRESETS=('default')\n\
         \n\
         default_image=\"{}\"\n",
        kernel_copy(base),
        image(base)
    )
}

/// The preset of kernel BASE on a system with the ID where the keeper cannot make the unified image (`main_uki`): labyrinth-tools goes,
/// or `SCRIPT` is somebody else's. mkinitcpio makes it itself then, with its own builder (ukify would change the sections and could add
/// a .pcrpkey), and with our stub (`STUB`: it would take systemd's) as long as that is there.
pub fn preset_alone(id: &str, base: &str) -> String {
    format!(
        "{}\
         default_uki=\"{}\"\n\
         default_options=\"--no-ukify\"\n\
         if [ -e {STUB} ]; then default_options+=\" --uefistub {STUB}\"; fi\n",
        preset_text(base).replace(
            "; labyrinth-boot-keeper makes the unified kernel image on /boot from it.",
            ", and the unified kernel image on /boot."
        ),
        main_uki(id, base)
    )
}

/// Whether TEXT, the preset of kernel BASE on a system with the ID, is one that these programs wrote, letter for letter. Any other one is
/// somebody's own.
pub fn is_our_preset(id: &str, base: &str, text: &str) -> bool {
    [preset_text(base), preset_alone(id, base)].iter().chain(&earlier_presets(id, base)).any(|ours| ours == text)
}

/// The presets of earlier versions: mkinitcpio made the unified image, with systemd's stub and later with ours.
fn earlier_presets(id: &str, base: &str) -> [String; 2] {
    ["", " --uefistub /usr/lib/initcpio/labyrinth/linuxx64.efi.stub"].map(|stub| {
        format!(
            "# mkinitcpio preset file for the '{base}' package: a unified kernel image for systemd-boot (labyrinth-tools, boot.rs)\n\
             \n\
             ALL_kver=\"/boot/vmlinuz-{base}\"\n\
             \n\
             PRESETS=('default')\n\
             \n\
             default_image=\"/var/lib/labyrinth/boot/initramfs-{base}.img\"\n\
             default_uki=\"/boot/EFI/Linux/{id}-{base}.efi\"\n\
             default_options=\"--no-ukify{stub}\"\n"
        )
    })
}

/// mkinitcpio runs the programs in this folder after each image that it has made. One here is run in place of the one of the same name
/// in /usr/lib/initcpio/post, and sbctl has one there.
pub const SCRIPT: &str = "/etc/initcpio/post/sbctl";
/// `SCRIPT` is ours when it has this line.
const SCRIPT_RUNS: &str = "exec /usr/bin/labyrinth-boot-keeper image \"$@\"";

/// Whether the file at PATH, which is `SCRIPT` of some system, is ours. None: there is nothing.
pub fn is_our_script(path: &str) -> io::Result<Option<bool>> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => Ok(Some(fs::read(path)?.split(|b| *b == b'\n').any(|l| l == SCRIPT_RUNS.as_bytes()))),
        Ok(_) => Ok(Some(false)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Writes `SCRIPT` for the system at ROOT when it is not there, or not as it should be. False: somebody else's is there, and stays.
pub fn post_hook(root: &str) -> io::Result<bool> {
    match is_our_script(&at(root, SCRIPT))? {
        Some(false) => return Ok(false),
        _ if script_fits(root) => return Ok(true),
        _ => sh::mkdir_p(&at(root, "/etc/initcpio/post"))?,
    }
    write_synced(&at(root, SCRIPT), script().as_bytes(), 0o755).map(|()| true)
}

fn script() -> String {
    format!(
        "#!/bin/sh\n\
         # labyrinth-boot-keeper makes the unified kernel image, and signs it. This file has the name of sbctl's own hook, so that mkinitcpio\n\
         # does not run that one: it would sign what lies on /boot, whoever put it there. (labyrinth-tools, boot.rs)\n\
         {SCRIPT_RUNS}\n"
    )
}

/// Whether `SCRIPT` is as this program writes it. (One that nobody may run is as good as none: mkinitcpio runs neither that nor sbctl's.)
fn script_fits(root: &str) -> bool {
    let path = at(root, SCRIPT);
    let runs = fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o777 == 0o755);
    runs && fs::read(&path).is_ok_and(|there| there == script().as_bytes())
}

/// Kernel BASE of the system at ROOT, its version VERSION, copied to where its preset reads it (`kernel_copy`), when the copy there is
/// not the same. The folder of the start-up images is made first (0700, root's when run as root), or given 0700 again: mkinitcpio
/// refuses an image whose folder is not there.
pub fn copy_kernel(root: &str, base: &str, version: &str) -> io::Result<()> {
    if copy_fits(root, base, version) {
        return Ok(());
    }
    let images = at(root, IMAGES);
    sh::mkdir_p_mode(&images, 0o700)?;
    fs::set_permissions(&images, fs::Permissions::from_mode(0o700))?;
    if sh::euid() == 0 {
        std::os::unix::fs::chown(&images, Some(0), Some(0))?;
    }
    let kernel = fs::read(at(root, &kernel(version)))?;
    // (it was the folder alone)
    if copy_fits(root, base, version) {
        return Ok(());
    }
    write_synced(&at(root, &kernel_copy(base)), &kernel, 0o644)
}

/// Whether `copy_kernel` has nothing to do.
fn copy_fits(root: &str, base: &str, version: &str) -> bool {
    let roots = |m: &fs::Metadata| sh::euid() != 0 || (m.uid(), m.gid()) == (0, 0);
    let folder = fs::metadata(at(root, IMAGES)).is_ok_and(|m| m.is_dir() && m.permissions().mode() & 0o7777 == 0o700 && roots(&m));
    let kernel = || fs::read(at(root, &kernel(version))).ok();
    folder && kernel().is_some_and(|kernel| fs::read(at(root, &kernel_copy(base))).is_ok_and(|there| there == kernel))
}

/// The preset of kernel BASE (its version VERSION) for the system at ROOT, whole (0644), and before it all that it needs: the kernel's
/// copy, and `SCRIPT`. The preset comes last, so a power cut leaves one that makes an image that starts. Where SCRIPT is somebody
/// else's, it is `preset_alone`. False: the preset was there already.
pub fn uki_preset(root: &str, base: &str, version: &str) -> io::Result<bool> {
    if !crate::install_cleanup::pkgbase_ok(base) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("invalid kernel package base '{base}'")));
    }
    let id = os_id(root)?;
    copy_kernel(root, base, version)?;
    let text = if post_hook(root)? { preset_text(base) } else { preset_alone(&id, base) };
    let (presets, path) = (at(root, PRESETS), at(root, &format!("{PRESETS}/{base}.preset")));
    if fs::read(&path).is_ok_and(|there| there == text.as_bytes()) {
        return Ok(false);
    }
    sh::mkdir_p(&presets)?;
    write_synced(&path, text.as_bytes(), 0o644).map(|()| true)
}

/// Whether the preset of kernel BASE (its version VERSION) and all that it needs are there, so that `labyrinth-boot-keeper preset` has
/// nothing to write for it on the system at ROOT with the ID. What cannot be read does not fit.
pub fn preset_fits(root: &str, id: &str, base: &str, version: &str) -> bool {
    let Ok(text) = fs::read(at(root, &format!("{PRESETS}/{base}.preset"))) else { return false };
    let text = String::from_utf8_lossy(&text).into_owned();
    let theirs = matches!(is_our_script(&at(root, SCRIPT)), Ok(Some(false)));
    let script = || theirs || script_fits(root);
    if is_our_preset(id, base, &text) {
        let ours = if theirs { preset_alone(id, base) } else { preset_text(base) };
        return text == ours && script() && copy_fits(root, base, version);
    }
    let preset = Preset::read(id, base, &text);
    let copy = || preset.copy != Some(kernel_copy(base)) || copy_fits(root, base, version);
    !preset.keeper || script() && copy()
}

/// mkinitcpio's own preset for kernel BASE of the system at ROOT (`TEMPLATE`).
pub fn template(root: &str, base: &str) -> io::Result<String> {
    Ok(fs::read_to_string(at(root, TEMPLATE))?.replace("%PKGBASE%", base))
}

/// The files of a kernel that its preset names.
#[derive(Debug, PartialEq)]
pub struct Preset {
    /// It has mkinitcpio make our start-up image (`image`) and no unified one: the keeper makes that.
    pub keeper: bool,
    /// The copy of the kernel that mkinitcpio reads the version from. None where the preset names the version, or the kernel in its
    /// package.
    pub copy: Option<String>,
    /// the start-up image
    pub image: Option<String>,
    /// The unified image that the menu starts: the one that it names, or that the keeper makes (`main_uki`).
    pub uki: Option<String>,
    /// whether it names a unified image in a way that cannot be read here, and `uki` is none
    pub unread: bool,
}

/// The lines of a preset (its TEXT) without the comments.
fn preset_lines(text: &str) -> impl DoubleEndedIterator<Item = &str> {
    text.lines().map(|l| l.split(" #").next().unwrap_or_default().trim()).filter(|l| !l.starts_with('#'))
}

/// What a line of a preset sets a name to, without its quotes; V is the line after the `=`.
fn preset_value(v: &str) -> Option<&str> {
    match v.chars().next() {
        Some(q @ ('"' | '\'')) => v[1..].split(q).next(),
        _ => v.split(|c: char| c.is_whitespace() || c == ';').next(),
    }
}

/// Every unified image that the preset of kernel BASE in the system at ROOT names, whatever the name that it has there (`default`,
/// `fallback`). Not those that only bash can work out.
pub fn named_images(root: &str, base: &str) -> Vec<String> {
    images_as_named(root, base).into_iter().filter(|v| is_path(v)).collect()
}

/// Whether the preset of kernel BASE in the system at ROOT names a unified image in a way that only bash can work out.
pub fn names_an_unknown_image(root: &str, base: &str) -> bool {
    images_as_named(root, base).iter().any(|v| !is_path(v))
}

/// VALUE, which a preset gives an image, says where that is without bash.
fn is_path(value: &str) -> bool {
    value.starts_with('/') && !value.contains(['$', '`'])
}

fn images_as_named(root: &str, base: &str) -> Vec<String> {
    let text = fs::read(at(root, &format!("{PRESETS}/{base}.preset"))).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let value = |l| ["_uki=", "_efi_image="].iter().find_map(|word| str::split_once(l, word)).and_then(|(_, v)| preset_value(v));
    preset_lines(&text).filter_map(value).filter(|v| !v.is_empty()).map(String::from).collect()
}

impl Preset {
    /// By the TEXT of kernel BASE's preset on a system with the ID.
    pub fn read(id: &str, base: &str, text: &str) -> Preset {
        let lines = || preset_lines(text);
        // as bash leaves it: the last one, without its quotes. Another word can stand before it, as `export` does.
        let line = |name: &str| {
            let value = |l: &str| {
                let (_, v) = l.rsplit_once(&format!("{name}=")).filter(|(b, _)| b.is_empty() || b.ends_with([' ', '\t', ';']))?;
                preset_value(v).map(String::from)
            };
            lines().filter_map(value).next_back().filter(|v| !v.is_empty())
        };
        // what only bash can work out (`$`) is not known here
        let known = |v: &String| !v.contains(['$', '`']);
        let set = |name: &str| line(name).filter(known);
        // (`efi_image` is mkinitcpio's old word for it)
        let named = line("default_uki").or_else(|| line("default_efi_image"));
        let keeper = named.is_none() && set("default_image") == Some(image(base));
        let uki = if keeper { Some(main_uki(id, base)) } else { named.filter(known) };
        // (that of a preset with another name than `default` too)
        let names_one = |l: &str| {
            let value = |word: &str| l.split_once(word).is_some_and(|(_, v)| !v.trim_matches(['"', '\'']).is_empty());
            value("_uki=") || value("_efi_image=")
        };
        Preset {
            keeper,
            copy: set("default_kver").or_else(|| set("ALL_kver")).filter(|c| c.starts_with('/') && !c.starts_with("/usr/")),
            image: set("default_image"),
            unread: uki.is_none() && lines().any(names_one),
            uki,
        }
    }

    /// Kernel BASE's in the system at ROOT, which has the ID. Where there is none: the one that mkinitcpio kept (`.pacsave`), which
    /// comes back in its place, or the one that is written then: ours (`uki_preset`), and on GRUB mkinitcpio's own.
    pub fn of(root: &str, id: &str, base: &str) -> Preset {
        let path = at(root, &format!("{PRESETS}/{base}.preset"));
        let text = fs::read(&path).or_else(|_| fs::read(format!("{path}.pacsave"))).map(|t| String::from_utf8_lossy(&t).into_owned());
        let new = || match Loader::of(root) {
            Loader::SystemdBoot => preset_text(base),
            Loader::Grub => template(root, base).unwrap_or_default(),
        };
        Preset::read(id, base, &text.unwrap_or_else(|_| new()))
    }
}

/// The presets of the system at ROOT (/etc/mkinitcpio.d/*.preset), each kernel's base with its unified image in the menu
/// (`Preset::uki`). Err: one that has none.
pub fn main_images(root: &str) -> Result<Vec<(String, String)>, String> {
    let id = os_id(root).map_err(|e| format!("the system's ID can't be read ({e})"))?;
    let names = fs::read_dir(at(root, PRESETS)).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned());
    let mut bases: Vec<String> = names.filter_map(|n| n.strip_suffix(".preset").map(String::from)).collect();
    bases.sort();
    let uki = |base: String| match Preset::of(root, &id, &base).uki {
        Some(uki) => Ok((base, uki)),
        None => Err(format!("{base}.preset doesn't make a unified kernel image")),
    };
    bases.into_iter().map(uki).collect()
}

// ---- the menu: systemd-boot's settings on the EFI partition

/// fstab's octal escapes (\040 for a space).
pub fn unoctal(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        let octal = |k: usize, top: u8| b.get(k).is_some_and(|c| (b'0'..=top).contains(c));
        if b[i] == b'\\' && octal(i + 1, b'3') && octal(i + 2, b'7') && octal(i + 3, b'7') {
            out.push((b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0'));
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The text of the fstab of the system at ROOT, empty when there is none; Err: why it cannot be read, by its name in that system. Every look
/// at it goes through here (but for hibernation.rs, which reads a disk's as that system follows its links): a comment may be in any encoding,
/// a file that is not UTF-8 all through is not taken for an empty one, and who asks says what an Err means.
pub fn fstab(root: &str) -> Result<String, String> {
    match fs::read(at(root, "/etc/fstab")) {
        Ok(text) => Ok(String::from_utf8_lossy(&text).into_owned()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("/etc/fstab can't be read ({e})")),
    }
}

/// What to do about an fstab that cannot be read.
pub const FSTAB_AGAIN: &str = "Repair that file first, or copy it from a restore point if you have one: \
                               /.snapshots/NUMBER/snapshot/etc/fstab";

/// fstab's lines as fields, comments and blank lines left out.
pub fn fstab_fields(fstab: &str) -> impl Iterator<Item = Vec<String>> + '_ {
    fstab
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        // (blanks and tabs only, as mount(8) splits them: a label may hold another kind of space)
        .map(|l| l.split([' ', '\t']).filter(|f| !f.is_empty()).map(unoctal).collect::<Vec<_>>())
        .filter(|f| f.len() >= 2)
}

/// Whether the fstab of the system at ROOT has something mounted on DIR; Err: why that is not to be told.
pub fn in_fstab(root: &str, dir: &str) -> Result<bool, String> {
    let fstab = fstab(root)?;
    let named = fstab_fields(&fstab).any(|f| f[1].trim_end_matches('/') == dir);
    Ok(named)
}

/// Where the partitions are mounted that the computer starts from.
pub const STARTS_FROM: [&str; 3] = [BOOT, "/efi", "/boot/efi"];

/// The lines of an fstab (its text) for `STARTS_FROM`, each with its folder and the options.
fn starts_from(fstab: &str) -> impl Iterator<Item = (&'static str, Vec<String>)> + '_ {
    fstab_fields(fstab).filter_map(|f| {
        let dir = STARTS_FROM.into_iter().find(|dir| *dir == f[1].trim_end_matches('/'))?;
        Some((dir, f.get(3).map_or("", |o| o).split(',').map(String::from).collect()))
    })
}

/// Those of `STARTS_FROM` for which systemd would not come to the login when they cannot be mounted, as an fstab (its text) has them: not
/// where it says that they are mounted later, by something else, or that the start goes on without them.
pub fn needed(fstab: &str) -> Vec<&'static str> {
    let later = |o: &String| {
        ["noauto", "nofail", "_netdev", "x-systemd.automount"].contains(&o.as_str())
            || ["x-systemd.wanted-by=", "x-systemd.required-by="].iter().any(|k| o.starts_with(k))
    };
    starts_from(fstab).filter(|(_, options)| !options.iter().any(later)).map(|(dir, _)| dir).collect()
}

/// Whether the fstab of the system at ROOT has DIR, one of `STARTS_FROM`, in it for somebody to mount by hand.
pub fn by_hand(root: &str, dir: &str) -> bool {
    let asks = |o: &String| ["x-systemd.automount", "x-systemd.wanted-by=", "x-systemd.required-by="].iter().any(|k| o.starts_with(k));
    let fstab = fstab(root).unwrap_or_default();
    let by_hand = starts_from(&fstab).any(|(d, options)| d == dir && options.iter().any(|o| o == "noauto") && !options.iter().any(asks));
    by_hand
}

/// Those of `STARTS_FROM` that the fstab of the system at ROOT mounts at a start and that are not mounted; Err: why that is not to be told.
pub fn away(root: &str) -> Result<Vec<&'static str>, String> {
    let fstab = fstab(root)?;
    let by_hand = |o: &String| ["noauto", "x-systemd.automount"].contains(&o.as_str());
    // (against the folder that it is in: /boot/efi can lie in a /boot that is mounted itself)
    let folder = |dir: &str| at(root, dir.rsplit_once('/').map_or("", |(folder, _)| folder));
    let there = |dir: &str| fat::Disk::mounted(&fat::Real, &folder(dir), &at(root, dir)).is_some();
    Ok(starts_from(&fstab).filter(|(dir, o)| !o.iter().any(by_hand) && !there(dir)).map(|(dir, _)| dir).collect())
}

/// Where the EFI partition of the system at ROOT is mounted, by its fstab (`esp_in`), or by what is mounted now when that cannot be read.
/// Its loader/loader.conf is the only one systemd-boot reads.
pub fn esp(root: &str) -> &'static str {
    match fstab(root) {
        Ok(fstab) => esp_in(&fstab),
        Err(_) if fat::Disk::mounted(&fat::Real, root, &at(root, "/efi")).is_some() => "/efi",
        Err(_) => BOOT,
    }
}

/// Where an fstab (its text) mounts the EFI partition: /efi beside a boot partition at /boot, else /boot (the EFI partition
/// holds the start-up images itself).
pub fn esp_in(fstab: &str) -> &'static str {
    if fstab_fields(fstab).any(|f| f[1].trim_end_matches('/') == "/efi") {
        "/efi"
    } else {
        BOOT
    }
}

/// loader.conf as the install leaves it on a system with the ID: the menu hidden (a key held while the computer starts shows
/// it), no editor for the command line, and the main kernel's UKI started by default, so that which kernel starts is never
/// decided by the files' names. The menu shows for 2 s at the start after one that did not reach the login screen, through
/// systemd-boot's one-shot timeout, which the loader removes when it reads it: the start-up image sets it to 2 s early in
/// every start (labyrinth-boot-menu-initrd.service), a start that reaches the login screen removes it again
/// (labyrinth-boot-menu.service), and labyrinth-install-bootfinish sets it for the first start. Nothing of Labyrinth's sets
/// the persistent LoaderConfigTimeout, which every systemd-boot on the computer would read, the USB stick's too: this file
/// alone hides the menu, and after a firmware reset it still does.
pub fn loader_conf(id: &str) -> String {
    format!("timeout menu-hidden\neditor no\ndefault {id}-{MAIN_KERNEL}.efi\n")
}

/// Writes loader.conf (`loader_conf`) whole on the EFI partition of the system at ROOT; the file's path.
pub fn write_loader_conf(root: &str) -> io::Result<String> {
    let id = os_id(root)?;
    let dir = format!("{}/loader", at(root, esp(root)));
    sh::mkdir_p(&dir)?;
    let path = format!("{dir}/loader.conf");
    write_synced(&path, loader_conf(&id).as_bytes(), 0o644)?;
    Ok(path)
}

/// What the TEXT of loader.conf has for KEY (the last one, as systemd-boot reads it); None when it has none.
pub fn loader_value(text: &str, key: &str) -> Option<String> {
    crate::boot_keeper::entry_values(text, key).filter(|v| !v.is_empty()).last().map(String::from)
}

// ---- unified kernel images

/// The parts of one UKI: the stub (`STUB`) and the sections after it, in ukify's order (.linux last).
#[derive(Debug)]
pub struct Uki {
    stub: Vec<u8>,
    sections: Vec<(&'static str, pe::Source)>,
}

/// The version by which the menu puts kernel BASE VERSION behind the main one (None: that is it), and a newer one of the others before an
/// older one. systemd-boot lists the entries of one sort-key by their versions, the highest first, and takes one that begins with a ~
/// for older than any other, or none. With the same version for all, the last name came first: linux-lts before linux-cachyos. (A sort-key
/// of its own, from IMAGE_ID, is none for it: systemd-stub also derives a system's secret from that.) An older version's entry has its
/// snapshot's number before it, N~VERSION: older than N alone, newer than any lower number (`boot_keeper::entry_text`).
pub fn menu_version(base: &str, version: &str) -> Option<String> {
    (base != MAIN_KERNEL).then(|| format!("~{version}"))
}

/// The .osrel section of kernel BASE VERSION, as mkinitcpio writes it: VERSION_ID is the kernel's version, then os-release without its own.
/// It has the menu's words for the image too, and for any but the main kernel these say which one it is.
pub fn osrel(os_release: &[u8], base: &str, version: &str) -> Vec<u8> {
    let text = os_release.strip_suffix(b"\n").unwrap_or(os_release);
    let mut own = vec![("VERSION_ID", format!("VERSION_ID={version}\n"))];
    if let Some(menu) = menu_version(base, version) {
        own.push(("IMAGE_VERSION", format!("IMAGE_VERSION={menu}\n")));
        let release = String::from_utf8_lossy(text);
        if let Some(name) = ["PRETTY_NAME", "NAME"].iter().find_map(|key| os_field(&release, key)) {
            own.push(("PRETTY_NAME", format!("PRETTY_NAME=\"{name} ({base})\"\n")));
        }
    }
    let replaced = |line: &[u8]| own.iter().any(|(key, _)| line.strip_prefix(key.as_bytes()).is_some_and(|rest| rest.starts_with(b"=")));
    let mut out: Vec<u8> = own.iter().flat_map(|(_, line)| line.bytes()).collect();
    for line in text.split(|&c| c == b'\n').filter(|l| !replaced(l)) {
        out.extend_from_slice(line);
        out.push(b'\n');
    }
    out
}

impl Uki {
    /// Kernel BASE of the system at ROOT with the file STUB before it: ROOT's os-release, the kernel in its /usr/lib/modules and
    /// its start-up image in /var/lib/labyrinth/boot; LINE is the command line. With OWN the start-up image knows its disk.
    pub fn with_stub(stub: &str, root: &str, base: &str, line: &str, own: Option<&Own>) -> Result<Uki, String> {
        let stub = || fs::read(stub).map_err(|e| format!("{stub}: {e}"));
        Ok(Uki { sections: Uki::sections(root, base, line, own)?, stub: stub()? })
    }

    /// The same with the STUB itself.
    pub fn with(stub: Vec<u8>, root: &str, base: &str, line: &str, own: Option<&Own>) -> Result<Uki, String> {
        Ok(Uki { stub, sections: Uki::sections(root, base, line, own)? })
    }

    /// Whether the file at PATH is an image of that kernel with that command line, as far as the files at ROOT tell: nothing is asked about
    /// its stub, nor about the check of the disk that is in it.
    pub fn is_of(root: &str, base: &str, line: &str, path: &str) -> bool {
        Uki::sections(root, base, line, None).is_ok_and(|all| pe::holds(&all, path, |there| own_disk::split(there).len() as u64))
    }

    fn sections(root: &str, base: &str, line: &str, own: Option<&Own>) -> Result<Vec<(&'static str, pe::Source)>, String> {
        let mut found = kernels(root).into_iter().filter(|(b, _)| b == base).map(|(_, v)| v);
        let version = match (found.next(), found.next()) {
            (Some(v), None) => v,
            (None, _) => return Err(format!("{base}: no kernel of that package in {}", at(root, "/usr/lib/modules"))),
            (Some(_), Some(_)) => return Err(format!("{base}: more than one kernel of that package in {}", at(root, "/usr/lib/modules"))),
        };
        let image = at(root, &image(base));
        let Some(size) = fs::metadata(&image).ok().filter(|m| m.is_file()).map(|m| m.len()) else {
            return Err(format!("{base}: no startup image at {image}"));
        };
        let image = match own {
            Some(own) => pe::Source::Joined(image, own.joined(size)),
            None => pe::Source::File(image),
        };
        let release = os_release(root).map_err(|e| format!("{}: {e}", at(root, "/etc/os-release")))?;
        Ok(vec![
            (".osrel", pe::Source::Bytes(osrel(&release, base, &version))),
            (".cmdline", pe::Source::Bytes(format!("{line}\n\0").into_bytes())),
            (".uname", pe::Source::Bytes(version.clone().into_bytes())),
            (".initrd", image),
            (".linux", pe::Source::File(at(root, &kernel(&version)))),
        ])
    }

    /// The same with ROOT's own stub.
    #[cfg(test)]
    pub fn of(root: &str, base: &str, line: &str) -> Result<Uki, String> {
        Uki::with_stub(&at(root, STUB), root, base, line, None)
    }

    /// The file's size.
    pub fn size(&self) -> Result<u64, String> {
        let sizes = self.sections.iter().map(|(n, s)| s.size().map(|l| (*n, l))).collect::<Result<Vec<_>, _>>()?;
        Ok(pe::layout(&self.stub, &sizes)?.size)
    }

    /// Whether the file at PATH is this image, signed since or not; the start-up image and the kernel are known by their sizes.
    pub fn matches(&self, path: &str) -> bool {
        pe::matches(&self.stub, &self.sections, path)
    }

    /// Writes it to OUT (a new file, 0600, flushed to the disk).
    pub fn write(&self, out: &str) -> Result<(), String> {
        let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(out).map_err(|e| format!("{out}: {e}"))?;
        self.write_to(&mut f)?;
        f.sync_all().map_err(|e| format!("{out}: {e}"))
    }

    fn write_to(&self, out: &mut dyn Write) -> Result<(), String> {
        pe::write(&self.stub, &self.sections, &mut io::BufWriter::new(out)).map(drop)
    }

    /// The finished image into the new file F on /boot, signed where SIGN is given: a folder that is not on /boot, and what signs
    /// there (`signed`). What was written, as its SHA-256.
    pub fn finish(&self, sign: Option<(&str, Signer)>, f: &mut fs::File) -> Result<String, String> {
        let mut out = Summed { file: f, sum: Sha256::new() };
        match sign {
            None => self.write_to(&mut out)?,
            Some((work, sign)) => {
                let signed = self.signed(work, sign).and_then(|signed| {
                    let copied = fs::File::open(&signed).and_then(|mut from| io::copy(&mut from, &mut out));
                    copied.map(drop).map_err(|e| format!("{signed}: {e}"))
                });
                let _ = fs::remove_dir_all(work);
                signed?;
            }
        }
        Ok(format!("{:x}", out.sum.finalize()))
    }

    /// Made and signed by SIGN in the folder WORK (`signed_in`): the signed file there.
    fn signed(&self, work: &str, sign: Signer) -> Result<String, String> {
        signed_in(work, sign, &|file| self.write(file), &|file| self.matches(file))
    }

    /// Whether the system at ROOT, whose kernel this is, starts with it: the kernel is a whole program, the command line names the
    /// root, and the start-up image has what a start needs (`initramfs::starts`). Err: what is wrong.
    pub fn starts(&self, root: &str) -> Result<(), String> {
        let source = |name| self.sections.iter().find(|s| s.0 == name).map(|s| &s.1);
        match source(".linux") {
            Some(pe::Source::File(kernel)) if !pe::whole(kernel) => return Err(format!("{kernel} isn't complete")),
            _ => {}
        }
        let part = |name| source(name).map_or(Ok(vec![]), pe::Source::read);
        let text = |name| part(name).map(|b| String::from_utf8_lossy(&b).trim_end_matches(['\0', '\n']).to_string());
        let wrong = |e| format!("its startup image can't be read: {e}");
        let (version, line, image) = (text(".uname").map_err(wrong)?, text(".cmdline").map_err(wrong)?, part(".initrd").map_err(wrong)?);
        if !line.split_whitespace().any(|w| w.starts_with("root=")) {
            return Err("its command line doesn't name a root".into());
        }
        // (what is joined to it for the system's own disk is a unit)
        let units = match source(".initrd") {
            Some(pe::Source::Joined(..)) => initramfs::runs_units(&image),
            _ => Ok(()),
        };
        units.and_then(|()| initramfs::starts(root, &version, &line, &image)).map_err(|e| format!("its startup image {e}"))
    }
}

/// A file, and the SHA-256 of what is written to it.
struct Summed<'a> {
    file: &'a mut fs::File,
    sum: Sha256,
}

impl Write for Summed<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = self.file.write(bytes)?;
        self.sum.update(&bytes[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// The command line a UKI at PATH carries (its .cmdline section, as mkinitcpio and `Uki` write it): up to its NUL, without
/// the newline before it.
pub fn uki_cmdline(path: &str) -> Result<String, String> {
    let b = pe::section(path, ".cmdline")?;
    let b = b.split(|&c| c == 0).next().unwrap_or_default();
    Ok(String::from_utf8_lossy(b.strip_suffix(b"\n").unwrap_or(b)).into_owned())
}

/// After `mkinitcpio -P` on the system at ROOT: every preset has its UKI (`main_images`), and each carries the command line
/// mkinitcpio merges now (`cmdline`: /etc/kernel/cmdline and the drop-ins). The number of UKIs.
pub fn ukis_carry_cmdline(root: &str) -> Result<usize, String> {
    let line = cmdline(root).map_err(|e| format!("the system's command line can't be read ({e})"))?;
    let images = main_images(root)?;
    for (_, uki) in &images {
        let carried = uki_cmdline(&at(root, uki))?;
        if carried != line {
            return Err(format!("{uki} wasn't built with the system's command line: it has '{}'", carried.trim_end()));
        }
    }
    Ok(images.len())
}

/// What WRITE makes in the folder WORK, which is made for it and is not on /boot, signed there by SIGN: the signed file, which IS_IT knows.
/// These programs have nothing else signed, so all of it was made a moment ago from files on the root. /boot is not encrypted, and what
/// lies there may be somebody else's.
fn signed_in(work: &str, sign: Signer, write: &dyn Fn(&str) -> Result<(), String>, is_it: &dyn Fn(&str) -> bool) -> Result<String, String> {
    let (unsigned, signed) = (format!("{work}/unsigned.efi"), format!("{work}/signed.efi"));
    let _ = fs::remove_dir_all(work);
    sh::mkdir_p_mode(work, 0o700).map_err(|e| format!("{work}: {e}"))?;
    write(&unsigned).map_err(|e| format!("{unsigned}: {e}"))?;
    sign(&unsigned, &signed)?;
    if !(is_it(&signed) && pe::signed_file(&signed)) {
        return Err(format!("{signed} isn't the signed image that was expected"));
    }
    Ok(signed)
}

/// The EFI program with this content signed by SIGN in the folder WORK, which is gone again then.
pub fn signed_program(program: &[u8], work: &str, sign: Signer) -> Result<Vec<u8>, String> {
    let write = |file: &str| fs::write(file, program).map_err(|e| e.to_string());
    let is_it = |file: &str| fs::read(file).is_ok_and(|signed| pe::same_or_signed(program, &signed));
    let done = signed_in(work, sign, &write, &is_it).and_then(|signed| fs::read(&signed).map_err(|e| format!("{signed}: {e}")));
    let _ = fs::remove_dir_all(work);
    done
}

/// sbctl's command that signs INPUT into OUT: `-o`, and never `-s` (saved to sbctl's list), so a file that goes later never
/// makes `sbctl sign-all` fail.
pub fn sign_argv<'a>(input: &'a str, out: &'a str) -> [&'a str; 5] {
    ["sbctl", "sign", "-o", out, input]
}

/// INPUT signed with sbctl's keys into OUT (which must not be there yet), by `sign_argv`.
pub fn sign(input: &str, out: &str) -> Result<(), String> {
    signed_by(&sign_argv(input, out), out).and_then(|()| with_the_keys("", out))
}

/// Whether OUT is signed with the keys of the system at ROOT. sbctl's configuration can name others, and what is signed with those is
/// taken for something that is not signed at each look.
fn with_the_keys(root: &str, out: &str) -> Result<(), String> {
    let why = format!("sbctl signs with different keys than the ones in {}", crate::sbctl::KEYS);
    crate::sbctl::signed(root, out).then_some(()).ok_or(why)
}

/// `sign_argv` run inside the system at ROOT (arch-chroot, which shows this system's /run there): INPUT and OUT are in /run.
pub fn sign_inside_argv<'a>(root: &'a str, input: &'a str, out: &'a str) -> Result<Vec<&'a str>, String> {
    if let Some(p) = [input, out].into_iter().find(|p| !p.starts_with("/run/")) {
        return Err(format!("{p} isn't in /run"));
    }
    Ok([&["arch-chroot", root][..], &sign_argv(input, out)].concat())
}

/// `sign` inside the system at ROOT (`sign_inside_argv`): its own sbctl with its own keys, also when this program runs from the
/// rescue stick, whose sbctl has none.
pub fn sign_inside(root: &str, input: &str, out: &str) -> Result<(), String> {
    signed_by(&sign_inside_argv(root, input, out)?, out).and_then(|()| with_the_keys(root, out))
}

/// ARGV, an sbctl signing that writes OUT, run: Err with sbctl's last words when it failed or OUT is not there.
fn signed_by<S: AsRef<std::ffi::OsStr>>(argv: &[S], out: &str) -> Result<(), String> {
    let (code, said) = sh::combined(argv);
    // (where arch-chroot is there it gives this for an sbctl that is not)
    let program = argv[0].as_ref().to_string_lossy();
    if code == 127 && sh::base(&program) == "arch-chroot" && !sh::have(&program) {
        return Err(
            "arch-chroot isn't installed, and sbctl can't sign inside another system without it. Install arch-install-scripts".into()
        );
    }
    if code == 127 {
        return Err(format!(
            "there are keys in {}, but sbctl isn't installed to sign with them. Install it again, or move the keys away if you don't want \
             to use Secure Boot",
            crate::sbctl::KEYS
        ));
    }
    if code != 0 || !sh::is_file(out) {
        let said = String::from_utf8_lossy(&said);
        return Err(format!("sbctl sign failed (exit code {code}): {}", said.trim().lines().last().unwrap_or("")));
    }
    Ok(())
}

/// fsync on a folder: the names in it are on the disk.
pub fn sync_dir(dir: &str) -> io::Result<()> {
    fs::File::open(dir)?.sync_all()
}

/// The file PATH, which was just renamed there, on the disk under this name. The folder alone is not enough on FAT: the new name
/// is an empty file's there until the file itself is flushed too.
pub fn sync_renamed(path: &str) -> io::Result<()> {
    fs::File::open(path)?.sync_all()?;
    sync_dir(&Path::new(path).parent().map_or(".".into(), |p| p.to_string_lossy().into_owned()))
}

/// Everything written to the file system that holds PATH on the disk (syncfs). Err: something of it could not be written, also when
/// the kernel lets nobody write there any more after a fault: syncfs says that all is well then.
pub fn sync_fs(path: &str) -> io::Result<()> {
    let f = fs::File::open(path)?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::syncfs(f.as_raw_fd()) != 0 || libc::fstatvfs(f.as_raw_fd(), &mut s) != 0 } {
        return Err(io::Error::last_os_error());
    }
    if s.f_flag & libc::ST_RDONLY != 0 {
        return Err(io::Error::from_raw_os_error(libc::EROFS));
    }
    Ok(())
}

/// A file written whole or not at all: a temporary file beside it, flushed to the disk, renamed over it, and that flushed.
pub fn write_synced(path: &str, data: &[u8], mode: u32) -> io::Result<()> {
    sh::replace_file(path, data, mode, None)?;
    sync_renamed(path)
}

/// The bytes free for root on the file system that holds PATH.
pub fn free_bytes(path: &str) -> Option<u64> {
    let c = std::ffi::CString::new(path).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    Some(s.f_bfree as u64 * s.f_frsize as u64)
}

/// The bytes of the files under DIR (0 when it is not there).
pub fn tree_bytes(dir: &str) -> u64 {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => tree_bytes(&e.path().to_string_lossy()),
            Ok(t) if t.is_file() => e.metadata().map_or(0, |m| m.len()),
            _ => 0,
        })
        .sum()
}

/// Why new files do not fit on the /boot of the system at ROOT: FREE (None: unknown) against NEED bytes, and what else takes room
/// there: /boot/rollback (the files of systems a rollback set aside, which go once those subvolumes are deleted), and what the
/// file check has saved (`fat::pieces`).
pub fn no_room(root: &str, free: Option<u64>, need: u64) -> String {
    let mb = |bytes: u64| bytes.div_ceil(1_000_000);
    let has = free.map_or("can't tell how much space is free on /boot".to_string(), |f| format!("/boot has {} MB free", f / 1_000_000));
    let mut why = format!("{has}, but {} MB is needed", mb(need));
    let kept = tree_bytes(&at(root, ROLLBACK));
    if kept > 0 {
        why += &format!(
            "; {} MB is used by {ROLLBACK}, the boot files of earlier systems that a rollback kept, which are removed once those systems \
             are deleted",
            mb(kept)
        );
    }
    let (names, sizes): (Vec<_>, Vec<_>) = fat::pieces(root).into_iter().unzip();
    if !names.is_empty() {
        let all = names.join(" and ");
        why += &format!("; {} MB is used by {all}, pieces of files that the file check saved after a power cut", mb(sizes.iter().sum()));
    }
    why
}

/// The folders of NAMES, those in EFI on an EFI partition, that are none of OURS: another system's.
pub fn others(names: Vec<String>, ours: &[&str]) -> Vec<String> {
    let mut others: Vec<String> = names.into_iter().filter(|n| !ours.iter().any(|o| n.eq_ignore_ascii_case(o))).collect();
    others.sort();
    others
}

/// What a system that starts through systemd-boot has there.
pub const FOLDERS: [&str; 3] = ["BOOT", "systemd", "Linux"];

/// What must be free beside a new file: its folder may grow, a signature comes to it, and what of its last cluster is empty.
pub const MORE: u64 = 1 << 20;

/// The bytes /boot (of the system at ROOT, with the ID) must keep free after new files. A rollback makes all of the system's own UKIs
/// (those in /boot/EFI/Linux, and one of SIZE) beside those that are there; an update makes one after the other. And a fifth of the
/// largest more, since the next ones can be larger than all before.
pub fn reserve(root: &str, id: &str, size: u64) -> u64 {
    let own = fs::read_dir(at(root, "/boot/EFI/Linux")).into_iter().flatten().flatten().filter(|e| {
        let n = e.file_name().to_string_lossy().into_owned();
        n.starts_with(&format!("{id}-")) && n.ends_with(".efi")
    });
    let sizes: Vec<u64> = own.filter_map(|e| e.metadata().ok().map(|m| m.len())).collect();
    let largest = sizes.iter().copied().fold(size, u64::max);
    sizes.iter().sum::<u64>().max(size) + largest / 5
}

/// What signs a file: (input, output that is not there yet), as `sign`.
pub type Signer<'a> = &'a dyn Fn(&str, &str) -> Result<(), String>;

/// The firmware's variable for Secure Boot: four bytes of attributes, then 1 when it is on.
pub const SECURE_BOOT: &str = "/sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c";

/// The firmware's variable for its setup mode, in the same form: 1 while it has no platform key. It checks nothing then.
pub const SETUP_MODE: &str = "/sys/firmware/efi/efivars/SetupMode-8be4df61-93ca-11d2-aa0d-00e098032b8c";

/// Whether the firmware is in its setup mode. (That counts at once; `SECURE_BOOT` is from the computer's last start.)
pub fn setup_mode(root: &str) -> bool {
    fs::read(at(root, SETUP_MODE)).is_ok_and(|v| v.last() == Some(&1))
}

/// Whether the firmware starts signed programs only the next time, on the computer whose system is at ROOT.
pub fn secure_boot(root: &str) -> bool {
    fs::read(at(root, SECURE_BOOT)).is_ok_and(|v| v.last() == Some(&1)) && !setup_mode(root)
}

/// Whether it is known that the firmware starts programs that are not signed, too: Secure Boot is off, or the firmware has none (it has
/// other variables). Where there are no variables at all (a chroot) nobody knows.
pub fn starts_unsigned(root: &str) -> bool {
    let (path, all) = (at(root, SECURE_BOOT), at(root, "/sys/firmware/efi/efivars"));
    match fs::read(&path) {
        Ok(v) => v.last() == Some(&0) || setup_mode(root),
        Err(e) => e.kind() == io::ErrorKind::NotFound && fs::read_dir(all).is_ok_and(|mut d| d.next().is_some()),
    }
}

/// /boot of the system at ROOT locked for the one program that changes it, as long as what this gives is open (a flock on its top
/// folder, which every mount of the partition shares). When another one has it, WAIT is told once, and this waits for that; when a
/// signal comes meanwhile, STOP says whether to go on waiting. None: it did not.
pub fn lock(root: &str, wait: &mut dyn FnMut(), stop: &dyn Fn() -> bool) -> Result<Option<fs::File>, String> {
    let dir = at(root, BOOT);
    let f = fs::File::open(&dir).map_err(|e| format!("{dir}: {e}"))?;
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(Some(f));
    }
    wait();
    while unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(format!("couldn't lock {dir}: {e}"));
        }
        if stop() {
            return Ok(None);
        }
    }
    Ok(Some(f))
}

/// The random bytes in a hidden name (twice as many hex digits).
const STAGED_RANDOM: usize = 4;

/// A new name beside DEST that no boot menu shows: `.<file>.<8 hex digits>`.
pub fn hidden(dest: &str) -> String {
    let dir = Path::new(dest).parent().map_or(".".into(), |p| p.to_string_lossy());
    format!("{dir}/.{}.{}", sh::base(dest), sh::random_hex(STAGED_RANDOM))
}

/// The file that NAME, one of `hidden`'s names, stands beside; None for any other name.
pub fn staged_for(name: &str) -> Option<&str> {
    let (file, random) = name.strip_prefix('.')?.rsplit_once('.')?;
    let hex = random.len() == 2 * STAGED_RANDOM && random.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c));
    (hex && !file.is_empty()).then_some(file)
}

/// For the tests: a start-up image that is whole, with these words in it.
#[cfg(test)]
pub fn test_image(base: &str, ver: &str) -> Vec<u8> {
    let volatile = ("usr/lib/systemd/systemd-volatile-root", &b""[..]);
    let systemd = format!("image of {base} {ver}");
    initramfs::tests::cpio(&[("init", initramfs::tests::SYSTEMD), ("usr/lib/systemd/systemd", systemd.as_bytes()), volatile])
}

/// For the tests: the kernel VERSION, a program that is whole.
#[cfg(test)]
pub fn test_kernel(version: &str) -> Vec<u8> {
    [pe::tests::stub(), format!("kernel {version}").into_bytes()].concat()
}

/// For the tests: the words in B, which is such a kernel (`test_kernel`) or a text.
#[cfg(test)]
pub fn test_words(b: &[u8]) -> String {
    String::from_utf8_lossy(b.strip_prefix(&pe::tests::stub()[..]).unwrap_or(b)).into_owned()
}

/// For the tests of the modules that use this one: a system at ROOT with kernel BASE (version VER), its image, os-release
/// with ID and a stub that can be extended.
#[cfg(test)]
pub fn test_system(root: &str, id: &str, kernels: &[(&str, &str)]) {
    let w = |p: &str, b: &[u8]| {
        let p = at(root, p);
        fs::create_dir_all(Path::new(&p).parent().unwrap()).unwrap();
        fs::write(p, b).unwrap();
    };
    w("/etc/os-release", format!("NAME=\"Test OS\"\nID={id}\nVERSION_ID=1.1.0\n").as_bytes());
    w(STUB, &pe::tests::stub());
    for (base, ver) in kernels {
        w(&format!("/usr/lib/modules/{ver}/pkgbase"), format!("{base}\n").as_bytes());
        w(&kernel(ver), &test_kernel(ver));
        w(&image(base), &test_image(base, ver));
    }
}

/// For the tests: kernel BASE VERSION in pacman's database at ROOT, as its package lists it.
#[cfg(test)]
pub fn test_installed(root: &str, base: &str, version: &str) {
    let dir = at(root, &format!("/var/lib/pacman/local/{base}-{version}"));
    fs::create_dir_all(&dir).unwrap();
    let files = ["", "pkgbase", "vmlinuz"].map(|f| format!("usr/lib/modules/{version}/{f}\n")).concat();
    fs::write(format!("{dir}/files"), format!("%FILES%\nusr/\n{files}\n")).unwrap();
}

/// For the tests: what `mkinitcpio -P` does at ROOT with the presets `uki_preset` writes, each preset's UKI built again with
/// the command line as it merges it now.
#[cfg(test)]
pub fn test_build(root: &str) {
    let line = cmdline(root).unwrap();
    for (base, uki) in main_images(root).unwrap() {
        let out = at(root, &uki);
        fs::create_dir_all(Path::new(&out).parent().unwrap()).unwrap();
        let _ = fs::remove_file(&out);
        Uki::of(root, &base, &line).unwrap().write(&out).unwrap();
    }
}

/// For the tests: kernel BASE's preset as the last version before this one wrote it, with the kernel's copy on /boot.
#[cfg(test)]
pub fn test_earlier_preset(id: &str, base: &str) -> String {
    let [_, last] = earlier_presets(id, base);
    last
}

/// For the tests: these presets for KERNELS of the system at ROOT.
#[cfg(test)]
pub fn test_earlier_presets(root: &str, id: &str, kernels: &[(&str, &str)]) {
    fs::create_dir_all(at(root, PRESETS)).unwrap();
    for (base, _) in kernels {
        fs::write(at(root, &format!("{PRESETS}/{base}.preset")), test_earlier_preset(id, base)).unwrap();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    use std::time::Duration;

    /// WORK, which is given the root's locked /boot to wait for, while signals come that end the wait of a system call and nothing else.
    /// The lock is let go after a second; what WORK gave, and whether that was before.
    pub(crate) fn with_signals<T: Send>(root: &str, work: impl FnOnce() -> T + Send) -> (T, bool) {
        extern "C" fn nothing(_: libc::c_int) {}
        unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = nothing as extern "C" fn(libc::c_int) as usize;
            libc::sigaction(libc::SIGUSR1, &sa, std::ptr::null_mut());
        }
        let held = lock(root, &mut || {}, &|| false).unwrap();
        let (id, gone) = (std::sync::atomic::AtomicI32::new(0), AtomicBool::new(false));
        std::thread::scope(|s| {
            let one = s.spawn(|| {
                id.store(unsafe { libc::syscall(libc::SYS_gettid) } as i32, SeqCst);
                let done = work();
                id.store(-1, SeqCst);
                (done, !gone.load(SeqCst))
            });
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(50));
                let id = id.load(SeqCst);
                if id > 0 {
                    unsafe { libc::syscall(libc::SYS_tgkill, std::process::id() as i32, id, libc::SIGUSR1) };
                }
            }
            gone.store(true, SeqCst);
            drop(held);
            one.join().unwrap()
        })
    }

    #[test]
    fn a_wait_for_the_lock_on_boot_is_told_once_and_ends_when_it_is_asked_to() {
        let t = TempDir::new();
        fs::create_dir_all(t.p("boot")).unwrap();
        for stops in [false, true] {
            let (told, asked) = (AtomicBool::new(false), AtomicBool::new(false));
            let root = t.p("");
            let (got, before) = with_signals(&root, || {
                let mut wait = || assert!(!told.swap(true, SeqCst), "told once");
                let stop = || {
                    asked.store(true, SeqCst);
                    stops
                };
                lock(&root, &mut wait, &stop).unwrap().is_some()
            });
            assert_eq!((got, before), (!stops, stops), "a signal alone ends nothing");
            assert!(told.load(SeqCst) && asked.load(SeqCst));
        }
        // (a program that another test starts has a copy of the lock above for a moment)
        let t = TempDir::new();
        fs::create_dir_all(t.p("boot")).unwrap();
        assert!(lock(&t.p(""), &mut || panic!("nobody has it"), &|| false).unwrap().is_some());
    }

    #[test]
    fn what_sbctl_signs_with_other_keys_is_not_signed() {
        let t = TempDir::new();
        let root = t.p("");
        // (sbctl's own configuration can name other keys)
        crate::sbctl::tests::keys(&root, b"the system's certificate");
        for (certificate, good) in [(&b"the system's certificate"[..], true), (b"another one", false)] {
            let (file, mut signed) = (t.p("signed.efi"), pe::tests::stub());
            pe::tests::sign_with(&mut signed, certificate);
            fs::write(&file, signed).unwrap();
            assert_eq!(with_the_keys(&root, &file).is_ok(), good);
        }
    }

    #[test]
    fn what_starts_without_a_signature_is_known_only_where_the_firmware_has_variables() {
        let t = TempDir::new();
        let (root, variable) = (t.p(""), t.p(&SECURE_BOOT[1..]));
        assert!(!starts_unsigned(&root), "a chroot");
        let folder = variable.rsplit_once('/').unwrap().0;
        fs::create_dir_all(folder).unwrap();
        assert!(!starts_unsigned(&root));
        fs::write(format!("{folder}/Boot0000"), "x").unwrap();
        assert!(starts_unsigned(&root), "it has none for Secure Boot");
        for (value, is) in [(&[6, 0, 0, 0, 0][..], true), (&[6, 0, 0, 0, 1], false), (&[], false)] {
            fs::write(&variable, value).unwrap();
            assert_eq!(starts_unsigned(&root), is, "{value:?}");
        }
        fs::remove_file(&variable).unwrap();
        fs::create_dir(&variable).unwrap();
        assert!(!starts_unsigned(&root), "one that cannot be read");
    }

    /// Run on its own (`a_file_system_that_takes_no_writes_has_nothing_on_the_disk` starts it where / is read-only).
    #[test]
    fn the_flush_of_a_file_system_that_takes_no_writes() {
        if std::env::var_os("LABYRINTH_TEST_READ_ONLY").is_some() {
            assert_eq!(sync_fs("/").unwrap_err().raw_os_error(), Some(libc::EROFS));
        }
    }

    /// The kernel makes a file system read-only after a fault. syncfs has nothing to write to that then, and says that all is well.
    #[test]
    fn a_file_system_that_takes_no_writes_has_nothing_on_the_disk() {
        let d = TempDir::new();
        sync_fs(&d.p("")).unwrap();
        let bwrap = || {
            let mut c = std::process::Command::new("bwrap");
            c.args(["--ro-bind", "/", "/"]);
            c
        };
        if !bwrap().arg("true").output().is_ok_and(|o| o.status.success()) {
            println!("skipped: bubblewrap couldn't make a sandbox here");
            return;
        }
        let out = bwrap()
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", "boot::tests::the_flush_of_a_file_system_that_takes_no_writes", "--test-threads=1"])
            .env("LABYRINTH_TEST_READ_ONLY", "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
        assert!(out.status.success() && said.contains("1 passed"), "{said}");
    }

    fn put(t: &TempDir, rel: &str, text: &str) {
        let p = t.p(rel);
        fs::create_dir_all(Path::new(&p).parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    #[test]
    fn the_loader_is_systemd_boot_only_with_the_installer_s_command_line() {
        let t = TempDir::new();
        let root = t.p("");
        assert_eq!(Loader::of(&root), Loader::Grub);
        put(&t, "etc/default/grub", "GRUB_CMDLINE_LINUX_DEFAULT=quiet\n");
        assert_eq!(Loader::of(&root), Loader::Grub);
        put(&t, "etc/kernel/cmdline", "quiet rw\n");
        assert_eq!(Loader::of(&root), Loader::SystemdBoot);
        assert_eq!(Loader::of(&format!("{root}/")), Loader::SystemdBoot);
    }

    #[test]
    fn a_volatile_session_by_its_last_word() {
        assert!(volatile_session("quiet rootflags=subvol=@/.snapshots/7/snapshot systemd.volatile=overlay noresume"));
        assert!(volatile_session("systemd.volatile"));
        assert!(volatile_session("systemd.volatile=state"));
        assert!(!volatile_session("quiet systemd.volatile=overlay systemd.volatile=no"));
        assert!(!volatile_session("quiet rw x-systemd.volatile=overlay"));
        assert!(!volatile_session(""));
    }

    #[test]
    fn sort_v_order() {
        let mut names = [
            "/etc/cmdline.d/b.conf",
            "/etc/cmdline.d/a-b.conf",
            "/etc/cmdline.d/10-x.conf",
            "/etc/cmdline.d/9-x.conf",
            "/etc/cmdline.d/a.conf",
        ];
        names.sort_by(|a, b| version_order(a, b));
        // the suffix left out first: "a" before "a-b" (by bytes ".conf" would put "a-b.conf" first); 9 before 10
        assert_eq!(
            names,
            [
                "/etc/cmdline.d/9-x.conf",
                "/etc/cmdline.d/10-x.conf",
                "/etc/cmdline.d/a.conf",
                "/etc/cmdline.d/a-b.conf",
                "/etc/cmdline.d/b.conf"
            ]
        );
        assert_eq!(version_order("/x/a01.conf", "/x/a1.conf"), Ordering::Equal);
        assert_eq!(version_order("/x/a~1.conf", "/x/a.conf"), Ordering::Less);
        assert_eq!(version_order("/x/a1.conf", "/x/a1.conf"), Ordering::Equal);
    }

    #[test]
    fn the_merged_line_is_mkinitcpio_s() {
        let t = TempDir::new();
        let root = t.p("");
        assert_eq!(cmdline(&root).unwrap_err().kind(), io::ErrorKind::NotFound, "never the running system's line");
        put(&t, "usr/lib/kernel/cmdline", "from-usr\n");
        assert_eq!(cmdline(&root).unwrap(), "from-usr ");
        put(&t, "etc/kernel/cmdline", "quiet  splash root=UUID=1 rootflags=subvol=@ rw\n# a comment\n\n");
        put(&t, "etc/cmdline.d/labyrinth-usb.conf", "usbcore.autosuspend=-1");
        put(&t, "etc/cmdline.d/10-later.conf", "# only a comment\nten\n");
        put(&t, "etc/cmdline.d/9-first.conf", " nine\tnine\n");
        put(&t, "etc/cmdline.d/sub/deep.conf", "deep\n");
        put(&t, "etc/cmdline.d/notes.txt", "not read\n");
        fs::create_dir_all(t.p("etc/cmdline.d/folder.conf")).unwrap();
        // what mkinitcpio 42 embeds for these files: sort -zVu of the paths, grep '^[^#]', tr -s '\n' ' '
        assert_eq!(cmdline(&root).unwrap(), "quiet splash root=UUID=1 rootflags=subvol=@ rw nine\tnine ten usbcore.autosuspend=-1 deep ");
        // sort -Vu keeps one of two names that order as equal (which one is find's order)
        put(&t, "etc/cmdline.d/a01.conf", "a-zero-one\n");
        put(&t, "etc/cmdline.d/a1.conf", "a-one\n");
        let line = cmdline(&root).unwrap();
        assert!(line.contains(" a-zero-one ") != line.contains(" a-one "), "{line}");
    }

    #[test]
    fn the_snapshot_line_replaces_rootflags_once_and_drops_resume() {
        let line = "quiet splash root=UUID=1 rootflags=subvol=@,compress=zstd rw resume=UUID=1 resume_offset=533760 \
                    rootflags=subvolid=256 lsm=landlock,apparmor noresume systemd.volatile=no systemd.swap=yes systemd.swap-extra=/dev/sdb1 \
                    rd.systemd.swap-extra=/dev/sdb1";
        assert_eq!(root_subvolume(line).as_deref(), Some("@"));
        // the root's file system read-only: `rw` goes, `ro` comes with the overlay
        assert_eq!(
            snapshot_line(line, "@/.snapshots/7/snapshot"),
            "quiet splash root=UUID=1 rootflags=subvol=@/.snapshots/7/snapshot,compress=zstd lsm=landlock,apparmor \
             ro systemd.volatile=overlay noresume systemd.swap=no"
        );
        assert_eq!(
            snapshot_line("root=/dev/sda2 rw", "@/x"),
            "root=/dev/sda2 rootflags=subvol=@/x ro systemd.volatile=overlay noresume systemd.swap=no"
        );
        assert_eq!(
            snapshot_line("ro root=/dev/sda2 rw", "@/x"),
            "root=/dev/sda2 rootflags=subvol=@/x ro systemd.volatile=overlay noresume systemd.swap=no"
        );
        // the quotes in a word are not part of it
        for quoted in ["rootflags=\"subvol=@,compress=zstd\"", "\"rootflags=subvol=@,compress=zstd\""] {
            assert_eq!(root_subvolume(quoted).as_deref(), Some("@"), "{quoted}");
            assert_eq!(
                snapshot_line(quoted, "@/x"),
                "rootflags=subvol=@/x,compress=zstd ro systemd.volatile=overlay noresume systemd.swap=no",
                "{quoted}"
            );
        }
        // a blank between quotes ends no word (LAB-133)
        for (line, want) in [
            ("quiet resume=\"PARTLABEL=Linux swap\" splash rw", "quiet splash rootflags=subvol=@/x"),
            ("\"resume=PARTLABEL=Linux swap\" acpi_osi=\"Windows  2015 rw\"", "acpi_osi=\"Windows  2015 rw\" rootflags=subvol=@/x"),
            ("\"rw\" rootflags=\"subvol=my root,noatime\" quiet", "rootflags=subvol=@/x,noatime quiet"),
        ] {
            assert_eq!(snapshot_line(line, "@/x"), format!("{want} ro systemd.volatile=overlay noresume systemd.swap=no"), "{line}");
        }
        assert_eq!(root_subvolume("rootflags=\"subvol=my root,noatime\" quiet").as_deref(), Some("my root"));
        let blank = snapshot_line("rootflags=noatime quiet", "my root/x");
        assert!(blank.starts_with("rootflags=\"subvol=my root/x,noatime\" quiet ro "), "{blank}");
        assert_eq!(root_subvolume(&blank).as_deref(), Some("my root/x"));
        assert_eq!(root_subvolume("root=/dev/sda2 rw"), None);
        assert_eq!(root_subvolume("rootflags=subvol=@ rootflags=subvol=/@other").as_deref(), Some("/@other"));
    }

    const BASE: &str = "linux-cachyos";
    const VERSION: &str = "6.18.1-2-cachyos";

    #[test]
    fn a_preset_comes_with_all_that_it_needs() {
        let t = TempDir::new();
        let root = t.p("");
        put(&t, "usr/lib/modules/6.18.1-2-cachyos/vmlinuz", "kernel");
        assert!(uki_preset(&root, BASE, VERSION).is_err(), "no os-release, no ID");
        put(&t, "etc/os-release", "NAME=\"Labyrinth OS\"\nID=labyrinth\nID_LIKE=arch\n");
        assert_eq!(uki_preset(&root, "../x", VERSION).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert!(uki_preset(&root, BASE, "6.18.2-1-cachyos").is_err(), "no such kernel");
        assert!(!sh::exists(&t.p("etc/mkinitcpio.d")), "the preset comes last");
        let files = ["var/lib/labyrinth/boot", "var/lib/labyrinth/boot/vmlinuz-linux-cachyos", "etc/initcpio/post/sbctl"];
        let modes = || files.map(|f| fs::metadata(t.p(f)).unwrap().permissions().mode() & 0o7777);
        let text = |f: &str| fs::read_to_string(t.p(f)).unwrap();
        let preset = "etc/mkinitcpio.d/linux-cachyos.preset";
        assert!(uki_preset(&root, BASE, VERSION).unwrap());
        assert_eq!((text(preset), text(files[1])), (preset_text(BASE), "kernel".into()));
        assert_eq!(modes(), [0o700, 0o644, 0o755]);
        assert_eq!(fs::metadata(t.p(preset)).unwrap().permissions().mode() & 0o7777, 0o644);
        let script = text(files[2]);
        assert!(
            script.starts_with("#!/bin/sh\n# ") && script.ends_with("\nexec /usr/bin/labyrinth-boot-keeper image \"$@\"\n"),
            "{script}"
        );

        // again: only what is not as it should be is written
        let changed = |m: fs::Metadata| (m.ino(), m.ctime(), m.ctime_nsec());
        let inodes = || [preset, files[0], files[1], files[2]].map(|f| changed(fs::metadata(t.p(f)).unwrap()));
        let before = inodes();
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(!uki_preset(&root, BASE, VERSION).unwrap());
        assert_eq!(inodes(), before);
        fs::set_permissions(t.p(files[0]), fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(t.p(files[2]), fs::Permissions::from_mode(0o644)).unwrap();
        put(&t, files[1], "the kernel before");
        assert!(!uki_preset(&root, BASE, VERSION).unwrap());
        assert_eq!((modes(), text(files[1]).as_str()), ([0o700, 0o644, 0o755], "kernel"));
        put(&t, files[2], &script.replace("# does not", "# DOES not"));
        fs::remove_file(t.p(preset)).unwrap();
        assert!(uki_preset(&root, BASE, VERSION).unwrap());
        assert_eq!(text(files[2]), script);
    }

    /// mkinitcpio runs the program of that name in /etc in place of sbctl's. One that is not ours stays, also a link to nothing, by which
    /// somebody has switched sbctl's off. Nobody runs the keeper then, so mkinitcpio makes the unified image.
    #[test]
    fn a_script_of_somebody_else_stays_and_mkinitcpio_makes_the_image() {
        for link in ["", "/dev/null", "/no/such/program", "ours"] {
            let t = TempDir::new();
            let root = t.p("");
            put(&t, "usr/lib/modules/6.18.1-2-cachyos/vmlinuz", "kernel");
            put(&t, "etc/os-release", "ID=labyrinth\n");
            let script = t.p("etc/initcpio/post/sbctl");
            put(&t, "etc/initcpio/post/sbctl", "#!/bin/sh\n# exec /usr/bin/labyrinth-boot-keeper image \"$@\"\n");
            if !link.is_empty() {
                // (a link is somebody's, wherever it leads)
                fs::remove_file(&script).unwrap();
                assert!(post_hook(&root).unwrap());
                fs::rename(&script, t.p("etc/initcpio/post/ours")).unwrap();
                std::os::unix::fs::symlink(link, &script).unwrap();
            }
            let there = fs::read(&script).ok();
            assert!(uki_preset(&root, BASE, VERSION).unwrap());
            assert_eq!((is_our_script(&script).unwrap(), fs::read(&script).ok()), (Some(false), there));
            assert_eq!(fs::symlink_metadata(&script).unwrap().is_symlink(), !link.is_empty());
            let preset = fs::read_to_string(t.p("etc/mkinitcpio.d/linux-cachyos.preset")).unwrap();
            assert_eq!(preset, preset_alone("labyrinth", BASE));
            assert!(!uki_preset(&root, BASE, VERSION).unwrap());
            // the script is gone: the keeper makes it from now on
            fs::remove_file(&script).unwrap();
            assert!(uki_preset(&root, BASE, VERSION).unwrap());
            assert_eq!(fs::read_to_string(t.p("etc/mkinitcpio.d/linux-cachyos.preset")).unwrap(), preset_text(BASE));
        }
    }

    /// What bash makes of the presets: mkinitcpio sources them, and its pacman hook does with `set -e`.
    #[test]
    fn the_presets_say_what_mkinitcpio_has_to_make() {
        let t = TempDir::new();
        put(&t, "stub", "");
        let sourced = |text: String| {
            put(&t, "a.preset", &text);
            let out = std::process::Command::new("bash")
                .args(["-euc", "default_uki= default_options=; . \"$1\"; printf '%s\\n' \"$ALL_kver\" \"${PRESETS[*]}\" \"$default_image\" \"$default_uki\" \"$default_options\"", "-"])
                .arg(t.p("a.preset"))
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            String::from_utf8(out.stdout).unwrap().lines().map(String::from).collect::<Vec<_>>()
        };
        let ours = ["/var/lib/labyrinth/boot/vmlinuz-linux-cachyos", "default", "/var/lib/labyrinth/boot/initramfs-linux-cachyos.img"];
        assert_eq!(sourced(preset_text(BASE)), [&ours[..], &["", ""]].concat());
        // with our stub, and without it, when the package with it went too
        let alone = preset_alone("labyrinth", BASE);
        let (uki, stub) = ("/boot/EFI/Linux/labyrinth-linux-cachyos.efi", t.p("stub"));
        let with = format!("--no-ukify --uefistub {stub}");
        assert_eq!(sourced(alone.replace(STUB, &stub)), [&ours[..], &[uki, &with]].concat());
        assert_eq!(sourced(alone.replace(STUB, &t.p("none"))), [&ours[..], &[uki, "--no-ukify"]].concat());
        for text in [preset_text(BASE), alone].iter().chain(&earlier_presets("labyrinth", BASE)) {
            assert!(is_our_preset("labyrinth", BASE, text), "{text}");
            assert!(!is_our_preset("labyrinth", BASE, &format!("{text}default_options+=\" -S autodetect\"\n")), "changed by somebody");
            assert!(!is_our_preset("labyrinth", "linux-zen", text), "another kernel's");
        }
        assert_ne!(preset_alone("labyrinth", BASE), preset_alone("other", BASE));
        // (the two that are on computers already, by what is different in them)
        let options = |text: &String| text.lines().last().unwrap().to_string();
        let earlier =
            [r#"default_options="--no-ukify""#, r#"default_options="--no-ukify --uefistub /usr/lib/initcpio/labyrinth/linuxx64.efi.stub""#];
        assert_eq!(earlier_presets("labyrinth", BASE).map(|text| options(&text)), earlier);
    }

    #[test]
    fn what_a_preset_names_as_bash_leaves_it() {
        let uki = |text: &str| Preset::read("labyrinth", "linux-cachyos", text).uki;
        let main = Some("/boot/EFI/Linux/labyrinth-linux-cachyos.efi".to_string());
        let image = Some("/var/lib/labyrinth/boot/initramfs-linux-cachyos.img".to_string());
        for text in earlier_presets("labyrinth", BASE) {
            let copy = Some("/boot/vmlinuz-linux-cachyos".to_string());
            let its = Preset { keeper: false, copy, image: image.clone(), uki: main.clone(), unread: false };
            assert_eq!(Preset::read("labyrinth", BASE, &text), its);
        }
        assert_eq!(uki("default_uki='/a.efi'\n  default_uki=\"/b.efi\" # the last one\n").as_deref(), Some("/b.efi"));
        for text in [
            "default_uki=/c.efi\n",
            "default_uki=/c.efi # no quotes\n",
            "export default_uki=/c.efi;\n",
            "declare -x default_uki='/c.efi'\n",
            "PRESETS=('default'); default_uki=/c.efi\n",
            "default_efi_image=/c.efi # the old word\n",
            "default_uki=/c.efi\ndefault_efi_image=/d.efi\n",
        ] {
            assert_eq!(uki(text).as_deref(), Some("/c.efi"), "{text}");
        }
        assert_eq!(uki("#default_uki=\"/boot/EFI/Linux/x.efi\"\ndefault_image=\"/boot/x.img\"\n"), None, "a comment");
        assert_eq!(uki("default_uki=\"\"\n"), None);
        // our start-up image, and no unified one
        let ours = preset_text(BASE);
        let copy = Some("/var/lib/labyrinth/boot/vmlinuz-linux-cachyos".to_string());
        let its = |keeper| Preset { keeper, copy: copy.clone(), image: image.clone(), uki: main.clone(), unread: false };
        assert_eq!(Preset::read("labyrinth", BASE, &ours), its(true));
        assert_eq!(Preset::read("labyrinth", BASE, &preset_alone("labyrinth", BASE)), its(false));
        assert_eq!(uki(&format!("{ours}default_uki=\"\"\n")), main);
        for word in ["default_uki", "default_efi_image"] {
            let named = Preset::read("labyrinth", BASE, &format!("{ours}{word}=/c.efi\n"));
            assert_eq!(named, Preset { uki: Some("/c.efi".into()), ..its(false) });
            // (one with a name that only bash knows is mkinitcpio's to make)
            let odd = Preset::read("labyrinth", BASE, &format!("{ours}k=a\n{word}=\"/boot/EFI/Linux/$k.efi\"\n"));
            assert_eq!(odd, Preset { uki: None, unread: true, ..its(false) });
        }
        assert_eq!(Preset::read("labyrinth", "linux-zen", &ours).uki, None, "another kernel's");
        // one that has a name which only bash can work out, or that another preset than `default` makes: that is not none
        let unread = |text: &str| {
            let p = Preset::read("labyrinth", "linux-cachyos", text);
            assert!(p.uki.is_none() || !p.unread, "{text}");
            (p.uki.is_none(), p.unread)
        };
        for text in
            ["default_uki=\"$esp/a.efi\"", "default_uki=`a`", "default_efi_image=$a", "PRESETS=(main)\nmain_uki=/a.efi", "m_efi_image=/a"]
        {
            assert_eq!(
                [unread(text), unread(&format!("{ours}{text}"))],
                [(true, true), (!text.starts_with(['P', 'm']), !text.starts_with(['P', 'm']))]
            );
        }
        for text in
            ["", "default_image=/boot/a.img\n", "#default_uki=$a\n", "default_uki=\"\"\n", "default_image=/a.img # main_uki=/b.efi\n"]
        {
            assert_eq!(unread(text), (true, false), "{text}");
        }

        let copy = |text: &str| Preset::read("labyrinth", "linux-cachyos", text).copy;
        assert_eq!(copy("ALL_kver=/boot/a\ndefault_kver='/boot/b'\n").as_deref(), Some("/boot/b"), "the name's own counts first");
        let version = "ALL_kver=\"/usr/lib/modules/6.18.1-2-cachyos/vmlinuz\"\n";
        for none in ["", "ALL_kver=6.18.1-2-cachyos\n", version, "k=linux\nALL_kver=\"/boot/vmlinuz-$k\"\n"] {
            assert_eq!(copy(none), None, "{none}");
        }
    }

    #[test]
    fn the_main_images_by_the_presets() {
        let t = TempDir::new();
        let root = t.p("");
        assert!(main_images(&root).unwrap_err().starts_with("the system's ID can't be read"));
        put(&t, "etc/os-release", "ID=labyrinth\n");
        assert_eq!(main_images(&root), Ok(vec![]));
        put(&t, "etc/mkinitcpio.d/linux-cachyos-lts.preset", &test_earlier_preset("labyrinth", "linux-cachyos-lts"));
        put(&t, "etc/mkinitcpio.d/linux-cachyos.preset", &preset_text(BASE));
        put(&t, "etc/mkinitcpio.d/notes.txt", "default_uki=/n.efi\n");
        let pair = |base: &str| (base.to_string(), main_uki("labyrinth", base));
        assert_eq!(main_images(&root), Ok(vec![pair("linux-cachyos"), pair("linux-cachyos-lts")]));
        put(&t, "etc/mkinitcpio.d/linux-zen.preset", "PRESETS=('default')\ndefault_image=\"/boot/initramfs-linux-zen.img\"\n");
        assert_eq!(main_images(&root).unwrap_err(), "linux-zen.preset doesn't make a unified kernel image");
    }

    #[test]
    fn a_kernel_s_preset_is_there_or_the_one_that_comes() {
        let t = TempDir::new();
        let root = t.p("");
        let new = || Preset::of(&root, "labyrinth", "linux-cachyos");
        assert_eq!(
            new(),
            Preset { keeper: false, copy: None, image: None, uki: None, unread: false },
            "GRUB, and mkinitcpio has none for it"
        );
        put(&t, &TEMPLATE[1..], "ALL_kver=/boot/a-%PKGBASE%\ndefault_image=/boot/%PKGBASE%.img\n");
        let (copy, image) = (Some("/boot/a-linux-cachyos".into()), Some("/boot/linux-cachyos.img".into()));
        assert_eq!(new(), Preset { keeper: false, copy, image, uki: None, unread: false });
        put(&t, &CMDLINE[1..], "quiet\n");
        assert_eq!(new(), Preset::read("labyrinth", "linux-cachyos", &preset_text(BASE)));
        let copy = || new().copy.unwrap();
        put(&t, "etc/mkinitcpio.d/linux-cachyos.preset.pacsave", "ALL_kver=/boot/kept\n");
        assert_eq!(copy(), "/boot/kept");
        put(&t, "etc/mkinitcpio.d/linux-cachyos.preset", &test_earlier_preset("labyrinth", BASE));
        assert_eq!(copy(), "/boot/vmlinuz-linux-cachyos");
        // (one letter of a comment in another alphabet's bytes)
        fs::write(t.p("etc/mkinitcpio.d/linux-cachyos.preset"), b"# f\xfcr mich\nALL_kver=/boot/mine\n").unwrap();
        assert_eq!(copy(), "/boot/mine");
    }

    #[test]
    fn a_drop_in_s_words_reach_the_merged_line() {
        let t = TempDir::new();
        let root = t.p("");
        put(&t, "etc/kernel/cmdline", "quiet root=UUID=1 rootflags=subvol=@ rw\n");
        cmdline_drop_in(&root, "labyrinth-usb.conf", "# why\nusbcore.autosuspend=-1\n").unwrap();
        assert_eq!(fs::read_to_string(t.p("etc/cmdline.d/labyrinth-usb.conf")).unwrap(), "# why\nusbcore.autosuspend=-1\n");
        assert_eq!(fs::metadata(t.p("etc/cmdline.d/labyrinth-usb.conf")).unwrap().permissions().mode() & 0o777, 0o644);
        assert_eq!(cmdline(&root).unwrap(), "quiet root=UUID=1 rootflags=subvol=@ rw usbcore.autosuspend=-1 ");
        cmdline_drop_in(&root, "labyrinth-usb.conf", "usbcore.autosuspend=-1 x\n").unwrap();
        assert_eq!(cmdline(&root).unwrap(), "quiet root=UUID=1 rootflags=subvol=@ rw usbcore.autosuspend=-1 x ", "written whole");
        for odd in ["", "../x.conf", "a/b.conf", "x.txt"] {
            assert_eq!(cmdline_drop_in(&root, odd, "y\n").unwrap_err().kind(), io::ErrorKind::InvalidInput, "{odd}");
        }
    }

    #[test]
    fn loader_conf_goes_onto_the_efi_partition() {
        assert_eq!(loader_conf("labyrinth"), "timeout menu-hidden\neditor no\ndefault labyrinth-linux-cachyos.efi\n");
        let default = |text: &str| loader_value(text, "default");
        assert_eq!(default(&loader_conf("labyrinth")).as_deref(), Some("labyrinth-linux-cachyos.efi"));
        assert_eq!(default("default a.efi\n  default\tlabyrinth-*.efi \n#default c.efi\n").as_deref(), Some("labyrinth-*.efi"));
        assert_eq!(default("timeout 2\ndefault\n"), None);
        assert_eq!(loader_value("default a.efi\npreferred b.efi\n", "preferred").as_deref(), Some("b.efi"));
        let t = TempDir::new();
        let root = t.p("");
        assert!(write_loader_conf(&root).is_err(), "no os-release, no ID");
        put(&t, "etc/os-release", "ID=labyrinth\n");
        // the EFI partition holds /boot itself: no fstab yet, or one without /efi
        assert_eq!(esp(&root), "/boot");
        put(&t, "etc/fstab", "UUID=1 / btrfs subvol=@ 0 0\nUUID=2 /boot vfat umask=0077 0 2\n# UUID=3 /efi vfat 0 2\n");
        assert_eq!(esp(&root), "/boot");
        assert_eq!(write_loader_conf(&root).unwrap(), t.p("boot/loader/loader.conf"));
        assert_eq!(fs::read_to_string(t.p("boot/loader/loader.conf")).unwrap(), loader_conf("labyrinth"));
        // beside a boot partition the EFI partition is at /efi, where systemd-boot reads it
        put(&t, "etc/fstab", "UUID=1 / btrfs subvol=@ 0 0\nUUID=2 /boot vfat umask=0077 0 2\nUUID=3 /efi/ vfat umask=0077 0 2\n");
        assert_eq!(esp(&root), "/efi");
        assert_eq!(esp_in("UUID=3 /efi vfat umask=0077 0 2\n"), "/efi");
        assert_eq!(esp_in("UUID=3 /boot/efi vfat umask=0077 0 2\n"), "/boot", "GRUB's place is not systemd-boot's");
        put(&t, "efi/loader/loader.conf", "timeout 2\neditor no\ndefault labyrinth-*.efi\n");
        assert_eq!(write_loader_conf(&root).unwrap(), t.p("efi/loader/loader.conf"));
        assert_eq!(fs::read_to_string(t.p("efi/loader/loader.conf")).unwrap(), loader_conf("labyrinth"), "replaced whole");
        assert_eq!(fstab_fields("a\\040b /x\\011y vfat\n").next().unwrap(), ["a b", "/x\ty", "vfat"]);
        assert_eq!(fstab_fields("\tUUID=1\t/ \t btrfs\tsubvol=/@  0 0\n").next().unwrap(), ["UUID=1", "/", "btrfs", "subvol=/@", "0", "0"]);
    }

    /// LAB-275: one comment in Latin-1 made an fstab look empty: no /boot to wait for, no EFI partition, no place for the keys.
    #[test]
    fn a_comment_in_another_encoding_hides_no_line_of_fstab() {
        let t = TempDir::new();
        let root = t.p("");
        assert_eq!(fstab(&root), Ok(String::new()), "there is none");
        let lines = "UUID=1 / btrfs subvol=@ 0 0\nUUID=2 /boot vfat umask=0077 0 2\nUUID=3 /efi vfat umask=0077 0 2\n";
        put(&t, "etc/fstab", lines);
        let looks = || {
            let waits = crate::boot_keeper::generator_drop_ins(&root, "root=UUID=1");
            (in_fstab(&root, "/boot"), esp(&root), away(&root), needed(&fstab(&root).unwrap()), waits)
        };
        let plain = looks();
        assert_eq!((&plain.0, plain.1, &plain.2), (&Ok(true), "/efi", &Ok(vec![BOOT, "/efi"])));
        assert!(!plain.4.is_empty());
        fs::write(t.p("etc/fstab"), [b"# f\xfcr den Start\n", lines.as_bytes()].concat()).unwrap();
        assert_eq!(looks(), plain);
        // one that cannot be read is no empty one: what is mounted counts then
        fs::remove_file(t.p("etc/fstab")).unwrap();
        fs::create_dir(t.p("etc/fstab")).unwrap();
        let why = fstab(&root).unwrap_err();
        assert!(why.starts_with("/etc/fstab can't be read ("), "{why}");
        assert_eq!((in_fstab(&root, "/boot"), away(&root), esp(&root)), (Err(why.clone()), Err(why), BOOT));
        // (as good as mounted: a folder of another file system)
        std::os::unix::fs::symlink("/proc", t.p("efi")).unwrap();
        assert_eq!(esp(&root), "/efi");
    }

    #[test]
    fn a_uki_from_the_system_s_own_files() {
        let t = TempDir::new();
        let root = t.p("root");
        test_system(&root, "labyrinth", &[("linux-cachyos", "6.18.1-2-cachyos"), ("linux-cachyos-lts", "6.12.9-1-cachyos-lts")]);
        let out = t.p("out.efi");
        let line = "quiet rootflags=subvol=@/.snapshots/7/snapshot rw systemd.volatile=overlay noresume";
        let uki = Uki::of(&root, "linux-cachyos", line).unwrap();
        uki.write(&out).unwrap();
        let b = fs::read(&out).unwrap();
        assert_eq!(b.len() as u64, uki.size().unwrap());
        assert!(uki.write(&out).is_err(), "never over a file that is there");
        let names: Vec<String> = pe::tests::sections(&b).into_iter().skip(2).map(|s| s.0).collect();
        assert_eq!(names, [".osrel", ".cmdline", ".uname", ".initrd", ".linux"]);
        assert_eq!(pe::tests::section(&b, ".cmdline"), format!("{line}\n\0").as_bytes());
        assert_eq!(uki_cmdline(&out).unwrap(), line, "read back as written");
        assert_eq!(pe::tests::section(&b, ".osrel"), b"VERSION_ID=6.18.1-2-cachyos\nNAME=\"Test OS\"\nID=labyrinth\n");
        assert_eq!(pe::tests::section(&b, ".uname"), b"6.18.1-2-cachyos");
        assert_eq!(pe::tests::section(&b, ".linux"), test_kernel("6.18.1-2-cachyos"));
        assert_eq!(pe::tests::section(&b, ".initrd"), test_image("linux-cachyos", "6.18.1-2-cachyos"));
        assert_eq!(fs::metadata(&out).unwrap().permissions().mode() & 0o777, 0o600);
        // the file on the disk is this image, signed since or not; any other is not
        assert!(uki.matches(&out));
        let mut signed = b.clone();
        pe::tests::sign(&mut signed);
        fs::write(t.p("signed.efi"), &signed).unwrap();
        assert!(uki.matches(&t.p("signed.efi")), "signed since");
        assert!(!Uki::of(&root, "linux-cachyos", "quiet rw").unwrap().matches(&out), "another command line");
        let mut other = b.clone();
        let uname = pe::tests::sections(&b).into_iter().find(|s| s.0 == ".uname").unwrap().4 as usize;
        other[uname + 3] = b'9';
        fs::write(t.p("other.efi"), &other).unwrap();
        assert!(!uki.matches(&t.p("other.efi")), "another kernel version, the same sizes");
        fs::write(t.p("short.efi"), &b[..b.len() - 1]).unwrap();
        assert!(!uki.matches(&t.p("short.efi")), "cut short");
        assert!(!uki.matches(&t.p("missing.efi")));
        let mut stub = pe::tests::stub();
        stub[0x500] ^= 1;
        fs::write(at(&root, STUB), stub).unwrap();
        assert!(!Uki::of(&root, "linux-cachyos", line).unwrap().matches(&out), "another stub");
        assert!(Uki::of(&root, "linux-zen", line).unwrap_err().contains("no kernel"));
        fs::remove_file(at(&root, "/var/lib/labyrinth/boot/initramfs-linux-cachyos-lts.img")).unwrap();
        assert!(Uki::of(&root, "linux-cachyos-lts", line).unwrap_err().contains("no startup image"));
    }

    #[test]
    fn of_two_versions_of_one_package_only_the_installed_one_counts() {
        // Arch's kernel-modules-hook puts the old folder back whole after an update, with its pkgbase and vmlinuz
        let t = TempDir::new();
        let root = t.p("root");
        let (old, new) = (("linux-cachyos", "6.18.9-1-cachyos"), ("linux-cachyos", "6.18.10-1-cachyos"));
        let lts = ("linux-cachyos-lts", "6.12.9-1-lts");
        test_system(&root, "labyrinth", &[old, new, lts]);
        let found = || -> Vec<String> { kernels(&root).into_iter().map(|(b, v)| format!("{b} {v}")).collect() };
        let all = ["linux-cachyos 6.18.10-1-cachyos", "linux-cachyos 6.18.9-1-cachyos", "linux-cachyos-lts 6.12.9-1-lts"];
        let uki = || Uki::of(&root, "linux-cachyos", "quiet");
        // no database of pacman's, or one that knows neither of the two: it cannot be told, and no image is built
        assert_eq!(found(), all);
        test_installed(&root, lts.0, lts.1);
        assert_eq!(found(), all);
        assert!(uki().unwrap_err().contains("more than one kernel of that package"));
        test_installed(&root, new.0, new.1);
        assert_eq!(found(), [all[0], all[2]]);
        let out = t.p("out.efi");
        uki().unwrap().write(&out).unwrap();
        assert_eq!(pe::section(&out, ".uname").unwrap(), new.1.as_bytes());
        assert_eq!(pe::section(&out, ".linux").unwrap(), test_kernel(new.1));
        // both in packages: it cannot be told either
        test_installed(&root, "linux-cachyos-again", old.1);
        assert_eq!(found(), all);
        assert!(uki().unwrap_err().contains("more than one kernel of that package"));
    }

    #[test]
    fn every_uki_carries_the_merged_line() {
        let t = TempDir::new();
        let root = t.p("root");
        test_system(&root, "labyrinth", &[("linux-cachyos", "6.18.1-2-cachyos")]);
        assert!(ukis_carry_cmdline(&root).unwrap_err().contains("command line can't be read"));
        put(&t, "root/etc/kernel/cmdline", "quiet rw\n");
        uki_preset(&root, BASE, VERSION).unwrap();
        test_build(&root);
        assert_eq!(ukis_carry_cmdline(&root), Ok(1));
        // a drop-in written after the build: the UKI is stale until the next one
        cmdline_drop_in(&root, "labyrinth-x.conf", "x\n").unwrap();
        assert_eq!(
            ukis_carry_cmdline(&root).unwrap_err(),
            "/boot/EFI/Linux/labyrinth-linux-cachyos.efi wasn't built with the system's command line: it has 'quiet rw'"
        );
        test_build(&root);
        assert_eq!(ukis_carry_cmdline(&root), Ok(1));
        put(&t, "root/etc/mkinitcpio.d/linux-zen.preset", "PRESETS=('default')\ndefault_image=\"/boot/initramfs-linux-zen.img\"\n");
        assert_eq!(ukis_carry_cmdline(&root).unwrap_err(), "linux-zen.preset doesn't make a unified kernel image");
    }

    #[test]
    fn signing_never_puts_a_file_into_sbctl_s_list() {
        let argv = sign_argv("/boot/EFI/Linux/.a.efi.1a2b", "/boot/EFI/Linux/.a.efi.3c4d");
        assert_eq!(argv, ["sbctl", "sign", "-o", "/boot/EFI/Linux/.a.efi.3c4d", "/boot/EFI/Linux/.a.efi.1a2b"]);
        assert!(!argv.iter().any(|a| a.starts_with("-s") || *a == "--save"), "never -s");
        // inside another system (a rollback's): its sbctl, and the paths that it sees too
        let inside = sign_inside_argv("/run/r.1", "/run/r.1.boot/unsigned.efi", "/run/r.1.boot/signed.efi").unwrap();
        assert_eq!(inside, ["arch-chroot", "/run/r.1", "sbctl", "sign", "-o", "/run/r.1.boot/signed.efi", "/run/r.1.boot/unsigned.efi"]);
        for (input, out) in [("/boot/x", "/run/y"), ("/run/x", "/tmp/y"), ("/running", "/run/y")] {
            assert!(sign_inside_argv("/run/r.1", input, out).is_err(), "{input} {out}");
        }
    }

    /// A rollback makes all of the system's own images beside those that are there, and the next ones can be larger.
    #[test]
    fn boot_keeps_room_for_all_of_the_system_s_images() {
        let t = TempDir::new();
        let root = t.p("root");
        fs::create_dir_all(at(&root, "/boot/EFI/Linux")).unwrap();
        for (file, size) in [("labyrinth-linux-a.efi", 7000), ("labyrinth-linux-b.efi", 3000), ("other-linux.efi", 90_000)] {
            fs::write(at(&root, &format!("/boot/EFI/Linux/{file}")), vec![0; size]).unwrap();
        }
        assert_eq!(reserve(&root, "labyrinth", 0), 7000 + 3000 + 1400);
        // one that is not there yet
        assert_eq!(reserve(&root, "labyrinth", 9000), 7000 + 3000 + 1800);
        assert_eq!(reserve(&root, "labyrinth", 20_000), 20_000 + 4000);
    }

    #[test]
    fn a_signature_that_cannot_be_made_says_why() {
        let t = TempDir::new();
        let out = t.p("signed.efi");
        let no_sbctl = signed_by(&["/nowhere/sbctl", "sign"], &out).unwrap_err();
        assert!(no_sbctl.starts_with("there are keys in /var/lib/sbctl/keys, but sbctl isn't installed to sign with them."), "{no_sbctl}");
        let no_chroot = signed_by(&["/nowhere/arch-chroot", "/mnt", "sbctl"], &out).unwrap_err();
        assert!(no_chroot.starts_with("arch-chroot isn't installed, ") && no_chroot.ends_with(" arch-install-scripts"), "{no_chroot}");
        // (arch-chroot is there, and in the other system there is no sbctl)
        crate::testutil::script(&t.p("arch-chroot"), "exit 127");
        assert_eq!(signed_by(&[&t.p("arch-chroot")], &out).unwrap_err(), no_sbctl);
        let failed = signed_by(&["sh", "-c", "echo first; echo last >&2; exit 3"], &out).unwrap_err();
        assert_eq!(failed, "sbctl sign failed (exit code 3): last");
        assert_eq!(signed_by(&["true"], &out).unwrap_err(), "sbctl sign failed (exit code 0): ", "nothing came of it");
        assert_eq!(signed_by(&["sh", "-c", &format!("echo > '{out}'")], &out), Ok(()));
    }

    #[test]
    fn room_on_boot_and_what_a_rollback_keeps_there() {
        let t = TempDir::new();
        assert_eq!(tree_bytes(&t.p("none")), 0);
        let root = t.p("");
        assert_eq!(no_room(&root, Some(5_900_000), 7_000_001), "/boot has 5 MB free, but 8 MB is needed");
        put(&t, "boot/rollback/@broken-1/labyrinth-linux-cachyos.efi", &"x".repeat(1_500_000));
        put(&t, "boot/rollback/@broken-1/vmlinuz-linux-cachyos", &"x".repeat(600_000));
        put(&t, "boot/rollback/@rolled-back-2/x", "yz");
        assert_eq!(tree_bytes(&t.p("boot/rollback")), 2_100_002);
        let kept = "can't tell how much space is free on /boot, but 1 MB is needed; 3 MB is used by /boot/rollback, the boot files of earlier systems that a \
                    rollback kept, which are removed once those systems are deleted";
        assert_eq!(no_room(&root, None, 1), kept);
        // and what the file check has saved
        for (name, bytes) in [("FSCK0000.REC", 700_000), ("FSCK0001.REC", 700_000), ("other", 9_000_000)] {
            put(&t, &format!("boot/{name}"), &"x".repeat(bytes));
        }
        let pieces = "2 MB is used by FSCK0000.REC and FSCK0001.REC, pieces of files that the file check saved after a power cut";
        assert_eq!(no_room(&root, None, 1), format!("{kept}; {pieces}"));
    }

    #[test]
    fn only_what_was_made_here_a_moment_ago_is_signed() {
        let t = TempDir::new();
        let (root, work) = (t.p("root"), t.p("work"));
        test_system(&root, "labyrinth", &[("linux-one", "7.3-1")]);
        let uki = Uki::of(&root, "linux-one", "root=UUID=1").unwrap();
        // a run that was cut short left something there, or somebody put it there
        fs::create_dir(&work).unwrap();
        fs::write(t.p("work/unsigned.efi"), "another image").unwrap();
        let sign = |i: &str, o: &str| -> Result<(), String> {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!((fs::metadata(&work).unwrap().permissions().mode() & 0o777, sh::exists(o)), (0o700, false));
            assert!(uki.matches(i));
            let mut b = fs::read(i).unwrap();
            pe::tests::sign(&mut b);
            fs::write(o, b).map_err(|e| e.to_string())
        };
        let made = uki.signed(&work, &sign).unwrap();
        assert!(uki.matches(&made) && pe::signed_file(&made));
        // what comes out is looked at, too
        let err = |sign: Signer| uki.signed(&work, sign).unwrap_err();
        assert_eq!(err(&|_, _| Err("sbctl failed".into())), "sbctl failed");
        let copies = |i: &str, o: &str| fs::copy(i, o).map(drop).map_err(|e| e.to_string());
        let other = |_: &str, o: &str| {
            let mut b = pe::tests::stub();
            pe::tests::sign(&mut b);
            fs::write(o, b).map_err(|e| e.to_string())
        };
        for sign in [&copies as Signer, &other, &|_, _| Ok(())] {
            assert!(err(sign).ends_with("/signed.efi isn't the signed image that was expected"));
        }
    }

    #[test]
    fn an_image_that_does_not_start_is_known_before_it_is_made() {
        let t = TempDir::new();
        let root = t.p("");
        test_system(&root, "labyrinth", &[("linux-one", "7.3-1")]);
        put(&t, "usr/lib/modules/7.3-1/modules.dep", "kernel/xfs.ko:\nkernel/dm-crypt.ko:\n");
        let starts = |line| Uki::of(&root, "linux-one", line).unwrap().starts(&root);
        assert_eq!(starts("root=UUID=1").unwrap_err(), "its startup image lacks the modules of 7.3-1");
        let list = ["dep.bin", "alias.bin", "softdep"].map(|l| format!("usr/lib/modules/7.3-1/modules.{l}"));
        let image = initramfs::tests::cpio(&[("init", b""), (&list[0], b""), (&list[1], b""), (&list[2], b"")]);
        fs::write(at(&root, &format!("{IMAGES}/initramfs-linux-one.img")), image).unwrap();
        assert_eq!(starts("root=UUID=1"), Ok(()));
        // it goes by the line of the image, and by the system that it is for
        put(&t, "etc/fstab", "UUID=1 / xfs rw 0 1\n");
        assert_eq!(starts("root=UUID=1").unwrap_err(), "its startup image lacks the module xfs");
        let line = "rd.luks.name=3=x root=/dev/mapper/x";
        assert_eq!(starts(line).unwrap_err(), "its startup image lacks the module xfs, systemd-cryptsetup, the module dm_crypt");
        fs::remove_file(t.p("etc/fstab")).unwrap();
        for line in ["quiet rw", "rootflags=subvol=@ xroot=UUID=1"] {
            assert_eq!(starts(line).unwrap_err(), "its command line doesn't name a root");
        }
        let program = at(&root, &kernel("7.3-1"));
        let whole = fs::read(&program).unwrap();
        fs::write(&program, &whole[..100]).unwrap();
        assert_eq!(starts("root=UUID=1").unwrap_err(), format!("{program} isn't complete"));
        fs::write(&program, whole).unwrap();
        assert_eq!(starts("root=UUID=1"), Ok(()));
        fs::remove_file(at(&root, &format!("{IMAGES}/initramfs-linux-one.img"))).unwrap();
        assert!(Uki::of(&root, "linux-one", line).is_err());
    }

    #[test]
    fn os_release_and_its_section() {
        let t = TempDir::new();
        let root = t.p("");
        put(&t, "usr/lib/os-release", "ID=arch\n");
        assert_eq!(os_id(&root).unwrap(), "arch");
        put(&t, "etc/os-release", "NAME=\"Labyrinth OS\"\nVERSION_ID=1.1.0\nID=\"labyrinth\"\n");
        assert_eq!(os_id(&root).unwrap(), "labyrinth", "/etc's first, as mkinitcpio reads it");
        assert_eq!(osrel(b"A=1\nVERSION_ID=1\nB=2", MAIN_KERNEL, "6.1"), b"VERSION_ID=6.1\nA=1\nB=2\n");
        // the main kernel's has the system's own words, another's says which kernel it is and comes after it (LAB-163)
        let release = b"PRETTY_NAME=\"Labyrinth OS\"\nVERSION=\"1.1\"\nVERSION_ID=1.1.0\nID=labyrinth\nIMAGE_ID=labyrinth\nIMAGE_VERSION=2026.10.13\n";
        let main = osrel(release, MAIN_KERNEL, "7.4.0-6-cachyos");
        let text = "PRETTY_NAME=\"Labyrinth OS\"\nVERSION=\"1.1\"\nID=labyrinth\nIMAGE_ID=labyrinth\nIMAGE_VERSION=2026.10.13\n";
        assert_eq!(String::from_utf8(main).unwrap(), format!("VERSION_ID=7.4.0-6-cachyos\n{text}"));
        assert_eq!(
            String::from_utf8(osrel(release, "linux-lts", "6.18.3-1-lts")).unwrap(),
            "VERSION_ID=6.18.3-1-lts\nIMAGE_VERSION=~6.18.3-1-lts\nPRETTY_NAME=\"Labyrinth OS (linux-lts)\"\nVERSION=\"1.1\"\nID=labyrinth\n\
             IMAGE_ID=labyrinth\n"
        );
        // (NAMES= is no NAME=)
        assert_eq!(
            osrel(b"NAMES=x\nNAME=Test", "linux", "6"),
            b"VERSION_ID=6\nIMAGE_VERSION=~6\nPRETTY_NAME=\"Test (linux)\"\nNAMES=x\nNAME=Test\n"
        );
        assert_eq!(osrel(b"ID=x", "linux", "6"), b"VERSION_ID=6\nIMAGE_VERSION=~6\nID=x\n");
        assert_eq!(os_field("ID=a\nVERSION_ID=1\nID='b'\n", "ID").as_deref(), Some("b"), "the last one, whole keys only");
        assert_eq!((os_field("ID=\"\"\n", "ID"), os_field("IMAGE_ID=x\n", "ID")), (None, None));
        fs::remove_file(t.p("etc/os-release")).unwrap();
        std::os::unix::fs::symlink("/usr/lib/os-release", t.p("etc/os-release")).unwrap();
        assert_eq!(os_id(&root).unwrap(), "arch", "a link is not followed out of the root");
    }
}
