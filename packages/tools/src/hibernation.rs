//! A hibernated system's image, looked for before labyrinth-rescue or labyrinth-rollback mounts the system's btrfs read-write
//! (LAB-146), and before an older version started from the boot menu does (labyrinth-boot-keeper guard, LAB-183). A hibernated
//! system comes back with its file systems as its memory knew them: when their files changed in the meantime, it goes on
//! writing over them and damages the file system. So the first two refuse while an image waits, and say what to do: start the
//! computer once and shut it down, or discard the image on purpose (`discard`); the guard starts the hibernated system again.
//!
//! What the kernel leaves (kernel/power/swap.c, `struct swsusp_header`; the page is the machine's): the image goes into the swap
//! area, and the area's first page, whose last ten bytes are the swap signature ("SWAPSPACE2"), gets the image's signature
//! ("S1SUSPEND") there, with the swap signature kept in the ten bytes before it. At the next start the kernel resumes only from
//! an area with that signature, and puts the swap signature back first; swapon(8) does the same to an image nobody resumed. So
//! the signature alone decides whether an image waits, and putting the swap signature back discards it: `discard` writes those
//! ten bytes and nothing else, straight to the device, as the kernel does (a mount to write the file would change the file
//! system before the image is gone).
//!
//! Where it looks (`Swaps`): every swap file and partition that the /etc/fstab of the system names, and nowhere else; a swap file that
//! a rollback left in another system is looked at there (`others`). An image in any other swap area is not found, also when resume= on
//! the system's kernel line names that area. The btrfs is mounted read-only without its log replayed (`READ_ONLY`: a plain read-only
//! mount writes that log into the file system), and another file system through a device that takes no writes (`shield`). What cannot be
//! read (an encrypted swap that is not open, a swap file that is not there) is `Found::Unknown` with the reason, never "no image".
//! A swap that only the running system opens (`opened_late`) needs no question while it is closed: no start-up image takes up what is in it.
//! labyrinth-hibernated (LAB-207) runs all this as root for anybody at the computer and on any disk, also one made up to do harm.
//! So a file of the system is opened only when it is a plain file of its own file system (`Files`), and what fstab calls a swap
//! partition only when it is a disk (`named_device`): opening some other devices does something, /dev/watchdog restarts the
//! computer. And nothing goes by what anybody may write: a mount can have the name of any disk (`mounted`).
//!
//! systemd notes in the firmware where it hibernated to, whatever fstab says (the EFI variable HibernateLocation, `noted`). Only
//! the guard can go by that note: the start of a system with the same ID in its os-release clears it, and that is the running
//! system's start for the rollback, and the USB stick's for the rescue. The guard's unit runs before the one that clears it.

use crate::boot::{self, at};
use crate::boot_keeper::{self, efi_string};
use crate::crypttab::{self, Table};
use crate::pycompat::json;
use crate::rollback;
use crate::sh::{self, Io};
use std::fs;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{FileExt, FileTypeExt, MetadataExt, OpenOptionsExt};
use std::time::{Duration, Instant};

/// The subvolume of the installed system: the installer's name for it, and the one labyrinth-rollback gives the next system.
const SYSTEM: &str = "@";

/// The options of a btrfs mount that writes nothing: mount(8)'s `ro` alone still replays the log (btrfs(5)).
pub const READ_ONLY: &str = "ro,rescue=nologreplay";
const SWAP_SIGNATURES: [&[u8]; 2] = [b"SWAPSPACE2", b"SWAP-SPACE"];
/// The kernel's, and those of user-space hibernation, which swapon(8) knows too.
const IMAGE_SIGNATURES: [&[u8]; 4] = [b"S1SUSPEND", b"S2SUSPEND", b"ULSUSPEND", b"LINHIB0001"];
/// The page sizes a kernel may have: the smallest first, since what follows the first page may be anything.
const PAGES: [usize; 5] = [4096, 8192, 16384, 32768, 65536];

/// What the first page of a swap area says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Header {
    Swap,
    /// an image; the size of its page
    Image(usize),
    Luks,
    Other,
}

/// The first page of a swap area read from its first bytes (up to 64 KiB).
pub fn header(b: &[u8]) -> Header {
    for page in PAGES.into_iter().filter(|p| b.len() >= *p) {
        let end = &b[page - 10..page];
        if SWAP_SIGNATURES.contains(&end) {
            return Header::Swap;
        }
        if IMAGE_SIGNATURES.iter().any(|s| end.starts_with(s)) {
            return Header::Image(page);
        }
    }
    if b.starts_with(b"LUKS\xba\xbe") {
        return Header::Luks;
    }
    Header::Other
}

/// Where an image is: a swap file (its path now), or a swap partition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    File(String),
    Device(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Found {
    #[default]
    Nothing,
    /// an image: the swap area in words, and where it is
    Image(String, Place),
    /// it cannot be said: why
    Unknown(String),
}

/// What `look` found out about the system on a btrfs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Looked {
    pub found: Found,
    /// the btrfs is mounted read-write already (the running system's own): it has changed since any image was written
    pub in_use: bool,
}

/// Why nothing may be changed while the image in AREA waits on the system on DEV, and what to do.
pub fn refusal(dev: &str, area: &str, in_use: bool) -> String {
    let discard = format!("labyrinth-rollback --device {dev} discard-hibernation");
    if in_use {
        return format!(
            "{area} holds the image of a hibernated system, but the file system on {dev} is in use and has changed since: a start \
             that brings the image back would damage it. Discard the image ('{discard}'), then run this again"
        );
    }
    format!(
        "the system on {dev} is hibernated: {area} holds what was open, and its next start brings that back. Changing its files \
         before that would damage the file system then. Start the computer normally once and shut it down, then run this again; or, \
         when it does not start, discard the image on purpose ('{discard}'): what was open and not saved is then lost"
    )
}

/// Why it cannot be said (WHY) whether the system on DEV is hibernated, and what that means.
pub fn unknown(dev: &str, why: &str) -> String {
    format!(
        "whether the system on {dev} is hibernated cannot be checked: {why}. If it is, changing its files now would damage the file \
         system when it comes back"
    )
}

/// The first 64 KiB from byte START of a file or a device (less at its end), from the disk rather than from memory where it can.
pub fn head(path: &str, start: u64) -> io::Result<Vec<u8>> {
    // (O_NONBLOCK: the kernel would pull in the tray of a CD drive that is open)
    head_of(&fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path)?, start)
}

fn head_of(f: &fs::File, start: u64) -> io::Result<Vec<u8>> {
    unsafe { libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    let mut b = vec![0; 65536];
    let mut n = 0;
    while n < b.len() {
        match f.read_at(&mut b[n..], start + n as u64)? {
            0 => break,
            k => n += k,
        }
    }
    b.truncate(n);
    Ok(b)
}

/// The machine's page size: what a swap file's resume offset counts in.
fn page_size() -> u64 {
    unsafe { libc::sysconf(libc::_SC_PAGESIZE) as u64 }
}

/// Whether PATH is there, waited for until UNTIL: a disk may answer, and udev name it, only some time after the start.
fn there(path: &str, until: Instant) -> bool {
    loop {
        if sh::exists(path) {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// What the swap area on DEVICE starts with, read again until UNTIL while it is nothing known: a swap encrypted with a new key at
/// every start is there some moments before a swap area is made in it. With DEVICE itself.
fn settled(device: &str, until: Instant) -> (String, io::Result<Header>) {
    wait_for(device);
    loop {
        let found = head(device, 0).map(|b| header(&b));
        if !matches!(found, Ok(Header::Other)) || Instant::now() >= until {
            return (device.into(), found);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The disk or partition that PATH leads to, by the kernel's name for it (/dev/dm-0 for /dev/mapper/root); None when it is anything
/// else. The path is followed once, and nothing that is put in its place afterwards changes the answer. The device itself is not
/// opened for that (O_PATH). And it is followed inside /dev only: whoever says this path, in an fstab or to `labyrinth-hibernated`,
/// could otherwise learn what is in a folder that is closed to them, by the answer or by the time it takes. (Anybody can put a link
/// into /dev/shm, too, but that is a mount of its own, where `openat2` does not go.)
pub fn named_device(path: &str) -> Option<String> {
    let dev = fs::File::open("/dev").ok()?;
    let found = openat2(&dev, path.strip_prefix("/dev/")?, libc::O_PATH, libc::RESOLVE_BENEATH).ok()?.metadata().ok()?;
    if !found.file_type().is_block_device() {
        return None;
    }
    let (major, minor) = (libc::major(found.rdev()), libc::minor(found.rdev()));
    let known = fs::read_to_string(format!("/sys/dev/block/{major}:{minor}/uevent")).ok()?;
    known.lines().find_map(|l| l.strip_prefix("DEVNAME=")).map(|name| format!("/dev/{name}"))
}

/// The largest text file of a system that is read.
const TEXT: u64 = 1 << 20;

/// The files of a system that is mounted somewhere, opened as that system would open them: a link leads to where it leads there,
/// never out of its file system. Only plain files are opened.
struct Files(fs::File);

impl Files {
    /// The system in SUBVOLUME ("" for the top) of the file system mounted at TOP; none of these folders may be a link.
    fn of(top: &str, subvolume: &str) -> io::Result<Files> {
        let top = fs::File::open(top)?;
        let path = if subvolume.is_empty() { "." } else { subvolume };
        openat2(&top, path, libc::O_PATH | libc::O_DIRECTORY, libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS).map(Files)
    }

    /// PATH opened for reading; LINK: also when it is a link itself.
    fn open(&self, path: &str, link: bool) -> io::Result<fs::File> {
        let nofollow = if link { 0 } else { libc::O_NOFOLLOW };
        // nothing waits for a pipe's other end
        let f = openat2(&self.0, path, libc::O_RDONLY | libc::O_NONBLOCK | nofollow, libc::RESOLVE_IN_ROOT)?;
        if !f.metadata()?.is_file() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "it is not a plain file"));
        }
        Ok(f)
    }

    /// The text of PATH; None: there is no such file. A link that leads nowhere is an error: what it leads to may be on a file system of
    /// its own (NixOS has both files that are read here in its store).
    fn text(&self, path: &str) -> io::Result<Option<String>> {
        let f = match self.open(path, true) {
            Err(e) if missing(&e) => {
                let itself = openat2(&self.0, path, libc::O_PATH | libc::O_NOFOLLOW, libc::RESOLVE_IN_ROOT);
                return if itself.is_ok() { Err(e) } else { Ok(None) };
            }
            f => f?,
        };
        let mut text = vec![];
        f.take(TEXT + 1).read_to_end(&mut text)?;
        if text.len() as u64 > TEXT {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "it is too large"));
        }
        Ok(Some(String::from_utf8_lossy(&text).into_owned()))
    }

    /// The text of all files in the folder PATH, which need not be there. An error: also when that is too much for a system's own.
    fn drop_ins(&self, path: &str) -> io::Result<String> {
        let dir = match openat2(&self.0, path, libc::O_PATH | libc::O_DIRECTORY, libc::RESOLVE_IN_ROOT) {
            Err(e) if missing(&e) => return Ok(String::new()),
            dir => dir?,
        };
        let names: Vec<_> = fs::read_dir(format!("/proc/self/fd/{}", dir.as_raw_fd()))?.take(SWAPS + 1).collect::<io::Result<_>>()?;
        if names.len() > SWAPS {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "it has too many files"));
        }
        let mut all = String::new();
        for name in names {
            all += &self.text(&format!("{path}/{}", name.file_name().to_string_lossy()))?.unwrap_or_default();
            all.push('\n');
            if all.len() as u64 > TEXT {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "its files are too large"));
            }
        }
        Ok(all)
    }
}

fn missing(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory)
}

/// Where PATH of the system at ROOT is, with each link in it followed as that system follows it: none leads out of it.
pub fn place(root: &str, path: &str) -> io::Result<String> {
    let found = opened(&fs::File::open(at(root, "/"))?, path, libc::O_PATH, libc::RESOLVE_IN_ROOT)?;
    fs::read_link(format!("/proc/self/fd/{}", found.as_raw_fd())).map(|p| p.to_string_lossy().into_owned())
}

/// openat2(2), which leaves the file system that DIR is on for nothing.
fn openat2(dir: &fs::File, path: &str, flags: i32, resolve: u64) -> io::Result<fs::File> {
    opened(dir, path, flags, resolve | libc::RESOLVE_NO_XDEV)
}

/// The same, also into what is mounted below DIR.
fn opened(dir: &fs::File, path: &str, flags: i32, resolve: u64) -> io::Result<fs::File> {
    let path = std::ffi::CString::new(path)?;
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (flags | libc::O_CLOEXEC) as u64;
    how.resolve = resolve | libc::RESOLVE_NO_MAGICLINKS;
    let size = std::mem::size_of::<libc::open_how>();
    loop {
        let fd = unsafe { libc::syscall(libc::SYS_openat2, dir.as_raw_fd(), path.as_ptr(), &how, size) };
        if fd >= 0 {
            return Ok(unsafe { fs::File::from_raw_fd(fd as i32) });
        }
        // The kernel gives up on a path with `..` in it (/etc/os-release leads to ../usr/lib/os-release) when anything on this computer
        // is renamed or mounted in that moment, and wants to be asked again. Anybody can keep it busy with that, so that it takes a
        // thousand tries. There is no end to them: that nobody found it would say that it is not there.
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(libc::EAGAIN) {
            return Err(e);
        }
    }
}

/// The disks or partitions that the first field of a line in an fstab may mean. For a /dev/mapper/NAME, the line for it in the crypttab of
/// the same system comes with it: every Labyrinth has the same names, so what is open here under one may be another system's.
pub type Named<'a> = &'a dyn Fn(&str, Option<&crypttab::Line>) -> Vec<String>;

/// udev's link for SPEC, the first field of a line in an fstab. As blkid reads it, a value may be in quotes: UUID="...".
pub fn udev_link(spec: &str) -> Option<String> {
    let bare = |v: &str| ['"', '\''].into_iter().find_map(|q| v.strip_prefix(q)?.strip_suffix(q)).unwrap_or(v).to_string();
    match spec.split_once('=') {
        Some((tag, value)) => boot_keeper::device(&format!("{tag}={}", bare(value))),
        None => boot_keeper::device(spec),
    }
}

/// The one that udev's link leads to, under ROOT/dev, waited for until UNTIL, and with a LINE, as in `Named`, all that it may mean (`meant`).
fn linked(root: &str, spec: &str, line: Option<&crypttab::Line>, until: Instant) -> Vec<String> {
    let device = udev_link(spec).map(|d| at(root, &d)).filter(|d| there(d, until));
    // the tests' devices are files
    let device = device.and_then(|d| if root.is_empty() { named_device(&d) } else { Some(d) });
    match (device, line) {
        (Some(d), Some(l)) if root.is_empty() => meant("/sys/class/block", "/run/udev/data", &d, l),
        (device, _) => device.into_iter().collect(),
    }
}

/// The opened disk DEVICE, unless it is another one than LINE opens, and each partition that LINE may mean as well and that is not open
/// there. A disk and its copy have one name and one link of udev's, which leads to either of them: an image in the opened one counts, but
/// that there is none in it says nothing of the other, which reads as encrypted. For a UUID the one counts that cryptsetup gave the
/// opened disk (`CRYPT-LUKS2-`, the UUID without its dashes, `-NAME`). SYS as in `is_on`, UDEV where udev keeps what it knows of each.
fn meant(sys: &str, udev: &str, device: &str, line: &crypttab::Line) -> Vec<String> {
    let link = udev_link(&line.device).unwrap_or_default();
    let found = named_device(&link);
    let under = |p: &String| is_on(sys, device, p);
    let all: Vec<String> = match line.uuid() {
        Some(uuid) => {
            let note = fs::read_to_string(format!("{sys}/{}/dm/uuid", device.trim_start_matches("/dev/"))).unwrap_or_default();
            if note.split('-').nth(2) != Some(&uuid.replace('-', "")) && !found.as_ref().is_some_and(under) {
                return vec![];
            }
            with_uuid(sys, udev, &uuid).into_iter().chain(found).collect()
        }
        // (one that is not there is a doubt, too)
        None => vec![found.unwrap_or(link)],
    };
    [device.to_string()].into_iter().chain(all.into_iter().filter(|p| !under(p))).collect()
}

/// The disks and partitions in which udev found UUID. Nothing is read from them for it. SYS and UDEV as in `meant`.
fn with_uuid(sys: &str, udev: &str, uuid: &str) -> Vec<String> {
    let has = |name: &String| {
        let number = fs::read_to_string(format!("{sys}/{name}/dev")).unwrap_or_default();
        let known = fs::read_to_string(format!("{udev}/b{}", number.trim())).unwrap_or_default();
        known.lines().any(|l| l.strip_prefix("E:ID_FS_UUID=").is_some_and(|id| id.eq_ignore_ascii_case(uuid)))
    };
    let names = fs::read_dir(sys).into_iter().flatten().flatten().map(|d| d.file_name().to_string_lossy().into_owned());
    names.filter(has).map(|name| format!("/dev/{}", name.replace('!', "/"))).collect()
}

/// The opened disk DEVICE is on PARTITION, directly or with others of cryptsetup's in between. SYS is where the kernel lists what is on what.
fn is_on(sys: &str, device: &str, partition: &str) -> bool {
    let name = |d: &str| d.trim_start_matches("/dev/").replace('/', "!");
    let (mut on, partition) = (vec![name(device)], name(partition));
    // (more than two in between are none of cryptsetup's)
    for _ in 0..4 {
        let under = on.iter().flat_map(|d| fs::read_dir(format!("{sys}/{d}/slaves"))).flatten().flatten();
        on = under.map(|d| d.file_name().to_string_lossy().into_owned()).collect();
        if on.contains(&partition) {
            return true;
        }
    }
    false
}

/// Where the swap file PATH of the system in SUBVOLUME with these lines in its FSTAB is: the subvolume of its file system, and the path
/// in that one. A line may mount another subvolume above the file; None: it mounts something else there, or does not name the subvolume.
fn swap_file(fstab: &[Vec<String>], subvolume: &str, path: &str) -> Option<(String, String)> {
    let root = fstab.iter().find(|f| f.get(1).is_some_and(|at| at == "/")).map(|f| &f[0]);
    let under = |f: &&Vec<String>| {
        let at = f.get(1).filter(|at| at.starts_with('/')).map(|at| at.trim_end_matches('/'))?;
        path.strip_prefix(at).filter(|rest| !at.is_empty() && rest.starts_with('/')).map(|rest| (at.len(), (*f).clone(), rest.to_string()))
    };
    let Some((_, line, rest)) = fstab.iter().filter_map(|f| under(&f)).max_by_key(|m| m.0) else {
        return Some((subvolume.into(), path.into()));
    };
    let other = line.get(3).filter(|_| line.get(2).is_some_and(|t| t == "btrfs") && Some(&line[0]) == root)?;
    Some((other.split(',').find_map(|o| o.strip_prefix("subvol="))?.trim_matches('/').into(), rest))
}

/// The swap file that a line of the FSTAB names (SPEC, its first field), for the system in SUBVOLUME of the file system at TOP. When that
/// system does not have it, one of the OTHERS there may: a rollback can leave it behind (rollback/left.rs), and the kernel, which goes by
/// the file's place on the disk, brings an image back from there all the same.
fn file(top: &str, fstab: &[Vec<String>], subvolume: &str, spec: &str, others: &[String]) -> Found {
    let area = format!("the swap file {spec}");
    // None: it is not there
    let read = |area: String, subvolume: &str, path: &str| match Files::of(top, subvolume).and_then(|files| files.open(path, false)) {
        Ok(f) => {
            // (its own path: a link on the way leads somewhere else for a program that opens it by the one in the fstab)
            let path = fs::read_link(format!("/proc/self/fd/{}", f.as_raw_fd()))
                .map_or_else(|_| at(&format!("{top}/{subvolume}"), path), |p| p.to_string_lossy().into_owned());
            Some(said(area, Place::File(path), head_of(&f, 0).map(|b| header(&b))))
        }
        Err(e) if missing(&e) || e.raw_os_error() == Some(libc::ELOOP) => None,
        Err(e) => Some(Found::Unknown(format!("{area} that its /etc/fstab names cannot be read: {e}"))),
    };
    match swap_file(fstab, subvolume, spec) {
        Some((own, path)) => read(area.clone(), &own, &path)
            .or_else(|| {
                let others = others.iter().filter(|_| own == subvolume);
                gravest(others.filter_map(|other| read(format!("{area} (in {other}, where a rollback left it)"), other, &path)))
            })
            .unwrap_or_else(|| Found::Unknown(format!("{area} that its /etc/fstab names is not in the system (/{own})"))),
        None => match read(area.clone(), subvolume, spec) {
            // (what is mounted there may be this very file system, by another name for its disk)
            Some(image @ Found::Image(..)) => image,
            _ => Found::Unknown(format!("{area} that its /etc/fstab names is on a mount of its own, which is not looked into")),
        },
    }
}

/// The systems beside `SYSTEM` at TOP that a rollback set aside or made. More than `SWAPS` of them are none: nobody has that many, and a
/// disk may be made up to do harm.
fn others(top: &str) -> Vec<String> {
    let names = fs::read_dir(top).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned());
    let others: Vec<String> = names.filter(|name| rollback::is_other(name)).take(SWAPS + 1).collect();
    if others.len() > SWAPS {
        return vec![];
    }
    others
}

/// The swap partition that an fstab names by SPEC, as NAMED finds it. One that holds nothing known is read again until UNTIL.
/// LINE as in `Named`; LATE: nothing is lost in one that is not open (`opened_late`).
fn partition(spec: &str, line: Option<&crypttab::Line>, late: bool, named: Named, until: Instant) -> Found {
    let area = format!("the swap partition {spec}");
    // (a disk and its copy have one name, and which of them the system uses nobody knows)
    let all = named(spec, line).into_iter().map(|d| settled(&d, until)).filter(|(_, found)| !(late && matches!(found, Ok(Header::Luks))));
    let all = all.map(|(d, found)| said(area.clone(), Place::Device(d), found));
    // (the same words for a path that leads to something else: whoever wrote the fstab may not be allowed to know)
    gravest(all).unwrap_or_else(|| match late {
        true => Found::Nothing,
        false => Found::Unknown(format!(
            "{area} that its /etc/fstab names cannot be found: it is encrypted and not open, or not on this computer"
        )),
    })
}

/// SPEC, the first field of a swap line in an fstab, is a swap file.
fn is_file(spec: &str) -> bool {
    spec.starts_with('/') && !spec.starts_with("/dev/")
}

/// The one of ALL that counts: an image before anything that cannot be read, and that before nothing. None: ALL is empty.
fn gravest(all: impl Iterator<Item = Found>) -> Option<Found> {
    all.min_by_key(|f| match f {
        Found::Image(..) => 0,
        Found::Unknown(_) => 1,
        Found::Nothing => 2,
    })
}

/// What FOUND in the first page of AREA, which is at PLACE, means.
fn said(area: String, place: Place, found: io::Result<Header>) -> Found {
    match found {
        Ok(Header::Swap) => Found::Nothing,
        Ok(Header::Image(_)) => Found::Image(area, place),
        Ok(Header::Luks) => Found::Unknown(format!("{area} is encrypted")),
        Ok(Header::Other) => Found::Unknown(format!("{area} does not start as a swap area does")),
        Err(e) => Found::Unknown(format!("{area} cannot be read: {e}")),
    }
}

/// Whether the installed system on the btrfs whose top level is at TOP is hibernated. ROOT: "" (the tests' own /dev).
fn look_in(top: &str, root: &str) -> Found {
    with_others(top).look(root, Duration::ZERO)
}

/// The swap areas of `SYSTEM` at TOP, also a file that a rollback left in another system.
fn with_others(top: &str) -> Swaps {
    Swaps::of(top, SYSTEM, &others(top))
}

/// The swap areas of the system in SUBVOLUME at TOP as the guard sees them (`look_at`).
fn alone(top: &str, subvolume: &str) -> Swaps {
    Swaps::of(top, subvolume, &[])
}

/// Those of the swap areas SPECS in its fstab that the installer encrypted with a key file on / and that no start-up image of the system of
/// these FILES opens: one that is not open has nothing to come back from, since the kernel takes up only what the start-up image has
/// opened. That is so where mkinitcpio makes the images from this CRYPTTAB, and the command line names neither the partition
/// (`rd.luks.name=`) nor what it opens as, nor anything to resume from but ROOT, which has the swap file (a hook of one's own can open the
/// partition). In any doubt it is none of these: also when no file here has the command line that it starts with, since it is on the boot
/// partition then (systemd-boot's /loader/entries), or when a preset names one of its own. (dracut's and Debian's images can open what
/// they resume from by themselves.)
fn opened_late(files: &Files, crypttab: &Table, root: &str, specs: &[String]) -> Vec<String> {
    let own = |spec: &&String| crypttab.get(spec).filter(|l| l.is_own_swap() && !crypttab.is_early(l));
    if !specs.iter().any(|spec| own(&spec).is_some()) {
        return vec![];
    }
    let words = || {
        let text = |path: &str| files.text(path).ok();
        let other = ["/etc/crypttab.initramfs", "/etc/dracut.conf"].iter().any(|f| text(f) != Some(None));
        if other || text("/etc/mkinitcpio.conf")?.is_none() {
            return None;
        }
        let presets = files.drop_ins("/etc/mkinitcpio.d").ok()?;
        if presets.lines().any(|l| l.contains("cmdline") && !l.trim_start().starts_with('#')) {
            return None;
        }
        let mut found = vec![files.drop_ins("/etc/cmdline.d").ok()?];
        found.retain(|words| words.lines().map(str::trim).any(|l| !l.is_empty() && !l.starts_with('#')));
        for file in [boot::CMDLINE, boot::CMDLINE_USR, "/boot/grub/grub.cfg"] {
            found.extend(text(file)?);
        }
        // (what the next grub.cfg is made from: the package leaves it behind on a system that GRUB does not start)
        let grub = text("/etc/default/grub")?.unwrap_or_default();
        (!found.is_empty()).then(|| format!("{}\n{grub}", found.join("\n")).to_lowercase())
    };
    let Some(words) = words() else { return vec![] };
    // (wherever it stands, and one in quotes of its own reads as empty, which is a doubt)
    let end = [' ', '\t', '\n', '"', '\'', '\\'];
    let values = |key: &str| words.split(key).skip(1).map(|rest| rest.split(end).next().unwrap_or("")).collect::<Vec<_>>();
    let (root, named) = (root.to_lowercase(), values("root="));
    if values("resume=").iter().any(|from| from.is_empty() || *from != root && !named.contains(from)) {
        return vec![];
    }
    let unnamed = |l: &crypttab::Line| l.uuid().is_some_and(|id| ![id, l.name.to_lowercase()].iter().any(|name| words.contains(name)));
    specs.iter().filter(|spec| own(spec).is_some_and(unnamed)).cloned().collect()
}

/// More swap areas than a system has (Linux takes 32 at most). For each file among them all lines of the fstab are gone through, each
/// partition is read, and an fstab made up to do harm may have a hundred thousand lines.
const SWAPS: usize = 64;

/// The swap areas that the fstab of a system names: what the files among them hold, and its names for the partitions. Those are read
/// once the system is not mounted any more: one of them may be on a disk that does not answer, and a disk that does would stay busy for
/// as long.
struct Swaps {
    files: Found,
    partitions: Vec<String>,
    /// those among them that only the running system opens (`opened_late`)
    late: Vec<String>,
    crypttab: Table,
}

impl Swaps {
    /// Those of the system in SUBVOLUME of the file system at TOP; OTHERS as in `file`.
    fn of(top: &str, subvolume: &str, others: &[String]) -> Swaps {
        let cannot = |why| Swaps { files: Found::Unknown(why), partitions: vec![], late: vec![], crypttab: Table::default() };
        let read = |system: Files| {
            let fstab = system.text("/etc/fstab")?.ok_or_else(|| io::Error::from_raw_os_error(libc::ENOENT))?;
            Ok((boot::fstab_fields(&fstab).collect(), system))
        };
        let (fstab, system): (Vec<Vec<String>>, Files) = match Files::of(top, subvolume).and_then(read) {
            Ok(read) => read,
            Err(e) => return cannot(format!("the /etc/fstab of the system (/{subvolume}), which names its swap, cannot be read: {e}")),
        };
        // zram is memory: nothing in it outlasts a shutdown
        let swaps = fstab.iter().filter(|f| f.get(2).is_some_and(|t| t == "swap") && !f[0].starts_with("/dev/zram")).map(|f| &f[0]);
        let (files, partitions): (Vec<&String>, Vec<&String>) = swaps.partition(|spec| is_file(spec));
        if files.len() + partitions.len() > SWAPS {
            return cannot(format!("its /etc/fstab names more than {SWAPS} swap areas"));
        }
        let files = gravest(files.into_iter().map(|spec| file(top, &fstab, subvolume, spec, others))).unwrap_or_default();
        let partitions: Vec<String> = partitions.into_iter().cloned().collect();
        let crypttab = crypttab_of(&system);
        let root = fstab.iter().find(|f| f.get(1).is_some_and(|at| at == "/")).map_or("", |f| &f[0]);
        Swaps { files, late: opened_late(&system, &crypttab, root, &partitions), partitions, crypttab }
    }

    /// What they hold, the partitions found by udev's links under ROOT/dev and waited for, PATIENCE for all of them together. (Not those that
    /// only the running system opens: it may not have come to that yet.)
    fn look(self, root: &str, patience: Duration) -> Found {
        let now = Instant::now();
        let (until, late) = (now + patience, self.late.clone());
        self.hold(&|spec, line| linked(root, spec, line, if late.iter().any(|l| l == spec) { now } else { until }), until)
    }

    /// What they hold, the partitions as NAMED finds them.
    fn hold(self, named: Named, until: Instant) -> Found {
        let one = |spec: &String| partition(spec, self.crypttab.get(spec), self.late.contains(spec), named, until);
        let partitions = self.partitions.iter().map(one);
        gravest([self.files].into_iter().chain(partitions)).unwrap_or_default()
    }
}

/// How the file system on DEV is mounted now; None when it is not.
pub fn mounted(dev: &str) -> Option<Mounted> {
    let names = members("/sys/fs/btrfs", dev);
    names.iter().filter_map(|name| how(&sh::output(&["findmnt", "-rno", "FSTYPE,OPTIONS", "-S", name]))).max()
}

/// DEV, and the other disks of the btrfs that it is a part of while that is mounted: one over several disks is mounted under the name of
/// one of them. SYS is where the kernel lists them. (Their UUID would not tell: a copy of DEV has it too, and that one may be mounted
/// while DEV is not.)
fn members(sys: &str, dev: &str) -> Vec<String> {
    let name = dev.trim_start_matches("/dev/").replace('/', "!");
    let lists = fs::read_dir(sys).into_iter().flatten().flatten().map(|fs| fs.path().join("devices"));
    let of = lists.filter(|list| list.join(&name).symlink_metadata().is_ok()).flat_map(fs::read_dir).flatten().flatten();
    let others = of.map(|d| format!("/dev/{}", d.file_name().to_string_lossy().replace('!', "/"))).filter(|d| d != dev);
    [dev.to_string()].into_iter().chain(others).collect()
}

/// How a disk is mounted by MOUNTS, a line with the type and the options of each mount that has its name.
fn how(mounts: &str) -> Option<Mounted> {
    // Anybody may mount something through FUSE and give it the name of any disk (fusermount3's `fsname=`). A `fuseblk` is a disk, and
    // only root can make one.
    let real = mounts.lines().filter_map(|l| l.split_once(' ')).filter(|(kind, _)| *kind != "fuse" && !kind.starts_with("fuse."));
    real.map(|(_, options)| if options.split(',').any(|o| o == "rw") { Mounted::Writing } else { Mounted::Reading }).max()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mounted {
    Reading,
    /// in one place at least
    Writing,
}

/// DEV is mounted read-write somewhere.
fn in_use(dev: &str) -> bool {
    mounted(dev) == Some(Mounted::Writing)
}

/// The options to look at the btrfs DEV: `READ_ONLY`, or a plain `ro` when it is mounted read-write already (its log was
/// replayed then, and options for the whole file system are not this mount's to give).
pub fn read_only(dev: &str) -> &'static str {
    if in_use(dev) {
        "ro"
    } else {
        READ_ONLY
    }
}

/// The options to look at a file system of KIND and write nothing, its log included. None: not one that the installer offers for
/// the system.
pub fn looking(kind: &str) -> Option<&'static str> {
    match kind {
        "btrfs" => Some(READ_ONLY),
        // ext4(5), xfs(5): a plain `ro` replays the log of these two as well. An ext4 says itself what the kernel is to do when it
        // finds it damaged, unless the mount does, and one answer is to stop the computer. An xfs that is mounted already would
        // refuse its second device.
        "ext4" => Some("ro,noload,errors=remount-ro"),
        "xfs" => Some("ro,norecovery,nouuid"),
        _ => None,
    }
}

/// A device with the content of a disk that takes no writes, not even the kernel's. `with_top` mounts an ext4 through one: at every
/// mount, also with `ro,noload`, the kernel deletes the files that were open when they were deleted (fs/ext4/orphan.c), and a
/// hibernated system has such files open. It writes down each error that it meets as well. Neither happens when the device takes no
/// writes. And the disk itself can be mounted for writing meanwhile, which the kernel refuses while it is mounted read-only.
struct Shield {
    device: String,
    /// The device goes when the last one closes it: this program, however it ends, or the mount. And while this one has it locked,
    /// udev leaves it alone, so that no link in /dev/disk leads to it in the place of the disk (systemd's BLOCK_DEVICE_LOCKING).
    _open: fs::File,
}

/// `struct loop_config` (linux/loop.h).
#[repr(C)]
struct LoopConfig {
    fd: u32,
    block_size: u32,
    place: [u64; 5],
    kind: [u32; 3],
    flags: u32,
    names: [u8; 160],
    init: [u64; 2],
    reserved: [u64; 8],
}

fn shield(dev: &str) -> Result<Shield, Blind> {
    const ADD: libc::Ioctl = 0x4C80;
    const GET_FREE: libc::Ioctl = 0x4C82;
    const CONFIGURE: libc::Ioctl = 0x4C0A;
    const READ_ONLY_AND_AUTOCLEAR: u32 = 1 | 4;
    let cannot = |e| Blind::Here(format!("{dev} cannot be looked at without the kernel writing to it: no loop device: {e}"));
    let control = fs::OpenOptions::new().read(true).write(true).open("/dev/loop-control").map_err(cannot)?;
    // (without a number of its own, ADD makes the next one)
    let ask = |what| match unsafe { libc::ioctl(control.as_raw_fd(), what, -1 as libc::c_long) } {
        n if n < 0 => Err(cannot(io::Error::last_os_error())),
        n => Ok(format!("/dev/loop{n}")),
    };
    let mut free = ask(GET_FREE)?;
    let disk = fs::File::open(dev).map_err(|e| Blind::Disk(format!("{dev} cannot be opened: {e}")))?;
    let mut config: LoopConfig = unsafe { std::mem::zeroed() };
    (config.fd, config.flags) = (disk.as_raw_fd() as u32, READ_ONLY_AND_AUTOCLEAR);
    // None: another program was first, or udev has it for a moment
    let take = |device: String| {
        let open = fs::File::open(&device).map_err(cannot)?;
        let done = unsafe {
            libc::flock(open.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 && libc::ioctl(open.as_raw_fd(), CONFIGURE, &config) == 0
        };
        match io::Error::last_os_error() {
            _ if done => Ok(Some(Shield { device, _open: open })),
            e if matches!(e.raw_os_error(), Some(libc::EBUSY | libc::EWOULDBLOCK)) => Ok(None),
            e => Err(cannot(e)),
        }
    };
    // Whoever starts a look can halt it just when it has the free one locked and has not made anything of it. The kernel names that one
    // as the free one from then on, so the others that are there are tried as well, and a new one is made when they are all taken for long.
    for tries in 1..100 {
        let there = take(free)?.or_else(|| unused("/sys/block").into_iter().find_map(|d| take(d).ok().flatten()));
        let shield = if there.is_none() && tries % 10 == 0 { take(ask(ADD)?)? } else { there };
        if let Some(shield) = shield {
            return Ok(shield);
        }
        std::thread::sleep(Duration::from_millis(20));
        free = ask(GET_FREE)?;
    }
    Err(cannot(io::ErrorKind::TimedOut.into()))
}

/// The loop devices of which nothing is made; SYS is the kernel's list of all disks.
fn unused(sys: &str) -> Vec<String> {
    let disks = fs::read_dir(sys).into_iter().flatten().flatten().filter(|d| !d.path().join("loop").exists());
    disks.map(|d| d.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("loop")).map(|n| format!("/dev/{n}")).collect()
}

/// DEVICE is one that `shield` made, or another one made of a disk: that disk is looked at itself.
pub fn is_shield(device: &str) -> bool {
    let of = device.strip_prefix("/dev/").and_then(|d| fs::read_to_string(format!("/sys/class/block/{d}/loop/backing_file")).ok());
    of.is_some_and(|of| of.starts_with("/dev/"))
}

/// Waits until DEV answers: one block is read from the disk itself, whatever comes of it. So a disk that hangs is met here, and not
/// in the middle of a mount or of making a loop device, where the kernel holds what others need: every sync and the next loop device
/// on this computer would wait too, until that disk gives up. (O_DIRECT: a program that is killed while it reads into the page cache, as
/// blkid does, leaves such a wait behind as well.)
pub fn wait_for(dev: &str) {
    // (as long as the longest block that a disk can have: less than one is refused at once)
    #[repr(align(65536))]
    struct Block([u8; 65536]);
    let mut block = Block([0; 65536]);
    if let Ok(disk) = fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECT | libc::O_NONBLOCK).open(dev) {
        let _ = disk.read_at(&mut block.0, 0);
    }
}

/// What mount(8) is given to show DEV, a file system of KIND, at TOP with OPTIONS of that kind. It is mounted from SHIELD; a btrfs,
/// which has none, from the disk itself: a btrfs is found by its UUID, and the kernel takes another device with the same one for its
/// disk from then on. Read-only and without its log it is not written to.
fn mounting(dev: &str, kind: &str, options: &str, shield: Option<&Shield>, top: &str) -> [String; 7] {
    let from = shield.map_or(dev, |s| &s.device);
    let options = format!("{options},nosuid,nodev,noexec{}", if kind == "btrfs" { ",subvolid=5" } else { "" });
    ["mount", "-t", kind, "-o", &options, from, top].map(String::from)
}

/// Why a disk could not be looked at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Blind {
    /// what is on it is not as it should be
    Disk(String),
    /// this computer cannot do that now, whatever is on it
    Here(String),
}

impl Blind {
    pub fn why(self) -> String {
        match self {
            Blind::Disk(why) | Blind::Here(why) => why,
        }
    }
}

/// F with the top of DEV, a file system of KIND, mounted on a folder in ROOM with OPTIONS (`looking`'s or `read_only`'s); Err: why it could
/// not be. Where the start-up image has the file system mounted already (the guard's), the kernel goes on with that one and
/// `READ_ONLY`'s second option changes nothing.
fn with_top<T>(dev: &str, kind: &str, options: &str, room: &str, f: impl FnOnce(&str) -> T) -> Result<T, Blind> {
    wait_for(dev);
    let shield = if kind == "btrfs" { None } else { Some(shield(dev)?) };
    let top = sh::mkdtemp(&format!("{room}/labyrinth-hibernation.XXXXXX"))
        .map_err(|e| Blind::Here(format!("could not make a folder in {room}: {e}")))?;
    let done = if sh::run_alone(&mounting(dev, kind, options, shield.as_ref(), &top), Io::Inherit, Io::Inherit) == 0 {
        let r = f(&top);
        if sh::run_alone(&["umount", &top], Io::Null, Io::Null) != 0 {
            sh::run_alone(&["umount", "-l", &top], Io::Null, Io::Null);
        }
        Ok(r)
    } else {
        Err(Blind::Disk(format!("{dev} could not be mounted read-only")))
    };
    let _ = fs::remove_dir(&top);
    done
}

/// Where the programs that only root runs make their folders for a mount.
const RUN: &str = "/run";

/// Whether the installed system on the btrfs DEV is hibernated. Nothing on a disk changes.
pub fn look(dev: &str) -> Looked {
    let in_use = in_use(dev);
    Looked { found: found(dev, Duration::ZERO, with_others), in_use }
}

/// The same for the guard of an older version (labyrinth-boot-keeper guard), whose system is in SUBVOLUME and whose swap partitions
/// are waited for, PATIENCE for all of them together. It does not look in `others`: it restarts the computer for an image, and when the
/// start after that does not take up the one in there, it would do so for ever.
pub fn look_at(dev: &str, subvolume: &str, patience: Duration) -> Found {
    found(dev, patience, |top| alone(top, subvolume))
}

/// What the swap areas hold that READ finds at the top of the btrfs DEV.
fn found(dev: &str, patience: Duration, read: impl FnOnce(&str) -> Swaps) -> Found {
    let swaps = with_top(dev, "btrfs", read_only(dev), RUN, read);
    swaps.map_or_else(|e| Found::Unknown(e.why()), |s| s.look("", patience))
}

/// A system that `see` found, one of ours or not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct System {
    /// ID in its os-release; None when that has none
    pub id: Option<String>,
    pub fstab: String,
    /// empty as well when it cannot be read
    pub crypttab: Table,
    pub found: Found,
}

/// The crypttab of the system of these FILES; one that cannot be read is an empty one.
fn crypttab_of(files: &Files) -> Table {
    Table::of(&files.text("/etc/crypttab").ok().flatten().unwrap_or_default())
}

/// The system on a disk, or None; Err: why it cannot be said whether one is there.
pub type Seen = Result<Option<System>, Blind>;

/// The system in SUBVOLUME ("" for the top) of the file system mounted at TOP, but for what its swap areas hold: one is there when it
/// has an os-release or an fstab.
fn system_in(top: &str, subvolume: &str) -> io::Result<Option<(System, Swaps)>> {
    let files = match Files::of(top, subvolume) {
        Err(e) if missing(&e) => return Ok(None),
        files => files?,
    };
    let release = match files.text("/etc/os-release")? {
        None => files.text("/usr/lib/os-release")?,
        release => release,
    };
    let fstab = files.text("/etc/fstab")?;
    if release.is_none() && fstab.is_none() {
        return Ok(None);
    }
    let id = release.and_then(|r| boot::os_field(&r, "ID"));
    let others = if subvolume == SYSTEM { others(top) } else { vec![] };
    let system = System { id, fstab: fstab.unwrap_or_default(), crypttab: crypttab_of(&files), found: Found::Nothing };
    Ok(Some((system, Swaps::of(top, subvolume, &others))))
}

/// What `system_in` has READ, with what the swap areas hold, whose partitions are as NAMED finds them.
fn whole(read: io::Result<Option<(System, Swaps)>>, named: Named) -> Seen {
    let read = read.map_err(|e| Blind::Disk(format!("the system in it cannot be read: {e}")))?;
    Ok(read.map(|(system, swaps)| System { found: swaps.hold(named, Instant::now()), ..system }))
}

/// The system on DEV, a file system of KIND (one of `looking`'s), where our installer puts it, mounted on a folder in ROOM for that.
/// Nothing on a disk changes. The options do not depend on how it is mounted already: that may be another moment's answer.
pub fn see(dev: &str, kind: &str, room: &str, named: Named) -> Seen {
    let options = looking(kind).ok_or_else(|| Blind::Disk(format!("{dev} holds {kind}, which no system of ours is on")))?;
    whole(with_top(dev, kind, options, room, |top| system_in(top, if kind == "btrfs" { SYSTEM } else { "" }))?, named)
}

/// systemd's note, as efivarfs names the variable. systemd writes it at every hibernation of a computer that started through
/// UEFI, with resume= on the kernel's command line or without, before the image (sleep.c).
const NOTE: &str = "/sys/firmware/efi/efivars/HibernateLocation-8cf2644b-4b0b-428f-9387-6d876050dc67";

/// The place that the note RAW (as efivarfs gives it) names: the UUID of the file system with the swap file, or of the swap
/// partition, and the page of its device at which the swap area starts. None when the note is not about a system with the ID
/// and IMAGE_ID of OS_RELEASE, or says no place: systemd leaves both alone (hibernate-resume-config.c), so they may be old.
fn noted_place(raw: &[u8], os_release: &str) -> Option<(String, u64)> {
    let note = json::loads(&efi_string(raw)?).ok()?;
    let text = |key: &str| note.get(key).and_then(|v| v.as_str());
    if ["ID", "IMAGE_ID"].map(|key| boot::os_field(os_release, key))
        != ["osReleaseId", "osReleaseImageId"].map(|key| text(key).map(String::from))
    {
        return None;
    }
    let uuid = text("uuid").filter(|u| !u.is_empty() && u.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))?;
    Some((uuid.to_ascii_lowercase(), note.get("offset")?.as_u64()?))
}

/// Whether an image waits at the place that systemd's note in the firmware names, whose device is waited for (PATIENCE); Err: why
/// that cannot be said. None: there is no note of this system's. ROOT: "" (the tests' own). It reads that one place, straight
/// from the device, and mounts nothing.
pub fn noted(root: &str, patience: Duration) -> Option<Result<bool, String>> {
    let raw = fs::read(at(root, NOTE)).ok()?;
    let (uuid, page) = noted_place(&raw, &String::from_utf8_lossy(&boot::os_release(root).ok()?))?;
    let device = at(root, &format!("/dev/disk/by-uuid/{uuid}"));
    if !there(&device, Instant::now() + patience) {
        // with resume= on its line the system's own start waits for that disk for ever, and never comes to remove the note
        return Some(Err(format!(
            "the disk with its swap (UUID={uuid}) is not there (if it is gone for good, start the computer once from the USB stick: \
             after that an older version starts again)"
        )));
    }
    Some(match head(&device, page.saturating_mul(page_size())).map(|b| header(&b)) {
        Ok(Header::Image(_)) => Ok(true),
        Ok(Header::Swap) => Ok(false),
        Ok(Header::Luks | Header::Other) => Err(format!("its swap (UUID={uuid}, page {page}) does not start as a swap area does")),
        Err(e) => Err(format!("its swap (UUID={uuid}, page {page}) cannot be read: {e}")),
    })
}

/// The image `look` finds of the system on the btrfs DEV discarded: the area it was in, in words. Err: why not; the image is there
/// still.
pub fn discard(dev: &str) -> Result<String, String> {
    let (area, device, start) = with_top(dev, "btrfs", read_only(dev), RUN, |top| match look_in(top, "") {
        Found::Image(area, Place::Device(d)) => Ok((area, d, 0)),
        Found::Image(area, Place::File(path)) => {
            // where the file starts on the device, in pages: the resume offset
            let pages = sh::output(&["btrfs", "inspect-internal", "map-swapfile", "-r", &path]);
            let pages: u64 = pages.trim().parse().map_err(|_| format!("where {area} lies on {dev} cannot be read"))?;
            Ok((area, dev.to_string(), pages.saturating_mul(page_size())))
        }
        Found::Nothing => Err("there is no image".into()),
        Found::Unknown(why) => Err(why),
    })
    .map_err(Blind::why)??;
    wipe(&device, start)?;
    Ok(area)
}

/// The image in the swap area at byte START of DEVICE discarded: the swap signature kept beside the image's written back over
/// it, ten bytes, and nothing else. Nothing is written when there is no image's signature exactly there.
pub fn wipe(device: &str, start: u64) -> Result<(), String> {
    let b = head(device, start).map_err(|e| format!("{device}: {e}"))?;
    let Header::Image(page) = header(&b) else {
        return Err(format!("no image starts at byte {start} of {device}"));
    };
    let kept = &b[page - 20..page - 10];
    let swap = if SWAP_SIGNATURES.contains(&kept) { kept } else { SWAP_SIGNATURES[0] };
    let write = || {
        let f = fs::OpenOptions::new().write(true).open(device)?;
        f.write_all_at(swap, start + page as u64 - 10)?;
        f.sync_all()
    };
    write().map_err(|e| format!("{device}: {e}"))?;
    match head(device, start).map(|b| header(&b)) {
        Ok(Header::Swap) => Ok(()),
        _ => Err(format!("{device} still holds the image after the write")),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::testutil::{efi_variable, TempDir};
    use std::path::Path;

    const FILE: &str = "/swap/swapfile none swap defaults,pri=1 0 0\n";
    const ROOT_LINE: &str = "UUID=1 / btrfs subvol=/@ 0 0\n/dev/zram0 none swap defaults 0 0\n";

    /// A swap area with pages of PAGE bytes as mkswap leaves it, or (HIBERNATED) as the kernel does when it hibernated into it.
    pub fn swap(page: usize, hibernated: bool) -> Vec<u8> {
        let mut b = vec![0u8; page * 4];
        b[1024..1028].copy_from_slice(&1u32.to_le_bytes());
        b[page - 10..page].copy_from_slice(b"SWAPSPACE2");
        if hibernated {
            b[page - 20..page - 10].copy_from_slice(b"SWAPSPACE2");
            b[page - 10..page].copy_from_slice(b"S1SUSPEND\0");
            // the image: anything, a copy of a swap area's first page too
            b[page..].fill(0xa5);
            b[page * 2 - 10..page * 2].copy_from_slice(b"SWAPSPACE2");
        }
        b
    }

    fn put(path: &str, data: &[u8]) {
        fs::create_dir_all(std::path::Path::new(path).parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }

    /// A btrfs' top level at T/top, its @ with FSTAB; the devices are under T/dev.
    fn system(t: &TempDir, fstab: &str) -> (String, String) {
        let (top, root) = (t.p("top"), t.p(""));
        put(&format!("{top}/@/etc/fstab"), format!("{ROOT_LINE}{fstab}").as_bytes());
        (top, root)
    }

    /// What is found of the system in @, with no time for a partition to appear.
    fn found(top: &str, root: &str) -> Found {
        look_in(top, root)
    }

    /// The same of the system in SUBVOLUME, whose partitions are waited for.
    fn waited(top: &str, root: &str, subvolume: &str, patience: Duration) -> Found {
        alone(top, subvolume).look(root, patience)
    }

    fn system_of(top: &str, root: &str, subvolume: &str) -> Seen {
        whole(system_in(top, subvolume), &|spec, line| linked(root, spec, line, Instant::now()))
    }

    fn unknown_with(f: Found, what: &str) {
        assert!(matches!(&f, Found::Unknown(why) if why.contains(what)), "{f:?}, not {what:?}");
    }

    #[test]
    fn the_signature_at_the_end_of_the_first_page() {
        for page in PAGES {
            assert_eq!(header(&swap(page, false)), Header::Swap, "{page}");
            assert_eq!(header(&swap(page, true)), Header::Image(page), "{page}");
        }
        let mut old = swap(4096, true);
        old[4086..4096].copy_from_slice(b"ULSUSPEND\0");
        assert_eq!(header(&old), Header::Image(4096), "user-space hibernation");
        for b in [&b""[..], &swap(4096, true)[..4095], &[0; 65536]] {
            assert_eq!(header(b), Header::Other);
        }
        assert_eq!(header(b"LUKS\xba\xbe\x00\x02"), Header::Luks);
    }

    #[test]
    fn an_image_in_the_swap_file_is_found() {
        let t = TempDir::new();
        let (top, root) = system(&t, FILE);
        let file = format!("{top}/@/swap/swapfile");
        put(&file, &swap(4096, false));
        assert_eq!(found(&top, &root), Found::Nothing);
        put(&file, &swap(4096, true));
        assert_eq!(found(&top, &root), Found::Image("the swap file /swap/swapfile".into(), Place::File(file.clone())));
        assert_eq!(fs::read(&file).unwrap(), swap(4096, true), "looking writes nothing");
        // an fstab that names no swap (a swap area that it does not name is systemd's note's to tell: `noted`)
        let t = TempDir::new();
        let (top, root) = system(&t, "");
        assert_eq!(found(&top, &root), Found::Nothing);
    }

    #[test]
    fn an_image_in_a_swap_partition_is_found() {
        for spec in ["UUID=5a", "/dev/disk/by-uuid/5a", "UUID=\"5a\""] {
            let t = TempDir::new();
            let (top, root) = system(&t, &format!("{spec} none swap defaults 0 0\n"));
            let part = t.p("dev/disk/by-uuid/5a");
            put(&part, &swap(4096, false));
            assert_eq!(found(&top, &root), Found::Nothing, "{spec}");
            put(&part, &swap(4096, true));
            assert!(matches!(found(&top, &root), Found::Image(_, Place::Device(d)) if d == part), "{spec}");
        }
    }

    #[test]
    fn what_cannot_be_read_is_never_no_image() {
        let t = TempDir::new();
        let (top, root) = system(&t, "/dev/mapper/swap none swap defaults 0 0\n");
        unknown_with(
            found(&top, &root),
            "the swap partition /dev/mapper/swap that its /etc/fstab names cannot be found: it is encrypted and not open",
        );
        put(&t.p("dev/mapper/swap"), b"LUKS\xba\xbe\x00\x02");
        unknown_with(found(&top, &root), "is encrypted");
        put(&t.p("dev/mapper/swap"), &[7; 8192]);
        unknown_with(found(&top, &root), "does not start as a swap area does");
        // a swap file that is not in @, or is a link: something may be mounted over the file that it leads to
        let t = TempDir::new();
        let (top, root) = system(&t, FILE);
        unknown_with(found(&top, &root), "the swap file /swap/swapfile that its /etc/fstab names is not in the system (/@)");
        put(&format!("{top}/@/elsewhere"), &swap(4096, false));
        fs::create_dir_all(format!("{top}/@/swap")).unwrap();
        std::os::unix::fs::symlink("../elsewhere", format!("{top}/@/swap/swapfile")).unwrap();
        unknown_with(found(&top, &root), "is not in the system");
        // an image in one area counts although another cannot be read
        put(&format!("{top}/@/etc/fstab"), format!("{FILE}UUID=5a none swap defaults 0 0\n").as_bytes());
        put(&t.p("dev/disk/by-uuid/5a"), &swap(4096, true));
        assert!(matches!(found(&top, &root), Found::Image(..)));
        fs::remove_file(format!("{top}/@/etc/fstab")).unwrap();
        unknown_with(found(&top, &root), "the /etc/fstab of the system (/@), which names its swap, cannot be read");
    }

    /// (rollback/left.rs)
    #[test]
    fn a_swap_file_that_a_rollback_left_in_another_system_is_looked_at_there() {
        let t = TempDir::new();
        let (top, root) = system(&t, FILE);
        let left = |system: &str| format!("{top}/{system}/swap/swapfile");
        // (a snapshot has an empty folder there, and the systems of others count for nothing)
        fs::create_dir_all(format!("{top}/@/swap")).unwrap();
        put(&left("@mine"), &swap(4096, true));
        unknown_with(found(&top, &root), "is not in the system (/@)");
        put(&left("@broken-1"), &swap(4096, false));
        assert_eq!(found(&top, &root), Found::Nothing);
        put(&left("@rolled-back-2"), b"no swap file");
        unknown_with(found(&top, &root), "the swap file /swap/swapfile (in @rolled-back-2, where a rollback left it) does not start as");
        for system in ["@broken-1", "@rolled-back-2", "@labyrinth-rollback-next", "@set-aside"] {
            put(&left(system), &swap(4096, true));
            let area = format!("the swap file /swap/swapfile (in {system}, where a rollback left it)");
            assert_eq!(found(&top, &root), Found::Image(area.clone(), Place::File(left(system))));
            // whoever asks about the disk hears the same
            assert_eq!(system_of(&top, &root, SYSTEM).unwrap().unwrap().found, Found::Image(area, Place::File(left(system))));
            put(&left(system), &swap(4096, false));
        }
        // the guard of an older version would restart the computer for it again and again
        put(&left("@broken-1"), &swap(4096, true));
        unknown_with(waited(&top, &root, SYSTEM, Duration::ZERO), "is not in the system (/@)");
        // nor is it that of another system on the same disk
        put(&format!("{top}/@mine-too/etc/fstab"), format!("{ROOT_LINE}{FILE}").as_bytes());
        unknown_with(system_of(&top, &root, "@mine-too").unwrap().unwrap().found, "is not in the system (/@mine-too)");
        // the system's own counts first
        put(&left("@"), &swap(4096, false));
        assert_eq!(found(&top, &root), Found::Nothing);
        // as many as anybody can have; one more is a disk made up to do harm
        fs::remove_file(left("@")).unwrap();
        for n in others(&top).len()..=SWAPS {
            assert!(matches!(found(&top, &root), Found::Image(..)), "{n}");
            put(&left(&format!("@broken-many-{n}")), &swap(4096, true));
        }
        for system in ["@rolled-back-2", "@labyrinth-rollback-next", "@set-aside"] {
            put(&left(system), &swap(4096, true));
        }
        unknown_with(found(&top, &root), "is not in the system (/@)");
    }

    /// A swap subvolume of its own, beside the system, is moved by no rollback.
    #[test]
    fn a_swap_file_that_is_in_no_system_is_not_looked_for_in_another_one() {
        let t = TempDir::new();
        let (top, root) = system(&t, &format!("UUID=1 /swap btrfs subvol=/@swap 0 0\n{FILE}"));
        fs::create_dir_all(format!("{top}/@swap")).unwrap();
        for path in ["swapfile", "swap/swapfile"] {
            put(&format!("{top}/@broken-1/{path}"), &swap(4096, true));
        }
        unknown_with(found(&top, &root), "is not in the system (/@swap)");
    }

    #[test]
    fn a_system_in_another_subvolume_is_looked_at_where_it_is() {
        for name in ["root", "systems/one", ""] {
            let t = TempDir::new();
            let (top, root) = (t.p("top"), t.p(""));
            put(&format!("{top}/{name}/etc/fstab"), format!("{ROOT_LINE}{FILE}").as_bytes());
            put(&format!("{top}/{name}/swap/swapfile"), &swap(4096, true));
            let found = waited(&top, &root, name, Duration::ZERO);
            assert!(matches!(&found, Found::Image(area, _) if area == "the swap file /swap/swapfile"), "{name:?}: {found:?}");
            unknown_with(waited(&top, &root, "elsewhere", Duration::ZERO), "the /etc/fstab of the system (/elsewhere)");
        }
    }

    #[test]
    fn nothing_outside_the_system_is_opened_for_it() {
        let t = TempDir::new();
        let (top, root) = system(&t, FILE);
        let link = |to: &str, at: &str| {
            let _ = fs::remove_file(format!("{top}/{at}"));
            std::os::unix::fs::symlink(to, format!("{top}/{at}")).unwrap();
        };
        // a folder that leads out, and a path that climbs out: an image waits in both files, but not in this system
        put(&t.p("outside/swapfile"), &swap(4096, true));
        link(&t.p("outside"), "@/swap");
        unknown_with(found(&top, &root), "the swap file /swap/swapfile that its /etc/fstab names is not in the system (/@)");
        for climbs in ["/../../outside/swapfile", "/swap/../../../outside/swapfile"] {
            put(&format!("{top}/@/etc/fstab"), format!("{climbs} none swap defaults 0 0\n").as_bytes());
            unknown_with(found(&top, &root), "is not in the system (/@)");
        }
        // links inside it lead where they lead in that system
        fs::remove_file(format!("{top}/@/swap")).unwrap();
        put(&format!("{top}/@/real/swapfile"), &swap(4096, true));
        put(&format!("{top}/@/real/fstab"), FILE.as_bytes());
        link("/real", "@/swap");
        link("/real/fstab", "@/etc/fstab");
        // (with the file's own path: by the other one `btrfs` would go to the /real of the computer that it runs on)
        let real = Place::File(format!("{top}/@/real/swapfile"));
        assert_eq!(found(&top, &root), Found::Image("the swap file /swap/swapfile".into(), real));
        // the same words for a link out of it as for a file that is not there
        put(&t.p("outside/fstab"), FILE.as_bytes());
        link(&t.p("outside/fstab"), "@/etc/fstab");
        unknown_with(found(&top, &root), "the /etc/fstab of the system (/@), which names its swap, cannot be read");
        // the system's own folder is a link
        fs::rename(format!("{top}/@"), t.p("outside/system")).unwrap();
        link(&t.p("outside/system"), "@");
        unknown_with(found(&top, &root), "the /etc/fstab of the system (/@), which names its swap, cannot be read");
        assert!(system_of(&top, &root, SYSTEM).is_err());
        link("other", "@");
        put(&format!("{top}/other/etc/fstab"), b"");
        assert!(system_of(&top, &root, SYSTEM).is_err(), "a link inside the file system too");
        // what is mounted on a folder of it is not in its file system
        assert_eq!(Files::of("/", "").unwrap().text("/proc/version").unwrap_err().raw_os_error(), Some(libc::EXDEV));
    }

    #[test]
    fn a_pipe_in_the_place_of_a_file_is_not_waited_for() {
        let t = TempDir::new();
        let (top, root) = system(&t, FILE);
        let pipe = |at: &str| {
            let path = format!("{top}/@/{at}");
            let _ = fs::remove_file(&path);
            fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(std::ffi::CString::new(path).unwrap().as_ptr(), 0o600) }, 0);
        };
        pipe("swap/swapfile");
        unknown_with(found(&top, &root), "the swap file /swap/swapfile that its /etc/fstab names cannot be read: it is not a plain file");
        pipe("etc/fstab");
        unknown_with(found(&top, &root), "cannot be read: it is not a plain file");
        assert!(system_of(&top, &root, SYSTEM).is_err());
    }

    #[test]
    fn an_fstab_with_anything_in_it() {
        let t = TempDir::new();
        let (top, root) = system(&t, "");
        let write = |text: &[u8]| put(&format!("{top}/@/etc/fstab"), text);
        put(&format!("{top}/@/swap/swapfile"), &swap(4096, true));
        // a name with a NUL byte names nothing, and does not hide the line after it
        write(b"/swap\0file none swap defaults 0 0\n/dev/sd\0a none swap defaults 0 0\n");
        unknown_with(found(&top, &root), "cannot be read");
        write(format!("/swap\0file none swap defaults 0 0\n\u{fffd}\n{FILE}").as_bytes());
        assert!(matches!(found(&top, &root), Found::Image(..)));
        write(&[&[0xff, 0xfe, b'\n'][..], FILE.as_bytes()].concat());
        assert!(matches!(found(&top, &root), Found::Image(..)), "bytes that are no text");
        // thousands of lines, the last one counts
        write(format!("{}{FILE}", "UUID=5a /data ext4 defaults 0 2\n".repeat(20_000)).as_bytes());
        assert!(matches!(found(&top, &root), Found::Image(..)));
        // each swap file is looked for among all the lines, and each partition is read, so there is an end to them
        // (ten times as many lines may take about ten times as long, not a hundred times: the best of three, since a busy machine is slow)
        let best = |spec: &str, n: usize| {
            write(format!("{}{FILE}", format!("{spec} none swap defaults 0 0\n").repeat(n - 1)).as_bytes());
            let once = || {
                let start = Instant::now();
                unknown_with(found(&top, &root), "its /etc/fstab names more than 64 swap areas");
                start.elapsed()
            };
            (0..3).map(|_| once()).min().unwrap()
        };
        for spec in ["/none", "UUID=5a"] {
            write(format!("{}{FILE}", format!("{spec} none swap defaults 0 0\n").repeat(SWAPS - 1)).as_bytes());
            assert!(matches!(found(&top, &root), Found::Image(..)), "{spec}");
            best(spec, SWAPS + 1);
            let (few, many) = (best(spec, 3_000), best(spec, 30_000));
            assert!(many < few * 40, "{spec}: {few:?} for 3,000 lines, {many:?} for 30,000");
        }
        // a longer one than is read: never as if its end were not there
        let mut long = vec![b'#'; TEXT as usize - FILE.len() - 1];
        long.push(b'\n');
        write(&[&long, FILE.as_bytes()].concat());
        assert!(matches!(found(&top, &root), Found::Image(..)), "exactly as long as is read");
        long.insert(0, b'#');
        write(&[&long, FILE.as_bytes()].concat());
        unknown_with(found(&top, &root), "cannot be read: it is too large");
    }

    #[test]
    fn only_a_disk_is_opened_as_a_swap_partition() {
        let t = TempDir::new();
        // the real /dev: opening or reading some of what is there does something (/dev/watchdog), so nothing but disks is
        for (spec, name) in [("/dev/zero", "/dev/zero"), ("/dev/../etc/passwd", "/dev/../etc/passwd"), ("/dev/./null", "/dev/./null")] {
            let (top, _) = system(&t, &format!("{spec} none swap defaults 0 0\n"));
            unknown_with(found(&top, ""), &format!("the swap partition {name} that its /etc/fstab names cannot be found"));
        }
        put(&t.p("file"), &swap(4096, true));
        for path in ["/dev/zero", "/dev", "/dev/", "/dev/nothing-of-that-name", &t.p("file"), "", "/dev/a\0b"] {
            assert_eq!(named_device(path), None, "{path:?}");
        }
        // a disk of this computer, when there is one here (a container has none); O_PATH reads nothing of it
        let disks = fs::read_dir("/sys/class/block").into_iter().flatten().flatten();
        let mut disks = disks.map(|d| format!("/dev/{}", d.file_name().to_string_lossy()));
        let Some(disk) = disks.find(|d| fs::metadata(d).is_ok_and(|m| m.file_type().is_block_device())) else { return };
        assert_eq!(named_device(&disk).as_ref(), Some(&disk));
        // udev's links are followed, and a path is not that leads out of /dev, or into a folder there in which anybody can make links,
        // whatever is at its end
        for link in ["uuid", "path", "id"].iter().flat_map(|by| fs::read_dir(format!("/dev/disk/by-{by}"))).flatten().flatten() {
            let to = fs::canonicalize(link.path()).unwrap();
            // (there are folders among them)
            let to = to.metadata().unwrap().file_type().is_block_device().then(|| to.to_string_lossy().into_owned());
            assert_eq!(named_device(&link.path().to_string_lossy()), to, "{link:?}");
        }
        std::os::unix::fs::symlink(&disk, t.p("disk")).unwrap();
        for out in [disk.replacen("/dev/", "/dev/../dev/", 1), disk.replacen("/dev/", "/dev//", 1), t.p("disk")] {
            assert_eq!(named_device(&out), None, "{out}");
        }
        let shared = format!("/dev/shm/labyrinth-tools-unit-{}", std::process::id());
        if std::os::unix::fs::symlink(&disk, &shared).is_ok() {
            let found = (named_device(&shared), linked("", &shared, None, Instant::now()));
            fs::remove_file(&shared).unwrap();
            assert_eq!(found, (None, vec![]));
        }
    }

    #[test]
    fn a_name_in_an_fstab_may_be_in_quotes() {
        let uuid = Some("/dev/disk/by-uuid/5A-1".to_string());
        for spec in ["UUID=5A-1", "UUID=\"5A-1\"", "UUID='5A-1'", "/dev/disk/by-uuid/5A-1"] {
            assert_eq!(udev_link(spec), uuid, "{spec}");
        }
        // one pair around it, and any other quote is part of the label
        for (spec, name) in [("LABEL=it's", r"it\x27s"), ("LABEL=\"it's\"", r"it\x27s"), ("LABEL='a", r"\x27a"), ("LABEL='", r"\x27")] {
            assert_eq!(udev_link(spec), Some(format!("/dev/disk/by-label/{name}")), "{spec}");
        }
        // (mount(8) knows this one, too)
        assert_eq!(udev_link("ID=ata-X_1-part1").as_deref(), Some("/dev/disk/by-id/ata-X_1-part1"));
        for spec in ["UUID=", "UUID=''", "LABEL=\"\"", "none", "tmpfs", "//server/share", "server:/share"] {
            assert_eq!(udev_link(spec), None, "{spec}");
        }
    }

    #[test]
    fn who_has_a_disk_mounted() {
        assert_eq!(how(""), None);
        assert_eq!(how("btrfs ro,relatime,rescue=nologreplay\n"), Some(Mounted::Reading));
        assert_eq!(how("ext4 rw,relatime\n"), Some(Mounted::Writing));
        for both in ["btrfs ro,relatime\nbtrfs rw,relatime\n", "btrfs rw,relatime\nbtrfs ro,relatime\n"] {
            assert_eq!(how(both), Some(Mounted::Writing), "{both}");
        }
        assert_eq!(how("ext4 ro,errors=rw\n"), Some(Mounted::Reading), "an option of its own");
        // anybody can mount something under the name of a disk this way; only root this one, which is a disk
        for anybodys in ["fuse rw,nosuid,nodev\n", "fuse.rclone rw,nosuid,nodev\n", "fuse ro\nfuse.x rw\n"] {
            assert_eq!(how(anybodys), None, "{anybodys}");
            assert_eq!(how(&format!("{anybodys}btrfs ro,relatime\n")), Some(Mounted::Reading), "{anybodys}");
        }
        assert_eq!(how("fuseblk rw,relatime\n"), Some(Mounted::Writing));
    }

    #[test]
    fn a_btrfs_over_several_disks_has_the_names_of_all_of_them() {
        let t = TempDir::new();
        // as the kernel has it: a folder for each one that is mounted, and one of its own that lists no disks
        for (uuid, disks) in [("one", &["sda2", "dm-0", "cciss!c0d0p1"][..]), ("copy", &["sdb2"])] {
            disks.iter().for_each(|d| put(&t.p(&format!("{uuid}/devices/{d}")), b""));
        }
        put(&t.p("features/raid1c34"), b"");
        let names = |dev: &str| {
            let mut all = members(t.p("").trim_end_matches('/'), dev);
            assert_eq!(all[0], dev);
            all.sort();
            all
        };
        for dev in ["/dev/sda2", "/dev/dm-0", "/dev/cciss/c0d0p1"] {
            assert_eq!(names(dev), ["/dev/cciss/c0d0p1", "/dev/dm-0", "/dev/sda2"], "{dev}");
        }
        // over one disk, not mounted, or no btrfs
        for dev in ["/dev/sdb2", "/dev/sda", "/dev/sda1", "/dev/disk/by-uuid/one"] {
            assert_eq!(names(dev), [dev]);
        }
        assert_eq!(members(&t.p("none"), "/dev/sda2"), ["/dev/sda2"]);
    }

    #[test]
    fn a_system_is_read_while_others_rename_their_files() {
        // the kernel gives up on a path with `..` when anything at all is renamed in that moment
        let t = TempDir::new();
        let (top, root) = (t.p("top"), t.p(""));
        put(&format!("{top}/@/usr/lib/os-release"), OS.as_bytes());
        put(&format!("{top}/@/etc/fstab"), b"");
        std::os::unix::fs::symlink("../usr/lib/os-release", format!("{top}/@/etc/os-release")).unwrap();
        let over = std::sync::atomic::AtomicBool::new(false);
        let failed = std::thread::scope(|s| {
            for n in 0..2 {
                let (t, over) = (&t, &over);
                s.spawn(move || {
                    let (a, b) = (t.p(&format!("a{n}")), t.p(&format!("b{n}")));
                    fs::write(&a, "").unwrap();
                    while !over.load(std::sync::atomic::Ordering::Relaxed) {
                        fs::rename(&a, &b).unwrap();
                        fs::rename(&b, &a).unwrap();
                    }
                });
            }
            let failed = (0..5000).find_map(|_| system_of(&top, &root, SYSTEM).err());
            over.store(true, std::sync::atomic::Ordering::Relaxed);
            failed
        });
        assert_eq!(failed, None);
    }

    #[test]
    fn the_system_on_a_file_system() {
        let t = TempDir::new();
        let (top, root) = (t.p("top"), t.p(""));
        let seen = |at: &str| system_of(&top, &root, at).unwrap();
        fs::create_dir_all(format!("{top}/@/etc")).unwrap();
        for at in ["@", "", "nowhere", "@/etc/nowhere"] {
            assert_eq!(seen(at), None, "{at:?}: folders are no system");
        }
        // as Arch has it: /etc/os-release is a link
        put(&format!("{top}/@/usr/lib/os-release"), OS.as_bytes());
        std::os::unix::fs::symlink("../usr/lib/os-release", format!("{top}/@/etc/os-release")).unwrap();
        let system = seen("@").unwrap();
        assert_eq!((system.id.as_deref(), system.fstab.as_str()), (Some("labyrinth"), ""));
        unknown_with(system.found, "which names its swap, cannot be read");
        fs::remove_file(format!("{top}/@/etc/os-release")).unwrap();
        assert_eq!(seen("@").unwrap().id.as_deref(), Some("labyrinth"), "only the one in /usr/lib");
        put(&format!("{top}/@/etc/fstab"), FILE.as_bytes());
        put(&format!("{top}/@/swap/swapfile"), &swap(4096, true));
        let system = seen("@").unwrap();
        assert_eq!((system.fstab.as_str(), matches!(system.found, Found::Image(..))), (FILE, true));
        // as NixOS has it, with its store on the same file system and on another one
        put(&format!("{top}/nixos/nix/store/etc/fstab"), FILE.as_bytes());
        put(&format!("{top}/nixos/nix/store/etc/os-release"), b"ID=nixos\n");
        fs::create_dir(format!("{top}/nixos/etc")).unwrap();
        std::os::unix::fs::symlink("/nix/store/etc", format!("{top}/nixos/etc/static")).unwrap();
        for file in ["fstab", "os-release"] {
            std::os::unix::fs::symlink(format!("/etc/static/{file}"), format!("{top}/nixos/etc/{file}")).unwrap();
        }
        assert_eq!(seen("nixos").unwrap().id.as_deref(), Some("nixos"));
        for gone in ["os-release", "fstab"] {
            fs::remove_file(format!("{top}/nixos/nix/store/etc/{gone}")).unwrap();
            let why = system_of(&top, &root, "nixos").unwrap_err();
            assert!(matches!(&why, Blind::Disk(why) if why.starts_with("the system in it cannot be read: ")), "{gone}: {why:?}");
        }
        // at the top, as on ext4 and xfs, and with nothing that says whose it is
        put(&format!("{top}/etc/fstab"), b"");
        assert_eq!(seen(""), Some(System::default()));
        // whoever asks for this waits for the answer, not for a swap area that may still be made
        put(&t.p("dev/disk/by-uuid/5a10"), &[0; 4096]);
        put(&format!("{top}/etc/fstab"), b"UUID=5a10 none swap defaults 0 0\nUUID=77 none swap defaults 0 0\n");
        let start = Instant::now();
        unknown_with(seen("").unwrap().found, "does not start as a swap area does");
        assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
    }

    #[test]
    fn no_look_replays_a_log() {
        assert_eq!(looking("btrfs"), Some("ro,rescue=nologreplay"));
        // and an ext4 that says so does not stop the computer
        assert_eq!(looking("ext4"), Some("ro,noload,errors=remount-ro"));
        assert_eq!(looking("xfs"), Some("ro,norecovery,nouuid"));
        for kind in ["vfat", "ntfs", "ext3", "crypto_LUKS", "swap", ""] {
            assert_eq!(looking(kind), None, "{kind}");
            assert!(see("/dev/null", kind, "/nowhere", &|_, _| vec![]).is_err(), "{kind}: not mounted");
        }
        // an ext4 and an xfs are mounted from the device that takes no writes, never from the disk
        let shield = Shield { device: "/dev/loop7".into(), _open: fs::File::open("/dev/null").unwrap() };
        let given = |kind, shield| mounting("/dev/a2", kind, looking(kind).unwrap(), shield, "/x").join(" ");
        assert_eq!(given("btrfs", None), "mount -t btrfs -o ro,rescue=nologreplay,nosuid,nodev,noexec,subvolid=5 /dev/a2 /x");
        assert_eq!(given("ext4", Some(&shield)), "mount -t ext4 -o ro,noload,errors=remount-ro,nosuid,nodev,noexec /dev/loop7 /x");
        assert_eq!(given("xfs", Some(&shield)), "mount -t xfs -o ro,norecovery,nouuid,nosuid,nodev,noexec /dev/loop7 /x");
    }

    #[test]
    fn a_swap_file_may_be_in_a_subvolume_of_its_own() {
        let t = TempDir::new();
        let lines = "UUID=a / btrfs subvol=/@,compress=zstd 0 0\nUUID=a /swap btrfs noatime,subvol=/@swap 0 0\n";
        let (top, root) = system(&t, "");
        let fstab = |lines: &str| put(&format!("{top}/@/etc/fstab"), format!("{lines}{FILE}").as_bytes());
        fstab(lines);
        // what is below the mount is not what the system has there
        put(&format!("{top}/@/swap/swapfile"), &swap(4096, false));
        put(&format!("{top}/@swap/swapfile"), &swap(4096, true));
        match found(&top, &root) {
            Found::Image(area, Place::File(path)) => {
                assert_eq!((area.as_str(), path), ("the swap file /swap/swapfile", format!("{top}/@swap/swapfile")))
            }
            other => panic!("{other:?}"),
        }
        fs::remove_file(format!("{top}/@swap/swapfile")).unwrap();
        unknown_with(found(&top, &root), "is not in the system (/@swap)");
        // never the wrong one: a mount from another file system, or one whose subvolume is not named
        for line in
            ["UUID=b /swap ext4 defaults 0 2", "UUID=a /swap btrfs subvolid=300 0 0", "/dev/mapper/a /swap btrfs subvol=/@/swap 0 0"]
        {
            fstab(&format!("UUID=a / btrfs subvol=/@ 0 0\n{line}\n"));
            unknown_with(found(&top, &root), "that its /etc/fstab names is on a mount of its own, which is not looked into");
            // an image below it counts: the line may mean this very file system
            put(&format!("{top}/@/swap/swapfile"), &swap(4096, true));
            assert!(matches!(found(&top, &root), Found::Image(..)), "{line}");
            put(&format!("{top}/@/swap/swapfile"), &swap(4096, false));
        }
        fstab("UUID=a / btrfs subvol=/@ 0 0\n");
        assert_eq!(found(&top, &root), Found::Nothing);
    }

    #[test]
    fn the_mount_nearest_to_a_swap_file() {
        let place = |lines: &str, path: &str| {
            // (an encrypted system's fstab names the opened disk by its path: LAB-186)
            let [by_uuid, by_name] = ["UUID=a", "/dev/mapper/labyrinth-root"].map(|root| {
                let text = format!("UUID=a / btrfs subvol=/@ 0 0\n{lines}").replace("UUID=a", root);
                let fstab: Vec<_> = boot::fstab_fields(&text).collect();
                swap_file(&fstab, "@", path).map_or("not known".into(), |(subvolume, path)| format!("{path} in {subvolume}"))
            });
            assert_eq!(by_uuid, by_name, "{lines}");
            by_uuid
        };
        for swap in ["UUID=a /swap btrfs noatime,subvol=/@swap 0 0\n", "UUID=a /swap/ btrfs subvol=@swap/ 0 0\n"] {
            assert_eq!(place(swap, "/swap/swapfile"), "/swapfile in @swap", "{swap}");
            // one with a similar name is another one
            assert_eq!(place(swap, "/swapfile"), "/swapfile in @", "{swap}");
            assert_eq!(place(swap, "/var/swap/swapfile"), "/var/swap/swapfile in @", "{swap}");
        }
        let (far, near) = ("UUID=b /swap ext4 defaults 0 2\n", "UUID=a /swap/near btrfs subvol=@near 0 0\n");
        for lines in [format!("{far}{near}"), format!("{near}{far}")] {
            assert_eq!(place(&lines, "/swap/near/swapfile"), "/swapfile in @near", "{lines}");
            assert_eq!(place(&lines, "/swap/swapfile"), "not known", "{lines}");
        }
    }

    #[test]
    fn a_swap_partition_that_is_there_more_than_once() {
        // a disk and its copy: which of them the system uses nobody knows
        let t = TempDir::new();
        let (top, _) = system(&t, "UUID=a none swap defaults 0 0\n");
        for (name, hibernated) in [("one", false), ("two", true), ("three", false)] {
            put(&t.p(name), &swap(4096, hibernated));
        }
        put(&t.p("closed"), b"LUKS\xba\xbe\x00\x02");
        let look = |names: &[&str]| {
            let named = |spec: &str, _: Option<&crypttab::Line>| {
                assert_eq!(spec, "UUID=a");
                names.iter().map(|n| t.p(n)).collect()
            };
            Swaps::of(&top, SYSTEM, &[]).hold(&named, Instant::now())
        };
        assert_eq!(look(&["one"]), Found::Nothing);
        for names in [["one", "two"], ["two", "one"], ["closed", "two"]] {
            assert!(matches!(look(&names), Found::Image(_, Place::Device(d)) if d == t.p("two")));
        }
        assert_eq!(look(&["one", "three"]), Found::Nothing, "in neither of them");
        for names in [["one", "closed"], ["closed", "one"]] {
            unknown_with(look(&names), "the swap partition UUID=a is encrypted");
        }
        unknown_with(look(&[]), "the swap partition UUID=a that its /etc/fstab names cannot be found");
    }

    #[test]
    fn a_disk_is_no_shield() {
        assert_eq!(std::mem::size_of::<LoopConfig>(), 304, "linux/loop.h");
        for d in ["/dev/null", "/dev/sda", "/dev/loop99999", "/dev/../loop0", ""] {
            assert!(!is_shield(d), "{d}");
        }
        let t = TempDir::new();
        for d in ["loop0/loop", "loop1/queue", "sda/queue"] {
            fs::create_dir_all(t.p(d)).unwrap();
        }
        assert_eq!(unused(&t.p("")), ["/dev/loop1"], "the others are in use, or no loop device");
        // nothing takes the place of one that cannot be had
        assert!(shield("/nowhere").is_err());
    }

    #[test]
    fn a_partition_that_appears_later_is_waited_for() {
        let t = TempDir::new();
        let (top, root) = system(&t, "UUID=5a none swap defaults 0 0\n");
        let part = t.p("dev/disk/by-uuid/5a");
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                put(&t.p("new"), &swap(4096, true));
                fs::create_dir_all(t.p("dev/disk/by-uuid")).unwrap();
                fs::rename(t.p("new"), &part).unwrap();
            });
            assert!(matches!(waited(&top, &root, SYSTEM, Duration::from_secs(60)), Found::Image(..)));
        });
        // and no longer than the time given, however many are missing
        let t = TempDir::new();
        let missing: String = (10..30).map(|n| format!("UUID=5a{n} none swap defaults 0 0\n")).collect();
        let (top, root) = system(&t, &missing);
        let start = Instant::now();
        unknown_with(waited(&top, &root, SYSTEM, Duration::from_millis(300)), "UUID=5a10 that its /etc/fstab names cannot be found");
        assert!((300..5000).contains(&start.elapsed().as_millis()), "{:?}", start.elapsed());
    }

    /// The one that is open here under this name may be on another partition than the one in the system's crypttab.
    #[test]
    fn what_an_opened_disk_is_on() {
        let t = TempDir::new();
        for (device, under) in [("dm-1", "sda3"), ("dm-2", "dm-4"), ("dm-4", "nvme0n1p5"), ("dm-7", "dm-7")] {
            put(&t.p(&format!("{device}/slaves/{under}/dev")), b"");
        }
        let on = |device, partition| is_on(&t.p(""), device, partition);
        assert!(on("/dev/dm-1", "/dev/sda3") && on("/dev/dm-2", "/dev/nvme0n1p5"));
        assert!(!on("/dev/dm-1", "/dev/sda4") && !on("/dev/dm-7", "/dev/sda3") && !on("/dev/sdb1", "/dev/sda3"));
        // a disk and its copy: udev's link leads to one of them, and the opened disk is the other one's
        let line = |device: &str| Table::of(&format!("swap {device} none")).get("/dev/mapper/swap").unwrap().clone();
        put(&t.p("dm-9/dm/uuid"), b"CRYPT-LUKS2-5b5b0000aaaa4bbb8cccdddddddddddd-labyrinth-swap\n");
        let of = |device: &str| meant(&t.p(""), &t.p("udev"), "/dev/dm-9", &line(device));
        let uuid = "UUID=5b5b0000-aaaa-4bbb-8ccc-dddddddddddd";
        assert_eq!([of(uuid), of("UUID=\"5B5B0000-aaaa-4bbb-8ccc-dddddddddddd\"")], [["/dev/dm-9"]; 2]);
        assert_eq!(of("UUID=5b5b0000-aaaa-4bbb-8ccc-ddddddddddde"), [""; 0], "another one");
        // the one that is not open may have the image: it is looked at, too
        put(&t.p("dm-9/slaves/sda5/dev"), b"");
        for (name, number, id) in [("sda5", "8:5", "5b5b0000-aaaa-4bbb-8ccc-dddddddddddd"), ("sda6", "8:6", "x")] {
            put(&t.p(&format!("{name}/dev")), format!("{number}\n").as_bytes());
            put(&t.p(&format!("udev/b{number}")), format!("S:disk/x\nE:ID_FS_UUID={id}\n").as_bytes());
        }
        assert_eq!(of(uuid), ["/dev/dm-9"]);
        put(&t.p("sdb5/dev"), b"8:21\n");
        put(&t.p("udev/b8:21"), b"E:ID_FS_UUID=5b5b0000-aaaa-4bbb-8ccc-dddddddddddd\n");
        assert_eq!(of(uuid), ["/dev/dm-9", "/dev/sdb5"]);
        // and so is what a line names without a UUID, whatever is open under its name
        assert_eq!(of("PARTUUID=gone"), ["/dev/dm-9", "/dev/disk/by-partuuid/gone"]);
        assert_eq!(of("UUID="), ["/dev/dm-9", ""], "no name at all: nothing that can be read");
        for (open, closed) in [(true, [true, true]), (false, [false, true])] {
            let (swap_in, luks) = (t.p("open"), t.p("closed"));
            put(&swap_in, &swap(4096, open));
            put(&luks, &[&b"LUKS\xba\xbe"[..], &[0; 8192]].concat());
            let named = |_: &str, _: Option<&crypttab::Line>| vec![swap_in.clone(), luks.clone()];
            let late = [false, true].map(|late| partition("/dev/mapper/swap", None, late, &named, Instant::now()));
            assert_eq!([matches!(late[0], Found::Image(..)), matches!(late[1], Found::Image(..)) || late[1] == Found::Nothing], closed);
            assert_eq!(matches!(late[0], Found::Unknown(_)), !open, "{late:?}");
        }
        // whoever looks for a system's swap gets the line of its crypttab with the name
        let (top, _) = system(&t, "/dev/mapper/labyrinth-swap none swap defaults 0 0\n");
        put(&format!("{top}/@/etc/crypttab"), b"labyrinth-swap UUID=5b none x-initrd.attach\n");
        let named = |spec: &str, line: Option<&crypttab::Line>| {
            assert_eq!((spec, line.unwrap().device.as_str()), ("/dev/mapper/labyrinth-swap", "UUID=5b"));
            vec![]
        };
        unknown_with(Swaps::of(&top, SYSTEM, &[]).hold(&named, Instant::now()), "it is encrypted and not open");
    }

    /// Text that is too much for the command line's files is a doubt, not a reason to use up the memory.
    #[test]
    fn a_folder_of_drop_ins_made_up_to_do_harm() {
        let t = TempDir::new();
        let (top, _) = system(&t, "");
        let files = Files::of(&top, SYSTEM).unwrap();
        assert_eq!(files.drop_ins("/etc/cmdline.d").unwrap(), "");
        for i in 0..3 {
            put(&format!("{top}/@/etc/cmdline.d/{i}.conf"), &vec![b'x'; TEXT as usize / 3]);
        }
        assert!(files.drop_ins("/etc/cmdline.d").is_err());
        (0..=SWAPS).for_each(|i| put(&format!("{top}/@/etc/many.d/{i}"), b""));
        assert!(files.drop_ins("/etc/many.d").is_err());
    }

    /// LAB-272: nothing takes up what is in a swap that no start-up image opens, so there is no question while it is closed. That is known
    /// for the installer's own lines where mkinitcpio makes the images. An image that can be read counts, whatever the files say.
    #[test]
    fn a_swap_that_only_the_running_system_opens_holds_no_image() {
        let key = "/etc/cryptsetup-keys.d/labyrinth-swap.key";
        let (line, conf) = (format!("labyrinth-swap UUID=5b {key}\n"), "/@/etc/mkinitcpio.conf");
        let on = |crypttab: &str, files: &[&str]| {
            let t = TempDir::new();
            let (top, root) = system(&t, "/dev/mapper/labyrinth-swap none swap defaults 0 0\n");
            put(&format!("{top}/@/etc/crypttab"), crypttab.as_bytes());
            for f in files {
                let (path, text) = f.split_once('=').unwrap_or((f, ""));
                put(&format!("{top}{path}"), text.as_bytes());
            }
            let closed = found(&top, &root);
            put(&t.p("dev/mapper/labyrinth-swap"), &swap(4096, true));
            (closed, found(&top, &root))
        };
        let (kernel, preset) = ("/@/etc/kernel/cmdline=rw", "/@/etc/mkinitcpio.d/linux.preset");
        for files in
            [&[conf, kernel][..], &[conf, "/@/usr/lib/kernel/cmdline=rw"], &[conf, kernel, &format!("{preset}=#ALL_cmdline=x\nPRESETS=()")]]
        {
            let (closed, open) = on(&line, files);
            assert!(closed == Found::Nothing && matches!(open, Found::Image(..)), "{closed:?} {open:?}");
        }
        assert_eq!(on(&format!("labyrinth-swap UUID=\"5B\" {key}\n"), &[conf, kernel]).0, Found::Nothing);
        assert_eq!(on(&line, &[conf, "/@/etc/kernel/cmdline", "/@/etc/cmdline.d/x.conf", "/@/etc/default/grub"]).0, Found::Nothing);
        let file =
            ["/@/etc/kernel/cmdline=root=/dev/mapper/labyrinth-root rw", "/@/etc/cmdline.d/r.conf=resume=/dev/mapper/labyrinth-root"];
        assert_eq!(on(&line, &[conf, file[0], file[1]]).0, Found::Nothing, "the swap file on / is what it resumes from");
        let menu = "/@/boot/grub/grub.cfg=linux /vmlinuz root=UUID=r rw noresume";
        let of_root = format!("/@/etc/default/grub=GRUB_CMDLINE_LINUX=\"resume={}\"", ROOT_LINE.split(' ').next().unwrap());
        assert_eq!(on(&line, &[conf, menu, &of_root]).0, Found::Nothing);
        let early = format!("labyrinth-swap UUID=5b {key} x-initrd.attach\n");
        let (after, before) =
            (format!("{line}again UUID=5b none x-initrd.attach\n"), format!("labyrinth-swap UUID=6c none x-initrd.attach\n{line}"));
        let quoted = format!("labyrinth-swap UUID=\"5B\" {key}\n");
        let linked = format!("{line}again /dev/disk/by-uuid/5b none x-initrd.attach\n");
        for (crypttab, files) in [
            (&after[..], &[conf, kernel][..]),
            (&before, &[conf, kernel]),
            (&line, &[conf, kernel, "/@/etc/dracut.conf"]),
            (&line, &[conf, "/@/etc/kernel/cmdline=rd.luks.name=5B=labyrinth-swap"]),
            (&line, &[conf, "/@/etc/cmdline.d/x.conf=rd.luks.uuid=5b"]),
            (&line, &[conf, menu, "/@/etc/default/grub=GRUB_CMDLINE_LINUX=\"rd.luks.uuid=luks-5b\""]),
            (&line, &[conf, menu, "/@/etc/default/grub=GRUB_CMDLINE_LINUX=\"resume=/dev/mapper/labyrinth-swap\""]),
            (&line, &[conf, "/@/etc/kernel/cmdline=root=UUID=r resume=UUID=what-is-in-it"]),
            (&line, &[conf, "/@/etc/kernel/cmdline=root=\"UUID=r\" resume=\"UUID=what-is-in-it\""]),
            (&line, &[conf, menu, "/@/etc/default/grub=GRUB_CMDLINE_LINUX=\"root=\\\"UUID=r\\\" resume=\\\"UUID=what-is-in-it\\\"\""]),
            (&line, &[conf, menu, "/@/etc/default/grub=GRUB_CMDLINE_LINUX=resume=UUID=what-is-in-it"]),
            ("labyrinth-swap /dev/sda5 /etc/cryptsetup-keys.d/labyrinth-swap.key\n", &[conf, kernel]),
            ("labyrinth-swap UUID=5b /etc/cryptsetup-keys.d/mine.key\n", &[conf, kernel]),
            (&line, &[kernel]),
            (&line, &[conf, kernel, "/@/etc/crypttab.initramfs"]),
            (&early, &[conf, kernel]),
            ("labyrinth-swap UUID=5b none\n", &[conf, kernel]),
            ("other UUID=5b /etc/cryptsetup-keys.d/other.key\n", &[conf, kernel]),
            ("", &[conf, kernel]),
            // its command line is on the boot partition, or a file that a preset names
            (&line, &[conf]),
            (&line, &[conf, "/@/etc/cmdline.d/x.conf=\n"]),
            (&line, &[conf, "/@/etc/cmdline.d/x.conf=# nothing yet\n"]),
            (&line, &[conf, "/@/etc/default/grub=GRUB_CMDLINE_LINUX=\"rw\""]),
            (&line, &[conf, "/@/boot/grub/grub.cfg=linux /vmlinuz rd.luks.name=5b=labyrinth-swap"]),
            (&line, &[conf, kernel, "/@/etc/mkinitcpio.d/linux.preset=PRESETS=('default')\ndefault_options=\"--cmdline /etc/mine\""]),
            (&line, &[conf, kernel, "/@/etc/mkinitcpio.d/linux.preset=ALL_cmdline=/etc/mine"]),
            (&line, &[conf, "/@/usr/lib/kernel/cmdline=rd.luks.uuid=5b"]),
            // the same partition written in another way
            (&quoted, &[conf, "/@/etc/kernel/cmdline=rd.luks.uuid=5b"]),
            (&linked, &[conf, kernel]),
        ] {
            let (closed, open) = on(crypttab, files);
            unknown_with(closed, "it is encrypted and not open");
            assert!(matches!(open, Found::Image(..)), "{crypttab:?} {files:?}: {open:?}");
        }
    }

    #[test]
    fn a_swap_area_that_is_made_later_is_waited_for() {
        // a key made anew at every start: what is read before mkswap is random
        let t = TempDir::new();
        let (top, root) = system(&t, "/dev/mapper/swap none swap defaults 0 0\n");
        let device = t.p("dev/mapper/swap");
        put(&device, &[7; 8192]);
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                put(&t.p("dev/mapper/new"), &swap(4096, false));
                fs::rename(t.p("dev/mapper/new"), &device).unwrap();
            });
            assert_eq!(waited(&top, &root, SYSTEM, Duration::from_secs(60)), Found::Nothing);
        });
        // an encrypted one that is not open stays so: no waiting
        put(&device, b"LUKS\xba\xbe\x00\x02");
        let start = Instant::now();
        unknown_with(waited(&top, &root, SYSTEM, Duration::from_secs(60)), "is encrypted");
        assert!(start.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn a_swap_named_by_a_label_is_found_as_udev_names_it() {
        for (spec, link) in [
            ("PARTLABEL=Linux\\040swap", "by-partlabel/Linux\\x20swap"),
            ("LABEL=\"a\\040b\"", "by-label/a\\x20b"),
            ("LABEL=a/b", "by-label/a\\x2fb"),
            ("LABEL=Schl\u{fc}ssel,1", "by-label/Schl\u{fc}ssel\\x2c1"),
            // another kind of space is part of the name
            ("LABEL=a\u{a0}b\u{3000}c", "by-label/a\u{a0}b\u{3000}c"),
        ] {
            let t = TempDir::new();
            let (top, root) = system(&t, &format!("{spec} none swap defaults 0 0\n"));
            put(&t.p(&format!("dev/disk/{link}")), &swap(4096, true));
            let found = found(&top, &root);
            assert!(matches!(&found, Found::Image(..)), "{spec}: {found:?}");
        }
    }

    const UUID: &str = "2f1c9b0e-6d0a-4b57-9a35-0c1d2e3f4a5b";

    /// A computer whose firmware holds NOTE, with DEVICE as the one of that UUID and OS as its os-release.
    fn computer(note: &str, device: Option<&[u8]>, os: &str) -> TempDir {
        let t = TempDir::new();
        put(&at(&t.p(""), NOTE), &efi_variable(note));
        put(&t.p("usr/lib/os-release"), os.as_bytes());
        if let Some(d) = device {
            put(&t.p(&format!("dev/disk/by-uuid/{UUID}")), d);
        }
        t
    }

    /// systemd's note (sleep.c) of a hibernation into the swap area at PAGE.
    fn note(page: u64) -> String {
        format!(
            "{{\"uuid\":\"{UUID}\",\"offset\":{page},\"autoSwap\":false,\"kernelVersion\":\"7.3.9-1-cachyos\",\
             \"osReleaseId\":\"labyrinth\",\"osReleaseVersionId\":\"1.1.0\"}}"
        )
    }

    const OS: &str = "NAME=\"Labyrinth OS\"\nID=labyrinth\nVERSION_ID=1.1.0\n";

    /// A device with a swap area, hibernated into or not, at PAGE.
    fn device(page: usize, hibernated: bool) -> Vec<u8> {
        let size = page_size() as usize;
        let mut d = vec![0x5a; page * size];
        d.extend(swap(size, hibernated));
        d
    }

    #[test]
    fn the_place_systemd_noted_is_read() {
        for page in [0, 3, 40] {
            let look = |hibernated| noted(&computer(&note(page as u64), Some(&device(page, hibernated)), OS).p(""), Duration::ZERO);
            assert_eq!(look(true), Some(Ok(true)), "an image at page {page}");
            assert_eq!(look(false), Some(Ok(false)), "a swap area without one at page {page}");
        }
        // beside it, past the end of the device, or a number no device has: never "no image"
        for page in [5, 1 << 40, u64::MAX] {
            let found = noted(&computer(&note(page), Some(&device(3, true)), OS).p(""), Duration::ZERO);
            assert!(matches!(&found, Some(Err(why)) if why.contains(&format!("(UUID={UUID}, page {page})"))), "{page}: {found:?}");
        }
        let found = noted(&computer(&note(0), None, OS).p(""), Duration::ZERO);
        assert!(matches!(&found, Some(Err(why)) if why.starts_with(&format!("the disk with its swap (UUID={UUID}) is not there"))));
    }

    #[test]
    fn a_disk_that_appears_later_is_waited_for_when_the_note_names_it() {
        let t = computer(&note(3), None, OS);
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                put(&t.p("new"), &device(3, true));
                fs::create_dir_all(t.p("dev/disk/by-uuid")).unwrap();
                fs::rename(t.p("new"), t.p(&format!("dev/disk/by-uuid/{UUID}"))).unwrap();
            });
            assert_eq!(noted(&t.p(""), Duration::from_secs(60)), Some(Ok(true)));
        });
    }

    #[test]
    fn a_note_that_systemd_would_not_go_by_is_no_note() {
        let image = device(3, true);
        let none = |note: &str, os: &str| {
            assert_eq!(noted(&computer(note, Some(&image), os).p(""), Duration::ZERO), None, "{note} {os}");
        };
        // another system's, by its ID or its IMAGE_ID; systemd leaves it alone, so it stays in the firmware
        none(&note(3), "ID=arch\n");
        none(&note(3), "ID=labyrinth\nIMAGE_ID=one\n");
        none(&note(3).replace("\"osReleaseId\":\"labyrinth\",", ""), OS);
        none(&note(3).replace("\"osReleaseId\"", "\"osReleaseImageId\":\"one\",\"osReleaseId\""), OS);
        // one that names no place
        for broken in ["", "{", "[]", "{\"osReleaseId\":\"labyrinth\"}"] {
            none(broken, OS);
        }
        none(&note(3).replace(UUID, "../../sda"), OS);
        none(&note(3).replace(UUID, ""), OS);
        none(&note(3).replace("\"offset\":3", "\"offset\":-3"), OS);
        // the same IMAGE_ID on both sides is this system's note
        let ours = note(3).replace("\"osReleaseId\"", "\"osReleaseImageId\":\"one\",\"osReleaseId\"");
        let t = computer(&ours, Some(&image), "ID=\"labyrinth\"\nIMAGE_ID='one'\n");
        assert_eq!(noted(&t.p(""), Duration::ZERO), Some(Ok(true)));
        // no variable at all, or no os-release to compare it with
        fs::remove_file(t.p("usr/lib/os-release")).unwrap();
        assert_eq!(noted(&t.p(""), Duration::ZERO), None);
        assert_eq!(noted(&TempDir::new().p(""), Duration::ZERO), None);
    }

    #[test]
    fn a_discard_writes_the_signature_and_nothing_else() {
        for page in [4096, 16384] {
            for start in [0, 3 * 65536] {
                let t = TempDir::new();
                let disk = t.p("disk");
                let mut before = vec![0x5a; start];
                before.extend(swap(page, true));
                fs::write(&disk, &before).unwrap();
                wipe(&disk, start as u64).unwrap();
                let after = fs::read(&disk).unwrap();
                let sig = start + page - 10..start + page;
                assert_eq!(&after[sig.clone()], b"SWAPSPACE2");
                let mut want = before.clone();
                want[sig].copy_from_slice(b"SWAPSPACE2");
                assert!(after == want, "every other byte as it was ({page}, {start})");
                // there is no image now, and nowhere else one starts: nothing is written
                assert!(wipe(&disk, start as u64).is_err());
                assert!(wipe(&disk, start as u64 + 512).is_err());
                assert!(fs::read(&disk).unwrap() == want);
            }
        }
        // the older swap signature is the one put back when it was the one there
        let t = TempDir::new();
        let mut b = swap(4096, true);
        b[4076..4086].copy_from_slice(b"SWAP-SPACE");
        fs::write(t.p("disk"), &b).unwrap();
        wipe(&t.p("disk"), 0).unwrap();
        assert_eq!(&fs::read(t.p("disk")).unwrap()[4086..4096], b"SWAP-SPACE");
    }

    #[test]
    fn the_refusal_says_what_to_do() {
        let m = refusal("/dev/x", "the swap file /swap/swapfile", false);
        assert!(
            m.contains("Start the computer normally once and shut it down") && m.contains("--device /dev/x discard-hibernation"),
            "{m}"
        );
        // the running system's own btrfs: bringing the image back is what must never happen
        let m = refusal("/dev/x", "the swap file /swap/swapfile", true);
        assert!(!m.contains("Start the computer") && m.contains("--device /dev/x discard-hibernation"), "{m}");
    }
}
