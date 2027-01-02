//! A /boot that the file check cannot repair, through whole sessions: the disks are those of boot/anew/tests.rs.

use super::*;
use crate::boot::anew::tests::{wanted, Left, BOOT, TOP};

const COPY_MNT: &str = "run: mount -o rw,subvolid=5,nosuid,nodev,noexec /dev/vda2 /run/labyrinth-rescue/top";

/// A system on systemd-boot whose EFI partition at /boot is damaged at AT.
fn damaged(at: &'static str, answers: &[&str]) -> Fake {
    let mut f = sd(&[plain()], answers, FSTAB_SD);
    f.efibootmgr = listed("0a0b0c0d-01");
    f.fail.push(("fsck.fat".into(), 1));
    f.fault = Some(at);
    f
}

/// The world of F with `change` made to it.
fn with(f: &mut Fake, change: impl FnOnce(&mut Sim)) {
    change(Rc::get_mut(&mut f.world).unwrap());
}

fn at(f: &Fake, what: &str) -> usize {
    f.out.iter().position(|l| l.contains(what)).unwrap_or_else(|| panic!("{what}: {:#?}", f.out))
}

#[test]
fn it_is_made_anew_after_a_yes_and_the_repair_goes_on() {
    let mut f = damaged("vmlinuz", &["yes", "yes", "yes", "no", "no", "no"]);
    assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
    assert!(f.said("/boot (/dev/vda1) has damage that the file check can't repair: Internal error: next_cluster on bad cluster"));
    assert!(f.said("Files of other systems on it are kept the same way: Microsoft."));
    assert!(at(&f, "Create a new file system on /boot?") < at(&f, "/boot has a new file system, and 6 files are back."));
    assert!(f.said("systemd-boot is repaired"), "{:#?}", f.out);
    assert_eq!((f.world.tree(BOOT), f.world.tree(TOP).len(), f.world.fault.get()), (wanted(), 0, false));
    // the partition is mounted for the repair only then, and the btrfs' top is not mounted any more
    let acts = f.acts();
    let place = |what: &str| acts.iter().position(|a| *a == what).unwrap_or_else(|| panic!("{what}: {acts:#?}"));
    let top = place(COPY_MNT);
    let away = top + acts[top..].iter().position(|a| *a == "run: umount -R /run/labyrinth-rescue/top").unwrap();
    assert!(place(CHECK) < top && away < place(BOOT_MNT));
}

#[test]
fn without_a_yes_nothing_is_changed() {
    let mut f = damaged("vmlinuz", &["yes", "no", "no", "no", "no"]);
    assert_eq!(go(&mut f, &[]), 0);
    assert!(f.said("Nothing on /boot was changed.") && f.said("systemd-boot wasn't repaired."));
    assert!(!f.acts().contains(&COPY_MNT) && !f.said("systemd-boot is repaired"));
    assert_eq!((f.world.tree(BOOT), f.world.fault.get()), (wanted(), true));
    // Ctrl+C at that question
    let mut f = damaged("vmlinuz", &["yes", "^C"]);
    assert_eq!(go(&mut f, &[]), 130);
    assert_eq!((f.world.tree(BOOT), f.world.tree(TOP).len()), (wanted(), 0));
    // and at the one after the copying, or while the copying starts: that is said too
    let mut f = damaged("vmlinuz", &["yes", "yes", "^C"]);
    with(&mut f, |w| w.bad = vec!["vmlinuz"]);
    let mut early = damaged("vmlinuz", &["yes", "yes"]);
    early.ctrl_c_at = Some("mount -o rw,subvolid=5".into());
    for f in [&mut f, &mut early] {
        assert_eq!(go(f, &[]), 130);
        assert!(f.said("Nothing on /boot was changed."), "{:#?}", f.out);
        assert_eq!((f.world.tree(BOOT), f.world.tree(TOP).len()), (wanted(), 0));
    }
}

#[test]
fn what_is_not_in_the_copy_is_said_and_asked() {
    // a file that gives an error, and a folder: each is asked about once more
    for (at, bad, says) in [
        ("EFI/Microsoft/Boot/BCD", vec!["Boot/BCD"], "    EFI/Microsoft/Boot/BCD"),
        // (the file check gives a short name in capitals, as it is on the disk)
        ("EFI/MICROSOFT/BOOT/BCD", vec!["Boot/BCD"], "    EFI/Microsoft/Boot/BCD"),
        (
            "EFI/Microsoft",
            vec![],
            "The folder EFI/Microsoft is damaged. Files in it might be missing here, and there's no way to tell \
                                   which.",
        ),
        ("", vec![], "The folder at the top is damaged."),
        ("vmlinuz", vec![], "352 KiB on the partition doesn't belong to any file that can be found"),
    ] {
        for answer in ["no", "^C", "yes"] {
            let mut f = damaged(at, &["yes", "yes", answer, "no", "no", "no", "no"]);
            let lost = if at == "vmlinuz" { 88 } else { 0 };
            with(&mut f, |w| (w.bad, w.used) = (bad.clone(), 12 + lost));
            let code = go(&mut f, &[]);
            assert_eq!(code, if answer == "^C" { 130 } else { 0 }, "{at}");
            assert!(f.said(says) && f.said("Continue without it?"), "{at}: {:#?}", f.out);
            assert!(!f.said("Boot/BCD is damaged.") && !f.said("BOOT/BCD is damaged."), "that is a file");
            assert!(f.said("Nothing on the partition has been changed yet.") && f.said("To try that first"));
            assert_eq!(f.world.tree(TOP).len(), 0, "{at}, {answer}");
            let mut left = wanted();
            if answer == "yes" && !bad.is_empty() {
                left.remove(says.trim());
                assert!(f.said("These aren't back, because they were damaged:"));
            }
            assert_eq!((f.world.tree(BOOT), f.world.fault.get()), (left, answer != "yes"), "{at}, {answer}");
        }
    }
}

#[test]
fn a_run_that_was_cut_short_is_gone_on_with_before_anything_else() {
    // how many steps a whole one has
    let mut f = damaged("vmlinuz", &["yes", "yes", "yes", "no", "no", "no"]);
    go(&mut f, &[]);
    let log = f.world.log.borrow().clone();
    let mkfs = log.iter().position(|l| l.starts_with("mkfs.fat")).unwrap();
    let back = log.iter().position(|l| l.starts_with("rename /run/labyrinth-rescue/boot")).unwrap();
    for (steps, whole) in [(mkfs, false), (mkfs + 3, false), (back + 2, true)] {
        let mut f = damaged("vmlinuz", &["yes", "yes"]);
        f.world.steps.set(steps);
        assert_eq!(go(&mut f, &[]), 1, "{steps}: {:#?}", f.out);
        assert!(f.said("The files of /boot are safe in the folder labyrinth-boot-copy at the top of the btrfs on /dev/vda2."));
        assert!(!f.said("/boot has a new file system"));
        assert!(!f.said("Roll the system back"), "no other step while the copy counts");
        let cut = Rc::new(f.world.after_cut(Left::All));

        let session = |answers: &[&str]| {
            let mut f = sd(&[plain()], answers, FSTAB_SD);
            f.efibootmgr = listed("0a0b0c0d-01");
            f.world = cut.clone();
            f
        };
        if !whole {
            let mut f = session(&["no"]);
            assert_eq!(go(&mut f, &[]), 1);
            assert!(f.said("A repair of /boot was interrupted on ") && f.said("stopped; the files of /boot stay in the folder"));
            assert!(!f.acts().iter().any(|a| a.contains("fsck.fat") || a.starts_with("rollback")), "{:#?}", f.acts());
            assert!(cut.tree(TOP).len() > 2);
        }
        let mut f = session(if whole { &["no", "no", "no", "no"] } else { &["yes", "no", "no", "no", "no"] });
        assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
        let says = if whole {
            "All of them are back on /boot, so the copy is deleted."
        } else {
            "/boot has a new file system, and 6 files are back."
        };
        assert!(at(&f, says) < at(&f, "Repair the boot loader"), "{:#?}", f.out);
        assert_eq!((cut.tree(BOOT), cut.tree(TOP).len()), (wanted(), 0));
    }
}

#[test]
fn a_copy_that_cannot_be_gone_on_with_stops_the_session() {
    let begun = || {
        let mut f = damaged("vmlinuz", &["yes", "yes"]);
        let steps = 40;
        f.world.steps.set(steps);
        assert_eq!(go(&mut f, &[]), 1);
        Rc::new(f.world.after_cut(Left::All))
    };
    let mut f = sd(&[plain()], &[], FSTAB_SD);
    f.world = begun();
    f.mounted.push("/dev/vda1".into());
    assert_eq!(go(&mut f, &[]), 1);
    assert!(f.said("/dev/vda1 is in use. For this repair, start your computer from the Labyrinth USB stick; stopped"));
    // the partition is not on this disk: nowhere, or on another one
    let other = format!(
        r#",{{"name":"/dev/vdb","type":"disk","fstype":null,"parttype":null,"uuid":null,"partuuid":null,"label":null,"size":"8G","children":[{ESP}]}}]}}"#
    );
    let second = plain().replacen(&format!("{ESP},"), "", 1).strip_suffix("]}").unwrap().to_string() + &other;
    for disks in [plain().replace("/dev/vda1", "/dev/vdb1"), second] {
        let mut f = sd(&[disks], &[], FSTAB_SD);
        f.world = begun();
        assert_eq!(go(&mut f, &[]), 1);
        assert!(f.said("/dev/vda1 isn't on the system's disk; stopped"), "{:#?}", f.out);
    }
    // what the copy says about itself cannot be understood
    let mut f = sd(&[plain()], &[], FSTAB_SD);
    f.world.folder("/top/labyrinth-boot-copy").unwrap();
    f.world.write("/top/labyrinth-boot-copy/state", &mut &b"{}"[..], 0).unwrap();
    assert_eq!(go(&mut f, &[]), 1);
    assert!(f.said("state can't be understood. Don't delete the folder; stopped, nothing was changed"));
    assert!(!f.said("Repair the boot loader"));
}

#[test]
fn a_file_of_the_copy_that_is_damaged_now_is_said() {
    let mut f = damaged("vmlinuz", &["yes", "yes"]);
    f.world.steps.set(40);
    go(&mut f, &[]);
    let cut = Rc::new(f.world.after_cut(Left::All));
    cut.spoil("vmlinuz");
    let mut f = sd(&[plain()], &["yes", "no", "no", "no", "no"], FSTAB_SD);
    f.world = cut;
    assert_eq!(go(&mut f, &[]), 0);
    let line = at(&f, "These files in the copy are damaged now, so they won't come back:");
    assert_eq!(f.out[line + 1], "    vmlinuz");
    assert!(!f.said("These were damaged when the copy was made") && f.said("5 files are back"));
}

/// A new file system can come back under another name.
#[test]
fn the_disks_are_asked_for_anew_afterwards() {
    let disks = || [plain(), plain().replace("/dev/vda1", "/dev/vda9")];
    let mounted = |f: &Fake| f.acts().contains(&BOOT_MNT.replace("/dev/vda1", "/dev/vda9").as_str());
    let mut f = damaged("vmlinuz", &["yes", "yes", "yes", "no", "no", "no"]);
    f.lsblk = disks().to_vec();
    assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
    assert!(mounted(&f), "{:#?}", f.acts());
    // and after a run that went on from a copy
    let mut f = damaged("vmlinuz", &["yes", "yes"]);
    f.world.steps.set(40);
    go(&mut f, &[]);
    let cut = Rc::new(f.world.after_cut(Left::All));
    let mut f = sd(&disks(), &["yes", "yes", "yes", "no", "no", "no"], FSTAB_SD);
    f.efibootmgr = listed("0a0b0c0d-01");
    f.world = cut;
    assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
    assert!(mounted(&f), "{:#?}", f.acts());
}

#[test]
fn what_changes_while_the_files_are_copied_stops_it() {
    // something has mounted it
    let mut f = damaged("vmlinuz", &["yes", "yes", "no", "no", "no"]);
    f.taken = true;
    assert_eq!(go(&mut f, &[]), 0);
    assert!(f.said("/dev/vda1 is in use now.") && f.said("Nothing on /boot was changed."), "{:#?}", f.out);
    assert_eq!((f.world.tree(BOOT), f.world.tree(TOP).len(), f.world.fault.get()), (wanted(), 0, true));
    // something has written to it, or it is another one
    let mut f = damaged("vmlinuz", &["yes", "yes", "yes", "no", "no", "no"]);
    go(&mut f, &[]);
    let mkfs = f.world.log.borrow().iter().position(|l| l.starts_with("mkfs.fat")).unwrap();
    let mut f = damaged("vmlinuz", &["yes", "yes"]);
    with(&mut f, |w| w.other_after = mkfs);
    assert_eq!(go(&mut f, &[]), 1);
    assert!(f.said("/dev/vda1 is no longer the partition that was copied"), "{:#?}", f.out);
    assert_eq!((f.world.tree(BOOT), f.world.fault.get()), (wanted(), true));
}

#[test]
fn what_the_file_check_says_decides() {
    // it could not be made: nothing is known, so nothing is offered
    let mut f = damaged("vmlinuz", &["yes", "yes", "no", "no", "no"]);
    f.finds = Some((8, "open: No such file"));
    assert_eq!(go(&mut f, &[]), 0);
    assert!(f.said("the file check (") && !f.said("reate a new file system"), "{:#?}", f.out);
    // a disk that does not give back what is asked of it
    for (finds, failing) in [("Read 512 bytes at 4096:Input/output error", true), ("Internal error: next_cluster on bad cluster", false)] {
        let mut f = damaged("vmlinuz", &["yes", "no", "no", "no", "no"]);
        f.finds = Some((1, finds));
        assert_eq!(go(&mut f, &[]), 0);
        assert_eq!(f.said("It might be failing: save your own files from it first."), failing, "{finds}");
    }
}

/// Neither the check that repairs is started then, nor is anything written before the two questions.
#[test]
fn a_check_that_does_not_come_to_its_end_is_damage_too() {
    let endless = |answers: &[&str]| {
        let mut f = damaged("vmlinuz", answers);
        f.finds = Some((fat::NO_END, "/a\n  Bad short file name (a).\n  Auto-renaming it."));
        f
    };
    for (answers, anew) in [(vec!["yes", "no"], false), (vec!["yes", "yes", "no"], false), (vec!["yes"; 4], true)] {
        let mut f = endless(&[answers.clone(), vec!["no"; 4]].concat());
        assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
        assert!(f.said("/boot (/dev/vda1) has damage that the file check can't repair: it didn't finish within a minute"));
        assert!(f.said("  running: fsck.fat -n /dev/vda1") && f.no_ends.get() == 1, "each one takes a minute: {}", f.no_ends.get());
        // (after mkfs.fat too: nothing is mounted for the repair before)
        assert!(!f.acts().contains(&CHECK), "{:#?}", f.acts());
        assert_eq!(f.said("The file check didn't get past the damage."), answers.len() > 2);
        assert_eq!((f.world.tree(BOOT), f.world.fault.get()), (wanted(), !anew), "{answers:?}");
        assert_eq!((f.said("systemd-boot is repaired"), f.acts().contains(&BOOT_MNT)), (anew, anew));
    }
    // on the installed system, where the partition is in use
    let mut f = endless(&["yes", "no", "no", "no"]);
    f.mounted.push("/dev/vda1".into());
    assert_eq!(go(&mut f, &[]), 0);
    assert!(f.said("/boot (/dev/vda1) is damaged and in use by the system that's running."), "{:#?}", f.out);
}

#[test]
fn many_names_and_no_windows() {
    let mut f = damaged("vmlinuz", &["yes", "yes", "no", "no", "no", "no"]);
    with(&mut f, |w| {
        w.rename_all("Microsoft", None);
        w.bad = vec![".bad"];
        (10..35).for_each(|n| w.put(&format!("/boot/loader/{n}.bad"), Some("x")));
    });
    assert_eq!(go(&mut f, &[]), 0);
    assert_eq!(f.out.iter().filter(|l| l.starts_with("    loader/") && l.ends_with(".bad")).count(), 20, "{:#?}", f.out);
    assert!(f.said("    and 5 more"));
    assert!(!f.said("Windows") && !f.said("Files of other systems on it"));
}

#[test]
fn a_partition_in_use_or_without_a_partuuid_is_left_alone() {
    let mut f = damaged("vmlinuz", &["yes", "no", "no", "no"]);
    f.mounted.push("/dev/vda1".into());
    assert_eq!(go(&mut f, &[]), 0);
    assert!(f.said("/boot (/dev/vda1) is damaged and in use by the system that's running.") && f.said("systemd-boot wasn't repaired."));
    let mut f = damaged("vmlinuz", &["yes", "no", "no", "no"]);
    f.lsblk = vec![plain().replace("\"partuuid\":\"0a0b0c0d-01\"", "\"partuuid\":null")];
    assert_eq!(go(&mut f, &[]), 0);
    assert!(f.said("the partition has no PARTUUID"));
    assert_eq!(f.world.done.get(), 0, "nothing was written");
}

/// The shell needs the partition mounted; it offers no repair.
#[test]
fn the_shell_step_says_the_damage_and_mounts() {
    let mut f = damaged("vmlinuz", &["no", "no", "yes", "no"]);
    assert_eq!(go(&mut f, &[]), 0);
    assert!(f.said(
        "/boot has damage that the file check can't repair (Internal error: next_cluster on bad cluster), but the boot loader's repair can"
    ));
    assert!(f.acts().iter().any(|a| a.contains("/dev/vda1 /run/labyrinth-rescue/root/boot")), "{:#?}", f.acts());
    assert_eq!(f.world.done.get(), 0);
    // mounted already: the shell opens, and nothing is said about a repair
    let mut f = damaged("vmlinuz", &["no", "no", "yes", "no"]);
    f.mounted.push("/dev/vda1".into());
    assert_eq!(go(&mut f, &[]), 0);
    assert!(!f.said("in use by the system that's running"), "{:#?}", f.out);
}
