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
        assert_eq!(choose(&root, n), Err("The boot menu has no entry of this restore point.".into()), "{n}");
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

#[test]
fn a_firmware_that_takes_nothing_is_said() {
    let t = TempDir::new();
    let root = menu(&t);
    let none = with(&root, Found::Nothing, PLAIN, false, |o| o.choose(7)).0;
    assert_eq!(none, Err("The computer's firmware did not take the choice.".into()));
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
        (PENDING, "changes to another restore point"),
        ("/var/lib/pacman/db.lck", "being installed"),
        (crate::kernel_modules::REPLACED, "An update waits for its restart"),
    ] {
        put(&root, file, b"");
        refused(Found::Nothing, why);
        fs::remove_file(at(&root, file)).unwrap();
    }
    refused(image(), "hibernated system");
    // systemd's note names a disk that is not there
    put(&root, &format!("/sys/firmware/efi/efivars/{NOTE}"), &efi_variable(&note("labyrinth")));
    refused(Found::Nothing, "cannot be checked");
    fs::remove_file(at(&root, &format!("/sys/firmware/efi/efivars/{NOTE}"))).unwrap();
    put(&root, "/proc/cmdline", OLDER.as_bytes());
    refused(Found::Nothing, "older version already");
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
