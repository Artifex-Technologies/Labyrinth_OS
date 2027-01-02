//! Other Secure Boot keys in place of the present ones (boot_keeper/new_keys.rs).

use super::programs::{program, read, signed};
use super::*;
use crate::boot::pe::tests::sign_with;
use crate::boot::{pe, PROGRAM, PROGRAM_SIGNED, SECURE_BOOT, SETUP_MODE};
use crate::boot_keeper::new_keys::{marker_text, starts_with_secure_boot, still, MARKER};
use crate::bootfinish::MEMTEST;
use crate::sbctl::keys::tests::{keys_in, pair};
use crate::sbctl::{FILES_JSON, FIRMWARE_DB};

const SIGNED_WITH: &str = "/var/lib/yggdrasil-install/secure-boot.pem";
const FWUPD: &str = "/usr/lib/fwupd/efi/fwupdx64.efi";
const ON_ESP: [&str; 2] = ["/boot/EFI/systemd/systemd-bootx64.efi", "/boot/EFI/BOOT/BOOTX64.EFI"];
const MAIN: &str = "/boot/EFI/Linux/labyrinth-linux-cachyos.efi";

/// A computer with Secure Boot on, whose firmware and files have the keys 1, and what its programs do.
struct Computer {
    root: String,
    _t: TempDir,
    ran: RefCell<Vec<String>>,
    /// the program, by its first words, that fails
    fails: RefCell<&'static str>,
    /// what cryptsetup says of the disk
    header: String,
    /// the keys that sbctl makes next
    next: Cell<u8>,
    asked: RefCell<String>,
    /// how large /boot is
    size: Cell<u64>,
    /// where nothing is mounted
    away: Cell<Option<&'static str>>,
    /// what a start comes to
    target: Cell<&'static str>,
    /// the program with this section cannot be signed once the firmware has no keys ("": none can, at any time)
    unsignable: Cell<Option<&'static str>>,
    /// the firmware shows its setup mode only after a restart
    late: Cell<bool>,
    /// what the disk is found to be before the question, and after it
    would_own: Cell<own_disk::Find>,
    own: Cell<own_disk::Find>,
}

impl Computer {
    fn new() -> Computer {
        let t = TempDir::new();
        let root = system(&t, &[(3, "pre", "pacman -Syu"), (5, "pre", "pacman -S linux-cachyos")]);
        let (_, old) = pair(1);
        keys_in(&at(&root, keys::DIR), 1);
        put(&root, SIGNED_WITH, &fs::read(at(&root, "/var/lib/sbctl/keys/db/db.pem")).unwrap());
        put(&root, SECURE_BOOT, &[6, 0, 0, 0, 1]);
        put(&root, SETUP_MODE, &[6, 0, 0, 0, 0]);
        put(&root, FIRMWARE_DB, &[&[7, 0, 0, 0][..], &old].concat());
        let loader = program("systemd-boot 262");
        put(&root, PROGRAM, &loader);
        for path in [PROGRAM_SIGNED, ON_ESP[0], ON_ESP[1]] {
            put(&root, path, &signed(loader.clone(), &old));
        }
        put(&root, FWUPD, &program("fwupd"));
        put(&root, &format!("{FWUPD}.signed"), &signed(program("fwupd"), &old));
        put(&root, "/opt/mine.efi", &signed(program("mine"), &old));
        put(
            &root,
            FILES_JSON,
            format!(
                r#"{{"{PROGRAM}":{{"file":"{PROGRAM}","output_file":"{PROGRAM_SIGNED}"}},"{FWUPD}":{{"file":"{FWUPD}","output_file":"{FWUPD}.signed"}},"/opt/mine.efi":{{"file":"/opt/mine.efi","output_file":"/opt/mine.efi"}}}}"#
            )
            .as_bytes(),
        );
        fs::create_dir_all(at(&root, "/var/lib/pacman/local")).unwrap();
        fs::create_dir_all(at(&root, "/run")).unwrap();
        let c = Computer {
            root,
            _t: t,
            ran: Default::default(),
            fails: RefCell::new("nothing"),
            header: r#"{"keyslots":{"1":{}},"tokens":{}}"#.into(),
            next: Cell::new(2),
            asked: Default::default(),
            size: Cell::new(u64::MAX),
            away: Cell::new(None),
            target: Cell::new("graphical.target"),
            unsignable: Cell::new(None),
            late: Cell::new(false),
            would_own: Cell::new(|_, _| Ok(None)),
            own: Cell::new(|_, _| Ok(None)),
        };
        put(&c.root, "/usr/bin/sbctl", b"");
        // its images as an update makes them
        c.keeper(&mut |k| assert_eq!((k.check(), k.sync()), (0, true)));
        assert!(c.unsigned(1).is_empty(), "{:?}", c.unsigned(1));
        c
    }

    fn keeper(&self, work: &mut dyn FnMut(&mut Keeper)) -> Vec<String> {
        let sign = |from: &str, to: &str| match self.unsignable.get() {
            Some(section) if section.is_empty() || boot::setup_mode(&self.root) && pe::section(from, section).is_ok() => {
                Err("couldn't open database: /var/lib/sbctl/files.json".into())
            }
            _ if pe::section(from, ".never").is_ok() => Err("it is of another kind".into()),
            _ => sbctl(&self.root)(from, to),
        };
        let free = |_: &str| Some(self.size.get().saturating_sub(self.used()));
        let mut disk = Fat::new();
        disk.away = self.away.get();
        let (own, would_own) = (self.own.get(), self.would_own.get());
        let mut k = Keeper { disk: &disk, own, would_own, ..keeper(&self.root, Some(&sign), &free, &none) };
        work(&mut k);
        k.said
    }

    /// How much is on /boot.
    fn used(&self) -> u64 {
        tree(&at(&self.root, "/boot")).iter().map(|f| fs::metadata(at(&self.root, &format!("/boot/{f}"))).unwrap().len()).sum()
    }

    fn run(&self, argv: &[&str]) -> (i32, String) {
        let line = argv.join(" ");
        self.ran.borrow_mut().push(line.replace(&self.root, ""));
        if line.starts_with(*self.fails.borrow()) {
            return (1, "it does not work\n".into());
        }
        match argv {
            ["sbctl", "reset"] if self.late.get() => {}
            ["sbctl", "reset"] => put(&self.root, SETUP_MODE, &[6, 0, 0, 0, 1]),
            ["sbctl", _, "create-keys", "--export", keys, "--database-path", number] => {
                assert!(number.ends_with("/var/lib/sbctl/GUID"));
                keys_in(keys.strip_suffix("/keys").unwrap(), self.next.get());
            }
            ["lsblk", ..] => {
                return (0, "/dev/vda \n/dev/vda1 vfat\n/dev/vda2 crypto_LUKS\n/dev/mapper/system btrfs\n/dev/vdb crypto_LUKS\n".into())
            }
            ["cryptsetup", .., "/dev/vda2"] => return (i32::from(self.header.starts_with("Dump operation")), self.header.clone()),
            ["cryptsetup", .., "/dev/vdb"] => return (0, r#"{"keyslots":{"0":{}},"tokens":{}}"#.into()),
            ["sbctl", "sign", "-s", "-o", PROGRAM_SIGNED, PROGRAM] => {
                assert!(!sh::exists(&at(&self.root, FILES_JSON)) && !sh::exists(&at(&self.root, PROGRAM_SIGNED)));
                let signed = signed(read(&self.root, PROGRAM), &sbctl::certificate(&self.root).unwrap());
                put(&self.root, PROGRAM_SIGNED, &signed);
                let list = format!(r#"{{"{PROGRAM}":{{"file":"{PROGRAM}","output_file":"{PROGRAM_SIGNED}"}}}}"#);
                put(&self.root, FILES_JSON, list.as_bytes());
            }
            ["labyrinth-fwupd-secure-boot"] => {
                let text = String::from_utf8(read(&self.root, FILES_JSON)).unwrap();
                let entry = format!(r#","{FWUPD}":{{"file":"{FWUPD}","output_file":"{FWUPD}.signed"}}}}"#);
                if !text.contains(FWUPD) {
                    put(&self.root, FILES_JSON, (text.strip_suffix('}').unwrap().to_string() + &entry).as_bytes());
                }
                put(&self.root, &format!("{FWUPD}.signed"), &signed(program("fwupd"), &sbctl::certificate(&self.root).unwrap()));
            }
            ["systemctl", "enable", "yggdrasil-secure-boot-enroll.service"] => {}
            ["systemctl", "get-default"] => return (0, format!("{}\n", self.target.get())),
            _ => panic!("{line}"),
        }
        (0, String::new())
    }

    /// `new-keys`, with this ANSWER: the exit code, and what was said.
    fn change(&self, answer: &str) -> (i32, String) {
        let mut code = 9;
        let ask = |text: &str| {
            *self.asked.borrow_mut() = text.to_string();
            answer.to_string()
        };
        let said = self.keeper(&mut |k| code = k.new_keys(&|argv| self.run(argv), &ask));
        (code, said.join("\n"))
    }

    /// What of all that the computer starts is not signed with the keys N.
    fn unsigned(&self, n: u8) -> Vec<String> {
        let (_, cert) = pair(n);
        let mut all: Vec<String> = [PROGRAM_SIGNED, ON_ESP[0], ON_ESP[1], MAIN, "/opt/mine.efi"].map(String::from).to_vec();
        all.push(format!("{FWUPD}.signed"));
        all.extend(tree(&at(&self.root, "/boot/snapshots")).iter().map(|f| format!("/boot/snapshots/{f}")));
        all.retain(|file| !pe::signed_with(&at(&self.root, file), &cert));
        all
    }

    /// The firmware has the keys N, and the computer was started.
    fn enrolled(&self, n: u8) {
        let _ = fs::remove_file(at(&self.root, MARKER));
        put(&self.root, SETUP_MODE, &[6, 0, 0, 0, 0]);
        put(&self.root, FIRMWARE_DB, &[&[7, 0, 0, 0][..], &pair(n).1].concat());
    }

    /// Everything of it, to tell whether something has changed.
    fn all(&self) -> Vec<(String, Vec<u8>)> {
        tree(&self.root).into_iter().filter(|f| !f.contains(".lock")).map(|f| (f.clone(), read(&self.root, &format!("/{f}")))).collect()
    }

    fn has_keys(&self, n: u8) -> bool {
        sbctl::certificate(&self.root) == Some(pair(n).1)
    }
}

use crate::sbctl;

#[test]
fn everything_is_signed_with_new_keys_and_the_next_start_enrolls_them() {
    let c = Computer::new();
    assert_eq!(tree(&at(&c.root, "/boot/snapshots")).len(), 4, "two older versions with two kernels each");
    let (code, said) = c.change("y");
    assert_eq!(code, 0, "{said}");
    assert!(said.ends_with("Restart your computer now, and once more after it has started"), "{said}");
    assert!(c.has_keys(2) && c.unsigned(2).is_empty(), "{:?}", c.unsigned(2));
    assert_eq!(tree(&at(&c.root, "/boot/snapshots")).len(), 4);
    // the marker, as Yggdrasil's installer writes it
    assert_eq!(read(&c.root, MARKER), b"loader=systemd-boot\nesp=/boot\n");
    assert_eq!(fs::metadata(at(&c.root, MARKER)).unwrap().mode() & 0o777, 0o600);
    assert_eq!(read(&c.root, SIGNED_WITH), read(&c.root, "/var/lib/sbctl/keys/db/db.pem"));
    // the firmware gave its keys up before any other was made
    let ran = c.ran.borrow().clone();
    let first = ran.iter().position(|l| l == "sbctl reset").unwrap();
    assert!(ran[first + 1].starts_with("sbctl --disable-landlock create-keys --export /var/lib/sbctl/new/keys "), "{ran:?}");
    assert_eq!(ran[first - 1], "systemctl enable yggdrasil-secure-boot-enroll.service");
    // the old ones are there until the firmware has the new ones
    assert_eq!(keys::after_a_change(&c.root), Vec::<String>::new());
    assert_eq!(sbctl::certificate_in(&at(&c.root, keys::OLD)), Some(pair(1).1));
    assert!(!sh::exists(&at(&c.root, "/var/lib/sbctl/new")));
    c.enrolled(2);
    assert_eq!(keys::after_a_change(&c.root), ["the firmware has the new Secure Boot keys, so the old ones were deleted"]);
    assert!(!sh::exists(&at(&c.root, keys::OLD)) && keys::after_a_change(&c.root).is_empty());
    // a version from before the change, which a rollback brought back, has the old certificate
    put(&c.root, SIGNED_WITH, b"-----BEGIN CERTIFICATE-----\nb2xk\n-----END CERTIFICATE-----\n");
    assert!(keys::after_a_change(&c.root).is_empty());
    assert_eq!(read(&c.root, SIGNED_WITH), read(&c.root, "/var/lib/sbctl/keys/db/db.pem"));
}

/// What is no more as it was, and how what is said of it begins.
type Broken<'a> = (&'a dyn Fn(&Computer), &'a str);

/// LAB-141: what the rescue and the self-check ask before they say that Secure Boot can be on again.
#[test]
fn a_system_starts_with_secure_boot_when_each_thing_of_it_is_signed() {
    let none: own_disk::Find = |_, _| Ok(None);
    let older = |c: &Computer| format!("/boot/snapshots/{}", tree(&at(&c.root, "/boot/snapshots"))[0]);
    let c = Computer::new();
    assert_eq!(starts_with_secure_boot(&c.root, &c.root, none), Ok(vec![]));
    // the variables are those of the computer that runs, and not what the mounted system has in that folder
    let t = TempDir::new();
    let firmware = t.p("firmware");
    let unknown = Err("the firmware might not have the system's keys".to_string());
    assert_eq!(starts_with_secure_boot(&c.root, &firmware, none), unknown);
    put(&firmware, FIRMWARE_DB, &[&[7, 0, 0, 0][..], &pair(1).1].concat());
    fs::remove_file(at(&c.root, FIRMWARE_DB)).unwrap();
    assert_eq!(starts_with_secure_boot(&c.root, &firmware, none), Ok(vec![]));
    put(&firmware, SETUP_MODE, &[6, 0, 0, 0, 1]);
    assert_eq!(starts_with_secure_boot(&c.root, &firmware, none), unknown);

    // what is not so, and the file that is named
    let other = |c: &Computer, file: &str| {
        let mut b = pe::tests::stub();
        sign_with(&mut b, &pair(2).1);
        put(&c.root, file, &b);
    };
    let cases: [Broken; 12] = [
        (&|c| put(&c.root, FIRMWARE_DB, &[&[7, 0, 0, 0][..], &pair(2).1].concat()), "the firmware might not have the system's keys"),
        (&|c| fs::remove_file(at(&c.root, "/var/lib/sbctl/keys/db/db.key")).unwrap(), "the keys in /var/lib/sbctl aren't complete"),
        (&|c| other(c, ON_ESP[0]), ON_ESP[0]),
        (&|c| fs::remove_file(at(&c.root, ON_ESP[0])).unwrap(), ON_ESP[0]),
        (&|c| put(&c.root, ON_ESP[1], &program("systemd-boot 262")), ON_ESP[1]),
        (&|c| other(c, PROGRAM_SIGNED), PROGRAM_SIGNED),
        (&|c| other(c, MEMTEST), MEMTEST),
        (&|c| other(c, MAIN), MAIN),
        (&|c| other(c, "/boot/EFI/Linux/mine.efi"), "/boot/EFI/Linux/mine.efi"),
        (&|c| fs::remove_file(at(&c.root, MAIN)).unwrap(), MAIN),
        (&|c| other(c, &older(c)), "/boot/snapshots/"),
        (&|c| fs::remove_file(at(&c.root, "/etc/os-release")).unwrap(), "the system's ID can't be read"),
    ];
    for (makes, says) in cases {
        let c = Computer::new();
        makes(&c);
        let why = starts_with_secure_boot(&c.root, &c.root, none).unwrap_err();
        assert!(why.starts_with(says), "{says}: {why}");
    }
    // one that is no more what was signed, at its beginning and at its end
    for at_the_end in [false, true] {
        let c = Computer::new();
        let mut image = read(&c.root, MAIN);
        let place = if at_the_end { image.len() - 1 } else { image.windows(7).position(|w| w == b"initrd:").unwrap_or(0x60) };
        image[place] ^= 1;
        put(&c.root, MAIN, &image);
        assert!(sbctl::signed(&c.root, &at(&c.root, MAIN)));
        assert!(starts_with_secure_boot(&c.root, &c.root, none).unwrap_err().starts_with(MAIN));
    }
    // one that was cut short before it was signed: its signature is right, and the firmware finds no end of its last section
    let c = Computer::new();
    let mut cut = pe::tests::stub()[..0x700].to_vec();
    sign_with(&mut cut, &pair(1).1);
    put(&c.root, MAIN, &cut);
    assert!(sbctl::signed(&c.root, &at(&c.root, MAIN)) && pe::as_signed(&at(&c.root, MAIN)));
    assert!(starts_with_secure_boot(&c.root, &c.root, none).unwrap_err().starts_with(MAIN));
    // a name without a value is none
    let c = Computer::new();
    let file = format!("{}/linux-cachyos.preset", boot::PRESETS);
    put(&c.root, &file, &[&read(&c.root, &file)[..], b"fallback_uki=\"\"\n"].concat());
    assert_eq!(starts_with_secure_boot(&c.root, &c.root, none), Ok(vec![]));
    // an image that only bash can tell, also in the preset that mkinitcpio kept; a kernel without one, which nothing starts then
    let (bash, without) = ("mine_uki=\"$esp/EFI/Linux/mine.efi\"\n", "default_uki=\"\"\ndefault_image=\"/boot/mine.img\"\n");
    for (preset, kept, starts) in [(bash, "", false), ("default_uki=$esp/mine.efi\n", ".pacsave", false), (without, "", true)] {
        let c = Computer::new();
        let file = format!("{}/linux-cachyos.preset", boot::PRESETS);
        let text = [&read(&c.root, &file)[..], preset.as_bytes()].concat();
        fs::remove_file(at(&c.root, &file)).unwrap();
        put(&c.root, &format!("{file}{kept}"), &text);
        let why = Err(format!("can't tell what linux-cachyos starts with from {file}"));
        assert_eq!(starts_with_secure_boot(&c.root, &c.root, none), if starts { Ok(vec![]) } else { why }, "{preset}");
    }
    // what an entry starts, by each word that it can have, on both partitions, whether its kernel has a unified image or not
    let by = |n: u8| {
        let mut b = pe::tests::stub();
        sign_with(&mut b, &pair(n).1);
        b
    };
    let others = vec!["/efi/its.efi".to_string()];
    let mut damaged = by(1);
    damaged[0x7ff] ^= 1;
    let cases = [
        ("/boot", "linux /vmlinuz-mine\ninitrd /mine.img\n", "/boot/vmlinuz-mine", pe::tests::stub(), None),
        ("/boot", "linux /vmlinuz-mine\ninitrd /mine.img\n", "/boot/vmlinuz-mine", by(1), Some(vec![])),
        ("/boot", "linux /vmlinuz-mine\n", "/boot/vmlinuz-mine", by(2), None),
        ("/boot", "linux /vmlinuz-gone\n", "/boot/vmlinuz-mine", pe::tests::stub(), Some(vec![])),
        ("/boot", "efi \\0123\\7.4\\linux\n", "/boot/0123/7.4/linux", pe::tests::stub(), None),
        ("/efi", "uki /mine/lts.efi\n", "/efi/mine/lts.efi", pe::tests::stub(), None),
        ("/efi", "efi /its.efi\n", "/efi/its.efi", pe::tests::stub(), None),
        ("/efi", "efi /its.efi\n", "/efi/its.efi", by(2), Some(others)),
        ("/efi", "efi /its.efi\n", "/efi/its.efi", damaged, None),
        ("/efi", "", "/efi/EFI/Linux/labyrinth-linux-lts.efi", pe::tests::stub(), None),
        ("/efi", "", "/efi/EFI/Linux/labyrinth-linux-lts.efi", by(1), Some(vec![])),
    ];
    for (partition, entry, file, program, starts) in cases {
        let c = Computer::new();
        if partition == "/efi" {
            put(&c.root, "/etc/fstab", b"UUID=1 / btrfs subvol=/@ 0 0\nUUID=2 /boot vfat defaults 0 2\nUUID=3 /efi vfat defaults 0 2\n");
            for file in ON_ESP.map(|file| file.trim_start_matches("/boot")) {
                put(&c.root, &format!("/efi{file}"), &read(&c.root, &format!("/boot{file}")));
            }
        }
        put(&c.root, file, &program);
        put(&c.root, &format!("{partition}/loader/entries/mine.conf"), entry.as_bytes());
        let found = starts_with_secure_boot(&c.root, &c.root, none);
        match starts {
            Some(others) => assert_eq!(found, Ok(others), "{entry}{file}"),
            None => assert!(found.clone().is_err_and(|why| why.starts_with(file)), "{entry}{file}: {found:?}"),
        }
    }
    // another system's boot loader is named
    let c = Computer::new();
    other(&c, ON_ESP[1]);
    other(&c, "/boot/EFI/arch/grubx64.efi");
    assert_eq!(starts_with_secure_boot(&c.root, &c.root, none), Ok(vec!["arch".to_string()]));
    // and so is its image between those of this system, when it says whose it is; not one that this system's own preset names
    let program = |release: &str, kernel: &str| {
        let mut b = vec![];
        let sections = [(".osrel", release), (kernel, "a kernel")].map(|(name, b)| (name, pe::Source::Bytes(b.into())));
        pe::write(&pe::tests::stub(), &sections, &mut b).unwrap();
        b
    };
    let image = |release: &str| program(release, ".linux");
    let theirs = "/boot/EFI/Linux/theirs.efi";
    for (release, another) in [("NAME=Arch\nID=arch\n", true), ("ID=\"arch\"\0", true), ("ID=labyrinth\0", false), ("NAME=Arch\n", false)] {
        put(&c.root, theirs, &image(release));
        let found = starts_with_secure_boot(&c.root, &c.root, none);
        match another {
            true => assert_eq!(found, Ok(vec!["arch".to_string(), theirs.to_string()]), "{release}"),
            false => assert!(found.unwrap_err().starts_with(theirs), "{release}"),
        }
    }
    // (systemd-boot's own program has an ID as well)
    put(&c.root, theirs, &program("ID=systemd-boot\n", ".text2"));
    assert!(starts_with_secure_boot(&c.root, &c.root, none).unwrap_err().starts_with(theirs));
    put(&c.root, MAIN, &image("ID=arch\n"));
    fs::remove_file(at(&c.root, theirs)).unwrap();
    assert!(starts_with_secure_boot(&c.root, &c.root, none).unwrap_err().starts_with(MAIN));
}

/// Such a start ends at once when the image was made for another disk, and goes on while Secure Boot is off.
#[test]
fn a_system_on_another_disk_than_its_images_know_does_not_start_with_secure_boot() {
    let b: own_disk::Find = |_, _| Ok(Some(own_disk::tests::own("b")));
    let none: own_disk::Find = |_, _| Ok(None);
    let c = Computer::new();
    // (images that look at no disk refuse none, and nobody is asked about it)
    assert_eq!(starts_with_secure_boot(&c.root, &c.root, |_, _| Err("not asked".into())), Ok(vec![]));
    // (each image asks with its own command line)
    c.own.set(|_, line| if line.contains("quiet") { Ok(Some(own_disk::tests::own("a"))) } else { Err(line.into()) });
    c.would_own.set(c.own.get());
    c.keeper(&mut |k| assert_eq!((k.check(), k.sync()), (0, true)));
    assert_eq!(starts_with_secure_boot(&c.root, &c.root, c.own.get()), Ok(vec![]));
    for own in [b, none] {
        assert!(starts_with_secure_boot(&c.root, &c.root, own).unwrap_err().contains(" was made for a different disk"));
    }
    assert_eq!(starts_with_secure_boot(&c.root, &c.root, |_, _| Err("it cannot be told".into())), Err("it cannot be told".into()));
}

#[test]
fn the_marker_names_the_efi_partition() {
    // (Yggdrasil's installer: secure_boot::marker_text and read_marker)
    assert_eq!(marker_text("/efi"), "loader=systemd-boot\nesp=/efi\n");
}

#[test]
fn a_marker_from_before_this_start_counts_until_its_unit_has_run() {
    // written in this start; before it, with the unit still to come (the login does not wait for it), and with that behind it
    for (written, comes, waits) in [(200, false, true), (50, true, true), (50, false, false)] {
        assert_eq!(still(written, 100, &|| comes), waits, "{written} {comes}");
    }
}

/// What is so, the answer, what makes it so, and what is said.
type Case<'a> = (&'a str, &'a str, &'a dyn Fn(&mut Computer), &'a str);

/// The kernel BASE VERSION as pacman's database has it, under its package's name and version.
fn in_the_database(root: &str, base: &str, version: &str) {
    let files = ["pkgbase", "vmlinuz"].map(|f| format!("usr/lib/modules/{version}/{f}\n")).concat();
    put(root, &format!("/var/lib/pacman/local/{base}-6.18.3-1/files"), format!("%FILES%\n{files}\n").as_bytes());
}

/// FILE in sbctl's list, signed in its own place.
fn listed(c: &Computer, file: &str) {
    let text = String::from_utf8(read(&c.root, FILES_JSON)).unwrap();
    let more = format!(r#","{file}":{{"file":"{file}","output_file":"{file}"}}}}"#);
    put(&c.root, FILES_JSON, (text.strip_suffix('}').unwrap().to_string() + &more).as_bytes());
}

/// systemd-boot's program as a power cut in an update leaves it: its end never got to the disk.
fn damaged(c: &mut Computer) {
    let mut program = read(&c.root, PROGRAM);
    let end = program.windows(4).position(|w| w == b"####").unwrap();
    program[end..].fill(0);
    put(&c.root, PROGRAM, &program);
}

#[test]
fn nothing_is_changed_where_it_cannot_be_done() {
    let other: &dyn Fn(&mut Computer) = &|c| put(&c.root, FIRMWARE_DB, b"\x07\0\0\0the maker's");
    let list: &dyn Fn(&mut Computer, &[u8]) = &|c, text| put(&c.root, FILES_JSON, text);
    let in_place: &dyn Fn(&mut Computer, &str, &[u8]) = &|c, file, program| {
        put(&c.root, file, program);
        listed(c, file);
    };
    let cases: [Case; 33] = [
        ("no", "", &|_| {}, "nothing was changed"),
        (
            "the firmware does not do it",
            "y",
            &|c| *c.fails.borrow_mut() = "sbctl reset",
            "the firmware didn't give up its keys (sbctl: exit code 1, it does not work). Nothing was changed. Clear",
        ),
        (
            "nothing would give the firmware the keys",
            "y",
            &|c| *c.fails.borrow_mut() = "systemctl enable",
            "nothing was changed: couldn't enable yggdrasil-secure-boot-enroll.service, which gives the keys to the firmware (it does not work)",
        ),
        ("a start into something else", "y", &|c| c.target.set("multi-user.target"), "the firmware gets the keys only at a start into graphical.target"),
        ("the firmware has others", "y", other, "the firmware has different keys than this system"),
        (
            "the firmware has others, and only the TPM opens the disk",
            "y",
            &|c| {
                other(c);
                c.header = TPM.into();
            },
            "only the TPM unlocks the encrypted disk /dev/vda2, ",
        ),
        ("sbctl's own settings", "y", &|c| put(&c.root, "/etc/sbctl/sbctl.conf", b"keydir: /x"), "sbctl has its own"),
        (
            "a damaged key",
            "y",
            &|c| {
                fs::remove_file(at(&c.root, "/var/lib/sbctl/keys/db/db.key")).unwrap();
                put(&c.root, "/var/lib/sbctl/keys/db/db.key", b"half");
            },
            "the keys for Secure Boot are damaged",
        ),
        (
            "no keys",
            "y",
            &|c| {
                fs::remove_dir_all(at(&c.root, "/var/lib/sbctl/keys")).unwrap();
                fs::remove_file(at(&c.root, SIGNED_WITH)).unwrap();
            },
            "the firmware has keys, but this system has none, so this system can't remove them. Clear the Secure Boot keys in the",
        ),
        (
            "no keys, and no start has looked for them yet",
            "y",
            &|c| {
                fs::remove_dir_all(at(&c.root, "/var/lib/sbctl/keys")).unwrap();
                put(&c.root, "/proc/self/mountinfo", b"32 29 0:30 /@ / rw - btrfs /dev/vda2 rw\n");
            },
            "the system has no keys for Secure Boot now, so nothing can be signed. The next start looks for them",
        ),
        (
            "no keys, and no sbctl",
            "y",
            &|c| {
                c.without_keys(true);
                fs::remove_file(at(&c.root, "/usr/bin/sbctl")).unwrap();
            },
            "sbctl, which makes the keys and signs with them, isn't installed. To install it: run0 pacman -S sbctl",
        ),
        (
            "no keys, and a firmware without Secure Boot",
            "y",
            &|c| {
                fs::remove_dir_all(at(&c.root, "/var/lib/sbctl")).unwrap();
                [SIGNED_WITH, SECURE_BOOT, SETUP_MODE].iter().for_each(|file| fs::remove_file(at(&c.root, file)).unwrap());
            },
            "your computer's firmware has no Secure Boot",
        ),
        ("only the TPM opens the disk", "y", &|c| c.header = TPM.into(), "only the TPM unlocks the encrypted disk /dev/vda2, "),
        (
            "a key in the TPM",
            "y",
            &|c| {
                fs::remove_file(at(&c.root, "/var/lib/sbctl/keys/db/db.key")).unwrap();
                put(&c.root, "/var/lib/sbctl/keys/db/db.key", b"-----BEGIN TSS2 PRIVATE KEY-----");
            },
            "the signing key is in the TPM or on a security key",
        ),
        (
            "the EFI partition isn't mounted",
            "y",
            &|c| {
                put(&c.root, "/etc/fstab", b"UUID=1 /boot vfat rw 0 2\nUUID=2 /efi vfat rw 0 2\n");
                c.away.set(Some("/efi"));
            },
            "/efi isn't mounted",
        ),
        (
            "the EFI partition isn't mounted at a start",
            "y",
            &|c| put(&c.root, "/etc/fstab", b"UUID=1 /boot vfat rw 0 2\nUUID=2 /efi vfat rw,noauto 0 2\n"),
            "/etc/fstab has noauto for /efi",
        ),
        ("a rollback waits", "y", &|c| put(&c.root, PENDING, b"the rollback"), "restart first: the rollback is waiting"),
        ("no room", "y", &|c| c.size.set(10), "couldn't make /boot/EFI/Linux/labyrinth-linux-cachyos.efi again: "),
        ("an older version runs", "y", &|c| put(&c.root, "/proc/cmdline", OLDER.as_bytes()), "you're using a restore point. Start your computer normally first"),
        ("GRUB", "y", &|c| fs::remove_file(at(&c.root, "/etc/kernel/cmdline")).unwrap(), "this system starts through GRUB"),
        ("nothing can be signed", "y", &|c| c.unsignable.set(Some("")), "can't sign anything with the current keys (tried with "),
        // (sbctl's list as a power cut leaves it. sbctl takes an empty one, and what gives the firmware the keys does not)
        ("half a list", "y", &|c| list(c, &read(&c.root, FILES_JSON)[..60]), "/var/lib/sbctl/files.json, sbctl's list of what it signs, is"),
        ("an empty list", "y", &|c| list(c, b""), "/var/lib/sbctl/files.json, sbctl's list of what it signs, is"),
        ("a list with nothing in it", "y", &|c| list(c, b"{}"), "/var/lib/sbctl/files.json, sbctl's list of what it signs, is"),
        (
            "a program of sbctl's list that is gone",
            "y",
            &|c| fs::remove_file(at(&c.root, FWUPD)).unwrap(),
            "/usr/lib/fwupd/efi/fwupdx64.efi, which is in sbctl's list: No such file or directory (os error 2). If you don't need that file anymore",
        ),
        (
            "a damaged program of sbctl's list",
            "y",
            &|c| put(&c.root, FWUPD, b""),
            "/usr/lib/fwupd/efi/fwupdx64.efi, which is in sbctl's list: it's damaged. To restore it: run0 pacman -S fwupd-efi",
        ),
        (
            "a program of sbctl's list that cannot be signed",
            "y",
            &|c| {
                let mut odd = vec![];
                pe::write(&pe::tests::stub(), &[(".never", pe::Source::Bytes(b"x".to_vec()))], &mut odd).unwrap();
                in_place(c, "/opt/odd.efi", &odd);
            },
            "/opt/odd.efi, which is in sbctl's list: it can't be signed (it is of another kind). If you don't need that file anymore",
        ),
        (
            "no room beside an image of somebody's own in sbctl's list",
            "y",
            &|c| {
                in_place(c, "/boot/EFI/Linux/mine.efi", &program(&"mine".repeat(2_000_000)));
                c.size.set(c.used() + 7_000_000);
            },
            "/boot/EFI/Linux/mine.efi, which is in sbctl's list: signing it takes another 10 MB on /boot, which has 7 MB free. Free up space there.",
        ),
        (
            "the update of a kernel was cut short",
            "y",
            &|c| {
                let (base, version) = boot::kernels(&c.root).remove(0);
                in_the_database(&c.root, &base, &version);
                put(&c.root, &format!("/usr/lib/modules/{version}/pkgbase"), b"");
            },
            "an update isn't finished. Let it finish, or, if it was interrupted: run0 labyrinth-package-hold repair",
        ),
        (
            "an update was cut short, and no kernel is left",
            "y",
            &|c| {
                for (base, version) in boot::kernels(&c.root) {
                    in_the_database(&c.root, &base, &version);
                    fs::remove_dir_all(at(&c.root, &format!("/usr/lib/modules/{version}"))).unwrap();
                }
            },
            "an update isn't finished. ",
        ),
        (
            "no image where the program that gives the firmware the keys looks",
            "y",
            &|c| {
                fs::remove_dir_all(at(&c.root, "/boot/EFI/Linux")).unwrap();
                for (base, _) in boot::kernels(&c.root) {
                    put(&c.root, &format!("/etc/mkinitcpio.d/{base}.preset"), b"PRESETS=('default')\ndefault_uki=\"/efi/EFI/Linux/a.efi\"\n");
                }
            },
            "the program that gives the keys to the firmware needs the image of a kernel in /boot/EFI/Linux",
        ),
        ("systemd-boot is damaged", "y", &damaged, &format!("{PROGRAM} is damaged. To restore it: run0 pacman -S systemd")),
        (
            "systemd-boot and its signed copy are empty",
            "y",
            &|c| [PROGRAM, PROGRAM_SIGNED].iter().for_each(|file| put(&c.root, file, b"")),
            &format!("{PROGRAM} is damaged. To restore it: run0 pacman -S systemd"),
        ),
    ];
    for (what, answer, with, why) in cases {
        let mut c = Computer::new();
        with(&mut c);
        let before = c.all();
        let (code, said) = c.change(answer);
        let said = said.trim_start_matches("the keys stay as they are: ");
        assert!(code == 1 && said.starts_with(why), "{what}: {code} {said}");
        assert!(c.all() == before, "{what}");
    }
    // pacman works
    let c = Computer::new();
    put(&c.root, "/var/lib/pacman/db.lck", b"");
    let lock = fs::File::open(at(&c.root, "/var/lib/pacman/db.lck")).unwrap();
    let (code, said) = c.change("y");
    drop(lock);
    assert!(code == 1 && said.starts_with("nothing was changed: apps are being installed or updated right now. Run this again"), "{said}");
}

/// The keys are gone or damaged, and the firmware has none: no other run of this can help, so none is asked for.
#[test]
fn without_keys_to_go_on_with_it_does_not_say_to_run_it_again() {
    let c = Computer::new();
    fs::remove_dir_all(at(&c.root, "/var/lib/sbctl/keys")).unwrap();
    put(&c.root, "/proc/self/mountinfo", b"32 29 0:30 /@ / rw - btrfs /dev/vda2 rw\n");
    put(&c.root, SETUP_MODE, &[6, 0, 0, 0, 1]);
    let (code, said) = c.change("y");
    assert!(code == 1 && said.contains("nothing can be signed") && !said.to_lowercase().contains("run this again"), "{said}");
    // (nor with damaged ones)
    keys_in(&at(&c.root, keys::DIR), 1);
    fs::remove_file(at(&c.root, "/var/lib/sbctl/keys/db/db.key")).unwrap();
    put(&c.root, "/var/lib/sbctl/keys/db/db.key", b"half");
    let (code, said) = c.change("y");
    assert!(code == 1 && said.contains("damaged") && !said.to_lowercase().contains("run this again"), "{said}");
}

impl Computer {
    /// As it is once its keys are lost and somebody has cleared those of the firmware. ALL: it never had any.
    fn without_keys(&self, all: bool) {
        put(&self.root, "/proc/self/mountinfo", b"32 29 0:30 /@ / rw - btrfs /dev/vda2 rw\n");
        put(&self.root, SETUP_MODE, &[6, 0, 0, 0, 1]);
        put(&self.root, FIRMWARE_DB, b"");
        if all {
            fs::remove_dir_all(at(&self.root, keys::DIR)).unwrap();
            fs::remove_file(at(&self.root, SIGNED_WITH)).unwrap();
            put(&self.root, "/opt/mine.efi", &signed(program("mine"), &pair(2).1));
        } else {
            fs::remove_dir_all(at(&self.root, &format!("{}/keys", keys::DIR))).unwrap();
            fs::rename(at(&self.root, SIGNED_WITH), at(&self.root, keys::AWAY)).unwrap();
        }
    }
}

/// The first keys of a system that lost its own, or whose install set no Secure Boot up: the next start gives them to the firmware.
#[test]
fn a_system_without_keys_gets_some() {
    for all in [false, true] {
        let c = Computer::new();
        c.without_keys(all);
        put(&c.root, "/boot/EFI/fedora/grubx64.efi", b"MZ");
        let (code, said) = c.change("y");
        assert_eq!(code, 0, "{all}: {said}");
        let asked = c.asked.borrow().clone();
        assert!(asked.contains("gives them to the firmware, which has none.") && asked.contains("partition (fedora). With"), "{asked}");
        assert!(c.has_keys(2) && c.unsigned(2).is_empty(), "{all}: {:?}", c.unsigned(2));
        assert_eq!(read(&c.root, MARKER), marker_text("/boot").as_bytes());
        assert_eq!(
            (read(&c.root, SIGNED_WITH), sh::exists(&at(&c.root, keys::AWAY))),
            (read(&c.root, "/var/lib/sbctl/keys/db/db.pem"), false)
        );
        assert!(sbctl::files(&String::from_utf8(read(&c.root, FILES_JSON)).unwrap()).contains(&PROGRAM.to_string()));
        assert_eq!(c.ran.borrow().iter().any(|line| line.starts_with("sbctl sign -s")), all, "a good list stays");
        c.enrolled(2);
        // (between the two restarts: they are not the first ones any more)
        c.change("n");
        assert!(c.asked.borrow().contains("to the firmware in place of the old ones."), "{}", c.asked.borrow());
        assert_eq!(keys::after_a_change(&c.root), ["the firmware has the Secure Boot keys"]);
        assert!(!sh::exists(&at(&c.root, keys::OLD)));
        // a rollback to a version from before them, which has no certificate, or the one of the keys that were lost
        fs::remove_file(at(&c.root, SIGNED_WITH)).unwrap();
        put(&c.root, keys::AWAY, b"another");
        assert_eq!(keys::after_a_change(&c.root), [""; 0]);
        assert_eq!(
            (read(&c.root, SIGNED_WITH), sh::exists(&at(&c.root, keys::AWAY))),
            (read(&c.root, "/var/lib/sbctl/keys/db/db.pem"), false)
        );
        // from then on they are changed as others are
        c.next.set(1);
        // (sbctl's first list has only what the command put there)
        put(&c.root, "/opt/mine.efi", &signed(program("mine"), &pair(1).1));
        let (code, said) = c.change("y");
        assert!(code == 0 && c.has_keys(1) && c.unsigned(1).is_empty(), "{all}: {said} {:?}", c.unsigned(1));
    }
}

/// A run that stops goes on with the keys that it made: what somebody signs in between stays signed.
#[test]
fn a_system_without_keys_gets_them_once() {
    let c = Computer::new();
    c.without_keys(false);
    put(&c.root, FILES_JSON, b"{\"half");
    put(&c.root, "/boot/EFI/Linux/mine.efi", &program("mine"));
    let (code, said) = c.change("y");
    assert!(code == 1 && said.contains("not signed with the new keys: /boot/EFI/Linux/mine.efi. ") && said.ends_with(ONCE_MORE), "{said}");
    assert!(c.has_keys(2) && !sh::exists(&at(&c.root, MARKER)));
    put(&c.root, "/boot/EFI/Linux/mine.efi", &signed(program("mine"), &pair(2).1));
    c.next.set(3);
    let (code, said) = c.change("y");
    assert!(code == 0 && !said.contains("made new keys") && c.has_keys(2), "{said}");
    // the power went before they were there
    let c = Computer::new();
    c.without_keys(false);
    *c.fails.borrow_mut() = "sbctl --disable-landlock create-keys";
    let (code, said) = c.change("y");
    assert!(code == 1 && said.starts_with("sbctl didn't make new keys"), "{said}");
    *c.fails.borrow_mut() = "nothing";
    // somebody puts keys there by hand after that: they are not the ones that were to be made, also where those had their mark already
    keys_in(&at(&c.root, "/run/made"), 3);
    put(&c.root, &format!("{}/first.pem", keys::OLD), &read(&c.root, "/run/made/keys/db/db.pem"));
    let list = read(&c.root, FILES_JSON);
    keys_in(&at(&c.root, keys::DIR), 1);
    put(&c.root, FILES_JSON, &list);
    let (code, said) = c.change("y");
    assert!(code == 0 && said.contains("made new keys") && c.has_keys(2), "{said}");
}

/// fwupd's program is signed also when it came while there were no keys, or a run was cut short right before it.
#[test]
fn a_list_without_fwupd_gets_it() {
    let c = Computer::new();
    c.without_keys(false);
    put(&c.root, FILES_JSON, format!(r#"{{"{PROGRAM}":{{"file":"{PROGRAM}","output_file":"{PROGRAM_SIGNED}"}}}}"#).as_bytes());
    fs::remove_file(at(&c.root, &format!("{FWUPD}.signed"))).unwrap();
    let (code, said) = c.change("y");
    assert!(code == 0 && pe::signed_with(&at(&c.root, &format!("{FWUPD}.signed")), &pair(2).1), "{said}");
}

/// Nobody is told to clear the firmware's keys for a system that cannot have any, and the disk gets nothing before the answer.
#[test]
fn a_disk_is_looked_at_before_the_first_keys() {
    let c = Computer::new();
    c.without_keys(true);
    c.own.set(|_, _| Err("it was written to".into()));
    assert_eq!(c.change("n"), (1, "nothing was changed".into()));
    let before = c.all();
    let (code, said) = c.change("y");
    assert!(code == 1 && said.starts_with("nothing was changed: it was written to") && c.all() == before, "{said}");
    c.would_own.set(|_, _| Err("the encrypted disk has ext4 on it".into()));
    put(&c.root, SETUP_MODE, &[6, 0, 0, 0, 0]);
    assert_eq!(c.change("y"), (1, "the keys stay as they are: the encrypted disk has ext4 on it".into()));
}

/// Another system's images on an EFI partition of its own are named, where none of this one's are.
#[test]
fn another_system_on_the_efi_partition_is_named() {
    let c = Computer::new();
    c.without_keys(true);
    put(&c.root, "/boot/EFI/Linux/other/arch.efi", b"MZ");
    assert_eq!(super::super::new_keys::other_loaders(&c.root, &[]), [""; 0]);
    put(&c.root, "/etc/fstab", b"UUID=1 /boot vfat rw 0 2\nUUID=2 /efi vfat rw 0 2\n");
    put(&c.root, "/efi/EFI/Linux/arch.efi", b"MZ");
    put(&c.root, "/efi/EFI/Microsoft/Boot/bootmgfw.efi", b"MZ");
    fs::create_dir_all(at(&c.root, "/efi/EFI/empty")).unwrap();
    assert_eq!(super::super::new_keys::other_loaders(&c.root, &[]), ["Linux"]);
    assert_eq!(c.change("n").0, 1);
    assert!(c.asked.borrow().contains("on the EFI partition (Linux). With"), "{}", c.asked.borrow());
    // one that a preset of this system makes there is its own, and has to be signed by hand
    let preset = b"PRESETS=('default' 'fallback')\ndefault_uki=\"/efi/EFI/Linux/arch.efi\"\nfallback_uki='/efi/EFI/Linux/arch-fallback.efi' # more\n\
                   #old_uki=/efi/EFI/Linux/old.efi\nother_uki=\"/efi/EFI/Linux/$name.efi\"\n";
    put(&c.root, "/efi/EFI/Linux/arch-fallback.efi", b"MZ");
    put(&c.root, "/etc/mkinitcpio.d/linux-mine.preset", preset);
    put(&c.root, "/usr/lib/modules/6.19.1-mine/pkgbase", b"linux-mine\n");
    put(&c.root, "/usr/lib/modules/6.19.1-mine/vmlinuz", &boot::test_kernel("6.19.1-mine"));
    assert_eq!(c.change("n").0, 1);
    let asked = c.asked.borrow();
    assert!(!asked.contains("other boot loaders") && asked.contains("/efi/EFI/Linux/arch.efi"), "{asked}");
    assert!(asked.contains("/efi/EFI/Linux/arch-fallback.efi"), "{asked}");
    let all = ["/efi/EFI/Linux/arch.efi", "/efi/EFI/Linux/arch-fallback.efi"];
    assert_eq!(boot::named_images(&c.root, "linux-mine"), all);
}

/// What sbctl signs in its own place, a program for 32-bit firmware among it: signed, with the mode that it had.
#[test]
fn what_is_signed_in_its_own_place_stays_what_it_was() {
    use std::os::unix::fs::PermissionsExt;
    let c = Computer::new();
    let tester = "/boot/memtest86+/memtest86ia32.efi";
    put(&c.root, tester, &pe::tests::stub_32());
    listed(&c, tester);
    fs::set_permissions(at(&c.root, "/opt/mine.efi"), fs::Permissions::from_mode(0o600)).unwrap();
    let (code, said) = c.change("y");
    assert_eq!(code, 0, "{said}");
    let new = pair(2).1;
    assert!(pe::signed_with(&at(&c.root, tester), &new) && pe::signed_with(&at(&c.root, "/opt/mine.efi"), &new));
    assert_eq!(fs::metadata(at(&c.root, "/opt/mine.efi")).unwrap().permissions().mode() & 0o7777, 0o600);
    // (one that is signed already needs no room in another run, whatever stopped this one)
    let image = "/boot/EFI/Linux/mine.efi";
    put(&c.root, image, &signed(program(&"mine".repeat(2_000_000)), &new));
    listed(&c, image);
    fs::remove_file(at(&c.root, MARKER)).unwrap();
    c.size.set(c.used() + 7_000_000);
    let (_, said) = c.change("y");
    assert!(!said.contains("signing it takes another"), "{said}");
    put(&c.root, image, &signed(program(&"mine".repeat(2_000_000)), &pair(1).1));
    assert!(c.change("y").1.contains("signing it takes another "));
}

/// What became so while the question stood there.
#[test]
fn it_looks_once_more_after_the_answer() {
    let c = Computer::new();
    let (mut code, before) = (9, c.all());
    let ask = |_: &str| {
        put(&c.root, PENDING, b"the rollback");
        "y".to_string()
    };
    let said = c.keeper(&mut |k| code = k.new_keys(&|argv| c.run(argv), &ask)).join("\n");
    assert!(code == 1 && said.starts_with("the keys stay as they are: restart first: the rollback is waiting"), "{said}");
    fs::remove_file(at(&c.root, PENDING)).unwrap();
    assert!(c.all() == before && !c.ran.borrow().iter().any(|l| l.starts_with("sbctl")));
}

/// The EFI partition beside /boot: systemd-boot is there, and goes away under a run that was cut short.
#[test]
fn the_efi_partition_beside_boot() {
    let c = Computer::new();
    put(&c.root, "/etc/fstab", b"UUID=1 /boot vfat rw 0 2\nUUID=2 /efi vfat rw 0 2\n");
    fs::create_dir_all(at(&c.root, "/efi/EFI")).unwrap();
    for folder in ["systemd", "BOOT"] {
        fs::rename(at(&c.root, &format!("/boot/EFI/{folder}")), at(&c.root, &format!("/efi/EFI/{folder}"))).unwrap();
    }
    let (code, said) = c.change("y");
    assert_eq!(code, 0, "{said}");
    for file in ON_ESP {
        assert!(pe::signed_with(&at(&c.root, &file.replace("/boot/", "/efi/")), &pair(2).1), "{file}");
    }
    assert_eq!(read(&c.root, MARKER), b"loader=systemd-boot\nesp=/efi\n");
    fs::remove_file(at(&c.root, MARKER)).unwrap();
    c.away.set(Some("/efi"));
    let (code, said) = c.change("y");
    assert!(code == 1 && said.contains(&format!("/efi isn't mounted{ONCE_MORE}")), "{said}");
}

const TPM: &str = r#"{"keyslots":{"1":{}},"tokens":{"0":{"type":"systemd-tpm2","keyslots":["1"],"tpm2-pcrs":[7]}}}"#;

#[test]
fn a_disk_that_the_tpm_opens() {
    let say = "The TPM might not unlock /dev/vda2 by itself anymore";
    let slots = |tokens: &str| format!(r#"{{"keyslots":{{"0":{{}},"1":{{}}}},"tokens":{{{tokens}}}}}"#);
    for (header, told) in [
        (slots(r#""0":{"type":"systemd-tpm2","keyslots":["1"],"tpm2-pcrs":[7]}"#), true),
        (slots(r#""0":{"type":"systemd-tpm2","keyslots":["1"],"tpm2-pcrs":[0,2]}"#), false),
        (slots(r#""0":{"type":"systemd-tpm2","keyslots":["1"],"tpm2-pcrs":[],"tpm2_pcrlock":true}"#), true),
        (slots(r#""0":{"type":"systemd-tpm2","keyslots":["1"]}"#), true),
        (slots(r#""0":{"type":"systemd-tpm2","keyslots":["1"],"tpm2-pcrs":[],"tpm2_pubkey_pcrs":[7,11]}"#), true),
        (slots(r#""0":{"type":"systemd-tpm2","keyslots":["1"],"tpm2-pcrs":[],"tpm2_pubkey_pcrs":[11]}"#), false),
        (slots(r#""0":{"type":"clevis","keyslots":["1"]}"#), true),
        (slots(r#""0":{"type":"systemd-recovery","keyslots":["1"]}"#), false),
        (slots(""), false),
    ] {
        let c = Computer { header, ..Computer::new() };
        assert_eq!(c.change("n").0, 1);
        assert_eq!(c.asked.borrow().contains(say), told, "{}", c.header);
        assert!(!c.asked.borrow().contains("Can't tell whether the TPM"));
        // the keys are cleared by hand first
        put(&c.root, FIRMWARE_DB, b"\x07\0\0\0the maker's");
        let may = "run this again. The start after that might ask for the password or the recovery key of /dev/vda2, so make sure you \
                   know one of them first";
        assert_eq!(c.change("y").1.ends_with(may), told, "{}", c.header);
    }
    // LUKS 1
    let c = Computer { header: "Dump operation is not supported for this device type.\n".into(), ..Computer::new() };
    assert_eq!(c.change("n").0, 1);
    let asked = c.asked.borrow().clone();
    assert!(asked.contains("- Can't tell whether the TPM unlocks /dev/vda2. ") && !asked.contains(say), "{asked}");
    // nothing but the TPM opens it: the command that works for what asks the TPM
    let only = |kind: &str| TPM.replace("systemd-tpm2", kind);
    for (kind, key) in [
        ("systemd-tpm2", "run0 systemd-cryptenroll --unlock-tpm2-device=auto --recovery-key /dev/vda2"),
        (
            "clevis",
            "run0 systemd-cryptenroll --recovery-key /dev/vda2, which asks for what `run0 clevis luks pass -d /dev/vda2 -s 1` prints",
        ),
    ] {
        let said = Computer { header: only(kind), ..Computer::new() }.change("y").1;
        assert!(said.ends_with(key), "{said}");
    }
}

/// The step that fails, or the last one before the power goes: another run makes it whole, with the keys that the first one made.
#[test]
fn a_run_that_was_cut_short_is_gone_on_with() {
    for fails in ["sbctl --disable-landlock create-keys", "an image cannot be signed"] {
        let c = Computer::new();
        *c.fails.borrow_mut() = fails;
        c.unsignable.set((!fails.contains("create")).then_some(".linux"));
        let (code, said) = c.change("y");
        let open = "The firmware has no keys now, so your computer starts anything until it has some again";
        assert!(code == 1 && said.ends_with(open), "{fails}: {said}");
        // the next one is refused, or answered with no
        assert!(c.change("").1.ends_with(&format!("nothing was changed. {open}")), "{fails}");
        assert!(c.asked.borrow().contains(
            "- The firmware has no keys now, so your computer starts anything, even something that somebody \
                                           else changed"
        ));
        put(&c.root, PENDING, b"the rollback");
        assert!(c.change("y").1.ends_with(open), "{fails}");
        fs::remove_file(at(&c.root, PENDING)).unwrap();
        // or given in an older version, which has an empty folder in the place of the keys
        let (line, dir) = (read(&c.root, "/proc/cmdline"), at(&c.root, keys::DIR));
        put(&c.root, "/proc/cmdline", OLDER.as_bytes());
        fs::rename(&dir, format!("{dir}.away")).unwrap();
        assert!(c.change("y").1.ends_with(&format!("you're using a restore point. Start your computer normally first. {open}")), "{fails}");
        fs::rename(format!("{dir}.away"), &dir).unwrap();
        put(&c.root, "/proc/cmdline", &line);
        assert!(!sh::exists(&at(&c.root, MARKER)), "{fails}");
        let made = c.has_keys(2);
        assert_eq!(made, !fails.contains("create"), "{fails}");
        *c.fails.borrow_mut() = "nothing";
        c.unsignable.set(None);
        c.next.set(3);
        let (code, said) = c.change("y");
        assert_eq!(code, 0, "{fails}: {said}");
        let n = if made { 2 } else { 3 };
        assert!(c.has_keys(n) && c.unsigned(n).is_empty() && sh::exists(&at(&c.root, MARKER)), "{fails}");
        assert_eq!(sbctl::certificate_in(&at(&c.root, keys::OLD)), Some(pair(1).1), "{fails}");
        assert_eq!(c.ran.borrow().iter().filter(|l| *l == "sbctl reset").count(), 1, "{fails}: the firmware was in its setup mode");
        // once more, before the restart: nothing else is made
        assert_eq!(c.change("y").0, 0);
        assert!(c.has_keys(n) && sh::exists(&at(&c.root, MARKER)));
        assert_eq!(c.change(""), (1, "nothing was changed".into()), "the next start gives the firmware the keys");
        // that start has come, and did not
        put(&c.root, "/proc/stat", b"cpu 1 2\nbtime 99999999999\nprocesses 5\n");
        assert!(c.change("").1.ends_with(open), "{fails}");
        fs::remove_file(at(&c.root, "/proc/stat")).unwrap();
        // through, and changed once more before a start has taken the old ones away
        c.enrolled(n);
        c.next.set(4);
        assert_eq!(c.change("y").0, 0);
        assert!(c.has_keys(4) && c.unsigned(4).is_empty());
        assert_eq!(sbctl::certificate_in(&at(&c.root, keys::OLD)), Some(pair(n).1));
    }
}

const ONCE_MORE: &str = ". Fix that and run this again. Only then does the firmware get the new keys at the next start. The firmware has \
                         no keys now, so your computer starts anything until it has some again";

/// The firmware has no keys any more, and something keeps it from getting the new ones.
#[test]
fn what_is_not_signed_is_named_and_the_command_has_to_run_again() {
    // an image of somebody's own where the menu finds it: the question has it too
    let c = Computer::new();
    assert_eq!(c.change("").1, "nothing was changed");
    assert!(!c.asked.borrow().contains("isn't signed by anything here"), "{}", c.asked.borrow());
    put(&c.root, "/boot/EFI/Linux/mine.efi", &signed(program("mine"), &pair(1).1));
    let (code, said) = c.change("y");
    assert!(
        c.asked.borrow().contains("- Some of what's in the boot menu isn't signed by anything here: /boot/EFI/Linux/mine.efi. "),
        "{}",
        c.asked.borrow()
    );
    let own = "sign it (run0 sbctl sign FILE), or remove it if you know that your computer starts without it";
    assert!(said.ends_with(&format!("{own}{ONCE_MORE}")), "{said}");
    assert!(
        code == 1
            && said.contains(
                "not signed with the new keys: /boot/EFI/Linux/mine.efi. For anything that is made here, the \
                                        reason is shown above"
            ),
        "{said}"
    );
    assert!(!sh::exists(&at(&c.root, MARKER)));
    // signed as it says: the question does not name it again
    put(&c.root, "/boot/EFI/Linux/mine.efi", &signed(program("mine"), &pair(2).1));
    assert_eq!(c.change("y").0, 0);
    assert!(!c.asked.borrow().contains("isn't signed by anything here"), "{}", c.asked.borrow());
    // the firmware has these keys, and they are to be changed once more: then it has to be signed again
    c.enrolled(2);
    assert_eq!(c.change("").0, 1);
    assert!(c.asked.borrow().contains("isn't signed by anything here: /boot/EFI/Linux/mine.efi"), "{}", c.asked.borrow());
    // one in sbctl's list is signed
    let c = Computer::new();
    put(&c.root, "/boot/EFI/Linux/mine.efi", &signed(program("mine"), &pair(1).1));
    let list = String::from_utf8(read(&c.root, FILES_JSON)).unwrap().replace("/opt/mine.efi", "/boot/EFI/Linux/mine.efi");
    put(&c.root, FILES_JSON, list.as_bytes());
    assert_eq!(c.change("y").0, 0);
    assert!(
        !c.asked.borrow().contains("isn't signed by anything here")
            && pe::signed_with(&at(&c.root, "/boot/EFI/Linux/mine.efi"), &pair(2).1)
    );
    // the firmware's own copy is another system's: nothing of ours goes there
    let c = Computer::new();
    put(&c.root, ON_ESP[1], b"MZ Windows");
    assert_eq!(c.change("y").0, 0);
    assert_eq!(read(&c.root, ON_ESP[1]), b"MZ Windows");
    // also when somebody has signed it with the keys of this system: sbctl's list has it, or it is named
    for listed in [false, true] {
        let c = Computer::new();
        let mut other = pe::tests::stub();
        sign_with(&mut other, &pair(1).1);
        put(&c.root, ON_ESP[1], &other);
        if listed {
            let list = String::from_utf8(read(&c.root, FILES_JSON)).unwrap().replace("/opt/mine.efi", ON_ESP[1]);
            put(&c.root, FILES_JSON, list.as_bytes());
        }
        let (code, said) = c.change("y");
        assert_eq!(code, 0, "{said}");
        let now = read(&c.root, ON_ESP[1]);
        assert!(pe::same_or_signed(&other, &now) && pe::signed_with(&at(&c.root, ON_ESP[1]), &pair(2).1) == listed, "{listed}");
        assert_eq!(said.contains(&format!("{} isn't from this system, so it stays as it is. ", ON_ESP[1])), !listed, "{said}");
    }
    // the memory tester that is not its package's
    let c = Computer::new();
    put(&c.root, MEMTEST, &signed(program("memtest"), &pair(1).1));
    assert!(c.change("y").1.contains(MEMTEST));
}

/// Signing stops to work in the middle: what starts the computer stays as it is, the older versions too, and nobody is told to delete it.
#[test]
fn what_starts_the_computer_stays_when_it_cannot_be_signed() {
    for (section, named) in [(".sdmagic", ON_ESP[0]), (".linux", MAIN)] {
        let c = Computer::new();
        let (loaders, versions) = (ON_ESP.map(|file| read(&c.root, file)), tree(&at(&c.root, "/boot/snapshots")));
        let image = read(&c.root, MAIN);
        // (the signed copy is damaged as well: it may not go onto the EFI partition)
        if section == ".sdmagic" {
            put(&c.root, PROGRAM_SIGNED, b"");
        }
        c.unsignable.set(Some(section));
        let (code, said) = c.change("y");
        assert!(code == 1 && said.contains("couldn't open database") && said.ends_with(ONCE_MORE), "{section}: {said}");
        assert!(!said.contains("delete"), "{section}: {said}");
        assert_eq!(tree(&at(&c.root, "/boot/snapshots")), versions, "{section}: {said}");
        assert!(c.has_keys(2) && !sh::exists(&at(&c.root, MARKER)), "{section}");
        match section {
            ".sdmagic" => {
                assert!(ON_ESP.map(|file| read(&c.root, file)) == loaders, "the EFI partition");
                assert!(said.contains(&format!("{PROGRAM_SIGNED} is damaged or isn't signed with the new keys, so ")), "{said}");
            }
            _ => {
                assert!(read(&c.root, MAIN) == image, "the image");
                let (_, not) = said.split_once("not signed with the new keys: ").unwrap();
                assert!(not.starts_with(named) && !not.contains("/boot/snapshots"), "{said}");
            }
        }
        // it works again
        c.unsignable.set(None);
        let (code, said) = c.change("y");
        assert_eq!(code, 0, "{section}: {said}");
        assert!(c.has_keys(2) && c.unsigned(2).is_empty(), "{section}: {:?}", c.unsigned(2));
    }
}

/// The copies on the EFI partition are damaged, though their signature is the right one: they are written again.
#[test]
fn a_damaged_loader_on_the_efi_partition_is_written_again() {
    let c = Computer::new();
    c.unsignable.set(Some(".linux"));
    assert_eq!(c.change("y").0, 1);
    c.unsignable.set(None);
    let whole = read(&c.root, ON_ESP[0]);
    let mut cut = whole.clone();
    let end = cut.windows(4).position(|w| w == b"####").unwrap();
    cut[end..end + 20].fill(0);
    put(&c.root, ON_ESP[0], &cut);
    assert!(pe::signed_with(&at(&c.root, ON_ESP[0]), &pair(2).1));
    let (code, said) = c.change("y");
    assert!(code == 0 && read(&c.root, ON_ESP[0]) == whole, "{said}");
}

/// The first run was cut short while sbctl wrote its list: the next one is refused, and says that it has to run again after that.
#[test]
fn a_refusal_in_the_middle_of_a_change_says_to_run_it_again() {
    let c = Computer::new();
    let list = read(&c.root, FILES_JSON);
    c.unsignable.set(Some(".linux"));
    assert_eq!(c.change("y").0, 1);
    c.unsignable.set(None);
    put(&c.root, FILES_JSON, &list[..60]);
    let (code, said) = c.change("y");
    assert!(code == 1 && said.starts_with("the keys stay as they are: ") && said.ends_with(ONCE_MORE), "{said}");
    put(&c.root, FILES_JSON, &list);
    assert_eq!(c.change("y").0, 0);
    // (nothing had begun, or the marker is there)
    put(&c.root, PENDING, b"the rollback");
    assert!(!c.change("y").1.contains("run this again. Only then"));
}

/// The one image of the system is somebody's own, by a preset that cannot be read: an older version stays as long as it is not signed.
#[test]
fn older_versions_stay_while_an_image_of_somebody_s_own_is_not_signed() {
    let c = Computer::new();
    for (base, _) in boot::kernels(&c.root) {
        put(&c.root, &format!("/etc/mkinitcpio.d/{base}.preset"), b"PRESETS=('mine')\nmine_uki=\"$esp/EFI/Linux/mine.efi\"\n");
        fs::remove_file(at(&c.root, &boot::main_uki("labyrinth", &base))).unwrap();
    }
    put(&c.root, "/boot/EFI/Linux/mine.efi", &signed(program("mine"), &pair(1).1));
    // (they have no room to be made anew)
    c.size.set(c.used());
    let versions = || [tree(&at(&c.root, "/boot/snapshots")), names(&at(&c.root, ENTRIES))];
    let before = versions();
    let (code, said) = c.change("y");
    assert!(code == 1 && said.contains("not signed with the new keys: /boot/EFI/Linux/mine.efi. "), "{said}");
    assert!(versions() == before && !before[0].is_empty() && c.unsigned(2).iter().any(|f| f.contains("/snapshots/")), "{said}");
}

/// sbctl has taken the firmware's keys out, and the firmware shows it only after a restart.
#[test]
fn a_firmware_that_shows_its_setup_mode_late() {
    let c = Computer::new();
    c.late.set(true);
    let (code, said) = c.change("y");
    assert!(code == 1 && said.starts_with("sbctl says that it removed the keys from the firmware") && !said.contains("hanged"), "{said}");
    assert!(c.has_keys(1) && c.unsigned(1).is_empty());
    put(&c.root, SETUP_MODE, &[6, 0, 0, 0, 1]);
    assert_eq!(c.change("y").0, 0);
    assert!(c.has_keys(2) && c.unsigned(2).is_empty());
}

/// One of the older versions cannot be made anew: it is not in the menu then, and the rest is done.
#[test]
fn an_older_version_that_cannot_be_signed_leaves_the_menu() {
    let c = Computer::new();
    fs::remove_file(at(&c.root, "/.snapshots/3/snapshot/usr/lib/modules/6.12.3-1-lts/vmlinuz")).unwrap();
    put(&c.root, "/.snapshots/3/snapshot/usr/lib/modules/6.18.3-1-cachyos/vmlinuz", b"cut");
    let (code, said) = c.change("y");
    assert_eq!(code, 0, "{said}");
    assert!(c.unsigned(2).is_empty(), "{:?}", c.unsigned(2));
    assert_eq!(tree(&at(&c.root, "/boot/snapshots")), ["5-linux-cachyos-lts.efi", "5-linux-cachyos.efi"]);
    assert!(!entries(&c.root).iter().any(|e| e.contains("snapshot-3")));
}

/// /boot has no room for the new images beside the ones from before: they are made once those are gone, and not at the next start, while
/// the files are checked.
#[test]
fn older_versions_without_room_beside_the_old_ones() {
    let c = Computer::new();
    let images = tree(&at(&c.root, "/boot/snapshots"));
    let size = |f: &String| fs::metadata(at(&c.root, &format!("/boot/snapshots/{f}"))).unwrap().len();
    let largest = images.iter().map(size).max().unwrap();
    let id = boot::os_id(&c.root).unwrap();
    c.size.set(c.used() + boot::MORE + boot::reserve(&c.root, &id, largest));
    let (code, said) = c.change("y");
    assert_eq!(code, 0, "{said}");
    assert!(said.contains(" keeps its current image for now: ") && said.contains("its image isn't signed with the new keys"), "{said}");
    assert!(c.unsigned(2).is_empty(), "{:?}", c.unsigned(2));
    let left = tree(&at(&c.root, "/boot/snapshots"));
    assert!(!left.is_empty(), "{said}");
    // the next start finds nothing to do
    let before = c.all();
    c.keeper(&mut |k| assert!(k.sync()));
    assert!(c.all() == before);
}

/// The image of a kernel that was removed is there still, since no other one was as it should be then: it goes, and is not in the way.
#[test]
fn the_image_of_a_kernel_that_is_gone_goes() {
    let c = Computer::new();
    let other = MAIN.replace("cachyos.efi", "other.efi");
    boot::test_system(&c.root, "labyrinth", &[("linux-other", "6.12.1-1-other")]);
    c.keeper(&mut |k| assert_eq!(k.check(), 0));
    assert!(sh::exists(&at(&c.root, &other)));
    fs::remove_dir_all(at(&c.root, "/usr/lib/modules/6.12.1-1-other")).unwrap();
    let (code, said) = c.change("y");
    assert_eq!(code, 0, "{said}");
    assert!(said.contains(&format!("removed {other}: the kernel isn't installed anymore")) && !sh::exists(&at(&c.root, &other)), "{said}");
}

/// An image of an older version that was cut short before the restart is an empty file. What gives the firmware the keys looks at each
/// image once, and the check goes before it.
#[test]
fn the_start_that_enrolls_the_keys_finds_no_image_that_was_cut_short() {
    let c = Computer::new();
    let empty = "/boot/snapshots/9-linux-cachyos.efi";
    let unit = "labyrinth-boot-keeper.service.d/50-labyrinth-enroll.conf";
    let waits = || generator_drop_ins(&c.root, NORMAL).into_iter().find(|(file, _)| file == unit).map(|(_, text)| text);
    put(&c.root, empty, b"");
    c.keeper(&mut |k| assert_eq!(k.check(), 0));
    assert!(sh::exists(&at(&c.root, empty)), "a start does not wait for that");
    assert_eq!(waits(), None);
    fs::remove_file(at(&c.root, empty)).unwrap();
    assert_eq!(c.change("y").0, 0);
    put(&c.root, empty, b"");
    c.keeper(&mut |k| assert_eq!(k.check(), 0));
    assert!(!sh::exists(&at(&c.root, empty)) && c.unsigned(2).is_empty());
    // and nothing begins one meanwhile
    assert!(waits().unwrap().ends_with("[Unit]\nAfter=yggdrasil-secure-boot-enroll.service\n"));
}
