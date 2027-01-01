//! What a start-up image (initramfs) has inside, read as the kernel unpacks it: cpio archives one after the other, the first ones
//! as they are (processor updates, and what is compressed already), the last one compressed. mkinitcpio writes it straight over the
//! old one when room is short, so one that was cut short has the right name and a new date: only its end tells.

use super::{at, fstab, fstab_fields};
use crate::{own_disk, sh};
use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
use std::process::{Command, Stdio};

/// What unpacks an archive that begins with these bytes: the programs that mkinitcpio packs with.
const UNPACK: [(&[u8], &[&str]); 7] = [
    (b"\x28\xb5\x2f\xfd", &["zstd", "-dcq"]),
    (b"\xfd7zXZ\0", &["xz", "-dcq"]),
    (b"\x1f\x8b", &["gzip", "-dcq"]),
    (b"\x02\x21\x4c\x18", &["lz4", "-dcq"]),
    (b"BZh", &["bzip2", "-dcq"]),
    (b"\x89LZO", &["lzop", "-dcq"]),
    (b"\x5d\0\0", &["xz", "-dcq", "--format=lzma"]),
];
/// What is told of each entry: its name, its size, and where it leads when it is a link.
type See<'a> = &'a mut dyn FnMut(&[u8], u64, &[u8]);
/// The name of the entry that ends an archive.
const END: &[u8] = b"TRAILER!!!";
const NOT_WHOLE: &str = "is not whole, or cannot be unpacked here";
/// A longer name is no name (Linux's PATH_MAX).
const LONGEST: u64 = 4096;

/// The files in the image DATA by their paths from /, each with its size. None when it is not whole, or when nobody here can unpack
/// it.
fn files(data: &[u8]) -> Option<HashMap<String, u64>> {
    files_and_init(data).map(|(files, _)| files)
}

/// `files`, and where /init leads when it is a link ("" when it is a program itself).
fn files_and_init(data: &[u8]) -> Option<(HashMap<String, u64>, String)> {
    let (mut files, mut init) = (HashMap::new(), String::new());
    let mut see = |name: &[u8], size, link: &[u8]| {
        let name = String::from_utf8_lossy(name).trim_start_matches("./").to_string();
        if name == "init" {
            init = String::from_utf8_lossy(link).into_owned();
        }
        files.insert(name, size);
    };
    let mut rest = own_disk::split(data);
    loop {
        // (an archive is filled up with zeros)
        rest = &rest[rest.iter().take_while(|b| **b == 0).count()..];
        if rest.is_empty() {
            break;
        }
        if rest.starts_with(b"07070") {
            archive(&mut rest, &mut see)?;
        } else {
            packed(rest, &mut see)?;
            break;
        }
    }
    files.contains_key("init").then_some((files, init))
}

/// Whether an image with FILES, whose /init leads to INIT, is started by systemd.
fn by_systemd(files: &HashMap<String, u64>, init: &str) -> bool {
    let systemd = "usr/lib/systemd/systemd";
    init.trim_start_matches('/') == systemd && files.contains_key(systemd)
}

/// Whether the image DATA starts with systemd, which alone runs the units in it: Err for one with a program of its own at /init
/// (mkinitcpio's `base` and `udev` without `systemd`). What `Own::joined` puts behind that one would never run.
pub fn runs_units(data: &[u8]) -> Result<(), String> {
    let (files, init) = files_and_init(data).ok_or(NOT_WHOLE)?;
    if by_systemd(&files, &init) {
        Ok(())
    } else {
        Err("is not started by systemd, so it cannot tell the computer's own disk from others: it needs mkinitcpio's hooks systemd and \
             sd-encrypt in the place of udev and encrypt"
            .into())
    }
}

/// Whether the image DATA is there up to its end. (Also not when nobody here can unpack it.)
pub fn whole(data: &[u8]) -> bool {
    files(data).is_some()
}

/// Whether the system at ROOT starts with its kernel VERSION, the command line LINE and the image DATA; Err: what is wrong with that
/// image ("lacks the module ext4"). Asked for is only what no such start can do without: the kernel's own modules, the root's file
/// system, what opens the root where it is encrypted, and in an older version what throws its changes away. Other modules and
/// firmware may be missing, and what cannot be told is no fault.
pub fn starts(root: &str, version: &str, line: &str, data: &[u8]) -> Result<(), String> {
    has_all(root, version, line, &files(data).ok_or(NOT_WHOLE)?)
}

/// `starts` for the LINE of an older version on an image that nobody has made for it: the words on that line also need systemd to start it.
pub fn starts_older(root: &str, version: &str, line: &str, data: &[u8]) -> Result<(), String> {
    let (files, init) = files_and_init(data).ok_or(NOT_WHOLE)?;
    if !by_systemd(&files, &init) {
        return Err("is not started by systemd".into());
    }
    // (`has_all` takes what neither list names for built in)
    let known = ["dep", "builtin"].map(|l| fs::read(at(root, &format!("/usr/lib/modules/{version}/modules.{l}"))).unwrap_or_default());
    let overlay = |list: &Vec<u8>| {
        let names = String::from_utf8_lossy(list);
        names.lines().any(|l| module(l.split(':').next().unwrap_or_default()).as_deref() == Some("overlay"))
    };
    if !known.iter().any(overlay) {
        return Err("is for a kernel without overlayfs, which the layer in memory is made with".into());
    }
    has_all(root, version, line, &files)
}

/// `starts` for an image with FILES.
fn has_all(root: &str, version: &str, line: &str, files: &HashMap<String, u64>) -> Result<(), String> {
    let folder = format!("/usr/lib/modules/{version}");
    // (a comment in crypttab may be in any encoding)
    let read = |path: &str| String::from_utf8_lossy(&fs::read(at(root, path)).unwrap_or_default()).into_owned();
    let [builtin, list, order] = ["builtin", "dep", "order"].map(|l| read(&format!("{folder}/modules.{l}")));
    // the module's file as the package has it: mkinitcpio goes on when it had no room for one, or only for a part of it
    let whole = |file: &str| {
        let path = format!("{folder}/{file}");
        let same = |size: &u64| fs::metadata(at(root, &path)).is_ok_and(|m| m.len() == *size);
        // (MODULES_DECOMPRESS=yes)
        let unpacked = || files.get(path[1..].rsplit_once('.')?.0).filter(|size| **size > 0);
        files.get(&path[1..]).is_some_and(same) || unpacked().is_some()
    };
    let is = |file: &str, name: &str| module(file).as_deref() == Some(name);
    // (the list has none that is built in)
    let listed = |name: &str| list.lines().filter_map(|l| l.split_once(':')).find(|l| is(l.0, name));
    let there = |name: &str| listed(name).is_none_or(|(file, needs)| whole(file) && needs.split_whitespace().all(whole));
    let program = |names: &[&str]| files.keys().any(|f| names.contains(&sh::base(f)));
    let kind = fstab_fields(&fstab(root).unwrap_or_default()).find(|f| f[1] == "/").and_then(|f| f.get(2).cloned()).unwrap_or_default();
    let mut lacks = vec![];
    // Without depmod's lists none of the modules is found. It stops at the first that it has no room for (a full /tmp), and mkinitcpio
    // goes on with what is there: softdep comes right after the names of the devices (alias.bin), and says that these are whole. The
    // last one, devname, makes /dev/btrfs-control where btrfs is a module, and until that is there udev holds the root back. An image
    // without any module has no lists, and that is right for a kernel that has all built in, the module overlay too, which every image
    // gets here (`super::volatile_session`).
    let last = if kind == "btrfs" && listed("btrfs").is_some() { "devname" } else { "softdep" };
    let lists = ["dep.bin", "alias.bin", last].iter().all(|l| files.contains_key(&format!("{}/modules.{l}", &folder[1..])));
    let none = builtin.lines().any(|file| is(file, "overlay")) && !files.keys().any(|f| module(f).is_some());
    if !(lists || none || list.is_empty() && order.is_empty()) {
        lacks.push(format!("the modules of {version}"));
    }
    if !there(&kind) {
        lacks.push(format!("the module {kind}"));
    }
    // Opened by the crypttab in the image, or by words on the line that name the disk.
    let disk = ["rd.luks.name=", "rd.luks.uuid=", "luks.name=", "luks.uuid=", "cryptdevice="];
    let opened = line.split_whitespace().any(|w| disk.iter().any(|d| w.starts_with(d)));
    let name = line.split_whitespace().rev().find_map(|w| w.strip_prefix("root=")).and_then(|d| d.strip_prefix("/dev/mapper/"));
    let encrypted = opened || name.is_some_and(|n| read("/etc/crypttab").lines().any(|l| l.split_whitespace().next() == Some(n)));
    if encrypted {
        if !program(&["systemd-cryptsetup", "cryptsetup"]) {
            lacks.push("systemd-cryptsetup".into());
        }
        if !there("dm_crypt") {
            lacks.push("the module dm_crypt".into());
        }
        if !opened && !files.contains_key("etc/crypttab") {
            lacks.push("the crypttab".into());
        }
    }
    // (mkinitcpio's hook sd-volatile. An image without systemd does not get it: labyrinth-snapshot-volatile.conf)
    if super::volatile_session(line) && files.contains_key("usr/lib/systemd/systemd") {
        if !program(&["systemd-volatile-root"]) {
            lacks.push("systemd-volatile-root".into());
        }
        if !there("overlay") {
            lacks.push("the module overlay".into());
        }
    }
    if lacks.is_empty() {
        Ok(())
    } else {
        Err(format!("lacks {}", lacks.join(", ")))
    }
}

/// The name of the kernel module whose file is at PATH, as modprobe takes it; None when it is another file.
pub fn module(path: &str) -> Option<String> {
    let file = path.rsplit('/').next()?;
    let packed = [".zst", ".xz", ".gz"].iter().find_map(|e| file.strip_suffix(e)).unwrap_or(file);
    packed.strip_suffix(".ko").map(|n| n.replace('-', "_"))
}

/// The compressed archive DATA, each name in it with its size to SEE. None when it is not whole.
fn packed(data: &[u8], see: See) -> Option<()> {
    // (the kernel knows CRC32 only of the check sums that xz has)
    if data.starts_with(b"\xfd7zXZ") && data.get(7).is_none_or(|check| *check > 1) {
        return None;
    }
    unpack(data, &mut |from| archive(from, see))
}

/// The compressed file DATA as it was. None when it is not whole, or when nobody here can unpack it.
pub fn unpacked(data: &[u8]) -> Option<Vec<u8>> {
    let mut all = vec![];
    unpack(data, &mut |from| from.read_to_end(&mut all).ok().map(drop))?;
    Some(all)
}

/// What is unpacked of the compressed DATA read by READ. None when it is not whole, or when READ says so.
fn unpack(data: &[u8], read: &mut dyn FnMut(&mut dyn Read) -> Option<()>) -> Option<()> {
    let (_, argv) = UNPACK.iter().find(|(magic, _)| data.starts_with(magic))?;
    let mut c = Command::new(argv[0]);
    let mut child = c.args(&argv[1..]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let (mut to, mut from) = (child.stdin.take()?, io::BufReader::new(child.stdout.take()?));
    let whole = std::thread::scope(|s| {
        // (one that ends before it has read all is told by its exit code)
        s.spawn(move || to.write_all(data));
        let whole = read(&mut from);
        let _ = io::copy(&mut from, &mut io::sink());
        whole
    });
    child.wait().is_ok_and(|s| s.success()).then_some(whole)?
}

/// One cpio archive read from FROM up to its end, each name in it with its size to SEE. None when it has no end.
fn archive(from: &mut dyn Read, see: See) -> Option<()> {
    loop {
        // "070701", then 13 numbers of 8 hex digits each; behind it the name and the file, each filled up to 4 bytes
        let mut head = [0; 110];
        from.read_exact(&mut head).ok()?;
        let number = |n: usize| u64::from_str_radix(std::str::from_utf8(&head[6 + 8 * n..14 + 8 * n]).ok()?, 16).ok();
        let (mode, size, length) = (number(1)?, number(6)?, number(11)?);
        if !head.starts_with(b"07070") || !(1..=LONGEST).contains(&length) {
            return None;
        }
        let mut name = vec![0; length as usize];
        from.read_exact(&mut name).ok()?;
        name.pop();
        skip(from, (110 + length).next_multiple_of(4) - 110 - length)?;
        let mut link = vec![0; if mode & 0o170000 == 0o120000 && size <= LONGEST { size as usize } else { 0 }];
        from.read_exact(&mut link).ok()?;
        skip(from, size.next_multiple_of(4) - link.len() as u64)?;
        if name == END {
            return Some(());
        }
        see(&name, size, &link);
    }
}

/// (Where fewer are left, the next read says so.)
fn skip(from: &mut dyn Read, bytes: u64) -> Option<()> {
    io::copy(&mut from.take(bytes), &mut io::sink()).ok().map(drop)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::testutil::TempDir;

    /// What /init leads to in an image with systemd.
    pub const SYSTEMD: &[u8] = b"usr/lib/systemd/systemd";

    /// A cpio archive with these FILES, as bsdtar writes it: name and content. One with the content `SYSTEMD` is a link there.
    pub fn cpio(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = vec![];
        for (name, data) in files.iter().chain([&("TRAILER!!!", &b""[..])]) {
            let mut numbers = [0; 13];
            (numbers[6], numbers[11]) = (data.len(), name.len() + 1);
            if *data == SYSTEMD {
                numbers[1] = 0o120777;
            }
            out.extend(b"070701");
            out.extend(numbers.iter().flat_map(|n| format!("{n:08X}").into_bytes()));
            out.extend(name.bytes());
            out.push(0);
            out.resize(out.len().next_multiple_of(4), 0);
            out.extend(*data);
            out.resize(out.len().next_multiple_of(4), 0);
        }
        out.resize(out.len().next_multiple_of(512), 0);
        out
    }

    /// DATA packed by the program ARGV; None where it is not installed.
    fn pack(argv: &[&str], data: &[u8]) -> Option<Vec<u8>> {
        let mut child = Command::new(argv[0]).args(&argv[1..]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().ok()?;
        let mut to = child.stdin.take()?;
        std::thread::scope(|s| {
            s.spawn(move || to.write_all(data).unwrap());
            child.wait_with_output().ok().map(|o| o.stdout)
        })
    }

    /// Bytes that do not get smaller.
    fn noise(n: usize) -> Vec<u8> {
        let mut x = 1u32;
        (0..n)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (x >> 24) as u8
            })
            .collect()
    }

    #[test]
    fn a_whole_image_has_its_end_and_one_cut_short_has_not() {
        let big = noise(300_000);
        let early = cpio(&[("early_cpio", b"1"), ("kernel/x86/microcode/AuthenticAMD.bin", &big[..5000])]);
        let list = ("usr/lib/modules/7.3-1/modules.dep.bin", &b"list"[..]);
        let main = cpio(&[("init", b"#!"), list, ("usr/lib/modules/7.3-1/kernel/nvme-core.ko", &big), ("usr/bin/sh", b"odd")]);
        let mut packers = 0;
        for argv in [
            &["zstd", "-qc", "-T0"][..],
            &["xz", "-qc", "--check=crc32"],
            &["gzip", "-qc"],
            &["lz4", "-qc", "-l"],
            &["bzip2", "-qc"],
            &["lzop", "-qc"],
            &["xz", "-qc", "--format=lzma"],
            &["cat"],
        ] {
            let Some(last) = pack(argv, &main) else { continue };
            packers += 1;
            for image in [last.clone(), [early.clone(), last].concat()] {
                assert!(whole(&image), "{argv:?}");
                for left in [image.len() / 3, image.len() * 9 / 10, image.len() - 600] {
                    assert!(!whole(&image[..left]), "{argv:?} cut at {left} of {}", image.len());
                }
            }
            // all of the archive is there, and the end of what it is packed in is not: only the program that unpacks it says so
            let last = pack(argv, &main).unwrap();
            assert_eq!(whole(&last[..last.len() - 4]), argv[0] == "cat", "{argv:?}");
            // the archive was cut short, and the packer went on to its end
            for left in [main.len() / 2, main.len() - 512] {
                assert!(!whole(&pack(argv, &main[..left]).unwrap()), "{argv:?} {left}");
            }
        }
        assert!(packers > 3, "{packers}");
        // xz' own check sum is one that the kernel does not know
        assert!(pack(&["xz", "-qc", "--check=crc64"], &main).is_none_or(|image| !whole(&image)));
        // killed between the two
        assert!(!whole(&early));
        for odd in [&b""[..], b"an image", &[0; 4096], b"070701zz", &noise(5000)] {
            assert!(!whole(odd));
        }
    }

    #[test]
    fn units_run_only_in_an_image_that_systemd_starts() {
        let program = ("usr/lib/systemd/systemd", &b"program"[..]);
        assert_eq!(runs_units(&cpio(&[("init", SYSTEMD), program])), Ok(()));
        let packed = pack(&["zstd", "-qc"], &cpio(&[("init", SYSTEMD), program])).unwrap();
        assert_eq!(runs_units(&packed), Ok(()));
        // busybox' own, one with systemd beside it, a link that leads nowhere, and what a later archive puts in its place
        for image in [
            cpio(&[("init", b"#!/usr/bin/ash"), ("usr/bin/cryptsetup", b"program")]),
            cpio(&[("init", b"#!/usr/bin/ash"), program]),
            cpio(&[("init", SYSTEMD)]),
            [cpio(&[("init", SYSTEMD), program]), cpio(&[("init", b"#!/usr/bin/ash")])].concat(),
        ] {
            assert!(runs_units(&image).unwrap_err().starts_with("is not started by systemd"));
        }
        assert!(runs_units(b"cut").unwrap_err().starts_with("is not whole"));
    }

    #[test]
    fn the_name_of_a_module() {
        let name = |path: &str| module(path).unwrap_or_default();
        let names = ["kernel/a/snd-hda.ko.zst", "x.ko", "x.ko.xz", "x.ko.gz", "x.koala", "modules.dep", "y.zst"].map(name);
        assert_eq!(names, ["snd_hda", "x", "x", "x", "", "", ""]);
    }

    /// A system at ROOT with an ext4 root, whose kernel 7.3-1 has these modules, as its package has them: ext4 needs jbd2.
    fn system(d: &TempDir) -> String {
        let put = |path: &str, text: &str| {
            let p = d.p(path);
            fs::create_dir_all(p.rsplit_once('/').unwrap().0).unwrap();
            fs::write(p, text).unwrap();
        };
        put("etc/fstab", "UUID=1 / ext4 rw 0 1\nUUID=2 /boot vfat rw 0 2\n");
        put("usr/lib/modules/7.3-1/modules.builtin", "kernel/fs/btrfs/btrfs.ko\nkernel/drivers/md/dm-mod.ko\n");
        put(
            "usr/lib/modules/7.3-1/modules.dep",
            "kernel/jbd2.ko.zst:\nkernel/ext4.ko.zst: kernel/jbd2.ko.zst\nkernel/dm-crypt.ko.zst:\nkernel/xfs.ko.zst:\nkernel/overlay.ko.zst:\n",
        );
        for module in ["jbd2", "ext4", "dm-crypt", "xfs", "overlay"] {
            put(&format!("usr/lib/modules/7.3-1/kernel/{module}.ko.zst"), "module");
        }
        d.p("")
    }

    /// The image that mkinitcpio makes for it, without the FILES in LESS.
    fn image(less: &[&str]) -> Vec<u8> {
        let all: [(&str, &[u8]); 13] = [
            ("init", b"#!"),
            ("usr/lib/modules/7.3-1/modules.dep.bin", b"list"),
            ("usr/lib/modules/7.3-1/modules.alias.bin", b"list"),
            ("usr/lib/modules/7.3-1/modules.softdep", b""),
            ("usr/lib/modules/7.3-1/modules.devname", b""),
            ("usr/lib/modules/7.3-1/kernel/overlay.ko.zst", b"module"),
            ("usr/lib/systemd/systemd", b"program"),
            ("usr/lib/systemd/systemd-volatile-root", b"program"),
            ("usr/lib/modules/7.3-1/kernel/ext4.ko.zst", b"module"),
            ("usr/lib/modules/7.3-1/kernel/jbd2.ko.zst", b"module"),
            ("usr/lib/modules/7.3-1/kernel/dm-crypt.ko.zst", b"module"),
            ("usr/lib/systemd/systemd-cryptsetup", b"program"),
            ("etc/crypttab", b"root UUID=3 none x-initrd.attach"),
        ];
        cpio(&all.into_iter().filter(|(f, _)| !less.iter().any(|l| f.ends_with(l))).collect::<Vec<_>>())
    }

    #[test]
    fn a_start_needs_its_kernel_s_modules_and_the_root_s_file_system() {
        let d = TempDir::new();
        let root = system(&d);
        let line = "quiet root=UUID=1 rw";
        let less = |files: &[&str]| starts(&root, "7.3-1", line, &image(files));
        assert_eq!(less(&[]), Ok(()));
        // what opens an encrypted disk is of no use here
        assert_eq!(less(&["dm-crypt.ko.zst", "systemd-cryptsetup", "crypttab"]), Ok(()));
        assert_eq!(less(&["init"]), Err("is not whole, or cannot be unpacked here".into()));
        for list in ["modules.dep.bin", "modules.alias.bin", "modules.softdep"] {
            assert_eq!(less(&[list]), Err("lacks the modules of 7.3-1".into()));
        }
        assert_eq!(less(&["modules.devname"]), Ok(()));
        // of another version
        assert_eq!(starts(&root, "7.4-1", line, &image(&[])), Ok(()), "a kernel without a list of modules cannot be told");
        fs::rename(d.p("usr/lib/modules/7.3-1"), d.p("usr/lib/modules/7.4-1")).unwrap();
        assert_eq!(starts(&root, "7.4-1", line, &image(&[])), Err("lacks the modules of 7.4-1, the module ext4".into()));
        fs::rename(d.p("usr/lib/modules/7.4-1"), d.p("usr/lib/modules/7.3-1")).unwrap();
        // the file system's module, and the one that it needs
        for module in ["ext4.ko.zst", "jbd2.ko.zst"] {
            assert_eq!(less(&[module]), Err("lacks the module ext4".into()));
        }
        // built in, unknown to this kernel, or not said
        for fstab in ["UUID=1 / btrfs rw 0 0\n", "UUID=1 / auto rw 0 0\n", "UUID=1 /home xfs rw 0 0\n", ""] {
            fs::write(d.p("etc/fstab"), fstab).unwrap();
            assert_eq!(less(&["ext4.ko.zst"]), Ok(()), "{fstab}");
        }
        for fstab in [&b"UUID=1 / xfs rw 0 1\n"[..], b"# f\xfcr /\nUUID=1 / xfs rw 0 1\n"] {
            fs::write(d.p("etc/fstab"), fstab).unwrap();
            assert_eq!(less(&[]), Err("lacks the module xfs".into()));
        }
    }

    #[test]
    fn a_btrfs_root_needs_the_last_list_where_btrfs_is_a_module() {
        let d = TempDir::new();
        let root = system(&d);
        let with = |less: &[&str]| {
            let btrfs = cpio(&[("usr/lib/modules/7.3-1/kernel/btrfs.ko.zst", b"module")]);
            starts(&root, "7.3-1", "root=UUID=1", &[btrfs, image(less)].concat())
        };
        fs::write(d.p("etc/fstab"), "UUID=1 / btrfs rw 0 0\n").unwrap();
        assert_eq!(with(&["modules.devname"]), Ok(()), "built in");
        fs::write(d.p("usr/lib/modules/7.3-1/kernel/btrfs.ko.zst"), "module").unwrap();
        fs::write(d.p("usr/lib/modules/7.3-1/modules.dep"), "kernel/btrfs.ko.zst:\n").unwrap();
        assert_eq!((with(&[]), with(&["modules.devname"])), (Ok(()), Err("lacks the modules of 7.3-1".into())));
        // the root is another one
        fs::write(d.p("etc/fstab"), "UUID=1 / ext4 rw 0 1\nUUID=4 /data btrfs rw 0 0\n").unwrap();
        assert_eq!(with(&["modules.devname"]), Ok(()));
    }

    #[test]
    fn a_kernel_s_modules_are_told_by_its_package_too() {
        let d = TempDir::new();
        let root = system(&d);
        let put = |file: &str, text: &str| fs::write(d.p(&format!("usr/lib/modules/7.3-1/modules.{file}")), text).unwrap();
        let (none, unlisted) = (cpio(&[("init", b"#!")]), image(&["dep.bin", "alias.bin", "softdep", "devname"]));
        let start = |image: &[u8]| starts(&root, "7.3-1", "root=UUID=1", image);
        let cannot = Err("lacks the modules of 7.3-1".to_string());
        // depmod made no list for the system: that is just when mkinitcpio finds no module
        fs::write(d.p("etc/fstab"), "").unwrap();
        put("dep", "");
        assert_eq!((start(&none), start(&unlisted)), (Ok(()), Ok(())), "nothing says that it has any");
        put("order", "kernel/ext4.ko\n");
        assert_eq!((start(&none), start(&unlisted), start(&image(&[]))), (cannot.clone(), cannot.clone(), Ok(())));
        // a kernel of a person's own, with all built in that its start needs: mkinitcpio has none to add
        put("builtin", "kernel/fs/overlayfs/overlay.ko\n");
        assert_eq!((start(&none), start(&unlisted)), (Ok(()), cannot));
    }

    #[test]
    fn an_older_version_needs_what_throws_its_changes_away() {
        let d = TempDir::new();
        let root = system(&d);
        let start = |line: &str, less: &[&str]| starts(&root, "7.3-1", line, &image(less));
        let (older, hook) = ("root=UUID=1 ro systemd.volatile=overlay noresume", ["systemd-volatile-root", "overlay.ko.zst"]);
        assert_eq!((start("root=UUID=1 rw", &hook), start(older, &[])), (Ok(()), Ok(())));
        assert_eq!(start(older, &hook), Err("lacks systemd-volatile-root, the module overlay".into()));
        assert_eq!(start(older, &hook[1..]), Err("lacks the module overlay".into()));
        // with a busybox image it never had that
        assert_eq!(start(older, &["systemd/systemd", hook[0], hook[1]]), Ok(()));
    }

    #[test]
    fn a_module_that_is_there_in_part_is_not_there() {
        let d = TempDir::new();
        let root = system(&d);
        let with = |name: &str, data: &[u8]| {
            let less = image(&["ext4.ko.zst"]);
            starts(&root, "7.3-1", "root=UUID=1", &[cpio(&[(&format!("usr/lib/modules/7.3-1/kernel/{name}"), data)]), less].concat())
        };
        assert_eq!(with("ext4.ko.zst", b"module"), Ok(()), "in the first archive, where mkinitcpio puts what is packed");
        // unpacked it has another size, but never none
        assert_eq!(with("ext4.ko", b"a longer module"), Ok(()));
        for (name, data) in [("ext4.ko.zst", &b"mod"[..]), ("ext4.ko.zst", b""), ("ext4.ko", b""), ("other/ext4.ko.zst", b"module")] {
            assert_eq!(with(name, data), Err("lacks the module ext4".into()), "{name} {data:?}");
        }
    }

    #[test]
    fn an_encrypted_root_needs_what_opens_it() {
        let d = TempDir::new();
        let root = system(&d);
        let start = |line: &str, less: &[&str]| starts(&root, "7.3-1", line, &image(less));
        let line = "quiet root=/dev/mapper/labyrinth-root rootflags=subvol=@ rw";
        let all = ["dm-crypt.ko.zst", "systemd-cryptsetup", "crypttab"];
        // a mapper of another kind (LVM): there is no crypttab, or it names other disks
        assert_eq!(start(line, &all), Ok(()));
        fs::write(d.p("etc/crypttab"), "data UUID=4 /root/data.key\n").unwrap();
        assert_eq!(start(line, &all), Ok(()));
        fs::write(d.p("etc/crypttab"), "# name device\nlabyrinth-root UUID=3 none x-initrd.attach\n").unwrap();
        assert_eq!(start(line, &[]), Ok(()));
        assert_eq!(start(line, &all), Err("lacks systemd-cryptsetup, the module dm_crypt, the crypttab".into()));
        // the last one on the line counts
        assert_eq!(start("root=/dev/mapper/labyrinth-root root=UUID=1", &all), Ok(()));
        // words that name no disk open none
        for word in ["rd.luks=0", "rd.luks.options=discard", "rd.luks.key=/key"] {
            assert_eq!(start(&format!("{word} root=UUID=1"), &all), Ok(()), "{word}");
            assert_eq!(start(&format!("{word} {line}"), &["crypttab"]), Err("lacks the crypttab".into()), "{word}");
        }
        // others open it without a crypttab, also with the hook that needs no systemd
        for word in ["rd.luks.name=3=labyrinth-root", "luks.name=3=x", "rd.luks.uuid=3", "luks.uuid=3", "cryptdevice=UUID=3:labyrinth-root"]
        {
            let line = format!("{word} {line}");
            assert_eq!(start(&line, &["crypttab"]), Ok(()));
            assert_eq!(start(&line, &["systemd-cryptsetup"]), Err("lacks systemd-cryptsetup".into()));
            let busybox = [cpio(&[("usr/bin/cryptsetup", b"program")]), image(&["systemd-cryptsetup"])].concat();
            assert_eq!(starts(&root, "7.3-1", &line, &busybox), Ok(()));
        }
    }
}
