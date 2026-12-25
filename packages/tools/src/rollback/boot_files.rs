//! The boot files that a rollback and its undo change on a system that starts through systemd-boot (src/boot.rs). They are on
//! /boot, outside the subvolumes, so putting another @ in place does not bring back the kernel its modules belong to. The system
//! that starts next gets, for each kernel it holds, its unified kernel image (UKI) /boot/EFI/Linux/<id>-<kernel>.efi, and the
//! kernel's copy /boot/vmlinuz-<kernel> where that is the one its preset reads the kernel's version from (`boot::Preset`: a copy of
//! another kernel over these modules makes every later `mkinitcpio -P` fail; one on the root is in the system itself).
//!
//! All of them are made from that system's own files, at an undo too: /boot has no room for those of a system that was set aside,
//! and is not encrypted. So `look` says first whether the system has all that this takes, and changes nothing. `stage` makes every
//! new file beside its place, while nothing changes that a start reads, and `Staged::commit` gets each to its place, all of them or
//! none. Whenever the power goes, a place has its whole old file or its whole new one (boot/fat.rs).

use crate::boot::fat::{Beside, Sound};
use crate::boot::{self, at, placed, Loader, Preset, Uki};
use crate::bootfinish::MEMTEST;
use crate::own_disk::{self, Own};
use crate::sbctl;
use crate::sh;
use crate::update_end::{by_itself, plain};
use std::cell::RefCell;
use std::fs;
use std::io;

/// What the system that starts next gets on /boot (`look`).
#[derive(Debug)]
pub struct Plan {
    id: String,
    /// Its kernels: package base and version.
    kernels: Vec<(String, String)>,
    /// Whether its images are signed.
    pub signed: bool,
    /// What a signed one gets that tells the system's own disk from others.
    own: Option<Own>,
    /// Each image, with its kernel and its place.
    images: Vec<(String, String, Uki)>,
    /// Each kernel that gets none, and why.
    without: Vec<(String, String)>,
    /// Each kernel that has a copy on /boot, and the place of that.
    copies: Vec<(String, String)>,
    /// The bytes that all of them take.
    need: u64,
}

impl Plan {
    /// What the boot files are made of, as the messages say it.
    pub fn made(&self) -> String {
        let kernels: Vec<String> = self.kernels.iter().map(|(base, version)| format!("{base} {version}")).collect();
        let how = if self.signed { "and signed with the Secure Boot keys" } else { "and not signed, since there are no Secure Boot keys" };
        let without = self.without.iter().map(|(base, why)| format!(". {base} is not in the start menu: {why}")).collect::<String>();
        format!("made from its own kernels ({}) {how}{without}", kernels.join(", "))
    }

    /// Before the question: that these files do not fit on /boot, where FREE bytes are free. (No refusal yet: what a run that was cut
    /// short left there goes first.)
    pub fn tight(&self, free: Option<u64>) -> Option<String> {
        free.filter(|free| *free < self.need).map(|free| boot::no_room("", Some(free), self.need))
    }
}

/// What Secure Boot asks of the images.
#[derive(Clone, Copy)]
pub struct Secure {
    /// the computer starts signed programs only
    pub on: bool,
    /// there are keys that the system will have when its images are signed (`sbctl::keys::find`)
    pub keys: bool,
    /// the firmware is known not to take what they sign (`sbctl::takes`)
    pub others: bool,
    /// what a signed image gets that tells the system's own disk from others
    pub own: own_disk::Find,
}

/// The stub of the system at ROOT, or that of the system this runs on, at RUNNING, when it has none that is whole: a snapshot from
/// before labyrinth-boot-stub was installed, the one before that very update among them.
fn stub_for(root: &str, running: &str) -> String {
    let own = at(root, boot::STUB);
    if boot::pe::whole(&own) {
        own
    } else {
        at(running, boot::STUB)
    }
}

/// Where the menu finds the unified images.
const UKIS: &str = "/boot/EFI/Linux";

/// The place on /boot of the image that the menu starts kernel BASE with, on the system at ROOT, which has the ID: where its preset
/// has it. Err: that is a place of which this program knows nothing.
fn place(root: &str, id: &str, base: &str) -> Result<String, String> {
    let preset = Preset::of(root, id, base);
    if preset.unread {
        return Err("its preset names the unified image in a way that cannot be read here".into());
    }
    // (one that names none leaves it where the installer has put it)
    let named = preset.uki.map_or_else(|| boot::main_uki(id, base), |uki| plain(&uki));
    match named.rsplit_once('/') {
        // (FAT does not tell the case of letters apart)
        Some((dir, name)) if dir.eq_ignore_ascii_case(UKIS) && name.to_ascii_lowercase().ends_with(".efi") => Ok(format!("{UKIS}/{name}")),
        _ => Err(format!("its preset has the unified image at {named}, and the start menu finds only {UKIS}/*.efi")),
    }
}

/// The place on /boot of kernel BASE's copy, where the preset of the system at ROOT, which has the ID, reads the version from that.
fn copy_of(root: &str, id: &str, base: &str) -> Option<String> {
    Preset::of(root, id, base).copy.map(|c| plain(&c)).filter(|c| c.eq_ignore_ascii_case(&boot::copy_on_boot(base)))
}

/// What the system at ROOT gets on /boot, so that it starts; Err: what it lacks for that. A second kernel that it could not start with
/// is left out of the menu: its copy is made, so that mkinitcpio can make its image again. RUNNING: the root of the system this runs
/// on.
pub fn look(root: &str, running: &str, secure: Secure) -> Result<Plan, String> {
    // (with the paths of that system: it is mounted here for this run only)
    plan(root, running, secure).map_err(|e| e.replace(root, ""))
}

fn plan(root: &str, running: &str, secure: Secure) -> Result<Plan, String> {
    let read = |file: &str, e: io::Error| format!("its {file} cannot be read: {e}");
    let id = boot::os_id(root).map_err(|e| read("os-release", e))?;
    let line = boot::cmdline(root).map_err(|e| read(boot::CMDLINE, e))?;
    if boot::root_subvolume(&line).is_none() {
        return Err(format!("its {} names no btrfs subvolume for the root", boot::CMDLINE));
    }
    let (kernels, stub) = (boot::kernels(root), stub_for(root, running));
    if kernels.is_empty() {
        return Err("it holds no kernel".into());
    }
    if secure.on && !secure.keys {
        return Err("Secure Boot is on, and there are no keys to sign its images with".into());
    }
    if secure.on && secure.others {
        return Err(sbctl::NOT_ENROLLED.into());
    }
    let own = if secure.keys { (secure.own)(root, &line)? } else { None };
    let first = by_itself(root, running, &kernels.iter().map(|k| k.0.as_str()).collect::<Vec<_>>());
    let mut images: Vec<(String, String, Uki)> = vec![];
    let (mut without, mut copies, mut need) = (vec![], vec![], boot::MORE);
    // (a kernel that is there in two versions, and nothing tells which one is installed: none can be made, `Uki::with_stub` says so)
    for (base, version) in kernels.chunk_by(|a, b| a.0 == b.0).map(|same| &same[0]) {
        let kernel = at(root, &boot::kernel(version));
        let image = || {
            let uki = Uki::with_stub(&stub, root, base, &line, own.as_ref())?;
            uki.starts(root)?;
            let dest = at(root, &place(root, &id, base)?);
            if images.iter().any(|(_, other, _)| other.eq_ignore_ascii_case(&dest)) {
                return Err("its preset has the same unified image as another kernel's".to_string());
            }
            Ok((uki.size()?, dest, uki))
        };
        match image() {
            Ok((size, dest, uki)) => {
                need += size;
                images.push((base.clone(), dest, uki));
            }
            Err(why) => {
                let why = why.trim_start_matches(&format!("{base}: ")).replace(root, "");
                if first.is_none_or(|first| first == base) {
                    return Err(format!("{base}: {why}"));
                }
                without.push((base.clone(), why));
            }
        }
        if let Some(copy) = copy_of(root, &id, base) {
            need += fs::metadata(&kernel).map_err(|e| format!("{kernel}: {e}"))?.len();
            copies.push((kernel, at(root, &copy)));
        }
    }
    Ok(Plan { id, kernels, signed: secure.keys, own, images, without, copies, need })
}

/// The places on /boot of the boot files that the systems at OLD have, and of the images in their lists: a system that is not there any
/// more can have left those.
fn places(old: &[String], id: &str) -> Vec<String> {
    let of = |old: &String| {
        let id = boot::os_id(old).unwrap_or_else(|_| id.into());
        let files = boot::kernels(old).into_iter().flat_map(|(base, _)| {
            let image = place(old, &id, &base).unwrap_or_else(|_| boot::main_uki(&id, &base));
            [Some(image), copy_of(old, &id, &base)]
        });
        let listed = placed::read(old).into_keys().filter(|path| placed::kernel_of(&id, path).is_some());
        files.flatten().chain(listed).collect::<Vec<_>>()
    };
    old.iter().flat_map(of).collect()
}

/// Whether none of the images in the menu of the system at RUNNING is of a kernel that the system at ROOT has, whose images belong there.
/// What cannot be told is a no.
pub fn of_another_system(running: &str, root: &str) -> bool {
    let id = boot::os_id(root).unwrap_or_default();
    let its = |(base, _): &(String, String)| place(root, &id, base).is_ok_and(|image| image.starts_with(UKIS));
    let kernels: Vec<String> = boot::kernels(root).into_iter().filter(its).map(|(_, version)| version).collect();
    let menu = Loader::of(running) == Loader::SystemdBoot && !kernels.is_empty();
    menu && placed::versions(running).is_some_and(|there| !kernels.iter().any(|version| there.contains(version)))
}

/// The files on /boot, that of the system at ROOT, for kernels that those at OLD hold and that PLAN is not for.
fn gone(root: &str, old: &[String], plan: &Plan) -> Vec<String> {
    // (FAT does not tell the case of letters apart: it would be the same file)
    let new =
        |path: &String| plan.images.iter().map(|i| &i.1).chain(plan.copies.iter().map(|c| &c.1)).any(|new| new.eq_ignore_ascii_case(path));
    // (a kernel can be there in two versions)
    let files: std::collections::BTreeSet<String> = places(old, &plan.id).into_iter().map(|f| at(root, &f)).collect();
    files.into_iter().filter(|path| sh::exists(path) && !new(path)).collect()
}

/// The new boot files beside their places (`stage`).
pub struct Staged<'a> {
    sound: Sound<'a>,
    new: Vec<Beside>,
    /// what goes once they are in place (`gone`)
    gone: Vec<String>,
}

/// The boot files of PLAN made on the SOUND /boot of the system at ROOT, those that are signed in the folder and by the signer of
/// SIGN. OLD: the roots of the system that is set aside and of the earlier ones that are kept: after a power cut /boot can have the
/// files of any of them. What an earlier run left goes first. The new files have to fit beside the old ones (FREE: the bytes free in a
/// folder), since these stay until each new one is in its place. STOP is asked before each file: when it says yes (a Ctrl+C, a closed
/// terminal), no more are made. Err: why not; nothing that a start reads has changed either way.
pub fn stage<'a>(
    sound: Sound<'a>,
    root: &str,
    old: &[String],
    plan: &Plan,
    sign: (&str, boot::Signer),
    free: &dyn Fn(&str) -> Option<u64>,
    stop: &dyn Fn() -> bool,
) -> Result<Staged<'a>, String> {
    let written = |e: io::Error| format!("{} cannot be written to: {e}", boot::BOOT);
    placed::sweep(&sound, root, &plan.id, &[], &places(old, &plan.id)).map_err(written)?;
    match free(&at(root, boot::BOOT)) {
        Some(free) if free >= plan.need => {}
        free => return Err(boot::no_room(root, free, plan.need)),
    }
    let mut staged = Staged { new: vec![], gone: gone(root, old, plan), sound };
    let copy = |from: &str, to: &mut fs::File| -> Result<(), String> {
        fs::File::open(from).and_then(|mut f| io::copy(&mut f, to)).map(drop).map_err(|e| format!("{from}: {e}"))
    };
    // that system's own list. The images that go after the switch are in it as well: when the power goes before that, its keeper has to
    // know that they are its to take away (boot_keeper/images.rs)
    let goes = staged.gone.iter().filter_map(|path| path.strip_prefix(root)).filter(|path| placed::kernel_of(&plan.id, path).is_some());
    let mut list: placed::List = goes.map(|path| (path.to_string(), placed::Placed::unknown())).collect();
    // (and the memory tester stays as it is)
    let memtest = old.iter().find_map(|old| placed::read(old).remove(MEMTEST));
    list.extend(memtest.map(|line| (MEMTEST.to_string(), line)));
    let made = (|| {
        staged.sound.folder(&at(root, UKIS)).map_err(written)?;
        let mut make = |dest: &str, write: &dyn Fn(&mut fs::File) -> Result<(), String>| {
            if stop() {
                return Err(STOPPED.to_string());
            }
            staged.new.push(staged.sound.beside(dest, write)?);
            Ok(())
        };
        for (base, dest, uki) in &plan.images {
            let sum = RefCell::default();
            make(dest, &|f| uki.finish(plan.signed.then_some(sign), f).map(|s| *sum.borrow_mut() = s))?;
            // (one that somebody's own preset names is mkinitcpio's to make at the next update, and nobody would write that down)
            if Preset::of(root, &plan.id, base).keeper {
                let from = placed::made_of(root, base, plan.own.as_ref()).unwrap_or_default();
                list.insert(boot::main_uki(&plan.id, base), placed::Placed { sha256: sum.into_inner(), from });
            }
        }
        for (kernel, dest) in &plan.copies {
            make(dest, &|f| copy(kernel, f))?;
        }
        // (without it that system's keeper only makes the images once more at its first start)
        let _ = placed::write(root, &list);
        staged.sound.settle().map_err(written)
    })();
    if made.is_err() {
        staged.discard();
    }
    made.map(|()| staged)
}

/// What `stage` says when STOP said yes.
pub const STOPPED: &str = "stopped before its boot files were all made";

impl Staged<'_> {
    /// Each new file in its place and on the disk, and then the files of kernels that only the systems set aside have gone. Ok: those of
    /// them that are still there. Err: why not, and whether /boot is as it was.
    pub fn commit(self) -> Result<Vec<String>, (String, bool)> {
        self.sound.take(&self.new)?;
        let _ = self.sound.retire(&self.gone);
        Ok(self.gone.into_iter().filter(|path| sh::exists(path)).collect())
    }

    /// The new files are not wanted any more.
    pub fn discard(&self) {
        self.sound.leave(&self.new);
    }
}

/// The boot partition in an fstab (its /boot line, the first), as `mount` takes it to mount it under another root: [device as
/// fstab names it, type, options], the options writable. Only /boot: everything a rollback writes is there (the EFI partition
/// at /efi beside it holds systemd-boot's own files, which no rollback changes).
pub fn boot_mount(fstab: &str) -> Option<[String; 3]> {
    boot::fstab_fields(fstab).find(|f| f.len() >= 3 && f[1].trim_end_matches('/') == boot::BOOT).map(|f| {
        let mut options: Vec<&str> =
            f.get(3).map_or("defaults", |o| o.as_str()).split(',').filter(|o| !o.is_empty() && *o != "ro" && *o != "rw").collect();
        options.push("rw");
        [f[0].clone(), f[2].clone(), options.join(",")]
    })
}

/// The mount command for `boot_mount`'s line at DIR. `--` before the device, so a device that starts with "-" is never taken
/// for an option.
pub fn mount_argv(m: &[String; 3], dir: &str) -> Vec<String> {
    let mut argv = vec!["mount".to_string()];
    if m[1] != "auto" {
        argv.extend(["-t".to_string(), m[1].clone()]);
    }
    argv.extend(["-o".to_string(), m[2].clone(), "--".to_string(), m[0].clone(), dir.to_string()]);
    argv
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::fat::{self, tests::Fat, Disk};
    use crate::testutil::TempDir;
    use std::path::Path;

    fn put(root: &str, rel: &str, text: &[u8]) {
        let p = at(root, rel);
        fs::create_dir_all(Path::new(&p).parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn read(root: &str, rel: &str) -> Vec<u8> {
        fs::read(at(root, rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }

    /// Every file on the /boot of the system at ROOT with its content, by its path there.
    fn on_boot(root: &str) -> Vec<(String, Vec<u8>)> {
        fn walk(base: &Path, p: &Path, out: &mut Vec<(String, Vec<u8>)>) {
            for e in fs::read_dir(p).into_iter().flatten().flatten() {
                if e.file_type().unwrap().is_dir() {
                    walk(base, &e.path(), out);
                } else {
                    out.push((e.path().strip_prefix(base).unwrap().to_string_lossy().into_owned(), fs::read(e.path()).unwrap()));
                }
            }
        }
        let (dir, mut out) = (at(root, boot::BOOT), vec![]);
        walk(Path::new(&dir), Path::new(&dir), &mut out);
        out.sort();
        out
    }

    fn names(root: &str) -> Vec<String> {
        on_boot(root).into_iter().map(|f| f.0).collect()
    }

    const LINE: &str = "quiet root=UUID=1 rootflags=subvol=@ rw\n";
    const MAIN: &str = "/boot/EFI/Linux/labyrinth-linux-cachyos.efi";
    const LTS: &str = "/boot/EFI/Linux/labyrinth-linux-cachyos-lts.efi";

    /// A system at T's folder NAME with KERNELS, whose copies are on /boot (`boot::test_earlier_preset`): so /boot gets more files.
    fn system(t: &TempDir, name: &str, kernels: &[(&str, &str)]) -> String {
        let root = t.p(name);
        boot::test_system(&root, "labyrinth", kernels);
        boot::test_earlier_presets(&root, "labyrinth", kernels);
        put(&root, boot::CMDLINE, LINE.as_bytes());
        root
    }

    /// The system that starts next, a copy of a snapshot with the main kernel only, and the one that is set aside, with two kernels.
    /// /boot (in the first one's folder) is as the second one left it, with another system's image, one that somebody made and the
    /// menu's files.
    fn rolled(t: &TempDir) -> (String, String) {
        let root = system(t, "root", &[("linux-cachyos", "6.18.1-2-cachyos")]);
        put(&root, "/etc/cmdline.d/labyrinth-usb.conf", b"usbcore.autosuspend=-1\n");
        let old = system(t, "old", &[("linux-cachyos", "6.19.0-1-cachyos"), ("linux-cachyos-lts", "6.12.9-1-lts")]);
        for (f, text) in [
            ("EFI/Linux/labyrinth-linux-cachyos.efi", "uki 6.19"),
            ("EFI/Linux/labyrinth-linux-cachyos-lts.efi", "uki lts 6.12"),
            ("EFI/Linux/labyrinth-linux-cachyos-fallback.efi", "somebody's"),
            ("EFI/Linux/arch-linux.efi", "another system's"),
            ("vmlinuz-linux-cachyos", "kernel 6.19"),
            ("vmlinuz-linux-cachyos-lts", "kernel lts 6.12"),
            ("loader/loader.conf", "default labyrinth-linux-cachyos.efi\n"),
            ("snapshots/3-linux-cachyos.efi", "snapshot 3"),
            ("memtest86+/memtest86x64.efi", "memtest"),
        ] {
            put(&root, &format!("/boot/{f}"), text.as_bytes());
        }
        (root, old)
    }

    fn plenty(_: &str) -> Option<u64> {
        Some(u64::MAX)
    }

    fn sign(input: &str, out: &str) -> Result<(), String> {
        let mut b = fs::read(input).map_err(|e| e.to_string())?;
        boot::pe::tests::sign(&mut b);
        fs::write(out, b).map_err(|e| e.to_string())
    }

    fn keys(root: &str) {
        fs::create_dir_all(at(root, crate::sbctl::KEYS)).unwrap();
    }

    /// The look with Secure Boot off, on a system that may have keys.
    fn off(root: &str, running: &str) -> Result<Plan, String> {
        look(root, running, Secure { on: false, keys: sh::is_dir(&at(root, sbctl::KEYS)), others: false, own: |_, _| Ok(None) })
    }

    /// The boot files of the system at ROOT made on the /boot of its folder, the one at OLD set aside.
    fn made<'a>(disk: &'a Fat, root: &str, old: &str) -> Result<Staged<'a>, String> {
        let plan = off(root, "/none")?;
        stage(fat::sound(disk, root, boot::BOOT)?, root, &[old.into()], &plan, (&format!("{root}.work"), &sign), &plenty, &|| false)
    }

    #[test]
    fn the_look_wants_all_that_a_start_takes() {
        let t = TempDir::new();
        let lacks = |change: &dyn Fn(&str), on: bool| {
            let root = system(&t, "root", &[("linux-cachyos", "6.18.1-2-cachyos"), ("linux-cachyos-lts", "6.12.9-1-lts")]);
            change(&root);
            let secure = Secure { on, keys: sh::is_dir(&at(&root, sbctl::KEYS)), others: false, own: |_, _| Ok(None) };
            let said = look(&root, "/none", secure).map(|p| p.made()).unwrap_or_else(|e| e);
            fs::remove_dir_all(&root).unwrap();
            said
        };
        let remove = |path: &'static str| move |root: &str| sh::rm_rf(&at(root, path)).unwrap();
        let kernels = "made from its own kernels (linux-cachyos 6.18.1-2-cachyos, linux-cachyos-lts 6.12.9-1-lts) and";
        assert_eq!(lacks(&|_| (), false), format!("{kernels} not signed, since there are no Secure Boot keys"));
        assert_eq!(lacks(&keys, true), format!("{kernels} signed with the Secure Boot keys"));
        assert_eq!(lacks(&|_| (), true), "Secure Boot is on, and there are no keys to sign its images with");
        assert_eq!(lacks(&remove("/usr/lib/modules"), false), "it holds no kernel");
        assert!(lacks(&remove(boot::CMDLINE), false).starts_with("its /etc/kernel/cmdline cannot be read: "));
        assert!(lacks(&remove("/etc/os-release"), false).starts_with("its os-release cannot be read: "));
        // (an image with such a line finds no system)
        for line in ["", "# a comment\n", "quiet root=UUID=1 rw\n", "quiet root=UUID=1 rootflags=subvol= rw\n", "\0\0\0"] {
            let said = lacks(&|root| put(root, boot::CMDLINE, line.as_bytes()), false);
            assert_eq!(said, "its /etc/kernel/cmdline names no btrfs subvolume for the root", "{line:?}");
        }
        assert!(lacks(&remove(boot::STUB), false).starts_with("linux-cachyos: /none/usr/lib/initcpio/labyrinth/linuxx64.efi.stub: "));
        // of the kernel that starts by itself
        let image = "/var/lib/labyrinth/boot/initramfs-linux-cachyos.img";
        assert_eq!(lacks(&remove(image), false), format!("linux-cachyos: no start-up image at {image}"));
        let broken = lacks(&|root| put(root, image, b"half"), false);
        assert_eq!(broken, "linux-cachyos: its start-up image is not whole, or cannot be unpacked here");
        // by its own modules and its own file system, not by those of the system that runs
        let empty = lacks(
            &|root| {
                put(root, "/etc/fstab", b"UUID=1 / ext9 rw 0 1\n");
                put(root, "/usr/lib/modules/6.18.1-2-cachyos/modules.dep", b"kernel/ext9.ko.zst:\n");
                put(root, image, &boot::initramfs::tests::cpio(&[("init", b"x")]));
            },
            false,
        );
        assert_eq!(empty, "linux-cachyos: its start-up image lacks the modules of 6.18.1-2-cachyos, the module ext9");
        // and the kernel itself
        let kernel = "/usr/lib/modules/6.18.1-2-cachyos/vmlinuz";
        for whole in [0, 100] {
            let said = lacks(&|root| put(root, kernel, &read(root, kernel)[..whole]), false);
            assert_eq!(said, format!("linux-cachyos: {kernel} is not whole"));
        }
        // its image gets no other place than those that the menu shows
        let of = |line: &str| lacks(&|root| preset(root, "linux-cachyos", line), false);
        for uki in ["/efi/EFI/Linux/a.efi", "/boot/EFI/Linux/a.img", "/boot/a.efi"] {
            let why = format!("its preset has the unified image at {uki}, and the start menu finds only /boot/EFI/Linux/*.efi");
            assert_eq!(of(&format!("default_uki={uki}")), format!("linux-cachyos: {why}"));
        }
        // (the menu would keep one of the other system's kernel under that name)
        for line in ["default_uki=\"$esp/EFI/Linux/a.efi\"", "main_uki=/boot/EFI/Linux/a.efi"] {
            assert_eq!(of(line), "linux-cachyos: its preset names the unified image in a way that cannot be read here");
        }
        // a preset that names none leaves it where the installer has put it
        assert!(of("default_image=/boot/a.img").starts_with(kernels));
        // and no two kernels get one
        let both = |root: &str| {
            preset(root, "linux-cachyos", "default_uki=/boot/EFI/Linux/one.efi");
            preset(root, "linux-cachyos-lts", "default_uki=/boot/EFI/Linux/One.efi");
        };
        assert_eq!(lacks(&both, false), "linux-cachyos-lts: its preset has the same unified image as another kernel's");
    }

    /// Kernel BASE's preset at ROOT, with LINE.
    fn preset(root: &str, base: &str, line: &str) {
        put(root, &format!("/etc/mkinitcpio.d/{base}.preset"), format!("ALL_kver=/boot/vmlinuz-{base}\n{line}\n").as_bytes());
    }

    /// A person can give the image another name in the preset: that is the one that the menu shows and that mkinitcpio makes.
    #[test]
    fn an_image_goes_where_its_preset_has_it() {
        let t = TempDir::new();
        let (root, old) = rolled(&t);
        preset(&root, "linux-cachyos", "default_uki=/boot//efi/linux/Mine.EFI");
        preset(&old, "linux-cachyos-lts", "default_efi_image=/boot/EFI/Linux/spare.efi");
        put(&root, "/boot/EFI/Linux/spare.efi", b"uki lts 6.12");
        made(&Fat::new(), &root, &old).unwrap().commit().unwrap();
        assert!(read(&root, "/boot/EFI/Linux/Mine.EFI").starts_with(b"MZ"));
        // those of the system set aside go, by the names that it has for them
        assert!(!sh::exists(&at(&root, MAIN)) && !sh::exists(&at(&root, "/boot/EFI/Linux/spare.efi")));
        assert!(sh::exists(&at(&root, LTS)), "nobody's any more");
    }

    /// The keeper of the system that starts next finds in its list what was made here for it, and what goes after the switch.
    #[test]
    fn the_images_that_the_keeper_makes_are_in_the_next_system_s_list() {
        let t = TempDir::new();
        let (root, old) = rolled(&t);
        boot::test_system(&root, "labyrinth", &[("linux-mine", "7.1.1-1-mine")]);
        put(&root, "/etc/mkinitcpio.d/linux-cachyos.preset", boot::preset_text("linux-cachyos").as_bytes());
        // (mkinitcpio makes this one again at the next update, and nobody would write that down)
        preset(&root, "linux-mine", "default_uki=/boot/EFI/Linux/mine.efi");
        put(&root, MEMTEST, b"the memory tester");
        let memtest = placed::Placed { sha256: crate::quarantine::sha256_file(&at(&root, MEMTEST)).unwrap(), from: "1:2.3".into() };
        placed::write(&old, &[(MEMTEST.to_string(), memtest.clone())].into()).unwrap();
        let disk = Fat::new();
        let staged = made(&disk, &root, &old).unwrap();
        // before anything is in its place: the power can go now
        let list = placed::read(&root);
        assert_eq!(list.keys().collect::<Vec<_>>(), [LTS, MAIN, MEMTEST]);
        assert_eq!([LTS, MAIN, MEMTEST].map(|path| placed::is_there(&root, path)), [false, false, true]);
        assert_eq!(list[MEMTEST], memtest);
        staged.commit().unwrap();
        assert!(placed::is_there(&root, MAIN) && !sh::exists(&at(&root, LTS)));
        assert_eq!(Some(&list[MAIN].from), placed::start_up_image(&root, "linux-cachyos").as_ref());
        assert!(read(&root, "/boot/EFI/Linux/mine.efi").starts_with(b"MZ"));
    }

    #[test]
    fn the_files_of_the_other_system_s_kernels_and_not_the_ones_just_made() {
        let t = TempDir::new();
        let (root, old) = rolled(&t);
        let goes = || {
            gone(&root, std::slice::from_ref(&old), &off(&root, "/none").unwrap()).iter().map(|p| p.replace(&root, "")).collect::<Vec<_>>()
        };
        let lts = [LTS, "/boot/vmlinuz-linux-cachyos-lts"];
        assert_eq!(goes(), lts);
        // FAT does not tell the case of letters apart: these would be the same files
        let other = "/boot/EFI/Linux/Labyrinth-Linux-cachyos.efi";
        preset(&old, "linux-cachyos", &format!("default_uki={other}"));
        put(&root, other, b"uki 6.19");
        assert_eq!(goes(), lts);
        // where it cannot be told what the other one's image is called, it is called as the installer calls it
        preset(&old, "linux-cachyos-lts", "default_uki=$there/a.efi");
        assert_eq!(goes(), lts);
        fs::remove_file(at(&old, "/etc/os-release")).unwrap();
        assert_eq!(goes(), lts);
        // the system with that kernel was deleted meanwhile: the list of the one that a power cut left in its place still has the image
        fs::remove_dir_all(at(&old, "/usr/lib/modules/6.12.9-1-lts")).unwrap();
        assert_eq!(goes(), Vec::<String>::new());
        placed::write(&old, &[LTS, "/boot/EFI/Linux/arch-linux.efi"].map(|path| (path.into(), placed::Placed::unknown())).into()).unwrap();
        assert_eq!(goes(), [LTS]);
    }

    /// The status asks it: a kill or a power cut came between the systems and their boot files.
    #[test]
    fn a_menu_without_an_image_of_a_kernel_that_the_system_has() {
        let t = TempDir::new();
        let (root, old) = rolled(&t);
        fs::remove_dir_all(at(&root, "/boot/EFI")).unwrap();
        made(&Fat::new(), &root, &old).unwrap().commit().unwrap();
        assert!(!of_another_system(&root, &root));
        assert!(of_another_system(&root, &old), "6.18 is in the menu, and it has 6.19 and 6.12");
        boot::test_system(&old, "labyrinth", &[("linux-cachyos", "6.18.1-2-cachyos")]);
        assert!(!of_another_system(&root, &old), "one that starts is enough");
        fs::remove_dir_all(at(&old, "/usr/lib/modules/6.18.1-2-cachyos")).unwrap();
        // what cannot be told is a no: an image somewhere else, a /boot that is not mounted, one that cannot be read, GRUB
        let elsewhere = |base: &str| preset(&old, base, "default_uki=/efi/EFI/Linux/x.efi");
        elsewhere("linux-cachyos");
        assert!(of_another_system(&root, &old));
        elsewhere("linux-cachyos-lts");
        assert!(!of_another_system(&root, &old));
        preset(&old, "linux-cachyos", "");
        assert!(of_another_system(&root, &old));
        put(&root, "/etc/fstab", b"UUID=1 /boot vfat umask=0077 0 2\n");
        assert!(!of_another_system(&root, &old));
        fs::remove_file(at(&root, "/etc/fstab")).unwrap();
        let image = read(&root, MAIN);
        put(&root, MAIN, &image[..200]);
        assert!(!of_another_system(&root, &old));
        put(&root, MAIN, &image);
        fs::remove_file(at(&root, boot::CMDLINE)).unwrap();
        assert!(!of_another_system(&root, &old));
    }

    #[test]
    fn a_second_kernel_that_could_not_start_has_no_entry_and_stops_nothing() {
        let t = TempDir::new();
        let (root, old) = rolled(&t);
        let lts = [("linux-cachyos-lts", "6.12.10-1-lts")];
        boot::test_system(&root, "labyrinth", &lts);
        boot::test_earlier_presets(&root, "labyrinth", &lts);
        let image = boot::image("linux-cachyos-lts");
        let said = |running: &str| off(&root, running).map(|p| p.made()).unwrap_or_else(|e| e);
        let good = "made from its own kernels (linux-cachyos 6.18.1-2-cachyos, linux-cachyos-lts 6.12.10-1-lts) and not signed, \
                    since there are no Secure Boot keys";
        assert_eq!(said("/none"), good);
        let kernel = "/usr/lib/modules/6.12.10-1-lts/vmlinuz";
        for whole in [0, 100] {
            put(&root, kernel, &boot::test_kernel("6.12.10-1-lts")[..whole]);
            assert_eq!(said("/none"), format!("{good}. linux-cachyos-lts is not in the start menu: {kernel} is not whole"));
        }
        put(&root, kernel, &boot::test_kernel("6.12.10-1-lts"));
        put(&root, &image, b"cut short");
        let broken = "its start-up image is not whole, or cannot be unpacked here";
        assert_eq!(said("/none"), format!("{good}. linux-cachyos-lts is not in the start menu: {broken}"));
        made(&Fat::new(), &root, &old).unwrap().commit().unwrap();
        // not that of the system set aside either, whose modules it does not have; its copy is there, for the next image
        assert!(read(&root, MAIN).starts_with(b"MZ") && !sh::exists(&at(&root, LTS)));
        assert_eq!(read(&root, "/boot/vmlinuz-linux-cachyos-lts"), boot::test_kernel("6.12.10-1-lts"));
        fs::remove_file(at(&root, &image)).unwrap();
        let missing = format!("no start-up image at {image}");
        assert_eq!(said("/none"), format!("{good}. linux-cachyos-lts is not in the start menu: {missing}"));
        // the same when it is there twice, and pacman's database does not know which one is installed
        boot::test_system(&root, "labyrinth", &[("linux-cachyos-lts", "6.12.11-1-lts")]);
        assert!(said("/none")
            .ends_with(". linux-cachyos-lts is not in the start menu: more than one kernel of that package in /usr/lib/modules"));
        assert_eq!(off(&root, "/none").unwrap().copies.len(), 2);
        fs::remove_dir_all(at(&root, "/usr/lib/modules/6.12.11-1-lts")).unwrap();
        fs::remove_file(at(&root, &image)).unwrap();
        // the one that starts by itself is another matter, and any is that where nobody knows which one it is
        let conf = "/boot/loader/loader.conf";
        for menu in ["default labyrinth-linux-cachyos-lts.efi\n", "timeout 2\n"] {
            put(&root, conf, menu.as_bytes());
            assert_eq!(said("/none"), format!("linux-cachyos-lts: {missing}"));
        }
        // before the question /boot is not mounted there: the running system has it, or it counts as it is made
        fs::remove_file(at(&root, conf)).unwrap();
        assert!(said("/none").ends_with(&missing) && said("/none").starts_with(good));
        put(&old, conf, b"default labyrinth-linux-cachyos-lts.efi\n");
        assert_eq!(said(&old), format!("linux-cachyos-lts: {missing}"));
    }

    /// A snapshot from before labyrinth-boot-stub was installed has no stub: its image is made with the running system's, so the
    /// update that brought the package can be undone too. One that has its own keeps it.
    #[test]
    fn a_snapshot_without_a_stub_takes_the_running_system_s() {
        let t = TempDir::new();
        let (root, running) = (system(&t, "root", &[("linux-cachyos", "6.18.1-2-cachyos")]), t.p("running"));
        put(&running, boot::STUB, &boot::pe::tests::stub());
        let own = at(&root, boot::STUB);
        assert_eq!(stub_for(&root, &running), own);
        // (one that is not whole is none)
        for whole in [100, 0] {
            fs::write(&own, &boot::pe::tests::stub()[..whole]).unwrap();
            assert_eq!(stub_for(&root, &running), at(&running, boot::STUB));
        }
        fs::remove_file(&own).unwrap();
        assert_eq!(stub_for(&root, &running), at(&running, boot::STUB));
        assert!(off(&root, &running).is_ok());
    }

    #[test]
    fn a_rollback_takes_the_installed_kernel_where_an_updated_one_s_folder_is_still_there() {
        // a snapshot from before the restart that finished an update, with Arch's kernel-modules-hook: by name the old
        // version comes last
        let t = TempDir::new();
        let (root, old) = rolled(&t);
        fs::remove_dir_all(at(&root, "/usr/lib/modules")).unwrap();
        boot::test_system(&root, "labyrinth", &[("linux-cachyos", "6.18.9-1-cachyos"), ("linux-cachyos", "6.18.10-1-cachyos")]);
        boot::test_installed(&root, "linux-cachyos", "6.18.10-1-cachyos");
        assert!(off(&root, "/none").unwrap().made().contains("(linux-cachyos 6.18.10-1-cachyos)"));
        made(&Fat::new(), &root, &old).unwrap().commit().unwrap();
        assert_eq!(boot::pe::section(&at(&root, MAIN), ".uname").unwrap(), b"6.18.10-1-cachyos");
        assert_eq!(read(&root, "/boot/vmlinuz-linux-cachyos"), boot::test_kernel("6.18.10-1-cachyos"));
    }

    /// A preset can have the kernel's copy on the root: that is in the system itself, and /boot gets none, nor room for it.
    #[test]
    fn a_kernel_s_copy_goes_to_boot_only_where_its_preset_has_it_there() {
        const COPY: &str = "/boot/Vmlinuz-Linux-CachyOS";
        let has = |copy: &str| format!("ALL_kver={copy}\ndefault_uki=/boot/EFI/Linux/labyrinth-linux-cachyos.efi\n");
        for (preset, copy) in [
            (boot::test_earlier_preset("labyrinth", "linux-cachyos"), true),
            (has("/boot//./vmlinuz-linux-cachyos"), true),
            // (FAT does not tell the case of letters apart)
            (has(COPY), true),
            (boot::preset_text("linux-cachyos"), false),
            (has("6.18.1-2-cachyos"), false),
        ] {
            let t = TempDir::new();
            let (root, old) = rolled(&t);
            put(&root, "/etc/mkinitcpio.d/linux-cachyos.preset", preset.as_bytes());
            if preset.contains(COPY) {
                fs::rename(at(&root, "/boot/vmlinuz-linux-cachyos"), at(&root, COPY)).unwrap();
            }
            let uki = Uki::of(&root, "linux-cachyos", &boot::cmdline(&root).unwrap()).unwrap().size().unwrap();
            let kernel = read(&root, "/usr/lib/modules/6.18.1-2-cachyos/vmlinuz");
            let plan = off(&root, "/none").unwrap();
            assert_eq!(plan.need, uki + boot::MORE + if copy { kernel.len() as u64 } else { 0 }, "{preset}");
            made(&Fat::new(), &root, &old).unwrap().commit().unwrap();
            // (the one that was there is the other system's)
            assert_eq!(names(&root).iter().any(|name| name.eq_ignore_ascii_case("vmlinuz-linux-cachyos")), copy, "{preset}");
            assert!(read(&root, MAIN).starts_with(b"MZ"), "{preset}");
        }
    }

    #[test]
    fn a_rollback_and_its_undo_put_each_system_s_own_boot_files_in_place() {
        let t = TempDir::new();
        let (root, old) = rolled(&t);
        let (disk, before) = (Fat::new(), on_boot(&root));
        keys(&root);
        let staged = made(&disk, &root, &old).unwrap();
        // nothing that a start reads has changed yet
        assert_eq!(on_boot(&root).into_iter().filter(|f| !sh::base(&f.0).starts_with('.')).collect::<Vec<_>>(), before);
        assert!(!sh::exists(&format!("{root}.work")));
        staged.commit().unwrap();
        let image = read(&root, MAIN);
        assert!(boot::pe::signed(&image));
        assert_eq!(boot::uki_cmdline(&at(&root, MAIN)).unwrap(), boot::cmdline(&root).unwrap(), "the merged line, as mkinitcpio has it");
        assert_eq!(boot::pe::tests::section(&image, ".linux"), boot::test_kernel("6.18.1-2-cachyos"));
        assert_eq!(boot::pe::tests::section(&image, ".initrd"), boot::test_image("linux-cachyos", "6.18.1-2-cachyos"));
        assert_eq!(read(&root, "/boot/vmlinuz-linux-cachyos"), read(&root, "/usr/lib/modules/6.18.1-2-cachyos/vmlinuz"));
        let files = |lts: bool| {
            let mut all: Vec<&str> = before.iter().map(|f| f.0.as_str()).collect();
            all.retain(|f| lts || !["EFI/Linux/labyrinth-linux-cachyos-lts.efi", "vmlinuz-linux-cachyos-lts"].contains(f));
            all
        };
        assert_eq!(names(&root), files(false), "what belongs to the kernel that the new system lacks is gone, and nothing else");
        // the undo: the system that was set aside has no keys, and all that it needs
        fs::rename(at(&root, "/boot"), at(&old, "/boot")).unwrap();
        made(&disk, &old, &root).unwrap().commit().unwrap();
        for (path, base, version) in [(MAIN, "linux-cachyos", "6.19.0-1-cachyos"), (LTS, "linux-cachyos-lts", "6.12.9-1-lts")] {
            let uki = Uki::of(&old, base, &boot::cmdline(&old).unwrap()).unwrap();
            assert_eq!((uki.matches(&at(&old, path)), boot::pe::signed_file(&at(&old, path))), (true, false), "{path}");
            assert_eq!(read(&old, &boot::copy_on_boot(base)), boot::test_kernel(version));
        }
        assert_eq!(names(&old), files(true));
        assert_eq!([disk.torn.take(), disk.unseen.take(), disk.twice.take()].concat(), Vec::<String>::new());
    }

    /// One that was made anew, as the recovery guide has it.
    #[test]
    fn a_boot_partition_without_any_folder_gets_it() {
        let t = TempDir::new();
        let (root, old) = rolled(&t);
        fs::remove_dir_all(at(&root, "/boot")).unwrap();
        fs::create_dir(at(&root, "/boot")).unwrap();
        made(&Fat::new(), &root, &old).unwrap().commit().unwrap();
        assert_eq!(names(&root), ["EFI/Linux/labyrinth-linux-cachyos.efi", "vmlinuz-linux-cachyos"]);
    }

    /// The system that starts next is on the same disk, and its images are signed.
    #[test]
    fn its_images_know_their_disk() {
        let t = TempDir::new();
        let (root, old) = rolled(&t);
        put(&root, "/etc/mkinitcpio.d/linux-cachyos.preset", boot::preset_text("linux-cachyos").as_bytes());
        let with = |own| look(&root, "/none", Secure { on: false, keys: true, others: false, own });
        assert_eq!(with(|_, _| Err("no btrfs".into())).unwrap_err(), "no btrfs");
        // one that starts without systemd cannot tell its disk from others
        let image = at(&root, &boot::image("linux-cachyos"));
        let good = fs::read(&image).unwrap();
        fs::write(&image, boot::initramfs::tests::cpio(&[("init", b"#!/usr/bin/ash"), ("usr/bin/cryptsetup", b"x")])).unwrap();
        let said = with(|_, _| Ok(Some(own_disk::tests::own("a")))).map(|p| p.made()).unwrap_or_else(|e| e);
        assert!(said.contains("is not started by systemd"), "{said}");
        fs::write(&image, good).unwrap();
        let plan = with(|root, line| {
            assert!(root.ends_with("/root") && line.contains("root="), "{root} {line}");
            Ok(Some(own_disk::tests::own("a")))
        });
        let (disk, plan) = (Fat::new(), plan.unwrap());
        let sound = fat::sound(&disk, &root, boot::BOOT).unwrap();
        let work = format!("{root}.work");
        stage(sound, &root, &[old], &plan, (&work, &sign), &plenty, &|| false).unwrap().commit().unwrap();
        let image = boot::pe::section(&at(&root, MAIN), ".initrd").unwrap();
        let own = own_disk::split(&image).len();
        assert_eq!(image[own..], own_disk::tests::own("a").joined(own as u64));
        // (its keeper finds the same, and does not make it once more)
        let from = placed::made_of(&root, "linux-cachyos", Some(&own_disk::tests::own("a")));
        assert_eq!(Some(&placed::read(&root)[MAIN].from), from.as_ref());
    }

    #[test]
    fn a_failed_signing_or_too_little_room_leaves_boot_as_it_was() {
        let t = TempDir::new();
        let (root, old) = rolled(&t);
        keys(&root);
        let (disk, before, work) = (Fat::new(), on_boot(&root), t.p("work"));
        let plan = off(&root, "/none").unwrap();
        let try_it = |sign: boot::Signer, free: u64| {
            let sound = fat::sound(&disk, &root, boot::BOOT).unwrap();
            let staged = stage(sound, &root, std::slice::from_ref(&old), &plan, (&work, sign), &|_| Some(free), &|| false);
            let said = staged.map(|s| s.discard()).err();
            assert!(!sh::exists(&work));
            said
        };
        let refuse = |_: &str, _: &str| -> Result<(), String> { Err("sbctl sign failed (exit code 1): no keys".into()) };
        assert_eq!(try_it(&refuse, u64::MAX).as_deref(), Some("sbctl sign failed (exit code 1): no keys"));
        assert_eq!(on_boot(&root), before, "never one without a signature, and nothing left behind");
        assert_eq!(try_it(&sign, plan.need), None);
        assert_eq!(on_boot(&root), before, "not wanted any more");
        let e = try_it(&sign, plan.need - 1).unwrap();
        assert!(e.starts_with("/boot has 1 MB free, 2 MB are needed"), "{e}");
        // what an earlier version kept there is named
        put(&root, "/boot/rollback/@broken-0/labyrinth-linux-cachyos.efi", &[0; 1_200_000]);
        assert!(try_it(&sign, 0).unwrap().contains("; 2 MB of it are in /boot/rollback, the boot files of earlier systems"));
    }

    #[test]
    fn stopped_while_its_files_are_made_nothing_is_left() {
        let t = TempDir::new();
        let (root, old) = rolled(&t);
        let (disk, before) = (Fat::new(), on_boot(&root));
        let plan = off(&root, "/none").unwrap();
        // a Ctrl+C after the image is made, before its kernel's copy
        let asked = std::cell::Cell::new(0);
        let stop = || asked.replace(asked.get() + 1) > 0;
        let sound = fat::sound(&disk, &root, boot::BOOT).unwrap();
        let end = stage(sound, &root, std::slice::from_ref(&old), &plan, (&t.p("work"), &sign), &plenty, &stop);
        assert_eq!((end.err().as_deref(), asked.get()), (Some(STOPPED), 2), "asked before each file");
        assert_eq!(on_boot(&root), before);
    }

    #[test]
    fn boot_gets_all_of_the_new_files_or_keeps_all_of_the_old_ones() {
        let t = TempDir::new();
        let (old, root) = rolled(&t);
        fs::rename(at(&old, "/boot"), at(&root, "/boot")).unwrap();
        let before = on_boot(&root);
        // (the disk answers again after this one)
        for fails in
            ["exchange labyrinth-linux-cachyos.efi", "exchange labyrinth-linux-cachyos-lts.efi", "exchange vmlinuz-linux-cachyos-lts"]
        {
            let disk = Fat::new();
            let staged = made(&disk, &root, &old).unwrap();
            disk.fails.set(fails);
            let (why, back) = staged.commit().unwrap_err();
            assert!(back && why.contains("Input/output error"), "{fails}: {why}");
            assert_eq!(on_boot(&root), before, "{fails}");
        }
        // neither the second one nor the way back of the first
        let disk = Fat::new();
        let staged = made(&disk, &root, &old).unwrap();
        disk.fails.set("exchange");
        disk.spared.set(1);
        let (why, back) = staged.commit().unwrap_err();
        assert!(!back && why.contains("; and ") && why.contains("could not get its old file back"), "{why}");
        assert!(read(&root, MAIN).starts_with(b"MZ") && read(&root, LTS) == b"uki lts 6.12");
        let held: Vec<Vec<u8>> = on_boot(&root).into_iter().filter(|f| sh::base(&f.0).starts_with('.')).map(|f| f.1).collect();
        assert!(held.contains(&b"uki 6.19".to_vec()), "the old one is still there");
    }

    /// One of them can be what starts by itself.
    #[test]
    fn a_file_of_the_other_system_s_kernels_that_cannot_be_deleted_is_named() {
        let t = TempDir::new();
        let (root, old) = rolled(&t);
        let (disk, lts) = (Fat::new(), at(&root, LTS));
        let staged = made(&disk, &root, &old).unwrap();
        fs::remove_file(&lts).unwrap();
        fs::create_dir(&lts).unwrap();
        assert_eq!(staged.commit(), Ok(vec![lts]));
        assert!(!sh::exists(&at(&root, "/boot/vmlinuz-linux-cachyos-lts")), "the others go");
    }

    /// Its images have the name that it gave itself in its time.
    #[test]
    fn the_images_of_a_system_with_another_id_go_too() {
        let t = TempDir::new();
        let (root, old) = rolled(&t);
        put(&old, "/etc/os-release", b"ID=elder\n");
        fs::remove_dir_all(at(&old, "/etc/mkinitcpio.d")).unwrap(); // (that names the images in so many words)
        let its = ["linux-cachyos", "linux-cachyos-lts"].map(|base| at(&root, &boot::main_uki("elder", base)));
        its.iter().for_each(|image| fs::write(image, "uki").unwrap());
        let gone = gone(&root, &[old], &off(&root, "/none").unwrap());
        assert!(its.iter().all(|image| gone.contains(image)), "{gone:?}");
        assert!(!gone.contains(&at(&root, LTS)), "not that system's: {gone:?}");
    }

    #[test]
    fn what_an_earlier_run_cut_short_left_is_removed_first_and_takes_no_room() {
        let t = TempDir::new();
        let (root, old) = rolled(&t);
        preset(&root, "linux-cachyos", "default_uki=/boot/EFI/Linux/Mine.EFI");
        preset(&old, "linux-cachyos", "default_uki=/boot/EFI/Linux/The-other-one-s.efi");
        // another system's and another program's stay, and what may be somebody's
        let theirs = [
            "/boot/EFI/Linux/.arch-linux.efi.0123abcd",
            "/boot/EFI/Linux/.labyrinth-linux-cachyos.efi.Xy12Zq",
            "/boot/.vmlinuz-linux-cachyos.0123abc",
            "/boot/EFI/Linux/arch-linux-new.efi",
        ];
        for f in theirs {
            put(&root, f, b"");
        }
        let (plan, held) = (off(&root, "/none").unwrap(), boot::tree_bytes(&at(&root, "/boot")));
        for f in [
            "EFI/Linux/.labyrinth-linux-cachyos.efi.0123abcd",
            "EFI/Linux/.labyrinth-linux-zen.efi.89abcdef",
            "EFI/Linux/.mine.efi.01234567",
            "EFI/Linux/.the-other-one-s.efi.76543210",
            ".vmlinuz-linux-cachyos.fedcba98",
        ] {
            put(&root, &format!("/boot/{f}"), &[0; 1_100_000]);
        }
        for f in ["EFI/Linux/labyrinth-linux-zen.efi", "vmlinuz-linux-zen", "EFI/Linux/FILL0001.TMP", "FILL0000.TMP"] {
            put(&root, &format!("/boot/{f}"), b"");
        }
        let free = |d: &str| Some((held + plan.need).saturating_sub(boot::tree_bytes(d)));
        let disk = Fat::new();
        let sound = fat::sound(&disk, &root, boot::BOOT).unwrap();
        // (the disk has their names)
        disk.has(&[at(&root, UKIS), at(&root, boot::BOOT)]);
        stage(sound, &root, std::slice::from_ref(&old), &plan, (&t.p("work"), &sign), &free, &|| false).unwrap().commit().unwrap();
        let odd: Vec<String> = names(&root)
            .into_iter()
            .filter(|f| f.contains("/.") || f.starts_with('.') || f.contains("zen") || f.contains("FILL"))
            .collect();
        let mut stays: Vec<&str> = theirs[..3].iter().map(|f| &f["/boot/".len()..]).collect();
        stays.sort();
        assert_eq!(odd, stays);
        assert!(theirs.iter().all(|f| sh::exists(&at(&root, f))));
        assert_eq!(disk.twice.take(), Vec::<String>::new());
    }

    /// The two systems change places after `stage`, and then it is too late to find out that /boot takes nothing.
    #[test]
    fn all_is_on_the_disk_when_it_is_said_to_be_made() {
        let t = TempDir::new();
        let (root, old) = rolled(&t);
        let plan = off(&root, "/none").unwrap();
        let sign: (&str, boot::Signer) = (&t.p("work"), &sign);
        let of = |disk: &Fat| {
            let sound = fat::sound(disk, &root, boot::BOOT).unwrap();
            stage(sound, &root, std::slice::from_ref(&old), &plan, sign, &plenty, &|| false).map(|staged| (disk.said(), staged.discard()).0)
        };
        let said = of(&Fat::new()).unwrap();
        assert!(said.ends_with("read back, settle"), "{said}");
        let (disk, before) = (Fat::new(), names(&root));
        disk.fails.set("settle");
        disk.spared.set(said.matches("settle").count() - 1);
        assert!(of(&disk).unwrap_err().starts_with("/boot cannot be written to"));
        assert_eq!(names(&root), before);
    }

    /// What only the system set aside has a kernel for loses its name on the disk first (`Sound::retire`), also when one of them is gone
    /// already.
    #[test]
    fn the_other_system_s_images_leave_the_menu_and_then_the_disk() {
        for missing in [false, true] {
            let t = TempDir::new();
            let (root, old) = rolled(&t);
            // (two versions, and pacman's database does not say which one is installed)
            boot::test_system(&old, "labyrinth", &[("linux-cachyos-lts", "6.12.8-1-lts")]);
            let disk = Fat::new();
            let staged = made(&disk, &root, &old).unwrap();
            assert_eq!(staged.gone, [at(&root, LTS), at(&root, "/boot/vmlinuz-linux-cachyos-lts")]);
            if missing {
                fs::remove_file(at(&root, LTS)).unwrap();
            }
            disk.said();
            staged.commit().unwrap();
            assert!(disk.said().ends_with("exchange vmlinuz-linux-cachyos, settle, settle, settle, settle"), "{missing}");
            assert!(!names(&root).iter().any(|f| f.contains("lts")), "{missing}");
        }
    }

    #[test]
    fn a_name_is_off_the_disk_before_it_is_made_again() {
        let t = TempDir::new();
        let (root, old) = rolled(&t);
        let (disk, folder) = (Fat::new(), at(&root, "/boot/EFI/Linux"));
        // a run that was cut short left both, and the first one's place is the first free one once they are gone
        let main = format!("{folder}/labyrinth-linux-cachyos.efi");
        fs::remove_file(&main).unwrap();
        disk.makes(&folder, &[".labyrinth-linux-cachyos.efi.0123abcd", "labyrinth-linux-cachyos.efi"]);
        fs::write(&main, "").unwrap();
        disk.settle(&folder).unwrap();
        let plan = off(&root, "/none").unwrap();
        let sound = fat::sound(&disk, &root, boot::BOOT).unwrap();
        stage(sound, &root, std::slice::from_ref(&old), &plan, (&t.p("work"), &sign), &plenty, &|| false).unwrap().commit().unwrap();
        assert!(sh::non_empty(&main));
        assert_eq!(disk.twice.take(), Vec::<String>::new());
    }

    #[test]
    fn the_boot_partition_as_fstab_names_it() {
        let fstab = "UUID=1 / btrfs subvol=@,compress=zstd 0 0\nUUID=2 /home btrfs subvol=@home 0 0\n\
                     UUID=AB12-CD34 /boot/ vfat umask=0077,ro 0 2\n# UUID=9 /boot vfat umask=0077 0 2\n\
                     PARTUUID=5 /efi vfat umask=0077,noauto 0 2\n/swap/swapfile none swap defaults 0 0\nUUID=3 /boot/x auto\n\
                     UUID=EF56-7890 /boot vfat umask=0077 0 2\n";
        let m = boot_mount(fstab).unwrap();
        assert_eq!(m, ["UUID=AB12-CD34", "vfat", "umask=0077,rw"].map(str::to_string), "the EFI partition at /efi is not needed");
        let opened = fstab.replace("UUID=1 ", "/dev/mapper/labyrinth-root ").replace("UUID=2 ", "/dev/mapper/labyrinth-root ");
        assert_eq!(boot_mount(&opened).unwrap(), m, "an encrypted system's (LAB-186)");
        assert_eq!(mount_argv(&m, "/run/r/boot"), ["mount", "-t", "vfat", "-o", "umask=0077,rw", "--", "UUID=AB12-CD34", "/run/r/boot"]);
        let auto = boot_mount("LABEL=BOOT /boot auto\n").unwrap();
        assert_eq!(mount_argv(&auto, "/b"), ["mount", "-o", "defaults,rw", "--", "LABEL=BOOT", "/b"]);
        // a device that looks like an option stays a device
        let odd = boot_mount("-V /boot vfat umask=0077 0 2\n").unwrap();
        assert_eq!(mount_argv(&odd, "/b"), ["mount", "-t", "vfat", "-o", "umask=0077,rw", "--", "-V", "/b"]);
        assert_eq!(boot_mount("UUID=1 / btrfs subvol=@ 0 0\nPARTUUID=5 /efi vfat umask=0077 0 2\n"), None);
    }
}
