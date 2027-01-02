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
    /// the files that were put on the disk, from the root
    flushed: RefCell<Vec<String>>,
    /// each time that everything was: how many versions were put aside or kept then
    synced: RefCell<Vec<usize>>,
    /// the disk takes nothing more
    stuck: Cell<bool>,
    broken: Cell<bool>,
}

impl System {
    /// linux-cachyos VERSION installed and running, with a module of NVIDIA's own package and one of DKMS's.
    fn new(version: &str) -> System {
        let t = TempDir::new();
        let root = t.p("root");
        fs::create_dir_all(at(&root, "/run")).unwrap();
        let (depmods, flushed) = (RefCell::default(), RefCell::default());
        let (running, boot, broken) = (version.into(), "this start".into(), Cell::new(false));
        let (synced, stuck) = (RefCell::default(), Cell::new(false));
        let s = System { _t: t, root, running, boot, free: ROOM, depmods, flushed, synced, stuck, broken };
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
        let flush = |file: &Path| {
            self.flushed.borrow_mut().push(file.strip_prefix(&self.root).unwrap().to_string_lossy().into_owned());
            super::flush(file)
        };
        let sync = |folder: &Path| {
            assert_eq!(folder, Path::new(&at(&self.root, MODULES)));
            let sets = [folder.join(ASIDE).join("lib/modules"), folder.into()].map(|f| {
                let has = |v: &OsString| tree_of(&f, v).exists();
                names(&f).iter().filter(|v| has(v)).count()
            });
            self.synced.borrow_mut().push(sets.iter().sum());
            if self.stuck.get() {
                Err(io::ErrorKind::StorageFull.into())
            } else {
                Ok(())
            }
        };
        let on_boot = placed::versions(&self.root);
        work(&Modules { root: &self.root, dir, running, on_boot, boot, free: self.free, depmod, flush: &flush, sync: &sync })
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

    /// COMMAND for the folders of VERSIONS: what it said, a warning as its words.
    fn run(&self, command: &str, versions: &[&str]) -> Vec<String> {
        let paths: String = versions.iter().map(|v| format!("usr/lib/modules/{v}/\n")).collect();
        self.with(|m| m.run(command, paths.as_bytes()))
            .into_iter()
            .map(|line| line.unwrap_or_else(|why| format!("warning: {why}")))
            .collect()
    }

    /// A transaction that touches the folders of VERSIONS and does WORK, with the hooks around it in their order; what the hooks said, but
    /// for the wish for a restart.
    fn transaction(&self, versions: &[&str], work: impl FnOnce()) -> Vec<String> {
        self.transaction_with(versions, work, || {})
    }

    /// The same, where the hooks between `index` and `sign` do IMAGES.
    fn transaction_with(&self, versions: &[&str], work: impl FnOnce(), images: impl FnOnce()) -> Vec<String> {
        let sign = self.sign();
        let mut said = self.run("save", versions);
        work();
        said.extend(self.run("restore", versions));
        versions.iter().for_each(|v| kmod_hook(&self.dir(v)));
        said.extend(self.run("index", versions));
        assert_eq!(self.sign(), sign, "the new kernel's start-up images are built after this");
        images();
        said.extend(self.run("sign", versions).into_iter().filter(|l| !l.ends_with(" isn't installed anymore")));
        said
    }

    fn clean(&self) -> Vec<String> {
        self.run("clean", &[])
    }

    fn sign(&self) -> Option<String> {
        fs::read_to_string(at(&self.root, REPLACED)).ok()
    }

    /// Nothing is put aside or half made.
    fn nothing_aside(&self) -> bool {
        names(Path::new(&at(&self.root, MODULES))).iter().all(|n| !n.as_bytes().starts_with(b"."))
    }
}

/// The mark of what is kept of VERSION in the folder DIR of versions.
fn tree_of(dir: &Path, version: &OsStr) -> PathBuf {
    dir.join(version).join(KEPT).join(MARK)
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

const SAID: &str = "the modules of the running kernel (7.3.8-1-cachyos) stay until you restart";
const NOTHING: [&str; 0] = [];

#[test]
fn an_update_leaves_the_running_kernel_s_modules_until_the_restart() {
    let s = System::new(A);
    let before: Vec<u64> = [EXT4, NVIDIA, DKMS].iter().map(|f| inode(&s.dir(A).join(f))).collect();
    assert_eq!(s.transaction(&[A, B], || s.update(A, B)), [SAID]);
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
    assert_eq!(*s.depmods.borrow(), ["usr/lib/modules/.labyrinth-kept.new/lib/modules/7.3.8-1-cachyos"], "once, before the update");
    assert!(s.nothing_aside());
    // it does not count as installed, and the desktop knows that a restart is wanted
    assert_eq!(boot::kernels(&s.root), [(MAIN.to_string(), B.to_string())]);
    assert_eq!(s.sign().as_deref(), Some("7.3.8-1-cachyos\n"));
    assert_eq!(s.run("sign", &[A]), ["the running kernel (7.3.8-1-cachyos) isn't installed anymore"]);
}

#[test]
fn what_depmod_reads_beside_the_modules_names_them_in_their_new_place() {
    let s = System::new(A);
    assert_eq!(s.run("save", &[A]), NOTHING);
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
    s.transaction(&[A, B], || s.update(A, B));
    let kept = tree(&s.dir(A));
    // pacman names only the folders it touches, B's and C's
    assert_eq!(s.transaction(&[B, C], || s.update(B, C)), NOTHING);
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
    s.transaction(&[A, B], || s.update(A, B));
    // pacman refuses a file that is there and that no package owns: what was kept has none of the packages' names
    let there = tree(&s.dir(A));
    assert!(there.iter().all(|f| !of_the_packages.contains(&f.as_str())), "{there:?}");
    assert_eq!(s.transaction(&[B, A], || s.update(B, A)), NOTHING);
    assert!(!s.kept(A).exists() && s.nothing_aside());
    assert_eq!(indexed(&s.dir(A)), [NVIDIA, LOOP, EXT4], "its own");
    assert_eq!(s.sign(), None, "no restart is wanted any more");
}

#[test]
fn an_index_that_still_names_what_was_kept_is_made_again() {
    let s = System::new(A);
    s.transaction(&[A, B], || s.update(A, B));
    s.update(B, A);
    // before kmod's hook runs, or without it
    assert_eq!(s.run("restore", &[A, B]), NOTHING);
    assert_eq!(s.depmods.borrow().last().unwrap(), "usr/lib/modules/7.3.8-1-cachyos");
    assert_eq!(indexed(&s.dir(A)), [NVIDIA, LOOP, EXT4]);
}

#[test]
fn a_way_back_that_was_cut_short_leaves_a_whole_version_for_the_next_update() {
    let s = System::new(A);
    s.transaction(&[A, B], || s.update(A, B));
    // killed before its hooks: the version has its modules again, and an index that still names what was kept of it
    s.update(B, A);
    assert_eq!(indexed(&s.dir(A)), all_kept());
    // what that one had not made again (DKMS's) is only in what was kept before
    s.transaction(&[A, B], || s.update(A, B));
    assert_eq!(indexed(&s.dir(A)), all_kept());
    assert!(s.nothing_aside());
    // where nothing is missing it is put aside anew
    s.update(B, A);
    put(&s.dir(A).join(DKMS), "DKMS's own");
    s.transaction(&[A, B], || s.update(A, B));
    assert_eq!((indexed(&s.dir(A)), s.depmods.borrow().len()), (all_kept(), 3));
}

#[test]
fn a_kernel_that_is_still_installed_keeps_its_own_folder() {
    let s = System::new(A);
    let before = tree(&s.dir(A));
    // the same version installed again, then only NVIDIA's package for it
    assert_eq!(s.transaction(&[A], || s.install(MAIN, A)), NOTHING);
    assert_eq!(s.transaction(&[A], || put(&s.dir(A).join(NVIDIA), "a newer driver")), NOTHING);
    assert_eq!(tree(&s.dir(A)), before);
    assert_eq!(fs::read_to_string(s.dir(A).join(NVIDIA)).unwrap(), "a newer driver");
    assert!(s.nothing_aside() && s.depmods.borrow().iter().all(|folder| folder.contains(UNFINISHED)));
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
    assert_eq!(s.transaction(&[LTS, "6.18.69-1-cachyos-lts"], update), NOTHING);
    assert!(!s.dir(LTS).exists() && s.sign().is_none());
    assert_eq!(tree(&s.dir(A)), before);
}

#[test]
fn a_kernel_removed_on_purpose_keeps_its_modules_until_the_restart_too() {
    let mut s = System::new(A);
    s.install("linux-cachyos-lts", LTS);
    index_folder(&s.dir(LTS));
    s.running = LTS.into();
    let said = s.transaction(&[LTS], || s.uninstall("linux-cachyos-lts", LTS));
    assert!(said.len() == 1 && said[0].contains(LTS), "{said:?}");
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
    assert_eq!(s.transaction(&[A], remove_all), [SAID]);
    assert_eq!(indexed(&s.dir(A)), all_kept());
    assert_eq!(s.sign(), None);
    assert_eq!(s.transaction(&[LTS], || s.install("linux-cachyos-lts", LTS)), NOTHING);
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
    s.transaction(&[A, B], update);
    assert_eq!(indexed(&s.dir(A)), all_kept());
    s.running = B.into();
    assert_eq!(s.clean(), ["removed the kept modules of the kernel 7.3.8-1-cachyos"]);
    assert_eq!(tree(&s.dir(A)), [NVIDIA, DKMS], "what was ours is gone, what was not is there");
}

#[test]
fn a_start_with_another_kernel_removes_what_was_kept() {
    let mut s = System::new(A);
    s.transaction(&[A, B], || s.update(A, B));
    // the same kernel once more: it still needs them
    s.boot = "another start".into();
    assert_eq!(s.clean(), NOTHING);
    assert_eq!(indexed(&s.dir(A)), all_kept());
    // a folder that only has the name, without the mark
    let others = s.kept("5.0-other").join(EXT4);
    put(&others, "someone's");
    s.running = B.into();
    let own = tree(&s.dir(B));
    assert_eq!(s.clean(), ["removed the kept modules of the kernel 7.3.8-1-cachyos"]);
    assert!(!s.dir(A).exists(), "the folder went with them");
    assert_eq!(tree(&s.dir(B)), own);
    assert!(others.exists());
    assert_eq!(s.clean(), NOTHING);
}

/// The system starts through systemd-boot, and the images on /boot have the kernels VERSIONS.
fn images_with(s: &System, versions: &[&str]) {
    let put = |path: &str, text: &str| put(Path::new(&at(&s.root, path)), text);
    put(boot::CMDLINE, "quiet\n");
    put("/etc/os-release", "ID=labyrinth\n");
    let folder = at(&s.root, "/boot/EFI/Linux");
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    for (n, version) in versions.iter().enumerate() {
        let (mut image, uname) = (vec![], boot::pe::Source::Bytes(version.as_bytes().to_vec()));
        boot::pe::write(&boot::pe::tests::stub(), &[(".uname", uname)], &mut image).unwrap();
        fs::write(format!("{folder}/labyrinth-linux-{n}.efi"), image).unwrap();
    }
}

/// The image of the new kernel could not be made: the one of the old kernel is on /boot still, and starts the computer once more, also
/// when somebody has started another kernel meanwhile.
#[test]
fn a_kernel_in_an_image_on_boot_keeps_its_modules() {
    let mut s = System::new(A);
    s.transaction(&[A, B], || s.update(A, B));
    (s.boot, s.running) = ("the next start".into(), LTS.into());
    images_with(&s, &[LTS, A]);
    kmod_hook(&s.dir(A));
    assert_eq!(s.clean(), NOTHING);
    assert_eq!(indexed(&s.dir(A)), all_kept(), "with their index");
    // where that cannot be told
    put(Path::new(&at(&s.root, "/boot/EFI/Linux/labyrinth-linux-1.efi")), "cut short");
    assert_eq!(s.clean(), NOTHING);
    fs::remove_dir_all(at(&s.root, "/boot")).unwrap();
    assert_eq!(s.clean(), NOTHING);
    assert!(s.kept(A).exists());
    // nor below the place of a /boot that is not mounted
    images_with(&s, &[LTS, B]);
    let fstab = at(&s.root, "/etc/fstab");
    put(Path::new(&fstab), "UUID=1 / btrfs subvol=/@ 0 0\nUUID=2 /boot vfat umask=0077 0 2\n");
    assert_eq!(s.clean(), NOTHING);
    assert!(s.kept(A).exists());
    fs::remove_file(&fstab).unwrap();
    // nor where the images' place is no folder that can be read
    let there = at(&s.root, "/boot/EFI/Linux");
    fs::remove_dir_all(&there).unwrap();
    fs::write(&there, "").unwrap();
    assert_eq!((placed::versions(&s.root), s.clean()), (None, vec![]));
    assert!(s.kept(A).exists());
    fs::remove_file(&there).unwrap();
    // whatever its name is: somebody's own preset can have another one
    let (folder, aside) = (at(&s.root, "/boot/EFI/Linux"), at(&s.root, "/boot/aside"));
    images_with(&s, &[A]);
    fs::copy(format!("{folder}/labyrinth-linux-0.efi"), &aside).unwrap();
    fs::rename(format!("{folder}/labyrinth-linux-0.efi"), format!("{folder}/Mine.EFI")).unwrap();
    assert_eq!(s.clean(), NOTHING);
    assert!(s.kept(A).exists());
    // what the menu does not show does not count, nor what is no image, nor one that has no content yet
    images_with(&s, &[LTS, B]);
    for hidden in [".labyrinth-linux-1.efi", "labyrinth-linux-1.efi.old"] {
        fs::copy(&aside, format!("{folder}/{hidden}")).unwrap();
    }
    put(Path::new(&format!("{folder}/other-linux.efi")), "somebody's");
    put(Path::new(&format!("{folder}/labyrinth-linux-new.efi")), "");
    assert_eq!(s.clean(), ["removed the kept modules of the kernel 7.3.8-1-cachyos"]);
    assert!(!s.dir(A).exists());
}

/// Another distribution can have its images on /efi: then none is in /boot/EFI/Linux, ever, and only the running kernel counts.
#[test]
fn without_a_folder_for_images_only_the_running_kernel_keeps_its_modules() {
    let mut s = System::new(A);
    s.transaction(&[A, B], || s.update(A, B));
    images_with(&s, &[LTS]);
    fs::remove_dir_all(at(&s.root, "/boot/EFI")).unwrap();
    assert_eq!(s.clean(), NOTHING);
    assert!(s.kept(A).exists());
    (s.boot, s.running) = ("the next start".into(), B.into());
    assert_eq!(s.clean(), ["removed the kept modules of the kernel 7.3.8-1-cachyos"]);
}

/// Two updates without a restart: the computer starts with the kernel in between, which never ran. It has its modules until the image of the
/// next one is there, also when that cannot be made.
#[test]
fn the_kernel_that_the_computer_starts_with_has_its_modules_until_the_next_one_s_image_is_there() {
    let s = System::new(A);
    images_with(&s, &[A]);
    assert_eq!(s.transaction_with(&[A, B], || s.update(A, B), || images_with(&s, &[B])), [SAID]);
    index_folder(&s.dir(B));
    let (a, b) = (tree(&s.dir(A)), inode(&s.dir(B).join(EXT4)));
    let there = || are_there(&s.root, B);
    // its image is there: the one in between goes, like every update did it
    let images = || {
        assert!(there(), "until then the computer starts with it");
        assert_eq!((indexed(&s.dir(B)), inode(&s.kept(B).join(EXT4))), (in_kept(&[NVIDIA, LOOP, EXT4]), b));
        images_with(&s, &[C]);
    };
    assert_eq!(s.transaction_with(&[B, C], || s.update(B, C), images), NOTHING);
    assert!(!s.dir(B).exists() && s.nothing_aside());
    assert_eq!(tree(&s.dir(A)), a, "the kernel that runs has its own still");
    // its image cannot be made
    let d = "7.3.11-1-cachyos";
    index_folder(&s.dir(C));
    assert_eq!(s.transaction(&[C, d], || s.update(C, d)), NOTHING);
    assert!(are_there(&s.root, C) && s.nothing_aside());
    assert_eq!(tree(&s.dir(A)), a);
    assert_eq!(boot::kernels(&s.root), [(MAIN.to_string(), d.to_string())]);
    // nor by the next update
    assert_eq!(s.transaction(&[d, B], || s.update(d, B)), NOTHING);
    assert!(are_there(&s.root, C) && !s.dir(d).exists());
    // where /boot cannot be read it can be any of them
    fs::rename(at(&s.root, "/boot"), at(&s.root, "/aside")).unwrap();
    index_folder(&s.dir(B));
    assert_eq!(s.transaction(&[B, d], || s.update(B, d)), NOTHING);
    assert!([A, B, C].iter().all(|v| are_there(&s.root, v)));
    fs::rename(at(&s.root, "/aside"), at(&s.root, "/boot")).unwrap();
    // and with the image they go
    assert_eq!(s.transaction_with(&[LTS], || s.install("linux-cachyos-lts", LTS), || images_with(&s, &[d, LTS])), NOTHING);
    assert_eq!(names(Path::new(&at(&s.root, MODULES))), [LTS, d, A]);
}

/// The second kernel runs, and the one that starts by itself is updated: with the running one or alone.
#[test]
fn a_kernel_that_does_not_run_but_starts_the_computer_keeps_its_modules_too() {
    let newer = "6.18.69-1-cachyos-lts";
    for both in [false, true] {
        let mut s = System::new(A);
        s.install("linux-cachyos-lts", LTS);
        index_folder(&s.dir(LTS));
        s.running = LTS.into();
        images_with(&s, &[A, LTS]);
        let update = || {
            if both {
                s.uninstall("linux-cachyos-lts", LTS);
                s.install("linux-cachyos-lts", newer);
            }
            s.update(A, B);
        };
        // the power goes before the hooks: at the next start the other kernel runs
        let named: &[&str] = if both { &[LTS, newer, A, B] } else { &[A, B] };
        assert_eq!(s.run("save", named), NOTHING);
        update();
        assert!(!are_there(&s.root, A));
        (s.boot, s.running) = ("the next start".into(), A.into());
        assert_eq!(s.run("start", &[]), ["put back the modules of the kernel 7.3.8-1-cachyos after an interrupted update"]);
        assert_eq!((indexed(&s.dir(A)), s.nothing_aside()), (all_kept(), !both));
        assert_eq!(s.clean().len(), usize::from(both), "the second kernel's come back later in the same start");
        assert!(are_there(&s.root, A) && are_there(&s.root, LTS) && s.nothing_aside());
        // it goes with its image
        images_with(&s, &[B, if both { newer } else { LTS }]);
        s.running = B.into();
        assert_eq!(s.clean().len(), 1 + usize::from(both));
        assert!(!s.dir(A).exists() && s.dir(LTS).exists() == !both);
    }
}

/// The kernel's own modules can be there and not be whole: the power went while its version was installed again, or right after DKMS's
/// hook had removed DKMS's.
#[test]
fn a_kernel_that_lacks_a_module_after_a_cut_gets_what_was_put_aside() {
    let empty = |s: &System| {
        s.uninstall(MAIN, A);
        s.install(MAIN, A);
        for f in [EXT4, NVIDIA] {
            // (pacman unpacks into a new file)
            fs::remove_file(s.dir(A).join(f)).unwrap();
            put(&s.dir(A).join(f), "");
        }
    };
    let gone = |s: &System| fs::remove_dir_all(s.dir(A).join("updates")).unwrap();
    for cut in [&gone as &dyn Fn(&System), &empty] {
        for command in ["start", "clean"] {
            let mut s = System::new(A);
            assert_eq!(s.run("save", &[A, B]), NOTHING);
            let index = fs::read(s.dir(A).join("modules.dep")).unwrap();
            cut(&s);
            fs::write(s.dir(A).join("modules.dep"), index).unwrap();
            assert!(whole(&s.dir(A)) && !are_there(&s.root, A));
            // the next transaction puts nothing aside over the whole set
            assert_eq!(s.run("save", &[A, B]), NOTHING);
            s.boot = "the next start".into();
            assert_eq!(s.run(command, &[]), ["put back the modules of the kernel 7.3.8-1-cachyos after an interrupted update"]);
            assert_eq!((indexed(&s.dir(A)), are_there(&s.root, A), s.nothing_aside()), (all_kept(), true, true));
            // as long as they are not there again, also over the next transaction with this kernel
            assert_eq!((s.run("start", &[]), s.clean()), (vec![], vec![]));
            assert_eq!(s.run("save", &[A, B]), NOTHING);
            assert!(s.kept(A).exists() && s.nothing_aside());
            // the version is installed again, to its end
            s.install(MAIN, A);
            s.package("linux-cachyos-nvidia-open", A, &[NVIDIA]);
            put(&s.dir(A).join(DKMS), "DKMS's own");
            let next = tree(&s.dir(A));
            assert!(next.iter().any(|f| f.starts_with(KEPT)));
            if command == "clean" {
                assert_eq!(s.clean(), ["removed the kept modules of the kernel 7.3.8-1-cachyos"]);
            } else {
                assert_eq!((s.run("restore", &[]), s.run("sign", &[A])), (vec![], vec![]));
            }
            assert!(!s.kept(A).exists());
            assert_eq!(indexed(&s.dir(A)), [NVIDIA, LOOP, EXT4, DKMS], "by its own index");
        }
    }
    // a transaction about another kernel leaves the set where it is needed: put aside, or kept since the start after the cut
    for start in [false, true] {
        for lost in [&empty as &dyn Fn(&System), &gone] {
            let mut s = System::new(A);
            images_with(&s, &[A, LTS]);
            s.install("linux-cachyos-lts", LTS);
            index_folder(&s.dir(LTS));
            assert_eq!(s.run("save", &[A]), NOTHING);
            lost(&s);
            if start {
                s.boot = "the next start".into();
                assert_eq!(s.run("start", &[]).len(), 1);
            }
            assert_eq!(s.transaction(&[LTS], || s.install("linux-cachyos-lts", LTS)), NOTHING);
            assert!(are_there(&s.root, A) && s.kept(A).exists() && s.nothing_aside(), "{:?}", tree(&s.dir(A)));
        }
    }
    // One about this kernel, but for the module without content (its headers are updated): modprobe finds the one that is kept, also after
    // kmod's hook has made the index of the version's folder anew.
    let s = System::new(A);
    assert_eq!(s.run("save", &[A]), NOTHING);
    empty(&s);
    assert_eq!(s.transaction(&[A], || ()), NOTHING);
    assert_eq!((indexed(&s.dir(A)), are_there(&s.root, A)), (all_kept(), true));
    // a driver that is installed after the start (depmod runs with it) is still found after the next one
    let mut s = System::new(A);
    assert_eq!(s.run("save", &[A, B]), NOTHING);
    gone(&s);
    s.boot = "the next start".into();
    assert_eq!(s.run("start", &[]).len(), 1);
    put(&s.dir(A).join("updates/new.ko.zst"), "new");
    index_folder(&s.dir(A));
    for command in ["start", "clean", "index"] {
        assert_eq!(s.run(command, &[]), NOTHING);
        let there = indexed(&s.dir(A));
        assert!(there.contains(&"updates/new.ko.zst".into()) && there.contains(&format!("{KEPT}/{DKMS}")), "{command}: {there:?}");
    }
    // where nothing is missing nothing is put back
    let mut s = System::new(A);
    assert_eq!(s.run("save", &[A, B]), NOTHING);
    let before = tree(&s.dir(A));
    s.boot = "the next start".into();
    assert_eq!(s.run("start", &[]), NOTHING);
    assert!(!s.nothing_aside(), "the disks wait for this one: it goes later");
    assert_eq!(s.clean().len(), 1);
    assert_eq!((tree(&s.dir(A)), s.nothing_aside()), (before, true));
}

/// The update that brings this version of the program: the one before has put the modules aside, without their index.
#[test]
fn what_an_earlier_version_of_this_program_put_aside_gets_its_index() {
    let s = System::new(A);
    assert_eq!(s.run("save", &[A, B]), NOTHING);
    let set = s.with(|m| m.aside(A.as_ref())).unwrap();
    names(&set).iter().filter(|n| n.as_bytes().starts_with(b"modules.")).for_each(|n| fs::remove_file(set.join(n)).unwrap());
    s.update(A, B);
    assert_eq!(s.run("restore", &[A, B]), [SAID]);
    assert_eq!((indexed(&s.dir(A)), s.depmods.borrow().len()), (all_kept(), 2));
}

/// The same when the power went in the middle of the update, and what was put aside is still there.
#[test]
fn what_was_put_aside_goes_to_the_kernel_that_an_image_on_boot_has() {
    for (on_boot, back) in [(A, true), (B, false)] {
        let mut s = System::new(A);
        s.install("linux-cachyos-lts", LTS);
        cut_short(&s);
        (s.boot, s.running) = ("the next start".into(), LTS.into());
        images_with(&s, &[LTS, on_boot]);
        let lts = tree(&s.dir(LTS));
        let said = s.clean();
        assert!(s.nothing_aside());
        assert_eq!((said.len(), tree(&s.dir(LTS))), (1, lts), "{said:?}");
        assert_eq!(said[0].starts_with("put back the modules of the kernel 7.3.8-1-cachyos"), back, "{said:?}");
        assert_eq!(if back { indexed(&s.dir(A)) } else { vec![] }, if back { all_kept() } else { vec![] });
        assert_eq!(s.kept(A).exists(), back);
    }
}

#[test]
fn a_start_finds_the_modules_that_depmod_listed() {
    let s = System::new(A);
    let there = |version: &str| are_there(&s.root, version);
    assert!(there(A) && !there(B));
    let without = |file: &str| {
        let (p, aside) = (s.dir(A).join(file), s.dir("aside"));
        fs::rename(&p, &aside).unwrap();
        let is = there(A);
        fs::rename(&aside, &p).unwrap();
        is
    };
    assert!(!without(EXT4) && !without("modules.dep") && !without("modules.dep.bin") && !without("modules.devname"));
    assert!(without(ORDER));
    // a power cut leaves files without content
    let emptied = |file: &str| {
        let p = s.dir(A).join(file);
        let was = fs::read(&p).unwrap();
        fs::write(&p, "").unwrap();
        let is = there(A);
        fs::write(&p, was).unwrap();
        is
    };
    assert!(!emptied(EXT4) && !emptied("modules.dep") && !emptied("modules.dep.bin"));
    // (depmod writes nothing into that one where no module names a device's file)
    assert!(emptied(ORDER) && emptied("modules.devname"));
    // those that are kept of an old version count as well, and an empty list does not
    s.transaction(&[A, B], || s.update(A, B));
    assert!(there(A) && there(B));
    put(&s.dir(B).join("modules.dep"), "");
    assert!(!there(B));
    // unless the kernel has none: everything is built in
    put(&s.dir(B).join(ORDER), "");
    put(&s.dir(B).join("modules.devname"), "");
    assert!(there(B));
}

/// Without its mark nobody takes the set for this program's, and without its index no start finds a module: a power cut would leave both
/// empty that were not on the disk.
#[test]
fn what_is_put_aside_is_on_the_disk_before_it_is_in_its_place() {
    let s = System::new(A);
    assert_eq!(s.run("save", &[A, B]), NOTHING);
    let folder = format!("usr/lib/modules/{UNFINISHED}/lib/modules/{A}/{KEPT}");
    let mut wanted: Vec<String> = INDEX.iter().chain([&MARK]).map(|f| format!("{folder}/{f}")).collect();
    let mut flushed = s.flushed.take();
    wanted.sort();
    flushed.sort();
    assert_eq!(flushed, wanted);
}

/// The new modules of a kernel can be in the memory only when its transaction ends.
#[test]
fn what_was_kept_goes_only_when_the_kernel_s_own_modules_are_on_the_disk() {
    let s = System::new(A);
    assert_eq!(s.run("save", &[A]), NOTHING);
    assert_eq!(s.synced.take(), [0; 0], "nothing goes yet");
    s.stuck.set(true);
    assert_eq!(s.run("restore", &[A]).len(), 1);
    assert_eq!((s.synced.take(), s.nothing_aside()), (vec![1], false), "it stays when they do not get there");
    s.stuck.set(false);
    assert_eq!(s.run("restore", &[A]), NOTHING);
    assert_eq!((s.synced.take(), s.nothing_aside()), (vec![1], true));
    // the same for what an update left in the version's folder, when that version comes back
    assert_eq!(s.transaction(&[A, B], || s.update(A, B)), [SAID]);
    s.synced.take();
    s.uninstall(MAIN, B);
    s.install(MAIN, A);
    put(&s.dir(A).join(NVIDIA), "NVIDIA's");
    put(&s.dir(A).join(DKMS), "DKMS's own");
    assert_eq!(s.run("restore", &[A, B]), NOTHING);
    assert_eq!((s.synced.take(), s.kept(A).exists()), (vec![1], false));
}

#[test]
fn a_removal_that_was_cut_short_is_finished_at_the_next_start() {
    let mut s = System::new(A);
    s.transaction(&[A, B], || s.update(A, B));
    s.running = B.into();
    if sh::euid() != 0 {
        // the last folder cannot be emptied: the mark, which goes after everything else, is still there
        let last = s.kept(A).join(DKMS).parent().unwrap().to_path_buf();
        let mode = |m: u32| fs::set_permissions(&last, fs::Permissions::from_mode(m)).unwrap();
        mode(0o555);
        let said = s.clean();
        assert!(
            said.len() == 1 && said[0].starts_with("warning: couldn't remove the kept modules of the kernel 7.3.8-1-cachyos: "),
            "{said:?}"
        );
        assert!(mark(&s.kept(A)).is_some() && !s.kept(A).join("kernel").exists());
        mode(0o755);
    }
    assert_eq!(s.clean(), ["removed the kept modules of the kernel 7.3.8-1-cachyos"]);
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
    assert_eq!(s.clean(), NOTHING);
    assert!(!s.kept(A).exists() && !s.dir(LTS).exists());
    assert_eq!(tree(&s.dir(A)), before);
}

#[test]
fn nothing_goes_through_a_link_or_out_of_a_copy() {
    let mut s = System::new(A);
    s.transaction(&[A, B], || s.update(A, B));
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
    assert_eq!(s.clean(), NOTHING);
    assert_eq!(indexed(&s.dir(A)), all_kept());
    // with the new one only what was kept goes
    s.running = B.into();
    assert_eq!(s.clean(), ["removed the kept modules of the kernel 7.3.8-1-cachyos"]);
    assert_eq!(theirs(), before);
    assert!(empty.join(KEPT).exists());
    // and an update of a kernel whose folder is a link, or has such a one in it, leaves those too
    for version in [C, LTS] {
        s.running = version.into();
        assert_eq!((s.run("restore", &[]), s.run("index", &[]), s.run("start", &[])), (vec![], vec![], vec![]));
        s.with(|m| m.forget(&m.running)).unwrap();
        assert_eq!(theirs(), before, "{version}");
    }
}

/// A transaction that was killed half way through the removal of A: no hook after it ran.
fn cut_short(s: &System) {
    assert_eq!(s.run("save", &[A]), NOTHING);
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
    assert_eq!(s.run("save", &[A]), NOTHING);
    // pacman names only B's folder now
    assert_eq!(s.transaction(&[B], || s.install(MAIN, B)), [SAID]);
    assert_eq!(indexed(&s.dir(A)), all_kept());
    assert!(s.nothing_aside() && s.sign().is_some());
}

#[test]
fn what_a_transaction_that_removed_nothing_left_goes_with_the_next_one() {
    let s = System::new(A);
    let before = tree(&s.dir(A));
    assert_eq!(s.run("save", &[A]), NOTHING);
    // also with one that is about another kernel
    assert_eq!(s.transaction(&[LTS], || s.install("linux-cachyos-lts", LTS)), NOTHING);
    assert!(s.nothing_aside() && s.sign().is_none());
    assert_eq!(tree(&s.dir(A)), before);
}

#[test]
fn a_start_clears_what_an_update_that_was_cut_short_left() {
    let mut s = System::new(A);
    let before = tree(&s.dir(A));
    assert_eq!(s.run("save", &[A]), NOTHING);
    // one the computer went off in the middle of making, beside a whole one
    let (half, aside) = (s.dir(UNFINISHED), s.dir(ASIDE));
    put(&half.join("lib/modules").join(A).join(KEPT).join(MARK), "an earlier start\n7.3.8-1-cachyos\n");
    assert_eq!(s.clean().len(), 1, "the half one; the other is of this start, and its transaction may be running");
    assert!(!half.exists() && aside.exists());
    s.boot = "the next start".into();
    let said = s.clean();
    assert_eq!(said, ["removed the modules of the kernel 7.3.8-1-cachyos that an interrupted update had set aside"]);
    assert!(s.nothing_aside());
    assert_eq!(tree(&s.dir(A)), before, "the kernel that runs is installed: its folder is its own");
    // one killed right after its folder was made has no mark yet
    fs::create_dir_all(&half).unwrap();
    assert_eq!(s.clean(), [format!("removed {}, left by an interrupted update", half.display())]);
    // one that was cut short while it was moved, or cleared away
    fs::create_dir_all(aside.join("lib/modules")).unwrap();
    assert_eq!(s.clean(), [format!("removed {}, left by an interrupted update", aside.display())]);
    fs::create_dir_all(aside.join("lib/modules").join(A)).unwrap();
    assert_eq!(s.clean().len(), 1);
    assert!(s.nothing_aside());
}

#[test]
fn the_old_kernel_started_again_after_a_power_cut_gets_its_modules_back() {
    let mut s = System::new(A);
    cut_short(&s);
    s.boot = "the next start".into();
    assert_eq!(s.clean(), ["put back the modules of the kernel 7.3.8-1-cachyos after an interrupted update"]);
    assert_eq!(indexed(&s.dir(A)), all_kept());
    assert!(s.nothing_aside());
    // or the power went after kmod's hook had cleared their index, before it was linked again
    kmod_hook(&s.dir(A));
    assert!(indexed(&s.dir(A)).is_empty());
    assert_eq!(s.clean(), NOTHING);
    assert_eq!(indexed(&s.dir(A)), all_kept());
    for command in ["restore", "start"] {
        kmod_hook(&s.dir(A));
        assert_eq!(s.run(command, &[]), NOTHING, "by hand, without a restart, and first thing at one");
        assert_eq!(indexed(&s.dir(A)), all_kept());
    }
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
    assert_eq!(s.transaction(&[A, B], update), NOTHING);
    assert!(s.nothing_aside());
    assert_eq!(tree(&s.dir(A)), before, "its folder is left as it put it");
    assert_eq!(boot::kernels(&s.root), [(MAIN.to_string(), B.to_string())], "one kernel is installed");
    assert_eq!(s.sign().as_deref(), Some("7.3.8-1-cachyos\n"));
}

/// The image of an installed kernel is no reason to keep its modules a second time.
#[test]
fn an_installed_kernel_that_an_image_has_is_not_kept_twice() {
    let mut s = System::new(A);
    images_with(&s, &[A]);
    let before = tree(&s.dir(A));
    assert_eq!(s.transaction(&[A], || ()), NOTHING);
    assert!(s.nothing_aside() && !s.kept(A).exists() && tree(&s.dir(A)) == before);
    s.boot = "the next start".into();
    assert_eq!((s.clean(), tree(&s.dir(A)) == before), (vec![], true));
}

/// Its service moves the folder that it has put back away at the first start with another kernel. An image on /boot can still have that
/// kernel then: the new one could not be made, or the power went.
#[test]
fn beside_arch_s_hook_the_modules_of_a_kernel_that_an_image_has_are_kept() {
    let mut s = System::new(A);
    images_with(&s, &[A]);
    let before = tree(&s.dir(A));
    let files = || before.iter().map(|f| (s.dir(A).join(f), fs::read_to_string(s.dir(A).join(f)).unwrap())).collect::<Vec<_>>();
    let update = || {
        let copy = files();
        s.update(A, B);
        copy.iter().for_each(|(p, text)| put(p, text));
    };
    assert_eq!(s.transaction(&[A, B], update), NOTHING);
    // (its own index finds them too, and stays)
    let folder = s.dir(A);
    let finds_all = || all_kept().iter().all(|m| indexed(&folder).contains(m));
    assert!(s.nothing_aside() && finds_all() && are_there(&s.root, A) && s.sign().is_some());
    // the next update leaves it
    let c_for_b = || s.update(B, C);
    assert_eq!(s.transaction(&[B, C], c_for_b), NOTHING);
    assert!(finds_all());
    // and one that takes the folder away has nothing but the kept ones left: put aside once more, in the place of those
    let again = System::new(A);
    images_with(&again, &[A]);
    assert_eq!(
        again.transaction(&[A, B], || {
            let copy: Vec<_> = before.iter().map(|f| (again.dir(A).join(f), fs::read_to_string(again.dir(A).join(f)).unwrap())).collect();
            again.update(A, B);
            copy.iter().for_each(|(p, text)| put(p, text));
        }),
        NOTHING
    );
    assert!(again.kept(A).exists());
    let lost = || before.iter().for_each(|f| fs::remove_file(again.dir(A).join(f)).unwrap());
    assert_eq!(again.transaction(&[A], lost), [SAID]);
    assert_eq!((indexed(&again.dir(A)), again.nothing_aside(), are_there(&again.root, A)), (all_kept(), true, true));
    // a start with another kernel: `clean` comes first, and Arch's service does nothing while something is kept
    (s.boot, s.running) = ("the next start".into(), LTS.into());
    assert_eq!(s.clean(), NOTHING);
    assert!(s.kept(A).exists() && are_there(&s.root, A));
    // also at a start that cannot read /boot
    let fstab = at(&s.root, "/etc/fstab");
    put(Path::new(&fstab), "UUID=1 / btrfs subvol=/@ 0 0\nUUID=2 /boot vfat umask=0077 0 2\n");
    assert_eq!((s.with(|m| m.on_boot.is_none()), s.clean()), (true, vec![]));
    assert!(s.kept(A).exists());
    fs::remove_file(&fstab).unwrap();
    // an index of its own that a power cut has emptied finds no driver by its device
    let alias = s.dir(A).join("modules.alias.bin");
    fs::write(&alias, "").unwrap();
    assert_eq!(s.run("index", &[]), NOTHING);
    assert!(!fs::read(&alias).unwrap().is_empty() && finds_all());
    // nor does one that has not all of them
    for name in INDEX {
        fs::remove_file(s.dir(A).join(name)).unwrap();
        put(&s.dir(A).join(name), &format!("{LOOP}:\n"));
    }
    assert_eq!((s.run("index", &[]), finds_all()), (vec![], true));
    // with the image it goes, and the folder has an index of its own again: that service can have it
    images_with(&s, &[C]);
    assert_eq!(s.clean(), ["removed the kept modules of the kernel 7.3.8-1-cachyos"]);
    assert_eq!((tree(&s.dir(A)), indexed(&s.dir(A)).iter().any(|m| m.starts_with(KEPT))), (before.clone(), false));
    // the image of the same update has taken its place at the end of it, as nearly always
    let s = System::new(A);
    images_with(&s, &[A]);
    let copy: Vec<_> = before.iter().map(|f| (s.dir(A).join(f), fs::read_to_string(s.dir(A).join(f)).unwrap())).collect();
    let update = || {
        s.update(A, B);
        copy.iter().for_each(|(p, text)| put(p, text));
    };
    assert_eq!(s.transaction_with(&[A, B], update, || images_with(&s, &[B])), NOTHING);
    assert!(s.nothing_aside() && !s.kept(A).exists());
    assert_eq!((tree(&s.dir(A)), indexed(&s.dir(A)).iter().any(|m| m.starts_with(KEPT))), (before, false));
}

/// The power went while the index files were linked one after the other, or before their content was on the disk.
#[test]
fn an_index_that_a_cut_left_with_some_of_its_files_is_linked_again_at_a_start() {
    for name in INDEX {
        for empty in [false, true] {
            let mut s = System::new(A);
            images_with(&s, &[A]);
            assert_eq!(s.transaction(&[A, B], || s.update(A, B)), [SAID]);
            let file = s.dir(A).join(name);
            fs::remove_file(&file).unwrap();
            if empty {
                fs::write(&file, "").unwrap();
            }
            s.boot = "the next start".into();
            assert_eq!(s.clean(), NOTHING);
            assert!(has_content(&file), "{name}");
        }
    }
}

/// depmod leaves some of its files empty when there is nothing to list in them: an index of the folder's own is not made again for that.
#[test]
fn an_index_file_with_nothing_to_list_does_not_replace_the_folder_s_own_index() {
    let s = System::new(A);
    images_with(&s, &[A]);
    assert_eq!(s.transaction(&[A, B], || s.update(A, B)), [SAID]);
    for name in INDEX {
        let own = s.dir(A).join(name);
        let text = fs::read_to_string(&own).unwrap();
        fs::remove_file(&own).unwrap();
        put(&own, &text);
    }
    for dir in [s.dir(A), s.kept(A)] {
        fs::write(dir.join("modules.devname"), "").unwrap();
    }
    let own = || INDEX.map(|name| inode(&s.dir(A).join(name)));
    let before = own();
    assert_eq!((s.run("index", &[]), own() == before), (vec![], true));
}

#[test]
fn an_update_that_brings_the_hooks_themselves_still_asks_for_the_restart() {
    // nothing was put aside: the hook before the transaction was not there yet
    let s = System::new(A);
    s.update(A, B);
    assert_eq!((s.run("restore", &[A, B]), s.run("index", &[A, B]), s.run("sign", &[A, B]).len()), (vec![], vec![], 1));
    assert!(!s.kept(A).exists() && s.sign().is_some());
    // a transaction that does not name the running kernel's folder says nothing about it (in a container `uname -r` is the
    // host's, a kernel the system does not have)
    let mut s = System::new(A);
    s.running = "7.0-host".into();
    assert_eq!(s.transaction(&[A, B], || s.update(A, B)), NOTHING);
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
    s.with(|m| m.put_aside(&m.running)).unwrap();
    assert_eq!(fs::read_to_string(dir.join("kernel/real.ko")).unwrap(), "real", "the kernel's own files are only read");
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(s.run("restore", &[]).len(), 1);
    let kept = dir.join(KEPT);
    let text = |f: &OsStr| fs::read_to_string(kept.join(f)).unwrap();
    assert_eq!(text(&odd), "odd");
    assert_eq!((text("kernel/link.ko".as_ref()), text("extramodules/x.ko".as_ref())), ("real".into(), "outside".into()));
    let links = [&kept.join("kernel/link.ko"), &kept.join("extramodules")].map(|p| fs::symlink_metadata(p).unwrap().is_symlink());
    assert_eq!(links, [false, false], "the files themselves");
    assert!(!kept.join("kernel/gone.ko").exists());
    assert_eq!(text("kernel/far.ko".as_ref()), fs::read_to_string("/proc/version").unwrap(), "a copy where no link can be");
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o7644;
    let modes = (mode(Path::new("/proc/version")), mode(&kept.join("kernel/far.ko")));
    assert_eq!(modes, (0o444, 0o644), "root's own file, with none of that one's rights, and everybody can read it");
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
    let one = |said: Vec<String>| {
        assert!(said.len() == 1 && !said[0].contains('\n'), "{said:?}");
        said[0].clone()
    };
    // no index to go by: nothing is put aside
    let s = System::new(A);
    fs::remove_file(s.dir(A).join("modules.dep")).unwrap();
    let e = one(s.run("save", &[A]));
    assert!(
        e.starts_with("warning: couldn't set aside the modules of the kernel 7.3.8-1-cachyos (") && e.contains("/modules.dep: "),
        "{e}"
    );
    assert!(e.ends_with("): if this replaces it, drivers that aren't loaded yet won't load until you restart"), "{e}");
    assert!(s.nothing_aside());
    // the disk is nearly full: the update gets the room of the old modules, also of those an earlier one left aside
    let mut s = System::new(A);
    assert_eq!(s.run("save", &[A]), NOTHING);
    s.free = ROOM - 1;
    let e = one(s.run("save", &[A]));
    assert!(e.contains("couldn't set aside the modules of the kernel 7.3.8-1-cachyos (less than 1 GiB is free, "), "{e}");
    assert!(e.ends_with("won't load until you restart"), "{e}");
    assert!(s.nothing_aside());
    // the same where an image on /boot starts this kernel once more
    images_with(&s, &[A]);
    let e = one(s.run("save", &[A]));
    assert!(e.ends_with("won't load until you restart, and your computer won't find any when it starts with this kernel"), "{e}");
    // depmod fails: nothing is put aside, and the desktop knows of the restart all the same
    let s = System::new(A);
    s.broken.set(true);
    let e = one(s.transaction(&[A, B], || s.update(A, B)));
    assert!(e.contains("couldn't set aside the modules of the kernel 7.3.8-1-cachyos (depmod, exit code 1: no room): "), "{e}");
    assert!(s.nothing_aside() && !s.kept(A).exists());
    assert_eq!(s.sign().as_deref(), Some("7.3.8-1-cachyos\n"));
    if sh::euid() == 0 {
        return;
    }
    // what was put aside cannot be moved: it stays for another try
    let s = System::new(A);
    let mode = |m: u32| fs::set_permissions(s.dir(A), fs::Permissions::from_mode(m)).unwrap();
    assert_eq!(s.run("save", &[A]), NOTHING);
    s.uninstall(MAIN, A);
    mode(0o555);
    let e = one(s.run("restore", &[]));
    mode(0o755);
    assert!(e.starts_with("warning: couldn't put back the modules of the kernel 7.3.8-1-cachyos ("), "{e}");
    assert!(e.ends_with("until you restart. To try again: run0 labyrinth-kernel-modules restore"), "{e}");
    assert_eq!(s.run("restore", &[]), [SAID]);
    assert_eq!(indexed(&s.dir(A)), all_kept());
    // the index is not whole and cannot be linked: at a start that is said too
    fs::remove_file(s.dir(A).join("modules.dep.bin")).unwrap();
    mode(0o555);
    let said = ["index", "clean", "start"].map(|command| one(s.run(command, &[])));
    mode(0o755);
    assert!(said[0].starts_with("warning: couldn't link the index of the kept modules: "), "{said:?}");
    assert_eq!(said[1], said[0]);
    assert!(said[2].ends_with(said[0].strip_prefix("warning: ").unwrap()), "{said:?}");
}

#[test]
fn pacman_s_paths_name_the_versions_folders() {
    let all = |paths: &'static str| named(paths.as_bytes()).collect::<Vec<_>>();
    assert_eq!(all("usr/lib/modules/7.3.8-1-cachyos/\nusr/lib/modules/7.3.9-1-cachyos/\n"), [A, B]);
    assert_eq!(all("\nusr/lib/modules/\nusr/lib/7.3/\nusr/lib/modules/7.3/kernel/\nusr/lib/modules/../\n"), NOTHING);
}

#[test]
fn each_command_does_its_part() {
    let s = System::new(A);
    // before a transaction that is about other kernels nothing is put aside, before one about the running one it is
    assert_eq!(s.run("save", &[LTS, B]), NOTHING);
    assert!(s.nothing_aside());
    assert_eq!(s.run("save", &[A, B]), NOTHING);
    assert!(!s.nothing_aside());
    s.update(A, B);
    assert_eq!(s.run("restore", &[]), [SAID]);
    kmod_hook(&s.dir(A));
    assert_eq!(s.run("index", &[]), NOTHING);
    assert_eq!(indexed(&s.dir(A)), all_kept());
    let asks = "the running kernel (7.3.8-1-cachyos) isn't installed anymore";
    assert_eq!(s.run("sign", &[A, B]), [asks]);
    assert_eq!((s.run("start", &[]), s.run("clean", &[])), (vec![], vec![]), "the kernel still runs");
    assert_eq!(s.run("remove", &[A]), NOTHING);
    assert_eq!(indexed(&s.dir(A)), all_kept());
    // where nothing was kept, only a transaction that names the running kernel's folder is asked about it
    let s = System::new(A);
    s.update(A, B);
    assert_eq!(s.run("sign", &[B, LTS]), NOTHING);
    assert_eq!(s.sign(), None);
    assert_eq!(s.run("sign", &[B, A]), [asks]);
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

#[test]
fn the_version_of_nvidia_s_driver_comes_from_the_module() {
    let s = System::new(A);
    assert_eq!((nvidia(&s.root, A), nvidia(&s.root, B)), (Some(String::new()), None), "no module that can be read; no such kernel");
    let file = "extramodules/nvidia.ko";
    fs::write(s.dir(A).join(file), test_module("620.85.02")).unwrap();
    put(&s.dir(A).join("modules.dep"), &format!("{EXT4}:\nextramodules/nvidia-drm.ko: {file}\n{file}:\n"));
    assert_eq!(nvidia(&s.root, A).as_deref(), Some("620.85.02"));
    put(&s.dir(A).join("modules.dep"), &format!("{EXT4}:\nextramodules/nvidia-drm.ko:\n"));
    assert_eq!(nvidia(&s.root, A), None);
}

/// With the real depmod: the index it makes from what was put aside names every module in its new place.
#[test]
fn the_real_depmod_makes_the_index_for_the_new_place() {
    if !sh::have("depmod") {
        eprintln!("skipped: depmod is not installed");
        return;
    }
    let s = System::new(A);
    s.on(&depmod, |m| m.put_aside(A.as_ref())).unwrap();
    s.update(A, B);
    assert_eq!(s.on(&depmod, |m| m.restore(b"")), [Ok(SAID.into())]);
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
    assert_eq!(s.on(&depmod, |m| m.restore(format!("usr/lib/modules/{A}/\n").as_bytes())), []);
    assert_eq!(listed("modules.dep"), [NVIDIA, LOOP, EXT4]);
}

/// The set that is being made has nothing in it of one that was cut short.
#[test]
fn what_a_cut_left_half_made_is_in_no_set() {
    let s = System::new(A);
    put(&s.dir(UNFINISHED).join(format!("lib/modules/{A}/{KEPT}/kernel/old.ko.zst")), "of another time");
    assert_eq!(s.transaction(&[A, B], || s.update(A, B)), [SAID]);
    assert_eq!((indexed(&s.dir(A)), s.nothing_aside()), (all_kept(), true));
}

/// `clean` runs once at a start, and somebody can start a pacman before it.
#[test]
fn a_start_leaves_alone_what_a_transaction_is_making_now_and_what_could_not_be_put_back() {
    let mut s = System::new(A);
    let half = s.dir(UNFINISHED).join(format!("lib/modules/{A}/{KEPT}"));
    put(&half.join(MARK), &format!("{}\n{A}\n", s.boot));
    assert_eq!((s.clean(), half.exists()), (vec![], true));
    s.boot = "the next start".into();
    assert_eq!((s.clean().len(), half.exists()), (1, false));
    // the modules cannot get to their place (a file has its name): they stay aside for the next start
    let mut s = System::new(A);
    images_with(&s, &[A]);
    assert_eq!(s.run("save", &[A, B]), NOTHING);
    s.update(A, B);
    s.boot = "the next start".into();
    let _ = fs::remove_dir_all(s.dir(A));
    fs::write(s.dir(A), "").unwrap();
    let said = s.clean();
    assert!(said.len() == 1 && said[0].starts_with("warning: ") && s.with(|m| m.aside(A.as_ref())).is_some(), "{said:?}");
    fs::remove_file(s.dir(A)).unwrap();
    assert_eq!((s.clean().len(), indexed(&s.dir(A)), s.nothing_aside()), (1, all_kept(), true));
}

/// depmod takes a second, and an index that is a kernel's own is not made again.
#[test]
fn a_version_that_is_installed_again_with_its_own_index_needs_no_depmod() {
    for own in [false, true] {
        let mut s = System::new(A);
        assert_eq!(s.transaction(&[A, B], || s.update(A, B)), [SAID]);
        s.install(MAIN, A);
        s.package("linux-cachyos-nvidia-open", A, &[NVIDIA]);
        put(&s.dir(A).join(DKMS), "DKMS's own");
        if own {
            INDEX.iter().for_each(|name| drop(fs::remove_file(s.dir(A).join(name))));
            put(&s.dir(A).join("modules.dep"), &[NVIDIA, LOOP, EXT4, DKMS].map(|m| format!("{m}:\n")).concat());
        }
        let runs = s.depmods.borrow().len();
        s.boot = "the next start".into();
        assert_eq!(s.clean(), ["removed the kept modules of the kernel 7.3.8-1-cachyos"]);
        assert_eq!(s.depmods.borrow().len() - runs, usize::from(!own));
    }
}
