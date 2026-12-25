//! No older version is in the boot menu while the system is hibernated (`hide`, `show`): one started meanwhile would change the file
//! systems that the hibernated system comes back to. `guard` is for one that starts all the same.
//!
//! labyrinth-boot-menu-hide.service runs `hide` before each of systemd's services that hibernate, and `show` after them. An entry out of
//! the menu has another name (`HIDDEN`), and its image stays where it is. From `hide` to `show` a mark in /run (`HIBERNATING`) keeps `sync`
//! away from the menu, since a snapshot made or deleted at the last moment starts one; `show` has it started afterwards. When the
//! hibernated system was not taken up again, the mark is gone with its memory, and `check`, at each start, has a `sync` bring the
//! entries back; so does any other `sync`, and the rescue and a rollback run one too. Until then the menu has no older version.

use super::*;

/// What the name of an entry ends with that is out of the menu: systemd-boot shows the files that end with .conf only.
pub(super) const HIDDEN: &str = ".hibernated";
/// There from before a hibernation until after it, in memory: a system that comes back has it still, a normal start not.
pub(super) const HIBERNATING: &str = "/run/labyrinth-boot-keeper.hibernating";
/// There when a `sync` was put off meanwhile.
pub(super) const ASKED: &str = "/run/labyrinth-boot-keeper.asked";

/// The name in the menu of the entry NAME, which may be out of it.
pub(super) fn shown(name: &str) -> &str {
    name.strip_suffix(HIDDEN).unwrap_or(name)
}

impl Keeper<'_> {
    /// Whether the system is about to hibernate, or just back from it: a `sync` ends then, and `show` has one started.
    pub(super) fn put_off(&mut self) -> bool {
        let hibernates = |k: &Self| sh::exists(&k.p(HIBERNATING));
        if !hibernates(self) {
            return false;
        }
        if let Err(e) = fs::write(self.p(ASKED), "") {
            self.say(format!("{ASKED}: {e}"));
        }
        // (`show` takes the mark away before it looks whether one was asked for)
        hibernates(self)
    }

    /// The entries of the system ID that are out of the menu (OUT), or those that are in it: the name there and the text of each.
    pub(super) fn own(&self, id: &str, out: bool) -> Vec<(String, String)> {
        let entries = self.p(ENTRIES);
        let own = names(&entries).into_iter().filter(|name| is_entry(shown(name)) && (shown(name) != name) == out);
        own.filter_map(|name| Some((shown(&name).to_string(), ours(id, &name, &format!("{entries}/{name}"))?))).collect()
    }

    /// Each of the ENTRIES (`own`) from the name that ends with FROM to the one that ends with TO. The new names are on the disk
    /// before the old ones go.
    fn renamed(&self, sound: &Sound, entries: &[(String, String)], from: &str, to: &str) -> Result<(), String> {
        let path = |name: &str, end: &str| self.p(&format!("{ENTRIES}/{name}{end}"));
        let mut files = vec![];
        for (name, text) in entries {
            let dest = path(name, to);
            match sound.beside(&dest, &|f| f.write_all(text.as_bytes()).map_err(|e| format!("{dest}: {e}"))) {
                Ok(file) => files.push(file),
                Err(why) => {
                    sound.leave(&files);
                    return Err(why);
                }
            }
        }
        sound.take(&files).map_err(|(why, _)| why)?;
        let old: Vec<String> = entries.iter().map(|(name, _)| path(name, from)).collect();
        sound.retire(&old).map_err(|e| format!("{ENTRIES}: {e}"))
    }

    /// Before the system hibernates: the older versions out of the menu. What cannot be done is said, and the computer hibernates all
    /// the same.
    pub fn hide(&mut self) {
        if session(&self.root, &proc_cmdline(&self.root)) != Session::Main {
            return;
        }
        // (first: a `sync` that runs now ends before its next entry)
        if let Err(e) = fs::write(self.p(HIBERNATING), "") {
            self.say(format!("{HIBERNATING}: {e}"));
        }
        match self.take_out() {
            Ok(0) => {}
            Ok(n) => self.say(format!("{n} entries of older versions are out of the boot menu while the system is hibernated")),
            Err(why) => self.say(format!("the older versions stay in the boot menu while the system is hibernated: {why}")),
        }
    }

    fn take_out(&self) -> Result<usize, String> {
        let id = boot::os_id(&self.root).map_err(|e| format!("the system's ID cannot be read: {e}"))?;
        let _locked = boot::lock(&self.root, &mut || say("waiting for another program that changes /boot"), &|| false)?;
        // (one without content is of a run that was cut short, and the next `sync` takes it away)
        let own: Vec<_> = self.own(&id, false).into_iter().filter(|(_, text)| !text.is_empty()).collect();
        if !own.is_empty() {
            self.renamed(&fat::sound(self.disk, &self.root, boot::BOOT)?, &own, "", HIDDEN)?;
        }
        Ok(own.len())
    }

    /// After a hibernation that ended or failed: the older versions in the menu again. True: a `sync` was put off meanwhile.
    pub fn show(&mut self) -> bool {
        if session(&self.root, &proc_cmdline(&self.root)) != Session::Main {
            return false;
        }
        let _ = fs::remove_file(self.p(HIBERNATING));
        let id = boot::os_id(&self.root).unwrap_or_default();
        // (when `hide` gave up waiting for the lock, this does not wait for it again)
        if !self.own(&id, true).is_empty() {
            match boot::lock(&self.root, &mut || say("waiting for another program that changes /boot"), &|| false) {
                Ok(_locked) => self.bring_back(&id),
                Err(why) => self.say(why),
            }
        }
        fs::remove_file(self.p(ASKED)).is_ok()
    }

    /// The entries of the system ID that are out of the menu in it again. (Another system on the computer may be hibernated just now.)
    pub(super) fn bring_back(&mut self, id: &str) {
        let there = |path: &str| sh::non_empty(&self.p(path));
        // one that was made anew since is the newer one, and none may name an image that is gone
        let (back, old): (Vec<_>, Vec<_>) = self.own(id, true).into_iter().partition(|(name, text)| {
            !there(&format!("{ENTRIES}/{name}"))
                && entry_values(text, "uki").next().is_some_and(|image| there(&format!("{}{image}", boot::BOOT)))
        });
        if back.is_empty() && old.is_empty() {
            return;
        }
        let old: Vec<String> = old.iter().map(|(name, _)| self.p(&format!("{ENTRIES}/{name}{HIDDEN}"))).collect();
        let done = fat::sound(self.disk, &self.root, boot::BOOT).and_then(|sound| {
            self.renamed(&sound, &back, HIDDEN, "")?;
            sound.retire(&old).map_err(|e| format!("{ENTRIES}: {e}"))
        });
        match done {
            Ok(()) if back.is_empty() => {}
            Ok(()) => self.say(format!("{} entries of older versions are back in the boot menu", back.len())),
            Err(why) => self.say(format!("the older versions that a hibernation took out of the boot menu are not all back in it: {why}")),
        }
    }
}
