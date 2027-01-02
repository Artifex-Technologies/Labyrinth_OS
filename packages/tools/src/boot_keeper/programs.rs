//! What the computer starts from /boot beside the kernels' images: systemd-boot itself, and the memory tester in its menu. Where there are
//! Secure Boot keys both are signed with them, always from the encrypted root to the root. What lies on /boot may be anybody's.
//!
//! systemd-boot: its package has the program in the system (`boot::PROGRAM`), sbctl's pacman hook signs it beside that, and at the next
//! start `bootctl` copies the signed one onto the EFI partition (systemd-boot-update.service). sbctl signs also a program that a power cut
//! has cut short, and one in the middle of its own work leaves half a file. So that unit asks `loader` first (ExecCondition=), and the
//! rescue does: it signs again what is not as it should be, and says no to a file that would not start the computer. What is on the EFI
//! partition then stays.
//!
//! memtest86+: its package puts the program onto /boot itself. The one there is the package's when it has the SHA-256 that pacman's
//! database has of it. Then it is kept on the root (`KEPT`), signed there, and put in its place as boot/fat.rs does it. Anything else that
//! lies there is never signed: the kept one comes back. Its entry in the menu is the installer's, when that copied the program from the
//! medium, and otherwise written here once the package has brought the program (an install from the stick's "run from memory" entry has
//! none, nor has one where somebody installs the package later). It goes when the package has gone.

use super::*;
use crate::boot::placed::Placed;
use crate::boot::{pe, Signer, PROGRAM, PROGRAM_SIGNED};
use crate::bootfinish::{MEMTEST, MEMTEST_TEXT};
use crate::{sbctl, update_end};
use sha2::{Digest, Sha256};

/// The package of `MEMTEST`.
const PACKAGE: &str = "memtest86+-efi";
/// Its program as the package has it.
const KEPT: &str = "/var/lib/labyrinth/boot/memtest86x64.efi";

fn sha256(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

/// Whether FILE is a systemd-boot with nothing missing. It has its version in a section near its end, which `bootctl` looks for too: where
/// the end never got to the disk there are zeros.
pub(super) fn is_whole(file: &str) -> bool {
    pe::whole(file) && pe::section(file, ".sdmagic").is_ok_and(|words| words.starts_with(b"#### LoaderInfo: "))
}

/// Whether `bootctl` may copy what the system at ROOT has of systemd-boot onto the EFI partition. SIGN is there when it has keys: in that
/// folder the program is signed again when the signed one is not whole, or is of another one. Without keys, and where the firmware starts
/// what is not signed, a signed one goes that is not of the program: `bootctl` would take it for ever. Ok: yes, with what there is to say.
/// Err: no, and why.
pub fn loader(root: &str, sign: Option<(&str, Signer)>) -> Result<Vec<String>, String> {
    if let Some(why) = keys::not_mounted(root).filter(|_| sign.is_none()) {
        return Err(why);
    }
    if sign.is_some() && boot::secure_boot(root) && sbctl::enrolled(root) == Some(false) {
        return Err(sbctl::NOT_ENROLLED.into());
    }
    let (program, signed) = (at(root, PROGRAM), at(root, PROGRAM_SIGNED));
    let ours = |file: &str| sbctl::signed(root, file);
    let (mut said, whole) = (vec![], is_whole(&program));
    let original = || fs::read(&program).map_err(|e| format!("{PROGRAM}: {e}"));
    let of_it = |original: &[u8]| is_whole(&signed) && fs::read(&signed).is_ok_and(|signed| pe::same_or_signed(original, &signed));
    if !whole {
        said.push(format!("{PROGRAM} is damaged: `{} pacman -S systemd` restores it", sh::AS_ROOT));
    } else if let Some((work, sign)) = sign {
        let original = original()?;
        if !(of_it(&original) && ours(&signed)) {
            let written = |b: Vec<u8>| boot::write_synced(&signed, &b, 0o644).map_err(|e| e.to_string());
            said.push(match boot::signed_program(&original, work, sign).and_then(written) {
                Ok(()) => format!("signed {PROGRAM}"),
                Err(why) => format!("couldn't sign {PROGRAM}: {why}"),
            });
        }
    } else if boot::starts_unsigned(root) && sh::exists(&signed) && !of_it(&original()?) {
        fs::remove_file(&signed).map_err(|e| format!("{PROGRAM_SIGNED}: {e}"))?;
        said.push(format!("removed {PROGRAM_SIGNED}: it wasn't made from {PROGRAM}, and there are no Secure Boot keys to sign that one"));
    }
    let (file, name) = if sh::exists(&signed) { (&signed, PROGRAM_SIGNED) } else { (&program, PROGRAM) };
    let why = match sign {
        _ if !is_whole(file) => "is damaged",
        Some(_) if !ours(file) => "isn't signed with the Secure Boot keys",
        None if boot::secure_boot(root) && !pe::signed_file(file) => {
            "isn't signed, Secure Boot is on, and there are no keys to sign it \
                                                                      with"
        }
        _ => return Ok(said),
    };
    if whole || name == PROGRAM_SIGNED {
        said.push(format!("{name} {why}"));
    }
    Err(said.join("; "))
}

impl Keeper<'_> {
    /// `loader` on this system. The exit code: 1 when bootctl must leave the EFI partition as it is.
    pub fn loader(&mut self) -> i32 {
        match session(&self.root, &proc_cmdline(&self.root)) {
            Session::Main => {}
            // (a systemd-boot that somebody has set up by hand is not looked after here)
            Session::Grub => return 0,
            Session::Older => {
                self.say("you're using a restore point, so systemd-boot's program stays as it is".into());
                return 1;
            }
        }
        let work = self.p(WORK);
        let sign = self.sign.map(|sign| (work.as_str(), sign));
        // (WORK is one for all)
        let locked = boot::lock(&self.root, &mut || say("waiting for another program to finish changing /boot"), &|| false);
        match locked.and_then(|_locked| loader(&self.root, sign)) {
            Ok(said) => {
                said.into_iter().for_each(|line| self.say(line));
                0
            }
            Err(why) => {
                self.say(format!("systemd-boot on the EFI partition stays as it is: {why}"));
                1
            }
        }
    }

    /// `loader`, and the memory tester signed, once a package has brought one of the two. The exit code: 1 when one is not as it should be.
    pub fn programs(&mut self) -> i32 {
        match session(&self.root, &proc_cmdline(&self.root)) {
            Session::Main => self.loader().max(self.memory_tester()),
            _ => 0,
        }
    }

    /// The memory tester on /boot as this system has put it there, and in the menu. The exit code: 1 when it is not.
    pub fn memory_tester(&mut self) -> i32 {
        for look in [Keeper::memtest, Keeper::memtest_entry] {
            match look(self) {
                Ok(said) => said.into_iter().for_each(|line| self.say(line)),
                Err(why) => {
                    self.say(format!("the memory tester in the boot menu: {why}"));
                    return 1;
                }
            }
        }
        0
    }

    /// The memory tester's entry: there once its package has put the program onto /boot, unless somebody's own takes its place, and gone when
    /// the package has. What there is to say of it; Err: why it is not so.
    fn memtest_entry(&self) -> Result<Option<String>, String> {
        let _locked = boot::lock(&self.root, &mut || say("waiting for another program to finish changing /boot"), &|| false)?;
        if held(&self.p(PENDING)).1 != 0 {
            return Ok(None);
        }
        let (program, entry) = (self.p(MEMTEST), self.p(MEMTEST_ENTRY));
        if !update_end::installed(&self.root).iter().any(|name| name == PACKAGE) {
            // (one that somebody has changed stays, and the menu leaves out what names no file)
            if !sh::exists(&program) && fs::read(&entry).is_ok_and(|text| text == MEMTEST_TEXT.as_bytes()) {
                gone(self.sound()?.remove(&entry, &[])).map_err(|e| format!("couldn't remove {entry}: {e}"))?;
                return Ok(Some("removed the memory tester from the boot menu: its package isn't installed anymore".into()));
            }
            return Ok(None);
        }
        // (one that the firmware would refuse is no use in the menu)
        if !sh::non_empty(&program) || self.cannot_sign().is_err() {
            return Ok(None);
        }
        let named = self.named().map_err(|e| format!("can't read {ENTRIES}: {e}"))?;
        // (an entry of that name with other words is somebody's own; one that a cut left empty is written again)
        if sh::non_empty(&entry) || MEMTEST.strip_prefix(boot::BOOT).is_some_and(|name| named.contains(&path(name))) {
            return Ok(None);
        }
        // (a file check without an end is not made a second time, and nothing goes into the folder below the mount point)
        self.sound()?;
        fat::write(self.disk, &self.root, &entry, MEMTEST_TEXT.as_bytes())?;
        Ok(Some("added the memory tester (memtest86+) to the boot menu".into()))
    }

    /// What there is to say of it. Err: why it is not as it should be.
    fn memtest(&self) -> Result<Option<String>, String> {
        let Some(certificate) = self.sign.and(sbctl::certificate(&self.root)) else { return Ok(None) };
        let _locked = boot::lock(&self.root, &mut || say("waiting for another program to finish changing /boot"), &|| false)?;
        let mut list = placed::read(&self.root);
        // (the certificate stands where an image has its start-up image)
        let from = sha256(&certificate);
        if list.get(MEMTEST).is_some_and(|p| p.from == from) && placed::is_there(&self.root, MEMTEST) || held(&self.p(PENDING)).1 != 0 {
            return Ok(None);
        }
        let (path, kept) = (self.p(MEMTEST), self.p(KEPT));
        let own = list.contains_key(MEMTEST) && placed::is_there(&self.root, MEMTEST);
        let Some((size, sum)) = update_end::unpacked_as(&self.root, PACKAGE, MEMTEST) else {
            if update_end::installed(&self.root).iter().any(|name| name == PACKAGE) {
                let again = format!("`{} pacman -S {PACKAGE}` writes it again", sh::AS_ROOT);
                return Err(format!("pacman's list of that package has no {MEMTEST}, or can't be read: {again}"));
            }
            // (the package took the one on /boot with it)
            let _ = fs::remove_file(&kept);
            list.remove(MEMTEST).and_then(|_| placed::write(&self.root, &list).ok());
            return Ok(None);
        };
        if self.disk.mounted(&self.root, &self.p(boot::BOOT)).is_none() {
            return Err("/boot isn't mounted".into());
        }
        let read = |file: &str| (fs::metadata(file).ok()?.len() == size).then(|| fs::read(file).ok())?.filter(|b| sha256(b) == sum);
        let new = read(&path);
        let program = match new.clone().or_else(|| read(&kept)) {
            Some(program) => program,
            // (an install without the medium's files has none)
            None if !sh::exists(&path) => return Ok(None),
            None => return Err(format!("{MEMTEST} isn't the one from its package. To restore it: {} pacman -S {PACKAGE}", sh::AS_ROOT)),
        };
        let sign = self.sign.ok_or("there are no keys")?;
        let signed = boot::signed_program(&program, &self.p(WORK), sign)?;
        if new.is_some() {
            let folder = sh::mkdir_p(&self.p(boot::IMAGES));
            folder.and_then(|()| boot::write_synced(&kept, &program, 0o600)).map_err(|e| format!("{KEPT}: {e}"))?;
        }
        list.insert(MEMTEST.into(), Placed { sha256: sha256(&signed), from });
        placed::write(&self.root, &list).map_err(|e| format!("{}: {e}", placed::LIST))?;
        fat::write(self.disk, &self.root, &path, &signed)?;
        let done = match new {
            Some(_) => "signed",
            None if own => "signed with the current Secure Boot keys",
            None => "put there again, because it wasn't the one that this system had put there",
        };
        Ok(Some(format!("the memory tester in the boot menu was {done}")))
    }
}
