//! How a package transaction ended (LAB-201): whether every installed kernel has what it starts with, whether a package was left
//! half unpacked, and whether pacman came to its end. pacman says none of it: it writes "transaction completed" before its last
//! hooks, and the start-up images are made in those, minutes later; when one of them fails it goes on and ends as if all were well;
//! and a package it was killed in counts as installed and up to date from then on, and is never installed again.
//!
//! labyrinth-package-hold looks, in the last hook of all, when pacman was killed before or in it, and once at each start
//! (package_hold.rs). `look` leaves a note for the desktop (`PROBLEM`, docs/CONTRACTS.md), which asks before it restarts, and takes
//! it away when all is well. `repair` is what the note tells a person to run.
//!
//! What a kernel starts with is what its mkinitcpio preset names: the kernel's copy, the image, the unified image. The copy is the
//! kernel itself, or signed since; the unified image has it inside (its date says nothing: objcopy gives it the stub's); the image
//! is not older than the kernel, and mkinitcpio finished it: one it was killed in, or that a full disk cut short, is there and
//! newer than its kernel all the same. pacman's log tells which one to open (boot/initramfs.rs). What mkinitcpio warns of ("The
//! image may not be complete") says nothing by itself: many computers start with such an image, and get the same warning each time.
//! Such an image is opened and asked for what no start can do without, depmod's lists of its modules for one (no room in /tmp is
//! enough, and they are cut short). A kernel whose modules depmod could not list does not start either: what opens the disk is a
//! module. mkinitcpio's first hook takes the files away before the update changes anything, and the preset too: then the one it
//! kept (`.pacsave`) counts, or the one it writes for a kernel without any (`boot::TEMPLATE`). A preset of ours may leave out the unified
//! image's name (`boot::Preset`), and that of a system that does not run is read as a text (`misses`).
//!
//! What the computer starts with by itself is one kernel with its first image. The rest (a fallback image, a second kernel) is
//! spare: it is named after the update that did not finish it, and holds nobody back from a restart. With systemd-boot the unified image
//! is one file, which the keeper changes at the end (boot_keeper/images.rs). When an update does not get that far, the one from before
//! may still be there, and start the computer as it did (`placed::still_starts`). That holds nobody back either, but it is named until
//! it is repaired.

use crate::boot::fat::Disk;
use crate::boot::{self, at, initramfs, pe, placed, Loader};
use crate::rollback::PACMAN_LOCK;
use crate::unfinished::{self, Unfinished};
use crate::{boot_keeper, kernel_modules, own_disk, sh, snapshot};
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The note. In /run: each start looks anew (`labyrinth-package-hold start`).
pub const PROBLEM: &str = "/run/labyrinth-update-problem.json";
/// What the note tells a person to run (`repair`).
const COMMAND: [&str; 3] = [sh::AS_ROOT, "labyrinth-package-hold", "repair"];
/// mkinitcpio's hook, which makes the images. One of the same name in /etc is there in its place, and another builder (dracut) has
/// neither: then nobody here knows what a kernel starts with.
const MAKER: &str = "90-mkinitcpio-install.hook";
/// pacman's own hooks, and those that are read in their place.
const HOOKS: [&str; 2] = ["/usr/share/libalpm/hooks", "/etc/pacman.d/hooks"];
/// What pacman knows of each installed package, a folder NAME-VERSION-RELEASE each.
pub const LOCAL: &str = "/var/lib/pacman/local";
/// Where `repair` keeps what it took out of `LOCAL` until pacman has installed those packages again. pacman reads nothing there.
const ASIDE: &str = "/var/lib/pacman/labyrinth-repair";
const LOG: &str = "/var/log/pacman.log";
/// The kernel of the base system.
const OURS: &str = "linux-cachyos";
/// What is wrong where no kernel is installed at all.
const NO_KERNEL: &str = "has no kernel";
/// How much of the end of `LOG` is read: a full update of thousands of packages writes less than one of the four.
const TAIL: u64 = 4 << 20;
/// What is said while another program changes packages.
pub const BUSY: &str = "apps are being installed or updated right now: try again when that's finished";
/// The exit code of a `repair` that was stopped, a shell's for Ctrl+C.
const STOPPED: i32 = 130;
/// How long mkinitcpio goes on by itself, in seconds, when pacman is killed.
const ON: i64 = 300;

/// How a transaction ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum End {
    /// Its last hook ran, or nobody can tell. The hooks for its packages have run.
    Whole,
    /// It had begun to change packages and ended before that.
    Cut,
    /// It changed no package.
    Unbegun,
    /// A `repair` that did all it can: as `Whole`, and what is spare and still not there is not to be had.
    Repaired,
}

/// Something the installed kernel of the package KERNEL needs to start and that is not as it should be.
#[derive(Debug, PartialEq)]
struct Bad {
    kernel: String,
    file: String,
    how: Cow<'static, str>,
    /// the computer starts by itself without it
    spare: bool,
    /// it does so with the image from before
    before: bool,
    /// the last transaction tried to make it
    now: bool,
}

impl Bad {
    fn words(&self) -> String {
        format!("{}: {} {}", self.kernel, self.file, self.how)
    }
}

/// Whether pacman runs the HOOK of a package at ROOT: none of that name in /etc is there instead.
pub fn hook_runs(root: &str, hook: &str) -> bool {
    let there = |dir: &str| sh::exists(&at(root, &format!("{dir}/{hook}")));
    there(HOOKS[0]) && !there(HOOKS[1])
}

/// The packages in the FOLDER (`LOCAL` or `ASIDE`) at ROOT: each name with its own folder there.
fn entries(root: &str, folder: &str) -> Vec<(String, PathBuf)> {
    let all = fs::read_dir(at(root, folder)).into_iter().flatten().flatten();
    let folders = all.filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path());
    let mut all: Vec<_> = folders.filter_map(|p| Some((p.file_name()?.to_str()?.rsplitn(3, '-').nth(2)?.to_string(), p))).collect();
    all.sort();
    all
}

/// Whether packages are in DIR, a folder like `LOCAL`.
pub fn holds_packages(dir: &str) -> bool {
    !entries("", dir).is_empty()
}

/// The names of the installed packages at ROOT, by pacman's database.
pub fn installed(root: &str) -> Vec<String> {
    entries(root, LOCAL).into_iter().map(|p| p.0).collect()
}

/// What pacman's database has of each installed package at ROOT, in words that are others after each change of that package: its folder,
/// and when pacman wrote it.
pub fn known(root: &str) -> HashMap<String, String> {
    let words = |folder: &Path| {
        let written = fs::metadata(folder.join("desc")).map_or(String::new(), |m| format!("{}.{}", m.mtime(), m.mtime_nsec()));
        format!("{} {written}", folder.file_name().unwrap_or_default().to_string_lossy())
    };
    entries(root, LOCAL).into_iter().map(|(name, folder)| (name, words(&folder))).collect()
}

/// The size and the SHA-256 that FILE had when pacman unpacked the package NAME at ROOT, by its database (mtree(5)). None: that package is
/// not installed, or this cannot be read.
pub fn unpacked_as(root: &str, name: &str, file: &str) -> Option<(u64, String)> {
    let (_, folder) = entries(root, LOCAL).into_iter().find(|p| p.0 == name)?;
    let list = crate::boot::initramfs::unpacked(&fs::read(folder.join("mtree")).ok()?)?;
    let list = String::from_utf8_lossy(&list);
    let line = list.lines().find_map(|l| l.strip_prefix('.')?.strip_prefix(file)?.strip_prefix(' '))?;
    let value = |key: &str| line.split_whitespace().find_map(|w| w.strip_prefix(key));
    Some((value("size=")?.parse().ok()?, value("sha256digest=")?.to_string()))
}

/// Whether a file of one of the packages NAMES at ROOT is missing, by pacman's database: it deletes the files of an old version first
/// and what it knows of them then.
pub fn misses_a_file(root: &str, names: &[String]) -> bool {
    let gone = |f: &str| f.contains('/') && !f.ends_with('/') && fs::symlink_metadata(at(root, &format!("/{f}"))).is_err();
    let of = entries(root, LOCAL).into_iter().filter(|p| names.contains(&p.0));
    of.into_iter().any(|(_, folder)| files(&folder).lines().take_while(|l| *l != "%BACKUP%").any(gone))
}

/// Whether pacman wrote all it knows of a package into its FOLDER: `desc` and then `files`, once the package is unpacked. Both end
/// with an empty line, unless the package has no files: then `files` is empty, and `desc` gives no size. A power cut or a full disk
/// leaves one of them cut short or empty. pacman finds nothing wrong with that until a newer version comes, and then refuses the
/// whole update, for files that are in the way.
fn is_whole(folder: &Path) -> bool {
    let sized = || fs::read(folder.join("desc")).is_ok_and(|d| d.split(|b| *b == b'\n').any(|l| l == b"%SIZE%"));
    let files = match blank_at_the_end(&folder.join("files")) {
        Ok(None) => !sized(),
        files => files.is_ok_and(|f| f == Some(true)),
    };
    files && blank_at_the_end(&folder.join("desc")).is_ok_and(|d| d == Some(true))
}

/// Whether the FILE ends with an empty line; None when nothing is in it.
fn blank_at_the_end(file: &Path) -> io::Result<Option<bool>> {
    let mut f = fs::File::open(file)?;
    let len = f.metadata()?.len();
    let mut end = vec![];
    f.seek(SeekFrom::Start(len.saturating_sub(2)))?;
    f.read_to_end(&mut end)?;
    Ok((len > 0).then_some(end == b"\n\n"))
}

/// The names of the packages at ROOT that pacman was killed in while it unpacked them, and of those that `repair` took out of the
/// database and that have not been installed again.
fn half(root: &str) -> Vec<String> {
    let there = entries(root, LOCAL);
    let aside = entries(root, ASIDE).into_iter().filter(|a| !there.iter().any(|p| p.0 == a.0));
    in_order(there.iter().filter(|p| !is_whole(&p.1)).cloned().chain(aside).map(|p| p.0).collect())
}

/// NAMES in order, each once.
fn in_order(mut names: Vec<String>) -> Vec<String> {
    names.sort();
    names.dedup();
    names
}

/// The files that pacman lists for the package in FOLDER, folders with a slash at the end.
fn files(folder: &Path) -> String {
    String::from_utf8_lossy(&fs::read(folder.join("files")).unwrap_or_default()).into_owned()
}

/// When the package in FOLDER was installed.
fn since(folder: &Path) -> Option<i64> {
    let desc = fs::read_to_string(folder.join("desc")).unwrap_or_default();
    let after = desc.split_once("%INSTALLDATE%\n")?.1;
    after.lines().next()?.parse().ok()
}

/// The packages at ROOT with a file that a package installed before them lists as well: it moved from that one, whose own update was
/// cut off. That update would delete the file. pacman leaves it alone when both are new to it in the same transaction.
fn moved(root: &str) -> Vec<String> {
    let mut all: Vec<_> = entries(root, LOCAL).into_iter().map(|(name, folder)| (since(&folder), name, files(&folder))).collect();
    all.sort();
    let (mut first, mut out) = (HashMap::new(), vec![]);
    for (since, name, files) in &all {
        for file in files.lines().filter(|f| f.contains('/') && !f.ends_with('/')) {
            if first.entry(file).or_insert(since) != &since {
                out.push(name.clone());
            }
        }
    }
    in_order(out)
}

/// WORK with pacman's lock (one that a killed pacman left is taken away): None when another program has it.
pub fn alone<T>(root: &str, work: impl FnOnce() -> T) -> Option<T> {
    let lock = at(root, PACMAN_LOCK);
    crate::first_components::let_go_of(&lock);
    let _held = fs::File::options().write(true).create_new(true).open(&lock).ok()?;
    let done = work();
    let _ = fs::remove_file(&lock);
    Some(done)
}

/// WORK on pacman's database, `alone`: false when another program has the lock.
fn on_the_database(root: &str, work: &dyn Fn() -> io::Result<()>) -> bool {
    alone(root, work).map(|done| done.unwrap_or_else(|e| eprintln!("{}: {e}", at(root, ASIDE)))).is_some()
}

/// The packages NAMES at ROOT out of pacman's database, their files left where they are. pacman refuses to install a half unpacked
/// package again ("invalid or corrupted package") while it is in there.
fn set_aside(root: &str, names: &[String]) -> io::Result<()> {
    let to = at(root, ASIDE);
    for (_, folder) in entries(root, LOCAL).into_iter().filter(|p| names.contains(&p.0)) {
        sh::mkdir_p(&to)?;
        fs::rename(&folder, Path::new(&to).join(folder.file_name().unwrap_or_default()))?;
    }
    Ok(())
}

/// What `set_aside` took out and pacman has installed again since: that is kept no more.
fn tidy(root: &str) -> io::Result<()> {
    let there = installed(root);
    for (_, folder) in entries(root, ASIDE).into_iter().filter(|p| there.contains(&p.0)) {
        fs::remove_dir_all(&folder)?;
    }
    // (not while one is left)
    let _ = fs::remove_dir(at(root, ASIDE));
    Ok(())
}

/// What `set_aside` took out is back, but for the packages that pacman has installed since, and for those in BUT.
fn put_back(root: &str, but: &[String]) -> io::Result<()> {
    tidy(root)?;
    for (_, folder) in entries(root, ASIDE).into_iter().filter(|p| !but.contains(&p.0)) {
        fs::rename(&folder, Path::new(&at(root, LOCAL)).join(folder.file_name().unwrap_or_default()))?;
    }
    let _ = fs::remove_dir(at(root, ASIDE));
    Ok(())
}

struct Kernel {
    package: String,
    /// The name of its preset and files, which mkinitcpio takes from the package as well.
    base: String,
    /// its folder's name in /usr/lib/modules
    version: String,
    /// when it was installed
    since: Option<i64>,
    /// the files of its modules
    modules: Vec<String>,
}

/// The installed kernels at ROOT, by pacman's database: a folder that somebody kept (Arch's kernel-modules-hook) is none, and one
/// that lost its files is.
fn kernels(root: &str) -> Vec<Kernel> {
    let mut out = vec![];
    for (package, folder) in entries(root, LOCAL) {
        let files = files(&folder);
        for version in files.lines().filter_map(|l| l.strip_prefix("usr/lib/modules/")?.strip_suffix("/vmlinuz")) {
            let named = format!("usr/lib/modules/{version}/pkgbase");
            // mkinitcpio does nothing for a kernel without
            if !files.lines().any(|l| l == named) {
                continue;
            }
            let base = fs::read_to_string(at(root, &format!("/{named}"))).map(|b| b.trim().to_string()).unwrap_or_default();
            out.push(Kernel {
                base: if crate::install_cleanup::pkgbase_ok(&base) { base } else { package.clone() },
                package: package.clone(),
                version: version.into(),
                since: since(&folder),
                modules: files.lines().filter(|f| initramfs::module(f).is_some()).map(|f| format!("/{f}")).collect(),
            });
        }
    }
    out
}

/// The kernels at ROOT that are installed for pacman, whatever is left of their files, and all that is to be installed again after an update
/// that was cut short: that had taken it out of the database.
pub fn known_kernels(root: &str) -> Vec<String> {
    let there = kernels(root).into_iter().map(|k| k.base);
    there.chain(left(root, &at(root, PROBLEM))).collect()
}

/// Whether the kernel VERSION at ROOT has the NVIDIA driver that the installed libraries are made for, if it has one. They take no
/// other version of each other, and there is no desktop then.
fn driver_fits(root: &str, version: &str) -> bool {
    let Some(driver) = kernel_modules::nvidia(root, version) else { return true };
    // nvidia-utils, that of an older card (nvidia-580xx-utils), or one that says it stands for it (nvidia-utils-beta)
    let theirs = |name: &str| name.starts_with("nvidia-") && name.ends_with("utils");
    let own = |folder: &Path| Some(folder.file_name()?.to_str()?.rsplit('-').nth(1)?.to_string());
    let stands_for = |folder: &Path| {
        let desc = fs::read_to_string(folder.join("desc")).unwrap_or_default();
        let mut provides = desc.split_once("%PROVIDES%\n")?.1.lines().take_while(|l| !l.is_empty());
        provides.find_map(|l| (l.split('=').next() == Some("nvidia-utils")).then(|| l.split_once('=').unwrap_or_default().1.to_string()))
    };
    let library = |(name, folder): (String, PathBuf)| if theirs(&name) { own(&folder) } else { stands_for(&folder) };
    let libraries: Vec<String> = entries(root, LOCAL).into_iter().filter_map(library).collect();
    // (`1:620.85.02` has an epoch)
    libraries.is_empty() || !driver.is_empty() && libraries.iter().any(|v| v.rsplit(':').next() == Some(&driver))
}

/// Whether depmod came to its end for the kernel K at ROOT: the last file that it writes is there, and each module of the package is
/// in its list (by its name: another package may have a newer one). Without that list nothing finds a module.
fn listed(root: &str, k: &Kernel) -> bool {
    let dir = at(root, &format!("/usr/lib/modules/{}", k.version));
    let list = fs::read_to_string(format!("{dir}/modules.dep")).unwrap_or_default();
    let listed: HashSet<String> = list.lines().filter_map(|l| initramfs::module(l.split_once(':')?.0)).collect();
    let there = |f: &String| initramfs::module(f).is_some_and(|m| listed.contains(&m));
    // (pacman does not unpack what its NoExtract names)
    k.modules.is_empty() || sh::exists(&format!("{dir}/modules.devname")) && k.modules.iter().all(|f| there(f) || !sh::exists(&at(root, f)))
}

/// Whether the kernel VERSION at ROOT is `listed`, as far as pacman's database knows its modules.
pub fn all_listed(root: &str, version: &str) -> bool {
    kernels(root).iter().filter(|k| k.version == version).all(|k| listed(root, k))
}

/// The first entry of GRUB's menu at ROOT: the kernel's file and then the words of the command line, and whether it is the one that
/// starts by itself (a person can choose another one, with GRUB_DEFAULT).
fn grub_entry(root: &str) -> (Vec<String>, bool) {
    let menu = fs::read_to_string(at(root, "/boot/grub/grub.cfg")).unwrap_or_default();
    let mut lines = menu.lines().map(str::trim);
    let first = lines.clone().any(|l| l == "set default=\"0\"");
    let entry = lines.find_map(|l| l.strip_prefix("linux")?.strip_prefix([' ', '\t'])).unwrap_or_default();
    (entry.split_whitespace().map(String::from).collect(), first)
}

/// The one of the KERNELS (package bases) of the system at ROOT that starts by itself. None when that is not to be told. RUNNING: the
/// root of the system that runs on the same computer. That one shows the firmware's variables, and it can have /boot mounted when the
/// other one has not.
pub fn by_itself<'a>(root: &str, running: &str, kernels: &[&'a str]) -> Option<&'a str> {
    if Loader::of(root) == Loader::Grub {
        let (words, first) = grub_entry(root);
        let copy = sh::base(words.first().filter(|_| first)?);
        return kernels.iter().find(|base| copy == format!("vmlinuz-{base}")).copied();
    }
    let id = boot::os_id(root).unwrap_or_default();
    let conf = |root: &&str| fs::read(at(root, &format!("{}/loader/loader.conf", boot::esp(root)))).ok();
    // (where nobody has the partition mounted: as it is made)
    let conf = [root, running].iter().find_map(conf).map_or_else(|| boot::loader_conf(&id), |b| String::from_utf8_lossy(&b).into_owned());
    // each kernel's entry has the name of its unified image
    let uki = |base: &str| boot::Preset::of(root, &id, base).uki.unwrap_or_else(|| boot::main_uki(&id, base));
    let entry = |base: &str| CString::new(sh::base(&uki(base)).to_ascii_lowercase()).unwrap_or_default();
    let entries: Vec<(&str, CString)> = kernels.iter().map(|base| (*base, entry(base))).collect();
    let fits = |pattern: &str| {
        let pattern = CString::new(pattern).unwrap_or_default();
        let fits = |entry: &CString| unsafe { libc::fnmatch(pattern.as_ptr(), entry.as_ptr(), 0) } == 0;
        entries.iter().filter(|(_, entry)| fits(entry)).map(|(base, _)| *base).collect::<Vec<_>>()
    };
    // One that fits none of these is another system's, or that of a kernel which is not there any more.
    match boot_keeper::starts_first(running, &conf).iter().map(|named| fits(named)).find(|fit| !fit.is_empty())?[..] {
        [one] => Some(one),
        _ => None,
    }
}

/// What the bash SCRIPT prints with INPUT, line by line: mkinitcpio's settings and presets are pieces of bash, and it has bash read
/// them too. None when that fails or does not end.
fn bash(script: &str, arguments: [&str; 2], input: &str) -> Option<Vec<String>> {
    // (pacman, its lock and the hold wait for this)
    let mut c = Command::new("timeout");
    c.args(["10", "bash", "-c", script, "bash"]).args(arguments).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = c.spawn().ok()?;
    // (one that ends before it has read all is told by its exit code)
    let _ = child.stdin.take()?.write_all(input.as_bytes());
    let out = child.wait_with_output().ok().filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect())
}

/// What mkinitcpio makes of a preset, read from the first file that is named (its own name can count in it, and so can the second,
/// the path that mkinitcpio knows it by): for each name in it the kernel's file, the image and the unified image, empty where it has
/// none. mkinitcpio skips a name without a kernel.
const VALUES: &str = r#"file=$1 preset=$2
. "$file" >&2 || exit 1
for p in "${PRESETS[@]}"; do
    kver=${p}_kver image=${p}_image uki=${p}_uki
    [[ -n ${!kver:-$ALL_kver} ]] || continue
    [[ -v $uki ]] || uki=${p}_efi_image
    printf '%s\t%s\t%s\n' "${!kver:-$ALL_kver}" "${!image}" "${!uki}"
done"#;

/// The seconds since 1970 that pacman's log gives a LINE: `[2026-12-22T20:06:29-0700] ...`.
fn stamp(line: &str) -> Option<i64> {
    let text = CString::new(line.split_once(']')?.0).ok()?;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::strptime(text.as_ptr(), c"[%Y-%m-%dT%H:%M:%S%z".as_ptr(), &mut tm) }.is_null() {
        return None;
    }
    // timegm sets it to 0
    let east = tm.tm_gmtoff;
    Some(unsafe { libc::timegm(&mut tm) } - east)
}

/// The file that a PATH in a preset leads to, as mkinitcpio logs it (`realpath -qs`): `/boot//a.img` is `/boot/a.img`.
pub fn plain(path: &str) -> String {
    let mut parts: Vec<&str> = vec![];
    for part in path.split('/').filter(|p| !p.is_empty() && *p != ".") {
        if part == ".." {
            parts.pop();
        } else {
            parts.push(part);
        }
    }
    format!("/{}", parts.join("/"))
}

/// How mkinitcpio ended with an image.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ended {
    Well,
    Badly,
    /// pacman was killed: nobody wrote that down
    Unknown,
}

/// An image that mkinitcpio began to write, by pacman's log.
#[derive(Debug)]
struct Made {
    file: String,
    from: i64,
    to: i64,
    ended: Ended,
    /// it found no module to put into it, depmod had something to say about those in it, or something failed that was not said
    bare: bool,
    /// by the last transaction in the log
    now: bool,
}

/// The images that mkinitcpio made, by pacman's LOG, one after the other.
fn made(log: &str) -> Vec<Made> {
    let mut out: Vec<Made> = vec![];
    // the run it is at: the first of its images in OUT
    let mut run: Option<usize> = None;
    let (mut bare, mut last_transaction) = (false, 0);
    for line in log.lines() {
        let (Some(at), Some((_, said))) = (stamp(line), line.split_once("] [")) else { continue };
        let Some(said) = said.strip_prefix("ALPM-SCRIPTLET] ") else {
            if let Some(last) = run.take().and_then(|first| out[first..].last_mut()) {
                // The next hook says that this one has ended. Anything else: pacman was killed.
                last.to = if said.starts_with("ALPM] running '") { at } else { at.min(last.to + ON) };
            }
            if said == "ALPM] transaction started" {
                last_transaction = out.len();
            }
            continue;
        };
        if said.starts_with("==> Building image from preset: ") {
            // (the one before can have been written until now: a killed mkinitcpio says nothing of it, and the next preset has its turn)
            if let Some(last) = run.and_then(|first| out[first..].last_mut()) {
                last.to = at;
            }
            (run, bare) = (Some(out.len()), false);
        }
        bare |= said.contains("No modules were added to the image") || said.contains("depmod: ");
        let Some(first) = run else { continue };
        let file = said.strip_prefix("==> Creating ").and_then(|s| s.split_once(" image: '")?.1.strip_suffix('\''));
        if let Some(file) = file {
            out.push(Made { file: file.into(), from: at, to: at, ended: Ended::Unknown, bare, now: false });
        } else if let [.., last] = &mut out[first..] {
            let errors = said.contains("errors were encountered during the build");
            if said.contains(" image generation FAILED") {
                last.ended = Ended::Badly;
            } else if errors || said.starts_with("==> ") && said.ends_with(" image generation successful") {
                last.ended = Ended::Well;
            }
            last.to = at;
            // (one that was killed, as memory ran out, has no words of its own, and this comes after all of the run's images)
            out[first..].iter_mut().for_each(|m| m.bare |= errors);
        }
    }
    // Nothing comes after it: pacman was killed there as well.
    if let Some(last) = run.and_then(|first| out[first..].last_mut()) {
        last.to += ON;
    }
    out[last_transaction..].iter_mut().for_each(|m| m.now = true);
    out
}

/// The package of the kernel that was there last, by pacman's LOG: mkinitcpio has made an image for it. (Its preset says nothing. It
/// goes with the kernel, but for one that was changed, which is kept for every kernel there ever was.)
fn last_kernel(log: &str) -> Option<String> {
    let built = |l| Some(sh::base(str::split_once(l, "] ==> Building image from preset: ")?.1.rsplit_once(".preset: ")?.0));
    let changed = |l| str::split_once(l, "] [ALPM] ")?.1.split_once(" (")?.0.split_once(' ').map(|(_, name)| name);
    let kernels: HashSet<&str> = log.lines().filter_map(built).collect();
    log.lines().rev().filter_map(|l| built(l).or_else(|| changed(l))).find(|n| kernels.contains(n)).map(String::from)
}

/// The end of the file at PATH, `TAIL` at most.
fn tail(path: &str) -> String {
    let mut end = vec![];
    let _ = fs::File::open(path).and_then(|mut f| {
        let len = f.metadata()?.len();
        f.seek(SeekFrom::Start(len.saturating_sub(TAIL)))?;
        f.read_to_end(&mut end)
    });
    String::from_utf8_lossy(&end).into_owned()
}

/// The last start of the computer: when, in seconds since 1970, and the version of its kernel.
struct Start {
    at: i64,
    kernel: String,
}

impl Start {
    /// In a chroot (the rescue's shell) nobody knows: what runs is another system.
    fn last() -> Start {
        if !kernel_modules::running_system() {
            return Start { at: 0, kernel: String::new() };
        }
        Start { at: started(""), kernel: kernel_modules::release().to_string_lossy().into_owned() }
    }
}

/// When the computer was started, in seconds since 1970, by the /proc at ROOT. 0: that cannot be read.
pub fn started(root: &str) -> i64 {
    let stat = fs::read_to_string(at(root, "/proc/stat")).unwrap_or_default();
    stat.lines().find_map(|l| l.strip_prefix("btime ")?.parse().ok()).unwrap_or(0)
}

/// Whether the file system that /etc/fstab at ROOT names for /boot is mounted there, or it names none. Without it an update writes
/// into the folder below, and the next start finds the files from before on the partition. (Where fstab cannot be read, only what is
/// mounted counts.)
pub fn boot_is_there(root: &str) -> bool {
    boot::in_fstab(root, boot::BOOT) == Ok(false) || boot::fat::Real.mounted(root, &at(root, boot::BOOT)).is_some()
}

/// Everything an installed kernel at ROOT needs to start and that is not as it should be, by what pacman's LOG says of the images
/// too. What mkinitcpio said of the kernel that runs before its START is history: it has started with that. (Not with an image that is
/// not whole. The kernel has another one, and a person chose that in the boot menu.) Without a START it is another system than the one
/// that runs, at RUNNING: its presets are pieces of bash, and nothing in them runs here. THERE says of the path of an image in the
/// keeper's list whether it is the one that the list has: who asks knows whether it has to be read for that.
fn unmade(root: &str, running: &str, log: &str, start: Option<&Start>, there: &dyn Fn(&str) -> bool) -> Vec<Bad> {
    let mut out = vec![];
    let log = tail(log);
    let made = made(&log);
    let mkinitcpio = hook_runs(root, MAKER);
    let kernels = kernels(root);
    if kernels.is_empty() && mkinitcpio {
        let kernel = last_kernel(&log).unwrap_or_else(|| OURS.into());
        return vec![Bad { kernel, file: "/usr/lib/modules".into(), how: NO_KERNEL.into(), spare: false, before: false, now: false }];
    }
    let first = by_itself(root, running, &kernels.iter().map(|k| k.base.as_str()).collect::<Vec<_>>());
    let grub = Loader::of(root) == Loader::Grub;
    // (GRUB is told by itself what to start; and without keys here somebody else signs)
    let signed_only = sh::is_dir(&at(root, crate::sbctl::KEYS)) && boot::secure_boot(running);
    let line = if grub { grub_entry(root).0.join(" ") } else { boot::cmdline(root).unwrap_or_default() };
    let boot_is_there = boot_is_there(root);
    let (id, placed) = (boot::os_id(root).unwrap_or_default(), placed::read(root));
    for k in &kernels {
        // (one that mkinitcpio makes itself is another one each time, and an old line can name its place)
        let put_there = |uki: &str| placed.get(uki).filter(|_| boot::Preset::of(root, &id, &k.base).keeper);
        let second = first.is_some_and(|base| base != k.base);
        let mut bad = |file: &str, spare: bool, how: Cow<'static, str>| {
            let now = made.iter().rfind(|m| m.file == file).is_some_and(|m| m.now);
            out.push(Bad { kernel: k.package.clone(), file: file.into(), how, spare: second || spare, before: false, now });
        };
        let vmlinuz = boot::kernel(&k.version);
        let Ok(itself) = fs::read(at(root, &vmlinuz)) else {
            bad(&vmlinuz, false, "is missing".into());
            continue;
        };
        if !listed(root, k) {
            bad(&format!("/usr/lib/modules/{}/modules.dep", k.version), false, "doesn't list the kernel's modules".into());
        }
        if !mkinitcpio {
            continue;
        }
        let path = format!("{}/{}.preset", boot::PRESETS, k.base);
        let names = if start.is_none() {
            let p = boot::Preset::of(root, &id, &k.base);
            Some(vec![[p.copy, p.image, p.uki].map(Option::unwrap_or_default).join("\t")])
        } else if sh::exists(&at(root, &path)) {
            bash(VALUES, [&at(root, &path), &path], "")
        } else {
            let kept = fs::read_to_string(at(root, &format!("{path}.pacsave")));
            let text = kept.or_else(|_| boot::template(root, &k.base));
            text.ok().and_then(|t| bash(VALUES, ["/dev/stdin", &path], &t))
        };
        let Some(names) = names else {
            bad(&path, false, "can't be read".into());
            continue;
        };
        // The file in the column N of a LINE of what VALUES says. Where our image has no unified one beside it, that is made elsewhere
        // (`boot::Preset`).
        let file = |line: &str, n: usize| match line.split('\t').collect::<Vec<_>>()[..] {
            [_, image, ""] if n == 2 && !grub && plain(image) == boot::image(&k.base) => {
                boot::os_id(root).ok().map(|id| boot::main_uki(&id, &k.base))
            }
            ref files => files.get(n).filter(|f| f.starts_with('/')).map(|f| plain(f)),
        };
        // Those of all lines, each with whether it is spare: the first name is what starts by itself.
        let part = |n: usize| {
            let mut files: Vec<_> = names.iter().enumerate().filter_map(|(i, l)| Some((file(l, n)?, i > 0))).collect();
            files.sort();
            files.dedup_by(|b, a| a.0 == b.0);
            files
        };
        let mut parts = [part(0), part(1), part(2)];
        if !boot_is_there {
            let all = parts.concat().len();
            parts.iter_mut().for_each(|p| p.retain(|(file, _)| !file.starts_with("/boot/")));
            if parts.concat().len() < all {
                let why = boot::fstab(root).err();
                bad(boot::BOOT, false, why.map_or("isn't mounted".into(), |why| format!("might not be mounted: {why}").into()));
            }
        }
        let [copies, images, unified] = parts;
        // the kernel's copy, unless that is the package's own file or only the kernel's version
        let mut copied = None;
        for (file, spare) in copies.iter().filter(|c| !c.0.starts_with("/usr/")) {
            match fs::read(at(root, file)) {
                Err(_) => bad(file, *spare, "is missing".into()),
                Ok(copy) if !pe::same(&itself, &copy) => bad(file, *spare, "isn't the installed kernel".into()),
                Ok(_) => copied = fs::metadata(at(root, file)).ok().map(|m| m.mtime()),
            }
        }
        let started_with = |m: &Made| start.is_some_and(|s| m.from < s.at && k.version == s.kernel);
        // Whether mkinitcpio left IMAGE, whose date is TIME, unfinished, by the last time that it made it. One that it was killed in may
        // have come to its end, or be made by hand since; one that failed may be whole when the computer has started.
        let unfinished = |image: &str, time: i64| {
            let last = made.iter().rfind(|m| m.file == image && (m.from - 2..=m.to + 2).contains(&time));
            last.is_some_and(|m| match m.ended {
                Ended::Well => false,
                Ended::Badly if !started_with(m) => true,
                _ => !fs::read(at(root, image)).is_ok_and(|i| initramfs::whole(&i)),
            })
        };
        // What a start with FILE lacks, where mkinitcpio had errors as it made it; IMAGE reads the image that is in it now.
        let lacks = |file: &str, image: &dyn Fn() -> Option<Vec<u8>>| {
            made.iter().rfind(|m| m.file == file).filter(|m| m.bare && !started_with(m) && !k.modules.is_empty())?;
            initramfs::starts(root, &k.version, &line, &image()?).err()
        };
        for (image, spare) in &images {
            // Older than the package and than the kernel's copy, which is made just before the image: a rollback writes the copy
            // again without the image, and a clock that was put back leaves an image older than the package.
            let older = |m: &fs::Metadata| k.since.is_some_and(|s| m.mtime() < s) && copied.is_none_or(|c| m.mtime() < c);
            match fs::metadata(at(root, image)) {
                Err(_) => bad(image, *spare, "is missing".into()),
                Ok(m) if m.len() == 0 => bad(image, *spare, "is empty".into()),
                Ok(m) if older(&m) => bad(image, *spare, "is older than the installed kernel".into()),
                // (FAT keeps every other second)
                Ok(m) if unfinished(image, m.mtime()) => bad(image, *spare, "isn't finished".into()),
                Ok(_) => {
                    if let Some(why) = lacks(image, &|| fs::read(at(root, image)).ok()) {
                        bad(image, *spare, why.into());
                    }
                }
            }
        }
        // The list has it of an earlier start-up image. What is in it tells then: without the keeper mkinitcpio makes it by itself, and
        // the list stays as it was.
        let start_up_image = |uki: &str| pe::section(uki, ".initrd").ok().map(|image| own_disk::split(&image).to_vec());
        let older =
            |uki: &str| put_there(uki).is_some_and(|p| Some(p.start_up_image()) != placed::start_up_image(root, &k.base).as_deref());
        for (uki, spare) in &unified {
            let path = at(root, uki);
            // (what GRUB starts is the kernel's copy and the image)
            let spare = *spare || grub && first.is_some();
            match pe::section(&path, ".linux") {
                Err(_) if !sh::exists(&path) => bad(uki, spare, "is missing".into()),
                Err(_) => bad(uki, spare, "isn't a complete unified image".into()),
                Ok(_) if !pe::whole(&path) => bad(uki, spare, "isn't a complete unified image".into()),
                Ok(kernel) if !pe::same(&itself, &kernel) => bad(uki, spare, "isn't made from the installed kernel".into()),
                _ if signed_only && !pe::signed_file(&path) => bad(uki, spare, "isn't signed".into()),
                _ if older(uki) && start_up_image(&path) != fs::read(at(root, &boot::image(&k.base))).ok() => {
                    bad(uki, spare, "isn't made from the current startup image".into())
                }
                _ if !older(uki) && put_there(uki).is_some() && !there(uki) => {
                    bad(uki, spare, "isn't the one that labyrinth-boot-keeper put there".into())
                }
                _ => {
                    if let Some(why) = lacks(uki, &|| pe::section(&path, ".initrd").ok()) {
                        bad(uki, spare, why.into());
                    }
                }
            }
        }
    }
    if let Some(k) = kernels.iter().find(|k| !grub && first == Some(&k.base)) {
        let mut its: Vec<&mut Bad> = out.iter_mut().filter(|b| b.kernel == k.package).collect();
        let image = || {
            let id = boot::os_id(root).ok()?;
            let path = boot::main_uki(&id, &k.base);
            // (somebody's own preset can have the menu start another one)
            let named = boot::Preset::of(root, &id, &k.base).uki;
            let version = placed::still_starts(root, &path).filter(|_| named.is_none_or(|uki| plain(&uki) == path))?;
            Some(driver_fits(root, &version))
        };
        if its.iter().any(|b| !b.spare) && image() == Some(true) {
            its.iter_mut().for_each(|b| (b.spare, b.before) = (true, true));
        }
    }
    out
}

/// What the system at ROOT misses to start by itself, in words, before it starts next: it is not the one that runs, at RUNNING, and
/// pacman's LOG is not in it. What lies on a partition of its own that is not mounted there (a snapshot's /boot) is not looked at; and nothing is
/// when that is so of pacman's database, which says what kernels there are. An fstab that cannot be read is all there is to say: a start
/// needs it, and what lies on a partition of its own is not known.
pub fn misses(root: &str, running: &str, log: &str) -> Vec<String> {
    let fstab = match boot::fstab(root) {
        Ok(fstab) => fstab,
        Err(why) => return vec![format!("the system's {why}")],
    };
    let mounts = boot::fstab_fields(&fstab).filter_map(|f| Some(format!("{}/", f.get(1)?.trim_end_matches('/'))));
    let away: Vec<String> = mounts.filter(|m| m != "/" && boot::fat::Real.mounted(root, &at(root, m)).is_none()).collect();
    let elsewhere = |file: &str| away.iter().any(|m| format!("{file}/").starts_with(m.as_str()));
    if elsewhere(LOCAL) || packages_away(root) {
        return vec![];
    }
    let bad = unmade(root, running, log, None, &|_| true);
    bad.iter().filter(|b| !b.spare && !elsewhere(&b.file)).map(Bad::words).collect()
}

/// Whether the system at ROOT mounts pacman's database by a unit of the administrator's own, and it is not mounted there.
pub fn packages_away(root: &str) -> bool {
    crate::rollback::packages_unit(root).is_some_and(|dir| boot::fat::Real.mounted(root, &at(root, &dir)).is_none())
}

/// NAMES in words.
pub fn in_words(names: &[&str]) -> String {
    match names {
        [first, last] => format!("{first} and {last}"),
        [first @ .., last] if !first.is_empty() => format!("{}, and {last}", first.join(", ")),
        _ => names.concat(),
    }
}

/// How the computer starts while what is BAD is spare.
fn starts(bad: &[&Bad]) -> &'static str {
    match bad.iter().any(|b| b.before) {
        true => "Until that's fixed, your computer starts with the kernel from before the update.",
        false => "Your computer still starts normally.",
    }
}

/// The words for the desktop: BAD and HALF are what is wrong, LEFT the packages that `repair` has to install again besides, and AWAY the
/// partitions that this computer starts from and that are not mounted, or why that is not to be told.
fn note(bad: &[&Bad], half: &[String], left: &[String], away: &Result<Vec<&str>, String>, unsaved: Option<&str>) -> Value {
    let (away, unread) = (away.as_deref().unwrap_or_default(), away.as_ref().err());
    // (what is wrong with /boot is then that nobody knows)
    let known = |b: &&&Bad| !b.spare && !(unread.is_some() && b.file == boot::BOOT);
    let mut kernels: Vec<&str> = bad.iter().filter(known).map(|b| b.kernel.as_str()).collect();
    kernels.dedup();
    let half: Vec<&str> = half.iter().map(String::as_str).collect();
    let mut why = vec![];
    if bad.iter().any(|b| b.how == NO_KERNEL) {
        why.push("No kernel is installed.".into());
    } else if !kernels.is_empty() {
        let (s, are) = if kernels.len() == 1 { ("", "is") } else { ("s", "are") };
        let without = if unread.is_none() && bad.iter().any(|b| b.file == boot::BOOT) { ": /boot isn't mounted" } else { "" };
        why.push(format!("The kernel{s} {} {are} missing files that your computer needs to start{without}.", in_words(&kernels)));
    }
    if let Some(unread) = unread {
        why.push(format!(
            "{unread}, so your computer might not find /boot and the other partitions when it starts. {}.",
            boot::FSTAB_AGAIN
        ));
    }
    if !half.is_empty() {
        why.push(format!("An update stopped while it was installing {}.", in_words(&half)));
    }
    let (mut title, mut repair) = ("Your computer might not start again", command());
    let mild = why.is_empty() && left.is_empty();
    let gone = away
        .iter()
        .filter(|dir| !bad.iter().any(|b| b.file == **dir))
        .map(|dir| format!("The partition for {dir}, which your computer starts from, isn't mounted, so updates can't reach it."));
    if mild {
        title = "A startup partition isn't mounted";
        if !bad.is_empty() {
            let files: Vec<&str> = bad.iter().map(|b| b.file.as_str()).collect();
            title = "Some startup files aren't finished";
            why.push(format!("The update couldn't finish {}. {}", in_words(&files), starts(bad)));
        } else if away.is_empty() {
            title = "This update has no restore point";
            repair = snapshot::COMMAND.into();
        }
        why.extend(gone);
    } else {
        if why.is_empty() {
            title = "An update didn't finish";
            why.push("Some apps might be only partly updated.".into());
        }
        why.extend(gone);
        why.push("Don't restart, shut down, or hibernate until this is fixed.".into());
    }
    if let Some(reason) = unsaved {
        why.push(format!(
            "Couldn't make a restore point before your apps were last changed: {}. You can't go back to before that.",
            reason.trim_end_matches('.')
        ));
    }
    let mut note = json!({ "title": title, "text": why.join(" "), "command": repair, "packages": left });
    // (never there with another value: a reader that finds none takes every note for a serious one)
    if mild {
        note["may_restart"] = true.into();
    }
    note
}

/// What the note tells a person to run, as it is typed.
pub fn command() -> String {
    COMMAND.join(" ")
}

/// The note at PATH; null when there is none.
fn read(path: &str) -> Value {
    fs::read(path).ok().and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default()
}

/// The packages that the note at PATH names.
fn noted(path: &str) -> Vec<String> {
    read(path)["packages"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(String::from)).collect()
}

/// The packages at ROOT that have to be installed again: those that it has written down, and those in the note at PATH, which a full
/// disk does not keep from being there.
fn left(root: &str, path: &str) -> Vec<String> {
    in_order(noted(path).into_iter().chain(Unfinished::read(root).left).collect())
}

/// The title of the note at PATH, and its text with the command.
pub fn words(path: &str) -> Option<(String, String)> {
    let note = read(path);
    let part = |key: &str| note[key].as_str();
    Some((part("title")?.into(), format!("{} Run this in a terminal: {}", part("text")?, part("command")?)))
}

/// Whether the note at PATH is no reason against a restart, or there is none. One that cannot be read is.
pub fn may_restart(path: &str) -> bool {
    !sh::exists(path) || read(path)["may_restart"] == true
}

/// Where a rollback puts the note at PATH while the restart is awaited, and an undo gets it from. It is there, empty, when there
/// was no note: what is wrong with the system that was set aside is no reason against that restart.
pub fn put_away(path: &str) -> String {
    format!("{path}.before-rollback")
}

/// The note at PATH for the system at ROOT after a transaction with the packages TARGETS that ended so, and whether the computer can be
/// restarted; what is wrong is also said. (Without a PATH it is said only.)
///
/// What is spare is a matter of the update that did not finish it. After another one it is not named again, for a fallback image that
/// has no room will never be made. By hand it is said. But where the computer starts with the image from before, that is named as long as
/// it is so.
///
/// The packages of a transaction that was cut short stay in the note until a later one has had each of them: the hooks for them
/// have not run, and those of another update run for its own packages. One that changed nothing repaired nothing either.
pub fn look(root: &str, end: End, targets: &[String], path: Option<&str>) -> bool {
    // (what is on /boot was read whole at the start, and what this transaction put there when that was written; but a note can be about it)
    let to_the_end = end != End::Whole || path.is_some_and(sh::exists);
    look_with(root, end, targets, path, &|uki| !to_the_end || placed::is_there(root, uki))
}

/// The same, where THERE says whether an image is the one in the keeper's list (`unmade`).
pub fn look_with(root: &str, end: End, targets: &[String], path: Option<&str>, there: &dyn Fn(&str) -> bool) -> bool {
    let say = |line: &str| {
        // (the terminal can be gone: an undo has to go on then)
        let _ = writeln!(io::stdout(), "{line}");
    };
    if let Err(e) = tidy(root) {
        say(&format!("{}: {e}", at(root, ASIDE)));
    }
    let (mut bad, half) = (unmade(root, root, &at(root, LOG), Some(&Start::last()), there), half(root));
    let mut left = left(root, path.unwrap_or_default());
    match end {
        End::Whole | End::Repaired => left.retain(|n| !targets.contains(n)),
        End::Cut => left.extend_from_slice(targets),
        End::Unbegun => {}
    }
    let left = in_order(left);
    let away = boot::away(root);
    let well = bad.iter().all(|b| b.spare) && half.is_empty() && left.is_empty() && away.is_ok();
    // (of one that changed nothing the log has no line, and what is the last one's there is an earlier update's: only a note that is there
    // already goes on about it)
    let last = end != End::Unbegun || path.is_some_and(sh::exists);
    let of_now = |b: &Bad| !b.spare || b.before || (b.now && last) || targets.contains(&b.kernel);
    if let Some(path) = path {
        let bad: Vec<&Bad> = bad.iter().filter(|b| of_now(b) && !(b.spare && !b.before && end == End::Repaired)).collect();
        let unsaved = snapshot::failed(root);
        let text = format!("{}\n", note(&bad, &half, &left, &away, unsaved.as_deref()));
        let nothing = well && bad.is_empty() && away.as_ref().is_ok_and(Vec::is_empty) && unsaved.is_none();
        let done = if nothing { sh::rm_f(path) } else { sh::replace_file(path, text.as_bytes(), 0o644, None) };
        if let Err(e) = done {
            say(&format!("{path}: {e}"));
        }
    }
    let mut kept = Unfinished::read(root);
    kept.lost.retain(|n| left.contains(n));
    kept.left = left.iter().cloned().collect();
    if let Err(e) = kept.write(root) {
        say(&format!("{}: {e}", at(root, unfinished::FILE)));
    }
    if matches!(end, End::Whole | End::Cut) {
        bad.retain(of_now);
    }
    for b in &bad {
        say(&b.words());
    }
    // (in the rescue's shell the person is root, and run0 would run it on the stick)
    let command = COMMAND[usize::from(path.is_none())..].join(" ");
    match &away {
        Ok(away) => {
            for dir in away.iter().filter(|dir| !bad.iter().any(|b| b.file == **dir)) {
                say(&format!("{dir} isn't mounted, so updates can't reach it. To mount it: {command}"));
            }
        }
        Err(why) => {
            say(&format!("{why}, so your computer might not find /boot and the other partitions when it starts. {}.", boot::FSTAB_AGAIN))
        }
    }
    for name in &half {
        say(&format!("{name} is only partly installed"));
    }
    if !left.is_empty() {
        say(&format!("An update didn't finish. Packages that still need to be installed again: {}", left.len()));
    }
    // (labyrinth-kernel-modules has said a moment ago that the running kernel is not installed any more)
    let new = || sh::exists(&at(root, kernel_modules::REPLACED)) && known_kernels(root).iter().any(|k| targets.contains(k));
    let replaced = path.is_some() && matches!(end, End::Whole | End::Repaired) && new();
    if let Some(line) = last_line(&bad.iter().collect::<Vec<_>>(), well, replaced, &command) {
        say(&line);
    }
    well
}

/// The last thing that is said after a transaction: what to do now. BAD is what is wrong, all is WELL for a restart, the running kernel was
/// REPLACED, and COMMAND repairs.
fn last_line(bad: &[&Bad], well: bool, replaced: bool, command: &str) -> Option<String> {
    match bad.iter().any(|b| b.before) {
        _ if !well => Some(format!("Don't restart until this is fixed. To fix it: {command}")),
        true => Some(format!("{} To finish the update: {command}", starts(bad))),
        false if !bad.is_empty() => Some(starts(bad).into()),
        false => replaced.then(|| "Restart your computer to use the new kernel.".into()),
    }
}

/// What a repository says of its package NAME.
#[derive(Debug, Default, PartialEq)]
pub struct Offer {
    pub name: String,
    pub replaces: Vec<String>,
    /// what it cannot be installed beside, whatever version that has
    pub conflicts: Vec<String>,
}

/// What `repair` asks for and runs.
pub struct Around<'a> {
    /// the packages that the repositories have
    pub known: &'a dyn Fn() -> Vec<String>,
    /// what they say of these packages
    pub offers: &'a dyn Fn(&[&str]) -> Vec<Offer>,
    /// all packages that the update brings when it is asked for these too
    pub brings: &'a dyn Fn(&[&str]) -> Vec<String>,
    /// what is in these packages in the versions that the lists have; None when they cannot be had
    pub files: &'a dyn Fn(&[&str]) -> Option<Listed>,
    /// runs pacman (or `mount`) and gives its exit code; with false it takes no snapshot of its own
    pub run: &'a dyn Fn(&[&str], bool) -> i32,
    /// whether somebody stopped it (Ctrl+C): pacman ends with 0 then as well
    pub stopped: &'a dyn Fn() -> bool,
    /// asks whether to go on with new lists: pacman ends with 1 when it cannot go on and when a person says no
    pub again: &'a dyn Fn() -> bool,
    /// looks at the system once more, and says whether the computer can be restarted
    pub look: &'a dyn Fn(End, &[String]) -> bool,
    /// tells the person at the terminal
    pub say: &'a dyn Fn(&str),
}

/// Files and folders (those with a slash at the end), each with its package and without the first slash.
pub type Listed = Vec<(String, String)>;

/// What pacman's database lists for the package NAME in FOLDER.
fn listed_in((name, folder): &(String, PathBuf)) -> Listed {
    let files = files(folder);
    let files = files.lines().take_while(|l| *l != "%BACKUP%").filter(|f| f.contains('/'));
    files.map(|f| (name.clone(), f.to_string())).collect()
}

/// Of FILES those that pacman would find in its way at ROOT: they are there, and what is installed of that package does not list them. (A
/// folder is in its way where a person has put a link in its place.) As values for `--overwrite`, which takes patterns with a comma
/// between two; a folder that no installed package has is one pattern for all in it.
fn in_the_way(root: &str, files: &HashSet<(String, String)>) -> Vec<String> {
    let there = entries(root, LOCAL);
    let of: HashSet<&str> = files.iter().map(|f| &f.0[..]).collect();
    let own: HashSet<_> = there.iter().filter(|p| of.contains(&p.0[..])).flat_map(listed_in).collect();
    // (with the slash it would be what a link leads to)
    let is_file = |f: &str| fs::symlink_metadata(at(root, &format!("/{}", f.trim_end_matches('/')))).is_ok_and(|m| !m.is_dir());
    let mut paths: Vec<&str> = files.difference(&own).map(|f| &f.1[..]).filter(|f| is_file(f)).collect();
    if paths.is_empty() {
        return vec![];
    }
    let texts: Vec<String> = there.iter().map(|p| self::files(&p.1)).collect();
    let folders: HashSet<&str> = texts.iter().flat_map(|t| t.lines()).filter_map(|l| l.strip_suffix('/')).collect();
    let whole = |f: &str| {
        let mut above = f.match_indices('/').map(|(i, _)| &f[..i]).filter(|dir| dir.len() + 1 < f.len());
        above.find(|dir| !folders.contains(dir)).map(String::from)
    };
    let plain = |f: &str| f.replace(['\\', '*', '?', '[', ','], "?"); // (`?` stands for any one character)
    paths.sort_unstable();
    let mut patterns: Vec<String> = paths.into_iter().map(|f| whole(f).map_or_else(|| plain(f), |dir| plain(&dir) + "/*")).collect();
    patterns.dedup();
    // (the kernel takes no single argument of 128 KiB)
    let mut values: Vec<String> = vec![];
    for p in patterns {
        match values.last_mut().filter(|v| v.len() + p.len() < 100_000) {
            Some(value) => *value += &format!(",{p}"),
            None => values.push(p),
        }
    }
    values
}

/// What is said when pacman could fetch no lists of packages, APART being where the package database is when not in the system itself: no
/// snapshot has one of its own then, and the rollback refuses it.
fn no_lists(apart: Result<Option<String>, String>) -> String {
    let what = match apart {
        Ok(None) => format!("If pacman doesn't start at all: {} labyrinth-rollback last-update", sh::AS_ROOT),
        _ => "You can run the repair again once you're online, also from the rescue's shell on the Labyrinth stick.".to_string(),
    };
    format!("Couldn't get the package lists from pacman. {what}")
}

/// Finishes at ROOT what the note at PATH is about: the packages of a transaction that was cut short, the half unpacked ones and
/// the kernels that miss something are installed again. Its exit code: 0 when the computer can be restarted and the note is gone.
///
/// All of it in one transaction and with the lists that the cut one had: that is the same update once more. Its files are in
/// pacman's cache as a rule, and no other package can be in its way. New lists are for the case that this fails.
///
/// The half unpacked packages leave pacman's database before (`set_aside`), and so do those that a file `moved` to: pacman installs
/// them as new ones, over the files that are there. `--overwrite` is for those files, and for one that a package had given up
/// when the one that takes it had not come. It names them (`in_the_way`): for a package that the update brings and that was not cut
/// short, pacman says as always that a file of the person's own is in the way.
pub fn repair(root: &str, path: &str, a: &Around) -> i32 {
    let there = |uki: &str| placed::is_there(root, uki);
    let kernels = || unmade(root, root, &at(root, LOG), Some(&Start::last()), &there).into_iter().map(|b| b.kernel).collect::<Vec<_>>();
    // What an update made while /boot was not mounted lies in the folder below. The files on the partition are from before it, and can
    // look whole.
    let mut before = vec![];
    if !boot_is_there(root) {
        if let Err(why) = boot::fstab(root) {
            (a.say)(&format!("{why}, and nothing is mounted at /boot, so nothing was repaired. {}.", boot::FSTAB_AGAIN));
            return 1;
        }
        before = kernels();
        if (a.run)(&["mount", boot::BOOT], false) != 0 {
            if (a.stopped)() {
                return STOPPED;
            }
            (a.say)(
                "Couldn't mount /boot. Your computer starts from it, so nothing was repaired. If this keeps happening, use \
                 labyrinth-rescue on the USB stick: it repairs /boot or puts your computer back to how it was before the update.",
            );
            return 1;
        }
    }
    // (a kernel can be made whole without the EFI partition beside /boot)
    let (mut mounted, mut stays) = (false, false);
    let away = boot::away(root).unwrap_or_else(|why| {
        stays = true;
        (a.say)(&format!("{why}, so your computer might not start again, even after this repair. {}.", boot::FSTAB_AGAIN));
        vec![]
    });
    for dir in away.into_iter().filter(|dir| *dir != boot::BOOT) {
        if (a.run)(&["mount", dir], false) == 0 {
            mounted = true;
            continue;
        }
        if (a.stopped)() {
            return STOPPED;
        }
        stays = true;
        (a.say)(&format!("Couldn't mount {dir}. If this keeps happening, use labyrinth-rescue on the USB stick to repair it."));
    }
    // (left by a repair that was killed)
    if !on_the_database(root, &|| put_back(root, &[])) {
        eprintln!("{BUSY}");
        return 1;
    }
    let (half, moved, was) = (half(root), moved(root), installed(root));
    let all = in_order([left(root, path), half.clone(), moved.clone(), before, kernels()].concat());
    if all.is_empty() && (mounted || stays) {
        return i32::from(!(a.look)(End::Unbegun, &[]) || stays);
    }
    let (mut left, lost) = (all.clone(), Unfinished::read(root).lost);
    let unknown = !half.is_empty() && self::left(root, path).is_empty();
    // what the update takes away for another one
    let mut replaced = vec![];
    // The files of all of them, in each version that was asked for: with new lists one can have gone to another package meanwhile.
    let mut files: HashSet<(String, String)> = HashSet::new();
    // Some: pacman's exit code, and those of `left` that are in no repository. None: pacman gave no lists.
    let mut install = || {
        let known = (a.known)();
        if known.is_empty() {
            return None;
        }
        let (names, foreign): (Vec<_>, Vec<_>) = left.iter().cloned().partition(|n| known.contains(n));
        // Looked at anew: the first round may have brought some. (A whole one that is in no repository would not come back.)
        let again = [self::half(root), self::moved(root).into_iter().filter(|n| known.contains(n)).collect()].concat();
        on_the_database(root, &|| set_aside(root, &again));
        // One that was lost is named with those that are there. Else a package that needs it would bring it as a mere dependency, which
        // goes with that package one day: the kernel with a graphics driver. (The other way round it harms nobody: one that was a
        // dependency and is new to pacman now stays when nothing needs it any more.)
        let there = |n: &&str| was.iter().chain(&lost).any(|w| w == n);
        let (mut here, to_come): (Vec<_>, Vec<_>) = names.iter().map(|n| n.as_str()).partition(there);
        // One that was about to go: `-Su` replaces it, but not when it is asked for by its name. And one that was lost went for another
        // one when the two cannot be there together: only the end of pacman's log, which said so, was lost with the power.
        let offers = if names.is_empty() { vec![] } else { (a.offers)(&names.iter().map(String::as_str).collect::<Vec<_>>()) };
        let against = |o: &Offer, n: &String| o.replaces.contains(n) || o.conflicts.contains(n);
        let for_it = |n: &String, o: &Offer| match lost.contains(n) {
            true if o.name == *n => o.conflicts.iter().any(|c| names.contains(c) && !lost.contains(c)),
            // (two that were lost, each of which says it of the other one: pacman names them, and somebody has to choose)
            true => against(o, n) && !(lost.contains(&o.name) && offers.iter().any(|x| x.name == *n && against(x, &o.name))),
            false => to_come.contains(&o.name.as_str()) && o.replaces.contains(n),
        };
        replaced = left.iter().filter(|n| offers.iter().any(|o| for_it(n, o))).cloned().collect();
        here.retain(|n| !replaced.iter().any(|r| r == n));
        files.extend(entries(root, ASIDE).iter().flat_map(listed_in));
        // Without a note nobody knows what else came or was to come with the half unpacked ones.
        let more = if unknown { (a.brings)(&here) } else { vec![] };
        let coming = in_order([&names[..], &more[..]].concat());
        let coming: Vec<&str> = coming.iter().map(String::as_str).filter(|n| !replaced.iter().any(|r| r == n)).collect();
        if !coming.is_empty() {
            let Some(new) = (a.files)(&coming) else { return Some((1, foreign)) };
            files.extend(new);
        }
        let mut told = false;
        let mut run = |how: &str, names: &[&str]| {
            let over = in_the_way(root, &files);
            if !over.is_empty() && !std::mem::replace(&mut told, true) {
                let which = if unknown { "the packages that are being installed now" } else { "the unfinished update" };
                (a.say)(&format!("Files that are in the way of {which} will be overwritten, even if they're your own."));
            }
            let over: Vec<&str> = over.iter().flat_map(|o| ["--overwrite", o]).collect();
            // The newest snapshot from before an update stays the one from before this update: `labyrinth-rollback last-update` and
            // the boot menu go by it.
            (a.run)(&[&["pacman", how], &over[..], names].concat(), all.is_empty())
        };
        let code = run("-Su", &here);
        // What the update was still to bring. Not in the same breath: what another package needs comes with that by itself, and
        // pacman would take it for something that a person asked for.
        let there = installed(root);
        let to_come: Vec<&str> = to_come.into_iter().filter(|n| !there.iter().any(|t| t == n)).collect();
        if code != 0 || (a.stopped)() || to_come.is_empty() {
            return Some((code, foreign));
        }
        left.retain(|n| !here.contains(&n.as_str()));
        Some((run("-S", &to_come), foreign))
    };
    let mut ended = install();
    let failed = !(a.stopped)() && ended.as_ref().is_none_or(|(code, _)| *code != 0 && (a.again)());
    if failed {
        crate::first_components::let_go_of(&at(root, PACMAN_LOCK)); // pacman may have been killed
        if (a.run)(&["pacman", "-Sy"], true) == 0 && !(a.stopped)() {
            ended = install();
        }
    }
    if ended.is_none() && !(a.stopped)() {
        (a.say)(&no_lists(crate::rollback::packages_outside(root)));
    }
    let (code, foreign) = ended.unwrap_or((1, vec![]));
    // A half unpacked one that is in no repository stays out: pacman would refuse to install it.
    let out: Vec<String> = half.iter().filter(|n| foreign.contains(n)).cloned().collect();
    on_the_database(root, &|| put_back(root, &out));
    let (there, half) = (installed(root), self::half(root));
    // One that is gone was replaced: it was there before, or a package that has come now takes its place.
    let gone = |n: &String| !there.contains(n) && !half.contains(n) && (was.contains(n) || replaced.contains(n));
    // Of those in no repository: what a person has to install again, and what is not there at all. That is said once: nobody can
    // take it out of the note, for pacman does not know it.
    let (mine, absent): (Vec<_>, Vec<_>) = foreign.into_iter().filter(|n| !gone(n)).partition(|n| there.contains(n));
    let again = "from where you got it: pacman -U --overwrite '*' FILE";
    for name in &mine {
        (a.say)(&format!("{name} isn't in any repository. Install it again {again}"));
    }
    for name in &absent {
        (a.say)(&format!("{name} isn't installed, and it isn't in any repository. If you want it, install it again {again}"));
    }
    for (_, folder) in entries(root, ASIDE).into_iter().filter(|p| out.contains(&p.0)) {
        (a.say)(&format!("Or, if you don't want it anymore, delete {}", folder.display()));
    }
    if (a.stopped)() {
        return STOPPED;
    }
    // (pacman ends with 0 as well when somebody said no to one of them)
    let came = |n: &String| code == 0 && !mine.contains(n) && (gone(n) || there.contains(n) && !half.contains(n));
    // also when there was nothing to install, and so no hook that looks
    let done: Vec<String> = all.into_iter().filter(|n| absent.contains(n) || came(n)).collect();
    i32::from(!(a.look)(End::Repaired, &done) || code != 0 || stays)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::boot::initramfs::tests::cpio;
    use crate::boot::{test_build, test_installed, test_system, uki_preset};
    use crate::testutil::TempDir;
    use crate::unfinished::tests::in_subvolume;
    use std::time::{Duration, UNIX_EPOCH};

    const KERNEL: &str = "/boot/vmlinuz-linux-one";
    const IMAGE: &str = "/boot/initramfs-linux-one.img";
    const SPARE: &str = "/boot/initramfs-linux-one-fallback.img";
    const PRESET: &str = "/etc/mkinitcpio.d/linux-one.preset";
    /// as mkinitcpio writes it, with the fallback image turned on
    const TEXT: &str = "#ALL_config=\"/etc/mkinitcpio.conf\"\nALL_kver=\"/boot/vmlinuz-linux-one\"\n\n#PRESETS=('default')\n\
        PRESETS=('default' 'fallback')\n\ndefault_image=\"/boot/initramfs-linux-one.img\"\n#default_uki=\"/efi/EFI/Linux/arch.efi\"\n\
        fallback_image=/boot/initramfs-linux-one-fallback.img # big\nfallback_options='-S autodetect'\n";

    fn put(d: &TempDir, path: &str, text: &str) {
        let p = at(&d.p(""), path);
        fs::create_dir_all(p.rsplit_once('/').unwrap().0).unwrap();
        fs::write(p, text).unwrap();
    }

    fn dated(d: &TempDir, path: &str, time: u64) {
        let f = fs::File::options().write(true).open(at(&d.p(""), path)).unwrap();
        f.set_modified(UNIX_EPOCH + Duration::from_secs(time)).unwrap();
    }

    /// Kernel linux-one 7.3-1, installed at 1000, copied at 1010, its images made at 1020 and 1030.
    fn system() -> TempDir {
        let d = TempDir::new();
        let root = d.p("");
        test_system(&root, "labyrinth", &[("linux-one", "7.3-1")]);
        test_installed(&root, "linux-one", "7.3-1");
        put(&d, "/var/lib/pacman/local/ALPM_DB_VERSION", "9\n");
        put(&d, "/var/lib/pacman/local/linux-one-7.3-1/desc", "%NAME%\nlinux-one\n\n%INSTALLDATE%\n1000\n\n%SIZE%\n1\n\n");
        put(&d, "/var/lib/pacman/local/linux-one-headers-7.3-1/desc", "%INSTALLDATE%\n5000\n\n");
        put(&d, "/var/lib/pacman/local/linux-one-headers-7.3-1/files", "%FILES%\nusr/lib/modules/7.3-1/build/vmlinux\n\n");
        put(&d, &format!("{}/{MAKER}", HOOKS[0]), "[Trigger]\n");
        put(
            &d,
            boot::TEMPLATE,
            "ALL_kver=\"/boot/vmlinuz-%PKGBASE%\"\nPRESETS=('default')\ndefault_image=\"/boot/initramfs-%PKGBASE%.img\"\n",
        );
        put(&d, PRESET, TEXT);
        copy(&d, KERNEL, "7.3-1");
        for file in [IMAGE, SPARE] {
            put(&d, file, "an image");
        }
        for (file, time) in [(KERNEL, 1010), (IMAGE, 1020), (SPARE, 1030)] {
            dated(&d, file, time);
        }
        d
    }

    /// A copy of the kernel VERSION at PATH.
    fn copy(d: &TempDir, path: &str, version: &str) {
        put(d, path, "");
        fs::write(at(&d.p(""), path), boot::test_kernel(version)).unwrap();
    }

    fn remove(d: &TempDir, path: &str) {
        let p = at(&d.p(""), path);
        fs::remove_file(&p).or_else(|_| fs::remove_dir_all(&p)).unwrap();
    }

    fn bad(d: &TempDir) -> Vec<String> {
        started(d, 0, "")
    }

    /// The same when the computer was last started AT that second, with the kernel of that VERSION.
    fn started(d: &TempDir, at: i64, version: &str) -> Vec<String> {
        all_bad(d, at, version).iter().map(|b| format!("{} {} {}", b.kernel, b.file, b.how)).collect()
    }

    fn all_bad(d: &TempDir, at: i64, version: &str) -> Vec<Bad> {
        let there = |uki: &str| placed::is_there(&d.p(""), uki);
        unmade(&d.p(""), &d.p(""), &d.p(&LOG[1..]), Some(&Start { at, kernel: version.into() }), &there)
    }

    /// The files that are spare among what is bad.
    fn spare(d: &TempDir) -> Vec<String> {
        all_bad(d, 0, "").into_iter().filter(|b| b.spare).map(|b| b.file).collect()
    }

    /// what `bad` says when the preset is TEXT
    fn with_preset(text: &str) -> Vec<String> {
        let d = system();
        put(&d, PRESET, text);
        bad(&d)
    }

    #[test]
    fn a_kernel_needs_all_that_its_preset_names() {
        assert!(bad(&system()).is_empty());
        for f in [KERNEL, IMAGE, SPARE] {
            let d = system();
            remove(&d, f);
            assert_eq!(bad(&d), [format!("linux-one {f} is missing")]);
        }
        let d = system();
        put(&d, IMAGE, "");
        put(&d, KERNEL, "kernel 7.2-9");
        assert_eq!(bad(&d), [format!("linux-one {KERNEL} isn't the installed kernel"), format!("linux-one {IMAGE} is empty")]);
        // cut short on a full disk
        put(&d, IMAGE, "an image");
        put(&d, KERNEL, "kernel");
        assert_eq!(bad(&d), [format!("linux-one {KERNEL} isn't the installed kernel")]);
    }

    #[test]
    fn bash_reads_the_preset() {
        let gone = |f: &str| format!("linux-one {f} is missing");
        // over more lines, added to, made of others
        let more = "ALL_kver=/boot/vmlinuz-linux-one\nPRESETS=(\n  'default' # mine\n)\nPRESETS+=(spare)\nin=/boot\n\
            default_image=\"$in/none.img\"\n[ -z $in ] || spare_uki=${in}/none.efi\nspare_kver=/boot/other\necho /boot/said";
        assert_eq!(with_preset(more), [gone("/boot/other"), gone("/boot/none.img"), gone("/boot/none.efi")]);
        // the package's own file, or the version alone: no copy
        for kver in ["/usr/lib/modules/7.3-1/vmlinuz", "7.3-1"] {
            let d = system();
            put(&d, PRESET, &format!("ALL_kver={kver}\nPRESETS=('default')\ndefault_image={IMAGE}\n"));
            assert!(bad(&d).is_empty(), "{kver}");
            // whose date is the package's build, so it says nothing of the image
            dated(&d, "/usr/lib/modules/7.3-1/vmlinuz", 500);
            dated(&d, IMAGE, 900);
            assert_eq!(bad(&d), [format!("linux-one {IMAGE} is older than the installed kernel")], "{kver}");
        }
        // emptied: nothing is made of it
        assert!(with_preset("").is_empty());
        // mkinitcpio's older word for the unified image, which counts without the newer one only
        let older = format!("ALL_kver={KERNEL}\nPRESETS=(a b)\na_efi_image=/boot/a.efi\nb_efi_image=/boot/b.efi\nb_uki=\n");
        assert_eq!(with_preset(&older), [gone("/boot/a.efi")]);
        // one file for all kernels, which goes by its own name
        let d = system();
        put(
            &d,
            "/etc/mkinitcpio.d/all",
            "b=${BASH_SOURCE[0]##*/}\nb=${b%.preset}\nPRESETS=(a)\na_kver=/boot/vmlinuz-$b\na_image=/boot/$b.img\n",
        );
        remove(&d, PRESET);
        std::os::unix::fs::symlink("all", at(&d.p(""), PRESET)).unwrap();
        assert_eq!(bad(&d), [gone("/boot/linux-one.img")]);
        // one that goes by the name that mkinitcpio has for it
        let own = "ALL_kver=/boot/vmlinuz-$(basename \"$preset\" .preset)\nPRESETS=(a)\na_image=/boot/a.img\n";
        assert_eq!(with_preset(own), [gone("/boot/a.img")]);
        // it skips a name without a kernel
        let skips = format!("PRESETS=(b a)\nb_image=/boot/b.img\na_kver={KERNEL}\na_image=/boot/a.img\n");
        assert_eq!(with_preset(&skips), [gone("/boot/a.img")]);
        // one that never ends: pacman, its lock and the hold do not wait for it without end
        let begun = std::time::Instant::now();
        assert_eq!(with_preset("sleep 60"), [format!("linux-one {PRESET} can't be read")]);
        assert!(begun.elapsed().as_secs() < 40);
        // mkinitcpio stops at it
        assert_eq!(with_preset("PRESETS=('default'\n"), [format!("linux-one {PRESET} can't be read")]);
        assert_eq!(["/boot//a.img", "/boot/./x/../a.img", "/../boot/a.img/"].map(plain), ["/boot/a.img"; 3]);
    }

    #[test]
    fn a_kernel_whose_preset_the_update_took_away_needs_them_too() {
        let d = system();
        for f in [KERNEL, IMAGE, SPARE] {
            remove(&d, f);
        }
        // kept, because it was changed
        fs::rename(at(&d.p(""), PRESET), at(&d.p(""), &format!("{PRESET}.pacsave"))).unwrap();
        assert_eq!(bad(&d).len(), 3);
        remove(&d, &format!("{PRESET}.pacsave"));
        assert_eq!(bad(&d), [format!("linux-one {KERNEL} is missing"), format!("linux-one {IMAGE} is missing")]);
    }

    #[test]
    fn the_kernels_are_those_that_pacman_knows() {
        // left behind by Arch's kernel-modules-hook, another one's build, and one without a pkgbase
        let d = system();
        test_system(&d.p(""), "labyrinth", &[("linux-one", "7.2-9"), ("linux-mine", "7.3-1-mine")]);
        dated(&d, IMAGE, 1020);
        put(&d, "/var/lib/pacman/local/linux-odd-7-1/desc", "%INSTALLDATE%\n1000\n");
        put(&d, "/var/lib/pacman/local/linux-odd-7-1/files", "%FILES%\nusr/lib/modules/7-odd/vmlinuz\n");
        assert_eq!(bad(&d), Vec::<String>::new());
        // the package has another name than the files
        fs::rename(d.p("var/lib/pacman/local/linux-one-7.3-1"), d.p("var/lib/pacman/local/linux-one-bin-7.3-1")).unwrap();
        remove(&d, IMAGE);
        assert_eq!(bad(&d), [format!("linux-one-bin {IMAGE} is missing")]);
        // one package with two kernels, and one whose pkgbase cannot be read
        let d = system();
        let of = |v: &str| ["pkgbase", "vmlinuz"].map(|f| format!("usr/lib/modules/{v}/{f}\n")).concat();
        put(&d, "/var/lib/pacman/local/linux-one-7.3-1/files", &format!("%FILES%\n{}{}\n", of("7.3-1"), of("7.4-1")));
        assert_eq!(bad(&d), ["linux-one /usr/lib/modules/7.4-1/vmlinuz is missing"]);
        let d = system();
        remove(&d, "/usr/lib/modules/7.3-1/pkgbase");
        assert_eq!(bad(&d), Vec::<String>::new());
        fs::rename(d.p("var/lib/pacman/local/linux-one-7.3-1"), d.p("var/lib/pacman/local/linux-one-bin-7.3-1")).unwrap();
        // killed while it took the old kernel away
        remove(&d, "/usr/lib/modules/7.3-1/vmlinuz");
        assert_eq!(bad(&d), ["linux-one-bin /usr/lib/modules/7.3-1/vmlinuz is missing"]);
    }

    #[test]
    fn a_kernel_signed_in_its_place_is_the_kernel() {
        let d = system();
        let kernel = pe::tests::stub();
        put(&d, "/usr/lib/modules/7.3-1/vmlinuz", "");
        fs::write(d.p("usr/lib/modules/7.3-1/vmlinuz"), &kernel).unwrap();
        let copy = |bytes: &[u8]| {
            fs::write(at(&d.p(""), KERNEL), bytes).unwrap();
            dated(&d, KERNEL, 1010);
            bad(&d)
        };
        assert_eq!(copy(&kernel), Vec::<String>::new());
        let mut signed = kernel.clone();
        pe::tests::sign(&mut signed);
        assert!(signed.len() > kernel.len() && signed[..kernel.len()] != kernel);
        assert_eq!(copy(&signed), Vec::<String>::new());
        let other = [format!("linux-one {KERNEL} isn't the installed kernel")];
        let mut changed = signed.clone();
        changed[kernel.len() - 1] ^= 1;
        assert_eq!(copy(&changed), other);
        assert_eq!(copy(&signed[..kernel.len() - 1]), other);
        // as long as the kernel, so nothing was added
        assert_eq!(copy(&signed[..kernel.len()]), other);
        // the package's own file, signed after it was copied
        fs::write(d.p("usr/lib/modules/7.3-1/vmlinuz"), &signed).unwrap();
        assert_eq!(copy(&kernel), Vec::<String>::new());
        assert_eq!(copy(&changed[..kernel.len()]), other);
        assert_eq!(copy(&signed), Vec::<String>::new());
        for cut in [0, 100, kernel.len() - 9] {
            assert_eq!(copy(&kernel[..cut]), other, "{cut}");
        }
    }

    #[test]
    fn another_builder_is_not_judged() {
        // a hook of the same name in /etc is there in place of mkinitcpio's (a link to /dev/null: nothing is made)
        let d = system();
        for f in [KERNEL, IMAGE] {
            remove(&d, f);
        }
        let own = d.p("etc/pacman.d/hooks");
        fs::create_dir_all(&own).unwrap();
        std::os::unix::fs::symlink("/dev/null", format!("{own}/{MAKER}")).unwrap();
        assert!(bad(&d).is_empty() && !hook_runs(&d.p(""), MAKER));
        fs::remove_file(format!("{own}/{MAKER}")).unwrap();
        assert!(bad(&d).len() == 2 && hook_runs(&d.p(""), MAKER));
        remove(&d, &format!("{}/{MAKER}", HOOKS[0]));
        assert!(bad(&d).is_empty() && !hook_runs(&d.p(""), MAKER));
        // the package itself is
        remove(&d, "/usr/lib/modules/7.3-1/vmlinuz");
        assert_eq!(bad(&d), ["linux-one /usr/lib/modules/7.3-1/vmlinuz is missing"]);
    }

    #[test]
    fn an_image_older_than_its_kernel_is_not_its_image() {
        let old = "is older than the installed kernel";
        let d = system();
        dated(&d, IMAGE, 990);
        assert_eq!(bad(&d), [format!("linux-one {IMAGE} {old}")]);
        // a rollback writes the copy again and leaves the image inside the system
        for time in [1000, 1001] {
            dated(&d, IMAGE, time);
            assert_eq!(bad(&d), Vec::<String>::new());
        }
        // the clock was an hour ahead when the kernel came in, and was put right before the images were made
        put(&d, "/var/lib/pacman/local/linux-one-7.3-1/desc", "%INSTALLDATE%\n4600\n");
        for (f, time) in [(KERNEL, 1010), (IMAGE, 1020), (SPARE, 1030)] {
            dated(&d, f, time);
        }
        assert_eq!(bad(&d), Vec::<String>::new());
        dated(&d, SPARE, 1010);
        assert_eq!(bad(&d), Vec::<String>::new());
        dated(&d, SPARE, 1000);
        assert_eq!(bad(&d), [format!("linux-one {SPARE} {old}")]);
    }

    /// pacman's log of the hook that makes the images: LINES of mkinitcpio's, each with its second after 1970-01-01T00:17:00, and
    /// when the NEXT hook runs.
    fn logged(lines: &[(i64, &str)], next: Option<i64>) -> String {
        let line = |s: i64, said: String| format!("[1970-01-01T02:{:02}:{:02}+0200] {said}\n", 17 + s / 60, s % 60);
        let hook = |s: i64, name: &str| line(s, format!("[ALPM] running '{name}.hook'..."));
        let said: String = lines.iter().map(|(s, l)| line(*s, format!("[ALPM-SCRIPTLET] {l}"))).collect();
        format!("half a line\n{}{said}{}", hook(0, "90-mkinitcpio-install"), next.map_or(String::new(), |s| hook(s, "zz-sbctl")))
    }

    const FROM: &str = "==> Building image from preset: /etc/mkinitcpio.d/linux-one.preset: 'default'";
    const SECOND: &str = "==> Building image from preset: /etc/mkinitcpio.d/linux-one.preset: 'fallback'";
    const TO: &str = "==> Creating zstd-compressed initcpio image: '/boot/initramfs-linux-one.img'";
    const TO_SPARE: &str = "==> Creating zstd-compressed initcpio image: '/boot/initramfs-linux-one-fallback.img'";
    const EARLY: &str = "  -> Early uncompressed CPIO image generation successful";
    const DONE: &str = "==> Initcpio image generation successful";
    const FULL: &str = "==> ERROR: Initcpio image generation FAILED: 'zstd' reported an error";
    const ERRORS: &str = "==> WARNING: errors were encountered during the build. The image may not be complete.";
    const UKI: &str = "==> Creating unified kernel image: '/boot/EFI/Linux/one.efi'";

    fn unfinished(file: &str) -> [String; 1] {
        [format!("linux-one {file} isn't finished")]
    }

    #[test]
    fn an_image_that_mkinitcpio_did_not_finish_is_not_one() {
        // the image is from second 0 of the log, the spare one from second 10
        let says = |lines: &[(i64, &str)]| {
            let d = system();
            put(&d, LOG, &logged(lines, Some(59)));
            bad(&d)
        };
        let well: [String; 0] = [];
        assert_eq!(says(&[(0, FROM), (0, TO), (0, EARLY), (0, DONE)]), well);
        assert_eq!(says(&[(0, FROM), (0, TO), (0, EARLY)]), unfinished(IMAGE));
        assert_eq!(says(&[(0, FROM), (0, TO), (0, FULL)]), unfinished(IMAGE));
        // with a warning, which some computers get each time
        assert_eq!(says(&[(0, FROM), (0, "==> ERROR: module not found: 'nvidia_drm'"), (0, TO), (0, EARLY), (0, ERRORS)]), well);
        // (its date is from the end of the writing)
        assert_eq!(says(&[(0, FROM), (0, TO), (0, DONE), (1, SECOND), (1, TO_SPARE), (10, FULL)]), unfinished(SPARE));
        // what mkinitcpio does with it afterwards says nothing of it
        let failed = "==> ERROR: Unified kernel image generation FAILED";
        assert_eq!(says(&[(0, FROM), (0, TO), (0, DONE), (0, UKI), (0, failed)]), well);
        assert_eq!(
            says(&[(0, FROM), (0, TO), (0, FULL), (0, UKI), (0, "==> Unified kernel image generation successful")]),
            unfinished(IMAGE)
        );
        // what comes after it is another hook's
        let d = system();
        let others = "[1970-01-01T00:17:00+0000] [ALPM-SCRIPTLET] ==> Another image generation successful\n";
        put(&d, LOG, &(logged(&[(0, FROM), (0, TO)], Some(0)) + others));
        assert_eq!(bad(&d), unfinished(IMAGE));
        // the last try counts, and each file for itself
        assert_eq!(says(&[(0, FROM), (0, TO), (0, FULL), (0, FROM), (0, TO), (0, DONE)]), well);
        assert_eq!(says(&[(0, FROM), (0, TO), (0, DONE), (0, FROM), (0, TO), (0, FULL)]), unfinished(IMAGE));
        assert_eq!(says(&[(0, FROM), (0, TO), (0, DONE), (10, SECOND), (10, TO_SPARE), (10, FULL)]), unfinished(SPARE));
        // cut short in the middle of the first, and the second was made
        assert_eq!(says(&[(0, FROM), (0, TO), (10, SECOND), (10, TO_SPARE), (10, DONE)]), unfinished(IMAGE));
        // (also when what wrote it was killed a while after the last line about it)
        let lines = [(0, FROM), (0, TO), (30, SECOND), (30, TO_SPARE), (30, DONE)];
        let d = system();
        for (time, is_bad) in [(1025, true), (1050, true), (1053, false)] {
            put(&d, LOG, &logged(&lines, Some(59)));
            dated(&d, IMAGE, time);
            assert_eq!(bad(&d) == unfinished(IMAGE), is_bad, "{time}: {:?}", bad(&d));
        }
        // a later run that did not touch it, or stopped before it wrote anything, changes nothing about it
        assert_eq!(says(&[(0, FROM), (0, TO), (0, FULL), (40, FROM), (40, TO), (41, FULL)]), unfinished(IMAGE));
        let nothing = "==> ERROR: Invalid config: No hooks found";
        assert_eq!(says(&[(0, FROM), (0, TO), (0, FULL), (40, FROM), (41, nothing)]), unfinished(IMAGE));
        assert_eq!(says(&[(0, FROM), (0, TO), (0, DONE), (40, FROM), (41, nothing)]), well);
        // however the preset writes its path
        let d = system();
        put(&d, PRESET, &TEXT.replace("=\"/boot/initramfs", "=\"/boot//initramfs"));
        put(&d, LOG, &logged(&[(0, FROM), (0, TO), (0, FULL)], Some(59)));
        assert_eq!(bad(&d), unfinished(IMAGE));
        // nor does an image that is not there any more
        assert_eq!(says(&[(40, FROM), (40, TO), (41, FULL)]), well);
    }

    #[test]
    fn an_image_made_again_since_or_started_with_is_well() {
        let d = system();
        put(&d, LOG, &logged(&[(0, FROM), (0, TO)], Some(2)));
        for (time, is_bad) in [(1020, true), (1022, true), (1024, true), (1025, false)] {
            dated(&d, IMAGE, time);
            assert_eq!(bad(&d) == unfinished(IMAGE), is_bad, "{time}: {:?}", bad(&d));
        }
        // (a file system can have dated it up to two seconds before)
        for (from, is_bad) in [(2, true), (3, false)] {
            put(&d, LOG, &logged(&[(from, FROM), (from, TO)], Some(9)));
            dated(&d, IMAGE, 1020);
            assert_eq!(bad(&d) == unfinished(IMAGE), is_bad, "{from}: {:?}", bad(&d));
        }
        // pacman was killed as well, and mkinitcpio went on for a while: until somebody runs pacman again
        let next = |time: &str| format!("[1970-01-01T{time}+0000] [PACMAN] Running 'pacman -Syu'\n");
        let begun = "[1970-01-01T03:00:00+0000] [ALPM] transaction started\n".to_string();
        for (then, log, last) in [
            (0, String::new(), 1322),
            (0, next("00:20:00"), 1202),
            (0, next("03:00:00"), 1322),
            (0, begun, 1322),
            (100, String::new(), 1422),
            (100, next("03:00:00"), 1422),
        ] {
            put(&d, LOG, &(logged(&[(0, FROM), (0, TO), (then, EARLY)], None) + &log));
            for (time, is_bad) in [(1020, true), (last, true), (last + 1, false)] {
                dated(&d, IMAGE, time);
                assert_eq!(bad(&d) == unfinished(IMAGE), is_bad, "{time}: {:?}", bad(&d));
            }
        }
        // one that was finished is, whatever happened then, and a later run without an image changes nothing
        dated(&d, IMAGE, 1050);
        let nothing = logged(&[(40, FROM), (41, "==> ERROR: Invalid config: No hooks found")], Some(59));
        for log in [
            logged(&[(0, FROM), (0, TO), (0, ERRORS)], None),
            logged(&[(0, FROM), (0, TO), (0, ERRORS)], None) + &next("00:20:00"),
            logged(&[(0, FROM), (0, TO)], None) + &next("00:17:05") + &nothing,
        ] {
            put(&d, LOG, &log);
            assert!(bad(&d).is_empty(), "{log}");
        }
        put(&d, LOG, &logged(&[(0, FROM), (0, TO)], None));
        // it came to its end after pacman's, or was made by hand since: it is whole
        fs::write(at(&d.p(""), IMAGE), good_image("7.3-1")).unwrap();
        dated(&d, IMAGE, 1020);
        assert!(bad(&d).is_empty());
        // the computer has started with it since; not when it started with another kernel
        put(&d, LOG, &logged(&[(0, FROM), (0, TO), (0, FULL)], None));
        assert_eq!(started(&d, 1020, "7.3-1"), unfinished(IMAGE));
        assert!(started(&d, 1021, "7.3-1").is_empty());
        assert_eq!(started(&d, 1021, "6.18-1"), unfinished(IMAGE));
        // with the same kernel's other image: this one is cut short
        for log in [logged(&[(0, FROM), (0, TO), (0, FULL)], None), logged(&[(0, FROM), (0, TO)], None)] {
            put(&d, LOG, &log);
            put(&d, IMAGE, "an image");
            dated(&d, IMAGE, 1020);
            assert_eq!(started(&d, 1021, "7.3-1"), unfinished(IMAGE), "{log}");
        }
        // and nothing was killed when all is said
        put(&d, LOG, &logged(&[(0, FROM), (0, TO), (0, DONE)], None));
        assert!(bad(&d).is_empty());
    }

    #[test]
    fn mkinitcpio_still_says_it_so() {
        // Where it is installed: a new version's words are seen here first.
        let Ok(program) = fs::read_to_string("/usr/bin/mkinitcpio") else { return };
        for words in [
            "msg \"Building image from preset: $preset: '$p'\"",
            "msg \"Creating %s-compressed initcpio image: '%s'\"",
            "msg \"Creating uncompressed initcpio image: '%s'\"",
            "msg \"Creating unified kernel image: '%s'\"",
            "msg \"Initcpio image generation successful\"",
            "\"Initcpio image generation FAILED: ",
            "\"errors were encountered during the build.",
            "Deprecated option '%s' found. Update '%s' to use '%s' instead.\" \"${p}_efi_image\"",
        ] {
            assert!(program.contains(words), "{words}");
        }
        assert!(fs::read_to_string("/usr/lib/initcpio/functions").unwrap().contains("warning \"No modules were added to the image."));
        // who speaks there, by its name (update_end's `made`)
        assert!(fs::read_to_string("/usr/lib/initcpio/functions").unwrap().contains("\n    depmod -b \"$BUILDROOT\" \"$KERNELVERSION\"\n"));
        assert!(fs::metadata(format!("{}/{MAKER}", HOOKS[0])).is_ok());
    }

    /// The kernel's package lists these modules too, and depmod wrote LIST and came to its end or not.
    fn with_modules(d: &TempDir, modules: &str, list: &str, ended: bool) {
        modules_of(d, "linux-one", "7.3-1", modules, list, ended);
    }
    fn modules_of(d: &TempDir, base: &str, version: &str, modules: &str, list: &str, ended: bool) {
        let folder = format!("/usr/lib/modules/{version}");
        put(d, &format!("{LOCAL}/{base}-{version}/files"), &{
            let own = ["", "pkgbase", "vmlinuz"].map(|f| format!("{}/{f}\n", &folder[1..])).concat();
            let all: String = modules.split_whitespace().map(|m| format!("{}/kernel/{m}\n", &folder[1..])).collect();
            format!("%FILES%\n{own}{all}\n")
        });
        for m in modules.split_whitespace() {
            put(d, &format!("{folder}/kernel/{m}"), "");
        }
        put(d, &format!("{folder}/modules.dep"), list);
        let last = format!("{folder}/modules.devname");
        if ended {
            put(d, &last, "");
        } else if sh::exists(&at(&d.p(""), &last)) {
            remove(d, &last);
        }
    }

    #[test]
    fn a_kernel_whose_modules_nobody_finds_does_not_start() {
        let d = system();
        let (two, list) =
            ("a/nvme-core.ko.zst b/ext4.ko.zst", "kernel/a/nvme-core.ko.zst:\nkernel/b/ext4.ko.zst: kernel/a/nvme-core.ko.zst\n");
        let not = ["linux-one /usr/lib/modules/7.3-1/modules.dep doesn't list the kernel's modules"];
        with_modules(&d, two, list, true);
        assert!(bad(&d).is_empty());
        // depmod was stopped by a full disk in its first file, or after it
        with_modules(&d, two, &list[..40], true);
        assert_eq!(bad(&d), not);
        assert_eq!(["7.3-1", "7.4-1"].map(|v| all_listed(&d.p(""), v)), [false, true], "nothing is known of the other");
        with_modules(&d, two, list, false);
        assert_eq!((bad(&d), spare(&d)), (names(&not), vec![]));
        // it never ran
        remove(&d, "/usr/lib/modules/7.3-1/modules.dep");
        assert_eq!(bad(&d), not);
        // another package has a newer one of the same name
        with_modules(&d, two, "updates/dkms/nvme_core.ko:\nkernel/b/ext4.ko.zst:\n", true);
        assert!(bad(&d).is_empty());
        // NoExtract keeps one away
        with_modules(&d, two, "kernel/b/ext4.ko.zst:\n", true);
        assert_eq!(bad(&d), not);
        remove(&d, "/usr/lib/modules/7.3-1/kernel/a/nvme-core.ko.zst");
        assert!(bad(&d).is_empty());
        // another builder needs them as well
        remove(&d, &format!("{}/{MAKER}", HOOKS[0]));
        with_modules(&d, two, "", true);
        assert_eq!(bad(&d), not);
    }

    /// An image with a module of the kernel VERSION, and with the lists by which modprobe finds it.
    fn good_image(version: &str) -> Vec<u8> {
        let files = ["modules.dep.bin", "modules.alias.bin", "modules.softdep", "kernel/nvme.ko"];
        let files = files.map(|f| format!("usr/lib/modules/{version}/{f}"));
        cpio(&[&[("init", &b""[..])][..], &files.each_ref().map(|f| (f.as_str(), &b""[..]))].concat())
    }

    #[test]
    fn an_image_made_without_any_module_does_not_start() {
        let d = system();
        let (none, some) = (cpio(&[("init", b"")]), good_image("7.3-1"));
        let is = |image: &[u8], time| {
            fs::write(at(&d.p(""), IMAGE), image).unwrap();
            dated(&d, IMAGE, time);
        };
        let bare = "==> WARNING: No modules were added to the image. This is probably not what you want.";
        with_modules(&d, "nvme.ko", "kernel/nvme.ko:\n", true);
        put(&d, LOG, &logged(&[(0, FROM), (0, bare), (0, TO), (0, DONE), (5, SECOND), (5, TO_SPARE), (6, DONE)], Some(59)));
        is(&none, 1020);
        let cannot = [format!("linux-one {IMAGE} lacks the modules of 7.3-1")];
        assert_eq!(bad(&d), cannot);
        // another system
        assert_eq!(misses(&d.p(""), "/none", &at(&d.p(""), LOG)), [format!("linux-one: {IMAGE} lacks the modules of 7.3-1")]);
        // made again by hand, whenever that was
        is(&some, 1020);
        assert!(bad(&d).is_empty());
        // the computer has started with it
        is(&none, 1020);
        assert!(started(&d, 1021, "7.3-1").is_empty() && started(&d, 1021, "6.18-1").len() == 1);
        // it was made twice, and what was said of it the last time counts
        for (words, how) in [([(0, bare), (5, "")], &[][..]), ([(0, ""), (5, bare)], &cannot)] {
            let run = |(at, words)| [(at, FROM), (at, words), (at, TO), (at, DONE)];
            put(&d, LOG, &logged(&words.map(run).concat(), Some(59)));
            is(&none, 1025);
            assert_eq!(bad(&d), how);
        }
        // depmod could not make their list in it, because /tmp was full or because depmod does not start
        let unlisted = cpio(&[("init", b""), ("usr/lib/modules/7.3-1/kernel/nvme.ko", b"")]);
        for words in [
            "depmod: ERROR: Could not create index 'modules.dep'. Output is truncated: No space left on device",
            "depmod: error while loading shared libraries: libcrypto.so.4: cannot open shared object file",
            "/usr/lib/initcpio/functions: line 1351: depmod: command not found",
            // (killed, as memory ran out: mkinitcpio's own line comes at the end)
            "/usr/lib/initcpio/functions: line 1351:  4711 Killed                  depmod -b \"$BUILDROOT\" \"$KERNELVERSION\"",
            "",
        ] {
            let end = if words.contains("depmod: ") { DONE } else { ERRORS };
            put(&d, LOG, &logged(&[(0, FROM), (0, words), (0, TO), (0, end), (5, SECOND), (5, TO_SPARE), (6, DONE)], Some(59)));
            is(&unlisted, 1020);
            assert_eq!(bad(&d), cannot, "{words}");
            // it warned of something, and the list is there
            is(&some, 1020);
            assert!(bad(&d).is_empty(), "{words}");
        }
        // other modules are there, and the one for the root's file system is not
        with_modules(&d, "nvme.ko xfs.ko", "kernel/nvme.ko:\nkernel/xfs.ko:\n", true);
        assert!(bad(&d).is_empty());
        put(&d, "/etc/fstab", "UUID=1 / xfs rw 0 1\n");
        assert_eq!(bad(&d), [format!("linux-one {IMAGE} lacks the module xfs")]);
        // it goes by what mkinitcpio said: without a word about errors nothing is looked at
        put(&d, LOG, &logged(&[(0, FROM), (0, TO), (0, DONE), (5, SECOND), (5, TO_SPARE), (6, DONE)], Some(59)));
        assert!(bad(&d).is_empty());
        remove(&d, "/etc/fstab");
        put(&d, LOG, &logged(&[(0, FROM), (0, bare), (0, TO), (0, DONE), (5, SECOND), (5, TO_SPARE), (6, DONE)], Some(59)));
        is(&none, 1020);
        assert_eq!(bad(&d), cannot);
        // a kernel that has none
        with_modules(&d, "", "", false);
        assert!(bad(&d).is_empty());
        // in a unified image
        let d = with_unified_images();
        with_modules(&d, "nvme.ko", "kernel/nvme.ko:\n", true);
        let kernel = fs::read(at(&d.p(""), "/usr/lib/modules/7.3-1/vmlinuz")).unwrap();
        let line = format!("==> Creating unified kernel image: '{LABYRINTHS}'");
        put(&d, LOG, &logged(&[(0, FROM), (0, bare), (0, TO), (0, DONE), (1, &line)], Some(59)));
        for (image, how) in [(some, None), (none, Some(format!("linux-one {LABYRINTHS} lacks the modules of 7.3-1")))] {
            let mut program = vec![];
            let parts = [(".linux", pe::Source::Bytes(kernel.clone())), (".initrd", pe::Source::Bytes(image))];
            pe::write(&pe::tests::stub(), &parts, &mut program).unwrap();
            fs::write(at(&d.p(""), LABYRINTHS), &program).unwrap();
            assert_eq!(bad(&d), how.into_iter().collect::<Vec<_>>());
        }
    }

    #[test]
    fn each_kernel_is_judged_by_its_own_modules() {
        let d = with_two("linux-one");
        for (base, version, file, of_those_spare) in [("linux-lts", "6.18-1", LTS, &[LTS][..]), ("linux-one", "7.3-1", IMAGE, &[])] {
            modules_of(&d, base, version, "nvme.ko", "kernel/nvme.ko:\n", true);
            let [from, to] = [FROM, TO].map(|l| l.replace("linux-one", base));
            put(&d, LOG, &logged(&[(0, &from), (0, &to), (0, ERRORS)], Some(59)));
            let with = |image: &[u8]| {
                fs::write(at(&d.p(""), file), image).unwrap();
                dated(&d, file, 1020);
                (bad(&d), spare(&d))
            };
            assert_eq!(with(&good_image(version)), (vec![], vec![]));
            let lacks = format!("{base} {file} lacks the modules of {version}");
            assert_eq!(with(&good_image("6.6-1")), (vec![lacks], names(of_those_spare)));
        }
    }

    #[test]
    fn what_opens_the_disk_is_asked_by_the_words_that_the_start_gets() {
        // on GRUB they are in its menu
        let d = with_two("linux-one");
        let kept = at(&d.p(""), "/boot/grub/grub.cfg");
        let menu = fs::read_to_string(&kept).unwrap();
        with_modules(&d, "nvme.ko", "kernel/nvme.ko:\n", true);
        fs::write(at(&d.p(""), IMAGE), good_image("7.3-1")).unwrap();
        dated(&d, IMAGE, 1020);
        put(&d, LOG, &logged(&[(0, FROM), (0, TO), (0, ERRORS)], Some(59)));
        assert!(bad(&d).is_empty());
        fs::write(kept, menu.replacen("root=UUID=1", "root=UUID=1 rd.luks.name=3=root", 1)).unwrap();
        assert_eq!(bad(&d), [format!("linux-one {IMAGE} lacks systemd-cryptsetup")]);
        // on systemd-boot in the system
        let d = with_unified_images();
        with_modules(&d, "nvme.ko", "kernel/nvme.ko:\n", true);
        let kernel = fs::read(at(&d.p(""), "/usr/lib/modules/7.3-1/vmlinuz")).unwrap();
        let mut program = vec![];
        let parts = [(".linux", pe::Source::Bytes(kernel)), (".initrd", pe::Source::Bytes(good_image("7.3-1")))];
        pe::write(&pe::tests::stub(), &parts, &mut program).unwrap();
        fs::write(at(&d.p(""), LABYRINTHS), &program).unwrap();
        let line = format!("==> Creating unified kernel image: '{LABYRINTHS}'");
        put(&d, LOG, &logged(&[(0, FROM), (0, &line), (0, ERRORS)], Some(59)));
        assert!(bad(&d).is_empty());
        put(&d, "/etc/kernel/cmdline", "root=UUID=1 rw rd.luks.name=3=root\n");
        assert_eq!(bad(&d), [format!("linux-one {LABYRINTHS} lacks systemd-cryptsetup")]);
    }

    #[test]
    fn a_computer_without_any_kernel_is_told() {
        // mkinitcpio takes its preset away with the kernel, unless a person or Labyrinth changed it: then it stays as .pacsave
        let d = system();
        remove(&d, &format!("{LOCAL}/linux-one-7.3-1"));
        remove(&d, PRESET);
        let none = |kernel: &str| [format!("{kernel} /usr/lib/modules has no kernel")];
        assert_eq!((bad(&d), spare(&d)), (none(OURS).into(), vec![]), "nothing says which it was");
        assert!(!look(&d.p(""), End::Unbegun, &[], Some(&d.p("problem.json"))));
        let text = said(&d.p("problem.json")).unwrap()["text"].as_str().unwrap().to_string();
        assert!(text.starts_with("No kernel is installed. Don't restart, "), "{text}");
        // and the repair brings it
        let known = || vec![OURS.to_string()];
        assert_eq!(repaired_with(&d, &|_| 0, &|| false, &known, true).1, ["-Su", &format!("-S {OURS}")]);
        put(&d, "/etc/mkinitcpio.d/linux-old.preset.pacsave", TEXT);
        assert_eq!(bad(&d), none(OURS), "one that went long ago");
        // the last one there, by the log; what else went is no kernel
        let line = |said: &str| format!("[1970-01-01T00:17:00+0000] [ALPM] {said}\n");
        let built = |base: &str| {
            format!(
                "[1970-01-01T00:17:00+0000] [ALPM-SCRIPTLET] ==> Building image from preset: /etc/mkinitcpio.d/{base}.preset: 'default'\n"
            )
        };
        let old = [built("linux-old"), line("removed linux-old (1-1)"), built("linux-one")].concat();
        for then in [
            line("removed linux-one (7.3-1)") + &line("removed nvidia (1-1)"),
            // lost between two versions: nothing says that it went
            line("transaction started") + &line("upgraded nvidia (1-1 -> 2-1)"),
        ] {
            put(&d, LOG, &(old.clone() + &then));
            assert_eq!(bad(&d), none("linux-one"), "{then}");
        }
        // the one that went last, though its image was made before the other's
        put(
            &d,
            LOG,
            &[built("linux-one"), built("linux-old"), line("removed linux-old (1-1)"), line("removed linux-one (7.3-1)")].concat(),
        );
        assert_eq!(bad(&d), none("linux-one"));
        // another builder makes what they start with, and nobody here knows what
        remove(&d, &format!("{}/{MAKER}", HOOKS[0]));
        assert!(bad(&d).is_empty());
    }

    #[test]
    fn a_kernel_whose_name_begins_as_another_s_is_not_that_one() {
        let d = system();
        for (base, version) in [("linux-cachyos", "7.3-2"), ("linux-cachyos-lts", "6.18-1")] {
            test_system(&d.p(""), "labyrinth", &[(base, version)]);
            test_installed(&d.p(""), base, version);
            put(&d, &format!("{LOCAL}/{base}-{version}/desc"), "%INSTALLDATE%\n1000\n\n");
            put(
                &d,
                &format!("/etc/mkinitcpio.d/{base}.preset"),
                &format!("ALL_kver=/boot/vmlinuz-{base}\nPRESETS=(a)\na_image=/boot/{base}.img\n"),
            );
            copy(&d, &format!("/boot/vmlinuz-{base}"), version);
        }
        remove(&d, &format!("{LOCAL}/linux-one-7.3-1"));
        let images = ["/boot/linux-cachyos.img", "/boot/linux-cachyos-lts.img"];
        for (starts, second) in [("linux-cachyos", images[1]), ("linux-cachyos-lts", images[0])] {
            put(&d, "/boot/grub/grub.cfg", &format!("set default=\"0\"\nlinux /@/boot/vmlinuz-{starts} rw\n"));
            assert_eq!((bad(&d).len(), spare(&d)), (2, names(&[second])), "{starts}");
        }
    }

    const LABYRINTHS: &str = "/boot/EFI/Linux/labyrinth-linux-one.efi";

    /// Two kernels with Labyrinth's own presets, and their unified images made, with the date of the stub in them.
    pub fn with_unified_images() -> TempDir {
        let d = system();
        let root = d.p("");
        test_system(&root, "labyrinth", &[("linux-one", "7.3-1"), ("linux-two", "6.18-1")]);
        put(&d, "/etc/kernel/cmdline", "root=UUID=1 rw\n");
        for (base, version) in [("linux-one", "7.3-1"), ("linux-two", "6.18-1")] {
            test_installed(&root, base, version);
            put(&d, &format!("{LOCAL}/{base}-{version}/desc"), "%INSTALLDATE%\n1000\n\n");
            uki_preset(&root, base, version).unwrap();
        }
        assert_eq!(bad(&d).len(), 2, "no unified image yet: {:?}", bad(&d));
        test_build(&root);
        for base in ["linux-one", "linux-two"] {
            dated(&d, &format!("/boot/EFI/Linux/labyrinth-{base}.efi"), 100);
        }
        d
    }

    #[test]
    fn a_unified_image_and_a_second_kernel_count_too() {
        let d = with_unified_images();
        assert_eq!(bad(&d), Vec::<String>::new());
        // the one of the kernel before
        for file in ["/usr/lib/modules/7.3-1/vmlinuz", &boot::kernel_copy("linux-one")] {
            put(&d, file, "kernel 7.3-1 again");
        }
        assert_eq!(bad(&d), [format!("linux-one {LABYRINTHS} isn't made from the installed kernel")]);
        put(&d, LABYRINTHS, "MZ");
        remove(&d, "/boot/EFI/Linux/labyrinth-linux-two.efi");
        let two = "linux-two /boot/EFI/Linux/labyrinth-linux-two.efi is missing".to_string();
        assert_eq!(bad(&d), [format!("linux-one {LABYRINTHS} isn't a complete unified image"), two.clone()]);
        // mkinitcpio's own have the start-up image behind the kernel: that can be cut short while the kernel is whole
        let mut program = vec![];
        let kernel = fs::read(at(&d.p(""), "/usr/lib/modules/7.3-1/vmlinuz")).unwrap();
        pe::write(
            &pe::tests::stub(),
            &[(".linux", pe::Source::Bytes(kernel)), (".initrd", pe::Source::Bytes(vec![7; 5000]))],
            &mut program,
        )
        .unwrap();
        fs::write(at(&d.p(""), LABYRINTHS), &program).unwrap();
        assert_eq!(bad(&d), std::slice::from_ref(&two));
        fs::write(at(&d.p(""), LABYRINTHS), &program[..program.len() - 4000]).unwrap();
        assert_eq!(bad(&d), [format!("linux-one {LABYRINTHS} isn't a complete unified image"), two]);
    }

    /// Labyrinth's preset names our start-up image and no unified one: the keeper makes that, and it counts all the same.
    #[test]
    fn a_unified_image_that_the_preset_does_not_name_counts_too() {
        let d = with_unified_images();
        let root = d.p("");
        let (preset, copy) = (boot::preset_text("linux-one"), boot::kernel_copy("linux-one"));
        remove(&d, &copy);
        assert_eq!(bad(&d), [format!("linux-one {copy} is missing")], "the copy on the root");
        assert_eq!(misses(&root, "/none", ""), [format!("linux-one: {copy} is missing")]);
        fs::write(at(&root, &copy), boot::test_kernel("7.3-1")).unwrap();
        let image = fs::read(at(&root, LABYRINTHS)).unwrap();
        remove(&d, LABYRINTHS);
        assert_eq!((bad(&d), spare(&d)), (vec![format!("linux-one {LABYRINTHS} is missing")], vec![]));
        // the presets that name it: where mkinitcpio makes it, and those of the version before
        for (preset, copy) in
            [(boot::preset_alone("labyrinth", "linux-one"), copy.as_str()), (boot::test_earlier_preset("labyrinth", "linux-one"), KERNEL)]
        {
            put(&d, PRESET, &preset);
            put(&d, copy, "");
            fs::write(at(&root, copy), boot::test_kernel("7.3-1")).unwrap();
            assert_eq!(bad(&d), [format!("linux-one {LABYRINTHS} is missing")]);
            fs::write(at(&root, LABYRINTHS), &image).unwrap();
            assert_eq!(bad(&d), Vec::<String>::new());
            remove(&d, LABYRINTHS);
        }
        // of a fallback image beside it there is none; one of a person's own without a unified image is another matter
        let more = preset.replace("'default'", "'default' 'spare'");
        put(&d, PRESET, &format!("{more}spare_image={IMAGE}\n"));
        assert_eq!(bad(&d), [format!("linux-one {LABYRINTHS} is missing")]);
        // another name's unified image does not stand for it; and where that name is the first one, ours is spare
        let other = "/boot/EFI/Linux/labyrinth-linux-one-fallback.efi";
        fs::write(at(&root, other), &image).unwrap();
        for (names, spared) in [("'default' 'spare'", vec![]), ("'spare' 'default'", vec![LABYRINTHS.to_string()])] {
            put(&d, PRESET, &format!("{}spare_uki={other}\n", preset.replace("'default'", names)));
            assert_eq!((bad(&d), spare(&d)), (vec![format!("linux-one {LABYRINTHS} is missing")], spared), "{names}");
        }
        put(&d, PRESET, &preset.replace(&boot::image("linux-one"), IMAGE));
        assert_eq!(bad(&d), Vec::<String>::new());
        // on GRUB nobody makes one
        put(&d, PRESET, &preset);
        fs::write(at(&root, LABYRINTHS), &image[..image.len() / 2]).unwrap();
        assert_eq!(bad(&d), [format!("linux-one {LABYRINTHS} isn't a complete unified image")]);
        remove(&d, boot::CMDLINE);
        assert_eq!(bad(&d), Vec::<String>::new());
    }

    /// After a transaction what is on /boot is not read to its end. But a note can be about just that.
    #[test]
    fn the_note_about_an_image_that_has_changed_stays_until_it_is_made_again() {
        let d = with_unified_images();
        let (root, uki, path) = (d.p(""), at(&d.p(""), LABYRINTHS), d.p("problem.json"));
        let whole = fs::read(&uki).unwrap();
        written_down(&d);
        fs::write(&uki, [&whole[..], b"x"].concat()).unwrap();
        assert!(look(&root, End::Whole, &[], Some(&path)) && said(&path).is_none());
        for end in [End::Unbegun, End::Whole] {
            assert!(!look(&root, end, &[], Some(&path)));
            assert!(said(&path).is_some());
        }
        fs::write(&uki, &whole).unwrap();
        assert!(look(&root, End::Whole, &[], Some(&path)));
        assert_eq!(said(&path), None);
    }

    /// The keeper's list with the images that are on /boot now.
    pub fn written_down(d: &TempDir) {
        let root = d.p("");
        let line = |base: &str| {
            let path = boot::main_uki("labyrinth", base);
            let sha256 = crate::quarantine::sha256_file(&at(&root, &path)).unwrap();
            (path, placed::Placed { sha256, from: placed::start_up_image(&root, base).unwrap() })
        };
        placed::write(&root, &["linux-one", "linux-two"].map(line).into()).unwrap();
    }

    #[test]
    fn what_the_keeper_wrote_down_of_its_images_counts() {
        let d = with_unified_images();
        let (root, uki) = (d.p(""), at(&d.p(""), LABYRINTHS));
        let whole = fs::read(&uki).unwrap();
        written_down(&d);
        assert_eq!(bad(&d), Vec::<String>::new());
        // changed by something else, where nothing but the sum of all of it tells
        fs::write(&uki, [&whole[..], b"x"].concat()).unwrap();
        assert_eq!(bad(&d), [format!("linux-one {LABYRINTHS} isn't the one that labyrinth-boot-keeper put there")]);
        let start = Start { at: 0, kernel: String::new() };
        assert_eq!(unmade(&root, &root, &d.p(&LOG[1..]), Some(&start), &|_| true), [], "after a transaction it is not read to the end");
        // and one that mkinitcpio made is in no list, or the line is an old one: somebody's own preset, or the one for mkinitcpio alone
        let own = format!("ALL_kver=7.3-1\nPRESETS=(a)\na_image={}\na_uki={LABYRINTHS}\n", boot::image("linux-one"));
        for preset in [own, boot::preset_alone("labyrinth", "linux-one")] {
            put(&d, PRESET, &preset);
            assert_eq!(bad(&d), Vec::<String>::new(), "{preset}");
        }
        // a signed one of an encrypted system has more behind its start-up image, and its line says so
        let own = own_disk::tests::own("a");
        let image = boot::image("linux-one");
        let make = || {
            fs::remove_file(&uki).unwrap();
            let line = boot::cmdline(&root).unwrap();
            boot::Uki::with_stub(&at(&root, boot::STUB), &root, "linux-one", &line, Some(&own)).unwrap().write(&uki).unwrap();
        };
        put(&d, PRESET, &boot::preset_text("linux-one"));
        make();
        written_down(&d);
        let mut list = placed::read(&root);
        list.get_mut(LABYRINTHS).unwrap().from = placed::made_of(&root, "linux-one", Some(&own)).unwrap();
        placed::write(&root, &list).unwrap();
        assert_eq!(bad(&d), Vec::<String>::new());
        // (as below: the list is an old one, and the image is of the start-up image that is there)
        list.get_mut(LABYRINTHS).unwrap().from = "1:2.3+4".into();
        placed::write(&root, &list).unwrap();
        assert_eq!(bad(&d), Vec::<String>::new());
        let before = fs::read(at(&root, &image)).unwrap();
        put(&d, &image, "a newer start-up image");
        assert_eq!(bad(&d), [format!("linux-one {LABYRINTHS} isn't made from the current startup image")]);
        fs::write(at(&root, &image), before).unwrap();
        put(&d, PRESET, &boot::preset_text("linux-one"));
        placed::write(&root, &Default::default()).unwrap();
        assert_eq!(bad(&d), Vec::<String>::new());
        // mkinitcpio has made the start-up image again, with the same kernel, and the keeper could not make the other one of it
        fs::write(&uki, &whole).unwrap();
        written_down(&d);
        put(&d, &boot::image("linux-one"), "a newer start-up image");
        let older = [format!("linux-one {LABYRINTHS} isn't made from the current startup image")];
        assert_eq!(bad(&d), older);
        // labyrinth-tools was removed, mkinitcpio made both images by itself, and the package is there again with the old list
        test_build(&root);
        dated(&d, LABYRINTHS, 100);
        assert_eq!(bad(&d), Vec::<String>::new());
        // (the same kernel's image of another day is told apart all the same)
        put(&d, &boot::image("linux-one"), "an even newer one");
        assert_eq!(bad(&d), older);
    }

    /// An update from linux-one 7.3-1 to 7.4-1 that could not make the unified image. The one from before is on /boot, and 7.3-1 has
    /// its modules still, as labyrinth-kernel-modules keeps them.
    fn with_the_image_from_before() -> TempDir {
        let d = with_unified_images();
        let root = d.p("");
        written_down(&d);
        put(&d, "/boot/loader/loader.conf", "default labyrinth-linux-one.efi\n");
        put(&d, boot::SECURE_BOOT, "....\0");
        remove(&d, &format!("{LOCAL}/linux-one-7.3-1"));
        for f in ["pkgbase", "vmlinuz"] {
            remove(&d, &format!("/usr/lib/modules/7.3-1/{f}"));
        }
        for (f, text) in [
            ("modules.dep", "labyrinth-kept/a.ko.zst: labyrinth-kept/b.ko.zst\nlabyrinth-kept/b.ko.zst:\n"),
            ("modules.dep.bin", "x"),
            ("modules.devname", ""),
        ] {
            put(&d, &format!("/usr/lib/modules/7.3-1/{f}"), text);
        }
        for f in ["a", "b"] {
            put(&d, &format!("/usr/lib/modules/7.3-1/labyrinth-kept/{f}.ko.zst"), "a module");
        }
        test_system(&root, "labyrinth", &[("linux-one", "7.4-1")]);
        test_installed(&root, "linux-one", "7.4-1");
        put(&d, &format!("{LOCAL}/linux-one-7.4-1/desc"), "%INSTALLDATE%\n1000\n\n");
        uki_preset(&root, "linux-one", "7.4-1").unwrap();
        d
    }

    #[test]
    fn a_computer_that_still_starts_with_the_image_from_before_can_be_restarted() {
        let is = |d: &TempDir| -> Vec<(bool, bool)> { all_bad(d, 0, "").iter().map(|b| (b.spare, b.before)).collect() };
        let d = with_the_image_from_before();
        assert_eq!(bad(&d), [format!("linux-one {LABYRINTHS} isn't made from the installed kernel")]);
        assert_eq!(is(&d), [(true, true)]);
        // whatever else is not finished of the new one
        remove(&d, &boot::image("linux-one"));
        assert_eq!(is(&d), [(true, true); 2]);
        // the other kernel's is spare by itself, and is named only after its own update
        remove(&d, "/boot/EFI/Linux/labyrinth-linux-two.efi");
        assert_eq!(is(&d), [(true, true), (true, true), (true, false)]);

        type Change<'a> = &'a dyn Fn(&TempDir);
        let two = "/boot/EFI/Linux/labyrinth-linux-two.efi";
        let changes: [(&str, Change, (bool, bool)); 11] = [
            (
                "the other kernel starts by itself",
                &|d| put(d, "/boot/loader/loader.conf", "default labyrinth-linux-two.efi\n"),
                (true, false),
            ),
            ("nobody knows which one does", &|d| put(d, "/boot/loader/loader.conf", "timeout 2\n"), (false, false)),
            ("it is not in the keeper's list", &|d| placed::write(&d.p(""), &Default::default()).unwrap(), (false, false)),
            ("it is another file", &|d| assert!(fs::copy(at(&d.p(""), two), at(&d.p(""), LABYRINTHS)).is_ok()), (false, false)),
            ("one of its modules is gone", &|d| remove(d, "/usr/lib/modules/7.3-1/labyrinth-kept/b.ko.zst"), (false, false)),
            ("one of them has no content", &|d| put(d, "/usr/lib/modules/7.3-1/labyrinth-kept/b.ko.zst", ""), (false, false)),
            ("their lists are not whole", &|d| remove(d, "/usr/lib/modules/7.3-1/modules.devname"), (false, false)),
            ("it has none", &|d| remove(d, "/usr/lib/modules/7.3-1"), (false, false)),
            ("Secure Boot is on, and it isn't signed", &|d| put(d, boot::SECURE_BOOT, "....\x01"), (false, false)),
            ("nobody knows whether it is on", &|d| remove(d, "/sys/firmware/efi/efivars"), (false, false)),
            (
                "somebody's own preset has the menu start another one",
                &|d| {
                    put(d, PRESET, "ALL_kver=7.4-1\nPRESETS=(default)\ndefault_uki=/boot/EFI/Linux/mine.efi\n");
                    put(d, "/boot/loader/loader.conf", "default mine.efi\n");
                },
                (false, false),
            ),
        ];
        for (what, change, expected) in changes {
            let d = with_the_image_from_before();
            change(&d);
            assert_eq!(is(&d), [expected], "{what}: {:?}", bad(&d));
        }
    }

    /// The same image, the list with it and its modules can still be there on a system that starts through GRUB now, which starts none.
    #[test]
    fn a_unified_image_from_before_is_no_way_to_start_through_grub() {
        let d = with_the_image_from_before();
        let root = d.p("");
        assert!(placed::still_starts(&root, LABYRINTHS).is_some());
        remove(&d, "/etc/kernel/cmdline");
        put(&d, "/boot/grub/grub.cfg", "set default=\"0\"\nlinux /@/boot/vmlinuz-linux-one rw\n");
        put(&d, PRESET, TEXT);
        copy(&d, KERNEL, "7.3-1");
        assert!(all_bad(&d, 0, "").iter().any(|b| b.file == KERNEL && !b.spare && !b.before), "{:?}", bad(&d));
    }

    /// The image is as it should be, and one more that somebody has added is not: nothing waits for a repair.
    #[test]
    fn what_is_spare_of_the_first_kernel_is_not_the_image_from_before() {
        let d = with_the_image_from_before();
        let root = d.p("");
        test_build(&root);
        written_down(&d);
        for f in [("modules.dep", "a.ko.zst:\n"), ("modules.dep.bin", "x"), ("modules.devname", ""), ("a.ko.zst", "a module")] {
            put(&d, &format!("/usr/lib/modules/7.4-1/{}", f.0), f.1);
        }
        assert_eq!(placed::still_starts(&root, LABYRINTHS).as_deref(), Some("7.4-1"));
        let more = "PRESETS=('default' 'more')\nmore_image=\"/boot/initramfs-more.img\"\n";
        put(&d, PRESET, &(boot::preset_text("linux-one") + more));
        let all = all_bad(&d, 0, "");
        let is: Vec<_> = all.iter().map(|b| (b.file.as_str(), b.spare, b.before)).collect();
        assert_eq!(is, [("/boot/initramfs-more.img", true, false)]);
    }

    #[test]
    fn the_last_line_says_what_to_do_now() {
        let bad = |spare, before| Bad {
            kernel: "linux-one".into(),
            file: LABYRINTHS.into(),
            how: "is not there".into(),
            spare,
            before,
            now: false,
        };
        let (serious, calm, spare) = (bad(false, false), bad(true, true), bad(true, false));
        let last = |bad: &[&Bad], well, replaced| last_line(bad, well, replaced, "repair").unwrap_or_default();
        let repair = "Don't restart until this is fixed. To fix it: repair";
        // never the restart and the word against it together
        assert_eq!([last(&[&serious], false, true), last(&[], false, true)], [repair, repair], "or a package is only half there");
        let with_the_old_one =
            "Until that's fixed, your computer starts with the kernel from before the update. To finish the update: repair";
        assert_eq!(last(&[&spare, &calm], true, true), with_the_old_one);
        assert_eq!(last(&[&spare], true, true), "Your computer still starts normally.");
        assert_eq!((last(&[], true, true).as_str(), last(&[], true, false).as_str()), ("Restart your computer to use the new kernel.", ""));
    }

    /// The modules of the old kernel are there, and the update has brought another version of NVIDIA's libraries.
    #[test]
    fn the_image_from_before_counts_only_while_its_nvidia_driver_fits_the_libraries() {
        for (driver, packages, fits) in [
            ("620.85.02", vec!["nvidia-utils-620.85.02-2"], true),
            ("620.85.02", vec!["nvidia-utils-1:620.85.02-2"], true),
            ("620.85.02", vec!["nvidia-utils-625.10-1", "nvidia-settings-620.85.02-1", "lib32-nvidia-utils-620.85.02-1"], false),
            ("580.119.02", vec!["nvidia-580xx-utils-580.119.02-1"], true),
            ("620.85.02", vec!["nvidia-580xx-utils-580.119.02-1"], false),
            // (a package under another name, with what it stands for)
            ("620.85.02", vec!["nvidia-utils-beta-1:620.85.02-1 vulkan-driver nvidia-utils=620.85.02 opengl-driver"], true),
            ("620.85.02", vec!["nvidia-utils-beta-625.10-1 vulkan-driver nvidia-utils=625.10 opengl-driver"], false),
            ("620.85.02", vec!["nvidia-utils-beta-620.85.02-1 nvidia-utils"], false),
            ("620.85.02", vec!["lib32-nvidia-utils-beta-625.10-1 lib32-nvidia-utils=625.10"], true),
            ("620.85.02", vec!["nvidia-tweaks-1.4-1 nvidia-utils-tweaks=1.4"], true),
            ("", vec!["nvidia-utils-beta-620.85.02-1 nvidia-utils"], false),
            // it cannot be told; and a computer with another card has the driver's package without the libraries
            ("", vec!["nvidia-utils-620.85.02-2"], false),
            ("620.85.02", vec![], true),
        ] {
            let d = with_the_image_from_before();
            let dir = at(&d.p(""), "/usr/lib/modules/7.3-1");
            put(&d, "/usr/lib/modules/7.3-1/modules.dep", "labyrinth-kept/a.ko.zst:\nlabyrinth-kept/nvidia.ko:\n");
            fs::write(format!("{dir}/labyrinth-kept/nvidia.ko"), kernel_modules::test_module(driver)).unwrap();
            for package in &packages {
                let (package, provides) = package.split_once(' ').unwrap_or((package, ""));
                let desc = format!("%INSTALLDATE%\n1000\n\n%PROVIDES%\n{}\n\n%CONFLICTS%\nnvidia-utils=1\n\n", provides.replace(' ', "\n"));
                put(&d, &format!("{LOCAL}/{package}/desc"), &desc);
            }
            let bad = all_bad(&d, 0, "");
            assert_eq!(bad.iter().map(|b| (b.spare, b.before)).collect::<Vec<_>>(), [(fits, fits)], "{driver} {packages:?} {bad:?}");
        }
        // a kernel without that driver needs no library for it
        let d = with_the_image_from_before();
        put(&d, &format!("{LOCAL}/nvidia-utils-620.85.02-2/desc"), "%INSTALLDATE%\n1000\n\n");
        assert!(driver_fits(&d.p(""), "7.3-1") && all_bad(&d, 0, "").iter().all(|b| b.before));
    }

    #[test]
    fn with_secure_boot_on_the_image_from_before_has_to_have_the_present_key_s_signature() {
        for (cert, still) in [("the certificate", true), ("the one from before", false)] {
            let d = with_the_image_from_before();
            let (root, path) = (d.p(""), at(&d.p(""), LABYRINTHS));
            let mut image = fs::read(&path).unwrap();
            pe::tests::sign_with(&mut image, cert.as_bytes());
            fs::write(&path, &image).unwrap();
            let mut list = placed::read(&root);
            list.get_mut(LABYRINTHS).unwrap().sha256 = crate::quarantine::sha256_file(&path).unwrap();
            placed::write(&root, &list).unwrap();
            put(&d, boot::SECURE_BOOT, "....\x01");
            crate::sbctl::tests::keys(&root, b"the certificate");
            let bad = all_bad(&d, 0, "");
            assert_eq!(bad.iter().filter(|b| b.file == LABYRINTHS).map(|b| b.before).collect::<Vec<_>>(), [still], "{bad:?}");
        }
    }

    #[test]
    fn the_note_about_the_image_from_before_stays_until_it_is_repaired() {
        let d = with_the_image_from_before();
        let (root, path) = (d.p(""), d.p("problem.json"));
        // also after an update of something else, at a start, and after a repair that could not make it either
        for end in [End::Whole, End::Unbegun, End::Repaired] {
            assert!(look(&root, end, &[], Some(&path)), "{end:?}");
            let v = said(&path).unwrap();
            assert_eq!(
                (v["title"].as_str(), v["may_restart"].as_bool()),
                (Some("Some startup files aren't finished"), Some(true)),
                "{end:?}"
            );
            assert!(v["text"].as_str().unwrap().ends_with("your computer starts with the kernel from before the update."), "{v}");
            assert!(may_restart(&path));
        }
        test_build(&root);
        written_down(&d);
        assert!(look(&root, End::Whole, &[], Some(&path)));
        assert_eq!(said(&path), None);
    }

    /// Below the place where /boot is mounted there can be files too, of an update that wrote there.
    #[test]
    fn boot_that_is_not_mounted_is_said_and_not_what_lies_there() {
        let d = with_unified_images();
        put(&d, "/etc/fstab", "UUID=1 / btrfs subvol=/@ 0 0\nUUID=2 /boot/ vfat umask=0077 0 2\n");
        assert_eq!(bad(&d), names(&["linux-one /boot isn't mounted", "linux-two /boot isn't mounted"]));
        remove(&d, LABYRINTHS);
        put(&d, "/boot/loader/loader.conf", "timeout 3\ndefault labyrinth-linux-two.efi\n");
        assert_eq!((bad(&d).len(), spare(&d)), (2, names(&["/boot"])), "nothing more is said of it");
        // a kernel that has nothing there starts without it; and the system that a rollback puts in place has it after the restart
        put(&d, "/etc/mkinitcpio.d/linux-two.preset", "ALL_kver=6.18-1\nPRESETS=(a)\na_image=/var/lib/a.img\n");
        put(&d, "/var/lib/a.img", "an image");
        assert_eq!(bad(&d), names(&["linux-one /boot isn't mounted"]));
        assert_eq!(misses(&d.p(""), "/none", &at(&d.p(""), LOG)), Vec::<String>::new());
        // an fstab that cannot be read is no empty one: nobody knows then whether /boot is a partition of its own
        remove(&d, "/etc/fstab");
        fs::create_dir(d.p("etc/fstab")).unwrap();
        let said = bad(&d);
        assert!(said.len() == 1 && said[0].starts_with("linux-one /boot might not be mounted: /etc/fstab can't be read ("), "{said:?}");
        let said = misses(&d.p(""), "/none", "");
        assert!(said.len() == 1 && said[0].starts_with("the system's /etc/fstab can't be read ("), "{said:?}");
        let path = d.p("problem.json");
        assert!(!look(&d.p(""), End::Whole, &[], Some(&path)) && fs::read_to_string(&path).unwrap().contains("/etc/fstab can't be read ("));
        fs::remove_dir(d.p("etc/fstab")).unwrap();
        // on GRUB /boot is a folder, and fstab names another one
        put(&d, "/etc/fstab", "UUID=1 / btrfs subvol=/@ 0 0\nUUID=2 /boot/efi vfat umask=0077 0 2\n");
        assert_eq!(bad(&d), [format!("linux-one {LABYRINTHS} is missing")]);
    }

    /// /boot on a file system of its own, as on each computer that starts through systemd-boot.
    #[test]
    fn what_lies_on_a_boot_that_is_mounted_is_looked_at() {
        let d = with_unified_images();
        let (root, other) = (d.p(""), format!("/dev/shm/labyrinth-tools-boot-{}", std::process::id()));
        assert!(Command::new("cp").args(["-a", &at(&root, "/boot"), &other]).status().unwrap().success());
        remove(&d, "/boot");
        std::os::unix::fs::symlink(&other, at(&root, "/boot")).unwrap();
        put(&d, "/etc/fstab", "UUID=1 / btrfs subvol=/@ 0 0\nUUID=2 /boot vfat umask=0077 0 2\n");
        let whole = (bad(&d), misses(&root, "/none", ""));
        fs::remove_file(at(&root, LABYRINTHS)).unwrap();
        let found = (bad(&d), misses(&root, "/none", ""));
        fs::remove_dir_all(&other).unwrap();
        assert_eq!(whole, (vec![], vec![]));
        assert_eq!(found, (vec![format!("linux-one {LABYRINTHS} is missing")], vec![format!("linux-one: {LABYRINTHS} is missing")]));
    }

    /// LAB-273: a system set aside with /var on a partition of its own has an empty folder there, and is not without a kernel for that.
    #[test]
    fn a_system_whose_package_database_is_not_mounted_is_not_called_broken() {
        let d = with_unified_images();
        let root = d.p("");
        fs::rename(at(&root, "/var"), d.p("the partition")).unwrap();
        fs::create_dir(at(&root, "/var")).unwrap();
        put(&d, "/etc/fstab", "UUID=1 / btrfs subvol=/@ 0 0\n");
        assert!(!misses(&root, "/none", "").is_empty() && !packages_away(&root), "no line for it: then there is no kernel");
        put(&d, "/etc/fstab", "UUID=1 / btrfs subvol=/@ 0 0\nUUID=2 /var ext4 defaults 0 2\n");
        assert_eq!(misses(&root, "/none", ""), Vec::<String>::new());
        fs::write(at(&root, "/etc/fstab"), b"# f\xfcr /var\nUUID=1 / btrfs subvol=/@ 0 0\nUUID=2 /var ext4 defaults 0 2\n").unwrap();
        assert_eq!(misses(&root, "/none", ""), Vec::<String>::new(), "a comment in another encoding");
        put(&d, "/etc/fstab", "UUID=1 / btrfs subvol=/@ 0 0\n");
        put(&d, "/etc/systemd/system/var.mount", "[Mount]\n");
        assert_eq!(misses(&root, "/none", ""), Vec::<String>::new(), "mounted by a unit");
        assert!(packages_away(&root));
    }

    #[test]
    fn without_lists_of_packages_a_rollback_is_named_only_where_it_can_be_done() {
        assert!(no_lists(Ok(None)).ends_with("labyrinth-rollback last-update"));
        for apart in [Ok(Some("/var".to_string())), Err("/etc/fstab can't be read".to_string())] {
            let line = no_lists(apart);
            assert!(line.contains("once you're online") && !line.contains("rollback"), "{line}");
        }
    }

    /// A preset is a piece of bash. Another system's is read, and nothing in it runs.
    #[test]
    fn nothing_of_another_system_s_preset_runs() {
        for kept in ["", ".pacsave"] {
            let d = with_unified_images();
            let ran = d.p("ran");
            remove(&d, PRESET);
            put(&d, &format!("{PRESET}{kept}"), &format!("{}touch '{ran}'\n", boot::preset_text("linux-one")));
            remove(&d, LABYRINTHS);
            assert_eq!(misses(&d.p(""), "/none", ""), [format!("linux-one: {LABYRINTHS} is missing")]);
            assert!(!sh::exists(&ran), "{kept}");
            // the system's own does, as when mkinitcpio reads it
            assert!(bad(&d).len() == 1 && sh::exists(&ran), "{kept}");
        }
    }

    /// On GRUB a kernel without a preset gets mkinitcpio's own, not ours.
    #[test]
    fn another_system_on_grub_whose_kernel_has_no_preset() {
        let d = system();
        remove(&d, PRESET);
        assert_eq!((bad(&d), misses(&d.p(""), "/none", "")), (vec![], vec![]));
        remove(&d, IMAGE);
        assert_eq!(misses(&d.p(""), "/none", ""), [format!("linux-one: {IMAGE} is missing")]);
    }

    /// A second kernel on GRUB, with all its files, and GRUB's menu, whose first entry starts FIRST.
    fn with_two(first: &str) -> TempDir {
        let d = system();
        test_system(&d.p(""), "labyrinth", &[("linux-lts", "6.18-1")]);
        test_installed(&d.p(""), "linux-lts", "6.18-1");
        put(&d, &format!("{LOCAL}/linux-lts-6.18-1/desc"), "%INSTALLDATE%\n1000\n\n");
        put(&d, "/etc/mkinitcpio.d/linux-lts.preset", &TEXT.replace("linux-one", "linux-lts"));
        copy(&d, "/boot/vmlinuz-linux-lts", "6.18-1");
        for f in [LTS, "/boot/initramfs-linux-lts-fallback.img"] {
            put(&d, f, "an image");
        }
        let entry = |k: &str| format!("menuentry 'Labyrinth' {{\n\tlinux_gfx on\n\tlinux\t/@/boot/vmlinuz-{k} root=UUID=1 rw\n}}\n");
        let menu = "if [ \"${next_entry}\" ] ; then\n   set default=\"${next_entry}\"\nelse\n   set default=\"0\"\nfi\n";
        put(&d, "/boot/grub/grub.cfg", &[menu, &entry(first), &entry("linux-lts"), &entry("linux-one")].concat());
        d
    }
    const LTS: &str = "/boot/initramfs-linux-lts.img";

    #[test]
    fn what_the_computer_does_not_start_with_by_itself_is_spare() {
        let d = with_two("linux-one");
        assert!(bad(&d).is_empty());
        for f in [IMAGE, SPARE, LTS] {
            remove(&d, f);
        }
        assert_eq!((bad(&d).len(), spare(&d)), (3, names(&[LTS, SPARE])));
        put(&d, "/usr/lib/modules/6.18-1/vmlinuz", "");
        remove(&d, "/usr/lib/modules/6.18-1/vmlinuz");
        assert_eq!(spare(&d), names(&["/usr/lib/modules/6.18-1/vmlinuz", SPARE]));
        // the other way round, and when a person chose the entry or nobody knows: then either may be it
        let menu = at(&d.p(""), "/boot/grub/grub.cfg");
        let text = fs::read_to_string(&menu).unwrap();
        for (menu_is, first) in [
            (text.replacen("vmlinuz-linux-one", "vmlinuz-linux-lts", 1), vec![SPARE, IMAGE]),
            (text.replace("default=\"0\"", "default=\"${saved_entry}\""), vec![SPARE]),
            (text.replace("vmlinuz-linux", "vmlinuz-windows"), vec![SPARE]),
        ] {
            fs::write(&menu, menu_is).unwrap();
            assert_eq!(spare(&d), names(&first));
        }
        // mkinitcpio and the menu know a kernel by the name in its pkgbase, whatever its package is called
        let d = with_two("linux-one");
        fs::rename(d.p("var/lib/pacman/local/linux-one-7.3-1"), d.p("var/lib/pacman/local/linux-own-7.3-1")).unwrap();
        for f in [IMAGE, SPARE, LTS] {
            remove(&d, f);
        }
        assert_eq!((bad(&d).len(), spare(&d)), (3, names(&[LTS, SPARE])));
        // a unified image is what GRUB does not start
        let d = with_two("linux-one");
        put(&d, PRESET, &format!("{TEXT}default_uki=/efi/EFI/Linux/a.efi\n"));
        assert_eq!(spare(&d), ["/efi/EFI/Linux/a.efi"]);
        remove(&d, "/boot/grub/grub.cfg");
        assert!(bad(&d).len() == 1 && spare(&d).is_empty());
        // systemd-boot says it in its settings; without them it is Labyrinth's own kernel, and when that is not there each may be it
        let d = with_unified_images();
        for k in ["one", "two"] {
            remove(&d, &format!("/boot/EFI/Linux/labyrinth-linux-{k}.efi"));
        }
        assert!(bad(&d).len() == 2 && spare(&d).is_empty());
        put(&d, "/boot/loader/loader.conf", "timeout 3\ndefault labyrinth-linux-two.efi\n");
        assert_eq!(spare(&d), [LABYRINTHS]);
        // the menu's d key comes before that
        let chosen = |name: &str, entry: &str| {
            let variable = format!("/sys/firmware/efi/efivars/{name}-4a67b082-0a4c-41cf-b6c7-440b29bb8c4f");
            put(&d, &variable, "");
            fs::write(at(&d.p(""), &variable), crate::testutil::efi_variable(entry)).unwrap();
            spare(&d)
        };
        let two = LABYRINTHS.replace("one", "two");
        assert_eq!(chosen("LoaderEntryDefault", "Labyrinth-linux-one.efi"), [two]);
        assert_eq!(chosen("LoaderEntryDefault", "labyrinth-linux-t*"), [LABYRINTHS]);
        // with a pattern for both each may be it
        assert!(chosen("LoaderEntryDefault", "labyrinth-*").is_empty());
    }

    /// Before the question of a rollback nobody has /boot mounted in the next system, and at its work it is. Both looks have to name
    /// the same kernel.
    #[test]
    fn what_starts_by_itself_in_another_system_on_this_computer() {
        let d = TempDir::new();
        let (root, running) = (d.p("root"), d.p("running"));
        put(&d, "/root/etc/kernel/cmdline", "root=UUID=1 rootflags=subvol=@ rw\n");
        put(&d, "/root/etc/os-release", "ID=labyrinth\n");
        let kernels = ["linux-cachyos", "linux-cachyos-lts"];
        let first = || by_itself(&root, &running, &kernels);
        let chosen = |at: &str, name: &str, entry: &str| {
            let variable = format!("/{at}/sys/firmware/efi/efivars/{name}-4a67b082-0a4c-41cf-b6c7-440b29bb8c4f");
            put(&d, &variable, "");
            fs::write(d.p(&variable[1..]), crate::testutil::efi_variable(entry)).unwrap();
        };
        assert_eq!(first(), Some("linux-cachyos"), "as the menu's settings are made");
        put(&d, "/running/boot/loader/loader.conf", "default labyrinth-linux-cachyos-lts.efi\n");
        assert_eq!(first(), Some("linux-cachyos-lts"));
        put(&d, "/root/boot/loader/loader.conf", "default labyrinth-linux-cachyos.efi\n");
        assert_eq!(first(), Some("linux-cachyos"), "its own");
        // the firmware is seen in the system that runs. What another system on the computer is chosen by says nothing about these two
        chosen("root", "LoaderEntryDefault", "labyrinth-linux-cachyos-lts.efi");
        assert_eq!(first(), Some("linux-cachyos"));
        chosen("running", "LoaderEntryDefault", "auto-windows");
        assert_eq!(first(), Some("linux-cachyos"));
        chosen("running", "LoaderEntryDefault", "labyrinth-linux-cachyos-lts.efi");
        assert_eq!(first(), Some("linux-cachyos-lts"));
        remove(&d, "/root/boot/loader/loader.conf");
        assert_eq!(first(), Some("linux-cachyos-lts"));
        // the one that was started last, where that is what was chosen; else that says nothing
        chosen("running", "LoaderEntryLastBooted", "labyrinth-linux-cachyos.efi");
        assert_eq!(first(), Some("linux-cachyos-lts"));
        chosen("running", "LoaderEntryDefault", "@saved");
        assert_eq!(first(), Some("linux-cachyos"));
        remove(&d, "/running/sys/firmware/efi/efivars/LoaderEntryLastBooted-4a67b082-0a4c-41cf-b6c7-440b29bb8c4f");
        assert_eq!(first(), Some("linux-cachyos-lts"), "none was yet: by the settings");
        // the one that is preferred comes before each default, and what the firmware has before what the settings have
        put(&d, "/root/boot/loader/loader.conf", "preferred labyrinth-linux-cachyos.efi\ndefault labyrinth-linux-cachyos-lts.efi\n");
        chosen("running", "LoaderEntryDefault", "labyrinth-linux-cachyos-lts.efi");
        assert_eq!(first(), Some("linux-cachyos"));
        chosen("running", "LoaderEntryPreferred", "labyrinth-linux-cachyos-lts.efi");
        assert_eq!(first(), Some("linux-cachyos-lts"));
    }

    /// The menu knows an entry by the name of its file, and takes what a person chose there for a pattern.
    #[test]
    fn an_entry_is_that_of_the_kernel_whose_image_it_starts() {
        let d = TempDir::new();
        put(&d, "/etc/kernel/cmdline", "root=UUID=1 rootflags=subvol=@ rw\n");
        put(&d, "/etc/os-release", "ID=labyrinth\n");
        put(&d, "/etc/mkinitcpio.d/linux-zen.preset", "PRESETS=(default)\ndefault_uki=/boot/EFI/Linux/Mine.EFI\n");
        let first = |default: &str| {
            put(&d, "/boot/loader/loader.conf", &format!("default {default}\n"));
            by_itself(&d.p(""), &d.p(""), &["linux-cachyos", "linux-cachyos-lts", "linux-zen"])
        };
        for (default, base) in [
            ("labyrinth-linux-cachyos.efi", Some("linux-cachyos")),
            ("Labyrinth-Linux-cachyos-lts.efi", Some("linux-cachyos-lts")),
            ("labyrinth-linux-cachyos-l*", Some("linux-cachyos-lts")),
            ("labyrinth-linux-cachyos.???", Some("linux-cachyos")),
            ("mine.efi", Some("linux-zen")),
            ("[lm]ine.efi", Some("linux-zen")),
            // each may be it: one of several, a kernel's that is not there, and what only ends like one
            ("*", None),
            ("labyrinth-linux-cachyos*", None),
            ("labyrinth-linux-zen.efi", None),
            ("labyrinth-my-linux-cachyos.efi", None),
        ] {
            assert_eq!(first(default), base, "{default}");
        }
        // GRUB's entry has the kernel's copy, and only its whole name counts there too
        let d = TempDir::new();
        put(&d, "/boot/grub/grub.cfg", "set default=\"0\"\nlinux /@/boot/vmlinuz-my-linux rw\n");
        assert_eq!(by_itself(&d.p(""), &d.p(""), &["linux", "my-linux"]), Some("my-linux"));
        assert_eq!(by_itself(&d.p(""), &d.p(""), &["linux"]), None);
    }

    #[test]
    fn what_is_spare_is_said_after_its_own_update_and_holds_nobody_back() {
        let d = with_two("linux-one");
        let (root, path) = (d.p(""), d.p("problem.json"));
        let look = |end, targets: &[&str]| {
            let well = super::look(&root, end, &names(targets), Some(&path));
            // programs go by this key, not by the words
            let key = said(&path).and_then(|v| v.get("may_restart").cloned());
            assert_eq!((may_restart(&path), key), (well, (well && sh::exists(&path)).then_some(json!(true))));
            (well, said(&path).map(|v| v["title"].clone()))
        };
        let calm = Some(json!("Some startup files aren't finished"));
        // no room for the fallback image: mkinitcpio says so, in this transaction or in one before
        let log = |then: &str| {
            let begun = "[1970-01-01T00:16:59+0000] [ALPM] transaction started\n";
            put(&d, LOG, &format!("{begun}{}{then}", logged(&[(9, SECOND), (9, TO_SPARE), (10, FULL)], Some(59))));
        };
        log("");
        assert_eq!(bad(&d), unfinished(SPARE));
        assert_eq!(look(End::Whole, &["mkinitcpio"]), (true, calm.clone()));
        assert_eq!(look(End::Unbegun, &[]), (true, calm.clone()), "looked at by hand");
        assert_eq!(look(End::Repaired, &["linux-one"]), (true, None), "tried again: it is not to be had");
        look(End::Whole, &["mkinitcpio"]);
        log("[1970-01-01T01:00:00+0000] [ALPM] transaction started\n");
        assert_eq!(look(End::Whole, &["htop"]), (true, None), "the next update has nothing to do with it");
        assert_eq!(look(End::Whole, &["linux-one"]), (true, calm.clone()));
        assert_eq!(look(End::Cut, &["htop"]), (false, Some(json!("An update didn't finish"))));
        assert_eq!(look(End::Whole, &["htop"]), (true, None));
        // a second kernel
        remove(&d, LTS);
        assert_eq!((look(End::Whole, &["linux-one-headers"]), look(End::Whole, &["linux-lts"])), ((true, None), (true, calm)));
        // and never what the computer starts with
        remove(&d, IMAGE);
        for (end, targets) in [(End::Whole, &["htop"][..]), (End::Repaired, &["linux-one"]), (End::Unbegun, &[])] {
            assert_eq!(look(end, targets), (false, Some(json!("Your computer might not start again"))));
        }
    }

    #[test]
    fn only_a_note_that_says_so_lets_a_restart_pass() {
        let d = TempDir::new();
        assert!(may_restart(&d.p("none")));
        for (note, passes) in [
            (r#"{"may_restart": true}"#, true),
            (r#"{"may_restart": false}"#, false),
            (r#"{"may_restart": "true"}"#, false),
            (r#"{"may_restart": 1}"#, false),
            (r#"{"title": "", "text": "", "command": "", "packages": []}"#, false),
            (r#"{"may_restart": true"#, false),
            ("[true]", false),
            ("", false),
        ] {
            fs::write(d.p("note"), note).unwrap();
            assert_eq!(may_restart(&d.p("note")), passes, "{note}");
        }
    }

    #[test]
    fn a_system_that_starts_next_is_looked_at_where_it_is() {
        let d = with_two("linux-one");
        let log = d.p("another.log");
        assert!(misses(&d.p(""), "/none", &log).is_empty());
        remove(&d, LTS);
        assert!(misses(&d.p(""), "/none", &log).is_empty(), "spare");
        fs::write(&log, logged(&[(0, FROM), (0, TO), (0, FULL)], Some(59))).unwrap();
        assert_eq!(misses(&d.p(""), "/none", &log), [format!("linux-one: {IMAGE} isn't finished")]);
        // on a partition of its own, which is not there now
        put(&d, "/etc/fstab", "UUID=1 / btrfs subvol=@ 0 0\nUUID=2 /boot/ vfat umask=0077 0 2\n");
        assert!(misses(&d.p(""), "/none", &log).is_empty());
        remove(&d, "/usr/lib/modules/7.3-1/vmlinuz");
        assert_eq!(misses(&d.p(""), "/none", &log), ["linux-one: /usr/lib/modules/7.3-1/vmlinuz is missing"]);
    }

    #[test]
    fn secure_boot_wants_the_unified_image_signed() {
        let d = with_unified_images();
        let unsigned = |file: &str| format!("{file} isn't signed");
        fs::create_dir_all(at(&d.p(""), crate::sbctl::KEYS)).unwrap();
        for (on, count) in [("\u{6}\0\0\0\0", 0), ("\u{6}\0\0\0\u{1}", 2)] {
            put(&d, boot::SECURE_BOOT, on);
            assert_eq!(bad(&d).len(), count, "{:?}", bad(&d));
        }
        assert_eq!(bad(&d)[0], unsigned(&format!("linux-one {LABYRINTHS}")));
        let path = at(&d.p(""), LABYRINTHS);
        let mut program = fs::read(&path).unwrap();
        pe::tests::sign(&mut program);
        fs::write(&path, program).unwrap();
        assert_eq!(bad(&d).len(), 1);
        // no keys of ours: another way of signing, which is not looked at
        remove(&d, crate::sbctl::KEYS);
        assert!(bad(&d).is_empty());
    }

    fn said(path: &str) -> Option<Value> {
        fs::read_to_string(path).ok().map(|t| serde_json::from_str(&t).unwrap())
    }

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|n| n.to_string()).collect()
    }

    /// Package NAME 1-1, installed.
    fn put_in(d: &TempDir, name: &str) {
        put(d, &format!("{LOCAL}/{name}-1-1/desc"), &format!("%NAME%\n{name}\n\n"));
        put(d, &format!("{LOCAL}/{name}-1-1/files"), "");
    }

    #[test]
    fn the_note_says_what_to_do_and_goes_when_all_is_well() {
        let d = system();
        let (root, path) = (d.p(""), d.p("problem.json"));
        for name in ["bash", "mesa", "zlib"] {
            put_in(&d, name);
        }
        let look = |end, targets: &[&str]| {
            let well = super::look(&root, end, &names(targets), Some(&path));
            assert_eq!(well, said(&path).is_none());
            assert_eq!(words(&path).is_some(), !well);
            said(&path)
        };
        assert_eq!((look(End::Whole, &["mesa"]), look(End::Unbegun, &["mesa"])), (None, None));
        let short = look(End::Cut, &["zlib", "mesa", "zlib"]).unwrap();
        assert_eq!((&short["title"], &short["command"]), (&json!("An update didn't finish"), &json!("run0 labyrinth-package-hold repair")));
        assert_eq!(short["packages"], json!(["mesa", "zlib"]));
        assert!(!short["text"].as_str().unwrap().contains(" what "), "{short}");
        // one that changed nothing repairs nothing, and a second one that was cut short adds its own
        assert_eq!(look(End::Unbegun, &["mesa"]).unwrap(), short);
        assert_eq!(look(End::Cut, &["bash", "mesa"]).unwrap()["packages"], json!(["bash", "mesa", "zlib"]));
        // a kernel that cannot start is worse
        remove(&d, IMAGE);
        for end in [End::Cut, End::Whole, End::Unbegun] {
            let v = look(end, &[]).unwrap();
            assert_eq!((&v["title"], &v["packages"]), (&json!("Your computer might not start again"), &json!(["bash", "mesa", "zlib"])));
            assert!(
                v["text"]
                    .as_str()
                    .unwrap()
                    .starts_with("The kernel linux-one is missing files that your computer needs to start. Don't restart, shut down"),
                "{v}"
            );
        }
        // The next update repairs that; the hooks for the packages of the ones before have still not run.
        put(&d, IMAGE, "made again");
        let v = look(End::Whole, &["bash", "linux-one"]).unwrap();
        assert_eq!((&v["title"], &v["packages"]), (&short["title"], &json!(["mesa", "zlib"])));
        // (one of them removed)
        assert_eq!(look(End::Whole, &["mesa", "zlib"]), None);
        // of a removal that was cut short nothing is left to repair
        assert_eq!(look(End::Cut, &[]), None);
        // put right without pacman, by hand
        remove(&d, IMAGE);
        assert!(look(End::Whole, &[]).is_some());
        assert!(!super::look(&root, End::Unbegun, &[], None), "it is said where no note is left");
        put(&d, IMAGE, "made again");
        assert_eq!(look(End::Unbegun, &[]), None);
    }

    #[test]
    fn a_restart_takes_the_note_and_not_what_was_left() {
        let d = system();
        in_subvolume(&d, 256);
        let (root, path) = (d.p(""), d.p("problem.json"));
        let look = |end, targets: &[&str]| {
            super::look(&root, end, &names(targets), Some(&path));
            said(&path)
        };
        let restarted = || {
            let _ = fs::remove_file(&path);
            look(End::Repaired, &[])
        };
        assert_eq!(restarted(), None);
        for name in ["bash", "mesa", "zlib"] {
            put_in(&d, name);
        }
        let v = look(End::Cut, &["mesa", "zlib"]).unwrap();
        for _ in 0..2 {
            assert_eq!(restarted().unwrap(), v);
        }
        // in the rescue's shell there is no note, and it is said there too
        assert!(!super::look(&root, End::Unbegun, &[], None));
        // one that is there again is lost no more
        let set = |n: &[&str]| names(n).into_iter().collect();
        Unfinished { left: set(&["mesa", "zlib"]), lost: set(&["mesa", "zlib"]), open: None }.write(&root).unwrap();
        assert_eq!(look(End::Whole, &["mesa"]).unwrap()["packages"], json!(["zlib"]));
        assert_eq!(Unfinished::read(&root), Unfinished { left: set(&["zlib"]), lost: set(&["zlib"]), open: None });
        assert_eq!(restarted().unwrap()["packages"], json!(["zlib"]));
        // a rollback to a snapshot from after the cut one: it is unfinished there too
        in_subvolume(&d, 300);
        assert_eq!(restarted().unwrap()["packages"], json!(["zlib"]));
        // repaired from there, and from the desktop
        assert!(super::look(&root, End::Repaired, &names(&["zlib"]), None));
        assert_eq!((restarted(), Unfinished::read(&root)), (None, Unfinished::default()));
        // what is spare was said after its own update
        remove(&d, SPARE);
        assert_eq!(restarted(), None);
    }

    #[test]
    fn each_change_of_a_package_is_known() {
        let d = system();
        put_in(&d, "mesa");
        let known = || super::known(&d.p(""));
        let (before, at) = (known(), |n: u64| UNIX_EPOCH + Duration::from_secs(n));
        assert_eq!((before.len(), &before), (3, &known()));
        let desc = d.p(&format!("{LOCAL}/mesa-1-1/desc")[1..]);
        // installed again, and killed as it was
        fs::File::options().write(true).open(&desc).unwrap().set_modified(at(5)).unwrap();
        let again = known();
        assert!(again["mesa"] != before["mesa"] && again["linux-one"] == before["linux-one"]);
        fs::remove_file(&desc).unwrap();
        assert!(![&before["mesa"], &again["mesa"]].contains(&&known()["mesa"]));
        fs::rename(d.p(&format!("{LOCAL}/mesa-1-1")[1..]), d.p(&format!("{LOCAL}/mesa-2-1")[1..])).unwrap();
        assert!(known()["mesa"].starts_with("mesa-2-1 "));
    }

    #[test]
    fn names_in_words() {
        assert_eq!([in_words(&["a"]), in_words(&["a", "b"]), in_words(&["a", "b", "c"])], ["a", "a and b", "a, b, and c"]);
        let bad = |kernel: &str, spare| {
            let file = format!("/boot/{kernel}");
            Bad { kernel: kernel.into(), file, how: "".into(), spare, before: false, now: true }
        };
        let text = |bad: &[&Bad], left: &[&str]| {
            let v = note(bad, &[], &names(left), &Ok(vec![]), None);
            format!("{}: {}", v["title"].as_str().unwrap(), v["text"].as_str().unwrap())
        };
        let (one, two, three) = (&bad("one", false), &bad("two", false), &bad("three", true));
        let stay = "Don't restart, shut down, or hibernate until this is fixed.";
        let worst = "Your computer might not start again: The kernel";
        assert_eq!(text(&[one, one, three], &[]), format!("{worst} one is missing files that your computer needs to start. {stay}"));
        assert_eq!(text(&[one, two], &["a"]), format!("{worst}s one and two are missing files that your computer needs to start. {stay}"));
        let away = &Bad { file: boot::BOOT.into(), ..bad("one", false) };
        let text_of_it = format!("{worst} one is missing files that your computer needs to start: /boot isn't mounted. {stay}");
        assert_eq!(text(&[away], &[]), text_of_it);
        let calm = "Some startup files aren't finished: The update couldn't finish /boot/three. Your computer still starts normally.";
        assert_eq!(text(&[three], &[]), calm);
        let before = Bad { before: true, ..bad("four", true) };
        let same = "Your computer still starts normally.";
        let with = "Until that's fixed, your computer starts with the kernel from before the update.";
        assert_eq!(text(&[&before], &[]), calm.replace(same, with).replace("three", "four"));
        assert_eq!(text(&[three], &["a"]), format!("An update didn't finish: Some apps might be only partly updated. {stay}"));
        // a partition that is not mounted: by itself no reason against a restart, and /boot is not said twice
        let with = |bad: &[&Bad], left: &[&str], dirs: &[&str]| {
            let v = note(bad, &[], &names(left), &Ok(dirs.to_vec()), None);
            (format!("{}: {}", v["title"].as_str().unwrap(), v["text"].as_str().unwrap()), v["may_restart"] == true)
        };
        let efi = "The partition for /efi, which your computer starts from, isn't mounted, so updates can't reach it.";
        assert_eq!(with(&[], &[], &["/efi"]), (format!("A startup partition isn't mounted: {efi}"), true));
        assert_eq!(with(&[three], &[], &["/efi"]), (format!("{calm} {efi}"), true));
        assert_eq!(with(&[away], &[], &["/boot"]), (text_of_it.clone(), false));
        assert_eq!(with(&[away], &[], &["/boot", "/efi"]), (text_of_it.replace(stay, &format!("{efi} {stay}")), false));
        // an fstab that cannot be read is serious, and /boot is not called missing then
        let v = note(&[away], &[], &[], &Err("/etc/fstab can't be read (x)".into()), None);
        let text = v["text"].as_str().unwrap();
        assert!(text.starts_with("/etc/fstab can't be read (x), so ") && text.ends_with(stay), "{text}");
        assert_eq!((v["title"].as_str(), v["may_restart"].is_null()), (Some("Your computer might not start again"), true));
        let v = note(&[one, away], &[], &[], &Err("/etc/fstab can't be read (x)".into()), None);
        let text = v["text"].as_str().unwrap();
        assert!(
            text.starts_with("The kernel one is missing files that your computer needs to start. /etc/fstab can't be read (x), so "),
            "{text}"
        );
        // no snapshot: by itself its own title and command, and never what makes another one mild or serious
        let unsaved = |bad: &[&Bad], dirs: &[&str]| {
            let v = note(bad, &[], &[], &Ok(dirs.to_vec()), Some("full"));
            assert!(
                v["text"].as_str().unwrap().ends_with(" before your apps were last changed: full. You can't go back to before that."),
                "{v}"
            );
            (v["title"].as_str().unwrap().to_string(), v["command"].as_str().unwrap().to_string(), v["may_restart"] == true)
        };
        let it = |title: &str, command: &str, mild| (title.to_string(), command.to_string(), mild);
        assert_eq!(unsaved(&[], &[]), it("This update has no restore point", snapshot::COMMAND, true));
        assert_eq!(unsaved(&[three], &[]), it("Some startup files aren't finished", &command(), true));
        assert_eq!(unsaved(&[], &["/efi"]), it("A startup partition isn't mounted", &command(), true));
        assert_eq!(unsaved(&[one], &[]), it("Your computer might not start again", &command(), false));
    }

    /// Package NAME 2-1 as pacman leaves it when it is killed while it unpacks it.
    fn cut_in(d: &TempDir, name: &str) {
        put(d, &format!("{LOCAL}/{name}-2-1/mtree"), "");
    }

    #[test]
    fn a_half_unpacked_package_is_named_until_it_is_installed_again() {
        let d = system();
        let (root, path) = (d.p(""), d.p("problem.json"));
        let look = |end| {
            super::look(&root, end, &[], Some(&path));
            said(&path)
        };
        assert_eq!((half(&root), look(End::Whole)), (vec![], None));
        // (what is no folder is no package, to pacman either)
        put(&d, &format!("{LOCAL}/yasm-1-1"), "");
        assert_eq!((half(&root), installed(&root)), (vec![], names(&["linux-one", "linux-one-headers"])));
        cut_in(&d, "lib32-mesa");
        // `desc` is written first
        put(&d, &format!("{LOCAL}/zlib-1:1.3-4/desc"), "%NAME%\nzlib\n");
        let v = look(End::Whole).unwrap();
        assert_eq!(v["title"], "Your computer might not start again");
        assert!(v["text"].as_str().unwrap().starts_with("An update stopped while it was installing lib32-mesa and zlib. "), "{v}");
        // a repair that was killed after it had taken one out
        set_aside(&root, &names(&["zlib"])).unwrap();
        assert_eq!(installed(&root), ["lib32-mesa", "linux-one", "linux-one-headers"]);
        assert_eq!(look(End::Unbegun).unwrap(), v);
        // pacman has installed them again
        remove(&d, &format!("{LOCAL}/lib32-mesa-2-1"));
        for name in ["lib32-mesa", "zlib"] {
            put_in(&d, name);
        }
        assert_eq!(look(End::Whole), None);
        assert!(!sh::exists(&at(&root, ASIDE)), "so that nobody misses zlib when it is removed one day");
    }

    #[test]
    fn a_package_whose_entry_was_cut_short_is_half_there() {
        let d = system();
        let is_half = |desc: &str, files: Option<&str>| {
            put(&d, &format!("{LOCAL}/zlib-1-1/desc"), desc);
            let path = format!("{LOCAL}/zlib-1-1/files");
            match files {
                Some(text) => put(&d, &path, text),
                None => remove(&d, &path),
            }
            half(&d.p("")) == ["zlib"]
        };
        let (desc, files) = ("%NAME%\nzlib\n\n%SIZE%\n9\n\n", "%FILES%\nusr/\nusr/lib/\nusr/lib/z\n\n");
        assert!(!is_half(desc, Some(files)));
        assert!(!is_half(desc, Some(&format!("{files}%BACKUP%\netc/z\t0\n\n"))));
        // a full disk or a power cut in the middle of either, or before its first byte is on the disk
        for cut in 0..files.len() {
            assert!(is_half(desc, Some(&files[..cut])), "{:?}", &files[..cut]);
        }
        for cut in ["", "%NAME%\nzl", "%NAME%\nzlib\n"] {
            assert!(is_half(cut, Some(files)), "{cut:?}");
        }
        assert!(is_half(desc, None));
        // one that only needs others has no files and no size
        assert!(!is_half("%NAME%\nzlib\n\n%DEPENDS%\na\n\n", Some("")));
        assert!(!is_half("%NAME%\nzlib\n\n%DESC%\nsays %SIZE%\n\n", Some("")));
    }

    /// Package NAME 1-1 with FILES, installed at that second.
    fn owns(d: &TempDir, name: &str, second: u32, files: &str) {
        put(d, &format!("{LOCAL}/{name}-1-1/desc"), &format!("%NAME%\n{name}\n\n%INSTALLDATE%\n{second}\n\n"));
        put(d, &format!("{LOCAL}/{name}-1-1/files"), &format!("%FILES%\n{files}\n\n%BACKUP%\netc/{name}\t0\n\n"));
    }

    #[test]
    fn a_file_that_moved_to_another_package() {
        let d = system();
        owns(&d, "gcc-libs", 100, "usr/\nusr/lib/\nusr/lib/a\nusr/lib/b");
        owns(&d, "libgcc", 200, "usr/\nusr/lib/\nusr/lib/a");
        owns(&d, "zlib", 200, "usr/\nusr/lib/\nusr/lib/z");
        assert_eq!(moved(&d.p("")), ["libgcc"]);
        // both came in the same transaction
        owns(&d, "gcc-libs", 200, "usr/\nusr/lib/\nusr/lib/a\nusr/lib/b");
        assert!(moved(&d.p("")).is_empty());
    }

    /// What pacman does when it is run with ARGV and ends with CODE: with 0 it has installed what it was asked for.
    fn installs(d: &TempDir, argv: &[&str], code: i32) -> i32 {
        assert!(!sh::exists(&d.p(&PACMAN_LOCK[1..])), "pacman takes its lock itself");
        // (the kernel stays the one it is)
        for name in argv.iter().skip(2).filter(|n| code == 0 && !n.starts_with("--") && !n.contains('/') && **n != "linux-one") {
            for (_, folder) in entries(&d.p(""), LOCAL).into_iter().filter(|p| p.0 == **name) {
                assert!(is_whole(&folder), "pacman refuses to install it again");
                fs::remove_dir_all(folder).unwrap();
            }
            put_in(d, name);
        }
        code
    }

    /// What D knows after a restart of an update that was cut short: the packages LEFT, and those LOST.
    fn cut_short(d: &TempDir, left: &[&str], lost: &[&str]) {
        let set = |n: &[&str]| names(n).into_iter().collect();
        Unfinished { left: set(left), lost: set(lost), open: None }.write(&d.p("")).unwrap();
        let _ = fs::remove_file(d.p("problem.json"));
    }

    /// `repair` with that PACMAN: its exit code and what pacman was asked.
    fn repaired_by(d: &TempDir, pacman: &dyn Fn(&[&str]) -> i32, stopped: &dyn Fn() -> bool) -> (i32, Vec<String>) {
        let known = || names(&["bash", "bash-old", "libgcc", "linux-one", "mesa", "mesa-old", "needed", "zlib", "zlib-old"]);
        repaired_with(d, pacman, stopped, &known, true)
    }

    /// The same with the packages KNOWN to the repositories, and the answer YES to whether to go on with new lists ("?" in what was
    /// asked).
    fn repaired_with(
        d: &TempDir,
        pacman: &dyn Fn(&[&str]) -> i32,
        stopped: &dyn Fn() -> bool,
        known: &dyn Fn() -> Vec<String>,
        yes: bool,
    ) -> (i32, Vec<String>) {
        let (root, path) = (d.p(""), d.p("problem.json"));
        let whole = left(&root, &path).is_empty() && moved(&root).is_empty() && look(&root, End::Unbegun, &[], None);
        let asked = std::cell::RefCell::new(vec![]);
        let run = |argv: &[&str], snapshot: bool| {
            if argv[0] == "mount" {
                asked.borrow_mut().push(argv.join(" "));
                return pacman(argv);
            }
            // one of a damaged system would be the one that `last-update` goes back to
            assert_eq!(snapshot, whole || argv[1] == "-Sy", "{argv:?}");
            asked.borrow_mut().push(argv[1..].join(" "));
            pacman(argv)
        };
        // the new one says that it replaces the old one, or one of the two that it cannot be beside the other, or both do
        let offers = |of: &[&str]| {
            let offer = |name: &str, replaces: &[&str], conflicts: &[&str]| Offer {
                name: name.into(),
                replaces: names(replaces),
                conflicts: names(conflicts),
            };
            let all = [
                offer("bash-old", &[], &["bash"]),
                offer("libgcc", &[], &["needed"]),
                offer("mesa", &["mesa-old"], &[]),
                offer("needed", &[], &["libgcc"]),
                offer("zlib", &[], &["zlib-old"]),
            ];
            all.into_iter().filter(|o| of.contains(&o.name.as_str())).collect()
        };
        let again = || {
            asked.borrow_mut().push("?".into());
            yes
        };
        let look = |end, targets: &[String]| look(&root, end, targets, Some(&path));
        let told = std::cell::RefCell::new(String::new());
        let say = |line: &str| *told.borrow_mut() += &format!("{line}\n");
        // what a test has put in /brought/NAME, a file a line; without that folder's `there` nothing can be had
        let files = |of: &[&str]| {
            let list = |n: &&str| fs::read_to_string(at(&root, &format!("/brought/{n}"))).unwrap_or_default();
            let all = of.iter().flat_map(|n| list(n).lines().map(|f| (n.to_string(), f.to_string())).collect::<Vec<_>>());
            (!sh::exists(&at(&root, "/brought/nothing"))).then(|| all.collect())
        };
        let brings = |of: &[&str]| [&names(of)[..], &names(&["libgcc"])[..]].concat();
        let around =
            Around { known, offers: &offers, brings: &brings, files: &files, run: &run, stopped, again: &again, look: &look, say: &say };
        let code = repair(&root, &path, &around);
        put(d, "/told", &told.take());
        (code, asked.into_inner())
    }

    fn repaired(d: &TempDir, code: i32) -> (i32, Vec<String>) {
        repaired_by(d, &|argv| installs(d, argv, code), &|| false)
    }

    /// The names of what is in the folder PATH.
    fn there(d: &TempDir, path: &str) -> Vec<String> {
        entries(&d.p(""), path).into_iter().map(|p| p.1.file_name().unwrap().to_str().unwrap().to_string()).collect()
    }

    #[test]
    fn the_repair_installs_again_what_was_left_undone() {
        let d = system();
        // nothing is known to be wrong
        assert_eq!(repaired(&d, 0), (0, names(&["-Su"])));
        remove(&d, IMAGE);
        let (first, second) = ("-Su linux-one", "-Sy");
        assert_eq!(repaired(&d, 1), (1, names(&[first, "?", second])), "without a network the lists stay");
        // pacman ends with 0 also when no image could be made
        assert_eq!(repaired_by(&d, &|_| 0, &|| false), (1, names(&[first])));
        assert_eq!(said(&d.p("problem.json")).unwrap()["title"], "Your computer might not start again");
        put(&d, IMAGE, "made again");
        // the packages whose hooks have not run, and then those that had not come; one of them comes with another. What is in no
        // repository is left, but for one that the update replaced.
        for name in ["bash", "mesa-old", "mine", "old"] {
            put_in(&d, name); // (mesa takes the place of mesa-old: pacman would keep one that it is asked for)
        }
        cut_short(&d, &["bash", "linux-one", "mesa", "mesa-old", "mine", "needed", "old"], &[]);
        let with_needed = |argv: &[&str]| {
            if argv[1] == "-Su" {
                put_in(&d, "needed");
                remove(&d, &format!("{LOCAL}/old-1-1"));
            }
            installs(&d, argv, 0)
        };
        assert_eq!(repaired(&d, 1).0, 1);
        let all = json!(["bash", "linux-one", "mesa", "mesa-old", "mine", "needed", "old"]);
        assert_eq!(said(&d.p("problem.json")).unwrap()["packages"], all, "a repair that failed has done none of them");
        let asks = names(&["-Su bash linux-one", "-S mesa"]);
        assert_eq!(repaired_by(&d, &with_needed, &|| false), (1, asks));
        assert_eq!(said(&d.p("problem.json")).unwrap()["packages"], json!(["mine"]));
        // nobody is to install the one that was replaced
        let by_hand = "Install it again from where you got it: pacman -U --overwrite '*' FILE\n";
        let told = || fs::read_to_string(d.p("told")).unwrap();
        assert!(told().ends_with(&format!("mine isn't in any repository. {by_hand}")) && !told().contains("old is"), "{}", told());
        assert_eq!(repaired(&d, 0), (1, names(&["-Su"])), "and it is still named");
        assert_eq!(told(), format!("mine isn't in any repository. {by_hand}"));
    }

    /// What lies in the way of the packages that were cut short is overwritten, and nothing else: pacman stops at a file of the
    /// person's own where another package brings one.
    #[test]
    fn only_the_files_of_what_was_cut_short_are_overwritten() {
        let d = system();
        // `bash` is whole, but zlib gave it a file and bash did not come; pacman was killed in `zlib`
        owns(&d, "bash", 100, "usr/\nusr/bin/\nusr/bin/bash\nusr/share/\nusr/share/a, b");
        cut_in(&d, "zlib");
        cut_short(&d, &["bash", "zlib"], &[]);
        put(&d, "/brought/bash", "usr/bin/bash\nusr/bin/given\nusr/share/a, b\nusr/share/not-there\nusr/share/[x], y*");
        put(&d, "/brought/zlib", "usr/bin/z\nusr/lib/zlib/1/a\nusr/lib/zlib/2\nusr/share/link\nusr/share/linked/\nusr/share/folder/");
        for file in
            ["bin/bash", "bin/given", "share/a, b", "share/[x], y*", "bin/z", "lib/zlib/1/a", "lib/zlib/2", "share/folder/in", "bin/mine"]
        {
            put(&d, &format!("/usr/{file}"), "");
        }
        for link in ["link", "linked"] {
            std::os::unix::fs::symlink("/usr", d.p(&format!("usr/share/{link}"))).unwrap();
        }
        // Not one that is not there, one that bash has already, or a folder. usr/lib is in no installed package here: all in it is zlib's.
        let over = "-Su --overwrite usr/bin/given,usr/bin/z,usr/lib/*,usr/share/?x]? y?,usr/share/link,usr/share/linked/";
        assert_eq!(repaired(&d, 0), (0, names(&[&format!("{over} bash zlib")])));
        let told = || fs::read_to_string(d.p("told")).unwrap();
        assert_eq!(told(), "Files that are in the way of the unfinished update will be overwritten, even if they're your own.\n");
        // all there, with nothing in the way: nothing is overwritten, and nothing said of it
        cut_short(&d, &["bash"], &[]);
        put(&d, "/brought/bash", "usr/bin/bash");
        owns(&d, "bash", 100, "usr/\nusr/bin/\nusr/bin/bash");
        assert_eq!((repaired(&d, 0), told()), ((0, names(&["-Su bash"])), String::new()));
        // no note: the file can be one that zlib had and that goes to any other package that comes
        owns(&d, "bash", 100, "usr/\nusr/bin/\nusr/bin/bash");
        cut_in(&d, "zlib");
        put(&d, "/brought/zlib", "usr/bin/z");
        put(&d, "/brought/libgcc", "usr/bin/given");
        assert_eq!(repaired(&d, 0), (0, names(&["-Su --overwrite usr/bin/given,usr/bin/z zlib"])));
        assert!(
            told().starts_with("Files that are in the way of the packages that are being installed now will be overwritten"),
            "{}",
            told()
        );
        cut_in(&d, "zlib");
        cut_short(&d, &["zlib"], &[]);
        assert_eq!(repaired(&d, 0), (0, names(&["-Su --overwrite usr/bin/z zlib"])));
    }

    /// The versions of the first lists count with new ones too: a file can have gone to another package between the two. And without the
    /// packages nothing is changed.
    #[test]
    fn a_file_of_the_first_lists_version_may_be_overwritten_with_new_ones_too() {
        let d = system();
        cut_in(&d, "zlib");
        cut_short(&d, &["zlib"], &[]);
        put(&d, "/usr/lib/z", "");
        put(&d, "/brought/zlib", "usr/lib/z");
        let over = "-Su --overwrite usr/lib/* zlib";
        let new_lists = |argv: &[&str]| {
            if argv[1] == "-Sy" {
                put(&d, "/brought/zlib", "usr/lib/other");
                return 0;
            }
            1
        };
        assert_eq!(repaired_by(&d, &new_lists, &|| false), (1, names(&[over, "?", "-Sy", over])));
        put(&d, "/brought/nothing", "");
        assert_eq!(repaired(&d, 0), (1, names(&["?", "-Sy"])), "they cannot be had");
        assert_eq!(there(&d, LOCAL).iter().filter(|n| n.starts_with("zlib")).count(), 1, "and it is still known");
        fs::remove_file(d.p("brought/nothing")).unwrap();
        put(&d, "/brought/zlib", "usr/lib/z");
        assert_eq!(repaired(&d, 0), (0, names(&[over])));
        // the version that is there counts as well when the first lists' is not to be had: it left the database for the repair
        owns(&d, "bash", 100, "usr/lib/z");
        owns(&d, "zlib", 200, "usr/lib/z");
        cut_short(&d, &["zlib"], &[]);
        put(&d, "/brought/zlib", "usr/lib/other");
        put(&d, "/brought/nothing", "");
        let new_lists = |argv: &[&str]| {
            let _ = fs::remove_file(d.p("brought/nothing"));
            installs(&d, argv, 0)
        };
        assert_eq!(repaired_by(&d, &new_lists, &|| false), (0, names(&["?", "-Sy", over])));
    }

    /// The kernel takes no single argument of 128 KiB, and a kernel's package has thousands of files.
    #[test]
    fn many_files_are_several_arguments() {
        let d = system();
        owns(&d, "bash", 100, "usr/\nusr/bin/");
        let files: Vec<String> = (0..1500).map(|n| format!("usr/bin/{n:0>150}")).collect();
        files.iter().for_each(|f| put(&d, &format!("/{f}"), ""));
        let over = in_the_way(&d.p(""), &files.iter().map(|f| ("zlib".into(), f.clone())).collect());
        assert!(over.len() == 3 && over.iter().all(|o| o.len() <= 100_000), "{:?}", over.iter().map(String::len).collect::<Vec<_>>());
        assert_eq!(over.join(",").split(',').collect::<Vec<_>>(), files);
    }

    /// The EFI partition beside /boot: the note says it, and the repair mounts it and installs nothing.
    #[test]
    fn the_efi_partition_is_mounted_too() {
        let d = system();
        let (root, path) = (d.p(""), d.p("problem.json"));
        let fstab = |options: &str| put(&d, "/etc/fstab", &format!("UUID=1 / btrfs subvol=/@ 0 0\nUUID=2 /efi vfat {options} 0 2\n"));
        for by_hand in ["noauto", "umask=0077,x-systemd.automount"] {
            fstab(by_hand);
            assert!(look(&root, End::Unbegun, &[], Some(&path)));
            assert!(!sh::exists(&path), "{by_hand}");
        }
        fstab("umask=0077");
        assert!(look(&root, End::Unbegun, &[], Some(&path)), "it is no reason against a restart");
        assert!(may_restart(&path) && words(&path).unwrap().1.starts_with("The partition for /efi"));
        assert_eq!(repaired_by(&d, &|_| 32, &|| false), (1, names(&["mount /efi"])));
        assert!(fs::read_to_string(d.p("told")).unwrap().starts_with("Couldn't mount /efi."));
        assert_eq!(repaired_by(&d, &|_| 130, &|| true).0, 130, "Ctrl+C");
        let mounts = |_: &[&str]| {
            remove(&d, "/etc/fstab");
            0
        };
        assert_eq!(repaired_by(&d, &mounts, &|| false), (0, names(&["mount /efi"])));
        assert!(!sh::exists(&path));
        // a kernel that misses something is repaired without it
        fstab("umask=0077");
        remove(&d, IMAGE);
        let pacman = |argv: &[&str]| {
            if argv[0] == "mount" {
                return 32;
            }
            put(&d, IMAGE, "made again");
            0
        };
        assert_eq!(repaired_by(&d, &pacman, &|| false), (1, names(&["mount /efi", "-Su linux-one"])));
        assert!(may_restart(&path) && sh::exists(&path), "that one is still away");
    }

    /// With /boot not mounted pacman would write into the folder below it once more.
    #[test]
    fn the_repair_mounts_boot_first() {
        let d = system();
        put(&d, "/etc/fstab", "UUID=1 / btrfs subvol=/@ 0 0\nUUID=2 /boot vfat umask=0077 0 2\n");
        assert_eq!(repaired_by(&d, &|_| 32, &|| false), (1, names(&["mount /boot"])));
        let told = || fs::read_to_string(d.p("told")).unwrap();
        assert!(told().starts_with("Couldn't mount /boot.") && told().contains("labyrinth-rescue on the USB stick"), "{}", told());
        assert_eq!((repaired_by(&d, &|_| 130, &|| true), told()), ((130, names(&["mount /boot"])), "".into()), "Ctrl+C");
        // (nothing is mounted in a test: without that line /boot counts as there, and it has the files from before)
        let mounts = |argv: &[&str]| {
            if argv[0] == "mount" {
                remove(&d, "/etc/fstab");
                remove(&d, IMAGE);
            } else {
                put(&d, IMAGE, "made again");
            }
            0
        };
        assert_eq!(repaired_by(&d, &mounts, &|| false), (0, names(&["mount /boot", "-Su linux-one"])));
        assert!(!sh::exists(&d.p("problem.json")));
        // what an update made meanwhile lies below the partition, and what is on it can look whole all the same
        put(&d, "/etc/fstab", "UUID=1 / btrfs subvol=/@ 0 0\nUUID=2 /boot vfat umask=0077 0 2\n");
        let whole = |argv: &[&str]| {
            if argv[0] == "mount" {
                remove(&d, "/etc/fstab");
            }
            0
        };
        assert_eq!(repaired_by(&d, &whole, &|| false), (0, names(&["mount /boot", "-Su linux-one"])));
    }

    #[test]
    fn a_package_that_was_lost_comes_back_as_it_was() {
        // with those that are there: `-Su` would bring it for one that needs it, and it would go with that one
        let d = system();
        put_in(&d, "bash");
        cut_short(&d, &["bash", "mesa", "zlib"], &["gone", "zlib"]);
        assert_eq!(repaired(&d, 0), (0, names(&["-Su bash zlib", "-S mesa"])));
        // one that the update replaces does not come back in the way of the new one, and is not missed
        let d = system();
        cut_short(&d, &["mesa", "mesa-old"], &["mesa-old"]);
        assert_eq!(repaired(&d, 0), (0, names(&["-Su", "-S mesa"])));
        assert_eq!(there(&d, LOCAL), ["linux-one-7.3-1", "linux-one-headers-7.3-1", "mesa-1-1"]);
    }

    #[test]
    fn a_package_that_went_for_another_one_is_not_lost() {
        for (new, old) in [("bash", "bash-old"), ("mesa", "mesa-old"), ("zlib", "zlib-old")] {
            // the power took the end of pacman's log, which said that the old one was removed
            for there_already in [true, false] {
                let d = system();
                if there_already {
                    put_in(&d, new);
                }
                cut_short(&d, &[old, new], &[old]);
                let (first, second) = (format!("-Su {new}"), format!("-S {new}"));
                let asks = if there_already { vec![first] } else { vec!["-Su".into(), second] };
                assert_eq!(repaired(&d, 0), (0, asks), "{new}");
                assert!(installed(&d.p("")).contains(&new.to_string()) && !installed(&d.p("")).contains(&old.to_string()), "{new}");
            }
            // but one that is there stays, and so does one that was lost beside nothing that takes its place
            let d = system();
            put_in(&d, new);
            put_in(&d, old);
            cut_short(&d, &[old, new], &[]);
            assert_eq!(repaired(&d, 0), (0, names(&[&format!("-Su {new} {old}")])));
            cut_short(&d, &[old], &[old]);
            assert_eq!(repaired(&d, 0), (0, names(&[&format!("-Su {old}")])));
        }
        // both were there, and the power came when the old one was gone and the new version of the other one had not come: pacman would
        // refuse to install the two
        for (new, old) in [("mesa", "mesa-old"), ("zlib", "zlib-old")] {
            let d = system();
            cut_short(&d, &[old, new], &[old, new]);
            assert_eq!(repaired(&d, 0), (0, names(&[&format!("-Su {new}")])));
        }
        // it does so when each of them says it of the other one, and somebody has to choose
        let d = system();
        cut_short(&d, &["libgcc", "needed"], &["libgcc", "needed"]);
        assert_eq!(repaired(&d, 0), (0, names(&["-Su libgcc needed"])));
    }

    #[test]
    fn only_what_has_come_leaves_the_note() {
        // "foo is in IgnorePkg. Install anyway?" no: pacman goes on without it, and ends with 0
        let d = system();
        let says_no = |argv: &[&str]| installs(&d, &argv.iter().filter(|a| **a != "zlib").copied().collect::<Vec<_>>(), 0);
        for lost in [&[][..], &["zlib"]] {
            cut_short(&d, &["bash", "zlib"], lost);
            assert_eq!(repaired_by(&d, &says_no, &|| false).0, 1, "{lost:?}");
            assert_eq!(noted(&d.p("problem.json")), ["zlib"], "{lost:?}");
            remove(&d, &format!("{LOCAL}/bash-1-1"));
        }
        // half there again, or still: the same
        let halves = |argv: &[&str]| {
            let code = installs(&d, &argv.iter().filter(|a| **a != "zlib").copied().collect::<Vec<_>>(), 0);
            cut_in(&d, "zlib");
            code
        };
        assert_eq!(repaired_by(&d, &halves, &|| false).0, 1);
        assert_eq!(noted(&d.p("problem.json")), ["zlib"]);
        assert_eq!((repaired(&d, 0).0, said(&d.p("problem.json"))), (0, None));
    }

    #[test]
    fn a_package_from_a_file_that_is_not_there_is_named_once() {
        // `pacman -U one mine`, killed before `mine`: pacman does not know it, so no `pacman -R mine` could take it out of the note
        let d = system();
        put_in(&d, "own");
        for lost in [&[][..], &["mine"]] {
            cut_short(&d, &["bash", "mine", "own"], lost);
            assert_eq!(repaired(&d, 1).0, 1);
            assert_eq!(noted(&d.p("problem.json")), ["bash", "own"], "also when nothing else came");
        }
        assert_eq!(repaired(&d, 0).0, 1);
        assert_eq!(noted(&d.p("problem.json")), ["own"], "that one is there, and its hooks have not run");
        // without lists nobody knows whose they are
        cut_short(&d, &["mine"], &[]);
        assert_eq!(repaired_with(&d, &|_| 1, &|| false, &Vec::new, false).0, 1);
        assert_eq!(noted(&d.p("problem.json")), ["mine"]);
    }

    #[test]
    fn new_lists_are_fetched_when_the_old_ones_do_not_do() {
        let d = system();
        cut_in(&d, "zlib");
        let fetched = std::cell::Cell::new(false);
        let pacman = |argv: &[&str]| {
            fetched.set(fetched.get() || argv[1] == "-Sy");
            installs(&d, argv, i32::from(!fetched.get()))
        };
        let again = "-Su zlib";
        let known = || names(&["bash", "zlib"]);
        // pacman ends with 1 as well when a person says no to it
        assert_eq!(repaired_with(&d, &pacman, &|| false, &known, false), (1, names(&[again, "?"])));
        assert_eq!(repaired_by(&d, &pacman, &|| false), (0, names(&[again, "?", "-Sy", again])));
        assert_eq!(there(&d, LOCAL), ["linux-one-7.3-1", "linux-one-headers-7.3-1", "zlib-1-1"]);
        // What the first step has brought is not taken out again when the second one fails, whatever version it is.
        put(&d, "/problem.json", r#"{"packages": ["mesa", "zlib"]}"#);
        remove(&d, &format!("{LOCAL}/zlib-1-1"));
        cut_in(&d, "zlib");
        fetched.set(false);
        let pacman = |argv: &[&str]| {
            fetched.set(fetched.get() || argv[1] == "-Sy");
            installs(&d, argv, i32::from(argv[1] == "-S" && !fetched.get()))
        };
        let asks = names(&[again, "-S mesa", "?", "-Sy", "-Su", "-S mesa"]);
        assert_eq!(repaired_by(&d, &pacman, &|| false), (0, asks));
        assert_eq!((there(&d, LOCAL).len(), there(&d, ASIDE)), (4, vec![]));
        // or there are none: nothing to ask about
        cut_in(&d, "bash");
        fetched.set(false);
        let known = || if fetched.get() { known() } else { vec![] };
        assert_eq!(repaired_with(&d, &|_| 1, &|| false, &known, false), (1, names(&["-Sy"])), "no network");
        assert_eq!((half(&d.p("")), there(&d, ASIDE)), (names(&["bash"]), vec![]), "which says nothing about the package");
        cut_short(&d, &["mesa"], &[]);
        remove(&d, &format!("{LOCAL}/bash-2-1"));
        assert_eq!(repaired_with(&d, &|_| 1, &|| false, &known, false), (1, names(&["-Sy"])));
        assert_eq!(noted(&d.p("problem.json")), ["mesa"], "and none of them has come");
        cut_short(&d, &[], &[]);
        cut_in(&d, "bash");
        assert_eq!(repaired_with(&d, &pacman, &|| false, &known, false), (0, names(&["-Sy", "-Su bash"])));
    }

    #[test]
    fn a_half_unpacked_package_leaves_the_database_for_the_repair() {
        let d = system();
        cut_in(&d, "zlib");
        let all = ["linux-one-7.3-1", "linux-one-headers-7.3-1", "zlib-2-1"];
        // not while another one is at it; a killed one's lock is no reason
        put(&d, PACMAN_LOCK, "");
        let open = fs::File::open(at(&d.p(""), PACMAN_LOCK)).unwrap();
        assert_eq!(repaired(&d, 1), (1, vec![]));
        drop(open);
        let ask = "-Su zlib";
        let fails = |_: &[&str]| {
            assert_eq!((there(&d, LOCAL).len(), there(&d, ASIDE)), (2, names(&["zlib-2-1"])));
            1
        };
        assert_eq!(repaired_by(&d, &fails, &|| false), (1, names(&[ask, "?", "-Sy"])));
        assert_eq!(there(&d, LOCAL), all, "it did not come: as before");
        // also when pacman was killed and has left its lock
        let killed = |argv: &[&str]| {
            assert!(!sh::exists(&at(&d.p(""), PACMAN_LOCK)), "{argv:?}");
            put(&d, PACMAN_LOCK, "");
            137
        };
        assert_eq!(repaired_by(&d, &killed, &|| false).0, 1);
        assert_eq!(there(&d, LOCAL), all);
        assert!(!sh::exists(&at(&d.p(""), ASIDE)));
        // stopped: then pacman says that all is well, or not. While the lists are fetched too.
        put(&d, "/problem.json", "{}");
        for code in [0, 1] {
            assert_eq!(repaired_by(&d, &|_| code, &|| true), (130, names(&[ask])));
        }
        let count = std::cell::Cell::new(0);
        let later = || count.replace(count.get() + 1) > 0;
        assert_eq!(repaired_by(&d, &|argv| i32::from(argv[1] != "-Sy"), &later), (130, names(&[ask, "?", "-Sy"])));
        assert_eq!((there(&d, LOCAL).len(), said(&d.p("problem.json"))), (3, Some(json!({}))), "nobody looked");
        put(&d, "/problem.json", r#"{"packages": ["mesa"]}"#);
        assert_eq!(repaired_by(&d, &|_| 0, &|| true), (130, names(&[ask])), "and it does not go on to those that had not come");
        remove(&d, "/problem.json");
        // one that was killed had it out
        set_aside(&d.p(""), &names(&["zlib"])).unwrap();
        assert_eq!(repaired(&d, 0), (0, names(&[ask])));
        assert_eq!(there(&d, LOCAL), ["linux-one-7.3-1", "linux-one-headers-7.3-1", "zlib-1-1"]);
        assert!(!sh::exists(&at(&d.p(""), ASIDE)));
        // one that a file moved to, also when no note tells of it
        owns(&d, "gcc-libs", 100, "usr/lib/a");
        owns(&d, "libgcc", 200, "usr/lib/a");
        assert_eq!(repaired(&d, 0), (0, names(&["-Su libgcc"])));
        // but not out when it would not come back
        owns(&d, "mine", 300, "usr/lib/a");
        let still = |_: &[&str]| {
            assert_eq!((there(&d, ASIDE), there(&d, LOCAL).contains(&"mine-1-1".to_string())), (names(&["libgcc-1-1"]), true));
            1
        };
        owns(&d, "libgcc", 200, "usr/lib/a");
        assert_eq!(repaired_by(&d, &still, &|| false).0, 1);
        for name in ["libgcc", "mine"] {
            remove(&d, &format!("{LOCAL}/{name}-1-1"));
        }
        // a half unpacked one that is in no repository is left out, for a person to install it, and named until then
        cut_in(&d, "mine");
        for _ in 0..2 {
            assert_eq!(repaired(&d, 0), (1, names(&["-Su"])));
            assert_eq!((there(&d, ASIDE), half(&d.p(""))), (names(&["mine-2-1"]), names(&["mine"])));
            let told = fs::read_to_string(d.p("told")).unwrap();
            assert!(told.starts_with("mine isn't ") && told.ends_with(&format!("delete {}/mine-2-1\n", at(&d.p(""), ASIDE))), "{told}");
        }
        put_in(&d, "mine");
        assert_eq!(repaired(&d, 0), (0, names(&["-Su"])));
        assert!(!sh::exists(&at(&d.p(""), ASIDE)));
    }
}
