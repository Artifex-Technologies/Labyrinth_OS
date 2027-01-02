//! The main images: the system's own unified kernel images in /boot/EFI/Linux, which the computer starts from. This program makes
//! them, and nothing else does (LAB-143). mkinitcpio would write one straight to its place, and sbctl sign it there: a power cut or a
//! full partition in the middle of that leaves none that starts.
//!
//! `image` is run by mkinitcpio after each start-up image that it has made (`boot::SCRIPT`). When it is that of an installed kernel, the
//! main image is made of it and gets to its place as boot/fat.rs does it: until the exchange the computer starts with the old one, and
//! after it with the new one. Anything that fails leaves the old one, and mkinitcpio ends with an error.
//!
//! What has to lie on /boot is written down on the root before that (boot/placed.rs), and all of the root is on the disk then: the new
//! kernel's modules among it, which the package manager does not flush. `check` runs at each start. It compares /boot with that list,
//! with the start-up images and with the Secure Boot keys, and makes again what is not so: an image that another system or a damaged
//! file system has changed comes back, and an update that was cut short right before the exchange is finished, when its start-up image
//! is whole on the disk. It never runs mkinitcpio. After a cut any earlier the old image stays, a line says why, and the old kernel
//! starts with the modules kept for it (kernel_modules.rs) until `labyrinth-package-hold repair` has made both images.
//!
//! `removed` runs after a transaction with a kernel in it. mkinitcpio's hook does not know the main images any more, so the one of a
//! kernel that is gone goes here, or at the next start.

use super::*;
use crate::boot::placed::{self, Placed};
use crate::unfinished::Unfinished;
use crate::{kernel_modules, update_end};
use std::cell::RefCell;

/// mkinitcpio's options for a unified image that it makes itself.
const OF_A_UKI: [&str; 6] = ["--cmdline", "--no-cmdline", "--osrelease", "--splash", "--uefistub", "--ukiconfig"];

/// What mkinitcpio tells the programs in its post folder.
pub struct Made {
    /// the start-up image
    pub image: String,
    /// the unified image, when it made one itself
    pub uki: Option<String>,
    /// the kernel's file, as the preset names it
    pub kernel: Option<String>,
    /// the kernel's version
    pub version: String,
    /// by a preset, not by the options of a command
    pub preset: bool,
}

/// Why a main image was not made as it should be.
pub(super) struct Failed {
    pub(super) why: String,
    /// The new one is in its place all the same, and only the disk may not have it.
    new: bool,
}

impl From<String> for Failed {
    fn from(why: String) -> Failed {
        Failed { why, new: false }
    }
}

impl Keeper<'_> {
    /// A line as mkinitcpio has them, among which it stands: an error goes where its own go. (LAB-201's look reads them in pacman's log.)
    pub(super) fn tell(&mut self, line: String) {
        let mut out: Box<dyn Write> = if line.starts_with("ERROR: ") { Box::new(io::stderr()) } else { Box::new(io::stdout()) };
        let _ = writeln!(out, "==> {line}");
        self.said.push(line);
    }

    /// After mkinitcpio has MADE a start-up image; the exit code: 1 makes mkinitcpio end with an error too.
    pub fn image(&mut self, made: &Made) -> i32 {
        if Loader::of(&self.root) == Loader::Grub {
            return 0;
        }
        let session = session(&self.root, &proc_cmdline(&self.root));
        let kernels = boot::kernels(&self.root);
        let Some((base, _)) = kernels.iter().find(|(base, _)| boot::image(base) == made.image) else { return self.not_ours(made) };
        let id = match boot::os_id(&self.root) {
            Ok(id) => id,
            Err(e) => {
                self.tell(format!("ERROR: couldn't make a unified kernel image from {}: the system's ID can't be read: {e}", made.image));
                return 1;
            }
        };
        let path = boot::main_uki(&id, base);
        // One that mkinitcpio has made at the place of ours is made anew where an update was cut short before it had changed the preset of
        // an earlier version.
        let preset = fs::read(self.p(&format!("{}/{base}.preset", boot::PRESETS))).unwrap_or_default();
        let preset = String::from_utf8_lossy(&preset).into_owned();
        if made.uki.as_ref().is_some_and(|uki| *uki != path || !boot::is_our_preset(&id, base, &preset)) {
            return self.not_ours(made);
        }
        self.tell(format!("Creating unified kernel image: '{path}'"));
        let done = if session == Session::Older {
            Err("you're using a restore point, so the boot files aren't changed".to_string().into())
        } else {
            self.main_image(&id, base, Some(&made.version))
        };
        self.tell(format!("Unified kernel image generation {}", if done.is_ok() { "successful" } else { "FAILED" }));
        if let Err(why) = done {
            self.tell(format!("ERROR: {}", self.not_made(&path, &why)));
            return 1;
        }
        let set = preset.lines().filter(|l| l.trim_start().starts_with("default_options"));
        let words = set.flat_map(|l| l.split(|c: char| c.is_whitespace() || "=\"'()".contains(c)).take_while(|w| !w.starts_with('#')));
        let idle: Vec<&str> = words.filter(|w| OF_A_UKI.contains(w)).collect();
        if made.uki.is_none() && !idle.is_empty() {
            self.tell(format!(
                "WARNING: {} in {base}.preset has no effect: the image has the system's command line ({} and {}), its os-release, and no \
                 picture",
                idle.join(" "),
                boot::CMDLINE,
                boot::CMDLINE_D
            ));
        }
        if let (None, Some(why)) = (self.sign, keys::trouble(&self.root)) {
            self.tell(format!("WARNING: {path} isn't signed: {why}"));
        }
        0
    }

    /// What is said of the image at PATH when that FAILED.
    fn not_made(&self, path: &str, Failed { why, new }: &Failed) -> String {
        match sh::non_empty(&self.p(path)) {
            true if *new => format!("{path} is the new one, but the disk might still have the old one: {why}"),
            true => format!("{path} stays as it was: {why}"),
            false => format!("{path} isn't there: {why}"),
        }
    }

    /// One that the main images are not made of. A preset of somebody's own has mkinitcpio make a unified image, or a start-up image for
    /// an entry of the same person's: sbctl's hook would have signed that image, or the entry's kernel (`boot::SCRIPT` stands in its
    /// place). Nothing here signs what others made, and the computer may not start it.
    fn not_ours(&mut self, made: &Made) -> i32 {
        if !made.preset {
            return 0;
        }
        let entries = self.named().unwrap_or_default();
        let named = |file: &String| file.strip_prefix(boot::BOOT).is_some_and(|f| entries.contains(&f.to_ascii_lowercase()));
        let file = match (&made.uki, &made.kernel) {
            (Some(uki), _) => uki,
            (None, Some(kernel)) if named(kernel) => kernel,
            // (its entry has another kernel than the preset)
            _ if named(&made.image) => return 0,
            _ => {
                self.tell(format!("{} isn't in any entry on /boot: only the image that Labyrinth's own preset names is", made.image));
                return 0;
            }
        };
        let signed_only = || boot::secure_boot(&self.root) || sbctl::enrolled(&self.root) == Some(true);
        if boot::pe::signed_file(&self.p(file)) || !signed_only() {
            return 0;
        }
        // (its pacman hook comes after mkinitcpio's, but only where a kernel or a driver of it was updated: no other update makes a new
        // kernel, and many make a new image)
        let list = fs::read(self.p(sbctl::FILES_JSON)).unwrap_or_default();
        // (in the rescue's chroot there is no run0)
        let by_hand = format!("by hand, as root: sbctl sign {file}");
        self.tell(match sbctl::files_json_names(&String::from_utf8_lossy(&list), file) {
            true if made.uki.is_none() => return 0,
            // (mkinitcpio runs no program after one that failed)
            _ if self.others_run() => {
                self.tell(format!(
                    "WARNING: {file} isn't signed yet. If none of the other programs in mkinitcpio's post folders signs it now, sign it \
                     {by_hand}"
                ));
                return 0;
            }
            true => format!(
                "ERROR: {file} isn't signed yet: sbctl has it in its list, and signs it at the end of a kernel update. After any other \
                 update, sign it {by_hand}"
            ),
            false => format!(
                "ERROR: {file} isn't signed, and nothing signs it automatically: labyrinth-boot-keeper makes and signs the images of the \
                 presets that it wrote. To sign this one {by_hand}"
            ),
        });
        1
    }

    /// Whether mkinitcpio runs a program of somebody else's after `boot::SCRIPT`: that one can be there to sign what he makes. (He goes
    /// through /etc's in the locale's order and then through /usr/lib's, of which one is not run that has its name in /etc too.)
    fn others_run(&self) -> bool {
        let (own, theirs) = (self.p("/etc/initcpio/post"), self.p("/usr/lib/initcpio/post"));
        let runs = |file: &String| sh::is_file(file) && sh::executable(file);
        let hidden = |name: &str| fs::symlink_metadata(format!("{own}/{name}")).is_ok();
        let after = |name: &str| sh::collate(name, sh::base(boot::SCRIPT)).is_gt();
        sh::glob(&own, after).iter().any(runs) || sh::glob(&theirs, |name| !hidden(name)).iter().any(runs)
    }

    /// The main image of kernel BASE made of its start-up image, which is for the kernel VERSION (when that is known), and put in its place.
    /// Err: why not; the one that was there stays.
    fn main_image(&mut self, id: &str, base: &str, version: Option<&str>) -> Result<(), Failed> {
        let kernels = boot::kernels(&self.root);
        let installed: Vec<&str> = kernels.iter().filter(|(b, _)| b == base).map(|(_, v)| v.as_str()).collect();
        if let ([one], Some(version)) = (&installed[..], version.filter(|v| !installed.contains(v))) {
            return Err(format!("mkinitcpio made the startup image for the kernel {version}, but the installed one is {one}").into());
        }
        let mut wait = || say("waiting for another program to finish changing /boot");
        let _locked = boot::lock(&self.root, &mut wait, &|| false)?;
        // (looked for under the lock: a rollback has it until its mark is there)
        if let (Some(why), _) = held(&self.p(PENDING)) {
            return Err(why.into());
        }
        // (mkinitcpio's hook had it, and has made this one)
        if version.is_none() && self.not_so(id, base).is_none() {
            return Ok(());
        }
        let sound = self.sound()?;
        let all: Vec<&str> = kernels.iter().map(|(b, _)| b.as_str()).collect();
        placed::sweep(&sound, &self.root, id, &all, &[]).map_err(|e| format!("can't write to /boot: {e}"))?;
        self.put_in_place(&sound, id, base)
    }

    /// The main image of kernel BASE with the command line LINE and OWN, before anything of it is written. Err: why it would not start the
    /// computer, or has no room.
    pub(super) fn ready(&self, id: &str, base: &str, line: &str, own: Option<&own_disk::Own>) -> Result<boot::Uki, Failed> {
        let uki = boot::Uki::with_stub(&self.p(boot::STUB), &self.root, base, line, own)?;
        uki.starts(&self.root)?;
        // (a power cut leaves modules without content that were unpacked just before it)
        let path = boot::main_uki(id, base);
        let bare = boot::kernels(&self.root).into_iter().find(|(b, v)| b == base && !kernel_modules::are_there(&self.root, v));
        if let Some((_, version)) = bare.filter(|_| placed::may_start(&self.root, &path)) {
            return Err(format!("some modules of the kernel {version} are missing").into());
        }
        // (the old one stays beside it until it is in its place)
        let need = uki.size()? + boot::MORE;
        match (self.free)(&self.p(boot::BOOT)) {
            Some(free) if free >= need => {}
            free => return Err(boot::no_room(&self.root, free, need).into()),
        }
        Ok(uki)
    }

    fn put_in_place(&self, sound: &Sound, id: &str, base: &str) -> Result<(), Failed> {
        let line = boot::cmdline(&self.root).map_err(|e| format!("the system's command line can't be read: {e}"))?;
        let own = self.own_disk(&line).map_err(String::from)?;
        let from = placed::made_of(&self.root, base, own.as_ref());
        let uki = self.ready(id, base, &line, own.as_ref())?;
        let path = boot::main_uki(id, base);
        self.cannot_sign()?;
        sound.folder(&self.p("/boot/EFI/Linux")).map_err(|e| format!("/boot/EFI/Linux: {e}"))?;
        let (work, sum) = (self.p(WORK), RefCell::default());
        let sign = self.sign.map(|sign| (work.as_str(), sign));
        let new = [sound.beside(&self.p(&path), &|f| uki.finish(sign, f).map(|s| *sum.borrow_mut() = s))?];
        // Everything that the new image needs from the root before the list, and that before the image is what a start finds. (A start after
        // a power cut makes the image that the list has; by the one from before it still knows that the old image starts.)
        let mut list = placed::read(&self.root);
        let old = list.clone();
        let written = match from {
            Some(from) if placed::made_of(&self.root, base, own.as_ref()).as_ref() == Some(&from) => {
                list.insert(path, Placed { sha256: sum.into_inner(), from });
                let mut needs = [boot::IMAGES, "/usr/lib/modules"].iter();
                let flushed = needs.try_for_each(|dir| self.disk.flush(&self.p(dir)).map_err(|e| format!("{dir}: {e}")));
                flushed.and_then(|()| placed::write(&self.root, &list).map_err(|e| format!("{}: {e}", placed::LIST)))
            }
            _ => Err("mkinitcpio made another startup image in the meantime".into()),
        };
        let back = |why| {
            let _ = placed::write(&self.root, &old);
            why
        };
        if let Err(why) = written {
            sound.leave(&new);
            return Err(back(why).into());
        }
        sound.take(&new).map_err(|(why, whole)| if whole { back(why).into() } else { Failed { why, new: true } })
    }

    /// Why the main image of kernel BASE on /boot is not as it should be. None: it is the one that was put there last, of the start-up
    /// image and signed with the keys that are there now.
    fn not_so(&self, id: &str, base: &str) -> Option<&'static str> {
        let path = boot::main_uki(id, base);
        let own = boot::cmdline(&self.root).map_err(|e| e.to_string()).and_then(|line| Ok(self.own_disk(&line)?));
        let from = own.ok().and_then(|own| placed::made_of(&self.root, base, own.as_ref()));
        match placed::read(&self.root).get(&path) {
            Some(placed) if Some(&placed.from) == from.as_ref() => {}
            _ => return Some("no image was recorded for the current startup image"),
        }
        if !placed::is_there(&self.root, &path) {
            return Some("it wasn't the one that this system made last");
        }
        (!self.signed(&self.p(&path))).then_some("it wasn't signed with the current Secure Boot keys")
    }

    /// Whether the menu starts kernel BASE VERSION: with its main image, or with one that somebody's own preset names, which is whole, has
    /// that kernel in it and is signed where that can matter.
    fn stands(&self, id: &str, base: &str, version: &str) -> bool {
        match Preset::of(&self.root, id, base) {
            Preset { keeper: false, uki: Some(uki), .. } => {
                let taken = || boot::starts_unsigned(&self.root) || boot::pe::signed_file(&self.p(&uki));
                boot::pe::whole(&self.p(&uki)) && self.has_kernel(&uki, version) && taken()
            }
            _ => self.not_so(id, base).is_none(),
        }
    }

    /// At a start: each main image that is not as it should be made again, and the one of a kernel that is gone taken away. The exit
    /// code: 1 when that could not be done. The look after it goes by what this found (`placed::checked`).
    pub fn check(&mut self) -> i32 {
        self.check_with(false)
    }

    /// The same; LOCKED: the caller has pacman's lock.
    pub(super) fn check_with(&mut self, locked: bool) -> i32 {
        // (what an earlier one found, which no look has read)
        let _ = placed::take_checked(&self.root);
        let cmdline = proc_cmdline(&self.root);
        if session(&self.root, &cmdline) != Session::Main {
            return 0;
        }
        let id = match boot::os_id(&self.root) {
            Ok(id) => id,
            Err(e) => {
                self.say(format!("the system's ID can't be read: {e}"));
                return 1;
            }
        };
        // (while pacman works its own hooks do this. Its lock is taken only when there is something to write: whoever starts a pacman in
        // that moment is told that another one works.)
        let kernels = boot::kernels(&self.root);
        if !kernels.iter().all(|(base, version)| boot::preset_fits(&self.root, &id, base, version)) {
            let work = || presets(&self.root, &cmdline, true, false).0;
            for line in if locked { work() } else { update_end::alone(&self.root, work).unwrap_or_default() } {
                self.say(line);
            }
        }
        let mut kernels: Vec<String> = boot::kernels(&self.root).into_iter().map(|(base, _)| base).collect();
        kernels.dedup();
        kernels.retain(|base| Preset::of(&self.root, &id, base).keeper);
        let (mut code, mut bad) = (0, vec![]);
        for base in &kernels {
            let Some(what) = self.not_so(&id, base) else { continue };
            let path = boot::main_uki(&id, base);
            match self.main_image(&id, base, None) {
                Ok(()) => self.say(format!("made {path} again: {what}")),
                Err(why) => {
                    self.say(self.not_made(&path, &why));
                    code = 1;
                    if !placed::is_there(&self.root, &path) {
                        bad.push(path);
                    }
                }
            }
        }
        // The removal of a kernel was cut short before its last hooks. (Pacman has none for a moment while it updates one: where that was cut
        // short, labyrinth-update-look says after this what is to be installed again.)
        if Unfinished::read(&self.root).open.is_none() && !self.gone(&id).is_empty() {
            let root = self.root.clone();
            let mut work = || self.removed();
            code = if locked { work() } else { update_end::alone(&root, work).unwrap_or_default() }.max(code);
        }
        // (one of a kernel that is not whole itself)
        let not_read = |path: &&String| placed::kernel_of(&id, path).is_none_or(|base| !kernels.iter().any(|b| b == base));
        bad.extend(placed::read(&self.root).keys().filter(not_read).filter(|path| !placed::is_there(&self.root, path)).cloned());
        // (without it the look reads them itself)
        let _ = placed::checked(&self.root, &bad);
        // the system was hibernated and not taken up again: its older versions are out of the menu still (hidden.rs)
        // And where the firmware gets the Secure Boot keys after this: that looks at every image, once, and one that was cut short is empty
        if !self.own(&id, true).is_empty() || sh::exists(&self.p(new_keys::MARKER)) {
            return code.max(i32::from(!self.sync()));
        }
        // a run that the last shutdown or a power cut ended has not brought the menu up to date, and nothing else tells of it: the
        // path unit has another one started, which the start does not wait for
        mark(&self.root).unwrap_or_else(|why| self.say(why));
        code
    }

    /// The main images that this program made for kernels that are not installed any more. An update that was cut short can have taken the
    /// files of one, and its image is what the computer started with: that one stays.
    pub(super) fn gone(&self, id: &str) -> Vec<String> {
        let mut there: Vec<String> = boot::kernels(&self.root).into_iter().map(|(base, _)| base).collect();
        there.extend(update_end::known_kernels(&self.root));
        let gone = |path: &String| placed::kernel_of(id, path).is_some_and(|base| !there.iter().any(|k| k == base));
        placed::read(&self.root).into_keys().filter(gone).collect()
    }

    /// After a transaction: the images that are `gone` go, once the menu starts one of the other kernels. The exit code: 1 when that could
    /// not be done.
    pub fn removed(&mut self) -> i32 {
        let Ok(id) = boot::os_id(&self.root) else { return 0 };
        let gone = self.gone(&id);
        if gone.is_empty() || session(&self.root, &proc_cmdline(&self.root)) != Session::Main {
            return 0;
        }
        let one = gone.len() == 1;
        let whose = if one { "the kernel isn't" } else { "their kernels aren't" };
        match self.take_away(&id, &gone) {
            Ok(()) => {
                self.say(format!("removed {}: {whose} installed anymore", gone.join(" and ")));
                0
            }
            Err(why) => {
                let stays = if one { "stays" } else { "stay" };
                self.say(format!("{} {stays} in the boot menu, even though {whose} installed anymore: {why}", gone.join(" and ")));
                1
            }
        }
    }

    fn take_away(&self, id: &str, gone: &[String]) -> Result<(), String> {
        let mut wait = || say("waiting for another program to finish changing /boot");
        let _locked = boot::lock(&self.root, &mut wait, &|| false)?;
        if let (Some(why), _) = held(&self.p(PENDING)) {
            return Err(why);
        }
        if !boot::kernels(&self.root).iter().any(|(base, version)| self.stands(id, base, version)) {
            return Err("there's no other valid image".into());
        }
        let sound = self.sound()?;
        let images: Vec<String> = gone.iter().map(|path| self.p(path)).collect();
        sound.retire(&images).map_err(|e| format!("can't write to /boot: {e}"))?;
        let mut list = placed::read(&self.root);
        list.retain(|path, _| !gone.contains(path));
        placed::write(&self.root, &list).map_err(|e| format!("{}: {e}", placed::LIST))
    }
}
