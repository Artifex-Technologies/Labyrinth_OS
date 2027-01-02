//! The computer's own disk, known at the start (LAB-181). The start-up image opens the encrypted disk that carries the right UUID, and
//! anybody can give that UUID to another disk: behind our signed start it would start somebody else's system. So an encrypted disk has a
//! secret in it, and every image that is signed for it has the secret's SHA-256 and a program that compares the two: after the disk is
//! opened, and before a hibernated memory is taken up from it or anything on it is mounted.
//!
//! The secret is one block (`BLOCK` bytes at `AT`) of the opened disk, so that only its password shows it. btrfs(5) leaves the first
//! MiB of a device alone but for the superblock at 64 KiB, and no snapshot, rollback or password change reaches it. It is written
//! once, by the first program that signs an image (`find`), and a whole one is never replaced: only one that is not there, or damaged,
//! is made anew. No signed image starts from such a disk anyway, so the images follow the block, at that run or at the next start.
//!
//! The check gets into the image as an archive of its own behind the start-up image (`Own::joined`), whatever that image is made of or
//! how old it is: the kernel unpacks one archive after the other, and what comes last is what counts. It is a program that needs no
//! library (`PROGRAM`), its unit, which both the root's mount and the way back from hibernation require, and the hash. When it fails,
//! or cannot run, the computer switches off. Only where the firmware is known to start unsigned programs too does the start go on:
//! nothing is protected there, and it is the way out for whoever has changed the disk.
//!
//! What it asks of the disk is the block, and that one single key covers the whole of it (`Disk::one_key`): the head of an encrypted
//! disk is not encrypted, and could name an area beside ours that is somebody else's. It does not ask which cipher or key it is. With
//! another one, or at another place, the block reads as something else, and nobody has read it who could not open the disk.

use crate::boot;
use crate::sh;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileExt, FileTypeExt, MetadataExt, OpenOptionsExt};

/// The program that the images get, of the running system.
pub const PROGRAM: &str = "/usr/lib/labyrinth/own-disk";
/// Where it is in an image, with the hash beside it.
const FOLDER: &str = "usr/lib/labyrinth-own-disk";
const UNIT: &str = "labyrinth-own-disk.service";
/// What must not begin before it.
const WAITING: [&str; 2] = ["systemd-hibernate-resume.service", "sysroot.mount"];

const AT: u64 = 512 << 10;
/// Where btrfs has its superblock.
const SUPERBLOCK: u64 = 64 << 10;
const BLOCK: usize = 4096;
const MARK: &[u8; 32] = b"Labyrinth OS: its own disk, v1\0\0";

/// Where the last refused start is written down, for the next good one to tell: the time and the number of the reason.
const NOTE: &str = "/sys/firmware/efi/efivars/LabyrinthOtherDisk-7d0c4c0e-2f0b-4a53-9f7e-5b1c1d6f8a27";

/// One line of a device's table: the kernel's name for what does the work there, and which sectors it has.
#[derive(Clone, Debug, PartialEq)]
struct Part {
    start: u64,
    sectors: u64,
    kind: String,
}

/// An opened disk.
struct Disk {
    file: fs::File,
    table: Vec<Part>,
    sectors: u64,
}

/// Why a disk is not taken for this computer's own.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Wrong {
    /// it cannot be read
    Unread = 1,
    /// more than one key, or something beside the encryption
    Parts = 2,
    /// it has no secret, or another one
    Other = 3,
}

impl Wrong {
    fn words(self) -> &'static str {
        match self {
            Wrong::Unread => "the disk can't be read",
            Wrong::Parts => "the disk isn't encrypted with one key from beginning to end (is it being re-encrypted?)",
            Wrong::Other => "the disk isn't the one that your computer was set up with",
        }
    }
}

/// What is at the secret's place.
#[derive(Debug, PartialEq)]
enum Found {
    /// a whole one, as its SHA-256
    Secret(String),
    Nothing,
}

/// What to do about a disk that has no secret yet: nothing, and no image is made; say what it will be like; or give it one.
#[derive(Clone, Copy, PartialEq)]
enum Make {
    No,
    Later,
    Now,
}

fn secret(block: &[u8]) -> Found {
    let whole = block.len() == BLOCK && block.starts_with(MARK) && Sha256::digest(&block[..64])[..] == block[64..96];
    if whole {
        Found::Secret(format!("{:x}", Sha256::digest(block)))
    } else {
        Found::Nothing
    }
}

impl Disk {
    /// The device at PATH; None: it is none of the device mapper's, which opens the encrypted ones.
    fn open(path: &str) -> io::Result<Option<Disk>> {
        let file = fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path)?;
        let meta = file.metadata()?;
        if !meta.file_type().is_block_device() {
            return Err(io::Error::other("it isn't a disk"));
        }
        if !sh::is_dir(&format!("{}/dm", sys(meta.rdev()))) {
            return Ok(None);
        }
        let mut bytes = 0u64;
        // BLKGETSIZE64
        if unsafe { libc::ioctl(file.as_raw_fd(), 0x8008_1272, &mut bytes) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Some(Disk { table: table(meta.rdev())?, sectors: bytes / 512, file }))
    }

    /// Whether one key covers all of it.
    fn one_key(&self) -> bool {
        matches!(&self.table[..], [one] if one.kind == "crypt" && one.start == 0 && one.sectors == self.sectors && self.sectors > 0)
    }

    fn block(&self, at: u64) -> io::Result<Vec<u8>> {
        // (from the disk, not from memory)
        unsafe { libc::posix_fadvise(self.file.as_raw_fd(), at as i64, BLOCK as i64, libc::POSIX_FADV_DONTNEED) };
        let mut block = vec![0; BLOCK];
        self.file.read_exact_at(&mut block, at)?;
        Ok(block)
    }

    /// Whether it is the one whose secret has the SHA-256 HASH.
    fn is_own(&self, hash: &str) -> Result<(), Wrong> {
        if !self.one_key() {
            return Err(Wrong::Parts);
        }
        match secret(&self.block(AT).map_err(|_| Wrong::Unread)?) {
            Found::Secret(there) if there == hash => Ok(()),
            _ => Err(Wrong::Other),
        }
    }

    /// What the images get whose command line is LINE, of a system with a file system of this KIND on the disk. DEVICE is the disk's
    /// path, and PROGRAM that of the check. MAKE: what to do when the disk has no secret.
    fn own(&self, device: &str, kind: &str, line: &str, program: &str, make: Make) -> Result<Own, Refused> {
        if !self.one_key() {
            return Err(Wrong::Parts.words().into());
        }
        if kind != "btrfs" {
            return Err(
                format!("the encrypted disk has {kind} on it, which has no room for the data that identifies the disk. {ONLY}").into()
            );
        }
        let cannot = |e: io::Error| format!("{device}, which the system is on, can't be read: {e}");
        // (whoever changes one of the others needs no password: the kernel takes the file system from the one that says it is the newest)
        if devices(&self.block(SUPERBLOCK).map_err(cannot)?) != 1 {
            return Err(format!("{MANY}. {ONLY}, and on no other disk").into());
        }
        let name = fits(line)?;
        let for_now = |why: String| Refused { why, for_now: true };
        let b = fs::read(program).map_err(|e| for_now(format!("{program}: {e}")))?;
        if !whole_program(&b) {
            return Err(for_now(format!("{program} isn't complete")));
        }
        Ok(Own { program: b, name, hash: self.secret(device, make)? })
    }

    /// The secret of the disk DEVICE, as the SHA-256; where it has none that is whole, MAKE. It has a btrfs, which leaves the place free.
    fn secret(&self, device: &str, make: Make) -> Result<String, String> {
        let there = || self.block(AT).map(|b| secret(&b)).map_err(|e| format!("the disk's secret can't be read: {e}"));
        if let Found::Secret(hash) = there()? {
            return Ok(hash);
        }
        match make {
            Make::Now => {}
            Make::Later => return Ok("0".repeat(64)),
            Make::No => return Err("the disk has no secret yet that identifies it: the running system makes one".into()),
        }
        let cannot = |e: io::Error| format!("couldn't give the disk a secret that identifies it: {e}");
        // (two programs may be here at once)
        if unsafe { libc::flock(self.file.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(cannot(io::Error::last_os_error()));
        }
        let made = (|| {
            if let Found::Secret(hash) = there()? {
                return Ok(hash);
            }
            if self.block(SUPERBLOCK).map_err(cannot)?[64..72] != *b"_BHRfS_M" {
                return Err(cannot(io::Error::other("there's no btrfs on it")));
            }
            let mut random = [0; 32];
            fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut random)).map_err(cannot)?;
            let block = new(&random);
            let disk = fs::OpenOptions::new().write(true).custom_flags(libc::O_SYNC).open(device).map_err(cannot)?;
            let same = |a: fs::Metadata, b: fs::Metadata| (a.rdev(), a.dev(), a.ino()) == (b.rdev(), b.dev(), b.ino());
            if !same(disk.metadata().map_err(cannot)?, self.file.metadata().map_err(cannot)?) {
                return Err(cannot(io::Error::other("another disk took its place")));
            }
            disk.write_all_at(&block, AT).and_then(|()| disk.sync_all()).map_err(cannot)?;
            match (there()?, secret(&block)) {
                (Found::Secret(now), Found::Secret(hash)) if now == hash => Ok(hash),
                _ => Err(cannot(io::Error::other("it was written, but it isn't there"))),
            }
        })();
        unsafe { libc::flock(self.file.as_raw_fd(), libc::LOCK_UN) };
        made
    }
}

/// The block with the secret RANDOM.
fn new(random: &[u8; 32]) -> Vec<u8> {
    let mut block = [&MARK[..], random].concat();
    block.extend(Sha256::digest(&block));
    block.resize(BLOCK, 0);
    block
}

/// The kernel's folder for the device with this number.
fn sys(rdev: u64) -> String {
    format!("/sys/dev/block/{}:{}", libc::major(rdev), libc::minor(rdev))
}

/// The table of the device mapper's device with this number (DM_TABLE_STATUS of linux/dm-ioctl.h, which asks for no program in an
/// image from long ago).
fn table(rdev: u64) -> io::Result<Vec<Part>> {
    let mut b = vec![0u8; 65536];
    let mut put = |at: usize, v: &[u8]| b[at..at + v.len()].copy_from_slice(v);
    put(0, &4u32.to_ne_bytes());
    put(12, &65536u32.to_ne_bytes());
    put(16, &(HEAD as u32).to_ne_bytes());
    // DM_STATUS_TABLE_FLAG, DM_NOFLUSH_FLAG, DM_SECURE_DATA_FLAG (the table can have the key in it)
    put(28, &(1u32 << 4 | 1 << 11 | 1 << 15).to_ne_bytes());
    put(40, &rdev.to_ne_bytes());
    let control = fs::OpenOptions::new().read(true).write(true).open("/dev/mapper/control")?;
    let ask = 3u64 << 30 | (HEAD as u64) << 16 | 0xfd << 8 | 12;
    if unsafe { libc::ioctl(control.as_raw_fd(), ask as _, b.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let parts = parts(&b).ok_or_else(|| io::Error::other("the kernel's table for it can't be read"));
    b.fill(0);
    std::hint::black_box(&b);
    parts
}

/// The size of struct dm_ioctl.
const HEAD: usize = 312;

/// The kernel's answer: a head with the number of parts, and then each of them with the place of the next one, counted from the first.
fn parts(b: &[u8]) -> Option<Vec<Part>> {
    let u32_at = |at: usize| Some(u32::from_ne_bytes(b.get(at..at + 4)?.try_into().ok()?));
    let u64_at = |at: usize| Some(u64::from_ne_bytes(b.get(at..at + 8)?.try_into().ok()?));
    let (first, count, flags) = (u32_at(16)? as usize, u32_at(20)?, u32_at(28)?);
    // (DM_BUFFER_FULL_FLAG: there are more than it had room for)
    if flags & 1 << 8 != 0 {
        return None;
    }
    let (mut at, mut parts) = (first, vec![]);
    for _ in 0..count {
        let kind = b.get(at + 24..at + 40)?.split(|c| *c == 0).next()?;
        parts.push(Part { start: u64_at(at)?, sectors: u64_at(at + 8)?, kind: String::from_utf8(kind.to_vec()).ok()? });
        at = first + u32_at(at + 20)? as usize;
    }
    Some(parts)
}

/// What the images of a system on an encrypted disk get.
#[derive(Clone, Debug, PartialEq)]
pub struct Own {
    /// the program's bytes
    pub program: Vec<u8>,
    /// the opened disk's name on the command line
    pub name: String,
    /// the SHA-256 of its secret
    pub hash: String,
}

/// Why no image can be made, or none may be signed.
#[derive(Clone, Debug, PartialEq)]
pub struct Refused {
    pub why: String,
    /// only a file of this system's own, the program of the check or the stub, is missing or incomplete, as it is for a moment while its
    /// package is updated; nothing is wrong with the disk
    pub for_now: bool,
}

impl From<String> for Refused {
    fn from(why: String) -> Refused {
        Refused { why, for_now: false }
    }
}

impl From<&str> for Refused {
    fn from(why: &str) -> Refused {
        why.to_string().into()
    }
}

impl From<Refused> for String {
    fn from(refused: Refused) -> String {
        refused.why
    }
}

/// How a signer asks for it: with the root folder of the system that an image is made for, and that image's command line. None: that
/// system is on no encrypted disk. Err: why no image may be signed for it.
pub type Find = fn(&str, &str) -> Result<Option<Own>, Refused>;

/// `Find` for the disk that ROOT is on. It gets its secret here when it has none.
pub fn find(root: &str, line: &str) -> Result<Option<Own>, Refused> {
    on_the_disk(root, line, Make::Now)
}

/// The same, where nothing may be written.
pub fn look(root: &str, line: &str) -> Result<Option<Own>, Refused> {
    on_the_disk(root, line, Make::No)
}

/// Whether `find` would do, with nothing written: where there is no secret yet, its SHA-256 here is none.
pub fn would(root: &str, line: &str) -> Result<Option<Own>, Refused> {
    on_the_disk(root, line, Make::Later)
}

fn on_the_disk(root: &str, line: &str, make: Make) -> Result<Option<Own>, Refused> {
    let mounts = fs::read_to_string("/proc/self/mountinfo").map_err(|e| format!("/proc/self/mountinfo: {e}"))?;
    let root = fs::canonicalize(if root.is_empty() { "/" } else { root }).map_err(|e| format!("{root}: {e}"))?;
    let (kind, device) = mounted(&mounts, &root.to_string_lossy()).ok_or("can't tell which disk the system is on")?;
    let cannot = |e: io::Error| format!("{device}, which the system is on, can't be checked: {e}");
    if !device.starts_with('/') {
        return Ok(None);
    }
    let rdev = fs::metadata(&device).map_err(cannot)?.rdev();
    let disk = Disk::open(&device).map_err(cannot)?;
    // (an array of encrypted disks is none of the device mapper's)
    let Some(disk) = disk.filter(|disk| disk.table.iter().any(|part| part.kind == "crypt")) else {
        if above_a_key(&sys(rdev), 0) {
            return Err(format!("{device} isn't directly what the password opens. {ONLY}").into());
        }
        // (of a btrfs on several disks the kernel names one, which may be the one that is not encrypted)
        let beside =
            kind == "btrfs" && beside_a_key(&superblock(&fs::File::open(&device).map_err(cannot)?).map_err(cannot)?, "/sys/fs/btrfs");
        return if beside { Err(format!("{MANY}. {ONLY}, and on no other disk").into()) } else { Ok(None) };
    };
    disk.own(&device, &kind, line, PROGRAM, make).map(Some)
}

const ONLY: &str = "Secure Boot needs btrfs directly on the encrypted disk";
const MANY: &str = "the file system is on more than one disk";

/// Whether the program B is there up to its end: the table of its sections is the last thing in it (ELF, 64 bits). In an image one that
/// was cut short would switch the computer off at each start, with Secure Boot off as well.
fn whole_program(b: &[u8]) -> bool {
    let number = |at: usize, bytes: usize| Some(b.get(at..at + bytes)?.iter().rev().fold(0u64, |n, b| n << 8 | u64::from(*b)));
    let end = || number(40, 8)?.checked_add(number(58, 2)? * number(60, 2)?);
    b.starts_with(b"\x7fELF\x02\x01") && end() == Some(b.len() as u64)
}

/// On how many devices the btrfs with this superblock is (num_devices of struct btrfs_super_block).
fn devices(superblock: &[u8]) -> u64 {
    superblock[136..144].try_into().map_or(0, u64::from_le_bytes)
}

fn superblock(disk: &fs::File) -> io::Result<Vec<u8>> {
    let mut b = vec![0; BLOCK];
    disk.read_exact_at(&mut b, SUPERBLOCK).map(|()| b)
}

/// Whether the btrfs with this superblock is also on a disk that is encrypted. ALL is the kernel's folder with one folder for each btrfs
/// that is mounted. (Where the kernel does not say it, of one that is on several: not known, so yes.)
fn beside_a_key(superblock: &[u8], all: &str) -> bool {
    let hex: String = superblock[32..48].iter().map(|b| format!("{b:02x}")).collect();
    let id = [&hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]].join("-");
    devices(superblock) != 1
        && fs::read_dir(format!("{all}/{id}/devices")).map_or(true, |d| d.flatten().any(|e| above_a_key(&e.path().to_string_lossy(), 0)))
}

/// Whether something under the kernel's folder SYS of a device is encrypted.
fn above_a_key(sys: &str, depth: usize) -> bool {
    // (a partition has nothing of this itself: what it is a part of has)
    let sys = &if sh::exists(&format!("{sys}/partition")) { format!("{sys}/..") } else { sys.to_string() };
    let crypt = fs::read_to_string(format!("{sys}/dm/uuid")).is_ok_and(|uuid| uuid.starts_with("CRYPT-"));
    let below = || fs::read_dir(format!("{sys}/slaves")).into_iter().flatten().flatten();
    // (deeper than anybody stacks them: not known, so yes)
    crypt || depth > 8 || below().any(|e| above_a_key(&e.path().to_string_lossy(), depth + 1))
}

/// The file system that the folder PATH is on, from MOUNTS (/proc/self/mountinfo): its kind and its device.
fn mounted(mounts: &str, path: &str) -> Option<(String, String)> {
    let holds = |point: &str| point == "/" || path == point || path.strip_prefix(point).is_some_and(|rest| rest.starts_with('/'));
    let mounts = mounts.lines().filter_map(|l| {
        let (mount, what) = l.split_once(" - ")?;
        let point = boot::unoctal(mount.split(' ').nth(4)?);
        let mut what = what.split(' ');
        holds(&point).then_some((point.len(), what.next()?.to_string(), boot::unoctal(what.next()?)))
    });
    // (the last one of the same place is on top of the others)
    mounts.max_by_key(|m| m.0).map(|(_, kind, device)| (kind, device))
}

/// The opened disk's name in LINE, the command line of an image that is to be signed for it. Err: with that line something else than
/// this disk could be started. (Without a word about hibernation systemd takes the memory's place from a variable of the firmware's, which
/// anybody can write.)
fn fits(line: &str) -> Result<String, String> {
    // (the quotes in a word are not part of it)
    let line = line.replace(['"', '\''], "");
    let words = || line.split_whitespace();
    if let Some(word) = words().find(|w| w.starts_with("rdinit=")) {
        return Err(format!("the command line has {word}: the startup image would start without checking the disk"));
    }
    let root = words().rfind(|w| w.starts_with("root=")).unwrap_or("root=");
    let name = root.strip_prefix("root=/dev/mapper/").filter(|n| name_ok(n));
    let Some(name) = name else {
        return Err(format!("the command line has {root}, which another disk can have as well, instead of the encrypted disk's name"));
    };
    let resume: Vec<&str> = words().filter(|w| w.starts_with("resume=")).collect();
    let here = !resume.is_empty() && resume.iter().all(|w| w.strip_prefix("resume=") == root.strip_prefix("root="));
    if !words().any(|w| w == "noresume") && !here {
        let what = resume.first().map_or("doesn't say where a hibernated system is".to_string(), |w| format!("has {w}"));
        return Err(format!("the command line {what}: it needs noresume, or resume= with the same disk as {root}"));
    }
    Ok(name.into())
}

/// A name that needs nothing but its hyphens written otherwise in a unit's name.
fn name_ok(name: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    !name.is_empty() && name.chars().all(plain)
}

/// The unit in an image whose opened disk is NAME.
fn unit(name: &str) -> String {
    let device = format!("dev-mapper-{}.device", name.replace('-', "\\x2d"));
    include_str!("own_disk/labyrinth-own-disk.service").replace("@DEVICE@", &device).replace("@CHECK@", &format!("/{FOLDER}/check"))
}

impl Own {
    /// What comes behind a start-up image of SIZE bytes: an archive that begins at a multiple of four, as the kernel wants it. Four
    /// zeros at least are before it: by them the kernel knows the end of an image packed with lz4, and without them it unpacks nothing
    /// that comes after that one.
    pub fn joined(&self, size: u64) -> Vec<u8> {
        let zeros = 4 + (4 - size % 4) % 4;
        let mut b = vec![0; zeros as usize];
        b.extend(first(zeros));
        let (units, unit) = ("etc/systemd/system", unit(&self.name));
        for dir in ["etc", "etc/systemd", units] {
            entry(&mut b, dir, 0, 0o40755, b"");
        }
        entry(&mut b, &format!("{FOLDER}/check"), 0, 0o100755, &self.program);
        entry(&mut b, &format!("{FOLDER}/hash"), 0, 0o100644, format!("{}\n", self.hash).as_bytes());
        // (in /etc, where nothing else in the image goes before it)
        entry(&mut b, &format!("{units}/{UNIT}"), 0, 0o100644, unit.as_bytes());
        for waits in WAITING {
            entry(&mut b, &format!("{units}/{waits}.d"), 0, 0o40755, b"");
            let text = format!("[Unit]\nRequires={UNIT}\nAfter={UNIT}\n");
            entry(&mut b, &format!("{units}/{waits}.d/{}", UNIT.replace(".service", ".conf")), 0, 0o100644, text.as_bytes());
        }
        entry(&mut b, "TRAILER!!!", 0, 0, b"");
        b
    }

    /// What tells it from every other one, in few letters.
    pub fn id(&self) -> String {
        format!("{:x}", Sha256::digest(self.joined(0)))[..16].to_string()
    }
}

/// The archive's first entry, by which it is found again (`split`): its number is that of the ZEROS before it.
fn first(zeros: u64) -> Vec<u8> {
    let mut b = vec![];
    for dir in ["usr", "usr/lib", FOLDER] {
        entry(&mut b, dir, zeros, 0o40755, b"");
    }
    b
}

/// One file or folder in an archive as the kernel unpacks it (cpio, newc).
fn entry(b: &mut Vec<u8>, name: &str, number: u64, mode: u32, data: &[u8]) {
    let begin = b.len();
    let links = if mode & 0o40000 != 0 { 2 } else { 1 };
    let fields = [number, mode.into(), 0, 0, links, 0, data.len() as u64, 0, 0, 0, 0, name.len() as u64 + 1, 0];
    b.extend(b"070701");
    b.extend(fields.iter().flat_map(|f| format!("{f:08X}").into_bytes()));
    b.extend(name.as_bytes());
    b.push(0);
    b.resize(begin + (b.len() - begin).next_multiple_of(4), 0);
    b.extend(data);
    b.resize(begin + (b.len() - begin).next_multiple_of(4), 0);
}

/// The start-up image in DATA without what `Own::joined` put behind it.
pub fn split(data: &[u8]) -> &[u8] {
    // (it has one program in it, and that is not large)
    let from = data.len().saturating_sub(16 << 20);
    let found = (4..8u64).find_map(|zeros| {
        let first = first(zeros);
        let at = data[from..].windows(first.len()).position(|w| w == first)?;
        (from + at).checked_sub(zeros as usize)
    });
    &data[..found.unwrap_or(data.len())]
}

/// Whether the start-up image DATA looks at the disk that it opens.
pub fn looks(data: &[u8]) -> bool {
    split(data).len() < data.len()
}

/// Whether the start-up image DATA, which looks at its disk, takes the one with OWN. (The program in it may be of another version than
/// this one.)
pub fn knows(data: &[u8], own: &Own) -> bool {
    data[split(data).len()..].windows(own.hash.len()).any(|w| w == own.hash.as_bytes())
}

// ---- in the start-up image

/// What the program `check` in an image does. The exit code: 1 when the start must not go on.
pub fn main() -> i32 {
    let line = fs::read_to_string("/proc/cmdline").unwrap_or_default();
    let hash = fs::read_to_string(format!("/{FOLDER}/hash")).unwrap_or_default();
    let disk = fits(&line).map_err(|_| Wrong::Unread).and_then(|name| match Disk::open(&format!("/dev/mapper/{name}")) {
        Ok(Some(disk)) => Ok(disk),
        _ => Err(Wrong::Unread),
    });
    end(disk.and_then(|disk| disk.is_own(hash.trim_end())), boot::starts_unsigned(""), NOTE, &refuse)
}

/// What comes of the look at the disk: the exit code. UNSIGNED: the firmware is known to start unsigned programs too. In NOTE is the
/// last refused start, and REFUSE tells the person before the computer.
fn end(looked: Result<(), Wrong>, unsigned: bool, note: &str, refuse: &dyn Fn(Wrong)) -> i32 {
    match looked {
        Ok(()) => {
            if let Some(told) = take(note) {
                println!("{told}");
            }
            0
        }
        Err(why) if unsigned => {
            println!("{}. Secure Boot is off, so your computer starts anyway.", why.words());
            0
        }
        Err(why) => {
            eprintln!("{}: startup stops here", why.words());
            let _ = leave(note, why);
            refuse(why);
            1
        }
    }
}

/// What a person reads who sits before it. The unit switches the computer off when this has returned.
fn refuse(why: Wrong) {
    let reason = match why {
        Wrong::Other => "This isn't the disk that your computer was set up with.".to_string(),
        why => format!("Couldn't start your computer: {}.", why.words()),
    };
    // (the boot screen would lie over it)
    let _ = sh::run(&["/usr/bin/plymouth", "quit"], sh::Io::Null, sh::Io::Null);
    let text = format!(
        "\n\n  {reason}\n  Nothing on the disk was started.\n\n  If you changed the disk yourself, turn off Secure Boot in the firmware's \
         settings.\n  Your computer shuts down in a minute.\n\n"
    );
    for screen in screens(&fs::read_to_string("/sys/class/tty/console/active").unwrap_or_default()) {
        let _ = fs::OpenOptions::new().write(true).custom_flags(libc::O_NOCTTY).open(screen).and_then(|mut f| f.write_all(text.as_bytes()));
    }
    std::thread::sleep(std::time::Duration::from_secs(60));
}

/// Where a person may read it: the computer's display, and the kernel's console when that is something else (a serial line).
/// CONSOLES is the kernel's list, whose last one `/dev/console` is.
fn screens(consoles: &str) -> &'static [&'static str] {
    let display = |name: &str| name.strip_prefix("tty").is_some_and(|n| n.bytes().all(|c| c.is_ascii_digit()));
    match consoles.split_whitespace().last() {
        Some(last) if display(last) => &["/dev/tty0"],
        _ => &["/dev/tty0", "/dev/console"],
    }
}

/// Leaves in the firmware's variable FILE that a start was refused, and WHY.
fn leave(file: &str, why: Wrong) -> io::Result<()> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    remove(file)?;
    // (kept without power, for programs of the start and of the system)
    let text = [&7u32.to_le_bytes()[..], format!("{now} {}", why as u8).as_bytes()].concat();
    // (a variable is made by one single write)
    fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(file)?.write_all(&text)
}

/// What `leave` left in FILE, as a sentence, and it is gone then. Anybody can write there: only a time and a known number are read.
fn take(file: &str) -> Option<String> {
    let b = fs::read(file).ok()?;
    let _ = remove(file);
    let text = String::from_utf8(b.get(4..)?.to_vec()).ok()?;
    let (time, why) = text.split_once(' ')?;
    let why = [Wrong::Unread, Wrong::Parts, Wrong::Other].into_iter().find(|w| (*w as u8).to_string() == why)?;
    let time = time.parse::<u32>().ok()?;
    Some(format!("startup was stopped at {} (UTC): {}", utc(time.into()), why.words()))
}

fn utc(secs: u64) -> String {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::gmtime_r(&(secs as libc::time_t), &mut tm) };
    let (year, month) = (tm.tm_year + 1900, tm.tm_mon + 1);
    format!("{year}-{month:02}-{:02} {:02}:{:02}", tm.tm_mday, tm.tm_hour, tm.tm_min)
}

/// A variable of the firmware's away; the kernel guards those that it does not know with the immutable flag.
fn remove(file: &str) -> io::Result<()> {
    if let Ok(f) = fs::File::open(file) {
        let none: libc::c_long = 0;
        // FS_IOC_SETFLAGS
        unsafe { libc::ioctl(f.as_raw_fd(), 0x4008_6602, &none) };
    }
    sh::rm_f(file)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::boot::{initramfs, pe};
    use crate::testutil::TempDir;

    /// One of a disk whose secret has a SHA-256 of these letters.
    pub fn own(letter: &str) -> Own {
        Own { program: b"\x7fELF, a program".to_vec(), name: "labyrinth-root".into(), hash: letter.repeat(64) }
    }

    fn crypt(start: u64, sectors: u64) -> Part {
        Part { start, sectors, kind: "crypt".into() }
    }

    /// An opened disk of 2048 sectors in a file with a btrfs' mark, and what BLOCK says at the secret's place.
    fn disk(t: &TempDir, block: &[u8]) -> (String, Disk) {
        let (path, mut b) = (t.p("disk"), vec![0; 1 << 20]);
        b[65536 + 64..][..8].copy_from_slice(b"_BHRfS_M");
        b[AT as usize..][..block.len()].copy_from_slice(block);
        fs::write(&path, b).unwrap();
        let disk = Disk { file: fs::File::open(&path).unwrap(), table: vec![crypt(0, 2048)], sectors: 2048 };
        (path, disk)
    }

    fn hash(block: &[u8]) -> String {
        match secret(block) {
            Found::Secret(hash) => hash,
            Found::Nothing => panic!("no secret"),
        }
    }

    #[test]
    fn an_image_knows_its_disk() {
        // (what the image itself has in it says nothing)
        let image = own("a").hash.into_bytes();
        let of = |letter: &str| [&image[..], &own(letter).joined(image.len() as u64)].concat();
        assert!(!looks(&image) && !looks(b"") && looks(&of("b")));
        assert!(knows(&of("b"), &own("b")) && !knows(&of("b"), &own("a")));
        // (with the program of another version)
        assert!(knows(&of("b"), &Own { program: b"\x7fELF, a newer one".to_vec(), ..own("b") }));
    }

    #[test]
    fn a_secret_is_whole_or_it_is_none() {
        let block = new(&[7; 32]);
        assert_eq!(block.len(), BLOCK);
        assert_ne!(hash(&block), hash(&new(&[8; 32])));
        for at in [0, 31, 32, 63, 64, 95] {
            let mut damaged = block.clone();
            damaged[at] ^= 1;
            assert_eq!(secret(&damaged), Found::Nothing, "byte {at}");
        }
        assert_eq!(secret(&block[..BLOCK - 1]), Found::Nothing);
        assert_eq!(secret(&[0; BLOCK]), Found::Nothing);
        // somebody else's, or a later kind of ours
        let mut other = block[..64].to_vec();
        other[29] = b'2';
        other.extend(Sha256::digest(&other));
        other.resize(BLOCK, 0);
        assert_eq!(secret(&other), Found::Nothing);
    }

    #[test]
    fn only_the_disk_with_the_secret_under_one_key_is_the_own_one() {
        let t = TempDir::new();
        let block = new(&[7; 32]);
        let (_, mut d) = disk(&t, &block);
        assert_eq!(d.is_own(&hash(&block)), Ok(()));
        assert_eq!(d.is_own(&hash(&new(&[8; 32]))), Err(Wrong::Other));
        assert_eq!(d.is_own(""), Err(Wrong::Other));
        assert!(!Disk { table: vec![crypt(0, 0)], sectors: 0, file: d.file.try_clone().unwrap() }.one_key());
        let linear = Part { kind: "linear".into(), ..crypt(0, 2048) };
        for table in [
            vec![],
            vec![crypt(0, 2047)],
            vec![crypt(1, 2048)],
            vec![linear.clone()],
            vec![crypt(0, 1024), crypt(1024, 1024)],
            vec![crypt(0, 2048), linear],
        ] {
            d.table = table.clone();
            assert_eq!(d.is_own(&hash(&block)), Err(Wrong::Parts), "{table:?}");
        }
        assert_eq!(disk(&t, &[]).1.is_own(""), Err(Wrong::Other), "none in the image and none on the disk are no match");
        let (path, d) = disk(&t, &block);
        fs::OpenOptions::new().write(true).open(path).unwrap().set_len(AT + 100).unwrap();
        assert_eq!(d.is_own(&hash(&block)), Err(Wrong::Unread));
    }

    #[test]
    fn a_secret_is_made_once_and_only_where_there_is_none() {
        let t = TempDir::new();
        let (path, d) = disk(&t, &[]);
        let before = fs::read(&path).unwrap();
        assert!(d.secret(&path, Make::No).unwrap_err().contains("no secret yet"));
        assert_eq!((d.secret(&path, Make::Later), d.is_own("")), (Ok("0".repeat(64)), Err(Wrong::Other)), "nothing was written");
        assert_eq!(fs::read(&path).unwrap(), before, "asked only");
        let made = d.secret(&path, Make::Now).unwrap();
        let after = fs::read(&path).unwrap();
        assert_eq!(hash(&after[AT as usize..][..BLOCK]), made);
        assert_eq!((&after[..AT as usize], &after[AT as usize + BLOCK..]), (&before[..AT as usize], &before[AT as usize + BLOCK..]));
        assert_eq!((d.secret(&path, Make::Now), d.secret(&path, Make::No)), (Ok(made.clone()), Ok(made.clone())), "it stays");
        assert_eq!(fs::read(&path).unwrap(), after);
        // a damaged one tells nothing any more
        let mut damaged = new(&[7; 32]);
        damaged[40] ^= 1;
        let (path, d) = disk(&t, &damaged);
        assert_ne!(d.secret(&path, Make::Now).unwrap(), made);
    }

    /// The keeper's service and a rollback, for one: the second waits, and takes what the first has made.
    #[test]
    fn two_that_make_one_at_once_get_the_same() {
        let t = TempDir::new();
        let (path, d) = disk(&t, &[]);
        let first = fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
        assert_eq!(unsafe { libc::flock(first.as_raw_fd(), libc::LOCK_EX) }, 0);
        let second = std::thread::spawn(move || d.secret(&path, Make::Now));
        while !second.is_finished() && !waits_for_a_lock() {
            std::thread::yield_now();
        }
        let block = new(&[7; 32]);
        first.write_all_at(&block, AT).unwrap();
        drop(first);
        assert_eq!(second.join().unwrap(), Ok(hash(&block)));
    }

    /// Whether a thread of this process stands in flock(2), or nobody may know that.
    fn waits_for_a_lock() -> bool {
        let tasks = fs::read_dir("/proc/self/task").unwrap().flatten();
        let mut calls = tasks.map(|t| fs::read_to_string(t.path().join("syscall")));
        calls.any(|c| c.is_ok_and(|c| c.split(' ').next() == Some(&libc::SYS_flock.to_string())))
            || fs::read_to_string("/proc/thread-self/syscall").is_err()
    }

    #[test]
    fn nothing_is_written_where_that_is_not_known_to_be_right() {
        let t = TempDir::new();
        // no btrfs
        let (path, d) = disk(&t, &[]);
        let mut b = fs::read(&path).unwrap();
        b[65536 + 64] = b'x';
        fs::write(&path, &b).unwrap();
        assert!(d.secret(&path, Make::Now).unwrap_err().ends_with("there's no btrfs on it"));
        assert_eq!(fs::read(&path).unwrap(), b);
        // a disk that cannot be read is not one without a secret
        let (path, d) = disk(&t, &[]);
        fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(AT + 100).unwrap();
        assert!(d.secret(&path, Make::Now).unwrap_err().starts_with("the disk's secret can't be read: "));
        assert_eq!(fs::metadata(&path).unwrap().len(), AT + 100);
        // another disk under the same name
        let (path, d) = disk(&t, &[]);
        fs::rename(&path, t.p("away")).unwrap();
        fs::write(&path, vec![0; 1 << 20]).unwrap();
        assert!(d.secret(&path, Make::Now).unwrap_err().ends_with("another disk took its place"));
        assert!(fs::read(&path).unwrap().iter().all(|b| *b == 0));
    }

    #[test]
    fn the_kernel_s_answer_is_read_part_by_part() {
        let answer = |parts: &[(u64, u64, &str)], flags: u32| {
            let mut b = vec![0u8; HEAD];
            b[16..20].copy_from_slice(&(HEAD as u32).to_ne_bytes());
            b[20..24].copy_from_slice(&(parts.len() as u32).to_ne_bytes());
            b[28..32].copy_from_slice(&flags.to_ne_bytes());
            for (start, sectors, kind) in parts {
                let next = b.len() - HEAD + 40 + 24;
                b.extend([start.to_ne_bytes(), sectors.to_ne_bytes()].concat());
                b.extend([[0; 4], (next as u32).to_ne_bytes()].concat());
                let mut name = kind.as_bytes().to_vec();
                name.resize(16 + 24, 0);
                b.extend(name);
            }
            b
        };
        let two = answer(&[(0, 8, "crypt"), (8, 16, "linear")], 0);
        assert_eq!(parts(&two), Some(vec![crypt(0, 8), Part { start: 8, sectors: 16, kind: "linear".into() }]));
        assert_eq!(parts(&answer(&[], 0)), Some(vec![]));
        assert_eq!(parts(&answer(&[(0, 8, "crypt")], 1 << 8)), None, "it had no room for all");
        assert_eq!(parts(&two[..HEAD + 70]), None, "cut short");
    }

    /// `disk` with a btrfs on MANY disks, by whose superblock its UUID is one of 01.
    fn on_many(t: &TempDir, many: u64) -> (String, Disk) {
        let (path, d) = disk(t, &[]);
        let f = fs::OpenOptions::new().write(true).open(&path).unwrap();
        f.write_all_at(&many.to_le_bytes(), SUPERBLOCK + 136).unwrap();
        f.write_all_at(&[1; 16], SUPERBLOCK + 32).unwrap();
        (path, d)
    }

    #[test]
    fn only_a_btrfs_alone_on_an_encrypted_disk_gets_its_images() {
        let t = TempDir::new();
        let (path, d) = on_many(&t, 1);
        let line = "root=/dev/mapper/labyrinth-root noresume";
        let (program, before) = ("/proc/self/exe", fs::read(&path).unwrap());
        let refused = |d: &Disk, kind, line, program| d.own(&path, kind, line, program, Make::Now).unwrap_err();
        assert!(refused(&d, "ext4", line, program).why.contains("has ext4 on it"));
        assert!(refused(&d, "btrfs", "root=/dev/sda2 noresume", program).why.contains("root=/dev/sda2"));
        let cut = t.p("cut");
        fs::write(&cut, b"\x7fELF\x02\x01").unwrap();
        for (program, why) in [(&cut[..], "isn't complete"), ("/none", "/none: ")] {
            let refused = refused(&d, "btrfs", line, program);
            assert!(refused.why.contains(why) && refused.for_now, "{refused:?}");
        }
        for (kind, line, why) in [("ext4", line, "has ext4 on it"), ("btrfs", "root=/dev/sda2 noresume", "root=/dev/sda2")] {
            let refused = refused(&d, kind, line, "/none");
            assert!(refused.why.contains(why) && !refused.for_now, "{refused:?}");
        }
        let two = Disk { table: vec![crypt(0, 1024), crypt(1024, 1024)], sectors: 2048, file: d.file.try_clone().unwrap() };
        assert_eq!(refused(&two, "btrfs", line, "/none"), Wrong::Parts.words().into(), "the disk is the reason, whatever else is missing");
        assert!(d.own(&path, "btrfs", line, program, Make::No).unwrap_err().why.contains("no secret yet"));
        assert_eq!(fs::read(&path).unwrap(), before, "nothing was written");
        let own = d.own(&path, "btrfs", line, program, Make::Now).unwrap();
        assert_eq!((own.name.as_str(), d.is_own(&own.hash)), ("labyrinth-root", Ok(())));
        assert_eq!(d.own(&path, "btrfs", line, program, Make::No), Ok(own));
        let (_, d) = on_many(&t, 2);
        assert!(refused(&d, "btrfs", line, program).why.starts_with(MANY));
        let many = refused(&d, "btrfs", line, "/none");
        assert!(many.why.starts_with(MANY) && !many.for_now, "{many:?}");
    }

    #[test]
    fn a_disk_beside_an_encrypted_one_is_known() {
        let t = TempDir::new();
        let there = |many| superblock(&on_many(&t, many).1.file).unwrap();
        let devices = t.p("01010101-0101-0101-0101-010101010101/devices");
        fs::create_dir_all(format!("{devices}/sda2")).unwrap();
        fs::create_dir_all(format!("{devices}/dm-0/dm")).unwrap();
        fs::write(format!("{devices}/dm-0/dm/uuid"), "LVM-1").unwrap();
        assert!(!beside_a_key(&there(2), &t.p("")), "none of them is encrypted");
        fs::write(format!("{devices}/dm-0/dm/uuid"), "CRYPT-LUKS2-1").unwrap();
        assert!(beside_a_key(&there(2), &t.p("")));
        assert!(!beside_a_key(&there(1), &t.p("")), "alone on its disk");
        assert!(beside_a_key(&there(2), "/none"), "the kernel says nothing");
    }

    #[test]
    fn a_start_goes_on_only_from_the_own_disk_or_where_nothing_is_protected() {
        let t = TempDir::new();
        let (note, refused) = (t.p("note"), std::cell::RefCell::new(vec![]));
        let refuse = |why| {
            assert!(std::path::Path::new(&note).exists(), "written down before the minute, in which somebody may switch it off");
            refused.borrow_mut().push(why);
        };
        assert_eq!(end(Ok(()), false, &note, &refuse), 0);
        for why in [Wrong::Unread, Wrong::Parts, Wrong::Other] {
            assert_eq!(end(Err(why), true, &note, &refuse), 0);
            assert!(refused.borrow().is_empty() && !std::path::Path::new(&note).exists());
            assert_eq!(end(Err(why), false, &note, &refuse), 1);
            assert_eq!(refused.take(), [why]);
            assert_eq!(end(Ok(()), false, &note, &refuse), 0);
            assert!(!std::path::Path::new(&note).exists(), "told once");
        }
    }

    #[test]
    fn a_program_that_was_cut_short_is_known() {
        // (this one has its table of sections at its end as well)
        let program = fs::read("/proc/self/exe").unwrap();
        assert!(whole_program(&program));
        for cut in [program.len() - 1, program.len() / 2, 4096, 50, 4, 0] {
            assert!(!whole_program(&program[..cut]), "{cut}");
        }
        assert!(!whole_program(b"#!/bin/sh"));
    }

    #[test]
    fn a_superblock_says_on_how_many_disks_the_file_system_is() {
        let t = TempDir::new();
        let (_, d) = disk(&t, &[]);
        let mut superblock = d.block(65536).unwrap();
        for many in [1u64, 2, 300] {
            superblock[136..144].copy_from_slice(&many.to_le_bytes());
            assert_eq!(devices(&superblock), many);
        }
    }

    #[test]
    fn what_is_on_top_of_an_encrypted_disk_is_known_by_what_is_below() {
        let t = TempDir::new();
        let (array, crypt) = (t.p("md0"), t.p("dm-0"));
        fs::create_dir_all(format!("{crypt}/dm")).unwrap();
        fs::create_dir_all(format!("{array}/slaves")).unwrap();
        fs::create_dir_all(format!("{array}/md0p1")).unwrap();
        fs::write(format!("{array}/md0p1/partition"), "1").unwrap();
        fs::write(format!("{crypt}/dm/uuid"), "LVM-1").unwrap();
        std::os::unix::fs::symlink(&crypt, format!("{array}/slaves/dm-0")).unwrap();
        assert!(!above_a_key(&array, 0));
        fs::write(format!("{crypt}/dm/uuid"), "CRYPT-LUKS2-1").unwrap();
        assert!([&crypt, &array, &format!("{array}/md0p1")].iter().all(|sys| above_a_key(sys, 0)));
    }

    #[test]
    fn a_line_that_could_start_another_disk_is_refused() {
        let disk = "root=/dev/mapper/labyrinth-root";
        for more in ["noresume", "resume=/dev/mapper/labyrinth-root resume_offset=5", "noresume resume=UUID=1"] {
            assert_eq!(fits(&format!("quiet {disk} rw {more}")), Ok("labyrinth-root".into()), "{more}");
        }
        for (more, why) in [
            ("", "the command line doesn't say where a hibernated system is: it needs noresume"),
            ("resume=UUID=1", "the command line has resume=UUID=1: it needs noresume"),
            ("resume=/dev/mapper/labyrinth-root resume=UUID=1", "the command line has resume=/dev/mapper/labyrinth-root: "),
        ] {
            assert!(fits(&format!("{disk} {more}")).unwrap_err().starts_with(why), "{more}");
        }
        assert!(fits(&format!("{disk} noresume rdinit=/bin/sh")).unwrap_err().contains("rdinit=/bin/sh"));
        for word in ["noresume=0", "noresumed", "rd.noresume"] {
            assert!(fits(&format!("{disk} {word}")).is_err(), "{word}");
        }
        for root in [
            "",
            "root=/dev/mapper/a \"root=UUID=1\"",
            "root=/dev/mapper/a 'root=UUID=1'",
            "root=UUID=1",
            "root=/dev/mapper/",
            "root=/dev/mapper/a/b",
            "root=/dev/mapper/a root=/dev/sda2",
            "root=/dev/mapper/a.b",
        ] {
            assert!(fits(&format!("{root} noresume")).unwrap_err().contains("another disk can have as well"), "{root}");
        }
    }

    #[test]
    fn the_disk_of_a_folder_is_that_of_the_mount_it_is_in() {
        let mounts = "28 1 0:28 / /home/b rw - xfs /dev/sdd1 rw\n29 1 0:29 /@ / rw shared:1 - btrfs /dev/mapper/a rw\n30 29 0:30 / /run rw - tmpfs tmpfs rw\n\
                      31 30 0:31 / /run/top\\040b rw - btrfs /dev/mapper/b rw\n32 30 0:32 / /run/top\\040b rw - ext4 /dev/sdc1 rw\n";
        let on = |path| mounted(mounts, path).unwrap();
        assert_eq!(on("/"), ("btrfs".into(), "/dev/mapper/a".into()));
        assert_eq!(on("/home/b/c"), ("xfs".into(), "/dev/sdd1".into()), "in whatever order they are");
        assert_eq!(on("/runs"), ("btrfs".into(), "/dev/mapper/a".into()));
        assert_eq!(on("/run/x"), ("tmpfs".into(), "tmpfs".into()));
        assert_eq!(on("/run/top b/@"), ("ext4".into(), "/dev/sdc1".into()), "the one on top");
        assert_eq!(mounted("", "/"), None);
    }

    /// The entries of an archive: each name with its mode and its content.
    fn entries(mut b: &[u8]) -> Vec<(String, u32, Vec<u8>)> {
        let mut found = vec![];
        loop {
            assert_eq!(&b[..6], b"070701");
            let field = |n: usize| usize::from_str_radix(std::str::from_utf8(&b[6 + n * 8..][..8]).unwrap(), 16).unwrap();
            let (mode, size, name) = (field(1) as u32, field(6), field(11));
            let data = (110 + name).next_multiple_of(4);
            let text = String::from_utf8(b[110..110 + name - 1].to_vec()).unwrap();
            if text == "TRAILER!!!" {
                assert_eq!(b.len(), data);
                return found;
            }
            found.push((text, mode, b[data..data + size].to_vec()));
            b = &b[(data + size).next_multiple_of(4)..];
        }
    }

    #[test]
    fn an_image_gets_the_program_the_hash_and_what_waits_for_them() {
        let own = own("a");
        let found = entries(&own.joined(0)[4..]);
        let file = |name: &str| found.iter().find(|e| e.0 == name).map(|e| (e.1, String::from_utf8_lossy(&e.2).into_owned())).unwrap();
        assert_eq!(file("usr/lib/labyrinth-own-disk/check"), (0o100755, "\x7fELF, a program".into()));
        assert_eq!(file("usr/lib/labyrinth-own-disk/hash"), (0o100644, format!("{}\n", "a".repeat(64))));
        let (_, unit) = file("etc/systemd/system/labyrinth-own-disk.service");
        for line in [
            "Requires=dev-mapper-labyrinth\\x2droot.device",
            "After=dev-mapper-labyrinth\\x2droot.device cryptsetup.target",
            "TimeoutStartSec=5min",
            "ExecStart=/usr/lib/labyrinth-own-disk/check",
            "FailureAction=poweroff-force",
            "Before=systemd-hibernate-resume.service systemd-fsck-root.service sysroot.mount initrd-root-device.target",
        ] {
            assert!(unit.lines().any(|l| l == line), "{line}\n{unit}");
        }
        // (a condition that is not met would count as done)
        assert!(!unit.contains('@') && !unit.contains("Condition") && !unit.contains("ExecStart=-"), "{unit}");
        for waits in ["systemd-hibernate-resume.service", "sysroot.mount"] {
            let (_, text) = file(&format!("etc/systemd/system/{waits}.d/labyrinth-own-disk.conf"));
            assert_eq!(text, "[Unit]\nRequires=labyrinth-own-disk.service\nAfter=labyrinth-own-disk.service\n");
        }
        // each folder before what is in it
        for (n, (name, ..)) in found.iter().enumerate() {
            let above = name.rsplit_once('/').map(|(dir, _)| dir);
            assert!(above.is_none_or(|dir| found[..n].iter().any(|e| e.0 == dir && e.1 == 0o40755)), "{name}");
        }
        assert_ne!(own.id(), super::tests::own("b").id());
        assert_ne!(own.id(), Own { program: b"\x7fELF, a newer one".to_vec(), ..own.clone() }.id());
    }

    #[test]
    fn what_was_joined_begins_at_four_and_is_found_again() {
        for size in 40..48u64 {
            let image: Vec<u8> = (0..size as u8).collect();
            let joined = own("a").joined(size);
            let begin = joined.iter().position(|b| *b != 0).unwrap();
            assert_eq!((size as usize + begin) % 4, 0);
            // (what is packed with lz4 ends for the kernel only with a length of 0, which is four bytes)
            assert!((4..8).contains(&begin), "{begin}");
            assert_eq!(split(&[&image[..], &joined].concat()), image);
            assert_eq!(split(&image), image);
        }
        // (the program in it is larger than those of the tests)
        let large = Own { program: vec![7; 3 << 20], ..own("a") }.joined(40);
        assert_eq!(split(&[&[1; 40][..], &large].concat()), [1; 40]);
        // one that is packed, which ends where nobody can tell
        let t = TempDir::new();
        let image = initramfs::tests::cpio(&[("init", &b"the first program"[..])]);
        fs::write(t.p("i"), image).unwrap();
        let (code, packed) = sh::capture(&["zstd", "-qc", &t.p("i")], sh::Io::Inherit);
        assert_eq!(code, 0);
        assert!(initramfs::whole(&packed));
        let whole = [&packed[..], &own("a").joined(packed.len() as u64)].concat();
        assert!(initramfs::whole(&whole));
        assert!(!initramfs::whole(&whole[10..]));
    }

    #[test]
    fn a_section_with_something_joined_is_known_by_that() {
        let t = TempDir::new();
        let (image, out) = (t.p("image"), t.p("uki"));
        fs::write(&image, b"start-up image").unwrap();
        let section = |own: &Own| [(".initrd", pe::Source::Joined(image.clone(), own.joined(14)))];
        assert_eq!(section(&own("a"))[0].1.read().unwrap(), [&b"start-up image"[..], &own("a").joined(14)].concat());
        let stub = pe::tests::stub();
        let mut b = vec![];
        pe::write(&stub, &section(&own("a")), &mut b).unwrap();
        fs::write(&out, &b).unwrap();
        assert_eq!(split(&pe::section(&out, ".initrd").unwrap()), b"start-up image");
        assert!(pe::matches(&stub, &section(&own("a")), &out));
        assert!(!pe::matches(&stub, &section(&own("b")), &out), "of another disk");
        assert!(!pe::matches(&stub, &[(".initrd", pe::Source::File(image.clone()))], &out));
    }

    #[test]
    fn a_refusal_is_shown_once_on_each_screen() {
        for own_display in ["tty0\n", "ttyS0 tty0\n", "tty1\n"] {
            assert_eq!(screens(own_display), ["/dev/tty0"], "{own_display:?}");
        }
        for another in ["tty0 ttyS0\n", "ttyS0\n", "hvc0\n", "ttyAMA0\n", ""] {
            assert_eq!(screens(another), ["/dev/tty0", "/dev/console"], "{another:?}");
        }
    }

    #[test]
    fn a_refused_start_is_told_once_and_only_as_it_was_left() {
        let t = TempDir::new();
        let note = t.p("note");
        assert_eq!(take(&note), None);
        for why in [Wrong::Unread, Wrong::Parts, Wrong::Other] {
            leave(&note, why).unwrap();
            let told = take(&note).unwrap();
            assert!(told.starts_with("startup was stopped at 20") && told.ends_with(why.words()), "{told}");
            assert_eq!(take(&note), None, "told once");
        }
        for odd in
            ["", "\x07\0\0", "\x07\0\0\x001766630000 9", "\x07\0\0\x001766630000 3 of mine", "\x07\0\0\0now 3", "\x07\0\0\x0099999999999 3"]
        {
            fs::write(&note, odd).unwrap();
            assert_eq!(take(&note), None, "{odd:?}");
        }
        assert_eq!(utc(1_766_630_000), "2025-12-25 02:33");
    }
}
