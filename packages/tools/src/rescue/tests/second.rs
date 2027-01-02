//! A boot partition whose first sector is damaged, through whole sessions.

use super::*;

const WRITTEN: &str = "write /run/labyrinth-rescue/root/var/lib/labyrinth/boot-first-sector-";

/// The tree in which lsblk knows of no file system on the EFI partition.
fn without() -> String {
    plain().replacen(r#""fstype":"vfat""#, r#""fstype":null"#, 1).replacen(r#""uuid":"ABCD-1234""#, r#""uuid":null"#, 1)
}

/// A system on systemd-boot with FSTAB, whose EFI partition at /boot has an empty first sector until it is put back.
fn damaged(answers: &[&str], fstab: &str) -> Fake {
    let mut f = sd(&[without(), plain()], answers, fstab);
    f.efibootmgr = listed("0a0b0c0d-01");
    let w = Rc::get_mut(&mut f.world).unwrap();
    w.fault.set(false);
    w.second.get_mut()[67..71].copy_from_slice(&0xabcd_1234u32.to_le_bytes());
    w.first.get_mut().fill(0);
    f
}

fn put_back(f: &Fake) -> bool {
    *f.world.first.borrow() == *f.world.second.borrow()
}

#[test]
fn it_is_put_back_after_a_yes_and_the_repair_goes_on() {
    // named by its file system's ID or name, or by the partition
    for spec in ["UUID=ABCD-1234", "LABEL=BOOT", "PARTUUID=0a0b0c0d-01"] {
        let mut f = damaged(&["yes", "yes", "yes", "no", "no", "no"], &FSTAB_SD.replace("UUID=ABCD-1234", spec));
        let (none, name) = (r#""0a0b0c0d-01","label":null"#, r#""0a0b0c0d-01","label":"BOOT""#);
        f.lsblk[1] = f.lsblk[1].replacen(none, name, 1);
        Rc::get_mut(&mut f.world).unwrap().second.get_mut()[71..82].copy_from_slice(b"BOOT       ");
        assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
        assert!(f.said("    the first sector is empty") && f.said("its ID is ABCD-1234"), "{:#?}", f.out);
        assert!(put_back(&f) && f.said("The first sector of /boot is back.") && f.said("systemd-boot is repaired"), "{:#?}", f.out);
        // the old one is kept before, and the file check and the mount come after
        let acts = f.acts();
        let place = |what: &str| acts.iter().position(|a| a.starts_with(what)).unwrap_or_else(|| panic!("{what}: {acts:#?}"));
        assert!(place(WRITTEN) < place(CHECK) && place(CHECK) < place(BOOT_MNT));
        assert_eq!(*f.world.log.borrow(), ["the first sector"]);
    }
}

#[test]
fn without_a_yes_nothing_is_written() {
    for answer in ["no", "^C"] {
        let mut f = damaged(&["yes", answer, "no", "no", "no"], FSTAB_SD);
        assert_eq!(go(&mut f, &[]), if answer == "^C" { 130 } else { 0 });
        assert!(!put_back(&f) && !f.acts().iter().any(|a| a.starts_with(WRITTEN) || a.contains("fsck.fat")), "{:#?}", f.acts());
        assert!(!f.said("systemd-boot is repaired"));
    }
}

#[test]
fn another_file_system_than_the_one_in_fstab_is_left_alone() {
    let mut f = damaged(&["yes", "no", "no", "no"], &FSTAB_SD.replace("ABCD-1234", "ABCD-9999"));
    assert_eq!(go(&mut f, &[]), 0);
    assert!(f.said("/boot (UUID=ABCD-9999) isn't on your computer") && f.said("has the ID ABCD-1234, which doesn't match"), "{:#?}", f.out);
    assert!(!put_back(&f) && f.said("systemd-boot wasn't repaired."));
    // the copy is gone too
    let mut f = damaged(&["yes", "no", "no", "no"], FSTAB_SD);
    Rc::get_mut(&mut f.world).unwrap().second.get_mut().fill(0);
    assert_eq!(go(&mut f, &[]), 0);
    assert!(f.said("there's no second copy of its first sector") && f.said("systemd-boot wasn't repaired."), "{:#?}", f.out);
}

#[test]
fn what_cannot_be_written_is_said() {
    // the disk takes nothing
    let mut f = damaged(&["yes", "yes", "no", "no", "no"], FSTAB_SD);
    f.world.steps.set(0);
    assert_eq!(go(&mut f, &[]), 0);
    assert!(
        f.said("Couldn't put the first sector of /boot back: can't write to /dev/vda1") && !f.said("systemd-boot is repaired"),
        "{:#?}",
        f.out
    );
    // something has the partition
    let mut f = damaged(&["yes", "no", "no", "no"], FSTAB_SD);
    f.mounted = vec!["/dev/vda1".into()];
    assert_eq!(go(&mut f, &[]), 0);
    assert!(f.said("/dev/vda1 is in use.") && !f.said("Put the first sector"), "{:#?}", f.out);
}

#[test]
fn the_shell_says_what_can_be_done() {
    let mut f = damaged(&["no", "no", "yes", "no"], FSTAB_SD);
    assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
    assert!(f.said("The boot loader's repair can put it back.") && !f.said("Put the first sector") && !put_back(&f), "{:#?}", f.out);
}
