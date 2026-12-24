//! The boot files a rollback and its undo change on a system that starts through systemd-boot (src/boot.rs). They are on
//! /boot, outside the subvolumes, so putting another @ in place does not bring back the kernel its modules belong to. The
//! system that starts next gets, for each kernel it holds, its unified kernel image (UKI) /boot/EFI/Linux/<id>-<kernel>.efi and
//! the kernel's copy /boot/vmlinuz-<kernel>, where that is the one its preset reads the kernel's version from (`boot::Preset`: a
//! copy of another kernel over these modules makes every later `mkinitcpio -P` fail; one on the root is in the system itself).
//! The UKIs of its ID and the kernel copies that were there, also those of kernels it does not hold, go into
//! /boot/rollback/<the subvolume set aside>/, so that an undo puts them back; the keeper removes that folder once the subvolume
//! is gone.
//!
//! In three steps: `plan` says what goes where; `stage` checks that /boot has room and makes every new file beside its place,
//! a UKI signed when a signer is given (and then never unsigned), while nothing a start reads changes; `Staged::commit` does
//! the renames and flushes /boot to the disk, and when one of these fails it undoes the renames done, last first. Until a
//! commit has gone through, /boot is as it was, apart from the temporary files of an earlier run that was cut short, which
//! `stage` removes first.

use crate::boot::{self, at};
use crate::sh;
use crate::update_end;
use std::fs;
use std::io;
use std::os::unix::fs::OpenOptionsExt;

/// Where a kernel's UKI comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// built from the system's own files: its kernel, start-up image, os-release and command line, and its stub (`stub_for`)
    Build,
    /// the one it had, put back from its folder in /boot/rollback (an undo): only one built for the kernel it holds now, and
    /// never an unsigned one where the system signs them
    Back,
    /// it has none, and so no entry in the menu: the system could not start with it (why), and another kernel starts by itself
    Without(String),
}

/// What a rollback or an undo does with the boot files.
#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    /// The kernels of the system that starts next, (package base, version), each with where its UKI comes from.
    pub kernels: Vec<(String, String, Source)>,
    /// What goes into the folder of the system set aside, as paths under /boot: every UKI of the system's ID in
    /// /boot/EFI/Linux and every kernel copy in /boot, the replaced ones and those of kernels it does not hold.
    pub aside: Vec<String>,
    /// The stub of the UKIs that are built (`stub_for`).
    stub: String,
}

/// The stub of the system at ROOT, or that of the system this runs on, at RUNNING, when it has none: a snapshot from before
/// labyrinth-boot-stub was installed, the one before that very update among them.
fn stub_for(root: &str, running: &str) -> String {
    let own = at(root, boot::STUB);
    if sh::exists(&own) {
        own
    } else {
        at(running, boot::STUB)
    }
}

/// The folder in /boot/rollback of the subvolume NAME, on the system at ROOT.
pub fn folder(root: &str, name: &str) -> String {
    at(root, &format!("{}/{name}", boot::ROLLBACK))
}

/// The plain files in DIR whose names pass TEST, by name.
fn files_named(dir: &str, test: impl Fn(&str) -> bool) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| test(n))
        .collect();
    out.sort();
    out
}

/// The same without temporary ones (starting with a dot).
fn files(dir: &str, test: impl Fn(&str) -> bool) -> Vec<String> {
    files_named(dir, |n| !n.starts_with('.') && test(n))
}

/// The plan for the system at ROOT that starts next (its ID, its KERNELS as `boot::kernels` gives them), with its boot
/// partition at ROOT/boot. BACK: the name of its own folder in /boot/rollback, when an undo puts it back; a UKI there comes
/// back when it was built for the kernel the system holds now (its .uname section; an update while it was set aside changed
/// the kernel), and, where the system's UKIs are SIGNED, when it is signed (an earlier failed signing can leave it unsigned,
/// and the partition is not encrypted, so it may have been changed there). Any other is built, and signed, instead. A second kernel
/// whose start-up image is no good does not stop a rollback: it gets its copy, by which mkinitcpio can make its images again.
pub fn plan(root: &str, id: &str, kernels: &[(String, String)], back: Option<&str>, signed: bool) -> Plan {
    let ukis = files(&at(root, "/boot/EFI/Linux"), |n| n.starts_with(&format!("{id}-")) && n.ends_with(".efi"));
    let mut aside: Vec<String> = ukis.into_iter().map(|n| format!("EFI/Linux/{n}")).collect();
    aside.extend(files(&at(root, boot::BOOT), |n| n.strip_prefix("vmlinuz-").is_some_and(crate::install_cleanup::pkgbase_ok)));
    let kept = back.map(|b| (folder(root, b), files(&folder(root, b), |_| true)));
    let stub = stub_for(root, "");
    let first = update_end::by_itself(root, &kernels.iter().map(|k| k.0.as_str()).collect::<Vec<_>>());
    let fault = |base: &str| {
        let uki = boot::Uki::with_stub(&stub, root, base, &boot::cmdline(root).ok()?).and_then(|uki| uki.starts(root));
        uki.err().filter(|_| first.is_some_and(|first| first != base))
    };
    let kernels = kernels
        .iter()
        .map(|(base, ver)| {
            let uki = sh::base(&boot::main_uki(id, base)).to_string();
            let back = kept.as_ref().is_some_and(|(dir, names)| {
                let file = format!("{dir}/{uki}");
                names.contains(&uki)
                    && boot::pe::section(&file, ".uname").is_ok_and(|u| String::from_utf8_lossy(&u).trim_end_matches(['\0', '\n']) == ver)
                    && (!signed || boot::pe::signed_file(&file))
            });
            // (not with the folder where that system is mounted now)
            let words = |why: String| why.replace(root, "").trim_start_matches(&format!("{base}: ")).to_string();
            let source = if back { Source::Back } else { fault(base).map_or(Source::Build, |why| Source::Without(words(why))) };
            (base.clone(), ver.clone(), source)
        })
        .collect();
    Plan { kernels, aside, stub }
}

/// The plan in words, kernel by kernel: where its UKI came from (built and SIGNED or not, or put back), or why it has none.
pub fn described(plan: &Plan, signed: bool) -> String {
    let how = |s: &Source| match s {
        Source::Back => "put back".into(),
        Source::Build if signed => "built and signed".into(),
        Source::Build => "built".into(),
        Source::Without(why) => format!("not in the start menu: {why}"),
    };
    plan.kernels.iter().map(|(base, ver, s)| format!("{base} {ver} ({})", how(s))).collect::<Vec<_>>().join(", ")
}

/// The temporary files `boot::stage` makes for the boot files of a system with the ID that a run cut short (a power cut, a
/// kill) left in /boot/EFI/Linux and /boot (at ROOT) removed: never in the menu, they would only take room.
fn sweep(root: &str, id: &str) {
    let ours = |file: &str| {
        let uki = file.strip_prefix(&format!("{id}-")).and_then(|f| f.strip_suffix(".efi"));
        uki.or_else(|| file.strip_prefix("vmlinuz-")).is_some_and(crate::install_cleanup::pkgbase_ok)
    };
    for dir in [at(root, "/boot/EFI/Linux"), at(root, boot::BOOT)] {
        for name in files_named(&dir, |n| boot::staged_for(n).is_some_and(ours)) {
            let _ = fs::remove_file(format!("{dir}/{name}"));
        }
    }
}

/// SRC copied to OUT (a new file), flushed to the disk.
fn copy_synced(src: &str, out: &str) -> Result<(), String> {
    let mut from = fs::File::open(src).map_err(|e| format!("{src}: {e}"))?;
    let mut to = fs::OpenOptions::new().write(true).create_new(true).mode(0o644).open(out).map_err(|e| format!("{out}: {e}"))?;
    io::copy(&mut from, &mut to).and_then(|_| to.sync_all()).map_err(|e| format!("{out}: {e}"))
}

/// The new boot files made beside their places, and the renames that put everything where it goes.
#[derive(Debug)]
pub struct Staged {
    /// /boot as mounted
    boot: String,
    /// (from, to), in order: what goes aside, what comes back, what was made
    moves: Vec<(String, String)>,
    /// the files made
    made: Vec<String>,
    /// the folder of the system set aside
    aside: String,
    /// the folder of the system that starts next, removed once its files are back
    back: Option<String>,
}

/// The new boot files of PLAN made for the system at ROOT (with its boot partition at ROOT/boot), its UKIs signed by SIGN when
/// given, in the folder named with it. ASIDE names the subvolume set aside, BACK the folder `plan` was given. An image that this
/// system would not start with (`Uki::starts`) ends it. First the temporary files an earlier run left go (`sweep`), then it checks
/// that /boot (FREE: the bytes free there) has room for all of them at once and, after them, for one more of the system's UKIs and
/// a fifth, as the keeper keeps it (`boot::reserve`), so that the next kernel update still fits. STOP is asked before each file is
/// made: when it says yes (a Ctrl+C, a closed terminal), no more are made. Err: why not; nothing is left behind, and nothing a
/// start reads has changed either way.
pub fn stage(
    root: &str,
    plan: &Plan,
    aside: &str,
    back: Option<&str>,
    sign: Option<(&str, boot::Signer)>,
    free: &dyn Fn(&str) -> Option<u64>,
    stop: &dyn Fn() -> bool,
) -> Result<Staged, String> {
    let line = boot::cmdline(root).map_err(|e| format!("{}: {e}", at(root, boot::CMDLINE)))?;
    let id = boot::os_id(root).map_err(|e| format!("{}: {e}", at(root, "/etc/os-release")))?;
    let mut built = vec![];
    for (base, _, source) in &plan.kernels {
        if *source == Source::Build {
            let uki = boot::Uki::with_stub(&plan.stub, root, base, &line)?;
            uki.starts(root).map_err(|e| format!("{base}: {e}"))?;
            built.push((base.as_str(), uki.size()?, uki));
        }
    }
    // each kernel that gets its copy in /boot, with that
    let ours = |base: &str| boot::Preset::of(root, &id, base).copy.filter(|c| *c == boot::kernel_copy(base));
    let copy = |(base, ver, _): &(String, String, Source)| Some((at(root, &boot::kernel(ver)), at(root, &ours(base)?)));
    let copies: Vec<(String, String)> = plan.kernels.iter().filter_map(copy).collect();
    sweep(root, &id);
    let mut need: u64 = built.iter().map(|b| b.1).sum::<u64>() + boot::reserve(root, &id, built.iter().map(|b| b.1).max().unwrap_or(0));
    for (kernel, _) in &copies {
        need += fs::metadata(kernel).map_err(|e| format!("{kernel}: {e}"))?.len();
    }
    let boot_dir = at(root, boot::BOOT);
    match free(&boot_dir) {
        Some(f) if f >= need => {}
        f => return Err(boot::no_room(root, f, need)),
    }
    let mut st = Staged { boot: boot_dir, moves: vec![], made: vec![], aside: folder(root, aside), back: back.map(|b| folder(root, b)) };
    let go_on = || if stop() { Err(STOPPED.to_string()) } else { Ok(()) };
    let made = (|| {
        // a folder of that name is one whose subvolume is gone (the rollback names a kept system by a name no subvolume has):
        // the keeper would remove it
        sh::rm_rf(&st.aside).and_then(|()| sh::mkdir_p(&st.aside)).map_err(|e| format!("{}: {e}", st.aside))?;
        sh::mkdir_p(&at(root, "/boot/EFI/Linux")).map_err(|e| format!("{}: {e}", at(root, "/boot/EFI/Linux")))?;
        for p in &plan.aside {
            st.moves.push((format!("{}/{p}", st.boot), format!("{}/{}", st.aside, sh::base(p))));
        }
        for (base, _, source) in &plan.kernels {
            let dest = at(root, &boot::main_uki(&id, base));
            if let (Source::Back, Some(back)) = (source, &st.back) {
                st.moves.push((format!("{back}/{}", sh::base(&dest)), dest));
            }
        }
        for (base, _, uki) in &built {
            go_on()?;
            let dest = at(root, &boot::main_uki(&id, base));
            let made = boot::stage(&dest, &|out| match sign {
                Some((work, sign)) => copy_synced(&uki.signed(work, sign)?, out),
                None => uki.write(out),
            })?;
            st.made.push(made.clone());
            st.moves.push((made, dest));
        }
        for (kernel, dest) in &copies {
            go_on()?;
            let made = boot::stage(dest, &|out| copy_synced(kernel, out))?;
            st.made.push(made.clone());
            st.moves.push((made, dest.clone()));
        }
        Ok::<(), String>(())
    })();
    if let Some((work, _)) = sign {
        let _ = fs::remove_dir_all(work);
    }
    match made {
        Ok(()) => Ok(st),
        Err(e) => {
            st.discard();
            Err(e)
        }
    }
}

/// What `stage` says when STOP said yes.
pub const STOPPED: &str = "stopped before its boot files were all made";

/// What renames a file that is not there yet (`sh::rename_new`; a stand-in in the tests).
pub type Rename<'a> = &'a dyn Fn(&str, &str) -> io::Result<()>;

/// What puts everything written to the file system that holds a path on the disk (`boot::sync_fs`; a stand-in in the tests).
pub type Flush<'a> = &'a dyn Fn(&str) -> io::Result<()>;

impl Staged {
    /// The renames (by RENAME), in order, then /boot put on the disk (by FLUSH: the whole file system, since on FAT a renamed
    /// file is an empty one until it is flushed itself) and the folder of the system that starts next removed (what is left in
    /// it are its old kernel copies, written anew). When a rename or the flush fails, the renames done are undone, last first,
    /// what was made is removed and /boot is flushed: Err with why, and whether /boot is as it was again.
    pub fn commit(self, rename: Rename, flush: Flush) -> Result<(), (String, bool)> {
        let mut done = 0;
        let moved = self.moves.iter().try_for_each(|(from, to)| {
            rename(from, to).map_err(|e| format!("could not move {from} to {to}: {e}"))?;
            done += 1;
            Ok(())
        });
        if let Err(mut why) =
            moved.and_then(|()| flush(&self.boot).map_err(|e| format!("{} could not be written to the disk: {e}", self.boot)))
        {
            let mut undone = true;
            for (from, to) in self.moves[..done].iter().rev() {
                if let Err(e) = rename(to, from) {
                    why += &format!("; and {to} could not go back to {from}: {e}");
                    undone = false;
                }
            }
            self.discard();
            let _ = flush(&self.boot);
            return Err((why, undone));
        }
        if let Some(back) = &self.back {
            let _ = sh::rm_rf(back);
        }
        Ok(())
    }

    /// What was made removed, and the folder of the system set aside when nothing is in it, and /boot/rollback then too.
    pub fn discard(&self) {
        for f in &self.made {
            let _ = fs::remove_file(f);
        }
        if let (Ok(()), Some(rollback)) = (fs::remove_dir(&self.aside), std::path::Path::new(&self.aside).parent()) {
            let _ = fs::remove_dir(rollback);
        }
    }
}

/// The boot partition in an fstab (its /boot line, the last), as `mount` takes it to mount it under another root: [device as
/// fstab names it, type, options], the options writable. Only /boot: everything a rollback writes is there (the EFI partition
/// at /efi beside it holds systemd-boot's own files, which no rollback changes).
pub fn boot_mount(fstab: &str) -> Option<[String; 3]> {
    boot::fstab_fields(fstab).filter(|f| f.len() >= 3 && f[1].trim_end_matches('/') == boot::BOOT).last().map(|f| {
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

    /// Every file under DIR, as paths from it.
    fn tree(dir: &str) -> Vec<String> {
        fn walk(base: &Path, p: &Path, out: &mut Vec<String>) {
            for e in fs::read_dir(p).into_iter().flatten().flatten() {
                if e.file_type().unwrap().is_dir() {
                    walk(base, &e.path(), out);
                } else {
                    out.push(e.path().strip_prefix(base).unwrap().to_string_lossy().into_owned());
                }
            }
        }
        let mut out = vec![];
        walk(Path::new(dir), Path::new(dir), &mut out);
        out.sort();
        out
    }

    const LINE: &str = "quiet root=UUID=1 rootflags=subvol=@ rw\n";

    /// The system that starts next, a copy of a snapshot with the main kernel only, and /boot as the system before it left it:
    /// two kernels, their UKIs and copies, another system's UKI and the menu's files.
    fn rolled(t: &TempDir) -> String {
        let root = t.p("root");
        boot::test_system(&root, "labyrinth", &[("linux-cachyos", "6.18.1-2-cachyos")]);
        put(&root, boot::CMDLINE, LINE.as_bytes());
        put(&root, "/etc/cmdline.d/labyrinth-usb.conf", b"usbcore.autosuspend=-1\n");
        for (f, text) in [
            ("EFI/Linux/labyrinth-linux-cachyos.efi", "uki 6.19"),
            ("EFI/Linux/labyrinth-linux-cachyos-lts.efi", "uki lts 6.12"),
            ("EFI/Linux/arch-linux.efi", "another system's"),
            ("vmlinuz-linux-cachyos", "kernel 6.19"),
            ("vmlinuz-linux-cachyos-lts", "kernel lts 6.12"),
            ("loader/loader.conf", "timeout 2\n"),
            ("snapshots/3-linux-cachyos.efi", "snapshot 3"),
            ("memtest86+/memtest86x64.efi", "memtest"),
        ] {
            put(&root, &format!("/boot/{f}"), text.as_bytes());
        }
        root
    }

    fn plenty(_: &str) -> Option<u64> {
        Some(u64::MAX)
    }

    fn never() -> bool {
        false
    }

    const RENAME: Rename = &sh::rename_new;
    const FLUSH: Flush = &|_| Ok(());

    /// The UKI the system at ROOT has for kernel BASE, as `Uki` builds it, written at REL (under ROOT).
    fn uki_at(root: &str, base: &str, rel: &str) -> Vec<u8> {
        let p = at(root, rel);
        fs::create_dir_all(Path::new(&p).parent().unwrap()).unwrap();
        let _ = fs::remove_file(&p);
        boot::Uki::of(root, base, LINE.trim_end()).unwrap().write(&p).unwrap();
        fs::read(p).unwrap()
    }

    #[test]
    fn a_rollback_s_plan_replaces_the_ukis_and_kernel_copies_and_sets_aside_those_of_kernels_it_lacks() {
        let t = TempDir::new();
        let root = rolled(&t);
        let kernels = boot::kernels(&root);
        let p = plan(&root, "labyrinth", &kernels, None, true);
        assert_eq!(p.kernels, [("linux-cachyos".to_string(), "6.18.1-2-cachyos".to_string(), Source::Build)]);
        assert_eq!(
            p.aside,
            [
                "EFI/Linux/labyrinth-linux-cachyos-lts.efi",
                "EFI/Linux/labyrinth-linux-cachyos.efi",
                "vmlinuz-linux-cachyos",
                "vmlinuz-linux-cachyos-lts"
            ],
            "another system's UKI, the menu's files and the snapshots' stay"
        );
        assert_eq!(described(&p, true), "linux-cachyos 6.18.1-2-cachyos (built and signed)");
        // an undo: the UKIs in its folder come back, the others are built; every kernel copy is written anew
        uki_at(&root, "linux-cachyos", "/boot/rollback/@broken-1/labyrinth-linux-cachyos.efi");
        put(&root, "/boot/rollback/@broken-1/vmlinuz-linux-cachyos", b"its copy");
        boot::test_system(&root, "labyrinth", &[("linux-cachyos-lts", "6.12.9-1-lts")]);
        let p = plan(&root, "labyrinth", &boot::kernels(&root), Some("@broken-1"), false);
        assert_eq!(
            p.kernels,
            [
                ("linux-cachyos".to_string(), "6.18.1-2-cachyos".to_string(), Source::Back),
                ("linux-cachyos-lts".to_string(), "6.12.9-1-lts".to_string(), Source::Build)
            ]
        );
        assert_eq!(described(&p, false), "linux-cachyos 6.18.1-2-cachyos (put back), linux-cachyos-lts 6.12.9-1-lts (built)");
        // a temporary file of an earlier run is nobody's
        put(&root, "/boot/.vmlinuz-linux-cachyos.1a2b", b"half");
        put(&root, "/boot/EFI/Linux/.labyrinth-linux-cachyos.efi.3c4d", b"half");
        assert_eq!(plan(&root, "labyrinth", &[], None, false).aside.len(), 4);
    }

    /// A snapshot from before labyrinth-boot-stub was installed has no stub: its UKI is built with the running system's, so the
    /// update that brought the package can be undone too. One that has its own keeps it.
    #[test]
    fn a_snapshot_without_a_stub_takes_the_running_system_s() {
        let t = TempDir::new();
        let (root, running) = (rolled(&t), t.p("running"));
        put(&running, boot::STUB, &boot::pe::tests::stub());
        let own = at(&root, boot::STUB);
        assert_eq!((stub_for(&root, &running), plan(&root, "labyrinth", &[], None, false).stub), (own.clone(), own.clone()));
        fs::remove_file(&own).unwrap();
        let mut p = plan(&root, "labyrinth", &boot::kernels(&root), None, false);
        assert_eq!(p.stub, boot::STUB, "the program's own system is at /");
        p.stub = stub_for(&root, &running);
        assert_eq!(p.stub, at(&running, boot::STUB));
        let made = stage(&root, &p, "@broken-1", None, None, &plenty, &never).unwrap();
        made.commit(RENAME, FLUSH).unwrap();
        assert!(fs::read(at(&root, &boot::main_uki("labyrinth", "linux-cachyos"))).unwrap().starts_with(b"MZ"));
    }

    #[test]
    fn a_rollback_takes_the_installed_kernel_where_an_updated_one_s_folder_is_still_there() {
        // a snapshot from before the restart that finished an update, with Arch's kernel-modules-hook: by name the old
        // version comes last
        let t = TempDir::new();
        let root = rolled(&t);
        fs::remove_dir_all(at(&root, "/usr/lib/modules")).unwrap();
        boot::test_system(&root, "labyrinth", &[("linux-cachyos", "6.18.9-1-cachyos"), ("linux-cachyos", "6.18.10-1-cachyos")]);
        boot::test_installed(&root, "linux-cachyos", "6.18.10-1-cachyos");
        let p = plan(&root, "labyrinth", &boot::kernels(&root), None, false);
        assert_eq!(described(&p, false), "linux-cachyos 6.18.10-1-cachyos (built)");
        stage(&root, &p, "@broken-1", None, None, &plenty, &never).unwrap().commit(RENAME, FLUSH).unwrap();
        let uki = at(&root, "/boot/EFI/Linux/labyrinth-linux-cachyos.efi");
        assert_eq!(boot::pe::section(&uki, ".uname").unwrap(), b"6.18.10-1-cachyos");
        assert_eq!(read(&root, "/boot/vmlinuz-linux-cachyos"), b"kernel 6.18.10-1-cachyos");
    }

    /// A preset can have the kernel's copy on the root: that is in the system itself, and /boot gets none, nor room for it.
    #[test]
    fn a_kernel_s_copy_goes_to_boot_only_where_its_preset_has_it_there() {
        let version = "ALL_kver=6.18.1-2-cachyos\ndefault_uki=/boot/EFI/Linux/labyrinth-linux-cachyos.efi\n".to_string();
        for (preset, copies) in
            [(boot::preset_text("labyrinth", "linux-cachyos"), 1), (boot::test_later_preset("linux-cachyos"), 0), (version, 0)]
        {
            let t = TempDir::new();
            let root = rolled(&t);
            put(&root, "/etc/mkinitcpio.d/linux-cachyos.preset", preset.as_bytes());
            let p = plan(&root, "labyrinth", &boot::kernels(&root), None, false);
            let uki = boot::Uki::of(&root, "linux-cachyos", &boot::cmdline(&root).unwrap()).unwrap().size().unwrap();
            let need = uki + boot::reserve(&root, "labyrinth", uki) + copies * "kernel 6.18.1-2-cachyos".len() as u64;
            let room = |free: u64| stage(&root, &p, "@broken-1", None, None, &|_| Some(free), &never);
            assert!(room(need - 1).is_err(), "{preset}");
            room(need).unwrap().commit(RENAME, FLUSH).unwrap();
            let there = files(&at(&root, boot::BOOT), |n| n.starts_with("vmlinuz-"));
            assert_eq!(there.len() as u64, copies, "{there:?} with {preset}");
            assert!(read(&root, "/boot/EFI/Linux/labyrinth-linux-cachyos.efi").starts_with(b"MZ"), "{preset}");
        }
    }

    #[test]
    fn a_rollback_puts_the_new_system_s_boot_files_in_place_and_keeps_the_old_ones() {
        let t = TempDir::new();
        let root = rolled(&t);
        let p = plan(&root, "labyrinth", &boot::kernels(&root), None, true);
        let sign = |i: &str, o: &str| -> Result<(), String> {
            let mut b = fs::read(i).map_err(|e| e.to_string())?;
            boot::pe::tests::sign(&mut b);
            fs::write(o, b).map_err(|e| e.to_string())
        };
        let before = tree(&at(&root, "/boot"));
        // a folder of that name left from a system deleted since (its subvolume is gone): it goes first
        put(&root, "/boot/rollback/@broken-2026-12-17-101500/labyrinth-linux-cachyos.efi", b"a deleted system's");
        put(&root, "/boot/rollback/@broken-2026-12-17-101500/vmlinuz-linux-zen", b"a deleted system's");
        let staged = stage(&root, &p, "@broken-2026-12-17-101500", None, Some((&t.p("work"), &sign)), &plenty, &never).unwrap();
        // nothing a start reads has changed yet
        assert_eq!(read(&root, "/boot/EFI/Linux/labyrinth-linux-cachyos.efi"), b"uki 6.19");
        assert_eq!(
            tree(&at(&root, "/boot")).iter().filter(|f| !sh::base(f).starts_with('.')).collect::<Vec<_>>(),
            before.iter().collect::<Vec<_>>()
        );
        staged.commit(RENAME, FLUSH).unwrap();
        let uki = at(&root, "/boot/EFI/Linux/labyrinth-linux-cachyos.efi");
        assert_eq!(
            boot::uki_cmdline(&uki).unwrap(),
            boot::cmdline(&root).unwrap(),
            "the system's own merged line, as mkinitcpio writes it"
        );
        let b = fs::read(&uki).unwrap();
        assert!(boot::pe::signed(&b));
        assert_eq!(boot::pe::tests::section(&b, ".linux"), b"kernel 6.18.1-2-cachyos");
        assert_eq!(boot::pe::tests::section(&b, ".initrd"), boot::test_image("linux-cachyos", "6.18.1-2-cachyos"));
        // the kernel copy is the new system's kernel, whose modules are there
        assert_eq!(read(&root, "/boot/vmlinuz-linux-cachyos"), read(&root, "/usr/lib/modules/6.18.1-2-cachyos/vmlinuz"));
        let kept = "/boot/rollback/@broken-2026-12-17-101500";
        assert_eq!(read(&root, &format!("{kept}/labyrinth-linux-cachyos.efi")), b"uki 6.19");
        assert_eq!(read(&root, &format!("{kept}/vmlinuz-linux-cachyos")), b"kernel 6.19");
        assert_eq!(read(&root, &format!("{kept}/labyrinth-linux-cachyos-lts.efi")), b"uki lts 6.12");
        assert_eq!(read(&root, &format!("{kept}/vmlinuz-linux-cachyos-lts")), b"kernel lts 6.12");
        assert_eq!(
            tree(&at(&root, "/boot")),
            [
                "EFI/Linux/arch-linux.efi",
                "EFI/Linux/labyrinth-linux-cachyos.efi",
                "loader/loader.conf",
                "memtest86+/memtest86x64.efi",
                "rollback/@broken-2026-12-17-101500/labyrinth-linux-cachyos-lts.efi",
                "rollback/@broken-2026-12-17-101500/labyrinth-linux-cachyos.efi",
                "rollback/@broken-2026-12-17-101500/vmlinuz-linux-cachyos",
                "rollback/@broken-2026-12-17-101500/vmlinuz-linux-cachyos-lts",
                "snapshots/3-linux-cachyos.efi",
                "vmlinuz-linux-cachyos",
            ],
            "the kernel the new system lacks has neither a UKI nor a copy, and no temporary file is left"
        );
        // its undo: the old system's UKIs back from its folder, its kernel copies written from it, the rolled-back ones aside
        // (the old system has no keys: its images were never signed)
        let old = t.p("old");
        boot::test_system(&old, "labyrinth", &[("linux-cachyos", "6.19.0-1-cachyos"), ("linux-cachyos-lts", "6.12.9-1-lts")]);
        put(&old, boot::CMDLINE, LINE.as_bytes());
        fs::rename(at(&root, "/boot"), at(&old, "/boot")).unwrap();
        // the images the folder kept, as mkinitcpio built them for the old system's kernels
        let kept = "/boot/rollback/@broken-2026-12-17-101500";
        let main = uki_at(&old, "linux-cachyos", &format!("{kept}/labyrinth-linux-cachyos.efi"));
        let lts = uki_at(&old, "linux-cachyos-lts", &format!("{kept}/labyrinth-linux-cachyos-lts.efi"));
        let p = plan(&old, "labyrinth", &boot::kernels(&old), Some("@broken-2026-12-17-101500"), false);
        assert!(p.kernels.iter().all(|k| k.2 == Source::Back));
        stage(&old, &p, "@rolled-back-2026-12-17-110000", Some("@broken-2026-12-17-101500"), None, &plenty, &never)
            .unwrap()
            .commit(RENAME, FLUSH)
            .unwrap();
        assert_eq!(read(&old, "/boot/EFI/Linux/labyrinth-linux-cachyos.efi"), main);
        assert_eq!(read(&old, "/boot/EFI/Linux/labyrinth-linux-cachyos-lts.efi"), lts);
        assert_eq!(read(&old, "/boot/vmlinuz-linux-cachyos"), b"kernel 6.19.0-1-cachyos", "from the system, not the folder");
        assert_eq!(read(&old, "/boot/vmlinuz-linux-cachyos-lts"), b"kernel 6.12.9-1-lts");
        assert_eq!(
            tree(&at(&old, boot::ROLLBACK)),
            ["@rolled-back-2026-12-17-110000/labyrinth-linux-cachyos.efi", "@rolled-back-2026-12-17-110000/vmlinuz-linux-cachyos"],
            "its own folder is gone; the rolled-back system's files are kept"
        );
        assert!(boot::pe::signed(&read(&old, "/boot/rollback/@rolled-back-2026-12-17-110000/labyrinth-linux-cachyos.efi")));
    }

    #[test]
    fn a_failed_signing_or_too_little_room_leaves_boot_as_it_was() {
        let t = TempDir::new();
        let root = rolled(&t);
        let before: Vec<(String, Vec<u8>)> =
            tree(&at(&root, "/boot")).into_iter().map(|f| (f.clone(), read(&root, &format!("/boot/{f}")))).collect();
        let same =
            || tree(&at(&root, "/boot")).into_iter().map(|f| (f.clone(), read(&root, &format!("/boot/{f}")))).collect::<Vec<_>>() == before;
        let p = plan(&root, "labyrinth", &boot::kernels(&root), None, true);
        let refuse = |_: &str, _: &str| -> Result<(), String> { Err("sbctl sign failed (exit code 1): no keys".into()) };
        assert_eq!(
            stage(&root, &p, "@broken-1", None, Some((&t.p("work"), &refuse)), &plenty, &never).unwrap_err(),
            "sbctl sign failed (exit code 1): no keys"
        );
        assert!(same(), "never an unsigned UKI, and nothing left behind");
        assert!(!Path::new(&at(&root, boot::ROLLBACK)).exists() && !sh::exists(&t.p("work")), "not even an empty folder");
        // the room: every new file at once, and after them one more of the system's UKIs (the largest), as the keeper keeps it
        let uki = boot::Uki::of(&root, "linux-cachyos", &boot::cmdline(&root).unwrap()).unwrap().size().unwrap();
        let kernel = "kernel 6.18.1-2-cachyos".len() as u64;
        let sign = |i: &str, o: &str| -> Result<(), String> {
            assert!(!i.starts_with(&at(&root, "/boot")) && !o.starts_with(&at(&root, "/boot")), "{i} {o}");
            let mut b = fs::read(i).map_err(|e| e.to_string())?;
            boot::pe::tests::sign(&mut b);
            fs::write(o, b).map_err(|e| e.to_string())
        };
        // (a fifth more, since the next one can be larger)
        let short = move |_: &str| Some(2 * uki + uki / 5 + kernel - 1);
        let work = t.p("work");
        for signer in [Some((work.as_str(), &sign as boot::Signer)), None] {
            let e = stage(&root, &p, "@broken-1", None, signer, &short, &never).unwrap_err();
            assert!(e.starts_with("/boot has 0 MB free, 1 MB are needed"), "{e}");
            assert!(same());
        }
        put(&root, "/boot/rollback/@broken-0/labyrinth-linux-cachyos.efi", &[0; 1_200_000]);
        let e = stage(&root, &p, "@broken-1", None, Some((&work, &sign)), &short, &never).unwrap_err();
        assert!(e.ends_with("; 2 MB of it are in /boot/rollback, the boot files of earlier systems a rollback kept, which go once those systems are deleted"), "{e}");
        fs::remove_dir_all(at(&root, boot::ROLLBACK)).unwrap();
        let exact = move |_: &str| Some(2 * uki + uki / 5 + kernel);
        for signer in [Some((work.as_str(), &sign as boot::Signer)), None] {
            stage(&root, &p, "@broken-1", None, signer, &exact, &never).unwrap().discard();
            assert!(same() && !sh::exists(&work), "discarded: nothing left behind");
        }
        // an image of the system's larger than the new one is the room kept
        put(&root, "/boot/EFI/Linux/labyrinth-linux-cachyos-lts.efi", &vec![0; uki as usize + 10]);
        assert!(stage(&root, &p, "@broken-1", None, None, &exact, &never).is_err());
        stage(&root, &p, "@broken-1", None, None, &move |_: &str| Some(2 * uki + uki / 5 + kernel + 12), &never).unwrap().discard();
        put(&root, "/boot/EFI/Linux/labyrinth-linux-cachyos-lts.efi", b"uki lts 6.12");
        // a rename that fails in the commit (something in the way in the folder): those done are undone, last first
        let staged = stage(&root, &p, "@broken-1", None, None, &plenty, &never).unwrap();
        put(&root, "/boot/rollback/@broken-1/vmlinuz-linux-cachyos-lts", b"in the way");
        let (why, undone) = staged.commit(RENAME, FLUSH).unwrap_err();
        assert!(
            why.starts_with("could not move ")
                && why.ends_with("/boot/rollback/@broken-1/vmlinuz-linux-cachyos-lts: File exists (os error 17)"),
            "{why}"
        );
        assert!(undone);
        assert_eq!(tree(&at(&root, boot::ROLLBACK)), ["@broken-1/vmlinuz-linux-cachyos-lts"]);
        fs::remove_dir_all(at(&root, boot::ROLLBACK)).unwrap();
        assert!(same(), "{:?}", tree(&at(&root, "/boot")));
        // every rename went, and the partition cannot be written: undone too, the first time /boot is flushed only after all of
        // them, the second time after they are undone
        let staged = stage(&root, &p, "@broken-1", None, None, &plenty, &never).unwrap();
        let seen = std::cell::RefCell::new(vec![]);
        let flush = |p: &str| {
            assert_eq!(p, at(&root, "/boot"));
            seen.borrow_mut().push(same());
            Err(io::Error::from_raw_os_error(libc::EIO))
        };
        let (why, undone) = staged.commit(RENAME, &flush).unwrap_err();
        assert!(why.ends_with("/boot could not be written to the disk: Input/output error (os error 5)") && undone, "{why}");
        assert_eq!(*seen.borrow(), [false, true]);
        assert!(same(), "{:?}", tree(&at(&root, "/boot")));
    }

    #[test]
    fn a_system_that_could_not_start_does_not_become_the_next_one() {
        let t = TempDir::new();
        let root = rolled(&t);
        let (before, work) = (tree(&at(&root, "/boot")), t.p("work"));
        let sign = |_: &str, _: &str| -> Result<(), String> { panic!("nothing is signed") };
        let why = || {
            let p = plan(&root, "labyrinth", &boot::kernels(&root), None, true);
            let why = stage(&root, &p, "@broken-1", None, Some((&work, &sign)), &plenty, &never).unwrap_err();
            assert_eq!((tree(&at(&root, "/boot")), sh::exists(&work)), (before.clone(), false));
            why
        };
        // by its own modules and its own file system, not by those of the system that runs
        put(&root, "/etc/fstab", b"UUID=1 / ext9 rw 0 1\n");
        put(&root, "/usr/lib/modules/6.18.1-2-cachyos/modules.dep", b"kernel/ext9.ko.zst:\n");
        assert_eq!(why(), "linux-cachyos: its start-up image lacks the modules of 6.18.1-2-cachyos, the module ext9");
        put(&root, &format!("{}/initramfs-linux-cachyos.img", boot::IMAGES), b"cut short");
        assert_eq!(why(), "linux-cachyos: its start-up image is not whole, or cannot be unpacked here");
    }

    #[test]
    fn a_second_kernel_that_could_not_start_has_no_entry_and_stops_nothing() {
        let t = TempDir::new();
        let root = rolled(&t);
        boot::test_system(&root, "labyrinth", &[("linux-cachyos-lts", "6.12.9-1-lts")]);
        let (conf, image) = ("/boot/loader/loader.conf", format!("{}/initramfs-linux-cachyos-lts.img", boot::IMAGES));
        put(&root, conf, b"default labyrinth-linux-cachyos.efi\n");
        let now = || plan(&root, "labyrinth", &boot::kernels(&root), None, false);
        let staged = |p: &Plan| stage(&root, p, "@broken-1", None, None, &plenty, &never);
        let one = "linux-cachyos 6.18.1-2-cachyos (built), linux-cachyos-lts 6.12.9-1-lts";
        assert_eq!(described(&now(), false), format!("{one} (built)"));
        put(&root, &image, b"cut short");
        let p = now();
        let why = "its start-up image is not whole, or cannot be unpacked here";
        assert_eq!(described(&p, false), format!("{one} (not in the start menu: {why})"));
        staged(&p).unwrap().commit(RENAME, FLUSH).unwrap();
        // not that of the system set aside either, whose modules it does not have; its copy is there, for the next image
        let lts = "/boot/EFI/Linux/labyrinth-linux-cachyos-lts.efi";
        assert_eq!((sh::exists(&at(&root, lts)), read(&root, "/boot/vmlinuz-linux-cachyos-lts")), (false, b"kernel 6.12.9-1-lts".to_vec()));
        fs::remove_file(at(&root, &image)).unwrap();
        assert_eq!(described(&now(), false), format!("{one} (not in the start menu: no start-up image at {image})"));
        // the one that starts by itself is another matter, and any is that where nobody knows which one it is
        for text in ["default labyrinth-linux-cachyos-lts.efi\n", "timeout 2\n"] {
            put(&root, conf, text.as_bytes());
            let why = staged(&now()).unwrap_err();
            assert!(why.starts_with("linux-cachyos-lts: no start-up image at "), "{why}");
        }
    }

    #[test]
    fn an_undo_builds_again_an_image_its_folder_holds_unsigned_where_the_system_signs_them() {
        let t = TempDir::new();
        let root = t.p("root");
        boot::test_system(&root, "labyrinth", &[("linux-cachyos", "6.19.0-1-cachyos"), ("linux-cachyos-lts", "6.12.9-1-lts")]);
        put(&root, boot::CMDLINE, LINE.as_bytes());
        let mut signed = uki_at(&root, "linux-cachyos", "/boot/rollback/@broken-1/labyrinth-linux-cachyos.efi");
        boot::pe::tests::sign(&mut signed);
        put(&root, "/boot/rollback/@broken-1/labyrinth-linux-cachyos.efi", &signed);
        // left unsigned by a signing that failed, or changed on the partition, which is not encrypted
        uki_at(&root, "linux-cachyos-lts", "/boot/rollback/@broken-1/labyrinth-linux-cachyos-lts.efi");
        let sources = |signs: bool| -> Vec<Source> {
            plan(&root, "labyrinth", &boot::kernels(&root), Some("@broken-1"), signs).kernels.into_iter().map(|k| k.2).collect()
        };
        assert_eq!(sources(true), [Source::Back, Source::Build]);
        assert_eq!(sources(false), [Source::Back, Source::Back], "a system without keys never signs");
        put(&root, "/boot/rollback/@broken-1/labyrinth-linux-cachyos.efi", b"not an EFI program");
        assert_eq!(sources(true), [Source::Build, Source::Build]);
    }

    #[test]
    fn an_undo_builds_again_an_image_of_a_kernel_the_system_no_longer_holds() {
        // the system set aside was updated before its undo (a newer kernel), so the image its folder holds is for the old one,
        // and its kernel copy is written from the new one: the image is built again, for the kernel it holds
        let t = TempDir::new();
        let root = t.p("root");
        boot::test_system(&root, "labyrinth", &[("linux-cachyos", "6.19.0-1-cachyos")]);
        put(&root, boot::CMDLINE, LINE.as_bytes());
        uki_at(&root, "linux-cachyos", "/boot/rollback/@broken-1/labyrinth-linux-cachyos.efi");
        let source = |root: &str| plan(root, "labyrinth", &boot::kernels(root), Some("@broken-1"), false).kernels[0].2.clone();
        assert_eq!(source(&root), Source::Back);
        fs::remove_dir_all(at(&root, "/usr/lib/modules/6.19.0-1-cachyos")).unwrap();
        boot::test_system(&root, "labyrinth", &[("linux-cachyos", "6.20.0-1-cachyos")]);
        assert_eq!(source(&root), Source::Build);
        let p = plan(&root, "labyrinth", &boot::kernels(&root), Some("@broken-1"), false);
        stage(&root, &p, "@rolled-back-1", Some("@broken-1"), None, &plenty, &never).unwrap().commit(RENAME, FLUSH).unwrap();
        let uki = at(&root, "/boot/EFI/Linux/labyrinth-linux-cachyos.efi");
        assert_eq!(boot::pe::section(&uki, ".uname").unwrap(), b"6.20.0-1-cachyos");
        assert_eq!(read(&root, "/boot/vmlinuz-linux-cachyos"), b"kernel 6.20.0-1-cachyos");
    }

    #[test]
    fn stopped_while_its_files_are_made_nothing_is_left() {
        let t = TempDir::new();
        let root = rolled(&t);
        let before = tree(&at(&root, "/boot"));
        let p = plan(&root, "labyrinth", &boot::kernels(&root), None, false);
        // a Ctrl+C after the image is made, before its kernel copy
        let asked = std::cell::Cell::new(0);
        let stop = || {
            asked.set(asked.get() + 1);
            asked.get() > 1
        };
        assert_eq!(stage(&root, &p, "@broken-1", None, None, &plenty, &stop).unwrap_err(), STOPPED);
        assert_eq!(asked.get(), 2, "asked before each file");
        assert_eq!(tree(&at(&root, "/boot")), before, "what was made is gone again");
    }

    #[test]
    fn a_commit_that_cannot_undo_its_renames_says_so_and_leaves_them() {
        let t = TempDir::new();
        let root = rolled(&t);
        let p = plan(&root, "labyrinth", &boot::kernels(&root), None, false);
        let staged = stage(&root, &p, "@broken-1", None, None, &plenty, &never).unwrap();
        // the third move (the main kernel's copy aside) fails, and so does the way back of the second (its image aside)
        let rename = |from: &str, to: &str| -> io::Result<()> {
            let blocked = (from.ends_with("/boot/vmlinuz-linux-cachyos") && to.contains("/rollback/"))
                || (from.ends_with("/rollback/@broken-1/labyrinth-linux-cachyos.efi")
                    && to.ends_with("/EFI/Linux/labyrinth-linux-cachyos.efi"));
            if blocked {
                return Err(io::Error::from_raw_os_error(libc::EIO));
            }
            sh::rename_new(from, to)
        };
        let (why, undone) = staged.commit(&rename, FLUSH).unwrap_err();
        assert!(!undone, "{why}");
        assert!(why.contains("/boot/vmlinuz-linux-cachyos to ") && why.contains("; and ") && why.contains("could not go back"), "{why}");
        // the image that could not go back stays in the folder, the one whose way back was open is in its place again, and
        // nothing made is left
        assert_eq!(read(&root, "/boot/rollback/@broken-1/labyrinth-linux-cachyos.efi"), b"uki 6.19");
        assert_eq!(read(&root, "/boot/EFI/Linux/labyrinth-linux-cachyos-lts.efi"), b"uki lts 6.12");
        assert_eq!(read(&root, "/boot/vmlinuz-linux-cachyos"), b"kernel 6.19");
        assert!(tree(&at(&root, "/boot")).iter().all(|f| !sh::base(f).starts_with('.')), "{:?}", tree(&at(&root, "/boot")));
    }

    #[test]
    fn what_an_earlier_run_cut_short_left_is_removed_first_and_takes_no_room() {
        let t = TempDir::new();
        let root = rolled(&t);
        let p = plan(&root, "labyrinth", &boot::kernels(&root), None, false);
        // another system's and another program's temporary files stay
        let theirs = [
            "/boot/EFI/Linux/.arch-linux.efi.0123abcd",
            "/boot/EFI/Linux/.labyrinth-linux-cachyos.efi.Xy12Zq",
            "/boot/.vmlinuz-linux-cachyos.0123abc",
        ];
        for f in theirs {
            put(&root, f, b"theirs");
        }
        let uki = boot::Uki::of(&root, "linux-cachyos", &boot::cmdline(&root).unwrap()).unwrap().size().unwrap();
        let kernel = "kernel 6.18.1-2-cachyos".len() as u64;
        let room = boot::tree_bytes(&at(&root, "/boot")) + 2 * uki + uki / 5 + kernel;
        let left = [
            "/boot/EFI/Linux/.labyrinth-linux-cachyos.efi.0123abcd",
            "/boot/EFI/Linux/.labyrinth-linux-cachyos-lts.efi.89abcdef",
            "/boot/.vmlinuz-linux-cachyos.fedcba98",
        ];
        for f in left {
            put(&root, f, &[0; 100_000]);
        }
        let free = move |d: &str| Some(room.saturating_sub(boot::tree_bytes(d)));
        stage(&root, &p, "@broken-1", None, None, &free, &never).unwrap().commit(RENAME, FLUSH).unwrap();
        for f in left {
            assert!(!Path::new(&at(&root, f)).exists(), "{f}");
        }
        for f in theirs {
            assert_eq!(read(&root, f), b"theirs", "{f}");
        }
    }

    #[test]
    fn the_boot_partition_as_fstab_names_it() {
        let fstab = "UUID=1 / btrfs subvol=@,compress=zstd 0 0\nUUID=2 /home btrfs subvol=@home 0 0\n\
                     UUID=AB12-CD34 /boot/ vfat umask=0077,ro 0 2\n# UUID=9 /boot vfat umask=0077 0 2\n\
                     PARTUUID=5 /efi vfat umask=0077,noauto 0 2\n/swap/swapfile none swap defaults 0 0\nUUID=3 /boot/x auto\n";
        let m = boot_mount(fstab).unwrap();
        assert_eq!(m, ["UUID=AB12-CD34", "vfat", "umask=0077,rw"].map(str::to_string), "the EFI partition at /efi is not needed");
        assert_eq!(mount_argv(&m, "/run/r/boot"), ["mount", "-t", "vfat", "-o", "umask=0077,rw", "--", "UUID=AB12-CD34", "/run/r/boot"]);
        let auto = boot_mount("LABEL=BOOT /boot auto\n").unwrap();
        assert_eq!(mount_argv(&auto, "/b"), ["mount", "-o", "defaults,rw", "--", "LABEL=BOOT", "/b"]);
        // a device that looks like an option stays a device
        let odd = boot_mount("-V /boot vfat umask=0077 0 2\n").unwrap();
        assert_eq!(mount_argv(&odd, "/b"), ["mount", "-t", "vfat", "-o", "umask=0077,rw", "--", "-V", "/b"]);
        assert_eq!(boot_mount("UUID=1 / btrfs subvol=@ 0 0\nPARTUUID=5 /efi vfat umask=0077 0 2\n"), None);
    }
}
