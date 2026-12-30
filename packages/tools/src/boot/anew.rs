//! A new file system for a /boot whose damage the file check cannot repair (LAB-214): its files are copied to the system's own disk, the
//! file system is made again with the same ID, name and layout, and the files are put back. The rescue asks (rescue.rs); what is here is
//! the work and its order, in which a power cut at any moment leaves the old files or a whole copy:
//!
//! 1. `copy_off`: the files into `COPY` at the top of the btrfs, outside every system, so that no rollback takes it along. Each one is
//!    flushed and read again from the disk.
//! 2. `commit`: when all of that is on the disk, the file `state` beside it, with what was copied. While `state` is there the copy
//!    counts, and what is on the partition does not: `mkfs.fat` that was cut short leaves what the file check takes for sound and empty.
//! 3. `renew`: `mkfs.fat`, then the files. What is in EFI goes into the folder `WAIT`, and only when every file is flushed that folder
//!    becomes EFI, by one rename. So nothing starts from the partition before all is back.
//! 4. The file check, then `state` goes, then the copy.
//!
//! After a cut `is_back` tells whether 3 had come to its end: EFI is there, the file system is sound, and nothing of `state` is missing. In
//! this order: without EFI a folder's name may be on the disk and its content not, and then `fsck.fat` takes what stood there before for
//! names, thousands of them, and does not come to an end for hours (a cut in the VM left that). It goes
//! by the names on purpose: the computer may have been used for weeks since, and then its newer files must not lose to the copy. The
//! rule was tried on real mounts, with every state that a cut can leave; it holds only with the flush before the rename. A disk that
//! loses what it has confirmed is not covered.

use super::fat;
use crate::sh;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Read, Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::time::{Duration, UNIX_EPOCH};

/// The copy, a folder at the top of the btrfs.
pub const COPY: &str = "labyrinth-boot-copy";
/// What EFI is called until every file is back.
const WAIT: &str = "labyrinth-boot-files-that-come-back";
const EFI: &str = "EFI";
/// What stays free on the btrfs beside the copy.
const ROOM: u64 = 256 << 20;
/// The first sector, as far as it says anything.
const SECTOR: u64 = 512;
/// Clusters that stay free on the new file system: its folders may take a few more than those of the old one.
const SPARE: u64 = 64;
/// Folders in folders: more than this is a folder that leads into itself.
const DEEP: usize = 16;

/// What a folder has in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub folder: bool,
    /// of a folder: that of its clusters
    pub len: u64,
    /// when it was written, in seconds since 1970
    pub time: i64,
}

/// The partition as it is now.
pub struct Partition {
    pub device: String,
    pub size: u64,
}

/// What this module does to the computer. Paths are whole ones.
pub trait World {
    fn list(&self, dir: &str) -> io::Result<Vec<Entry>>;
    /// the length of a folder's clusters
    fn length(&self, dir: &str) -> io::Result<u64>;
    fn open(&self, path: &str) -> io::Result<Box<dyn Read>>;
    /// a new folder, for root alone
    fn folder(&self, path: &str) -> io::Result<()>;
    /// a new file with what FROM gives
    fn write(&self, path: &str, from: &mut dyn Read, time: i64) -> io::Result<()>;
    /// the file is on the disk, and what is there is what was written
    fn flushed(&self, path: &str) -> io::Result<()>;
    /// all that was written to the file system of DIR is on the disk, every name too
    fn settle(&self, dir: &str) -> io::Result<()>;
    /// replaces nothing
    fn rename(&self, from: &str, to: &str) -> io::Result<()>;
    /// a file, or a folder with all that is in it
    fn remove(&self, path: &str) -> io::Result<()>;
    fn free(&self, dir: &str) -> u64;
    /// the one partition with this PARTUUID, asked anew
    fn partition(&self, partuuid: &str) -> Result<Partition, String>;
    /// LEN bytes of DEVICE from AT on
    fn read(&self, device: &str, at: u64, len: u64) -> io::Result<Vec<u8>>;
    /// DATA as the first bytes of DEVICE, on the disk and read again from there; nothing may have the device to itself
    fn begin_with(&self, device: &str, data: &[u8]) -> io::Result<()>;
    fn mkfs(&self, argv: &[String]) -> Result<(), String>;
    /// the FAT on DEVICE on the folder DIR
    fn mount(&self, device: &str, dir: &str, write: bool) -> Result<(), String>;
    fn umount(&self, dir: &str) -> Result<(), String>;
    /// Err: the fault that the file check of DEVICE finds
    fn sound(&self, device: &str) -> Result<(), String>;
    /// Ctrl+C came
    fn stop(&self) -> bool;
    fn say(&self, line: &str);
}

// ---- the layout of the FAT

/// What the first sector says.
#[derive(Clone, Debug, PartialEq)]
pub struct Fat {
    /// bytes in a sector, sectors in a cluster
    pub sector: u64,
    pub cluster: u64,
    pub fats: u64,
    pub id: u32,
    pub clusters: u64,
    /// where the first FAT is, in bytes, and how long
    pub table: (u64, u64),
}

impl Fat {
    /// Err: why the file system cannot be made again in the same way.
    pub fn of(first: &[u8]) -> Result<Fat, String> {
        let le = |at: usize, n: usize| first.get(at..at + n).map_or(0, |b| b.iter().rev().fold(0u64, |v, b| v << 8 | *b as u64));
        let (sector, cluster, reserved, fats) = (le(11, 2), le(13, 1), le(14, 2), le(16, 1));
        let sensible = first.get(510..512) == Some(&[0x55, 0xaa])
            && [512, 1024, 2048, 4096].contains(&sector)
            && cluster.is_power_of_two()
            && sector * cluster <= 65536
            && reserved > 0
            && matches!(fats, 1 | 2);
        if !sensible {
            return Err("its first sector does not say how it is laid out".into());
        }
        if le(22, 2) != 0 {
            return Err(
                "it is FAT12 or FAT16, and the rescue makes only FAT32 again, which is what Labyrinth OS and Windows use there".into()
            );
        }
        let (all, table) = (if le(19, 2) != 0 { le(19, 2) } else { le(32, 4) }, le(36, 4));
        let clusters = all.saturating_sub(reserved + fats * table) / cluster;
        if clusters == 0 || (clusters + 2) * 4 > table * sector {
            return Err("its first sector does not say how it is laid out".into());
        }
        Ok(Fat { sector, cluster, fats, id: le(67, 4) as u32, clusters, table: (reserved * sector, table * sector) })
    }

    /// The clusters in use, counted in the first FAT, whose bytes TABLE has.
    pub fn used(&self, table: &[u8]) -> u64 {
        // (one that is marked as bad belongs to no file)
        let used = |b: &&[u8; 4]| !matches!(u32::from_le_bytes(**b) & 0x0fff_ffff, 0 | 0x0fff_fff7);
        table.as_chunks().0.iter().skip(2).take(self.clusters as usize).filter(used).count() as u64
    }

    fn clusters_of(&self, bytes: u64) -> u64 {
        bytes.div_ceil(self.sector * self.cluster)
    }
}

// ---- what was copied

#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub name: String,
    pub time: i64,
    pub sum: String,
}

/// What `state` says: the partition, and all that has to be there again. Names are from the top of the partition, without a / before them.
#[derive(Clone, Debug, PartialEq)]
pub struct Kept {
    pub when: String,
    /// where the system has it: /boot, /boot/efi or /efi
    pub dir: String,
    pub partuuid: String,
    pub size: u64,
    /// the sum of its first sector
    pub first: String,
    pub fat: Fat,
    pub label: String,
    pub folders: Vec<String>,
    pub files: Vec<File>,
    /// what could not be read, and is not in the copy
    pub unread: Vec<String>,
}

impl Kept {
    fn json(&self) -> String {
        let files: Vec<Value> = self.files.iter().map(|f| json!([f.name, f.time, f.sum])).collect();
        let f = &self.fat;
        json!({"version": 1, "when": self.when, "dir": self.dir, "partuuid": self.partuuid, "size": self.size, "first": self.first,
            "fat": [f.sector, f.cluster, f.fats, f.id, f.clusters, f.table.0, f.table.1], "label": self.label,
            "folders": self.folders, "files": files, "unread": self.unread})
        .to_string()
    }

    fn read(text: &str) -> Option<Kept> {
        let v: Value = serde_json::from_str(text).ok()?;
        let s = |k: &str| Some(v.get(k)?.as_str()?.to_string());
        let list = |k: &str| v.get(k)?.as_array()?.iter().map(|n| Some(n.as_str()?.to_string())).collect::<Option<Vec<_>>>();
        let file = |f: &Value| Some(File { name: f.get(0)?.as_str()?.into(), time: f.get(1)?.as_i64()?, sum: f.get(2)?.as_str()?.into() });
        let n = v.get("fat")?.as_array()?.iter().map(Value::as_u64).collect::<Option<Vec<_>>>()?;
        let &[sector, cluster, fats, id, clusters, at, len] = n.as_slice() else { return None };
        let kept = Kept {
            when: s("when")?,
            dir: s("dir")?,
            partuuid: s("partuuid")?,
            size: v.get("size")?.as_u64()?,
            first: s("first")?,
            fat: Fat { sector, cluster, fats, id: id.try_into().ok()?, clusters, table: (at, len) },
            label: s("label")?,
            folders: list("folders")?,
            files: v.get("files")?.as_array()?.iter().map(file).collect::<Option<_>>()?,
            unread: list("unread")?,
        };
        let names = kept.folders.iter().chain(kept.files.iter().map(|f| &f.name));
        let inside = names.into_iter().all(|n| n.split('/').all(|part| !part.is_empty() && can_be_kept(part)));
        (v.get("version") == Some(&json!(1)) && inside).then_some(kept)
    }

    /// The command that makes the file system again on DEVICE.
    pub fn mkfs(&self, device: &str) -> Vec<String> {
        let f = &self.fat;
        let id = format!("{:08X}", f.id);
        let (sector, cluster, fats) = (f.sector.to_string(), f.cluster.to_string(), f.fats.to_string());
        let mut a = vec!["mkfs.fat", "-F", "32", "-S", &sector, "-s", &cluster, "-f", &fats, "-i", &id, "--mbr=n"];
        if !self.label.is_empty() {
            a.extend(["-n", &self.label]);
        }
        a.push(device);
        a.into_iter().map(String::from).collect()
    }
}

/// Whether mkfs.fat takes this as the name of a file system ("" is none).
pub fn label_fits(label: &str) -> bool {
    label.len() <= 11
        && !label.starts_with(' ')
        && label.bytes().all(|c| (c == b' ' || c.is_ascii_graphic()) && !b"*?.,;:/\\|+=<>[]\"".contains(&c))
}

/// Whether a file of this name can be written to a FAT again.
fn can_be_kept(name: &str) -> bool {
    !name.chars().any(|c| c < ' ' || "*?<>|\":\\/".contains(c)) && !name.ends_with(['.', ' ']) && !name.eq_ignore_ascii_case(WAIT)
}

/// What nobody misses: a new file of the keeper that a cut left under its hidden name, and what `Sound::gap` made.
fn left_over(e: &Entry) -> bool {
    !e.folder && (super::staged_for(&e.name).is_some() || e.len == 0 && fat::is_filler(&e.name))
}

/// What is on the partition, before anything is copied.
struct Tree {
    folders: Vec<String>,
    files: Vec<(String, Entry)>,
    unread: Vec<String>,
    /// the clusters that all of it takes, what is left out too
    clusters: u64,
}

fn look(w: &dyn World, boot: &str, fat: &Fat) -> Result<Tree, String> {
    let mut t = Tree { folders: vec![], files: vec![], unread: vec![], clusters: 0 };
    let mut next = vec![String::new()];
    while let Some(dir) = next.pop() {
        let (whole, inside) = if dir.is_empty() { (boot.to_string(), String::new()) } else { (format!("{boot}/{dir}"), format!("{dir}/")) };
        if dir.split('/').count() > DEEP {
            return Err("its folders lead into each other".into());
        }
        t.clusters += fat.clusters_of(w.length(&whole).unwrap_or(0));
        let Ok(entries) = w.list(&whole) else {
            t.unread.push(if dir.is_empty() { "/".into() } else { inside });
            continue;
        };
        // What stood on the disk before the folder is taken for names, with lengths that cannot be. A few such files are left out; when what
        // stays is still more than there can be, nothing in the folder is what it says.
        let (entries, wrong): (Vec<Entry>, Vec<Entry>) =
            entries.into_iter().partition(|e| e.folder || fat.clusters_of(e.len) <= fat.clusters);
        let named: u64 = entries.iter().filter(|e| !e.folder).map(|e| fat.clusters_of(e.len)).sum();
        if named > fat.clusters && !dir.is_empty() {
            t.unread.push(inside);
            continue;
        }
        t.unread.extend(wrong.into_iter().map(|e| format!("{inside}{}", e.name)));
        let mut seen = BTreeSet::new();
        for e in entries {
            let name = format!("{inside}{}", e.name);
            if !e.folder {
                t.clusters += fat.clusters_of(e.len);
            }
            if t.clusters + SPARE > fat.clusters {
                return Err("what its folders name is more than it can hold".into());
            }
            if left_over(&e) {
                continue;
            }
            // (of two names that differ in their case only, the kernel gives the first one's content for both)
            if !can_be_kept(&e.name) || !seen.insert(e.name.to_lowercase()) {
                t.unread.push(name);
            } else if e.folder {
                t.folders.push(name.clone());
                next.push(name);
            } else {
                t.files.push((name, e));
            }
        }
    }
    t.folders.sort();
    t.files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(t)
}

/// A reader that makes the sum of what goes through it, and tells its own errors from the writer's.
struct Summed<'a> {
    from: &'a mut dyn Read,
    sum: Sha256,
    failed: bool,
}

impl Read for Summed<'_> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let n = self.from.read(b).inspect_err(|e| self.failed |= e.kind() != io::ErrorKind::Interrupted)?;
        self.sum.update(&b[..n]);
        Ok(n)
    }
}

fn summed(from: &mut dyn Read) -> Summed<'_> {
    Summed { from, sum: Sha256::new(), failed: false }
}

fn hex(sum: Sha256) -> String {
    format!("{:x}", sum.finalize())
}

/// The sum of the first sector, as `Kept` has it.
pub fn sum_of(b: &[u8]) -> String {
    hex(Sha256::new_with_prefix(b))
}

fn io_to(what: &str) -> impl Fn(io::Error) -> String + '_ {
    move |e| format!("{what}: {e}")
}

/// The copy, before `commit`.
pub struct Copied {
    pub kept: Kept,
    /// the clusters in use that no name leads to: a damaged folder may have had names for them. None: they could not be counted.
    pub hidden: Option<u64>,
}

/// The partition that is to be made anew.
pub struct Which<'a> {
    pub when: &'a str,
    pub dir: &'a str,
    pub partuuid: &'a str,
    pub label: &'a str,
}

// ---- the steps

/// The files of the partition copied to the folder `COPY` in TOP; BOOT is an empty folder to mount it on, for reading. Err: why not, and
/// then no copy is left.
pub fn copy_off(w: &dyn World, top: &str, boot: &str, which: &Which) -> Result<Copied, String> {
    if unfinished(w, top)?.is_some() {
        return Err(format!("{COPY} still has files that are to be put back"));
    }
    drop_copy(w, top)?;
    let Partition { device, size } = w.partition(which.partuuid)?;
    let first = w.read(&device, 0, SECTOR).map_err(|e| format!("{device} cannot be read: {e}"))?;
    let fat = Fat::of(&first)?;
    if !label_fits(which.label) {
        return Err("its name has letters that mkfs.fat does not take".into());
    }
    let used = w.read(&device, fat.table.0, fat.table.1).ok().map(|table| fat.used(&table));
    let kept = Kept {
        when: which.when.into(),
        dir: which.dir.into(),
        partuuid: which.partuuid.into(),
        size,
        first: sum_of(&first),
        fat,
        label: which.label.into(),
        folders: vec![],
        files: vec![],
        unread: vec![],
    };
    w.mount(&device, boot, false)?;
    let done = copy(w, top, boot, kept, used);
    let done = w.umount(boot).and(done);
    if done.is_err() {
        // (what stays all the same is taken away by the next run: it has no `state`)
        let _ = drop_copy(w, top);
    }
    done
}

fn copy(w: &dyn World, top: &str, boot: &str, mut kept: Kept, used: Option<u64>) -> Result<Copied, String> {
    let tree = look(w, boot, &kept.fat)?;
    let (need, free) = (tree.files.iter().map(|f| f.1.len).sum::<u64>() + ROOM, w.free(top));
    if free < need {
        let mib = |n: u64| n.div_ceil(1 << 20);
        return Err(format!("the copy needs {} MiB on the system's disk, and {} MiB are free there", mib(need), mib(free)));
    }
    let files = format!("{top}/{COPY}/files");
    let no = |e| io_to("the copy could not be written")(e);
    w.folder(&format!("{top}/{COPY}")).map_err(no)?;
    w.folder(&files).map_err(no)?;
    for f in &tree.folders {
        w.folder(&format!("{files}/{f}")).map_err(no)?;
    }
    (kept.folders, kept.unread) = (tree.folders, tree.unread);
    for (name, e) in tree.files {
        if w.stop() {
            return Err("stopped (Ctrl+C)".into());
        }
        let to = format!("{files}/{name}");
        let Ok(mut from) = w.open(&format!("{boot}/{name}")) else {
            kept.unread.push(name);
            continue;
        };
        let mut from = summed(&mut *from);
        match w.write(&to, &mut from, e.time) {
            Err(_) if from.failed => {
                w.remove(&to).map_err(no)?;
                kept.unread.push(name);
            }
            Err(e) => return Err(no(e)),
            Ok(()) => {
                w.flushed(&to).map_err(no)?;
                kept.files.push(File { name, time: e.time, sum: hex(from.sum) });
            }
        }
    }
    w.settle(&files).map_err(no)?;
    Ok(Copied { kept, hidden: used.map(|used| used.saturating_sub(tree.clusters)) })
}

/// From here on the copy counts. All of it is on the disk (`copy_off`); so is this when it returns.
pub fn commit(w: &dyn World, top: &str, kept: &Kept) -> Result<(), String> {
    let (dir, no) = (format!("{top}/{COPY}"), io_to("the copy could not be finished"));
    let new = format!("{dir}/state.new");
    w.write(&new, &mut kept.json().as_bytes(), 0).map_err(&no)?;
    w.flushed(&new).map_err(&no)?;
    w.rename(&new, &format!("{dir}/state")).map_err(&no)?;
    w.settle(&dir).map_err(&no)
}

/// The copy that counts, when there is one. Err: `state` is there and cannot be understood.
pub fn unfinished(w: &dyn World, top: &str) -> Result<Option<Kept>, String> {
    let dir = format!("{top}/{COPY}");
    match w.list(&dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{COPY}: {e}")),
        Ok(names) if !names.iter().any(|e| e.name == "state") => return Ok(None),
        Ok(_) => {}
    }
    let mut text = String::new();
    let read = w.open(&format!("{dir}/state")).and_then(|mut f| f.read_to_string(&mut text));
    read.map_err(|e| format!("{COPY}/state: {e}"))?;
    Kept::read(&text).map(Some).ok_or(format!("{COPY}/state cannot be understood"))
}

/// The files of the copy that are no longer what was copied; `kept` counts them as not read from then on.
pub fn check_copy(w: &dyn World, top: &str, kept: &mut Kept) -> Vec<String> {
    let whole = |f: &File| {
        let Ok(mut file) = w.open(&format!("{top}/{COPY}/files/{}", f.name)) else { return false };
        let mut s = summed(&mut *file);
        io::copy(&mut s, &mut io::sink()).is_ok() && hex(s.sum) == f.sum
    };
    let (good, bad): (Vec<File>, Vec<File>) = std::mem::take(&mut kept.files).into_iter().partition(whole);
    kept.files = good;
    let bad: Vec<String> = bad.into_iter().map(|f| f.name).collect();
    kept.unread.extend(bad.iter().cloned());
    bad
}

/// Whether everything was back when the last run was cut short; BOOT is an empty folder to mount the partition on.
pub fn is_back(w: &dyn World, boot: &str, kept: &Kept) -> Result<bool, String> {
    let now = w.partition(&kept.partuuid)?;
    let look = |there: &dyn Fn() -> bool| match w.mount(&now.device, boot, false) {
        Ok(()) => {
            let there = there();
            w.umount(boot).map(|_| there)
        }
        Err(_) => Ok(false),
    };
    let efi = || w.list(boot).is_ok_and(|names| names.iter().any(|e| e.name.eq_ignore_ascii_case(EFI)));
    if !look(&efi)? {
        return Ok(false);
    }
    if let Err(why) = w.sound(&now.device) {
        // (the files may all be back, and newer ones there: the person decides)
        w.say(&format!("The file check of {} finds damage: {why}. So nobody can say whether all files are back there.", kept.dir));
        w.say(&format!("If this computer has started since {}, the files on it may be newer than those of the copy.", kept.when));
        return Ok(false);
    }
    look(&|| all_there(w, boot, kept))
}

fn all_there(w: &dyn World, boot: &str, kept: &Kept) -> bool {
    let (mut there, mut next) = (BTreeSet::new(), vec![String::new()]);
    while let Some(dir) = next.pop() {
        if dir.split('/').count() > DEEP {
            return false;
        }
        for e in w.list(format!("{boot}/{dir}").trim_end_matches('/')).unwrap_or_default() {
            let name = if dir.is_empty() { e.name } else { format!("{dir}/{}", e.name) };
            there.insert(name.to_lowercase());
            if e.folder {
                next.push(name);
            }
        }
    }
    let mut all = kept.folders.iter().chain(kept.files.iter().map(|f| &f.name));
    all.all(|n| there.contains(&n.to_lowercase()))
}

/// The file system made again and the files put back, from the copy that `commit` finished. BOOT is an empty folder to mount it on. FRESH:
/// the partition is still as it was copied, so its first sector has to be the same. Err: why not; the copy still counts then.
pub fn renew(w: &dyn World, top: &str, boot: &str, kept: &Kept, fresh: bool) -> Result<(), String> {
    // (minutes have gone by with questions and copying, and a disk may have come back under another name)
    let now = w.partition(&kept.partuuid)?;
    let same = || w.read(&now.device, 0, SECTOR).is_ok_and(|first| sum_of(&first) == kept.first);
    if now.size != kept.size || fresh && !same() {
        return Err(format!("{} is no longer the partition that was copied", now.device));
    }
    w.mkfs(&kept.mkfs(&now.device))?;
    w.mount(&now.device, boot, true)?;
    w.say(&format!("  writing {} files back and reading each one again", kept.files.len()));
    let done = put_back(w, top, boot, kept);
    w.umount(boot)?;
    done?;
    w.sound(&now.device).map_err(|why| format!("the file check finds a fault in the new file system ({why})"))?;
    drop_copy(w, top)
}

fn put_back(w: &dyn World, top: &str, boot: &str, kept: &Kept) -> Result<(), String> {
    let no = |e| io_to("the files could not be written back")(e);
    // (as it was written there, efi or EFI)
    let efi = kept.folders.iter().find(|f| f.eq_ignore_ascii_case(EFI)).map_or(EFI, String::as_str);
    let to = |name: &str| match name.split_once('/') {
        Some((first, rest)) if first == efi => format!("{boot}/{WAIT}/{rest}"),
        None if name == efi => format!("{boot}/{WAIT}"),
        _ => format!("{boot}/{name}"),
    };
    w.folder(&format!("{boot}/{WAIT}")).map_err(no)?;
    for f in kept.folders.iter().filter(|f| *f != efi) {
        w.folder(&to(f)).map_err(no)?;
    }
    for f in &kept.files {
        let mut from = w.open(&format!("{top}/{COPY}/files/{}", f.name)).map_err(io_to("the copy cannot be read"))?;
        let mut from = summed(&mut *from);
        w.write(&to(&f.name), &mut from, f.time).map_err(no)?;
        if hex(from.sum) != f.sum {
            return Err(format!("{} in the copy is not what was copied", f.name));
        }
        w.flushed(&to(&f.name)).map_err(no)?;
    }
    // all of it is on the disk before the name that makes it count
    w.settle(boot).map_err(no)?;
    w.rename(&format!("{boot}/{WAIT}"), &format!("{boot}/{efi}")).map_err(no)?;
    w.settle(boot).map_err(no)
}

/// `state` first, then the copy, or what a run before left of one.
pub fn drop_copy(w: &dyn World, top: &str) -> Result<(), String> {
    let (dir, no) = (format!("{top}/{COPY}"), io_to("the copy could not be deleted"));
    let names = match w.list(&dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        names => names.map_err(&no)?,
    };
    if names.iter().any(|e| e.name == "state") {
        w.remove(&format!("{dir}/state")).map_err(&no)?;
        w.settle(&dir).map_err(&no)?;
    }
    w.remove(&dir).map_err(&no)?;
    w.settle(top).map_err(&no)
}

/// What the file check was looking at when it gave up, from what `fsck.fat -nl` SAID, a file or a folder; "" is the top one. None: it came
/// to its end, which it says with a line that ends with "clusters".
pub fn gave_up_at(said: &str) -> Option<&str> {
    if said.lines().any(|l| l.ends_with(" clusters")) {
        return None;
    }
    // "Checking file /EFI/systemd (SYSTEMD)"
    let last = said.lines().filter_map(|l| l.strip_prefix("Checking file ")).next_back()?;
    let path = if last.ends_with(')') { last.rsplit_once(" (").map_or(last, |(path, _)| path) } else { last };
    Some(path.trim_start_matches('/'))
}

// ---- this computer

/// This computer. FIND asks lsblk anew for the partitions with a PARTUUID, by name.
pub struct Here {
    pub find: fn(&str) -> Vec<String>,
}

impl Here {
    fn run(&self, argv: &[String]) -> Result<(), String> {
        self.say(&format!("  running: {}", argv.join(" ")));
        match sh::run_alone(argv, sh::Io::Inherit, sh::Io::Inherit) {
            0 => Ok(()),
            code => Err(format!("{} failed (exit code {code})", argv[0])),
        }
    }
}

fn argv(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

impl World for Here {
    fn list(&self, dir: &str) -> io::Result<Vec<Entry>> {
        let entry = |e: io::Result<fs::DirEntry>| {
            let e = e?;
            // (a name that is no text gets a sign that no FAT takes, and counts as not read)
            let name = e.file_name().into_string().unwrap_or_else(|n| n.to_string_lossy().replace('\u{fffd}', "?"));
            // The kernel gives an error for a folder without "." and "..", whose content never got to the disk. That is one damaged name
            // among good ones: it gets a length that cannot be.
            Ok(match e.metadata() {
                Ok(m) => Entry { name, folder: m.is_dir(), len: m.len(), time: m.mtime() },
                Err(_) => Entry { name, folder: false, len: u64::MAX, time: 0 },
            })
        };
        fs::read_dir(dir)?.map(entry).collect()
    }
    fn length(&self, dir: &str) -> io::Result<u64> {
        Ok(fs::metadata(dir)?.len())
    }
    fn open(&self, path: &str) -> io::Result<Box<dyn Read>> {
        Ok(Box::new(fs::File::open(path)?))
    }
    fn folder(&self, path: &str) -> io::Result<()> {
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    fn write(&self, path: &str, from: &mut dyn Read, time: i64) -> io::Result<()> {
        let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
        io::copy(from, &mut f)?;
        f.flush()?;
        f.set_modified(UNIX_EPOCH + Duration::from_secs(time.max(0) as u64))
    }
    fn flushed(&self, path: &str) -> io::Result<()> {
        fat::flushed(path)
    }
    fn settle(&self, dir: &str) -> io::Result<()> {
        fat::Disk::settle(&fat::Real, dir)
    }
    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        sh::rename_new(from, to)
    }
    fn remove(&self, path: &str) -> io::Result<()> {
        sh::rm_rf(path)
    }
    fn free(&self, dir: &str) -> u64 {
        super::free_bytes(dir).unwrap_or(0)
    }
    fn partition(&self, partuuid: &str) -> Result<Partition, String> {
        let found = (self.find)(partuuid);
        let [device] = found.as_slice() else {
            return Err(format!("{} partitions have the PARTUUID {partuuid}, and it has to be one", found.len()));
        };
        let size = fs::File::open(device).and_then(|mut f| f.seek(io::SeekFrom::End(0)));
        size.map(|size| Partition { device: device.clone(), size }).map_err(|e| format!("{device} cannot be read: {e}"))
    }
    fn read(&self, device: &str, at: u64, len: u64) -> io::Result<Vec<u8>> {
        let (mut f, mut b) = (fs::File::open(device)?, vec![]);
        f.seek(io::SeekFrom::Start(at))?;
        f.take(len).read_to_end(&mut b)?;
        if b.len() as u64 == len {
            Ok(b)
        } else {
            Err(io::ErrorKind::UnexpectedEof.into())
        }
    }
    fn begin_with(&self, device: &str, data: &[u8]) -> io::Result<()> {
        // (O_EXCL: not while it is mounted)
        let mut f = fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_EXCL).open(device)?;
        f.write_all(data)?;
        f.sync_all()?;
        unsafe { libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
        if self.read(device, 0, data.len() as u64)? != data {
            return Err(io::Error::other("the disk does not give back what was written to it"));
        }
        Ok(())
    }
    fn mkfs(&self, argv: &[String]) -> Result<(), String> {
        self.run(argv)
    }
    fn mount(&self, device: &str, dir: &str, write: bool) -> Result<(), String> {
        let how = format!("{},utf8,umask=0077,nosuid,nodev,noexec", if write { "rw" } else { "ro" });
        self.run(&argv(&["mount", "-t", "vfat", "-o", &how, device, dir]))
    }
    fn umount(&self, dir: &str) -> Result<(), String> {
        self.run(&argv(&["umount", dir]))
    }
    fn sound(&self, device: &str) -> Result<(), String> {
        let (code, said) = fat::Disk::check(&fat::Real, device);
        fat::judge(device, code, &said)
    }
    fn stop(&self) -> bool {
        sh::interrupted()
    }
    fn say(&self, line: &str) {
        // (never println!, which ends the program when the terminal is gone)
        let _ = writeln!(io::stdout(), "{line}");
    }
}

#[cfg(test)]
pub mod tests;
