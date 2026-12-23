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
//! Where it looks (`look_in`): every swap file and partition that the /etc/fstab of the system names, and nowhere else. An image
//! in any other swap area is not found, also when resume= on the system's kernel line names that area. The btrfs is mounted
//! read-only without its log replayed (`READ_ONLY`: a plain read-only mount writes that log into the file system). What cannot be
//! read (an encrypted swap that is not open, a swap file that is not there) is `Found::Unknown` with the reason, never "no image".
//!
//! systemd notes in the firmware where it hibernated to, whatever fstab says (the EFI variable HibernateLocation, `noted`). Only
//! the guard can go by that note: the start of a system with the same ID in its os-release clears it, and that is the running
//! system's start for the rollback, and the USB stick's for the rescue. The guard's unit runs before the one that clears it.

use crate::boot::{self, at};
use crate::boot_keeper::{self, efi_string};
use crate::pycompat::json;
use crate::sh::{self, Io};
use std::fs;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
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
pub fn head(path: &str, start: u64) -> std::io::Result<Vec<u8>> {
    let f = fs::File::open(path)?;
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
/// every start is there some moments before a swap area is made in it.
fn settled(device: &str, until: Instant) -> std::io::Result<Header> {
    loop {
        let found = header(&head(device, 0)?);
        if found != Header::Other || Instant::now() >= until {
            return Ok(found);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// One swap area the fstab names (SPEC, its first field), for the system in SUBVOLUME, which is at SYS; the devices are under
/// ROOT/dev, and one that is not there is waited for until UNTIL.
fn area(sys: &str, subvolume: &str, root: &str, spec: &str, until: Instant) -> Found {
    let (area, place) = if spec.starts_with('/') && !spec.starts_with("/dev/") {
        let path = at(sys, spec);
        // never through a link, which would lead into the running system
        if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
            return Found::Unknown(format!("the swap file {spec} that its /etc/fstab names is not in the system (/{subvolume})"));
        }
        (format!("the swap file {spec}"), Place::File(path))
    } else {
        match boot_keeper::device(&spec.replace('"', "")).map(|d| at(root, &d)) {
            Some(d) if there(&d, until) => (format!("the swap partition {spec}"), Place::Device(d)),
            _ => {
                return Found::Unknown(format!(
                    "the swap partition {spec} that its /etc/fstab names is not there: it is encrypted and not open, or not on this \
                     computer"
                ))
            }
        }
    };
    let found = match &place {
        Place::File(path) => head(path, 0).map(|b| header(&b)),
        Place::Device(path) => settled(path, until),
    };
    match found {
        Ok(Header::Swap) => Found::Nothing,
        Ok(Header::Image(_)) => Found::Image(area, place),
        Ok(Header::Luks) => Found::Unknown(format!("{area} is encrypted")),
        Ok(Header::Other) => Found::Unknown(format!("{area} does not start as a swap area does")),
        Err(e) => Found::Unknown(format!("{area} cannot be read: {e}")),
    }
}

/// Whether the system in SUBVOLUME of the btrfs whose top level is at TOP is hibernated; a swap partition that is not there is
/// waited for, PATIENCE for all of them together. ROOT: "" (the tests' own /dev). An image counts before anything that cannot be
/// read.
pub fn look_in(top: &str, root: &str, subvolume: &str, patience: Duration) -> Found {
    let sys = format!("{top}/{subvolume}");
    let fstab = match fs::read_to_string(at(&sys, "/etc/fstab")) {
        Ok(t) => t,
        Err(e) => return Found::Unknown(format!("the /etc/fstab of the system (/{subvolume}), which names its swap, cannot be read: {e}")),
    };
    let until = Instant::now() + patience;
    let mut all: Vec<Found> = boot::fstab_fields(&fstab)
        // zram is memory: nothing in it outlasts a shutdown
        .filter(|f| f.get(2).is_some_and(|t| t == "swap") && !f[0].starts_with("/dev/zram"))
        .map(|f| area(&sys, subvolume, root, &f[0], until))
        .collect();
    let image = all.iter().position(|f| matches!(f, Found::Image(..)));
    let k = image.or_else(|| all.iter().position(|f| matches!(f, Found::Unknown(_))));
    k.map_or(Found::Nothing, |k| all.swap_remove(k))
}

/// The btrfs DEV is mounted read-write somewhere.
fn in_use(dev: &str) -> bool {
    sh::output(&["findmnt", "-rno", "OPTIONS", "-S", dev]).lines().any(|l| l.split(',').any(|o| o == "rw"))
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

/// F with the top level of the btrfs DEV mounted read-only; Err: why it could not be. Where the start-up image has the file system
/// mounted already (the guard's), the kernel goes on with that one and `READ_ONLY`'s second option changes nothing.
fn with_top<T>(dev: &str, f: impl FnOnce(&str) -> T) -> Result<T, String> {
    let top = sh::mkdtemp("/run/labyrinth-hibernation.XXXXXX").map_err(|e| format!("could not make a folder in /run: {e}"))?;
    let options = format!("{},nosuid,nodev,noexec,subvolid=5", read_only(dev));
    let done = if sh::run_alone(&["mount", "-t", "btrfs", "-o", &options, dev, &top], Io::Inherit, Io::Inherit) == 0 {
        let r = f(&top);
        if sh::run_alone(&["umount", &top], Io::Null, Io::Null) != 0 {
            sh::run_alone(&["umount", "-l", &top], Io::Null, Io::Null);
        }
        Ok(r)
    } else {
        Err(format!("{dev} could not be mounted read-only"))
    };
    let _ = fs::remove_dir(&top);
    done
}

/// Whether the installed system on the btrfs DEV is hibernated. Nothing on a disk changes.
pub fn look(dev: &str) -> Looked {
    look_at(dev, SYSTEM, Duration::ZERO)
}

/// `look` for the system in SUBVOLUME, whose swap partitions are waited for (PATIENCE, `look_in`).
pub fn look_at(dev: &str, subvolume: &str, patience: Duration) -> Looked {
    let in_use = in_use(dev);
    Looked { found: with_top(dev, |top| look_in(top, "", subvolume, patience)).unwrap_or_else(Found::Unknown), in_use }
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
    let (area, device, start) = with_top(dev, |top| match look_in(top, "", SYSTEM, Duration::ZERO) {
        Found::Image(area, Place::Device(d)) => Ok((area, d, 0)),
        Found::Image(area, Place::File(path)) => {
            // where the file starts on the device, in pages: the resume offset
            let pages = sh::output(&["btrfs", "inspect-internal", "map-swapfile", "-r", &path]);
            let pages: u64 = pages.trim().parse().map_err(|_| format!("where {area} lies on {dev} cannot be read"))?;
            Ok((area, dev.to_string(), pages.saturating_mul(page_size())))
        }
        Found::Nothing => Err("there is no image".into()),
        Found::Unknown(why) => Err(why),
    })??;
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
mod tests {
    use super::*;
    use crate::testutil::{efi_variable, TempDir};

    const FILE: &str = "/swap/swapfile none swap defaults,pri=1 0 0\n";
    const ROOT_LINE: &str = "UUID=1 / btrfs subvol=/@ 0 0\n/dev/zram0 none swap defaults 0 0\n";

    /// A swap area with pages of PAGE bytes as mkswap leaves it, or (HIBERNATED) as the kernel does when it hibernated into it.
    fn swap(page: usize, hibernated: bool) -> Vec<u8> {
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
        look_in(top, root, SYSTEM, Duration::ZERO)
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
            "the swap partition /dev/mapper/swap that its /etc/fstab names is not there: it is encrypted and not open",
        );
        put(&t.p("dev/mapper/swap"), b"LUKS\xba\xbe\x00\x02");
        unknown_with(found(&top, &root), "is encrypted");
        put(&t.p("dev/mapper/swap"), &[7; 8192]);
        unknown_with(found(&top, &root), "does not start as a swap area does");
        // a swap file that is not in @, or a link out of it
        let t = TempDir::new();
        let (top, root) = system(&t, FILE);
        unknown_with(found(&top, &root), "the swap file /swap/swapfile that its /etc/fstab names is not in the system (/@)");
        put(&t.p("elsewhere"), &swap(4096, false));
        fs::create_dir_all(format!("{top}/@/swap")).unwrap();
        std::os::unix::fs::symlink(t.p("elsewhere"), format!("{top}/@/swap/swapfile")).unwrap();
        unknown_with(found(&top, &root), "is not in the system");
        // an image in one area counts although another cannot be read
        put(&format!("{top}/@/etc/fstab"), format!("{FILE}UUID=5a none swap defaults 0 0\n").as_bytes());
        put(&t.p("dev/disk/by-uuid/5a"), &swap(4096, true));
        assert!(matches!(found(&top, &root), Found::Image(..)));
        fs::remove_file(format!("{top}/@/etc/fstab")).unwrap();
        unknown_with(found(&top, &root), "the /etc/fstab of the system (/@), which names its swap, cannot be read");
    }

    #[test]
    fn a_system_in_another_subvolume_is_looked_at_where_it_is() {
        for name in ["root", "systems/one", ""] {
            let t = TempDir::new();
            let (top, root) = (t.p("top"), t.p(""));
            put(&format!("{top}/{name}/etc/fstab"), format!("{ROOT_LINE}{FILE}").as_bytes());
            put(&format!("{top}/{name}/swap/swapfile"), &swap(4096, true));
            let found = look_in(&top, &root, name, Duration::ZERO);
            assert!(matches!(&found, Found::Image(area, _) if area == "the swap file /swap/swapfile"), "{name:?}: {found:?}");
            unknown_with(look_in(&top, &root, "elsewhere", Duration::ZERO), "the /etc/fstab of the system (/elsewhere)");
        }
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
            assert!(matches!(look_in(&top, &root, SYSTEM, Duration::from_secs(60)), Found::Image(..)));
        });
        // and no longer than the time given, however many are missing
        let t = TempDir::new();
        let missing: String = (10..30).map(|n| format!("UUID=5a{n} none swap defaults 0 0\n")).collect();
        let (top, root) = system(&t, &missing);
        let start = Instant::now();
        unknown_with(look_in(&top, &root, SYSTEM, Duration::from_millis(300)), "UUID=5a10 that its /etc/fstab names is not there");
        assert!((300..5000).contains(&start.elapsed().as_millis()), "{:?}", start.elapsed());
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
            assert_eq!(look_in(&top, &root, SYSTEM, Duration::from_secs(60)), Found::Nothing);
        });
        // an encrypted one that is not open stays so: no waiting
        put(&device, b"LUKS\xba\xbe\x00\x02");
        let start = Instant::now();
        unknown_with(look_in(&top, &root, SYSTEM, Duration::from_secs(60)), "is encrypted");
        assert!(start.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn a_swap_named_by_a_label_is_found_as_udev_names_it() {
        for (spec, link) in [
            ("PARTLABEL=Linux\\040swap", "by-partlabel/Linux\\x20swap"),
            ("LABEL=\"a\\040b\"", "by-label/a\\x20b"),
            ("LABEL=Schl\u{fc}ssel,1", "by-label/Schl\u{fc}ssel\\x2c1"),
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
