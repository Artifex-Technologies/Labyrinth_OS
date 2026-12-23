//! What a start-up image (initramfs) has inside, read as the kernel unpacks it: cpio archives one after the other, the first ones
//! as they are (processor updates, and what is compressed already), the last one compressed. mkinitcpio writes it straight over the
//! old one when room is short, so one that was cut short has the right name and a new date: only its end tells.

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
/// The name of the entry that ends an archive.
const END: &[u8] = b"TRAILER!!!";
/// A longer name is no name (Linux's PATH_MAX).
const LONGEST: u64 = 4096;

/// Whether the image DATA, which is whole, can load modules of a kernel: some are in it, and so is the list by which modprobe finds
/// them. None when it is not whole, or when nobody here can unpack it.
pub fn modules(data: &[u8]) -> Option<bool> {
    let (mut init, mut modules, mut list) = (false, false, false);
    let mut see = |name: &[u8]| {
        let name = String::from_utf8_lossy(name);
        init |= name.trim_start_matches("./") == "init";
        modules |= module(&name).is_some();
        list |= name.ends_with("/modules.dep.bin");
    };
    let mut rest = data;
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
    init.then_some(modules && list)
}

/// The name of the kernel module whose file is at PATH, as modprobe takes it; None when it is another file.
pub fn module(path: &str) -> Option<String> {
    let file = path.rsplit('/').next()?;
    let packed = [".zst", ".xz", ".gz"].iter().find_map(|e| file.strip_suffix(e)).unwrap_or(file);
    packed.strip_suffix(".ko").map(|n| n.replace('-', "_"))
}

/// The compressed archive DATA, each name in it to SEE. None when it is not whole.
fn packed(data: &[u8], see: &mut dyn FnMut(&[u8])) -> Option<()> {
    let (_, argv) = UNPACK.iter().find(|(magic, _)| data.starts_with(magic))?;
    let mut c = Command::new(argv[0]);
    let mut child = c.args(&argv[1..]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let (mut to, mut from) = (child.stdin.take()?, io::BufReader::new(child.stdout.take()?));
    let whole = std::thread::scope(|s| {
        // (one that ends before it has read all is told by its exit code)
        s.spawn(move || to.write_all(data));
        let whole = archive(&mut from, see);
        let _ = io::copy(&mut from, &mut io::sink());
        whole
    });
    child.wait().is_ok_and(|s| s.success()).then_some(whole)?
}

/// One cpio archive read from FROM up to its end, each name in it to SEE. None when it has no end.
fn archive(from: &mut dyn Read, see: &mut dyn FnMut(&[u8])) -> Option<()> {
    loop {
        // "070701", then 13 numbers of 8 hex digits each; behind it the name and the file, each filled up to 4 bytes
        let mut head = [0; 110];
        from.read_exact(&mut head).ok()?;
        let number = |n: usize| u64::from_str_radix(std::str::from_utf8(&head[6 + 8 * n..14 + 8 * n]).ok()?, 16).ok();
        let (size, length) = (number(6)?, number(11)?);
        if !head.starts_with(b"07070") || !(1..=LONGEST).contains(&length) {
            return None;
        }
        let mut name = vec![0; length as usize];
        from.read_exact(&mut name).ok()?;
        name.pop();
        skip(from, (110 + length).next_multiple_of(4) - 110 - length)?;
        skip(from, size.next_multiple_of(4))?;
        if name == END {
            return Some(());
        }
        see(&name);
    }
}

/// (Where fewer are left, the next read says so.)
fn skip(from: &mut dyn Read, bytes: u64) -> Option<()> {
    io::copy(&mut from.take(bytes), &mut io::sink()).ok().map(drop)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A cpio archive with these FILES, as bsdtar writes it: name and content.
    pub fn cpio(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = vec![];
        for (name, data) in files.iter().chain([&("TRAILER!!!", &b""[..])]) {
            let mut numbers = [0; 13];
            (numbers[6], numbers[11]) = (data.len(), name.len() + 1);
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
                assert_eq!(modules(&image), Some(true), "{argv:?}");
                for left in [image.len() / 3, image.len() * 9 / 10, image.len() - 600] {
                    assert_eq!(modules(&image[..left]), None, "{argv:?} cut at {left} of {}", image.len());
                }
            }
            // all of the archive is there, and the end of what it is packed in is not: only the program that unpacks it says so
            let last = pack(argv, &main).unwrap();
            assert_eq!(modules(&last[..last.len() - 4]), (argv[0] == "cat").then_some(true), "{argv:?}");
            // the archive was cut short and the packer went on to its end
            for left in [main.len() / 2, main.len() - 512] {
                assert_eq!(modules(&pack(argv, &main[..left]).unwrap()), None, "{argv:?} {left}");
            }
        }
        assert!(packers > 3, "{packers}");
        // killed between the two
        assert_eq!(modules(&early), None);
        for odd in [&b""[..], b"an image", &[0; 4096], b"070701zz", &noise(5000)] {
            assert_eq!(modules(odd), None);
        }
    }

    #[test]
    fn modules_are_found_in_either_archive() {
        let without = cpio(&[("./init", b"#!"), ("usr/lib/modules/7.3-1/modules.dep.bin", b"")]);
        assert_eq!(modules(&without), Some(false));
        // depmod had no room for its list, or did not start: modprobe finds none of those that are there
        for other in ["modules.dep", "modules.alias.bin", "modules.dep.bin.old", "a-modules.dep.bin"] {
            let unlisted = cpio(&[("init", b"#!"), ("usr/lib/modules/7.3-1/kernel/ext4.ko", b"x"), (&format!("usr/lib/{other}"), b"")]);
            assert_eq!(modules(&unlisted), Some(false), "{other}");
        }
        // (those that are compressed are in the first)
        let packed = cpio(&[("usr/lib/modules/7.3-1/kernel/ext4.ko.zst", b"x")]);
        assert_eq!(modules(&[packed, without].concat()), Some(true));
        let name = |path: &str| module(path).unwrap_or_default();
        let names = ["kernel/a/snd-hda.ko.zst", "x.ko", "x.ko.xz", "x.ko.gz", "x.koala", "modules.dep", "y.zst"].map(name);
        assert_eq!(names, ["snd_hda", "x", "x", "x", "", "", ""]);
    }
}
