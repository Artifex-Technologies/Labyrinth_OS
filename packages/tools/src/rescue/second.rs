//! The rescue's part for a boot partition whose first sector is damaged (boot/second.rs finds the copy and judges it): what is said, the
//! question, and the order. What is there is kept in a file of the system before anything is written, and only that one sector is.

use super::*;
use crate::boot::second::{self, Second};

/// What the damaged sector is kept as in the system, with the time behind it.
const KEPT: &str = "/var/lib/labyrinth/boot-first-sector";

impl Session<'_> {
    /// The partition that the system has at E, where lsblk knows of no file system with that name (FOUND: it is named by something else
    /// than its file system, and has none that lsblk knows). None: it is as it was (said why).
    pub(super) fn first_sector(&mut self, t: &Target, e: &Entry, found: Option<Dev>, repair: bool) -> Res<Option<Dev>> {
        let world = self.sys.world();
        let w = &*world;
        let on_disk = |d: &&Dev| d.disk == t.disk && d.kind == "part" && d.fstype.is_empty();
        let kind = |d: &&Dev| [ESP_TYPE, BOOT_TYPE].contains(&d.parttype.as_str());
        if let Some(d) = found.as_ref().filter(|d| w.read(&d.name, 0, 512).is_ok_and(|first| second::tells(&first))) {
            // (lsblk may know of no file system for other reasons: the mount says what is wrong)
            return Ok(Some(d.clone()));
        }
        let without: Vec<Dev> = match &found {
            Some(d) => vec![d.clone()],
            None => self.devs.iter().filter(on_disk).filter(kind).cloned().collect(),
        };
        let named = |s: &Second| match e.spec.split_once('=').map(|(by, name)| (by, name.trim_matches('"'))) {
            Some(("UUID", id)) => id.eq_ignore_ascii_case(&s.id),
            Some(("LABEL", label)) => !label.is_empty() && label == s.label,
            _ => false,
        };
        let copy = |d: &Dev| w.partition(&d.partuuid).and_then(|p| second::find(w, &p));
        let (mut fits, mut why) = (vec![], vec![]);
        for d in without {
            match copy(&d) {
                Ok(s) if found.is_some() || named(&s) => fits.push((d, s)),
                Ok(s) => why.push(format!(
                    "{} has no file system that can be mounted; the second copy of its first sector has the ID {}, which doesn't match",
                    d.name, s.id
                )),
                Err(e) => why.push(format!("{} has no file system that can be mounted, and {e}", d.name)),
            }
        }
        let (d, s) = match (fits.pop(), fits.is_empty()) {
            (Some(one), true) => one,
            _ => {
                match &found {
                    None => self.say(&format!("{} ({}) isn't on your computer: not mounted", e.dir, e.spec)),
                    Some(_) => self.say(&format!("{} ({}) can't be mounted", e.dir, e.spec)),
                }
                why.iter().for_each(|l| self.say(&format!("  {l}")));
                return Ok(None);
            }
        };
        self.say(&format!("{} ({}) can't be mounted: its first sector, which says how the file system is laid out, is", e.dir, d.name));
        self.say("damaged. These are the differences from the second copy of that sector, which the file system has:");
        s.differs().iter().for_each(|l| self.say(&format!("    {l}")));
        self.say(&format!("The copy is complete, its ID is {}, and the file system's tables are where it says.", s.id));
        if !repair {
            self.say("The boot loader's repair can put it back.");
            return Ok(None);
        }
        if self.sys.in_use(&d.name) {
            self.say(&format!("{} is in use. For this repair, start your computer from the Labyrinth USB stick.", d.name));
            return Ok(None);
        }
        let kept = format!("{KEPT}-{}", sh::date("%Y-%m-%d-%H%M%S"));
        self.say("The rescue can replace the first sector with the copy. It writes nothing else there. The file check runs afterwards.");
        self.say(&format!("The sector that's there now is kept in the system as {kept}."));
        let nothing = format!("Nothing on {} was changed.", e.dir);
        if !self.yes(&format!("Put the first sector of {} back?", e.dir))? {
            self.say(&nothing);
            return Ok(None);
        }
        // (a disk may have come back under another name while the question stood there)
        let now = w.partition(&d.partuuid).and_then(|p| Ok((second::find(w, &p)? == s).then_some(p.device)));
        let done = match now {
            Err(e) => Err(e),
            Ok(None) => Err(format!("{} isn't the same as it was a moment ago", d.name)),
            Ok(Some(device)) => {
                let aside = self.sys.write(&format!("{ROOT}{kept}"), &s.first);
                aside.and_then(|()| w.begin_with(&device, &s.data).map_err(|e| format!("can't write to {device}: {e}")))
            }
        };
        if let Err(why) = done {
            self.say(&format!("Couldn't put the first sector of {} back: {why}.", e.dir));
            return Ok(None);
        }
        self.sys.read(&v(&["udevadm", "settle"]));
        self.devs = self.lsblk();
        self.check()?;
        match own(&self.named(&e.spec), t).filter(|new| new.disk == t.disk && new.fstype == "vfat") {
            Some(new) => {
                self.say(&format!("The first sector of {} is back.", e.dir));
                Ok(Some(new))
            }
            None => {
                self.say(&format!("The first sector of {} was written, but {} still can't be found.", e.dir, e.spec));
                Ok(None)
            }
        }
    }
}
