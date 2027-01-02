//! The older versions out of the boot menu while the system is hibernated.

use super::super::hidden::{ASKED, HIBERNATING, HIDDEN};
use super::*;
use std::os::unix::fs::MetadataExt;

const OTHERS: [&str; 2] = ["memtest86+.conf", "snapshot-3-linux.conf"];
const UNSOUND: &str = "Reclaimed 12 unused clusters (49152 bytes).";

/// The names in the menu's folder that systemd-boot shows.
fn menu(root: &str) -> Vec<String> {
    names(&at(root, ENTRIES)).into_iter().filter(|n| is_entry(n)).collect()
}

fn hidden_name(name: &str) -> String {
    format!("{ENTRIES}/{name}{HIDDEN}")
}

/// Each file under DIR with its content.
fn content(dir: &str) -> Vec<(String, Vec<u8>)> {
    tree(dir).into_iter().map(|f| (f.clone(), fs::read(format!("{dir}/{f}")).unwrap())).collect()
}

/// A system with the entries of snapshots 3 and 5 in the menu, beside another system's and the memory tester's.
fn with_menu(t: &TempDir) -> (String, Vec<String>) {
    let root = system(t, &[(3, "pre", "pacman -Syu"), (5, "pre", "pacman -S x")]);
    fs::create_dir_all(at(&root, "/run")).unwrap();
    put(&root, "/boot/loader/entries/snapshot-3-linux.conf", b"title Other\nsort-key arch-snapshot-3\nuki /other/linux.efi\n");
    put(&root, "/boot/loader/entries/memtest86+.conf", b"title Memory test\nefi /memtest86+/memtest86x64.efi\n");
    keeper(&root, None, &plenty, &none).sync();
    let menu = menu(&root);
    assert_eq!(menu.len(), 6, "{menu:?}");
    (root, menu)
}

#[test]
fn no_older_version_is_in_the_menu_while_the_system_hibernates() {
    let t = TempDir::new();
    let (root, whole) = with_menu(&t);
    let (images, before) = (tree(&at(&root, "/boot/snapshots")), content(&at(&root, "/boot")));
    let mut k = keeper(&root, None, &plenty, &none);
    k.hide();
    assert_eq!(menu(&root), OTHERS, "another system's entry and the memory tester's stay");
    assert_eq!(k.said, ["4 restore point entries are out of the boot menu while your computer is hibernated"]);
    // a second time (the end of the first never came)
    let all = content(&at(&root, "/boot"));
    k.hide();
    assert_eq!((content(&at(&root, "/boot")), k.said.len()), (all, 1));
    // a sync asked for between that and the hibernation leaves the menu alone
    add_snapshot(&root, 6, "pre", "pacman -Syu", true);
    assert!(k.sync());
    assert_eq!((menu(&root), tree(&at(&root, "/boot/snapshots"))), (OTHERS.map(String::from).to_vec(), images));
    // the system is back: the menu as it was, and the sync that was asked for runs then
    assert!(k.show(), "a sync was asked for");
    assert_eq!((menu(&root), content(&at(&root, "/boot"))), (whole, before));
    assert_eq!(k.said.last().unwrap(), "4 restore point entries are back in the boot menu");
    k.sync();
    assert!(menu(&root).contains(&"snapshot-6-linux-cachyos.conf".to_string()), "{:?}", menu(&root));
    // nobody asked for one
    k.hide();
    assert!(!k.show());
    assert_eq!(names(&at(&root, "/run")), Vec::<String>::new(), "nothing is left of it in /run");
}

#[test]
fn a_start_that_did_not_take_the_system_up_again_brings_them_back() {
    for by_check in [false, true] {
        let t = TempDir::new();
        let (root, whole) = with_menu(&t);
        let image = at(&root, "/boot/snapshots/5-linux-cachyos.efi");
        let made = fs::metadata(&image).unwrap().ino();
        keeper(&root, None, &plenty, &none).hide();
        // /run is empty again, and a snapshot was made at the last moment
        fs::remove_file(at(&root, HIBERNATING)).unwrap();
        let mut k = keeper(&root, None, &plenty, &none);
        if by_check {
            k.check();
        } else {
            assert!(k.sync());
        }
        assert_eq!(menu(&root), whole, "{:?}", k.said);
        assert_eq!(fs::metadata(&image).unwrap().ino(), made, "no image is made again");
    }
}

#[test]
fn a_start_looks_at_the_snapshots_itself_only_when_entries_are_out_of_the_menu() {
    let t = TempDir::new();
    let (root, whole) = with_menu(&t);
    add_snapshot(&root, 6, "pre", "pacman -Syu", true);
    let mut k = keeper(&root, None, &plenty, &none);
    k.check();
    assert_eq!(menu(&root), whole);
    fs::remove_file(at(&root, CHANGED)).expect("the mark, for a run of its own after the start");
    k.hide();
    fs::remove_file(at(&root, HIBERNATING)).unwrap();
    let code = k.check();
    assert!(menu(&root).contains(&"snapshot-6-linux-cachyos.conf".to_string()), "what was asked for went with the memory");
    assert!(!sh::exists(&at(&root, CHANGED)), "it has looked itself");
    // it cannot be done: the exit code says so
    k.hide();
    fs::remove_file(at(&root, HIBERNATING)).unwrap();
    let damaged = Fat::new();
    damaged.finds.replace(vec![UNSOUND; 30]);
    let mut k = Keeper { disk: &damaged, ..keeper(&root, None, &plenty, &none) };
    assert_eq!((code, k.check(), menu(&root)), (0, 1, OTHERS.map(String::from).to_vec()), "{:?}", k.said);
    assert!(
        k.said.iter().any(|s| s.starts_with("not all restore points ") && s.contains(" are back in it: ") && s.contains(UNSOUND)),
        "{:?}",
        k.said
    );
}

#[test]
fn an_entry_that_was_made_anew_since_counts_and_none_comes_back_without_its_image() {
    let t = TempDir::new();
    let (root, whole) = with_menu(&t);
    let entry = "snapshot-5-linux-cachyos.conf";
    let text = fs::read(at(&root, &format!("{ENTRIES}/{entry}"))).unwrap();
    put(&root, &hidden_name(entry), b"title Old\nsort-key labyrinth-snapshot-5\nuki /snapshots/5-linux-cachyos.efi\n");
    // a run that was cut short left these: one without content, and one whose image is gone
    put(&root, &hidden_name("snapshot-8-linux-cachyos.conf"), b"");
    put(&root, &hidden_name("snapshot-9-linux-cachyos.conf"), b"title Old\nsort-key labyrinth-snapshot-9\nuki /snapshots/9-gone.efi\n");
    let mut k = keeper(&root, None, &plenty, &none);
    assert!(!k.show());
    assert_eq!(names(&at(&root, ENTRIES)), whole);
    assert_eq!(fs::read(at(&root, &format!("{ENTRIES}/{entry}"))).unwrap(), text);
    assert_eq!(k.said, Vec::<String>::new(), "none of them came back");
    // the new name was there without content when the power went
    k.hide();
    put(&root, &format!("{ENTRIES}/{entry}"), b"");
    k.show();
    assert_eq!(fs::read(at(&root, &format!("{ENTRIES}/{entry}"))).unwrap(), text);
    assert_eq!(names(&at(&root, ENTRIES)), whole);
}

#[test]
fn another_system_s_stay_out_of_the_menu_and_an_earlier_install_s_go() {
    let t = TempDir::new();
    let (root, whole) = with_menu(&t);
    // the other system on the computer is hibernated
    let other = hidden_name("snapshot-4-linux.conf");
    put(&root, &other, b"title Other\nsort-key arch-snapshot-4\nuki /snapshots/4-linux.efi\n");
    put(&root, "/boot/snapshots/4-linux.efi", b"other");
    // an install before this one, on a boot partition that was kept
    let old = hidden_name("snapshot-90-linux-cachyos.conf");
    put(&root, &old, b"title Old\nsort-key labyrinth-snapshot-90\nuki /snapshots/90-linux-cachyos.efi\n");
    put(&root, "/boot/snapshots/90-linux-cachyos.efi", b"old");
    let mut k = keeper(&root, None, &plenty, &none);
    k.sync();
    assert_eq!(menu(&root), whole);
    assert!(sh::exists(&at(&root, &other)) && sh::exists(&at(&root, "/boot/snapshots/4-linux.efi")), "its image too");
    assert!(!sh::exists(&at(&root, &old)) && !sh::exists(&at(&root, "/boot/snapshots/90-linux-cachyos.efi")));
    k.said.clear();
    assert!(!k.show());
    assert!(sh::exists(&at(&root, &other)));
    assert_eq!(k.said, Vec::<String>::new());
}

#[test]
fn an_image_stays_whose_entry_could_not_come_back() {
    let t = TempDir::new();
    let (root, _) = with_menu(&t);
    let images = content(&at(&root, "/boot/snapshots"));
    let mut k = keeper(&root, None, &plenty, &none);
    k.hide();
    let out = names(&at(&root, ENTRIES));
    fs::remove_file(at(&root, HIBERNATING)).unwrap();
    // the exchange of the first fails, and every one after it; no image can be made for want of room
    let disk = Fat::new();
    disk.fails.set("exchange");
    let mut k = Keeper { disk: &disk, ..keeper(&root, None, &|_| Some(0), &none) };
    k.sync();
    assert_eq!((names(&at(&root, ENTRIES)), content(&at(&root, "/boot/snapshots"))), (out, images), "{:?}", k.said);
    disk.fails.set("-");
    assert!(!k.show());
    assert_eq!(menu(&root).len(), 6);
}

/// A disk on which THEN happens once there are IMAGES images of older versions.
fn once_there_are(root: &str, images: usize, then: impl Fn() + 'static) -> Fat {
    let (dir, disk) = (at(root, FILES), Fat::new());
    let done = std::cell::Cell::new(false);
    *disk.watch.borrow_mut() = Box::new(move || {
        if tree(&dir).iter().filter(|f| f.ends_with(".efi") && sh::non_empty(&format!("{dir}/{f}"))).count() == images
            && !done.replace(true)
        {
            then();
        }
    });
    disk
}

#[test]
fn a_running_sync_adds_nothing_once_the_system_is_about_to_hibernate() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu"), (5, "pre", "pacman -S x")]);
    fs::create_dir_all(at(&root, "/run")).unwrap();
    let mark = at(&root, HIBERNATING);
    let disk = once_there_are(&root, 1, move || fs::write(&mark, "").unwrap());
    Keeper { disk: &disk, ..keeper(&root, None, &plenty, &none) }.sync();
    assert_eq!(menu(&root).len(), 1, "the one that was begun, and no other: {:?}", menu(&root));
    // the others follow once the system is back
    let mut k = keeper(&root, None, &plenty, &none);
    k.hide();
    assert!(k.show(), "the run that was cut short is made up for");
    k.sync();
    assert_eq!(menu(&root).len(), 4, "{:?}", menu(&root));
}

#[test]
fn a_snapshot_made_during_the_last_look_is_not_forgotten() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu")]);
    fs::create_dir_all(at(&root, "/run")).unwrap();
    let (of, mark) = (root.clone(), at(&root, HIBERNATING));
    // (the second is the last that this run makes)
    let disk = once_there_are(&root, 2, move || {
        add_snapshot(&of, 6, "pre", "pacman -Syu", true);
        fs::write(&mark, "").unwrap();
    });
    let mut k = Keeper { disk: &disk, ..keeper(&root, None, &plenty, &none) };
    k.sync();
    assert_eq!(menu(&root).len(), 2, "{:?}", k.said);
    assert!(k.show());
}

#[test]
fn hide_takes_only_whole_entries_of_the_keeper_s() {
    let t = TempDir::new();
    let (root, _) = with_menu(&t);
    // a copy that somebody made, an entry of somebody's own, and one of a run that was cut short
    let ours = b"title Old\nsort-key labyrinth-snapshot-5\nuki /snapshots/5-linux-cachyos.efi\n";
    let left = ["mine.conf", "snapshot-5-linux-cachyos.conf.old", "snapshot-8-linux-cachyos.conf"];
    for (name, text) in left.iter().zip([&ours[..], ours, b""]) {
        put(&root, &format!("{ENTRIES}/{name}"), text);
    }
    let mut k = keeper(&root, None, &plenty, &none);
    k.hide();
    assert!(left.iter().all(|name| sh::exists(&at(&root, &format!("{ENTRIES}/{name}")))), "{:?}", names(&at(&root, ENTRIES)));
    assert!(k.said[0].starts_with("4 restore point entries are out of the boot menu"), "{:?}", k.said);
}

#[test]
fn hide_and_show_change_nothing_on_grub_or_in_an_older_version() {
    for (rel, text) in [("/etc/kernel/cmdline", None), ("/proc/cmdline", Some(OLDER))] {
        let t = TempDir::new();
        let (root, _) = with_menu(&t);
        put(&root, &hidden_name("snapshot-9-linux-cachyos.conf"), b"title Old\nsort-key labyrinth-snapshot-9\n");
        match text {
            Some(text) => put(&root, rel, text.as_bytes()),
            None => fs::remove_file(at(&root, rel)).unwrap(),
        }
        put(&root, HIBERNATING, b"");
        put(&root, ASKED, b"");
        let before = content(&root);
        let mut k = keeper(&root, None, &plenty, &none);
        k.hide();
        assert!(!k.show());
        assert_eq!((content(&root), k.said), (before, vec![]), "{rel}");
    }
}

#[test]
fn what_cannot_be_done_is_said_and_changes_nothing() {
    let t = TempDir::new();
    let (root, whole) = with_menu(&t);
    let before = content(&at(&root, "/boot"));
    let disk = Fat::new();
    let mut k = Keeper { disk: &disk, ..keeper(&root, None, &plenty, &none) };
    let stays = "the restore points stay in the boot menu while your computer is hibernated: ";
    // a /boot that is damaged, and one that cannot be written to
    disk.finds.replace(vec![UNSOUND; 3]);
    k.hide();
    assert!(k.said[0].starts_with(stays) && k.said[0].contains(UNSOUND), "{:?}", k.said);
    disk.fails.set("exchange");
    k.hide();
    assert!(k.said[1].starts_with(stays), "{:?}", k.said);
    disk.fails.set("-");
    assert_eq!((content(&at(&root, "/boot")), k.said.len()), (before, 2));
    // no folder for the mark
    fs::remove_dir_all(at(&root, "/run")).unwrap();
    k.hide();
    assert_eq!(menu(&root), OTHERS, "without the mark too");
    assert!(k.said[2].starts_with(HIBERNATING), "{:?}", k.said);
    k.show();
    assert_eq!(menu(&root), whole);
    // no older version in the menu: nothing to say, and no file check to wait for
    let t = TempDir::new();
    let root = system(&t, &[]);
    let disk = Fat::new();
    let mut k = Keeper { disk: &disk, ..keeper(&root, None, &plenty, &none) };
    fs::create_dir_all(at(&root, "/run")).unwrap();
    k.hide();
    k.show();
    assert_eq!((k.said, disk.asked.take().len()), (vec![], 0));
}

#[test]
fn show_waits_for_nobody_when_hide_gave_up() {
    let t = TempDir::new();
    let (root, whole) = with_menu(&t);
    // `hide` was stopped while it waited for a program that writes to /boot, which has the lock still
    put(&root, HIBERNATING, b"");
    let _locked = boot::lock(&root, &mut || {}, &|| false).unwrap();
    assert!(!keeper(&root, None, &plenty, &none).show());
    assert_eq!((menu(&root), sh::exists(&at(&root, HIBERNATING))), (whole, false));
}

#[test]
fn an_entry_is_there_by_one_of_its_names_whenever_the_power_goes() {
    let t = TempDir::new();
    let (root, whole) = with_menu(&t);
    let disk = Fat::new();
    let dir = at(&root, ENTRIES);
    // (the names that are there stand anywhere)
    disk.has(std::slice::from_ref(&dir));
    disk.torn.take();
    // each of ours is whole by one of its two names, and has its image
    let top = at(&root, "/boot");
    let look = move |locked: bool| {
        let other = fs::File::open(&top).unwrap();
        let taken = || unsafe { libc::flock(other.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0;
        // (a program that another test starts has this one's open files for a moment, and the lock with them)
        while !locked && taken() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(taken(), locked, "no other keeper runs");
        for name in whole.iter().filter(|n| n.ends_with("cachyos.conf") || n.ends_with("lts.conf")) {
            let text = |end: &str| fs::read_to_string(format!("{dir}/{name}{end}")).unwrap_or_default();
            assert!([text(""), text(HIDDEN)].iter().any(|t| t.contains("\nuki /snapshots/") && t.ends_with(".efi\n")), "{name}");
        }
    };
    look(false);
    *disk.watch.borrow_mut() = Box::new(move || look(true));
    let mut k = Keeper { disk: &disk, ..keeper(&root, None, &plenty, &none) };
    for _ in 0..3 {
        k.hide();
        assert_eq!(menu(&root), OTHERS);
        k.show();
        assert_eq!(menu(&root).len(), 6);
    }
    let odd = [disk.torn.take(), disk.unseen.take(), disk.twice.take()].concat();
    assert_eq!(odd, Vec::<String>::new(), "each name is on the disk whole or not at all, where it is seen, and once");
}
