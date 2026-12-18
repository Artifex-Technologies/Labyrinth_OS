//! The boot files of a system that starts through systemd-boot, in one place for the programs that keep them: the snapshot
//! keeper (labyrinth-boot-keeper, src/boot_keeper.rs), and the clean-up, the finishing step, the rollback and the rescue.
//!
//! The installer's side is Yggdrasil's docs/CONTRACTS.md, "systemd-boot installs": a system starts through systemd-boot when
//! /etc/kernel/cmdline exists (`Loader::of`), which only the installer writes; whatever adds words to the command line writes
//! its own /etc/cmdline.d/<owner>.conf, and mkinitcpio puts both into each unified kernel image (UKI) it builds from the
//! presets (`cmdline`). A preset written here (`uki_preset`) keeps the start-up image inside the root subvolume, in
//! /var/lib/labyrinth/boot, so that every snapshot holds the image that belongs to its kernel, and pins mkinitcpio to its own
//! builder (`--no-ukify`). The keeper builds a snapshot's UKI itself from that snapshot's files (`Uki`, with the PE writer in
//! boot/pe.rs: no binutils at run time), signs it when sbctl's keys are there (`sign`: `sbctl sign -o`, never `-s`, so the
//! file never enters sbctl's list), and writes every file whole (`write_synced`).

pub mod pe;

use crate::sh;
use std::cmp::Ordering;
use std::fs;
use std::io;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

/// The command line every UKI carries; the installer's alone (its presence means systemd-boot).
pub const CMDLINE: &str = "/etc/kernel/cmdline";
/// mkinitcpio's other place for it, read when /etc has none.
const CMDLINE_USR: &str = "/usr/lib/kernel/cmdline";
/// Every other owner's words: <owner>.conf.
pub const CMDLINE_D: &str = "/etc/cmdline.d";
/// The start-up images, inside the root subvolume, so a snapshot keeps the one of its own kernel (root's alone: 0700).
pub const IMAGES: &str = "/var/lib/labyrinth/boot";
/// mkinitcpio's presets.
pub const PRESETS: &str = "/etc/mkinitcpio.d";
/// systemd's EFI stub, the start of every UKI.
pub const STUB: &str = "/usr/lib/systemd/boot/efi/linuxx64.efi.stub";
/// $BOOT, where the UKIs and the menu's entries are (the EFI partition, or the boot partition beside it).
pub const BOOT: &str = "/boot";
/// The installed system as it was at the end of the install: labyrinth-install-bootfinish's snapshot.
pub const FRESH_INSTALL: &str = "Fresh Labyrinth OS install";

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
    let mut files = vec![];
    if let Some(f) = [CMDLINE, CMDLINE_USR].iter().map(|f| at(root, f)).find(|f| Path::new(f).exists() && !Path::new(f).is_dir()) {
        files.push(f);
    }
    let base = at(root, "");
    let mut drop_ins = vec![];
    conf_files(Path::new(&at(root, CMDLINE_D)), &mut drop_ins);
    let mut drop_ins: Vec<String> =
        drop_ins.into_iter().map(|p| p.to_string_lossy().into_owned()).filter_map(|p| p.strip_prefix(&base).map(str::to_string)).collect();
    drop_ins.sort();
    drop_ins.sort_by(|a, b| version_order(a, b));
    drop_ins.dedup_by(|a, b| version_order(a, b) == Ordering::Equal);
    files.extend(drop_ins.iter().map(|p| at(root, p)));
    if files.is_empty() {
        return Err(io::Error::new(io::ErrorKind::NotFound, format!("no {CMDLINE}")));
    }
    let mut text = vec![];
    for f in &files {
        let b = fs::read(f)?;
        for line in b.split(|&c| c == b'\n') {
            if line.first().is_some_and(|&c| c != b'#') {
                text.extend_from_slice(line);
                text.push(b' ');
            }
        }
    }
    text.dedup_by(|a, b| *a == b' ' && *b == b' ');
    String::from_utf8(text).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "the command line is not UTF-8"))
}

/// The root's btrfs subvolume on a command line: the last subvol= of its rootflags (systemd joins every rootflags= word).
pub fn root_subvolume(line: &str) -> Option<String> {
    line.split_whitespace()
        .filter_map(|w| w.strip_prefix("rootflags="))
        .flat_map(|f| f.split(','))
        .filter_map(|o| o.strip_prefix("subvol="))
        .next_back()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// A snapshot's line: LINE (the snapshot's own, merged) with its root on SUBVOLUME (one rootflags word, in the place of the
/// first, its other options kept, subvol and subvolid replaced), no resume words and no `rw`, and at the end `ro` (the root's
/// file system is mounted read-only, so nothing is written to it before the hibernation guard has looked; the local file
/// systems after it make it writable), `systemd.volatile=overlay` (a root that is thrown away at shutdown, over the read-only
/// snapshot) and `noresume` (a hibernated image is never taken up there).
pub fn snapshot_line(line: &str, subvolume: &str) -> String {
    let resume = ["resume", "resume_offset", "resumeflags", "resumedelay", "resumewait", "noresume"];
    let mut words: Vec<String> = vec![];
    let (mut flags, mut place) = (vec![format!("subvol={subvolume}")], None);
    for w in line.split_whitespace() {
        let key = w.split_once('=').map_or(w, |(k, _)| k);
        if let Some(f) = w.strip_prefix("rootflags=") {
            place.get_or_insert(words.len());
            flags.extend(
                f.split(',').filter(|o| !o.is_empty() && !o.starts_with("subvol=") && !o.starts_with("subvolid=")).map(str::to_string),
            );
        } else if !resume.contains(&key) && key != "systemd.volatile" && w != "rw" && w != "ro" {
            words.push(w.to_string());
        }
    }
    words.insert(place.unwrap_or(words.len()), format!("rootflags={}", flags.join(",")));
    words.extend(["ro", "systemd.volatile=overlay", "noresume"].map(str::to_string));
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

/// The system's ID in os-release (labyrinth): the first part of its UKIs' names and of its snapshot entries' sort-key.
pub fn os_id(root: &str) -> io::Result<String> {
    let text = os_release(root)?;
    let id = String::from_utf8_lossy(&text)
        .lines()
        .filter_map(|l| l.strip_prefix("ID="))
        .next_back()
        .map(|v| v.trim().trim_matches(|c| c == '"' || c == '\'').to_string())
        .unwrap_or_default();
    if id.is_empty() || !id.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-')) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "os-release has no usable ID"));
    }
    Ok(id)
}

/// The kernels installed at ROOT: (package base, version) for each /usr/lib/modules/<version> with a pkgbase file and a
/// vmlinuz, by package base.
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
    out
}

/// The preset of kernel BASE on a system with the ID: its UKI where the menu's default finds it (/boot/EFI/Linux/<id>-*.efi),
/// its start-up image inside the root subvolume, mkinitcpio's own builder (ukify would change the sections and could add a
/// .pcrpkey), the kernel's copy in /boot as pacman's script keeps it.
pub fn preset_text(id: &str, base: &str) -> String {
    format!(
        "# mkinitcpio preset file for the '{base}' package: a unified kernel image for systemd-boot (labyrinth-tools, boot.rs)\n\
         \n\
         ALL_kver=\"/boot/vmlinuz-{base}\"\n\
         \n\
         PRESETS=('default')\n\
         \n\
         default_image=\"{IMAGES}/initramfs-{base}.img\"\n\
         default_uki=\"/boot/EFI/Linux/{id}-{base}.efi\"\n\
         default_options=\"--no-ukify\"\n"
    )
}

/// Writes kernel BASE's preset for the system at ROOT (whole, 0644), after making the image folder (0700, root's when run as
/// root) when it is missing: mkinitcpio refuses an image whose folder is not there. A folder already there is given 0700.
pub fn uki_preset(root: &str, base: &str) -> io::Result<()> {
    if !crate::install_cleanup::pkgbase_ok(base) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("odd kernel package base '{base}'")));
    }
    let id = os_id(root)?;
    let images = at(root, IMAGES);
    sh::mkdir_p_mode(&images, 0o700)?;
    fs::set_permissions(&images, fs::Permissions::from_mode(0o700))?;
    if sh::euid() == 0 {
        std::os::unix::fs::chown(&images, Some(0), Some(0))?;
    }
    let presets = at(root, PRESETS);
    sh::mkdir_p(&presets)?;
    write_synced(&format!("{presets}/{base}.preset"), preset_text(&id, base).as_bytes(), 0o644)
}

// ---- unified kernel images

/// The parts of one UKI: systemd's stub and the sections after it, in ukify's order (.linux last).
#[derive(Debug)]
pub struct Uki {
    stub: Vec<u8>,
    sections: Vec<(&'static str, pe::Source)>,
}

/// The .osrel section as mkinitcpio writes it: VERSION_ID is the kernel's version, then os-release without its own.
pub fn osrel(os_release: &[u8], version: &str) -> Vec<u8> {
    let mut out = format!("VERSION_ID={version}\n").into_bytes();
    let text = os_release.strip_suffix(b"\n").unwrap_or(os_release);
    for line in text.split(|&c| c == b'\n').filter(|l| !l.starts_with(b"VERSION_ID=")) {
        out.extend_from_slice(line);
        out.push(b'\n');
    }
    out
}

impl Uki {
    /// Kernel BASE of the system at ROOT, everything from ROOT itself: systemd's stub, os-release, the kernel in
    /// /usr/lib/modules and its start-up image in /var/lib/labyrinth/boot; LINE is the command line.
    pub fn of(root: &str, base: &str, line: &str) -> Result<Uki, String> {
        let mut found = kernels(root).into_iter().filter(|(b, _)| b == base).map(|(_, v)| v);
        let version = match (found.next(), found.next()) {
            (Some(v), None) => v,
            (None, _) => return Err(format!("{base}: no kernel of that package in {}", at(root, "/usr/lib/modules"))),
            (Some(_), Some(_)) => return Err(format!("{base}: more than one kernel of that package in {}", at(root, "/usr/lib/modules"))),
        };
        let image = at(root, &format!("{IMAGES}/initramfs-{base}.img"));
        if !fs::metadata(&image).is_ok_and(|m| m.is_file()) {
            return Err(format!("{base}: no start-up image at {image}"));
        }
        let stub_path = at(root, STUB);
        let stub = fs::read(&stub_path).map_err(|e| format!("{stub_path}: {e}"))?;
        let release = os_release(root).map_err(|e| format!("{}: {e}", at(root, "/etc/os-release")))?;
        let sections = vec![
            (".osrel", pe::Source::Bytes(osrel(&release, &version))),
            (".cmdline", pe::Source::Bytes(format!("{line}\n\0").into_bytes())),
            (".uname", pe::Source::Bytes(version.clone().into_bytes())),
            (".initrd", pe::Source::File(image)),
            (".linux", pe::Source::File(at(root, &format!("/usr/lib/modules/{version}/vmlinuz")))),
        ];
        Ok(Uki { stub, sections })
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
        pe::write(&self.stub, &self.sections, &mut io::BufWriter::new(&mut f))?;
        f.sync_all().map_err(|e| format!("{out}: {e}"))
    }
}

/// sbctl's command that signs INPUT into OUT: `-o`, and never `-s` (saved to sbctl's list), so a file that goes later never
/// makes `sbctl sign-all` fail.
pub fn sign_argv<'a>(input: &'a str, out: &'a str) -> [&'a str; 5] {
    ["sbctl", "sign", "-o", out, input]
}

/// INPUT signed with sbctl's keys into OUT (which must not be there yet), by `sign_argv`.
pub fn sign(input: &str, out: &str) -> Result<(), String> {
    let (code, said) = sh::combined(&sign_argv(input, out));
    if code != 0 || !sh::is_file(out) {
        let said = String::from_utf8_lossy(&said);
        return Err(format!("sbctl sign failed (exit code {code}): {}", said.trim().lines().last().unwrap_or("")));
    }
    Ok(())
}

/// fsync on a folder, so that a rename in it is on the disk.
pub fn sync_dir(dir: &str) -> io::Result<()> {
    fs::File::open(dir)?.sync_all()
}

/// A file written whole or not at all: a temporary file beside it, flushed to the disk, renamed over it, the folder flushed.
pub fn write_synced(path: &str, data: &[u8], mode: u32) -> io::Result<()> {
    sh::replace_file(path, data, mode, None)?;
    sync_dir(&Path::new(path).parent().map_or(".".into(), |p| p.to_string_lossy().into_owned()))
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

/// What signs a file: (input, output that is not there yet), as `sign`.
pub type Signer<'a> = &'a dyn Fn(&str, &str) -> Result<(), String>;

/// A new file at DEST: WRITE makes it beside DEST under a temporary name (a new file), SIGN (when given) signs it into a second
/// one, which is flushed and renamed to DEST. DEST is the old file or the whole new one, never half of one, and never unsigned
/// when a signer was given.
pub fn place(dest: &str, write: &dyn Fn(&str) -> Result<(), String>, sign: Option<Signer>) -> Result<(), String> {
    let dir = Path::new(dest).parent().map_or(".".into(), |p| p.to_string_lossy().into_owned());
    let name = sh::base(dest);
    let unsigned = format!("{dir}/.{name}.{}", sh::random_hex(4));
    let signed = format!("{dir}/.{name}.{}", sh::random_hex(4));
    let done = (|| {
        write(&unsigned)?;
        let last = match sign {
            Some(sign) => {
                sign(&unsigned, &signed)?;
                fs::File::open(&signed).and_then(|f| f.sync_all()).map_err(|e| format!("{signed}: {e}"))?;
                &signed
            }
            None => &unsigned,
        };
        fs::rename(last, dest).map_err(|e| format!("{dest}: {e}"))?;
        sync_dir(&dir).map_err(|e| format!("{dir}: {e}"))
    })();
    let _ = fs::remove_file(&unsigned);
    let _ = fs::remove_file(&signed);
    done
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
        w(&format!("/usr/lib/modules/{ver}/vmlinuz"), format!("kernel {ver}").as_bytes());
        w(&format!("{IMAGES}/initramfs-{base}.img"), format!("image of {base} {ver}").as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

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
                    rootflags=subvolid=256 lsm=landlock,apparmor noresume systemd.volatile=no";
        assert_eq!(root_subvolume(line).as_deref(), Some("@"));
        // the root's file system read-only: `rw` goes, `ro` comes with the overlay
        assert_eq!(
            snapshot_line(line, "@/.snapshots/7/snapshot"),
            "quiet splash root=UUID=1 rootflags=subvol=@/.snapshots/7/snapshot,compress=zstd lsm=landlock,apparmor \
             ro systemd.volatile=overlay noresume"
        );
        assert_eq!(snapshot_line("root=/dev/sda2 rw", "@/x"), "root=/dev/sda2 rootflags=subvol=@/x ro systemd.volatile=overlay noresume");
        assert_eq!(
            snapshot_line("ro root=/dev/sda2 rw", "@/x"),
            "root=/dev/sda2 rootflags=subvol=@/x ro systemd.volatile=overlay noresume"
        );
        assert_eq!(root_subvolume("root=/dev/sda2 rw"), None);
        assert_eq!(root_subvolume("rootflags=subvol=@ rootflags=subvol=/@other").as_deref(), Some("/@other"));
    }

    #[test]
    fn the_preset_makes_its_image_folder_first() {
        let t = TempDir::new();
        let root = t.p("");
        assert!(uki_preset(&root, "linux-cachyos").is_err(), "no os-release, no ID");
        put(&t, "etc/os-release", "NAME=\"Labyrinth OS\"\nID=labyrinth\nID_LIKE=arch\n");
        assert_eq!(uki_preset(&root, "../x").unwrap_err().kind(), io::ErrorKind::InvalidInput);
        uki_preset(&root, "linux-cachyos").unwrap();
        let images = fs::metadata(t.p("var/lib/labyrinth/boot")).unwrap();
        assert!(images.is_dir());
        assert_eq!(images.permissions().mode() & 0o7777, 0o700);
        let preset = fs::read_to_string(t.p("etc/mkinitcpio.d/linux-cachyos.preset")).unwrap();
        for line in [
            "ALL_kver=\"/boot/vmlinuz-linux-cachyos\"\n",
            "PRESETS=('default')\n",
            "default_image=\"/var/lib/labyrinth/boot/initramfs-linux-cachyos.img\"\n",
            "default_uki=\"/boot/EFI/Linux/labyrinth-linux-cachyos.efi\"\n",
            "default_options=\"--no-ukify\"\n",
        ] {
            assert!(preset.contains(line), "{line}");
        }
        assert!(!preset.contains("fallback"));
        assert_eq!(fs::metadata(t.p("etc/mkinitcpio.d/linux-cachyos.preset")).unwrap().permissions().mode() & 0o777, 0o644);
        fs::set_permissions(t.p("var/lib/labyrinth/boot"), fs::Permissions::from_mode(0o755)).unwrap();
        uki_preset(&root, "linux-cachyos-lts").unwrap();
        assert_eq!(fs::metadata(t.p("var/lib/labyrinth/boot")).unwrap().permissions().mode() & 0o7777, 0o700, "made private again");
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
        assert_eq!(pe::tests::section(&b, ".osrel"), b"VERSION_ID=6.18.1-2-cachyos\nNAME=\"Test OS\"\nID=labyrinth\n");
        assert_eq!(pe::tests::section(&b, ".uname"), b"6.18.1-2-cachyos");
        assert_eq!(pe::tests::section(&b, ".linux"), b"kernel 6.18.1-2-cachyos");
        assert_eq!(pe::tests::section(&b, ".initrd"), b"image of linux-cachyos 6.18.1-2-cachyos");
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
        assert!(Uki::of(&root, "linux-cachyos-lts", line).unwrap_err().contains("no start-up image"));
    }

    #[test]
    fn signing_never_puts_a_file_into_sbctl_s_list() {
        let argv = sign_argv("/boot/snapshots/3/.linux.efi.1a2b", "/boot/snapshots/3/.linux.efi.3c4d");
        assert_eq!(argv, ["sbctl", "sign", "-o", "/boot/snapshots/3/.linux.efi.3c4d", "/boot/snapshots/3/.linux.efi.1a2b"]);
        assert!(!argv.iter().any(|a| a.starts_with("-s") || *a == "--save"), "never -s");
    }

    #[test]
    fn a_file_is_placed_whole_and_signed_when_asked() {
        let t = TempDir::new();
        let dest = t.p("x.efi");
        fs::write(&dest, "old").unwrap();
        let fail = |_: &str| -> Result<(), String> { Err("no".into()) };
        assert!(place(&dest, &fail, None).is_err());
        assert_eq!(fs::read_to_string(&dest).unwrap(), "old");
        let write = |p: &str| fs::write(p, "new").map_err(|e| e.to_string());
        let refuse = |_: &str, _: &str| -> Result<(), String> { Err("sbctl failed".into()) };
        assert_eq!(place(&dest, &write, Some(&refuse)).unwrap_err(), "sbctl failed");
        assert_eq!(fs::read_to_string(&dest).unwrap(), "old", "never an unsigned file where a signed one belongs");
        let sign = |i: &str, o: &str| -> Result<(), String> {
            assert!(!Path::new(o).exists(), "sbctl's output is new");
            fs::write(o, format!("signed {}", fs::read_to_string(i).unwrap())).map_err(|e| e.to_string())
        };
        place(&dest, &write, Some(&sign)).unwrap();
        assert_eq!(fs::read_to_string(&dest).unwrap(), "signed new");
        place(&dest, &write, None).unwrap();
        assert_eq!(fs::read_to_string(&dest).unwrap(), "new");
        assert_eq!(fs::read_dir(t.p("")).unwrap().count(), 1, "no temporary file is left");
    }

    #[test]
    fn os_release_and_its_section() {
        let t = TempDir::new();
        let root = t.p("");
        put(&t, "usr/lib/os-release", "ID=arch\n");
        assert_eq!(os_id(&root).unwrap(), "arch");
        put(&t, "etc/os-release", "NAME=\"Labyrinth OS\"\nVERSION_ID=1.1.0\nID=\"labyrinth\"\n");
        assert_eq!(os_id(&root).unwrap(), "labyrinth", "/etc's first, as mkinitcpio reads it");
        assert_eq!(osrel(b"A=1\nVERSION_ID=1\nB=2", "6.1"), b"VERSION_ID=6.1\nA=1\nB=2\n");
        fs::remove_file(t.p("etc/os-release")).unwrap();
        std::os::unix::fs::symlink("/usr/lib/os-release", t.p("etc/os-release")).unwrap();
        assert_eq!(os_id(&root).unwrap(), "arch", "a link is not followed out of the root");
    }
}
