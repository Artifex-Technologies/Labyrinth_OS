use super::*;
use crate::boot::fat::tests::Fat;
use crate::boot::pe::tests::{section, sections};
use crate::boot::MORE;
use crate::hibernation::Place;
use crate::sbctl::tests::keys;
use crate::testutil::{efi_variable, script, TempDir};
use std::cell::RefCell;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::Stdio;

mod hidden;
mod images;
mod new_keys;
mod once;
mod once_grub;
mod programs;

fn put(root: &str, rel: &str, text: &[u8]) {
    let p = at(root, rel);
    fs::create_dir_all(Path::new(&p).parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn snap(n: u64, kind: &str, description: &str) -> Snap {
    Snap {
        n,
        kind: kind.into(),
        date: "2026-12-01 10:00:00".into(),
        description: description.into(),
        before: None,
        complete: true,
        young: false,
    }
}

const LINE: &str = "quiet splash root=UUID=1 rootflags=subvol=@ rw resume=UUID=1 resume_offset=533760\n";
/// A normal start's command line, and an older version's (boot::snapshot_line)
const NORMAL: &str = "quiet splash root=UUID=1 rootflags=subvol=@ rw resume=UUID=1 resume_offset=533760";
const OLDER: &str = "quiet root=UUID=1 rootflags=subvol=@/.snapshots/7/snapshot ro systemd.volatile=overlay noresume systemd.swap=no";

/// A system that starts through systemd-boot, its own UKI in /boot/EFI/Linux, and snapper's snapshots N (kind, description),
/// each a system with two kernels; `old` ones from before systemd-boot (no /etc/kernel/cmdline).
fn system(t: &TempDir, snaps: &[(u64, &str, &str)]) -> String {
    let root = t.p("root");
    boot::test_system(&root, "labyrinth", &[("linux-cachyos", "6.18.1-2-cachyos")]);
    put(&root, "/etc/kernel/cmdline", LINE.as_bytes());
    put(&root, "/proc/cmdline", b"quiet splash root=UUID=1 rootflags=subvol=@ rw\n");
    put(&root, "/boot/EFI/Linux/labyrinth-linux-cachyos.efi", &[0; 6000]);
    fs::create_dir_all(at(&root, "/.snapshots")).unwrap();
    for (n, kind, description) in snaps {
        add_snapshot(&root, *n, kind, description, true);
    }
    root
}

fn add_snapshot(root: &str, n: u64, kind: &str, description: &str, systemd_boot: bool) {
    let dir = format!("/.snapshots/{n}");
    put(
        root,
        &format!("{dir}/info.xml"),
        format!(
            "<?xml version=\"1.0\"?>\n<snapshot>\n  <type>{kind}</type>\n  <num>{n}</num>\n  <date>2026-12-0{} 10:00:00</date>\n  \
             <description>{description}</description>\n  <cleanup>number</cleanup>\n</snapshot>\n",
            n % 9 + 1
        )
        .as_bytes(),
    );
    let sroot = at(root, &format!("{dir}/snapshot"));
    boot::test_system(
        &sroot,
        "labyrinth",
        &[("linux-cachyos", &format!("6.18.{n}-1-cachyos")), ("linux-cachyos-lts", &format!("6.12.{n}-1-lts"))],
    );
    if systemd_boot {
        put(&sroot, "/etc/kernel/cmdline", LINE.as_bytes());
        put(&sroot, "/etc/cmdline.d/labyrinth-usb.conf", b"usbcore.autosuspend=-1\n");
    }
}

/// Snapshot N deleted and made again under its number (snapper numbers a new snapshot after the highest there is): taken on
/// another day, with a newer kernel of the same package.
fn remake_snapshot(root: &str, n: u64) {
    let dir = at(root, &format!("/.snapshots/{n}"));
    fs::remove_dir_all(&dir).unwrap();
    add_snapshot(root, n, "pre", "pacman -Syu", true);
    let info = fs::read_to_string(format!("{dir}/info.xml")).unwrap().replace("<date>2026-12-0", "<date>2026-11-1");
    fs::write(format!("{dir}/info.xml"), info).unwrap();
    let modules = format!("{dir}/snapshot/usr/lib/modules");
    fs::rename(format!("{modules}/6.18.{n}-1-cachyos"), format!("{modules}/6.19.{n}-1-cachyos")).unwrap();
    fs::write(format!("{modules}/6.19.{n}-1-cachyos/vmlinuz"), boot::test_kernel(&format!("6.19.{n}-1-cachyos"))).unwrap();
}

fn keeper<'a>(
    root: &str,
    sign: Option<boot::Signer<'a>>,
    free: &'a dyn Fn(&str) -> Option<u64>,
    subvolumes: &'a dyn Fn() -> Option<Vec<String>>,
) -> Keeper<'a> {
    // (it lives as long as the test's process: a keeper only borrows it)
    let disk = Box::leak(Box::new(Fat::new()));
    Keeper {
        root: root.to_string(),
        sign,
        own: |_, _| Ok(None),
        would_own: |_, _| Ok(None),
        subvolumes,
        free,
        disk,
        settle: Duration::ZERO,
        game: &|| false,
        said: vec![],
        no_end: Default::default(),
        waiting: None,
        tidy: &|_| None,
    }
}

const OURS: &[u8] = b"the certificate of this system";
const THEIRS: &[u8] = b"the certificate of somebody else";

/// What sbctl does with the keys that the system at ROOT has: it signs what it is given, whole or not.
fn sbctl(root: &str) -> impl Fn(&str, &str) -> Result<(), String> {
    let certificate = crate::sbctl::certificate(root).expect("the system has keys");
    move |from, to| {
        assert!(!from.contains("/boot/"), "{from} is read to be signed");
        let mut b = fs::read(from).map_err(|e| e.to_string())?;
        crate::boot::pe::tests::sign_with(&mut b, &certificate);
        fs::write(to, b).map_err(|e| e.to_string())
    }
}

fn plenty(_: &str) -> Option<u64> {
    Some(u64::MAX)
}

fn none() -> Option<Vec<String>> {
    None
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

fn entries(root: &str) -> Vec<String> {
    tree(&at(root, "/boot")).into_iter().filter(|f| f.starts_with("loader/entries/") || f.starts_with("snapshots/")).collect()
}

#[test]
fn the_policy_keeps_the_two_newest_from_before_an_update() {
    let mut snaps = vec![
        snap(1, "single", boot::FRESH_INSTALL),
        snap(2, "single", "timeline"),
        snap(3, "pre", "pacman -Syu"),
        snap(4, "post", ""),
        snap(5, "pre", "pacman -S linux-cachyos"),
        snap(6, "post", ""),
        snap(7, "single", "My restore point"),
    ];
    assert_eq!(keep(&snaps), [5, 3], "pre snapshots only; timeline, post and Settings' restore points get none");
    snaps.push(snap(8, "pre", "pacman -Syu"));
    assert_eq!(keep(&snaps), [8, 5], "a third update prunes the oldest");
    snaps.push(Snap { complete: false, ..snap(9, "pre", "") });
    assert_eq!(keep(&snaps), [8, 5], "one snapper is still making waits");
    assert_eq!(keep(&snaps[..4]), [3, 1], "the fresh install fills in");
    assert_eq!(keep(&snaps[..2]), [1]);
    assert_eq!(keep(&[snap(2, "single", "timeline")]), Vec::<u64>::new());
    let important = snap(10, "single", "Before a big change");
    assert_eq!(keep(&[important, snap(1, "single", boot::FRESH_INSTALL), snap(11, "single", boot::FRESH_INSTALL)]), [1], "the first");
}

#[test]
fn an_entry_s_words() {
    let title = |s: &Snap, base: &str| super::title(s, None, base);
    let s = snap(7, "pre", "pacman\n-Syu   linux-cachyos");
    let t = title(&s, "linux-cachyos");
    assert!(t.starts_with("Older version: 2026-12-0") && t.ends_with(", before an update (linux-cachyos)"), "{t}");
    assert_eq!(title(&Snap { date: "?".into(), ..snap(3, "pre", "") }, "linux"), "Older version: snapshot 3 (linux)");
    let fresh = title(&snap(1, "single", boot::FRESH_INSTALL), "linux");
    assert!(fresh.ends_with(", Fresh Labyrinth OS install (linux)"), "{fresh}");
    let mine = title(&snap(3, "pre", "before I try  something"), "linux");
    assert!(mine.ends_with(", before I try something (linux)"), "{mine}");
    let long = title(&snap(3, "pre", &"x".repeat(100)), "linux");
    assert!(long.contains(&format!("{}... (linux)", "x".repeat(57))), "{long}");
    assert_eq!(
        entry_text("labyrinth", 7, "linux-cachyos", None, "T"),
        "title T\nsort-key labyrinth-snapshot-older\nversion 7\nuki /snapshots/7-linux-cachyos.efi\n"
    );
    assert_eq!(
        entry_text("labyrinth", 7, "linux-lts", Some("~6.18.3-1-lts"), "T"),
        "title T\nsort-key labyrinth-snapshot-older\nversion 7~6.18.3-1-lts\nuki /snapshots/7-linux-lts.efi\n"
    );
    assert_eq!(entry_name(7, "linux-cachyos"), "snapshot-7-linux-cachyos.conf");
}

/// LAB-163: a title says what the change after the snapshot was, in whole words, and never pacman's cut command.
#[test]
fn an_older_version_knows_when_it_was_taken() {
    assert_eq!(taken("2026-12-01 10:00:00").as_deref(), Some("labyrinth.taken=2026-12-01T10:00:00Z"));
    for odd in [
        "",
        "2026-12-01",
        "2026-12-01 10:00:00 init=/bin/sh",
        "2026-12-0x 10:00:00",
        "2026-12-01\t10:00:00",
        "äöü6-12-01 10:00:00",
        " 2026-12-01 10:00:00",
        "2026-12-01T10:00:00",
        "2026-02-29 10:00:00",
        "2026-13-01 10:00:00",
        "2026-12-01 24:00:00",
    ] {
        assert_eq!(taken(odd), None, "{odd}");
    }
    let t = TempDir::new();
    let root = system(&t, &[(5, "pre", "pacman -Syu")]);
    assert!(keeper(&root, None, &plenty, &none).sync());
    let line = boot::uki_cmdline(&at(&root, "/boot/snapshots/5-linux-cachyos.efi")).unwrap();
    assert!(line.ends_with(" ro systemd.volatile=overlay noresume systemd.swap=no labyrinth.taken=2026-12-06T10:00:00Z"), "{line}");
}

/// An image that an earlier keeper made has no such word. It starts as it is, so it stays until the new one is whole, each after the other.
#[test]
fn an_image_without_the_time_stays_until_the_new_one_is_whole() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu"), (5, "pre", "pacman -S x")]);
    assert!(keeper(&root, None, &plenty, &none).sync());
    let (right, images) = (entries(&root), ["5-linux-cachyos", "5-linux-cachyos-lts", "3-linux-cachyos", "3-linux-cachyos-lts"]);
    let file = |image: &str| at(&root, &format!("/boot/snapshots/{image}.efi"));
    let (stub, new): (_, Vec<Vec<u8>>) = (at(&root, boot::STUB), images.iter().map(|i| fs::read(file(i)).unwrap()).collect());
    let earlier = || {
        for image in images {
            let (n, base) = image.split_once('-').unwrap();
            let line = boot::uki_cmdline(&file(image)).unwrap();
            let line = line.split(" labyrinth.taken=").next().unwrap();
            let snapshot = at(&root, &format!("/.snapshots/{n}/snapshot"));
            fs::remove_file(file(image)).unwrap();
            boot::Uki::with_stub(&stub, &snapshot, base, line, None).unwrap().write(&file(image)).unwrap();
        }
        images.iter().map(|i| fs::read(file(i)).unwrap()).collect::<Vec<_>>()
    };
    let now = |which: &[&str]| which.iter().map(|i| fs::read(file(i)).unwrap()).collect::<Vec<_>>();
    let old = earlier();
    assert!(old.iter().zip(&new).all(|(old, new)| old != new));
    // no room, or none that takes the new file's place: all stay, with their entries, and the first is not even worth a word
    let little = |_: &str| Some(boot::reserve(&root, "labyrinth", 0));
    let mut k = keeper(&root, None, &little, &none);
    k.sync();
    assert_eq!(k.said, Vec::<String>::new());
    assert!(now(&images) == old && entries(&root) == right);
    let broken = Fat::new();
    broken.fails.set("exchange 5-linux-cachyos.");
    let mut k = Keeper { disk: &broken, ..keeper(&root, None, &plenty, &none) };
    k.sync();
    assert!(k.said.iter().any(|l| l.starts_with("restore point 5 (linux-cachyos) keeps its current image: ")), "{:?}", k.said);
    assert!(now(&images[..1]) == old[..1] && now(&images[1..]) == new[1..] && entries(&root) == right);
    // at every moment each entry has its old image or its new one, whole, and no more than one is between the two
    earlier();
    let disk = Fat::new();
    let (paths, both) = (images.map(file), (old, new.clone()));
    let changed = std::rc::Rc::new(RefCell::new(vec![]));
    let (seen, confs, all) = (changed.clone(), at(&root, "/boot/loader/entries"), tree(&at(&root, "/boot/loader/entries")));
    *disk.watch.borrow_mut() = Box::new(move || {
        let is: Vec<Vec<u8>> = paths.iter().map(|p| fs::read(p).unwrap_or_default()).collect();
        assert!(is.iter().enumerate().all(|(i, b)| *b == both.0[i] || *b == both.1[i]), "an image isn't complete");
        assert!(all.iter().all(|e| sh::non_empty(&format!("{confs}/{e}"))), "an entry was away");
        seen.borrow_mut().push(is.iter().zip(&both.1).filter(|(b, new)| b == new).count());
    });
    let mut k = Keeper { disk: &disk, ..keeper(&root, None, &plenty, &none) };
    k.sync();
    assert_eq!(k.said.iter().filter(|l| l.contains("written")).count(), 4, "{:?}", k.said);
    let steps = changed.take();
    assert!(steps.windows(2).all(|w| w[1] - w[0] <= 1) && steps.contains(&1) && steps.last() == Some(&4), "{steps:?}");
    assert!(now(&images) == new && entries(&root) == right);
    // and then nothing is made again
    let inode = |p: &String| std::os::unix::fs::MetadataExt::ino(&fs::metadata(p).unwrap());
    let before: Vec<u64> = images.map(file).iter().map(inode).collect();
    for _ in 0..2 {
        let mut k = keeper(&root, None, &plenty, &none);
        k.sync();
        assert_eq!(k.said, Vec::<String>::new());
    }
    assert_eq!(images.map(file).iter().map(inode).collect::<Vec<_>>(), before);
}

#[test]
fn an_older_version_says_what_changed() {
    let url = "pacman -U --noconfirm http://mirror.example.org/repo/x86_64/linux-cachyos";
    let long = "acl alsa-lib attr audit bash linux-cachyos linux-cachyos-headers mesa sys";
    let ignores = "pacman -S --ignore linux-cachyos --ignore linux-cachyos-headers --ignore";
    for (command, changed, words) in [
        ("pacman -Syu --noconfirm", None, "before an update"),
        ("/usr/bin/pacman -S -y -u", Some("mesa"), "before an update of mesa"),
        ("pacman -Syu", Some("mesa systemd"), "before an update of mesa and systemd"),
        ("pacman -Syu", Some("bash mesa systemd"), "before an update of bash, mesa and systemd"),
        ("pacman -Syu", Some(long), "before an update of acl, alsa-lib, attr, audit and more"),
        // the last name of a cut list is no whole name
        ("pacman -Syu", Some(&"x".repeat(72)), "before an update"),
        ("pacman -Syu", Some("a-package-with-a-very-very-long-name b"), "before an update"),
        (url, None, "before a change of the packages"),
        (url, Some("linux-cachyos"), "before a change of linux-cachyos"),
        ("pacman --config /etc/x.conf -S -- steam", Some("steam"), "before a change of steam"),
        ("pacman -Rns steam", None, "before removing packages"),
        ("pacman -Rns steam", Some("steam"), "before removing steam"),
        // whether it is an update of all is in what was cut off
        (ignores, None, "before a change of the packages"),
        (ignores, Some("mesa"), "before a change of mesa"),
        ("/usr/lib/packagekitd --verbose", Some("mesa"), "before a change of mesa"),
        ("pacman and what I did", Some("mesa"), "pacman and what I did"),
    ] {
        let t = title(&snap(7, "pre", command), changed, "linux-cachyos");
        assert!(t.ends_with(&format!(", {words} (linux-cachyos)")), "{command} {changed:?}: {t}");
        assert!(t.chars().count() <= 110, "{t}");
    }
}

/// An update's snapshot has its entry at once, and that says which packages changed as soon as the one from after it is there.
#[test]
fn a_title_follows_the_snapshot_from_after_the_change() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu"), (4, "post", "other")]);
    let entry = |base: &str| fs::read_to_string(at(&root, &format!("/boot/loader/entries/snapshot-3-{base}.conf"))).unwrap();
    keeper(&root, None, &plenty, &none).sync();
    assert!(entry("linux-cachyos").contains(", before an update (linux-cachyos)\nsort-key labyrinth-snapshot-older\nversion 3\nuki "));
    // (the main kernel comes before the others)
    assert!(entry("linux-cachyos-lts").contains("\nsort-key labyrinth-snapshot-older\nversion 3~6.12.3-1-lts\nuki "));
    let image = fs::metadata(at(&root, "/boot/snapshots/3-linux-cachyos.efi")).unwrap().ino();
    let info = at(&root, "/.snapshots/4/info.xml");
    let text = fs::read_to_string(&info)
        .unwrap()
        .replace("other<", "linux-cachyos mesa<")
        .replace("  <cleanup>", "  <pre_num>3</pre_num>\n  <cleanup>");
    fs::write(&info, text).unwrap();
    keeper(&root, None, &plenty, &none).sync();
    for base in ["linux-cachyos", "linux-cachyos-lts"] {
        assert!(entry(base).contains(&format!(", before an update of linux-cachyos and mesa ({base})\n")), "{}", entry(base));
    }
    assert_eq!(fs::metadata(at(&root, "/boot/snapshots/3-linux-cachyos.efi")).unwrap().ino(), image, "its image stays");
}

#[test]
fn nothing_is_written_on_a_grub_system_or_from_an_older_version() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu")]);
    fs::remove_file(at(&root, "/etc/kernel/cmdline")).unwrap();
    put(&root, "/boot/rollback/@broken-2026-12-01-100000/x.efi", b"x");
    let before = tree(&root);
    let mut k = keeper(&root, None, &plenty, &|| Some(vec![]));
    k.sync();
    assert_eq!(tree(&root), before, "GRUB: nothing at all");
    assert!(k.said.is_empty());
    put(&root, "/etc/kernel/cmdline", LINE.as_bytes());
    put(&root, "/proc/cmdline", b"quiet rootflags=subvol=@/.snapshots/3/snapshot rw systemd.volatile=overlay noresume\n");
    let before = tree(&root);
    let mut k = keeper(&root, None, &plenty, &|| Some(vec![]));
    k.sync();
    assert_eq!(tree(&root), before, "an older version: nothing at all");
    assert!(k.said[0].contains("using a restore point"), "{:?}", k.said);
}

#[test]
fn entries_follow_the_snapshots() {
    let t = TempDir::new();
    let root = system(
        &t,
        &[
            (1, "single", boot::FRESH_INSTALL),
            (2, "single", "timeline"),
            (3, "pre", "pacman -Syu"),
            (4, "post", ""),
            (5, "pre", "pacman -S x"),
        ],
    );
    let main_ukis = tree(&at(&root, "/boot/EFI"));
    let mut k = keeper(&root, None, &plenty, &none);
    k.sync();
    assert_eq!(
        entries(&root),
        [
            "loader/entries/snapshot-3-linux-cachyos-lts.conf",
            "loader/entries/snapshot-3-linux-cachyos.conf",
            "loader/entries/snapshot-5-linux-cachyos-lts.conf",
            "loader/entries/snapshot-5-linux-cachyos.conf",
            "snapshots/3-linux-cachyos-lts.efi",
            "snapshots/3-linux-cachyos.efi",
            "snapshots/5-linux-cachyos-lts.efi",
            "snapshots/5-linux-cachyos.efi",
        ]
    );
    assert_eq!(tree(&at(&root, "/boot/EFI")), main_ukis, "nothing under EFI/Linux");
    let entry = fs::read_to_string(at(&root, "/boot/loader/entries/snapshot-5-linux-cachyos.conf")).unwrap();
    let info = format!("{}/.snapshots/5/info.xml", at(&root, ""));
    let s = Snap {
        n: 5,
        kind: "pre".into(),
        date: xml(&info, "date"),
        description: "pacman -S x".into(),
        before: None,
        complete: true,
        young: false,
    };
    assert_eq!(entry, entry_text("labyrinth", 5, "linux-cachyos", None, &title(&s, None, "linux-cachyos")));
    assert!(entry.contains("\nsort-key labyrinth-snapshot-older\nversion 5\nuki /snapshots/5-linux-cachyos.efi\n"));
    // the snapshot's own kernel, image and line, its root on the snapshot, an overlay, no resume
    let uki = fs::read(at(&root, "/boot/snapshots/5-linux-cachyos.efi")).unwrap();
    assert_eq!(sections(&uki).last().unwrap().0, ".linux");
    assert_eq!(section(&uki, ".linux"), boot::test_kernel("6.18.5-1-cachyos"));
    assert_eq!(section(&uki, ".initrd"), boot::test_image("linux-cachyos", "6.18.5-1-cachyos"));
    assert_eq!(
        section(&uki, ".cmdline"),
        b"quiet splash root=UUID=1 rootflags=subvol=@/.snapshots/5/snapshot usbcore.autosuspend=-1 ro systemd.volatile=overlay \
          noresume systemd.swap=no labyrinth.taken=2026-12-06T10:00:00Z\n\0"
    );
    // nothing to do the second time
    let before: Vec<(String, std::time::SystemTime)> = entries(&root)
        .into_iter()
        .map(|f| (f.clone(), fs::metadata(at(&root, &format!("/boot/{f}"))).unwrap().modified().unwrap()))
        .collect();
    let mut k = keeper(&root, None, &plenty, &none);
    k.sync();
    assert!(k.said.is_empty(), "{:?}", k.said);
    let after: Vec<(String, std::time::SystemTime)> = entries(&root)
        .into_iter()
        .map(|f| (f.clone(), fs::metadata(at(&root, &format!("/boot/{f}"))).unwrap().modified().unwrap()))
        .collect();
    assert_eq!(after, before);
    // a third update: the oldest goes, entry and file
    add_snapshot(&root, 6, "pre", "pacman -Syu", true);
    let mut k = keeper(&root, None, &plenty, &none);
    k.sync();
    let now = entries(&root);
    assert!(now.iter().all(|f| !f.contains("-3-") && !f.contains("/3-")), "{now:?}");
    assert!(
        now.contains(&"snapshots/6-linux-cachyos.efi".to_string())
            && now.contains(&"loader/entries/snapshot-6-linux-cachyos.conf".to_string())
    );
    // snapper deletes snapshot 6: 5 and 3 are the newest again
    fs::remove_dir_all(at(&root, "/.snapshots/6")).unwrap();
    let mut k = keeper(&root, None, &plenty, &none);
    k.sync();
    let now = entries(&root);
    assert!(now.contains(&"snapshots/3-linux-cachyos.efi".to_string()) && !now.iter().any(|f| f.contains('6')), "{now:?}");
}

#[test]
fn a_snapshot_with_the_folder_of_an_updated_kernel_gets_the_installed_one_s_entry() {
    // taken before the restart that finishes an update: the old version's folder is still there, whole with Arch's
    // kernel-modules-hook, or with only the modules labyrinth-kernel-modules keeps
    let t = TempDir::new();
    let root = system(&t, &[(5, "pre", "pacman -S x")]);
    let snapshot = at(&root, "/.snapshots/5/snapshot");
    boot::test_system(&snapshot, "labyrinth", &[("linux-cachyos", "6.18.4-1-cachyos"), ("linux-cachyos", "6.18.5-1-cachyos")]);
    boot::test_installed(&snapshot, "linux-cachyos", "6.18.5-1-cachyos");
    put(&snapshot, "/usr/lib/modules/6.12.4-1-lts/labyrinth-kept/mark", b"a start");
    put(&snapshot, "/usr/lib/modules/6.12.4-1-lts/modules.dep", b"");
    let mut k = keeper(&root, None, &plenty, &none);
    k.sync();
    assert_eq!(
        entries(&root),
        [
            "loader/entries/snapshot-5-linux-cachyos-lts.conf",
            "loader/entries/snapshot-5-linux-cachyos.conf",
            "snapshots/5-linux-cachyos-lts.efi",
            "snapshots/5-linux-cachyos.efi",
        ],
        "{:?}",
        k.said
    );
    let kernel = |base: &str| section(&fs::read(at(&root, &format!("/boot/snapshots/5-{base}.efi"))).unwrap(), ".linux").to_vec();
    assert_eq!(kernel("linux-cachyos"), boot::test_kernel("6.18.5-1-cachyos"));
    assert_eq!(kernel("linux-cachyos-lts"), boot::test_kernel("6.12.5-1-lts"));
}

#[test]
fn a_file_that_another_system_s_entry_names_stays_whatever_the_entry_looks_like() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu")]);
    put(&root, "/boot/loader/entries/OTHER.CONF", b"title Other\nlinux /snapshots/a-linux\n");
    put(&root, "/boot/loader/entries/other.conf", b"title Syst\xe8me\nlinux /snapshots/b-linux\n");
    for f in ["a-linux", "b-linux", "c-linux"] {
        put(&root, &format!("/boot/snapshots/{f}"), b"other");
    }
    let stays = || entries(&root).into_iter().filter(|f| f.ends_with("-linux")).collect::<Vec<_>>();
    let mut k = keeper(&root, None, &plenty, &none);
    k.sync();
    assert_eq!(stays(), ["snapshots/a-linux", "snapshots/b-linux"], "{:?}", k.said);
    // when nobody knows what the entries name, nothing goes: the folder cannot be read, or one of them
    put(&root, "/boot/snapshots/c-linux", b"other");
    let (whole, mut torn) = (Fat::new(), Fat::new());
    torn.unread = Some("entries");
    for (disk, what) in [(&torn, "the folder"), (&whole, "an entry")] {
        if what == "an entry" {
            std::os::unix::fs::symlink("nowhere", at(&root, "/boot/loader/entries/a.conf")).unwrap();
        }
        let mut k = Keeper { disk, ..keeper(&root, None, &plenty, &none) };
        k.sync();
        assert_eq!(stays().len(), 3, "{what}");
        assert!(k.said.iter().any(|l| l.starts_with("can't read /boot/loader/entries (")), "{what}: {:?}", k.said);
    }
}

#[test]
fn an_entry_is_read_as_systemd_boot_reads_it() {
    for (text, files) in [
        ("title A\nlinux /a/B\ninitrd /c\ninitrd \t d.img \t\n", &["/a/b", "/c", "/d.img"][..]),
        ("title A\r\nefi \\a\\b.efi\r\n", &["/a/b.efi"]),
        ("title A\rlinux /a\ruki /b", &["/a", "/b"]),
        (" \tlinux\t \"/a b/c\"\n", &["/a b/c"]),
        ("linux '/a'\ninitrd \"/b'", &["/a", "/\"/b'"]),
        ("devicetree /a\nuki /b//./c\nextra /d", &["/a", "/b/c", "/d"]),
        ("devicetree-overlay /a.dtbo \\b.dtbo", &["/a.dtbo", "/b.dtbo"]),
        // none of these is such a line to it
        ("#linux /a\n# linux /b\nlinux\nLinux /c\nlinux\u{a0}/d\n\u{feff}linux /e\nlinuxx /f\nuki-url /g\noptions linux /h", &[]),
    ] {
        assert_eq!(named_files(text), files, "{text:?}");
    }
}

#[test]
fn only_this_system_s_entries_and_unnamed_files_go() {
    let t = TempDir::new();
    let root = system(&t, &[(1, "single", boot::FRESH_INSTALL)]);
    // another system's snapshot entry and its file; the trial's entry of ours from before; leftovers no entry names
    put(&root, "/boot/loader/entries/snapshot-3-linux.conf", b"title Other\nsort-key arch-snapshot-3\nuki /snapshots/3-linux.efi\n");
    put(&root, "/boot/snapshots/3-linux.efi", b"other");
    put(&root, "/boot/loader/entries/snapshot-9.conf", b"title Snapshot 9\nsort-key labyrinth-snapshot-9\nuki /snapshots/9-linux.efi\n");
    put(&root, "/boot/snapshots/9-linux.efi", b"old");
    put(&root, "/boot/snapshots/12-stray.efi", b"stray");
    put(&root, "/boot/snapshots/.1-linux-cachyos.efi.0a1b2c3d", b"half");
    put(&root, "/boot/loader/entries/.snapshot-1-linux-cachyos.conf.AbC123", b"half");
    put(&root, "/boot/loader/entries/labyrinth-memtest.conf", b"title Memory test\nefi /memtest86+/memtest86x64.efi\n");
    // other entries that name files under /snapshots/ by the other keys of the Boot Loader Specification, one in other
    // letters' case (the partition is FAT: the firmware finds it all the same)
    put(
        &root,
        "/boot/loader/entries/other-os.conf",
        b"title Other OS\nlinux /snapshots/other.linux\ninitrd /snapshots/other.img\n\
          devicetree /snapshots/other.dtb\ndevicetree-overlay /snapshots/other-a.dtbo /snapshots/other-b.dtbo\n",
    );
    put(&root, "/boot/loader/entries/other-tool.conf", b"title Tool\nefi /Snapshots/Tool.efi\n");
    // (nothing of the keeper's is in a folder there)
    for f in ["other.linux", "other.img", "other.dtb", "other-a.dtbo", "other-b.dtbo", "TOOL.efi", "folder/file"] {
        put(&root, &format!("/boot/snapshots/{f}"), b"other");
    }
    let mut k = keeper(&root, None, &plenty, &none);
    k.sync();
    assert_eq!(
        entries(&root),
        [
            "loader/entries/labyrinth-memtest.conf",
            "loader/entries/other-os.conf",
            "loader/entries/other-tool.conf",
            "loader/entries/snapshot-1-linux-cachyos-lts.conf",
            "loader/entries/snapshot-1-linux-cachyos.conf",
            "loader/entries/snapshot-3-linux.conf",
            "snapshots/1-linux-cachyos-lts.efi",
            "snapshots/1-linux-cachyos.efi",
            "snapshots/3-linux.efi",
            "snapshots/TOOL.efi",
            "snapshots/folder/file",
            "snapshots/other-a.dtbo",
            "snapshots/other-b.dtbo",
            "snapshots/other.dtb",
            "snapshots/other.img",
            "snapshots/other.linux",
        ]
    );
    // (what a cut left of ours goes without a word)
    k.said.retain(|l| !l.ends_with(" written"));
    let removed = ["the entry snapshot-9.conf", "/boot/snapshots/12-stray.efi", "/boot/snapshots/9-linux.efi"];
    assert_eq!(k.said, removed.map(|what| format!("removed {what}")));
}

#[test]
fn nothing_is_changed_on_a_boot_partition_that_is_damaged_or_not_mounted() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu")]);
    put(&root, "/boot/loader/entries/snapshot-9-linux.conf", b"sort-key labyrinth-snapshot-9\nuki /snapshots/9-linux.efi\n");
    put(&root, "/boot/snapshots/9-linux.efi", b"old");
    put(&root, "/boot/rollback/@broken-2026-12-01-100000/x.efi", b"x");
    let before = tree(&root);
    let (damaged, mut unmounted) = (Fat::new(), Fat::new());
    damaged.finds.replace(vec!["Reclaimed 12 unused clusters (49152 bytes)."; 3]);
    unmounted.mounted = None;
    let why = "the file check of /boot found a problem (Reclaimed 12 unused clusters (49152 bytes).); to repair it, see \
               `labyrinth-boot-keeper --help`";
    for (disk, why) in [(&damaged, why), (&unmounted, "there's no EFI partition at /boot")] {
        let mut k = Keeper { disk, ..keeper(&root, None, &plenty, &|| Some(vec![])) };
        assert!(!k.sync(), "the program ends with 1");
        assert_eq!((k.said, tree(&root)), (vec![format!("nothing was changed: {why}")], before.clone()));
    }
    assert!(DOC.contains("fsck.fat -a"), "the help says how");
    // a check without an end is made once, whatever else this run would do on /boot
    let endless = Fat::new();
    endless.no_end.set(true);
    let mut k = Keeper { disk: &endless, ..keeper(&root, None, &plenty, &|| Some(vec![])) };
    assert!(!k.sync() && !k.sync());
    assert_eq!(
        (k.said[0].as_str(), endless.said().as_str()),
        (&*format!("nothing was changed: {}", fat::not_ended("/boot")), "settle, check")
    );
    assert_eq!(tree(&root), before);
    // repaired: all three are gone, and the snapshot has its entries
    let mut k = Keeper { disk: &damaged, ..keeper(&root, None, &plenty, &|| Some(vec![])) };
    assert!(k.sync());
    assert!(entries(&root).iter().all(|f| f.contains("snapshot-3-") || f.starts_with("snapshots/3-")), "{:?}", k.said);
    assert_eq!((entries(&root).len(), tree(&at(&root, "/boot/rollback")).len()), (4, 0));
}

#[test]
fn an_entry_has_its_image_whenever_the_power_goes() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu"), (5, "pre", "pacman -S x")]);
    let disk = Fat::new();
    // the images that our entries name, and those that are there
    let boot = at(&root, "/boot");
    let look = move || {
        let named: Vec<String> = tree(&format!("{boot}/loader/entries"))
            .iter()
            .filter(|n| !n.starts_with('.'))
            .flat_map(|n| named_files(&fs::read_to_string(format!("{boot}/loader/entries/{n}")).unwrap()))
            .collect();
        (named, tree(&boot).into_iter().map(|f| format!("/{f}")).filter(|f| sh::non_empty(&format!("{boot}{f}"))).collect::<Vec<_>>())
    };
    let last = RefCell::new(look());
    let flushes = std::rc::Rc::new(std::cell::Cell::new(0));
    let count = flushes.clone();
    let top = at(&root, "/boot");
    // of what was written since the last flush, any part may be on the disk; an image without content is none
    *disk.watch.borrow_mut() = Box::new(move || {
        let other = fs::File::open(&top).unwrap();
        assert_eq!(unsafe { libc::flock(other.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }, -1, "no other keeper runs");
        let now = look();
        let before = last.replace(now.clone());
        assert!(before.0.iter().all(|f| now.1.contains(f)), "an image went with its entry: {before:?} {now:?}");
        assert!(now.0.iter().all(|f| before.1.contains(f)), "an entry came with its image: {before:?} {now:?}");
        count.set(count.get() + 1);
    });
    let sync = || {
        let mut k = Keeper { disk: &disk, ..keeper(&root, None, &plenty, &none) };
        k.sync();
        assert_eq!(entries(&root).len(), 8, "{:?}", k.said);
        flushes.take()
    };
    assert!(sync() > 8);
    // a third update, and an older one whose image has to be made again
    add_snapshot(&root, 6, "pre", "pacman -Syu", true);
    remake_snapshot(&root, 5);
    assert!(sync() > 8);
    assert_eq!(sync(), 3, "nothing to do: the one before the file check, the one after the entries, and the one after the files");
    let odd = [disk.torn.take(), disk.unseen.take(), disk.twice.take()].concat();
    assert_eq!(odd, Vec::<String>::new(), "each name is on the disk whole or not at all, where it is seen, and once");
}

#[test]
fn a_name_that_was_deleted_is_off_the_disk_before_it_comes_back() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu"), (5, "pre", "pacman -S x")]);
    let disk = Fat::new();
    let sync = || assert!(Keeper { disk: &disk, ..keeper(&root, None, &plenty, &none) }.sync());
    sync();
    // the images of 5 stand in front of those of 3, which have to be made again, and behind them is what a run left
    put(&root, "/boot/snapshots/FILL0000.TMP", b"");
    fs::remove_dir_all(at(&root, "/.snapshots/5")).unwrap();
    remake_snapshot(&root, 3);
    sync();
    assert_eq!(entries(&root).len(), 4);
    assert_eq!(disk.twice.take(), Vec::<String>::new());
}

#[test]
fn what_a_power_cut_left_is_taken_away() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu")]);
    keeper(&root, None, &plenty, &none).sync();
    let whole = tree(&at(&root, "/boot"));
    let left = [
        ("snapshots/FILL0000.TMP", ""),
        ("loader/entries/FILL0001.TMP", ""),
        ("loader/FILL0002.TMP", ""),
        ("FILL0003.TMP", ""),
        ("EFI/FILL0004.TMP", ""),
        ("EFI/BOOT/FILL0005.TMP", ""),
        ("EFI/systemd/FILL0006.TMP", ""),
        ("EFI/Linux/FILL0007.TMP", ""),
        ("loader/entries/.snapshot-3-linux-cachyos.conf.12345678", "title"),
        // an entry and an image that had no content yet, of a snapshot that is gone since
        ("loader/entries/snapshot-2-linux-cachyos.conf", ""),
        ("snapshots/2-linux-cachyos.efi", ""),
    ];
    for (f, text) in left {
        put(&root, &format!("/boot/{f}"), text.as_bytes());
    }
    // somebody's
    put(&root, "/boot/loader/entries/other.conf", b"");
    let mut k = keeper(&root, None, &plenty, &none);
    k.sync();
    assert_eq!(tree(&at(&root, "/boot")).into_iter().filter(|f| f != "loader/entries/other.conf").collect::<Vec<_>>(), whole);
}

#[test]
fn what_the_file_check_saved_goes_once_the_system_s_images_are_whole() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu")]);
    let main = "/boot/EFI/Linux/labyrinth-linux-cachyos.efi";
    // the system's own image, with START as its start-up image
    let image = |start: &[u8]| {
        put(&root, &format!("{}/initramfs-linux-cachyos.img", boot::IMAGES), start);
        let _ = fs::remove_file(t.p("made.efi"));
        boot::Uki::of(&root, "linux-cachyos", LINE).unwrap().write(&t.p("made.efi")).unwrap();
        fs::read(t.p("made.efi")).unwrap()
    };
    let start = boot::initramfs::tests::cpio(&[("init", b"x")]);
    // (an archive is filled up with zeros behind its end)
    let end = start.windows(7).position(|w| w == b"TRAILER").unwrap();
    let (whole, endless) = (image(&start), image(&start[..end]));
    keys(&root, OURS);
    let sign = sbctl(&root);
    let runs = |sign: Option<boot::Signer>| {
        put(&root, "/boot/FSCK0000.REC", b"piece");
        let mut k = keeper(&root, sign, &plenty, &none);
        k.sync();
        k.said.retain(|l| l.contains("FSCK"));
        (sh::exists(&at(&root, "/boot/FSCK0000.REC")), k.said)
    };
    let run = || runs(None);
    // its length and its place got to the disk, and its content did not
    let mut other = whole.clone();
    let kernel = whole.windows(6).rposition(|w| w == b"kernel").unwrap();
    other[kernel..kernel + 6].fill(0);
    // what is missing may be in it (the kernel is the image's last part, and the start-up image the one before)
    for text in [&[0; 6000][..], &whole[..whole.len() - 100], &whole[..whole.len() - 600], &endless, &other] {
        put(&root, main, text);
        assert_eq!(run(), (true, vec![]));
    }
    fs::remove_file(at(&root, main)).unwrap();
    assert_eq!(run(), (true, vec![]), "no image at all");
    put(&root, main, &whole);
    assert_eq!(runs(Some(&sign)), (true, vec![]), "it is not signed, and has to be");
    boot::test_system(&root, "labyrinth", &[("linux-cachyos-lts", "6.12.9-1-lts")]);
    assert_eq!(run(), (true, vec![]), "the image of another kernel is missing");
    fs::remove_dir_all(at(&root, "/usr/lib/modules")).unwrap();
    assert_eq!(run(), (true, vec![]), "nobody knows which kernel it should have");
    boot::test_system(&root, "labyrinth", &[("linux-cachyos", "6.18.1-2-cachyos")]);
    let programs = ["/boot/EFI/BOOT/BOOTX64.EFI", "/boot/EFI/systemd/systemd-bootx64.efi", "/boot/vmlinuz-linux-cachyos"];
    for program in programs {
        put(&root, program, &whole[..whole.len() - 600]);
        assert_eq!(run(), (true, vec![]), "{program}");
        put(&root, program, &whole);
    }
    // it may be another system's
    let hibernated = "/boot/loader/entries/snapshot-4-linux.conf.hibernated";
    for other in ["/boot/EFI/Microsoft/Boot/bootmgfw.efi", "/boot/EFI/Linux/arch-linux.efi", "/boot/loader/entries/Arch.CONF", hibernated] {
        put(&root, other, &whole);
        assert_eq!(run(), (true, vec![]), "{other}");
        fs::remove_file(at(&root, other)).unwrap();
        let _ = fs::remove_dir_all(at(&root, "/boot/EFI/Microsoft"));
    }
    put(&root, MEMTEST_ENTRY, b"title Memory test\nefi /memtest86+/memtest86x64.efi\n");
    let why = "removed /boot/FSCK0000.REC (5 bytes): pieces of files that the file check saved after a power cut";
    assert_eq!(run(), (false, vec![why.to_string()]));
    for (certificate, stays) in [(THEIRS, true), (OURS, false)] {
        let mut signed = whole.clone();
        crate::boot::pe::tests::sign_with(&mut signed, certificate);
        put(&root, main, &signed);
        assert_eq!(runs(Some(&sign)), (stays, if stays { vec![] } else { vec![why.to_string()] }));
    }
}

#[test]
fn a_file_with_the_content_of_the_system_s_own_image_stays() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu")]);
    let (disk, main) = (Fat::new(), at(&root, "/boot/EFI/Linux/labyrinth-linux-cachyos.efi"));
    let (stray, kept) = ("snapshots/12-stray.efi", "rollback/@broken-2026-12-01-100000/labyrinth-linux-cachyos.efi");
    for f in [stray, kept, "snapshots/12-other.efi", "rollback/@broken-2026-12-01-100000/other.efi"] {
        put(&root, &format!("/boot/{f}"), b"old");
    }
    for f in [stray, kept] {
        disk.shares(&at(&root, &format!("/boot/{f}")), &main);
    }
    let mut k = Keeper { disk: &disk, ..keeper(&root, None, &plenty, &|| Some(vec![])) };
    k.sync();
    let left: Vec<String> = tree(&at(&root, "/boot")).into_iter().filter(|f| f.contains("/12-") || f.starts_with("rollback")).collect();
    assert_eq!(left, [kept, stray]);
    let why = "it shares its content with a file that's needed";
    assert!(k.said.contains(&format!("couldn't remove /boot/{stray}: {why}")), "{:?}", k.said);
    assert!(k.said.contains(&format!("couldn't remove /boot/rollback/@broken-2026-12-01-100000: {why}")), "{:?}", k.said);
}

#[test]
fn a_snapshot_made_again_under_its_number_gets_its_own_image() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu"), (5, "pre", "pacman -S x")]);
    keeper(&root, None, &plenty, &none).sync();
    let file = at(&root, "/boot/snapshots/5-linux-cachyos.efi");
    assert_eq!(section(&fs::read(&file).unwrap(), ".linux"), boot::test_kernel("6.18.5-1-cachyos"));
    let lts = at(&root, "/boot/loader/entries/snapshot-5-linux-cachyos-lts.conf");
    let lts_title = fs::read_to_string(&lts).unwrap();
    remake_snapshot(&root, 5);
    let mut k = keeper(&root, None, &plenty, &none);
    k.sync();
    let uki = fs::read(&file).unwrap();
    assert_eq!(section(&uki, ".linux"), boot::test_kernel("6.19.5-1-cachyos"), "{:?}", k.said);
    assert_eq!(section(&uki, ".uname"), b"6.19.5-1-cachyos");
    assert_eq!(section(&uki, ".initrd"), boot::test_image("linux-cachyos", "6.18.5-1-cachyos"), "the new snapshot's image");
    // the other kernel is the same in both: its title and its command line follow the new snapshot's date
    let line = boot::uki_cmdline(&at(&root, "/boot/snapshots/5-linux-cachyos-lts.efi")).unwrap();
    assert!(line.contains(" labyrinth.taken=2026-11-1"), "{line}");
    assert_ne!(fs::read_to_string(&lts).unwrap(), lts_title);
    assert!(fs::read_to_string(&lts).unwrap().starts_with("title Older version: 2026-11-1"));
}

/// LAB-254: until then each snapshot had a sort-key of its own, and the older one came first. Such an entry stays in the menu until the new
/// words are in its place, and its image is not made again.
#[test]
fn an_entry_with_the_order_of_an_earlier_version_is_written_over() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu"), (5, "pre", "pacman -S x")]);
    keeper(&root, None, &plenty, &none).sync();
    let text = |name: &str| fs::read_to_string(at(&root, &format!("/boot/{name}"))).unwrap();
    let all = entries(&root);
    let (confs, images): (Vec<&String>, Vec<&String>) = all.iter().partition(|f| f.ends_with(".conf"));
    assert_eq!((confs.len(), images.len()), (4, 4));
    let right: Vec<String> = confs.iter().map(|f| text(f)).collect();
    let made = || images.iter().map(|f| fs::metadata(at(&root, &format!("/boot/{f}"))).unwrap().ino()).collect::<Vec<_>>();
    let before = made();
    for (n, conf) in confs.iter().enumerate() {
        let snapshot = if conf.contains("snapshot-3-") { "3" } else { "5" };
        let old = right[n]
            .replace("sort-key labyrinth-snapshot-older\n", &format!("sort-key labyrinth-snapshot-{snapshot}\n"))
            .replace(&format!("version {snapshot}\n"), "")
            .replace(&format!("version {snapshot}~"), "version ~");
        assert_ne!(old, right[n]);
        fs::write(at(&root, &format!("/boot/{conf}")), old).unwrap();
    }
    // while /boot takes no new file they stay as they are
    let old: Vec<String> = confs.iter().map(|f| text(f)).collect();
    let full = Fat::new();
    full.fails.set("exchange snapshot-");
    let mut k = Keeper { disk: &full, ..keeper(&root, None, &plenty, &none) };
    k.sync();
    assert_eq!((confs.iter().map(|f| text(f)).collect::<Vec<_>>(), made(), k.said.len()), (old, before.clone(), 4), "{:?}", k.said);
    let mut k = keeper(&root, None, &plenty, &none);
    k.sync();
    assert_eq!((k.said, made()), (vec![], before));
    assert_eq!(confs.iter().map(|f| text(f)).collect::<Vec<_>>(), right);
}

#[test]
fn the_snapshots_are_gone_over_again_while_they_change() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu"), (5, "pre", "pacman -S x")]);
    // snapper makes snapshot 6 while the keeper builds its first image
    let made = std::cell::Cell::new(false);
    let during = |_: &str| {
        if !made.replace(true) {
            add_snapshot(&root, 6, "pre", "pacman -Syu", true);
        }
        Some(u64::MAX)
    };
    keeper(&root, None, &during, &none).sync();
    let now = entries(&root);
    assert!(now.contains(&"snapshots/6-linux-cachyos.efi".to_string()) && !now.iter().any(|f| f.contains("/3-")), "{now:?}");
    // snapshot 5 deleted and made again under its number while the keeper builds an image
    fs::remove_file(at(&root, "/boot/snapshots/6-linux-cachyos.efi")).unwrap();
    let made = std::cell::Cell::new(false);
    let during = |_: &str| {
        if !made.replace(true) {
            remake_snapshot(&root, 5);
        }
        Some(u64::MAX)
    };
    let mut k = keeper(&root, None, &during, &none);
    k.sync();
    assert!(made.get());
    assert_eq!(
        section(&fs::read(at(&root, "/boot/snapshots/5-linux-cachyos.efi")).unwrap(), ".uname"),
        b"6.19.5-1-cachyos",
        "{:?}",
        k.said
    );
}

/// Thirty snapshots deleted in one call: the five times were over before the last deletion, whose start had gone into the same run, and
/// the menu kept that snapshot's entry (LAB-267).
#[test]
fn snapshots_that_change_until_the_last_time_leave_a_mark_for_another_run() {
    // (the snapshots deleted while the keeper runs, one each time it goes over them)
    for (deleted, marked) in [(0, false), (1, false), (4, false), (5, true), (9, true)] {
        let t = TempDir::new();
        let all: Vec<(u64, &str, &str)> = (1..=12).map(|n| (n, "pre", "pacman -S x")).collect();
        let root = system(&t, &all);
        put(&root, "/run/other", b"");
        let next = std::cell::Cell::new(0);
        let subvolumes = || {
            if next.get() < deleted {
                next.set(next.get() + 1);
                fs::remove_dir_all(at(&root, &format!("{SNAPSHOTS}/{}", 13 - next.get()))).unwrap();
            }
            Some(vec![])
        };
        // (each time over the snapshots asks for the subvolumes once, for this folder)
        put(&root, "/boot/rollback/@broken-1/x", b"");
        let hold = || Some(subvolumes()?.into_iter().chain(["@broken-1".to_string()]).collect());
        let mut k = keeper(&root, None, &plenty, &hold);
        assert!(k.sync());
        assert_eq!((next.get(), sh::exists(&at(&root, CHANGED))), (deleted.min(5), marked), "{deleted} deleted: {:?}", k.said);
        // the run after it, as the path unit starts it: the menu has the two newest that are left
        let _ = fs::remove_file(at(&root, CHANGED));
        while next.get() < deleted {
            subvolumes();
        }
        keeper(&root, None, &plenty, &hold).sync();
        assert!(!sh::exists(&at(&root, CHANGED)), "{deleted} deleted: nothing changes any more");
        let newest = 12 - deleted;
        let now: Vec<String> = entries(&root).into_iter().filter(|f| f.starts_with("snapshots/")).collect();
        let mut right: Vec<String> =
            [newest, newest - 1].iter().flat_map(|n| ["", "-lts"].map(|k| format!("snapshots/{n}-linux-cachyos{k}.efi"))).collect();
        right.sort();
        assert_eq!(now, right, "{deleted} deleted");
    }
}

#[test]
fn a_snapshot_from_before_systemd_boot_gets_no_entry() {
    let t = TempDir::new();
    let root = system(&t, &[]);
    add_snapshot(&root, 3, "pre", "pacman -Syu", false);
    let mut k = keeper(&root, None, &plenty, &none);
    k.sync();
    assert_eq!(entries(&root), Vec::<String>::new());
    assert!(k.said[0].contains("before the system started through systemd-boot"), "{:?}", k.said);
}

#[test]
fn signed_with_the_keys_or_not_at_all() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu")]);
    let file = at(&root, "/boot/snapshots/3-linux-cachyos.efi");
    let fail = |_: &str, _: &str| -> Result<(), String> { Err("sbctl sign failed (exit code 1): no keys".into()) };
    let mut k = keeper(&root, Some(&fail), &plenty, &none);
    k.sync();
    assert_eq!(entries(&root), Vec::<String>::new(), "no unsigned image and no entry");
    assert!(k.said.iter().any(|l| l.contains("sbctl sign failed")) && !sh::exists(&at(&root, WORK)), "{:?}", k.said);
    // without keys the images are not signed
    keeper(&root, None, &plenty, &none).sync();
    let unsigned = entries(&root);
    assert_eq!(unsigned.len(), 4, "{unsigned:?}");
    assert!(!boot::pe::signed(&fs::read(&file).unwrap()));
    // the keys came later: each image built again, signed, in its place; the entries as they were
    let (work, boot) = (at(&root, WORK), at(&root, "/boot"));
    keys(&root, OURS);
    let ours = sbctl(&root);
    let sign = |i: &str, o: &str| -> Result<(), String> {
        use std::os::unix::fs::PermissionsExt;
        assert!([i, o].iter().all(|p| p.starts_with(&work)), "no unsigned image on /boot: {i} {o}");
        assert_eq!(
            (fs::metadata(&work).unwrap().permissions().mode() & 0o777, tree(&boot).iter().any(|f| f.contains("unsigned"))),
            (0o700, false)
        );
        ours(i, o)
    };
    // (a run that was cut short left something where they are made)
    for f in ["unsigned.efi", "signed.efi"] {
        put(&root, &format!("{WORK}/{f}"), b"half");
    }
    // an entry that cannot be written again, and still names an image
    let disk = Fat::new();
    disk.fails.set("exchange snapshot-");
    let mut k = Keeper { disk: &disk, ..keeper(&root, Some(&sign), &plenty, &none) };
    k.sync();
    assert_eq!((entries(&root), k.said.len()), (unsigned.clone(), 2));
    assert!(k.said.iter().all(|l| l.contains("): couldn't write its entry again: ")), "{:?}", k.said);
    assert!(boot::pe::signed(&fs::read(&file).unwrap()));
    for f in ["", "-lts"] {
        fs::remove_file(at(&root, &format!("/boot/snapshots/3-linux-cachyos{f}.efi"))).unwrap();
    }
    let mut k = keeper(&root, Some(&sign), &plenty, &none);
    k.sync();
    assert!(boot::pe::signed(&fs::read(&file).unwrap()));
    assert!(boot::pe::signed(&fs::read(at(&root, "/boot/snapshots/3-linux-cachyos-lts.efi")).unwrap()));
    assert_eq!(k.said.iter().filter(|l| l.ends_with("written, signed")).count(), 2, "{:?}", k.said);
    assert_eq!(
        (entries(&root), sh::exists(&at(&root, WORK))),
        (unsigned.clone(), false),
        "no file left beside them, or where they were signed"
    );
    // signed ones stay as they are, as long as the keys are the same
    let mut k = keeper(&root, Some(&sign), &plenty, &none);
    k.sync();
    assert_eq!(k.said, Vec::<String>::new());
    keys(&root, b"the certificate of new keys");
    let new = sbctl(&root);
    let mut k = keeper(&root, Some(&new), &plenty, &none);
    k.sync();
    assert_eq!((entries(&root), k.said.iter().filter(|l| l.ends_with("written, signed")).count()), (unsigned.clone(), 2));
    assert!(boot::pe::signed_with(&file, b"the certificate of new keys"));
    // where they are made there is no place for them
    fs::remove_file(&file).unwrap();
    fs::remove_dir_all(at(&root, "/var/cache")).unwrap();
    put(&root, "/var/cache", b"");
    let mut k = keeper(&root, Some(&sign), &plenty, &none);
    k.sync();
    assert!(k.said.iter().any(|l| l.contains(&format!("gets no entry in the boot menu: {}: ", at(&root, WORK)))), "{:?}", k.said);
}

#[test]
fn an_image_whose_entry_cannot_be_written_goes() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu")]);
    let disk = Fat::new();
    disk.fails.set("exchange snapshot-");
    let mut k = Keeper { disk: &disk, ..keeper(&root, None, &plenty, &none) };
    k.sync();
    assert_eq!((entries(&root), k.said.len()), (vec![], 2));
    let removed = |l: &String| l.contains(": couldn't write its entry (") && l.ends_with("so its image was removed");
    assert!(k.said.iter().all(removed), "{:?}", k.said);
    // the disk takes the image and nothing after it: the entry that was begun goes too
    let (disk, folder): (&'static Fat, _) = (Box::leak(Box::new(Fat::new())), at(&root, "/boot/snapshots"));
    *disk.watch.borrow_mut() = Box::new(move || {
        if tree(&folder) == ["3-linux-cachyos.efi"] && sh::non_empty(&format!("{folder}/3-linux-cachyos.efi")) {
            disk.fails.set("settle");
        }
    });
    let mut k = Keeper { disk, ..keeper(&root, None, &plenty, &none) };
    k.sync();
    for f in ["loader/entries/snapshot-3-linux-cachyos.conf", "snapshots/3-linux-cachyos.efi"] {
        assert!(!sh::exists(&at(&root, &format!("/boot/{f}"))), "{f} {:?}", k.said);
    }
}

/// The stub is this system's own: a snapshot from before labyrinth-boot-stub was installed has its entries all the same, and
/// once the stub changes, the older versions' images are built again with it, signed.
#[test]
fn an_older_version_starts_with_this_system_s_stub() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu")]);
    fs::remove_file(at(&root, "/.snapshots/3/snapshot/usr/lib/initcpio/labyrinth/linuxx64.efi.stub")).unwrap();
    keys(&root, OURS);
    let sign = sbctl(&root);
    keeper(&root, Some(&sign), &plenty, &none).sync();
    let (made, file) = (entries(&root), at(&root, "/boot/snapshots/3-linux-cachyos.efi"));
    assert!(made.iter().any(|e| e.contains("snapshot-3-linux-cachyos.conf")), "{made:?}");
    // a byte of the old program's header that nothing reads
    let mut stub = boot::pe::tests::stub();
    assert_eq!(fs::read(&file).unwrap()[0x30], stub[0x30]);
    stub[0x30] ^= 0xff;
    put(&root, boot::STUB, &stub);
    let mut k = keeper(&root, Some(&sign), &plenty, &none);
    k.sync();
    let image = fs::read(&file).unwrap();
    assert!(image[0x30] == stub[0x30] && boot::pe::signed(&image), "{:?}", k.said);
    assert_eq!(entries(&root), made);
}

/// An older version is on the same disk as the system, and its own start-up image can be from before there was a secret.
#[test]
fn an_older_version_knows_this_system_s_disk() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu")]);
    keys(&root, OURS);
    let sign = sbctl(&root);
    let image = |own: own_disk::Find| {
        let mut k = Keeper { own, ..keeper(&root, Some(&sign), &plenty, &none) };
        k.sync();
        (boot::pe::section(&at(&root, "/boot/snapshots/3-linux-cachyos.efi"), ".initrd").ok(), k.said)
    };
    let behind = |letter: &str, image: Vec<u8>| {
        let own = own_disk::split(&image).len();
        image[own..] == own_disk::tests::own(letter).joined(own as u64)
    };
    let (made, said) = image(|_, _| Err("no btrfs".into()));
    assert!(
        made.is_none() && said.iter().any(|l| l == "restore point 3 (linux-cachyos) gets no entry in the boot menu: no btrfs"),
        "{said:?}"
    );
    let for_a: own_disk::Find = |root, line| {
        assert!(root.ends_with("/root") && line.contains(".snapshots/3/snapshot") && line.contains("noresume"), "{root} {line}");
        Ok(Some(own_disk::tests::own("a")))
    };
    assert!(behind("a", image(for_a).0.unwrap()));
    assert_eq!(image(for_a).1, Vec::<String>::new(), "it stays as it is");
    assert!(behind("b", image(|_, _| Ok(Some(own_disk::tests::own("b")))).0.unwrap()));
}

/// One from before Secure Boot was set up is made again with the keys. While nothing here can sign so that the firmware takes it, it stays,
/// and nobody is told the same at every run.
#[test]
fn an_older_version_without_a_signature_stays_until_it_can_have_one() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu")]);
    keeper(&root, None, &plenty, &none).sync();
    let (made, file) = (tree(&at(&root, "/boot")), at(&root, "/boot/snapshots/3-linux-cachyos.efi"));
    let unsigned = fs::read(&file).unwrap();
    keys(&root, OURS);
    let sign = sbctl(&root);
    put(&root, boot::SECURE_BOOT, &[6, 0, 0, 0, 1]);
    for (firmware, signed) in [(THEIRS, false), (OURS, true)] {
        put(&root, crate::sbctl::FIRMWARE_DB, &[&[7, 0, 0, 0][..], firmware].concat());
        let mut k = keeper(&root, Some(&sign), &plenty, &none);
        k.sync();
        assert_eq!((k.said.is_empty(), fs::read(&file).unwrap() == unsigned), (!signed, !signed), "{:?}", k.said);
        assert_eq!((boot::pe::signed_with(&file, OURS), tree(&at(&root, "/boot")) == made), (signed, true));
    }
}

#[test]
fn an_image_is_built_only_with_room_for_the_next_kernel_update() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu")]);
    let size = boot::Uki::of(&at(&root, "/.snapshots/3/snapshot"), "linux-cachyos", "x").unwrap().size().unwrap();
    // the system's own UKI is the larger one: the room kept is its size
    put(&root, "/boot/EFI/Linux/labyrinth-linux-cachyos.efi", &[1; 10_000]);
    assert!(size < 10_000);
    keys(&root, OURS);
    let sign = sbctl(&root);
    for sign in [None, Some(&sign as boot::Signer)] {
        // one byte short of the image with its entry, and one more of the system's own, which may be a fifth larger
        let short = move |_: &str| Some(size + MORE + 11_999);
        let mut k = keeper(&root, sign, &short, &none);
        k.sync();
        assert_eq!(entries(&root), Vec::<String>::new());
        assert!(k.said.iter().all(|l| l.contains("MB is needed")), "{:?}", k.said);
        // exactly that
        let tight = move |_: &str| Some(size + MORE + 12_000);
        keeper(&root, sign, &tight, &none).sync();
        assert!(Path::new(&at(&root, "/boot/snapshots/3-linux-cachyos.efi")).exists());
        fs::remove_dir_all(at(&root, "/boot/snapshots")).unwrap();
        fs::remove_dir_all(at(&root, "/boot/loader")).unwrap();
    }
}

#[test]
fn a_rollback_s_folder_goes_with_its_subvolume() {
    let t = TempDir::new();
    let root = system(&t, &[]);
    for f in ["@broken-2026-12-01-100000", "@rolled-back-2026-12-02-100000", "@broken-2026-12-03-100000", "notes"] {
        put(&root, &format!("/boot/rollback/{f}/linux-cachyos.efi"), b"x");
    }
    let mut k = keeper(&root, None, &plenty, &none);
    k.sync();
    assert_eq!(tree(&at(&root, "/boot/rollback")).len(), 4, "the subvolumes cannot be listed: nothing goes");
    let listed = || Some(vec!["@".to_string(), "@home".into(), "@broken-2026-12-03-100000".into()]);
    let mut k = keeper(&root, None, &plenty, &listed);
    k.sync();
    assert_eq!(tree(&at(&root, "/boot/rollback")), ["@broken-2026-12-03-100000/linux-cachyos.efi", "notes/linux-cachyos.efi"]);
    let text = "ID 256 gen 70 top level 5 path @\nID 257 gen 9 top level 5 path @home\nID 260 gen 60 top level 256 path @/.snapshots\n\
                ID 270 gen 61 top level 260 path @/.snapshots/1/snapshot\nID 280 gen 62 top level 5 path <FS_TREE>/@broken-2026-12-03-100000\n";
    assert_eq!(top_subvolumes(text), ["@", "@home", "@broken-2026-12-03-100000"]);
}

#[test]
fn the_entries_stay_when_a_rollback_moved_the_snapshots_into_the_system_that_starts_next() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu")]);
    keeper(&root, None, &plenty, &none).sync();
    let made = tree(&at(&root, "/boot"));
    assert!(made.iter().any(|f| f.starts_with("loader/entries/snapshot-3-")), "{made:?}");
    // the path unit starts the keeper of the system set aside once the collection has moved out of it
    fs::rename(at(&root, "/.snapshots"), t.p("next")).unwrap();
    let mut k = keeper(&root, None, &plenty, &none);
    k.sync();
    assert_eq!(tree(&at(&root, "/boot")), made);
    assert_eq!(
        k.said,
        ["there's no /.snapshots (snapper isn't configured, or a rollback moved it into the system that starts next), so the entries in \
          the boot menu stay as they are"]
    );
}

#[test]
fn the_room_is_reckoned_after_the_folders_of_deleted_systems_go_and_counts_the_others() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu")]);
    let size = boot::Uki::of(&at(&root, "/.snapshots/3/snapshot"), "linux-cachyos", "x").unwrap().size().unwrap();
    put(&root, "/boot/rollback/@broken-2026-12-01-100000/labyrinth-linux-cachyos.efi", &vec![0; 3_000_000]);
    put(&root, "/boot/rollback/@broken-2026-12-03-100000/labyrinth-linux-cachyos.efi", &vec![0; 2_000_000]);
    // the room a file needs: free space as the disk has it, with what the folder of a deleted system held given back
    let held = || boot::tree_bytes(&at(&root, "/boot/rollback"));
    let free = |_: &str| Some((size + 6000 + 4_000_000).saturating_sub(held()));
    let listed = || Some(vec!["@".to_string(), "@broken-2026-12-03-100000".into()]);
    let mut k = keeper(&root, None, &free, &listed);
    k.sync();
    assert!(!Path::new(&at(&root, "/boot/rollback/@broken-2026-12-01-100000")).exists());
    assert!(Path::new(&at(&root, "/boot/snapshots/3-linux-cachyos.efi")).exists(), "{:?}", k.said);
    // short of room: the refusal says what the kept system's boot files hold
    fs::remove_dir_all(at(&root, "/boot/snapshots")).unwrap();
    fs::remove_dir_all(at(&root, "/boot/loader")).unwrap();
    let short = |_: &str| Some(size);
    let mut k = keeper(&root, None, &short, &listed);
    k.sync();
    assert!(Path::new(&at(&root, "/boot/rollback/@broken-2026-12-03-100000/labyrinth-linux-cachyos.efi")).exists());
    assert!(
        k.said.iter().any(|l| l.ends_with(
            "MB is needed; 2 MB is used by /boot/rollback, the boot files of earlier systems that a rollback kept, which are removed once \
             those systems are deleted"
        )),
        "{:?}",
        k.said
    );
}

#[test]
fn a_new_kernel_gets_the_uki_preset_and_its_image_folder() {
    let t = TempDir::new();
    let root = t.p("root");
    boot::test_system(&root, "labyrinth", &[("linux-cachyos", "6.18.1-2-cachyos"), ("linux-cachyos-lts", "6.12.9-1-lts")]);
    fs::remove_dir_all(at(&root, boot::IMAGES)).unwrap();
    put(&root, "/etc/mkinitcpio.d/linux-cachyos.preset", b"# the system's own\n");
    let presets_dir = || tree(&at(&root, boot::PRESETS));
    // GRUB, an older version and a user who is not root: nothing is written
    assert_eq!(presets(&root, NORMAL, true, true), (vec![], 0), "GRUB");
    put(&root, "/etc/kernel/cmdline", LINE.as_bytes());
    let (said, code) = presets(&root, OLDER, true, true);
    assert_eq!((said[0].contains("using a restore point"), code), (true, 0), "{said:?}");
    assert_eq!(presets(&root, NORMAL, false, true), (vec!["needs root: run it with run0".to_string()], 1));
    assert_eq!(presets_dir(), ["linux-cachyos.preset"]);
    assert!(!Path::new(&at(&root, boot::IMAGES)).exists());
    let (said, code) = presets(&root, NORMAL, true, true);
    assert_eq!(code, 0);
    let theirs = "linux-cachyos.preset isn't one of Labyrinth's, so it stays as it is, and its images are made the way it says";
    assert_eq!(said, [theirs, "wrote the preset for linux-cachyos-lts"]);
    let text = |path: &str| fs::read_to_string(at(&root, path)).unwrap();
    assert_eq!(text("/etc/mkinitcpio.d/linux-cachyos.preset"), "# the system's own\n", "kept");
    assert_eq!(text("/etc/mkinitcpio.d/linux-cachyos-lts.preset"), boot::preset_text("linux-cachyos-lts"));
    // with what it needs: the kernel where mkinitcpio reads it, and the script that brings the image to the keeper
    let kernel = |base| boot::test_words(&fs::read(at(&root, &boot::kernel_copy(base))).unwrap());
    assert_eq!(kernel("linux-cachyos-lts"), "kernel 6.12.9-1-lts");
    assert_eq!(boot::is_our_script(&at(&root, boot::SCRIPT)).unwrap(), Some(true));
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(fs::metadata(at(&root, boot::IMAGES)).unwrap().permissions().mode() & 0o7777, 0o700);
    assert_eq!(presets(&root, NORMAL, true, true), (vec![theirs.to_string()], 0), "nothing left to write");
}

/// Every text that these programs ever wrote becomes the present one, one that mkinitcpio saved included.
#[test]
fn the_presets_of_an_earlier_version_become_the_present_ones() {
    let t = TempDir::new();
    let root = t.p("root");
    let kernels = [("linux-cachyos", "6.18.1-2-cachyos"), ("linux-cachyos-lts", "6.12.9-1-lts")];
    boot::test_system(&root, "labyrinth", &kernels);
    put(&root, "/etc/kernel/cmdline", LINE.as_bytes());
    let preset = |base: &str| at(&root, &format!("/etc/mkinitcpio.d/{base}.preset"));
    for earlier in [boot::test_earlier_preset, boot::preset_alone] {
        fs::create_dir_all(at(&root, boot::PRESETS)).unwrap();
        fs::write(preset("linux-cachyos"), earlier("labyrinth", "linux-cachyos")).unwrap();
        let _ = fs::remove_file(preset("linux-cachyos-lts"));
        fs::write(preset("linux-cachyos-lts") + ".pacsave", earlier("labyrinth", "linux-cachyos-lts")).unwrap();
        let (said, code) = presets(&root, NORMAL, true, true);
        let expected = [
            "wrote the preset for linux-cachyos",
            "put back the preset mkinitcpio saved for linux-cachyos-lts (linux-cachyos-lts.preset.pacsave)",
            "wrote the preset for linux-cachyos-lts",
        ];
        assert_eq!((said.iter().map(String::as_str).collect::<Vec<_>>(), code), (expected.to_vec(), 0));
        for (base, version) in kernels {
            assert_eq!(fs::read_to_string(preset(base)).unwrap(), boot::preset_text(base));
            assert_eq!(fs::read(at(&root, &boot::kernel_copy(base))).unwrap(), boot::test_kernel(version));
        }
        assert_eq!(presets(&root, NORMAL, true, true), (vec![], 0));
    }
    // before the package goes they become those with which mkinitcpio makes the images itself, and the script goes
    let (cachyos, script) = (preset("linux-cachyos") + ".pacsave", at(&root, boot::SCRIPT));
    fs::rename(preset("linux-cachyos"), &cachyos).unwrap();
    let changed = boot::preset_text("linux-cachyos-lts") + "default_options=\"-S autodetect\"\n";
    fs::write(preset("linux-cachyos-lts"), &changed).unwrap();
    assert_eq!(leave(&root, false).1, 1);
    // (nothing of this is GRUB's, whoever asks)
    fs::rename(at(&root, "/etc/kernel/cmdline"), at(&root, "/etc/kernel/aside")).unwrap();
    assert_eq!([leave(&root, false), leave(&root, true)], [(vec![], 0), (vec![], 0)]);
    fs::rename(at(&root, "/etc/kernel/aside"), at(&root, "/etc/kernel/cmdline")).unwrap();
    let line = "default_uki=\"/boot/EFI/Linux/labyrinth-linux-cachyos-lts.efi\"";
    let words = "won't make a unified kernel image. To have mkinitcpio make one, add this line to it";
    let words = format!("from now on, {} {words}: {line}", preset("linux-cachyos-lts"));
    assert_eq!(leave(&root, true), (vec![words], 1));
    assert_eq!(fs::read_to_string(&cachyos).unwrap(), boot::preset_alone("labyrinth", "linux-cachyos"));
    assert_eq!(fs::read_to_string(preset("linux-cachyos-lts")).unwrap(), changed, "a person's stays");
    assert!(!sh::exists(&script));
    // a script that is not ours stays, and a preset that makes its own needs nothing
    fs::write(&script, "#!/bin/sh\nsomebody else's\n").unwrap();
    fs::write(preset("linux-cachyos-lts"), format!("{changed}{line}\n")).unwrap();
    assert_eq!(leave(&root, true), (vec![], 0));
    assert!(sh::exists(&script));
}

/// `leave` does what it can, and says the rest.
#[test]
fn before_the_package_goes_one_preset_that_cannot_be_changed_keeps_no_other_one_back() {
    let t = TempDir::new();
    let root = t.p("root");
    boot::test_system(&root, "labyrinth", &[("linux-cachyos", "6.18.1-2-cachyos"), ("linux-cachyos-lts", "6.12.9-1-lts")]);
    put(&root, "/etc/kernel/cmdline", LINE.as_bytes());
    assert_eq!(presets(&root, NORMAL, true, true).1, 0);
    let (dir, script) = (at(&root, boot::PRESETS), at(&root, boot::SCRIPT));
    fs::create_dir(format!("{dir}/linux-a.preset")).unwrap();
    // (a comment in another encoding)
    put(&root, "/etc/mkinitcpio.d/linux-b.preset", &[&b"# \xe4\n"[..], boot::preset_text("linux-b").as_bytes()].concat());
    let cannot = "linux-a.preset: Is a directory (os error 21). From now on, it won't make a unified kernel image";
    let theirs = format!(
        "from now on, {dir}/linux-b.preset won't make a unified kernel image. To have mkinitcpio make one, add this line to it: \
         default_uki=\"/boot/EFI/Linux/labyrinth-linux-b.efi\""
    );
    let (mut said, code) = leave(&root, true);
    said.sort();
    assert_eq!((said, code), (vec![format!("couldn't change {dir}/{cannot}"), theirs], 1));
    for base in ["linux-cachyos", "linux-cachyos-lts"] {
        assert_eq!(fs::read_to_string(format!("{dir}/{base}.preset")).unwrap(), boot::preset_alone("labyrinth", base));
    }
    assert!(!sh::exists(&script));
    // the images are named after the system. The script goes all the same: nothing is behind it any more
    assert_eq!(presets(&root, NORMAL, true, true).1, 0);
    fs::remove_file(at(&root, "/etc/os-release")).unwrap();
    let (said, code) = leave(&root, true);
    assert_eq!((said.len(), code, sh::exists(&script)), (4, 1, false), "{said:?}");
    assert!(said.iter().all(|l| l.starts_with("couldn't change ")), "{said:?}");
}

/// A preset that is not text in this computer's encoding is somebody's own.
#[test]
fn a_preset_in_another_encoding_stays() {
    let t = TempDir::new();
    let root = t.p("root");
    boot::test_system(&root, "labyrinth", &[("linux-cachyos", "6.18.1-2-cachyos")]);
    put(&root, "/etc/kernel/cmdline", LINE.as_bytes());
    let text = b"# f\xfcr mich\nPRESETS=('default')\ndefault_uki=/boot/EFI/Linux/mine.efi\n";
    put(&root, "/etc/mkinitcpio.d/linux-cachyos.preset", text);
    let stays = "linux-cachyos.preset isn't one of Labyrinth's, so it stays as it is, and its images are made the way it says";
    assert_eq!(presets(&root, NORMAL, true, true), (vec![stays.to_string()], 0));
    assert_eq!(fs::read(at(&root, "/etc/mkinitcpio.d/linux-cachyos.preset")).unwrap(), text);
}

/// Somebody's own preset that names our start-up image and no unified one: the keeper makes the main image of it, so it gets the kernel's
/// copy where it reads it, and the script.
#[test]
fn a_person_s_own_preset_gets_what_it_needs_too() {
    let t = TempDir::new();
    let root = t.p("root");
    boot::test_system(&root, "labyrinth", &[("linux-cachyos", "6.18.1-2-cachyos")]);
    put(&root, "/etc/kernel/cmdline", LINE.as_bytes());
    let own = boot::preset_text("linux-cachyos") + "default_options=\"-S autodetect\"\n";
    let (preset, copy, script) = ("/etc/mkinitcpio.d/linux-cachyos.preset", boot::kernel_copy("linux-cachyos"), at(&root, boot::SCRIPT));
    for (text, needs) in [(own.clone(), true), (own.replace(&copy, "/somewhere/else"), false)] {
        put(&root, preset, text.as_bytes());
        for path in [&at(&root, &copy), &script] {
            let _ = fs::remove_file(path);
        }
        assert_eq!(presets(&root, NORMAL, true, true), (vec![], 0));
        assert_eq!(fs::read_to_string(at(&root, preset)).unwrap(), text);
        assert_eq!((sh::exists(&at(&root, &copy)), sh::exists(&script)), (needs, true));
    }
}

#[test]
fn a_kernel_keeps_its_preset_across_a_version_change() {
    let t = TempDir::new();
    let root = t.p("root");
    boot::test_system(&root, "labyrinth", &[("linux-cachyos", "6.18.1-2-cachyos"), ("linux-cachyos-lts", "6.12.9-1-lts")]);
    put(&root, "/etc/kernel/cmdline", LINE.as_bytes());
    let preset = |base: &str| at(&root, &format!("/etc/mkinitcpio.d/{base}.preset"));
    assert_eq!(presets(&root, NORMAL, true, true).1, 0);
    let ours = fs::read_to_string(preset("linux-cachyos")).unwrap();
    let changed = fs::read_to_string(preset("linux-cachyos-lts")).unwrap() + "default_options=\"--no-ukify -S autodetect\"\n";
    // both kernels updated to a new version: mkinitcpio's remove hook saved each preset (it differs from mkinitcpio's stock
    // one) as .pacsave before the transaction, the lts one as a person changed it
    fs::rename(preset("linux-cachyos"), preset("linux-cachyos") + ".pacsave").unwrap();
    fs::remove_file(preset("linux-cachyos-lts")).unwrap();
    put(&root, "/etc/mkinitcpio.d/linux-cachyos-lts.preset.pacsave", changed.as_bytes());
    let modules = at(&root, "/usr/lib/modules");
    fs::rename(format!("{modules}/6.18.1-2-cachyos"), format!("{modules}/6.18.2-1-cachyos")).unwrap();
    fs::rename(format!("{modules}/6.12.9-1-lts"), format!("{modules}/6.12.10-1-lts")).unwrap();
    let (said, code) = presets(&root, NORMAL, true, true);
    assert_eq!(tree(&at(&root, boot::PRESETS)), ["linux-cachyos-lts.preset", "linux-cachyos.preset"], "no .pacsave stays");
    assert_eq!(code, 0);
    assert_eq!(
        said,
        [
            "put back the preset mkinitcpio saved for linux-cachyos (linux-cachyos.preset.pacsave)",
            "put back the preset mkinitcpio saved for linux-cachyos-lts (linux-cachyos-lts.preset.pacsave)"
        ]
    );
    assert_eq!(fs::read_to_string(preset("linux-cachyos")).unwrap(), ours);
    assert_eq!(fs::read_to_string(preset("linux-cachyos-lts")).unwrap(), changed, "the person's preset is the one in use");
    assert_eq!(presets(&root, NORMAL, true, true), (vec![], 0), "nothing left to do");
}

#[test]
fn a_pacsave_beside_a_preset_in_use_is_left_alone() {
    // an install from before the .pacsave was put back keeps a stale one beside the preset in use: the keeper never puts it
    // over that preset
    let t = TempDir::new();
    let root = t.p("root");
    boot::test_system(&root, "labyrinth", &[("linux-cachyos", "6.18.1-2-cachyos")]);
    put(&root, "/etc/kernel/cmdline", LINE.as_bytes());
    assert_eq!(presets(&root, NORMAL, true, true).1, 0);
    let preset = at(&root, "/etc/mkinitcpio.d/linux-cachyos.preset");
    let ours = fs::read_to_string(&preset).unwrap();
    put(&root, "/etc/mkinitcpio.d/linux-cachyos.preset.pacsave", b"# an older one\n");
    assert_eq!(presets(&root, NORMAL, true, true), (vec![], 0));
    assert_eq!(fs::read_to_string(&preset).unwrap(), ours);
    assert_eq!(fs::read_to_string(format!("{preset}.pacsave")).unwrap(), "# an older one\n");
}

/// (Also for root, whom no mode of a folder stops.)
#[test]
fn a_preset_that_cannot_be_put_back_or_written_is_said() {
    let t = TempDir::new();
    let root = t.p("root");
    boot::test_system(&root, "labyrinth", &[("linux-cachyos", "6.18.1-2-cachyos")]);
    put(&root, "/etc/kernel/cmdline", LINE.as_bytes());
    let preset = at(&root, "/etc/mkinitcpio.d/linux-cachyos.preset");
    // a folder does not take the place of a link
    fs::create_dir_all(format!("{preset}.pacsave")).unwrap();
    std::os::unix::fs::symlink("/nowhere/at/all", &preset).unwrap();
    let (said, code) = presets(&root, NORMAL, true, true);
    assert!(code == 1 && said[0].starts_with("couldn't put back the preset for linux-cachyos"), "{code} {said:?}");
    fs::remove_dir(format!("{preset}.pacsave")).unwrap();
    fs::remove_file(&preset).unwrap();
    // one that cannot be read can be somebody's own
    fs::create_dir_all(&preset).unwrap();
    let stays = "can't read linux-cachyos.preset, so it stays as it is: Is a directory (os error 21)";
    assert_eq!(presets(&root, NORMAL, true, true), (vec![stays.to_string()], 1));
    fs::remove_dir(&preset).unwrap();
    // nor a file that of a folder
    let copy = at(&root, &boot::kernel_copy("linux-cachyos"));
    fs::create_dir_all(&copy).unwrap();
    let (said, code) = presets(&root, NORMAL, true, true);
    assert!(code == 1 && said[0].starts_with("couldn't write the preset for linux-cachyos"), "{code} {said:?}");
    fs::remove_dir(&copy).unwrap();
    // the images are named after the system
    fs::remove_file(at(&root, "/etc/os-release")).unwrap();
    let (said, code) = presets(&root, NORMAL, true, true);
    assert!(code == 1 && said[0].starts_with("the system's ID can't be read"), "{code} {said:?}");
}

#[test]
fn the_generator_makes_boot_read_only_only_in_an_older_version() {
    let t = TempDir::new();
    let root = t.p("root");
    put(
        &root,
        "/etc/fstab",
        b"UUID=1 / btrfs rw,subvol=@ 0 0\nUUID=AB-CD /boot vfat rw,umask=0077 0 2\n/swap/swapfile none swap defaults 0 0\n",
    );
    // GRUB (no /etc/kernel/cmdline): the file check is asked about there too
    assert_eq!(session(&root, NORMAL), Session::Grub);
    let check = [("systemd-fsck@dev-disk-by\\x2duuid-AB\\x2dCD.service.d/50-labyrinth-look.conf".to_string(), LOOK_FIRST.to_string())];
    assert_eq!(generator_drop_ins(&root, NORMAL), check);
    // an older version on it, whose kernels are in the snapshot, and of what it starts from only the EFI partition is mounted
    assert_eq!(session(&root, OLDER), Session::Older);
    let older = generator_drop_ins(&root, OLDER);
    assert_eq!((older.len(), &older[..1]), (4, &check[..]));
    assert_eq!(read_only_mounts("UUID=AB-CD /boot/efi vfat umask=0077 0 2\n"), [("boot-efi.mount".into(), "umask=0077,ro".into())]);
    put(&root, "/etc/kernel/cmdline", LINE.as_bytes());
    // a normal start on systemd-boot: /boot stays writable
    assert_eq!(session(&root, NORMAL), Session::Main);
    assert_eq!(generator_drop_ins(&root, NORMAL), check);
    // a start without file checks, as systemd has it: the last word decides
    assert_eq!(generator_drop_ins(&root, &format!("{NORMAL} fsck.mode=force fsck.mode=skip")), []);
    assert_eq!(generator_drop_ins(&root, &format!("{NORMAL} fsck.mode=skip fsck.mode=auto")), check);
    assert_eq!(session(&root, "quiet systemd.volatile=overlay systemd.volatile=no"), Session::Main, "the last word decides");
    // an older version on systemd-boot
    assert_eq!(session(&root, OLDER), Session::Older);
    let older = generator_drop_ins(&root, OLDER);
    assert_eq!(older[..1], check);
    assert_eq!(older[1], ("boot.mount.d/50-labyrinth-read-only.conf".to_string(), read_only_drop_in("umask=0077,ro")));
    // systemd's two services that cannot work there: one is left out, the other's failure on the overlay is none
    let lines = |unit: &str| -> Vec<&str> {
        let text = older.iter().find(|(file, _)| *file == format!("{unit}.d/50-labyrinth-older-version.conf")).unwrap().1.as_str();
        text.lines().filter(|l| !l.starts_with('#')).collect()
    };
    assert_eq!(lines("systemd-boot-random-seed.service"), ["[Unit]", "ConditionKernelCommandLine=!systemd.volatile"]);
    assert_eq!(lines("systemd-remount-fs.service"), ["[Service]", "SuccessExitStatus=1"]);
    assert_eq!(older.len(), 4);
    assert_eq!(generator_main(&["labyrinth-boot-generator".to_string()]), 2, "not started by systemd: no output folder");
}

#[test]
fn a_start_goes_on_without_a_partition_that_it_starts_from() {
    let units = |fstab: &str| boot::needed(fstab).into_iter().map(|dir| escaped(dir) + ".mount").collect::<Vec<_>>();
    let all = "UUID=1 / btrfs subvol=@ 0 1\nUUID=2 /boot/ vfat umask=0077 0 2\nUUID=3 /efi vfat defaults 0 2\nUUID=4 /boot/efi vfat\n\
               UUID=1 /home btrfs subvol=@home 0 0\nUUID=5 /boot/other vfat defaults 0 2\n";
    assert_eq!(units(all), ["boot.mount", "efi.mount", "boot-efi.mount"]);
    // what is not required, or is mounted by something else, stays as it is
    for option in ["noauto", "nofail", "x-systemd.automount", "_netdev", "x-systemd.wanted-by=a.target", "x-systemd.required-by=a.target"] {
        assert_eq!(units(&format!("UUID=2 /boot vfat umask=0077,{option} 0 2\n")), Vec::<String>::new(), "{option}");
    }
    let t = TempDir::new();
    let (normal, early) = (t.p("normal"), t.p("early"));
    go_on_without(&["/boot", "/efi"], &normal, &early).unwrap();
    let to = |path: String| fs::read_link(path).ok().map(|to| to.to_str().unwrap().to_string());
    assert_eq!(to(format!("{normal}/local-fs.target.wants/boot.mount")).as_deref(), Some("../boot.mount"));
    assert_eq!(to(format!("{early}/local-fs.target.requires/boot.mount")).as_deref(), Some("/dev/null"));
    assert_eq!(to(format!("{early}/local-fs.target.requires/efi.mount")).as_deref(), Some("/dev/null"));
    // the one try at Secure Boot's keys waits for a start with both
    let enroll = fs::read_to_string(format!("{normal}/yggdrasil-secure-boot-enroll.service.d/50-labyrinth-mounted.conf")).unwrap();
    assert!(enroll.ends_with("[Unit]\nConditionPathIsMountPoint=/boot\nConditionPathIsMountPoint=/efi\n"), "{enroll}");
    let none = t.p("none");
    go_on_without(&[], &none, &none).unwrap();
    assert!(!std::path::Path::new(&none).exists());
    // when the first link cannot be made, the second one is not made either: a mount that nothing asks for would be missing at every start
    let (file, other) = (t.p("file"), t.p("other"));
    fs::write(&file, "").unwrap();
    assert!(go_on_without(&["/boot"], &file, &other).is_err());
    assert!(!std::path::Path::new(&other).exists());
}

#[test]
fn no_kernel_is_updated_while_boot_is_not_mounted() {
    let t = TempDir::new();
    let root = t.p("root");
    // no fstab at all, one without /boot (GRUB, a container, an install into another folder)
    assert_eq!(mounted(&root, true), (None, 0));
    put(&root, "/etc/fstab", b"UUID=1 / btrfs subvol=@ 0 0\nUUID=2 /boot/efi vfat umask=0077 0 2\n");
    assert_eq!(mounted(&root, true), (None, 0));
    put(&root, "/etc/fstab", b"UUID=1 / btrfs subvol=@ 0 0\nUUID=2 /boot vfat umask=0077 0 2\n");
    let (shell, stops) = mounted(&root, false);
    assert!(stops == crate::package_hold::STOP && shell.is_some_and(|s| s.contains("`mount /boot`") && s.contains("`exit`")));
    let (said, code) = mounted(&root, true);
    let said = said.unwrap();
    assert_eq!(code, crate::package_hold::STOP);
    assert!(said.starts_with("/boot isn't mounted, so nothing was changed") && said.contains("`run0 mount /boot`"), "{said}");
    assert!(!said.contains('\n'), "it is one line, which a program can show");
    // one that cannot be read is no fstab without /boot
    fs::remove_file(at(&root, "/etc/fstab")).unwrap();
    fs::create_dir(at(&root, "/etc/fstab")).unwrap();
    let (said, code) = mounted(&root, true);
    let said = said.unwrap();
    assert_eq!(code, crate::package_hold::STOP);
    assert!(said.contains("/etc/fstab can't be read (") && said.contains("nothing was changed") && !said.contains("mount /boot"), "{said}");
}

#[test]
fn the_file_check_of_a_start_is_asked_about_for_what_the_computer_starts_from() {
    let units =
        |fstab: &str| checks(fstab).iter().map(|u| u["systemd-fsck@".len()..u.len() - ".service".len()].to_string()).collect::<Vec<_>>();
    let all = "UUID=1 / btrfs subvol=@ 0 1\nUUID=AB-CD /boot vfat umask=0077 0 2\nPARTUUID=0A-1b /efi/ vfat umask=0077 0 2\n\
               /dev/nvme0n1p1 /boot/efi vfat umask=0077 0 2\nUUID=EF-01 /mnt/stick vfat defaults 0 2\n";
    assert_eq!(units(all), ["dev-disk-by\\x2duuid-AB\\x2dCD", "dev-disk-by\\x2dpartuuid-0a\\x2d1b", "dev-nvme0n1p1"]);
    // the other two names under which systemd checks a FAT, and a value in quotes, as blkid prints it
    let other = "UUID=\"AB-CD\" /boot auto umask=0077 0 2\nLABEL='A B' /efi msdos umask=0077 0 2\n".replace("A B", "A\\040B");
    assert_eq!(units(&other), ["dev-disk-by\\x2duuid-AB\\x2dCD", "dev-disk-by\\x2dlabel-A\\x5cx20B"]);
    // without a check at a start, on another file system, and what no device can be made of
    assert!(
        units("UUID=1 /boot vfat umask=0077 0 0\nUUID=1 /boot vfat\nUUID=1 /boot ext4 defaults 0 2\nnone /boot vfat x 0 2\n").is_empty()
    );
    // as systemd-escape --path writes them
    assert_eq!(escaped("/dev/disk/by-label/My\\x20disk"), "dev-disk-by\\x2dlabel-My\\x5cx20disk");
    assert_eq!((escaped("/.a//b.c/"), escaped("/dev/\u{e9}:_")), ("\\x2ea-b.c".into(), "dev-\\xc3\\xa9:_".into()));
    // what is no file system at all is left to the check itself
    assert_eq!(look("/dev/null"), 0);
}

#[test]
fn only_a_file_check_without_an_end_is_left_out_at_a_start() {
    let t = TempDir::new();
    let (keeper, asked) = (t.p("keeper"), t.p("asked"));
    // systemd's own reading of the line: $$ is one $, and the words in quotes are one
    let line = LOOK_FIRST.lines().find_map(|l| l.strip_prefix("ExecCondition=/bin/sh -c '")).unwrap();
    let (words, rest) = line.split_once("' ").unwrap();
    assert_eq!(rest, "sh %f");
    let line = words.replace("$$", "$").replace("/usr/bin/labyrinth-boot-keeper", &keeper);
    let ends =
        || std::process::Command::new("/bin/sh").args(["-c", &line, "sh", "/dev/a b"]).stderr(Stdio::null()).status().unwrap().code();
    assert_eq!(ends(), Some(0), "no keeper");
    fs::write(&keeper, "").unwrap();
    assert_eq!(ends(), Some(0), "one that cannot be run");
    // a usage error, a panic, a signal, and what systemd takes for a fault of the unit
    for (does, left_out) in [("exit 1", 1), ("exit 0", 0), ("exit 2", 0), ("exit 101", 0), ("exit 255", 0), ("kill -9 $$", 0)] {
        script(&keeper, &format!("echo \"$1|$2|$#\" > '{asked}'\n{does}"));
        assert_eq!(ends(), Some(left_out), "{does}");
        assert_eq!(fs::read_to_string(&asked).unwrap(), "look|/dev/a b|2\n");
    }
}

#[test]
fn the_boot_files_are_read_only_from_an_older_version() {
    let fstab = "# /etc/fstab\nUUID=1 / btrfs rw,subvol=@ 0 0\nUUID=AB-CD /boot vfat rw,umask=0077 0 2\nUUID=EF-01 /efi/ vfat umask=0077\n\
                 UUID=1 /home btrfs subvol=@home 0 0\n/swap/swapfile none swap defaults,pri=1 0 0\n";
    assert_eq!(
        read_only_mounts(fstab),
        [("boot.mount".to_string(), "umask=0077,ro".to_string()), ("efi.mount".into(), "umask=0077,ro".into())]
    );
    assert_eq!(read_only_mounts("LABEL=EFI /boot vfat\n"), [("boot.mount".to_string(), "defaults,ro".to_string())]);
    let grub = read_only_mounts("LABEL=EFI /boot/efi vfat umask=0077\n");
    assert_eq!(grub, [("boot-efi.mount".to_string(), "umask=0077,ro".to_string())], "the EFI partition where GRUB starts the system");
    assert_eq!(
        read_only_drop_in("umask=0077,ro"),
        format!("{}[Mount]\nOptions=umask=0077,ro\n", &read_only_drop_in("x")[..read_only_drop_in("x").find("[Mount]").unwrap()])
    );
    assert_eq!(boot::unoctal("/my\\040swap\\101\\9"), "/my swapA\\9");
}

/// An older version's session started with LINE, at T/root: the firmware holds VARS (efivarfs' names and the variables' text).
fn older_session(t: &TempDir, line: &str, vars: &[(&str, &str)]) -> String {
    let root = t.p("root");
    put(&root, "/etc/kernel/cmdline", LINE.as_bytes());
    put(&root, "/proc/cmdline", line.as_bytes());
    put(&root, "/usr/lib/os-release", b"ID=labyrinth\nVERSION_ID=1.1.0\n");
    for (name, text) in vars {
        put(&root, &format!("/sys/firmware/efi/efivars/{name}"), &efi_variable(text));
    }
    root
}

/// What the guard does at ROOT, in order: its look (which finds FOUND), its words with their seconds on the screen, and its
/// programs, of which those that start with one of FAILS fail.
fn guarded(root: &str, found: Found, fails: &[&str]) -> Vec<String> {
    let log = RefCell::new(vec![]);
    let look = |device: &str, system: &str| {
        log.borrow_mut().push(format!("look: {device} /{system}"));
        found.clone()
    };
    let mut run = |argv: &[&str]| {
        log.borrow_mut().push(argv.join(" "));
        fails.iter().any(|f| argv.join(" ").starts_with(f)) as i32
    };
    let mut show = |words: &str, time: Duration| {
        let time = if time == Duration::MAX { "for good".to_string() } else { format!("{} s", time.as_secs()) };
        log.borrow_mut().push(format!("{time}: {words}"));
    };
    Guard { root: root.to_string(), patience: Duration::ZERO, look: &look, run: &mut run, show: &mut show }.guard();
    log.into_inner()
}

const LOOK: &str = "look: /dev/disk/by-uuid/1 /@";
const REBOOT: &str = "systemctl --no-block reboot";
const AGENT: &str = "systemctl --no-block start systemd-ask-password-console.path";
const ONE_SHOT: &str = "bootctl set-oneshot labyrinth-*.efi";
const DEFAULT: &str = "LoaderEntryDefault-4a67b082-0a4c-41cf-b6c7-440b29bb8c4f";
const NOTE: &str = "HibernateLocation-8cf2644b-4b0b-428f-9387-6d876050dc67";
const CHOOSE: &str = "choose your normal system in the boot menu, not an entry that begins with \"Older version\"";

fn image() -> Found {
    Found::Image("the swap file /swap/swapfile".into(), Place::File("/x".into()))
}

#[test]
fn the_guard_does_nothing_outside_an_older_version() {
    let t = TempDir::new();
    let root = older_session(&t, NORMAL, &[]);
    assert_eq!(guarded(&root, image(), &[]), Vec::<String>::new(), "a normal start");
    put(&root, "/proc/cmdline", OLDER.as_bytes());
    assert_eq!(guarded(&root, image(), &[]).len(), 3, "an older version");
    // the system itself, set up by hand to forget what is written: also with an image or a note, which its own start did not take
    // up, so that a restart would go on for ever
    for line in ["root=UUID=1 systemd.volatile=overlay", "root=UUID=1 rootflags=subvol=@ systemd.volatile=overlay"] {
        let t = TempDir::new();
        let root = older_session(&t, line, &[(NOTE, &note("labyrinth"))]);
        for found in [image(), Found::Unknown("x".into())] {
            assert_eq!(guarded(&root, found, &[]), Vec::<String>::new(), "{line}");
        }
    }
}

#[test]
fn an_image_restarts_the_computer_once_its_words_were_read() {
    let t = TempDir::new();
    assert_eq!(
        guarded(&older_session(&t, OLDER, &[]), image(), &[]),
        [
            LOOK,
            "10 s: Your normal system is hibernated: the swap file /swap/swapfile has an image of everything that was open. Starting that \
             system again instead of the restore point, so that nothing is lost. To start a restore point, shut down your computer \
             normally first.",
            REBOOT,
        ]
    );
}

/// LAB-133: GRUB's default is the system itself, but GRUB can be set to start what was started last, and where it has that written down
/// cannot be seen from a snapshot.
#[test]
fn an_image_restarts_the_computer_on_grub_too() {
    let t = TempDir::new();
    let root = older_session(&t, OLDER, &[(DEFAULT, "auto-windows")]);
    fs::remove_file(at(&root, "/etc/kernel/cmdline")).unwrap();
    assert_eq!(
        guarded(&root, image(), &[]),
        [
            LOOK,
            "10 s: Your normal system is hibernated: the swap file /swap/swapfile has an image of everything that was open. Starting that \
             system again instead of the restore point, so that nothing is lost. To start a restore point, shut down your computer \
             normally first. If something else starts, restart your computer and choose your normal system in the boot menu, not one of \
             its snapshots.",
            REBOOT,
        ]
    );
    put(&root, "/proc/cmdline", NORMAL.as_bytes());
    assert_eq!(guarded(&root, image(), &[]), Vec::<String>::new(), "a normal start");
}

#[test]
fn nothing_found_starts_nothing_and_says_nothing() {
    let t = TempDir::new();
    // also when the older version is the menu's default
    let root = older_session(&t, OLDER, &[(DEFAULT, "snapshot-7-linux-cachyos.conf")]);
    assert_eq!(guarded(&root, Found::Nothing, &[]), [LOOK]);
}

#[test]
fn a_swap_that_cannot_be_checked_lets_the_older_version_go_on_and_says_what_to_do() {
    let t = TempDir::new();
    let done = guarded(&older_session(&t, OLDER, &[]), Found::Unknown("the swap partition UUID=9 is encrypted".into()), &[]);
    assert_eq!(
        done,
        [
            LOOK.to_string(),
            format!(
                "20 s: Couldn't check whether your computer was hibernated: the swap partition UUID=9 is encrypted. The restore point \
                 starts anyway. If you hibernated your computer and haven't shut it down since, turn it off now and start it again \
                 ({CHOOSE}): using the restore point could damage your files."
            ),
            // a password that the boot screen was asking for is asked for again on the console
            AGENT.to_string(),
        ]
    );
    // a line that does not say where the system is: said too, never passed over
    for line in [
        "rootflags=subvol=@/.snapshots/7/snapshot systemd.volatile=overlay",
        "root=gpt-auto rootflags=subvol=@/.snapshots/7/snapshot systemd.volatile=overlay",
    ] {
        let done = guarded(&older_session(&t, line, &[]), image(), &[]);
        assert!(
            done[0].starts_with("20 s: Couldn't check whether your computer was hibernated")
                && done[0].contains(
                    "doesn't name the disk \
                                                                                                                  of the root"
                ),
            "{line}: {done:?}"
        );
        assert_eq!(done[1..], [AGENT], "{line}");
    }
}

#[test]
fn the_guard_looks_at_the_system_the_snapshot_belongs_to() {
    let t = TempDir::new();
    for (root, system) in [("@", "@"), ("/@", "@"), ("root", "root"), ("/systems/one", "systems/one"), ("", "")] {
        let line = format!("root=/dev/mapper/labyrinth-root rootflags=subvol={root}/.snapshots/7/snapshot systemd.volatile=overlay");
        let done = guarded(&older_session(&t, &line, &[]), Found::Nothing, &[]);
        assert_eq!(done, [format!("look: /dev/mapper/labyrinth-root /{system}")], "{line}");
    }
}

/// systemd's note of a hibernation into the swap file at page 3 of the disk UUID=ab, by a system with this ID.
fn note(id: &str) -> String {
    format!("{{\"uuid\":\"ab\",\"offset\":3,\"osReleaseId\":\"{id}\"}}")
}

/// A disk whose fourth page ends with SIGNATURE.
fn disk(signature: &[u8; 10]) -> Vec<u8> {
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) as usize };
    let mut d = vec![0; page * 4];
    d[page * 4 - 10..].copy_from_slice(signature);
    d
}

#[test]
fn systemd_s_note_in_the_firmware_decides_first() {
    let t = TempDir::new();
    let ours = note("labyrinth");
    let root = older_session(&t, OLDER, &[(NOTE, &ours)]);
    let unknown = || Found::Unknown("x".into());
    // the disk it names is not there: no look, the normal start is the one that can tell
    let done = guarded(&root, Found::Nothing, &[]);
    assert_eq!(done.len(), 2, "{done:?}");
    assert!(
        done[0].starts_with(
            "10 s: Your normal system was hibernated, according to a note from systemd in the firmware, but the disk with its swap \
             (UUID=ab) isn't there (if it's gone for good, start your computer once from the USB stick: after that, you can start restore \
             points again). Starting that system again instead of the restore point"
        ),
        "{done:?}"
    );
    assert_eq!(done[1], REBOOT);
    // an image there, whatever the fstab names
    put(&root, "/dev/disk/by-uuid/ab", &disk(b"S1SUSPEND\0"));
    let done = guarded(&root, Found::Nothing, &[]);
    assert!(
        done.len() == 2
            && done[0].starts_with(
                "10 s: Your normal system is hibernated: its swap has an image of everything that was \
                                                    open. "
            ),
        "{done:?}"
    );
    assert_eq!(done[1], REBOOT);
    // something else there: it cannot be read, so not "no image"
    put(&root, "/dev/disk/by-uuid/ab", &disk(b"something."));
    let done = guarded(&root, Found::Nothing, &[]);
    assert!(done[0].contains("but its swap (UUID=ab, page 3) doesn't start as a swap area does. ") && done[1] == REBOOT, "{done:?}");
    // no image there any more: what the fstab names decides
    put(&root, "/dev/disk/by-uuid/ab", &disk(b"SWAPSPACE2"));
    assert_eq!(guarded(&root, Found::Nothing, &[]), [LOOK]);
    let done = guarded(&root, image(), &[]);
    assert_eq!((done.len(), done[0].as_str(), done[2].as_str()), (3, LOOK, REBOOT));
    assert_eq!(guarded(&root, unknown(), &[]).len(), 3, "the look, the words and the password's agent");
    // another system's note
    let root = older_session(&t, OLDER, &[(NOTE, &note("arch"))]);
    put(&root, "/dev/disk/by-uuid/ab", &disk(b"S1SUSPEND\0"));
    assert_eq!(guarded(&root, Found::Nothing, &[]), [LOOK]);
}

#[test]
fn an_older_version_as_the_menu_s_default_is_passed_over_for_the_next_start() {
    let t = TempDir::new();
    let root = older_session(&t, OLDER, &[(DEFAULT, "snapshot-7-linux-cachyos.conf")]);
    let done = guarded(&root, image(), &[]);
    assert_eq!((done.len(), done[1].as_str(), done[3].as_str()), (4, ONE_SHOT, REBOOT), "{done:?}");
    assert!(!done[2].contains("in the boot menu"), "nothing for a person to do: {done:?}");
    // another system on the computer as the default: the words say that this one starts
    let done = guarded(&older_session(&TempDir::new(), OLDER, &[(DEFAULT, "auto-windows")]), image(), &[]);
    assert_eq!((done.len(), done[1].as_str()), (4, ONE_SHOT), "{done:?}");
    // it cannot be passed over (bootctl fails, or the system's ID cannot be read): the words say what to choose
    let told = format!(" If something else starts, restart your computer and {CHOOSE}.");
    let done = guarded(&root, image(), &["bootctl"]);
    assert!(done.len() == 4 && done[2].ends_with(&told) && done[3] == REBOOT, "{done:?}");
    put(&root, "/usr/lib/os-release", b"NAME=x\n");
    let done = guarded(&root, image(), &[]);
    assert!(done.len() == 3 && done[1].ends_with(&told) && done[2] == REBOOT, "{done:?}");
}

#[test]
fn a_restart_that_fails_is_tried_at_once_and_then_the_older_version_never_goes_on() {
    let t = TempDir::new();
    let root = older_session(&t, OLDER, &[]);
    let done = guarded(&root, image(), &[REBOOT]);
    assert_eq!(done[2..], [REBOOT, "systemctl --force --force reboot"]);
    let done = guarded(&root, image(), &["systemctl"]);
    let told = format!("for good: Couldn't restart your computer. Turn it off now and start it again ({CHOOSE}).");
    assert_eq!(done[2..], [REBOOT, "systemctl --force --force reboot", told.as_str()]);
}

#[test]
fn the_words_are_broken_into_lines_between_words() {
    assert_eq!(lines("one two  three\nfour", 8), "one two\nthree\nfour");
    assert_eq!(lines("one two", 7), "one two");
    assert_eq!(lines("a-word-longer-than-a-line b", 8), "a-word-longer-than-a-line\nb");
    assert_eq!(lines("", 8), "");
}

#[test]
fn the_device_of_the_root() {
    assert_eq!(root_device("root=/dev/mapper/labyrinth-root rw").as_deref(), Some("/dev/mapper/labyrinth-root"));
    assert_eq!(root_device("root=PARTUUID=AB-1 root=UUID=2").as_deref(), Some("/dev/disk/by-uuid/2"));
    assert_eq!(root_device("root=PARTUUID=AB-1").as_deref(), Some("/dev/disk/by-partuuid/ab-1"));
    assert_eq!(root_device("root=UUID=../x"), None);
    assert_eq!(root_device("rw"), None);
}

/// Whether a restart could start something else than the system itself, with the firmware holding VARS (name, value).
fn else_with(vars: &[(&str, &str)]) -> bool {
    let t = TempDir::new();
    for (name, text) in vars {
        put(&t.p(""), &format!("{LOADER_VARIABLES}/{name}-{LOADER_VENDOR}"), &efi_variable(text));
    }
    starts_something_else("labyrinth", &CHOSEN.into_iter().filter_map(|name| chosen(&t.p(""), name)).collect::<Vec<_>>())
}

#[test]
fn a_restart_starts_the_system_itself() {
    assert_eq!(efi_string(&efi_variable("labyrinth-linux-cachyos.efi")).as_deref(), Some("labyrinth-linux-cachyos.efi"));
    assert_eq!(efi_string(&[6, 0]), None, "cut short");
    for name in ["LoaderEntryDefault", "LoaderEntryPreferred", "LoaderEntryLastBooted"] {
        // the system's own images, whichever kernel's (the one that was hibernated has to take the image up)
        for ours in ["labyrinth-linux-cachyos.efi", "Labyrinth-Linux-CachyOS-LTS.efi"] {
            assert!(!else_with(&[(name, ours)]), "{name} {ours}");
        }
        // an older version's entry, made the default with the menu's d key; the entry started last; a pattern; another system
        for other in ["snapshot-12-linux-cachyos.conf", "@saved", "snapshot-*", "*", "auto-windows", "labyrinthos-x.efi", "labyrinth.conf"]
        {
            assert!(else_with(&[(name, other)]), "{name} {other}");
        }
    }
    assert!(!else_with(&[]), "no default set in the firmware: loader.conf's");
    // loader.conf's `default @saved`: systemd-boot keeps the entry started last, and starts it before any other default
    assert!(else_with(&[
        ("LoaderEntryDefault", "labyrinth-linux-cachyos.efi"),
        ("LoaderEntryLastBooted", "snapshot-12-linux-cachyos.conf")
    ]));
}

#[test]
fn a_rollback_waiting_for_the_restart_holds_every_package_transaction() {
    let t = TempDir::new();
    let mark = t.p("labyrinth-rollback-pending");
    assert_eq!(held(&mark), (None, 0), "nothing waits: pacman goes on");
    fs::write(&mark, "the rollback to snapshot 7 on /dev/nvme0n1p2 at 2026-12-17 10:15:00\n").unwrap();
    let (said, code) = held(&mark);
    assert_eq!(code, crate::package_hold::STOP, "the hook stops the transaction");
    assert_eq!(
        said.unwrap(),
        "restart first: the rollback to snapshot 7 on /dev/nvme0n1p2 at 2026-12-17 10:15:00 is waiting for a restart. Until then, this \
         system and the next one share /boot, and an update here would replace the next system's kernel and startup images with this \
         system's"
    );
}

/// LAB-274: what an older version changes is gone at the restart, but not a package database that is mounted from elsewhere.
#[test]
fn an_older_version_leaves_a_package_database_alone_that_would_keep_the_change() {
    let t = TempDir::new();
    fs::create_dir_all(t.p("etc")).unwrap();
    let hold = |line: &str, thrown_away: bool| {
        fs::write(t.p("etc/fstab"), format!("UUID=r / btrfs subvol=/@ 0 0\nUUID=r /var/log btrfs subvol=/@log 0 0\n{line}\n")).unwrap();
        database_stays(&t.p(""), thrown_away)
    };
    for (line, dir) in [("UUID=v /var ext4 defaults 0 2", "/var"), ("UUID=r /var/lib/pacman btrfs subvol=/@pacman 0 0", "/var/lib/pacman")]
    {
        let (said, code) = hold(line, true);
        assert_eq!(code, crate::package_hold::STOP, "{line}");
        assert!(said.as_ref().unwrap().contains(&format!("but {dir} is mounted from elsewhere")), "{said:?}");
        assert_eq!(hold(line, false), (None, 0), "the system itself: {line}");
        for mark in ["run/systemd/container", "run/.containerenv", ".dockerenv"] {
            let mark = t.p(mark);
            fs::create_dir_all(std::path::Path::new(&mark).parent().unwrap()).unwrap();
            fs::write(&mark, "").unwrap();
            assert_eq!(hold(line, true), (None, 0), "{mark}: {line}");
            fs::remove_file(&mark).unwrap();
        }
    }
    assert_eq!(hold("UUID=h /home ext4 defaults 0 2", true), (None, 0), "the database goes with the restart as well");
    fs::remove_file(t.p("etc/fstab")).unwrap();
    fs::create_dir_all(t.p("var/lib")).unwrap();
    assert_eq!(database_stays(&t.p(""), true), (None, 0), "the live medium");
    // (mounted by a unit: nothing in fstab, but on another device)
    std::os::unix::fs::symlink("/proc", t.p("var/lib/pacman")).unwrap();
    assert!(database_stays(&t.p(""), true).0.unwrap().contains("but /var/lib/pacman is mounted from elsewhere"));
}

/// Snapshot N deleted as snapper 0.13.2 deletes the highest-numbered one with UNIQUE_NUMBERS (Snapshot.cc:846-880): its
/// subvolume goes, then its info.xml, and its folder stays.
fn delete_keeping_the_folder(root: &str, n: u64) {
    let dir = at(root, &format!("/.snapshots/{n}"));
    fs::remove_dir_all(format!("{dir}/snapshot")).unwrap();
    fs::remove_file(format!("{dir}/info.xml")).unwrap();
}

#[test]
fn the_newest_pair_deleted_takes_its_entries_although_its_folders_stay() {
    let t = TempDir::new();
    let root = system(
        &t,
        &[(1, "single", boot::FRESH_INSTALL), (3, "pre", "pacman -Syu"), (4, "post", ""), (5, "pre", "pacman -S x"), (6, "post", "")],
    );
    keeper(&root, None, &plenty, &none).sync();
    assert!(entries(&root).contains(&"snapshots/5-linux-cachyos.efi".to_string()));
    // `snapper -c root delete 6 5`: 6 is the highest, then 5 is, so both folders stay, emptied, and /.snapshots itself (what
    // the path unit watches) has the same entries as before
    let before = names(&at(&root, "/.snapshots"));
    delete_keeping_the_folder(&root, 6);
    delete_keeping_the_folder(&root, 5);
    assert_eq!(names(&at(&root, "/.snapshots")), before);
    let mut k = keeper(&root, None, &plenty, &none);
    k.sync();
    let now = entries(&root);
    assert!(!now.iter().any(|f| f.contains("-5-") || f.contains("/5-")), "{now:?}");
    assert!(k.said.contains(&"removed the entry snapshot-5-linux-cachyos.conf".to_string()), "{:?}", k.said);
    // the fresh-install snapshot fills in beside 3
    for n in [1, 3] {
        assert!(now.contains(&format!("loader/entries/snapshot-{n}-linux-cachyos.conf")), "{now:?}");
    }
}

#[test]
fn a_snapshot_folder_is_young_by_when_it_was_made() {
    let t = TempDir::new();
    let dir = t.p("snapshots");
    let folder = format!("{dir}/6");
    fs::create_dir_all(&folder).unwrap();
    let Ok(made) = fs::metadata(&folder).unwrap().created() else {
        return eprintln!("skipped: this file system keeps no birth time");
    };
    // snapper is making snapshot 6: its folder, empty for now, a second old
    let s = &snapshots(&dir, made + Duration::from_secs(1))[0];
    assert!(!s.complete && s.young, "{s:?}");
    // snapper deleted it, the newest snapshot, two minutes after it made it: the folder kept, emptied a second ago (its last
    // change). The keeper does not wait for it as for one being made
    fs::File::open(&folder).unwrap().set_modified(made + Duration::from_secs(119)).unwrap();
    let s = &snapshots(&dir, made + Duration::from_secs(120))[0];
    assert!(!s.complete && !s.young, "{s:?}");
}

/// What `plugin` does for snapper's call with ARGS when systemctl exits with CODE: its exit code and the commands it ran. The mark is
/// there before the first of them, and only when there is one.
fn plugin_calls(args: &[&str], code: i32) -> (i32, Vec<String>) {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let t = TempDir::new();
    let root = &t.p("root");
    put(root, "/run/other", b"");
    let mut ran = vec![];
    let exit = plugin(root, &args, &mut |argv| {
        assert!(sh::exists(&at(root, CHANGED)), "{args:?}: no mark before {argv:?}");
        ran.push(argv.join(" "));
        code
    });
    assert_eq!(sh::exists(&at(root, CHANGED)), !ran.is_empty(), "{args:?}");
    (exit, ran)
}

const START: &str = "systemctl start --no-block --no-ask-password labyrinth-boot-keeper.service";

#[test]
fn snapper_s_plugin_starts_the_keeper_once_a_snapshot_of_the_root_is_made_changed_or_deleted() {
    // snapper 0.13.2's calls after each change (PluginsImpl.cc): the action, the configuration's subvolume, its file system,
    // the snapshot's number
    for action in ["create-snapshot-post", "modify-snapshot-post", "delete-snapshot-post"] {
        assert_eq!(plugin_calls(&[action, "/", "btrfs", "4"], 0), (0, vec![START.to_string()]), "{action}");
        // with more arguments, as a later snapper may give
        assert_eq!(plugin_calls(&[action, "/", "btrfs", "4", "x"], 0), (0, vec![START.to_string()]), "{action}");
    }
}

#[test]
fn snapper_s_plugin_starts_nothing_for_its_other_calls_and_never_fails_snapper() {
    for args in [
        // before a change, and the deprecated names snapper runs at the same moments as the -post ones
        &["create-snapshot-pre", "/", "btrfs", "5"][..],
        &["create-snapshot", "/", "btrfs", "5"],
        &["modify-snapshot-pre", "/", "btrfs", "5"],
        &["modify-snapshot", "/", "btrfs", "5"],
        &["delete-snapshot-pre", "/", "btrfs", "5"],
        &["delete-snapshot", "/", "btrfs", "5"],
        // what changes no entry of the menu
        &["set-read-only-pre", "/", "btrfs", "5"],
        &["set-read-only-post", "/", "btrfs", "5"],
        &["set-default-snapshot-post", "/", "btrfs", "5"],
        &["rollback-post", "/", "btrfs", "4", "5"],
        &["create-config-post", "/", "btrfs"],
        &["delete-config-pre", "/", "btrfs"],
        // another configuration's snapshot, or a root that is not btrfs
        &["delete-snapshot-post", "/home", "btrfs", "5"],
        &["delete-snapshot-post", "/", "ext4", "5"],
        &["delete-snapshot-post", "/", "lvm(xfs)", "5"],
        // too few arguments, or none
        &["delete-snapshot-post", "/"],
        &[],
    ] {
        assert_eq!(plugin_calls(args, 0), (0, vec![]), "{args:?}");
    }
    // systemctl failing (no systemd to ask, a missing unit) or missing never makes snapper's command fail
    for code in [1, 5, 127] {
        assert_eq!(plugin_calls(&["delete-snapshot-post", "/", "btrfs", "4"], code), (0, vec![START.to_string()]), "{code}");
    }
}

#[test]
fn the_program_is_snapper_s_plugin_by_the_name_of_its_link() {
    // snapper runs the programs in this folder whose names start with a digit (SnapperDefines.h, PluginsImpl.cc)
    let name = PLUGIN.strip_prefix("/usr/lib/snapper/plugins/").unwrap();
    assert!(name.starts_with(|c: char| c.is_ascii_digit()) && !name.contains('/'), "{name}");
    assert!(as_plugin(PLUGIN) && as_plugin(name));
    assert!(!as_plugin("/usr/bin/labyrinth-boot-keeper") && !as_plugin("labyrinth-boot-keeper"));
    // only calls that start nothing: the others would ask this computer's systemd
    let call = |arg0: &str, rest: &[&str]| main(&[arg0].iter().chain(rest).map(|a| a.to_string()).collect::<Vec<_>>());
    assert_eq!(call(PLUGIN, &["delete-snapshot-pre", "/", "btrfs", "4"]), 0);
    assert_eq!(call(PLUGIN, &[]), 0, "a call snapper may make is never a usage error");
    assert_eq!(call("/usr/bin/labyrinth-boot-keeper", &["delete-snapshot-pre", "/", "btrfs", "4"]), 2, "by its own name: usage");
}

#[test]
fn an_older_version_is_judged_by_its_own_modules_and_file_system() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu")]);
    put(&root, "/.snapshots/3/snapshot/etc/fstab", b"UUID=1 / xfs rw 0 1\n");
    put(&root, "/.snapshots/3/snapshot/usr/lib/modules/6.18.3-1-cachyos/modules.dep", b"kernel/xfs.ko.zst:\n");
    let mut k = keeper(&root, None, &plenty, &none);
    k.sync();
    let why = "restore point 3 (linux-cachyos) gets no entry in the boot menu: its startup image lacks the modules of 6.18.3-1-cachyos, \
               the module xfs";
    assert!(k.said.iter().any(|l| l == why), "{:?}", k.said);
}

#[test]
fn an_older_version_that_does_not_start_gets_no_entry() {
    let t = TempDir::new();
    let root = system(&t, &[(3, "pre", "pacman -Syu")]);
    // its start-up image was cut short
    let image = format!("{}/initramfs-linux-cachyos.img", at(&root, &format!("/.snapshots/3/snapshot{}", boot::IMAGES)));
    let whole = fs::read(&image).unwrap();
    let end = whole.windows(7).position(|w| w == b"TRAILER").unwrap();
    fs::write(&image, &whole[..end]).unwrap();
    let mut k = keeper(&root, None, &plenty, &none);
    k.sync();
    let why = "restore point 3 (linux-cachyos) gets no entry in the boot menu: its startup image isn't complete, or can't be unpacked here";
    assert!(k.said.iter().any(|l| l == why), "{:?}", k.said);
    let made = || entries(&root).into_iter().filter(|f| f.contains("3-linux-cachyos.")).count();
    assert_eq!((made(), sh::exists(&at(&root, "/boot/snapshots/3-linux-cachyos-lts.efi"))), (0, true));
    fs::write(&image, whole).unwrap();
    keeper(&root, None, &plenty, &none).sync();
    assert_eq!(made(), 2);
}
