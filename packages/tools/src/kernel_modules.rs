//! labyrinth-kernel-modules: an update that replaces a kernel leaves its modules usable as long as the computer runs it or can start
//! with it. Its help is src/doc/labyrinth-kernel-modules.txt.
//!
//! pacman deletes /usr/lib/modules/<version> with the old version of a kernel's package. The old kernel runs on until the
//! restart, but from then on it finds no module that it has not loaded yet: no USB stick with another file system, no phone, no
//! printer, no VPN, no loop mount. So a pacman hook before the transaction (`save`) puts the running kernel's modules aside, as
//! hard links beside the versions' folders, and two after it (`restore`, `index`) give them back when the kernel is gone. A
//! last one (`sign`) tells the desktop that a restart is wanted.
//!
//! With systemd-boot another kernel can need its modules as well: the one in an image on /boot (`placed::versions`), with which
//! the computer starts until the new image has taken its place. After two updates without a restart that is not the running one,
//! nor is it when somebody has chosen the second kernel in the boot menu. An update that is cut short, or whose image cannot be
//! made, would leave a start without any driver. So the modules of each such kernel are kept in the same way, and go when its
//! image has gone (`sign`).
//!
//! What is kept is what modprobe saw: the modules that modules.dep names, DKMS's and separately packaged ones (NVIDIA's)
//! included, each as the file itself wherever a link led. Never pkgbase and vmlinuz, by which a folder counts as an installed
//! kernel (`boot::kernels`, mkinitcpio), nor the headers' build folder.
//!
//! They do not go back under their old names. pacman refuses to install a file that is there and that no package owns, and it
//! looks before any hook runs: the running version could not be installed again before the restart (the way back from a bad
//! update). So they go into a folder of their own in the version's folder (`KEPT`), where no package has a file, with an index
//! that depmod makes for that place as they are put aside. The index files are linked into the version's folder, where modprobe
//! looks for them; they belong to no package either (only modules.order, modules.builtin and modules.builtin.modinfo do, and
//! those stay out, so until the restart `modinfo` knows nothing of a driver built into the kernel). So nothing is ever both ours
//! and a package's, and what is ours can go without asking whose the rest is.
//!
//! Its hooks have the trigger of kmod's own (60-depmod.hook): every package with something in the folder of a version. pacman gives
//! them those folders. `restore` needs them because only there a module that is gone was taken away on purpose.
//!
//! pacman runs its hooks in the order of their names. `save` (15) comes after the snapshot (05) and before DKMS's hooks
//! (70, 71), which remove its modules of the old version before the transaction too. `restore` (15) comes after Arch's
//! kernel-modules-hook (10, where it is installed: it puts the whole old folder of the running kernel back, and nothing is left to
//! do here but for one that an image on /boot has, `lent`) and before systemd's (30 to 36), which start services again and load
//! the modules that packages name. kmod's hook (60) then
//! clears the index files out of the folder a kernel's package left, so `index` (65) links them there again, before DKMS (70),
//! the presets (80), mkinitcpio (90) and the second snapshot (zz). `sign` (zzz) comes after those: once it has run, the
//! new kernel's start-up images are built and signed. Whether they are all there is seen after it (update_end.rs).
//!
//! A transaction that fails or is cut short runs no hook after it. What was put aside then stays (`ASIDE`; `UNFINISHED` while
//! it is made, so it is always the whole set, and it is never made again from a folder that has lost files) for the next
//! transaction with a kernel in it, for `restore` run by hand, or for the next start. After a power cut in the middle of an
//! update, and after one whose new image could not be made, the old kernel starts once more: `start` runs first there
//! (labyrinth-kernel-modules-restore.service), before anything asks for a driver. It only moves and links files, since the disks
//! wait for it. A folder that looks like an installed kernel's gets them as well when it lacks one of them, or has it without
//! content: DKMS's modules go before the first change of a transaction, and a power cut leaves files empty that were unpacked just
//! before it. Later in each start `clean` removes everything that was kept, except what such a kernel still needs that runs or is
//! in an image on /boot.
//! What was put aside during this start is left alone there, its transaction may be running (`MARK` says the start). Only what this
//! program made is ever removed: real folders with its mark for that version, never through a link and never a copy. A snapshot can
//! hold either folder; a system rolled back to it removes them the same way, and a session started from it on an overlay leaves
//! them, which nothing reads there.
//!
//! `REPLACED` in /run is there from the end of a transaction after which the running kernel's package is gone or has another
//! version, whether its modules could be kept or not: the desktop asks for a restart by it (docs/CONTRACTS.md).
//!
//! No transaction ever stops because of this program: it says in one line what it could not do and exits 0. In a chroot (the
//! installer's, the rescue's) the running kernel is another system's, and on an overlay (the live medium, an older version
//! started from the boot menu) the update itself goes with the restart: both are left alone.

use crate::boot::{self, at, placed};
use crate::sh;
use std::collections::HashSet;
use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

pub const DOC: &str = include_str!("doc/labyrinth-kernel-modules.txt");
const PROG: &str = "labyrinth-kernel-modules";

/// The kernels' folders, one for each version.
pub const MODULES: &str = "/usr/lib/modules";
/// What is kept of a version, in its folder.
const KEPT: &str = "labyrinth-kept";
/// In a folder this program made: the start of the computer (its boot ID) it was made in, and the version, a line each. A `KEPT`
/// without it, or with another version's (a copy of the folder), is someone else's and is never removed.
const MARK: &str = "mark";
/// Where `save` puts them aside, each version for itself, and one while it is made: names that are no version's.
const ASIDE: &str = ".labyrinth-kept";
const UNFINISHED: &str = ".labyrinth-kept.new";
/// The files of a kernel's package that depmod reads beside the modules.
const ORDER: &str = "modules.order";
const BUILTIN: [&str; 2] = ["modules.builtin", "modules.builtin.modinfo"];
/// The sign that a restart is wanted because the running kernel was replaced: its version, readable by everyone.
pub const REPLACED: &str = "/run/labyrinth-kernel-replaced";
/// Why something is there that is not looked for otherwise.
const CUT: &str = "an interrupted update";
/// The room that must be free for keeping them. The links take none, but the old version's files give theirs (about 150 MB) back
/// only at the next start, and pacman counts on it.
const ROOM: u64 = 1 << 30;

type Res<T> = Result<T, String>;
/// What a command says: a line for each thing it did, or could not do.
type Said = Vec<Res<String>>;

/// An error with the path it is about.
fn on(path: &Path) -> impl FnOnce(io::Error) -> String + '_ {
    move |e| format!("{}: {e}", path.display())
}

/// Whether a kernel's own modules are in its folder: modules.order comes and goes with them, and kmod's hook goes by it too.
fn whole(dir: &Path) -> bool {
    dir.join(ORDER).is_file()
}

/// Whether PATH is a folder itself, not a link to one.
fn real_folder(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

/// What the mark in the folder KEPT says: the start it was made in, and the version. A link to a folder has none: it leads to
/// something of someone else's.
fn mark(kept: &Path) -> Option<(String, OsString)> {
    if !real_folder(kept) {
        return None;
    }
    let text = fs::read(kept.join(MARK)).ok()?;
    let mut lines = text.split(|b| *b == b'\n');
    let (boot, version) = (lines.next()?, lines.next()?);
    Some((String::from_utf8_lossy(boot).into_owned(), OsStr::from_bytes(version).to_os_string()))
}

/// `rm -rf`: a link itself, never what it leads to; nothing there is no error.
fn remove(path: &Path) -> Res<()> {
    let done = match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) => Err(e),
    };
    match done {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(on(path)(e)),
        _ => Ok(()),
    }
}

/// FROM's file also at TO: a hard link, which takes no space, or a copy where none can be made (another file system), which btrfs
/// and XFS make without its data. A link is taken for the file it leads to. Never over a file that is there: that one may be a
/// link to FROM's own data. A copy belongs to root, so it takes none of the file's rights along.
fn link(from: &Path, to: &Path) -> io::Result<()> {
    let (a, b) = (CString::new(from.as_os_str().as_bytes())?, CString::new(to.as_os_str().as_bytes())?);
    if unsafe { libc::linkat(libc::AT_FDCWD, a.as_ptr(), libc::AT_FDCWD, b.as_ptr(), libc::AT_SYMLINK_FOLLOW) } == 0 {
        return Ok(());
    }
    match io::Error::last_os_error() {
        e if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::AlreadyExists) => Err(e),
        _ => {
            let mut read = fs::File::open(from)?;
            let mut write = fs::OpenOptions::new().write(true).create_new(true).mode(0o644).open(to)?;
            io::copy(&mut read, &mut write).map(drop)
        }
    }
}

/// Whether FILE is there and has content.
fn has_content(file: &Path) -> bool {
    fs::metadata(file).is_ok_and(|m| m.len() > 0)
}

/// The modules that an INDEX names (modules.dep: "<module>: <the modules it needs>"), from the version's folder. A whole path is a
/// module outside it (depmod.d's `external`).
fn modules(index: &[u8]) -> impl Iterator<Item = &Path> {
    index.split(|b| *b == b'\n').filter_map(|l| l.split(|b| *b == b':').next()).filter(|m| !m.is_empty()).map(|m| Path::new(sh::os(m)))
}

/// The names in a folder, sorted.
fn names(dir: &Path) -> Vec<OsString> {
    let mut out: Vec<OsString> = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name()).collect();
    out.sort();
    out
}

/// The kernel that runs, as `uname -r` names it.
pub fn release() -> OsString {
    let mut u: libc::utsname = unsafe { std::mem::zeroed() };
    unsafe { libc::uname(&mut u) };
    OsString::from_vec(unsafe { CStr::from_ptr(u.release.as_ptr()) }.to_bytes().to_vec())
}

/// Whether the kernel VERSION is not installed at ROOT any more: its folder has no modules of its own (what this program kept of
/// them does not count), or another hook put it back whole beside the version of its package that is installed now.
pub fn replaced(root: &str, version: &OsStr) -> bool {
    let dir = Path::new(&at(root, MODULES)).join(version);
    if !whole(&dir) {
        return true;
    }
    let base = fs::read_to_string(dir.join("pkgbase")).unwrap_or_default();
    let installed: Vec<String> = boot::kernels(root).into_iter().filter(|(b, _)| b == base.trim()).map(|(_, v)| v).collect();
    !installed.is_empty() && !installed.contains(&version.to_string_lossy().into_owned())
}

/// Whether a start with the kernel VERSION finds its modules at ROOT: all that depmod writes, and those that it listed, with content.
pub fn are_there(root: &str, version: &str) -> bool {
    let dir = Path::new(&at(root, MODULES)).join(version);
    let index = fs::read(dir.join("modules.dep")).unwrap_or_default();
    // (somebody's own kernel can have everything built in)
    let none = || fs::metadata(dir.join(ORDER)).is_ok_and(|m| m.len() == 0);
    // (the last file that it writes, which is empty where no module names a device's file)
    let made = dir.join("modules.devname").exists() && has_content(&dir.join("modules.dep.bin"));
    made && (modules(&index).next().is_some() || none()) && modules(&index).all(|m| has_content(&dir.join(m)))
}

/// The version of the NVIDIA driver among the modules of the kernel VERSION at ROOT. None: there is none among them; "": it cannot be told.
pub fn nvidia(root: &str, version: &str) -> Option<String> {
    let dir = Path::new(&at(root, MODULES)).join(version);
    let index = fs::read(dir.join("modules.dep")).unwrap_or_default();
    let file = modules(&index).find(|m| m.file_name().is_some_and(|n| n.as_bytes().starts_with(b"nvidia.ko")))?;
    Some(sh::output(&["modinfo".as_ref(), "-F".as_ref(), "version".as_ref(), dir.join(file).as_os_str()]))
}

/// For the tests: NVIDIA's module in this VERSION, as far as modinfo reads one: a file for the linker with two sections, and their
/// names. "": it names no version.
#[cfg(test)]
pub fn test_module(version: &str) -> Vec<u8> {
    let named = if version.is_empty() { String::new() } else { format!("version={version}\0") };
    let (info, names) = (format!("license=x\0{named}").into_bytes(), b"\0.modinfo\0.shstrtab\0");
    let mut out = b"\x7fELF\x02\x01\x01".to_vec();
    out.resize(16, 0);
    let mut put = |numbers: &[(usize, usize)]| numbers.iter().for_each(|(v, size)| out.extend(&v.to_le_bytes()[..*size]));
    let sections = 64 + info.len() + names.len();
    put(&[(1, 2), (62, 2), (1, 4), (0, 8), (0, 8), (sections, 8), (0, 4), (64, 2), (0, 2), (0, 2), (64, 2), (3, 2), (2, 2)]);
    let section = |name, kind, at, size| [(name, 4), (kind, 4), (0, 8), (0, 8), (at, 8), (size, 8), (0, 4), (0, 4), (1, 8), (0, 8)];
    let mut table = vec![0; 64];
    for (name, kind, at, size) in [(1, 1, 64, info.len()), (10, 3, 64 + info.len(), names.len())] {
        section(name, kind, at, size).iter().for_each(|(v, size): &(usize, usize)| table.extend(&v.to_le_bytes()[..*size]));
    }
    [&out[..], &info, names, &table].concat()
}

/// The folder of VERSION in the folder BASE, which depmod reads as a root (`-b`).
fn tree(base: &Path, version: &OsStr) -> PathBuf {
    base.join("lib/modules").join(version)
}

/// The modules of the kernels of the system at `root`, and those that run or start it.
struct Modules<'a> {
    root: &'a str,
    /// `MODULES` there
    dir: PathBuf,
    running: OsString,
    /// those in the images on /boot (`placed::versions`)
    on_boot: Option<Vec<String>>,
    /// this start of the computer
    boot: String,
    /// the bytes free there
    free: u64,
    /// depmod with these arguments
    depmod: &'a dyn Fn(&[&OsStr]) -> Res<()>,
    /// what was written into a file is on the disk
    flush: &'a dyn Fn(&Path) -> io::Result<()>,
    /// all that was written into the file system with this folder is
    sync: &'a dyn Fn(&Path) -> io::Result<()>,
}

impl Modules<'_> {
    /// The folder this program kept the modules of VERSION in, if it did. Never one behind a link.
    fn kept(&self, version: &OsStr) -> Option<PathBuf> {
        let dir = self.dir.join(version);
        let kept = dir.join(KEPT);
        (real_folder(&dir) && mark(&kept).is_some_and(|(_, v)| v == version)).then_some(kept)
    }

    /// The folder with the modules of VERSION that are put aside, if they are.
    fn aside(&self, version: &OsStr) -> Option<PathBuf> {
        let set = tree(&self.dir.join(ASIDE), version).join(KEPT);
        mark(&set).is_some_and(|(_, v)| v == version).then_some(set)
    }

    /// The versions that have something in ASIDE or UNFINISHED.
    fn versions_in(&self, folder: &str) -> Vec<OsString> {
        names(&self.dir.join(folder).join("lib/modules"))
    }

    /// The versions of which something is put aside or kept.
    fn sets(&self) -> Vec<OsString> {
        let kept = names(&self.dir).into_iter().filter(|v| self.kept(v).is_some());
        let mut all: Vec<_> = self.versions_in(ASIDE).into_iter().filter(|v| self.aside(v).is_some()).chain(kept).collect();
        all.sort();
        all.dedup();
        all
    }

    /// Whether the computer runs VERSION or can start with it. (Where /boot cannot be read it can be any.)
    fn starts(&self, version: &OsStr) -> bool {
        *version == self.running || self.on_boot.as_ref().is_none_or(|all| all.iter().any(|v| version == v.as_str()))
    }

    /// Whether the folder of VERSION has itself each module that is in the SET of it, with content.
    fn has_all(&self, version: &OsStr, set: &Path) -> bool {
        self.each(version, set, &has_content)
    }

    /// Whether the folder of VERSION is whole, and is RIGHT for each module that is in the SET of it.
    fn each(&self, version: &OsStr, set: &Path, right: &dyn Fn(&Path) -> bool) -> bool {
        let dir = self.dir.join(version);
        let index = fs::read(set.join("modules.dep")).unwrap_or_default();
        whole(&dir) && modules(&index).all(|m| m.strip_prefix(KEPT).is_ok_and(|m| right(&dir.join(m))))
    }

    /// Whether the SET of VERSION is still of use.
    fn needs(&self, version: &OsStr, set: &Path) -> bool {
        self.starts(version) && !self.has_its_own(version, set)
    }

    /// Whether the folder of VERSION has itself all that is in the SET of it, and will at the next start.
    fn has_its_own(&self, version: &OsStr, set: &Path) -> bool {
        self.has_all(version, set) && !self.lent(version)
    }

    /// Whether an image on /boot has VERSION, and its folder is there only because Arch's kernel-modules-hook has put it back: its service
    /// moves that away at the next start with another kernel, unless something is kept in it (linux-modules-cleanup.service.d).
    fn lent(&self, version: &OsStr) -> bool {
        self.on_boot.as_ref().is_none_or(|all| all.iter().any(|v| version == v.as_str())) && replaced(self.root, version)
    }

    /// Whether an image on /boot is known to have VERSION.
    fn in_an_image(&self, version: &OsStr) -> bool {
        self.on_boot.as_ref().is_some_and(|all| all.iter().any(|v| version == v.as_str()))
    }

    /// What it means that VERSION has no modules.
    fn without(&self, version: &OsStr) -> &str {
        match (*version == self.running, self.in_an_image(version)) {
            (false, _) => "your computer won't find any drivers when it starts with that kernel",
            (true, false) => "drivers that aren't loaded yet won't load until you restart",
            (true, true) => {
                "drivers that aren't loaded yet won't load until you restart, and your computer won't find any when it starts \
                             with this kernel"
            }
        }
    }

    /// What was put aside of VERSION gone, and the folder for it with the last one.
    fn drop_aside(&self, version: &OsStr) -> Res<()> {
        remove(&tree(&self.dir.join(ASIDE), version))?;
        match self.versions_in(ASIDE).is_empty() {
            true => remove(&self.dir.join(ASIDE)),
            false => Ok(()),
        }
    }

    /// What was put aside and what was kept of VERSION gone: it has modules of its own, which are on the disk before.
    fn forget(&self, version: &OsStr) -> Res<()> {
        if self.aside(version).is_none() && self.kept(version).is_none() {
            return Ok(());
        }
        (self.sync)(&self.dir).map_err(on(&self.dir))?;
        self.drop_aside(version)?;
        self.drop_kept(version)
    }

    /// Before a transaction that names the folders in PATHS: the modules of each kernel among them that runs or starts the computer
    /// put aside. One that is without some of them has lost those to a transaction before this, and what that one put aside, or kept,
    /// stays.
    fn save(&self, paths: &[u8]) -> Said {
        let mut said = vec![];
        for version in named(paths).filter(|v| self.starts(v) && whole(&self.dir.join(v))) {
            if self.aside(version).or_else(|| self.kept(version)).is_some_and(|set| !self.has_all(version, &set)) {
                continue;
            }
            let done = self.forget(version).and_then(|()| match self.free < ROOM {
                true => Err("less than 1 GiB is free, and the transaction might need the space of the old ones".into()),
                false => self.put_aside(version),
            });
            if let Err(e) = done {
                let (name, without) = (version.to_string_lossy(), self.without(version));
                said.push(Err(format!("couldn't set aside the modules of the kernel {name} ({e}): if this replaces it, {without}")));
            }
        }
        said
    }

    /// The modules of VERSION put aside: made in a folder of their own, and then moved.
    fn put_aside(&self, version: &OsStr) -> Res<()> {
        let (new, aside) = (self.dir.join(UNFINISHED), tree(&self.dir.join(ASIDE), version));
        let moved = || {
            let to = aside.parent().unwrap_or(&aside);
            fs::create_dir_all(to).and_then(|()| fs::rename(tree(&new, version), &aside)).map_err(on(&aside))
        };
        let done = self.link_all(version, &new).and_then(|()| self.make_index(&new, version)).and_then(|()| moved());
        let cleared = remove(&new);
        done.and(cleared)
    }

    /// The modules of VERSION linked into the folder NEW, laid out as they will be (`KEPT` in the version's folder) and with what
    /// depmod reads beside them, so that it makes the index for that place.
    fn link_all(&self, version: &OsStr, new: &Path) -> Res<()> {
        let (from, tree) = (self.dir.join(version), tree(new, version));
        let kept = tree.join(KEPT);
        remove(new)?;
        let mark = [self.boot.as_bytes(), b"\n", version.as_bytes(), b"\n"].concat();
        fs::create_dir_all(&kept).and_then(|()| fs::write(kept.join(MARK), mark)).map_err(on(&kept))?;
        // (after a power cut nobody would take the set for ours without its content)
        let _ = (self.flush)(&kept.join(MARK));
        let index = from.join("modules.dep");
        let mut folder = PathBuf::new();
        // (an update of the kernel leaves a module outside its folder)
        let inside = |m: &&Path| m.components().all(|c| matches!(c, Component::Normal(_)));
        for module in modules(&fs::read(&index).map_err(on(&index))?).filter(inside) {
            let to = kept.join(module);
            let parent = to.parent().unwrap_or(&kept);
            if parent != folder {
                fs::create_dir_all(parent).map_err(on(parent))?;
                folder = parent.to_path_buf();
            }
            match link(&from.join(module), &to) {
                // one that is gone modprobe could not load either; one that is there was named twice
                Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::AlreadyExists) => {}
                r => r.map_err(on(&to))?,
            }
        }
        // the order in which modprobe tries two modules for one device, by their names in the new place
        let mut order = vec![];
        for line in fs::read(from.join(ORDER)).map_err(on(&from))?.split_inclusive(|b| *b == b'\n') {
            order.extend_from_slice(KEPT.as_bytes());
            order.push(b'/');
            order.extend_from_slice(line);
        }
        fs::write(tree.join(ORDER), order).map_err(on(&tree))?;
        for name in BUILTIN {
            match link(&from.join(name), &tree.join(name)) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                r => r.map_err(on(&tree))?,
            }
        }
        Ok(())
    }

    /// The index of the modules of VERSION in the folder BASE, made with depmod and put beside them. It is new data, unlike them: it is
    /// on the disk before they are moved, so a power cut never leaves an empty one.
    fn make_index(&self, base: &Path, version: &OsStr) -> Res<()> {
        let tree = tree(base, version);
        let kept = tree.join(KEPT);
        (self.depmod)(&["-b".as_ref(), base.as_os_str(), "-m".as_ref(), "/lib/modules".as_ref(), version])?;
        for name in names(&tree).iter().filter(|n| *n != KEPT && *n != ORDER && !BUILTIN.iter().any(|b| *n == b)) {
            let file = kept.join(name);
            fs::rename(tree.join(name), &file).map_err(on(&kept))?;
            let _ = (self.flush)(&file);
        }
        Ok(())
    }

    /// After a transaction that names the folders in PATHS: a kernel without its modules, or without one of them, gets those put aside, by
    /// this transaction or by one that was cut short (one that got them before, their index); for one that has them, what was put aside
    /// and what was kept goes.
    fn restore(&self, paths: &[u8]) -> Said {
        let mut said = vec![];
        for version in self.sets() {
            // (a module that this one took away is gone on purpose: a driver's package was removed. One without content is of a power cut)
            let touched = named(paths).any(|v| v == version);
            let right = |module: &Path| has_content(module) || touched && !module.exists();
            let (aside, gone) = (self.aside(&version), !whole(&self.dir.join(&version)));
            let first = aside.is_some();
            if aside.or_else(|| self.kept(&version)).is_some_and(|set| self.each(&version, &set, &right)) && !self.lent(&version) {
                said.extend(self.forget(&version).err().map(Err));
                continue;
            }
            let name = version.to_string_lossy();
            match self.place(&version) {
                Ok(()) if first && gone && version == self.running => {
                    said.push(Ok(format!("the modules of the running kernel ({name}) stay until you restart")));
                }
                Ok(()) => {}
                Err(e) => said.push(Err(format!(
                    "couldn't put back the modules of the kernel {name} ({e}): {}. To try again: {} {PROG} restore",
                    self.without(&version),
                    sh::AS_ROOT
                ))),
            }
        }
        said
    }

    /// First thing at a start: the running kernel without its modules, or without one of them, gets what a transaction that was cut
    /// short put aside. The disks wait for this, so nothing else is done here.
    fn start(&self) -> Said {
        let aside = self.aside(&self.running);
        let (first, name) = (aside.is_some(), self.running.to_string_lossy());
        if !aside.or_else(|| self.kept(&self.running)).is_some_and(|set| self.needs(&self.running, &set)) {
            return vec![];
        }
        match self.place(&self.running) {
            Ok(()) if first => vec![Ok(format!("put back the modules of the kernel {name} after {CUT}"))],
            Ok(()) => vec![],
            Err(e) => vec![Err(format!("couldn't put back the modules of the kernel {name}: {e}"))],
        }
    }

    /// At the end of a transaction: what is kept of a kernel goes when the image that needed it has gone. When this one TOUCHED the
    /// running version's folder, or an earlier one did: the sign for the desktop, there while the running kernel is not installed any
    /// more and another one is, to restart into.
    fn sign(&self, touched: bool) -> Said {
        let gone = self.sets().into_iter().filter(|v| self.kept(v).is_some_and(|kept| !self.needs(v, &kept)));
        let mut said: Said = gone.filter_map(|v| self.drop_kept(&v).err().map(Err)).collect();
        if !touched && self.kept(&self.running).is_none() {
            return said;
        }
        let sign = at(self.root, REPLACED);
        let failed = on(Path::new(&sign));
        if !replaced(self.root, &self.running) || boot::kernels(self.root).is_empty() {
            said.extend(sh::rm_f(&sign).err().map(|e| Err(failed(e))));
            return said;
        }
        let version = self.running.to_string_lossy();
        said.push(match fs::write(&sign, format!("{version}\n")) {
            Ok(()) => Ok(format!("the running kernel ({version}) isn't installed anymore")),
            Err(e) => Err(failed(e)),
        });
        said
    }

    /// What was put aside of VERSION moved into the version's folder as `KEPT`, and its index linked there (`link_index`).
    fn place(&self, version: &OsStr) -> Res<()> {
        let Some(set) = self.aside(version) else { return self.link_index(version) };
        // (an earlier version of this program made the index only here)
        if !set.join("modules.dep").exists() {
            self.make_index(&self.dir.join(ASIDE), version)?;
        }
        if let Some(old) = self.kept(version) {
            remove(&old)?;
        }
        let dir = self.dir.join(version);
        let to = dir.join(KEPT);
        fs::create_dir_all(&dir).and_then(|()| fs::rename(&set, &to)).map_err(on(&to))?;
        self.link_index(version)?;
        self.drop_aside(version)
    }

    /// After kmod's hook, which has cleared them away or made them anew: the index files of each kernel that needs what is kept of it.
    fn index(&self) -> Said {
        let bare = self.sets().into_iter().filter(|v| self.kept(v).is_some_and(|set| !self.has_its_own(v, &set)));
        bare.filter_map(|v| self.link_index(&v).err().map(Err)).collect()
    }

    /// Whether the index in the folder of VERSION finds each module that is in the SET of it already: depmod has run there since, and
    /// it can name a driver that was installed later.
    fn lists(&self, version: &OsStr, set: &Path) -> bool {
        let [own, kept] = [&self.dir.join(version), set].map(|d| fs::read(d.join("modules.dep")).unwrap_or_default());
        let there: HashSet<_> = modules(&own).filter_map(Path::file_name).collect();
        // (a cut in `link_index` leaves some of them; kmod goes by the others too: which device a driver is for, what it needs first)
        let full = |dir: &Path, name: &OsString| has_content(&dir.join(name));
        let mut files = names(set).into_iter().filter(|name| name.as_bytes().starts_with(b"modules.") && full(set, name));
        files.all(|name| full(&self.dir.join(version), &name))
            && are_there(self.root, &version.to_string_lossy())
            && modules(&kept).all(|m| m.file_name().is_some_and(|m| there.contains(m)))
    }

    /// The index files of what is kept of VERSION, linked into the version's folder, where modprobe looks.
    fn link_index(&self, version: &OsStr) -> Res<()> {
        let dir = self.dir.join(version);
        let Some(kept) = self.kept(version) else { return Ok(()) };
        if self.lists(version, &kept) {
            return Ok(());
        }
        for name in names(&kept).iter().filter(|n| n.as_bytes().starts_with(b"modules.")) {
            let to = dir.join(name);
            remove(&to)
                .and_then(|()| link(&kept.join(name), &to).map_err(on(&to)))
                .map_err(|e| format!("couldn't link the index of the kept modules: {e}"))?;
        }
        Ok(())
    }

    /// What was kept of VERSION gone, with its index files in the version's folder, and that folder too when nothing else is
    /// in it. The mark goes last, so one that is cut short is found again. When the version is installed again the index is
    /// its own, made again when it still names what was kept.
    fn drop_kept(&self, version: &OsStr) -> Res<()> {
        let Some(kept) = self.kept(version) else { return Ok(()) };
        let dir = self.dir.join(version);
        let back = whole(&dir);
        for name in names(&kept).iter().filter(|n| *n != MARK) {
            if !back && name.as_bytes().starts_with(b"modules.") {
                remove(&dir.join(name))?;
            }
            remove(&kept.join(name))?;
        }
        remove(&kept)?;
        if !back {
            let _ = fs::remove_dir(&dir);
            return Ok(());
        }
        let index = fs::read(dir.join("modules.dep")).unwrap_or_default();
        if !modules(&index).any(|m| m.starts_with(KEPT)) {
            return Ok(());
        }
        (self.depmod)(&["-b".as_ref(), at(self.root, "/").as_ref(), "-m".as_ref(), MODULES.as_ref(), version])
    }

    /// At a start: what an update that was cut short put aside goes, or back to a kernel that needs it, and what was kept goes, except
    /// for such a kernel.
    fn clean(&self) -> Said {
        let mut said = vec![];
        // (what was made during this start is a transaction's that may be running)
        let of_this_start = |set: &Path| mark(set).is_some_and(|(boot, _)| boot == self.boot);
        for version in self.versions_in(ASIDE) {
            let (set, name) = (self.aside(&version), version.to_string_lossy());
            if set.as_ref().is_some_and(|set| of_this_start(set)) {
                continue;
            }
            let back = set.is_some_and(|set| self.needs(&version, &set));
            let done = if back { self.place(&version) } else { self.drop_aside(&version) };
            said.push(match done {
                Ok(()) if back => Ok(format!("put back the modules of the kernel {name} after {CUT}")),
                Ok(()) => Ok(format!("removed the modules of the kernel {name} that {CUT} had set aside")),
                Err(e) => Err(format!("couldn't clear the modules of the kernel {name} that {CUT} had set aside: {e}")),
            });
        }
        for folder in [UNFINISHED, ASIDE] {
            let (path, versions) = (self.dir.join(folder), self.versions_in(folder));
            let running = folder == ASIDE && !versions.is_empty() || versions.iter().any(|v| of_this_start(&tree(&path, v).join(KEPT)));
            if !running && fs::symlink_metadata(&path).is_ok() {
                said.push(remove(&path).map(|()| format!("removed {}, left by {CUT}", path.display())));
            }
        }
        for version in names(&self.dir) {
            let of = self.dir.join(&version);
            // a removal cut short between the mark and its folder left that one, empty: only an empty folder goes here
            if real_folder(&of) && fs::remove_dir(of.join(KEPT)).is_ok() {
                let _ = fs::remove_dir(&of);
            }
            let Some(kept) = self.kept(&version) else { continue };
            if self.needs(&version, &kept) {
                // after an update cut short between kmod's hook, which clears the index, and `index`
                said.extend(self.link_index(&version).err().map(Err));
                continue;
            }
            let name = version.to_string_lossy();
            said.push(match self.drop_kept(&version) {
                Ok(()) => Ok(format!("removed the kept modules of the kernel {name}")),
                Err(e) => Err(format!("couldn't remove the kept modules of the kernel {name}: {e}")),
            });
        }
        said
    }

    /// COMMAND, given the PATHS of pacman's hook.
    fn run(&self, command: &str, paths: &[u8]) -> Said {
        match command {
            "save" => self.save(paths),
            "restore" => self.restore(paths),
            "index" => self.index(),
            "sign" => self.sign(named(paths).any(|v| v == self.running)),
            "start" => self.start(),
            "clean" => self.clean(),
            _ => vec![],
        }
    }
}

/// The versions whose folders PATHS name, as pacman gives a hook its targets: one on a line, from the root.
fn named(paths: &[u8]) -> impl Iterator<Item = &OsStr> {
    paths.split(|b| *b == b'\n').filter_map(|line| {
        let mut folder = Path::new(sh::os(line)).strip_prefix(&MODULES[1..]).ok()?.components();
        match (folder.next()?, folder.next()) {
            (Component::Normal(version), None) => Some(version),
            _ => None,
        }
    })
}

/// Whether this program sees the system that runs, not one in a chroot, whose kernel does not run: the first process has the
/// same root. Without /proc it is a chroot; a sandbox that hides that process is not.
pub fn running_system() -> bool {
    let id = |p: &str| fs::metadata(p).map(|m| (m.dev(), m.ino()));
    same_system(id("/proc/1/root/"), id("/"))
}

/// Whether FIRST, the root of the first process (device and inode), and OWN say so.
fn same_system(first: io::Result<(u64, u64)>, own: io::Result<(u64, u64)>) -> bool {
    match first {
        Ok(first) => own.is_ok_and(|own| own == first),
        Err(e) => e.kind() != io::ErrorKind::NotFound,
    }
}

/// Whether PATH is on an overlay, where a link first copies the file into its upper layer (in memory).
pub fn on_overlay(path: &str) -> bool {
    let Ok(c) = CString::new(path) else { return false };
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    unsafe { libc::statfs(c.as_ptr(), &mut s) == 0 && s.f_type == libc::OVERLAYFS_SUPER_MAGIC }
}

/// depmod with ARGS, quiet; Err with the last thing it said.
fn depmod(args: &[&OsStr]) -> Res<()> {
    let argv: Vec<&OsStr> = std::iter::once("depmod".as_ref()).chain(args.iter().copied()).collect();
    match sh::combined(&argv) {
        (0, _) => Ok(()),
        (code, said) => {
            let last = String::from_utf8_lossy(&said).lines().last().unwrap_or_default().to_string();
            Err(format!("depmod, exit code {code}: {last}"))
        }
    }
}

fn flush(file: &Path) -> io::Result<()> {
    fs::File::open(file)?.sync_all()
}

fn sync(folder: &Path) -> io::Result<()> {
    boot::sync_fs(&folder.to_string_lossy())
}

/// COMMAND on this system, given the PATHS of pacman's hook.
fn run(command: &str, paths: &[u8]) -> Said {
    if !running_system() || on_overlay(MODULES) {
        return vec![];
    }
    let boot = match fs::read_to_string("/proc/sys/kernel/random/boot_id") {
        Ok(id) => id.trim().to_string(),
        Err(e) => return vec![Err(format!("couldn't read this start's boot ID: {e}"))],
    };
    let (on_boot, free) = (placed::versions(""), boot::free_bytes(MODULES).unwrap_or_default());
    let dir = MODULES.into();
    Modules { root: "", dir, running: release(), on_boot, boot, free, depmod: &depmod, flush: &flush, sync: &sync }.run(command, paths)
}

/// ARGS as the program got them (its own name first).
pub fn main(args: &[String]) -> i32 {
    sh::set_prog(PROG);
    let command = match args.get(1..).unwrap_or_default() {
        [c] if matches!(c.as_str(), "save" | "restore" | "index" | "sign" | "start" | "clean") => c.as_str(),
        [h] if h == "-h" || h == "--help" => {
            print!("{DOC}");
            return 0;
        }
        _ => {
            eprint!("{DOC}");
            return 2;
        }
    };
    if sh::euid() != 0 {
        eprintln!("{PROG}: {}", sh::needs_root());
        return 1;
    }
    // what is made here everyone may read, whatever the umask of a shell this was run from
    unsafe { libc::umask(0o022) };
    let mut paths = vec![];
    if matches!(command, "save" | "restore" | "sign") && !sh::stdin_is_terminal() {
        let _ = io::stdin().read_to_end(&mut paths);
    }
    for line in run(command, &paths) {
        // never println!, which ends the program when the terminal is gone
        let _ = match line {
            Ok(did) => writeln!(io::stdout(), "{PROG}: {did}"),
            Err(why) => writeln!(io::stderr(), "{PROG}: warning: {why}"),
        };
    }
    0
}

#[cfg(test)]
mod tests;
