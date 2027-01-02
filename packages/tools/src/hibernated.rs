//! labyrinth-hibernated: whether mounting a disk for writing would damage a hibernated system (LAB-207), for a file manager to
//! ask before it does. What an answer means to other programs is in docs/CONTRACTS.md.
//!
//! A hibernated system has all its file systems open, not only the one it is on: a /home or /boot of its own is damaged in the
//! same way (`hibernation`). So for every disk the other systems of this computer are looked at too, for one that is hibernated
//! and whose fstab names the disk. Two things keep that from being a nuisance: for a disk that can be unplugged only the systems
//! on that very disk count, so that a USB stick wakes no other disk; and a system that is mounted for writing is not looked at (the
//! running one). When a system cannot be looked at, since it is in something that is not open (an encrypted disk, a part of an LVM) or
//! cannot be mounted for that, the answer is `Unknown` for what is on the same disk; for another disk it changes nothing.
//!
//! Several disks can have one name: the UUID of a disk is also that of its copy, and of each disk of a btrfs over several. udev makes
//! one link for all of them. So what an fstab names is looked for among the names of all disks (`leads`).
//!
//! polkit lets the active session run this as root without a password (polkit/org.labyrinth.hibernated.policy), with any argument
//! and on any disk, also one made up to do harm. So the argument has to be a disk (`hibernation::named_device`), what is read of a
//! system is only what `hibernation` allows, and the mounts are made where no other program sees them (`apart`). Whoever asks can also
//! stop this program for a while between any two of its steps: nothing here may be safe only because it is quick.
//!
//! The answer comes within `LIMIT`, whatever a disk does. A process that waits for a disk which does not answer cannot be ended,
//! not even by itself, so another one does the looking, and `within` waits for that no longer than the limit. With that one ends all
//! that it has started: it is the first process of a PID namespace.

use crate::boot::fstab_fields;
use crate::boot_keeper;
use crate::crypttab;
use crate::hibernation::{self, Blind, Found, Mounted, Named, Seen, System};
use crate::py;
use crate::sh;
use serde_json::Value;
use std::collections::HashSet;
use std::io::{Error, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

const DOC: &str = include_str!("doc/labyrinth-hibernated.txt");

/// The desktop waits for 15 seconds.
const LIMIT: Duration = Duration::from_secs(9);

#[derive(Clone, Debug, PartialEq, Eq)]
enum Answer {
    Nothing,
    Image(String),
    Unknown(String),
    Other,
}

impl Answer {
    /// What is printed: the word, and why on a line of its own. A name in it comes from the disk, so it may hold anything.
    fn text(&self) -> String {
        let (word, why) = match self {
            Answer::Nothing => ("none", ""),
            Answer::Image(why) => ("image", why.as_str()),
            Answer::Unknown(why) => ("unknown", why.as_str()),
            Answer::Other => ("other", ""),
        };
        let plain: String = why.chars().map(|c| if c.is_control() { ' ' } else { c }).take(500).collect();
        [word, &plain].iter().filter(|l| !l.is_empty()).map(|l| format!("{l}\n")).collect()
    }
}

/// A block device of this computer. What is on more than one disk is in the list once for each of them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Disk {
    device: String,
    kind: String,
    /// the whole disk it is on
    whole: String,
    /// that one can be unplugged
    hotplug: bool,
    /// something is open on it: a partition of a disk, what an encrypted one holds
    open: bool,
    /// it is what an encrypted disk holds
    inner: bool,
    /// the device that it is on; "" for a whole disk
    under: String,
    /// udev's links for its UUID, label and so on, of which another disk may have some too
    links: Vec<String>,
}

impl Disk {
    /// One file system may be on both: they are the same, or two of the disks of one btrfs. These have its UUID in common, but so have a
    /// disk and its copy. The same label or partition name says nothing (each Labyrinth's btrfs has the same).
    fn shares(&self, other: &Disk) -> bool {
        let uuid = |l: &&String| l.starts_with("/dev/disk/by-uuid/");
        let both = self.kind == "btrfs" && other.kind == "btrfs";
        self.device == other.device || both && self.links.iter().filter(uuid).any(|l| other.links.contains(l))
    }
}

/// What a KIND is that holds other disks, which are there once it is open.
fn holder(kind: &str) -> Option<&'static str> {
    match kind {
        "crypto_LUKS" => Some("encrypted"),
        "LVM2_member" => Some("part of an LVM"),
        "linux_raid_member" => Some("part of a RAID"),
        _ => None,
    }
}

/// What the kernel's names for one kind of disk begin with. Which number or letter comes next may change with every start, and is
/// another one in another system.
const COUNTED: [&str; 5] = ["/dev/sd", "/dev/nvme", "/dev/mmcblk", "/dev/vd", "/dev/md"];

/// What `answer` asks the computer.
struct Around<'a> {
    /// what a device holds, as blkid names it; "" when that is nothing it knows
    kind: &'a dyn Fn(&str) -> String,
    /// every block device; None when they cannot be listed
    disks: &'a dyn Fn() -> Option<Vec<Disk>>,
    /// how the file system on a device is mounted now
    mounted: &'a dyn Fn(&str) -> Option<Mounted>,
    /// waits until a device answers
    wait: &'a dyn Fn(&str),
    /// the system on a device that holds this kind of file system, whose fstab names devices as this says
    see: &'a dyn Fn(&str, &str, Named) -> Seen,
    /// the disk or partition that a path in an fstab leads to
    device: &'a dyn Fn(&str) -> Option<String>,
    /// the ID of the running system
    id: Option<String>,
}

impl Around<'_> {
    /// SYSTEM is one of ours: Labyrinth, or the system this runs in.
    fn ours(&self, system: &System) -> bool {
        system.id.as_deref() == Some("labyrinth") || (system.id.is_some() && system.id == self.id)
    }

    /// The disks or partitions among DISKS that SPEC, the first field of a line in an fstab, may mean.
    fn leads(&self, spec: &str, disks: &[Disk]) -> Vec<String> {
        let Some(link) = hibernation::udev_link(spec) else { return vec![] };
        let mut all: Vec<String> = disks.iter().filter(|d| d.links.contains(&link)).map(|d| d.device.clone()).collect();
        all.sort();
        all.dedup();
        if all.is_empty() {
            all.extend((self.device)(&link));
        }
        all
    }

    /// The same for SPEC in the fstab of another system. What that calls /dev/mapper/NAME is what LINE of its own crypttab opens under this
    /// name: every Labyrinth has the same names, so the one of this name that is open here may be the running system's.
    fn means(&self, spec: &str, line: Option<&crypttab::Line>, disks: &[Disk]) -> Vec<String> {
        let Some(line) = line else { return self.leads(spec, disks) };
        let encrypted = self.leads(&line.device, disks);
        let mut all: Vec<String> = vec![];
        // (cryptsetup puts a device of its own between the two for some kinds of encryption: each of them)
        while let Some(d) =
            disks.iter().find(|d| d.inner && !all.contains(&d.device) && (encrypted.contains(&d.under) || all.contains(&d.under)))
        {
            all.push(d.device.clone());
        }
        all
    }

    /// The system on DEVICE, one of DISKS, which holds this KIND of file system.
    fn system(&self, device: &str, kind: &str, disks: &[Disk]) -> Seen {
        // (a btrfs over several disks is mounted from one of them, and in the middle of that the kernel reads the others)
        let own = disks.iter().find(|d| d.device == device);
        disks.iter().filter(|d| own.is_some_and(|own| d.shares(own))).for_each(|d| (self.wait)(&d.device));
        (self.see)(device, kind, &|spec, line| self.means(spec, line, disks))
    }

    /// Where SYSTEM mounts OWN, one of DISKS, by its fstab.
    fn place(&self, system: &System, own: &Disk, disks: &[Disk]) -> Place {
        let mounts: Vec<Vec<String>> = fstab_fields(&system.fstab).filter(|f| f.get(2).is_none_or(|t| t != "swap")).collect();
        // its name for the disk that it is on itself: OWN is another one
        let root = mounts.iter().find(|f| f[1] == "/").map(|f| &f[0]);
        let mut perhaps = Place::Nowhere;
        for f in &mounts {
            let line = system.crypttab.get(&f[0]);
            let to = self.means(&f[0], line, disks);
            if to.contains(&own.device) || disks.iter().any(|d| to.contains(&d.device) && d.shares(own)) {
                return Place::At(f[1].clone());
            }
            // (an encrypted one is open under the name that its opener gave it. By its UUID it is known all the same)
            let known = line.is_some_and(|l| l.device.starts_with("UUID="));
            let renamed = own.inner && f[0].starts_with("/dev/mapper/") && !known
                || COUNTED.iter().any(|kind| f[0].starts_with(kind) && own.device.starts_with(kind));
            // (what a line for /dev/sda3 leads to is on today's sda3)
            let counted = line.is_some_and(|l| COUNTED.iter().any(|kind| l.device.starts_with(kind)));
            if (to.is_empty() || counted) && renamed && Some(&f[0]) != root && perhaps == Place::Nowhere {
                perhaps = Place::Perhaps(f[1].clone());
            }
        }
        perhaps
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Place {
    Nowhere,
    /// it may be there, under another name
    Perhaps(String),
    At(String),
}

/// What to say about DEVICE by the system on it.
fn by_itself(device: &str, kind: &str, disks: &[Disk], around: &Around) -> Answer {
    if hibernation::looking(kind).is_none() {
        return Answer::Other;
    }
    match around.system(device, kind, disks) {
        Err(blind) => Answer::Unknown(blind.why()),
        Ok(None) => Answer::Other,
        // whoever's system it is
        Ok(Some(System { found: Found::Image(area, _), .. })) => {
            Answer::Image(format!("the system on it is hibernated: {area} has an image of everything that was open"))
        }
        Ok(Some(System { found: Found::Unknown(why), .. })) => {
            Answer::Unknown(format!("can't check whether the system on it is hibernated: {why}"))
        }
        Ok(Some(s)) if !around.ours(&s) => Answer::Other,
        Ok(Some(_)) => Answer::Nothing,
    }
}

/// Whether a hibernated system has DEVICE open.
fn answer(device: &str, around: &Around) -> Answer {
    let Some(disks) = (around.disks)() else {
        return Answer::Unknown("can't list your computer's disks".into());
    };
    let on: Vec<&Disk> = disks.iter().filter(|d| d.device == device).collect();
    let unlisted = Disk { device: device.into(), ..Disk::default() };
    let own = on.first().copied().unwrap_or(&unlisted);
    if (around.mounted)(device).is_some() {
        return Answer::Unknown("it's mounted already, and it can only be checked before that".into());
    }
    let kind = (around.kind)(device);
    if kind.is_empty() {
        return Answer::Unknown("can't tell what's on it".into());
    }
    if let Some(what) = holder(&kind) {
        return Answer::Unknown(format!("it's {what}, so what's in it can only be checked separately, once it's open"));
    }
    let itself = by_itself(device, &kind, &disks, around);
    if matches!(itself, Answer::Image(_)) {
        return itself;
    }
    // (what is on two disks is in the list twice, and is looked at when it is met first)
    let beside = |d: &Disk| disks.iter().any(|x| x.device == d.device && on.iter().any(|o| o.whole == x.whole));
    let hotplug = !on.is_empty() && on.iter().all(|o| o.hotplug);
    let mut doubt = None;
    let mut seen = HashSet::from([device]);
    for d in disks.iter().filter(|d| beside(d) || !hotplug) {
        if let Some(what) = holder(&d.kind).filter(|_| !d.open && beside(d)) {
            doubt.get_or_insert(format!("a hibernated system in {}, which is {what} and not open, might be using it", d.device));
        }
        if hibernation::looking(&d.kind).is_none() || !seen.insert(&d.device) || (around.mounted)(&d.device) == Some(Mounted::Writing) {
            continue;
        }
        let system = match around.system(&d.device, &d.kind, &disks) {
            Ok(Some(system)) => system,
            Ok(None) => continue,
            Err(blind) => {
                // (what is wrong with another disk says nothing about this one)
                if beside(d) || matches!(blind, Blind::Here(_)) {
                    let why = blind.why();
                    doubt.get_or_insert(format!("a hibernated system on {} might be using it, but that can't be checked: {why}", d.device));
                }
                continue;
            }
        };
        let place = around.place(&system, own, &disks);
        match (&system.found, place) {
            (Found::Nothing, _) | (_, Place::Nowhere) => {}
            (Found::Image(..), Place::At(place)) => {
                return Answer::Image(format!("the system on {} is hibernated and uses it as {place}", d.device))
            }
            (Found::Image(..), Place::Perhaps(place)) => {
                doubt.get_or_insert(format!(
                    "the system on {} is hibernated and might be using it as {place}, under another name",
                    d.device
                ));
            }
            (Found::Unknown(why), Place::At(place) | Place::Perhaps(place)) => {
                doubt.get_or_insert(format!(
                    "can't check whether the system on {}, which mounts it as {place}, is hibernated: {why}",
                    d.device
                ));
            }
        }
    }
    match (itself, doubt) {
        (Answer::Unknown(why), _) | (_, Some(why)) => Answer::Unknown(why),
        (itself, None) => itself,
    }
}

/// (NAME, which is not read, makes lsblk list what is on a disk under that disk; without it a partition stands beside its disk.)
const LSBLK: [&str; 5] = ["lsblk", "-J", "-p", "-o", "NAME,KNAME,FSTYPE,TYPE,HOTPLUG,RM,TRAN,UUID,LABEL,PARTUUID,PARTLABEL"];

/// The block devices in what `LSBLK` printed; None when that is no such list.
fn disks(json: &str) -> Option<Vec<Disk>> {
    fn walk(v: &Value, on: Option<(&str, bool)>, under: &str, out: &mut Vec<Disk>) {
        let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default();
        let is = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or_default();
        let device = text("kname");
        // (HOTPLUG alone is false for a stick in a port of which the computer does not say that things can be plugged into it, and for
        // what an encrypted stick holds)
        let (whole, hotplug) = on.unwrap_or((device, is("hotplug") || is("rm") || text("tran") == "usb"));
        let children = v.get("children").and_then(Value::as_array);
        let link = |tag: &str| boot_keeper::device(&format!("{}={}", tag.to_uppercase(), text(tag)));
        out.push(Disk {
            device: device.into(),
            kind: text("fstype").into(),
            whole: whole.into(),
            hotplug,
            open: children.is_some_and(|c| !c.is_empty()),
            inner: text("type") == "crypt",
            under: under.into(),
            links: ["uuid", "label", "partuuid", "partlabel"].into_iter().filter_map(link).collect(),
        });
        children.into_iter().flatten().for_each(|c| walk(c, Some((whole, hotplug)), device, out));
    }
    let mut out = vec![];
    let list: Value = serde_json::from_str(json).ok()?;
    list.get("blockdevices")?.as_array()?.iter().for_each(|d| walk(d, None, "", &mut out));
    Some(out)
}

/// Where this program mounts, in its own mounts only: a folder that is always there and that none of the programs it starts needs.
const ROOM: &str = "/mnt";

/// From here on this program has mounts of its own: what it mounts is seen by no other program and goes when it ends, however it ends,
/// with the folders for that (`ROOM`). What is unmounted elsewhere goes here too, so that no disk stays busy because of it. And the
/// next process that it starts is the first one of a PID namespace: all that this one starts ends with it.
fn apart() -> std::io::Result<()> {
    let (none, tmpfs) = (std::ptr::null(), c"tmpfs".as_ptr());
    let room = std::ffi::CString::new(ROOM)?;
    let ok = unsafe {
        libc::unshare(libc::CLONE_NEWNS | libc::CLONE_NEWPID) == 0
            && libc::mount(none, c"/".as_ptr(), none, libc::MS_REC | libc::MS_SLAVE, std::ptr::null()) == 0
            && libc::mount(
                tmpfs,
                room.as_ptr(),
                tmpfs,
                libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
                c"mode=700,size=1m".as_ptr().cast(),
            ) == 0
    };
    if ok {
        Ok(())
    } else {
        Err(Error::last_os_error())
    }
}

/// What WORKER prints, which is an answer; when it has not ended after LIMIT, or ends without one, that it cannot be said. Whatever
/// WORKER still waits for then, nobody waits for it here.
fn within(worker: &mut Command, limit: Duration) -> String {
    let cannot = |why: String| Answer::Unknown(why).text();
    let mut worker = match worker.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() {
        Ok(w) => w,
        Err(e) => return cannot(format!("the check couldn't be started: {e}")),
    };
    let (tell, told) = mpsc::channel();
    let out = worker.stdout.take();
    std::thread::spawn(move || {
        let mut text = String::new();
        let read = out.map(|mut o| o.read_to_string(&mut text));
        let _ = tell.send(if matches!(read, Some(Ok(_))) { text } else { String::new() });
    });
    match told.recv_timeout(limit) {
        Ok(text) if ["none\n", "image\n", "unknown\n", "other\n"].iter().any(|w| text.starts_with(w)) => text,
        Ok(_) => cannot("the check ended without an answer".into()),
        Err(_) => {
            let _ = worker.kill();
            cannot(format!("a disk didn't respond within {} seconds", limit.as_secs()))
        }
    }
}

/// The look at DEVICE, done here.
fn look(device: &str) -> Answer {
    // (while another one like this looks at a disk, there is one more device with the same content)
    let listed =
        || Some(disks(&sh::output(&LSBLK))?.into_iter().filter(|d| d.device == device || !hibernation::is_shield(&d.device)).collect());
    let around = Around {
        kind: &|d| {
            hibernation::wait_for(d);
            sh::output(&["blkid", "-p", "-o", "value", "-s", "TYPE", d])
        },
        disks: &listed,
        mounted: &hibernation::mounted,
        wait: &hibernation::wait_for,
        see: &|d, kind, named| hibernation::see(d, kind, ROOM, named),
        device: &hibernation::named_device,
        id: crate::boot::os_id("").ok(),
    };
    answer(device, &around)
}

/// Set for the process that does the looking. pkexec takes it out of what its caller has set, so nobody gets a look without a limit.
const LOOK: &str = "LABYRINTH_HIBERNATED_LOOK";

/// The process that does the looking: it prints the answer about DEVICE.
fn looks(device: &str) {
    let cannot = |e: Error| print!("{}", Answer::Unknown(format!("couldn't set up private mounts to check it: {e}")).text());
    if let Err(e) = apart() {
        return cannot(e);
    }
    let above = match this_one() {
        Ok(above) => above,
        Err(e) => return cannot(e),
    };
    match unsafe { libc::fork() } {
        -1 => cannot(Error::last_os_error()),
        0 => {
            end_with(&above);
            print!("{}", look(device).text());
        }
        first => {
            while unsafe { libc::waitpid(first, std::ptr::null_mut(), 0) } == -1
                && Error::last_os_error().raw_os_error() == Some(libc::EINTR)
            {}
        }
    }
}

/// This process, for `end_with` in one that it starts.
fn this_one() -> std::io::Result<OwnedFd> {
    match unsafe { libc::syscall(libc::SYS_pidfd_open, libc::getpid(), 0) } {
        -1 => Err(Error::last_os_error()),
        fd => Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) }),
    }
}

/// This process is killed when ABOVE, the one that started it, ends, and ends here when that has ended already.
fn end_with(above: &OwnedFd) {
    unsafe {
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
        if libc::poll(&mut libc::pollfd { fd: above.as_raw_fd(), events: libc::POLLIN, revents: 0 }, 1, 0) != 0 {
            libc::_exit(1);
        }
    }
}

pub fn main(args: &[String]) -> i32 {
    sh::set_prog("labyrinth-hibernated");
    let device = match args {
        [h] if h == "-h" || h == "--help" => {
            print!("{DOC}");
            return 0;
        }
        [device] if !device.starts_with('-') => device,
        _ => {
            eprint!("{DOC}");
            return 2;
        }
    };
    if py::geteuid() != 0 {
        eprintln!("labyrinth-hibernated: needs root (run it with pkexec)");
        return 2;
    }
    // the same words whatever it is, or whether it is there: who asks may not be allowed to know
    let Some(device) = hibernation::named_device(device) else {
        eprintln!("labyrinth-hibernated: {device} isn't a disk or partition");
        return 2;
    };
    // Who starts this may have told the kernel not to keep its processes' exit codes, and that goes on to every program from here: each
    // mount would count as failed.
    unsafe { libc::signal(libc::SIGCHLD, libc::SIG_DFL) };
    if std::env::var_os(LOOK).is_some() {
        looks(&device);
        return 0;
    }
    let mut worker = Command::new("/proc/self/exe");
    let above = this_one();
    unsafe {
        worker.arg(&device).env(LOOK, "1").pre_exec(move || {
            // Ctrl+Z would stop it in the middle, with the disk mounted
            libc::setsid();
            end_with(above.as_ref().map_err(|e| Error::from(e.kind()))?);
            Ok(())
        });
    }
    print!("{}", within(&mut worker, LIMIT));
    0
}

#[cfg(test)]
mod tests;
