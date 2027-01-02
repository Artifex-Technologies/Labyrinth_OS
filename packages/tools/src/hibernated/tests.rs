use super::*;
use crate::crypttab::Table;
use crate::hibernation::Place;
use crate::testutil::TempDir;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::time::Instant;

fn image() -> Found {
    Found::Image("the swap file /swap/swapfile".into(), Place::File("/x".into()))
}

fn closed() -> Found {
    Found::Unknown("the swap is encrypted".into())
}

/// A system with ID and FOUND, whose fstab has these lines beside its root.
fn system(id: &str, found: Found, fstab: &str) -> System {
    System { id: Some(id.into()), fstab: format!("UUID=root / btrfs subvol=/@ 0 0\n{fstab}"), crypttab: Table::default(), found }
}

fn ours(found: Found) -> System {
    system("labyrinth", found, "")
}

/// A made-up computer. Its disks: a, inside, with partitions 1 to 4, and b and c, inside too; u and w can be unplugged. The UUID of
/// /dev/a1 is a1, unless `uuids` has another one. The label is the same everywhere, as the installer has it for every system.
#[derive(Default)]
struct Computer {
    kinds: BTreeMap<&'static str, &'static str>,
    systems: BTreeMap<&'static str, Seen>,
    mounted: BTreeMap<&'static str, Mounted>,
    open: Vec<&'static str>,
    /// what encrypted disks hold
    inner: Vec<&'static str>,
    /// and the encrypted partitions that some of that is on
    under: BTreeMap<&'static str, &'static str>,
    uuids: BTreeMap<&'static str, &'static str>,
    /// the other disks that a device is on
    also_on: Vec<(&'static str, &'static str)>,
    unlisted: bool,
    /// the devices that were looked at
    seen: RefCell<Vec<String>>,
    /// those that were waited for, each time that one was looked at
    waited: RefCell<Vec<Vec<String>>>,
}

impl Computer {
    fn new(parts: &[(&'static str, &'static str, Option<System>)]) -> Computer {
        let mut c = Computer::default();
        for (device, kind, system) in parts {
            c.kinds.insert(device, kind);
            c.systems.insert(device, Ok(system.clone()));
        }
        c
    }

    fn ask(&self, device: &str) -> Answer {
        self.seen.borrow_mut().clear();
        self.waited.replace(vec![vec![]]);
        let disk = |(device, kind): (&&'static str, &&'static str)| Disk {
            device: device.to_string(),
            kind: kind.to_string(),
            whole: device.trim_end_matches(|c: char| c.is_ascii_digit()).into(),
            hotplug: device.starts_with("/dev/u") || device.starts_with("/dev/w"),
            open: self.open.contains(device),
            inner: self.inner.contains(device),
            under: self.under.get(device).copied().unwrap_or_default().into(),
            links: vec![
                format!("/dev/disk/by-uuid/{}", self.uuids.get(device).copied().unwrap_or(&device[5..])),
                "/dev/disk/by-label/Labyrinth_OS".into(),
            ],
        };
        let mut disks: Vec<Disk> = self.kinds.iter().map(disk).collect();
        for (device, whole) in &self.also_on {
            let d = disks.iter().find(|d| d.device == *device).unwrap().clone();
            disks.push(Disk { whole: whole.to_string(), hotplug: whole.starts_with("/dev/u"), ..d });
        }
        answer(
            device,
            &Around {
                kind: &|d| self.kinds.get(d).copied().unwrap_or_default().into(),
                disks: &|| (!self.unlisted).then(|| disks.clone()),
                mounted: &|d| self.mounted.get(d).copied(),
                wait: &|d| self.waited.borrow_mut().last_mut().unwrap().push(d.into()),
                see: &|d, kind, named| {
                    assert_eq!(named("UUID=a1", None), if self.kinds.contains_key("/dev/a1") { vec!["/dev/a1"] } else { vec![] });
                    assert_eq!(self.kinds[d], kind);
                    // what a system calls /dev/mapper/NAME is on the partition in its own crypttab
                    let line = Table::of("x UUID=no-such-disk none");
                    assert_eq!(named("/dev/mapper/x", line.get("/dev/mapper/x")), Vec::<String>::new());
                    self.seen.borrow_mut().push(d.into());
                    self.waited.borrow_mut().push(vec![]);
                    self.systems[d].clone()
                },
                device: &|path| self.kinds.contains_key(path).then(|| path.into()),
                id: Some("running".into()),
            },
        )
    }

    fn seen(&self) -> Vec<String> {
        self.seen.borrow().clone()
    }
}

fn says(a: &Answer, what: &str) -> bool {
    matches!(a, Answer::Unknown(why) | Answer::Image(why) if why.contains(what))
}

#[test]
fn a_system_of_ours_waits_or_does_not_or_cannot_be_checked() {
    for kind in ["btrfs", "ext4", "xfs"] {
        let ask = |found| Computer::new(&[("/dev/a2", kind, Some(ours(found)))]).ask("/dev/a2");
        assert_eq!(ask(Found::Nothing), Answer::Nothing, "{kind}");
        let a = ask(image());
        assert!(
            matches!(a, Answer::Image(_))
                && says(
                    &a,
                    "hibernated: the swap file /swap/swapfile has an image of everything that was \
                                                           open"
                ),
            "{a:?}"
        );
        let a = ask(closed());
        assert!(
            matches!(a, Answer::Unknown(_)) && says(&a, "can't check whether the system on it is hibernated: the swap is encrypted"),
            "{a:?}"
        );
    }
    // the system this runs in, by another name than Labyrinth's, knows its own
    let own = Computer::new(&[("/dev/a2", "btrfs", Some(system("running", Found::Nothing, "")))]);
    assert_eq!(own.ask("/dev/a2"), Answer::Nothing);
}

#[test]
fn what_holds_no_system_of_ours_is_other() {
    let arch = |found| Computer::new(&[("/dev/a2", "ext4", Some(system("arch", found, "")))]).ask("/dev/a2");
    assert_eq!(arch(Found::Nothing), Answer::Other);
    // the damage is the same, whoever's system it is
    assert!(matches!(arch(closed()), Answer::Unknown(_)));
    assert!(matches!(arch(image()), Answer::Image(_)));
    let nameless = System::default();
    for system in [None, Some(nameless)] {
        assert_eq!(Computer::new(&[("/dev/a2", "btrfs", system)]).ask("/dev/a2"), Answer::Other);
    }
    // these are not mounted for the look at all
    for kind in ["ntfs", "vfat", "exfat", "BitLocker", "swap", "iso9660", "ext3"] {
        let c = Computer::new(&[("/dev/a2", kind, None)]);
        assert_eq!((c.ask("/dev/a2"), c.seen()), (Answer::Other, vec![]), "{kind}");
    }
}

#[test]
fn what_cannot_be_looked_at_is_never_none_or_other() {
    for (kind, what) in [("crypto_LUKS", "encrypted"), ("LVM2_member", "part of an LVM"), ("linux_raid_member", "part of a RAID")] {
        let mut c = Computer::new(&[("/dev/a2", kind, None)]);
        for open in [vec![], vec!["/dev/a2"]] {
            c.open = open;
            let a = c.ask("/dev/a2");
            assert!(matches!(a, Answer::Unknown(_)) && says(&a, &format!("it's {what}, so what's in it")), "{a:?}");
        }
    }
    let a = Computer::new(&[("/dev/a2", "", None)]).ask("/dev/a2");
    assert!(matches!(a, Answer::Unknown(_)), "{a:?}");
    let mut c = Computer::new(&[("/dev/a2", "btrfs", None)]);
    c.systems.insert("/dev/a2", Err(Blind::Disk("it could not be mounted".into())));
    assert_eq!(c.ask("/dev/a2"), Answer::Unknown("it could not be mounted".into()));
    let mut c = Computer::new(&[("/dev/a2", "vfat", None)]);
    c.unlisted = true;
    assert!(matches!(c.ask("/dev/a2"), Answer::Unknown(_)));
}

#[test]
fn one_that_is_mounted_already_is_not_mounted_again() {
    for how in [Mounted::Reading, Mounted::Writing] {
        let mut c = Computer::new(&[("/dev/a2", "btrfs", Some(ours(image())))]);
        c.mounted.insert("/dev/a2", how);
        let a = c.ask("/dev/a2");
        assert!(matches!(a, Answer::Unknown(_)) && says(&a, "mounted already"), "{a:?}");
        assert!(c.seen().is_empty());
    }
}

#[test]
fn a_copy_that_is_open_does_not_hide_the_disk_that_it_was_made_of() {
    // a whole disk was copied to another one, and somebody has the copy open
    let uses = system("labyrinth", image(), "UUID=EF-1 /boot/efi vfat umask=0077 0 2\n");
    for (kind, how) in [("btrfs", Mounted::Writing), ("btrfs", Mounted::Reading), ("ext4", Mounted::Writing)] {
        let copied = [("/dev/a3", "vfat", None), ("/dev/a2", kind, Some(uses.clone()))];
        let mut c = Computer::new(&[&copied[..], &[("/dev/u3", "vfat", None), ("/dev/u2", kind, Some(uses.clone()))]].concat());
        c.uuids = [("/dev/a3", "EF-1"), ("/dev/u3", "EF-1"), ("/dev/a2", "one"), ("/dev/u2", "one")].into();
        c.mounted.insert("/dev/u2", how);
        for device in ["/dev/a3", "/dev/a2"] {
            assert!(matches!(c.ask(device), Answer::Image(_)), "{kind} {how:?} {device}");
        }
    }
}

#[test]
fn every_disk_of_a_btrfs_has_answered_before_it_is_mounted() {
    let mut c = Computer::new(&[
        ("/dev/a2", "btrfs", Some(ours(Found::Nothing))),
        ("/dev/b1", "btrfs", None),
        ("/dev/b2", "ext4", None),
        ("/dev/c1", "btrfs", None),
    ]);
    c.uuids = [("/dev/a2", "one"), ("/dev/c1", "one"), ("/dev/b2", "one")].into();
    assert_eq!(c.ask("/dev/a2"), Answer::Nothing);
    assert_eq!(c.seen(), ["/dev/a2", "/dev/b1", "/dev/b2", "/dev/c1"]);
    let both = ["/dev/a2", "/dev/c1"].map(String::from).to_vec();
    assert_eq!(*c.waited.borrow(), [both.clone(), vec!["/dev/b1".to_string()], vec!["/dev/b2".into()], both, vec![]]);
}

#[test]
fn a_disk_that_a_hibernated_system_has_open_is_not_to_be_written_to() {
    let uses = |found| system("labyrinth", found, "UUID=b1 /home btrfs subvol=/@home 0 0\nUUID=a1 /boot vfat umask=0077 0 2\n");
    let computer = |found| {
        Computer::new(&[
            ("/dev/a1", "vfat", None),
            ("/dev/a2", "btrfs", Some(uses(found))),
            ("/dev/a3", "ext4", None),
            ("/dev/b1", "btrfs", None),
            ("/dev/u1", "vfat", None),
        ])
    };
    for (device, place) in [("/dev/b1", "/home"), ("/dev/a1", "/boot")] {
        let a = computer(image()).ask(device);
        assert!(matches!(a, Answer::Image(_)) && says(&a, &format!("the system on /dev/a2 is hibernated and uses it as {place}")), "{a:?}");
        let a = computer(closed()).ask(device);
        assert!(
            matches!(a, Answer::Unknown(_))
                && says(
                    &a,
                    &format!(
                        "can't check whether the system on /dev/a2, which mounts it as \
                                                                      {place}, is hibernated"
                    )
                ),
            "{a:?}"
        );
        assert_eq!(computer(Found::Nothing).ask(device), Answer::Other);
    }
    // its fstab does not name these
    for device in ["/dev/a3", "/dev/u1"] {
        assert_eq!(computer(image()).ask(device), Answer::Other, "{device}");
        assert_eq!(computer(closed()).ask(device), Answer::Other, "{device}");
    }
    // a second system of ours that is not hibernated, whose disk the hibernated one has open
    let mut c = computer(image());
    c.systems.insert("/dev/b1", Ok(Some(ours(Found::Nothing))));
    assert!(matches!(c.ask("/dev/b1"), Answer::Image(_)));
    assert!(matches!(c.ask("/dev/a2"), Answer::Image(_)));
    // whoever's system it is
    let arch = |found| {
        Computer::new(&[("/dev/b1", "ext4", None), ("/dev/a2", "ext4", Some(system("arch", found, "UUID=b1 /home ext4 defaults 0 2\n")))])
    };
    assert!(matches!(arch(image()).ask("/dev/b1"), Answer::Image(_)));
    assert!(matches!(arch(closed()).ask("/dev/b1"), Answer::Unknown(_)));
    // a swap area is not mounted: its line in fstab says nothing about the file system that is there now
    let swap = system("labyrinth", image(), "UUID=b1 none swap defaults 0 0\n");
    assert_eq!(Computer::new(&[("/dev/b1", "ext4", None), ("/dev/a2", "btrfs", Some(swap))]).ask("/dev/b1"), Answer::Other);
}

#[test]
fn an_image_counts_before_a_doubt() {
    let names = |found| system("labyrinth", found, "UUID=c1 /data ext4 defaults 0 2\n");
    let mut c = Computer::new(&[
        ("/dev/a2", "btrfs", Some(names(closed()))),
        ("/dev/b2", "btrfs", Some(names(image()))),
        ("/dev/c1", "ext4", None),
    ]);
    assert!(matches!(c.ask("/dev/c1"), Answer::Image(_)));
    // also before what keeps the disk itself from being read; one on another disk that cannot be read says nothing about it
    c.systems.insert("/dev/c1", Err(Blind::Disk("damaged".into())));
    assert!(matches!(c.ask("/dev/c1"), Answer::Image(_)));
    c.systems.insert("/dev/b2", Err(Blind::Disk("damaged".into())));
    assert_eq!(c.ask("/dev/c1"), Answer::Unknown("damaged".into()));
    c.systems.insert("/dev/a2", Err(Blind::Disk("damaged".into())));
    c.systems.insert("/dev/c1", Ok(None));
    assert_eq!(c.ask("/dev/c1"), Answer::Other);
    // an image of its own says it all: no other disk is woken for it, and what is closed beside it makes it no doubt
    let c = Computer::new(&[("/dev/a2", "btrfs", Some(ours(image()))), ("/dev/a3", "crypto_LUKS", None), ("/dev/b1", "ext4", None)]);
    assert!(matches!(c.ask("/dev/a2"), Answer::Image(_)));
    assert_eq!(c.seen(), ["/dev/a2"]);
}

#[test]
fn a_system_that_cannot_be_read_leaves_a_doubt_on_its_own_disk_only() {
    let mut c =
        Computer::new(&[("/dev/a1", "vfat", None), ("/dev/a2", "btrfs", None), ("/dev/a3", "ext4", None), ("/dev/c1", "vfat", None)]);
    c.systems.insert("/dev/a2", Err(Blind::Disk("damaged".into())));
    let doubt = |why| Answer::Unknown(format!("a hibernated system on /dev/a2 might be using it, but that can't be checked: {why}"));
    for device in ["/dev/a1", "/dev/a3"] {
        assert_eq!(c.ask(device), doubt("damaged"), "{device}");
    }
    assert_eq!((c.ask("/dev/c1"), c.seen()), (Answer::Other, vec!["/dev/a2".to_string(), "/dev/a3".into()]));
    // unless it is not the disk's fault: then nobody knows what is on it
    c.systems.insert("/dev/a2", Err(Blind::Here("no loop device".into())));
    for device in ["/dev/a1", "/dev/c1"] {
        assert_eq!(c.ask(device), doubt("no loop device"), "{device}");
    }
    // an image that is found counts before that
    c.systems.insert("/dev/a3", Ok(Some(system("labyrinth", image(), "UUID=a1 /boot vfat umask=0077 0 2\n"))));
    assert!(matches!(c.ask("/dev/a1"), Answer::Image(_)));
}

#[test]
fn a_btrfs_over_two_disks_that_is_named_by_one_of_them() {
    // mounted by either, it is written to on both
    let uses = |spec: &str| system("labyrinth", image(), &format!("{spec} /home btrfs defaults 0 0\n"));
    let mut c = Computer::new(&[
        ("/dev/a2", "btrfs", Some(uses("/dev/b1"))),
        ("/dev/b1", "btrfs", None),
        ("/dev/c1", "btrfs", None),
        ("/dev/c2", "btrfs", None),
    ]);
    c.uuids = [("/dev/b1", "home"), ("/dev/c1", "home")].into();
    for spec in ["/dev/b1", "/dev/c1", "UUID=home"] {
        c.systems.insert("/dev/a2", Ok(Some(uses(spec))));
        for device in ["/dev/b1", "/dev/c1"] {
            let a = c.ask(device);
            assert!(matches!(a, Answer::Image(_)) && says(&a, "uses it as /home"), "{spec}, {device}: {a:?}");
        }
        assert_eq!(c.ask("/dev/c2"), Answer::Other, "{spec}: one of another UUID");
    }
}

#[test]
fn an_encrypted_disk_that_is_not_open_leaves_a_doubt_on_its_own_disk_only() {
    let mut c =
        Computer::new(&[("/dev/a1", "vfat", None), ("/dev/a2", "crypto_LUKS", None), ("/dev/b1", "ext4", None), ("/dev/u1", "vfat", None)]);
    let a = c.ask("/dev/a1");
    assert!(matches!(a, Answer::Unknown(_)) && says(&a, "/dev/a2, which is encrypted and not open"), "{a:?}");
    c.kinds.insert("/dev/a2", "LVM2_member");
    assert!(says(&c.ask("/dev/a1"), "/dev/a2, which is part of an LVM and not open"));
    c.kinds.insert("/dev/a2", "linux_raid_member");
    assert!(says(&c.ask("/dev/a1"), "/dev/a2, which is part of a RAID and not open"));
    for device in ["/dev/b1", "/dev/u1"] {
        assert_eq!(c.ask(device), Answer::Other, "{device}");
    }
    // open, it is looked at by the device it opened as
    c.open.push("/dev/a2");
    assert_eq!(c.ask("/dev/a1"), Answer::Other);
    // a doubt, also where the system on it is known not to be hibernated
    c.open.clear();
    c.kinds.insert("/dev/a3", "btrfs");
    c.systems.insert("/dev/a3", Ok(Some(ours(Found::Nothing))));
    assert!(matches!(c.ask("/dev/a3"), Answer::Unknown(_)));
}

#[test]
fn an_encrypted_disk_may_be_open_under_another_name() {
    // the hibernated system opens its /home as `home`; the desktop has opened it as luks-something
    let uses = |found, mapper: &str| system("labyrinth", found, &format!("{mapper} /home ext4 defaults 0 2\n"));
    let computer = |found, mapper| {
        let mut c =
            Computer::new(&[("/dev/a2", "btrfs", Some(uses(found, mapper))), ("/dev/dm-1", "ext4", None), ("/dev/b1", "ext4", None)]);
        c.inner = vec!["/dev/dm-1"];
        c
    };
    for (found, what) in [(image(), "might be using it as /home, under another name"), (closed(), "mounts it as /home")] {
        let a = computer(found.clone(), "/dev/mapper/home").ask("/dev/dm-1");
        assert!(matches!(a, Answer::Unknown(_)) && says(&a, what), "{a:?}");
        // one that is not encrypted is no such one
        assert_eq!(computer(found, "/dev/mapper/home").ask("/dev/b1"), Answer::Other);
    }
    // nothing waits there, or the name leads somewhere
    assert_eq!(computer(Found::Nothing, "/dev/mapper/home").ask("/dev/dm-1"), Answer::Other);
    assert_eq!(computer(image(), "/dev/b1").ask("/dev/dm-1"), Answer::Other);
    let mut c = computer(image(), "/dev/mapper/home");
    c.kinds.insert("/dev/mapper/home", "ext4");
    c.systems.insert("/dev/mapper/home", Ok(None));
    assert_eq!(c.ask("/dev/dm-1"), Answer::Other);
    // the name that the system has for its own disk is not another one's, whatever it mounts from there
    let own = |home: &str| System {
        id: Some("debian".into()),
        fstab: format!("/dev/mapper/sda3_crypt / btrfs subvol=@ 0 0\n/dev/mapper/{home} /home btrfs subvol=@home 0 0\n"),
        found: closed(),
        ..System::default()
    };
    for (home, doubt) in [("sda3_crypt", false), ("sda5_crypt", true)] {
        let mut c = Computer::new(&[("/dev/dm-2", "btrfs", Some(own(home))), ("/dev/dm-1", "btrfs", None)]);
        c.inner = vec!["/dev/dm-1", "/dev/dm-2"];
        let a = c.ask("/dev/dm-1");
        assert_eq!(matches!(a, Answer::Unknown(_)), doubt, "{home}: {a:?}");
    }
    // a line that names it for certain counts before that
    let both = system("labyrinth", image(), "/dev/mapper/x /x ext4 defaults 0 2\nUUID=dm-1 /home ext4 defaults 0 2\n");
    let mut c = Computer::new(&[("/dev/a2", "btrfs", Some(both)), ("/dev/dm-1", "ext4", None)]);
    c.inner = vec!["/dev/dm-1"];
    assert!(matches!(c.ask("/dev/dm-1"), Answer::Image(_)));
}

/// LAB-272: every Labyrinth has the same names for what it opens, so a name leads where the system's own crypttab says, never to what is
/// open under it here.
#[test]
fn another_systems_name_for_an_encrypted_disk_is_its_own() {
    let uses = |found| System {
        crypttab: Table::of("labyrinth-home UUID=a3 /etc/cryptsetup-keys.d/labyrinth-home.key\n"),
        ..system("labyrinth", found, "/dev/mapper/labyrinth-home /home ext4 defaults 0 2\n")
    };
    let computer = |found| {
        // the running system's /home is on b1, open as labyrinth-home; that of the hibernated one is on a3, open as dm-3
        let mut c = Computer::new(&[
            ("/dev/a2", "btrfs", Some(uses(found))),
            ("/dev/a3", "crypto_LUKS", None),
            ("/dev/dm-3", "ext4", None),
            ("/dev/b1", "crypto_LUKS", None),
            ("/dev/mapper/labyrinth-home", "ext4", None),
        ]);
        c.inner = vec!["/dev/dm-3", "/dev/mapper/labyrinth-home"];
        c.under = [("/dev/dm-3", "/dev/a3"), ("/dev/mapper/labyrinth-home", "/dev/b1")].into();
        c.open = vec!["/dev/a3", "/dev/b1"];
        c
    };
    let a = computer(image()).ask("/dev/dm-3");
    assert!(matches!(a, Answer::Image(_)) && says(&a, "is hibernated and uses it as /home"), "{a:?}");
    let a = computer(closed()).ask("/dev/dm-3");
    assert!(matches!(a, Answer::Unknown(_)) && says(&a, "mounts it as /home"), "{a:?}");
    assert_eq!(computer(Found::Nothing).ask("/dev/dm-3"), Answer::Other);
    // the running one's is not it, not even perhaps
    assert_eq!(computer(image()).ask("/dev/mapper/labyrinth-home"), Answer::Other);
    // cryptsetup has a device of its own in between (LUKS with integrity)
    let mut c = computer(image());
    c.kinds.insert("/dev/dm-4", "");
    c.inner.push("/dev/dm-4");
    c.under.extend([("/dev/dm-4", "/dev/a3"), ("/dev/dm-3", "/dev/dm-4")]);
    assert!(matches!(c.ask("/dev/dm-3"), Answer::Image(_)));
    // a crypttab that names the partition as the kernel counts them: that number is another one's today
    let mut c = computer(image());
    let mut uses = uses(image());
    uses.crypttab = Table::of("labyrinth-home /dev/sdb1 none\n");
    c.systems.insert("/dev/a2", Ok(Some(uses)));
    c.kinds.insert("/dev/sdb1", "crypto_LUKS");
    c.kinds.insert("/dev/dm-9", "ext4");
    c.systems.insert("/dev/dm-9", Ok(None));
    c.inner.push("/dev/dm-9");
    c.under.insert("/dev/dm-9", "/dev/sdb1");
    c.open.push("/dev/sdb1");
    let a = c.ask("/dev/dm-3");
    assert!(matches!(a, Answer::Unknown(_)) && says(&a, "might be using it as /home, under another name"), "{a:?}");
}

#[test]
fn the_kernel_counts_its_disks_anew_at_every_start() {
    let ask = |spec: &str, device, found| {
        let uses = system("ubuntu", found, &format!("{spec} /data ext4 defaults 0 2\n"));
        Computer::new(&[("/dev/a2", "ext4", Some(uses)), (device, "ext4", None)]).ask(device)
    };
    for (spec, device) in [("/dev/md0", "/dev/md127"), ("/dev/sdb1", "/dev/sda1"), ("/dev/nvme1n1p1", "/dev/nvme0n1p1")] {
        for (found, what) in [(image(), "might be using it as /data, under another name"), (closed(), "mounts it as /data")] {
            let a = ask(spec, device, found);
            assert!(matches!(a, Answer::Unknown(_)) && says(&a, what), "{spec} {device}: {a:?}");
        }
        assert_eq!(ask(spec, device, Found::Nothing), Answer::Other);
        assert!(matches!(ask(device, device, image()), Answer::Image(_)), "it is there under this name");
    }
    // one of another kind, or a drive that is not there now
    for (spec, device) in
        [("/dev/sdb1", "/dev/nvme0n1p1"), ("/dev/md0", "/dev/sda1"), ("/dev/sr0", "/dev/sda1"), ("/dev/cdrom", "/dev/sda1")]
    {
        assert_eq!(ask(spec, device, image()), Answer::Other, "{spec} {device}");
    }
    // the name of the disk that the system is on itself
    let fstab = "/dev/sdb2 / btrfs subvol=@ 0 0\n/dev/sdb2 /home btrfs subvol=@home 0 0\n".into();
    let own = System { fstab, found: image(), ..System::default() };
    assert_eq!(Computer::new(&[("/dev/a2", "btrfs", Some(own)), ("/dev/sda1", "ext4", None)]).ask("/dev/sda1"), Answer::Other);
}

#[test]
fn a_disk_and_its_copy_have_the_same_name() {
    let uses = system("labyrinth", image(), "UUID=home /home ext4 defaults 0 2\n");
    let mut c = Computer::new(&[("/dev/a2", "btrfs", Some(uses)), ("/dev/b1", "ext4", None), ("/dev/c1", "ext4", None)]);
    c.uuids = [("/dev/b1", "home"), ("/dev/c1", "home")].into();
    for device in ["/dev/b1", "/dev/c1"] {
        assert!(matches!(c.ask(device), Answer::Image(_)), "{device}");
    }
    c.systems.insert("/dev/a2", Ok(Some(system("labyrinth", image(), "/dev/b1 /home ext4 defaults 0 2\n"))));
    assert_eq!(c.ask("/dev/c1"), Answer::Other, "the kernel's name is the one disk's alone");
}

#[test]
fn what_is_on_two_disks_is_beside_the_parts_of_both() {
    // a RAID over a and b: an encrypted partition of either may hold a system that has it open
    for closed in ["/dev/a2", "/dev/b2", "/dev/c2"] {
        let mut c = Computer::new(&[("/dev/a1", "ext4", None), (closed, "crypto_LUKS", None)]);
        c.also_on = vec![("/dev/a1", "/dev/b")];
        assert_eq!(matches!(c.ask("/dev/a1"), Answer::Unknown(_)), closed != "/dev/c2", "{closed}");
    }
    // and so is one that cannot be looked at, whichever of the two the list has it on first
    let mut c = Computer::new(&[("/dev/a5", "ext4", None), ("/dev/b1", "vfat", None), ("/dev/c1", "vfat", None)]);
    c.systems.insert("/dev/a5", Err(Blind::Disk("damaged".into())));
    c.also_on = vec![("/dev/a5", "/dev/b")];
    assert!(says(&c.ask("/dev/b1"), "a hibernated system on /dev/a5 might be using it") && c.ask("/dev/c1") == Answer::Other);
    // each system is looked at once, and it can be unplugged when all it is on can be
    let system = system("labyrinth", Found::Nothing, "");
    let mut c = Computer::new(&[("/dev/a2", "btrfs", Some(system)), ("/dev/u1", "ext4", None)]);
    c.also_on = vec![("/dev/a2", "/dev/b")];
    assert_eq!((c.ask("/dev/u1"), c.seen()), (Answer::Other, vec!["/dev/u1".to_string()]));
    c.also_on.push(("/dev/u1", "/dev/c"));
    assert_eq!((c.ask("/dev/u1"), c.seen()), (Answer::Other, vec!["/dev/u1".to_string(), "/dev/a2".into()]));
}

#[test]
fn a_stick_wakes_no_other_disk() {
    let c = Computer::new(&[
        ("/dev/a2", "btrfs", Some(ours(image()))),
        ("/dev/u1", "ext4", None),
        ("/dev/u2", "ext4", Some(system("labyrinth", image(), "UUID=u1 /home ext4 defaults 0 2\n"))),
        ("/dev/w1", "vfat", None),
    ]);
    assert_eq!((c.ask("/dev/w1"), c.seen()), (Answer::Other, vec![]));
    // a system on that very disk counts
    assert!(matches!(c.ask("/dev/u1"), Answer::Image(_)));
    assert_eq!(c.seen(), ["/dev/u1", "/dev/u2"]);
}

#[test]
fn the_running_system_is_not_looked_at() {
    let uses = system("labyrinth", image(), "UUID=b1 /data ext4 noauto 0 0\n");
    let mut c = Computer::new(&[("/dev/a2", "btrfs", Some(uses)), ("/dev/b1", "ext4", None)]);
    c.mounted.insert("/dev/a2", Mounted::Writing);
    assert_eq!((c.ask("/dev/b1"), c.seen()), (Answer::Other, vec!["/dev/b1".to_string()]));
    // one that is mounted for reading only may be hibernated
    c.mounted.insert("/dev/a2", Mounted::Reading);
    assert!(matches!(c.ask("/dev/b1"), Answer::Image(_)));
}

#[test]
fn an_answer_is_a_word_and_a_reason_on_one_line_each() {
    assert_eq!(Answer::Nothing.text(), "none\n");
    assert_eq!(Answer::Other.text(), "other\n");
    assert_eq!(Answer::Image("a".into()).text(), "image\na\n");
    // a name from the disk: a line of its own, an escape sequence, a very long one
    assert_eq!(Answer::Unknown("a\nnone\x1b[2J\0\u{85}b".into()).text(), "unknown\na none [2J  b\n");
    assert_eq!(Answer::Unknown("x".repeat(1 << 20)).text().lines().map(str::len).collect::<Vec<_>>(), [7, 500]);
}

#[test]
fn the_list_of_disks() {
    let json = r#"{"blockdevices": [
        {"kname":"/dev/sda","fstype":null,"type":"disk","hotplug":true,"rm":false,"tran":"sata","uuid":null,"label":null},
        {"kname":"/dev/nvme0n1","fstype":null,"type":"disk","hotplug":false,"rm":false,"tran":"nvme","children":[
            {"kname":"/dev/nvme0n1p2","fstype":"crypto_LUKS","type":"part","hotplug":false,"partuuid":"5a10-02","partlabel":"My disk",
             "children":[{"kname":"/dev/dm-0","fstype":"btrfs","type":"crypt","hotplug":false,"uuid":"77","label":"a/b"}]},
            {"kname":"/dev/nvme0n1p3","fstype":"crypto_LUKS","type":"part","hotplug":false}]}]}"#;
    let disk = |device: &str, kind: &str, whole: &str, hotplug, open, links: &[&str]| Disk {
        under: match device {
            "/dev/dm-0" => "/dev/nvme0n1p2",
            _ if device == whole => "",
            _ => whole,
        }
        .into(),
        device: device.into(),
        kind: kind.into(),
        whole: whole.into(),
        hotplug,
        open,
        inner: device == "/dev/dm-0",
        links: links.iter().map(|l| format!("/dev/disk/{l}")).collect(),
    };
    assert_eq!(
        disks(json).unwrap(),
        [
            disk("/dev/sda", "", "/dev/sda", true, false, &[]),
            disk("/dev/nvme0n1", "", "/dev/nvme0n1", false, true, &[]),
            disk("/dev/nvme0n1p2", "crypto_LUKS", "/dev/nvme0n1", false, true, &["by-partuuid/5a10-02", r"by-partlabel/My\x20disk"]),
            disk("/dev/dm-0", "btrfs", "/dev/nvme0n1", false, false, &["by-uuid/77", r"by-label/a\x2fb"]),
            disk("/dev/nvme0n1p3", "crypto_LUKS", "/dev/nvme0n1", false, false, &[]),
        ]
    );
    for broken in ["", "{}", "[]", "{\"blockdevices\":{}}"] {
        assert_eq!(disks(broken), None, "{broken:?}");
    }
}

#[test]
fn all_that_is_on_a_stick_can_be_unplugged() {
    // a stick in a port of which the computer does not say so, and one that holds an encrypted disk
    for says in [r#""hotplug":true"#, r#""rm":true"#, r#""tran":"usb""#, r#""tran":"nvme""#] {
        let json = format!(
            r#"{{"blockdevices":[{{"kname":"/dev/sda",{says},"children":[{{"kname":"/dev/sda1","hotplug":false,"rm":false,"tran":null,
            "children":[{{"kname":"/dev/dm-3","type":"crypt","hotplug":false,"rm":false,"tran":null}}]}}]}}]}}"#
        );
        let all: Vec<bool> = disks(&json).unwrap().iter().map(|d| d.hotplug).collect();
        assert_eq!(all, [!says.contains("nvme"); 3], "{says}");
    }
}

#[test]
fn lsblk_answers_as_it_is_read() {
    // the real one, here: each column is there, and each device is a path
    let list = disks(&sh::output(&LSBLK)).expect("lsblk knows each of the columns");
    assert!(list.iter().all(|d| d.device.starts_with("/dev/") && d.whole.starts_with("/dev/")), "{list:?}");
    for d in &list {
        assert!(d.links.iter().all(|l| l.starts_with("/dev/disk/by-")), "{d:?}");
    }
    // a partition is on its disk (by the kernel's own word), and that has something open on it; a container has perhaps none
    let parts = list.iter().filter(|d| std::fs::exists(d.device.replacen("/dev", "/sys/class/block", 1) + "/partition").unwrap());
    for part in parts {
        let disk = std::fs::canonicalize(part.device.replacen("/dev", "/sys/class/block", 1)).unwrap();
        let disk = disk.parent().unwrap();
        if std::fs::read_dir(disk.join("slaves")).is_ok_and(|mut made_of| made_of.next().is_some()) {
            continue; // a RAID: the disks it is on are others
        }
        let disk = format!("/dev/{}", disk.file_name().unwrap().to_string_lossy());
        assert_eq!(part.whole, disk, "{part:?}");
        assert!(list.iter().any(|d| d.device == disk && d.whole == disk && d.open), "{part:?}");
    }
}

fn shell(script: &str) -> Command {
    let mut c = Command::new("/bin/sh");
    c.args(["-c", script]);
    c
}

#[test]
fn a_disk_that_does_not_answer_is_not_waited_for() {
    let long = Duration::from_secs(60);
    assert_eq!(within(&mut shell("echo image; echo why; echo not this >&2"), long), "image\nwhy\n");
    for broken in ["", "echo nonesuch", "echo; echo none", "kill -9 $$", "printf 'none\\n\\377'"] {
        let text = within(&mut shell(broken), long);
        assert!(text.starts_with("unknown\n") && text.contains("without an answer"), "{broken:?}: {text:?}");
    }
    assert!(within(&mut Command::new("/nothing/here"), long).starts_with("unknown\nthe check couldn't be started"));
    // it is ended, and a program of its own that holds its output (a mount that hangs) is not waited for
    let t = TempDir::new();
    let start = Instant::now();
    let text =
        within(&mut shell(&format!("echo $$ > {0}; sleep 30 & echo none; sleep 30; echo late >> {0}", t.p("pid"))), Duration::from_secs(1));
    assert_eq!(text, "unknown\na disk didn't respond within 1 seconds\n");
    assert!(start.elapsed() < Duration::from_secs(20), "{:?}", start.elapsed());
    let pid = std::fs::read_to_string(t.p("pid")).unwrap();
    let stat = || std::fs::read_to_string(format!("/proc/{}/stat", pid.trim())).unwrap_or_default();
    while !stat().is_empty() && !stat().contains(") Z ") {
        assert!(start.elapsed() < Duration::from_secs(20), "not ended: {}", stat());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(LIMIT <= Duration::from_secs(10), "docs/CONTRACTS.md");
}

#[test]
fn without_a_disk_there_is_no_answer() {
    let main = |args: &[&str]| main(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
    assert_eq!(main(&["--help"]), 0);
    for args in [&[][..], &["-x"], &["/dev/sda1", "/dev/sda2"], &["look"], &["look", "/dev/zero"], &["/dev/zero"], &["/etc/passwd"], &[""]]
    {
        assert_eq!(main(args), 2, "{args:?}");
    }
}
