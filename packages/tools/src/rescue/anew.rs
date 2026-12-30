//! The rescue's part of a new file system for a /boot whose damage the file check cannot repair (boot/anew.rs does the work): what is
//! said and asked, and in which order. Until the last question nothing on the partition has changed; after it Ctrl+C waits until the files
//! are back, for a rescue that stops there leaves a computer that does not start.
//!
//! A copy that counts (`state`) is looked for before the session's first question about the system: while there is one, what is on /boot may
//! be sound and nearly empty, so nothing else is offered before its files are back.

use super::*;
use crate::boot::anew::{self, Copied, Kept, Which, COPY};

/// Where the btrfs' top and the partition are mounted.
const TOP: &str = "/run/labyrinth-rescue/top";
const PART: &str = "/run/labyrinth-rescue/boot";
/// More names than this are counted.
const NAMES: usize = 20;

/// What the file check found that it cannot repair.
pub struct Damage {
    pub why: String,
    /// what it was looking at when it gave up (`anew::gave_up_at`)
    at: Option<String>,
    /// it did not come to its end
    no_end: bool,
}

impl Damage {
    pub(super) fn no_end(device: &str) -> Damage {
        Damage { why: fat::judge(device, fat::NO_END, "").unwrap_err(), at: None, no_end: true }
    }
}

fn top_mount(dev: &str, how: &str) -> Vec<String> {
    v(&["mount", "-o", &format!("{how},subvolid=5,nosuid,nodev,noexec"), dev, TOP])
}

impl Session<'_> {
    /// The damage on DEVICE that is still there after the file check has repaired what it can. When the check cannot be made that is said,
    /// and it counts as none: nothing is known.
    pub(super) fn damage(&mut self, device: &str) -> Option<Damage> {
        let (code, said) = self.sys.check(device, "-n");
        let why = fat::judge(device, code, &said).err()?;
        if code == fat::NO_END {
            return Some(Damage::no_end(device));
        }
        if code > 1 {
            self.say(&format!("  the file check could not be made ({why}): files on {device} may still be damaged"));
            return None;
        }
        let (code, said) = self.sys.check(device, "-nl");
        Some(Damage { why, at: anew::gave_up_at(&said).map(String::from), no_end: code == fat::NO_END })
    }

    fn names(&mut self, names: &[String]) {
        for n in names.iter().take(NAMES) {
            self.sys.say(&format!("    {n}"));
        }
        if names.len() > NAMES {
            self.say(&format!("    and {} more", names.len() - NAMES));
        }
    }

    /// The boot partition D, which the system has at E, made anew, after a yes. The partition as lsblk has it then; None: it is as it was
    /// (said why).
    pub(super) fn make_anew(&mut self, t: &Target, e: &Entry, d: &Dev, damage: &Damage) -> Res<Option<Dev>> {
        let mark = self.undo.len();
        let done = self.try_anew(t, e, d, damage);
        self.unwind(mark);
        if !done? {
            return Ok(None);
        }
        self.sys.read(&v(&["udevadm", "settle"]));
        self.devs = self.lsblk();
        match resolve(&self.devs, &e.spec) {
            Some(new) if new.disk == t.disk => Ok(Some(new.clone())),
            _ => self.die(&format!("the file system of {} is new, but {} is not found any more", e.dir, e.spec)),
        }
    }

    fn try_anew(&mut self, t: &Target, e: &Entry, d: &Dev, damage: &Damage) -> Res<bool> {
        let (dir, dev, world) = (&e.dir, t.dev(), self.sys.world());
        let w = &*world;
        self.say(&format!("{dir} ({}) has damage that the file check cannot repair: {}", d.name, damage.why));
        if damage.why.contains(" bytes at ") {
            self.say("The disk did not give back what was asked of it. It may be failing: save your own files from it first.");
        }
        if d.partuuid.is_empty() {
            self.say("The rescue cannot make its file system new: the partition has no PARTUUID by which a later start would find it.");
            return Ok(false);
        }
        self.dir(BASE)?;
        self.dir(TOP)?;
        self.dir(PART)?;
        if let Err(why) = w.mount(&d.name, PART, false) {
            self.say(&format!("It cannot be mounted ({why}), so its files cannot be kept, and the rescue does not make it new."));
            self.say("docs/RESCUE.md in the Labyrinth OS repository says what can be done by hand.");
            return Ok(false);
        }
        let there = w.list(&format!("{PART}/EFI")).unwrap_or_default();
        let others = boot::others(there.into_iter().map(|e| e.name).collect(), &["BOOT", "systemd", "Linux", LOADER_ID]);
        if let Err(why) = w.umount(PART) {
            return self.die(&why);
        }
        self.say("The rescue can make its file system new and keep the files:");
        self.say(&format!("    copy all files from it to the system's own disk, {dev}, and read the copy again"));
        self.say(&format!("    mkfs.fat on {}, with the same ID, name and layout", d.name));
        self.say("    write all files back, read each one again, and check the new file system");
        if !others.is_empty() {
            self.say(&format!("Files of other systems on it are kept in the same way: {}.", others.join(", ")));
        }
        self.say("This can take some minutes. Please leave the computer on and the stick in. If the power goes all the same, start this");
        self.say("stick again: the rescue goes on from the copy.");
        let nothing = format!("Nothing on {dir} was changed.");
        if !self.yes(&format!("Make the file system of {dir} new?"))? {
            self.say(&nothing);
            return Ok(false);
        }
        let copied = match self.copied(w, e, d, &dev, damage, &others) {
            Ok(Some(copied)) => copied,
            no => {
                self.say(&nothing);
                return no.map(|_| false);
            }
        };
        let kept = copied.kept;
        if let Err(why) = anew::commit(w, TOP, &kept) {
            return self.die(&format!("{why}. {nothing}"));
        }
        self.put_back(w, &kept, &dev, true)?;
        Ok(true)
    }

    /// The files copied off, and a yes when something is not in the copy. None or Err: there is no copy, and the partition is as it was.
    fn copied(&mut self, w: &dyn World, e: &Entry, d: &Dev, dev: &str, damage: &Damage, others: &[String]) -> Res<Option<Copied>> {
        if !self.mount(top_mount(dev, "rw"))? {
            return Ok(None);
        }
        self.say(&format!("  copying the files of {} and reading the copy again", e.dir));
        let when = sh::date("%Y-%m-%d %H:%M");
        let which = Which { when: &when, dir: &e.dir, partuuid: &d.partuuid, label: &d.label };
        let copied = match anew::copy_off(w, TOP, PART, &which) {
            Ok(copied) => copied,
            Err(why) => {
                self.check()?;
                self.say(&format!("The file system of {} cannot be made new: {why}.", e.dir));
                return Ok(None);
            }
        };
        let mut go = self.agreed(&copied, damage, others);
        if matches!(go, Ok(true)) && self.sys.in_use(&d.name) {
            self.say(&format!("{} is in use now.", d.name));
            go = Ok(false);
        }
        if !matches!(go, Ok(true)) {
            if let Err(why) = anew::drop_copy(w, TOP) {
                self.say(&why);
            }
        }
        go.map(|go| go.then_some(copied))
    }

    /// Whether to go on although something is not in the copy.
    fn agreed(&mut self, copied: &Copied, damage: &Damage, others: &[String]) -> Res<bool> {
        let kept = &copied.kept;
        // (it names a file or a folder, a short name in capitals; what is neither in the copy nor among the unread files cannot be told,
        // and counts as a folder)
        let is_file = |at: &String| kept.files.iter().map(|f| &f.name).chain(&kept.unread).any(|f| f.eq_ignore_ascii_case(at));
        let folder = damage.at.as_ref().filter(|at| !is_file(at));
        let hidden = copied.hidden.map(|clusters| clusters * kept.fat.sector * kept.fat.cluster).filter(|bytes| *bytes > 0);
        if kept.unread.is_empty() && folder.is_none() && hidden.is_none() && !damage.no_end {
            return Ok(true);
        }
        if !kept.unread.is_empty() {
            self.say("These are damaged and are not in the copy (a name with a / at its end is a whole folder):");
            self.names(&kept.unread);
        }
        if let Some(at) = folder {
            let at = if at.is_empty() { "at the top" } else { at };
            self.say(&format!("The folder {at} is damaged. Files in it may be missing here, and nobody can say which."));
        }
        if damage.no_end {
            self.say(
                "The file check did not get past the damage. When a folder is damaged, files in it may be missing here, and nobody can",
            );
            self.say("say which.");
        }
        if let Some(bytes) = hidden {
            let much = if bytes < 1 << 20 { format!("{} KiB", bytes >> 10) } else { format!("{} MiB", bytes >> 20) };
            self.say(&format!(
                "{much} on the partition belong to no file that can be found: a rest of a write that was cut short, or files"
            ));
            self.say("that a damaged folder no longer names.");
        }
        self.say("The repair makes what Labyrinth OS itself starts with again right after this. Files of another system, or your own, it");
        self.say("cannot make.");
        if others.iter().any(|o| o.eq_ignore_ascii_case("Microsoft")) {
            self.say(
                "Windows' own programs may be able to save more. docs/RESCUE.md in the Labyrinth OS repository says how to try that first.",
            );
        }
        self.say("Nothing on the partition is changed yet. What is not in the copy is gone after the next step.");
        self.yes("Go on without it?")
    }

    /// mkfs.fat and the files back. What fails here stops the session: the copy still counts, and no other step may run before it is back.
    fn put_back(&mut self, w: &dyn World, kept: &Kept, dev: &str, fresh: bool) -> Res<()> {
        self.say("From here on Ctrl+C waits until the files are back.");
        if let Err(why) = anew::renew(w, TOP, PART, kept, fresh) {
            self.sys.warn(&format!("labyrinth-rescue: {why}"));
            self.say(&format!("The files of {} are safe in the folder {COPY} at the top of the btrfs on {dev}. Please do not", kept.dir));
            self.say("delete it. Start the rescue again to go on. When it fails again, the disk may be failing.");
            return Err(1);
        }
        self.say(&format!("The file system of {} is new, and {} files are back.", kept.dir, kept.files.len()));
        if !kept.unread.is_empty() {
            self.say("Not back, since they were damaged:");
            self.names(&kept.unread);
        }
        self.check()
    }

    /// Before anything else: a run before this one that was cut short has left a copy that counts. It is gone on with, or the session stops.
    pub(super) fn unfinished(&mut self, t: &Target, dev: &str) -> Res<()> {
        let mark = self.undo.len();
        let done = self.go_on(t, dev);
        self.unwind(mark);
        done
    }

    fn go_on(&mut self, t: &Target, dev: &str) -> Res<()> {
        let world = self.sys.world();
        let w = &*world;
        self.dir(BASE)?;
        self.dir(TOP)?;
        let mark = self.undo.len();
        if !self.mount(top_mount(dev, "ro"))? {
            // (the steps after this say what is wrong with it)
            return Ok(());
        }
        let mut kept = match anew::unfinished(w, TOP) {
            Ok(None) => return Ok(()),
            Ok(Some(kept)) => kept,
            Err(why) => {
                self.say(&format!(
                    "The folder {COPY} at the top of the btrfs on {dev} has files of a boot partition: a repair was cut short."
                ));
                return self.die(&format!("{why}. Please do not delete the folder; stopped, nothing was changed"));
            }
        };
        let stopped = format!("stopped; the files of {} stay in the folder {COPY} at the top of the btrfs on {dev}", kept.dir);
        self.say(&format!("A repair of {} was cut short on {}, after its files were copied.", kept.dir, kept.when));
        let device = match w.partition(&kept.partuuid) {
            Ok(p) => p.device,
            Err(why) => return self.die(&format!("{why}; {stopped}")),
        };
        if !self.devs.iter().any(|d| d.name == device && d.disk == t.disk) {
            return self.die(&format!("{device} is not on the disk of the system; {stopped}"));
        }
        if self.sys.in_use(&device) {
            return self.die(&format!("{device} is in use. Start the computer from the Labyrinth USB stick for this repair; {stopped}"));
        }
        self.unwind(mark);
        self.dir(PART)?;
        if !self.mount(top_mount(dev, "rw"))? {
            return self.die(&stopped);
        }
        match anew::is_back(w, PART, &kept) {
            Err(why) => return self.die(&format!("{why}; {stopped}")),
            Ok(true) => {
                self.say(&format!("All of them are back on {}, so the copy is deleted.", kept.dir));
                return match anew::drop_copy(w, TOP) {
                    Ok(()) => Ok(()),
                    Err(why) => self.die(&why),
                };
            }
            Ok(false) => {}
        }
        self.say("  reading the copy");
        let (unread, damaged) = (kept.unread.clone(), anew::check_copy(w, TOP, &mut kept));
        self.check()?;
        self.say(&format!(
            "The rescue goes on from it: it makes the file system of {device} new and writes {} files back. What is on",
            kept.files.len()
        ));
        self.say("it now is replaced.");
        if !unread.is_empty() {
            self.say("These were damaged when the copy was made, and are not in it:");
            self.names(&unread);
        }
        if !damaged.is_empty() {
            self.say("These files of the copy are damaged now, so they do not come back:");
            self.names(&damaged);
        }
        if !self.yes("Go on with it?")? {
            return self.die(&stopped);
        }
        self.put_back(w, &kept, dev, false)?;
        self.sys.read(&v(&["udevadm", "settle"]));
        self.devs = self.lsblk();
        Ok(())
    }
}
