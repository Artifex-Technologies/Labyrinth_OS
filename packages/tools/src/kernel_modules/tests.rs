use super::*;
use crate::testutil::TempDir;
use std::cell::{Cell, RefCell};
use std::os::unix::fs::{symlink, PermissionsExt};

const A: &str = "7.3.8-1-cachyos";
const B: &str = "7.3.9-1-cachyos";
const C: &str = "7.3.10-1-cachyos";
const LTS: &str = "6.18.68-1-cachyos-lts";
const MAIN: &str = "linux-cachyos";
const EXT4: &str = "kernel/fs/ext4/ext4.ko.zst";
const LOOP: &str = "kernel/drivers/block/loop.ko.zst";
const NVIDIA: &str = "extramodules/nvidia.ko.zst";
const DKMS: &str = "updates/dkms/razerkbd.ko.zst";
/// The index files kmod's pacman hook clears out of a folder whose modules.order is gone
const INDEX: [&str; 11] = [
    "modules.alias",
    "modules.alias.bin",
    "modules.builtin.alias.bin",
    "modules.builtin.bin",
    "modules.dep",
    "modules.dep.bin",
    "modules.devname",
    "modules.softdep",
    "modules.symbols",
    "modules.symbols.bin",
    "modules.weakdep",
];

fn put(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// The files and links under DIR, as paths from it.
fn tree(dir: &Path) -> Vec<String> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
        for p in names(dir).iter().map(|n| dir.join(n)) {
            if fs::symlink_metadata(&p).unwrap().is_dir() {
                walk(base, &p, out);
            } else {
                out.push(p.strip_prefix(base).unwrap().to_string_lossy().into_owned());
            }
        }
    }
    let mut out = vec![];
    walk(dir, dir, &mut out);
    out
}

/// The modules an index file of the folder DIR names.
fn indexed(dir: &Path) -> Vec<String> {
    let text = fs::read_to_string(dir.join("modules.dep.bin")).unwrap_or_default();
    text.lines().map(|l| l.trim_end_matches(':').to_string()).collect()
}

/// depmod on the folder DIR, as far as these tests go: every index file, naming the modules found.
fn index_folder(dir: &Path) {
    let found: String = tree(dir).iter().filter(|f| f.contains(".ko")).map(|m| format!("{m}:\n")).collect();
    for name in INDEX {
        // depmod writes a new file, so another link to the old one keeps it
        let _ = fs::remove_file(dir.join(name));
        put(&dir.join(name), &found);
    }
}

/// kmod's pacman hook (60-depmod.hook) for the folder DIR.
fn kmod_hook(dir: &Path) {
    if whole(dir) {
        index_folder(dir);
    } else {
        INDEX.iter().for_each(|n| drop(fs::remove_file(dir.join(n))));
        let _ = fs::remove_dir(dir);
    }
}

/// A made-up system: kernels in packages, pacman's database, the kernel that runs, a stand-in for depmod.
struct System {
    _t: TempDir,
    root: String,
    running: OsString,
    boot: String,
    free: u64,
    /// the folders depmod ran on, from the root
    depmods: RefCell<Vec<String>>,
    broken: Cell<bool>,
}

impl System {
    /// linux-cachyos VERSION installed and running, with a module of NVIDIA's own package and one of DKMS's.
    fn new(version: &str) -> System {
        let t = TempDir::new();
        let root = t.p("root");
        fs::create_dir_all(at(&root, "/run")).unwrap();
        let depmods = RefCell::default();
        let (running, boot, broken) = (version.into(), "this start".into(), Cell::new(false));
        let s = System { _t: t, root, running, boot, free: ROOM, depmods, broken };
        s.install(MAIN, version);
        s.package("linux-cachyos-nvidia-open", version, &[NVIDIA]);
        put(&s.dir(version).join(DKMS), "DKMS's own");
        index_folder(&s.dir(version));
        s
    }

    fn dir(&self, version: &str) -> PathBuf {
        Path::new(&at(&self.root, MODULES)).join(version)
    }

    fn kept(&self, version: &str) -> PathBuf {
        self.dir(version).join(KEPT)
    }

    /// Package NAME with FILES in VERSION's folder installed.
    fn package(&self, name: &str, version: &str, files: &[&str]) {
        for f in files {
            put(&self.dir(version).join(f), &format!("{version} {f}"));
        }
        let list: String = files.iter().map(|f| format!("usr/lib/modules/{version}/{f}\n")).collect();
        let db = at(&self.root, &format!("/var/lib/pacman/local/{name}-{version}/files"));
        put(Path::new(&db), &format!("%FILES%\nusr/\n{list}\n"));
    }

    /// Kernel package NAME, with the headers' build folder.
    fn install(&self, name: &str, version: &str) {
        let files = [EXT4, LOOP, BUILTIN[0], BUILTIN[1], ORDER, "pkgbase", "vmlinuz", "build/include/generated/autoconf.h"];
        self.package(name, version, &files);
        put(&self.dir(version).join("pkgbase"), &format!("{name}\n"));
        put(&self.dir(version).join(ORDER), "kernel/fs/ext4/ext4.ko\nkernel/drivers/block/loop.ko\n");
    }

    /// Package NAME VERSION gone, as pacman removes it: its files, the folders that are empty then, its place in the database.
    fn uninstall(&self, name: &str, version: &str) {
        let db = at(&self.root, &format!("/var/lib/pacman/local/{name}-{version}"));
        let list = fs::read_to_string(format!("{db}/files")).unwrap();
        for f in list.lines().filter(|l| l.starts_with("usr/lib/modules/")) {
            let p = PathBuf::from(at(&self.root, &format!("/{f}")));
            fs::remove_file(&p).unwrap();
            for up in p.ancestors().skip(1).take_while(|u| u.starts_with(at(&self.root, MODULES))) {
                let _ = fs::remove_dir(up);
            }
        }
        fs::remove_dir_all(db).unwrap();
    }

    /// The kernel's package, NVIDIA's and DKMS's modules of the version FROM replaced by TO's, as an update does it between
    /// the hooks: DKMS's go before the transaction.
    fn update(&self, from: &str, to: &str) {
        let _ = fs::remove_dir_all(self.dir(from).join("updates"));
        self.uninstall(MAIN, from);
        self.uninstall("linux-cachyos-nvidia-open", from);
        self.install(MAIN, to);
        self.package("linux-cachyos-nvidia-open", to, &[NVIDIA]);
    }

    /// WORK with this system's `Modules`, which run DEPMOD.
    fn on<T>(&self, depmod: &dyn Fn(&[&OsStr]) -> Res<()>, work: impl FnOnce(&Modules) -> T) -> T {
        let (dir, running, boot) = (at(&self.root, MODULES).into(), self.running.clone(), self.boot.clone());
        work(&Modules { root: &self.root, dir, running, boot, free: self.free, depmod })
    }

    /// WORK with the stand-in for depmod.
    fn with<T>(&self, work: impl FnOnce(&Modules) -> T) -> T {
        let depmod = |args: &[&OsStr]| -> Res<()> {
            let [b, base, m, dir, version] = args else { panic!("{args:?}") };
            assert_eq!((b.to_str(), m.to_str()), (Some("-b"), Some("-m")));
            let folder = Path::new(base).join(Path::new(dir).strip_prefix("/").unwrap()).join(version);
            self.depmods.borrow_mut().push(folder.strip_prefix(&self.root).unwrap().to_string_lossy().into_owned());
            if self.broken.get() {
                return Err("depmod, exit code 1: no room".into());
            }
            index_folder(&folder);
            Ok(())
        };
        self.on(&depmod, work)
    }

    /// A transaction that touches the folders of VERSIONS and does WORK, with the hooks around it in their order; what
    /// `restore` said.
    fn transaction(&self, versions: &[&str], work: impl FnOnce()) -> Res<Option<String>> {
        let paths: String = versions.iter().map(|v| format!("usr/lib/modules/{v}/\n")).collect();
        let touched = touches(paths.as_bytes(), &self.running);
        let sign = self.sign();
        self.with(|m| if touched { m.save() } else { Ok(()) })?;
        work();
        let said = self.with(|m| m.restore());
        versions.iter().for_each(|v| kmod_hook(&self.dir(v)));
        self.with(|m| m.index())?;
        assert_eq!(self.sign(), sign, "the new kernel's start-up images are built after this");
        self.with(|m| m.sign(touched))?;
        said
    }

    fn clean(&self) -> Vec<String> {
        self.with(|m| m.clean())
    }

    fn sign(&self) -> Option<String> {
        fs::read_to_string(at(&self.root, REPLACED)).ok()
    }

    /// Nothing is put aside or half made.
    fn nothing_aside(&self) -> bool {
        names(Path::new(&at(&self.root, MODULES))).iter().all(|n| !n.as_bytes().starts_with(b"."))
    }
}

fn inode(p: &Path) -> u64 {
    fs::metadata(p).unwrap().ino()
}

fn in_kept(files: &[&str]) -> Vec<String> {
    files.iter().map(|f| format!("{KEPT}/{f}")).collect()
}

/// Every module of `System::new`, where they are kept
fn all_kept() -> Vec<String> {
    in_kept(&[NVIDIA, LOOP, EXT4, DKMS])
}

const SAID: &str = "the modules of the running kernel (7.3.8-1-cachyos) stay until the restart";

#[test]
fn an_update_leaves_the_running_kernel_s_modules_until_the_restart() {
    let s = System::new(A);
    let before: Vec<u64> = [EXT4, NVIDIA, DKMS].iter().map(|f| inode(&s.dir(A).join(f))).collect();
    assert_eq!(s.transaction(&[A, B], || s.update(A, B)).unwrap().as_deref(), Some(SAID));
    // the kernel's modules, NVIDIA's and DKMS's are the same files as before: links, so no room was needed
    let after: Vec<u64> = [EXT4, NVIDIA, DKMS].iter().map(|f| inode(&s.kept(A).join(f))).collect();
    assert_eq!(after, before);
    // the folder has the modules in a folder of their own and the index files, and nothing that a kernel's package has there
    let mut want: Vec<String> = INDEX.iter().map(|f| f.to_string()).collect();
    want.extend(in_kept(&INDEX));
    want.extend(all_kept());
    want.push(format!("{KEPT}/{MARK}"));
    want.sort();
    let mut have = tree(&s.dir(A));
    have.sort();
    assert_eq!(have, want);
    // modprobe finds every module where it is, also after kmod's hook cleared the index away
    assert_eq!(indexed(&s.dir(A)), all_kept());
    assert_eq!(*s.depmods.borrow(), ["usr/lib/modules/.labyrinth-kept/lib/modules/7.3.8-1-cachyos"], "once, before it is moved");
    assert!(s.nothing_aside());
    // it does not count as installed, and the desktop knows that a restart is wanted
    assert_eq!(boot::kernels(&s.root), [(MAIN.to_string(), B.to_string())]);
    assert_eq!(s.sign().as_deref(), Some("7.3.8-1-cachyos\n"));
    let said = s.with(|m| m.sign(true)).unwrap().unwrap();
    assert_eq!(said, "the running kernel (7.3.8-1-cachyos) is not installed any more: restart the computer");
}

#[test]
fn what_depmod_reads_beside_the_modules_names_them_in_their_new_place() {
    let s = System::new(A);
    s.with(|m| m.save()).unwrap();
    let tree = at(&s.root, "/usr/lib/modules/.labyrinth-kept/lib/modules/7.3.8-1-cachyos");
    let read = |f: &str| fs::read_to_string(format!("{tree}/{f}")).unwrap();
    assert_eq!(read(ORDER), "labyrinth-kept/kernel/fs/ext4/ext4.ko\nlabyrinth-kept/kernel/drivers/block/loop.ko\n");
    for f in BUILTIN {
        assert_eq!(read(f), format!("{A} {f}"));
    }
    assert_eq!(read(&format!("{KEPT}/{MARK}")), "this start\n7.3.8-1-cachyos\n");
}

#[test]
fn a_second_update_before_the_restart_leaves_them() {
    let s = System::new(A);
    s.transaction(&[A, B], || s.update(A, B)).unwrap();
    let kept = tree(&s.dir(A));
    // pacman names only the folders it touches, B's and C's
    assert_eq!(s.transaction(&[B, C], || s.update(B, C)), Ok(None));
    assert_eq!(tree(&s.dir(A)), kept);
    assert_eq!(indexed(&s.dir(A)), all_kept());
    assert!(!s.dir(B).exists(), "the one in between never ran");
    assert_eq!(s.depmods.borrow().len(), 1);
    assert!(s.sign().is_some());
}

#[test]
fn the_running_version_can_be_installed_again_before_the_restart() {
    let s = System::new(A);
    let of_the_packages = [EXT4, LOOP, NVIDIA, BUILTIN[0], BUILTIN[1], ORDER, "pkgbase", "vmlinuz"];
    s.transaction(&[A, B], || s.update(A, B)).unwrap();
    // pacman refuses a file that is there and that no package owns: what was kept has none of the packages' names
    let there = tree(&s.dir(A));
    assert!(there.iter().all(|f| !of_the_packages.contains(&f.as_str())), "{there:?}");
    assert_eq!(s.transaction(&[B, A], || s.update(B, A)), Ok(None));
    assert!(!s.kept(A).exists() && s.nothing_aside());
    assert_eq!(indexed(&s.dir(A)), [NVIDIA, LOOP, EXT4], "its own");
    assert_eq!(s.sign(), None, "no restart is wanted any more");
}

#[test]
fn an_index_that_still_names_what_was_kept_is_made_again() {
    let s = System::new(A);
    s.transaction(&[A, B], || s.update(A, B)).unwrap();
    s.update(B, A);
    // before kmod's hook runs, or without it
    s.with(|m| m.restore()).unwrap();
    assert_eq!(s.depmods.borrow().last().unwrap(), "usr/lib/modules/7.3.8-1-cachyos");
    assert_eq!(indexed(&s.dir(A)), [NVIDIA, LOOP, EXT4]);
}

#[test]
fn a_way_back_that_was_cut_short_leaves_a_whole_version_for_the_next_update() {
    let s = System::new(A);
    s.transaction(&[A, B], || s.update(A, B)).unwrap();
    // killed before its hooks: the version has its modules again, and an index that still names what was kept of it
    s.update(B, A);
    assert_eq!(indexed(&s.dir(A)), all_kept());
    s.transaction(&[A, B], || s.update(A, B)).unwrap();
    assert_eq!(indexed(&s.dir(A)), in_kept(&[NVIDIA, LOOP, EXT4]), "its own, in one kept folder");
}

#[test]
fn a_kernel_that_is_still_installed_keeps_its_own_folder() {
    let s = System::new(A);
    let before = tree(&s.dir(A));
    // the same version installed again, then only NVIDIA's package for it
    assert_eq!(s.transaction(&[A], || s.install(MAIN, A)), Ok(None));
    assert_eq!(s.transaction(&[A], || put(&s.dir(A).join(NVIDIA), "a newer driver")), Ok(None));
    assert_eq!(tree(&s.dir(A)), before);
    assert_eq!(fs::read_to_string(s.dir(A).join(NVIDIA)).unwrap(), "a newer driver");
    assert!(s.nothing_aside() && s.depmods.borrow().is_empty());
    assert_eq!(s.sign(), None);
}

#[test]
fn another_kernel_s_update_touches_nothing() {
    let s = System::new(A);
    s.install("linux-cachyos-lts", LTS);
    let before = tree(&s.dir(A));
    let update = || {
        s.uninstall("linux-cachyos-lts", LTS);
        s.install("linux-cachyos-lts", "6.18.69-1-cachyos-lts");
        assert!(s.nothing_aside(), "nothing is even put aside");
    };
    assert_eq!(s.transaction(&[LTS, "6.18.69-1-cachyos-lts"], update), Ok(None));
    assert!(!s.dir(LTS).exists() && s.sign().is_none());
    assert_eq!(tree(&s.dir(A)), before);
}

#[test]
fn a_kernel_removed_on_purpose_keeps_its_modules_until_the_restart_too() {
    let mut s = System::new(A);
    s.install("linux-cachyos-lts", LTS);
    index_folder(&s.dir(LTS));
    s.running = LTS.into();
    let said = s.transaction(&[LTS], || s.uninstall("linux-cachyos-lts", LTS)).unwrap();
    assert!(said.unwrap().contains(LTS));
    assert_eq!(indexed(&s.dir(LTS)), in_kept(&[LOOP, EXT4]));
    assert!(replaced(&s.root, LTS.as_ref()) && !replaced(&s.root, A.as_ref()));
    assert_eq!(s.sign(), Some(format!("{LTS}\n")));
}

#[test]
fn the_sign_waits_for_a_kernel_to_restart_into() {
    // the only kernel removed, another one installed with the next transaction, which names only that one's folder
    let s = System::new(A);
    let remove_all = || {
        s.uninstall(MAIN, A);
        s.uninstall("linux-cachyos-nvidia-open", A);
    };
    assert_eq!(s.transaction(&[A], remove_all).unwrap().as_deref(), Some(SAID));
    assert_eq!(indexed(&s.dir(A)), all_kept());
    assert_eq!(s.sign(), None);
    assert_eq!(s.transaction(&[LTS], || s.install("linux-cachyos-lts", LTS)), Ok(None));
    assert_eq!(s.sign().as_deref(), Some("7.3.8-1-cachyos\n"));
}

#[test]
fn files_other_packages_have_in_the_version_s_folder_stay_theirs() {
    let mut s = System::new(A);
    // the kernel updated, NVIDIA's package for the old one held back
    let update = || {
        s.uninstall(MAIN, A);
        s.install(MAIN, B);
    };
    s.transaction(&[A, B], update).unwrap();
    assert_eq!(indexed(&s.dir(A)), all_kept());
    s.running = B.into();
    assert_eq!(s.clean(), ["removed the modules kept of the kernel 7.3.8-1-cachyos"]);
    assert_eq!(tree(&s.dir(A)), [NVIDIA, DKMS], "what was ours is gone, what was not is there");
}

#[test]
fn a_start_with_another_kernel_removes_what_was_kept() {
    let mut s = System::new(A);
    s.transaction(&[A, B], || s.update(A, B)).unwrap();
    // the same kernel once more: it still needs them
    s.boot = "another start".into();
    assert_eq!(s.clean(), Vec::<String>::new());
    assert_eq!(indexed(&s.dir(A)), all_kept());
    // a folder that only has the name, without the mark
    let others = s.kept("5.0-other").join(EXT4);
    put(&others, "someone's");
    s.running = B.into();
    let own = tree(&s.dir(B));
    assert_eq!(s.clean(), ["removed the modules kept of the kernel 7.3.8-1-cachyos"]);
    assert!(!s.dir(A).exists(), "the folder went with them");
    assert_eq!(tree(&s.dir(B)), own);
    assert!(others.exists());
    assert_eq!(s.clean(), Vec::<String>::new());
}

#[test]
fn a_removal_that_was_cut_short_is_finished_at_the_next_start() {
    let mut s = System::new(A);
    s.transaction(&[A, B], || s.update(A, B)).unwrap();
    s.running = B.into();
    if sh::euid() != 0 {
        // the last folder cannot be emptied: the mark, which goes after everything else, is still there
        let last = s.kept(A).join(DKMS).parent().unwrap().to_path_buf();
        let mode = |m: u32| fs::set_permissions(&last, fs::Permissions::from_mode(m)).unwrap();
        mode(0o555);
        let said = s.clean();
        assert!(
            said.len() == 1 && said[0].starts_with("the modules kept of the kernel 7.3.8-1-cachyos could not be removed: "),
            "{said:?}"
        );
        assert!(mark(&s.kept(A)).is_some() && !s.kept(A).join("kernel").exists());
        mode(0o755);
    }
    assert_eq!(s.clean(), ["removed the modules kept of the kernel 7.3.8-1-cachyos"]);
    assert!(!s.dir(A).exists());
}

#[test]
fn a_removal_cut_short_at_its_last_step_leaves_no_empty_folder() {
    let mut s = System::new(A);
    s.running = B.into();
    s.install(MAIN, B);
    // the mark was gone, its folder not yet: beside the owner's own file, and alone
    fs::create_dir(s.kept(A)).unwrap();
    fs::create_dir_all(s.kept(LTS)).unwrap();
    let before = tree(&s.dir(A));
    assert_eq!(s.clean(), Vec::<String>::new());
    assert!(!s.kept(A).exists() && !s.dir(LTS).exists());
    assert_eq!(tree(&s.dir(A)), before);
}

#[test]
fn nothing_goes_through_a_link_or_out_of_a_copy() {
    let mut s = System::new(A);
    s.transaction(&[A, B], || s.update(A, B)).unwrap();
    let outside = |f: &str| PathBuf::from(at(&s.root, "/srv")).join(f);
    let copy = |to: &Path| tree(&s.dir(A)).iter().for_each(|f| put(&to.join(f), &fs::read_to_string(s.dir(A).join(f)).unwrap()));
    // the old version's folder copied out of the modules' folder and linked back, under another name and under a version's
    // whose mark it has; another name for the folder itself; and a copy of it beside it, with a file of the owner's
    let (backup, same) = (outside("backup"), outside("same"));
    copy(&backup);
    symlink(&backup, s.dir("backup")).unwrap();
    copy(&same);
    fs::write(same.join(KEPT).join(MARK), format!("a start\n{C}\n")).unwrap();
    symlink(&same, s.dir(C)).unwrap();
    symlink(A, s.dir("current")).unwrap();
    let mine = s.dir("7.3.8-1-cachyos.mine");
    copy(&mine);
    put(&mine.join("note"), "the owner's");
    // the owner's papers in a link with the name of what is kept, with a file that has the mark's name and one that has its text
    let papers = outside("papers");
    put(&papers.join("thesis"), "years of work");
    put(&papers.join(MARK), &format!("a start\n{LTS}\n"));
    fs::create_dir_all(s.dir(LTS)).unwrap();
    symlink(&papers, s.kept(LTS)).unwrap();
    // and an empty folder of that name behind a link
    let empty = outside("empty");
    fs::create_dir_all(empty.join(KEPT)).unwrap();
    symlink(&empty, s.dir("empty")).unwrap();
    let theirs = || [&backup, &same, &mine, &papers].map(|d| tree(d));
    let before = theirs();
    // while the old kernel runs nothing goes, by whatever name its folder is reached
    s.boot = "another start".into();
    assert_eq!(s.clean(), Vec::<String>::new());
    assert_eq!(indexed(&s.dir(A)), all_kept());
    // with the new one only what was kept goes
    s.running = B.into();
    assert_eq!(s.clean(), ["removed the modules kept of the kernel 7.3.8-1-cachyos"]);
    assert_eq!(theirs(), before);
    assert!(empty.join(KEPT).exists());
    // and an update of a kernel whose folder is a link, or has such a one in it, leaves those too
    for version in [C, LTS] {
        s.running = version.into();
        s.with(|m| m.restore().and_then(|_| m.index()).and_then(|()| m.forget())).unwrap();
        assert_eq!(theirs(), before, "{version}");
    }
}

/// A transaction that was killed half way through the removal of A: no hook after it ran.
fn cut_short(s: &System) {
    s.with(|m| m.save()).unwrap();
    for f in ["vmlinuz", "pkgbase", ORDER, EXT4, NVIDIA] {
        fs::remove_file(s.dir(A).join(f)).unwrap();
    }
}

#[test]
fn the_next_transaction_finishes_one_that_was_cut_short() {
    let s = System::new(A);
    cut_short(&s);
    fs::remove_dir_all(at(&s.root, "/var/lib/pacman/local/linux-cachyos-7.3.8-1-cachyos")).unwrap();
    // the update once more: what is left of A's folder is not put aside over the whole set
    s.with(|m| m.save()).unwrap();
    // pacman names only B's folder now
    assert_eq!(s.transaction(&[B], || s.install(MAIN, B)).unwrap().as_deref(), Some(SAID));
    assert_eq!(indexed(&s.dir(A)), all_kept());
    assert!(s.nothing_aside() && s.sign().is_some());
}

#[test]
fn what_a_transaction_that_removed_nothing_left_goes_with_the_next_one() {
    let s = System::new(A);
    let before = tree(&s.dir(A));
    s.with(|m| m.save()).unwrap();
    // also with one that is about another kernel
    assert_eq!(s.transaction(&[LTS], || s.install("linux-cachyos-lts", LTS)), Ok(None));
    assert!(s.nothing_aside() && s.sign().is_none());
    assert_eq!(tree(&s.dir(A)), before);
}

#[test]
fn a_start_clears_what_an_update_that_was_cut_short_left() {
    let mut s = System::new(A);
    let before = tree(&s.dir(A));
    s.with(|m| m.save()).unwrap();
    // one the computer went off in the middle of making, beside a whole one
    let (half, aside) = (s.dir(UNFINISHED), s.dir(ASIDE));
    put(&half.join("lib/modules").join(A).join(KEPT).join(MARK), "an earlier start\n7.3.8-1-cachyos\n");
    assert_eq!(s.clean().len(), 1, "the half one; the other is of this start, and its transaction may be running");
    assert!(!half.exists() && aside.exists());
    s.boot = "the next start".into();
    let said = s.clean();
    assert!(said.len() == 1 && said[0].starts_with("removed ") && said[0].contains("/.labyrinth-kept, "), "{said:?}");
    assert!(s.nothing_aside());
    assert_eq!(tree(&s.dir(A)), before, "the kernel that runs is installed: its folder is its own");
    // one killed right after its folder was made has no mark yet
    fs::create_dir_all(&half).unwrap();
    assert_eq!(s.clean().len(), 1);
    assert!(s.nothing_aside());
}

#[test]
fn the_old_kernel_started_again_after_a_power_cut_gets_its_modules_back() {
    let mut s = System::new(A);
    cut_short(&s);
    s.boot = "the next start".into();
    assert_eq!(s.clean(), ["put back the running kernel's modules after an update that was cut short"]);
    assert_eq!(indexed(&s.dir(A)), all_kept());
    assert!(s.nothing_aside());
    // or the power went after kmod's hook had cleared their index, before it was linked again
    kmod_hook(&s.dir(A));
    assert!(indexed(&s.dir(A)).is_empty());
    assert_eq!(s.clean(), Vec::<String>::new());
    assert_eq!(indexed(&s.dir(A)), all_kept());
    kmod_hook(&s.dir(A));
    assert_eq!(s.with(|m| m.restore()), Ok(None), "by hand, without a restart");
    assert_eq!(indexed(&s.dir(A)), all_kept());
    // with another kernel it goes, here or in a system rolled back to a snapshot from the middle of an update
    let mut s = System::new(A);
    cut_short(&s);
    (s.boot, s.running) = ("the next start".into(), B.into());
    assert_eq!(s.clean().len(), 1);
    assert!(s.nothing_aside() && !s.kept(A).exists());
}

#[test]
fn beside_arch_s_hook_nothing_is_kept_twice_and_the_desktop_still_knows() {
    // kernel-modules-hook copies the whole folder before the transaction and puts it back after it, before `restore`
    let s = System::new(A);
    let before = tree(&s.dir(A));
    let update = || {
        let copy: Vec<(PathBuf, String)> =
            before.iter().map(|f| s.dir(A).join(f)).map(|p| (p.clone(), fs::read_to_string(p).unwrap())).collect();
        s.update(A, B);
        copy.iter().for_each(|(p, text)| put(p, text));
    };
    assert_eq!(s.transaction(&[A, B], update), Ok(None));
    assert!(s.nothing_aside());
    assert_eq!(tree(&s.dir(A)), before, "its folder is left as it put it");
    assert_eq!(boot::kernels(&s.root), [(MAIN.to_string(), B.to_string())], "one kernel is installed");
    assert_eq!(s.sign().as_deref(), Some("7.3.8-1-cachyos\n"));
}

#[test]
fn an_update_that_brings_the_hooks_themselves_still_asks_for_the_restart() {
    // nothing was put aside: the hook before the transaction was not there yet
    let s = System::new(A);
    s.update(A, B);
    assert_eq!(s.with(|m| m.restore()), Ok(None));
    s.with(|m| m.index().and_then(|()| m.sign(true))).unwrap();
    assert!(!s.kept(A).exists() && s.sign().is_some());
    // a transaction that does not name the running kernel's folder says nothing about it (in a container `uname -r` is the
    // host's, a kernel the system does not have)
    let mut s = System::new(A);
    s.running = "7.0-host".into();
    assert_eq!(s.transaction(&[A, B], || s.update(A, B)), Ok(None));
    assert!(!s.dir("7.0-host").exists() && s.sign().is_none());
}

#[test]
fn odd_names_links_and_modules_on_another_file_system() {
    // a version and a module with bytes that are no text, a module that is a link, one behind a link to a folder outside the
    // version's (Arch's old extramodules), one that is gone, one whose file is on another file system, one that is named twice,
    // and paths that lead out
    let version = OsString::from_vec(b"7.3-\xff odd".to_vec());
    let mut s = System::new(A);
    let modules = PathBuf::from(at(&s.root, MODULES));
    let dir = modules.join(&version);
    let odd = OsString::from_vec(b"kernel/a\xfe b.ko".to_vec());
    put(&dir.join(&odd), "odd");
    put(&dir.join("kernel/real.ko"), "real");
    symlink("real.ko", dir.join("kernel/link.ko")).unwrap();
    put(&modules.join("extramodules-7.3/x.ko"), "outside");
    symlink("../extramodules-7.3", dir.join("extramodules")).unwrap();
    symlink("/proc/version", dir.join("kernel/far.ko")).unwrap();
    symlink("nowhere", dir.join("kernel/gone.ko")).unwrap();
    put(&dir.join(ORDER), "");
    let mut list = [odd.as_bytes(), b":\n"].concat();
    list.extend_from_slice(b"kernel/link.ko: kernel/real.ko\nkernel/real.ko:\nextramodules/x.ko:\nkernel/gone.ko:\n");
    list.extend_from_slice(b"kernel/far.ko:\nkernel/real.ko:\nkernel//real.ko:\n/proc/version:\n../../../../run:\n");
    fs::write(dir.join("modules.dep"), list).unwrap();
    s.running = version;
    s.with(|m| m.save()).unwrap();
    assert_eq!(fs::read_to_string(dir.join("kernel/real.ko")).unwrap(), "real", "the kernel's own files are only read");
    fs::remove_dir_all(&dir).unwrap();
    s.with(|m| m.restore()).unwrap();
    let kept = dir.join(KEPT);
    let text = |f: &OsStr| fs::read_to_string(kept.join(f)).unwrap();
    assert_eq!(text(&odd), "odd");
    assert_eq!((text("kernel/link.ko".as_ref()), text("extramodules/x.ko".as_ref())), ("real".into(), "outside".into()));
    let links = [&kept.join("kernel/link.ko"), &kept.join("extramodules")].map(|p| fs::symlink_metadata(p).unwrap().is_symlink());
    assert_eq!(links, [false, false], "the files themselves");
    assert!(!kept.join("kernel/gone.ko").exists());
    assert_eq!(text("kernel/far.ko".as_ref()), fs::read_to_string("/proc/version").unwrap(), "a copy where no link can be");
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o7600;
    let modes = (mode(Path::new("/proc/version")), mode(&kept.join("kernel/far.ko")));
    assert_eq!(modes, (0o400, 0o600), "root's own file, with none of that one's rights");
    let folders: Vec<OsString> = names(&kept).into_iter().filter(|n| kept.join(n).is_dir()).collect();
    assert_eq!(folders, ["extramodules", "kernel"], "nothing from outside the version's folder");
    assert!(dir.join("modules.dep.bin").exists());
    // and it goes again
    s.running = B.into();
    assert_eq!(s.clean().len(), 1);
    assert!(!dir.exists());
}

#[test]
fn what_cannot_be_done_is_said_in_one_line_and_nothing_half_stays() {
    // no index to go by: nothing is put aside
    let s = System::new(A);
    fs::remove_file(s.dir(A).join("modules.dep")).unwrap();
    let e = s.with(|m| m.save()).unwrap_err();
    assert!(e.starts_with("the running kernel's modules could not be put aside (") && e.contains("/modules.dep: "), "{e}");
    assert!(!e.contains('\n') && s.nothing_aside());
    // the disk is nearly full: the update gets the room of the old modules, also of those an earlier one left aside
    let mut s = System::new(A);
    s.with(|m| m.save()).unwrap();
    s.free = ROOM - 1;
    let e = s.with(|m| m.save()).unwrap_err();
    assert!(e.starts_with("the running kernel's modules could not be put aside (less than 1 GiB is free, "), "{e}");
    assert!(!e.contains('\n') && s.nothing_aside());
    // depmod fails after the update: nothing goes into the version's folder, the desktop knows of the restart all the same, and
    // what was put aside stays for another try
    let s = System::new(A);
    s.broken.set(true);
    let e = s.transaction(&[A, B], || s.update(A, B)).unwrap_err();
    assert!(e.contains("(depmod, exit code 1: no room)") && e.ends_with("`run0 labyrinth-kernel-modules restore` tries again"), "{e}");
    assert!(!e.contains('\n') && !s.kept(A).exists());
    assert_eq!(s.sign().as_deref(), Some("7.3.8-1-cachyos\n"));
    s.broken.set(false);
    assert_eq!(s.with(|m| m.restore()).unwrap().as_deref(), Some(SAID));
    assert_eq!(indexed(&s.dir(A)), all_kept());
    // the index cannot be linked: at a start that is said too
    if sh::euid() != 0 {
        let mode = |m: u32| fs::set_permissions(s.dir(A), fs::Permissions::from_mode(m)).unwrap();
        mode(0o555);
        let (e, said) = (s.with(|m| m.index()).unwrap_err(), s.clean());
        mode(0o755);
        assert!(e.starts_with("the index of the running kernel's modules could not be linked: ") && !e.contains('\n'), "{e}");
        assert_eq!(said, [e]);
    }
}

#[test]
fn pacman_s_paths_name_the_running_version_s_folder() {
    let paths = b"usr/lib/modules/7.3.8-1-cachyos/\nusr/lib/modules/7.3.9-1-cachyos/\n";
    assert!(touches(paths, A.as_ref()) && touches(paths, B.as_ref()));
    assert!(!touches(paths, C.as_ref()) && !touches(paths, "7.3.8-1".as_ref()) && !touches(b"", A.as_ref()));
}

#[test]
fn each_command_does_its_part() {
    let folders = |v: &[&str]| v.iter().map(|v| format!("usr/lib/modules/{v}/\n")).collect::<String>();
    let s = System::new(A);
    let run = |command: &str, v: &[&str]| s.with(|m| m.run(command, folders(v).as_bytes()));
    let nothing = || Ok(Vec::<String>::new());
    // before a transaction that is about other kernels nothing is put aside, before one about the running one it is
    assert_eq!(run("save", &[LTS, B]), nothing());
    assert!(s.nothing_aside());
    assert_eq!(run("save", &[A, B]), nothing());
    assert!(!s.nothing_aside());
    s.update(A, B);
    assert_eq!(run("restore", &[]), Ok(vec![SAID.to_string()]));
    kmod_hook(&s.dir(A));
    assert_eq!(run("index", &[]), nothing());
    assert_eq!(indexed(&s.dir(A)), all_kept());
    let asks = "the running kernel (7.3.8-1-cachyos) is not installed any more: restart the computer";
    assert_eq!(run("sign", &[A, B]), Ok(vec![asks.to_string()]));
    assert_eq!(run("clean", &[]), nothing(), "the kernel still runs");
    assert_eq!(run("remove", &[A]), nothing());
    assert_eq!(indexed(&s.dir(A)), all_kept());
    // where nothing was kept, only a transaction that names the running kernel's folder is asked about it
    let s = System::new(A);
    s.update(A, B);
    let sign = |v: &[&str]| s.with(|m| m.run("sign", folders(v).as_bytes()));
    assert_eq!(sign(&[B, LTS]), nothing());
    assert_eq!(s.sign(), None);
    assert_eq!(sign(&[B, A]), Ok(vec![asks.to_string()]));
    assert!(s.sign().is_some());
}

#[test]
fn only_the_first_process_s_system_is_the_one_that_runs() {
    let gone = || Err(io::Error::from(io::ErrorKind::NotFound));
    let hidden = || Err(io::Error::from(io::ErrorKind::PermissionDenied));
    assert!(same_system(Ok((1, 256)), Ok((1, 256))));
    assert!(!same_system(Ok((1, 256)), Ok((1, 300))) && !same_system(Ok((1, 256)), Ok((2, 256))), "a chroot");
    assert!(!same_system(Ok((1, 256)), hidden()));
    assert!(!same_system(gone(), Ok((1, 256))), "a chroot without /proc");
    assert!(same_system(hidden(), Ok((1, 256))), "a sandbox that hides the first process");
}

/// With the real depmod: the index it makes from what was put aside names every module in its new place.
#[test]
fn the_real_depmod_makes_the_index_for_the_new_place() {
    if !sh::have("depmod") {
        eprintln!("skipped: depmod is not installed");
        return;
    }
    let s = System::new(A);
    s.on(&depmod, |m| m.save()).unwrap();
    s.update(A, B);
    s.on(&depmod, |m| m.restore()).unwrap();
    let listed = |f: &str| {
        let text = fs::read_to_string(s.dir(A).join(f)).unwrap();
        let mut l: Vec<String> = text.lines().map(|l| l.trim_end_matches(':').to_string()).collect();
        l.sort();
        l
    };
    assert_eq!(listed("modules.dep"), all_kept());
    // the binary one, which modprobe reads, by its magic number
    assert!(fs::read(s.dir(A).join("modules.dep.bin")).unwrap().starts_with(&[0xb0, 0x07, 0xf4, 0x57]));
    // the version installed again: the folder's own index, by the real one too
    s.update(B, A);
    s.on(&depmod, |m| m.restore()).unwrap();
    assert_eq!(listed("modules.dep"), [NVIDIA, LOOP, EXT4]);
}
