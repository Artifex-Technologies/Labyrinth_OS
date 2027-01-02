//! `new-keys`: other keys for Secure Boot in place of the ones that the system has, for when somebody else may have had them. Or its first
//! ones, where it has none: the install set no Secure Boot up, or they were lost (`keys::gone_for_good`). The firmware is in its setup mode
//! then already, since nothing but the old keys or somebody in its settings brings it there.
//!
//! sbctl has a command for it, `rotate-keys`. It deletes the old keys, has the firmware take the new ones and signs its own list then, which
//! has none of the images in it that the computer starts with (they are made and signed here): nothing starts after it. And where the power
//! goes in the middle of it, the firmware checks for keys that have signed nothing.
//!
//! Here the firmware is brought into its setup mode first (`sbctl reset`, which the old key signs; or somebody has cleared the keys in the
//! firmware's settings). It checks nothing then, so the computer starts from every moment of what comes after: the new keys are made beside
//! the old ones and change places with them, and everything is signed by the same programs that do it after an update. The firmware gets the
//! new keys at the next start, by Yggdrasil's own program for the first start of an install (`MARKER`, docs/CONTRACTS.md). That one checks each
//! file again, and it runs only once the computer has started with what was signed now.
//!
//! A run that was cut short, or an enrollment that failed, leaves the computer in the setup mode, and the self-check says so. Another
//! run goes on with the keys that this one made: that the old ones are in `keys::OLD` tells it. They go at the first start at which the
//! firmware has the new ones (`keys::after_a_change`).

use super::programs::is_whole;
use super::*;
use crate::boot::{pe, PROGRAM, PROGRAM_SIGNED};
use crate::bootfinish::MEMTEST;
use crate::hibernation::place;
use crate::unfinished::Unfinished;
use crate::{fwupd_secure_boot, update_end};
use std::os::unix::fs::MetadataExt;

/// What tells Yggdrasil's program to enroll the keys at the next start, once.
pub const MARKER: &str = "/var/lib/yggdrasil-install/secure-boot-pending";
/// sbctl's own settings, which can name another place or kind of keys
const SETTINGS: &str = "/etc/sbctl/sbctl.conf";

/// Where systemd-boot finds images by itself.
const IN_MENU: &str = "/boot/EFI/Linux";

/// Runs a command: its exit code, and what it said.
pub type Run<'a> = &'a dyn Fn(&[&str]) -> (i32, String);

/// What a start has to come to for the unit to run.
const GRAPHICAL: &str = "graphical.target";

/// Whether the firmware of the system at ROOT is still to get the keys, at the next start or later in this one.
pub fn waits(root: &str) -> bool {
    let comes = || root.is_empty() && crate::first_components::at_work(ENROLL);
    fs::metadata(at(root, MARKER)).is_ok_and(|m| still(m.mtime(), update_end::started(root), &comes))
}

/// The same of a marker that was WRITTEN then, in a computer that STARTED then. COMES: whether the unit has yet to run in this start; one
/// that has come since, and has it behind it, did not give the firmware the keys.
pub(super) fn still(written: i64, started: i64, comes: &dyn Fn() -> bool) -> bool {
    written >= started || comes()
}

/// What is said after anything else while the firmware of a system with keys has none, and nothing is on the way to change that.
pub fn open(root: &str) -> String {
    let keys = keys::there(&at(root, keys::DIR)) || keys::missing(root);
    let open = keys && boot::setup_mode(root) && !waits(root);
    if open { ". The firmware has no keys now, so your computer starts anything until it has some again" } else { "" }.into()
}

/// The command that gives the firmware the keys that are there. (sbctl takes the kernel's guard off the variables itself, and without the
/// last word it stops before that.)
pub fn enroll_these() -> String {
    format!("{} sbctl enroll-keys --microsoft --ignore-immutable", sh::AS_ROOT)
}

/// What is said when a change that has begun could not be ended: without the marker no start gives the firmware the keys.
const AGAIN: &str = ". Fix that and run this again. Only then does the firmware get the new keys at the next start";

/// How FILE leaves sbctl's list.
fn not_needed(file: &str) -> String {
    format!("If you don't need that file anymore: {} sbctl remove-file {file}", sh::AS_ROOT)
}

const CLEAR: &str =
    "Clear the Secure Boot keys in the firmware's settings (\"clear the Secure Boot keys\" or \"reset to setup mode\"), start this \
     system, and run this again";

/// The marker for a system whose EFI partition is mounted at ESP (`secure_boot::marker_text` of Yggdrasil's installer).
pub fn marker_text(esp: &str) -> String {
    format!("loader=systemd-boot\nesp={esp}\n")
}

/// How a disk is opened that the TPM opens only as long as the firmware has the same keys.
#[derive(PartialEq)]
enum ByTpm {
    /// a password or a recovery key opens it too
    Also,
    /// nothing else does. With the slot of clevis, when it is that and not systemd which asks the TPM
    Alone(Option<String>),
    /// its header cannot be read: one of LUKS 1, for example
    Unknown,
}

/// How a disk with this HEADER is opened (`cryptsetup luksDump --dump-json-metadata`, and its exit code). None: not by the firmware's keys.
fn by_tpm((code, header): (i32, String)) -> Option<ByTpm> {
    let Some(header) = serde_json::from_str::<serde_json::Value>(&header).ok().filter(|_| code == 0) else { return Some(ByTpm::Unknown) };
    // (PCR 7 is what the firmware measures its keys into; what is not known to go by others is taken for one that goes by it)
    let has_7 = |pcrs: &serde_json::Value| pcrs.as_array().map(|all| all.iter().any(|pcr| *pcr == 7));
    let by_systemd = |token: &serde_json::Value| {
        let others = has_7(&token["tpm2-pcrs"]) == Some(false) && has_7(&token["tpm2_pubkey_pcrs"]) != Some(true);
        token["type"] == "systemd-tpm2" && (!others || token["tpm2_pcrlock"] == true)
    };
    let tokens: Vec<_> = header["tokens"].as_object()?.values().collect();
    let slots = |of: &dyn Fn(&serde_json::Value) -> bool| -> Vec<String> {
        let all = tokens.iter().filter(|token| of(token)).filter_map(|token| token["keyslots"].as_array()).flatten();
        all.filter_map(|slot| slot.as_str().map(String::from)).collect()
    };
    let (systemd, clevis) = (slots(&by_systemd), slots(&|token| token["type"] == "clevis"));
    let mut all = header["keyslots"].as_object()?.keys();
    if systemd.is_empty() && clevis.is_empty() {
        return None;
    }
    Some(match all.all(|slot| systemd.contains(slot) || clevis.contains(slot)) {
        true => ByTpm::Alone(clevis.into_iter().next().filter(|_| systemd.is_empty())),
        false => ByTpm::Also,
    })
}

/// The encrypted disks of this computer that are opened in such a way, or may be. (Also one with somebody's files: what nobody can open any
/// more is lost.)
fn by_the_tpm(run: Run) -> Vec<(String, ByTpm)> {
    let all = run(&["lsblk", "-nrpo", "NAME,FSTYPE"]).1;
    let encrypted = all.lines().filter_map(|l| l.strip_suffix(" crypto_LUKS"));
    encrypted.filter_map(|disk| Some((disk.into(), by_tpm(run(&["cryptsetup", "luksDump", "--dump-json-metadata", disk]))?))).collect()
}

/// What is asked before anything is changed; SETUP: the firmware is in its setup mode already. OTHERS: the images in the menu that nothing
/// here signs. FIRST: the system has no keys yet, and these other boot loaders are on the EFI partition.
fn question(disks: &[(String, ByTpm)], setup: bool, others: &[String], first: Option<&[String]>) -> String {
    let open = match setup {
        true => "The firmware has no keys now, so your computer starts anything",
        false => "The firmware gives up its keys first. From then on, your computer starts anything",
    };
    let place = if first.is_some() { ", which has none" } else { " in place of the old ones" };
    let mut said = format!(
        "This makes new Secure Boot keys for your computer, uses them to sign everything that it starts, and gives them to the \
         firmware{place}.\n\n- {open}, even something that somebody else changed or brought along. That ends with two restarts: at the \
         first start the firmware gets the new keys, and from the second one on it checks again, if Secure Boot is on in its settings. \
         Restart twice right after this, and don't leave your computer alone before that.\n- Windows with BitLocker asks for its recovery \
         key afterwards. Have it ready before you continue.\n"
    );
    let those = |unknown: bool| {
        let of = disks.iter().filter(|(_, how)| (*how == ByTpm::Unknown) == unknown).map(|(disk, _)| disk.as_str());
        Some(of.collect::<Vec<_>>().join(" and ")).filter(|all| !all.is_empty())
    };
    let know = "the password or the recovery key: continue only if you know one of them.\n";
    if let Some(all) = those(false) {
        said.push_str(&format!(
            "- The TPM might not unlock {all} by itself anymore, because that can depend on the firmware's keys. The next start might ask \
             for {know}"
        ));
    }
    if let Some(all) = those(true) {
        said.push_str(&format!("- Can't tell whether the TPM unlocks {all}. If it does, the next start asks for {know}"));
    }
    if let Some(all) = first.filter(|all| !all.is_empty()) {
        said.push_str(&format!(
            "- There are other boot loaders on the EFI partition ({}). With Secure Boot on, they start only if Microsoft has signed them.\n",
            all.join(", ")
        ));
    }
    if !others.is_empty() {
        said.push_str(&format!(
            "- Some of what's in the boot menu isn't signed by anything here: {}. This will stop partway and name it: sign it then ({} sbctl sign FILE), \
             and run this again. Or remove it first, but only if you know that your computer starts without it.\n",
            others.join(" and "),
            sh::AS_ROOT
        ));
    }
    said + "\nContinue? [y/N] "
}

/// Every EFI program in the folder DIR of the system at ROOT, and in those below it, as paths in that system.
fn programs_in(root: &str, dir: &str) -> Vec<String> {
    let mut found = vec![];
    for e in fs::read_dir(at(root, dir)).into_iter().flatten().flatten() {
        let path = format!("{dir}/{}", e.file_name().to_string_lossy());
        match e.file_type() {
            Ok(t) if t.is_dir() => found.extend(programs_in(root, &path)),
            _ if path.to_ascii_lowercase().ends_with(".efi") => found.push(path),
            _ => {}
        }
    }
    found.sort();
    found
}

impl Keeper<'_> {
    /// Other keys than the system has, everything signed with them, and the firmware told to take them at the next start. RUN runs a program,
    /// and ASK puts a question. The exit code.
    pub fn new_keys(&mut self, run: Run, ask: &dyn Fn(&str) -> String) -> i32 {
        let done = match session(&self.root, &proc_cmdline(&self.root)) {
            Session::Main => self.asked(run, ask),
            Session::Older => Err("you're using a restore point. Start your computer normally first".into()),
            Session::Grub => {
                Err("this system starts through GRUB, and nothing here signs what GRUB starts, so the keys weren't changed".into())
            }
        };
        match done {
            Ok(()) => {
                self.say("everything is signed with the new keys. Restart your computer now, and once more after it has started".into());
                0
            }
            Err(why) => {
                // (also after an earlier run that was cut short)
                self.say(why + &open(&self.root));
                1
            }
        }
    }

    fn asked(&mut self, run: Run, ask: &dyn Fn(&str) -> String) -> Result<(), String> {
        let root = self.root.clone();
        // (a change that has begun does not end by itself once what is in its way is gone. Without keys that this can go on with, no run ends it)
        let usable = || keys::whole(&at(&root, keys::DIR)) || keys::not_mounted(&root).is_some();
        let begun = || !open(&root).is_empty() && usable();
        let stay = |why| format!("the keys stay as they are: {why}{}", if begun() { AGAIN } else { "" });
        let disks = self.may_change(run).map_err(stay)?;
        let mine = || main_images(&root, &boot::os_id(&root).unwrap_or_default());
        let first = self.first().then(|| other_loaders(&root, &mine()));
        let question = question(&disks, boot::setup_mode(&root), &self.others(), first.as_deref());
        if !["y", "yes"].contains(&ask(&question).to_ascii_lowercase().as_str()) {
            return Err("nothing was changed".into());
        }
        // (once more: the question can have stood there while an update or a rollback ran. With pacman's lock none begins)
        update_end::alone(&root, || {
            self.may_change(run).map_err(stay)?;
            self.change(run).map_err(|why| if boot::setup_mode(&root) { why + AGAIN } else { why })
        })
        .unwrap_or_else(|| {
            Err("nothing was changed: apps are being installed or updated right now. Run this again when that's finished".into())
        })
    }

    /// Whether the keys can be changed, looked at before anything is. Ok: the disks that the TPM opens by the firmware's keys, and
    /// something else too, or of which that is not known.
    fn may_change(&self, run: Run) -> Result<Vec<(String, ByTpm)>, String> {
        let root = &self.root;
        {
            // (a rollback has /boot until its mark is there)
            let _locked = boot::lock(root, &mut || say("waiting for another program to finish changing /boot"), &|| false)?;
            if let (Some(why), _) = held(&self.p(PENDING)) {
                return Err(why);
            }
            self.partitions()?;
        }
        if let Some(why) = keys::not_mounted(root) {
            return Err(why);
        }
        if sh::exists(&self.p(SETTINGS)) {
            return Err(format!(
                "sbctl has its own settings here ({SETTINGS}), but this works only with the keys that the installer makes"
            ));
        }
        let gone = keys::gone_for_good(root);
        if !gone && !keys::whole(&self.p(keys::DIR)) {
            let elsewhere = || {
                format!(
                    "the signing key is in the TPM or on a security key, but this changes only keys that are files. If the firmware has \
                     no keys, this command gives it the existing ones: {}",
                    enroll_these()
                )
            };
            return Err(keys::trouble(root).unwrap_or_else(elsewhere));
        }
        if gone && !sh::exists(&self.p(boot::SECURE_BOOT)) {
            return Err("your computer's firmware has no Secure Boot".into());
        }
        // (with keys the trial in `can_sign` finds it out)
        if gone && !sh::exists(&self.p("/usr/bin/sbctl")) {
            return Err(format!(
                "sbctl, which makes the keys and signs with them, isn't installed. To install it: {} pacman -S sbctl",
                sh::AS_ROOT
            ));
        }
        self.all_there()?;
        self.can_sign()?;
        // (somebody who clears the keys by hand changes what the TPM goes by too)
        let disks = by_the_tpm(run);
        for (disk, how) in &disks {
            let ByTpm::Alone(clevis) = how else { continue };
            let (root, enroll) = (sh::AS_ROOT, "systemd-cryptenroll");
            let (what, key) = match clevis {
                None => ("the TPM", format!("{root} {enroll} --unlock-tpm2-device=auto --recovery-key {disk}")),
                Some(slot) => (
                    "clevis",
                    format!(
                        "{root} {enroll} --recovery-key {disk}, which asks for what `{root} clevis luks pass -d {disk} -s {slot}` prints"
                    ),
                ),
            };
            return Err(format!(
                "only {what} unlocks the encrypted disk {disk}, and that might depend on the keys that the firmware has now. With other \
                 keys, you might never be able to unlock it again. Add a recovery key first: {key}"
            ));
        }
        let (code, target) = run(&["systemctl", "get-default"]);
        if code == 0 && target.trim() != GRAPHICAL {
            let set = format!("{} systemctl set-default {GRAPHICAL}", sh::AS_ROOT);
            return Err(format!(
                "the firmware gets the keys only at a start into {GRAPHICAL}, but this system starts into {}. To change that: {set}",
                target.trim()
            ));
        }
        // (the image of each kernel is made anew: one that cannot be would leave a computer that does not start)
        let id = boot::os_id(root).map_err(|e| format!("the system's ID can't be read: {e}"))?;
        let line = boot::cmdline(root).map_err(|e| format!("the system's command line can't be read: {e}"))?;
        // (a line from before the images knew their disk)
        let older = |why: String| match why.starts_with("the command line") {
            true => format!("{why}. To see how to fix it, run `labyrinth-selfcheck`"),
            false => why,
        };
        let own = (self.would_own)(root, &line).map_err(|refused| older(refused.into()))?;
        for (base, _) in boot::kernels(root).iter().filter(|(base, _)| Preset::of(root, &id, base).keeper) {
            self.ready(&id, base, &line, own.as_ref())
                .map_err(|e| format!("couldn't make {} again: {}", boot::main_uki(&id, base), e.why))?;
        }
        // (last: nobody is to clear them for a change that cannot be made)
        if !boot::setup_mode(root) && (gone || sbctl::enrolled(root) == Some(false)) {
            let asks = match disks.iter().map(|(disk, _)| disk.as_str()).collect::<Vec<_>>().join(" and ") {
                all if all.is_empty() => all,
                all => format!(
                    ". The start after that might ask for the password or the recovery key of {all}, so make sure you know one \
                                of them first"
                ),
            };
            let has = if gone { "keys, but this system has none" } else { "different keys than this system" };
            return Err(format!("the firmware has {has}, so this system can't remove them. {CLEAR}{asks}"));
        }
        Ok(disks)
    }

    /// Whether this makes the first keys of the system, or an earlier run has and the firmware does not have them yet.
    fn first(&self) -> bool {
        let has = || !boot::setup_mode(&self.root) && sbctl::enrolled(&self.root) == Some(true);
        keys::gone_for_good(&self.root) || keys::are_first(&self.root) && !has()
    }

    /// Whether what the computer starts can be signed, tried with the present keys where there are some: once the firmware has given up
    /// its own, whatever cannot be signed keeps it from getting any.
    fn can_sign(&self) -> Result<(), String> {
        // (sbctl signs a damaged program too, and the good one on the EFI partition would go for it)
        if !is_whole(&self.p(PROGRAM)) {
            return Err(format!("{PROGRAM} is damaged. To restore it: {} pacman -S systemd", sh::AS_ROOT));
        }
        // (with a list that it cannot read sbctl signs nothing. An empty one it takes, and nobody would hear of what is not signed any more)
        let list = self.signs_list();
        if !sbctl::is_list(&list) && !self.first() {
            // (sbctl writes nothing into its list for a program whose signed copy it finds good)
            let root = sh::AS_ROOT;
            let mut again =
                format!("`{root} rm -f {} {PROGRAM_SIGNED}`, then `{root} sbctl sign -s -o {PROGRAM_SIGNED} {PROGRAM}`", sbctl::FILES_JSON);
            if sh::exists(&self.p(fwupd_secure_boot::EFI)) {
                again.push_str(&format!(", then `{root} labyrinth-fwupd-secure-boot`"));
            }
            return Err(format!(
                "{}, sbctl's list of what it signs, is empty or damaged. To make it again: {again}. If it had programs of your own, add \
                 them again after this has made the new keys, but before you restart (see the recovery guide)",
                sbctl::FILES_JSON
            ));
        }
        // (WORK is one for all)
        let _locked = boot::lock(&self.root, &mut || say("waiting for another program to finish changing /boot"), &|| false)?;
        let sign = self.sign.ok_or("nothing can be signed: there are no keys")?;
        let there_are_keys = keys::there(&self.p(keys::DIR));
        let tried = |file: &str| {
            if !there_are_keys {
                return Ok(());
            }
            let program = fs::read(file).map_err(|e| e.to_string())?;
            boot::signed_program(&program, &self.p(WORK), sign).map(|_| ())
        };
        tried(&self.p(PROGRAM)).map_err(|why| format!("can't sign anything with the current keys (tried with {PROGRAM}): {why}"))?;
        let copies = sbctl::copies(&list);
        for file in sbctl::files(&list) {
            let listed = |why: &str| format!("{file}, which is in sbctl's list: {why}. ");
            let there = place(&self.root, &file).map_err(|e| listed(&e.to_string()) + &not_needed(&file))?;
            if !pe::whole(&there) {
                let again = match file.as_str() {
                    fwupd_secure_boot::EFI => format!("To restore it: {} pacman -S fwupd-efi", sh::AS_ROOT),
                    _ => format!("Restore it. If it belongs to a package, install that package again. {}", not_needed(&file)),
                };
                return Err(listed("it's damaged") + &again);
            }
            tried(&there).map_err(|why| listed(&format!("it can't be signed ({why})")) + &not_needed(&file))?;
            // (`list` writes the signed one beside the one that is there, when that has to be made)
            let copy = copies.iter().find(|(f, _)| *f == file).map(|(_, copy)| copy);
            if copy.is_none() && self.goes_on() && sbctl::signed(&self.root, &there) {
                continue;
            }
            let to = self.p(copy.unwrap_or(&file));
            let Some(dir) = ["/efi", boot::BOOT].into_iter().find(|dir| to.starts_with(&format!("{}/", self.p(dir)))) else { continue };
            let need = fs::metadata(&there).map_or(0, |m| m.len()) + boot::MORE;
            if let Some(free) = (self.free)(&self.p(dir)).filter(|free| *free < need) {
                let (root, mb) = (sh::AS_ROOT, |bytes: u64| bytes.div_ceil(1_000_000));
                let out = copy.map_or(String::new(), |copy| format!("-o {copy} "));
                return Err(listed(&format!("signing it takes another {} MB on {dir}, which has {} MB free", mb(need), free / 1_000_000))
                    + &format!(
                    "Free up space there. Or take it off the list ({root} sbctl remove-file {file}), and sign it yourself after this has \
                     made the new keys, but before you restart: {root} sbctl sign -s {out}{file}"
                ));
            }
        }
        Ok(())
    }

    /// Whether an earlier run has made the new keys, and this one goes on with them.
    fn goes_on(&self) -> bool {
        boot::setup_mode(&self.root) && keys::are_new(&self.root)
    }

    /// sbctl's list of what it signs, as text.
    fn signs_list(&self) -> String {
        fs::read_to_string(self.p(sbctl::FILES_JSON)).unwrap_or_default()
    }

    /// Whether each kernel that the computer may start with is whole, and there is an image that what gives the firmware the keys takes.
    fn all_there(&self) -> Result<(), String> {
        let (root, id) = (&self.root, boot::os_id(&self.root).map_err(|e| format!("the system's ID can't be read: {e}"))?);
        let images = programs_in(root, IN_MENU);
        // (the image of a kernel whose update was cut short is what the computer starts with, and it cannot be made again)
        let (whole, known) = (boot::kernels(root), update_end::known_kernels(root));
        let half = |path: &&String| {
            placed::kernel_of(&id, path).is_some_and(|base| !whole.iter().any(|(b, _)| b == base) && known.iter().any(|b| b == base))
        };
        if Unfinished::read(root).open.is_some() || images.iter().any(|path| half(&path)) {
            return Err(format!(
                "an update isn't finished. Let it finish, or, if it was interrupted: {} labyrinth-package-hold repair",
                sh::AS_ROOT
            ));
        }
        let gone = self.gone(&id);
        if made_here(&self.root, &id).is_empty() && images.iter().all(|image| gone.contains(image)) {
            return Err(format!(
                "the program that gives the keys to the firmware needs the image of a kernel in {IN_MENU}, but the presets in {} don't \
                 make one there",
                boot::PRESETS
            ));
        }
        Ok(())
    }

    /// The images that the system may start with that neither this program nor sbctl, by its list, signs, and that do not have the
    /// signature yet.
    fn others(&self) -> Vec<String> {
        let (id, list) = (boot::os_id(&self.root).unwrap_or_default(), self.signs_list());
        let mut known = made_here(&self.root, &id);
        known.extend(sbctl::files(&list));
        known.extend(sbctl::copies(&list).into_iter().map(|(_, copy)| copy));
        // (one of a kernel that is gone goes)
        known.extend(self.gone(&id));
        // (where this goes on with a change, the keys are the new ones already)
        let goes_on = self.goes_on();
        let signed = |image: &str| goes_on && sbctl::signed(&self.root, &self.p(image));
        main_images(&self.root, &id).into_iter().filter(|image| !known.contains(image) && !signed(image)).collect()
    }

    /// Whether /boot, and the EFI partition where that is another one, are there and can be written to. The caller has /boot locked.
    fn partitions(&self) -> Result<(), String> {
        self.sound()?;
        match boot::esp(&self.root) {
            boot::BOOT => Ok(()),
            // (the next start needs it)
            esp if boot::by_hand(&self.root, esp) => {
                Err(format!("/etc/fstab has noauto for {esp}, but it has to be mounted at every start. Remove noauto there"))
            }
            esp => fat::sound(self.disk, &self.root, esp).map(|_| ()),
        }
    }

    fn change(&mut self, run: Run) -> Result<(), String> {
        let root = self.root.clone();
        // (a disk that no signed image was made for gets its secret here)
        let line = boot::cmdline(&root).map_err(|e| format!("nothing was changed: the system's command line can't be read: {e}"))?;
        self.own_disk(&line).map_err(|refused| format!("nothing was changed: {}", refused.why))?;
        // (without the marker it does nothing. One that is not there is found out before anything is changed)
        let (code, said) = run(&["systemctl", "enable", ENROLL]);
        if code != 0 {
            return Err(format!(
                "nothing was changed: couldn't enable {ENROLL}, which gives the keys to the firmware ({}). It's in the package \
                 yggdrasil-installer",
                said.trim()
            ));
        }
        // (what an earlier run has asked for, before the keys that it was for go)
        match fs::remove_file(self.p(MARKER)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(format!("{MARKER}: {e}")),
            _ => {}
        }
        if !boot::setup_mode(&root) {
            // (the change before this one is through, and no start has come after it)
            keys::after_a_change(&root);
            let (code, said) = run(&["sbctl", "reset"]);
            if !boot::setup_mode(&root) && code == 0 {
                return Err(
                    "sbctl says that it removed the keys from the firmware, but the firmware doesn't show that yet. Restart, and run this \
                     again right away: after that restart, your computer might start anything"
                        .into(),
                );
            }
            if !boot::setup_mode(&root) {
                return Err(format!(
                    "the firmware didn't give up its keys (sbctl: exit code {code}, {}). Nothing was changed. {CLEAR}",
                    said.trim()
                ));
            }
            self.say("the firmware has given up its keys".into());
        }
        if keys::renewed(&root, &|keys, number| {
            run(&["sbctl", "--disable-landlock", "create-keys", "--export", keys, "--database-path", number])
        })? {
            self.say("made new keys".into());
        }
        if self.first() {
            self.first_list(run)?;
            // (there was nothing to try it with before)
            self.can_sign()?;
        }
        // (what each of them could not do it has said, and what is not signed after it is looked for)
        self.programs();
        self.check_with(true);
        // (what is signed in its own place needs the room that the older versions take)
        self.loader_copies()?;
        self.list()?;
        self.sync();
        if self.only_signed_versions()? {
            // (they had no room beside the ones from before. Left to the next start, they would be half written while the files are checked)
            self.sync();
        }
        self.all_signed()?;
        keys::set_up_with(&root)?;
        // the last thing, with all else on the disk
        let wrong = |e: io::Error| format!("{MARKER}: {e}");
        boot::sync_fs(&self.p("/")).map_err(wrong)?;
        sh::mkdir_p(&self.p(&crate::py::dirname(MARKER)))
            .and_then(|()| boot::write_synced(&self.p(MARKER), marker_text(boot::esp(&root)).as_bytes(), 0o600))
            .map_err(wrong)
    }

    /// sbctl's list as the installer makes it, for a system that had no keys and has none, or only what is left of one: systemd-boot is
    /// in it, whose new version sbctl signs in an update, and fwupd's program.
    fn first_list(&mut self, run: Run) -> Result<(), String> {
        if !sbctl::is_list(&self.signs_list()) {
            // (sbctl lists no program whose signed copy it finds good)
            for file in [sbctl::FILES_JSON, PROGRAM_SIGNED] {
                sh::rm_f(&self.p(file)).map_err(|e| format!("{file}: {e}"))?;
            }
            let (code, said) = run(&["sbctl", "sign", "-s", "-o", PROGRAM_SIGNED, PROGRAM]);
            if code != 0 {
                return Err(format!("sbctl couldn't sign {PROGRAM} (exit code {code}, {})", said.trim()));
            }
        }
        // (also where it was installed while there were no keys, or a run was cut short before this)
        if sh::exists(&self.p(fwupd_secure_boot::EFI)) {
            let (code, said) = run(&["labyrinth-fwupd-secure-boot"]);
            if code != 0 {
                self.say(format!("fwupd, which updates firmware, can't do that with Secure Boot on: {}", said.trim()));
            }
        }
        Ok(())
    }

    /// systemd-boot on the EFI partition, and the copy of it that the firmware takes when it knows no other: where the version is the same
    /// `bootctl` leaves them as they are, whoever has signed them. Only what starts the computer takes their place.
    fn loader_copies(&mut self) -> Result<(), String> {
        let _locked = boot::lock(&self.root, &mut || say("waiting for another program to finish changing /boot"), &|| false)?;
        // (where nothing is mounted, they would be written beside the partition)
        self.partitions()?;
        let read = |path: &str| fs::read(self.p(path)).map_err(|e| format!("{path}: {e}"));
        let (program, signed) = (read(PROGRAM)?, read(PROGRAM_SIGNED)?);
        let good = |path: &str| is_whole(&self.p(path)) && sbctl::signed(&self.root, &self.p(path));
        if !good(PROGRAM_SIGNED) {
            return Err(format!(
                "{PROGRAM_SIGNED} is damaged or isn't signed with the new keys, so systemd-boot on the EFI partition stays as it is"
            ));
        }
        let [first, fallback] = loaders(&self.root);
        // (the second one can be another system's, which somebody may have signed with these keys)
        let old = sbctl::certificate_in(&self.p(keys::OLD)).unwrap_or_default();
        let second = self.p(&fallback);
        let (systemds, had_ours) = (pe::section(&second, ".sdmagic").is_ok(), pe::signed_with(&second, &old));
        let ours = systemds && had_ours || fs::read(&second).is_ok_and(|b| pe::same_or_signed(&program, &b));
        for (path, ours) in [(&first, true), (&fallback, ours)] {
            if ours && !good(path) {
                fat::write(self.disk, &self.root, &self.p(path), &signed)?;
            }
        }
        let listed = || sbctl::files(&self.signs_list()).contains(&fallback);
        if !ours && (systemds || had_ours) && !sbctl::signed(&self.root, &second) && !listed() {
            self.say(format!(
                "{fallback} isn't from this system, so it stays as it is. To sign it with the new keys: {} sbctl sign {fallback}",
                sh::AS_ROOT
            ));
        }
        Ok(())
    }

    /// What sbctl has in its list. (sbctl writes over a program that has no signed copy of its own: the power may not go then.)
    fn list(&self) -> Result<(), String> {
        // (WORK is one for all)
        let _locked = boot::lock(&self.root, &mut || say("waiting for another program to finish changing /boot"), &|| false)?;
        let list = self.signs_list();
        let sign = self.sign.ok_or("there are no keys")?;
        let mut copies = sbctl::copies(&list);
        let alone = |file: &String| !copies.iter().any(|(f, _)| f == file) && !sbctl::signed(&self.root, &self.p(file));
        let alone: Vec<String> = sbctl::files(&list).into_iter().filter(alone).collect();
        copies.extend(alone.into_iter().map(|file| (file.clone(), file)));
        for (file, copy) in &copies {
            sbctl::copy_anew(&self.root, file, copy, &self.p(WORK), sign)
                .map_err(|e| format!("couldn't sign {copy}: {e}. {}", not_needed(file)))?;
        }
        Ok(())
    }

    /// An older version whose image was not made anew leaves the menu: the firmware would refuse it. (`sync` brings it back when it can be
    /// made.) None does while the system's own images are not signed: what keeps those from it may keep all from it. Ok: whether one has.
    fn only_signed_versions(&mut self) -> Result<bool, String> {
        let id = boot::os_id(&self.root).map_err(|e| format!("the system's ID can't be read: {e}"))?;
        let _locked = boot::lock(&self.root, &mut || say("waiting for another program to finish changing /boot"), &|| false)?;
        let (sound, mut some) = (self.sound()?, false);
        if !main_images(&self.root, &id).iter().all(|image| self.signed(&self.p(image))) {
            return Ok(false);
        }
        for name in names(&self.p(ENTRIES)).into_iter().filter(|name| is_entry(name)) {
            let path = self.p(&format!("{ENTRIES}/{name}"));
            let Some(text) = ours(&id, &name, &path) else { continue };
            let images: Vec<String> = entry_values(&text, "uki").map(|file| self.p(&format!("{}{file}", boot::BOOT))).collect();
            if images.iter().all(|image| self.signed(image)) {
                continue;
            }
            let wrong = |e| format!("couldn't remove {path}: {e}");
            gone(sound.remove(&path, &[])).and_then(|()| sound.settle()).and_then(|()| sound.retire(&images)).map_err(wrong)?;
            self.say(format!("removed the entry {name}: its image isn't signed with the new keys"));
            some = true;
        }
        Ok(some)
    }

    /// Whether everything that the firmware or the boot menu starts has the signature of the present keys: the same files that Yggdrasil's
    /// program looks at before it gives the firmware the keys.
    fn all_signed(&self) -> Result<(), String> {
        let _locked = boot::lock(&self.root, &mut || say("waiting for another program to finish changing /boot"), &|| false)?;
        let id = boot::os_id(&self.root).map_err(|e| format!("the system's ID can't be read: {e}"))?;
        let all = [main_images(&self.root, &id), programs_beside(&self.root), programs_in(&self.root, FILES)].concat();
        let mut not: Vec<String> = all.into_iter().filter(|path| !sbctl::signed(&self.root, &self.p(path))).collect();
        if not.iter().any(|path| !path.starts_with(FILES)) {
            // (the older versions wait for the others: `only_signed_versions`)
            not.retain(|path| !path.starts_with(FILES));
        }
        match not.is_empty() {
            true => Ok(()),
            // (the computer may start with one of them, and nobody is to delete that)
            false => Err(format!(
                "not signed with the new keys: {}. For anything that is made here, the reason is shown above. If you put a file there \
                 yourself, sign it ({} sbctl sign FILE), or remove it if you know that your computer starts without it",
                not.join(", "),
                sh::AS_ROOT
            )),
        }
    }
}

/// The images that the keeper makes for the installed kernels of the system at ROOT, which has this ID.
fn made_here(root: &str, id: &str) -> Vec<String> {
    let kernels = boot::kernels(root).into_iter().map(|(base, _)| base);
    kernels.filter(|base| Preset::of(root, id, base).keeper).map(|base| boot::main_uki(id, &base)).collect()
}

/// The images that the system itself may start with: those, and all others that the menu finds by itself. (What somebody's own preset
/// makes cannot always be read, and it can lie on the EFI partition.)
fn main_images(root: &str, id: &str) -> Vec<String> {
    let mut all = [of_its_kernels(root, id), programs_in(root, IN_MENU)].concat();
    all.sort();
    all.dedup();
    all
}

/// The images of the installed kernels: those that the keeper makes, and those there that a preset names.
fn of_its_kernels(root: &str, id: &str) -> Vec<String> {
    let of = |base: &str| Preset::of(root, id, base).uki.into_iter().chain(boot::named_images(root, base));
    let named = boot::kernels(root).into_iter().flat_map(|(base, _)| of(&base).collect::<Vec<_>>());
    made_here(root, id).into_iter().chain(named.filter(|uki| sh::exists(&at(root, uki)))).collect()
}

/// Whether FILE is the image of another system than the one with this ID, as it says itself: several can keep theirs in the same folder.
/// (A boot loader has an ID of its own, and no kernel.)
fn of_another(file: &str, id: &str) -> bool {
    let release = pe::section(file, ".osrel").unwrap_or_default();
    let release = String::from_utf8_lossy(&release);
    boot::os_field(release.trim_end_matches('\0'), "ID").is_some_and(|its| its != id) && pe::section(file, ".linux").is_ok()
}

/// The partitions of the system at ROOT that the boot menu looks at.
fn in_the_menu(root: &str) -> Vec<&'static str> {
    let mut all = vec![boot::BOOT, boot::esp(root)];
    all.dedup();
    all
}

/// The programs that the entries of the boot menu of the system at ROOT start, each with the word that names it there. Not those that are
/// gone: such an entry starts nothing anyway.
fn in_entries(root: &str) -> Vec<(String, &'static str)> {
    let mut found = vec![];
    for partition in in_the_menu(root) {
        let dir = at(root, &format!("{partition}/loader/entries"));
        for name in names(&dir).into_iter().filter(|name| is_entry(name)) {
            let text = fs::read(format!("{dir}/{name}")).unwrap_or_default();
            let text = String::from_utf8_lossy(&text);
            for word in ["linux", "efi", "uki"] {
                let named = entry_values(&text, word).map(|v| format!("{partition}/{}", v.replace('\\', "/").trim_start_matches('/')));
                found.extend(named.filter(|file| sh::exists(&at(root, file))).map(|file| (file, word)));
            }
        }
    }
    found
}

/// The programs beside its images that the firmware or the boot menu of the system at ROOT starts, and the signed copy that the next start
/// puts onto the EFI partition.
fn programs_beside(root: &str) -> Vec<String> {
    let [first, fallback] = loaders(root);
    let mut all = vec![first, PROGRAM_SIGNED.to_string()];
    all.extend(Some(fallback).filter(|path| pe::section(&at(root, path), ".sdmagic").is_ok()));
    all.extend(Some(MEMTEST.to_string()).filter(|path| sh::exists(&at(root, path))));
    all
}

/// Whether the system at ROOT starts while Secure Boot is on, each of its images and all beside them: the firmware has its keys, each
/// program is to its last byte what was signed with them, and no image was made for another disk. FIRMWARE: where that computer's
/// variables are (the running system, when ROOT is one that it has mounted). Ok: the folders of other boot loaders on its EFI partition and
/// the images of other systems, which nobody has looked at. Err: what is not so, or cannot be told.
pub fn starts_with_secure_boot(root: &str, firmware: &str, own: own_disk::Find) -> Result<Vec<String>, String> {
    let (dir, id) = (at(root, keys::DIR), boot::os_id(root).map_err(|e| format!("the system's ID can't be read: {e}"))?);
    // (one in the TPM cannot be told to be whole)
    if !keys::whole(&dir) && !keys::elsewhere(&dir) {
        return Err(format!("the keys in {} aren't complete", keys::DIR));
    }
    if boot::setup_mode(firmware) || sbctl::takes(firmware, &dir) != Some(true) {
        return Err("the firmware might not have the system's keys".into());
    }
    let unknown = |(base, _): &(String, String)| Preset::of(root, &id, base).unread || boot::names_an_unknown_image(root, base);
    if let Some((base, _)) = boot::kernels(root).into_iter().find(unknown) {
        return Err(format!("can't tell what {base} starts with from {}/{base}.preset", boot::PRESETS));
    }
    let of_kernels = of_its_kernels(root, &id);
    let another = |path: &String| !of_kernels.contains(path) && of_another(&at(root, path), &id);
    let mut all = main_images(root, &id);
    all.extend(in_the_menu(root).iter().flat_map(|partition| programs_in(root, &format!("{partition}/EFI/Linux"))));
    all.sort();
    all.dedup();
    let (mut theirs, main): (Vec<_>, Vec<_>) = all.iter().cloned().partition(another);
    if main.is_empty() {
        return Err("there's no startup image".into());
    }
    let mut images = [main, programs_in(root, FILES)].concat();
    let signed = |path: &str| {
        let file = at(root, path);
        pe::whole(&file) && sbctl::signed(root, &file) && pe::as_signed(&file)
    };
    if let Some(path) = images.iter().chain(&programs_beside(root)).find(|path| !signed(path)) {
        return Err(format!("{path} is missing, damaged, or not signed with the system's keys"));
    }
    for (path, word) in in_entries(root) {
        // (the entries of the older versions name what is known already)
        if images.contains(&path) {
            continue;
        } else if signed(&path) {
            images.push(path);
        } else if another(&path) || word == "efi" && pe::signed_file(&at(root, &path)) && !sbctl::signed(root, &at(root, &path)) {
            // (a boot loader that somebody else has signed: the firmware may have that key)
            theirs.push(path);
        } else {
            return Err(format!(
                "{path}, which a boot menu entry starts, is damaged or not signed with the system's keys. (If it belongs to another \
                 system, this one still starts: you can turn on Secure Boot if you can do without that one)"
            ));
        }
    }
    theirs.sort();
    theirs.dedup();
    for path in &images {
        // (one of somebody's own looks at no disk, and then refuses none)
        let image = pe::section(&at(root, path), ".initrd").unwrap_or_default();
        if !own_disk::looks(&image) {
            continue;
        }
        let line = pe::section(&at(root, path), ".cmdline")?;
        let line = String::from_utf8_lossy(&line).trim_matches(['\0', '\n']).to_string();
        if !own(root, &line)?.is_some_and(|own| own_disk::knows(&image, &own)) {
            return Err(format!("{path} was made for a different disk than the one that the system is on"));
        }
    }
    Ok([other_loaders(root, &all), theirs].concat())
}

/// The folders of other boot loaders on the EFI partition of the system at ROOT, whose own images are MINE. (Microsoft's own is signed.)
pub(super) fn other_loaders(root: &str, mine: &[String]) -> Vec<String> {
    let (esp, mut ours) = (boot::esp(root), vec!["systemd", "boot", "microsoft"]);
    // (the images of this system are on /boot)
    if esp == boot::BOOT {
        ours.push("linux");
    }
    let all = format!("{esp}/EFI");
    let known = |name: &str| ours.contains(&name.to_ascii_lowercase().as_str());
    let mut found = names(&at(root, &all));
    found.retain(|name| !known(name) && programs_in(root, &format!("{all}/{name}")).iter().any(|file| !mine.contains(file)));
    found
}

/// The two places of systemd-boot on the EFI partition of the system at ROOT.
fn loaders(root: &str) -> [String; 2] {
    ["systemd/systemd-bootx64.efi", "BOOT/BOOTX64.EFI"].map(|file| format!("{}/EFI/{file}", boot::esp(root)))
}
