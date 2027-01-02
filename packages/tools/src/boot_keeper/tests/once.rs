use super::super::once::Once;
use super::*;
use serde_json::{json, Value};

const ONE_SHOT: &str = "/sys/firmware/efi/efivars/LoaderEntryOneShot-4a67b082-0a4c-41cf-b6c7-440b29bb8c4f";
const MADE: &str = "/run/labyrinth-start-once.json";
const LOCK: &str = "/run/labyrinth-start-once.lock";
/// The header of a disk that a password opens.
const PLAIN: &str = r#"{"keyslots":{"0":{}},"tokens":{}}"#;
/// The runs that ask how the disk is opened (`password`).
const DISKS: [&str; 2] = ["lsblk ", "cryptsetup "];

/// A system with two older versions in the menu, 7 and 5, and a restore point of Settings' (6), which has no entry.
fn menu(t: &TempDir) -> String {
    let root = system(t, &[(5, "pre", "pacman -Syu"), (6, "single", "Restore point made in Settings"), (7, "pre", "pacman -S foo")]);
    assert!(keeper(&root, None, &plenty, &none).sync());
    assert_eq!(names(&at(&root, ENTRIES)).len(), 4, "two kernels each");
    put(&root, "/proc/sys/kernel/osrelease", b"6.18.1-2-cachyos\n");
    put(&root, "/usr/lib/modules/6.18.1-2-cachyos/pkgbase", b"linux-cachyos\n");
    fs::create_dir_all(at(&root, "/run")).unwrap();
    root
}

/// What the firmware has for the next start.
fn next(root: &str) -> Option<String> {
    Some(efi_string(&fs::read(at(root, ONE_SHOT)).ok()?).unwrap())
}

/// WORK with the system at ROOT, whose swap holds FOUND and whose disk has the LUKS HEADER; the firmware takes what it is given when it
/// WRITES. The result, and the programs that ran but for `DISKS`.
fn with<T>(root: &str, found: Found, header: &str, writes: bool, work: impl FnOnce(&Once) -> T) -> (T, Vec<String>) {
    let log = RefCell::new(vec![]);
    let run = |argv: &[&str]| -> (i32, String) {
        let line = argv.join(" ");
        if !DISKS.iter().any(|d| line.starts_with(d)) {
            log.borrow_mut().push(line);
        }
        match argv {
            ["bootctl", "set-oneshot", _] if !writes => (1, String::new()),
            ["bootctl", "set-oneshot", ""] => (fs::remove_file(at(root, ONE_SHOT)).is_err() as i32, String::new()),
            ["bootctl", "set-oneshot", entry] => {
                put(root, ONE_SHOT, &efi_variable(entry));
                (0, String::new())
            }
            ["lsblk", "-snrpo", "NAME,FSTYPE", device] => (0, format!("{device} btrfs\n/dev/vda2 crypto_LUKS\n/dev/vda \n")),
            ["cryptsetup", "luksDump", "--dump-json-metadata", "/dev/vda2"] => (0, header.to_string()),
            other => panic!("{other:?}"),
        }
    };
    let look = |device: &str, system: &str| {
        assert_eq!((device, system), ("/dev/disk/by-uuid/1", "@"), "the system that runs");
        found.clone()
    };
    let done = work(&Once { root: root.to_string(), look: &look, run: &run });
    (done, log.into_inner())
}

/// WORK, which the system at ROOT runs in the middle of its own work, in another thread: by the time that this goes on, it has ended, or had
/// half a second for that.
fn meanwhile(root: &str, work: fn(&str) -> Result<(), String>) -> std::thread::JoinHandle<Result<(), String>> {
    let root = root.to_string();
    let other = std::thread::spawn(move || work(&root));
    for _ in 0..50 {
        if other.is_finished() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    other
}

fn cancel(root: &str) -> Result<(), String> {
    with(root, Found::Nothing, PLAIN, true, |o| o.cancel()).0
}

/// A choice is in the firmware and in memory. Who has changed one of them lets nobody else in before the other one is changed too.
#[test]
fn two_at_once_come_one_after_the_other() {
    // WORK, in which the firmware takes what it is given, and OTHER comes right BEFORE or after that
    let both = |root: &str, before: bool, work: &dyn Fn(&Once) -> Result<(), String>, other: fn(&str) -> Result<(), String>| {
        let second = RefCell::new(None);
        let run = |argv: &[&str]| -> (i32, String) {
            let ["bootctl", "set-oneshot", entry] = argv else { return (0, String::new()) };
            let start = || *second.borrow_mut() = Some(meanwhile(root, other));
            if before {
                start();
            }
            match *entry {
                "" => fs::remove_file(at(root, ONE_SHOT)).unwrap_or_default(),
                entry => put(root, ONE_SHOT, &efi_variable(entry)),
            }
            if !before {
                start();
            }
            (0, String::new())
        };
        let first = work(&Once { root: root.to_string(), look: &|_, _| Found::Nothing, run: &run });
        (first, second.take().unwrap().join().unwrap())
    };
    let t = TempDir::new();
    let root = menu(&t);
    // taken back while it is made: it is made first
    assert_eq!(both(&root, true, &|o| o.choose(7), cancel), (Ok(()), Ok(())));
    assert_eq!((next(&root), &list(&root)["chosen"], sh::exists(&at(&root, MADE))), (None, &Value::Null, false));
    // another one while it is made: the last one is what starts, and is shown
    assert_eq!(both(&root, true, &|o| o.choose(7), |root| choose(root, 5)), (Ok(()), Ok(())));
    assert_eq!((next(&root).as_deref(), &list(&root)["chosen"]), (Some("snapshot-5-linux-cachyos.conf"), &json!(5)));
    // made while one is taken back
    assert_eq!(both(&root, false, &|o| o.cancel(), |root| choose(root, 7)), (Ok(()), Ok(())));
    assert_eq!((next(&root).as_deref(), &list(&root)["chosen"]), (Some("snapshot-7-linux-cachyos.conf"), &json!(7)));
    // a rollback comes to its end while one is made
    let rolled_back = |root: &str| with(root, Found::Nothing, PLAIN, true, |o| o.rolled_back()).0.map(|had| assert!(had));
    cancel(&root).unwrap();
    assert_eq!(both(&root, true, &|o| o.choose(7), rolled_back), (Ok(()), Ok(())));
    assert_eq!((next(&root), &list(&root)["chosen"]), (None, &Value::Null));
    let mode = fs::metadata(at(&root, LOCK)).unwrap().mode();
    assert_eq!(mode & 0o777, 0o600, "nobody else can hold it");
}

/// The rollback has said what the next start is. It goes by what the firmware has.
#[test]
fn a_rollback_takes_an_older_version_out_of_the_firmware() {
    let t = TempDir::new();
    let root = menu(&t);
    let rolled_back = |writes: bool| with(&root, Found::Nothing, PLAIN, writes, |o| o.rolled_back());
    let theirs = "auto-Windows.conf";
    assert_eq!(rolled_back(true), (Ok(false), vec![]), "nothing was chosen");
    choose(&root, 7).unwrap();
    assert_eq!(rolled_back(true), (Ok(true), vec!["bootctl set-oneshot ".to_string()]));
    assert_eq!((next(&root), sh::exists(&at(&root, MADE))), (None, false));
    // what was there before comes back
    put(&root, ONE_SHOT, &efi_variable(theirs));
    choose(&root, 7).unwrap();
    assert_eq!(rolled_back(true), (Ok(true), vec![format!("bootctl set-oneshot {theirs}")]));
    // another program's stays
    assert_eq!((rolled_back(true), next(&root).as_deref()), ((Ok(false), vec![]), Some(theirs)));
    for other in ["snapshot-7.conf", "snapshot-x-linux.conf", "labyrinth-linux-cachyos.efi"] {
        put(&root, ONE_SHOT, &efi_variable(other));
        assert_eq!((rolled_back(true), next(&root).as_deref()), ((Ok(false), vec![]), Some(other)));
    }
    // chosen in the menu's own way, and the restart took the note of this program away: none of the two older versions starts
    put(&root, ONE_SHOT, &efi_variable("snapshot-5-linux-cachyos.conf"));
    choose(&root, 7).unwrap();
    assert_eq!((rolled_back(true).0, next(&root)), (Ok(true), None));
    choose(&root, 7).unwrap();
    fs::remove_file(at(&root, MADE)).unwrap();
    assert_eq!((rolled_back(true).0, next(&root)), (Ok(true), None));
    // the firmware keeps it: that is said, and it can still be taken back
    choose(&root, 7).unwrap();
    assert!(rolled_back(false).0.is_err());
    assert_eq!(list(&root)["chosen"], 7);
    // so is one that cannot be done alone, but only when there is a choice
    fs::remove_file(at(&root, LOCK)).unwrap();
    fs::create_dir(at(&root, LOCK)).unwrap();
    assert!(rolled_back(true).0.is_err() && next(&root).is_some());
    fs::remove_file(at(&root, ONE_SHOT)).unwrap();
    assert_eq!(rolled_back(true), (Ok(false), vec![]));
}

/// A `sync` by K, the keeper of the system at ROOT, whose firmware takes what it is given. What it said.
fn synced(root: &str, k: Keeper) -> Vec<String> {
    let tidy = |waiting: &[String]| with(root, Found::Nothing, PLAIN, true, |o| o.tidy(waiting)).0;
    let mut k = Keeper { tidy: &tidy, ..k };
    k.sync();
    k.said
}

fn list(root: &str) -> Value {
    serde_json::from_str(&with(root, Found::Nothing, PLAIN, true, |o| o.list()).0).unwrap()
}

fn choose(root: &str, n: u64) -> Result<(), String> {
    with(root, Found::Nothing, PLAIN, true, |o| o.choose(n)).0
}

#[test]
fn a_restore_point_with_an_entry_is_chosen_for_the_next_start_and_taken_back() {
    let t = TempDir::new();
    let root = menu(&t);
    assert_eq!(list(&root), json!({ "points": [7, 5], "why": null, "chosen": null, "password": false }));
    let (done, ran) = with(&root, Found::Nothing, PLAIN, true, |o| o.choose(5));
    assert_eq!((done, ran), (Ok(()), vec!["bootctl set-oneshot snapshot-5-linux-cachyos.conf".to_string()]));
    assert_eq!(next(&root).as_deref(), Some("snapshot-5-linux-cachyos.conf"));
    assert_eq!(list(&root)["chosen"], 5);
    // another one in its place
    assert_eq!(choose(&root, 7), Ok(()));
    assert_eq!(list(&root)["chosen"], 7);
    let (done, ran) = with(&root, Found::Nothing, PLAIN, true, |o| o.cancel());
    assert_eq!((done, ran), (Ok(()), vec!["bootctl set-oneshot ".to_string()]));
    assert_eq!((next(&root), sh::exists(&at(&root, MADE))), (None, false));
    assert_eq!(list(&root)["chosen"], Value::Null);
}

/// polkit looks at the first word alone, and lets two of them through without a question.
#[test]
fn a_call_with_any_other_words_does_nothing() {
    for words in
        ["", "7", "list 7", "list list", "cancel 7", "cancel cancel", "set", "set x", "set -7", "set 7 7", "--grub list", "-h list"]
    {
        let words: Vec<String> = words.split_whitespace().map(String::from).collect();
        assert_eq!(super::super::once::main(&words), 2, "{words:?}");
    }
}

#[test]
fn a_restore_point_without_an_entry_is_not_offered_and_not_taken() {
    let t = TempDir::new();
    let root = menu(&t);
    for n in [6, 1, 0, 77] {
        assert_eq!(choose(&root, n), Err("This restore point isn't in the boot menu.".into()), "{n}");
    }
    // its image is gone, its snapshot is gone, its entry names another image, another system's entry
    fs::remove_file(at(&root, "/boot/snapshots/7-linux-cachyos.efi")).unwrap();
    assert_eq!(list(&root)["points"], json!([7, 5]), "the other kernel's is there");
    fs::remove_file(at(&root, "/boot/snapshots/7-linux-cachyos-lts.efi")).unwrap();
    assert_eq!(list(&root)["points"], json!([5]));
    fs::remove_dir_all(at(&root, "/.snapshots/5")).unwrap();
    assert_eq!(list(&root), json!({ "points": [], "why": null, "chosen": null, "password": false }));
    let t = TempDir::new();
    let root = menu(&t);
    let edit = |n: u64, from: &str, to: &str| {
        for base in ["linux-cachyos", "linux-cachyos-lts"] {
            let file = at(&root, &format!("/boot/loader/entries/snapshot-{n}-{base}.conf"));
            let text = fs::read_to_string(&file).unwrap();
            assert!(text.contains(from));
            fs::write(file, text.replace(from, to)).unwrap();
        }
    };
    edit(7, "/snapshots/7-", "/snapshots/5-");
    edit(5, "sort-key labyrinth-", "sort-key other-");
    assert_eq!(list(&root)["points"], json!([]));
    assert!(next(&root).is_none());
}

#[test]
fn it_starts_with_the_kernel_that_runs_now_or_else_with_the_main_one() {
    let t = TempDir::new();
    let root = menu(&t);
    put(&root, "/usr/lib/modules/6.18.1-2-cachyos/pkgbase", b"linux-cachyos-lts\n");
    choose(&root, 7).unwrap();
    assert_eq!(next(&root).as_deref(), Some("snapshot-7-linux-cachyos-lts.conf"));
    // an update took the running kernel's folder away, or the restore point has no such kernel
    for base in [None, Some("linux-zen\n")] {
        match base {
            None => fs::remove_dir_all(at(&root, "/usr/lib/modules/6.18.1-2-cachyos")).unwrap(),
            Some(base) => put(&root, "/usr/lib/modules/6.18.1-2-cachyos/pkgbase", base.as_bytes()),
        }
        choose(&root, 7).unwrap();
        assert_eq!(next(&root).as_deref(), Some("snapshot-7-linux-cachyos.conf"), "{base:?}");
    }
}

#[test]
fn what_another_program_chose_stays() {
    let t = TempDir::new();
    let root = menu(&t);
    let theirs = "auto-Windows.conf";
    put(&root, ONE_SHOT, &efi_variable(theirs));
    // nothing was chosen here
    assert_eq!(with(&root, Found::Nothing, PLAIN, true, |o| o.cancel()), (Ok(()), vec![]));
    assert_eq!((next(&root).as_deref(), &list(&root)["chosen"]), (Some(theirs), &Value::Null));
    // chosen before: it comes back, also after a second choice here
    choose(&root, 7).unwrap();
    choose(&root, 5).unwrap();
    with(&root, Found::Nothing, PLAIN, true, |o| o.cancel()).0.unwrap();
    assert_eq!(next(&root).as_deref(), Some(theirs));
    // chosen since
    choose(&root, 7).unwrap();
    put(&root, ONE_SHOT, &efi_variable(theirs));
    assert_eq!(list(&root)["chosen"], Value::Null);
    assert_eq!(with(&root, Found::Nothing, PLAIN, true, |o| o.cancel()), (Ok(()), vec![]));
    assert_eq!((next(&root).as_deref(), sh::exists(&at(&root, MADE))), (Some(theirs), false));
}

#[test]
fn a_choice_whose_restore_point_was_deleted_since_is_not_shown_and_can_be_taken_back() {
    let t = TempDir::new();
    let root = menu(&t);
    choose(&root, 7).unwrap();
    fs::remove_dir_all(at(&root, "/.snapshots/7")).unwrap();
    keeper(&root, None, &plenty, &none).sync();
    assert_eq!((&list(&root)["points"], &list(&root)["chosen"]), (&json!([5]), &Value::Null));
    assert_eq!(next(&root).as_deref(), Some("snapshot-7-linux-cachyos.conf"), "systemd-boot finds no such entry and starts the system");
    with(&root, Found::Nothing, PLAIN, true, |o| o.cancel()).0.unwrap();
    assert_eq!(next(&root), None);
}

/// The keeper has made the menu follow the snapshots.
#[test]
fn a_choice_whose_entry_has_left_the_menu_is_taken_back() {
    let theirs = "auto-Windows.conf";
    let tidy = |root: &str, writes: bool| with(root, Found::Nothing, PLAIN, writes, |o| o.tidy(&[]));
    let state = |root: &str| (next(root), list(root)["chosen"].clone(), sh::exists(&at(root, MADE)));
    let chosen = "snapshot-5-linux-cachyos.conf";
    let t = TempDir::new();
    let root = menu(&t);
    assert_eq!(tidy(&root, true), (None, vec![]), "nothing was chosen");
    // what is in the menu stays, also when the keeper has been through it
    choose(&root, 5).unwrap();
    keeper(&root, None, &plenty, &none).sync();
    assert_eq!(tidy(&root, true), (None, vec![]));
    assert_eq!(state(&root), (Some(chosen.into()), json!(5), true));
    // a package was installed: 5 is the older one of the two, and leaves the menu
    add_snapshot(&root, 8, "pre", "pacman -S bar", true);
    keeper(&root, None, &plenty, &none).sync();
    assert_eq!(list(&root)["points"], json!([8, 7]));
    // (the system is about to hibernate: its entries are out of the menu for that long)
    put(&root, crate::boot_keeper::hidden::HIBERNATING, b"");
    assert_eq!(tidy(&root, true), (None, vec![]));
    fs::remove_file(at(&root, crate::boot_keeper::hidden::HIBERNATING)).unwrap();
    // a firmware that does not take it: said, and the next run tries again
    let (said, ran) = tidy(&root, false);
    assert!(
        said.is_some_and(
            |m| m.starts_with("Restore point 5 was chosen") && m.contains("didn't save the change, so your normal system starts unless")
        ),
        "{ran:?}"
    );
    assert_eq!(state(&root), (Some(chosen.into()), Value::Null, true));
    let (said, ran) = tidy(&root, true);
    assert!(said.is_some_and(|m| m.starts_with("Restore point 5 was chosen") && m.ends_with("Your normal system starts instead.")));
    assert_eq!((ran, state(&root)), (vec!["bootctl set-oneshot ".to_string()], (None, Value::Null, false)));
    assert_eq!(tidy(&root, true), (None, vec![]), "once");
    // what was there before comes back, and what another program chose since stays
    for since in [false, true] {
        put(&root, ONE_SHOT, &efi_variable(theirs));
        choose(&root, 7).unwrap();
        fs::remove_file(at(&root, &format!("{ENTRIES}/snapshot-7-linux-cachyos.conf"))).unwrap();
        if since {
            put(&root, ONE_SHOT, &efi_variable(theirs));
        }
        let said = tidy(&root, true).0;
        assert_eq!(said.is_some(), !since);
        assert!(said.is_none_or(|m| m.ends_with(&format!("What was set before it starts instead: {theirs}."))));
        assert_eq!(next(&root).as_deref(), Some(theirs));
        keeper(&root, None, &plenty, &none).sync();
    }
    // an older version from before comes back only while it can start, or may again
    cancel(&root).unwrap();
    let before = "snapshot-7-linux-cachyos.conf";
    for (gone, waiting, back) in [(&[8][..], "", true), (&[8, 7], "snapshot-7-", true), (&[8, 7], "", false)] {
        put(&root, ONE_SHOT, &efi_variable(before));
        choose(&root, 8).unwrap();
        for n in gone {
            fs::remove_file(at(&root, &format!("{ENTRIES}/snapshot-{n}-linux-cachyos.conf"))).unwrap();
        }
        let waiting: Vec<String> = Some(waiting.to_string()).into_iter().filter(|w| !w.is_empty()).collect();
        let said = with(&root, Found::Nothing, PLAIN, true, |o| o.tidy(&waiting)).0.unwrap();
        let end =
            if back { format!("What was set before it starts instead: {before}.") } else { "Your normal system starts instead.".into() };
        assert!(said.ends_with(&end), "{said}");
        assert_eq!(next(&root).as_deref(), back.then_some(before));
        keeper(&root, None, &plenty, &none).sync();
    }
}

/// A /boot whose file check does not end is not changed, so the entry of a snapshot that was deleted stays there. It can't start.
#[test]
fn a_choice_that_was_deleted_is_taken_back_also_when_boot_cannot_be_checked() {
    let t = TempDir::new();
    let root = menu(&t);
    let endless = Fat::new();
    endless.no_end.set(true);
    let sync = || synced(&root, Keeper { disk: &endless, ..keeper(&root, None, &plenty, &none) });
    choose(&root, 7).unwrap();
    // (what snapper leaves of the newest one)
    fs::remove_dir_all(at(&root, "/.snapshots/7")).unwrap();
    fs::create_dir(at(&root, "/.snapshots/7")).unwrap();
    let said = sync();
    let gone = "Restore point 7 was chosen for the next restart, but it was deleted. Your normal system starts instead.";
    assert!(said.iter().any(|m| m == gone), "{said:#?}");
    assert_eq!((next(&root), sh::exists(&at(&root, MADE))), (None, false));
    assert!(sh::exists(&at(&root, &format!("{ENTRIES}/snapshot-7-linux-cachyos.conf"))));
    // one that is there stays, also when the menu cannot be read and it is not one of the two newest any more
    choose(&root, 5).unwrap();
    add_snapshot(&root, 8, "pre", "pacman -S bar", true);
    add_snapshot(&root, 9, "pre", "pacman -S baz", true);
    fs::rename(at(&root, ENTRIES), at(&root, "/away")).unwrap();
    let said = sync();
    assert_eq!(next(&root).as_deref(), Some("snapshot-5-linux-cachyos.conf"), "{said:#?}");
}

/// A keeper that can't make the images takes every entry out, and the run after it makes them anew. While its own package is updated, which
/// has one of its files missing for a moment, they stay.
#[test]
fn a_choice_waits_for_an_entry_that_comes_back() {
    let t = TempDir::new();
    let root = menu(&t);
    keys(&root, OURS);
    let sign = sbctl(&root);
    let both = |n: u64| format!("snapshot-{n}-linux-cachyos.conf snapshot-{n}-linux-cachyos-lts.conf");
    let run = |own: crate::own_disk::Find, free: &dyn Fn(&str) -> Option<u64>| {
        let tidy = |waiting: &[String]| with(&root, Found::Nothing, PLAIN, true, |o| o.tidy(waiting)).0;
        let mut k = Keeper { own, tidy: &tidy, ..keeper(&root, Some(&sign), free, &none) };
        let done = k.sync();
        (done, k.waiting.map(|waiting| waiting.join(" ")), list(&root)["chosen"].clone(), next(&root).is_some(), k.said)
    };
    run(|_, _| Ok(None), &plenty);
    choose(&root, 5).unwrap();
    let missing = |_: &str, _: &str| Err(crate::own_disk::Refused { why: "own-disk: No such file or directory".into(), for_now: true });
    let (done, waiting, chosen, kept, said) = run(missing, &plenty);
    assert_eq!((done, waiting, chosen, kept), (true, Some(String::new()), json!(5), true), "{said:#?}");
    let (done, waiting, chosen, kept, said) = run(|_, _| Err("the disk has two keys".into()), &plenty);
    assert_eq!((done, waiting, chosen, kept), (true, Some(format!("{} {}", both(7), both(5))), Value::Null, true), "{said:#?}");
    let (done, waiting, chosen, kept, said) = run(|_, _| Ok(None), &plenty);
    assert_eq!((done, waiting, chosen, kept), (true, Some(String::new()), json!(5), true), "{said:#?}");
    // nobody knows how much room there is
    fs::remove_file(at(&root, &format!("{ENTRIES}/{}", entry_name(5, "linux-cachyos")))).unwrap();
    let (_, waiting, chosen, kept, said) = run(|_, _| Ok(None), &|_| None);
    assert_eq!((waiting, chosen, kept), (Some(entry_name(5, "linux-cachyos")), Value::Null, true), "{said:#?}");
    assert_eq!(run(|_, _| Ok(None), &plenty).2, json!(5));
    // one that has to go for want of room does not come back
    fs::remove_file(at(&root, &format!("{ENTRIES}/snapshot-5-linux-cachyos.conf"))).unwrap();
    let (_, waiting, chosen, kept, said) = run(|_, _| Ok(None), &|_| Some(0));
    assert_eq!((waiting, chosen, kept), (Some(String::new()), Value::Null, false), "{said:#?}");
    assert!(said.last().is_some_and(|m| m.starts_with("Restore point 5 was chosen")), "{said:#?}");
    // nor does it wait for another kernel's entry, which cannot be made
    run(|_, _| Ok(None), &plenty);
    choose(&root, 5).unwrap();
    for base in ["linux-cachyos", "linux-cachyos-lts"] {
        fs::remove_file(at(&root, &format!("{ENTRIES}/snapshot-5-{base}.conf"))).unwrap();
    }
    let lts = format!("{}{}/initramfs-linux-cachyos-lts.img", at(&root, "/.snapshots/5/snapshot"), boot::IMAGES);
    let image = fs::read(&lts).unwrap();
    fs::remove_file(&lts).unwrap();
    let (_, waiting, _, kept, said) = run(|_, _| Ok(None), &|_| Some(0));
    assert_eq!((waiting.as_deref(), kept), (Some("snapshot-5-linux-cachyos-lts.conf"), false), "{said:#?}");
    fs::write(&lts, image).unwrap();
    run(|_, _| Ok(None), &plenty);
    // one without a command line has no kernel that could be named: all of it waits
    choose(&root, 5).unwrap();
    fs::remove_file(at(&root, "/.snapshots/5/snapshot/etc/kernel/cmdline")).unwrap();
    let (_, waiting, _, kept, said) = run(|_, _| Ok(None), &plenty);
    assert_eq!((waiting.as_deref(), kept), (Some("snapshot-5-"), true), "{said:#?}");
    // nothing was looked at: nothing is taken back
    choose(&root, 7).unwrap();
    fs::rename(at(&root, "/.snapshots"), at(&root, "/away")).unwrap();
    let (_, waiting, _, kept, said) = run(|_, _| Ok(None), &plenty);
    assert_eq!((waiting, kept), (None, true), "{said:#?}");
}

/// Nor is a choice lost when /boot takes no more writes for now: the next run may make its entry.
#[test]
fn a_choice_waits_when_the_entry_cannot_be_written() {
    for (fails, spared) in [("exchange 5-", 0), ("exchange snapshot-5-", 0), ("settle", 1)] {
        let t = TempDir::new();
        let root = menu(&t);
        choose(&root, 5).unwrap();
        fs::remove_file(at(&root, &format!("{ENTRIES}/snapshot-5-linux-cachyos.conf"))).unwrap();
        let disk = Fat::new();
        disk.fails.set(fails);
        disk.spared.set(spared);
        let said = synced(&root, Keeper { disk: &disk, ..keeper(&root, None, &plenty, &none) });
        assert_eq!((&list(&root)["chosen"], next(&root).is_some()), (&Value::Null, true), "{fails}: {said:#?}");
        let said = synced(&root, keeper(&root, None, &plenty, &none));
        assert_eq!((&list(&root)["chosen"], next(&root).is_some()), (&json!(5), true), "{fails}: {said:#?}");
    }
}

/// Another keeper could build the entry anew, so none gets to /boot before the look at the choice is done. Another program can be making a
/// choice: that is waited for, and then it is looked again.
#[test]
fn a_choice_is_looked_at_while_nobody_else_changes_anything() {
    let t = TempDir::new();
    let root = menu(&t);
    let free = || {
        let other = fs::File::open(at(&root, boot::BOOT)).unwrap();
        unsafe { libc::flock(other.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
    };
    let looked = Cell::new(0);
    let tidy = |_: &[String]| {
        looked.set(looked.get() + 1);
        assert!(!free(), "another keeper could change the menu now");
        None
    };
    assert!(Keeper { tidy: &tidy, ..keeper(&root, None, &plenty, &none) }.sync());
    assert_eq!(looked.get(), 1);
    choose(&root, 5).unwrap();
    let (entry, away) = (at(&root, &format!("{ENTRIES}/snapshot-5-linux-cachyos.conf")), at(&root, "/away"));
    fs::rename(&entry, &away).unwrap();
    let other = fs::File::open(at(&root, LOCK)).unwrap();
    assert_eq!(unsafe { libc::flock(other.as_raw_fd(), libc::LOCK_EX) }, 0);
    let look = std::thread::spawn({
        let root = root.clone();
        move || with(&root, Found::Nothing, PLAIN, true, |o| o.tidy(&[]))
    });
    std::thread::sleep(Duration::from_millis(200));
    assert!(!look.is_finished());
    fs::rename(&away, &entry).unwrap();
    drop(other);
    assert_eq!(look.join().unwrap(), (None, vec![]));
    assert_eq!((next(&root).is_some(), &list(&root)["chosen"]), (true, &json!(5)));
}

/// A rollback moves the snapshots into the system that starts next, and the running system's keeper runs then. The entries are still there,
/// and so is the choice: the rollback takes it back itself, or leaves it when it fails.
#[test]
fn a_rollback_decides_on_the_choice_itself() {
    let t = TempDir::new();
    let root = menu(&t);
    choose(&root, 5).unwrap();
    let (here, away) = (at(&root, "/.snapshots"), at(&root, "/away"));
    put(&root, PENDING, b"");
    fs::rename(&here, &away).unwrap();
    keeper(&root, None, &plenty, &none).sync();
    assert_eq!(with(&root, Found::Nothing, PLAIN, true, |o| o.tidy(&[])), (None, vec![]));
    fs::rename(&away, &here).unwrap();
    fs::remove_file(at(&root, PENDING)).unwrap();
    assert_eq!((next(&root).as_deref(), &list(&root)["chosen"]), (Some("snapshot-5-linux-cachyos.conf"), &json!(5)));
}

/// The keeper makes room one kernel after the other, so the other kernel's entry of the same restore point can still be there.
#[test]
fn what_is_chosen_is_one_kernel_of_a_restore_point() {
    let t = TempDir::new();
    let root = menu(&t);
    choose(&root, 5).unwrap();
    fs::remove_file(at(&root, &format!("{ENTRIES}/snapshot-5-linux-cachyos.conf"))).unwrap();
    assert_eq!((&list(&root)["points"], &list(&root)["chosen"]), (&json!([7, 5]), &Value::Null), "systemd-boot starts the system");
    assert!(with(&root, Found::Nothing, PLAIN, true, |o| o.tidy(&[])).0.is_some());
    assert_eq!(next(&root), None);
    choose(&root, 5).unwrap();
    assert_eq!((next(&root).as_deref(), &list(&root)["chosen"]), (Some("snapshot-5-linux-cachyos-lts.conf"), &json!(5)));
}

#[test]
fn a_firmware_that_takes_nothing_is_said() {
    let t = TempDir::new();
    let root = menu(&t);
    let none = with(&root, Found::Nothing, PLAIN, false, |o| o.choose(7)).0;
    assert_eq!(none, Err("Your computer's firmware didn't save the choice.".into()));
    assert!(!sh::exists(&at(&root, MADE)) && next(&root).is_none());
    choose(&root, 7).unwrap();
    assert!(with(&root, Found::Nothing, PLAIN, false, |o| o.cancel()).0.is_err());
    assert_eq!(list(&root)["chosen"], 7, "it is still shown");
    // a second choice that does not get in: the first one is what starts, so it is shown and can be taken back
    assert!(with(&root, Found::Nothing, PLAIN, false, |o| o.choose(5)).0.is_err());
    assert_eq!(list(&root)["chosen"], 7);
    with(&root, Found::Nothing, PLAIN, true, |o| o.cancel()).0.unwrap();
    assert_eq!((next(&root), list(&root)["chosen"].clone()), (None, Value::Null));
}

#[test]
fn nothing_can_be_started_while_the_system_waits_for_something() {
    let t = TempDir::new();
    let root = menu(&t);
    let refused = |found: Found, why: &str| {
        let (said, _) = with(&root, found.clone(), PLAIN, true, |o| o.list());
        let said: Value = serde_json::from_str(&said).unwrap();
        assert!(said["why"].as_str().is_some_and(|w| w.contains(why)), "{why}: {said}");
        assert_eq!(said["points"], json!([7, 5]));
        let (done, ran) = with(&root, found, PLAIN, true, |o| o.choose(7));
        assert_eq!((done, ran), (Err(said["why"].as_str().unwrap().into()), vec![]), "{why}");
    };
    for (file, why) in [
        (PENDING, "when it restarts"),
        ("/var/lib/pacman/db.lck", "being installed"),
        (crate::kernel_modules::REPLACED, "An update is waiting for a restart"),
    ] {
        put(&root, file, b"");
        refused(Found::Nothing, why);
        fs::remove_file(at(&root, file)).unwrap();
    }
    refused(image(), "was hibernated");
    // systemd's note names a disk that is not there
    put(&root, &format!("/sys/firmware/efi/efivars/{NOTE}"), &efi_variable(&note("labyrinth")));
    refused(Found::Nothing, "Couldn't check whether");
    fs::remove_file(at(&root, &format!("/sys/firmware/efi/efivars/{NOTE}"))).unwrap();
    put(&root, "/proc/cmdline", OLDER.as_bytes());
    refused(Found::Nothing, "already using a restore point");
    put(&root, "/proc/cmdline", NORMAL.as_bytes());
    // (an older version goes on with a swap that cannot be read, so this is no reason)
    assert_eq!(with(&root, Found::Unknown("the swap is encrypted".into()), PLAIN, true, |o| o.choose(7)).0, Ok(()));
}

#[test]
fn a_choice_can_be_taken_back_while_the_system_waits_for_something() {
    let t = TempDir::new();
    let root = menu(&t);
    choose(&root, 7).unwrap();
    put(&root, "/var/lib/pacman/db.lck", b"");
    assert_eq!(list(&root)["chosen"], 7);
    with(&root, Found::Nothing, PLAIN, true, |o| o.cancel()).0.unwrap();
    assert_eq!(next(&root), None);
}

#[test]
fn a_disk_that_the_tpm_opens_only_for_the_system_s_own_image_may_ask() {
    let t = TempDir::new();
    let root = menu(&t);
    let token = |words: &str| {
        format!(r#"{{"keyslots":{{"0":{{}},"1":{{}}}},"tokens":{{"0":{{"type":"systemd-tpm2","keyslots":["1"],{words}}}}}}}"#)
    };
    for (header, asks) in [
        (token(r#""tpm2-pcrs":[7]"#), false),
        (token(r#""tpm2-pcrs":[0,7,14,15]"#), false),
        (token(r#""tpm2-pcrs":[7,11]"#), true),
        (token(r#""tpm2-pcrs":[4]"#), true),
        (token(r#""tpm2-pcrs":[7],"tpm2_pubkey_pcrs":[11]"#), true),
        (token(r#""tpm2-pcrs":[],"tpm2_pcrlock":true"#), true),
        (r#"{"keyslots":{"0":{}},"tokens":{}}"#.into(), false),
        (r#"{"tokens":{"0":{"type":"systemd-recovery","tpm2-pcrs":[11]}}}"#.into(), false),
        (r#"{"tokens":{"0":{"type":"clevis","keyslots":["1"]}}}"#.into(), true),
        // what cannot be read may
        ("not a header".into(), true),
    ] {
        let said: Value = serde_json::from_str(&with(&root, Found::Nothing, &header, true, |o| o.list()).0).unwrap();
        assert_eq!(said["password"], asks, "{header}");
    }
}
