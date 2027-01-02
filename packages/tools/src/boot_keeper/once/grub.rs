//! The one-time choice on a system that starts through GRUB.
//!
//! GRUB's own (`grub-reboot`) is not one here: GRUB can write to no btrfs and to no encrypted disk, so the choice would stay and every start
//! after it would be the older version's. It can write to the EFI partition. So the number of the restore point is in a small file there
//! (`note`, in the form of GRUB's environment files), and `block` in grub.cfg reads it, clears it, and reads it again. Only when it is
//! cleared does the older version start, since then the start after that one is the normal one, also when the older version is switched off
//! hard. (A computer that is switched off in the moment between can have lost the clearing and start the older version once more.)
//!
//! Nobody guards the EFI partition: another system on the computer can write there. So what is read is only compared with the one number that
//! `ENTRY` has, a file on the system's own disk beside grub.cfg, and never becomes a part of a command, a path or a kernel's line. `ENTRY` has
//! the whole entry as grub-btrfs' menu had it when the choice was made, and is written for each choice. With another number, without the
//! file, or with the restore point gone by then, GRUB goes on as if there was no choice. It sees that the restore point is gone by the
//! kernel, which is in the restore point itself. So where `/boot` is a partition of its own, with one kernel for all of them, nothing can be
//! chosen (`Older::has_kernel`), and the list says why.
//!
//! /etc/grub.d/43_labyrinth-start-once puts `block` into each new grub.cfg. In one that was written before there was such a script, the
//! first choice puts it at the end, as grub-mkconfig would have: nothing else in the file changes. Without that file the computer has no
//! menu, so this is done only to one that grub-mkconfig wrote and that has nothing of this yet (`Once::cfg`), and `list` says so for any
//! other. What is not as it should be at a start, the block passes over without a word. There is one thing that GRUB says a word to, a file on
//! the EFI partition that is none of its own, and only while `ENTRY` is there; `Once::grub_tidy` writes that file anew.

use super::*;
use crate::grub_snapshots;
use std::os::unix::fs::MetadataExt;

const GRUB_CFG: &str = "/boot/grub/grub.cfg";
const SCRIPT: &str = "/etc/grub.d/43_labyrinth-start-once";
/// The entry of the restore point that was chosen.
pub const ENTRY: &str = "/boot/grub/labyrinth-start-once.cfg";
/// The length of GRUB's environment files. GRUB writes into such a file, and never makes it longer.
const NOTE_LEN: usize = 1024;
const SIGN: &str = "# GRUB Environment Block\n";
const WORD: &str = "labyrinth_once=";
const AGAIN: &str = "To write it again, run: run0 grub-mkconfig -o /boot/grub/grub.cfg";
const SHARED_BOOT: &str = "/boot is on its own partition, so this can't be set from here. Choose a restore point in the boot menu \
                           while your computer starts.";

/// An older version in the menu that grub-btrfs wrote and that starts with a layer in memory (`grub_snapshots`).
struct Older {
    n: u64,
    base: String,
    /// its kernel, as GRUB finds it
    kernel: String,
    /// what is between the brackets of its menuentry
    body: String,
}

impl Older {
    /// Whether its kernel is in the restore point itself.
    fn has_kernel(&self) -> bool {
        self.kernel.contains(&format!("/.snapshots/{}/snapshot/", self.n))
    }
}

/// The file on the EFI partition that has the choice.
struct Note {
    /// from the top of that partition
    file: String,
    /// here
    path: String,
}

fn note_text(value: &str) -> String {
    let text = format!("{SIGN}{WORD}{value}\n");
    format!("{text}{}", "#".repeat(NOTE_LEN - text.len()))
}

/// The name of a file system as it can stand in a file's name, and nothing that GRUB would read in another way.
fn is_name(uuid: &str) -> bool {
    !uuid.is_empty() && uuid.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// The older versions in the MENU that are snapshots of SYSTEM, the running system's subvolume.
fn older(menu: &str, system: &str) -> Vec<Older> {
    let (mut all, mut open) = (vec![], None::<Vec<&str>>);
    for line in menu.lines() {
        match (line.trim(), &mut open) {
            (l, _) if l.starts_with("menuentry ") => open = l.ends_with('{').then(Vec::new),
            ("}", Some(body)) => {
                all.extend(one(body, system));
                open = None;
            }
            (_, Some(body)) => body.push(line),
            _ => {}
        }
    }
    all
}

/// The entry with the lines BODY, when it starts an older version.
fn one(body: &[&str], system: &str) -> Option<Older> {
    let mut lines = body.iter().filter(|l| l.trim_start().starts_with("linux "));
    let line = lines.next().filter(|_| lines.next().is_none())?;
    let (files, words) = grub_snapshots::named(line, "linux")?;
    let subvolume = boot::root_subvolume(words).filter(|_| boot::volatile_session(words))?;
    let n = subvolume.trim_matches('/').strip_prefix(system)?.strip_prefix("/.snapshots/")?.strip_suffix("/snapshot")?;
    let base = sh::base(files[0]).strip_prefix("vmlinuz-")?.to_string();
    // (it stands between quotes in what is written here)
    let plain = |f: &str| f.chars().all(|c| c.is_ascii_alphanumeric() || "@._/-:=,+~".contains(c));
    let n = n.parse().ok().filter(|_| sh::digits(n) && plain(files[0]))?;
    Some(Older { n, base, kernel: files[0].into(), body: body.join("\n") })
}

/// What GRUB runs when N was chosen: the entry, started at once. When it cannot be started, the menu's first one is.
fn entry_text(older: &Older) -> String {
    let Older { n, kernel, body, .. } = older;
    // (where the file system is: what the entry does before it loads anything. `root` is GRUB's own word for where it reads from)
    let find = |l: &&str| !["echo", "linux", "set gfxpayload"].iter().any(|w| l.trim_start().starts_with(w));
    let find: Vec<&str> = body.lines().take_while(|l| !l.trim_start().starts_with("linux ")).filter(find).collect();
    format!(
        "# written by {PROG}: restore point {n}, for one start
if [ \"$labyrinth_now\" = \"{n}\" ]; then
    set labyrinth_root=\"$root\"
{}
    if [ -f \"{kernel}\" ]; then
        menuentry 'Restore point {n}, for this start only' --class snapshots --class gnu-linux --class os --id labyrinth-start-once {{
{body}
        }}
        set default=labyrinth-start-once
        set fallback=0
        set timeout=0
    fi
    set root=\"$labyrinth_root\"
fi
",
        find.join("\n")
    )
}

/// What stands in grub.cfg, between the lines that grub-mkconfig puts around what a script says.
fn block(note: &Note) -> String {
    let (file, entry) = (&note.file, sh::base(ENTRY));
    // (cmdpath is where GRUB itself was started from, so the partition is not looked for: `search` has a message when it finds none)
    let word = WORD.trim_end_matches('=');
    format!(
        "# A restore point for one start (Settings > Restore points, {PROG}): its number is in a file on the EFI partition, and is cleared
# before it starts. It is only compared with the number in {ENTRY}.
insmod part_gpt
insmod part_msdos
insmod fat
insmod loadenv
insmod regexp
set labyrinth_esp=
if regexp --set=1:labyrinth_esp '^(\\([^)]*\\))' \"$cmdpath\"; then
    set labyrinth_file=\"$labyrinth_esp{file}\"
    if [ -f \"$prefix/{entry}\" -a -s \"$labyrinth_file\" ]; then
        set {word}=
        load_env --file \"$labyrinth_file\" {word}
        if [ -n \"${word}\" ]; then
            set labyrinth_now=\"${word}\"
            set {word}=
            save_env --file \"$labyrinth_file\" {word}
            set {word}=unread
            load_env --file \"$labyrinth_file\" {word}
            if [ -z \"${word}\" ]; then
                source \"$prefix/{entry}\"
            fi
        fi
    fi
fi
"
    )
}

/// The TEXT of grub.cfg with the BLOCK at its end, as grub-mkconfig would have put it there. None: it has that already. Err: why nothing
/// is added to this one.
fn with_block(text: &str, block: &str) -> Result<Option<String>, String> {
    let (begin, end) = (format!("### BEGIN {SCRIPT} ###\n"), format!("### END {SCRIPT} ###\n"));
    let whole = format!("{begin}{block}{end}");
    let parts = text.matches(SCRIPT).count();
    if text.matches(&whole).count() == 1 && parts == 2 {
        return Ok(None);
    }
    // (its first lines are in the language that grub-mkconfig was run in, and name it in each)
    if !text.lines().take_while(|l| l.starts_with('#')).any(|l| l.contains("grub-mkconfig")) {
        return Err(format!("{GRUB_CFG} wasn't written by grub-mkconfig, so it's left alone."));
    }
    if parts > 0 {
        return Err(format!(
            "{GRUB_CFG} has a section for starting a restore point once that's incomplete or from another version. {AGAIN}"
        ));
    }
    let gap = if text.ends_with('\n') { "" } else { "\n" };
    Ok(Some(format!("{text}{gap}{whole}\n")))
}

impl Once<'_> {
    /// The name of the file system that DIR is on, when that is of KIND.
    fn name_of(&self, dir: &str, kind: &str) -> Option<String> {
        // (what fstab mounts on demand is two mounts on one folder)
        let (code, out) = (self.run)(&["findmnt", "-nro", "FSTYPE,UUID", "--mountpoint", dir]);
        let uuid = out.lines().filter(|_| code == 0).find_map(|l| l.strip_prefix(kind)?.strip_prefix(' '))?;
        Some(uuid.trim().to_string()).filter(|u| is_name(u))
    }

    fn note(&self) -> Option<Note> {
        let system = self.name_of("/", "btrfs")?;
        let dir = boot::STARTS_FROM.into_iter().rev().find(|dir| self.name_of(dir, "vfat").is_some())?;
        // (each system on the computer has one of its own: the GRUB of another one would clear it)
        let file = format!("/EFI/Labyrinth/start-once-{system}.env");
        Some(Note { path: self.p(&format!("{dir}{file}")), file })
    }

    /// The older versions in GRUB's menu, where a choice can be made: nobody has switched its script off. Those that have their kernel, or,
    /// when none has, all of them, for the list to say why (`grub_why_not`).
    fn in_grub(&self) -> Vec<Older> {
        if !sh::executable(&self.p(SCRIPT)) {
            return vec![];
        }
        let Some((system, _)) = boot::running_root(&self.root).filter(|(_, kind)| kind == "btrfs") else { return vec![] };
        let menu = grub_snapshots::whole_menu(&self.root);
        let mut all: Vec<Older> = older(&menu, system.trim_matches('/')).into_iter().filter(|o| self.there(o.n)).collect();
        if all.is_empty() || self.note().is_none() {
            return vec![];
        }
        if all.iter().any(Older::has_kernel) {
            all.retain(Older::has_kernel);
        }
        all
    }

    pub(super) fn grub_entries(&self) -> Vec<Entry> {
        self.in_grub().into_iter().map(|o| Entry { n: o.n, main: o.base == boot::MAIN_KERNEL, base: o.base }).collect()
    }

    /// The restore point that the file on the EFI partition has and `ENTRY` is for, as GRUB takes that file: of any length, and with the word
    /// there twice GRUB clears only the first, so it starts nothing.
    fn grub_kept(&self, note: &Note) -> Option<u64> {
        let text = fs::read(&note.path).ok()?;
        let text = String::from_utf8_lossy(&text);
        let mut values = text.strip_prefix(SIGN)?.split('\n').filter_map(|l| l.strip_prefix(WORD));
        let value = values.next().filter(|_| values.next().is_none())?;
        let n = value.parse().ok().filter(|n: &u64| n.to_string() == value)?;
        let entry = sh::cat(&self.p(ENTRY))?;
        entry.contains(&format!("\nif [ \"$labyrinth_now\" = \"{n}\" ]; then\n")).then_some(n)
    }

    fn there(&self, n: u64) -> bool {
        sh::is_dir(&self.p(&format!("/.snapshots/{n}/snapshot")))
    }

    /// What the next start starts. (A grub.cfg with the block of another version reads the same file.)
    pub(super) fn grub_chosen(&self) -> Option<u64> {
        let note = self.note()?;
        let n = self.grub_kept(&note).filter(|n| self.there(*n))?;
        sh::cat(&self.p(GRUB_CFG))?.contains(&note.file).then_some(n)
    }

    /// The menu of the older versions was written anew. A choice whose restore point is gone is taken back, and so is one that waits while
    /// the script is switched off. A file on the EFI partition that is none of GRUB's is one again. (The menu itself says nothing of a
    /// choice: it has only the newest ones, and GRUB does not look there.)
    pub(super) fn grub_tidy(&self) -> Option<String> {
        let note = self.note()?;
        let _alone = self.alone().ok()?;
        if fs::read(&note.path).is_ok_and(|t| !t.is_empty() && !t.starts_with(SIGN.as_bytes())) {
            let _ = self.put_note(&note, "");
        }
        let n = self.grub_kept(&note)?;
        if self.there(n) && sh::executable(&self.p(SCRIPT)) {
            return None;
        }
        self.grub_cancel().ok()?;
        Some(format!("Restore point {n} was chosen for the next restart, but it can't start anymore. Your normal system starts instead."))
    }

    /// VALUE in the file on the EFI partition.
    fn put_note(&self, note: &Note, value: &str) -> Result<(), String> {
        fat::write(&fat::Real, &self.root, &note.path, note_text(value).as_bytes())
    }

    /// What grub.cfg has, and that with the BLOCK when it has to get it (`with_block`). Err: why nothing is added to it.
    fn cfg(&self, block: &str) -> Result<(String, Option<String>), String> {
        let path = self.p(GRUB_CFG);
        let wrong = |e: io::Error| format!("{GRUB_CFG}: {e}");
        if !fs::symlink_metadata(&path).map_err(wrong)?.is_file() {
            return Err(format!("{GRUB_CFG} isn't a regular file, so it's left alone."));
        }
        // (a GRUB that checks signatures opens no file without one: neither this one once it has changed, nor `ENTRY`)
        if fs::symlink_metadata(format!("{path}.sig")).is_ok() {
            return Err(format!(
                "{GRUB_CFG} is signed, and GRUB wouldn't open the file for this choice, because that one has no signature."
            ));
        }
        let text = String::from_utf8(fs::read(&path).map_err(wrong)?).map_err(|_| format!("{GRUB_CFG} isn't UTF-8 text."))?;
        let new = with_block(&text, block)?;
        Ok((text, new))
    }

    /// Why nothing can be chosen with the kernels and the grub.cfg that there are.
    pub(super) fn grub_why_not(&self) -> Option<String> {
        if self.in_grub().iter().any(|o| !o.has_kernel()) {
            return Some(SHARED_BOOT.into());
        }
        self.cfg(&block(&self.note()?)).err()
    }

    /// TEXT in FILE, beside grub.cfg or that one itself, when GRUB's own check takes it and FILE still has what it HAD. Until the new one is
    /// whole on the disk and in its place, the old one is.
    fn put_script(&self, file: &str, had: Option<&str>, text: &str) -> Result<(), String> {
        let (path, new) = (self.p(file), self.p(&format!("{file}.labyrinth")));
        let wrong = |e: io::Error| format!("{file}: {e}");
        let put = || {
            let (mode, owner) = match had {
                Some(_) => fs::symlink_metadata(&path).map(|m| (m.mode() & 0o7777, Some((m.uid(), m.gid())))).map_err(wrong)?,
                None => (0o600, None),
            };
            sh::replace_file(&new, text.as_bytes(), mode, owner).map_err(wrong)?;
            if (self.run)(&["grub-script-check", &new]).0 != 0 {
                return Err(format!("GRUB didn't accept the new {file}."));
            }
            if had.is_some_and(|had| !fs::read(&path).is_ok_and(|now| now == had.as_bytes())) {
                return Err(format!("Another app changed {file} at the same time. Try again."));
            }
            fs::rename(&new, &path).and_then(|()| boot::sync_renamed(&path)).map_err(wrong)
        };
        put().inspect_err(|_| drop(fs::remove_file(&new)))
    }

    pub(super) fn grub_choose(&self, n: u64, base: &str) -> Result<(), String> {
        let gone = "This restore point isn't in the boot menu.";
        let older = self.in_grub().into_iter().find(|o| o.n == n && o.base == base).ok_or(gone)?;
        let note = self.note().ok_or(gone)?;
        // (the entry of the one before this is not to be started with the new number, nor this one with the old number)
        self.grub_cancel()?;
        if let (had, Some(new)) = self.cfg(&block(&note))? {
            self.put_script(GRUB_CFG, Some(&had), &new)?;
        }
        self.put_script(ENTRY, None, &entry_text(&older))?;
        let kept = self.put_note(&note, &n.to_string());
        if kept.is_ok() && self.grub_chosen() == Some(n) {
            return Ok(());
        }
        let _ = self.grub_cancel();
        kept.and(Err("Couldn't save the choice on the EFI partition.".into()))
    }

    /// No entry, and nothing in the file on the EFI partition, when there is one: nobody else has a use for it. Without its entry a number
    /// starts nothing, so a partition that nobody can write to is no error. (In an older version the entry goes only from its layer.)
    pub(super) fn grub_cancel(&self) -> Result<(), String> {
        let entry = self.p(ENTRY);
        let had = sh::exists(&entry);
        let gone = sh::rm_f(&entry).and_then(|()| if had { boot::sync_dir(&self.p("/boot/grub")) } else { Ok(()) });
        let cleared = match self.note() {
            Some(note) if fs::read(&note.path).is_ok_and(|t| t != note_text("").as_bytes()) => self.put_note(&note, ""),
            Some(_) => Ok(()),
            None => Err("the EFI partition isn't mounted".into()),
        };
        let layer = boot::volatile_session(&proc_cmdline(&self.root));
        if gone.is_ok() && !layer {
            return Ok(());
        }
        cleared.map_err(|e| format!("Couldn't cancel it: {e}"))
    }

    /// For grub-mkconfig: what stands in grub.cfg, on a system that starts through GRUB and has an EFI partition.
    pub fn grub_block(&self) -> Option<String> {
        self.note().filter(|_| Loader::of(&self.root) == Loader::Grub).map(|note| block(&note))
    }
}
