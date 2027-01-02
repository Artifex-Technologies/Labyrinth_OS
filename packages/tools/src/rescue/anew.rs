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
            self.say(&format!("  couldn't run the file check ({why}): files on {device} might still be damaged"));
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
        match own(&self.named(&e.spec), t) {
            Some(new) if new.disk == t.disk => Ok(Some(new)),
            _ => self.die(&format!("{} has a new file system, but {} can't be found anymore", e.dir, e.spec)),
        }
    }

    fn try_anew(&mut self, t: &Target, e: &Entry, d: &Dev, damage: &Damage) -> Res<bool> {
        let (dir, dev, world) = (&e.dir, t.dev(), self.sys.world());
        let w = &*world;
        self.say(&format!("{dir} ({}) has damage that the file check can't repair: {}", d.name, damage.why));
        if damage.why.contains(" bytes at ") {
            self.say("Some of the disk can't be read. It might be failing: save your own files from it first.");
        }
        if d.partuuid.is_empty() {
            self.say(
                "The rescue can't create a new file system there: the partition has no PARTUUID, so it couldn't be found again later.",
            );
            return Ok(false);
        }
        self.dir(BASE)?;
        self.dir(TOP)?;
        self.dir(PART)?;
        if let Err(why) = w.mount(&d.name, PART, false) {
            self.say(&format!(
                "It can't be mounted ({why}), so its files can't be kept, and the rescue doesn't create a new file system \
                               there."
            ));
            self.say("To see what you can do by hand, read docs/RESCUE.md in the Labyrinth OS repository.");
            return Ok(false);
        }
        let there = w.list(&format!("{PART}/EFI")).unwrap_or_default();
        let others = boot::others(there.into_iter().map(|e| e.name).collect(), &["BOOT", "systemd", "Linux", LOADER_ID]);
        if let Err(why) = w.umount(PART) {
            return self.die(&why);
        }
        self.say("The rescue can create a new file system there and keep the files:");
        self.say(&format!("    copy all files from it to the system's own disk, {dev}, and read the copy again"));
        self.say(&format!("    mkfs.fat on {}, with the same ID, name, and layout", d.name));
        self.say("    write all files back, read each one again, and check the new file system");
        if !others.is_empty() {
            self.say(&format!("Files of other systems on it are kept the same way: {}.", others.join(", ")));
        }
        self.say("This can take a few minutes. Leave your computer on and the stick in. If the power goes out anyway, start this");
        self.say("stick again: the rescue continues from the copy.");
        let nothing = format!("Nothing on {dir} was changed.");
        if !self.yes(&format!("Create a new file system on {dir}?"))? {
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
                self.say(&format!("Couldn't create a new file system on {}: {why}.", e.dir));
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
                self.say(&format!("  {why}"));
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
            self.say("These are damaged and aren't in the copy (a name with a / at the end is an entire folder):");
            self.names(&kept.unread);
        }
        if let Some(at) = folder {
            let at = if at.is_empty() { "at the top" } else { at };
            self.say(&format!("The folder {at} is damaged. Files in it might be missing here, and there's no way to tell which."));
        }
        if damage.no_end {
            self.say(
                "The file check didn't get past the damage. If a folder is damaged, files in it might be missing here, and there's no way \
                 to",
            );
            self.say("tell which.");
        }
        if let Some(bytes) = hidden {
            let much = if bytes < 1 << 20 { format!("{} KiB", bytes >> 10) } else { format!("{} MiB", bytes >> 20) };
            self.say(&format!(
                "{much} on the partition doesn't belong to any file that can be found: leftovers of an interrupted write, or files"
            ));
            self.say("that a damaged folder no longer lists.");
        }
        self.say(
            "Right after this, the repair recreates the files that Labyrinth OS itself needs to start. It can't do that for the files \
                  of",
        );
        self.say("another system, or for your own.");
        if others.iter().any(|o| o.eq_ignore_ascii_case("Microsoft")) {
            self.say(
                "Windows' own tools might be able to save more. To try that first, see docs/RESCUE.md in the Labyrinth OS repository.",
            );
        }
        self.say("Nothing on the partition has been changed yet. What isn't in the copy is gone after the next step.");
        self.yes("Continue without it?")
    }

    /// mkfs.fat and the files back. What fails here stops the session: the copy still counts, and no other step may run before it is back.
    fn put_back(&mut self, w: &dyn World, kept: &Kept, dev: &str, fresh: bool) -> Res<()> {
        self.say("From here on, Ctrl+C waits until the files are back.");
        if let Err(why) = anew::renew(w, TOP, PART, kept, fresh) {
            self.sys.warn(&format!("labyrinth-rescue: {why}"));
            self.say(&format!("The files of {} are safe in the folder {COPY} at the top of the btrfs on {dev}. Don't delete", kept.dir));
            self.say("it. Start the rescue again to continue. If it fails again, the disk might be failing.");
            return Err(1);
        }
        self.say(&format!("{} has a new file system, and {} files are back.", kept.dir, kept.files.len()));
        if !kept.unread.is_empty() {
            self.say("These aren't back, because they were damaged:");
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
                    "The folder {COPY} at the top of the btrfs on {dev} has files of a boot partition: a repair was interrupted."
                ));
                return self.die(&format!("{why}. Don't delete the folder; stopped, nothing was changed"));
            }
        };
        let stopped = format!("stopped; the files of {} stay in the folder {COPY} at the top of the btrfs on {dev}", kept.dir);
        self.say(&format!("A repair of {} was interrupted on {}, after its files were copied.", kept.dir, kept.when));
        let device = match w.partition(&kept.partuuid) {
            Ok(p) => p.device,
            Err(why) => return self.die(&format!("{why}; {stopped}")),
        };
        if !self.devs.iter().any(|d| d.name == device && d.disk == t.disk) {
            return self.die(&format!("{device} isn't on the system's disk; {stopped}"));
        }
        if self.sys.in_use(&device) {
            return self.die(&format!("{device} is in use. For this repair, start your computer from the Labyrinth USB stick; {stopped}"));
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
            "The rescue continues from it: it creates a new file system on {device} and writes {} files back. What is on",
            kept.files.len()
        ));
        self.say("it now is replaced.");
        if !unread.is_empty() {
            self.say("These were damaged when the copy was made, so they aren't in it:");
            self.names(&unread);
        }
        if !damaged.is_empty() {
            self.say("These files in the copy are damaged now, so they won't come back:");
            self.names(&damaged);
        }
        if !self.yes("Continue with the repair?")? {
            return self.die(&stopped);
        }
        self.put_back(w, &kept, dev, false)?;
        self.sys.read(&v(&["udevadm", "settle"]));
        self.devs = self.lsblk();
        Ok(())
    }
}
