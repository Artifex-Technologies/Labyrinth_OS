//! Writing to /boot and /efi so that the computer starts after a power cut at any moment (LAB-143). They are FAT, which has no
//! journal. What a cut leaves there was tried write by write (docs/HARDENING.md, "A power cut while /boot is written to"):
//!
//! - A file renamed over another one can leave the name with neither of them. Two names that are exchanged always have the old
//!   file and the new one. So a new file is made under a hidden name (`Sound::beside`), and then the two names are exchanged
//!   (`Sound::take`).
//! - Between the two halves of an exchange both names lead to the same content. The file check at the next start empties the one
//!   that comes second in the folder. So the hidden name stands behind the other one, and a file that shares its content is not
//!   deleted: that would take it from the other name too (`Sound::remove`).
//! - A long name takes several entries in its folder. When they lie in two sectors, a cut can leave half a name. The file check
//!   does not repair that, and the kernel stops all writing to /boot when it finds one behind the end of the folder. So every
//!   name is made where all of it lies in one sector (`Sound::name`).
//! - A folder ends at its first entry that was never used. What stands behind that on the disk is seen by nobody, the file check
//!   included, and takes room for ever. So a sector is on the disk before the next one gets a name (`Sound::gap`).
//! - The name of a new folder can be on the disk before the folder. What lay there before is taken for what is in it then, and the
//!   file check cannot always repair that. So folders are made and deleted as seldom as can be, each one alone between two flushes
//!   and behind all other names: where two names lead to one content, the check leaves it to the first (`Sound::folder`,
//!   `Sound::remove_all`).
//! - Writing to a FAT file system that is damaged can make it worse. So whatever writes here needs a `Sound`, and only the file
//!   check gives one (`sound`).

use super::{at, hidden, staged_for, sync_dir, sync_fs};
use crate::sh;
use std::cell::Cell;
use std::ffi::{CStr, CString};
use std::fs;
use std::hash::Hasher;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// What this module asks of the computer.
pub trait Disk {
    /// The device of the file system that is mounted on the folder DIR, and whether it is FAT; None when the folder is on the same
    /// file system as ROOT, the system it belongs to.
    fn mounted(&self, root: &str, dir: &str) -> Option<(String, bool)>;
    /// The exit code of the file check of DEVICE, which changes nothing, and what it said; `NO_END` when it was ended.
    fn check(&self, device: &str) -> (i32, String);
    /// The names in the folder DIR in the order in which FAT has them there, each with the place where its entries begin, in bytes.
    fn names(&self, dir: &str) -> io::Result<Vec<(String, u64)>>;
    /// The length of the folder DIR, in bytes: that of its clusters.
    fn length(&self, dir: &str) -> io::Result<u64>;
    /// Where on the disk the content of the file PATH begins; 0 when it has none.
    fn begins(&self, path: &str) -> io::Result<u32>;
    fn exchange(&self, a: &str, b: &str) -> io::Result<()>;
    /// Everything that was written to the file system of the folder DIR is on the disk after this, every name too.
    fn settle(&self, dir: &str) -> io::Result<()>;
    /// The file PATH is on the disk, and what is there is what was written (`flushed`).
    fn flushed(&self, path: &str) -> io::Result<()> {
        flushed(path)
    }
    /// What was written to the root, which has the folder DIR, is on its disk: a file on /boot may count on it from then on.
    fn flush(&self, dir: &str) -> io::Result<()> {
        sync_fs(dir)
    }
    fn wait(&self, time: Duration);
}

/// An entry in a FAT folder, in bytes. A name takes one for each 13 letters and one more; a short one in capitals takes that one alone.
const ENTRY: u64 = 32;
/// What a disk writes whole or not at all.
const SECTOR: u64 = 512;

/// This computer.
pub struct Real;

impl Disk for Real {
    fn mounted(&self, root: &str, dir: &str) -> Option<(String, bool)> {
        let (d, r) = (fs::metadata(dir).ok()?, fs::metadata(at(root, "/")).ok()?);
        if !d.is_dir() || d.dev() == r.dev() {
            return None;
        }
        let path = CString::new(dir).ok()?;
        let mut s: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statfs(path.as_ptr(), &mut s) } != 0 {
            return None;
        }
        Some((format!("/dev/block/{}:{}", libc::major(d.dev()), libc::minor(d.dev())), s.f_type == libc::MSDOS_SUPER_MAGIC))
    }

    fn check(&self, device: &str) -> (i32, String) {
        check(device, "-n")
    }

    fn names(&self, dir: &str) -> io::Result<Vec<(String, u64)>> {
        // (std tells no places)
        let path = CString::new(dir)?;
        let open = unsafe { libc::opendir(path.as_ptr()) };
        if open.is_null() {
            return Err(io::Error::last_os_error());
        }
        let (mut names, mut begins) = (vec![], 0);
        let end = loop {
            // at the end there is no entry, and no error either
            unsafe { *libc::__errno_location() = 0 };
            let e = unsafe { libc::readdir64(open) };
            if e.is_null() {
                break io::Error::last_os_error();
            }
            let name = unsafe { CStr::from_ptr(std::ptr::addr_of!((*e).d_name).cast()) }.to_string_lossy().into_owned();
            if name != "." && name != ".." {
                names.push((name, begins));
            }
            // each one tells where the next one begins (for the first one of the top folder, that is 2 and not 0)
            begins = unsafe { (*e).d_off } as u64 / ENTRY * ENTRY;
        };
        unsafe { libc::closedir(open) };
        match end.raw_os_error() {
            Some(0) => Ok(names),
            _ => Err(end),
        }
    }

    fn length(&self, dir: &str) -> io::Result<u64> {
        Ok(fs::metadata(dir)?.len())
    }

    fn begins(&self, path: &str) -> io::Result<u32> {
        const FIBMAP: libc::Ioctl = 1;
        let mut block: libc::c_int = 0;
        match unsafe { libc::ioctl(fs::File::open(path)?.as_raw_fd(), FIBMAP, &mut block) } {
            -1 => Err(io::Error::last_os_error()),
            _ => Ok(block as u32),
        }
    }

    fn exchange(&self, a: &str, b: &str) -> io::Result<()> {
        sh::rename_exchange(a, b)
    }

    fn settle(&self, dir: &str) -> io::Result<()> {
        // Both, in this order: syncfs writes the names of the files, but does not have the disk empty its cache. fsync of a folder
        // does that, and alone it writes no names.
        sync_fs(dir)?;
        sync_dir(dir)
    }

    fn wait(&self, time: Duration) {
        std::thread::sleep(time);
    }
}

/// How the findings of `fsck.fat -n` begin that are about no file's content: the dirty bit, which each FAT file system has while it
/// is mounted for writing, the copy of the first sector, the count of free clusters, the label.
const HARMLESS: [&str; 13] = [
    "fsck.fat ",
    "Dirty bit is set. ",
    "There are differences between boot sector and its backup.",
    "There is no backup boot sector.",
    "And there is no space for creating one!",
    "Created backup of boot sector ",
    "Free cluster summary ",
    "There is no label in boot sector, ",
    "Label in boot sector is ",
    "Label '",
    "Volume label '",
    "Warning: Filesystem is FAT32 according to fat_length and fat32_length fields,",
    "Leaving filesystem unchanged.",
];

/// How the findings begin that are about a part of a long name. The check leaves it as it is, and says so in the last line.
const PART: [&str; 6] = [
    "Unfinished long file name ",
    "Long filename fragment ",
    "A new long file name starts within an old one.",
    "Unexpected long filename sequence number ",
    "Checksum in long filename part wrong ",
    "Wrong checksum for long file name ",
];

/// What the file check of DEVICE, which ended with CODE, has SAID; Err: the first lines about what is wrong.
pub fn judge(device: &str, code: i32, said: &str) -> Result<(), String> {
    if code == NO_END {
        return Err(NOT_ENDED.into());
    }
    // "  Not automatically fixing this.", "  Not dropping it in auto-mode.": the check at a start does not repair it either, so nothing is
    // gained by waiting for that
    let stays = |f: &[&str]| f.iter().any(|l| l.starts_with("  Not "));
    // a finding is a line and those after it that begin with a space, and one about a part of a name, in which there can be a line
    // break, ends with its last line
    let goes_on = |f: &[&str]| PART.iter().any(|p| f[0].starts_with(p)) && !stays(f);
    let mut findings: Vec<Vec<&str>> = vec![];
    for line in said.lines().filter(|l| !l.is_empty()) {
        match findings.last_mut() {
            Some(last) if line.starts_with(' ') || goes_on(last) => last.push(line),
            _ => findings.push(vec![line]),
        }
    }
    // "DEVICE: 12 files, 3456/7890 clusters"
    let count = |l: &str| l.strip_prefix(device).is_some_and(|l| l.starts_with(": ") && l.ends_with(" clusters"));
    findings.retain(|f| !(count(f[0]) || stays(f) || HARMLESS.iter().any(|h| f[0].starts_with(h))));
    match (code, findings.concat()) {
        (0 | 1, wrong) if wrong.is_empty() => Ok(()),
        (code, wrong) if wrong.is_empty() => Err(format!("it ended with exit code {code}")),
        (_, wrong) => Err(wrong.into_iter().take(3).map(str::trim).collect::<Vec<_>>().join(" ")),
    }
}

/// That the file system mounted on a folder may be written to. `sound` alone makes one, and what writes to /boot asks for it.
pub struct Sound<'a> {
    disk: &'a dyn Disk,
    /// that folder
    dir: String,
    /// Only on FAT does the order of the names matter, and can two of them have one content.
    fat: bool,
    /// How many files `gap` has made. None has the name of an earlier one: the disk may still have that, and then a cut leaves both.
    filled: Cell<usize>,
}

/// Whether the file system mounted on DIR (/boot or /efi) of the system at ROOT may be written to; Err: why not. A fault counts when
/// it is there three times, a second apart: while another program writes, the check finds some that are none. A check that did not come
/// to its end is not made again: each one takes the whole `LIMIT`.
pub fn sound<'a>(disk: &'a dyn Disk, root: &str, dir: &str) -> Result<Sound<'a>, String> {
    let folder = at(root, dir);
    let away = || match super::in_fstab(root, dir) {
        Ok(true) => format!("{dir} isn't mounted"),
        Ok(false) => format!("there's no EFI partition at {dir}"),
        Err(why) => format!("nothing is mounted at {dir}, and {why}"),
    };
    let (device, fat) = disk.mounted(root, &folder).ok_or_else(away)?;
    let sound = Sound { disk, dir: folder, fat, filled: Cell::new(0) };
    if !fat {
        return Ok(sound);
    }
    let mut wrong = String::new();
    for n in 0..3 {
        if n > 0 {
            disk.wait(Duration::from_secs(1));
        }
        disk.settle(&sound.dir).map_err(|e| format!("can't write to {dir}: {e}"))?;
        let (code, said) = disk.check(&device);
        match judge(&device, code, &said) {
            Ok(()) => return Ok(sound),
            Err(_) if code == NO_END => return Err(not_ended(dir)),
            Err(why) if code > 1 => wrong = format!("couldn't run the file check of {dir} ({why})"),
            Err(why) => {
                wrong = format!("the file check of {dir} found a problem ({why}); to repair it, see `labyrinth-boot-keeper --help`")
            }
        }
    }
    Err(wrong)
}

/// What is said when the file check of DIR was ended.
pub fn not_ended(dir: &str) -> String {
    format!(
        "the file check of {dir}: {NOT_ENDED}. Start your computer from the Labyrinth USB stick: the boot loader repair in its rescue can \
         create a new file system"
    )
}

/// Whether something has the block DEVICE to itself, as a file system that is mounted has it, also one that is mounted elsewhere or
/// that a `umount -l` has taken out of sight. A file check that repairs may not run then, so what cannot be told counts as in use.
pub fn in_use(device: &str) -> bool {
    // (without O_CREAT it asks for that)
    fs::OpenOptions::new().read(true).custom_flags(libc::O_EXCL).open(device).is_err()
}

/// The file check of the FAT file system on DEVICE as a start makes it: it repairs what it can, and asks nothing. RUN runs it: its exit
/// code. Once it has repaired something it can find more. The exit code of the last one: 0 when it found nothing.
///
/// It is not ended after a time, since it may be writing then. Instead LOOK, the check that changes nothing (`check` with -n), goes
/// before each run: the two take the same way through the file system, and what the one that repairs has to write, it writes at its very
/// end. So where LOOK does not come to its end (it gives more than 1 then: `NO_END`, or that somebody has stopped it), that one is not
/// started, and LOOK's code is given.
pub fn repair(device: &str, look: &mut dyn FnMut() -> i32, run: &mut dyn FnMut(&[&str]) -> i32) -> i32 {
    let mut code = 0;
    for _ in 0..3 {
        let looked = look();
        if looked > 1 {
            return looked;
        }
        code = run(&["fsck.fat", "-a", device]);
        if code == 0 {
            break;
        }
    }
    code
}

/// The small file PATH of the system at ROOT with this content, and its folder when that is missing: on the partitions that
/// systemd-boot and its images are on as `Sound::put` does it, elsewhere as `write_synced`, with the mode and the owner that it has.
pub fn write(disk: &dyn Disk, root: &str, path: &str, data: &[u8]) -> Result<(), String> {
    let (folder, wrong) = (parent(path), |e: io::Error| format!("{path}: {e}"));
    let holds = |dir: &&str| path.starts_with(&format!("{}/", at(root, dir))) && disk.mounted(root, &at(root, dir)).is_some();
    let Some(dir) = ["/efi", super::BOOT].into_iter().find(holds) else {
        let had = std::fs::symlink_metadata(path).ok().filter(|m| m.is_file());
        let (mode, owner) = had.map_or((0o644, None), |m| (m.mode() & 0o7777, Some((m.uid(), m.gid()))));
        return sh::mkdir_p(folder)
            .and_then(|()| sh::replace_file(path, data, mode, owner))
            .and_then(|()| super::sync_renamed(path))
            .map_err(wrong);
    };
    let sound = sound(disk, root, dir)?;
    for name in sound.left(folder) {
        sound.remove(&name, &[]).map_err(wrong)?;
    }
    sound.settle().and_then(|()| sound.folder(folder)).map_err(wrong)?;
    sound.put(path, data)
}

/// A new file on the disk that waits for its place (`Sound::beside`): under the hidden name MADE, behind DEST.
#[derive(Debug)]
pub struct Beside {
    pub made: String,
    dest: String,
    /// there was no DEST: until `Sound::take` it is a file without content
    new: bool,
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or(".", |(dir, _)| dir)
}

/// The most files that `Sound::gap` makes.
const MOST: usize = 2048;

/// How long a file check may take. A sound file system takes less than a second, also one of 32 GiB in the smallest clusters, of which
/// the check reads half a GiB; a /boot of the usual size takes a few milliseconds, and a slow stick a second or two. But where a folder's
/// name is on the disk and its content is not, the check takes what stood there before for thousands of names, looks at each one again for
/// each one that it renames, and is busy for hours.
const LIMIT: Duration = Duration::from_secs(60);
/// More than this no check says that comes to its end.
const SAID: u64 = 16 << 20;
/// The exit code of a check that was ended, as `timeout` has it. fsck.fat has none above 16.
pub const NO_END: i32 = 124;
/// What is said of it.
pub const NOT_ENDED: &str = "it didn't finish within a minute";

/// `Disk::check`; HOW is -n, or -nl to have each file named before the check looks at it. It changes nothing, so it can be ended.
pub fn check(device: &str, how: &str) -> (i32, String) {
    within(LIMIT, SAID, Command::new("fsck.fat").args([how, device]).env("LC_ALL", "C"))
}

/// The exit code of C and what it said, first its output and then its errors; `NO_END` when it was ended, since it took longer than TIME
/// or said more than MOST bytes on one of the two; 128 when a signal ended it (Ctrl+C at a terminal). It gets no standard input: fsck.fat
/// changes a terminal that it has there, and puts it back only when it ends by itself.
fn within(time: Duration, most: u64, c: &mut Command) -> (i32, String) {
    let name = c.get_program().to_string_lossy().into_owned();
    let mut child = match c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
        Ok(child) => child,
        Err(e) => return (127, format!("{name}: {e}")),
    };
    let until = Instant::now() + time;
    let (tell, told) = mpsc::channel();
    let pipes: [Box<dyn Read + Send>; 2] = [Box::new(child.stdout.take().unwrap()), Box::new(child.stderr.take().unwrap())];
    for (n, pipe) in pipes.into_iter().enumerate() {
        let tell = tell.clone();
        std::thread::spawn(move || {
            let mut said = vec![];
            let _ = pipe.take(most + 1).read_to_end(&mut said);
            let _ = tell.send((n, said));
        });
    }
    let mut said = [vec![], vec![]];
    let mut whole = true;
    for _ in 0..2 {
        match told.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok((n, text)) if text.len() as u64 <= most => said[n] = text,
            _ => {
                whole = false;
                break;
            }
        }
    }
    if !whole {
        let _ = child.kill();
    }
    let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(128);
    (if whole { code } else { NO_END }, String::from_utf8_lossy(&said.concat()).into_owned())
}

/// Whether NAME is BEGIN, four digits and END.
fn numbered(name: &str, begin: &str, end: &str) -> bool {
    let n = name.to_ascii_uppercase();
    n.strip_prefix(begin).and_then(|n| n.strip_suffix(end)).is_some_and(|n| n.len() == 4 && n.bytes().all(|c| c.is_ascii_digit()))
}

/// Whether NAME is one that `Sound::gap` makes.
pub fn is_filler(name: &str) -> bool {
    numbered(name, "FILL", ".TMP")
}

/// The new file PATH without content.
fn empty(path: &str) -> io::Result<()> {
    fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path).map(drop)
}

impl Sound<'_> {
    /// (`sound` was asked about one file system, and says nothing about another one.)
    fn holds(&self, path: &str) -> io::Result<()> {
        match path.strip_prefix(&self.dir) {
            Some(rest) if rest.starts_with('/') => Ok(()),
            _ => Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{path} isn't in {}", self.dir))),
        }
    }

    /// Where in its folder the name of PATH begins; None when it is not there.
    fn place(&self, path: &str) -> io::Result<Option<u64>> {
        // (FAT does not tell the case of letters apart)
        Ok(self.disk.names(parent(path))?.into_iter().find(|(n, _)| n.eq_ignore_ascii_case(sh::base(path))).map(|(_, at)| at))
    }

    /// The new file or folder PATH, which MAKE makes, where its name gets to the disk whole or not at all: with all of its entries in
    /// one sector. And behind the name of the file FIRST, when that is given.
    fn name(&self, path: &str, first: Option<&str>, make: &dyn Fn(&str) -> io::Result<()>) -> io::Result<()> {
        self.holds(path)?;
        if !self.fat {
            return make(path);
        }
        let mut fill = vec![];
        let made = self.gap(path, first, &mut fill).and_then(|gap| {
            make(path)?;
            if self.place(path)? != Some(gap) {
                let _ = fs::remove_file(path).or_else(|_| fs::remove_dir(path));
                return Err(io::Error::other(format!("another program is also writing to {}", parent(path))));
            }
            Ok(())
        });
        for name in fill {
            let _ = fs::remove_file(name);
        }
        made
    }

    /// Makes the first gap in the folder of PATH that is long enough for it one that `name` can use; where that begins. A new name goes
    /// into the first one. So files without content, whose names take one entry each, fill everything (they are added to FILL),
    /// until enough of them stand in a row where PATH may stand; these go again.
    fn gap(&self, path: &str, first: Option<&str>, fill: &mut Vec<String>) -> io::Result<u64> {
        let (dir, need) = (parent(path), sh::base(path).encode_utf16().count().div_ceil(13) + 1);
        let behind = first.map_or(Ok(None), |f| self.place(f))?;
        let (mut length, mut row) = (self.disk.length(dir)?, vec![]);
        for _ in 0..MOST {
            let name = format!("{dir}/FILL{:04}.TMP", self.filled.replace(self.filled.get() + 1) % 10000);
            match empty(&name) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                done => done?,
            }
            let at = self.place(&name)?.unwrap_or_default();
            row.push(at);
            fill.push(name);
            // before a name is there that counts, the new part of a folder that has got longer is on the disk, and a sector that is
            // full now, in which the folder ended there
            let now = self.disk.length(dir)?;
            if now != std::mem::replace(&mut length, now) || (at + ENTRY).is_multiple_of(SECTOR) {
                self.settle()?;
            }
            let Some(last) = row.len().checked_sub(need).map(|n| &row[n..]) else { continue };
            let (begin, end) = (last[0], last[need - 1]);
            if begin + (need as u64 - 1) * ENTRY == end && begin / SECTOR == end / SECTOR && behind.is_none_or(|b| b < begin) {
                for name in fill.drain(fill.len() - need..) {
                    fs::remove_file(name)?;
                }
                return Ok(begin);
            }
        }
        Err(io::Error::other(format!("found no place for {path} in {MOST} tries")))
    }

    /// The new file for DEST, with what WRITE writes, made beside it and on the disk. DEST stays as it is, or is without content when
    /// there was none.
    pub fn beside(&self, dest: &str, write: &dyn Fn(&mut fs::File) -> Result<(), String>) -> Result<Beside, String> {
        let wrong = |e: io::Error| format!("{dest}: {e}");
        self.holds(dest).and_then(|()| self.clear(dest)).map_err(wrong)?;
        // (an exchange takes two names)
        let new = !sh::exists(dest);
        if new {
            self.name(dest, None, &empty).map_err(wrong)?;
        }
        let file = Beside { made: hidden(dest), dest: dest.into(), new };
        let made = (|| {
            self.name(&file.made, Some(dest), &empty).map_err(wrong)?;
            write(&mut fs::OpenOptions::new().write(true).open(&file.made).map_err(wrong)?)?;
            self.disk.flushed(&file.made).map_err(wrong)
        })();
        if made.is_err() {
            self.leave(std::slice::from_ref(&file));
        }
        made.map(|()| file)
    }

    /// FILES are not wanted any more: they go, and what they stand beside stays.
    pub fn leave(&self, files: &[Beside]) {
        for f in files {
            let _ = self.remove(&f.made, &[]);
            // (another program can have written one there since)
            if f.new && !sh::non_empty(&f.dest) {
                let _ = self.remove(&f.dest, &[]);
            }
        }
        let _ = self.settle();
    }

    /// Each of FILES gets to its place, and the old one goes. A power cut leaves each place with its whole old or whole new file. Err:
    /// why not, and whether each has its old one again.
    pub fn take(&self, files: &[Beside]) -> Result<(), (String, bool)> {
        let mut done = 0;
        let taken = (|| {
            for f in files {
                let wrong = |e: io::Error| format!("{}: {e}", f.dest);
                let places = (self.place(&f.made).map_err(wrong)?, self.place(&f.dest).map_err(wrong)?);
                if self.fat && !matches!(places, (Some(made), Some(dest)) if made > dest) {
                    return Err(format!("{}: another program is also writing to {}", f.dest, parent(&f.dest)));
                }
            }
            let settled = || self.settle().map_err(|e| format!("can't write to {}: {e}", self.dir));
            settled()?;
            for f in files {
                self.disk.exchange(&f.made, &f.dest).map_err(|e| format!("{}: {e}", f.dest))?;
                done += 1;
            }
            settled()
        })();
        let Err(mut why) = taken else {
            // (an old one that cannot be deleted only takes room, until the next one is made)
            for f in files {
                let _ = self.remove(&f.made, &[]);
            }
            let _ = self.settle();
            return Ok(());
        };
        let mut back = true;
        for f in files[..done].iter().rev() {
            if let Err(e) = self.disk.exchange(&f.made, &f.dest) {
                why += &format!("; and couldn't put back the old {}: {e}", f.dest);
                back = false;
            }
        }
        // nothing is deleted while the disk may still have an exchange that was taken back
        if back {
            match if done > 0 { self.settle() } else { Ok(()) } {
                Ok(()) => self.leave(files),
                Err(e) => {
                    why += &format!(
                        "; and the disk might have some of the new files ({e}): if your computer doesn't start, use labyrinth-rescue on \
                         the USB stick to make the right ones"
                    )
                }
            }
        }
        Err((why, back))
    }

    /// The folder PATH, and those on the way to it. Each is on the disk before anything goes into it: the disk may get the name of a
    /// folder before the folder, and only the second restart repairs that.
    pub fn folder(&self, path: &str) -> io::Result<()> {
        if sh::is_dir(path) {
            return Ok(());
        }
        self.holds(path)?;
        let dir = parent(path);
        self.folder(dir)?;
        let last = self.disk.names(dir)?.pop().map(|(name, _)| format!("{dir}/{name}"));
        self.name(path, last.as_deref(), &|p| fs::create_dir(p))?;
        self.settle()
    }

    /// Deletes the file PATH, unless its content is also that of one of the files MAIN, or of the one that it is the hidden file of:
    /// false then.
    pub fn remove(&self, path: &str, main: &[String]) -> io::Result<bool> {
        self.holds(path)?;
        if self.fat {
            let begins = self.disk.begins(path)?;
            let beside = staged_for(sh::base(path)).map(|name| format!("{}/{name}", parent(path)));
            let shares = |m: &String| m != path && self.disk.begins(m).is_ok_and(|b| b == begins);
            if begins != 0 && main.iter().chain(&beside).any(shares) {
                return Ok(false);
            }
        }
        fs::remove_file(path).map(|()| true)
    }

    /// Deletes the folder DIR with all that is in it, as `remove` does; false when something of it stays. What was in it is gone from
    /// the disk before the folder goes, and nothing else waits for the disk with that.
    pub fn remove_all(&self, dir: &str, main: &[String]) -> io::Result<bool> {
        self.holds(dir)?;
        let mut gone = true;
        for e in fs::read_dir(dir)? {
            let e = e?;
            let path = e.path().to_string_lossy().into_owned();
            gone &= if e.file_type()?.is_dir() { self.remove_all(&path, main)? } else { self.remove(&path, main)? };
        }
        if gone {
            self.settle()?;
            // (a name that leads to a free cluster takes the file check up to three starts)
            self.names_first(&[dir.into()], &|| fs::remove_dir(dir))?;
        }
        Ok(gone)
    }

    /// Deletes the files PATHS, which a start finds by their names alone: after a power cut each one is whole or gone, and none is cut
    /// short.
    pub fn retire(&self, paths: &[String]) -> io::Result<()> {
        // (one that cannot be deleted does not keep the others, and another program can have deleted one)
        let gone = |path: &String| match self.remove(path, &[]) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
        self.names_first(paths, &|| paths.iter().map(gone).fold(Ok(()), io::Result::and))
    }

    /// Deletes PATHS with DELETE. What is open keeps its clusters, so the names are gone from the disk before those are free.
    fn names_first(&self, paths: &[String], delete: &dyn Fn() -> io::Result<()>) -> io::Result<()> {
        let open: Vec<_> = paths.iter().filter_map(|path| fs::File::open(path).ok()).collect();
        let done = delete();
        self.settle()?;
        drop(open);
        self.settle()?;
        done
    }

    /// All that was written and deleted so far, on the disk.
    pub fn settle(&self) -> io::Result<()> {
        self.disk.settle(&self.dir)
    }

    /// Deletes the hidden files of DEST: a run that was cut short left them.
    fn clear(&self, dest: &str) -> io::Result<()> {
        let dir = parent(dest);
        for (name, _) in self.disk.names(dir)? {
            if staged_for(&name).is_some_and(|n| n.eq_ignore_ascii_case(sh::base(dest))) {
                self.remove(&format!("{dir}/{name}"), &[])?;
            }
        }
        Ok(())
    }

    /// The file DEST anew, with what WRITE writes. DEST is the old file or the whole new one, whenever the power goes; one that was
    /// not there yet is without content until then.
    pub fn make(&self, dest: &str, write: &dyn Fn(&mut fs::File) -> Result<(), String>) -> Result<(), String> {
        self.take(&[self.beside(dest, write)?]).map_err(|(why, _)| why)
    }

    /// The small file DEST with this content, as `make` does it.
    pub fn put(&self, dest: &str, data: &[u8]) -> Result<(), String> {
        self.make(dest, &|f| f.write_all(data).map_err(|e| format!("{dest}: {e}")))
    }

    /// The files of `gap` that a run left in the folder DIR which was cut short.
    pub fn left(&self, dir: &str) -> Vec<String> {
        let names = self.disk.names(dir).unwrap_or_default().into_iter().filter(|(n, _)| is_filler(n));
        names.map(|(n, _)| format!("{dir}/{n}")).filter(|p| !sh::non_empty(p)).collect()
    }
}

/// The files in the top folder of the /boot of the system at ROOT in which the file check of a start has put what no file had any
/// more, each with its size: pieces of those that were written when the power went. Nobody takes them away, and one can be as large
/// as an image.
pub fn pieces(root: &str) -> Vec<(String, u64)> {
    let all = fs::read_dir(at(root, super::BOOT)).into_iter().flatten().flatten().filter_map(|e| {
        let (name, m) = (e.file_name().to_string_lossy().into_owned(), e.metadata().ok()?);
        (m.is_file() && numbered(&name, "FSCK", ".REC")).then_some((name, m.len()))
    });
    let mut all: Vec<_> = all.collect();
    all.sort();
    all
}

/// The file PATH on the disk, and read from there: Err when these are not the bytes that were written.
pub fn flushed(path: &str) -> io::Result<()> {
    gives_back(path, &|| Ok(Box::new(fs::File::open(path)?)))
}

/// `flushed`; AGAIN opens the file once it is no longer in memory.
fn gives_back(path: &str, again: &dyn Fn() -> io::Result<Box<dyn Read>>) -> io::Result<()> {
    // (against a disk that errs and not against a person: any sum does)
    let sum = |f: &mut dyn Read| -> io::Result<u64> {
        let (mut sum, mut b) = (std::collections::hash_map::DefaultHasher::new(), vec![0; 1 << 20]);
        loop {
            match f.read(&mut b)? {
                0 => return Ok(sum.finish()),
                n => sum.write(&b[..n]),
            }
        }
    };
    let mut f = fs::File::open(path)?;
    let written = sum(&mut f)?;
    f.sync_all()?;
    unsafe { libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    if sum(&mut *again()?)? != written {
        return Err(io::Error::other("the disk doesn't return what was written to it"));
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::io::{Seek, SeekFrom};

    /// A FAT file system in the folder of a test. A new name goes into the first gap that is long enough, as the kernel does it.
    pub struct Fat {
        /// the entries of each folder, each with the name that it belongs to; "" is a free one
        entries: RefCell<HashMap<String, Vec<String>>>,
        /// the names that did not get into one sector
        pub torn: RefCell<Vec<String>>,
        /// the entries of each folder as the disk has them; None is one that was never used, and the folder ends there
        disk: RefCell<HashMap<String, Vec<Option<String>>>>,
        /// the names that got to the disk behind the end that their folder had there
        pub unseen: RefCell<Vec<String>>,
        /// the names that came into being while the disk still had the same one in another place of the folder
        pub twice: RefCell<Vec<String>>,
        /// where files begin, when it is not where they do on the real disk
        begin: RefCell<HashMap<String, u32>>,
        /// what the next checks find, a line for each; nothing is wrong once they are used up
        pub finds: RefCell<Vec<&'static str>>,
        /// no check comes to its end
        pub no_end: Cell<bool>,
        /// what was asked, in order
        pub asked: RefCell<Vec<String>>,
        /// what fails from now on: the first letters of what is asked
        pub fails: Cell<&'static str>,
        /// how many of these go well first, and whether only the next one fails
        pub spared: Cell<usize>,
        pub once: Cell<bool>,
        /// it is mounted, and it is FAT
        pub mounted: Option<bool>,
        /// the end of the folder that cannot be read
        pub unread: Option<&'static str>,
        /// the end of the folder's name on which nothing is mounted
        pub away: Option<&'static str>,
        /// looks at the files each time that all of them are on the disk
        pub watch: RefCell<Box<dyn Fn()>>,
        /// looks at them before each thing that is asked, as if all that was written so far were on the disk
        pub each: RefCell<Box<dyn Fn()>>,
    }

    impl Default for Fat {
        fn default() -> Fat {
            Fat::new()
        }
    }

    impl Fat {
        pub(crate) fn new() -> Fat {
            Fat {
                entries: Default::default(),
                torn: Default::default(),
                disk: Default::default(),
                unseen: Default::default(),
                twice: Default::default(),
                begin: Default::default(),
                finds: Default::default(),
                no_end: Cell::new(false),
                asked: Default::default(),
                fails: Cell::new("-"),
                spared: Cell::new(0),
                once: Cell::new(false),
                mounted: Some(true),
                unread: None,
                away: None,
                watch: RefCell::new(Box::new(|| ())),
                each: RefCell::new(Box::new(|| ())),
            }
        }

        fn ask(&self, what: String) -> io::Result<()> {
            (self.each.borrow())();
            let fails = what.starts_with(self.fails.get()) && self.spared.replace(self.spared.get().saturating_sub(1)) == 0;
            if fails && self.once.get() {
                self.fails.set("-");
            }
            self.asked.borrow_mut().push(what);
            if fails {
                Err(io::Error::from_raw_os_error(libc::EIO))
            } else {
                Ok(())
            }
        }

        /// The files NAMES made in DIR, one after the other, each with its name as its content.
        pub fn makes(&self, dir: &str, names: &[&str]) {
            for n in names {
                fs::write(format!("{dir}/{n}"), n).unwrap();
                self.names(dir).unwrap();
            }
        }

        /// The disk has the folders DIRS as they are now.
        pub fn has(&self, dirs: &[String]) {
            for dir in dirs {
                self.names(dir).unwrap();
            }
            self.settle("").unwrap();
        }

        /// The file A has the content of B from now on, as a power cut leaves them.
        pub fn shares(&self, a: &str, b: &str) {
            let begins = self.begins(b).unwrap();
            self.begin.borrow_mut().insert(a.into(), begins);
        }

        /// What was asked since the last time.
        pub fn said(&self) -> String {
            self.asked.take().join(", ")
        }
    }

    impl Disk for Fat {
        fn mounted(&self, _: &str, dir: &str) -> Option<(String, bool)> {
            self.mounted.filter(|_| self.away.is_none_or(|end| !dir.ends_with(end))).map(|fat| ("/dev/block/8:1".into(), fat))
        }
        fn check(&self, device: &str) -> (i32, String) {
            if self.ask("check".into()).is_err() {
                return (127, "fsck.fat: it is not there".into());
            }
            if self.no_end.get() {
                return (NO_END, MOUNTED.into());
            }
            let mut finds = self.finds.borrow_mut();
            let line = if finds.is_empty() { String::new() } else { format!("{}\n", finds.remove(0)) };
            (1, format!("{MOUNTED}{line}{device}: 12 files, 3456/7890 clusters\n"))
        }
        fn names(&self, dir: &str) -> io::Result<Vec<(String, u64)>> {
            if self.unread.is_some_and(|end| dir.ends_with(end)) {
                return Err(io::Error::from_raw_os_error(libc::EIO));
            }
            let there = there(dir)?;
            let mut folders = self.entries.borrow_mut();
            let entries = folders.entry(dir.into()).or_default();
            for e in entries.iter_mut().filter(|e| !there.contains(e)) {
                e.clear();
            }
            for name in there.iter().filter(|n| !n.is_empty()) {
                if !entries.contains(name) {
                    let need = takes(name);
                    let gap = (0..).find(|&at| (at..at + need).all(|n| entries.get(n).is_none_or(|e| e.is_empty()))).unwrap();
                    entries.resize(entries.len().max(gap + need), String::new());
                    entries[gap..gap + need].fill(name.clone());
                    let there = |(n, e): (usize, &Option<String>)| e.as_ref() == Some(name) && !(gap..gap + need).contains(&n);
                    if self.disk.borrow().get(dir).is_some_and(|d| d.iter().enumerate().any(there)) {
                        self.twice.borrow_mut().push(name.clone());
                    }
                    if gap / 16 != (gap + need - 1) / 16 {
                        self.torn.borrow_mut().push(name.clone());
                    }
                }
            }
            let begins = |n: &String| entries.iter().position(|e| e == n).unwrap() as u64 * ENTRY;
            let mut names: Vec<(String, u64)> = there.iter().map(|n| (n.clone(), begins(n))).collect();
            names.sort_by_key(|n| n.1);
            Ok(names)
        }
        fn length(&self, dir: &str) -> io::Result<u64> {
            self.names(dir)?;
            Ok((self.entries.borrow()[dir].len().max(1) as u64 * ENTRY).next_multiple_of(4096))
        }
        fn begins(&self, path: &str) -> io::Result<u32> {
            let m = fs::metadata(path)?;
            Ok(self.begin.borrow().get(path).copied().unwrap_or(if m.len() == 0 { 0 } else { m.ino() as u32 }))
        }
        fn exchange(&self, a: &str, b: &str) -> io::Result<()> {
            self.ask(format!("exchange {}", sh::base(b)))?;
            let names = self.names(parent(b))?;
            let at = |path: &str| names.iter().position(|n| n.0 == sh::base(path));
            assert!(self.mounted == Some(false) || at(b).is_some() && at(a) > at(b), "{a} does not stand behind {b}: {names:?}");
            sh::rename_exchange(a, b)
        }
        fn settle(&self, _: &str) -> io::Result<()> {
            self.ask("settle".into())?;
            let folders: Vec<String> = self.entries.borrow().keys().cloned().collect();
            for dir in folders.iter().filter(|dir| self.names(dir).is_ok()) {
                self.disk.borrow_mut().insert(dir.clone(), self.entries.borrow()[dir].iter().cloned().map(Some).collect());
            }
            self.watch.borrow()();
            Ok(())
        }
        fn flushed(&self, path: &str) -> io::Result<()> {
            self.ask("read back".into())?;
            // of its folder, the kernel writes the sector with its name and no other one
            let (dir, name) = (parent(path), sh::base(path));
            let at = self.names(dir)?.into_iter().find(|n| n.0 == name).unwrap().1;
            let (entries, mut disk) = (self.entries.borrow()[dir].clone(), self.disk.borrow_mut());
            let there = disk.entry(dir.into()).or_default();
            let sector = (at / SECTOR * 16) as usize;
            there.resize(there.len().max(sector + 16), None);
            for (n, e) in there.iter_mut().enumerate().skip(sector).take(16) {
                *e = entries.get(n).cloned();
            }
            let end = there.iter().position(Option::is_none).unwrap_or(there.len());
            let unseen = there[end..].iter().flatten().filter(|n| !n.is_empty()).cloned();
            self.unseen.borrow_mut().extend(unseen);
            flushed(path)
        }
        fn flush(&self, dir: &str) -> io::Result<()> {
            self.ask(format!("flush {}", sh::base(dir)))?;
            self.watch.borrow()();
            sync_fs(dir)
        }
        fn wait(&self, time: Duration) {
            let _ = self.ask(format!("wait {}", time.as_secs()));
        }
    }

    /// What the check says about every FAT file system that is mounted for writing.
    const MOUNTED: &str = "fsck.fat 4.2 (2021-01-31)\nThere are differences between boot sector and its backup.\n\
        This is mostly harmless. Differences: (offset:original/backup)\n  65:01/00\n  Not automatically fixing this.\n\
        Dirty bit is set. Fs was not properly unmounted and some data may be corrupt.\n Automatically removing dirty bit.\n\n\
        Leaving filesystem unchanged.\n";

    /// How many entries a name takes.
    fn takes(name: &str) -> usize {
        let (base, end) = name.split_once('.').unwrap_or((name, ""));
        let short = |s: &str, most| s.len() <= most && s.bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
        if !base.is_empty() && short(base, 8) && short(end, 3) {
            1
        } else {
            name.len().div_ceil(13) + 1
        }
    }

    /// The names in DIR.
    fn there(dir: &str) -> io::Result<Vec<String>> {
        let mut names: Vec<String> =
            fs::read_dir(dir)?.map(|e| Ok(e?.file_name().to_string_lossy().into_owned())).collect::<io::Result<_>>()?;
        names.sort();
        Ok(names)
    }

    /// A folder with a FAT file system in it that is sound.
    fn boot(d: &TempDir) -> String {
        d.p("").trim_end_matches('/').to_string()
    }

    fn read(p: &str) -> String {
        fs::read_to_string(p).unwrap_or_else(|e| panic!("{p}: {e}"))
    }

    #[test]
    fn only_a_sound_file_system_is_written_to() {
        let d = "/dev/block/8:1";
        let count = format!("{d}: 12 files, 3456/7890 clusters\n");
        assert_eq!(judge(d, 0, &format!("fsck.fat 4.2 (2021-01-31)\n{count}")), Ok(()));
        assert_eq!(judge(d, 1, &format!("{MOUNTED}{count}")), Ok(()));
        for (wrong, why) in [
            ("/a.efi\n  Contains a free cluster (2345). Assuming EOF.", "/a.efi Contains a free cluster (2345). Assuming EOF."),
            ("/a  and\n/b\n  share clusters.\n  Truncating second to 0 bytes.", "/a  and /b share clusters."),
            ("FATs differ but appear to be intact.\n  Using first FAT.", "FATs differ but appear to be intact. Using first FAT."),
            ("Reclaimed 12 unused clusters (49152 bytes).", "Reclaimed 12 unused clusters (49152 bytes)."),
            ("/dev/block/8:16: 12 files, 3456/7890 clusters", "/dev/block/8:16: 12 files, 3456/7890 clusters"),
            ("a line of a newer version", "a line of a newer version"),
            ("Unfinished long file name \"a\".\n  Not auto-correcting this.\n/b\n  Bad", "/b Bad"),
        ] {
            assert_eq!(judge(d, 1, &format!("{MOUNTED}{wrong}\n{count}")), Err(why.into()));
        }
        // about no file's content, or nothing that a start repairs
        for harmless in [
            "Free cluster summary wrong (1 vs. really 2)\n  Auto-correcting.",
            "Volume label 'A' stored in root directory and label 'B' stored in boot sector and different.\n  Auto-copying volume label.",
            "This is mostly harmless. Differences: (offset:original/backup)\n  0:eb/00, 1:58/00\n  , 8:66/00\n  Not automatically fixing this.",
            "/snapshots\n  Has a large number of bad entries. (27/73)\n  Not dropping it in auto-mode.",
            "There is no backup boot sector.\nAnd there is no space for creating one!",
            // names with a line break in them
            "Unfinished long file name \"a\nb\".\n  (Start may have been overwritten by c\nd)\n  Not auto-correcting this.",
            "Long filename fragment \"a\nb\" found outside a LFN sequence.\n  (Maybe the start bit is missing on the last fragment)\n  \
             Not auto-correcting this.",
            "A new long file name starts within an old one.\n  It could be that the LFN start bit is wrong here\n  if \"a\nb\" seems to \
             match \"c\".\n  Not auto-correcting this.",
            "Unexpected long filename sequence number (2 vs. expected 1).\n  It could be that just the number is wrong\n  if \"a\nb\" \
             seems to match \"c\".\n  Not auto-correcting this.",
            "Checksum in long filename part wrong (0a vs. expected 0b).\n  It could be that just the checksum is wrong\n  if \"a\nb\" \
             seems to match \"c\".\n  Not auto-correcting this.",
            "Wrong checksum for long file name \"a\nb\".\n  (Short name c may have changed without updating the long name)\n  Not \
             auto-correcting this.",
        ] {
            assert_eq!(judge(d, 1, &format!("{MOUNTED}{harmless}\n{count}")), Ok(()), "{harmless}");
        }
        // it could not do its work, or is not there
        for (code, said) in [(2, ""), (8, MOUNTED), (127, "fsck.fat: No such file or directory"), (128, "")] {
            assert!(judge(d, code, said).is_err(), "{code}");
        }

        let finds = |lines: &[&'static str]| {
            let f = Fat::new();
            f.finds.replace(lines.to_vec());
            (sound(&f, "", "/boot").err(), f.said())
        };
        assert_eq!(finds(&[]), (None, "settle, check".into()));
        // another program was writing, and is done
        assert_eq!(
            finds(&["Reclaimed 12 unused clusters"; 2]),
            (None, "settle, check, wait 1, settle, check, wait 1, settle, check".into())
        );
        let why =
            "the file check of /boot found a problem (Reclaimed 12 unused clusters); to repair it, see `labyrinth-boot-keeper --help`";
        assert_eq!(finds(&["Reclaimed 12 unused clusters"; 3]).0.as_deref(), Some(why));
        // what cannot be checked, or put on the disk, is not written to either
        for (fails, why) in
            [("check", "couldn't run the file check of /boot (fsck.fat: it is not there)"), ("settle", "can't write to /boot: ")]
        {
            let f = Fat::new();
            f.fails.set(fails);
            assert!(sound(&f, "", "/boot").err().unwrap().starts_with(why), "{fails}");
        }
        // a folder of the root is not /boot, and a file system of another kind (a container's) needs none of this
        let d = TempDir::new();
        let (root, away) = (d.p("root"), Fat { mounted: None, ..Fat::new() });
        fs::create_dir_all(d.p("root/etc")).unwrap();
        let why = |dir| sound(&away, &root, dir).err().unwrap();
        assert_eq!(why("/boot"), "there's no EFI partition at /boot");
        fs::write(d.p("root/etc/fstab"), "#UUID=1 /efi vfat\nUUID=2\t/boot/ vfat umask=0077 0 2\n").unwrap();
        assert_eq!((why("/boot").as_str(), why("/efi").as_str()), ("/boot isn't mounted", "there's no EFI partition at /efi"));
        fs::remove_file(d.p("root/etc/fstab")).unwrap();
        fs::create_dir(d.p("root/etc/fstab")).unwrap();
        let said = why("/boot");
        assert!(said.starts_with("nothing is mounted at /boot, and ") && said.contains("/etc/fstab can't be read ("), "{said}");
        let other = Fat { mounted: Some(false), ..Fat::new() };
        assert!(sound(&other, "", "/boot").is_ok() && other.asked.borrow().is_empty());
    }

    #[test]
    fn the_file_check_that_is_installed_speaks_as_expected() {
        let d = TempDir::new();
        let img = d.p("fat");
        let made = Command::new("mkfs.fat").args(["-F", "32", "-s", "1", "-n", "BOOT", "-C", &img, "40000"]).output().unwrap();
        assert!(made.status.success(), "{made:?}");
        let mut f = fs::OpenOptions::new().read(true).write(true).open(&img).unwrap();
        let mut says = |at: u64, bytes: &[u8]| {
            f.seek(SeekFrom::Start(at)).and_then(|_| f.write_all(bytes)).unwrap();
            let (code, said) = Real.check(&img);
            (code, judge(&img, code, &said))
        };
        // as it is made, mounted for writing (the dirty bit), and with another label in one of its places
        assert_eq!(says(0, &[]), (0, Ok(())));
        assert_eq!(says(65, &[1]), (1, Ok(())));
        assert_eq!(says(71, b"NO NAME    "), (1, Ok(())));
        // a cluster that no file has, in the first of its two tables
        let (code, why) = says(32 * 512 + 5 * 4, &[0xff, 0xff, 0xff, 0x0f]);
        assert_eq!(
            (code, why.unwrap_err().as_str()),
            (1, "FATs differ but appear to be intact. Using first FAT. Reclaimed 1 unused cluster (512 bytes).")
        );
        assert_ne!(Real.check(&d.p("none")).0, 0);
    }

    #[test]
    fn what_is_mounted_on_a_folder() {
        // (every computer has /proc; no test can mount a FAT)
        let (device, fat) = Real.mounted("", "/proc").unwrap();
        assert!(device.starts_with("/dev/block/0:") && !fat, "{device}");
        assert_eq!(Real.mounted("", "/"), None);
        let d = TempDir::new();
        fs::create_dir(d.p("boot")).unwrap();
        assert_eq!(Real.mounted(&d.p(""), &d.p("boot")), None, "a folder of the system at ROOT, wherever that is mounted itself");
        assert_eq!(Real.mounted(&d.p(""), &d.p("none")), None);
    }

    #[test]
    fn what_cannot_be_told_counts_as_mounted() {
        let d = TempDir::new();
        assert!(in_use(&d.p("none")) && in_use(""));
        fs::write(d.p("image"), "").unwrap();
        assert!(!in_use(&d.p("image")));
        // (a container may have no disk of its own)
        let mounts = fs::read_to_string("/proc/self/mountinfo").unwrap();
        let disks = mounts.lines().filter_map(|l| l.split(' ').nth(2)).filter(|n| !n.starts_with("0:")).map(|n| format!("/dev/block/{n}"));
        for disk in disks.filter(|disk| sh::is_block(disk)) {
            assert!(in_use(&disk), "{disk}");
        }
    }

    #[test]
    fn nothing_is_written_outside_of_the_file_system_that_was_checked() {
        let (d, f) = (TempDir::new(), Fat::new());
        for p in ["boot", "boot-other"] {
            fs::create_dir(d.p(p)).unwrap();
            fs::write(d.p(&format!("{p}/a")), "old").unwrap();
        }
        let s = sound(&f, &d.p(""), "/boot").unwrap();
        for out in [d.p("boot-other/a"), d.p("a"), d.p("boot")] {
            assert!(s.put(&out, b"new").is_err() && s.remove(&out, &[]).is_err(), "{out}");
        }
        fs::create_dir(d.p("boot-empty")).unwrap();
        assert!(s.folder(&d.p("boot-other/new")).is_err() && s.remove_all(&d.p("boot-empty"), &[]).is_err());
        assert_eq!(
            (read(&d.p("boot-other/a")), there(&d.p("")).unwrap().len(), there(&d.p("boot-other")).unwrap()),
            ("old".into(), 3, vec!["a".into()])
        );
    }

    #[test]
    fn a_name_gets_to_the_disk_whole_or_not_at_all() {
        // whatever is in the folder: the names of files and gaps of every length, before and behind the end of a sector
        for (n, first) in (0..40).flat_map(|n| [(n, false), (n, true)]) {
            let (d, f) = (TempDir::new(), Fat::new());
            let dir = boot(&d);
            let old: Vec<String> = (0..n).map(|i| format!("A{i}")).collect();
            f.makes(&dir, &old.iter().map(String::as_str).collect::<Vec<_>>());
            if first {
                f.makes(&dir, &["the-one-that-comes-first.conf"]);
            }
            f.makes(&dir, &["the-last-one-of-them-all.conf"]);
            // gaps of one entry, of two, of three ... in front
            let gone = old.iter().enumerate().filter(|(i, _)| ![0, 2, 5, 9, 14, 20, 27, 35].contains(i));
            gone.for_each(|(_, name)| fs::remove_file(d.p(name)).unwrap());
            let before = f.names(&dir).unwrap();
            f.torn.take();
            let s = sound(&f, &dir, "").unwrap();
            let (new, dest) = (d.p(".the-one-that-comes-first.conf.12345678"), d.p("the-one-that-comes-first.conf"));
            s.name(&new, first.then_some(&dest), &empty).unwrap();
            assert_eq!(f.torn.take(), Vec::<String>::new(), "{n}");
            assert!(!first || s.place(&new).unwrap() > s.place(&dest).unwrap(), "{n}");
            fs::remove_file(&new).unwrap();
            assert_eq!(f.names(&dir).unwrap(), before, "{n}: what filled the gaps is gone, and nothing else");
        }
    }

    #[test]
    fn a_folder_that_gets_longer_is_on_the_disk_before_its_new_names() {
        let (d, f) = (TempDir::new(), Fat::new());
        let (dir, main) = (boot(&d), d.p("a-name-of-four-entries-for-the-test.efi"));
        f.makes(&dir, &(0..127).map(|i| format!("A{i}")).collect::<Vec<_>>().iter().map(String::as_str).collect::<Vec<_>>());
        let s = sound(&f, &dir, "").unwrap();
        assert_eq!(f.length(&dir).unwrap(), 4096);
        // what was asked when the name came into being
        f.said();
        s.name(&main, None, &|p| {
            assert_eq!((f.said().as_str(), f.length(&dir).unwrap()), ("settle, settle", 8192));
            empty(p)
        })
        .unwrap();
        assert_eq!((s.place(&main).unwrap(), f.said().as_str()), (Some(4096), ""));
        // the disk does not take it: no name either
        f.makes(&dir, &(0..125).map(|i| format!("B{i}")).collect::<Vec<_>>().iter().map(String::as_str).collect::<Vec<_>>());
        f.fails.set("settle");
        assert!(s.name(&d.p(".hidden.12345678"), None, &empty).is_err());
        assert_eq!(there(&dir).unwrap().len(), 127 + 1 + 125);
    }

    #[test]
    fn a_name_that_did_not_get_its_place_is_none() {
        let (d, f) = (TempDir::new(), Fat::new());
        let (dir, new) = (boot(&d), d.p("new.efi"));
        f.makes(&dir, &["A", "a-long-name-with-a-gap-in-front", "B"]);
        let s = sound(&f, &dir, "").unwrap();
        // another program deletes a file in front in that very moment
        let other = |p: &str| {
            fs::remove_file(d.p("a-long-name-with-a-gap-in-front")).unwrap();
            empty(p)
        };
        let why = s.name(&new, None, &other).unwrap_err().to_string();
        assert!(why.starts_with("another program is also writing to "), "{why}");
        assert_eq!(there(&dir).unwrap(), ["A", "B"]);
        // files that are there under the names of those that fill the gaps are left alone
        for p in ["FILL0000.TMP", "FILL0002.TMP"] {
            fs::write(d.p(p), "").unwrap();
        }
        sound(&f, &dir, "").unwrap().name(&new, None, &empty).unwrap();
        assert_eq!(there(&dir).unwrap(), ["A", "B", "FILL0000.TMP", "FILL0002.TMP", "new.efi"]);
        // and there is an end to it
        let full = d.p("full");
        fs::create_dir(&full).unwrap();
        struct Never(Fat);
        impl Disk for Never {
            fn mounted(&self, root: &str, dir: &str) -> Option<(String, bool)> {
                self.0.mounted(root, dir)
            }
            fn check(&self, device: &str) -> (i32, String) {
                self.0.check(device)
            }
            fn names(&self, dir: &str) -> io::Result<Vec<(String, u64)>> {
                Ok(there(dir)?.into_iter().map(|n| (n, 0)).collect())
            }
            fn length(&self, _: &str) -> io::Result<u64> {
                Ok(4096)
            }
            fn begins(&self, path: &str) -> io::Result<u32> {
                self.0.begins(path)
            }
            fn exchange(&self, a: &str, b: &str) -> io::Result<()> {
                self.0.exchange(a, b)
            }
            fn settle(&self, dir: &str) -> io::Result<()> {
                self.0.settle(dir)
            }
            fn wait(&self, time: Duration) {
                self.0.wait(time)
            }
        }
        let f = Never(Fat::new());
        let s = sound(&f, &full, "").unwrap();
        let why = s.name(&format!("{full}/new.efi"), None, &empty).unwrap_err().to_string();
        assert!(why.starts_with("found no place for ") && there(&full).unwrap().is_empty(), "{why}");
        // a file system of another kind tells no places, and needs none
        let f = Never(Fat { mounted: Some(false), ..Fat::new() });
        sound(&f, &full, "").unwrap().name(&format!("{full}/new.efi"), None, &empty).unwrap();
        assert_eq!(there(&full).unwrap(), ["new.efi"]);
    }

    #[test]
    fn a_folder_is_on_the_disk_before_anything_goes_into_it() {
        let (d, f) = (TempDir::new(), Fat::new());
        let dir = boot(&d);
        let s = sound(&f, &dir, "").unwrap();
        f.said();
        s.folder(&d.p("rollback/12")).unwrap();
        assert_eq!((f.said().as_str(), sh::is_dir(&d.p("rollback/12"))), ("settle, settle", true));
        s.folder(&d.p("rollback/12")).unwrap();
        assert_eq!(f.said(), "", "it is there");
        // the file check goes through the folders in their order: what it takes for the content of a new one costs none of the others
        let long = "a-long-name-that-goes-and-leaves-a-gap";
        f.makes(&dir, &[long, "last"]);
        fs::remove_file(d.p(long)).unwrap();
        s.folder(&d.p("snapshots")).unwrap();
        assert!(s.place(&d.p("snapshots")).unwrap() > s.place(&d.p("last")).unwrap());
        f.said();
        // and what was in it is gone before the folder goes, and the folder's name before its cluster: that is free when nobody has it open
        fs::write(d.p("rollback/12/a"), "x").unwrap();
        *f.watch.borrow_mut() = {
            let (dir, seen) = (d.p("rollback/12"), Cell::new(0));
            Box::new(move || {
                let now = (there(&dir).ok(), still_open(&dir));
                assert_eq!(now, [(Some(vec![]), false), (None, true), (None, false)][seen.get()]);
                seen.set(seen.get() + 1);
            })
        };
        assert!(s.remove_all(&d.p("rollback/12"), &[]).unwrap());
        assert_eq!((f.said().as_str(), sh::exists(&d.p("rollback/12"))), ("settle, settle, settle", false));
        *f.watch.borrow_mut() = Box::new(|| ());
        f.fails.set("settle");
        assert!(s.remove_all(&d.p("rollback"), &[]).is_err() && sh::is_dir(&d.p("rollback")));
        assert!(s.folder(&d.p("other")).is_err());
    }

    /// Whether this program still has the file or folder PATH open, which is deleted.
    fn still_open(path: &str) -> bool {
        let gone = |e: io::Result<fs::DirEntry>| {
            fs::read_link(e.unwrap().path()).is_ok_and(|p| p.to_string_lossy() == format!("{path} (deleted)"))
        };
        fs::read_dir("/proc/thread-self/fd").unwrap().any(gone)
    }

    #[test]
    fn a_file_that_a_start_finds_by_its_name_loses_that_first() {
        let (d, f) = (TempDir::new(), Fat::new());
        let dir = boot(&d);
        let s = sound(&f, &dir, "").unwrap();
        let two = [d.p("one.efi"), d.p("two.efi")];
        f.makes(&dir, &["one.efi", "two.efi"]);
        f.said();
        *f.watch.borrow_mut() = {
            let (two, seen) = (two.clone(), Cell::new(0));
            Box::new(move || {
                let now = two.each_ref().map(|p| (sh::exists(p), still_open(p)));
                assert_eq!(now, [[(false, true); 2], [(false, false); 2]][seen.get()]);
                seen.set(seen.get() + 1);
            })
        };
        s.retire(&two).unwrap();
        assert_eq!(f.said(), "settle, settle");
        *f.watch.borrow_mut() = Box::new(|| ());
        // one that another program has deleted meanwhile, or that cannot be deleted, does not keep the others
        f.makes(&dir, &["two.efi"]);
        s.retire(&two).unwrap();
        assert_eq!((f.said().as_str(), sh::exists(&two[1])), ("settle, settle", false));
        f.makes(&dir, &["two.efi"]);
        fs::create_dir(&two[0]).unwrap();
        assert!(s.retire(&two).is_err());
        assert_eq!((f.said().as_str(), sh::exists(&two[1])), ("settle, settle", false));
    }

    /// The first run can leave something that the next one finds.
    #[test]
    fn the_file_check_that_repairs_runs_until_it_finds_nothing() {
        // (looks that came to their end, and what the next one gives; how the runs end) -> how many runs, and what is given
        let runs_until = |looks: usize, stop: i32, ends: &[i32]| {
            let (mut looked, mut asked) = (0, vec![]);
            let mut look = || {
                looked += 1;
                if looked > looks {
                    stop
                } else {
                    1
                }
            };
            let code = repair("/dev/sdx1", &mut look, &mut |argv| {
                assert_eq!(argv, ["fsck.fat", "-a", "/dev/sdx1"]);
                asked.push(ends[asked.len()]);
                *asked.last().unwrap()
            });
            (asked.len(), code)
        };
        let runs = |looks, ends| runs_until(looks, NO_END, ends);
        assert_eq!([runs(3, &[0]), runs(3, &[1, 0]), runs(3, &[1, 1, 0])], [(1, 0), (2, 0), (3, 0)]);
        assert_eq!([runs(3, &[1, 1, 1]), runs(3, &[127, 0])], [(3, 1), (2, 0)]);
        // one that would not come to its end is never started, also when a run before has left that
        assert_eq!([runs_until(0, 128, &[0]), runs_until(1, 128, &[1, 0]), runs_until(0, 127, &[0])], [(0, 128), (1, 128), (0, 127)]);
        assert_eq!([runs(0, &[0]), runs(1, &[1, 0]), runs(2, &[1, 1, 0])], [(0, NO_END), (1, NO_END), (2, NO_END)]);
    }

    /// The program that is ended writes without end, or nothing at all.
    #[test]
    fn a_check_that_does_not_come_to_its_end_is_ended() {
        let sh = |time, most, script: &str| within(time, most, Command::new("sh").args(["-c", script]));
        let (long, short) = (Duration::from_secs(600), Duration::from_millis(200));
        assert_eq!(sh(long, 99, "echo out; echo err >&2; exit 3"), (3, "out\nerr\n".into()));
        assert_eq!(sh(long, 4, "echo out"), (0, "out\n".into()));
        assert_eq!(sh(long, 99, "kill -9 $$").0, 128);
        let input = |c: &mut Command| within(long, 99, c.args(["-c", "readlink /proc/self/fd/0"]).stdin(Stdio::piped()));
        assert_eq!(input(&mut Command::new("sh")), (0, "/dev/null\n".into()), "never a terminal");
        let began = Instant::now();
        assert_eq!(sh(short, 99, "exec sleep 600").0, NO_END);
        assert_eq!(sh(short, u64::MAX - 1, "while :; do echo out; done").0, NO_END);
        assert_eq!(sh(long, 1 << 16, "while :; do echo out; done").0, NO_END);
        assert_eq!(sh(long, 1 << 16, "while :; do echo err >&2; done").0, NO_END);
        assert!(began.elapsed() < long);
        assert_eq!(within(long, 99, &mut Command::new("/no/such/check")).0, 127);
        // it is no sound file system, whatever it has said until then
        assert_eq!(judge("/dev/sdx1", NO_END, "/dev/sdx1: 4 files, 9/99 clusters\n"), Err(NOT_ENDED.into()));
        assert!(NOT_ENDED.ends_with("a minute") && LIMIT == Duration::from_secs(60));
    }

    #[test]
    fn a_check_without_an_end_is_made_once_and_nothing_is_written() {
        let f = Fat::new();
        f.no_end.set(true);
        let why = sound(&f, "", "/boot").err().unwrap();
        assert_eq!(f.said(), "settle, check");
        let says = "the file check of /boot: it didn't finish within a minute. Start your computer from the Labyrinth USB stick: ";
        assert!(why.starts_with(says), "{why}");
    }

    /// A new file for DEST with this TEXT, beside it.
    fn new(s: &Sound, dest: &str, text: &str) -> Beside {
        s.beside(dest, &|f| f.write_all(text.as_bytes()).map_err(|e| e.to_string())).unwrap()
    }

    #[test]
    fn a_new_file_takes_the_place_of_the_old_one_by_an_exchange() {
        let (d, f) = (TempDir::new(), Fat::new());
        let (dir, main) = (boot(&d), d.p("main.efi"));
        f.makes(&dir, &["main.efi"]);
        let s = sound(&f, &dir, "").unwrap();
        f.said();
        let second = new(&s, &main, "second");
        assert_eq!((read(&main), read(&second.made), f.said().as_str()), ("main.efi".into(), "second".into(), "read back"));
        s.take(&[second]).unwrap();
        assert_eq!((read(&main), there(&dir).unwrap()), ("second".into(), vec!["main.efi".to_string()]));
        assert_eq!(f.said(), "settle, exchange main.efi, settle, settle", "the old one goes when the new one is there on the disk");
        // it is not wanted, or cannot be exchanged: the old one stays, and nothing else
        s.leave(&[new(&s, &main, "third")]);
        let third = new(&s, &main, "third");
        f.fails.set("exchange");
        assert_eq!(s.take(&[third]), Err((format!("{main}: Input/output error (os error 5)"), true)));
        assert_eq!((read(&main), there(&dir).unwrap()), ("second".into(), vec!["main.efi".to_string()]));
        f.fails.set("-");
        // another program has made the old one anew meanwhile, behind the new one, or has deleted it: nothing is exchanged
        for again in [true, false] {
            f.makes(&dir, &["in-front"]);
            let third = new(&s, &main, "third");
            fs::remove_file(&main).unwrap();
            f.names(&dir).unwrap();
            if again {
                fs::remove_file(d.p("in-front")).unwrap();
                f.makes(&dir, &["a-name-that-fills-the-gap-in-front", "main.efi"]);
            }
            f.said();
            let (why, back) = s.take(&[third]).unwrap_err();
            assert!(why.contains("another program is also writing to ") && back, "{why}");
            assert_eq!((f.said().as_str(), sh::exists(&main)), ("settle", again));
            f.makes(&dir, &["main.efi"]);
        }
        // on another kind of file system the order means nothing
        let other = Fat { mounted: Some(false), ..Fat::new() };
        sound(&other, &dir, "").unwrap().put(&main, b"fourth").unwrap();
        assert_eq!(read(&main), "fourth");
    }

    #[test]
    fn several_files_get_to_their_places_together_or_not_at_all() {
        let names = ["main.efi", "lts.efi", "vmlinuz"];
        let (d, f) = (TempDir::new(), Fat::new());
        let dir = boot(&d);
        f.makes(&dir, &["main.efi", "vmlinuz"]);
        let s = sound(&f, &dir, "").unwrap();
        let three = |text: &str| -> Vec<Beside> { names.iter().map(|n| new(&s, &d.p(n), text)).collect() };
        let texts = || names.map(|n| fs::read_to_string(d.p(n)).ok());
        let before = [Some("main.efi".to_string()), None, Some("vmlinuz".into())];
        let without = |fails: &'static str, spared: usize, once: bool| {
            let files = three("new");
            f.said();
            f.fails.set(fails);
            f.spared.set(spared);
            f.once.set(once);
            let end = s.take(&files).unwrap_err();
            f.fails.set("-");
            f.spared.set(0);
            (end, f.said())
        };
        // the second one cannot get there: the first one's old file comes back, and nothing is left of the new ones
        let ((why, back), said) = without("exchange", 1, true);
        assert!(why.starts_with(&d.p("lts.efi: ")) && back, "{why}");
        assert_eq!(said, "settle, exchange main.efi, exchange lts.efi, exchange main.efi, settle, settle");
        assert_eq!((texts(), there(&dir).unwrap()), (before.clone(), vec!["main.efi".to_string(), "vmlinuz".into()]));
        // the disk takes nothing any more once all are there: the last one goes back first. It may have the exchanges and not that they were
        // taken back; the new files are the ones that count there then, so all stay
        let ((why, back), said) = without("settle", 1, false);
        assert!(why.starts_with("can't write to ") && back, "{why}");
        let there_and_back =
            "exchange main.efi, exchange lts.efi, exchange vmlinuz, settle, exchange vmlinuz, exchange lts.efi, exchange main.efi";
        assert_eq!(said, format!("settle, {there_and_back}, settle"));
        assert_eq!((texts(), there(&dir).unwrap().len()), ([before[0].clone(), Some(String::new()), before[2].clone()], 6));
        // (the next ones take the place of what is left)
        s.leave(&three("other"));
        assert_eq!(there(&dir).unwrap(), ["lts.efi", "main.efi", "vmlinuz"]);
        // and one that cannot come back is named; its old file is still there
        let ((why, back), _) = without("exchange", 2, false);
        assert!(!back, "{why}");
        assert!(
            why.starts_with(&d.p("vmlinuz: "))
                && names[..2].iter().all(|n| why.contains(&format!("; and couldn't put back the old {}", d.p(n)))),
            "{why}"
        );
        assert_eq!(texts(), [Some("new".to_string()), Some("new".into()), before[2].clone()]);
        assert!(there(&dir).unwrap().iter().any(|n| staged_for(n) == Some("main.efi") && read(&d.p(n)) == "main.efi"));
        // all of them; what was left goes first
        s.take(&three("last")).unwrap();
        assert_eq!((texts(), there(&dir).unwrap().len()), ([(); 3].map(|()| Some("last".to_string())), 3));
        assert_eq!([f.unseen.take(), f.torn.take(), f.twice.take()].concat(), Vec::<String>::new());
    }

    /// The power goes between two exchanges, or in one of them: each place has its whole old or its whole new file, and the next run
    /// takes no other one's content away.
    #[test]
    fn a_cut_between_two_exchanges_leaves_whole_files() {
        let names = ["main.efi", "vmlinuz"];
        for (done, half) in [(0, false), (0, true), (1, false), (1, true), (2, false)] {
            let (d, f) = (TempDir::new(), Fat::new());
            let dir = boot(&d);
            f.makes(&dir, &names);
            let s = sound(&f, &dir, "").unwrap();
            let files: Vec<Beside> = names.iter().map(|n| new(&s, &d.p(n), "new")).collect();
            for file in &files[..done] {
                f.exchange(&file.made, &file.dest).unwrap();
            }
            if half {
                // both names lead to the new file; the file check of a start empties the hidden one, which comes second
                f.shares(&files[done].dest, &files[done].made);
            }
            let s = sound(&f, &dir, "").unwrap();
            for (n, name) in names.iter().enumerate() {
                assert_eq!(read(&d.p(name)), if n < done { "new" } else { *name }, "{done} {half}");
                let hidden = files[n].made.clone();
                let shares = half && n == done;
                assert_eq!(s.remove(&hidden, &[]).unwrap(), !shares, "{done} {half} {name}");
            }
        }
    }

    #[test]
    fn a_flush_that_fails_after_the_exchange_is_taken_back() {
        let (d, f) = (TempDir::new(), Fat::new());
        let (dir, main) = (boot(&d), d.p("main.efi"));
        f.makes(&dir, &["main.efi"]);
        let s = sound(&f, &dir, "").unwrap();
        f.said();
        // the disk takes everything until the exchange, and nothing afterwards
        f.fails.set("settle");
        f.spared.set(1);
        assert!(s.put(&main, b"new").unwrap_err().contains("the disk might have some of the new files"));
        assert_eq!(read(&main), "main.efi");
        // the disk may have the exchange and not that it was taken back: then the new file is the main one there, and it stays
        assert_eq!(there(&dir).unwrap().len(), 2);
        assert_eq!(f.said(), "read back, settle, exchange main.efi, settle, exchange main.efi, settle");
        // it has that too when only the one after the exchange failed
        f.once.set(true);
        f.spared.set(1);
        let why = s.put(&main, b"new").unwrap_err();
        assert!(why.contains("can't write to") && !why.contains("the disk might have"), "{why}");
        // and none when nothing was exchanged
        let (d, f) = (TempDir::new(), Fat::new());
        let (dir, main) = (boot(&d), d.p("main.efi"));
        f.makes(&dir, &["main.efi"]);
        let s = sound(&f, &dir, "").unwrap();
        f.fails.set("settle");
        let why = s.put(&main, b"new").unwrap_err();
        assert!(why.contains("can't write to") && !why.contains("the disk might have"), "{why}");
        assert_eq!((read(&main).as_str(), there(&dir).unwrap().len()), ("main.efi", 1));
        assert_eq!((read(&main), there(&dir).unwrap()), ("main.efi".into(), vec!["main.efi".to_string()]));
    }

    #[test]
    fn a_file_is_made_whole_or_not_at_all() {
        let (d, f) = (TempDir::new(), Fat::new());
        let (dir, main) = (boot(&d), d.p("main.efi"));
        f.makes(&dir, &["main.efi"]);
        let s = sound(&f, &dir, "").unwrap();
        s.put(&main, b"small").unwrap();
        s.put(&d.p("small.conf"), b"small").unwrap();
        let both = ["main.efi", "small.conf"];
        assert_eq!(
            (read(&main), read(&d.p("small.conf")), there(&dir).unwrap()),
            ("small".into(), "small".into(), both.map(String::from).to_vec())
        );
        // what a run left that was cut short is gone, and nothing else
        for p in [".main.efi.12345678", ".MAIN.EFI.12345679", ".small.conf.12345678", ".main.efi.old"] {
            fs::write(d.p(p), "left").unwrap();
        }
        s.put(&main, b"small").unwrap();
        assert_eq!(there(&dir).unwrap(), [".main.efi.old", ".small.conf.12345678", "main.efi", "small.conf"]);
        for p in [".small.conf.12345678", ".main.efi.old"] {
            fs::remove_file(d.p(p)).unwrap();
        }
        // while it is written, the old one is there, or one without content
        for (dest, old) in [(&main, "small"), (&d.p("first.efi"), "")] {
            s.make(dest, &|f| {
                assert_eq!(read(dest), old);
                f.write_all(b"image").map_err(|e| e.to_string())
            })
            .unwrap();
            assert_eq!(read(dest), "image");
        }
        let all = ["first.efi", "main.efi", "small.conf"].map(String::from).to_vec();
        // the content is on the disk before its name is, and the old file goes last
        f.said();
        s.put(&main, b"image").unwrap();
        assert_eq!(f.said(), "read back, settle, exchange main.efi, settle, settle");
        // nothing is left behind when it cannot be written, is not what was written, or cannot be put in its place
        for dest in [&main, &d.p("second.efi")] {
            assert_eq!(s.make(dest, &|_| Err("no".into())), Err("no".into()));
            for fails in ["read back", "exchange"] {
                f.fails.set(fails);
                assert!(s.put(dest, b"none").is_err());
                f.fails.set("-");
                assert_eq!((read(&main), there(&dir).unwrap()), ("image".into(), all.clone()), "{dest} {fails}");
            }
        }
        // but for a new one that another program has written there meanwhile
        let ours = s.beside(&d.p("second.efi"), &|f| f.write_all(b"image").map_err(|e| e.to_string())).unwrap();
        fs::write(d.p("second.efi"), "theirs").unwrap();
        s.leave(&[ours]);
        assert_eq!((read(&d.p("second.efi")), there(&dir).unwrap().len()), ("theirs".into(), all.len() + 1));
        assert_eq!(f.torn.take(), Vec::<String>::new());
    }

    #[test]
    fn each_name_that_a_new_file_takes_is_in_one_sector() {
        // the next name, of two entries, would lie in two
        let (d, f) = (TempDir::new(), Fat::new());
        let dir = boot(&d);
        f.makes(&dir, &(0..15).map(|n| format!("A{n}")).collect::<Vec<_>>().iter().map(String::as_str).collect::<Vec<_>>());
        sound(&f, &dir, "").unwrap().put(&d.p("new.conf"), b"new").unwrap();
        assert_eq!(f.torn.take(), Vec::<String>::new());
        // and there is a gap in front of a file that gets a new content
        let (d, f) = (TempDir::new(), Fat::new());
        let (dir, long) = (boot(&d), "a-long-name-that-goes-and-leaves-a-gap-of-five-entries");
        f.makes(&dir, &[long, "last.conf"]);
        fs::remove_file(d.p(long)).unwrap();
        assert_eq!(sound(&f, &dir, "").unwrap().put(&d.p("last.conf"), b"new"), Ok(()));
    }

    #[test]
    fn no_name_gets_to_the_disk_behind_the_end_of_its_folder_or_twice() {
        // however many names are there: the new file's own name, its hidden one, or what fills a gap can be the last one of a sector
        for (n, dest) in (0..40).flat_map(|n| [(n, "new.conf"), (n, "A0")]) {
            let (d, f) = (TempDir::new(), Fat::new());
            let dir = boot(&d);
            f.makes(&dir, &(0..n).map(|i| format!("A{i}")).collect::<Vec<_>>().iter().map(String::as_str).collect::<Vec<_>>());
            sound(&f, &dir, "").unwrap().put(&d.p(dest), b"new").unwrap();
            assert_eq!([f.unseen.take(), f.torn.take(), f.twice.take()].concat(), Vec::<String>::new(), "{dest} beside {n}");
        }
    }

    #[test]
    fn a_name_of_any_length_gets_its_place() {
        for n in 1..=60 {
            let (d, f) = (TempDir::new(), Fat::new());
            let (dir, name) = (boot(&d), "n".repeat(n));
            f.makes(&dir, &["the-first-one-of-them-all.conf", &name, "the-last-one-of-them-all.conf"]);
            sound(&f, &dir, "").unwrap().put(&d.p(&name), b"new").unwrap();
            assert_eq!([f.unseen.take(), f.torn.take(), f.twice.take()].concat(), Vec::<String>::new(), "{n}");
        }
    }

    #[test]
    fn a_name_is_found_in_other_capitals_too() {
        let (d, f) = (TempDir::new(), Fat::new());
        let dir = boot(&d);
        f.makes(&dir, &["SPARE.EFI"]);
        assert!(sound(&f, &dir, "").unwrap().place(&d.p("spare.efi")).unwrap().is_some());
    }

    #[test]
    fn a_small_file_is_written_as_the_file_system_of_its_folder_needs_it() {
        let (d, f) = (TempDir::new(), Fat::new());
        let (root, conf) = (d.p(""), d.p("boot/loader/loader.conf"));
        fs::create_dir_all(d.p("boot/loader")).unwrap();
        // a run left that which was cut short
        for p in ["FILL0000.TMP", ".loader.conf.12345678"] {
            fs::write(d.p(&format!("boot/loader/{p}")), "").unwrap();
        }
        f.has(&[d.p("boot/loader")]);
        write(&f, &root, &conf, b"timeout 2\n").unwrap();
        assert_eq!((read(&conf), there(&d.p("boot/loader")).unwrap()), ("timeout 2\n".into(), vec!["loader.conf".to_string()]));
        assert_eq!(f.twice.take(), Vec::<String>::new());
        assert!(f.said().ends_with("read back, settle, exchange loader.conf, settle, settle"));
        // the EFI partition beside a boot partition
        fs::create_dir_all(d.p("efi/loader")).unwrap();
        fs::write(d.p("efi/loader/loader.conf"), "").unwrap();
        write(&f, &root, &d.p("efi/loader/loader.conf"), b"timeout 2\n").unwrap();
        assert!(f.said().ends_with("read back, settle, exchange loader.conf, settle, settle"));
        // in a folder that is not there yet
        let program = d.p("boot/EFI/systemd/systemd-bootx64.efi");
        write(&f, &root, &program, b"program").unwrap();
        assert_eq!((read(&program), f.twice.take()), ("program".into(), vec![]));
        // a boot partition with a fault is left alone
        *f.finds.borrow_mut() = vec!["/EFI: a fault"; 3];
        assert!(write(&f, &root, &program, b"other").unwrap_err().contains("found a problem"));
        assert_eq!(read(&program), "program");
        // in the system itself, and where nothing is mounted, no order of the names matters
        f.said();
        let none = Fat { mounted: None, ..Fat::new() };
        for (disk, path) in [(&f, "etc/labyrinth/x"), (&none, "efi/EFI/x")] {
            write(disk, &root, &d.p(path), b"text").unwrap();
            assert_eq!((read(&d.p(path)), disk.said().as_str()), ("text".into(), ""));
        }
    }

    #[test]
    fn what_a_power_cut_leaves() {
        let (d, f) = (TempDir::new(), Fat::new());
        let boot = d.p("boot");
        fs::create_dir_all(d.p("boot/FSCK0002.REC")).unwrap();
        for p in ["FSCK0000.REC", "fsck0012.rec", "FILL0003.TMP", "FSCK1.REC", "FSCKABCD.REC", "FSCK0000.RECORD", "FILL0004.TMP", "a.efi"] {
            fs::write(format!("{boot}/{p}"), if p == "FILL0003.TMP" { "" } else { "piece" }).unwrap();
        }
        // (empty ones of somebody else)
        for p in ["FILL1.TMP", "FILLABCD.TMP", "FILL0003.TXT", "FOLDER.TMP", "FSCK0003.TMP"] {
            fs::write(format!("{boot}/{p}"), "").unwrap();
        }
        let s = sound(&f, &d.p(""), "/boot").unwrap();
        assert_eq!(s.left(&boot), [format!("{boot}/FILL0003.TMP")]);
        assert_eq!(s.left(&d.p("none")), Vec::<String>::new());
        assert_eq!(pieces(&d.p("")), [("FSCK0000.REC".into(), 5), ("fsck0012.rec".into(), 5)]);
        assert_eq!(pieces(&d.p("none")), []);
    }

    #[test]
    fn a_file_that_shares_its_content_stays() {
        let (d, f) = (TempDir::new(), Fat::new());
        let (dir, main, left) = (boot(&d), d.p("main.efi"), d.p("old/.main.efi.12345678"));
        fs::create_dir_all(d.p("old/sub")).unwrap();
        f.makes(&dir, &["main.efi"]);
        fs::write(&left, "left").unwrap();
        fs::write(d.p("old/sub/file"), "file").unwrap();
        let s = sound(&f, &dir, "").unwrap();
        // a power cut between the two halves of an exchange or of a rename
        f.shares(&left, &main);
        let mains = [d.p("gone.efi"), main.clone()];
        assert!(!s.remove(&left, &mains).unwrap());
        assert!(!s.remove_all(&d.p("old"), &mains).unwrap());
        assert_eq!(there(&d.p("old")).unwrap(), [".main.efi.12345678"], "the rest of the folder is gone");
        f.begin.borrow_mut().clear();
        assert!(s.remove_all(&d.p("old"), &mains).unwrap() && !sh::exists(&d.p("old")));
        // one that stands beside the file it was made for needs no list
        let beside = d.p(".main.efi.12345678");
        fs::write(&beside, "left").unwrap();
        f.shares(&beside, &main);
        assert!(!s.remove(&beside, &[]).unwrap() && s.put(&main, b"new").is_ok());
        assert_eq!((read(&main), read(&beside)), ("new".into(), "left".into()));
        f.begin.borrow_mut().clear();
        assert!(s.remove(&beside, &[]).unwrap());
        // one of them is not another one, and empty ones begin nowhere, all of them
        for text in ["new", ""] {
            for p in [d.p("empty"), main.clone()] {
                fs::write(p, text).unwrap();
            }
            assert!(s.remove(&d.p("empty"), &mains).unwrap() && s.remove(&main, &mains).unwrap(), "{text}");
        }
        assert!(s.remove(&main, &mains).is_err());
    }

    #[test]
    fn what_was_written_is_read_back() {
        let d = TempDir::new();
        let (a, mut text) = (d.p("a"), vec![7; 3 << 20]);
        fs::write(&a, &text).unwrap();
        flushed(&a).unwrap();
        assert!(flushed(&d.p("none")).is_err());
        // the disk gives something else
        let gives = |text: &[u8]| gives_back(&a, &|| Ok(Box::new(io::Cursor::new(text.to_vec())))).is_ok();
        assert!(gives(&text) && !gives(&text[1..]) && !gives(&[]));
        text[2 << 20] = 8;
        assert!(!gives(&text) && gives_back(&a, &|| Err(io::Error::from_raw_os_error(libc::EIO))).is_err());
    }

    #[test]
    fn an_exchange_gives_both_names_the_other_s_content() {
        let d = TempDir::new();
        for f in ["a", "b"] {
            fs::write(d.p(f), f).unwrap();
        }
        Real.exchange(&d.p("a"), &d.p("b")).unwrap();
        assert_eq!((read(&d.p("a")), read(&d.p("b"))), ("b".into(), "a".into()));
        assert!(Real.exchange(&d.p("a"), &d.p("none")).is_err());
    }
}
