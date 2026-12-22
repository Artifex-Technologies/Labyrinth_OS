//! A hibernated system's image, looked for before labyrinth-rescue or labyrinth-rollback mounts the system's btrfs read-write
//! (LAB-146). A hibernated system comes back with its file systems as its memory knew them: when their files changed in the
//! meantime, it goes on writing over them and damages the file system. So the two refuse while an image waits, and say what to
//! do: start the computer once and shut it down, or discard the image on purpose (`discard`).
//!
//! What the kernel leaves (kernel/power/swap.c, `struct swsusp_header`; the page is the machine's): the image goes into the swap
//! area, and the area's first page, whose last ten bytes are the swap signature ("SWAPSPACE2"), gets the image's signature
//! ("S1SUSPEND") there, with the swap signature kept in the ten bytes before it. At the next start the kernel resumes only from
//! an area with that signature, and puts the swap signature back first; swapon(8) does the same to an image nobody resumed. So
//! the signature alone decides whether an image waits, and putting the swap signature back discards it: `discard` writes those
//! ten bytes and nothing else, straight to the device, as the kernel does (a mount to write the file would change the file
//! system before the image is gone).
//!
//! Where it looks (`look_in`): every swap file and partition that the /etc/fstab of the system (@) names, and nowhere else. An
//! image in any other swap area is not found, also when resume= on the system's kernel line names that area. systemd's note of the
//! place in the firmware (the EFI variable HibernateLocation) would not help: every start of a system with the same ID in its
//! os-release clears it, and the USB stick's is the installed system's. The btrfs is mounted read-only without its log replayed
//! (`READ_ONLY`: a plain read-only mount writes that log into the file system). What cannot be read (an encrypted swap that is
//! not open, a swap file that is not there) is `Found::Unknown` with the reason, never "no image".

use crate::boot::{self, at};
use crate::boot_keeper::root_device;
use crate::sh::{self, Io};
use std::fs;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;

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
fn head(path: &str, start: u64) -> std::io::Result<Vec<u8>> {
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

/// One swap area the fstab names (SPEC, its first field), for the system whose @ is at SYS; the devices are under ROOT/dev.
fn area(sys: &str, root: &str, spec: &str) -> Found {
    let (area, place) = if spec.starts_with('/') && !spec.starts_with("/dev/") {
        let path = at(sys, spec);
        // never through a link, which would lead into the running system
        if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
            return Found::Unknown(format!("the swap file {spec} that its /etc/fstab names is not in the system (@)"));
        }
        (format!("the swap file {spec}"), Place::File(path))
    } else {
        match root_device(&format!("root={}", spec.replace('"', ""))).map(|d| at(root, &d)) {
            Some(d) if sh::exists(&d) => (format!("the swap partition {spec}"), Place::Device(d)),
            _ => {
                return Found::Unknown(format!(
                    "the swap partition {spec} that its /etc/fstab names is not there: it is encrypted and not open, or not on this \
                     computer"
                ))
            }
        }
    };
    let (Place::File(path) | Place::Device(path)) = &place;
    match head(path, 0).map(|b| header(&b)) {
        Ok(Header::Swap) => Found::Nothing,
        Ok(Header::Image(_)) => Found::Image(area, place),
        Ok(Header::Luks) => Found::Unknown(format!("{area} is encrypted")),
        Ok(Header::Other) => Found::Unknown(format!("{area} does not start as a swap area does")),
        Err(e) => Found::Unknown(format!("{area} cannot be read: {e}")),
    }
}

/// Whether the system on the btrfs whose top level is at TOP is hibernated. ROOT: "" (the tests' own /dev). An image counts
/// before anything that cannot be read.
pub fn look_in(top: &str, root: &str) -> Found {
    let sys = format!("{top}/@");
    let fstab = match fs::read_to_string(at(&sys, "/etc/fstab")) {
        Ok(t) => t,
        Err(e) => return Found::Unknown(format!("the /etc/fstab of the system (@), which names its swap, cannot be read: {e}")),
    };
    let mut all: Vec<Found> = boot::fstab_fields(&fstab)
        // zram is memory: nothing in it outlasts a shutdown
        .filter(|f| f.get(2).is_some_and(|t| t == "swap") && !f[0].starts_with("/dev/zram"))
        .map(|f| area(&sys, root, &f[0]))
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

/// F with the top level of the btrfs DEV mounted read-only; Err: why it could not be.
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

/// Whether the system on the btrfs DEV is hibernated. Nothing on a disk changes.
pub fn look(dev: &str) -> Looked {
    let in_use = in_use(dev);
    Looked { found: with_top(dev, |top| look_in(top, "")).unwrap_or_else(Found::Unknown), in_use }
}

/// The image `look` finds on the btrfs DEV discarded: the area it was in, in words. Err: why not; the image is there still.
pub fn discard(dev: &str) -> Result<String, String> {
    let (area, device, start) = with_top(dev, |top| match look_in(top, "") {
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
    use crate::testutil::TempDir;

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
        assert_eq!(look_in(&top, &root), Found::Nothing);
        put(&file, &swap(4096, true));
        assert_eq!(look_in(&top, &root), Found::Image("the swap file /swap/swapfile".into(), Place::File(file.clone())));
        assert_eq!(fs::read(&file).unwrap(), swap(4096, true), "looking writes nothing");
        // no swap at all: nothing to hibernate into
        let t = TempDir::new();
        let (top, root) = system(&t, "");
        assert_eq!(look_in(&top, &root), Found::Nothing);
    }

    #[test]
    fn an_image_in_a_swap_partition_is_found() {
        for spec in ["UUID=5a", "/dev/disk/by-uuid/5a", "UUID=\"5a\""] {
            let t = TempDir::new();
            let (top, root) = system(&t, &format!("{spec} none swap defaults 0 0\n"));
            let part = t.p("dev/disk/by-uuid/5a");
            put(&part, &swap(4096, false));
            assert_eq!(look_in(&top, &root), Found::Nothing, "{spec}");
            put(&part, &swap(4096, true));
            assert!(matches!(look_in(&top, &root), Found::Image(_, Place::Device(d)) if d == part), "{spec}");
        }
    }

    #[test]
    fn what_cannot_be_read_is_never_no_image() {
        let t = TempDir::new();
        let (top, root) = system(&t, "/dev/mapper/swap none swap defaults 0 0\n");
        unknown_with(
            look_in(&top, &root),
            "the swap partition /dev/mapper/swap that its /etc/fstab names is not there: it is encrypted and not open",
        );
        put(&t.p("dev/mapper/swap"), b"LUKS\xba\xbe\x00\x02");
        unknown_with(look_in(&top, &root), "is encrypted");
        put(&t.p("dev/mapper/swap"), &[7; 8192]);
        unknown_with(look_in(&top, &root), "does not start as a swap area does");
        // a swap file that is not in @, or a link out of it
        let t = TempDir::new();
        let (top, root) = system(&t, FILE);
        unknown_with(look_in(&top, &root), "the swap file /swap/swapfile that its /etc/fstab names is not in the system");
        put(&t.p("elsewhere"), &swap(4096, false));
        fs::create_dir_all(format!("{top}/@/swap")).unwrap();
        std::os::unix::fs::symlink(t.p("elsewhere"), format!("{top}/@/swap/swapfile")).unwrap();
        unknown_with(look_in(&top, &root), "is not in the system");
        // an image in one area counts although another cannot be read
        put(&format!("{top}/@/etc/fstab"), format!("{FILE}UUID=5a none swap defaults 0 0\n").as_bytes());
        put(&t.p("dev/disk/by-uuid/5a"), &swap(4096, true));
        assert!(matches!(look_in(&top, &root), Found::Image(..)));
        fs::remove_file(format!("{top}/@/etc/fstab")).unwrap();
        unknown_with(look_in(&top, &root), "/etc/fstab");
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
