//! The cut test: a computer that forgets, when the power goes, what was not flushed, or only some of it.

use super::*;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

const ID: &str = "0a0b0c0d-01";
const DEVICE: &str = "/dev/vda1";
pub const TOP: usize = 0;
pub const BOOT: usize = 1;

/// A file (with its content) or a folder in the folder UP; the top one is number 0.
#[derive(Clone, Debug, PartialEq)]
struct Node {
    up: usize,
    name: String,
    data: Option<Vec<u8>>,
}

type Tree = BTreeMap<usize, Node>;

#[derive(Clone, Debug)]
enum Change {
    New(usize, Node),
    Data(usize, Vec<u8>),
    Name(usize, String),
    Gone(usize),
}

fn change(t: &mut Tree, c: &Change) {
    match c {
        Change::New(id, n) => {
            t.insert(*id, n.clone());
        }
        Change::Data(id, d) => {
            if let Some(n) = t.get_mut(id) {
                n.data = Some(d.clone());
            }
        }
        Change::Name(id, name) => {
            if let Some(n) = t.get_mut(id) {
                n.name = name.clone();
            }
        }
        Change::Gone(id) => {
            t.remove(id);
        }
    }
}

/// What of the changes that were not flushed is on the disk after a cut.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Left {
    All,
    None,
    /// every name, and no content
    Names,
    /// the last change alone
    Last,
    /// each second one
    Some,
}
const LEFT: [Left; 5] = [Left::All, Left::None, Left::Names, Left::Last, Left::Some];

/// What a FAT has on the disk, or the btrfs.
#[derive(Clone, Debug, Default)]
struct Disk {
    sure: Tree,
    waiting: Vec<Change>,
}

impl Disk {
    fn now(&self) -> Tree {
        let mut t = self.sure.clone();
        self.waiting.iter().for_each(|c| change(&mut t, c));
        t
    }

    fn cut(&self, left: Left) -> Disk {
        let (mut sure, last) = (self.sure.clone(), self.waiting.len().saturating_sub(1));
        for (n, c) in self.waiting.iter().enumerate() {
            let stays = match left {
                Left::All => true,
                Left::None => false,
                Left::Names => !matches!(c, Change::Data(..)),
                Left::Last => n == last,
                Left::Some => n % 2 == 0,
            };
            if stays {
                change(&mut sure, c);
            }
        }
        Disk { sure, waiting: vec![] }
    }
}

pub struct Sim {
    disks: RefCell<[Disk; 2]>,
    /// the FAT has a fault that the file check finds
    pub fault: Cell<bool>,
    mounted: Cell<Option<bool>>,
    /// the file system was made anew in this run
    made: Cell<bool>,
    /// the power went during mkfs.fat: names that the old file system had and that it has not yet written over
    half: RefCell<Option<Tree>>,
    next: Cell<usize>,
    /// steps until the power goes
    pub steps: Cell<usize>,
    pub done: Cell<usize>,
    pub first: RefCell<Vec<u8>>,
    /// what stands in the place of its second copy; empty: that cannot be read
    pub second: RefCell<Vec<u8>>,
    /// files whose content gives an error
    pub bad: Vec<&'static str>,
    /// folders that give an error, by the end of their path
    unlisted: Vec<&'static str>,
    /// the btrfs has no room for this file
    full: &'static str,
    /// umount fails
    stuck: bool,
    /// the file check finds a fault after mkfs.fat too
    failing: bool,
    /// after this step the first sector is another one (0: never)
    pub other_after: usize,
    /// how the partition was mounted, each time: for writing?
    mounts: RefCell<Vec<bool>>,
    /// what is left out on purpose: the test must notice
    without: &'static str,
    free: u64,
    /// clusters in use
    pub used: usize,
    pub stop: Cell<bool>,
    pub log: RefCell<Vec<String>>,
    said: RefCell<Vec<String>>,
}

fn first_sector() -> Vec<u8> {
    let mut b = vec![0; 512];
    b[11..13].copy_from_slice(&512u16.to_le_bytes());
    b[13] = 8;
    b[14] = 32;
    b[16] = 2;
    b[21] = 0xf8;
    b[44] = 2;
    b[50] = 6;
    b[32..36].copy_from_slice(&600_000u32.to_le_bytes());
    b[36..40].copy_from_slice(&600u32.to_le_bytes());
    b[67..71].copy_from_slice(&0x00ab_12cdu32.to_le_bytes());
    b[510..].copy_from_slice(&[0x55, 0xaa]);
    b
}

const FILES: [(&str, &str); 6] = [
    ("EFI/systemd/systemd-bootx64.efi", "loader"),
    ("EFI/Linux/labyrinth.efi", "image"),
    ("EFI/Microsoft/Boot/BCD", "windows"),
    ("loader/loader.conf", "timeout 3"),
    ("vmlinuz", "kernel"),
    ("empty", ""),
];

fn broken() -> io::Error {
    io::Error::from_raw_os_error(libc::EIO)
}

impl Sim {
    pub fn new() -> Sim {
        let s = Sim::on([Disk::default(), Disk::default()], true, first_sector());
        s.mounted.set(Some(true));
        for (path, data) in FILES {
            let mut dir = "/boot".to_string();
            for part in path.split('/').rev().skip(1).collect::<Vec<_>>().into_iter().rev() {
                dir = format!("{dir}/{part}");
                let _ = s.folder(&dir);
            }
            s.write(&format!("/boot/{path}"), &mut data.as_bytes(), 7).unwrap();
        }
        s.settle("/boot").unwrap();
        s.mounted.set(None);
        s.done.set(0);
        s.log.borrow_mut().clear();
        s
    }

    fn on(disks: [Disk; 2], fault: bool, first: Vec<u8>) -> Sim {
        Sim {
            next: Cell::new(1 + disks.iter().flat_map(|d| d.sure.keys()).max().unwrap_or(&0)),
            disks: RefCell::new(disks),
            fault: Cell::new(fault),
            mounted: Cell::new(None),
            made: Cell::new(false),
            half: RefCell::new(None),
            steps: Cell::new(usize::MAX),
            done: Cell::new(0),
            second: RefCell::new(first.clone()),
            first: RefCell::new(first),
            bad: vec![],
            unlisted: vec![],
            full: "",
            stuck: false,
            failing: false,
            other_after: 0,
            mounts: RefCell::new(vec![]),
            without: "",
            free: 1 << 40,
            // 7 folders with the top one, 5 files with something in them
            used: 12,
            stop: Cell::new(false),
            log: RefCell::new(vec![]),
            said: RefCell::new(vec![]),
        }
    }

    /// The computer after the power went and came back.
    pub fn after_cut(&self, left: Left) -> Sim {
        let d = self.disks.borrow();
        let boot = match (&*self.half.borrow(), left) {
            (Some(names), Left::Names) => Disk { sure: names.clone(), waiting: vec![] },
            _ => d[BOOT].cut(left),
        };
        let mut s = Sim::on([d[TOP].cut(left), boot], self.fault.get(), self.first.borrow().clone());
        s.without = self.without;
        s
    }

    fn step(&self, what: &str) -> io::Result<()> {
        self.done.set(self.done.get() + 1);
        self.log.borrow_mut().push(what.into());
        if self.done.get() == self.other_after {
            self.first.borrow_mut()[90] ^= 1;
        }
        if self.done.get() > self.steps.get() {
            Err(broken())
        } else {
            Ok(())
        }
    }

    fn off(&self) -> bool {
        self.done.get() > self.steps.get()
    }

    fn disk<'a>(&self, path: &'a str) -> io::Result<(usize, &'a str)> {
        // (the rescue has both of them in a folder of its own)
        let path = path.strip_prefix("/run/labyrinth-rescue").unwrap_or(path);
        match path.strip_prefix("/top") {
            Some(rest) => Ok((TOP, rest)),
            None if self.mounted.get().is_some() => Ok((BOOT, path.strip_prefix("/boot").unwrap())),
            None => panic!("{path} is asked for and nothing is mounted there"),
        }
    }

    fn find(&self, path: &str) -> io::Result<(usize, usize)> {
        let (disk, rest) = self.disk(path)?;
        let (tree, mut at) = (self.disks.borrow()[disk].now(), 0);
        for part in rest.split('/').filter(|p| !p.is_empty()) {
            let here = |n: &Node| n.up == at && if disk == BOOT { n.name.eq_ignore_ascii_case(part) } else { n.name == part };
            at = *tree.iter().find(|(_, n)| here(n)).ok_or(io::ErrorKind::NotFound)?.0;
        }
        Ok((disk, at))
    }

    fn add(&self, path: &str, data: Option<Vec<u8>>) -> io::Result<()> {
        let (up, name) = path.rsplit_once('/').unwrap();
        assert!(self.disk(path)?.0 == TOP || self.mounted.get() == Some(true), "{path}: it is mounted for reading");
        if self.find(path).is_ok() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let (disk, up) = self.find(up)?;
        let id = self.next.replace(self.next.get() + 1);
        let waiting = &mut self.disks.borrow_mut()[disk].waiting;
        waiting.push(Change::New(id, Node { up, name: name.into(), data: data.as_ref().map(|_| vec![]) }));
        waiting.extend(data.map(|d| Change::Data(id, d)));
        Ok(())
    }

    /// A file, or a folder, on the partition from the beginning; a FAT may have names that differ in their case only.
    pub fn put(&self, path: &str, data: Option<&str>) {
        let (up, name) = path.rsplit_once('/').unwrap();
        self.mounted.set(Some(true));
        let up = self.find(up).unwrap().1;
        self.mounted.set(None);
        let id = self.next.replace(self.next.get() + 1);
        let data = data.map(|d| d.as_bytes().to_vec());
        self.disks.borrow_mut()[BOOT].sure.insert(id, Node { up, name: name.into(), data });
    }

    /// NAME is not on the partition, or it is called TO.
    pub fn rename_all(&self, name: &str, to: Option<&str>) {
        let sure = &mut self.disks.borrow_mut()[BOOT].sure;
        sure.retain(|_, n| to.is_some() || n.name != name);
        sure.values_mut().filter(|n| n.name == name).for_each(|n| n.name = to.unwrap().into());
    }

    /// A file of the copy has other content now.
    pub fn spoil(&self, file: &str) {
        let (_, id) = self.find(&format!("/top/{COPY}/files/{file}")).unwrap();
        self.disks.borrow_mut()[TOP].waiting.push(Change::Data(id, b"other".to_vec()));
    }

    pub fn tree(&self, disk: usize) -> BTreeMap<String, Option<String>> {
        let t = self.disks.borrow()[disk].now();
        let path = |id: &usize| {
            let (mut at, mut path) = (*id, String::new());
            while at != 0 {
                let n = t.get(&at)?;
                path = if path.is_empty() { n.name.clone() } else { format!("{}/{path}", n.name) };
                at = n.up;
            }
            Some(path)
        };
        let text = |n: &Node| n.data.as_ref().map(|d| String::from_utf8_lossy(d).into_owned());
        t.iter().filter_map(|(id, n)| Some((path(id)?, text(n)))).collect()
    }
}

impl Default for Sim {
    fn default() -> Sim {
        Sim::new()
    }
}

impl World for Sim {
    fn list(&self, dir: &str) -> io::Result<Vec<Entry>> {
        let (disk, id) = self.find(dir)?;
        if self.unlisted.iter().any(|u| dir.ends_with(u)) {
            return Err(broken());
        }
        let entry = |n: &Node| Entry {
            name: n.name.clone(),
            folder: n.data.is_none(),
            // (~~: more than the partition has; ~: more than half of it)
            len: match &n.data {
                Some(_) if n.name.ends_with("~~") => 3 << 30,
                Some(_) if n.name.ends_with('~') => 200 << 20,
                Some(d) => d.len() as u64,
                None => 4096,
            },
            time: 7,
        };
        Ok(self.disks.borrow()[disk].now().values().filter(|n| n.up == id).map(entry).collect())
    }
    fn length(&self, _: &str) -> io::Result<u64> {
        Ok(4096)
    }
    fn open(&self, path: &str) -> io::Result<Box<dyn Read>> {
        struct Bad;
        impl Read for Bad {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(broken())
            }
        }
        let (disk, id) = self.find(path)?;
        if disk == BOOT && self.bad.iter().any(|b| path.ends_with(b)) {
            return Ok(Box::new((&b"begin"[..]).chain(Bad)));
        }
        let data = self.disks.borrow()[disk].now().get(&id).and_then(|n| n.data.clone());
        Ok(Box::new(io::Cursor::new(data.ok_or(io::ErrorKind::IsADirectory)?)))
    }
    fn folder(&self, path: &str) -> io::Result<()> {
        self.step(&format!("folder {path}"))?;
        self.add(path, None)
    }
    fn write(&self, path: &str, from: &mut dyn Read, time: i64) -> io::Result<()> {
        self.step(&format!("write {path} ({time})"))?;
        if !self.full.is_empty() && path.ends_with(self.full) {
            self.add(path, Some(vec![]))?;
            return Err(io::Error::from_raw_os_error(libc::ENOSPC));
        }
        let mut data = vec![];
        let read = from.read_to_end(&mut data);
        self.add(path, Some(data))?;
        read.map(drop)
    }
    fn flushed(&self, path: &str) -> io::Result<()> {
        self.step(&format!("flushed {path}"))?;
        if self.without == "flushed" {
            return Ok(());
        }
        // the content alone: the name is another matter
        let (disk, id) = self.find(path)?;
        let disk = &mut self.disks.borrow_mut()[disk];
        let its = |c: &Change| matches!(c, Change::New(n, _) | Change::Data(n, _) if *n == id);
        let (now, later) = std::mem::take(&mut disk.waiting).into_iter().partition::<Vec<_>, _>(its);
        now.iter().for_each(|c| change(&mut disk.sure, c));
        disk.waiting = later;
        Ok(())
    }
    fn settle(&self, dir: &str) -> io::Result<()> {
        self.step(&format!("settle {dir}"))?;
        // (each of them as often as it comes, by the step after it)
        if self.without == format!("settle {dir}") {
            return Ok(());
        }
        let disk = &mut self.disks.borrow_mut()[self.disk(dir)?.0];
        *disk = disk.cut(Left::All);
        Ok(())
    }
    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        self.step(&format!("rename {from} {to}"))?;
        assert!(self.find(to).is_err(), "{to} is there");
        let (disk, id) = self.find(from)?;
        self.disks.borrow_mut()[disk].waiting.push(Change::Name(id, to.rsplit_once('/').unwrap().1.into()));
        Ok(())
    }
    fn remove(&self, path: &str) -> io::Result<()> {
        self.step(&format!("remove {path}"))?;
        let (disk, id) = self.find(path)?;
        let (tree, mut all) = (self.disks.borrow()[disk].now(), vec![id]);
        let mut n = 0;
        while n < all.len() {
            let up = all[n];
            all.extend(tree.iter().filter(|(_, node)| node.up == up).map(|(id, _)| *id));
            n += 1;
        }
        self.disks.borrow_mut()[disk].waiting.extend(all.into_iter().rev().map(Change::Gone));
        Ok(())
    }
    fn free(&self, _: &str) -> u64 {
        self.free
    }
    fn partition(&self, partuuid: &str) -> Result<Partition, String> {
        assert_eq!(partuuid, ID);
        Ok(Partition { device: DEVICE.into(), size: 600_000 * 512 })
    }
    fn read(&self, _: &str, at: u64, len: u64) -> io::Result<Vec<u8>> {
        if at == 0 || at == 6 * 512 {
            let sector = if at == 0 { &self.first } else { &self.second }.borrow().clone();
            return if sector.is_empty() { Err(broken()) } else { Ok(sector) };
        }
        let mut table = vec![0; len as usize];
        table[..(2 + self.used) * 4].fill(1);
        table[..4].copy_from_slice(&[0xf8, 0xff, 0xff, 0x0f]);
        Ok(table)
    }
    fn begin_with(&self, device: &str, data: &[u8]) -> io::Result<()> {
        assert_eq!((device, self.mounted.get()), (DEVICE, None));
        self.step("the first sector")?;
        *self.first.borrow_mut() = data.to_vec();
        Ok(())
    }
    fn mkfs(&self, argv: &[String]) -> Result<(), String> {
        assert_eq!((argv[0].as_str(), argv.last().unwrap().as_str()), ("mkfs.fat", DEVICE));
        assert_eq!(self.mounted.get(), None);
        let cut = self.step(&argv.join(" ")).is_err();
        self.first.borrow_mut()[100] ^= 1;
        let old = std::mem::take(&mut self.disks.borrow_mut()[BOOT]).sure;
        self.fault.set(self.failing);
        if cut {
            // sound for the file check, but not all of them
            let names = old.into_iter().filter(|(_, n)| n.up == 0 && n.name != "vmlinuz");
            *self.half.borrow_mut() = Some(names.map(|(id, n)| (id, Node { data: n.data.map(|_| vec![]), ..n })).collect());
            return Err("mkfs.fat failed".into());
        }
        self.made.set(true);
        Ok(())
    }
    fn mount(&self, device: &str, dir: &str, write: bool) -> Result<(), String> {
        assert_eq!((device, self.mounted.get()), (DEVICE, None));
        assert!(dir.ends_with("/boot"));
        self.mounted.set(Some(write));
        self.mounts.borrow_mut().push(write);
        Ok(())
    }
    fn umount(&self, _: &str) -> Result<(), String> {
        if !self.off() {
            let disk = &mut self.disks.borrow_mut()[BOOT];
            *disk = disk.cut(Left::All);
        }
        self.mounted.set(None);
        if self.stuck {
            Err("umount failed".into())
        } else {
            Ok(())
        }
    }
    fn sound(&self, _: &str) -> Result<(), String> {
        assert!(!self.tree(BOOT).contains_key(WAIT), "the file check may not come to an end on this");
        if self.fault.get() {
            Err("a fault".into())
        } else {
            Ok(())
        }
    }
    fn stop(&self) -> bool {
        self.stop.get()
    }
    fn say(&self, line: &str) {
        self.said.borrow_mut().push(line.into());
    }
}

fn which() -> Which<'static> {
    Which { when: "2026-12-24 22:00", dir: "/boot", partuuid: ID, label: "EFI" }
}

/// All of it, or what a run after a cut does: the copy that counts first.
fn whole(w: &Sim) -> Result<(), String> {
    match unfinished(w, "/top")? {
        Some(kept) if is_back(w, "/boot", &kept)? => drop_copy(w, "/top"),
        Some(mut kept) => {
            assert_eq!(check_copy(w, "/top", &mut kept), [""; 0]);
            renew(w, "/top", "/boot", &kept, false)
        }
        // nothing was begun, or all was over
        None if w.sound(DEVICE).is_ok() => drop_copy(w, "/top"),
        None => {
            let Copied { kept, .. } = copy_off(w, "/top", "/boot", &which())?;
            commit(w, "/top", &kept)?;
            renew(w, "/top", "/boot", &kept, true)
        }
    }
}

pub fn wanted() -> BTreeMap<String, Option<String>> {
    let folders = ["EFI", "EFI/Linux", "EFI/Microsoft", "EFI/Microsoft/Boot", "EFI/systemd", "loader"];
    let files = FILES.iter().map(|(n, d)| (n.to_string(), Some(d.to_string())));
    folders.iter().map(|f| (f.to_string(), None)).chain(files).collect()
}

/// Every cut, and every cut in the runs after it, until none leaves the computer as no other did: what went wrong, and how many there were.
fn cuts(without: &'static str) -> (Vec<String>, usize) {
    let state = |w: &Sim| (w.tree(TOP), w.tree(BOOT), w.fault.get(), w.first.borrow().clone());
    let (mut wrong, mut seen, mut next) = (vec![], BTreeSet::new(), vec![(Sim { without, ..Sim::new() }, String::new())]);
    while let Some((begin, how)) = next.pop() {
        // (one is enough to notice what is left out)
        if !without.is_empty() && !wrong.is_empty() {
            break;
        }
        let run = begin.after_cut(Left::All);
        // (a panic is a rename onto something, or the like)
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| whole(&run))) {
            Ok(Ok(())) if run.tree(BOOT) == wanted() && run.tree(TOP).is_empty() => {}
            r => {
                wrong.push(format!("{how}: {r:?} {:?}", run.tree(BOOT)));
                continue;
            }
        }
        for n in 0..run.done.get() {
            let w = begin.after_cut(Left::All);
            w.steps.set(n);
            assert!(whole(&w).is_err() || n + 1 == run.done.get(), "{how}, {n}");
            for left in LEFT {
                let (after, how) = (w.after_cut(left), format!("{how} {n} {left:?}"));
                let boot = after.tree(BOOT);
                if w.made.get() && boot.contains_key("EFI") && boot != wanted() {
                    wrong.push(format!("{how}: EFI is there before all is back: {boot:?}"));
                } else if seen.insert(state(&after)) {
                    next.push((after, how));
                }
            }
        }
    }
    (wrong, seen.len())
}

#[test]
fn a_cut_at_any_step_loses_nothing() {
    let (wrong, all) = cuts("");
    assert!(wrong.is_empty(), "{} of {all}: {:#?}", wrong.len(), &wrong[..wrong.len().min(5)]);
    assert!(all > 60, "{all}");
}

#[test]
fn the_cut_test_notices_a_flush_that_is_missing() {
    for without in ["flushed", "settle /boot", "settle /top/labyrinth-boot-copy/files", "settle /top/labyrinth-boot-copy"] {
        assert!(!cuts(without).0.is_empty(), "{without}");
    }
}

#[test]
fn the_order_of_the_work() {
    let w = Sim::new();
    whole(&w).unwrap();
    assert_eq!(*w.mounts.borrow(), [false, true], "for reading until the copy counts");
    let log = w.log.borrow();
    let at = |what: &str| log.iter().position(|l| l.starts_with(what)).unwrap_or_else(|| panic!("{what}: {log:#?}"));
    let order = [
        "write /top/labyrinth-boot-copy/files/vmlinuz (7)",
        "flushed /top/labyrinth-boot-copy/files/vmlinuz",
        "settle /top/labyrinth-boot-copy/files",
        "rename /top/labyrinth-boot-copy/state.new /top/labyrinth-boot-copy/state",
        "settle /top/labyrinth-boot-copy",
        "mkfs.fat -F 32 -S 512 -s 8 -f 2 -i 00AB12CD --mbr=n -n EFI /dev/vda1",
        "folder /boot/labyrinth-boot-files-that-come-back",
        "write /boot/vmlinuz (7)",
        "flushed /boot/vmlinuz",
        "settle /boot",
        "rename /boot/labyrinth-boot-files-that-come-back /boot/EFI",
        "remove /top/labyrinth-boot-copy/state",
        "remove /top/labyrinth-boot-copy",
    ];
    let places: Vec<usize> = order
        .iter()
        .enumerate()
        .map(|(n, o)| {
            if n == 4 {
                at(order[3]) + 1
            } else if n == 12 {
                log.iter().rposition(|l| l == o).unwrap()
            } else {
                at(o)
            }
        })
        .collect();
    assert!(places.is_sorted(), "{places:?} {log:#?}");
    assert_eq!(log[places[4]], order[4]);
    assert_eq!(log[places[11] + 1], order[4], "`state` is gone for good before a file of the copy is");
    // nothing was written to the partition before
    assert!(log[..places[5]].iter().all(|l| !l.contains("/boot/") || l.contains("/top/")), "{log:#?}");
}

#[test]
fn what_cannot_be_read_is_told_and_left_out() {
    let w = Sim { bad: vec!["Boot/BCD"], used: 100, ..Sim::new() };
    let Copied { kept, hidden } = copy_off(&w, "/top", "/boot", &which()).unwrap();
    assert_eq!(kept.unread, ["EFI/Microsoft/Boot/BCD"]);
    assert!(!w.tree(TOP).keys().any(|k| k.contains("BCD")), "{:?}", w.tree(TOP));
    assert_eq!(hidden, Some(88));
    commit(&w, "/top", &kept).unwrap();
    assert_eq!(unfinished(&w, "/top"), Ok(Some(kept.clone())));
    // and it is not copied over
    assert!(copy_off(&w, "/top", "/boot", &which()).is_err());
    renew(&w, "/top", "/boot", &kept, true).unwrap();
    assert_eq!(w.tree(BOOT).get("EFI/Microsoft/Boot"), Some(&None));
    assert_eq!(w.tree(BOOT).get("EFI/Microsoft/Boot/BCD"), None);
}

#[test]
fn what_stops_it_before_anything_is_changed() {
    let no = |w: &Sim, which: &Which| {
        let before = w.tree(BOOT);
        let why = copy_off(w, "/top", "/boot", which).err().unwrap();
        assert_eq!((w.tree(TOP).len(), w.tree(BOOT), w.mounted.get()), (0, before, None));
        why
    };
    let w = Sim { free: 5 << 20, ..Sim::new() };
    assert_eq!(no(&w, &which()), "the copy needs 257 MiB on the system's disk, and 5 MiB are free there");
    let w = Sim::new();
    w.stop.set(true);
    assert_eq!(no(&w, &which()), "stopped (Ctrl+C)");
    let w = Sim::new();
    assert_eq!(no(&w, &Which { label: "Größe", ..which() }), "its name has letters that mkfs.fat does not take");
    w.first.borrow_mut()[22] = 9;
    assert!(no(&w, &which()).starts_with("it is FAT12 or FAT16"));
    w.first.borrow_mut()[510] = 0;
    assert_eq!(no(&w, &which()), "its first sector does not say how it is laid out");
}

#[test]
fn another_partition_is_not_written_over() {
    let w = Sim::new();
    let Copied { kept, .. } = copy_off(&w, "/top", "/boot", &which()).unwrap();
    commit(&w, "/top", &kept).unwrap();
    w.first.borrow_mut()[90] ^= 1;
    for (kept, fresh) in [(kept.clone(), true), (Kept { size: 5, ..kept.clone() }, false)] {
        assert_eq!(renew(&w, "/top", "/boot", &kept, fresh), Err("/dev/vda1 is no longer the partition that was copied".into()));
    }
    assert_eq!(w.tree(BOOT), wanted());
    assert!(unfinished(&w, "/top").unwrap().is_some());
}

#[test]
fn a_file_of_the_copy_that_is_damaged() {
    let w = Sim::new();
    let Copied { mut kept, .. } = copy_off(&w, "/top", "/boot", &which()).unwrap();
    commit(&w, "/top", &kept).unwrap();
    w.spoil("vmlinuz");
    assert_eq!(renew(&w, "/top", "/boot", &kept, true), Err("vmlinuz in the copy is not what was copied".into()));
    assert!(w.tree(BOOT).keys().all(|k| k != "EFI"), "{:?}", w.tree(BOOT));
    assert_eq!(check_copy(&w, "/top", &mut kept), ["vmlinuz"]);
    assert_eq!(kept.unread, ["vmlinuz"]);
    renew(&w, "/top", "/boot", &kept, false).unwrap();
    assert_eq!(w.tree(BOOT).len(), wanted().len() - 1);
}

#[test]
fn a_state_that_cannot_be_understood_is_left_alone() {
    let state = |text: &str| {
        let w = Sim::new();
        w.folder("/top/labyrinth-boot-copy").unwrap();
        w.write("/top/labyrinth-boot-copy/state", &mut text.as_bytes(), 0).unwrap();
        let r = unfinished(&w, "/top");
        assert!(copy_off(&w, "/top", "/boot", &which()).is_err());
        assert_eq!(w.tree(TOP).len(), 2);
        r
    };
    let w = Sim::new();
    let good = copy_off(&w, "/top", "/boot", &which()).ok().unwrap().kept.json();
    assert!(state(&good).unwrap().is_some());
    for bad in ["", "{}", &good.replace("\"version\":1", "\"version\":2"), &good.replace("\"vmlinuz\"", "\"../vmlinuz\"")] {
        assert_eq!(state(bad), Err("labyrinth-boot-copy/state cannot be understood".into()), "{bad}");
    }
}

#[test]
fn names_and_layout() {
    for (label, fits) in
        [("", true), ("EFI", true), ("NO NAME", true), ("efi", true), (" EFI", false), ("TWELVELETTER", false), ("A/B", false)]
    {
        assert_eq!(label_fits(label), fits, "{label}");
    }
    for (name, kept) in [("a b", true), ("Größe", true), ("a:b", false), ("a?", false), ("a.", false), ("a\u{1}", false), (WAIT, false)] {
        assert_eq!(can_be_kept(name), kept, "{name}");
    }
    let fat = Fat::of(&first_sector()).unwrap();
    assert_eq!(fat, Fat { sector: 512, cluster: 8, fats: 2, id: 0x00ab_12cd, clusters: 74846, table: (16384, 307_200) });
    // two entries that belong to no cluster; then a free one, two used, a bad one, and the end of a file
    let table: Vec<u8> = [1u32, 1, 0, 5, 0xf000_0000, 0x0fff_fff7, 0x0fff_ffff].iter().flat_map(|n| n.to_le_bytes()).collect();
    assert_eq!(fat.used(&table), 2);
    let said = "fsck.fat 4.2\nChecking file /\nChecking file /EFI\nChecking file /EFI/systemd (SYSTEMD)\n";
    assert_eq!(gave_up_at(&format!("{said}Internal error: x\n")), Some("EFI/systemd"));
    assert_eq!(gave_up_at("Checking file /a (1)/b (B~1)\nInternal error: x\n"), Some("a (1)/b"));
    assert_eq!(gave_up_at("Checking file /\nInternal error: x\n"), Some(""));
    assert_eq!(gave_up_at(&format!("{said}/dev/vda1: 4 files, 9/99 clusters\n")), None);
}

#[test]
fn a_first_sector_that_makes_no_sense() {
    let of = |at: usize, bytes: &[u8]| {
        let mut b = first_sector();
        b[at..at + bytes.len()].copy_from_slice(bytes);
        Fat::of(&b)
    };
    // 24 sectors in a cluster; nothing before the first table; three tables; one that is too short; no room for a cluster
    let table = 100u32.to_le_bytes();
    let all = 1232u32.to_le_bytes();
    for (at, bytes) in [(13, &[24][..]), (14, &[0, 0]), (16, &[3]), (36, &table), (32, &all)] {
        assert_eq!(of(at, bytes), Err("its first sector does not say how it is laid out".into()), "{at}");
    }
    // a small one has its length elsewhere
    assert_eq!(of(19, &60_000u16.to_le_bytes()).unwrap().clusters, 7346);
    // what stands in the table behind the last cluster is nothing
    let fat = Fat { clusters: 3, ..Fat::of(&first_sector()).unwrap() };
    assert_eq!(fat.used(&[1; 4 * 9]), 3);
}

#[test]
fn a_tree_that_makes_no_sense_is_not_copied() {
    let no = |w: &Sim| {
        let why = copy_off(w, "/top", "/boot", &which()).err();
        assert_eq!((w.tree(TOP).len(), w.mounted.get()), if why.is_some() { (0, None) } else { (14, None) });
        why
    };
    // all of it takes 12 clusters, and 64 stay free
    for (clusters, why) in [(76, None), (75, Some("what its folders name is more than it can hold".to_string()))] {
        let w = Sim::new();
        w.first.borrow_mut()[32..36].copy_from_slice(&(1232 + 8 * clusters as u32).to_le_bytes());
        assert_eq!(no(&w), why, "{clusters}");
    }
    let deep = Sim::new();
    let mut dir = "/boot".to_string();
    for _ in 0..DEEP + 1 {
        dir = format!("{dir}/d");
        deep.put(&dir, None);
    }
    assert_eq!(no(&deep).unwrap(), "its folders lead into each other");
    // nor is it taken for all that was there
    let w = Sim::new();
    let kept = copy_off(&w, "/top", "/boot", &which()).unwrap().kept;
    // (damage hides whether they are: that is said, for what is there may be newer)
    assert_eq!(
        (is_back(&w, "/boot", &kept), w.said.borrow().join(" ").contains("nobody can say whether all files are back")),
        (Ok(false), true)
    );
    for w in [&w, &deep] {
        w.fault.set(false);
    }
    assert_eq!((is_back(&w, "/boot", &kept), is_back(&deep, "/boot", &kept)), (Ok(true), Ok(false)));
}

#[test]
fn what_is_copied_and_what_is_not() {
    let staged = crate::boot::hidden("/boot/EFI/Linux/labyrinth.efi");
    let folder = crate::boot::hidden("/boot/a");
    let w = Sim { unlisted: vec!["EFI/Microsoft"], ..Sim::new() };
    w.put(&staged, Some("half of it"));
    w.put(&folder, None);
    w.put("/boot/FILL0001.TMP", Some(""));
    w.put("/boot/FILL0002.TMP", Some("somebody's"));
    w.put("/boot/VMLINUZ", Some("the kernel gives the first one's content for this one"));
    let kept = copy_off(&w, "/top", "/boot", &which()).unwrap().kept;
    assert_eq!(kept.unread, ["VMLINUZ", "EFI/Microsoft/"]);
    let files: Vec<&str> = kept.files.iter().map(|f| f.name.as_str()).collect();
    let all = ["EFI/Linux/labyrinth.efi", "EFI/systemd/systemd-bootx64.efi", "FILL0002.TMP", "empty", "loader/loader.conf", "vmlinuz"];
    assert_eq!(files, all);
    assert!(kept.folders.contains(&folder["/boot/".len()..].to_string()), "{:?}", kept.folders);
    assert_eq!(kept.files[5].sum, sum_of(b"kernel"));
    let w = Sim { unlisted: vec!["/boot"], ..Sim::new() };
    assert_eq!(copy_off(&w, "/top", "/boot", &which()).unwrap().kept.unread, ["/"]);
}

/// What stood on the disk before a folder is taken for names there.
#[test]
fn a_folder_that_names_what_cannot_be_is_one_that_cannot_be_read() {
    let with = |names: &[&str]| {
        let w = Sim::new();
        names.iter().for_each(|n| w.put(&format!("/boot/EFI/Microsoft/{n}"), Some("x")));
        w.put("/boot/EFI/Microsoft/folder", None);
        w.put("/boot/EFI/Microsoft/folder/file", Some("x"));
        w
    };
    // one file alone, and all that is beside it is copied
    let kept = copy_off(&with(&["x~~"]), "/top", "/boot", &which()).unwrap().kept;
    assert_eq!(kept.unread, ["EFI/Microsoft/x~~"]);
    assert!(kept.files.iter().any(|f| f.name == "EFI/Microsoft/folder/file"), "{:?}", kept.files);
    // each of them could be, and all together cannot
    let kept = copy_off(&with(&["x~", "y~", "z~~"]), "/top", "/boot", &which()).unwrap().kept;
    assert_eq!(kept.unread, ["EFI/Microsoft/"]);
    assert!(!kept.files.iter().any(|f| f.name.contains("Microsoft")), "{:?}", kept.files);
    let folders: Vec<&String> = kept.folders.iter().filter(|f| f.contains("Microsoft")).collect();
    assert_eq!(folders, ["EFI/Microsoft"], "nothing in it is looked at");
    // without its top folder there is nothing to copy
    let w = Sim::new();
    ["x~", "y~"].iter().for_each(|n| w.put(&format!("/boot/{n}"), Some("x")));
    assert_eq!(copy_off(&w, "/top", "/boot", &which()).err().unwrap(), "what its folders name is more than it can hold");
}

#[test]
fn what_fails_while_it_copies_is_no_file_that_cannot_be_read() {
    let why = |w: &Sim| copy_off(w, "/top", "/boot", &which()).err().unwrap();
    let w = Sim { full: "files/vmlinuz", ..Sim::new() };
    assert!(why(&w).starts_with("the copy could not be written: "));
    assert_eq!(w.tree(TOP).len(), 0);
    assert_eq!(why(&Sim { stuck: true, ..Sim::new() }), "umount failed");
    // a folder of the copy that gives an error may have a `state`
    let w = Sim { unlisted: vec![COPY], ..Sim::new() };
    w.folder("/top/labyrinth-boot-copy").unwrap();
    assert!(unfinished(&w, "/top").unwrap_err().starts_with("labyrinth-boot-copy: "));
}

#[test]
fn an_efi_folder_in_small_letters_and_none() {
    let w = Sim::new();
    w.rename_all("EFI", Some("efi"));
    whole(&w).unwrap();
    let small = wanted().into_iter().map(|(name, data)| (name.replacen("EFI", "efi", 1), data)).collect();
    assert_eq!(w.tree(BOOT), small);
    // without one there is one afterwards, and that says that all is back
    let w = Sim::new();
    w.rename_all("EFI", None);
    let kept = copy_off(&w, "/top", "/boot", &Which { label: "", ..which() }).unwrap().kept;
    commit(&w, "/top", &kept).unwrap();
    w.fault.set(false);
    assert_eq!(is_back(&w, "/boot", &kept), Ok(false));
    renew(&w, "/top", "/boot", &kept, true).unwrap();
    assert_eq!(is_back(&w, "/boot", &kept), Ok(true));
    // (and no name is no name)
    assert!(w.log.borrow().contains(&"mkfs.fat -F 32 -S 512 -s 8 -f 2 -i 00AB12CD --mbr=n /dev/vda1".to_string()));
}

#[test]
fn a_new_file_system_with_a_fault_keeps_the_copy() {
    let w = Sim { failing: true, ..Sim::new() };
    assert_eq!(whole(&w), Err("the file check finds a fault in the new file system (a fault)".into()));
    assert!(unfinished(&w, "/top").unwrap().is_some());
}
