//! labyrinth-kernel-modules: an update that replaces the running kernel leaves its modules usable until the restart. Its help is
//! src/doc/labyrinth-kernel-modules.txt.
//!
//! pacman deletes /usr/lib/modules/<version> with the old version of a kernel's package. The old kernel runs on until the
//! restart, but from then on it finds no module that it has not loaded yet: no USB stick with another file system, no phone, no
//! printer, no VPN, no loop mount. So a pacman hook before the transaction (`save`) puts the running kernel's modules aside, as
//! hard links beside the versions' folders, and two after it (`restore`, `index`) give them back when the kernel is gone. A
//! last one (`sign`) tells the desktop that a restart is wanted.
//!
//! What is kept is what modprobe saw: the modules that modules.dep names, DKMS's and separately packaged ones (NVIDIA's)
//! included, each as the file itself wherever a link led. Never pkgbase and vmlinuz, by which a folder counts as an installed
//! kernel (`boot::kernels`, mkinitcpio), nor the headers' build folder.
//!
//! They do not go back under their old names. pacman refuses to install a file that is there and that no package owns, and it
//! looks before any hook runs: the running version could not be installed again before the restart (the way back from a bad
//! update). So they go into a folder of their own in the version's folder (`KEPT`), where no package has a file, and depmod
//! makes their index for that place. The index files are linked into the version's folder, where modprobe looks for them; they
//! belong to no package either (only modules.order, modules.builtin and modules.builtin.modinfo do, and those stay out, so
//! until the restart `modinfo` knows nothing of a driver built into the kernel). So nothing is ever both ours and a package's,
//! and what is ours can go without asking whose the rest is.
//!
//! pacman runs its hooks in the order of their names. `save` (15) comes after snap-pac's snapshot (05) and before DKMS's hooks
//! (70, 71), which remove its modules of the old version before the transaction too. `restore` (15) comes after Arch's
//! kernel-modules-hook (10, where it is installed: it puts the whole old folder back, and nothing is left to do here) and
//! before systemd's (30 to 36), which start services again and load the modules that packages name. kmod's hook (60) then
//! clears the index files out of the folder a kernel's package left, so `index` (65) links them there again, before DKMS (70),
//! the presets (80), mkinitcpio (90) and snap-pac's second snapshot (zz). `sign` (zzz) comes after those: once it has run, the
//! new kernel's start-up images are built and signed. Whether they are all there is seen after it (update_end.rs).
//!
//! A transaction that fails or is cut short runs no hook after it. What was put aside then stays (`ASIDE`; `UNFINISHED` while
//! it is made, so it is always the whole set, and it is never made again from a folder that has lost files) for the next
//! transaction with a kernel in it, for `restore` run by hand, or for the next start. There `clean` removes everything that was
//! kept, except what the running kernel still needs: after a power cut in the middle of an update the old kernel can start
//! once more, and gets its modules back (late in that start: a device that wanted a driver before gets it with the next one).
//! DKMS's modules alone are not put back into a folder that is whole otherwise: `dkms autoinstall` builds them again.
//! What was put aside during this start is left alone, its transaction may be running (`MARK` says the start). Only what this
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

use crate::boot::{self, at};
use crate::sh;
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
/// What `save` puts aside, and the same while it is made: names that are no version's.
const ASIDE: &str = ".labyrinth-kept";
const UNFINISHED: &str = ".labyrinth-kept.new";
/// The files of a kernel's package that depmod reads beside the modules.
const ORDER: &str = "modules.order";
const BUILTIN: [&str; 2] = ["modules.builtin", "modules.builtin.modinfo"];
/// The sign that a restart is wanted because the running kernel was replaced: its version, readable by everyone.
pub const REPLACED: &str = "/run/labyrinth-kernel-replaced";
/// The room that must be free for keeping them. The links take none, but the old version's files give theirs (about 150 MB) back
/// only at the next start, and pacman counts on it.
const ROOM: u64 = 1 << 30;

type Res<T> = Result<T, String>;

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

/// The modules of the kernels of the system at `root`, and the one that runs on it.
struct Modules<'a> {
    root: &'a str,
    /// `MODULES` there
    dir: PathBuf,
    running: OsString,
    /// this start of the computer
    boot: String,
    /// the bytes free there
    free: u64,
    /// depmod with these arguments
    depmod: &'a dyn Fn(&[&OsStr]) -> Res<()>,
}

impl Modules<'_> {
    /// The version's folder in a folder that depmod reads as a root (`-b`).
    fn tree(&self, base: &Path) -> PathBuf {
        base.join("lib/modules").join(&self.running)
    }

    /// The folder this program kept the modules of VERSION in, if it did. Never one behind a link.
    fn kept(&self, version: &OsStr) -> Option<PathBuf> {
        let dir = self.dir.join(version);
        let kept = dir.join(KEPT);
        (real_folder(&dir) && mark(&kept).is_some_and(|(_, v)| v == version)).then_some(kept)
    }

    /// What was put aside and what was kept of the running version gone: it has modules of its own.
    fn forget(&self) -> Res<()> {
        remove(&self.dir.join(ASIDE))?;
        self.drop_kept(&self.running)
    }

    /// Before the transaction: the running kernel's modules put aside. A folder that is not whole has lost some to a
    /// transaction already, and what that one put aside, or kept, stays.
    fn save(&self) -> Res<()> {
        let from = self.dir.join(&self.running);
        if !whole(&from) {
            return Ok(());
        }
        let (new, aside) = (self.dir.join(UNFINISHED), self.dir.join(ASIDE));
        let done = self.forget().and_then(|()| {
            if self.free < ROOM {
                return Err("less than 1 GiB is free, and the transaction may need the room of the old ones".into());
            }
            self.put_aside(&from, &new)?;
            fs::rename(&new, &aside).map_err(on(&aside))
        });
        done.map_err(|e| {
            let _ = remove(&new);
            format!(
                "the running kernel's modules could not be put aside ({e}): if this replaces the kernel, a driver that is not \
                 loaded yet loads only after the restart"
            )
        })
    }

    /// The modules of FROM linked into the folder NEW, laid out as they will be (`KEPT` in the version's folder) and with what
    /// depmod reads beside them, so that it makes the index for that place.
    fn put_aside(&self, from: &Path, new: &Path) -> Res<()> {
        let tree = self.tree(new);
        let kept = tree.join(KEPT);
        remove(new)?;
        let mark = [self.boot.as_bytes(), b"\n", self.running.as_bytes(), b"\n"].concat();
        fs::create_dir_all(&kept).and_then(|()| fs::write(kept.join(MARK), mark)).map_err(on(&kept))?;
        let index = from.join("modules.dep");
        let mut folder = PathBuf::new();
        for line in fs::read(&index).map_err(on(&index))?.split(|b| *b == b'\n') {
            // "<module>: <the modules it needs>", from the version's folder; a whole path is a module outside it (depmod.d's
            // `external`), which an update of the kernel leaves
            let module = Path::new(sh::os(line.split(|b| *b == b':').next().unwrap_or_default()));
            if module.as_os_str().is_empty() || !module.components().all(|c| matches!(c, Component::Normal(_))) {
                continue;
            }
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
        for line in fs::read(from.join(ORDER)).map_err(on(from))?.split_inclusive(|b| *b == b'\n') {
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

    /// After a transaction: a running version without its modules gets those put aside, by this transaction or by one that was
    /// cut short (one that got them before, their index); for one that has them, what was put aside and what was kept goes.
    /// What to say.
    fn restore(&self) -> Res<Option<String>> {
        if whole(&self.dir.join(&self.running)) {
            return self.forget().map(|()| None);
        }
        if mark(&self.tree(&self.dir.join(ASIDE)).join(KEPT)).is_none() {
            return self.index().map(|()| None);
        }
        let version = self.running.to_string_lossy();
        match self.place().and_then(|()| self.index()) {
            Ok(()) => Ok(Some(format!("the modules of the running kernel ({version}) stay until the restart"))),
            Err(e) => Err(format!(
                "the modules of the running kernel ({version}) could not be put back ({e}): a driver that is not loaded yet \
                 loads only after the restart; `{} {PROG} restore` tries again",
                sh::AS_ROOT
            )),
        }
    }

    /// At the end of a transaction that TOUCHED the running version's folder, or of a later one: the sign for the desktop, there
    /// while the running kernel is not installed any more and another one is, to restart into. What to say.
    fn sign(&self, touched: bool) -> Res<Option<String>> {
        if !touched && self.kept(&self.running).is_none() {
            return Ok(None);
        }
        let sign = at(self.root, REPLACED);
        let failed = on(Path::new(&sign));
        if !replaced(self.root, &self.running) || boot::kernels(self.root).is_empty() {
            return sh::rm_f(&sign).map(|()| None).map_err(failed);
        }
        let version = self.running.to_string_lossy();
        fs::write(&sign, format!("{version}\n")).map_err(failed)?;
        Ok(Some(format!("the running kernel ({version}) is not installed any more: restart the computer")))
    }

    /// What was put aside made ready with depmod and moved into the running version's folder as `KEPT`, its index inside it. The
    /// index is new data, unlike the modules: it is on the disk before it is moved, so a power cut never leaves an empty one.
    fn place(&self) -> Res<()> {
        let aside = self.dir.join(ASIDE);
        let tree = self.tree(&aside);
        let from = tree.join(KEPT);
        (self.depmod)(&["-b".as_ref(), aside.as_os_str(), "-m".as_ref(), "/lib/modules".as_ref(), &self.running])?;
        for name in names(&tree).iter().filter(|n| *n != KEPT && *n != ORDER && !BUILTIN.iter().any(|b| *n == b)) {
            let file = from.join(name);
            fs::rename(tree.join(name), &file).map_err(on(&from))?;
            let _ = fs::File::open(&file).and_then(|f| f.sync_all());
        }
        let dir = self.dir.join(&self.running);
        if let Some(old) = self.kept(&self.running) {
            remove(&old)?;
        }
        let to = dir.join(KEPT);
        fs::create_dir_all(&dir).and_then(|()| fs::rename(&from, &to)).map_err(on(&to))?;
        remove(&aside)
    }

    /// The index files of what is kept of the running version, linked into the version's folder, where modprobe looks.
    fn index(&self) -> Res<()> {
        let dir = self.dir.join(&self.running);
        let Some(kept) = self.kept(&self.running).filter(|_| !whole(&dir)) else { return Ok(()) };
        for name in names(&kept).iter().filter(|n| n.as_bytes().starts_with(b"modules.")) {
            let to = dir.join(name);
            remove(&to)
                .and_then(|()| link(&kept.join(name), &to).map_err(on(&to)))
                .map_err(|e| format!("the index of the running kernel's modules could not be linked: {e}"))?;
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
        let ours = format!("{KEPT}/");
        let index = fs::read(dir.join("modules.dep")).unwrap_or_default();
        if !index.split(|b| *b == b'\n').any(|l| l.starts_with(ours.as_bytes())) {
            return Ok(());
        }
        (self.depmod)(&["-b".as_ref(), at(self.root, "/").as_ref(), "-m".as_ref(), MODULES.as_ref(), version])
    }

    /// At a start: what was kept goes, except for the running kernel when it is still without its own modules; what an update
    /// that was cut short put aside goes too, or back to that kernel. What to say.
    fn clean(&self) -> Vec<String> {
        let mut said = vec![];
        let dir = self.dir.join(&self.running);
        for name in [UNFINISHED, ASIDE] {
            let aside = self.dir.join(name);
            let made = mark(&self.tree(&aside).join(KEPT));
            // one of this start is a transaction's that may be running
            if fs::symlink_metadata(&aside).is_err() || made.as_ref().is_some_and(|(boot, _)| *boot == self.boot) {
                continue;
            }
            let back = name == ASIDE && made.is_some() && !whole(&dir);
            let done = if back { self.place() } else { remove(&aside) };
            said.push(match (done, back) {
                (Ok(()), true) => "put back the running kernel's modules after an update that was cut short".into(),
                (Ok(()), false) => format!("removed {}, left by an update that was cut short", aside.display()),
                (Err(e), _) => format!("what an update that was cut short left could not be cleared: {e}"),
            });
        }
        // for those just put back, and after an update cut short between kmod's hook, which clears the index, and `index`
        said.extend(self.index().err());
        for version in names(&self.dir) {
            let of = self.dir.join(&version);
            // a removal cut short between the mark and its folder left that one, empty: only an empty folder goes here
            if real_folder(&of) && fs::remove_dir(of.join(KEPT)).is_ok() {
                let _ = fs::remove_dir(&of);
            }
            if self.kept(&version).is_none() || (version == self.running && !whole(&of)) {
                continue;
            }
            said.push(match self.drop_kept(&version) {
                Ok(()) => format!("removed the modules kept of the kernel {}", version.to_string_lossy()),
                Err(e) => format!("the modules kept of the kernel {} could not be removed: {e}", version.to_string_lossy()),
            });
        }
        said
    }

    /// COMMAND, given the PATHS of pacman's hook: what to say, or what went wrong.
    fn run(&self, command: &str, paths: &[u8]) -> Res<Vec<String>> {
        let touched = touches(paths, &self.running);
        match command {
            "save" if touched => self.save().map(|()| vec![]),
            "restore" => self.restore().map(|l| l.into_iter().collect()),
            "index" => self.index().map(|()| vec![]),
            "sign" => self.sign(touched).map(|l| l.into_iter().collect()),
            "clean" => Ok(self.clean()),
            _ => Ok(vec![]),
        }
    }
}

/// Whether PATHS, as pacman gives a hook its targets (one on a line, from the root), name the folder of VERSION.
fn touches(paths: &[u8], version: &OsStr) -> bool {
    let folder = [&MODULES.as_bytes()[1..], b"/", version.as_bytes(), b"/"].concat();
    paths.split(|b| *b == b'\n').any(|l| l == folder)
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

/// COMMAND on this system, given the PATHS of pacman's hook: what to say, or what went wrong.
fn run(command: &str, paths: &[u8]) -> Res<Vec<String>> {
    if !running_system() || on_overlay(MODULES) {
        return Ok(vec![]);
    }
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").map_err(|e| format!("this start's boot ID: {e}"))?;
    let (boot, free) = (boot.trim().to_string(), boot::free_bytes(MODULES).unwrap_or_default());
    Modules { root: "", dir: MODULES.into(), running: release(), boot, free, depmod: &depmod }.run(command, paths)
}

/// ARGS as the program got them (its own name first).
pub fn main(args: &[String]) -> i32 {
    sh::set_prog(PROG);
    let command = match args.get(1..).unwrap_or_default() {
        [c] if matches!(c.as_str(), "save" | "restore" | "index" | "sign" | "clean") => c.as_str(),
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
    if matches!(command, "save" | "sign") && !sh::stdin_is_terminal() {
        let _ = io::stdin().read_to_end(&mut paths);
    }
    // never println!, which ends the program when the terminal is gone
    match run(command, &paths) {
        Ok(said) => said.iter().for_each(|l| drop(writeln!(io::stdout(), "{PROG}: {l}"))),
        Err(e) => drop(writeln!(io::stderr(), "{PROG}: warning: {e}")),
    }
    0
}

#[cfg(test)]
mod tests;
