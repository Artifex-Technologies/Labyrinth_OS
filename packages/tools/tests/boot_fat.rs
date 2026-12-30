//! boot::fat on a real FAT file system, in a throwaway image: the places that the kernel tells of the names in a folder and of the
//! content of a file are those on the disk, and the names that go through `Sound` are each in one sector there. The disk is read
//! sector by sector, not through the kernel. And a file system that the file check gives up on is made anew with all its files
//! (boot::anew). The stand-in in src/boot/fat.rs goes by what is looked at here. It needs root (a loop
//! device and a mount) and does nothing without: `cargo test --test boot_fat --no-run`, then the program that this names, as root.
mod common;
use common::TempDir;
use labyrinth_tools::boot::anew::{self, Here, Which};
use labyrinth_tools::boot::fat::{self, sound, Disk, Real};
use std::cell::Cell;
use std::fs;
use std::os::unix::fs::FileExt;
use std::process::Command;

fn run(argv: &[&str]) -> String {
    let o = Command::new(argv[0]).args(&argv[1..]).output().unwrap();
    assert!(o.status.success(), "{argv:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout).unwrap().trim().to_string()
}

/// A name in a folder, as its sectors have it: with the places of its first and of its last entry, and its first cluster.
struct Name {
    name: String,
    begin: u64,
    end: u64,
    cluster: usize,
}

/// What is in the folder with this CONTENT, read as Microsoft's description of FAT says.
fn names(content: &[u8]) -> Vec<Name> {
    let (mut all, mut long, mut begin) = (vec![], vec![], None);
    for (e, end) in content.chunks(32).zip((0..).step_by(32)) {
        match (e[0], e[11]) {
            (0, _) => break,
            // deleted
            (0xe5, _) => (long, begin) = (vec![], None),
            // 13 letters of a long name, whose end comes first
            (n, 0x0f) => {
                if n & 0x40 != 0 {
                    (long, begin) = (vec![], Some(end));
                }
                long = [&e[1..11], &e[14..26], &e[28..32], &long].concat();
            }
            // the label
            (_, kind) if kind & 8 != 0 => (long, begin) = (vec![], None),
            _ => {
                let letters = long.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect::<Vec<_>>();
                let part = |from, to, small| {
                    let p = String::from_utf8_lossy(&e[from..to]).trim_end().to_string();
                    if e[12] & small != 0 {
                        p.to_lowercase()
                    } else {
                        p
                    }
                };
                let (base, kind) = (part(0, 8, 8), part(8, 11, 16));
                let short = if kind.is_empty() { base } else { format!("{base}.{kind}") };
                let name = if letters.is_empty() { short } else { String::from_utf16(&letters).unwrap() };
                let cluster = usize::from(u16::from_le_bytes([e[26], e[27]])) | usize::from(u16::from_le_bytes([e[20], e[21]])) << 16;
                all.push(Name { name, begin: begin.unwrap_or(end), end, cluster });
                (long, begin) = (vec![], None);
            }
        }
    }
    all
}

/// A FAT file system in the file "disk" of DIR, mounted on its folder "boot" where nobody else sees it.
struct Boot {
    dir: TempDir,
    device: String,
    disk: fs::File,
}

impl Boot {
    /// Made by mkfs.fat with these OPTIONS. None without root.
    fn new(options: &[&str]) -> Option<Boot> {
        // SAFETY: neither has a precondition; the mounts are this thread's own from now on
        if unsafe { libc::geteuid() != 0 || libc::unshare(libc::CLONE_NEWNS) != 0 } {
            eprintln!("skipped: it needs root");
            return None;
        }
        run(&["mount", "--make-rprivate", "/"]);
        let dir = TempDir::new();
        fs::create_dir(dir.p("boot")).unwrap();
        fs::File::create(dir.p("disk")).unwrap().set_len(300 << 20).unwrap();
        run(&[&["mkfs.fat", "-F", "32"], options, &[&dir.p("disk")]].concat());
        let disk = fs::File::open(dir.p("disk")).unwrap();
        // (from here on `drop` gives the device back, also when it cannot be mounted)
        let boot = Boot { device: run(&["losetup", "-f", "--show", &dir.p("disk")]), dir, disk };
        run(&["mount", "-t", "vfat", &boot.device, &boot.p("")]);
        Some(boot)
    }

    fn p(&self, path: &str) -> String {
        self.dir.p(&format!("boot{path}"))
    }

    fn read(&self, at: usize, length: usize) -> Vec<u8> {
        let mut bytes = vec![0; length];
        self.disk.read_exact_at(&mut bytes, at as u64).unwrap();
        bytes
    }

    fn number(&self, at: usize, length: usize) -> usize {
        self.read(at, length).iter().rev().fold(0, |n, b| n << 8 | usize::from(*b))
    }

    /// Where on the disk CLUSTER begins, and how long it is.
    fn place(&self, cluster: usize) -> (usize, usize) {
        assert_eq!(self.number(11, 2), 512);
        let size = self.number(13, 1) * 512;
        ((self.number(14, 2) + self.number(16, 1) * self.number(36, 4)) * 512 + (cluster - 2) * size, size)
    }

    /// The names in the folder PATH, as the sectors of the disk have them.
    fn on_disk(&self, path: &str) -> Vec<Name> {
        Real.settle(&self.p("")).unwrap();
        let content = |mut cluster: usize| {
            let mut all = vec![];
            while (2..0x0fff_fff8).contains(&cluster) {
                let (at, size) = self.place(cluster);
                all.extend(self.read(at, size));
                cluster = self.number(self.number(14, 2) * 512 + 4 * cluster, 4) & 0x0fff_ffff;
            }
            all
        };
        let mut folder = names(&content(self.number(44, 4)));
        for part in path.split('/').filter(|p| !p.is_empty()) {
            folder = names(&content(folder.iter().find(|n| n.name == part).unwrap().cluster));
        }
        folder.retain(|n| n.name != "." && n.name != "..");
        folder
    }
}

impl Drop for Boot {
    fn drop(&mut self) {
        let _ = Command::new("umount").arg(self.p("")).status();
        let _ = Command::new("losetup").args(["-d", &self.device]).status();
    }
}

/// Clusters of one sector, so that folders get longer all the time, and a top folder that begins with the label; and as the installer
/// makes it, but without a label: then the top folder begins with a name.
const KINDS: [&[&str]; 2] = [&["-s", "1", "-n", "BOOT"], &["-s", "8"]];

#[test]
fn the_kernel_tells_the_places_that_names_have_on_the_disk() {
    for kind in KINDS {
        let Some(boot) = Boot::new(kind) else { return };
        fs::create_dir_all(boot.p("/loader/entries")).unwrap();
        // (the kernel makes up a "." and a ".." for the top folder; every other one has them)
        for folder in ["", "/loader/entries"] {
            let make = |n: usize, name: &str| fs::write(boot.p(&format!("{folder}/{name}")), n.to_string()).unwrap();
            for n in 0..40 {
                for name in [
                    format!("N{n}"),
                    format!("small{n}.efi"),
                    format!("Mixed{n}.Efi"),
                    format!("{n:013}"),
                    format!("{n:026}"),
                    format!("snapshot-{n}-linux-cachyos-lts.conf"),
                    format!("{n}-{}", "long".repeat(40)),
                ] {
                    make(n, &name);
                }
            }
            // gaps of all lengths, some of them with a shorter name in them now
            for (n, name) in Real.names(&boot.p(folder)).unwrap().into_iter().enumerate() {
                if n % 3 == 1 && fs::metadata(boot.p(&format!("{folder}/{}", name.0))).unwrap().is_file() {
                    fs::remove_file(boot.p(&format!("{folder}/{}", name.0))).unwrap();
                }
            }
            for n in 0..30 {
                make(n, &format!("in-a-gap-{n}"));
            }
            fs::write(boot.p(&format!("{folder}/empty")), "").unwrap();
            let there = boot.on_disk(folder);
            assert!(there.len() > 200, "{}", there.len());
            for file in there.iter().filter(|n| fs::metadata(boot.p(&format!("{folder}/{}", n.name))).unwrap().is_file()) {
                let told = Real.begins(&boot.p(&format!("{folder}/{}", file.name))).unwrap();
                assert_eq!(file.cluster == 0, file.name == "empty");
                let sector = if file.cluster == 0 { 0 } else { boot.place(file.cluster).0 / 512 };
                assert_eq!(told as usize, sector, "{kind:?}, {folder}/{}", file.name);
            }
            let told = Real.names(&boot.p(folder)).unwrap();
            assert_eq!(told, there.into_iter().map(|n| (n.name, n.begin)).collect::<Vec<_>>(), "{kind:?}, {folder}/");
        }
    }
}

#[test]
fn what_goes_through_sound_has_its_name_in_one_sector() {
    for kind in KINDS {
        let Some(boot) = Boot::new(kind) else { return };
        let sound = sound(&Real, &boot.dir.p(""), "/boot").unwrap();
        let (torn, hidden) = (Cell::new(0), Cell::new(0));
        let look = |folder: &str, dest: &str| {
            let there = boot.on_disk(folder);
            torn.set(torn.get() + there.iter().filter(|n| n.begin / 512 != n.end / 512).count());
            // the new file stands behind the one whose place it takes
            let place = |name: &dyn Fn(&str) -> bool| there.iter().find(|n| name(&n.name)).map(|n| n.begin);
            if let Some(new) = place(&|n| n.starts_with(&format!(".{dest}."))) {
                assert!(place(&|n| n == dest).unwrap() < new, "{dest}");
                hidden.set(hidden.get() + 1);
            }
        };
        for folder in ["", "/loader/entries"] {
            sound.folder(&boot.p(folder)).unwrap();
            for n in 0..60 {
                let dest = format!("snapshot-{}-linux-cachyos{}.conf", n % 40, ["", "-lts", "-with-a-long-name"][n % 3]);
                let path = boot.p(&format!("{folder}/{dest}"));
                let write = |f: &mut fs::File| {
                    look(folder, &dest);
                    std::io::Write::write_all(f, n.to_string().as_bytes()).map_err(|e| e.to_string())
                };
                sound.make(&path, &write).unwrap();
                assert_eq!(fs::read_to_string(&path).unwrap(), n.to_string());
                if n % 5 == 4 {
                    assert!(sound.remove(&path, &[]).unwrap());
                }
            }
            look(folder, "-");
            let there = boot.on_disk(folder);
            assert!(there.len() > 30 && there.iter().all(|n| n.name == "loader" || n.name.starts_with("snapshot-")));
        }
        assert_eq!((torn.get(), hidden.get()), (0, 120), "{kind:?}");
        assert!(labyrinth_tools::boot::fat::sound(&Real, &boot.dir.p(""), "/boot").is_ok());
    }
}

type Content = (Vec<u8>, std::time::SystemTime);

/// The files under DIR with content and date, and its folders.
fn tree(dir: &str) -> Vec<(String, Option<Content>)> {
    let (mut all, mut next) = (vec![], vec![String::new()]);
    while let Some(folder) = next.pop() {
        for e in fs::read_dir(format!("{dir}{folder}")).unwrap().map(Result::unwrap) {
            let name = format!("{folder}/{}", e.file_name().into_string().unwrap());
            let m = e.metadata().unwrap();
            if m.is_dir() {
                next.push(name.clone());
            }
            let file = m.is_file().then(|| (fs::read(e.path()).unwrap_or_default(), m.modified().unwrap()));
            all.push((name, file));
        }
    }
    all.sort();
    all
}

/// The exit code of the file check that repairs DEVICE, and how often it was run.
fn repaired(device: &str) -> (i32, usize) {
    let mut runs = 0;
    let code = fat::repair(device, &mut || fat::check(device, "-n").0, &mut |argv| {
        runs += 1;
        Command::new(argv[0]).args(&argv[1..]).output().unwrap().status.code().unwrap()
    });
    (code, runs)
}

/// Damage that the file check gives up on: a mark for "bad" at the end of a file's chain, where everything can still be read; in the middle of
/// one, where the kernel gives an error; and in a folder's, which the kernel takes for its end.
#[test]
fn a_file_system_that_the_file_check_gives_up_on_is_made_anew() {
    for kind in KINDS {
        for (damaged, middle, unread, missing) in [
            ("vmlinuz-linux-cachyos", false, &[][..], &[][..]),
            ("EFI/Microsoft/Boot/bootmgfw.efi", true, &["EFI/Microsoft/Boot/bootmgfw.efi"], &["/EFI/Microsoft/Boot/bootmgfw.efi"]),
            ("EFI/many", true, &[], &["/EFI/many/a name that is long enough for some entries 59"]),
        ] {
            let Some(boot) = Boot::new(kind) else { return };
            for folder in ["/EFI/Microsoft/Boot", "/EFI/many", "/EFI/systemd", "/loader/entries", "/empty"] {
                fs::create_dir_all(boot.p(folder)).unwrap();
            }
            let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
            for n in 0..60 {
                fs::write(boot.p(&format!("/EFI/many/a name that is long enough for some entries {n}")), n.to_string()).unwrap();
            }
            for (n, file) in
                ["EFI/Microsoft/Boot/bootmgfw.efi", "EFI/systemd/systemd-bootx64.efi", "vmlinuz-linux-cachyos", "loader/loader.conf"]
                    .iter()
                    .enumerate()
            {
                let path = boot.p(&format!("/{file}"));
                fs::write(&path, (0..90_000 >> (4 * n)).map(|b| ((b * (n + 7)) >> 3) as u8).collect::<Vec<u8>>()).unwrap();
                fs::File::options().write(true).open(&path).unwrap().set_modified(old).unwrap();
            }
            let before = tree(&boot.p(""));
            let (folder, name) = damaged.rsplit_once('/').unwrap_or(("", damaged));
            let mut chain = vec![boot.on_disk(folder).iter().find(|n| n.name == name).unwrap().cluster];
            let entry = |cluster: usize| boot.number(14, 2) * 512 + 4 * cluster;
            while let next @ 2..0x0fff_fff7 = boot.number(entry(chain[chain.len() - 1]), 4) & 0x0fff_ffff {
                chain.push(next);
            }
            run(&["umount", &boot.p("")]);
            let first = boot.read(0, 512);
            // (in a folder the mark stands behind its first cluster)
            let at = if !middle { chain[chain.len() - 1] } else { chain[if name == "many" { 0 } else { chain.len() / 2 }] };
            let device = fs::File::options().write(true).open(&boot.device).unwrap();
            for table in 0..boot.number(16, 1) {
                device.write_all_at(&0x0fff_fff7u32.to_le_bytes(), (entry(at) + table * boot.number(36, 4) * 512) as u64).unwrap();
            }
            device.sync_all().unwrap();
            drop(device);
            assert_eq!(repaired(&boot.device), (1, 3), "{kind:?}, {damaged}: the file check repairs it");
            let (code, said) = fat::check(&boot.device, "-n");
            let why = fat::judge(&boot.device, code, &said).unwrap_err();
            assert_eq!((code, why.contains("bad cluster")), (1, true), "{why}");
            assert_eq!(anew::gave_up_at(&fat::check(&boot.device, "-nl").1), Some(damaged));

            let (w, top) = (Here { find: |device| vec![device.into()] }, boot.dir.p("top"));
            fs::create_dir(&top).unwrap();
            let label = if kind[1] == "1" { "BOOT" } else { "" };
            let which = Which { when: "now", dir: "/boot", partuuid: &boot.device, label };
            let copied = anew::copy_off(&w, &top, &boot.p(""), &which).unwrap();
            assert_eq!(copied.kept.unread, unread, "{kind:?}");
            // what a folder has lost is found by the clusters that nobody names, and those behind the mark in a file are counted there
            assert_eq!(copied.hidden.unwrap() > 0, name == "many", "{kind:?}, {damaged}: {:?}", copied.hidden);
            anew::commit(&w, &top, &copied.kept).unwrap();
            assert_eq!(anew::unfinished(&w, &top), Ok(Some(copied.kept.clone())));
            assert_eq!(anew::is_back(&w, &boot.p(""), &copied.kept), Ok(false));
            anew::renew(&w, &top, &boot.p(""), &copied.kept, true).unwrap();
            assert!(fs::read_dir(&top).unwrap().next().is_none());
            assert_eq!(boot.read(0, 512), first, "{kind:?}: the first sector is another one");

            run(&["mount", "-t", "vfat", &boot.device, &boot.p("")]);
            let after = tree(&boot.p(""));
            let gone: Vec<&str> = before.iter().filter(|f| !after.contains(f)).map(|f| f.0.as_str()).collect();
            assert!(missing.iter().all(|m| gone.contains(m)) && (name == "many" || gone.len() == missing.len()), "{damaged}: {gone:?}");
            assert!(after.iter().all(|f| before.contains(f)), "{damaged}");
            assert!(sound(&Real, &boot.dir.p(""), "/boot").is_ok());
        }
    }
}

/// The name of a new folder got to the disk and its content did not: what stood there before is taken for names, and the file check is busy
/// with them for hours.
#[test]
fn a_file_system_that_the_file_check_does_not_come_to_the_end_of_is_made_anew() {
    let Some(boot) = Boot::new(&["-s", "8"]) else { return };
    for folder in ["/EFI", "/EFI/zeros", "/broken"] {
        fs::create_dir(boot.p(folder)).unwrap();
    }
    fs::write(boot.p("/EFI/kernel"), "the kernel").unwrap();
    let mut n = 1u64;
    let noise = std::iter::repeat_with(|| {
        n = n.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (n >> 56) as u8
    });
    fs::write(boot.p("/noise"), noise.take(1 << 20).collect::<Vec<u8>>()).unwrap();
    let top = boot.on_disk("");
    let named = |name: &str| top.iter().find(|n| n.name == name).unwrap();
    // (and one more, where nothing stood before)
    let zeros = boot.place(boot.on_disk("/EFI").iter().find(|n| n.name == "zeros").unwrap().cluster);
    let (entry, cluster) = (boot.place(boot.number(44, 4)).0 as u64 + named("broken").end, named("noise").cluster as u32);
    run(&["umount", &boot.p("")]);
    let device = fs::File::options().write(true).open(&boot.device).unwrap();
    device.write_all_at(&(cluster as u16).to_le_bytes(), entry + 26).unwrap();
    device.write_all_at(&((cluster >> 16) as u16).to_le_bytes(), entry + 20).unwrap();
    device.write_all_at(&vec![0; zeros.1], zeros.0 as u64).unwrap();
    device.sync_all().unwrap();
    drop(device);
    let whole = || boot.read(0, 300 << 20);
    let before = whole();
    assert_eq!(repaired(&boot.device), (fat::NO_END, 0));
    assert!(before == whole(), "nothing is written");

    let (w, top) = (Here { find: |device| vec![device.into()] }, boot.dir.p("top"));
    fs::create_dir(&top).unwrap();
    let which = Which { when: "now", dir: "/boot", partuuid: &boot.device, label: "" };
    let copied = anew::copy_off(&w, &top, &boot.p(""), &which).unwrap();
    assert_eq!(copied.kept.unread, ["broken/", "EFI/zeros"]);
    anew::commit(&w, &top, &copied.kept).unwrap();
    anew::renew(&w, &top, &boot.p(""), &copied.kept, true).unwrap();
    run(&["mount", "-t", "vfat", &boot.device, &boot.p("")]);
    assert_eq!(fs::read_to_string(boot.p("/EFI/kernel")).unwrap(), "the kernel");
    assert_eq!((fs::metadata(boot.p("/noise")).unwrap().len(), fs::read_dir(boot.p("/broken")).unwrap().count()), (1 << 20, 0));
    assert!(sound(&Real, &boot.dir.p(""), "/boot").is_ok());
}
