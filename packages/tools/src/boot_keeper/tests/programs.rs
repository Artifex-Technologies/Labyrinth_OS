//! systemd-boot's program and the memory tester (boot_keeper/programs.rs).

use super::*;
use crate::boot::pe::tests::{sign_with, stub};
use crate::boot::{pe, PROGRAM, PROGRAM_SIGNED, SECURE_BOOT};
use crate::boot_keeper::programs::loader;
use crate::bootfinish::{MEMTEST, MEMTEST_TEXT};
use std::cell::Cell;

const KEPT: &str = "/var/lib/labyrinth/boot/memtest86x64.efi";

/// A program with these WORDS where systemd-boot has its version.
pub(super) fn program(words: &str) -> Vec<u8> {
    let (mut program, version) = (vec![], format!("#### LoaderInfo: {words} ####").into_bytes());
    pe::write(&stub(), &[(".sdmagic", pe::Source::Bytes(version))], &mut program).unwrap();
    program
}

pub(super) fn signed(mut program: Vec<u8>, certificate: &[u8]) -> Vec<u8> {
    sign_with(&mut program, certificate);
    program
}

pub(super) fn read(root: &str, path: &str) -> Vec<u8> {
    fs::read(at(root, path)).unwrap()
}

/// A system that starts through systemd-boot, with its program there, and with keys.
fn computer(t: &TempDir) -> String {
    let root = t.p("root");
    boot::test_system(&root, "labyrinth", &[]);
    put(&root, "/etc/kernel/cmdline", LINE.as_bytes());
    put(&root, "/proc/cmdline", NORMAL.as_bytes());
    put(&root, PROGRAM, &program("systemd-boot 262"));
    keys(&root, OURS);
    fs::create_dir_all(at(&root, "/boot")).unwrap();
    root
}

#[test]
fn bootctl_copies_only_what_starts_the_computer() {
    let (new, old) = (program("systemd-boot 262"), program("systemd-boot 261"));
    let cut = |program: &[u8]| program[..program.len() - 300].to_vec();
    let bit = |program: &[u8]| program[..program.len() - 20].to_vec();
    // (its end never got to the disk, and reads as zeros)
    let zeros = |program: &[u8]| [&program[..stub().len()], &vec![0; program.len() - stub().len()]].concat();
    let again = format!("signed {PROGRAM}");
    let damaged = format!("{PROGRAM} is damaged: `run0 pacman -S systemd` restores it");
    let kept = |why: &str| format!("{damaged}; {PROGRAM_SIGNED} {why}");
    // the program, the signed one that is there, and what is said; Ok: it may be copied
    for (what, program, there, said) in [
        ("sbctl's hook has signed it", new.clone(), Some(signed(new.clone(), OURS)), Ok(vec![])),
        ("nothing has signed it yet", new.clone(), None, Ok(vec![&again])),
        ("the signed one is of the version before", new.clone(), Some(signed(old.clone(), OURS)), Ok(vec![&again])),
        ("the signed one was cut short", new.clone(), Some(cut(&signed(new.clone(), OURS))), Ok(vec![&again])),
        ("the signed one has nothing in it", new.clone(), Some(vec![]), Ok(vec![&again])),
        ("it has the signature of other keys", new.clone(), Some(signed(new.clone(), THEIRS)), Ok(vec![&again])),
        ("the signed one is not signed", new.clone(), Some(new.clone()), Ok(vec![&again])),
        ("sbctl has signed one that was cut short", cut(&new), Some(signed(cut(&new), OURS)), Err(kept("is damaged"))),
        ("the same with a part that the signature hides", bit(&new), Some(signed(bit(&new), OURS)), Err(kept("is damaged"))),
        ("it was cut short, and the signed one is good", cut(&new), Some(signed(old.clone(), OURS)), Ok(vec![&damaged])),
        ("it has zeros at its end, and the signed one is good", zeros(&new), Some(signed(old.clone(), OURS)), Ok(vec![&damaged])),
        ("sbctl has signed the one with the zeros", zeros(&new), Some(signed(zeros(&new), OURS)), Err(kept("is damaged"))),
        ("it was cut short, and nothing has signed it", cut(&new), None, Err(damaged.clone())),
        (
            "it was cut short, and the signed one has other keys",
            vec![],
            Some(signed(old.clone(), THEIRS)),
            Err(kept("isn't signed with the Secure Boot keys")),
        ),
    ] {
        let t = TempDir::new();
        let root = computer(&t);
        put(&root, PROGRAM, &program);
        if let Some(there) = &there {
            put(&root, PROGRAM_SIGNED, there);
        }
        let (sign, work) = (sbctl(&root), t.p("work"));
        let done = loader(&root, Some((&work, &sign)));
        assert_eq!(done, said.clone().map(|all| all.into_iter().cloned().collect()), "{what}");
        assert!(!sh::exists(&work), "{what}");
        if said.is_ok() {
            let copied = at(&root, PROGRAM_SIGNED);
            assert!(pe::whole(&copied) && pe::signed_with(&copied, OURS), "{what}");
            assert!(said == Ok(vec![&damaged]) || pe::same_or_signed(&new, &fs::read(&copied).unwrap()), "{what}");
            assert_eq!(loader(&root, Some((&work, &sign))), Ok(if program == new { vec![] } else { vec![damaged.clone()] }), "{what}");
        }
    }
}

#[test]
fn without_keys_bootctl_copies_what_the_firmware_takes() {
    let new = program("systemd-boot 262");
    let (cut, theirs) = (new[..new.len() - 300].to_vec(), signed(new.clone(), THEIRS));
    let unsigned = |name: &str| Err(format!("{name} isn't signed, Secure Boot is on, and there are no keys to sign it with"));
    let damaged = format!("{PROGRAM} is damaged: `run0 pacman -S systemd` restores it");
    let gone = format!("removed {PROGRAM_SIGNED}: it wasn't made from {PROGRAM}, and there are no Secure Boot keys to sign that one");
    let (old, short) = (signed(program("systemd-boot 261"), THEIRS), theirs[..theirs.len() - 1].to_vec());
    for (program, there, secure, said) in [
        (&new, None, 0, Ok(vec![])),
        (&new, None, 1, unsigned(PROGRAM)),
        (&new, Some(&theirs), 1, Ok(vec![])),
        (&new, Some(&theirs), 0, Ok(vec![])),
        (&new, Some(&new), 1, unsigned(PROGRAM_SIGNED)),
        (&new, Some(&cut), 0, Ok(vec![gone.clone()])),
        (&new, Some(&cut), 1, Err(format!("{PROGRAM_SIGNED} is damaged"))),
        // (its signature is cut short, and the program in it is all there)
        (&new, Some(&short), 0, Ok(vec![gone.clone()])),
        // bootctl goes by the name alone
        (&theirs, Some(&vec![]), 1, Err(format!("{PROGRAM_SIGNED} is damaged"))),
        // bootctl would take the old one for ever; where nothing else starts it stays
        (&new, Some(&old), 0, Ok(vec![gone.clone()])),
        (&new, Some(&old), 1, Ok(vec![])),
        (&cut, None, 0, Err(damaged.clone())),
        (&cut, Some(&old), 0, Ok(vec![damaged.clone()])),
        (&cut, Some(&theirs), 1, Ok(vec![damaged.clone()])),
    ] {
        let t = TempDir::new();
        let root = computer(&t);
        put(&root, PROGRAM, program);
        put(&root, SECURE_BOOT, &[6, 0, 0, 0, secure]);
        if let Some(there) = there {
            put(&root, PROGRAM_SIGNED, there);
        }
        assert_eq!(loader(&root, None), said);
        let stays = there.is_some() && said != Ok(vec![gone.clone()]);
        assert_eq!(stays, sh::exists(&at(&root, PROGRAM_SIGNED)), "nothing is made without keys");
    }
    // nobody knows whether the firmware starts it
    let t = TempDir::new();
    let root = computer(&t);
    put(&root, PROGRAM_SIGNED, &old);
    assert_eq!((loader(&root, None), read(&root, PROGRAM_SIGNED) == old), (Ok(vec![]), true));
    // the keys are only not mounted
    put(&root, SECURE_BOOT, &[6, 0, 0, 0, 0]);
    put(&root, "/etc/fstab", b"UUID=1 /var/lib/sbctl btrfs subvol=/@keys 0 0\n");
    assert_eq!((loader(&root, None), read(&root, PROGRAM_SIGNED) == old), (Err(keys::NOT_MOUNTED.into()), true));
}

/// New keys that are not in the firmware yet, or whose way there has failed: what it does start stays.
#[test]
fn nothing_is_signed_again_with_keys_that_the_firmware_does_not_have() {
    let list = "/sys/firmware/efi/efivars/db-d719b2cb-3d3a-4596-a3bc-dad00e67656f";
    for (has, secure, signs) in [(THEIRS, 1, false), (OURS, 1, true), (THEIRS, 0, true), (b"", 1, true)] {
        let t = TempDir::new();
        let root = computer(&t);
        put(&root, SECURE_BOOT, &[6, 0, 0, 0, secure]);
        put(&root, list, &[&[7, 0, 0, 0][..], has].concat());
        let (sign, work, new) = (sbctl(&root), t.p("work"), program("systemd-boot 262"));
        // (sbctl's own hook may have signed it already)
        for theirs in [THEIRS, OURS] {
            let there = signed(new.clone(), theirs);
            put(&root, PROGRAM_SIGNED, &there);
            let done = loader(&root, Some((&work, &sign)));
            let stays = read(&root, PROGRAM_SIGNED) == there;
            match signs {
                true => assert!(done.is_ok() && stays == (theirs == OURS), "{secure}: {done:?}"),
                false => assert!(done == Err(crate::sbctl::NOT_ENROLLED.into()) && stays, "{secure}: {done:?}"),
            }
        }
    }
}

/// Another program has /boot: a rollback, which signs in the same folder.
#[test]
fn both_programs_wait_for_the_lock_on_boot() {
    let t = TempDir::new();
    let root = computer(&t);
    unpacked(&root, "9.10-1", &program("memtest 9.10"));
    let look = |loader: bool| {
        let sign = sbctl(&root);
        let mut k = keeper(&root, Some(&sign), &plenty, &none);
        (if loader { k.loader() } else { k.memory_tester() }, k.said.len())
    };
    for loader in [true, false] {
        let held = boot::lock(&root, &mut || {}, &|| false).unwrap();
        let went = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            let one = s.spawn(|| (look(loader), went.load(std::sync::atomic::Ordering::SeqCst)));
            std::thread::sleep(Duration::from_millis(300));
            went.store(true, std::sync::atomic::Ordering::SeqCst);
            drop(held);
            assert_eq!(one.join().unwrap(), ((0, 1), true), "systemd-boot: {loader}");
        });
    }
}

/// The keys can come back at the look of a start, and what they are for is looked at after that.
#[test]
fn a_start_looks_at_the_keys_and_then_at_both_programs() {
    let t = TempDir::new();
    let root = computer(&t);
    fs::remove_dir_all(at(&root, keys::DIR)).unwrap();
    unpacked(&root, "9.10-1", &program("memtest 9.10"));
    put(&root, "/proc/self/mountinfo", b"29 1 0:29 /@ / rw shared:1 - btrfs /dev/mapper/x rw\n");
    for dir in ["/var/lib/pacman", "/run"] {
        fs::create_dir_all(at(&root, dir)).unwrap();
    }
    put(&root, "/var/lib/yggdrasil-install/secure-boot.pem", b"the certificate");
    let on = keys::tests::Folders::default();
    on.top.replace(t.p(""));
    keys::tests::keys_in(&t.p("@broken-2026-12-01-100000/var/lib/sbctl"), 1);
    let codes = std::cell::RefCell::new(vec![]);
    let with = |work: &dyn Fn(&mut Keeper) -> i32| {
        let sign = keys::there(&at(&root, keys::DIR)).then(|| sbctl(&root)).expect("the keys are there before it looks at the rest");
        let mut k = keeper(&root, Some(&sign), &plenty, &none);
        let code = work(&mut k);
        codes.borrow_mut().push(k.said);
        code
    };
    assert_eq!(a_start(&root, &on, &with), 0);
    assert!(placed::take_checked(&root).is_some(), "the images were looked at");
    assert!(pe::signed_with(&at(&root, MEMTEST), &crate::sbctl::certificate(&root).unwrap()), "{:?}", codes.borrow());
    // one of the two that is not right is the exit code's
    put(&root, MEMTEST, b"changed");
    fs::remove_file(at(&root, KEPT)).unwrap();
    assert_eq!(a_start(&root, &on, &with), 1);
}

#[test]
fn a_program_that_cannot_be_signed_leaves_the_one_that_was() {
    let t = TempDir::new();
    let root = computer(&t);
    let (old, work) = (signed(program("systemd-boot 261"), OURS), t.p("work"));
    let no = |_: &str, _: &str| Err("sbctl sign failed (exit code 1): no".to_string());
    // (sbctl says that it did, and has signed something else)
    let other = |_: &str, to: &str| fs::write(to, signed(program("another"), OURS)).map_err(|e| e.to_string());
    for (sign, why) in [
        (&no as boot::Signer, "sbctl sign failed (exit code 1): no".to_string()),
        (&other, format!("{work}/signed.efi isn't the signed image that was expected")),
    ] {
        let failed = format!("couldn't sign {PROGRAM}: {why}");
        let _ = fs::remove_file(at(&root, PROGRAM_SIGNED));
        let none = format!("{failed}; {PROGRAM} isn't signed with the Secure Boot keys");
        assert_eq!(loader(&root, Some((&work, sign))), Err(none), "bootctl would copy the one without a signature");
        put(&root, PROGRAM_SIGNED, &old);
        assert_eq!(loader(&root, Some((&work, sign))), Ok(vec![failed]), "it is whole, and signed");
        assert!(read(&root, PROGRAM_SIGNED) == old && !sh::exists(&work));
    }
}

#[test]
fn only_a_normal_start_lets_bootctl_change_the_partition() {
    let t = TempDir::new();
    let root = computer(&t);
    let sign = sbctl(&root);
    let asked = || {
        let mut k = keeper(&root, Some(&sign), &plenty, &none);
        (k.loader(), k.said)
    };
    put(&root, "/proc/cmdline", OLDER.as_bytes());
    let stays = "you're using a restore point, so systemd-boot's program stays as it is";
    assert_eq!((asked(), sh::exists(&at(&root, PROGRAM_SIGNED))), ((1, vec![stays.to_string()]), false));
    put(&root, "/proc/cmdline", NORMAL.as_bytes());
    // a system that does not start as the installer has set it up: what systemd's unit does there is not changed
    fs::rename(at(&root, "/etc/kernel/cmdline"), at(&root, "/etc/kernel/aside")).unwrap();
    assert_eq!((asked(), sh::exists(&at(&root, PROGRAM_SIGNED))), ((0, vec![]), false));
    fs::rename(at(&root, "/etc/kernel/aside"), at(&root, "/etc/kernel/cmdline")).unwrap();
    assert_eq!(asked(), (0, vec![format!("signed {PROGRAM}")]));
    let mode = std::os::unix::fs::PermissionsExt::mode(&fs::metadata(at(&root, PROGRAM_SIGNED)).unwrap().permissions());
    assert_eq!(mode & 0o777, 0o644, "as sbctl's hook leaves it");
    assert_eq!(asked(), (0, vec![]));
    put(&root, PROGRAM, b"");
    put(&root, PROGRAM_SIGNED, b"");
    let (code, said) = asked();
    assert!(code == 1 && said[0].starts_with("systemd-boot on the EFI partition stays as it is: "), "{said:?}");
}

/// pacman has unpacked the memory tester's package with this program.
fn unpacked(root: &str, version: &str, program: &[u8]) {
    let folder = at(root, "/var/lib/pacman/local");
    let _ = fs::remove_dir_all(&folder);
    // (another package, which comes first in the database)
    put(root, "/var/lib/pacman/local/another-1-1/mtree", b"");
    let list = format!(
        "#mtree\n/set type=file uid=0 gid=0 mode=644\n./boot/memtest86+ time=1.0 mode=755 type=dir\n\
         ./boot/memtest86+/memtest86x64.efi.old time=1.0 size=4 sha256digest=0\n\
         ./boot/memtest86+/memtest86ia32.efi time=1.0 size=3 sha256digest={}\n\
         ./boot/memtest86+/memtest86x64.efi time=1.0 size={} sha256digest={}\n",
        "0".repeat(64),
        program.len(),
        sha(program)
    );
    let mut gzip = std::process::Command::new("gzip");
    let mut gzip = gzip.arg("-c").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
    gzip.stdin.take().unwrap().write_all(list.as_bytes()).unwrap();
    put(root, &format!("/var/lib/pacman/local/memtest86+-efi-{version}/mtree"), &gzip.wait_with_output().unwrap().stdout);
    put(root, MEMTEST, program);
    // (as after an install with the medium's files)
    put(root, MEMTEST_ENTRY, MEMTEST_TEXT.as_bytes());
}

fn sha(b: &[u8]) -> String {
    use sha2::Digest;
    format!("{:x}", sha2::Sha256::digest(b))
}

/// The keeper's look at the memory tester with DISK: its exit code, and what it said.
fn tested(root: &str, disk: &Fat) -> (i32, Vec<String>) {
    let sign = sbctl(root);
    let mut k = Keeper { disk, ..keeper(root, Some(&sign), &plenty, &none) };
    (k.memory_tester(), k.said)
}

/// What it says when all went well.
fn was(how: &str) -> (i32, Vec<String>) {
    (0, vec![format!("the memory tester in the boot menu was {how}")])
}
const AGAIN: &str = "put there again, because it wasn't the one that this system had put there";

#[test]
fn the_memory_tester_is_signed_when_it_is_its_package_s_and_comes_back_when_it_is_not() {
    let t = TempDir::new();
    let root = computer(&t);
    let (first, second) = (program("memtest 9.00"), program("memtest 9.10"));
    let is = |program: &[u8], certificate: &[u8]| {
        let there = read(&root, MEMTEST);
        there == signed(program.to_vec(), certificate) && placed::is_there(&root, MEMTEST) && read(&root, KEPT) == *program
    };
    // without the package there is nothing to do
    assert_eq!((tested(&root, &Fat::new()), tree(&at(&root, "/boot"))), ((0, vec![]), vec![]));
    unpacked(&root, "9.00-1", &first);
    // nor without keys: it starts as it is
    assert_eq!(keeper(&root, None, &plenty, &none).memory_tester(), 0);
    assert!(read(&root, MEMTEST) == first && !sh::exists(&at(&root, KEPT)));

    assert_eq!(tested(&root, &Fat::new()), was("signed"));
    assert!(is(&first, OURS));
    assert_eq!(tested(&root, &Fat::new()), (0, vec![]), "nothing to do and nothing to say");
    unpacked(&root, "9.10-1", &second);
    assert_eq!(tested(&root, &Fat::new()), was("signed"));
    assert!(is(&second, OURS));
    // another one there, with or without a signature, a part of ours, or none at all
    let mut other = signed(second.clone(), OURS);
    let last = other.len() - 1;
    other[last] ^= 1;
    for changed in [program("another"), signed(program("another"), OURS), other, second[..200].to_vec(), vec![], first] {
        put(&root, MEMTEST, &changed);
        assert_eq!(tested(&root, &Fat::new()), was(AGAIN));
        assert!(is(&second, OURS));
    }
    fs::remove_file(at(&root, MEMTEST)).unwrap();
    assert_eq!(tested(&root, &Fat::new()), was(AGAIN));
    // other keys since: it was the one that this system had put there
    keys(&root, THEIRS);
    assert_eq!(tested(&root, &Fat::new()), was("signed with the current Secure Boot keys"));
    assert!(is(&second, THEIRS) && !sh::exists(&at(&root, WORK)));
    // and one changed since as well
    keys(&root, OURS);
    put(&root, MEMTEST, b"changed");
    assert_eq!(tested(&root, &Fat::new()), was(AGAIN));
    keys(&root, THEIRS);
    assert_eq!(tested(&root, &Fat::new()).0, 0);
    // a rollback waits for the restart: /boot is the next system's
    put(&root, MEMTEST, b"the next system's");
    put(&root, PENDING, b"a rollback");
    assert_eq!((tested(&root, &Fat::new()), read(&root, MEMTEST)), ((0, vec![]), b"the next system's".to_vec()));
    fs::remove_file(at(&root, PENDING)).unwrap();
    // the package goes, and its file with it
    fs::remove_dir_all(at(&root, "/var/lib/pacman/local")).unwrap();
    fs::remove_file(at(&root, MEMTEST)).unwrap();
    assert_eq!(
        tested(&root, &Fat::new()),
        (0, vec!["removed the memory tester from the boot menu: its package isn't installed anymore".into()])
    );
    assert!(![KEPT, MEMTEST, MEMTEST_ENTRY].iter().any(|f| sh::exists(&at(&root, f))) && placed::read(&root).is_empty());
}

#[test]
fn a_memory_tester_that_nobody_knows_is_not_signed() {
    let t = TempDir::new();
    let root = computer(&t);
    let own = program("memtest 9.10");
    let mut changed = own.clone();
    let last = changed.len() - 1;
    changed[last] ^= 1;
    let not_its = format!(
        "the memory tester in the boot menu: {MEMTEST} isn't the one from its package. To restore it: run0 pacman -S memtest86+-efi"
    );
    for there in [changed.clone(), own[..own.len() - 1].to_vec(), signed(own.clone(), OURS), vec![]] {
        for kept in [None, Some(&changed)] {
            unpacked(&root, "9.10-1", &own);
            put(&root, MEMTEST, &there);
            if let Some(kept) = kept {
                put(&root, KEPT, kept);
            }
            assert_eq!(tested(&root, &Fat::new()), (1, vec![not_its.clone()]));
            assert!(read(&root, MEMTEST) == there && placed::read(&root).is_empty());
        }
    }
    // an install without the medium's files has none
    fs::remove_file(at(&root, KEPT)).unwrap();
    fs::remove_file(at(&root, MEMTEST)).unwrap();
    assert_eq!(tested(&root, &Fat::new()), (0, vec![]));
    // the partition is not mounted: nothing is written into the folder that it is mounted on
    put(&root, KEPT, &own);
    let mut away = Fat::new();
    away.mounted = None;
    assert_eq!(tested(&root, &away), (1, vec!["the memory tester in the boot menu: /boot isn't mounted".into()]));
    assert!(!sh::exists(&at(&root, MEMTEST)) && placed::read(&root).is_empty());
    // pacman's list cannot be read: the kept one and what is known of it stay
    assert_eq!(tested(&root, &Fat::new()), was(AGAIN));
    let known = placed::read(&root).into_keys().collect::<Vec<_>>();
    for list in [&b""[..], b"\x1f\x8bno", b"#mtree\n"] {
        put(&root, "/var/lib/pacman/local/memtest86+-efi-9.10-1/mtree", list);
        assert_eq!(tested(&root, &Fat::new()), (0, vec![]), "it is as this system has put it there");
        put(&root, MEMTEST, b"changed");
        let (code, said) = tested(&root, &Fat::new());
        let why = format!("the memory tester in the boot menu: pacman's list of that package has no {MEMTEST}, or can't be read: ");
        assert!(code == 1 && said.len() == 1 && said[0].starts_with(&why), "{said:?}");
        assert!(read(&root, KEPT) == own && placed::read(&root).into_keys().collect::<Vec<_>>() == known);
        unpacked(&root, "9.10-1", &own);
        assert_eq!(tested(&root, &Fat::new()).0, 0);
    }
}

#[test]
fn whatever_fails_the_next_start_puts_the_memory_tester_right() {
    let (first, second) = (program("memtest 9.00"), program("memtest 9.10"));
    let mut steps = 0;
    for (update, listed) in [(false, true), (true, true), (true, false)] {
        for n in 0.. {
            let t = TempDir::new();
            let root = computer(&t);
            unpacked(&root, "9.00-1", &first);
            assert_eq!(tested(&root, &Fat::new()), was("signed"));
            if update {
                unpacked(&root, "9.10-1", &second);
            } else {
                put(&root, MEMTEST, b"changed");
            }
            if !listed {
                fs::remove_file(at(&root, MEMTEST_ENTRY)).unwrap();
            }
            let disk = Fat::new();
            // (the file check is asked three times: that one does not fail once)
            disk.finds.replace(vec![]);
            disk.fails.set("");
            disk.spared.set(n);
            disk.once.set(true);
            let (code, said) = tested(&root, &disk);
            if disk.fails.get().is_empty() {
                assert_eq!(code, 0, "{n}: {said:?}");
                break;
            }
            steps += 1;
            assert_eq!(tested(&root, &Fat::new()).0, 0, "{n}: {}", disk.fails.get());
            let now = signed(if update { second.clone() } else { first.clone() }, OURS);
            assert!(read(&root, MEMTEST) == now && placed::is_there(&root, MEMTEST), "{n}: {}", disk.fails.get());
            assert_eq!(tree(&at(&root, "/boot")), [MEMTEST_ENTRY, MEMTEST].map(|f| &f["/boot/".len()..]), "{n}: {}", disk.fails.get());
            assert!(read(&root, MEMTEST_ENTRY) == MEMTEST_TEXT.as_bytes(), "{n}: {}", disk.fails.get());
        }
    }
    assert!(steps > 6, "{steps}");
}

/// The power goes while a new version gets to its place: the package's own file or the signed one is there, never a part.
#[test]
fn whenever_the_power_goes_the_memory_tester_is_whole() {
    let t = TempDir::new();
    let root = computer(&t);
    let own = program("memtest 9.10");
    unpacked(&root, "9.10-1", &own);
    let (disk, seen) = (Fat::new(), std::rc::Rc::new(Cell::new(0)));
    let (at_root, looks, new) = (root.clone(), seen.clone(), signed(own.clone(), OURS));
    *disk.watch.borrow_mut() = Box::new(move || {
        let there = read(&at_root, MEMTEST);
        assert!(there == own || there == new && placed::is_there(&at_root, MEMTEST) && read(&at_root, KEPT) == own);
        looks.set(looks.get() + 1);
    });
    assert_eq!(tested(&root, &disk), was("signed"));
    assert!(seen.get() > 3, "{}", seen.get());
    assert_eq!([disk.torn.take(), disk.unseen.take(), disk.twice.take()].concat(), Vec::<String>::new());
}

/// pacman's hook has both looked at; one that is not right does not keep the other from being it.
#[test]
fn both_programs_are_looked_at_after_an_update() {
    let t = TempDir::new();
    let root = computer(&t);
    let own = program("memtest 9.10");
    unpacked(&root, "9.10-1", &own);
    let sign = sbctl(&root);
    let hook = || {
        let mut k = keeper(&root, Some(&sign), &plenty, &none);
        (k.programs(), k.said.len())
    };
    let systemd_boot = read(&root, PROGRAM);
    put(&root, PROGRAM, b"");
    assert_eq!(hook(), (1, 2));
    assert!(read(&root, MEMTEST) == signed(own.clone(), OURS));
    put(&root, PROGRAM, &systemd_boot);
    put(&root, MEMTEST, b"changed");
    fs::remove_file(at(&root, KEPT)).unwrap();
    assert_eq!(hook(), (1, 2));
    assert!(read(&root, PROGRAM_SIGNED) == signed(systemd_boot, OURS));
    put(&root, MEMTEST, &own);
    assert_eq!((hook(), hook()), ((0, 1), (0, 0)));
    // an older version from the boot menu changes neither, and that is no error
    put(&root, MEMTEST, b"changed");
    put(&root, "/proc/cmdline", OLDER.as_bytes());
    assert_eq!((hook(), read(&root, MEMTEST)), ((0, 0), b"changed".to_vec()));
}

/// LAB-153: an install from the stick's "run from memory" entry has the package without its files, and no entry. When a package brings the
/// program, the menu lists it, with keys and without; and no longer when the package goes.
#[test]
fn the_menu_lists_the_memory_tester_that_its_package_brings() {
    let entry = |root: &str| fs::read_to_string(at(root, MEMTEST_ENTRY)).ok();
    let lists = "added the memory tester (memtest86+) to the boot menu".to_string();
    for with_keys in [true, false] {
        let t = TempDir::new();
        let root = computer(&t);
        let own = program("memtest 9.10");
        let sign = sbctl(&root);
        let hook = || {
            let mut k = keeper(&root, with_keys.then_some(&sign as boot::Signer), &plenty, &none);
            (k.memory_tester(), k.said)
        };
        unpacked(&root, "9.10-1", &own);
        for path in [MEMTEST, MEMTEST_ENTRY] {
            fs::remove_file(at(&root, path)).unwrap();
        }
        assert_eq!((hook(), entry(&root)), ((0, vec![]), None), "nothing to list");
        put(&root, MEMTEST, &own);
        let (code, said) = hook();
        assert_eq!((code, said.last(), said.len()), (0, Some(&lists), 1 + usize::from(with_keys)), "{said:?}");
        assert_eq!(entry(&root).as_deref(), Some(MEMTEST_TEXT));
        assert_eq!(pe::signed_file(&at(&root, MEMTEST)), with_keys);
        assert_eq!(hook(), (0, vec![]), "once");
        // somebody's own entry for it is enough, whatever its name
        fs::remove_file(at(&root, MEMTEST_ENTRY)).unwrap();
        put(&root, "/boot/loader/entries/mine.conf", b"title RAM\nefi \\Memtest86+\\memtest86x64.efi\n");
        assert_eq!((hook(), entry(&root)), ((0, vec![]), None));
        fs::remove_file(at(&root, "/boot/loader/entries/mine.conf")).unwrap();
        // and so is one of this name that somebody has changed: to another program, or to none
        for own in ["title RAM\nefi /EFI/other/BOOTX64.efi\n", "title RAM\n#efi /memtest86+/memtest86x64.efi\n"] {
            put(&root, MEMTEST_ENTRY, own.as_bytes());
            assert_eq!((hook(), entry(&root).as_deref()), ((0, vec![]), Some(own)));
        }
        fs::remove_file(at(&root, MEMTEST_ENTRY)).unwrap();
        // while a rollback waits for the restart, /boot is the next system's
        put(&root, PENDING, b"the rollback to snapshot 7\n");
        assert_eq!((hook(), entry(&root)), ((0, vec![]), None));
        fs::remove_file(at(&root, PENDING)).unwrap();
        // the firmware takes only what is signed, and nothing can be
        if !with_keys {
            put(&root, boot::SECURE_BOOT, &[6, 0, 0, 0, 1]);
            assert_eq!((hook(), entry(&root)), ((0, vec![]), None));
            put(&root, boot::SECURE_BOOT, &[6, 0, 0, 0, 0]);
        }
        // nothing is written on a /boot that is damaged or not mounted, and a file check without an end is made once
        let refused = |entry_now: Option<&str>| {
            let (damaged, mut unmounted, endless) = (Fat::new(), Fat::new(), Fat::new());
            damaged.finds.replace(vec!["Reclaimed 12 unused clusters (49152 bytes)."; 3]);
            unmounted.mounted = None;
            endless.no_end.set(true);
            for (disk, why) in [(&damaged, "found a problem"), (&unmounted, "no EFI partition"), (&endless, "file check")] {
                let mut k = Keeper { disk, ..keeper(&root, with_keys.then_some(&sign as boot::Signer), &plenty, &none) };
                assert_eq!((k.memory_tester(), entry(&root).as_deref()), (1, entry_now), "{why}");
                assert!(k.said.len() == 1 && k.said[0].contains(why), "{:?}", k.said);
                if disk.no_end.get() {
                    assert_eq!((k.memory_tester(), disk.said().matches("check").count()), (1, 1));
                }
            }
        };
        refused(None);
        // one that a cut left empty is filled
        put(&root, MEMTEST_ENTRY, b"");
        assert_eq!((hook(), entry(&root).as_deref()), ((0, vec![lists.clone()]), Some(MEMTEST_TEXT)));
        // the package goes; the entry stays as long as the program is there, or /boot is the next system's
        fs::remove_dir_all(at(&root, "/var/lib/pacman/local/memtest86+-efi-9.10-1")).unwrap();
        assert_eq!((hook(), entry(&root).as_deref()), ((0, vec![]), Some(MEMTEST_TEXT)));
        put(&root, PENDING, b"the rollback to snapshot 7\n");
        fs::remove_file(at(&root, MEMTEST)).unwrap();
        assert_eq!((hook(), entry(&root).as_deref()), ((0, vec![]), Some(MEMTEST_TEXT)));
        fs::remove_file(at(&root, PENDING)).unwrap();
        refused(Some(MEMTEST_TEXT));
        put(&root, MEMTEST_ENTRY, b"title Mine\nefi /memtest86+/memtest86x64.efi\n");
        assert_eq!(hook(), (0, vec![]), "somebody's own words stay");
        put(&root, MEMTEST_ENTRY, MEMTEST_TEXT.as_bytes());
        assert_eq!(hook(), (0, vec!["removed the memory tester from the boot menu: its package isn't installed anymore".to_string()]));
        assert_eq!((entry(&root), hook()), (None, (0, vec![])));
    }
}
