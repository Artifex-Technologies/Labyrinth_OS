use super::*;
use crate::testutil::TempDir;
use std::cell::RefCell;
use std::os::unix::fs::symlink;

const KERNELS: [(&str, &str); 2] = [("linux-cachyos", "6.18.1-2-cachyos"), ("linux-cachyos-lts", "6.12.9-1-cachyos-lts")];
const UUID: &str = "1b2c3d4e-0000-4000-8000-00000000abcd";
const ALL: &str = "systemd.import_credentials=no systemd.imds=no systemd.gpt_auto=no";
const FSTAB: &str = "/dev/mapper/labyrinth-root / btrfs subvol=/@ 0 0\n";

fn put(root: &str, path: &str, text: &str) {
    let p = at(root, path);
    fs::create_dir_all(Path::new(&p).parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn read(root: &str, path: &str) -> Option<String> {
    fs::read_to_string(at(root, path)).ok()
}

/// A system whose / is the opened disk labyrinth-root (dm-0), with a btrfs of UUID on it; a swap in memory, and LINE as what it was
/// started with.
fn encrypted(line: &str) -> (TempDir, String) {
    let d = TempDir::new();
    let r = d.0.to_string_lossy().into_owned();
    put(&r, "/proc/cmdline", line);
    put(&r, "/proc/swaps", "Filename\tType\tSize\tUsed\tPriority\n/dev/zram0 partition 100 0 100\n");
    put(
        &r,
        "/proc/self/mountinfo",
        "29 1 0:29 /@ / rw shared:1 - btrfs /dev/mapper/labyrinth-root rw\n30 29 0:5 / /dev rw - devtmpfs dev rw\n",
    );
    put(&r, "/sys/class/block/dm-0/dm/name", "labyrinth-root\n");
    put(&r, "/sys/class/block/dm-0/dm/uuid", "CRYPT-LUKS2-00000000000000000000000000000000-labyrinth-root\n");
    put(&r, &format!("/sys/fs/btrfs/{UUID}/devices/dm-0"), "");
    for disk in ["dm-0", "sda3", "sda5", "zram0"] {
        put(&r, &format!("/dev/{disk}"), "");
    }
    fs::create_dir_all(d.p("dev/mapper")).unwrap();
    symlink("../dm-0", d.p("dev/mapper/labyrinth-root")).unwrap();
    put(&r, "/etc/fstab", FSTAB);
    (d, r)
}

/// The same on systemd-boot: LINE in /etc/kernel/cmdline, DROP_INS in /etc/cmdline.d, and two kernels whose images carry all of it.
fn sd(line: &str, drop_ins: &[(&str, &str)]) -> (TempDir, String) {
    let (d, r) = encrypted(line);
    boot::test_system(&r, "labyrinth", &KERNELS);
    put(&r, boot::CMDLINE, line);
    drop_ins.iter().for_each(|(name, text)| put(&r, &format!("{}/{name}", boot::CMDLINE_D), text));
    for (base, version) in KERNELS {
        boot::uki_preset(&r, base, version).unwrap();
    }
    boot::test_build(&r);
    (d, r)
}

/// The same on GRUB, with TEXT as /etc/default/grub.
fn grub(text: &str) -> (TempDir, String) {
    let (d, r) = encrypted("BOOT_IMAGE=/@/boot/vmlinuz root=UUID=1 quiet\n");
    put(&r, "/etc/default/grub", text);
    put(&r, "/boot/grub/grub.cfg", "the menu before\n");
    (d, r)
}

fn plenty(_: &str) -> Option<u64> {
    Some(1 << 40)
}

fn unasked(q: &str) -> bool {
    panic!("asked: {q}")
}

/// mkinitcpio that gives these exit codes one after the other, and builds the images when the code is 0; RAN counts its runs.
fn mkinitcpio<'a>(root: &'a str, codes: &'a [i32], ran: &'a RefCell<usize>) -> impl FnMut(&[&str]) -> i32 + 'a {
    move |argv| {
        assert_eq!(argv, ["mkinitcpio", "-P"]);
        let code = codes[*ran.borrow()];
        *ran.borrow_mut() += 1;
        if code == 0 {
            boot::test_build(root);
        }
        code
    }
}

/// grub-mkconfig, which writes a menu with what /etc/default/grub says and MORE after it.
fn mkconfig<'a>(root: &'a str, more: &'a str) -> impl FnMut(&[&str]) -> i32 + 'a {
    move |argv| {
        assert_eq!(argv[..2], ["grub-mkconfig", "-o"]);
        let line = grub_line(&fs::read(at(root, "/etc/default/grub")).unwrap()).unwrap();
        fs::write(argv[2], format!("menuentry 'x' {{\n\tlinux\t/vmlinuz root=UUID=1 {line}{more}\n}}\n")).unwrap();
        0
    }
}

fn never(argv: &[&str]) -> i32 {
    panic!("{argv:?} ran")
}

const OLD: &str = "quiet splash root=/dev/mapper/labyrinth-root rootflags=subvol=@ rw\n";

#[test]
fn the_words_are_the_installers() {
    let conf = concat!(env!("CARGO_MANIFEST_DIR"), "/../../profile/airootfs/usr/share/yggdrasil/integrations/labyrinth-installer.conf");
    let conf = fs::read_to_string(conf).unwrap();
    let options = conf.lines().find_map(|l| l.strip_prefix("kernel_options = ")).unwrap();
    assert_eq!(options.split(' ').filter(|w| w.starts_with("systemd.")).collect::<Vec<_>>(), WORDS);
}

#[test]
fn what_a_line_needs() {
    let (_d, r) = encrypted("");
    let words = |line: &str| wanted(&r, line).added().join(" ");
    assert_eq!(words("quiet"), format!("{ALL} noresume"));
    assert_eq!(words(&format!("quiet noresume {ALL}")), "");
    // systemd reads - and _ in a name as one, and takes quotes away; a word of somebody's own counts, whatever it says
    assert_eq!(words("noresume systemd.import-credentials=0 \"systemd.imds=no\" systemd.gpt_auto"), "");
    // one for the start-up image only is not enough
    assert_eq!(words(&format!("noresume {}", ALL.replace("systemd.gpt", "rd.systemd.gpt"))), "systemd.gpt_auto=no");
    // noresume is for a system that has no swap on a disk, and where that is known
    for (file, text) in [
        ("/proc/swaps", "Filename\n/dev/sda5 partition 1 0 -2\n"),
        ("/etc/fstab", "UUID=5 none swap defaults 0 0\n"),
        ("/etc/fstab", "/swap/swapfile none swap defaults 0 0\n"),
    ] {
        let was = read(&r, file).unwrap();
        put(&r, file, text);
        assert_eq!(words("quiet"), ALL, "{text}");
        put(&r, file, &was);
    }
    fs::remove_file(at(&r, "/etc/fstab")).unwrap();
    fs::create_dir(at(&r, "/etc/fstab")).unwrap();
    assert_eq!(words("quiet"), ALL, "an fstab that cannot be read");
}

#[test]
fn the_resume_word_names_the_opened_disk() {
    let (_d, r) = encrypted("");
    let resume = |line: &str| wanted(&r, line).resume;
    let new = "resume=/dev/mapper/labyrinth-root".to_string();
    for old in [format!("resume=UUID={UUID}"), format!("resume=UUID={}", UUID.to_uppercase()), format!("resume=/dev/disk/by-uuid/{UUID}")] {
        assert_eq!(resume(&format!("a {old} resume_offset=7")), Some((vec![old], new.clone())));
    }
    // another place, the right name already, and none
    for line in ["resume=UUID=5", "resume=UUID=../../x", "resume=/dev/sda5", new.as_str(), "noresume", "quiet"] {
        assert_eq!(resume(line), None, "{line}");
    }
    // udev's link, for a file system that is no btrfs; when it leads to another drive with the UUID, that is not this one
    fs::create_dir_all(at(&r, "/dev/disk/by-uuid")).unwrap();
    symlink("../../dm-0", at(&r, "/dev/disk/by-uuid/77-aa")).unwrap();
    symlink("../../sda3", at(&r, "/dev/disk/by-uuid/88-bb")).unwrap();
    assert!(resume("resume=UUID=77-AA").is_some() && resume("resume=UUID=88-bb").is_none());
    // not on a disk that cryptsetup did not open, nor one that is not encrypted
    put(&r, "/sys/class/block/dm-0/dm/uuid", "LVM-x\n");
    assert_eq!(resume(&format!("resume=UUID={UUID}")), None);
    put(&r, "/proc/self/mountinfo", "29 1 0:29 /@ / rw shared:1 - btrfs /dev/sda3 rw\n");
    assert_eq!(resume(&format!("resume=UUID={UUID}")), None);
}

#[test]
fn the_fix_on_systemd_boot() {
    let resume = format!("# the swap file\nresume=UUID={UUID} resume_offset=99\n");
    let (_d, r) = sd(OLD, &[("labyrinth-resume.conf", &resume)]);
    let (status, said) = kernel_line(&r).unwrap();
    assert_eq!(status, Status::Warn);
    assert!(said.contains(&format!("{FIX} adds {ALL}, and resume=/dev/mapper/labyrinth-root instead of resume=UUID={UUID}")), "{said}");
    let ran = RefCell::new(0);
    let done = fix(&r, &mut mkinitcpio(&r, &[0], &ran), &mut unasked, &plenty).unwrap();
    assert!(done.contains(ALL) && done.ends_with("Restart for it to take effect."), "{done}");
    assert_eq!(read(&r, boot::CMDLINE).unwrap(), OLD, "the installer's file has nothing to change");
    assert_eq!(read(&r, "/etc/cmdline.d/labyrinth-start.conf").unwrap().lines().last(), Some(ALL));
    assert_eq!(
        read(&r, "/etc/cmdline.d/labyrinth-resume.conf").unwrap(),
        "# the swap file\nresume=/dev/mapper/labyrinth-root resume_offset=99\n"
    );
    for (base, _) in KERNELS {
        let line = boot::uki_cmdline(&at(&r, &boot::main_uki("labyrinth", base))).unwrap();
        assert!(
            line.contains(ALL) && line.contains("resume=/dev/mapper/labyrinth-root resume_offset=99") && !line.contains("UUID"),
            "{line}"
        );
    }
    // before the restart, and after it
    assert!(kernel_line(&r).unwrap().1.ends_with(&format!("so restart it. If you still see this afterwards: {FIX}")));
    assert!(fix(&r, &mut never, &mut unasked, &plenty).unwrap().ends_with("nothing changed. Restart for it to take effect."));
    put(&r, "/proc/cmdline", &boot::cmdline(&r).unwrap());
    assert_eq!(kernel_line(&r).unwrap(), (Status::Ok, "your computer takes nothing from outside when it starts".into()));
    assert!(fix(&r, &mut never, &mut unasked, &plenty).unwrap().ends_with("nothing changed."));
}

#[test]
fn no_resume_goes_where_setting_up_hibernation_finds_it() {
    let (_d, r) = sd(OLD, &[]);
    fix(&r, &mut mkinitcpio(&r, &[0], &RefCell::new(0)), &mut unasked, &plenty).unwrap();
    assert_eq!(read(&r, "/etc/cmdline.d/labyrinth-resume.conf").unwrap(), NO_RESUME_TEXT);
    // what somebody has in these files stays
    let (_d, r) = sd(OLD, &[("labyrinth-resume.conf", "# mine\n"), ("labyrinth-start.conf", "audit=0")]);
    fix(&r, &mut mkinitcpio(&r, &[0], &RefCell::new(0)), &mut unasked, &plenty).unwrap();
    assert_eq!(read(&r, "/etc/cmdline.d/labyrinth-resume.conf").unwrap(), "# mine\nnoresume\n");
    assert_eq!(read(&r, "/etc/cmdline.d/labyrinth-start.conf").unwrap(), format!("audit=0\n{ALL}\n"));
}

#[test]
fn a_word_of_somebodys_own_stays() {
    let line = "quiet root=UUID=1 noresume systemd.gpt_auto=yes systemd.imds=no systemd.import_credentials=no\n";
    let (_d, r) = sd(line, &[]);
    assert_eq!(
        kernel_line(&r).unwrap(),
        (
            Status::Ok,
            "your computer takes nothing from outside when it starts, except for systemd.gpt_auto=yes, which someone has set".into()
        )
    );
    fix(&r, &mut never, &mut unasked, &plenty).unwrap();
}

/// Every file below /etc and each image, as it is.
fn state(root: &str) -> Vec<(String, Vec<u8>)> {
    let mut files = vec![];
    let mut dirs = vec![at(root, "/etc"), at(root, "/boot")];
    while let Some(dir) = dirs.pop() {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let p = e.path().to_string_lossy().into_owned();
            if e.path().is_dir() {
                dirs.push(p);
            } else {
                files.push((p.clone(), fs::read(p).unwrap()));
            }
        }
    }
    files.sort();
    files
}

/// The image of the kernel BASE in what `state` gave.
fn old_image<'a>(was: &'a [(String, Vec<u8>)], base: &str) -> &'a [u8] {
    let name = boot::main_uki("labyrinth", base);
    &was.iter().find(|(path, _)| path.ends_with(&name)).unwrap().1
}

#[test]
fn an_error_with_every_image_built_keeps_the_words() {
    // (as for an image of somebody's own that is made without a signature, at every build)
    let (_d, r) = sd(OLD, &[]);
    let ran = RefCell::new(0);
    let mut unsigned = |_: &[&str]| {
        *ran.borrow_mut() += 1;
        boot::test_build(&r);
        1
    };
    let why = fix(&r, &mut unsigned, &mut unasked, &plenty).unwrap_err();
    assert!(why.contains("in every startup image, but mkinitcpio -P ended with an error (exit code 1)") && why.contains(AGAIN), "{why}");
    assert!(boot::cmdline(&r).unwrap().contains(ALL) && boot::ukis_carry_cmdline(&r).is_ok() && *ran.borrow() == 1);
}

#[test]
fn a_build_that_fails_puts_the_old_line_back() {
    let resume = format!("resume=UUID={UUID} resume_offset=99\n");
    let (_d, r) = sd(OLD, &[("labyrinth-resume.conf", &resume)]);
    let was = state(&r);
    // nothing was built: the images have the old line still, and no second build is needed
    let ran = RefCell::new(0);
    let why = fix(&r, &mut mkinitcpio(&r, &[1], &ran), &mut unasked, &plenty).unwrap_err();
    assert_eq!(why, "mkinitcpio -P failed (exit code 1). The kernel's command line is as it was, also in every startup image");
    assert!(state(&r) == was && *ran.borrow() == 1);
    // a file in which both the resume word and the others are changed
    let (_e, twice) = sd(OLD, &[("labyrinth-start.conf", &resume)]);
    let before = state(&twice);
    let why = fix(&twice, &mut |_: &[&str]| 1, &mut unasked, &plenty).unwrap_err();
    assert!(why.ends_with("also in every startup image") && state(&twice) == before, "{why}");
    // one image was built with the new line before it failed: they are built again with the old one
    let one = |run: i32| {
        boot::test_build(&r);
        if run == 1 {
            fs::write(at(&r, &boot::main_uki("labyrinth", KERNELS[1].0)), old_image(&was, KERNELS[1].0)).unwrap();
        }
    };
    for (second, end) in [
        (0, "is as it was, also in every startup image".to_string()),
        (1, format!("in every startup image, but the images were made again: {AGAIN}")),
    ] {
        let mut runs = 0;
        let mut half = |_: &[&str]| {
            runs += 1;
            one(runs);
            [1, second][runs as usize - 1]
        };
        let why = fix(&r, &mut half, &mut unasked, &plenty).unwrap_err();
        assert!(why.ends_with(&end) && state(&r) == was && runs == 2, "{why}");
    }
    // and nothing comes of the second one
    let mut runs = 0;
    let mut first = |_: &[&str]| {
        runs += 1;
        if runs == 1 {
            one(1);
        }
        1
    };
    let why = fix(&r, &mut first, &mut unasked, &plenty).unwrap_err();
    assert!(why.contains("is as it was, but /boot/EFI/Linux/") && why.ends_with(AGAIN), "{why}");
    assert_eq!(read(&r, "/etc/cmdline.d/labyrinth-resume.conf").unwrap(), resume);
    assert_eq!(read(&r, "/etc/cmdline.d/labyrinth-start.conf"), None);
    // mkinitcpio that says nothing and builds nothing
    let (_d, r) = sd(OLD, &[]);
    let was = state(&r);
    let why = fix(&r, &mut |_: &[&str]| 0, &mut unasked, &plenty).unwrap_err();
    assert!(why.starts_with("after mkinitcpio -P, /boot/EFI/Linux/") && state(&r) == was, "{why}");
}

#[test]
fn files_that_cannot_be_written_are_as_they_were() {
    let resume = format!("resume=UUID={UUID} resume_offset=99\n");
    let (_d, r) = sd(OLD, &[("labyrinth-resume.conf", &resume)]);
    // (a folder in the place of the drop-in: root could write anywhere else)
    fs::create_dir(at(&r, "/etc/cmdline.d/labyrinth-start.conf")).unwrap();
    let why = fix(&r, &mut never, &mut unasked, &plenty).unwrap_err();
    assert!(why.starts_with("couldn't write the kernel's command line") && why.ends_with("; it's as it was"), "{why}");
    assert_eq!(read(&r, "/etc/cmdline.d/labyrinth-resume.conf").unwrap(), resume);
}

#[test]
fn nothing_is_changed_without_room_or_a_mounted_boot_or_while_something_waits() {
    let (_d, r) = sd(OLD, &[]);
    let was = state(&r);
    let refused = |free: Free| {
        let why = fix(&r, &mut never, &mut unasked, free).unwrap_err();
        assert!(why.ends_with("; nothing changed") && state(&r) == was, "{why}");
        why
    };
    let largest = KERNELS.iter().map(|(b, _)| fs::metadata(at(&r, &boot::main_uki("labyrinth", b))).unwrap().len()).max().unwrap();
    assert!(refused(&|_| Some(largest + boot::MORE - 1)).starts_with("/boot has 1 MB free"));
    assert!(refused(&|_| None).starts_with("can't tell how much space is free on /boot"));
    put(&r, "/run/labyrinth-rollback-pending", "the rollback to snapshot 7\n");
    assert!(refused(&plenty).starts_with("restart first: the rollback to snapshot 7 is waiting"));
    fs::remove_file(at(&r, "/run/labyrinth-rollback-pending")).unwrap();
    // no question before it is known that there is room
    put(&r, "/run/credentials/@system/ssh.key", "x");
    assert!(refused(&|_| Some(0)).starts_with("/boot has 0 MB free"));
    fs::remove_file(at(&r, "/run/credentials/@system/ssh.key")).unwrap();
    // an older version: by its word, by its subvolume, or in memory over one
    let mounts = read(&r, "/proc/self/mountinfo").unwrap();
    for (line, root) in [
        ("root=UUID=1 systemd.volatile=overlay\n", "/@"),
        ("root=UUID=1 rootflags=defaults,subvol=\"@/.snapshots/12/snapshot\" ro\n", "/@/.snapshots/12/snapshot"),
        (OLD, "overlay"),
    ] {
        put(&r, "/proc/cmdline", line);
        let over = mounts.replace("/@ / rw shared:1 - btrfs", "/ / rw - overlay");
        put(&r, "/proc/self/mountinfo", &if root == "overlay" { over } else { mounts.replace("/@", root) });
        assert!(refused(&plenty).starts_with("you're using a restore point"), "{line}");
        assert_eq!(kernel_line(&r), None);
    }
    put(&r, "/proc/cmdline", OLD);
    // a rollback on GRUB leaves no note, but this system's subvolume has another name then
    put(&r, "/proc/self/mountinfo", &mounts.replace("/@", "/@broken-20261231-1200"));
    assert!(refused(&plenty).starts_with("restart first: a rollback has replaced this system"));
    put(&r, "/proc/self/mountinfo", &mounts);
    put(&r, "/etc/fstab", "UUID=1 /boot vfat defaults 0 2\n");
    let why = fix(&r, &mut never, &mut unasked, &plenty).unwrap_err();
    assert_eq!(why, "/boot must be mounted first; nothing changed");
    put(&r, "/etc/fstab", FSTAB);
    // exactly enough
    fix(&r, &mut mkinitcpio(&r, &[0], &RefCell::new(0)), &mut unasked, &|_| Some(largest + boot::MORE)).unwrap();
}

/// A unit as systemd-gpt-auto-generator writes it.
fn unit(root: &str, name: &str, text: &str) {
    put(
        root,
        &format!("/run/systemd/generator.late/{name}"),
        &format!("# Automatically generated by systemd-gpt-auto-generator\n\n{text}\n"),
    );
}

#[test]
fn nothing_is_changed_where_a_partition_is_in_use_only_by_its_type() {
    let (_d, r) = sd(OLD, &[]);
    unit(&r, "srv.mount", "[Mount]\nWhat=/dev/sda3\nWhere=/srv");
    unit(&r, "efi.automount", "[Automount]\nWhere=/efi");
    unit(&r, "dev-disk-by\\x2ddiskseq-1\\x2dpart5.swap", "[Swap]\nWhat=/dev/disk/by-diskseq/1-part5");
    fs::create_dir_all(at(&r, "/dev/disk/by-diskseq")).unwrap();
    symlink("../../sda5", at(&r, "/dev/disk/by-diskseq/1-part5")).unwrap();
    put(&r, "/run/systemd/generator.late/home.mount", "# made by another\n[Mount]\nWhere=/home\n");
    let found = || by_type(&r).unwrap();
    assert!(found().is_empty(), "the units alone are not in use");
    let mounts = read(&r, "/proc/self/mountinfo").unwrap();
    put(&r, "/proc/self/mountinfo", &format!("{mounts}31 29 8:3 / /srv rw - ext4 /dev/sda3 rw\n32 29 0:9 / /efi rw - autofs systemd-1 rw\n33 29 8:4 / /home rw - ext4 /dev/sda4 rw\n"));
    put(&r, "/proc/swaps", "Filename\n/dev/sda5 partition 1 0 -2\n");
    assert_eq!(found(), ["the swap on /dev/sda5", "what's mounted on /efi", "what's mounted on /srv"]);
    let was = state(&r);
    let why = fix(&r, &mut never, &mut unasked, &plenty).unwrap_err();
    assert!(
        why.contains(" because of its partition's type: the swap on /dev/sda5, what's mounted on /efi, what's mounted on /srv. Add a line"),
        "{why}"
    );
    assert!(why.ends_with("nothing changed") && state(&r) == was);
    // named in the fstab by now, or let go of
    fs::create_dir_all(at(&r, "/dev/disk/by-uuid")).unwrap();
    symlink("../../sda5", at(&r, "/dev/disk/by-uuid/55")).unwrap();
    put(&r, "/etc/fstab", &format!("{FSTAB}UUID=55 none swap defaults 0 0\n/dev/sda3 /srv/ ext4 defaults 0 2\n"));
    assert_eq!(found(), ["what's mounted on /efi"]);
    put(&r, "/proc/self/mountinfo", &mounts);
    fix(&r, &mut mkinitcpio(&r, &[0], &RefCell::new(0)), &mut unasked, &plenty).unwrap();
}

#[test]
fn nothing_is_changed_where_the_root_is_found_by_its_type() {
    for line in ["quiet rw", "root=gpt-auto rw", "root=UUID=1 root=gpt-auto-force", "root=dissect", "root=UUID=1 mount.usr=gpt-auto"] {
        let (_d, r) = sd(&format!("{line}\n"), &[]);
        let why = fix(&r, &mut never, &mut unasked, &plenty).unwrap_err();
        assert!(why.starts_with("this system finds its own partitions by their type"), "{line}: {why}");
    }
    assert!(!root_by_type("root=gpt-auto root=UUID=1"));
}

#[test]
fn credentials_that_would_go_take_a_yes() {
    let (_d, r) = sd(OLD, &[]);
    put(&r, "/run/credentials/@system/ssh.key", "x");
    put(&r, "/run/credentials/@encrypted/login.issue", "x");
    let was = state(&r);
    let mut asked = String::new();
    let why = fix(&r, &mut never, &mut |q: &str| (asked = q.into(), false).1, &plenty).unwrap_err();
    assert!(asked.contains("\n  login.issue\n  ssh.key\n"), "{asked}");
    assert!(why.starts_with("login.issue, ssh.key would stop working, and that needs a yes in a terminal. To keep them, add"), "{why}");
    assert!(state(&r) == was);
    fix(&r, &mut mkinitcpio(&r, &[0], &RefCell::new(0)), &mut |_: &str| true, &plenty).unwrap();
    // nobody is asked when the word is there already
    let (_d, r) = sd("root=UUID=1 systemd.import_credentials=no\n", &[]);
    put(&r, "/run/credentials/@system/ssh.key", "x");
    fix(&r, &mut mkinitcpio(&r, &[0], &RefCell::new(0)), &mut unasked, &plenty).unwrap();
}

#[test]
fn what_was_cut_short_is_finished() {
    // the files have the words (an earlier run was killed while it built), and no image has them
    let (_d, r) = sd(OLD, &[]);
    put(&r, "/etc/cmdline.d/labyrinth-start.conf", &format!("{ALL} noresume\n"));
    let was = state(&r);
    put(&r, "/run/credentials/@system/ssh.key", "x");
    let why = fix(&r, &mut never, &mut |_: &str| false, &plenty).unwrap_err();
    assert!(why.contains("ssh.key would stop working") && state(&r) == was, "{why}");
    let why = fix(&r, &mut |_: &[&str]| 1, &mut |_: &str| true, &plenty).unwrap_err();
    assert!(
        why.starts_with("mkinitcpio -P failed (exit code 1), and /boot/EFI/Linux/") && why.ends_with(AGAIN) && state(&r) == was,
        "{why}"
    );
    let ran = RefCell::new(0);
    let done = fix(&r, &mut mkinitcpio(&r, &[0], &ran), &mut |_: &str| true, &plenty).unwrap();
    assert!(
        done.contains("already has the words; rebuilt the startup images") && done.ends_with("Restart for it to take effect."),
        "{done}"
    );
    assert!(boot::ukis_carry_cmdline(&r).is_ok());
    // the kernel that started has the words, the other one's image was not reached
    put(&r, "/proc/cmdline", &boot::cmdline(&r).unwrap());
    fs::write(at(&r, &boot::main_uki("labyrinth", KERNELS[1].0)), old_image(&was, KERNELS[1].0)).unwrap();
    let ran = RefCell::new(0);
    fix(&r, &mut mkinitcpio(&r, &[0], &ran), &mut unasked, &plenty).unwrap();
    assert!(boot::ukis_carry_cmdline(&r).is_ok() && *ran.borrow() == 1);
    // on GRUB: the menu is the old one still
    let text = format!("GRUB_CMDLINE_LINUX_DEFAULT=\"quiet {ALL} noresume\"\n");
    let (_d, r) = grub(&text);
    let was = state(&r);
    let why = fix(&r, &mut |_: &[&str]| 1, &mut unasked, &plenty).unwrap_err();
    assert!(why.ends_with("/boot/grub/grub.cfg (grub-mkconfig failed); it's as it was") && state(&r) == was, "{why}");
    let done = fix(&r, &mut mkconfig(&r, ""), &mut unasked, &plenty).unwrap();
    assert!(done.contains("has the words; wrote ") && read(&r, "/etc/default/grub").unwrap() == text, "{done}");
    assert!(read(&r, "/boot/grub/grub.cfg").unwrap().contains(ALL));
    assert!(fix(&r, &mut never, &mut unasked, &plenty).unwrap().ends_with("nothing changed. Restart for it to take effect."));
}

#[test]
fn a_swap_on_a_disk_without_a_resume_word_is_said() {
    let (_d, r) = sd(&format!("quiet root=UUID=1 {ALL}\n"), &[]);
    put(&r, "/proc/swaps", "Filename\n/dev/sda5 partition 1 0 -2\n");
    let (status, said) = kernel_line(&r).unwrap();
    assert!(status == Status::Ok && said.contains("except for where a hibernated system's memory is, which the firmware says"), "{said}");
}

#[test]
fn the_fix_on_grub() {
    let text = format!(
        "GRUB_TIMEOUT=5\nGRUB_CMDLINE_LINUX_DEFAULT='quiet resume=UUID=5 resume=UUID={UUID} resume_offset=7 splash' # mine\n\
         GRUB_CMDLINE_LINUX=\"rd.luks.name=1=labyrinth-root\"\n"
    );
    let (_d, r) = grub(&text);
    assert_eq!(kernel_line(&r).unwrap().0, Status::Warn);
    let done = fix(&r, &mut mkconfig(&r, ""), &mut unasked, &plenty).unwrap();
    assert!(done.contains(&format!("added {ALL}, and resume=/dev/mapper/labyrinth-root instead of")), "{done}");
    let want =
        text.replace(&format!("resume=UUID={UUID}"), "resume=/dev/mapper/labyrinth-root").replace("splash'", &format!("splash {ALL}'"));
    assert_eq!(read(&r, "/etc/default/grub").unwrap(), want);
    assert!(read(&r, "/boot/grub/grub.cfg").unwrap().starts_with("menuentry") && read(&r, "/boot/grub/grub.cfg.new").is_none());
    assert!(fix(&r, &mut never, &mut unasked, &plenty).unwrap().contains("already has the words; nothing changed"));
    // as Labyrinth OS 1.0 wrote it on an encrypted disk
    let line = |resume: &str, more: &str| {
        format!(
            "GRUB_DEFAULT=saved\nGRUB_CMDLINE_LINUX_DEFAULT='usbcore.autosuspend=-1 quiet splash nvidia_drm.modeset=1 nvidia_drm.fbdev=1 \
             rd.luks.name={UUID}=labyrinth-root {resume} resume_offset=533760{more}'\nGRUB_CMDLINE_LINUX=\"\"\n#GRUB_CMDLINE_LINUX=\"old\"\n"
        )
    };
    let (_d, r) = grub(&line(&format!("resume=UUID={UUID}"), ""));
    fix(&r, &mut mkconfig(&r, ""), &mut unasked, &plenty).unwrap();
    assert_eq!(read(&r, "/etc/default/grub").unwrap(), line("resume=/dev/mapper/labyrinth-root", &format!(" {ALL}")));
    // the word in the other line; and none of the two lines says anything about a memory image
    let text = format!("GRUB_CMDLINE_LINUX_DEFAULT=\"\"\nGRUB_CMDLINE_LINUX=\"resume=UUID={UUID}\"\n");
    let (_d, r) = grub(&text);
    fix(&r, &mut mkconfig(&r, ""), &mut unasked, &plenty).unwrap();
    let want = format!("GRUB_CMDLINE_LINUX_DEFAULT=\"{ALL}\"\nGRUB_CMDLINE_LINUX=\"resume=/dev/mapper/labyrinth-root\"\n");
    assert_eq!(read(&r, "/etc/default/grub").unwrap(), want);
    let (_d, r) = grub("GRUB_CMDLINE_LINUX_DEFAULT=\"quiet\"\n");
    fix(&r, &mut mkconfig(&r, ""), &mut unasked, &plenty).unwrap();
    assert_eq!(read(&r, "/etc/default/grub").unwrap(), format!("GRUB_CMDLINE_LINUX_DEFAULT=\"quiet {ALL} noresume\"\n"));
}

#[test]
fn grubs_file_is_as_it_was_when_the_menu_is_not_right() {
    let text = format!("GRUB_CMDLINE_LINUX_DEFAULT=\"quiet resume=UUID={UUID}\"\n");
    let (_d, r) = grub(&text);
    let was = state(&r);
    let refused = |run: Run, free: Free, why: &str| {
        let said = fix(&r, run, &mut unasked, free).unwrap_err();
        assert!(said.contains(why) && state(&r) == was, "{said}");
    };
    refused(&mut |_: &[&str]| 1, &plenty, "grub-mkconfig failed");
    refused(&mut |argv: &[&str]| fs::write(argv[2], "x").map_or(1, |()| 0), &plenty, "wrote no menu entries");
    refused(&mut |argv: &[&str]| fs::write(format!("{}.new", argv[2]), "half").map_or(0, |()| 1), &plenty, "grub-mkconfig failed");
    // a file in /etc/default/grub.d puts the old word there again
    refused(&mut mkconfig(&r, &format!(" resume=UUID={UUID}")), &plenty, "check what the files in /etc/default/grub.d set");
    refused(&mut never, &|_| Some(boot::MORE), "/boot has 1 MB free");
    unit(&r, "srv.mount", "[Mount]\nWhere=/srv");
    put(&r, "/proc/self/mountinfo", &format!("{}31 29 8:3 / /srv rw - ext4 x rw\n", read(&r, "/proc/self/mountinfo").unwrap()));
    refused(&mut never, &plenty, "only because of its partition's type: what's mounted on /srv. ");
    // lines that cannot be read for certain
    for (text, why) in [
        ("GRUB_CMDLINE_LINUX_DEFAULT=quiet\n", "GRUB_CMDLINE_LINUX_DEFAULT's value isn't in quotes"),
        ("GRUB_CMDLINE_LINUX_DEFAULT=\"quiet\"\nGRUB_CMDLINE_LINUX=\"$X\"\n", "GRUB_CMDLINE_LINUX's value uses the shell's"),
    ] {
        let (_d, r) = grub(text);
        let said = fix(&r, &mut never, &mut unasked, &plenty).unwrap_err();
        assert!(said.contains(why) && said.ends_with("nothing changed") && read(&r, "/etc/default/grub").unwrap() == text, "{said}");
        assert_eq!(kernel_line(&r).unwrap().0, Status::Warn);
    }
}

#[test]
fn no_line_where_no_system_is_installed() {
    let (_d, r) = encrypted("archisobasedir=arch quiet\n");
    assert_eq!(kernel_line(&r), None);
}
