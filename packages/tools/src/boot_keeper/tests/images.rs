//! The main images (boot_keeper/images.rs).

use super::*;
use crate::boot_keeper::images::Made;
use crate::unfinished::{Open, Unfinished};
use crate::update_end;
use std::cell::Cell;
use std::rc::Rc;
use std::time::UNIX_EPOCH;

const MAIN: &str = "/boot/EFI/Linux/labyrinth-linux-cachyos.efi";
const LTS: &str = "/boot/EFI/Linux/labyrinth-linux-cachyos-lts.efi";
const OLD: &str = "7.3.8-1-cachyos";
const NEW: &str = "7.3.9-1-cachyos";
const KERNELS: [(&str, &str); 2] = [("linux-cachyos", OLD), ("linux-cachyos-lts", "6.18.1-2-cachyos-lts")];

/// What mkinitcpio's hook for the start-up image of kernel BASE VERSION says.
fn made(base: &str, version: &str) -> Made {
    Made { image: boot::image(base), uki: None, kernel: Some(boot::kernel_copy(base)), version: version.into(), preset: true }
}

/// A system that starts through systemd-boot, with two kernels and the main images that this program has made of them.
fn computer(t: &TempDir) -> String {
    let root = t.p("root");
    boot::test_system(&root, "labyrinth", &KERNELS);
    put(&root, "/etc/kernel/cmdline", LINE.as_bytes());
    put(&root, "/proc/cmdline", NORMAL.as_bytes());
    for folder in ["/boot", "/run", "/var/lib/pacman"] {
        fs::create_dir_all(at(&root, folder)).unwrap();
    }
    for (base, version) in KERNELS {
        let mut k = keeper(&root, None, &plenty, &none);
        assert_eq!((presets(&root, NORMAL, true, true).1, k.image(&made(base, version))), (0, 0), "{:?}", k.said);
    }
    root
}

/// The update of linux-cachyos to `NEW`, as far as mkinitcpio's start-up image of it.
fn updated(root: &str) {
    let (modules, image) = (at(root, "/usr/lib/modules"), at(root, &boot::image("linux-cachyos")));
    fs::rename(format!("{modules}/{OLD}"), format!("{modules}/{NEW}")).unwrap();
    fs::write(format!("{modules}/{NEW}/vmlinuz"), boot::test_kernel(NEW)).unwrap();
    fs::write(&image, boot::test_image("linux-cachyos", NEW)).unwrap();
    dated(&image, 9);
}

/// The file PATH gets a date of its own, whatever the clock of the file system can tell apart.
fn dated(path: &str, second: u64) {
    fs::File::options().write(true).open(path).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(second)).unwrap();
}

fn read(root: &str, path: &str) -> Vec<u8> {
    fs::read(at(root, path)).unwrap()
}

/// The version of the kernel in the main image PATH; "" when that is not whole.
fn of(root: &str, path: &str) -> String {
    let words = |name| boot::pe::section(&at(root, path), name).map(|b| boot::test_words(&b)).unwrap_or_default();
    let version = words(".uname");
    if words(".linux") == format!("kernel {version}") {
        version
    } else {
        String::new()
    }
}

/// Both main images are what the list says, and nothing else is there.
fn is_whole(root: &str) -> bool {
    [MAIN, LTS].iter().all(|path| placed::is_there(root, path)) && tree(&at(root, "/boot")).len() == 2
}

#[test]
fn a_start_up_image_becomes_the_main_image() {
    let t = TempDir::new();
    let root = computer(&t);
    assert_eq!((of(&root, MAIN).as_str(), of(&root, LTS).as_str()), (OLD, KERNELS[1].1));
    assert!(is_whole(&root));
    let (lts, before) = (read(&root, LTS), placed::read(&root));
    assert_eq!(before.keys().collect::<Vec<_>>(), [LTS, MAIN]);
    updated(&root);
    // (the new command line is in it as well)
    put(&root, "/etc/kernel/cmdline", b"quiet new root=UUID=1 rootflags=subvol=@ rw\n");
    let mut k = keeper(&root, None, &plenty, &none);
    assert_eq!(k.image(&made("linux-cachyos", NEW)), 0);
    assert_eq!(k.said, [format!("Creating unified kernel image: '{MAIN}'"), "Unified kernel image generation successful".into()]);
    assert_eq!(of(&root, MAIN), NEW);
    let image = read(&root, MAIN);
    assert_eq!(section(&image, ".initrd"), boot::test_image("linux-cachyos", NEW));
    assert_eq!(boot::uki_cmdline(&at(&root, MAIN)).unwrap(), boot::cmdline(&root).unwrap());
    let after = placed::read(&root);
    assert!(is_whole(&root) && after[LTS] == before[LTS] && after[MAIN] != before[MAIN]);
    assert_eq!(read(&root, LTS), lts);
    // the same image once more, as `mkinitcpio -P` makes it
    assert_eq!(keeper(&root, None, &plenty, &none).image(&made("linux-cachyos", NEW)), 0);
    assert!(is_whole(&root));
}

/// mkinitcpio's own unified image had the picture and the command line that a preset gives it. Ours has not, and says so.
#[test]
fn options_for_a_unified_image_that_change_nothing_are_named() {
    let t = TempDir::new();
    let root = computer(&t);
    let warning = |what: &str| {
        format!(
            "WARNING: {what} in linux-cachyos.preset has no effect: the image has the system's command line (/etc/kernel/cmdline and \
             /etc/cmdline.d), its os-release, and no picture"
        )
    };
    let both = warning("--cmdline --splash");
    for (more, said) in [
        ("default_options=\"-S autodetect --cmdline /etc/mine --splash /usr/share/x.bmp\"", Some(&both)),
        ("default_options=(--cmdline=/etc/mine '--splash' /usr/share/x.bmp)", Some(&both)),
        ("  default_options='--osrelease /etc/x' # and no --splash", Some(&warning("--osrelease"))),
        ("default_options=\"--ukiconfig /etc/x --uefistub /etc/y --no-cmdline\"", Some(&warning("--ukiconfig --uefistub --no-cmdline"))),
        ("default_options=\"-S autodetect\"", None),
        ("#default_options=\"--splash /usr/share/x.bmp\"", None),
        ("fallback_image=/boot/x.img # --splash", None),
        ("fallback_options=\"--splash /usr/share/x.bmp\"", None),
        ("my_default_options=\"--splash /usr/share/x.bmp\"", None),
    ] {
        put(&root, "/etc/mkinitcpio.d/linux-cachyos.preset", format!("{}{more}\n", boot::preset_text("linux-cachyos")).as_bytes());
        let mut k = keeper(&root, None, &plenty, &none);
        assert_eq!(k.image(&made("linux-cachyos", OLD)), 0, "{more}");
        assert_eq!(k.said.get(2), said, "{more}");
        assert!(is_whole(&root) && k.said[1] == "Unified kernel image generation successful");
    }
    // the presets of these programs have two of them, for the image that mkinitcpio makes with them
    for ours in [boot::preset_alone("labyrinth", "linux-cachyos"), boot::test_earlier_preset("labyrinth", "linux-cachyos")] {
        put(&root, "/etc/mkinitcpio.d/linux-cachyos.preset", ours.as_bytes());
        let mut k = keeper(&root, None, &plenty, &none);
        assert_eq!((k.image(&Made { uki: Some(MAIN.into()), ..made("linux-cachyos", OLD) }), k.said.len()), (0, 2), "{:?}", k.said);
    }
}

/// The installer and Settings show what a program has on standard error.
#[test]
fn an_error_goes_to_standard_error() {
    const CHILD: &str = "LABYRINTH_TEST_TELLS";
    let t = TempDir::new();
    if std::env::var_os(CHILD).is_some() {
        let mut k = keeper("", None, &plenty, &none);
        return ["ERROR: it stays", "it is there"].iter().for_each(|line| k.tell(line.to_string()));
    }
    let name = "boot_keeper::tests::images::an_error_goes_to_standard_error";
    let mut again = std::process::Command::new(std::env::current_exe().unwrap());
    let out = again.args(["--exact", name, "--nocapture"]).env(CHILD, "1").current_dir(t.p("")).output().unwrap();
    let (out, err) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let has = |text: &str, line: &str| text.lines().any(|l| l.ends_with(line));
    assert!(has(&err, "==> ERROR: it stays") && !has(&out, "==> ERROR: it stays"), "{out}{err}");
    assert!(has(&out, "==> it is there") && !has(&err, "==> it is there"), "{out}{err}");
}

#[test]
fn whenever_the_power_goes_the_main_image_is_whole_and_the_new_one_is_in_the_list() {
    let t = TempDir::new();
    let root = computer(&t);
    updated(&root);
    let disk = Fat::new();
    let (at_root, seen) = (root.clone(), Rc::new(RefCell::new(vec![])));
    let watched = seen.clone();
    *disk.watch.borrow_mut() = Box::new(move || watched.borrow_mut().push((of(&at_root, MAIN), placed::is_there(&at_root, MAIN))));
    let mut k = Keeper { disk: &disk, ..keeper(&root, None, &plenty, &none) };
    assert_eq!(k.image(&made("linux-cachyos", NEW)), 0, "{:?}", k.said);
    let mut seen = seen.take();
    seen.dedup();
    let (old, new) = (OLD.to_string(), NEW.to_string());
    // (between the list and the exchange a start finds the old one, which is not in the list any more, and makes the new one)
    assert_eq!(seen, [(old.clone(), true), (old, false), (new, true)]);
    assert_eq!([disk.torn.take(), disk.unseen.take(), disk.twice.take()].concat(), Vec::<String>::new());
}

/// The new kernel's modules can be in the memory only, and with them what else came with it.
#[test]
fn the_new_image_does_not_take_its_place_before_the_root_is_on_the_disk() {
    let t = TempDir::new();
    let root = computer(&t);
    updated(&root);
    let list = placed::read(&root);
    for (fails, folder) in [("flush boot", boot::IMAGES), ("flush modules", "/usr/lib/modules")] {
        let disk = Fat::new();
        disk.fails.set(fails);
        let mut k = Keeper { disk: &disk, ..keeper(&root, None, &plenty, &none) };
        assert_eq!(k.image(&made("linux-cachyos", NEW)), 1, "{fails}");
        assert_eq!(k.said[2], format!("ERROR: {MAIN} stays as it was: {folder}: Input/output error (os error 5)"));
        assert_eq!((of(&root, MAIN).as_str(), placed::read(&root)), (OLD, list.clone()));
    }
    let disk = Fat::new();
    let mut k = Keeper { disk: &disk, ..keeper(&root, None, &plenty, &none) };
    assert_eq!(k.image(&made("linux-cachyos", NEW)), 0);
    let asked = disk.said();
    let place = |what: &str| asked.split(", ").position(|a| a.starts_with(what)).unwrap_or_else(|| panic!("{what}: {asked}"));
    assert!(place("flush modules").max(place("flush boot")) < place("exchange labyrinth-linux-cachyos.efi"), "{asked}");
}

#[test]
fn whatever_fails_on_the_partition_leaves_an_image_that_the_list_has() {
    let mut steps = 0;
    for first in [false, true] {
        for n in 0.. {
            let t = TempDir::new();
            let root = computer(&t);
            updated(&root);
            if first {
                fs::remove_file(at(&root, MAIN)).unwrap();
            }
            let disk = Fat::new();
            // (the file check is asked three times: that one does not fail once)
            disk.finds.replace(vec![]);
            disk.fails.set("");
            disk.spared.set(n);
            disk.once.set(true);
            let mut k = Keeper { disk: &disk, ..keeper(&root, None, &plenty, &none) };
            let code = k.image(&made("linux-cachyos", NEW));
            if disk.fails.get().is_empty() {
                assert!(code == 0 && is_whole(&root), "{n}: {:?}", k.said);
                break;
            }
            steps += 1;
            let version = of(&root, MAIN);
            let expected = if code == 0 {
                NEW
            } else if first {
                ""
            } else {
                OLD
            };
            assert_eq!(version, expected, "{n}: {:?} {}", k.said, disk.said());
            assert_eq!(placed::is_there(&root, MAIN), !version.is_empty(), "{n}: {:?}", k.said);
            if code != 0 {
                assert_eq!(k.said[1], "Unified kernel image generation FAILED");
                let begins = if first { "isn't there: " } else { "stays as it was: " };
                assert!(k.said[2].starts_with(&format!("ERROR: {MAIN} {begins}")), "{n}: {:?}", k.said);
            }
            // the next start makes it right, and takes away what is left over
            let mut k = keeper(&root, None, &plenty, &none);
            assert_eq!((k.check(), of(&root, MAIN).as_str()), (0, NEW), "{n}: {:?}", k.said);
            let mut k = keeper(&root, None, &plenty, &none);
            k.sync();
            assert!(is_whole(&root), "{n}: {:?} {:?}", tree(&at(&root, "/boot")), k.said);
        }
    }
    assert!(steps > 12, "{steps}");
}

#[test]
fn an_image_that_must_not_be_made_leaves_the_old_one() {
    type Change<'a> = &'a dyn Fn(&str);
    let (nothing, fault): (Change, _) = (&|_| (), ["Reclaimed 12 unused clusters (49152 bytes)."; 3]);
    let changes: [(&str, &str, Change, &str); 8] = [
        (
            "another kernel's modules are in it",
            "7.4.0-1-cachyos",
            nothing,
            "mkinitcpio made the startup image for the kernel 7.4.0-1-cachyos, but the installed one is 7.3.9-1-cachyos",
        ),
        ("a rollback waits", NEW, &|r| put(r, PENDING, b"a rollback"), "restart first: a rollback is waiting for a restart."),
        ("an older version runs", NEW, &|r| put(r, "/proc/cmdline", OLDER.as_bytes()), "you're using a restore point"),
        (
            "signed programs only",
            NEW,
            &|r| put(r, boot::SECURE_BOOT, &[6, 0, 0, 0, 1]),
            "Secure Boot is on, but there are no keys to sign with",
        ),
        ("it would not start", NEW, &|r| put(r, &boot::image("linux-cachyos"), b"half"), "its startup image isn't complete"),
        ("no stub", NEW, &|r| fs::remove_file(at(r, boot::STUB)).unwrap(), boot::STUB),
        ("the partition is damaged", NEW, nothing, "the file check of /boot found a problem"),
        ("no room", NEW, nothing, "/boot has 0 MB free, but 2 MB is needed"),
    ];
    for (what, version, change, why) in changes {
        for first in [false, true] {
            let t = TempDir::new();
            let root = computer(&t);
            updated(&root);
            change(&root);
            if first {
                fs::remove_file(at(&root, MAIN)).unwrap();
            }
            let (before, list, disk) = (tree(&at(&root, "/boot")), placed::read(&root), Fat::new());
            if what.contains("damaged") {
                disk.finds.replace(fault.to_vec());
            }
            let full = |_: &str| Some(999_999);
            let free: &dyn Fn(&str) -> Option<u64> = if what == "no room" { &full } else { &plenty };
            let mut k = Keeper { disk: &disk, ..keeper(&root, None, free, &none) };
            assert_eq!(k.image(&made("linux-cachyos", version)), 1, "{what}: {:?}", k.said);
            let [_, failed, error] = &k.said[..] else { panic!("{what}: {:?}", k.said) };
            let begins = if first { "isn't there: " } else { "stays as it was: " };
            assert_eq!(failed, "Unified kernel image generation FAILED");
            assert!(error.replace(&root, "").starts_with(&format!("ERROR: {MAIN} {begins}{why}")), "{what}: {error}");
            assert_eq!((tree(&at(&root, "/boot")), placed::read(&root)), (before, list), "{what}");
            assert!(first || of(&root, MAIN) == OLD, "{what}");
        }
    }
}

#[test]
fn a_start_up_image_that_changes_meanwhile_is_not_put_there() {
    let t = TempDir::new();
    let root = computer(&t);
    updated(&root);
    let list = placed::read(&root);
    let image = at(&root, &boot::image("linux-cachyos"));
    let free = |_: &str| {
        dated(&image, 10);
        Some(u64::MAX)
    };
    let mut k = keeper(&root, None, &free, &none);
    assert_eq!(k.image(&made("linux-cachyos", NEW)), 1);
    assert_eq!(k.said[2], format!("ERROR: {MAIN} stays as it was: mkinitcpio made another startup image in the meantime"));
    assert_eq!((of(&root, MAIN).as_str(), placed::read(&root), tree(&at(&root, "/boot")).len()), (OLD, list, 2));
}

#[test]
fn two_at_once_wait_for_each_other() {
    let t = TempDir::new();
    let root = computer(&t);
    updated(&root);
    let held = boot::lock(&root, &mut || {}, &|| false).unwrap();
    let went = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        let one = s.spawn(|| {
            let mut k = keeper(&root, None, &plenty, &none);
            let code = k.image(&made("linux-cachyos", NEW));
            (code, went.load(std::sync::atomic::Ordering::SeqCst))
        });
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(of(&root, MAIN), OLD);
        went.store(true, std::sync::atomic::Ordering::SeqCst);
        drop(held);
        assert_eq!(one.join().unwrap(), (0, true));
    });
    assert!(is_whole(&root) && of(&root, MAIN) == NEW);
}

#[test]
fn with_keys_the_main_image_is_signed_or_stays_as_it_was() {
    let t = TempDir::new();
    let root = computer(&t);
    updated(&root);
    put(&root, boot::SECURE_BOOT, &[6, 0, 0, 0, 1]);
    let fails = |_: &str, _: &str| -> Result<(), String> { Err("sbctl sign failed (exit code 1): no keys".into()) };
    let mut k = keeper(&root, Some(&fails), &plenty, &none);
    assert_eq!(k.image(&made("linux-cachyos", NEW)), 1);
    assert_eq!(k.said[2], format!("ERROR: {MAIN} stays as it was: sbctl sign failed (exit code 1): no keys"));
    assert!(is_whole(&root) && of(&root, MAIN) == OLD);
    keys(&root, OURS);
    let sign = sbctl(&root);
    let mut k = keeper(&root, Some(&sign), &plenty, &none);
    assert_eq!(k.image(&made("linux-cachyos", NEW)), 0, "{:?}", k.said);
    assert!(is_whole(&root) && of(&root, MAIN) == NEW && !sh::exists(&at(&root, WORK)));
    assert!(boot::pe::signed_with(&at(&root, MAIN), OURS));
}

/// The keys were lost, an update made the images without them, and then they came back; or there are new ones. The firmware would refuse
/// what is there.
#[test]
fn a_start_signs_the_main_images_with_the_present_keys() {
    let t = TempDir::new();
    let root = computer(&t);
    for certificate in [OURS, THEIRS] {
        keys(&root, certificate);
        let sign = sbctl(&root);
        let signed = || [MAIN, LTS].iter().all(|path| boot::pe::signed_with(&at(&root, path), certificate));
        assert!(!signed());
        let mut k = keeper(&root, Some(&sign), &plenty, &none);
        assert_eq!(k.check(), 0);
        let said = |path| format!("made {path} again: it wasn't signed with the current Secure Boot keys");
        assert_eq!(k.said, [MAIN, LTS].map(said));
        assert!(signed() && is_whole(&root));
        let mut k = keeper(&root, Some(&sign), &plenty, &none);
        assert_eq!((k.check(), k.said), (0, vec![]));
    }
    // without keys nothing has to be signed, or not to be
    let mut k = keeper(&root, None, &plenty, &none);
    assert_eq!((k.check(), k.said), (0, vec![]));
}

/// What the file /disk of the system says of its encrypted disk: a letter for its secret, or why no image may be signed.
fn on_a_disk(root: &str, line: &str) -> Result<Option<Own>, Refused> {
    assert!(line.contains("root="), "{line}");
    match fs::read_to_string(at(root, "/disk")).unwrap() {
        s if s.len() == 1 => Ok(Some(crate::own_disk::tests::own(&s))),
        why => Err(why.into()),
    }
}

/// The start-up image in the main image PATH, and whether what tells the disk with the secret LETTER from others is behind it.
fn knows(root: &str, path: &str, letter: &str) -> bool {
    let there = boot::pe::section(&at(root, path), ".initrd").unwrap();
    let image = crate::own_disk::split(&there);
    assert!(image.starts_with(b"070701") && boot::initramfs::whole(&there));
    there[image.len()..] == crate::own_disk::tests::own(letter).joined(image.len() as u64)
}

#[test]
fn a_signed_image_knows_its_own_disk() {
    let t = TempDir::new();
    let root = computer(&t);
    keys(&root, OURS);
    let sign = sbctl(&root);
    let on_disk = |letter: &str| {
        put(&root, "/disk", letter.as_bytes());
        Keeper { own: on_a_disk, ..keeper(&root, Some(&sign), &plenty, &none) }
    };
    updated(&root);
    let mut k = on_disk("a");
    assert_eq!(k.image(&made("linux-cachyos", NEW)), 0, "{:?}", k.said);
    assert!(is_whole(&root) && knows(&root, MAIN, "a") && !knows(&root, LTS, "a"));
    // a start makes the other one anew, and after that there is nothing to do
    let mut k = on_disk("a");
    assert_eq!((k.check(), k.said.len()), (0, 1));
    assert!(is_whole(&root) && knows(&root, LTS, "a"));
    let mut k = on_disk("a");
    assert_eq!((k.check(), k.said), (0, vec![]));
    // the disk has another secret: the images follow it
    let mut k = on_disk("b");
    assert_eq!((k.check(), k.said.len()), (0, 2));
    assert!(is_whole(&root) && knows(&root, MAIN, "b") && knows(&root, LTS, "b"));
    assert!([MAIN, LTS].iter().all(|path| boot::pe::signed_with(&at(&root, path), OURS)));
    // (what comes after an update knows the image all the same)
    let from = &placed::read(&root)[MAIN];
    assert_eq!(Some(from.start_up_image()), placed::start_up_image(&root, "linux-cachyos").as_deref());
    // it is not asked for where nothing is signed
    fs::remove_file(at(&root, "/disk")).unwrap();
    let mut k = Keeper { own: on_a_disk, ..keeper(&root, None, &plenty, &none) };
    assert_eq!(k.image(&made("linux-cachyos", NEW)), 0);
    assert!(crate::own_disk::split(&boot::pe::section(&at(&root, MAIN), ".initrd").unwrap()) == boot::test_image("linux-cachyos", NEW));
}

#[test]
fn nothing_is_signed_for_a_disk_that_cannot_be_told_from_others() {
    let t = TempDir::new();
    let root = computer(&t);
    keys(&root, OURS);
    let sign = sbctl(&root);
    // (signed when nobody asked for its disk)
    assert_eq!(keeper(&root, Some(&sign), &plenty, &none).check(), 0);
    let before = read(&root, MAIN);
    let why = "the command line has resume=UUID=1";
    put(&root, "/disk", why.as_bytes());
    let mut k = Keeper { own: on_a_disk, ..keeper(&root, Some(&sign), &plenty, &none) };
    assert!(k.check() == 1 && k.said.iter().any(|l| l == &format!("{MAIN} stays as it was: {why}")), "{:?}", k.said);
    updated(&root);
    let mut k = Keeper { own: on_a_disk, ..keeper(&root, Some(&sign), &plenty, &none) };
    assert_eq!(k.image(&made("linux-cachyos", NEW)), 1);
    assert_eq!(k.said[2], format!("ERROR: {MAIN} stays as it was: {why}"));
    assert_eq!(read(&root, MAIN), before);
    let mut k = Keeper { own: on_a_disk, ..keeper(&root, Some(&sign), &plenty, &none) };
    assert_eq!(k.check(), 1);
    assert!(k.said.iter().any(|l| l.ends_with(why)) && read(&root, MAIN) == before, "{:?}", k.said);
}

#[test]
fn an_image_that_nothing_can_sign_any_more_comes_with_a_warning() {
    let t = TempDir::new();
    let root = computer(&t);
    updated(&root);
    // (the certificate that the installer signed it with)
    put(&root, "/var/lib/yggdrasil-install/secure-boot.pem", b"");
    let mut k = keeper(&root, None, &plenty, &none);
    assert_eq!(k.image(&made("linux-cachyos", NEW)), 0);
    assert_eq!(k.said[2..], [format!("WARNING: {MAIN} isn't signed: {}", keys::trouble(&root).unwrap())]);
    assert!(is_whole(&root) && of(&root, MAIN) == NEW);
    // sbctl signs with keys that are of a kind that nobody knows here
    keys(&root, OURS);
    put(&root, &format!("{}/db/db.key", crate::sbctl::KEYS), b"another kind");
    let sign = sbctl(&root);
    let mut k = keeper(&root, Some(&sign), &plenty, &none);
    assert!(keys::trouble(&root).is_some() && k.image(&made("linux-cachyos", NEW)) == 0);
    assert!(!k.said.iter().any(|l| l.contains("WARNING")), "{:?}", k.said);
}

/// Whether anything can be signed so that this computer starts it.
#[test]
fn what_an_image_needs_to_be_signed() {
    let t = TempDir::new();
    let root = computer(&t);
    keys(&root, OURS);
    let sign = sbctl(&root);
    let look = |signs: bool| keeper(&root, signs.then_some(&sign as boot::Signer), &plenty, &none).cannot_sign();
    let secure = |on: u8| put(&root, boot::SECURE_BOOT, &[6, 0, 0, 0, on]);
    let firmware = |has: &[u8]| put(&root, crate::sbctl::FIRMWARE_DB, &[&[7, 0, 0, 0][..], has].concat());
    assert_eq!((look(true), look(false)), (Ok(()), Ok(())));
    // the firmware takes others, which counts once Secure Boot is on
    firmware(THEIRS);
    for on in [0, 1] {
        secure(on);
        let not_enrolled = Err(crate::sbctl::NOT_ENROLLED.to_string());
        assert_eq!((look(true), look(false).is_ok()), (if on == 1 { not_enrolled } else { Ok(()) }, on == 0));
    }
    firmware(OURS);
    assert_eq!(look(true), Ok(()));
    // the keys are there, and only not mounted
    secure(0);
    put(&root, "/etc/fstab", b"UUID=1 /var/lib/sbctl btrfs subvol=/@keys 0 0\n");
    assert_eq!((look(true), look(false)), (Ok(()), Err(keys::NOT_MOUNTED.into())));
}

#[test]
fn a_start_looks_at_the_keys_first_and_never_beside_a_rollback() {
    let t = TempDir::new();
    let root = computer(&t);
    put(&root, "/proc/self/mountinfo", b"29 1 0:29 /@ / rw shared:1 - btrfs /dev/mapper/x rw\n");
    fs::create_dir_all(at(&root, "/var/lib/pacman")).unwrap();
    keys::tests::keys_in(&at(&root, keys::DIR), 1);
    let first = || {
        let on = keys::tests::Folders::default();
        (keys_first(&root, &on), on.log.take().len())
    };
    let nothing = (vec![], 0);
    put(&root, PENDING, b"the rollback to snapshot 3");
    assert_eq!(first(), nothing, "one waits for the restart");
    fs::remove_file(at(&root, PENDING)).unwrap();
    put(&root, "/proc/cmdline", format!("{NORMAL} systemd.volatile=overlay").as_bytes());
    assert_eq!(first(), nothing, "an older version from the boot menu");
    put(&root, "/proc/cmdline", NORMAL.as_bytes());
    let held = boot::lock(&root, &mut || {}, &|| false).unwrap();
    let went = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        let one = s.spawn(|| (first(), went.load(std::sync::atomic::Ordering::SeqCst)));
        std::thread::sleep(Duration::from_millis(300));
        went.store(true, std::sync::atomic::Ordering::SeqCst);
        drop(held);
        let said = vec!["from now on, restore points don't include the Secure Boot keys".to_string()];
        assert_eq!(one.join().unwrap(), ((said, 5), true), "one is at work");
    });
    fs::remove_file(at(&root, "/etc/kernel/cmdline")).unwrap();
    assert_eq!(first(), nothing, "GRUB");
}

/// The words for a FILE that nothing signs.
fn unsigned(file: &str) -> (i32, Vec<String>) {
    let words = format!(
        "ERROR: {file} isn't signed, and nothing signs it automatically: labyrinth-boot-keeper makes and signs the images of the presets \
         that it wrote. To sign this one by hand, as root: sbctl sign {file}"
    );
    (1, vec![words])
}

#[test]
fn an_image_of_somebody_else_s_preset_is_not_made_or_signed() {
    let t = TempDir::new();
    let root = computer(&t);
    let foreign = |uki: Option<&str>, preset| {
        let (image, kernel) = ("/boot/initramfs-x.img".into(), Some("/boot/vmlinuz-x".into()));
        Made { image, uki: uki.map(String::from), kernel, version: "x".into(), preset }
    };
    let ask = |made: &Made| {
        let before = tree(&at(&root, "/boot"));
        let mut k = keeper(&root, Some(&|_, _| panic!("nothing is signed")), &plenty, &none);
        let code = k.image(made);
        assert_eq!(tree(&at(&root, "/boot")), before);
        (code, k.said)
    };
    let quiet = || (0, Vec::<String>::new());
    let (theirs, by_hand) = (foreign(Some("/boot/EFI/Linux/x.efi"), true), foreign(Some("/tmp/x.efi"), false));
    // Secure Boot is off, and the firmware does not know the keys: it starts as it is
    assert_eq!((ask(&theirs), ask(&by_hand), ask(&foreign(None, false))), (quiet(), quiet(), quiet()));
    let in_no_entry = "/boot/initramfs-x.img isn't in any entry on /boot: only the image that Labyrinth's own preset names is";
    assert_eq!(ask(&foreign(None, true)), (0, vec![in_no_entry.to_string()]));
    put(&root, boot::SECURE_BOOT, &[6, 0, 0, 0, 1]);
    assert_eq!((ask(&theirs), ask(&by_hand)), (unsigned("/boot/EFI/Linux/x.efi"), quiet()));
    // it is off, and the firmware has the keys: it can be on after the next start
    put(&root, boot::SECURE_BOOT, &[6, 0, 0, 0, 0]);
    crate::sbctl::tests::keys(&root, b"the certificate");
    put(&root, "/sys/firmware/efi/efivars/db-d719b2cb-3d3a-4596-a3bc-dad00e67656f", b"....the certificate");
    assert_eq!(ask(&theirs), unsigned("/boot/EFI/Linux/x.efi"));
    // a preset with our start-up image and a unified image of its own
    let mixed = |uki: &str| Made { uki: Some(uki.into()), ..made("linux-cachyos", OLD) };
    assert_eq!(ask(&mixed("/boot/EFI/Linux/x.efi")), unsigned("/boot/EFI/Linux/x.efi"));
    // or one that names the main image's place: what mkinitcpio has made there stays as somebody wanted it
    let own = boot::preset_text("linux-cachyos") + "default_uki=\"/boot/EFI/Linux/labyrinth-linux-cachyos.efi\"\n";
    put(&root, "/etc/mkinitcpio.d/linux-cachyos.preset", own.as_bytes());
    put(&root, MAIN, b"somebody's");
    assert_eq!((ask(&mixed(MAIN)), read(&root, MAIN)), (unsigned(MAIN), b"somebody's".to_vec()));
    // in sbctl's list: that hook does not run after an update of the firmware, and mkinitcpio does
    listed(&root, "/boot/EFI/Linux/x.efi");
    let later = "ERROR: /boot/EFI/Linux/x.efi isn't signed yet: sbctl has it in its list, and signs it at the end of a kernel update. \
                 After any other update, sign it by hand, as root: sbctl sign /boot/EFI/Linux/x.efi";
    assert_eq!((ask(&theirs), ask(&mixed(MAIN))), ((1, vec![later.to_string()]), unsigned(MAIN)));
    // the program that signs it may be somebody's own, and mkinitcpio would not run that one after an error
    let own = "/etc/initcpio/post/uki-sbsign";
    put(&root, own, b"#!/bin/bash\n");
    assert_eq!(ask(&mixed(MAIN)), unsigned(MAIN), "nobody may run it");
    fs::set_permissions(at(&root, own), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let yet = format!(
        "WARNING: {MAIN} isn't signed yet. If none of the other programs in mkinitcpio's post folders signs it now, sign it by hand, as \
         root: sbctl sign {MAIN}"
    );
    assert_eq!(ask(&mixed(MAIN)), (0, vec![yet.clone()]));
    // (one that ran before this one has not done it, and one of the package's that is masked does not run at all)
    let (before, packaged) = ("/etc/initcpio/post/backup-image", "/usr/lib/initcpio/post/uki-sbsign");
    fs::rename(at(&root, own), at(&root, before)).unwrap();
    assert_eq!(ask(&mixed(MAIN)), unsigned(MAIN));
    put(&root, packaged, b"");
    fs::rename(at(&root, before), at(&root, packaged)).unwrap();
    assert_eq!(ask(&mixed(MAIN)), (0, vec![yet]));
    for nothing in ["/dev/null", "/no/such/program"] {
        std::os::unix::fs::symlink(nothing, at(&root, own)).unwrap();
        assert_eq!(ask(&mixed(MAIN)), unsigned(MAIN), "{nothing}");
        fs::remove_file(at(&root, own)).unwrap();
    }
    fs::remove_file(at(&root, packaged)).unwrap();
    // signed by whoever made it
    put(&root, MAIN, &{
        let mut image = boot::pe::tests::stub();
        boot::pe::tests::sign(&mut image);
        image
    });
    assert_eq!(ask(&mixed(MAIN)), quiet());
    // on a system that starts through GRUB nothing is said at all
    fs::remove_file(at(&root, "/etc/kernel/cmdline")).unwrap();
    assert_eq!((ask(&theirs), ask(&made("linux-cachyos", OLD))), (quiet(), quiet()));
}

/// Which program comes after ours is for bash to say: he sorts by the locale, not by the bytes of a name.
#[test]
fn a_signing_program_is_counted_on_when_bash_runs_it_after_ours() {
    for name in ["sb-sign", "sb_sign", "_sign", "SBSIGN", "Uki-sign", "uki-sign", "backup"] {
        let t = TempDir::new();
        let root = computer(&t);
        put(&root, boot::SECURE_BOOT, &[6, 0, 0, 0, 1]);
        put(&root, boot::SCRIPT, b"");
        let own = format!("/etc/initcpio/post/{name}");
        put(&root, &own, b"#!/bin/bash\n");
        fs::set_permissions(at(&root, &own), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let sorted = std::process::Command::new("bash").args(["-c", "echo *"]).current_dir(at(&root, "/etc/initcpio/post")).output();
        let after = String::from_utf8(sorted.unwrap().stdout).unwrap().trim() == format!("sbctl {name}");
        let theirs =
            Made { image: "/boot/initramfs-x.img".into(), uki: Some("/boot/EFI/Linux/x.efi".into()), ..made("linux-cachyos", OLD) };
        assert_eq!(keeper(&root, None, &plenty, &none).image(&theirs), i32::from(!after), "{name}");
    }
}

/// Saved once in sbctl's list, FILE is signed again by sbctl's pacman hook, which comes after mkinitcpio's.
fn listed(root: &str, file: &str) {
    put(root, crate::sbctl::FILES_JSON, format!("{{\"x\": {{\"file\": \"{file}\", \"output_file\": \"{file}\"}}}}").as_bytes());
}

/// An entry of somebody's own in the menu, with a start-up image of its own preset: sbctl's hook signed the kernel of it.
#[test]
fn the_kernel_of_somebody_s_own_entry_is_named_when_nothing_signs_it() {
    let t = TempDir::new();
    let root = computer(&t);
    put(&root, "/boot/loader/entries/mine.conf", b"title Mine\nlinux /vmlinuz-linux-cachyos\ninitrd /Initramfs-Mine.img\n");
    let kernel = "/boot/vmlinuz-linux-cachyos";
    put(&root, kernel, &boot::test_kernel(OLD));
    let ask = |image: &str, kernel: Option<&str>| {
        let (image, kernel) = (image.into(), kernel.map(String::from));
        let mut k = keeper(&root, None, &plenty, &none);
        (k.image(&Made { image, uki: None, kernel, version: OLD.into(), preset: true }), k.said)
    };
    let quiet = || (0, Vec::<String>::new());
    assert_eq!(ask("/boot/initramfs-mine.img", Some(kernel)), quiet(), "it starts as it is");
    put(&root, boot::SECURE_BOOT, &[6, 0, 0, 0, 1]);
    assert_eq!(ask("/boot/initramfs-mine.img", Some(kernel)), unsigned(kernel));
    // another start-up image for the same kernel, and one whose kernel the preset names by its version
    assert_eq!(ask("/boot/initramfs-other.img", Some(kernel)), unsigned(kernel));
    assert_eq!(ask("/boot/initramfs-mine.img", None), quiet());
    // (FAT tells no capitals apart)
    assert_eq!(ask("/boot/initramfs-other.img", Some("/boot/VMLINUZ-linux-cachyos")), unsigned("/boot/VMLINUZ-linux-cachyos"));
    // a preset like ours, with one more start-up image for that entry: the kernel of the preset is in no entry
    let copy = boot::kernel_copy("linux-cachyos");
    assert!(sh::is_file(&at(&root, &copy)) && !boot::pe::signed_file(&at(&root, &copy)));
    assert_eq!(ask("/boot/initramfs-mine.img", Some(&copy)), quiet());
    let in_no_entry = "/boot/initramfs-other.img isn't in any entry on /boot: only the image that Labyrinth's own preset names is";
    assert_eq!(ask("/boot/initramfs-other.img", Some("/boot/vmlinuz-other")), (0, vec![in_no_entry.to_string()]));
    // sbctl's hook signs it in a moment: it is in the list
    listed(&root, kernel);
    assert_eq!(ask("/boot/initramfs-mine.img", Some(kernel)), quiet());
    listed(&root, "/boot/vmlinuz-other");
    assert_eq!(ask("/boot/initramfs-mine.img", Some(kernel)), unsigned(kernel));
    // a person has signed it
    let mut signed = boot::test_kernel(OLD);
    boot::pe::tests::sign(&mut signed);
    put(&root, kernel, &signed);
    assert_eq!(ask("/boot/initramfs-mine.img", Some(kernel)), quiet());
}

/// Between the script and the preset an update was cut short: mkinitcpio still makes the image itself, by the preset of an earlier version.
#[test]
fn one_that_an_earlier_version_s_preset_had_made_is_made_anew() {
    let t = TempDir::new();
    let root = computer(&t);
    boot::test_earlier_presets(&root, "labyrinth", &KERNELS);
    updated(&root);
    put(&root, MAIN, b"mkinitcpio's");
    let mut k = keeper(&root, None, &plenty, &none);
    assert_eq!(k.image(&Made { uki: Some(MAIN.into()), ..made("linux-cachyos", NEW) }), 0, "{:?}", k.said);
    assert!(is_whole(&root) && of(&root, MAIN) == NEW);
}

#[test]
fn a_system_without_an_id_is_told_that_it_gets_no_image() {
    let t = TempDir::new();
    let root = computer(&t);
    put(&root, "/etc/os-release", b"NAME=Labyrinth\n");
    let ask = |work: &dyn Fn(&mut Keeper) -> i32| {
        let mut k = keeper(&root, None, &plenty, &none);
        (work(&mut k), k.said.len(), k.said.concat().contains("the system's ID can't be read"))
    };
    assert_eq!(ask(&|k| k.image(&made("linux-cachyos", OLD))), (1, 1, true));
    placed::checked(&root, &[]).unwrap();
    assert_eq!(ask(&|k| k.check()), (1, 1, true));
    assert_eq!(placed::take_checked(&root), None, "it has looked at nothing, and what an earlier one found is old");
    // (that of a preset of somebody's own is none of this one's)
    let theirs = Made { image: "/boot/initramfs-x.img".into(), uki: Some("/boot/EFI/Linux/x.efi".into()), ..made("linux-cachyos", OLD) };
    assert_eq!(ask(&|k| k.image(&theirs)), (0, 0, false));
}

#[test]
fn a_start_with_all_as_it_was_asks_the_partition_nothing() {
    let t = TempDir::new();
    let root = computer(&t);
    let disk = Fat::new();
    let list = fs::metadata(at(&root, placed::LIST)).unwrap().modified().unwrap();
    let mut k = Keeper { disk: &disk, ..keeper(&root, None, &plenty, &none) };
    assert_eq!((k.check(), k.said), (0, vec![]));
    assert_eq!(disk.said(), "");
    // (the last shutdown may have ended a run of `sync`: the path unit has one started, which the start does not wait for)
    assert!(sh::exists(&at(&root, CHANGED)));
    assert_eq!(fs::metadata(at(&root, placed::LIST)).unwrap().modified().unwrap(), list);
    assert_eq!([placed::take_checked(&root), placed::take_checked(&root)], [Some(vec![]), None], "what it found, once");
}

#[test]
fn a_start_makes_an_image_again_that_is_not_as_it_was() {
    type Change<'a> = &'a dyn Fn(&str);
    let (other, none_of_it) = ("it wasn't the one that this system made last", "no image was recorded for the current startup image");
    let changes: [(&str, Change, &str); 8] = [
        (
            "one byte is another one",
            &|r| {
                let mut b = read(r, MAIN);
                *b.last_mut().unwrap() ^= 1;
                put(r, MAIN, &b);
            },
            other,
        ),
        ("it is empty", &|r| put(r, MAIN, b""), other),
        ("it is not there", &|r| fs::remove_file(at(r, MAIN)).unwrap(), other),
        ("the folder is not there", &|r| fs::remove_dir_all(at(r, "/boot/EFI")).unwrap(), other),
        ("an update was cut short before it was made", &updated, none_of_it),
        ("the list is lost", &|r| fs::remove_file(at(r, placed::LIST)).unwrap(), none_of_it),
        ("the list is cut short", &|r| put(r, placed::LIST, &read(r, placed::LIST)[..90]), none_of_it),
        (
            "another system's rollback wrote both",
            &|r| {
                for path in [MAIN, LTS] {
                    put(r, path, b"another system's");
                }
            },
            other,
        ),
    ];
    for (what, change, why) in changes {
        let t = TempDir::new();
        let root = computer(&t);
        change(&root);
        let mut k = keeper(&root, None, &plenty, &none);
        assert_eq!(k.check(), 0, "{what}: {:?}", k.said);
        assert!(is_whole(&root), "{what}: {:?}", k.said);
        let version = boot::kernels(&root).into_iter().find(|k| k.0 == "linux-cachyos").unwrap().1;
        assert_eq!(of(&root, MAIN), version, "{what}");
        assert!(k.said.contains(&format!("made {MAIN} again: {why}")), "{what}: {:?}", k.said);
        assert_eq!(keeper(&root, None, &plenty, &none).check(), 0);
    }
}

#[test]
fn a_start_says_which_image_cannot_be_made_and_goes_on_with_the_others() {
    let t = TempDir::new();
    let root = computer(&t);
    put(&root, MAIN, b"changed");
    put(&root, LTS, b"changed");
    put(&root, &boot::image("linux-cachyos"), b"half");
    let mut k = keeper(&root, None, &plenty, &none);
    assert_eq!(k.check(), 1);
    assert_eq!(k.said.len(), 2, "{:?}", k.said);
    assert!(k.said.iter().any(|l| l.starts_with(&format!("{MAIN} stays as it was: "))), "{:?}", k.said);
    assert!(placed::is_there(&root, LTS) && read(&root, MAIN) == b"changed");
    assert_eq!(placed::take_checked(&root), Some(vec![MAIN.into()]), "the look after it does not read them again");
    // two versions of one kernel have one image, and one line; and a file without content is no image
    boot::test_system(&root, "labyrinth", &[("linux-cachyos", NEW)]);
    put(&root, MAIN, b"");
    let mut k = keeper(&root, None, &plenty, &none);
    assert_eq!((k.check(), k.said.len()), (1, 1), "{:?}", k.said);
    assert!(k.said[0].starts_with(&format!("{MAIN} isn't there: ")), "{:?}", k.said);
    // each of several that cannot be made is named for that look
    let t = TempDir::new();
    let root = computer(&t);
    for (image, base) in [(MAIN, "linux-cachyos"), (LTS, "linux-cachyos-lts")] {
        put(&root, image, b"changed");
        put(&root, &boot::image(base), b"half");
    }
    let code = keeper(&root, None, &plenty, &none).check();
    let mut bad = placed::take_checked(&root).unwrap();
    bad.sort();
    assert_eq!((code, bad), (1, vec![LTS.to_string(), MAIN.into()]));
    // a kernel that an update had taken half away is none that can be made; what is wrong with its image is left to the look
    let t = TempDir::new();
    let root = computer(&t);
    let version = boot::kernels(&root).into_iter().find(|(base, _)| base == "linux-cachyos-lts").unwrap().1;
    fs::remove_file(at(&root, &format!("/usr/lib/modules/{version}/pkgbase"))).unwrap();
    let mut update = Unfinished::default();
    update.left.insert("linux-cachyos-lts".into());
    update.write(&root).unwrap();
    let checked = || (keeper(&root, None, &plenty, &none).check(), placed::take_checked(&root));
    assert_eq!(checked(), (0, Some(vec![])));
    put(&root, LTS, b"changed");
    assert_eq!(checked(), (0, Some(vec![LTS.into()])));
}

/// mkinitcpio's hook has made the image while a start waited for it.
#[test]
fn a_start_makes_no_image_again_that_is_as_it_should_be_by_then() {
    use std::os::unix::fs::MetadataExt;
    let t = TempDir::new();
    let root = computer(&t);
    let whole = read(&root, MAIN);
    put(&root, MAIN, b"changed");
    let inode = || fs::metadata(at(&root, MAIN)).unwrap().ino();
    let held = boot::lock(&root, &mut || {}, &|| false).unwrap();
    let before = inode();
    std::thread::scope(|s| {
        let one = s.spawn(|| keeper(&root, None, &plenty, &none).check());
        std::thread::sleep(Duration::from_millis(300));
        fs::write(at(&root, MAIN), &whole).unwrap();
        drop(held);
        assert_eq!(one.join().unwrap(), 0);
    });
    assert_eq!((inode(), read(&root, MAIN) == whole), (before, true));
}

#[test]
fn where_nobody_knows_how_much_room_there_is_nothing_is_made_and_nothing_goes() {
    let t = TempDir::new();
    let root = computer(&t);
    for n in [3, 5] {
        add_snapshot(&root, n, "pre", "pacman -Syu", true);
    }
    assert!(keeper(&root, None, &plenty, &none).sync());
    let all = entries(&root);
    let unknown = |_: &str| None;
    let mut k = keeper(&root, None, &unknown, &none);
    assert!(k.sync());
    assert_eq!((k.said, entries(&root), all.len()), (vec![], all.clone(), 8));
    updated(&root);
    let mut k = keeper(&root, None, &unknown, &none);
    assert_eq!((k.image(&made("linux-cachyos", NEW)), of(&root, MAIN).as_str()), (1, OLD), "{:?}", k.said);
}

#[test]
fn the_older_version_of_the_kernel_that_starts_by_itself_goes_last_and_the_only_one_never() {
    let t = TempDir::new();
    let root = computer(&t);
    let boot = at(&root, "/boot");
    add_snapshot(&root, 3, "pre", "pacman -Syu", true);
    add_snapshot(&root, 5, "pre", "pacman -Syu", true);
    assert!(keeper(&root, None, &plenty, &none).sync());
    // too little by one byte, and one image less is enough
    let size = boot::tree_bytes(&boot) + boot::reserve(&root, "labyrinth", 0) - 1;
    let free = |_: &str| Some(size.saturating_sub(boot::tree_bytes(&boot)));
    let mut k = keeper(&root, None, &free, &none);
    assert!(k.sync());
    let of_three = || entries(&root).into_iter().filter(|f| f.contains("3-linux")).collect::<Vec<_>>();
    assert!(of_three().len() == 2 && of_three().iter().all(|f| !f.contains("lts")), "{:?} {:?}", of_three(), k.said);
    // the newest one gets no image, and there is no room: the older one is the only way back
    let t = TempDir::new();
    let root = computer(&t);
    add_snapshot(&root, 3, "pre", "pacman -Syu", true);
    assert!(keeper(&root, None, &plenty, &none).sync());
    let before = entries(&root);
    add_snapshot(&root, 5, "pre", "pacman -Syu", true);
    KERNELS.iter().for_each(|(base, _)| put(&root, &format!("/.snapshots/5/snapshot{}", boot::image(base)), b"half"));
    let mut k = keeper(&root, None, &|_| Some(1000), &none);
    assert!(k.sync());
    assert_eq!((entries(&root), before.len()), (before.clone(), 4), "{:?}", k.said);
}

#[test]
fn a_start_leaves_alone_what_is_not_its_to_make() {
    type Change<'a> = &'a dyn Fn(&str);
    let preset = |r: &str, more: &str| {
        let own = boot::preset_text("linux-cachyos") + more;
        put(r, "/etc/mkinitcpio.d/linux-cachyos.preset", own.as_bytes());
    };
    let changes: [(&str, Change); 5] = [
        ("GRUB", &|r| fs::remove_file(at(r, "/etc/kernel/cmdline")).unwrap()),
        ("an older version", &|r| put(r, "/proc/cmdline", OLDER.as_bytes())),
        ("a person's preset makes its own", &|r| preset(r, "default_uki=\"/boot/EFI/Linux/labyrinth-linux-cachyos.efi\"\n")),
        ("one that names it in a way that cannot be read here", &|r| preset(r, "default_uki=\"$HERE/linux-cachyos.efi\"\n")),
        ("mkinitcpio makes them, for somebody else's script stands instead of ours", &|r| {
            put(r, boot::SCRIPT, b"#!/bin/sh\n");
            for (base, _) in KERNELS {
                put(r, &format!("/etc/mkinitcpio.d/{base}.preset"), boot::preset_alone("labyrinth", base).as_bytes());
            }
        }),
    ];
    for (what, change) in changes {
        let t = TempDir::new();
        let root = computer(&t);
        put(&root, MAIN, b"somebody else's");
        change(&root);
        let before = (tree(&root), read(&root, MAIN), placed::read(&root));
        let mut k = keeper(&root, None, &plenty, &none);
        assert_eq!(k.check(), 0, "{what}: {:?}", k.said);
        let _ = placed::take_checked(&root);
        let follows = !["GRUB", "an older version"].contains(&what);
        assert_eq!(fs::remove_file(at(&root, CHANGED)).is_ok(), follows, "{what}: the menu follows the snapshots");
        assert_eq!((tree(&root), read(&root, MAIN), placed::read(&root)), before, "{what}: {:?}", k.said);
        assert_eq!(k.said, Vec::<String>::new(), "{what}: the journal would have it at every start");
    }
    // nor is a preset of somebody's own told where that of another kernel is written
    let t = TempDir::new();
    let root = computer(&t);
    preset(&root, "default_uki=\"/boot/EFI/Linux/mine.efi\"\n");
    let start = || {
        fs::remove_file(at(&root, "/etc/mkinitcpio.d/linux-cachyos-lts.preset")).unwrap();
        let mut k = keeper(&root, None, &plenty, &none);
        (k.check(), k.said)
    };
    assert_eq!(start(), (0, vec!["wrote the preset for linux-cachyos-lts".to_string()]));
    // (whoever asks for the presets is told)
    let stays = "linux-cachyos.preset isn't one of Labyrinth's, so it stays as it is, and its images are made the way it says";
    assert_eq!(presets(&root, NORMAL, true, true), (vec![stays.to_string()], 0));
}

/// What depmod writes for the kernel VERSION, which has one module, with this TEXT in it.
fn modules(root: &str, version: &str, text: &[u8]) {
    let files = [("modules.dep", &b"a.ko.zst:\n"[..]), ("modules.dep.bin", b"the same"), ("modules.devname", b""), ("a.ko.zst", text)];
    for (file, text) in files {
        put(root, &format!("/usr/lib/modules/{version}/{file}"), text);
    }
}

/// A computer whose kernel was `updated`, as far as mkinitcpio's start-up image. Both kernels have their modules, and the old one starts.
fn updated_with_modules(t: &TempDir) -> String {
    let root = computer(t);
    updated(&root);
    put(&root, boot::SECURE_BOOT, &[6, 0, 0, 0, 0]);
    for version in [OLD, NEW] {
        modules(&root, version, b"a module");
    }
    let lists = ["dep.bin", "alias.bin", "softdep"].map(|l| format!("usr/lib/modules/{NEW}/modules.{l}"));
    let files: Vec<(&str, &[u8])> = ["init"].into_iter().chain(lists.iter().map(String::as_str)).map(|f| (f, &b"x"[..])).collect();
    put(&root, &boot::image("linux-cachyos"), &boot::initramfs::tests::cpio(&files));
    root
}

/// The same version installed again can have modules in the memory only while its start-up image is on the disk already.
#[test]
fn a_cut_while_the_root_is_written_out_leaves_the_image_that_starts() {
    let t = TempDir::new();
    let (root, cut) = (updated_with_modules(&t), t.p("cut"));
    let disk: &'static Fat = Box::leak(Box::new(Fat::new()));
    let (from, to) = (root.clone(), cut.clone());
    *disk.watch.borrow_mut() = Box::new(move || {
        let flushes = disk.asked.borrow().last().is_some_and(|a| a.starts_with("flush "));
        if flushes && !sh::exists(&to) {
            assert_eq!(sh::combined(&["cp", "-a", &from, &to]).0, 0);
        }
    });
    let mut k = Keeper { disk, ..keeper(&root, None, &plenty, &none) };
    assert_eq!((k.image(&made("linux-cachyos", NEW)), of(&root, MAIN).as_str()), (0, NEW), "{:?}", k.said);
    let check = |text: &[u8]| {
        put(&cut, &format!("/usr/lib/modules/{NEW}/a.ko.zst"), text);
        let mut k = keeper(&cut, None, &plenty, &none);
        (k.check(), k.said, of(&cut, MAIN))
    };
    let stays = format!("{MAIN} stays as it was: some modules of the kernel {NEW} are missing");
    assert_eq!(check(b""), (1, vec![stays], OLD.into()));
    let again = format!("made {MAIN} again: no image was recorded for the current startup image");
    assert_eq!(check(b"a module"), (0, vec![again], NEW.into()));
}

/// The modules of the new kernel were unpacked just before a power cut, and have no content. The image from before starts, for
/// labyrinth-kernel-modules has kept the modules of that kernel.
#[test]
fn an_image_that_starts_does_not_make_way_for_one_whose_modules_are_not_there() {
    let t = TempDir::new();
    let root = updated_with_modules(&t);
    modules(&root, NEW, b"");
    let ask = |work: &dyn Fn(&mut Keeper) -> i32| {
        let mut k = keeper(&root, None, &plenty, &none);
        (work(&mut k), k.said.pop().unwrap(), of(&root, MAIN))
    };
    let stays = format!("{MAIN} stays as it was: some modules of the kernel {NEW} are missing");
    assert_eq!(ask(&|k| k.image(&made("linux-cachyos", NEW))), (1, format!("ERROR: {stays}"), OLD.into()));
    assert_eq!(ask(&|k| k.check()), (1, stays, OLD.into()));
    assert_eq!(placed::take_checked(&root), Some(vec![]), "the old one is the one in the list");
    // (the list is lost, and nobody knows any more which one that is: it is whole)
    let list = read(&root, placed::LIST);
    put(&root, placed::LIST, b"");
    assert_eq!(ask(&|k| k.check()).2, OLD);
    // half of one, and one that is in the list and is not what was put there, make way
    let image = read(&root, MAIN);
    let mut another = image.clone();
    boot::pe::tests::sign(&mut another);
    for (what, there, list) in [("half", &image[..image.len() - 100], &b""[..]), ("another", &another, &list)] {
        put(&root, placed::LIST, list);
        put(&root, MAIN, there);
        assert_eq!(boot::pe::whole(&at(&root, MAIN)), what == "another");
        assert_eq!(placed::still_starts(&root, MAIN), None, "{what}");
        let (code, said, there) = ask(&|k| k.check());
        assert_eq!((code, there.as_str()), (0, NEW), "{what}: {said}");
    }
    put(&root, placed::LIST, &list);
    put(&root, MAIN, &image);
    // where the one from before does not start either, the new one is the better one: the start-up image has what finds the disk
    fs::remove_dir_all(at(&root, &format!("/usr/lib/modules/{OLD}"))).unwrap();
    assert_eq!(ask(&|k| k.check()), (0, format!("made {MAIN} again: no image was recorded for the current startup image"), NEW.into()));
}

/// A system of an earlier version: its presets have mkinitcpio make the images on /boot, and there is no list.
#[test]
fn a_start_after_the_update_from_an_earlier_version_changes_the_presets_and_makes_the_images() {
    let t = TempDir::new();
    let root = computer(&t);
    for f in [placed::LIST, boot::SCRIPT, &boot::kernel_copy("linux-cachyos"), &boot::kernel_copy("linux-cachyos-lts")] {
        fs::remove_file(at(&root, f)).unwrap();
    }
    boot::test_earlier_presets(&root, "labyrinth", &KERNELS);
    put(&root, "/boot/vmlinuz-linux-cachyos", b"kernel");
    // while pacman works, its own hooks do it
    put(&root, "/var/lib/pacman/db.lck", b"");
    let busy = fs::File::open(at(&root, "/var/lib/pacman/db.lck")).unwrap();
    let mut k = keeper(&root, None, &plenty, &none);
    let _ = (k.check(), busy);
    assert!(!sh::exists(&at(&root, boot::SCRIPT)), "{:?}", k.said);
    fs::remove_file(at(&root, "/var/lib/pacman/db.lck")).unwrap();
    let mut k = keeper(&root, None, &plenty, &none);
    assert_eq!(k.check(), 0);
    let expected = [
        "wrote the preset for linux-cachyos-lts".into(),
        "wrote the preset for linux-cachyos".into(),
        format!("made {LTS} again: no image was recorded for the current startup image"),
        format!("made {MAIN} again: no image was recorded for the current startup image"),
    ];
    let sorted = |mut v: Vec<String>| {
        v.sort();
        v
    };
    assert_eq!(sorted(k.said), sorted(expected.to_vec()));
    assert!(!sh::exists(&at(&root, "/var/lib/pacman/db.lck")), "pacman can work again");
    // (the kernel's old copy can be another system's)
    assert_eq!(tree(&at(&root, "/boot")).len(), 3);
}

#[test]
fn the_image_of_a_kernel_that_is_gone_goes_once_another_one_is_as_it_should_be() {
    let t = TempDir::new();
    let root = computer(&t);
    let theirs = "/boot/EFI/Linux/labyrinth-linux-cachyos-fallback.efi";
    put(&root, theirs, b"a person's own");
    let removed = |disk: &Fat| {
        let mut k = Keeper { disk, ..keeper(&root, None, &plenty, &none) };
        (k.removed(), k.said)
    };
    assert_eq!(removed(&Fat::new()), (0, vec![]), "both are installed");
    // mkinitcpio's hook has taken what the preset names
    fs::remove_dir_all(at(&root, &format!("/usr/lib/modules/{}", KERNELS[1].1))).unwrap();
    for f in [boot::image("linux-cachyos-lts"), boot::kernel_copy("linux-cachyos-lts"), "/etc/mkinitcpio.d/linux-cachyos-lts.preset".into()]
    {
        fs::remove_file(at(&root, &f)).unwrap();
    }
    let stays = |why: &str| (1, vec![format!("{LTS} stays in the boot menu, even though the kernel isn't installed anymore: {why}")]);
    let (main, list) = (read(&root, MAIN), placed::read(&root));
    put(&root, MAIN, b"changed");
    assert_eq!(removed(&Fat::new()), stays("there's no other valid image"));
    put(&root, MAIN, &main);
    put(&root, PENDING, b"a rollback");
    let (code, said) = removed(&Fat::new());
    assert!(code == 1 && said[0].contains("restart first: a rollback is waiting"), "{said:?}");
    fs::remove_file(at(&root, PENDING)).unwrap();
    let damaged = Fat::new();
    damaged.finds.replace(vec!["Reclaimed 12 unused clusters (49152 bytes)."; 3]);
    assert_eq!(removed(&damaged).0, 1);
    put(&root, "/proc/cmdline", OLDER.as_bytes());
    assert_eq!(removed(&Fat::new()), (0, vec![]), "an older version changes nothing");
    put(&root, "/proc/cmdline", NORMAL.as_bytes());
    assert_eq!((tree(&at(&root, "/boot")).len(), placed::read(&root)), (3, list.clone()));

    let said = format!("removed {LTS}: the kernel isn't installed anymore");
    assert_eq!(removed(&Fat::new()), (0, vec![said]));
    assert_eq!(tree(&at(&root, "/boot/EFI/Linux")), ["labyrinth-linux-cachyos-fallback.efi", "labyrinth-linux-cachyos.efi"]);
    assert_eq!(placed::read(&root).into_iter().collect::<Vec<_>>(), [(MAIN.to_string(), list[MAIN].clone())]);
    assert_eq!(removed(&Fat::new()), (0, vec![]));
    // the last kernel's stays: nothing else would start
    fs::remove_dir_all(at(&root, &format!("/usr/lib/modules/{OLD}"))).unwrap();
    assert_eq!(removed(&Fat::new()).0, 1);
    assert_eq!(of(&root, MAIN), OLD);
}

/// The removal of a kernel was cut short before its last hooks, or an update of it was, and the computer started with its image.
#[test]
fn a_start_takes_the_image_of_a_kernel_away_that_is_gone_and_not_that_of_one_whose_update_was_cut_short() {
    let t = TempDir::new();
    let root = computer(&t);
    let (package, version) = ("linux-cachyos-lts", KERNELS[1].1);
    fs::remove_dir_all(at(&root, &format!("/usr/lib/modules/{version}"))).unwrap();
    let run = |work: &dyn Fn(&mut Keeper) -> i32| {
        let mut k = keeper(&root, None, &plenty, &none);
        (work(&mut k), k.said, sh::exists(&at(&root, LTS)))
    };
    let (stays, check, removed) = ((0, vec![], true), |k: &mut Keeper| k.check(), |k: &mut Keeper| k.removed());
    // its files were gone, and not yet what pacman knows of it
    let folder = "/var/lib/pacman/local/linux-cachyos-lts-6.18.1-2";
    let files = ["pkgbase", "vmlinuz"].map(|f| format!("usr/lib/modules/{version}/{f}\n")).concat();
    put(&root, &format!("{folder}/files"), format!("%FILES%\n{files}\n").as_bytes());
    assert_eq!((run(&check), run(&removed)), (stays.clone(), stays.clone()));
    // that as well: the start that finds the update open, and those after it
    fs::remove_dir_all(at(&root, folder)).unwrap();
    let open = Open { packages: vec![(package.into(), Some("6.18.1-2".into()))], log: 0 };
    Unfinished { open: Some(open), ..Default::default() }.write(&root).unwrap();
    assert_eq!(run(&check), stays);
    Unfinished { left: [package.to_string()].into(), ..Default::default() }.write(&root).unwrap();
    assert_eq!((run(&check), run(&removed)), (stays.clone(), stays.clone()));
    // (a full disk keeps only the note from being written there)
    Unfinished::default().write(&root).unwrap();
    put(&root, update_end::PROBLEM, format!("{{\"packages\": [\"{package}\"]}}").as_bytes());
    assert_eq!((run(&check), run(&removed)), (stays.clone(), stays.clone()));
    fs::remove_file(at(&root, update_end::PROBLEM)).unwrap();
    // it was the removal; while pacman works that is its own hooks' to do
    put(&root, "/var/lib/pacman/db.lck", b"");
    let busy = fs::File::open(at(&root, "/var/lib/pacman/db.lck")).unwrap();
    assert_eq!((run(&check), busy.metadata().is_ok()), (stays, true));
    drop(busy);
    // (a killed pacman's lock is nobody's)
    let main = read(&root, MAIN);
    assert_eq!(run(&check), (0, vec![format!("removed {LTS}: the kernel isn't installed anymore")], false));
    assert_eq!((run(&check), read(&root, MAIN)), ((0, vec![], false), main));
}

#[test]
fn a_start_says_that_the_image_of_a_kernel_that_is_gone_stays_while_no_other_one_starts() {
    let t = TempDir::new();
    let root = computer(&t);
    fs::remove_dir_all(at(&root, &format!("/usr/lib/modules/{}", KERNELS[1].1))).unwrap();
    put(&root, MAIN, b"changed");
    put(&root, &boot::image("linux-cachyos"), b"half");
    let mut k = keeper(&root, None, &plenty, &none);
    assert_eq!((k.check(), k.said.len(), sh::exists(&at(&root, LTS))), (1, 2, true));
    assert!(k.said[1].ends_with("there's no other valid image"), "{:?}", k.said);
    // that one goes, and another one could not be made: the exit code is that one's
    let t = TempDir::new();
    let root = computer(&t);
    fs::remove_dir_all(at(&root, &format!("/usr/lib/modules/{}", KERNELS[1].1))).unwrap();
    boot::test_system(&root, "labyrinth", &[("linux-other", "6.12.1-1-other")]);
    put(&root, &boot::image("linux-other"), b"half");
    let mut k = keeper(&root, None, &plenty, &none);
    assert_eq!((k.check(), sh::exists(&at(&root, LTS))), (1, false), "{:?}", k.said);
}

#[test]
fn the_name_of_a_main_image_tells_its_kernel() {
    let of = |path: &'static str| placed::kernel_of("labyrinth", path);
    assert_eq!((of(MAIN), of(LTS)), (Some("linux-cachyos"), Some("linux-cachyos-lts")));
    for other in [
        "/boot/labyrinth-linux-cachyos.efi",
        "/boot/EFI/Linux/old/labyrinth-linux-cachyos.efi",
        "/boot/EFI/Linux/other-linux-cachyos.efi",
        "/boot/EFI/Linux/labyrinth-linux-cachyos.efi.signed",
        "/boot/EFI/Linux/labyrinth-.efi",
        "/boot/EFI/Linux/labyrinth-linux $1.efi",
    ] {
        assert_eq!(of(other), None, "{other}");
    }
}

#[test]
fn what_an_image_does_not_tell_of_its_kernel_and_its_start_up_image_is_not_known() {
    let t = TempDir::new();
    let root = computer(&t);
    let mut versions = placed::versions(&root).unwrap();
    versions.sort();
    assert_eq!(versions, [KERNELS[1].1, OLD]);
    let mut nameless = vec![];
    boot::pe::write(&boot::pe::tests::stub(), &[(".uname", boot::pe::Source::Bytes(b"x".to_vec()))], &mut nameless).unwrap();
    // (its sizes in the memory and in the file)
    let header = nameless.windows(8).position(|w| w == b".uname\0\0").unwrap();
    [8, 16].iter().for_each(|field| nameless[header + field..][..4].fill(0));
    put(&root, MAIN, &nameless);
    assert_eq!(placed::versions(&root), None);
    // another start-up image of the same second
    let image = at(&root, &boot::image("linux-cachyos"));
    dated(&image, 9);
    let before = placed::start_up_image(&root, "linux-cachyos");
    fs::write(&image, b"another one").unwrap();
    dated(&image, 9);
    assert!(before.is_some() && placed::start_up_image(&root, "linux-cachyos") != before);
}

#[test]
fn an_image_that_somebody_s_own_preset_names_counts_when_it_has_the_installed_kernel() {
    let t = TempDir::new();
    let root = computer(&t);
    let mine = "/boot/EFI/Linux/mine.efi";
    fs::remove_dir_all(at(&root, &format!("/usr/lib/modules/{}", KERNELS[1].1))).unwrap();
    put(&root, "/etc/mkinitcpio.d/linux-cachyos.preset", format!("PRESETS=('default')\ndefault_uki={mine}\n").as_bytes());
    let removed = || {
        let mut k = keeper(&root, None, &plenty, &none);
        (k.removed(), k.said.concat().ends_with("there's no other valid image"), sh::exists(&at(&root, LTS)))
    };
    // it is not there; it is cut short; it has another kernel
    put(&root, boot::SECURE_BOOT, &[6, 0, 0, 0, 0]);
    assert_eq!(removed(), (1, true, true));
    let image = read(&root, MAIN);
    put(&root, mine, &image[..image.len() - 1]);
    assert_eq!(removed(), (1, true, true));
    put(&root, mine, &read(&root, LTS));
    assert_eq!(removed(), (1, true, true));
    // the firmware refuses it, or may: it is not signed
    fs::remove_file(at(&root, boot::SECURE_BOOT)).unwrap();
    put(&root, mine, &image);
    assert_eq!(removed(), (1, true, true));
    put(&root, boot::SECURE_BOOT, &[6, 0, 0, 0, 1]);
    assert_eq!(removed(), (1, true, true));
    put(&root, boot::SECURE_BOOT, &[6, 0, 0, 0, 0]);
    assert_eq!(removed(), (0, false, false));
}

/// The same with Secure Boot on, where the image is signed.
#[test]
fn a_signed_image_of_somebody_s_own_preset_counts_with_secure_boot_on() {
    let t = TempDir::new();
    let root = computer(&t);
    fs::remove_dir_all(at(&root, &format!("/usr/lib/modules/{}", KERNELS[1].1))).unwrap();
    put(&root, "/etc/mkinitcpio.d/linux-cachyos.preset", b"PRESETS=('default')\ndefault_uki=/boot/EFI/Linux/mine.efi\n");
    let mut image = read(&root, MAIN);
    boot::pe::tests::sign(&mut image);
    put(&root, "/boot/EFI/Linux/mine.efi", &image);
    put(&root, boot::SECURE_BOOT, &[6, 0, 0, 0, 1]);
    assert_eq!(keeper(&root, None, &plenty, &none).removed(), 0);
}

#[test]
fn one_that_is_gone_already_leaves_the_list_too() {
    let t = TempDir::new();
    let root = computer(&t);
    fs::remove_dir_all(at(&root, &format!("/usr/lib/modules/{}", KERNELS[1].1))).unwrap();
    fs::remove_file(at(&root, LTS)).unwrap();
    assert_eq!(keeper(&root, None, &plenty, &none).removed(), 0);
    assert_eq!(placed::read(&root).into_keys().collect::<Vec<_>>(), [MAIN]);
}

/// Less room on /boot than a rollback needs for the main images beside those that are there.
#[test]
fn the_older_one_of_two_versions_makes_room_for_the_main_images() {
    let t = TempDir::new();
    let root = computer(&t);
    add_snapshot(&root, 3, "pre", "pacman -Syu", true);
    add_snapshot(&root, 5, "pre", "pacman -Syu", true);
    let free = Cell::new(u64::MAX);
    let game = Cell::new(false);
    let sync = |bytes: u64, plays: bool| {
        free.set(bytes);
        game.set(plays);
        let (room, playing) = (|_: &str| Some(free.get()), || game.get());
        let mut k = Keeper { game: &playing, ..keeper(&root, None, &room, &none) };
        assert!(k.sync());
        k.said
    };
    assert_eq!(sync(u64::MAX, false).len(), 4);
    let all = entries(&root);
    let need = boot::reserve(&root, "labyrinth", 0);
    assert_eq!((all.len(), sync(need, false)), (8, vec![]), "just enough");
    // not in a game, and not while an update runs, which the entry may be for
    assert_eq!(sync(need - 1, true), Vec::<String>::new());
    put(&root, package_hold::STATE, b"");
    assert_eq!(sync(need - 1, false), Vec::<String>::new());
    fs::remove_file(at(&root, package_hold::STATE)).unwrap();
    assert_eq!(entries(&root), all);
    let said = sync(need - 1, false);
    let gone = |entry: &str| {
        said.iter()
            .filter(|l| l.starts_with(&format!("removed the entry {entry} to make room for the next update or a rollback: /boot has ")))
            .count()
    };
    assert_eq!((gone("snapshot-3-linux-cachyos.conf"), gone("snapshot-3-linux-cachyos-lts.conf")), (1, 1), "{said:?}");
    assert!(said.iter().all(|l| !l.starts_with("removed") || l.contains(" to make room for the next update or a rollback: ")), "{said:?}");
    // and it is said when that is not enough
    let little = said.iter().filter(|l| l.starts_with("there might not be enough room for the next update or a rollback: /boot has "));
    assert_eq!(little.count(), 1, "{said:?}");
    // the newest one is the way back from the last update
    assert_eq!(entries(&root), all.iter().filter(|f| f.contains("5-linux")).cloned().collect::<Vec<_>>());
    // and with the room there is again it comes back
    assert_eq!(sync(u64::MAX, false).len(), 2);
    assert_eq!(entries(&root), all);
}

/// Makes the start-up images of snapshot N larger by so much: what goes for another version has to be worth more than `MORE`.
fn larger(root: &str, n: u64, by: u64) {
    for (base, _) in KERNELS {
        let image = format!("/.snapshots/{n}/snapshot{}", boot::image(base));
        put(root, &image, &[read(root, &image), vec![0; by as usize]].concat());
    }
}

#[test]
fn the_older_one_of_two_versions_makes_room_for_the_newest_one_too() {
    let t = TempDir::new();
    let root = computer(&t);
    let (boot, size) = (at(&root, "/boot"), Cell::new(u64::MAX));
    let sync = || {
        let free = |_: &str| Some(size.get() - boot::tree_bytes(&boot));
        let mut k = keeper(&root, None, &free, &none);
        assert!(k.sync());
        (k.said, [3, 5].map(|n| entries(&root).iter().filter(|f| f.contains(&format!("{n}-linux"))).count()))
    };
    add_snapshot(&root, 3, "pre", "pacman -Syu", true);
    larger(&root, 3, 2 * MORE);
    assert_eq!(sync().1, [4, 0]);
    // enough for the next update, and not for another version beside that
    size.set(boot::tree_bytes(&boot) + boot::reserve(&root, "labyrinth", 0) + 1000);
    add_snapshot(&root, 5, "pre", "pacman -Syu", true);
    let image = |base| format!("/.snapshots/5/snapshot{}", boot::image(base));
    let whole = KERNELS.map(|(base, _)| read(&root, &image(base)));
    for (base, _) in KERNELS {
        put(&root, &image(base), b"half");
    }
    // (one that would not start gets no entry, and nothing goes for it)
    assert_eq!(sync().1, [4, 0]);
    for ((base, _), whole) in KERNELS.iter().zip(whole) {
        put(&root, &image(base), &whole);
    }
    // (nor does it where the firmware would refuse it)
    put(&root, boot::SECURE_BOOT, &[6, 0, 0, 0, 1]);
    let (said, there) = sync();
    assert_eq!(there, [4, 0], "{said:?}");
    let refused = "restore point 5 (linux-cachyos) gets no entry in the boot menu: Secure Boot is on, but there are no keys to sign with. \
                   Turn off ";
    assert!(said.iter().any(|line| line.starts_with(refused)), "{said:?}");
    put(&root, boot::SECURE_BOOT, &[6, 0, 0, 0, 0]);
    let (said, there) = sync();
    assert_eq!(there, [0, 4], "{said:?}");
    let removed: Vec<_> = said.iter().filter(|l| l.starts_with("removed the entry snapshot-3-linux-cachyos")).collect();
    assert!(
        removed.len() == 2
            && removed.iter().all(|l| l.contains(" to make room for the newest restore point and the next update or a rollback: ")),
        "{said:?}"
    );
    assert!(!said.concat().contains("might not be enough room"), "{said:?}");
}

/// Room for the newest version of one kernel and not of both: that is said once, of the one that gets no entry.
#[test]
fn a_version_that_comes_for_one_kernel_alone_is_not_told_twice() {
    let t = TempDir::new();
    let root = computer(&t);
    let boot = at(&root, "/boot");
    add_snapshot(&root, 3, "pre", "pacman -Syu", true);
    larger(&root, 3, 2 * MORE);
    let sync = |size: u64| {
        let free = |_: &str| Some(size.saturating_sub(boot::tree_bytes(&boot)));
        let mut k = keeper(&root, None, &free, &none);
        assert!(k.sync());
        (k.said, entries(&root))
    };
    assert_eq!(sync(u64::MAX).1.iter().filter(|f| f.ends_with(".conf")).count(), 2);
    let one = KERNELS.map(|(base, _)| fs::metadata(at(&root, &format!("/boot{}", uki_file(3, base)))).unwrap().len()).into_iter().max();
    for (base, _) in KERNELS {
        fs::remove_file(at(&root, &format!("{ENTRIES}/{}", entry_name(3, base)))).unwrap();
        fs::remove_file(at(&root, &format!("/boot{}", uki_file(3, base)))).unwrap();
    }
    let one = one.unwrap();
    let (said, there) = sync(boot::tree_bytes(&boot) + one + MORE + boot::reserve(&root, "labyrinth", one) + 1000);
    assert_eq!(there.iter().filter(|f| f.ends_with(".conf")).count(), 1, "{said:?}");
    assert_eq!(said.iter().filter(|l| l.contains("gets no entry in the boot menu: ")).count(), 1, "{said:?}");
    assert!(!said.concat().contains("might not be enough room"), "{said:?}");
}

/// Whatever is free: the older version leaves the menu only for a newest one that comes into it, and there is always one of the two.
#[test]
fn the_older_version_goes_only_when_the_newest_one_gets_its_place() {
    let fails = |_: &str, _: &str| -> Result<(), String> { Err("sbctl sign failed (exit code 1): no keys".into()) };
    let only_copies = |i: &str, o: &str| fs::copy(i, o).map(drop).map_err(|e| e.to_string());
    #[derive(Debug, PartialEq, Clone, Copy)]
    enum Newest {
        Larger,
        Unsigned,
        SaidToBeSigned,
        Broken,
    }
    for newest in [Newest::Larger, Newest::Unsigned, Newest::SaidToBeSigned, Newest::Broken] {
        let t = TempDir::new();
        let root = computer(&t);
        keys(&root, OURS);
        let sign = sbctl(&root);
        let signer = |works| -> Option<boot::Signer> {
            match newest {
                Newest::Unsigned | Newest::SaidToBeSigned if works => Some(&sign),
                Newest::Unsigned => Some(&fails),
                Newest::SaidToBeSigned => Some(&only_copies),
                Newest::Larger | Newest::Broken => None,
            }
        };
        let boot = at(&root, "/boot");
        let sync = |size: u64, sign: Option<boot::Signer>| {
            let free = |_: &str| Some(size.saturating_sub(boot::tree_bytes(&boot)));
            let mut k = keeper(&root, sign, &free, &none);
            assert!(k.sync());
            let there = [3, 5].map(|n| entries(&root).iter().filter(|f| f.contains(&format!("{n}-linux"))).count() / 2);
            (there, k.said)
        };
        add_snapshot(&root, 3, "pre", "pacman -Syu", true);
        larger(&root, 3, 3 * MORE / 2);
        assert_eq!(sync(1 << 40, signer(true)).0, [2, 0]);
        let (before, reserve) = (boot::tree_bytes(&boot), boot::reserve(&root, "labyrinth", 0));
        let keep = t.p("keep");
        assert_eq!(sh::combined(&["cp", "-a", &boot, &keep]).0, 0);
        add_snapshot(&root, 5, "pre", "pacman -Syu", true);
        match newest {
            Newest::Larger => larger(&root, 5, 5 * MORE / 2),
            Newest::Unsigned | Newest::SaidToBeSigned => larger(&root, 5, 3 * MORE / 2),
            Newest::Broken => {
                KERNELS.iter().for_each(|(base, _)| put(&root, &format!("/.snapshots/5/snapshot{}", boot::image(base)), b"half"))
            }
        }
        let sign = signer(false);
        let mut all = vec![];
        for more in (0..10 * MORE).step_by(MORE as usize / 2) {
            fs::remove_dir_all(&boot).unwrap();
            assert_eq!(sh::combined(&["cp", "-a", &keep, &boot]).0, 0);
            let size = before + reserve + more;
            let (first, said) = sync(size, sign);
            assert!(first[0] + first[1] >= 1, "{newest:?}, {more} more: {first:?} {said:?}");
            assert!(newest == Newest::Larger || first == [2, 0], "{newest:?}, {more} more: {first:?} {said:?}");
            // and it is settled with that: no run writes again what the one before took away
            let (second, _) = sync(size, sign);
            let (third, said) = sync(size, sign);
            assert_eq!((second, third), (first, first), "{newest:?}, {more} more: {said:?}");
            assert!(!said.iter().any(|l| l.contains(" written") || l.starts_with("removed")), "{newest:?}, {more} more: {said:?}");
            all.push(first);
        }
        all.dedup();
        // (as many of the newest one as fit, and the older one in what is left beside them)
        let larger: &[[usize; 2]] = &[[2, 0], [0, 1], [1, 1], [2, 1], [0, 2], [1, 2], [2, 2]];
        let expected = if newest == Newest::Larger { larger } else { &larger[..1] };
        assert_eq!(all, expected, "{newest:?}");
    }
}

#[test]
fn what_a_cut_left_of_the_main_images_goes_and_what_is_somebody_s_stays() {
    let t = TempDir::new();
    let root = computer(&t);
    let theirs = ["EFI/Linux/other-linux.efi", "EFI/Linux/.other-linux.efi.12345678"];
    for f in theirs {
        put(&root, &format!("/boot/{f}"), b"");
    }
    // of an image that is there, of one of a kernel that is not installed any more, one without content of such a kernel, and what a
    // rollback left of an image that somebody's own preset names
    let hidden =
        [".labyrinth-linux-cachyos.efi.12345678", ".labyrinth-linux-zen.efi.12345678", "labyrinth-linux-zen.efi", ".mine.efi.12345678"];
    boot::test_system(&root, "labyrinth", &[("linux-mine", "7.1.1-1-mine")]);
    put(&root, "/etc/mkinitcpio.d/linux-mine.preset", b"PRESETS=('default')\ndefault_uki=/boot/EFI/Linux/Mine.EFI\n");
    for f in hidden {
        put(&root, &format!("/boot/EFI/Linux/{f}"), b"");
    }
    put(&root, "/boot/memtest86+/.memtest86x64.efi.12345678", b"the one before");
    // (one of an installed kernel that has no content is made again, not deleted: that leaves its name where it stands)
    put(&root, LTS, b"");
    fs::create_dir_all(at(&root, "/.snapshots")).unwrap();
    assert!(keeper(&root, None, &plenty, &none).sync());
    let mut expected = [theirs.as_slice(), &[&MAIN[6..], &LTS[6..]]].concat();
    expected.sort();
    assert_eq!(tree(&at(&root, "/boot")), expected);
    // nor does it go while another kernel's is made; what else was left does, for it takes room
    put(&root, &format!("/boot/EFI/Linux/{}", hidden[0]), b"half of one");
    assert_eq!(keeper(&root, None, &plenty, &none).image(&made("linux-cachyos", OLD)), 0);
    assert_eq!(tree(&at(&root, "/boot")), expected);
    // before anybody asks for the room: with a piece of the other kernel's image there is not enough
    let (boot, need) = (at(&root, "/boot"), read(&root, MAIN).len() as u64 + MORE);
    let size = boot::tree_bytes(&boot) + need;
    put(&root, "/boot/EFI/Linux/.labyrinth-linux-cachyos-lts.efi.12345678", &[1; 1000]);
    let free = |_: &str| Some(size - boot::tree_bytes(&boot));
    let mut k = keeper(&root, None, &free, &none);
    assert_eq!(k.image(&made("linux-cachyos", OLD)), 0, "{:?}", k.said);
}

/// The room that is made on /boot: no entry on the disk may ever name an image that is gone.
#[test]
fn an_older_version_s_entry_is_off_the_disk_before_its_image_goes() {
    let t = TempDir::new();
    let root = computer(&t);
    for n in [3, 5] {
        add_snapshot(&root, n, "pre", "pacman -Syu", true);
    }
    assert!(keeper(&root, None, &plenty, &none).sync());
    let (disk, folder): (&'static Fat, _) = (Box::leak(Box::new(Fat::new())), at(&root, "/boot"));
    let odd: Rc<RefCell<Vec<String>>> = Default::default();
    let seen = odd.clone();
    // (each time that everything is on the disk; and when an entry's file has gone since then, its name is there still)
    *disk.watch.borrow_mut() = Box::new(move || {
        let there = tree(&folder);
        for kernel in ["linux-cachyos", "linux-cachyos-lts"] {
            let [entry, image] = [format!("loader/entries/snapshot-3-{kernel}.conf"), format!("snapshots/3-{kernel}.efi")];
            if there.contains(&entry) && !there.contains(&image) {
                seen.borrow_mut().push(format!("{entry} without its image"));
            }
        }
        disk.asked.borrow_mut().push(format!("there: {}", there.iter().filter(|f| f.contains("3-linux")).count()));
    });
    let (images, short) = (at(&root, "/boot/snapshots"), |_: &str| Some(0));
    disk.names(&images).unwrap();
    let mut k = Keeper { disk, ..keeper(&root, None, &short, &none) };
    k.sync();
    assert_eq!(odd.take(), Vec::<String>::new());
    let asked = disk.said();
    let counts: Vec<&str> = asked.split(", ").filter_map(|a| a.strip_prefix("there: ")).collect();
    // each one's entry is gone on the disk while its image is there still
    assert!(counts.contains(&"3") && counts.contains(&"1") && counts.last() == Some(&"0"), "{asked}");
}

/// Whatever writes to /boot has the lock on it as long as it does.
#[test]
fn the_lock_on_boot_is_held_while_it_is_written_to() {
    type Work<'a> = &'a dyn Fn(&mut Keeper) -> i32;
    let works: [(&str, Work); 3] = [
        ("image", &|k| {
            updated(&k.root);
            k.image(&made("linux-cachyos", NEW))
        }),
        ("check", &|k| {
            put(&k.root, MAIN, b"changed");
            k.check()
        }),
        ("removed", &|k| {
            fs::remove_dir_all(at(&k.root, &format!("/usr/lib/modules/{}", KERNELS[1].1))).unwrap();
            k.removed()
        }),
    ];
    for (what, work) in works {
        let t = TempDir::new();
        let root = computer(&t);
        let (disk, seen) = (Fat::new(), Rc::new(Cell::new(0)));
        let (at_root, times) = (root.clone(), seen.clone());
        *disk.watch.borrow_mut() = Box::new(move || {
            let boot = fs::File::open(at(&at_root, "/boot")).unwrap();
            assert_ne!(unsafe { libc::flock(boot.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }, 0, "{what}: anybody could write now");
            times.set(times.get() + 1);
        });
        let mut k = Keeper { disk: &disk, ..keeper(&root, None, &plenty, &none) };
        assert_eq!(work(&mut k), 0, "{what}: {:?}", k.said);
        assert!(seen.get() > 2, "{what}");
    }
}

/// A rollback has the lock until its mark is there.
#[test]
fn a_rollback_that_ends_while_the_keeper_waits_for_the_lock_is_seen() {
    let t = TempDir::new();
    let root = computer(&t);
    updated(&root);
    let rollback = boot::lock(&root, &mut || {}, &|| false).unwrap();
    std::thread::scope(|s| {
        let image = s.spawn(|| keeper(&root, None, &plenty, &none).image(&made("linux-cachyos", NEW)));
        std::thread::sleep(Duration::from_millis(300));
        put(&root, PENDING, b"a rollback");
        drop(rollback);
        assert_eq!(image.join().unwrap(), 1);
    });
    assert!(is_whole(&root) && of(&root, MAIN) == OLD);
}

/// The list is the old one or the new one whenever the power goes, and tells nobody but root what is on /boot.
#[test]
fn the_list_is_written_whole_and_for_root_alone() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let t = TempDir::new();
    let root = computer(&t);
    let list = fs::File::open(at(&root, placed::LIST)).unwrap();
    placed::write(&root, &Default::default()).unwrap();
    let now = fs::metadata(at(&root, placed::LIST)).unwrap();
    assert_ne!(list.metadata().unwrap().ino(), now.ino(), "another file in its place");
    assert_eq!(now.permissions().mode() & 0o777, 0o600);
}

/// An image is off the disk before the list forgets it: nothing would take it away later.
#[test]
fn whatever_fails_while_an_image_is_taken_away_the_next_run_does_it() {
    for n in 0.. {
        let t = TempDir::new();
        let root = computer(&t);
        fs::remove_dir_all(at(&root, &format!("/usr/lib/modules/{}", KERNELS[1].1))).unwrap();
        let disk = Fat::new();
        disk.fails.set("");
        disk.spared.set(n);
        disk.once.set(true);
        let mut k = Keeper { disk: &disk, ..keeper(&root, None, &plenty, &none) };
        let code = k.removed();
        if disk.fails.get().is_empty() {
            assert!(code == 0 && n > 2, "{n}: {:?}", k.said);
            return;
        }
        assert!(code == 0 || placed::read(&root).contains_key(LTS), "{n}: {:?}", k.said);
        let mut k = keeper(&root, None, &plenty, &none);
        assert_eq!(k.removed(), 0, "{n}: {:?}", k.said);
        assert!(!sh::exists(&at(&root, LTS)) && !placed::read(&root).contains_key(LTS), "{n}");
    }
}

/// From one step on /boot takes nothing any more: what is said of the image is so.
#[test]
fn what_is_said_of_an_image_is_so_when_the_partition_fails() {
    let mut both = [false; 2];
    for n in 0.. {
        let t = TempDir::new();
        let root = computer(&t);
        fs::create_dir_all(at(&root, "/.snapshots")).unwrap();
        updated(&root);
        let disk = Fat::new();
        disk.fails.set("");
        disk.spared.set(n);
        let mut k = Keeper { disk: &disk, ..keeper(&root, None, &plenty, &none) };
        if k.image(&made("linux-cachyos", NEW)) == 0 {
            break;
        }
        let new = of(&root, MAIN) == NEW;
        let words = if new { "is the new one, but the disk might still have the old one: " } else { "stays as it was: " };
        assert!(k.said.last().unwrap().starts_with(&format!("ERROR: {MAIN} {words}")), "{n}: {:?}", k.said);
        assert!(placed::is_there(&root, MAIN), "{n}: the list has the one that is there");
        both[usize::from(new)] = true;
        // the next start has the disk again, and the next `sync` takes away what was left there
        assert_eq!(keeper(&root, None, &plenty, &none).check(), 0);
        assert!(keeper(&root, None, &plenty, &none).sync());
        assert!(is_whole(&root) && of(&root, MAIN) == NEW, "{n}");
    }
    assert_eq!(both, [true; 2]);
}

/// A start changes nothing of what is as it should be, and does not take pacman's lock for that: somebody may start a pacman now.
#[test]
fn a_start_takes_pacman_s_lock_only_when_there_is_something_to_write() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    type Change<'a> = &'a dyn Fn(&str);
    let copy = boot::kernel_copy("linux-cachyos");
    let preset = "/etc/mkinitcpio.d/linux-cachyos.preset";
    let own = |r: &str, more: &str| put(r, preset, (boot::preset_text("linux-cachyos") + more).as_bytes());
    let changes: [(&str, Change); 9] = [
        ("the preset is gone", &|r| fs::remove_file(at(r, preset)).unwrap()),
        ("mkinitcpio has saved it", &|r| fs::rename(at(r, preset), at(r, &format!("{preset}.pacsave"))).unwrap()),
        ("it is an earlier version's", &|r| put(r, preset, boot::preset_alone("labyrinth", "linux-cachyos").as_bytes())),
        ("the script is gone", &|r| fs::remove_file(at(r, boot::SCRIPT)).unwrap()),
        ("nobody may run the script", &|r| fs::set_permissions(at(r, boot::SCRIPT), PermissionsExt::from_mode(0o644)).unwrap()),
        ("the kernel's copy is another one", &|r| put(r, &copy, b"another")),
        ("everybody may look into its folder", &|r| fs::set_permissions(at(r, boot::IMAGES), PermissionsExt::from_mode(0o755)).unwrap()),
        ("the same with a preset that somebody changed", &|r| {
            own(r, "# mine\n");
            put(r, &copy, b"another");
        }),
        ("both changed by somebody, without the script", &|r| {
            for (base, _) in KERNELS {
                put(r, &format!("/etc/mkinitcpio.d/{base}.preset"), (boot::preset_text(base) + "# mine\n").as_bytes());
            }
            fs::remove_file(at(r, boot::SCRIPT)).unwrap();
        }),
    ];
    let start = |root: &str| {
        let changed = |path: &str| fs::metadata(at(root, path)).map(|m| (m.ctime(), m.ctime_nsec())).unwrap();
        let then = ["/var/lib/pacman", boot::IMAGES].map(changed);
        std::thread::sleep(Duration::from_millis(20));
        let mut k = keeper(root, None, &plenty, &none);
        assert_eq!(k.check(), 0, "{:?}", k.said);
        ["/var/lib/pacman", boot::IMAGES].map(changed) != then
    };
    for (what, change) in changes {
        let t = TempDir::new();
        let root = computer(&t);
        assert!(!start(&root), "nothing to do");
        let before = [boot::SCRIPT, copy.as_str()].map(|path| read(&root, path));
        change(&root);
        assert!(start(&root), "{what}");
        assert_eq!([boot::SCRIPT, copy.as_str()].map(|path| read(&root, path)), before, "{what}");
        assert!(!start(&root), "{what}: once");
    }
    // what somebody wants made another way is none of its business
    let t = TempDir::new();
    let root = computer(&t);
    own(&root, "default_uki=\"/boot/EFI/Linux/mine.efi\"\n");
    put(&root, &copy, b"another");
    assert!(!start(&root));
    // nor is the copy of a kernel that a preset like ours names by its version
    let by_version = boot::preset_text("linux-cachyos").replace(&copy, OLD);
    assert_eq!(boot::Preset::read("labyrinth", "linux-cachyos", &by_version).copy, None);
    put(&root, preset, by_version.as_bytes());
    assert!(!start(&root));
    // and where the script is somebody else's, the presets for that are as they should be
    let t = TempDir::new();
    let root = computer(&t);
    put(&root, boot::SCRIPT, b"#!/bin/sh\n");
    for (base, _) in KERNELS {
        put(&root, &format!("/etc/mkinitcpio.d/{base}.preset"), boot::preset_alone("labyrinth", base).as_bytes());
    }
    assert!(!start(&root));
}

/// One that starts without systemd never runs the unit that is joined to it, nor does an older version's.
#[test]
fn an_image_that_cannot_check_its_disk_is_not_signed() {
    let t = TempDir::new();
    let root = computer(&t);
    keys(&root, OURS);
    let sign = sbctl(&root);
    updated(&root);
    put(&root, "/disk", b"a");
    let before = read(&root, MAIN);
    let busybox = boot::initramfs::tests::cpio(&[("init", b"#!/usr/bin/ash\n"), ("usr/bin/cryptsetup", b"program")]);
    put(&root, &boot::image("linux-cachyos"), &busybox);
    let mut k = Keeper { own: on_a_disk, ..keeper(&root, Some(&sign), &plenty, &none) };
    assert_eq!(k.image(&made("linux-cachyos", NEW)), 1);
    assert!(k.said.iter().any(|l| l.contains("stays as it was: its startup image isn't started by systemd")), "{:?}", k.said);
    assert_eq!(read(&root, MAIN), before);
    // on a disk that is not encrypted, or without keys, it is as good as any
    let mut k = keeper(&root, Some(&sign), &plenty, &none);
    assert_eq!(k.image(&made("linux-cachyos", NEW)), 0, "{:?}", k.said);
    let mut k = Keeper { own: on_a_disk, ..keeper(&root, None, &plenty, &none) };
    assert_eq!(k.image(&made("linux-cachyos", NEW)), 0, "{:?}", k.said);
}
