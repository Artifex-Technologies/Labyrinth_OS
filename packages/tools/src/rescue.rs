//! labyrinth-rescue: an installed Labyrinth OS put right from the Labyrinth USB stick when it no longer starts (LAB-12). The
//! boot menu's Rescue entries start it on the first console (labyrinth-rescue.service, live medium only); `run0 labyrinth-rescue`
//! starts it in a terminal. A guided session in plain lines, which a screen reader reads as they come (nothing is drawn on the
//! screen): it finds the installed system's partition and opens it when it is encrypted, shows the snapshots, repairs the boot
//! loader as the installer installed it, undoes the last rollback or rolls back to a snapshot, and opens a shell inside the system. Every step is shown
//! before it runs and asked with yes or no; what it mounted and opened is unmounted and closed on every way out, Ctrl+C
//! included. `--dry-run` prints the commands and runs none (only lsblk, which reads). Its help is src/doc/labyrinth-rescue.txt,
//! the guide docs/RESCUE.md.
//!
//! Before anything else, a hibernated system's image is looked for (hibernation.rs, LAB-146): while one waits, no step runs; the
//! session says what to do and offers to discard it. When that cannot be checked, it says why and asks before it goes on. Then the copy of
//! a boot partition whose repair was cut short (rescue/anew.rs, LAB-214).
//!
//! The snapshots and the rollback are labyrinth-rollback's own code (rollback.rs, called in this process with `--device`): its
//! `list`, then `--dry-run N` for the plan and `--yes N` after the rescue's own yes; and the same with `undo` when the system was
//! rolled back and the one from before that is still kept.
//!
//! The boot loader's repair mounts the system with the boot partitions its /etc/fstab names (/boot, and the EFI partition at
//! /boot/efi or /efi), then goes by how the system starts (`boot::Loader::of`). Every program of it runs inside the system
//! (arch-chroot), so its own programs, settings and Secure Boot keys are used; the files the rescue writes itself are written
//! whole (`fat::write`). A boot partition gets the file check of a start before it is mounted: the system on the disk may not have
//! started since the power went, and what writes there needs a file system without a fault (boot/fat.rs). Both loaders are UEFI
//! only, as Yggdrasil's installer (yggdrasil-install-system) installs them, and the stick itself starts only with Secure Boot off:
//!
//! - systemd-boot (a system with /etc/kernel/cmdline; Yggdrasil's docs/CONTRACTS.md, "systemd-boot installs"): `bootctl
//!   install` when the EFI partition holds no other system; else systemd-boot's program copied there as bootctl copies it (the
//!   system's signed copy, systemd-bootx64.efi.signed, when it has one), since bootctl would also replace the firmware's
//!   fallback copy, which may be the other system's, with loader/entries.srel when it is missing. Before that a look whether
//!   what the system has of it is whole, and signed when there are keys (`programs::loader`, as before systemd's own unit):
//!   when nothing would start the computer, the one that is there stays. Then a check that the program there is the system's
//!   (in a chroot bootctl may exit 0 having done nothing); the firmware's boot entry (efibootmgr) when it has none that starts
//!   systemd-boot from this EFI partition, right after the program it names is in place, so that no later step's failure keeps
//!   it from being written; loader.conf as the install leaves it (boot::loader_conf) when it is missing or empty;
//!   `labyrinth-boot-keeper preset`, the preset of a kernel that has none; `depmod` for a kernel whose modules are not listed
//!   (an update cut short leaves both so); a kernel's copy where its preset names it, for mkinitcpio reads the version from it,
//!   from the system's own kernel when it is missing or is another kernel's; `mkinitcpio -P`, which gives each start-up image
//!   to the system's keeper for its unified image, signed when there are keys; with those keys `sbctl sign-all`, for what is
//!   in sbctl's list, or while a file of that list is cut short `sbctl sign` for each of the others (before either, the signed
//!   copies that sbctl has beside a program are made anew, since a damaged one stops it); and `labyrinth-boot-keeper
//!   sync`, the older versions in the boot menu.
//! - GRUB (a system installed before systemd-boot): `grub-install --target=x86_64-efi --efi-directory=/boot/efi
//!   --bootloader-id=Labyrinth --recheck`, the firmware's fallback copy (`--removable`) when the EFI partition holds no other
//!   system, then `grub-mkconfig`. Nothing is signed: where the system has sbctl's keys (Secure Boot set up by hand), the
//!   session says so.
//!
//! sign-all exits 1 when a file in sbctl's list is gone (a removed kernel): the rest still runs, and the session says the
//! signing was not complete. mkinitcpio ends with an error also when somebody's own preset makes an image that nothing signs: what
//! follows it runs all the same, since the boot loader's program is new by then and must be signed, and such an image is named at
//! the end. A firmware entry or a keeper run that fails is said, and the rest runs too. At the end of either
//! repair the system is looked at as after an update (`update_end::misses`): what it still misses is said, and not that it is
//! repaired. Everything that touches a disk goes through `Sys`, so the tests run the whole session against a fake.

use crate::boot::{self, anew::World, fat, Loader};
use crate::boot_keeper::{self, new_keys, programs};
use crate::crypttab::{self, Table};
use crate::hibernation::{self, place, Found, Looked};
use crate::own_disk;
use crate::sbctl::{self, keys};
use crate::sh::{self, Io};
use crate::update_end::{self, in_words};
use serde_json::Value;
use std::cell::RefCell;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::rc::Rc;

mod anew;
mod second;

pub const DOC: &str = include_str!("doc/labyrinth-rescue.txt");
/// GRUB's folder on the EFI partition, and the label of the firmware's boot entry, GRUB's or systemd-boot's: the installer's
/// (the OS's name in labyrinth-installer.conf, `name = Labyrinth`)
pub const LOADER_ID: &str = "Labyrinth";
/// The name the installer gives the opened encrypted root (Yggdrasil's installer: the OS's ID and "-root"), so that the system
/// seen from inside is as it sees itself when it starts
pub const MAPPER: &str = "labyrinth-root";
const BASE: &str = "/run/labyrinth-rescue";
/// Where the installed system is mounted for the boot loader's repair and the shell
pub const ROOT: &str = "/run/labyrinth-rescue/root";
/// GPT's type of an EFI system partition, as lsblk writes it
const ESP_TYPE: &str = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";
/// and that of a boot partition beside it
const BOOT_TYPE: &str = "bc13c2ff-59e6-4262-a352-b275fd6f7172";
/// The file the firmware's boot entry starts (the installer's): the same path on every EFI partition, so only an entry that
/// also names this EFI partition counts
const ENTRY_FILE: &str = "\\EFI\\systemd\\systemd-bootx64.efi";
/// When sbctl itself ends with an error: it exits 1 when a file in its list is gone (a removed kernel or memtest) after signing the others.
const GONE: &str = ": a file in the list might be gone; to take it off the list, run `sbctl remove-file FILE` in the shell step";
/// The same when a signed copy beside its program could not be made anew: that is more likely why.
const OLD_COPY: &str =
    ": a signed copy couldn't be made again, as said above; once that's fixed, run `sbctl sign-all` in the shell step to sign the rest";
pub const LSBLK: [&str; 5] = ["lsblk", "-J", "-p", "-o", "NAME,TYPE,FSTYPE,PARTTYPE,UUID,PARTUUID,LABEL,PARTLABEL,SIZE"];

fn strs(a: &[String]) -> Vec<&str> {
    a.iter().map(String::as_str).collect()
}

fn v(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

/// A command as it would be typed: an argument with anything but plain characters in single quotes.
pub fn shown(argv: &[String]) -> String {
    let plain = |a: &str| !a.is_empty() && a.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_./=:,@+%".contains(&c));
    argv.iter().map(|a| if plain(a) { a.clone() } else { format!("'{}'", a.replace('\'', "'\\''")) }).collect::<Vec<_>>().join(" ")
}

// ---- the disks

/// One block device of lsblk's tree, with the disk it is on and the device it sits on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dev {
    pub name: String,
    pub kind: String,
    pub fstype: String,
    pub parttype: String,
    pub uuid: String,
    pub partuuid: String,
    pub label: String,
    pub partlabel: String,
    pub size: String,
    /// the whole disk (itself for a disk)
    pub disk: String,
    /// the partition under an opened encrypted one; empty for a disk
    pub parent: String,
}

/// lsblk -J's tree, flat.
pub fn devices(json: &str) -> Vec<Dev> {
    fn s(v: &Value, k: &str) -> String {
        v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
    }
    fn walk(v: &Value, disk: &str, parent: &str, out: &mut Vec<Dev>) {
        let name = s(v, "name");
        let disk = if disk.is_empty() { name.clone() } else { disk.to_string() };
        out.push(Dev {
            name: name.clone(),
            kind: s(v, "type"),
            fstype: s(v, "fstype"),
            parttype: s(v, "parttype").to_ascii_lowercase(),
            uuid: s(v, "uuid"),
            partuuid: s(v, "partuuid").to_ascii_lowercase(),
            label: s(v, "label"),
            partlabel: s(v, "partlabel"),
            size: s(v, "size"),
            disk: disk.clone(),
            parent: parent.to_string(),
        });
        for k in v.get("children").and_then(Value::as_array).into_iter().flatten() {
            walk(k, &disk, &name, out);
        }
    }
    let mut out = vec![];
    if let Ok(v) = serde_json::from_str::<Value>(json) {
        for d in v.get("blockdevices").and_then(Value::as_array).into_iter().flatten() {
            walk(d, "", "", &mut out);
        }
    }
    out
}

/// The installed system's partition: btrfs, or encrypted (LUKS) with btrfs inside.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub part: String,
    pub luks: bool,
    /// the encrypted partition is open already, as this device
    pub open: Option<String>,
    pub disk: String,
    pub size: String,
}

impl Target {
    /// The btrfs: the partition, or the opened encrypted one.
    pub fn dev(&self) -> String {
        match (&self.open, self.luks) {
            (Some(o), _) => o.clone(),
            (None, true) => format!("/dev/mapper/{MAPPER}"),
            (None, false) => self.part.clone(),
        }
    }

    fn shown(&self) -> String {
        let kind = match &self.open {
            Some(o) => format!("encrypted, open as {o}"),
            None if self.luks => "encrypted".to_string(),
            None => "btrfs".to_string(),
        };
        format!("{} ({}, {kind}, on the disk {})", self.part, self.size, self.disk)
    }
}

/// The disks this system started from (the USB stick or DVD: an ISO 9660 file system on them).
fn medium(devs: &[Dev]) -> Vec<&str> {
    devs.iter().filter(|d| d.fstype == "iso9660").map(|d| d.disk.as_str()).collect()
}

fn target_of(devs: &[Dev], d: &Dev) -> Option<Target> {
    let t = |luks, open| Some(Target { part: d.name.clone(), luks, open, disk: d.disk.clone(), size: d.size.clone() });
    match d.fstype.as_str() {
        "btrfs" => t(false, None),
        "crypto_LUKS" => match devs.iter().find(|c| c.parent == d.name && c.kind == "crypt") {
            Some(c) if c.fstype == "btrfs" => t(true, Some(c.name.clone())),
            Some(_) => None,
            None => t(true, None),
        },
        _ => None,
    }
}

/// The partitions that may hold the installed system: btrfs or encrypted, on a disk other than the medium.
pub fn candidates(devs: &[Dev]) -> Vec<Target> {
    let medium = medium(devs);
    let may = |d: &&Dev| d.kind == "part" && !medium.contains(&d.disk.as_str()) && !(d.fstype == "crypto_LUKS" && beside(&d.label));
    devs.iter().filter(may).filter_map(|d| target_of(devs, d)).collect()
}

/// An encrypted partition with this LABEL holds something else of a system, as Yggdrasil's installer names them (YGG-785):
/// Labyrinth-home-crypt beside Labyrinth-crypt, which is /; Labyrinth-swap2-crypt is a second swap partition.
fn beside(label: &str) -> bool {
    let role = label.strip_suffix("-crypt").and_then(|l| l.rsplit_once('-')).map(|(_, r)| r.trim_end_matches(|c: char| c.is_ascii_digit()));
    role.is_some_and(|r| ["home", "var", "srv", "opt", "swap"].contains(&r))
}

/// The partition given with --device: a btrfs or encrypted partition, or an opened encrypted one with btrfs inside.
pub fn given(devs: &[Dev], name: &str) -> Result<Target, String> {
    let d = devs.iter().find(|d| d.name == name).ok_or(format!("{name} isn't a device that lsblk -p lists"))?;
    if medium(devs).contains(&d.disk.as_str()) {
        return Err(format!("{name} is on the USB stick or DVD that this runs from"));
    }
    if d.kind == "crypt" {
        if d.fstype != "btrfs" {
            return Err(format!("{name} doesn't contain btrfs"));
        }
        return Ok(Target { part: d.parent.clone(), luks: true, open: Some(d.name.clone()), disk: d.disk.clone(), size: d.size.clone() });
    }
    target_of(devs, d).ok_or(format!("{name} is neither btrfs nor an encrypted (LUKS) partition"))
}

/// The first EFI partition on a disk.
fn esp_on(devs: &[Dev], disk: &str) -> Option<String> {
    devs.iter().find(|d| d.disk == disk && d.kind == "part" && d.parttype == ESP_TYPE).map(|d| d.name.clone())
}

// ---- the installed system's /etc/fstab

/// A file system the installed system mounts.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub spec: String,
    pub dir: String,
    pub fstype: String,
    pub opts: String,
}

/// The file systems in an fstab, without swap and those marked noauto (but for one that is mounted when somebody uses it); a mount point
/// without a "/" at its end.
pub fn fstab(text: &str) -> Vec<Entry> {
    entries(text).into_iter().filter(Entry::at_start).collect()
}

impl Entry {
    /// Mounted at the start, or when somebody uses it.
    fn at_start(&self) -> bool {
        let has = |option: &str| self.opts.split(',').any(|o| o == option);
        !has("noauto") || has("x-systemd.automount")
    }
}

/// The same with all that are marked noauto.
fn entries(text: &str) -> Vec<Entry> {
    let entry = |f: Vec<String>| {
        let [spec, dir, fstype] = [0, 1, 2].map(|n| f.get(n).cloned());
        let (spec, dir, fstype) = (spec?, dir.filter(|d| d.starts_with('/'))?, fstype.filter(|t| t != "swap")?);
        let dir = match dir.trim_end_matches('/') {
            "" => "/".to_string(),
            d => d.to_string(),
        };
        Some(Entry { spec, dir, fstype, opts: f.get(3).cloned().unwrap_or("defaults".into()) })
    };
    boot::fstab_fields(text).filter_map(entry).collect()
}

/// The first device an fstab line names (UUID=, PARTUUID=, LABEL=, PARTLABEL=, or udev's link for one of these, or its own path).
pub fn resolve<'a>(devs: &'a [Dev], spec: &str) -> Option<&'a Dev> {
    named(devs, spec).next()
}

/// All of them: a disk and its copy have the same names. (One over two disks is listed below each.)
fn named<'a>(devs: &'a [Dev], spec: &str) -> impl Iterator<Item = &'a Dev> {
    // (a UUID in large or small letters is the same)
    let plain = |link: String| if link.contains("uuid/") { link.to_lowercase() } else { link };
    let link = hibernation::udev_link(spec).map(plain);
    let has = move |d: &Dev, link: &str| {
        let names = [("UUID", &d.uuid), ("PARTUUID", &d.partuuid), ("LABEL", &d.label), ("PARTLABEL", &d.partlabel)];
        d.name == link
            || names.iter().any(|(tag, value)| boot_keeper::device(&format!("{tag}={value}")).map(plain).as_deref() == Some(link))
    };
    devs.iter().filter(move |d| link.as_ref().is_some_and(|link| has(d, link)))
}

/// The one of ALL, which have one name, that the system on T means: the one on its own disk, also when a copy of the disk is listed first.
fn own(all: &[Dev], t: &Target) -> Option<Dev> {
    all.iter().find(|d| d.disk == t.disk).or(all.first()).cloned()
}

fn depth(dir: &str) -> usize {
    dir.split('/').filter(|c| !c.is_empty()).count()
}

// ---- the commands

fn open_cmd(part: &str) -> Vec<String> {
    v(&["cryptsetup", "open", part, MAPPER])
}

fn root_mount(dev: &str) -> Vec<String> {
    v(&["mount", "-o", "subvol=@", dev, ROOT])
}

/// The mount of what E names, which is on DEVICE, on the folder DIR.
fn mount_args(e: &Entry, device: &str, dir: &str) -> Vec<String> {
    let mut a = v(&["mount"]);
    if e.fstype != "auto" {
        a.extend(v(&["-t", &e.fstype]));
    }
    a.extend(v(&["-o", &e.opts, device, dir]));
    a
}

/// The system keeps in DIR what belongs to its own /usr: pacman's database, the start-up images, the Secure Boot keys. Not what else
/// people mount below /var/lib (Docker's or libvirt's folder on a data disk): nothing here needs that.
fn its_own(dir: &str) -> bool {
    ["/var", "/var/lib"].contains(&dir)
        || ["/var/lib/pacman", "/var/lib/sbctl", "/var/lib/labyrinth"].iter().any(|own| Path::new(dir).starts_with(own))
}

/// SPEC names one certain partition on any disk. Not a path like /dev/sdb1 or /dev/mapper/NAME, which is another one's with other disks
/// there, nor a label: each Labyrinth's btrfs has the same. (udev has a link by-id for the name of each opened or joined disk, too.)
fn certain(spec: &str) -> bool {
    ["UUID=", "PARTUUID=", "/dev/disk/by-uuid/", "/dev/disk/by-partuuid/", "/dev/disk/by-id/"].iter().any(|kind| spec.starts_with(kind))
        && !["dm-name-", "md-name-"].iter().any(|chosen| spec.starts_with(&format!("/dev/disk/by-id/{chosen}")))
}

/// SPEC is a name that the kernel counts out at each start, like /dev/sdb3: with the stick there it may be any partition's, also one on the
/// system's own disk.
fn counted(spec: &str) -> bool {
    spec.strip_prefix("/dev/").is_some_and(|name| !name.contains('/'))
}

/// What can be done about a system that misses something, APART being where its package database is when not in itself: the rollback refuses a
/// snapshot without one, so only those from before that was so are left.
fn cut_short(apart: Result<Option<String>, String>) -> String {
    let what = match apart {
        Ok(None) => "The rollback step can take the system back to a restore point from before it.".to_string(),
        Ok(Some(dir)) => format!(
            "You can finish it in the shell step. The rollback step only helps if you have a restore point from before {dir} was moved \
             out of the system: newer ones have no package database, so it refuses them."
        ),
        Err(why) => format!("You can look into it in the shell step: {why}."),
    };
    format!("An update might not have finished. {what}")
}

fn rollback_args(dev: &str, rest: &[&str]) -> Vec<String> {
    let mut a = v(&["labyrinth-rollback", "--device", dev]);
    a.extend(v(rest));
    a
}

/// A command run inside the system mounted at ROOT.
fn inside(a: &[&str]) -> Vec<String> {
    let mut c = v(&["arch-chroot", ROOT]);
    c.extend(v(a));
    c
}

/// How it is with the boot loader at the end of a repair.
const WRITTEN: &str = "The boot loader is written again";
const ONE_FROM_BEFORE: &str = "systemd-boot on the EFI partition wasn't changed";

/// GRUB written again inside the system mounted at ROOT, as the installer wrote it: its own copy, the firmware's fallback copy
/// (`fallback`), then the menu.
pub fn grub_commands(fallback: bool) -> Vec<Vec<String>> {
    let id = format!("--bootloader-id={LOADER_ID}");
    let install = |rest: &[&str]| {
        let mut a = vec!["grub-install", "--target=x86_64-efi", "--efi-directory=/boot/efi"];
        a.extend(rest);
        inside(&a)
    };
    let mut c = vec![install(&[&id, "--recheck"])];
    if fallback {
        c.push(install(&["--removable"]));
    }
    c.push(inside(&["grub-mkconfig", "-o", "/boot/grub/grub.cfg"]));
    c
}

/// A kernel that is installed in the system (`Sys::kernels`).
#[derive(Clone, Debug, PartialEq)]
pub struct Kernel {
    /// its package base, which its preset has the name of
    pub base: String,
    pub version: String,
    /// where its preset has mkinitcpio read the version from, and the image that the menu starts (`boot::Preset`)
    pub copy: Option<String>,
    pub uki: Option<String>,
    /// whether depmod has listed its modules (`listed`)
    pub listed: bool,
    /// whether that image is one of somebody's own preset, and has no signature: nothing here signs it
    pub unsigned: bool,
    /// whether that image is there and cut short
    pub cut: bool,
}

/// Whether depmod came to its end for the kernel VERSION of the system at ROOT: it writes modules.dep first and modules.devname last. (A
/// power cut can leave empty files, and pacman's database may not have the kernel yet.)
fn listed(root: &str, version: &str) -> bool {
    let there = |f| fs::metadata(format!("{root}/usr/lib/modules/{version}/{f}")).is_ok_and(|m| m.len() > 0);
    there("modules.dep") && there("modules.devname") && update_end::all_listed(root, version)
}

/// One step of systemd-boot's repair, in the system mounted at ROOT (its paths as the system sees them).
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// what bootctl copies of systemd-boot looked at, and signed again where it has to be (`programs::loader`)
    Program,
    /// a program run inside it (arch-chroot)
    Run(Vec<String>),
    /// a file copied whole (from, to)
    Copy(String, String),
    /// a file written whole (the file, its text)
    Write(String, String),
    /// the file (systemd-boot's program on the EFI partition) must be a copy of the second
    Same(String, String),
    /// loader.conf (its path) as the install leaves it (boot::loader_conf)
    LoaderConf(String),
    /// Each kernel copied to where its preset has mkinitcpio read the version from (`Sys::kernels`), when that copy is missing or
    /// is another kernel's: a rollback cut short leaves the newer kernel's there over the older modules. It fails when the modules
    /// of one are still not listed.
    Kernels,
}

/// The keeper's COMMAND inside the system.
fn keeper(command: &str) -> Step {
    Step::Run(inside(&["labyrinth-boot-keeper", command]))
}

impl Step {
    /// The step as the session shows it.
    pub fn shown(&self) -> String {
        match self {
            Step::Program => {
                "check that systemd-boot's program is complete, and signed if there are Secure Boot keys (if it isn't signed, sign it)"
                    .into()
            }
            Step::Run(c) => shown(c),
            Step::Copy(from, to) => format!("copy {from} to {to}"),
            Step::Write(p, text) => format!("write {p}: {}", text.trim_end()),
            Step::Same(p, of) => format!("check that {p} is a copy of {of}"),
            Step::LoaderConf(p) => {
                format!(
                    "write {p} the way the installer does: the menu hidden, editor no, and the {} kernel's image as the default",
                    boot::MAIN_KERNEL
                )
            }
            Step::Kernels => {
                "copy each kernel to the place that its preset names, if that copy is missing or belongs to another kernel".into()
            }
        }
    }

    /// The program it runs inside the system (`Step::Run`).
    fn program(&self) -> Option<&str> {
        match self {
            Step::Run(c) => c.get(2).map(String::as_str),
            _ => None,
        }
    }

    /// Whether it puts systemd-boot's program onto the EFI partition, or looks whether it is there.
    fn is_of_the_program(&self) -> bool {
        matches!(self, Step::Copy(..) | Step::Same(..)) || self.program() == Some("bootctl")
    }
}

/// What systemd-boot's repair of the system mounted at ROOT does, read from it before anything runs (`steps`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SdBoot {
    /// where the system mounts its EFI partition: /boot, or /efi beside a boot partition at /boot
    pub esp: String,
    /// what else the EFI partition holds (another system's folders under EFI): systemd-boot's program is then copied, not
    /// installed with bootctl
    pub others: Vec<String>,
    /// the system has systemd-boot's signed copy, or keys to sign it with (`Step::Program`)
    pub signed: bool,
    /// loader/entries.srel is missing on the EFI partition
    pub srel: bool,
    /// loader/loader.conf is missing on the EFI partition, or holds nothing (a damaged FAT file system can leave it so)
    pub conf: bool,
    /// the system has sbctl's keys
    pub keys: bool,
    /// the firmware's boot entry to write: (disk, the EFI partition's number); None when the firmware has one
    pub entry: Option<(String, String)>,
    /// the versions of the kernels whose modules depmod has not listed: an update was cut short before that
    pub unlisted: Vec<String>,
}

impl SdBoot {
    /// What bootctl copies onto the EFI partition: the signed copy when there is one.
    fn source(&self) -> &'static str {
        if self.signed {
            boot::PROGRAM_SIGNED
        } else {
            boot::PROGRAM
        }
    }

    /// The steps, in order.
    pub fn steps(&self) -> Vec<Step> {
        let esp = &self.esp;
        let on_esp = format!("{esp}{}", boot::LOADER);
        let mut s = vec![Step::Program];
        if self.others.is_empty() {
            let (esp_path, boot_path) = (format!("--esp-path={esp}"), format!("--boot-path={}", boot::BOOT));
            let mut a = vec!["bootctl", "install", &esp_path];
            if esp != boot::BOOT {
                a.push(&boot_path);
            }
            a.extend(["--variables=no", "--random-seed=no", "--make-entry-directory=no"]);
            s.push(Step::Run(inside(&a)));
        } else {
            s.push(Step::Copy(self.source().into(), on_esp.clone()));
            if self.srel {
                s.push(Step::Write(format!("{esp}/loader/entries.srel"), "type1\n".into()));
            }
        }
        s.push(Step::Same(on_esp, self.source().into()));
        if let Some((disk, n)) = &self.entry {
            s.push(Step::Run(inside(&["efibootmgr", "-q", "-c", "-d", disk, "-p", n, "-w", "-L", LOADER_ID, "-l", ENTRY_FILE])));
        }
        if self.conf {
            s.push(Step::LoaderConf(format!("{esp}/loader/loader.conf")));
        }
        // First the presets: mkinitcpio builds nothing for a kernel without one, and says nothing. And the lists of the modules: without
        // them it says so, but leaves an image that has none where the menu starts it.
        s.push(keeper("preset"));
        s.extend(self.unlisted.iter().map(|version| Step::Run(inside(&["depmod", version]))));
        s.extend([Step::Kernels, Step::Run(inside(&["mkinitcpio", "-P"]))]);
        if self.keys {
            s.push(Step::Run(inside(&["sbctl", "sign-all"])));
        }
        s.push(keeper("sync"));
        s
    }
}

/// Whether efibootmgr's list (LISTED) has a boot entry that starts systemd-boot from the EFI partition with PARTUUID: the
/// file's path is the same on every EFI partition, so the partition must be named too (without case, as the installer reads
/// it). An unknown PARTUUID matches none.
pub fn entry_listed(listed: &str, partuuid: &str) -> bool {
    let (file, uuid) = (ENTRY_FILE.to_ascii_lowercase(), partuuid.to_ascii_lowercase());
    listed.lines().any(|l| {
        let line = l.to_ascii_lowercase();
        l.strip_prefix("Boot").is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()))
            && line.contains(&file)
            && !uuid.is_empty()
            && line.contains(&uuid)
    })
}

/// A partition's number, as efibootmgr's -p takes it: the digits that end its device's name (the kernel's number for it,
/// GPT's slot).
pub fn part_number(dev: &str) -> Option<String> {
    let n = dev.len() - dev.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    (n > 0).then(|| dev[dev.len() - n..].to_string())
}

// ---- what the session needs of the computer

pub trait Sys {
    /// a program that only reads (lsblk, udevadm settle): its exit code and output; also run in a dry run
    fn read(&mut self, argv: &[String]) -> (i32, String);
    /// a program that may change something, on the console (cryptsetup asks for the password there; the shell): its exit code
    fn run(&mut self, argv: &[String]) -> i32;
    /// one whose work a Ctrl+C may not cut short, and which asks nothing (`sh::run_alone`)
    fn run_alone(&mut self, argv: &[&str]) -> i32;
    /// labyrinth-rollback with these arguments (argv[0] its name), in this process: its exit code
    fn rollback(&mut self, argv: &[String]) -> i32;
    /// The system on DEV that undoing the last rollback would put back (`rollback::set_aside`)
    fn set_aside(&mut self, dev: &str) -> Option<String>;
    /// the person's answer after the prompt, without the blanks around it; None at the end of input or after Ctrl+C
    fn line(&mut self, prompt: &str) -> Option<String>;
    fn say(&mut self, line: &str);
    /// on standard error
    fn warn(&mut self, line: &str);
    fn is_root(&self) -> bool;
    /// this system was started through UEFI
    fn efi(&self) -> bool;
    fn exists(&self, p: &str) -> bool;
    fn is_dir(&self, p: &str) -> bool;
    /// a file, and no device or pipe
    fn is_file(&self, p: &str) -> bool;
    /// where PATH of the system at ROOT is, each link on the way followed as that system follows it (`hibernation::place`)
    fn place(&self, path: &str) -> Option<String>;
    /// a file's text, empty when it cannot be read
    fn read_file(&self, p: &str) -> String;
    /// the fstab of the system at ROOT (`boot::fstab`)
    fn fstab(&self) -> Result<String, String>;
    /// the names in a folder
    fn names(&self, dir: &str) -> Vec<String>;
    fn mkdir(&mut self, p: &str) -> bool;
    fn rmdir(&mut self, p: &str);
    /// Ctrl+C (or SIGTERM, SIGHUP, SIGQUIT) came since the start or the last forget
    fn interrupted(&self) -> bool;
    fn forget_interrupt(&mut self);
    /// how the system mounted at ROOT starts (`boot::Loader::of`)
    fn loader(&self, root: &str) -> Loader;
    /// the kernels installed in the system at ROOT (`boot::kernels`)
    fn kernels(&self, root: &str) -> Vec<Kernel>;
    /// what sbctl's list in the system at ROOT names, and whether that file is there and cut short
    fn signs(&self, root: &str) -> Vec<(String, bool)>;
    /// each signed copy that sbctl has beside its program in the system at ROOT made anew (`sbctl::copy_anew`); which could not be, and why
    fn copies_anew(&mut self, root: &str) -> Vec<String>;
    /// what the system at ROOT misses to start by itself, in words (`update_end::misses`)
    fn misses(&self, root: &str) -> Vec<String>;
    /// whether this computer is known to start unsigned programs now, and its firmware to have keys
    fn secure_boot_is_off(&self) -> bool;
    /// whether the system at ROOT starts on this computer with Secure Boot on (`new_keys::starts_with_secure_boot`)
    fn starts_with_secure_boot(&self, root: &str) -> bool;
    /// whether something has DEVICE to itself (`fat::in_use`)
    fn in_use(&self, device: &str) -> bool;
    /// the file check of DEVICE, which changes nothing (`fat::check`)
    fn check(&self, device: &str, how: &str) -> (i32, String);
    /// the disks, for `boot::anew`
    fn world(&self) -> Rc<dyn World>;
    /// a file copied whole (its folder made when missing)
    fn copy(&mut self, from: &str, to: &str) -> Result<(), String>;
    /// a file's date is now
    fn touch(&mut self, p: &str);
    /// a file written whole with DATA (its folder made when missing)
    fn write(&mut self, path: &str, data: &[u8]) -> Result<(), String>;
    /// two files that are there and the same
    fn same(&self, a: &str, b: &str) -> bool;
    /// loader.conf of the system at ROOT written as the install leaves it (`boot::loader_conf`)
    fn loader_conf(&mut self, root: &str) -> Result<(), String>;
    /// systemd-boot's program in the system at ROOT as bootctl may copy it (`programs::loader`): what was done; Err: it may not
    fn program(&mut self, root: &str) -> Result<Vec<String>, String>;
    /// whether the system on the btrfs DEV is hibernated (`hibernation::look`)
    fn hibernated(&mut self, dev: &str) -> Looked;
    /// its image discarded (`hibernation::discard`)
    fn discard(&mut self, dev: &str) -> Result<String, String>;
}

// ---- the session

/// What to put back, last first.
enum Undo {
    Umount(String),
    Close(String),
    Rmdir(String),
}

/// Err(code): stop with that exit code (after the clean-up).
type Res<T> = Result<T, i32>;

struct Session<'a> {
    sys: &'a mut dyn Sys,
    dry: bool,
    /// started by labyrinth-rescue.service on the rescue console: at the end it waits for Enter, then the service starts it again
    console: bool,
    device: String,
    devs: Vec<Dev>,
    undo: Vec<Undo>,
    /// it could not be checked whether the system is hibernated, and the person said that it is not
    unchecked: bool,
    /// something was done that may have changed what the computer starts
    worked: bool,
    /// nothing is said, asked or changed: each question is answered with no, and all is mounted read-only
    quiet: bool,
    reboot: bool,
}

impl Session<'_> {
    fn say(&mut self, l: &str) {
        if !self.quiet {
            self.sys.say(l);
        }
    }

    fn die<T>(&mut self, msg: &str) -> Res<T> {
        self.sys.warn(&format!("labyrinth-rescue: {msg}"));
        Err(1)
    }

    /// Stop after Ctrl+C (the clean-up follows).
    fn check(&mut self) -> Res<()> {
        if self.sys.interrupted() {
            self.sys.warn("labyrinth-rescue: stopped (Ctrl+C)");
            return Err(130);
        }
        Ok(())
    }

    fn answer(&mut self, prompt: &str) -> Res<String> {
        match self.sys.line(prompt) {
            Some(a) => Ok(a),
            None => {
                self.check()?;
                self.die("no answer (end of input); stopped")
            }
        }
    }

    /// A yes or no question; Enter alone is no.
    fn yes(&mut self, q: &str) -> Res<bool> {
        if self.quiet {
            return Ok(false);
        }
        loop {
            match self.answer(&format!("{q} Type yes or no: "))?.to_ascii_lowercase().as_str() {
                "yes" => return Ok(true),
                "no" | "n" | "" => return Ok(false),
                _ => self.say("Type yes or no."),
            }
        }
    }

    fn show(&mut self, argv: &[String]) {
        self.say(&format!("    {}", shown(argv)));
    }

    /// A command shown as it starts, then run; Ctrl+C during it stops the session.
    fn exec(&mut self, argv: &[String]) -> Res<i32> {
        self.exec_undone(argv, None)
    }

    /// The same for one that UNDO takes back, also when it came to its end in spite of Ctrl+C.
    fn exec_undone(&mut self, argv: &[String], undo: Option<Undo>) -> Res<i32> {
        self.say(&format!("  running: {}", shown(argv)));
        let code = self.sys.run(argv);
        if code == 0 {
            self.undo.extend(undo);
        }
        self.check()?;
        Ok(code)
    }

    fn rollback(&mut self, dev: &str, rest: &[&str]) -> Res<i32> {
        let a = rollback_args(dev, rest);
        self.say(&format!("  running: {}", shown(&a)));
        self.worked |= rest.contains(&"--yes");
        let code = self.sys.rollback(&a);
        self.check()?;
        Ok(code)
    }

    fn dir(&mut self, p: &str) -> Res<()> {
        if !self.sys.is_dir(p) {
            if !self.sys.mkdir(p) {
                return self.die(&format!("couldn't make the folder {p}"));
            }
            self.undo.push(Undo::Rmdir(p.to_string()));
        }
        Ok(())
    }

    /// A mount (its folder last); unmounted again when the step or the session ends.
    fn mount(&mut self, mut argv: Vec<String>) -> Res<bool> {
        // (the last word about it counts)
        if let Some(opts) = argv.iter().position(|a| a == "-o").filter(|_| self.quiet) {
            argv[opts + 1] += ",ro";
        }
        let code = self.exec_undone(&argv, argv.last().cloned().map(Undo::Umount))?;
        if code != 0 {
            self.say(&format!("  that failed (exit code {code})"));
        }
        Ok(code == 0)
    }

    /// What was mounted, opened or made since `mark` put back, last first: on every way out of a step and of the session.
    fn unwind(&mut self, mark: usize) {
        while self.undo.len() > mark {
            match self.undo.pop() {
                Some(Undo::Umount(p)) => {
                    let a = v(&["umount", "-R", &p]);
                    self.say(&format!("  running: {}", shown(&a)));
                    if self.sys.run(&a) != 0 {
                        // something still uses it: detached now, gone once that ends
                        let b = v(&["umount", "-R", "-l", &p]);
                        self.say(&format!("  running: {}", shown(&b)));
                        if self.sys.run(&b) != 0 {
                            self.sys.warn(&format!("labyrinth-rescue: {p} is still mounted"));
                        }
                    }
                }
                Some(Undo::Close(n)) => {
                    let a = v(&["cryptsetup", "close", &n]);
                    self.say(&format!("  running: {}", shown(&a)));
                    if self.sys.run(&a) != 0 {
                        self.sys.warn(&format!("labyrinth-rescue: {n} is still open (cryptsetup close {n})"));
                    } else {
                        self.devs.retain(|d| d.name != format!("/dev/mapper/{n}"));
                    }
                }
                Some(Undo::Rmdir(p)) => self.sys.rmdir(&p),
                None => break,
            }
        }
    }

    fn lsblk(&mut self) -> Vec<Dev> {
        let (_, out) = self.sys.read(&v(&LSBLK));
        devices(&out)
    }

    fn run(&mut self, args: &[String]) -> Res<()> {
        let mut i = 1;
        while i < args.len() {
            match args[i].as_str() {
                "--dry-run" => self.dry = true,
                "--console" => self.console = true,
                "--device" if i + 1 < args.len() && !args[i + 1].is_empty() => {
                    self.device = args[i + 1].clone();
                    i += 1;
                }
                a => match a.strip_prefix("--device=") {
                    Some(d) if !d.is_empty() => self.device = d.to_string(),
                    _ => {
                        self.say(DOC.trim_end());
                        return Err(if a == "-h" || a == "--help" { 0 } else { 2 });
                    }
                },
            }
            i += 1;
        }
        if !self.dry && !self.sys.is_root() {
            return self.die(&format!("{} (--dry-run shows what it would do)", sh::needs_root()));
        }
        self.say("Labyrinth rescue: repairs an installed Labyrinth OS that no longer starts.");
        if !self.dry {
            self.say("You see each step before it runs and answer yes or no. Nothing is changed unless you say yes.");
            self.say("Press Ctrl+C to stop at any time. Everything that the rescue mounted and opened is then unmounted and closed.");
        }
        self.devs = self.lsblk();
        let t = self.choose()?;
        if self.dry {
            self.plan(&t);
            return Ok(());
        }
        let dev = self.unlock(&t)?;
        self.awake(&dev)?;
        self.unfinished(&t, &dev)?;
        self.say(&format!("Looking at {dev} (read-only): Labyrinth's layout and its restore points."));
        let snapshots = self.rollback(&dev, &["list"])? == 0;
        if !snapshots {
            self.say("labyrinth-rollback couldn't read the restore points there (see above), so this session doesn't offer a rollback.");
        }
        if self.yes("Repair the boot loader and its menu? They're written again the way the installer wrote them, on this disk only.")? {
            let mark = self.undo.len();
            let r = self.repair(&t, &dev);
            self.unwind(mark);
            r?;
        }
        // (it needs no snapshot, so it is there when the list could not be read, too)
        self.take_back(&dev)?;
        if snapshots && self.yes("Roll the system back to one of the restore points?")? {
            self.roll_back(&dev)?;
        }
        if self.yes("Open a shell inside the installed system?")? {
            let mark = self.undo.len();
            let r = self.shell(&t, &dev);
            self.unwind(mark);
            r?;
        }
        if self.worked && self.sys.secure_boot_is_off() && self.look_again(&t, &dev)? {
            self.say(
                "What this system starts with is signed, and the firmware has its keys: you can turn Secure Boot on again. After you take \
                 the",
            );
            self.say("stick out, turn on Secure Boot in the firmware's settings (the stick itself only starts while it's off).");
        }
        self.reboot = self.yes("Restart your computer now? Take the USB stick out when the screen goes dark.")?;
        Ok(())
    }

    /// Whether the system starts with Secure Boot on, as it is now: mounted once more, read-only and without a word, and unmounted again.
    /// What cannot be told is no.
    fn look_again(&mut self, t: &Target, dev: &str) -> Res<bool> {
        let mark = self.undo.len();
        self.quiet = true;
        let signed = self.is_signed(t, dev);
        self.unwind(mark);
        self.quiet = false;
        signed
    }

    fn is_signed(&mut self, t: &Target, dev: &str) -> Res<bool> {
        if !self.mount_root(dev)? || self.sys.loader(ROOT) != Loader::SystemdBoot {
            return Ok(false);
        }
        let Ok(text) = self.sys.fstab() else { return Ok(false) };
        if !self.mount_its_own(t, &text)?.is_empty() || self.sys.read_file(&format!("{ROOT}{}/db/db.key", sbctl::KEYS)).is_empty() {
            return Ok(false);
        }
        // (the images are large, and each is read)
        self.sys.say("Checking whether everything the system starts with is signed for Secure Boot (read-only).");
        let mut boot: Vec<Entry> = fstab(&text).into_iter().filter(|e| [boot::BOOT, "/efi"].contains(&e.dir.as_str())).collect();
        boot.sort_by_key(|e| depth(&e.dir));
        let mut there = boot.iter().any(|e| e.dir == boot::BOOT);
        for e in &boot {
            there = there && self.place(t, e, false)?;
        }
        Ok(there && self.sys.misses(ROOT).is_empty() && self.sys.starts_with_secure_boot(ROOT))
    }

    fn choose(&mut self) -> Res<Target> {
        if !self.device.is_empty() {
            let name = self.device.clone();
            return match given(&self.devs, &name) {
                Ok(t) => {
                    self.say(&format!("The installed system: {}", t.shown()));
                    Ok(t)
                }
                Err(e) => self.die(&e),
            };
        }
        let mut c = candidates(&self.devs);
        if c.len() == 1 {
            let t = c.remove(0);
            self.say(&format!("Found the installed system: {}", t.shown()));
            return Ok(t);
        }
        if c.is_empty() || self.dry {
            let list = if c.is_empty() { "none".to_string() } else { c.iter().map(|t| t.part.as_str()).collect::<Vec<_>>().join(" ") };
            return self.die(&format!(
                "found {} partitions that might have the installed system, btrfs or encrypted ({list}); name the right one with --device",
                c.len()
            ));
        }
        self.say("Found more than one partition that might have the installed system:");
        for (k, t) in c.iter().enumerate() {
            self.sys.say(&format!("  {}. {}", k + 1, t.shown()));
        }
        // (its label may be its owner's, and LUKS1 has none: `beside` does not know it then)
        if c.iter().any(|t| t.luks) {
            self.say("An encrypted one might also be a /home, /var, /srv, or /opt that was kept when the system was installed.");
        }
        loop {
            let a = self.answer("Which one? Type its number (or just press Enter to stop): ")?;
            if a.is_empty() {
                return self.die("stopped; nothing was changed");
            }
            match a.parse::<usize>() {
                Ok(n) if (1..=c.len()).contains(&n) => return Ok(c.remove(n - 1)),
                _ => self.say(&format!("Type a number from 1 to {}.", c.len())),
            }
        }
    }

    /// The btrfs device: the encrypted partition opened first (cryptsetup asks for the password on the console).
    fn unlock(&mut self, t: &Target) -> Res<String> {
        if !t.luks {
            return Ok(t.part.clone());
        }
        if let Some(o) = &t.open {
            self.say(&format!("{} is already open as {o}: the rescue uses it and leaves it open.", t.part));
            return Ok(o.clone());
        }
        let cmd = open_cmd(&t.part);
        self.say(&format!("{} is encrypted. Opening it asks for the disk password, the one you type at each start:", t.part));
        self.show(&cmd);
        if !self.yes("Open it?")? {
            return self.die("the rescue can't continue without opening it; stopped, nothing was changed");
        }
        while self.exec_undone(&cmd, Some(Undo::Close(MAPPER.to_string())))? != 0 {
            if !self.yes("Couldn't open it. Try again?")? {
                return self.die("stopped; nothing was changed");
            }
        }
        // the opened partition's file system as the kernel sees it (the system's /etc/fstab names it by its UUID)
        self.sys.read(&v(&["udevadm", "settle"]));
        self.devs = self.lsblk();
        Ok(format!("/dev/mapper/{MAPPER}"))
    }

    /// Before any step: the session goes on only when the system on DEV is not hibernated, once its image is discarded on
    /// purpose, or, when that cannot be checked, once the person says that it was shut down.
    fn awake(&mut self, dev: &str) -> Res<()> {
        self.say(&format!("Checking the swap on {dev} for the image of a hibernated system (read-only)."));
        let mut stopped = "stopped; nothing was changed";
        loop {
            let Looked { found, in_use } = self.sys.hibernated(dev);
            self.check()?;
            match found {
                Found::Nothing => return Ok(()),
                Found::Image(area, _) => {
                    self.say(&format!("Stopped: {}.", hibernation::refusal(dev, &area, in_use)));
                    if !self.yes("Discard the image now? Everything that wasn't saved is lost, and you can't undo this.")? {
                        return self.die(stopped);
                    }
                    match self.sys.discard(dev) {
                        Ok(area) => self.say(&format!("The image in {area} was discarded. At the next start, your computer won't try to resume the hibernated system.")),
                        Err(e) => return self.die(&format!("couldn't discard the image: {e}")),
                    }
                    stopped = "stopped; the image was discarded, and nothing else was changed";
                }
                Found::Unknown(why) => {
                    self.say(&format!("{}.", hibernation::unknown(dev, &why)));
                    if !self.yes("Do you know that it was shut down and not hibernated, and want to continue?")? {
                        return self.die(stopped);
                    }
                    self.unchecked = true;
                    return Ok(());
                }
            }
        }
    }

    /// The installed system (@) mounted at ROOT.
    fn mount_root(&mut self, dev: &str) -> Res<bool> {
        self.dir(BASE)?;
        self.dir(ROOT)?;
        let ok = self.mount(root_mount(dev))?;
        if !ok {
            self.say("Couldn't mount the system (the @ subvolume): it doesn't have Labyrinth's layout, or its file system is damaged.");
        }
        Ok(ok)
    }

    /// All that SPEC names of the devices that lsblk listed, each once; another link of udev's (/dev/disk/by-id, a volume of LVM's) leads to
    /// one of them.
    fn named(&mut self, spec: &str) -> Vec<Dev> {
        let mut all: Vec<Dev> = vec![];
        for d in named(&self.devs, spec) {
            if !all.iter().any(|a| a.name == d.name) {
                all.push(d.clone());
            }
        }
        let link = hibernation::udev_link(spec).filter(|link| all.is_empty() && self.sys.exists(link));
        if let Some(link) = link {
            let (_, name) = self.sys.read(&v(&["lsblk", "-dnrpo", "NAME", &link]));
            all.extend(self.devs.iter().find(|d| d.name == name.trim()).cloned());
        }
        all
    }

    /// The other partitions that have the UUID of the system's own on T, or of the btrfs in it: its copies, or what it is a copy of. (The
    /// disks of one btrfs are none.)
    fn copies(&mut self, t: &Target) -> Vec<Dev> {
        let own: Vec<Dev> = self.devs.iter().filter(|d| [&t.part, &t.dev()].contains(&&d.name)).cloned().collect();
        let mut copies = vec![];
        for o in own.iter().filter(|o| !o.uuid.is_empty()) {
            let same = self.named(&format!("UUID={}", o.uuid));
            if same.len() > 1 && !self.one_btrfs(&same) {
                copies.extend(same.into_iter().filter(|d| d.name != o.name));
            }
        }
        copies
    }

    /// What SPEC names of the system on T, to be mounted on DIR; None, said: the rescue leaves it alone, or it is not there. On another disk
    /// than the system's all is left alone but what the system keeps of itself (`its_own`), and that too when the name does not make it
    /// certain, a second disk has it, or the system has a copy: nobody knows then whose it is, and the other one may be hibernated.
    fn pick(&mut self, t: &Target, dir: &str, spec: &str) -> Option<Dev> {
        if its_own(dir) && counted(spec) {
            self.say(&format!(
                "For {dir} the system uses {spec}, a name that another partition might have now: the rescue leaves it alone"
            ));
            return None;
        }
        let all = self.named(spec);
        // the system's own file system, also with a copy of its disk there
        if let Some(own) = all.iter().find(|d| d.name == t.part || d.parent == t.part) {
            return Some(own.clone());
        }
        let Some(first) = own(&all, t) else {
            let closed = |d: &Dev| d.fstype == "crypto_LUKS" && !self.devs.iter().any(|on| on.parent == d.name);
            let or = if self.devs.iter().any(closed) { ", or it's in an encrypted partition that isn't open" } else { "" };
            self.say(&format!("{dir} ({spec}) isn't on your computer{or}: not mounted"));
            return None;
        };
        let elsewhere = first.disk != t.disk;
        let why = if elsewhere && !(its_own(dir) && certain(spec)) {
            format!("{dir} ({}) is on another disk, {}", first.name, first.disk)
        } else if its_own(dir) && all.len() > 1 && !self.one_btrfs(&all) {
            let names: Vec<&str> = all.iter().map(|d| d.name.as_str()).collect();
            format!("{dir} might be on any of {}, which have the same name", in_words(&names))
        } else if let Some(copy) = elsewhere.then(|| self.copies(t)).and_then(|copies| copies.into_iter().next()) {
            format!(
                "{dir} ({}) is on another disk, {}, and might belong to {} instead, which is a copy of this system or the one it was \
                 copied from",
                first.name, first.disk, copy.name
            )
        } else {
            return Some(first);
        };
        self.say(&format!("{why}: the rescue leaves it alone"));
        None
    }

    /// ALL are the disks of one btrfs, and not a disk and its copy.
    fn one_btrfs(&mut self, all: &[Dev]) -> bool {
        all.iter().all(|d| d.fstype == "btrfs") && {
            let (_, out) = self.sys.read(&v(&["btrfs", "filesystem", "show", &all[0].uuid]));
            out.contains(&format!("Total devices {} ", all.len()))
        }
    }

    /// The device to mount on DIR of what LINE of the system's crypttab opens: open already, or opened here with the system's key file or
    /// a password, and closed again at the end. None: it is not open (said).
    fn open(&mut self, t: &Target, dir: &str, line: &crypttab::Line) -> Res<Option<String>> {
        let Some(part) = self.pick(t, dir, &line.device) else { return Ok(None) };
        let mut open = &part.name;
        while let Some(d) = self.devs.iter().find(|d| d.parent == *open && d.kind == "crypt") {
            open = &d.name;
        }
        if *open != part.name {
            return Ok(Some(open.clone()));
        }
        let (part, opened) = (part.name, format!("/dev/mapper/{}", line.name));
        if resolve(&self.devs, &opened).is_some() {
            self.say(&format!("{dir} ({part}) can't be opened as {}: another disk is already open under this name", line.name));
            return Ok(None);
        }
        let close = || Some(Undo::Close(line.name.clone()));
        let mut done = false;
        let key = line.key_file().and_then(|key| self.sys.place(&key)).filter(|key| self.sys.is_file(key));
        if let Some(key) = key {
            self.say(&format!("{dir} is encrypted. The system has a key for it:"));
            let mut open = v(&["cryptsetup", "open", "--key-file", &key]);
            open.extend(line.key_part());
            open.extend(v(&[&part, &line.name]));
            done = self.exec_undone(&open, close())? == 0;
            if !done {
                self.say(&format!("  that key didn't open {part}"));
            }
        } else {
            self.say(&format!("{dir} ({part}) is encrypted, and the system has no key file for it."));
        }
        if !done {
            let password = v(&["cryptsetup", "open", &part, &line.name]);
            if !self.yes("Open it with its password?")? || self.exec_undone(&password, close())? != 0 {
                self.say(&format!("{dir} ({part}) isn't open: not mounted"));
                return Ok(None);
            }
        }
        self.sys.read(&v(&["udevadm", "settle"]));
        self.devs = self.lsblk();
        Ok(Some(opened))
    }

    /// What E names, which is on DEVICE, mounted on its folder in the system.
    fn mount_inside(&mut self, e: &Entry, device: &str) -> Res<bool> {
        let Some(dir) = self.sys.place(&e.dir) else {
            self.say(&format!("The system has no folder {}: not mounted", e.dir));
            return Ok(false);
        };
        self.mount(mount_args(e, device, &dir))
    }

    /// What the system keeps of itself on partitions of their own (`its_own`), mounted inside it, also one marked noauto. The folders of
    /// those that could not be.
    /// (FSTAB: the text of the system's.)
    fn mount_its_own(&mut self, t: &Target, fstab: &str) -> Res<Vec<String>> {
        let mut all = entries(fstab);
        all.retain(|e| its_own(&e.dir));
        all.sort_by_key(|e| depth(&e.dir));
        let mut missing = vec![];
        for e in all {
            if !self.place(t, &e, false)? {
                missing.push(e.dir);
            }
        }
        Ok(missing)
    }

    /// One of the system's file systems from its /etc/fstab, mounted inside it unless the rescue leaves it alone (`pick`). REPAIR: a boot
    /// partition whose damage the file check cannot repair is made anew, after a yes, and without it is not mounted. So is one whose first
    /// sector is damaged, unless that is put back (rescue/second.rs).
    fn place(&mut self, t: &Target, e: &Entry, repair: bool) -> Res<bool> {
        // a subvolume of the system's own file system, whatever its names for that are
        // (E is from this fstab, so it could be read)
        let root = fstab(&self.sys.fstab().unwrap_or_default()).into_iter().find(|e| e.dir == "/");
        if root.is_some_and(|root| root.spec == e.spec) {
            let own = self.devs.iter().find(|d| d.parent == t.part && d.kind == "crypt").map_or(t.part.clone(), |d| d.name.clone());
            return self.mount_inside(e, &own);
        }
        let crypttab = Table::of(&self.sys.read_file(&format!("{ROOT}/etc/crypttab")));
        if let Some(line) = crypttab.get(&e.spec) {
            return match self.open(t, &e.dir, line)? {
                Some(device) => self.mount_inside(e, &device),
                None => Ok(false),
            };
        }
        // the system may not have started since the power went, and only a start makes the file check (a person's own FAT partition is
        // left as it is: nobody asked for a repair of that)
        let boot = boot::STARTS_FROM.contains(&e.dir.as_str());
        let there = !self.named(&e.spec).is_empty();
        let found = if boot && !there { None } else { self.pick(t, &e.dir, &e.spec) };
        if there && found.is_none() {
            return Ok(false);
        }
        let mut d = match found {
            Some(d) if !boot || !d.fstype.is_empty() => d,
            found if boot => match self.first_sector(t, e, found, repair)? {
                Some(d) => d,
                None => return Ok(false),
            },
            _ => return Ok(false),
        };
        if boot && d.fstype == "vfat" && self.sys.in_use(&d.name) {
            if repair && self.damage(&d.name).is_some() {
                self.say(&format!(
                    "{} ({}) is damaged and in use by the system that's running. For this repair, start your computer from the",
                    e.dir, d.name
                ));
                self.say("Labyrinth USB stick.");
                return Ok(false);
            }
        } else if boot && d.fstype == "vfat" && self.quiet {
            let (code, said) = self.sys.check(&d.name, "-n");
            if fat::judge(&d.name, code, &said).is_err() {
                return Ok(false);
            }
        } else if boot && d.fstype == "vfat" {
            let sys = RefCell::new(&mut *self.sys);
            let says = |argv: &[&str]| sys.borrow_mut().say(&format!("  running: {}", argv.join(" ")));
            let mut look = || {
                says(&["fsck.fat", "-n", &d.name]);
                sys.borrow().check(&d.name, "-n").0
            };
            let code = fat::repair(&d.name, &mut look, &mut |argv| {
                says(argv);
                sys.borrow_mut().run_alone(argv)
            });
            self.check()?;
            let damage = match code {
                0 => None,
                fat::NO_END => Some(anew::Damage::no_end(&d.name)),
                _ => self.damage(&d.name),
            };
            if let Some(damage) = damage {
                if repair {
                    match self.make_anew(t, e, &d, &damage)? {
                        Some(new) => d = new,
                        None => return Ok(false),
                    }
                } else {
                    self.say(&format!(
                        "  {} has damage that the file check can't repair ({}), but the boot loader's repair can",
                        e.dir, damage.why
                    ));
                }
            }
        }
        self.mount_inside(e, &d.name)
    }

    /// The boot loader written again as the installer wrote it, after a yes: the system mounted with its boot partitions
    /// (`boot_partitions`), then systemd-boot or GRUB, as the system starts (`Sys::loader`).
    fn repair(&mut self, t: &Target, dev: &str) -> Res<()> {
        if !self.sys.efi() {
            self.say(
                "Your computer didn't start the USB stick through UEFI. Labyrinth's boot loader only starts through UEFI, so the \
                      rescue",
            );
            self.say(
                "can't repair it from here. Start the stick through UEFI (in the firmware's boot menu, choose its entry with UEFI in \
                      the name).",
            );
            return Ok(());
        }
        if !self.mount_root(dev)? {
            return Ok(());
        }
        let loader = self.sys.loader(ROOT);
        let fstab = match self.sys.fstab() {
            Ok(fstab) => fstab,
            Err(why) => {
                self.say(&format!(
                    "The boot loader wasn't repaired: the system's {why}, and only that file says which partitions are its \
                                   own."
                ));
                self.say("The system doesn't start without it either. Repair that file in the shell step, then start the rescue again.");
                return Ok(());
            }
        };
        let missing = self.mount_its_own(t, &fstab)?;
        // (GRUB's start-up images are in /boot: it can be written without them)
        if !missing.is_empty() && loader == Loader::SystemdBoot {
            self.say(&format!(
                "The boot loader wasn't repaired, because part of the system isn't mounted ({}).",
                in_words(&strs(&missing))
            ));
            return Ok(());
        }
        let Some(esp) = self.boot_partitions(t, loader, &fstab)? else {
            return Ok(());
        };
        match loader {
            Loader::Grub => self.grub(&missing),
            Loader::SystemdBoot => self.systemd_boot(t, &esp),
        }
    }

    /// The system's boot partitions mounted inside it, as its /etc/fstab names them: /boot, and the EFI partition (at
    /// /boot/efi on GRUB; on systemd-boot at /efi beside a boot partition at /boot, else at /boot itself, `boot::esp_in`).
    /// When the fstab names no EFI partition there, this disk's goes there. The EFI partition's line; None when they could
    /// not all be mounted (said).
    /// (TEXT: that fstab.)
    fn boot_partitions(&mut self, t: &Target, loader: Loader, text: &str) -> Res<Option<Entry>> {
        let (name, esp) = match loader {
            Loader::Grub => ("GRUB", "/boot/efi"),
            Loader::SystemdBoot => ("systemd-boot", boot::esp_in(text)),
        };
        let mut boot: Vec<Entry> = fstab(text).into_iter().filter(|e| matches!(e.dir.as_str(), "/boot" | "/boot/efi" | "/efi")).collect();
        if !boot.iter().any(|e| e.dir == esp) {
            match esp_on(&self.devs, &t.disk) {
                Some(p) => {
                    self.say(&format!("The system's /etc/fstab doesn't name an EFI partition; this disk's is {p}."));
                    boot.push(Entry { spec: p, dir: esp.into(), fstype: "vfat".into(), opts: "umask=0077".into() });
                }
                None => {
                    self.say(&format!("Neither the system's /etc/fstab nor this disk has an EFI partition, so {name} wasn't repaired:"));
                    self.say("Labyrinth only starts through UEFI.");
                    return Ok(None);
                }
            }
        }
        if !boot.iter().any(|e| e.dir == boot::BOOT) && loader == Loader::SystemdBoot {
            self.say("The system's /etc/fstab names its EFI partition at /efi but no boot partition at /boot, which holds the");
            self.say("startup images, so systemd-boot wasn't repaired.");
            return Ok(None);
        }
        boot.sort_by_key(|e| depth(&e.dir));
        for e in &boot {
            if !self.place(t, e, true)? {
                self.say(&format!("{name} wasn't repaired."));
                return Ok(None);
            }
        }
        Ok(boot.into_iter().find(|e| e.dir == esp))
    }

    /// The names of the EFI partition's folders (under EFI, at ESP in the system) other than these, without case.
    fn others(&self, esp: &str, ours: &[&str]) -> Vec<String> {
        boot::others(self.sys.names(&format!("{ROOT}{esp}/EFI")), ours)
    }

    /// GRUB written again, on a system installed with it (before systemd-boot): `grub_commands`, the fallback copy only when
    /// the EFI partition holds no other system. Nothing is signed; a system with sbctl's keys (Secure Boot set up by hand,
    /// in sbctl's folder now or its older one) is told so.
    /// (MISSING: the partitions of the system's own below /var that are not mounted. What the folder there holds is not the system's.)
    fn grub(&mut self, missing: &[String]) -> Res<()> {
        let hidden = |folder: &str| missing.iter().any(|m| Path::new(folder).starts_with(m) || Path::new(m).starts_with(folder));
        let others = self.others("/boot/efi", &["BOOT", LOADER_ID]);
        let cmds = grub_commands(others.is_empty());
        self.say(
            "The system starts through GRUB. These commands write GRUB to the EFI partition and its menu to the system's \
             /boot/grub/grub.cfg:",
        );
        // (sbctl's older folder is on /)
        if [sbctl::KEYS, "/usr/share/secureboot/keys"].iter().any(|k| !hidden(k) && self.sys.is_dir(&format!("{ROOT}{k}"))) {
            self.say(
                "The system has sbctl's Secure Boot keys, but this repair signs nothing: GRUB is written for a start with Secure \
                      Boot off. Leave Secure Boot off, or sign GRUB's files in the shell step before you turn it on (`sbctl sign-all`, \
                      after any grub-install options that your setup used). If sbctl crashes, a signed copy beside a program is damaged: \
                      delete it (for fwupd, /usr/lib/fwupd/efi/fwupdx64.efi.signed) and run that again.",
            );
        } else if hidden(sbctl::KEYS) {
            self.say(&format!(
                "Can't tell whether the system has Secure Boot keys, because part of it isn't mounted ({}).",
                in_words(&strs(missing))
            ));
            self.say("GRUB is written unsigned. If your computer doesn't start afterwards, turn off Secure Boot in the firmware.");
        }
        for c in &cmds {
            self.show(c);
        }
        if !others.is_empty() {
            self.say(&format!(
                "The firmware's fallback copy (EFI/BOOT) stays as it is, because the EFI partition also contains {}.",
                others.join(", ")
            ));
        }
        if !self.yes("Run them?")? {
            return Ok(());
        }
        for c in &cmds {
            let code = self.exec(c)?;
            if code == 0 {
                continue;
            }
            if c.iter().any(|a| a == "--removable") {
                self.say(&format!("  the fallback copy failed (exit code {code}), but GRUB's own is in place; continuing"));
                continue;
            }
            self.say(&format!(
                "  that failed (exit code {code}), so the steps after it weren't run; you can look into it in the shell step"
            ));
            return Ok(());
        }
        // (which kernels are installed is in pacman's database)
        let hidden = hidden("/var/lib/pacman");
        let misses = if hidden { vec![] } else { self.sys.misses(ROOT) };
        self.ended(&misses, "GRUB is repaired: its boot loader is on the EFI partition and its menu is written again.", WRITTEN);
        if hidden {
            self.say(&format!(
                "Can't check whether each kernel has everything it needs to start, because part of the system isn't mounted ({}).",
                in_words(&strs(missing))
            ));
        }
        Ok(())
    }

    /// The end of a repair whose steps have all run: DONE, unless the system MISSES something all the same; then LOADER says how it is with
    /// the boot loader. mkinitcpio makes nothing for a kernel that is only half there, and ends as if all were well.
    fn ended(&mut self, misses: &[String], done: &str, loader: &str) {
        if misses.is_empty() {
            return self.say(done);
        }
        self.say(&format!("{loader}, but the system is still missing something that it needs to start:"));
        for miss in misses {
            self.say(&format!("    {miss}"));
        }
        self.say(&cut_short(crate::rollback::packages_outside(ROOT)));
    }

    /// The firmware's boot entry systemd-boot's repair writes for the EFI partition (ESP, its line in the system's fstab):
    /// (disk, partition number). Err why none is written: the firmware already has one that starts systemd-boot from it
    /// (efibootmgr's list, `entry_listed`), or the partition's number is not in its device's name.
    fn firmware_entry(&mut self, t: &Target, esp: &Entry) -> Result<(String, String), String> {
        let d = own(&self.named(&esp.spec), t)
            .ok_or(format!("The firmware's boot entry won't be written: {} isn't a device that lsblk lists", esp.spec))?;
        let (_, listed) = self.sys.read(&v(&["efibootmgr"]));
        if entry_listed(&listed, &d.partuuid) {
            return Err(format!("The firmware already has a boot entry that starts systemd-boot from {}, so it stays as it is", d.name));
        }
        let n = part_number(&d.name)
            .ok_or(format!("The firmware's boot entry won't be written: {} has no partition number in its name", d.name))?;
        Ok((d.disk, n))
    }

    /// systemd-boot written again on a system that has /etc/kernel/cmdline, its EFI partition (ESP, its line in the system's
    /// fstab) and boot partition mounted: `SdBoot::steps`, read from the system first and shown, then run after a yes.
    fn systemd_boot(&mut self, t: &Target, esp: &Entry) -> Res<()> {
        let e = esp.dir.clone();
        let entry = self.firmware_entry(t, esp);
        let at = |p: &str| format!("{ROOT}{p}");
        // (one without content is none: `keys::there`)
        let keys = !self.sys.read_file(&at(&format!("{}/db/db.key", sbctl::KEYS))).is_empty();
        let r = SdBoot {
            esp: e.clone(),
            others: self.others(&e, &boot::FOLDERS),
            signed: keys || self.sys.exists(&at(boot::PROGRAM_SIGNED)),
            srel: !self.sys.exists(&at(&format!("{e}/loader/entries.srel"))),
            conf: self
                .sys
                .read_file(&at(&format!("{e}/loader/loader.conf")))
                .split('\n')
                .all(|l| l.trim_matches(|c: char| c.is_whitespace() || c == '\0').is_empty()),
            keys,
            entry: entry.clone().ok(),
            unlisted: self.sys.kernels(ROOT).into_iter().filter(|k| !k.listed).map(|k| k.version).collect(),
        };
        let steps = r.steps();
        self.say(&format!(
            "The system starts through systemd-boot. These steps put systemd-boot on its EFI partition ({e}), build its startup images \
             again, and list them in the boot menu, inside the system:"
        ));
        for s in &steps {
            self.say(&format!("    {}", s.shown()));
        }
        if !r.others.is_empty() {
            self.say(&format!(
                "systemd-boot's program is copied, not installed with bootctl, because the EFI partition also contains {}. bootctl would \
                 also replace the firmware's fallback copy (EFI/BOOT), which might belong to another system.",
                r.others.join(", ")
            ));
        }
        if r.keys {
            self.say(
                "The system has Secure Boot keys (/var/lib/sbctl/keys), so what your computer starts is signed with them, inside the \
                 system.",
            );
        }
        if let Err(why) = entry {
            self.say(&format!("{why}."));
        }
        if !self.yes("Run them?")? {
            return Ok(());
        }
        self.worked = true;
        let (mut unsigned, mut older, mut no_entry) = (false, false, false);
        // (why the program on the EFI partition was left as it is, and why mkinitcpio failed)
        let (mut left, mut failed) = (None, None);
        for s in &steps {
            if left.is_some() && s.is_of_the_program() {
                continue;
            }
            let Err(why) = self.step(s)? else { continue };
            match s.program() {
                _ if *s == Step::Program => {
                    self.say(&format!("  systemd-boot on the EFI partition stays as it is ({why}); continuing"));
                    left = Some(why);
                }
                Some("sbctl") => {
                    self.say(&format!("  sbctl couldn't sign every file in its list ({why}); continuing"));
                    unsigned = true;
                }
                // (what a kernel misses without one is said at the end)
                Some(_) if *s == keeper("preset") => {
                    self.say(&format!(
                        "  couldn't make sure that every kernel has its preset ({why}); continuing with the ones that are \
                                       there"
                    ));
                }
                Some("mkinitcpio") => {
                    let since = if r.keys { ", because what the system starts with has to be signed" } else { "" };
                    self.say(&format!("  mkinitcpio ended with an error ({why}); continuing{since}"));
                    failed = Some(why);
                }
                Some(_) if *s == keeper("sync") => {
                    self.say(&format!("  couldn't make all of the boot menu's entries for restore points ({why}); continuing"));
                    older = true;
                }
                Some("efibootmgr") => {
                    self.say(&format!("  couldn't write the firmware's boot entry ({why}); continuing"));
                    no_entry = true;
                }
                _ => {
                    self.say(&format!("  that failed ({why}), so the steps after it weren't run; you can look into it in the shell step"));
                    return Ok(());
                }
            }
        }
        let mut menu = self.sys.kernels(ROOT);
        menu.retain(|k| k.uki.as_ref().is_some_and(|uki| self.sys.exists(&at(uki))));
        let mut misses = self.sys.misses(ROOT);
        if menu.is_empty() && misses.is_empty() {
            misses.push("the boot menu has no startup image of an installed kernel".into());
        }
        let images = format!("the startup images of {}", in_words(&menu.iter().map(|k| k.base.as_str()).collect::<Vec<_>>()));
        let done = if left.is_some() || failed.is_some() {
            let program = if left.is_some() { ONE_FROM_BEFORE } else { "systemd-boot is on the EFI partition" };
            let mut done = format!("{program}, and {images} are {}in its menu.", if failed.is_none() { "built again and " } else { "" });
            if let Some(why) = &failed {
                done += &format!(
                    " But mkinitcpio ended with an error ({why}): see its messages above. An image might still be the one from before."
                );
            }
            if left.as_ref().is_some_and(|why: &String| why.contains(" is damaged")) {
                done += " If your computer doesn't start with this systemd-boot, install it again in the shell step (`pacman -S systemd`), and \
                         repair the boot loader once more.";
            }
            done
        } else if unsigned {
            format!(
                "systemd-boot is on the EFI partition, and {images} are built again, but sbctl didn't sign every file in its list. \
                     With Secure Boot on, files that aren't signed don't start. You can run `sbctl verify` in the shell step."
            )
        } else if menu.iter().any(|k| k.cut) {
            format!("systemd-boot is on the EFI partition, and {images} are in its menu, but not all of them start:")
        } else {
            format!("systemd-boot is repaired: its program is on the EFI partition, and {images} are built again and in its menu.")
        };
        self.ended(&misses, &done, if left.is_some() { ONE_FROM_BEFORE } else { WRITTEN });
        for file in menu.iter().filter(|k| k.cut).filter_map(|k| k.uki.as_ref()) {
            self.say(&format!(
                "{file} is incomplete: it doesn't start, and it must not be signed. To make it again, run `mkinitcpio -P` \
                               in the shell step."
            ));
        }
        for file in menu.iter().filter(|k| r.keys && k.unsigned && !k.cut).filter_map(|k| k.uki.as_ref()) {
            self.say(&format!(
                "{file} isn't signed, and nothing here signs it. With Secure Boot on, it doesn't start. To sign it, run \
                               `sbctl sign {file}` in the shell step."
            ));
        }
        if older {
            self.say(
                "The restore points in the boot menu are updated when the next restore point is made, or when you run \
                 `labyrinth-boot-keeper sync` in the shell step.",
            );
        }
        if no_entry {
            self.say(
                "The firmware has no boot entry for systemd-boot on this EFI partition. You can run the efibootmgr line shown above \
                      again in the shell step.",
            );
        }
        Ok(())
    }

    /// One of systemd-boot's steps in the system mounted at ROOT, shown as it starts (a program by `exec`): Err why it failed.
    fn step(&mut self, s: &Step) -> Res<Result<(), String>> {
        if !matches!(s, Step::Run(_)) {
            self.say(&format!("  doing: {}", s.shown()));
        }
        let at = |p: &str| format!("{ROOT}{p}");
        let done = match s {
            Step::Program => self.sys.program(ROOT).map(|said| said.iter().for_each(|line| self.say(&format!("    {line}")))),
            Step::Run(c) if s.program() == Some("sbctl") => self.sign(c)?,
            Step::Run(c) => match self.exec(c)? {
                0 => Ok(()),
                code => Err(format!("exit code {code}")),
            },
            Step::Copy(from, to) => self.sys.copy(&at(from), &at(to)),
            Step::Write(p, text) => self.sys.write(&at(p), text.as_bytes()),
            Step::Same(p, of) if self.sys.same(&at(p), &at(of)) => Ok(()),
            Step::Same(p, of) => Err(format!("{p} is missing, or isn't a copy of {of}")),
            Step::LoaderConf(_) => self.sys.loader_conf(ROOT),
            Step::Kernels => self.kernels(),
        };
        self.check()?;
        Ok(done)
    }

    /// ALL, sbctl's sign-all: it signs a file that is cut short as well, without a word. While one of its list is, the others are signed
    /// one after the other. So is the whole list when a signed copy beside its program could not be made anew: sbctl may crash on the old one.
    fn sign(&mut self, all: &[String]) -> Res<Result<(), String>> {
        // (first: a signed copy can be in the list by its own name as well, and is whole after this)
        let old = self.sys.copies_anew(ROOT);
        old.iter().for_each(|why| self.say(&format!("  {why}")));
        let (cut, others): (Vec<_>, Vec<_>) = self.sys.signs(ROOT).into_iter().partition(|(_, cut)| *cut);
        let mut code = 0;
        if cut.is_empty() && old.is_empty() {
            code = self.exec(all)?;
        } else {
            for (file, _) in &others {
                code = code.max(self.exec(&inside(&["sbctl", "sign", file]))?);
            }
        }
        let cut = cut.iter().map(|(file, _)| format!("{file} is incomplete and stays as it is"));
        let help = if old.is_empty() { GONE } else { OLD_COPY };
        let why: Vec<String> = cut.chain((code != 0).then(|| format!("exit code {code}{help}"))).collect();
        Ok(if why.is_empty() { Ok(()) } else { Err(why.join(", ")) })
    }

    /// `Step::Kernels` in the system mounted at ROOT.
    fn kernels(&mut self) -> Result<(), String> {
        let kernels = self.sys.kernels(ROOT);
        // On a disk that takes nothing more depmod writes no list and ends as if all were well (kmod 34). mkinitcpio would then put an
        // image without modules in the place of one that may still start.
        if let Some(k) = kernels.iter().find(|k| !k.listed) {
            let folder = format!("/usr/lib/modules/{}", k.version);
            return Err(format!("the modules of {} still aren't listed in {folder}: can that folder be written to?", k.base));
        }
        for k in kernels {
            let (kernel, Some(copy)) = (boot::kernel(&k.version), k.copy) else { continue };
            let (from, to) = (format!("{ROOT}{kernel}"), format!("{ROOT}{copy}"));
            if self.sys.exists(&to) && self.sys.same(&to, &from) {
                // (An image that is older than this copy counts as another kernel's in update_end.rs, and the stick's clock may be behind.)
                self.sys.touch(&to);
            } else {
                self.say(&format!("  doing: {}", Step::Copy(kernel, copy).shown()));
                self.sys.copy(&from, &to)?;
            }
        }
        Ok(())
    }

    /// The last rollback undone, when the system that it set aside is still kept.
    fn take_back(&mut self, dev: &str) -> Res<()> {
        let Some(last) = self.sys.set_aside(dev) else { return Ok(()) };
        if !self.yes(&format!("The system was rolled back. Undo that, so that {last}, the system from before it, starts again?"))? {
            return Ok(());
        }
        // labyrinth-rollback's own plan for it (read-only)
        if self.rollback(dev, &["--dry-run", "undo"])? != 0 {
            self.say("Can't undo the rollback (see above).");
            return Ok(());
        }
        let mut go = vec!["--yes", "undo"];
        if self.unchecked {
            go.push("--swap-unchecked");
        }
        if self.yes("Undo the last rollback as shown?")? && self.rollback(dev, &go)? != 0 {
            self.say("The undo didn't finish (see above).");
        }
        Ok(())
    }

    fn roll_back(&mut self, dev: &str) -> Res<()> {
        self.rollback(dev, &["list"])?;
        loop {
            let n = self.answer("Which restore point? Type its number from the list (or just press Enter for none): ")?;
            if n.is_empty() {
                return Ok(());
            }
            if !sh::digits(&n) {
                self.say("Type a number from the list's first column.");
                continue;
            }
            // labyrinth-rollback's own plan for it (read-only); a snapshot that is not there is asked again
            if self.rollback(dev, &["--dry-run", &n])? != 0 {
                continue;
            }
            let mut go = vec!["--yes", &n];
            if self.unchecked {
                go.push("--swap-unchecked");
            }
            if self.yes(&format!("Roll back to restore point {n} as shown?"))? {
                if self.rollback(dev, &go)? != 0 {
                    self.say("The rollback didn't finish (see above).");
                }
                if self.sys.set_aside(dev).is_some() {
                    self.say("To undo it from this stick, answer no to the restart and start the rescue again. It then offers to undo it.");
                }
            }
            return Ok(());
        }
    }

    fn shell(&mut self, t: &Target, dev: &str) -> Res<()> {
        if !self.mount_root(dev)? {
            return Ok(());
        }
        let fstab = self.sys.fstab();
        let all = entries(fstab.as_deref().unwrap_or_default()).into_iter();
        let mut rest: Vec<Entry> = all.filter(|e| e.dir != "/" && (e.at_start() || its_own(&e.dir))).collect();
        rest.sort_by_key(|e| depth(&e.dir));
        let mut missing = vec![];
        for e in &rest {
            // one that cannot be mounted is said; the shell opens anyway
            if !self.place(t, e, false)? && its_own(&e.dir) {
                missing.push(e.dir.clone());
            }
        }
        if !missing.is_empty() {
            self.say(&format!(
                "Be careful: pacman's database and what is made during an update are in {}, not mounted.",
                in_words(&strs(&missing))
            ));
            self.say("Don't run pacman, mkinitcpio, or sbctl in this shell: they would work as if nothing were installed.");
        }
        if let Err(why) = fstab {
            self.say(&format!("Be careful: the system's {why}, so only its / is mounted here, and no /boot."));
            self.say("Don't run pacman, mkinitcpio, or sbctl in this shell: what they write could go to the wrong place.");
            self.say(&format!("{}.", boot::FSTAB_AGAIN));
        }
        self.say("This is a shell inside the installed system, as its root. Type exit to go back to the rescue.");
        let a = v(&["arch-chroot", ROOT]);
        self.say(&format!("  running: {}", shown(&a)));
        self.worked = true;
        self.sys.run(&a);
        // Ctrl+C in the shell was the shell's
        self.sys.forget_interrupt();
        Ok(())
    }

    /// --dry-run: the commands of every step, none of them run.
    fn plan(&mut self, t: &Target) {
        let dev = t.dev();
        let opened = t.luks && t.open.is_none();
        self.say(
            "Dry run: these are the commands that the rescue would run, each step only after a yes. None of them runs now; nothing \
                  is changed.",
        );
        if opened {
            self.say("Open the encrypted partition (cryptsetup asks for the disk password):");
            self.show(&open_cmd(&t.part));
        }
        self.say("Look for a hibernated system's image in its swap (read-only). If there is one, no step below runs until it's");
        self.say("discarded, which needs its own yes.");
        self.say(
            "Look for the copy of a boot partition whose repair was interrupted (read-only). If there is one, no step below runs until",
        );
        self.say("its files are back, which needs its own yes.");
        self.say("Look at it (read-only): Labyrinth's layout and its restore points:");
        self.show(&rollback_args(&dev, &["list"]));
        self.say("Repair the boot loader:");
        if !self.sys.efi() {
            self.say(
                "    (not from here: your computer didn't start the stick through UEFI, and Labyrinth's boot loader only starts \
                      through UEFI)",
            );
        } else {
            self.show(&root_mount(&dev));
            self.say("    (a separate /var too, even from another disk: without it, systemd-boot isn't repaired)");
            self.say("    (then the system's own files decide: systemd-boot if it has /etc/kernel/cmdline, otherwise GRUB)");
            match esp_on(&self.devs, &t.disk).and_then(|e| self.devs.iter().find(|d| d.name == e).cloned()) {
                None => self.say("    (no EFI partition on this disk, so the boot loader wouldn't be repaired)"),
                Some(e) => {
                    self.show(&v(&["fsck.fat", "-n", &e.name]));
                    self.say("    (it changes nothing and is stopped after a minute; the next one runs only if it finished)");
                    self.show(&v(&["fsck.fat", "-a", &e.name]));
                    self.say("    (both up to three times, as long as they find something; and a separate boot partition too)");
                    self.say(
                        "    (if its first sector is damaged, so that it can't be mounted at all: before that, and after its own yes,",
                    );
                    self.say("    the second copy of that sector, which the file system has, is put in its place)");
                    self.say(
                        "    (if damage is left that it can't repair: after its own yes, the files are copied to the system's own \
                              disk,",
                    );
                    self.say("    mkfs.fat creates a new file system, and the files are put back)");
                    self.say("  On systemd-boot:");
                    self.show(&v(&["mount", &e.name, &format!("{ROOT}/boot")]));
                    self.say("    (the partitions and options the system's /etc/fstab names: the EFI partition at /boot, or a boot partition at /boot and the EFI partition at /efi; on this disk only)");
                    let r = SdBoot {
                        esp: boot::BOOT.into(),
                        conf: true,
                        keys: true,
                        entry: part_number(&e.name).map(|n| (e.disk.clone(), n)),
                        unlisted: v(&["VERSION"]),
                        ..SdBoot::default()
                    };
                    for s in r.steps() {
                        self.say(&format!("    {}", s.shown()));
                        let note = match (&s, s.program()) {
                            (_, Some("bootctl")) => {
                                "only if the EFI partition has no other system on it; otherwise systemd-boot's \
                                                     program is copied there the way bootctl does it, with loader/entries.srel if it's \
                                                     missing"
                            }
                            (Step::Same(..), _) => "or of its signed copy, systemd-bootx64.efi.signed, if the system has one",
                            (Step::LoaderConf(_), _) => "only if it's missing or empty",
                            (_, Some("depmod")) => {
                                "only for a kernel whose modules aren't listed, because an update was interrupted \
                                                    before that"
                            }
                            (_, Some("sbctl")) => "only if the system has sbctl's Secure Boot keys",
                            (_, Some("efibootmgr")) => {
                                "only if the firmware has no boot entry that starts systemd-boot from this EFI \
                                                        partition"
                            }
                            _ => "",
                        };
                        if !note.is_empty() {
                            self.say(&format!("    ({note})"));
                        }
                    }
                    self.show(&v(&["umount", "-R", &format!("{ROOT}/boot")]));
                    self.say("  On GRUB:");
                    self.show(&v(&["mount", &e.name, &format!("{ROOT}/boot/efi")]));
                    self.say("    (the EFI partition and options the system's /etc/fstab names; it must be on this disk)");
                    for c in grub_commands(true) {
                        self.show(&c);
                        if c.iter().any(|a| a == "--removable") {
                            self.say("    (only if the EFI partition has no other system on it)");
                        }
                    }
                    self.show(&v(&["umount", "-R", &format!("{ROOT}/boot/efi")]));
                }
            }
            self.show(&v(&["umount", "-R", ROOT]));
        }
        self.say("Undo the last rollback, if the system from before it is still kept:");
        self.show(&rollback_args(&dev, &["--dry-run", "undo"]));
        self.show(&rollback_args(&dev, &["--yes", "undo"]));
        self.say("Roll back to a restore point (N: the number you type):");
        self.show(&rollback_args(&dev, &["--dry-run", "N"]));
        self.show(&rollback_args(&dev, &["--yes", "N"]));
        self.say("Open a shell inside the installed system:");
        self.show(&root_mount(&dev));
        self.say(
            "    (and the system's other file systems on this disk, as its /etc/fstab names them; a boot partition gets fsck.fat -a first)",
        );
        self.say("    (an encrypted one is opened with the key file that the system's /etc/crypttab names, and closed at the end)");
        self.show(&v(&["arch-chroot", ROOT]));
        self.show(&v(&["umount", "-R", ROOT]));
        self.say("At the end:");
        self.say(
            "    (if something was done and Secure Boot is off: the system is mounted once more, read-only, to check whether Secure Boot \
                  can be turned on again)",
        );
        if opened {
            self.show(&v(&["cryptsetup", "close", MAPPER]));
        }
        self.show(&v(&["systemctl", "reboot"]));
        self.say("    (only after a yes)");
    }
}

/// The session against `sys`: its exit code (0, 1, 2 for a usage error, 130 after Ctrl+C), after the clean-up.
pub fn session(sys: &mut dyn Sys, args: &[String]) -> i32 {
    let mut s = Session {
        sys,
        dry: false,
        console: false,
        device: String::new(),
        devs: vec![],
        undo: vec![],
        unchecked: false,
        worked: false,
        quiet: false,
        reboot: false,
    };
    let code = match s.run(args) {
        Ok(()) => 0,
        Err(c) => c,
    };
    if !s.undo.is_empty() {
        s.say("Closing what the rescue opened:");
    }
    s.unwind(0);
    if code == 0 && s.reboot {
        let a = v(&["systemctl", "reboot"]);
        s.say(&format!("  running: {}", shown(&a)));
        s.sys.run(&a);
        return code;
    }
    if code == 0 && !s.dry {
        s.say("Done. Everything the rescue opened is closed again.");
    }
    if s.console {
        // a Ctrl+C that stopped the session is not an answer to this
        s.sys.forget_interrupt();
        s.sys.line("Press Enter to start the rescue again (Ctrl+Alt+Delete restarts your computer): ");
    }
    code
}

// ---- the real computer

struct Real;

/// loader.conf of the system at ROOT: where it is, and what `boot::loader_conf` has in it.
fn loader_conf(root: &str) -> Result<(String, String), String> {
    let id = boot::os_id(root).map_err(|e| format!("loader.conf: the system's ID can't be read: {e}"))?;
    Ok((format!("{root}{}/loader/loader.conf", boot::esp(root)), boot::loader_conf(&id)))
}

impl Sys for Real {
    fn read(&mut self, argv: &[String]) -> (i32, String) {
        let (code, out) = sh::capture(argv, Io::Inherit);
        (code, String::from_utf8_lossy(&out).into_owned())
    }

    fn run(&mut self, argv: &[String]) -> i32 {
        sh::run_at_terminal(argv)
    }

    fn run_alone(&mut self, argv: &[&str]) -> i32 {
        sh::run_alone(argv, Io::Inherit, Io::Inherit)
    }

    fn rollback(&mut self, argv: &[String]) -> i32 {
        crate::rollback::main(argv)
    }

    fn set_aside(&mut self, dev: &str) -> Option<String> {
        crate::rollback::set_aside(dev)
    }

    fn line(&mut self, prompt: &str) -> Option<String> {
        // (never print!, which ends the program when the terminal is gone: what it mounted and opened would stay)
        let mut out = std::io::stdout();
        let _ = write!(out, "{prompt}").and_then(|()| out.flush());
        let got = sh::answer();
        if got.is_none() {
            self.say("");
        }
        got
    }

    fn say(&mut self, line: &str) {
        let _ = writeln!(std::io::stdout(), "{line}");
    }

    fn warn(&mut self, line: &str) {
        let _ = std::io::stdout().flush();
        let _ = writeln!(std::io::stderr(), "{line}");
    }

    fn is_root(&self) -> bool {
        sh::euid() == 0
    }

    fn efi(&self) -> bool {
        sh::is_dir("/sys/firmware/efi")
    }

    fn exists(&self, p: &str) -> bool {
        sh::exists(p)
    }

    fn is_dir(&self, p: &str) -> bool {
        sh::is_dir(p)
    }

    fn is_file(&self, p: &str) -> bool {
        sh::is_file(p)
    }

    fn place(&self, path: &str) -> Option<String> {
        hibernation::place(ROOT, path).ok()
    }

    fn read_file(&self, p: &str) -> String {
        // (a comment of a person can be in another encoding)
        String::from_utf8_lossy(&fs::read(p).unwrap_or_default()).into_owned()
    }

    fn fstab(&self) -> Result<String, String> {
        boot::fstab(ROOT)
    }

    fn names(&self, dir: &str) -> Vec<String> {
        match fs::read_dir(dir) {
            Ok(rd) => rd.filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned()).collect(),
            Err(_) => vec![],
        }
    }

    fn mkdir(&mut self, p: &str) -> bool {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(p).is_ok()
    }

    fn rmdir(&mut self, p: &str) {
        let _ = fs::remove_dir(p);
    }

    fn interrupted(&self) -> bool {
        sh::interrupted()
    }

    fn forget_interrupt(&mut self) {
        sh::forget_interrupt();
    }

    fn loader(&self, root: &str) -> Loader {
        Loader::of(root)
    }

    fn kernels(&self, root: &str) -> Vec<Kernel> {
        // (an ID that cannot be read counts for the unified images alone)
        let id = boot::os_id(root).unwrap_or_default();
        let kernel = |(base, version): (String, String)| {
            let preset = boot::Preset::of(root, &id, &base);
            let uki = preset.uki.as_ref().map(|uki| boot::at(root, uki)).filter(|uki| sh::exists(uki));
            let unsigned = !preset.keeper && uki.as_ref().is_some_and(|uki| !boot::pe::signed_file(uki));
            let cut = uki.is_some_and(|uki| !boot::pe::whole(&uki));
            Kernel { copy: preset.copy, uki: preset.uki, listed: listed(root, &version), unsigned, cut, base, version }
        };
        boot::kernels(root).into_iter().map(kernel).collect()
    }

    fn signs(&self, root: &str) -> Vec<(String, bool)> {
        let cut = |file: &str| place(root, file).is_ok_and(|file| !boot::pe::whole(&file));
        let list = sbctl::files(&self.read_file(&boot::at(root, sbctl::FILES_JSON)));
        list.into_iter().map(|file| (file.clone(), cut(&file))).collect()
    }

    fn copies_anew(&mut self, root: &str) -> Vec<String> {
        let (work, sign) = (format!("{root}.signed"), |input: &str, out: &str| boot::sign_inside(root, input, out));
        let list = sbctl::copies(&self.read_file(&boot::at(root, sbctl::FILES_JSON)));
        // (a copy that is not there is no trouble for sbctl, and that of a program that is cut short or gone is all there is)
        let whole = |file: &str| place(root, file).is_ok_and(|file| boot::pe::whole(&file));
        let there = |(file, copy): &(String, String)| whole(file) && place(root, copy).is_ok();
        let anew = |(file, copy): (String, String)| {
            let why = sbctl::copy_anew(root, &file, &copy, &work, &sign).err()?;
            Some(format!("{copy}, the signed copy of {file}, couldn't be made again: {why}"))
        };
        list.into_iter().filter(there).filter_map(anew).collect()
    }

    fn misses(&self, root: &str) -> Vec<String> {
        // (the images were made just now, or an update's end has judged them)
        update_end::misses(root, "", "")
    }

    fn secure_boot_is_off(&self) -> bool {
        boot::starts_unsigned("") && !boot::setup_mode("")
    }

    fn starts_with_secure_boot(&self, root: &str) -> bool {
        // (without the list of packages nobody knows what a kernel misses)
        !update_end::packages_away(root) && new_keys::starts_with_secure_boot(root, "", own_disk::look).is_ok()
    }

    fn in_use(&self, device: &str) -> bool {
        fat::in_use(device)
    }

    fn check(&self, device: &str, how: &str) -> (i32, String) {
        fat::check(device, how)
    }

    fn world(&self) -> Rc<dyn World> {
        let find = |partuuid: &str| {
            let (_, out) = sh::capture(&v(&LSBLK), Io::Inherit);
            let all = devices(&String::from_utf8_lossy(&out)).into_iter();
            all.filter(|d| d.partuuid.eq_ignore_ascii_case(partuuid)).map(|d| d.name).collect()
        };
        Rc::new(boot::anew::Here { find })
    }

    fn copy(&mut self, from: &str, to: &str) -> Result<(), String> {
        let data = fs::read(from).map_err(|e| format!("{from}: {e}"))?;
        self.write(to, &data)
    }

    fn touch(&mut self, p: &str) {
        let _ = fs::File::options().write(true).open(p).and_then(|f| f.set_modified(std::time::SystemTime::now()));
    }

    fn write(&mut self, path: &str, data: &[u8]) -> Result<(), String> {
        fat::write(&fat::Real, ROOT, path, data)
    }

    fn same(&self, a: &str, b: &str) -> bool {
        matches!((fs::read(a), fs::read(b)), (Ok(x), Ok(y)) if x == y)
    }

    fn loader_conf(&mut self, root: &str) -> Result<(), String> {
        let (path, text) = loader_conf(root)?;
        self.write(&path, text.as_bytes())
    }

    fn program(&mut self, root: &str) -> Result<Vec<String>, String> {
        let (work, sign) = (format!("{root}.boot"), |input: &str, out: &str| boot::sign_inside(root, input, out));
        let keys = keys::there(&boot::at(root, keys::DIR));
        // (inside the system there is no run0)
        let here = |s: String| s.replace(&format!("`{} ", sh::AS_ROOT), "`");
        let looked = programs::loader(root, keys.then_some((&work, &sign)));
        looked.map(|said| said.into_iter().map(here).collect()).map_err(here)
    }

    fn hibernated(&mut self, dev: &str) -> Looked {
        hibernation::look(dev)
    }

    fn discard(&mut self, dev: &str) -> Result<String, String> {
        hibernation::discard(dev)
    }
}

pub fn main(args: &[String]) -> i32 {
    sh::set_prog("labyrinth-rescue");
    sh::catch_signals();
    session(&mut Real, args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use boot::anew::tests::Sim;
    use std::collections::VecDeque;

    mod anew;
    mod second;

    const ESP: &str = r#"{"name":"/dev/vda1","type":"part","fstype":"vfat","parttype":"C12A7328-F81F-11D2-BA4B-00A0C93EC93B","uuid":"ABCD-1234","partuuid":"0a0b0c0d-01","label":null,"size":"1G"}"#;
    const MEDIUM: &str = r#"{"name":"/dev/sr0","type":"rom","fstype":"iso9660","parttype":null,"uuid":"2026-12-01-00-00-00-00","partuuid":null,"label":"LABYRINTH_202612","size":"3.9G"},
        {"name":"/dev/loop0","type":"loop","fstype":"squashfs","parttype":null,"uuid":null,"partuuid":null,"label":null,"size":"3.1G"},
        {"name":"/dev/zram0","type":"disk","fstype":"swap","parttype":null,"uuid":"z","partuuid":null,"label":"zram0","size":"4G"}"#;

    /// lsblk -J's tree for a computer with the medium and one disk: an EFI partition and the system's partition (`part`'s JSON)
    fn tree(part: &str) -> String {
        format!(
            r#"{{"blockdevices":[{MEDIUM},{{"name":"/dev/vda","type":"disk","fstype":null,"parttype":null,"uuid":null,"partuuid":null,"label":null,"size":"40G","children":[{ESP},{part}]}}]}}"#
        )
    }

    fn luks(open: bool) -> String {
        let kids = if open {
            r#","children":[{"name":"/dev/mapper/labyrinth-root","type":"crypt","fstype":"btrfs","parttype":null,"uuid":"b7f3-btrfs","partuuid":null,"label":null,"size":"39G"}]"#
        } else {
            ""
        };
        tree(&format!(
            r#"{{"name":"/dev/vda2","type":"part","fstype":"crypto_LUKS","parttype":"0fc63daf-8483-4772-8e79-3d69d8477de4","uuid":"9e1d-luks","partuuid":"0a0b0c0d-02","label":null,"size":"39G"{kids}}}"#
        ))
    }

    /// the system's partition, btrfs without encryption
    const PLAIN: &str = r#"{"name":"/dev/vda2","type":"part","fstype":"btrfs","parttype":"0fc63daf-8483-4772-8e79-3d69d8477de4","uuid":"b7f3-btrfs","partuuid":"0a0b0c0d-02","label":null,"size":"39G"}"#;

    fn plain() -> String {
        tree(PLAIN)
    }

    /// the installer's /etc/fstab (Yggdrasil's install-system writes these lines)
    const FSTAB: &str = "# written by the installer\n\
        UUID=b7f3-btrfs / btrfs compress=zstd:1,noatime,subvol=/@ 0 0\n\
        UUID=b7f3-btrfs /home btrfs compress=zstd:1,noatime,subvol=/@home 0 0\n\
        UUID=b7f3-btrfs /var/cache btrfs compress=zstd:1,noatime,subvol=/@cache 0 0\n\
        UUID=b7f3-btrfs /var/log btrfs compress=zstd:1,noatime,subvol=/@log 0 0\n\
        UUID=ABCD-1234 /boot/efi vfat umask=0077 0 2\n\
        /swap/swapfile none swap defaults 0 0\n";

    #[derive(Default)]
    struct Fake {
        lsblk: Vec<String>,
        answers: VecDeque<String>,
        /// a command starting with this ends with that exit code (else 0)
        fail: Vec<(String, i32)>,
        /// Ctrl+C while a command starting with this runs
        ctrl_c_at: Option<String>,
        dirs: Vec<String>,
        files: Vec<(String, String)>,
        /// the system's fstab cannot be read
        no_fstab: bool,
        names: Vec<(String, Vec<String>)>,
        /// where links of the system's lead inside it, and udev's; "": to nothing
        links: Vec<(String, String)>,
        not_root: bool,
        bios: bool,
        stop: bool,
        /// what `btrfs filesystem show` says
        btrfs: String,
        /// what efibootmgr lists
        efibootmgr: String,
        /// the kernels installed in the system, what sbctl's list names, and what the system misses once it is repaired
        kernels: Vec<Kernel>,
        signs: Vec<(String, bool)>,
        /// what `copies_anew` says
        old_copies: Vec<String>,
        /// what was done right before it
        done_before: String,
        /// mkinitcpio leaves half an image of the second kernel, whose preset is somebody's own
        half: bool,
        misses: Vec<String>,
        /// Secure Boot is off, and whether all that the system starts with is signed
        off: bool,
        signed: bool,
        /// the disk takes nothing more: depmod (kmod 34) says so, and ends as if all were well
        read_only: bool,
        /// the files whose date was made now
        touched: Vec<String>,
        /// what is found of a hibernated system, one after the other (then nothing), and whether its image can be discarded
        hibernated: VecDeque<Looked>,
        discard_fails: bool,
        /// files that are not the same as the one they are compared with
        differ: Vec<String>,
        /// what the system has of systemd-boot may not be copied
        program: Option<&'static str>,
        /// devices that are mounted already
        mounted: Vec<String>,
        /// the EFI partition has a fault that the file check cannot repair, and this is what it looked at then
        fault: Option<&'static str>,
        /// what it says then, when that is something else, and how it ends
        finds: Option<(i32, &'static str)>,
        /// how many checks did not come to their end
        no_ends: std::cell::Cell<usize>,
        /// something takes the EFI partition while its files are copied
        taken: bool,
        /// the system that an undo would put back
        kept: Option<String>,
        /// the EFI partition's files, and the top of the btrfs
        world: Rc<Sim>,
        /// what ran, in order: "read: ...", "run: ...", "rollback: ...", "mkdir ...", "rmdir ...", "copy FROM TO", "write FILE"
        log: Vec<String>,
        out: Vec<String>,
    }

    impl Fake {
        fn new(lsblk: &[String], answers: &[&str]) -> Fake {
            Fake {
                lsblk: lsblk.to_vec(),
                answers: answers.iter().map(|a| a.to_string()).collect(),
                files: vec![(format!("{ROOT}/etc/fstab"), FSTAB.to_string())],
                ..Fake::default()
            }
        }

        fn code(&mut self, l: &str) -> i32 {
            if self.ctrl_c_at.as_deref().is_some_and(|c| l.starts_with(c)) {
                self.stop = true;
            }
            self.fail.iter().find(|(c, _)| l.starts_with(c.as_str())).map_or(0, |(_, code)| *code)
        }

        /// what changed something or read the disk (lsblk and udevadm left out)
        fn acts(&self) -> Vec<&str> {
            self.log.iter().filter(|l| !l.starts_with("read: ")).map(String::as_str).collect()
        }

        fn said(&self, what: &str) -> bool {
            self.out.iter().any(|l| l.contains(what))
        }
    }

    impl Sys for Fake {
        fn read(&mut self, argv: &[String]) -> (i32, String) {
            self.log.push(format!("read: {}", shown(argv)));
            if argv[0] == "efibootmgr" {
                return (0, self.efibootmgr.clone());
            }
            if argv[0] == "btrfs" {
                return (0, self.btrfs.clone());
            }
            if argv[0] != "lsblk" {
                return (0, String::new());
            }
            if argv[1] == "-dnrpo" {
                return (0, self.links.iter().find(|(link, _)| *link == argv[3]).map(|(_, to)| format!("{to}\n")).unwrap_or_default());
            }
            let out = if self.lsblk.len() > 1 { self.lsblk.remove(0) } else { self.lsblk.first().cloned().unwrap_or_default() };
            (0, out)
        }

        fn run(&mut self, argv: &[String]) -> i32 {
            let l = shown(argv);
            self.log.push(format!("run: {l}"));
            let code = self.code(&l);
            if code == 0 && !self.read_only && l.contains(" depmod ") {
                self.kernels.iter_mut().filter(|k| l.ends_with(&k.version)).for_each(|k| k.listed = true);
            }
            if self.half && l.ends_with(" mkinitcpio -P") {
                let k = &mut self.kernels[1];
                (k.unsigned, k.cut) = (true, true);
                self.signs.iter_mut().filter(|(file, _)| Some(file) == k.uki.as_ref()).for_each(|(_, cut)| *cut = true);
            }
            code
        }

        fn run_alone(&mut self, argv: &[&str]) -> i32 {
            let l = argv.join(" ");
            self.log.push(format!("alone: {l}"));
            self.code(&l)
        }

        fn rollback(&mut self, argv: &[String]) -> i32 {
            let l = shown(argv);
            self.log.push(format!("rollback: {l}"));
            self.code(&l)
        }

        fn set_aside(&mut self, dev: &str) -> Option<String> {
            assert!(dev.starts_with("/dev/"), "{dev}");
            self.kept.clone()
        }

        fn line(&mut self, prompt: &str) -> Option<String> {
            self.out.push(prompt.to_string());
            if self.stop {
                return None;
            }
            match self.answers.pop_front() {
                Some(a) if a == "^C" => {
                    self.stop = true;
                    None
                }
                a => a,
            }
        }

        fn say(&mut self, line: &str) {
            self.out.push(line.to_string());
        }

        fn warn(&mut self, line: &str) {
            self.out.push(line.to_string());
        }

        fn is_root(&self) -> bool {
            !self.not_root
        }

        fn efi(&self) -> bool {
            !self.bios
        }

        fn exists(&self, p: &str) -> bool {
            self.dirs.iter().any(|d| d == p) || self.files.iter().any(|(f, _)| f == p)
        }

        fn is_dir(&self, p: &str) -> bool {
            self.dirs.iter().any(|d| d == p)
        }

        fn is_file(&self, p: &str) -> bool {
            self.files.iter().any(|(f, _)| f == p)
        }

        fn place(&self, path: &str) -> Option<String> {
            let to = self.links.iter().find(|(link, _)| link == path).map_or(path, |(_, to)| to);
            (!to.is_empty()).then(|| format!("{ROOT}{to}"))
        }

        fn read_file(&self, p: &str) -> String {
            self.files.iter().find(|(f, _)| f == p).map(|(_, t)| t.clone()).unwrap_or_default()
        }

        fn fstab(&self) -> Result<String, String> {
            match self.no_fstab {
                true => Err("/etc/fstab can't be read (Input/output error (os error 5))".into()),
                false => Ok(self.read_file(&format!("{ROOT}/etc/fstab"))),
            }
        }

        fn names(&self, dir: &str) -> Vec<String> {
            self.names.iter().find(|(d, _)| d == dir).map(|(_, n)| n.clone()).unwrap_or_default()
        }

        fn mkdir(&mut self, p: &str) -> bool {
            self.log.push(format!("mkdir {p}"));
            self.dirs.push(p.to_string());
            true
        }

        fn rmdir(&mut self, p: &str) {
            self.log.push(format!("rmdir {p}"));
            self.dirs.retain(|d| d != p);
        }

        fn interrupted(&self) -> bool {
            self.stop
        }

        fn forget_interrupt(&mut self) {
            self.stop = false;
        }

        fn loader(&self, root: &str) -> Loader {
            if self.exists(&format!("{root}{}", boot::CMDLINE)) {
                Loader::SystemdBoot
            } else {
                Loader::Grub
            }
        }

        fn kernels(&self, _: &str) -> Vec<Kernel> {
            self.kernels.clone()
        }

        fn signs(&self, _: &str) -> Vec<(String, bool)> {
            self.signs.clone()
        }

        fn copies_anew(&mut self, root: &str) -> Vec<String> {
            assert_eq!(root, ROOT);
            self.done_before = self.log.last().cloned().unwrap_or_default();
            self.old_copies.clone()
        }

        fn misses(&self, root: &str) -> Vec<String> {
            assert_eq!(root, ROOT);
            self.misses.clone()
        }

        fn secure_boot_is_off(&self) -> bool {
            self.off
        }

        fn starts_with_secure_boot(&self, root: &str) -> bool {
            assert_eq!(root, ROOT);
            self.signed
        }

        fn touch(&mut self, p: &str) {
            self.touched.push(p.into());
        }

        fn in_use(&self, device: &str) -> bool {
            self.mounted.iter().any(|d| d == device) || self.taken && !self.world.tree(boot::anew::tests::TOP).is_empty()
        }

        fn check(&self, device: &str, how: &str) -> (i32, String) {
            let Some(at) = self.fault.filter(|_| device == "/dev/vda1" && self.world.fault.get()) else { return (0, String::new()) };
            let named = if how == "-nl" { format!("Checking file /\nChecking file /{at}\n") } else { String::new() };
            let (code, finds) = self.finds.unwrap_or((1, "Internal error: next_cluster on bad cluster"));
            self.no_ends.set(self.no_ends.get() + usize::from(code == fat::NO_END));
            (code, format!("fsck.fat 4.2 (2021-01-31)\n{named}{finds}\n"))
        }

        fn world(&self) -> Rc<dyn World> {
            self.world.clone()
        }

        fn copy(&mut self, from: &str, to: &str) -> Result<(), String> {
            let l = format!("copy {from} {to}");
            self.log.push(l.clone());
            if self.code(&l) != 0 {
                return Err(format!("{to}: no room"));
            }
            self.files.push((to.to_string(), String::new()));
            Ok(())
        }

        fn write(&mut self, path: &str, data: &[u8]) -> Result<(), String> {
            self.log.push(format!("write {path}"));
            self.files.push((path.to_string(), String::from_utf8_lossy(data).into_owned()));
            Ok(())
        }

        fn same(&self, a: &str, _: &str) -> bool {
            !self.differ.iter().any(|d| d == a)
        }

        fn loader_conf(&mut self, root: &str) -> Result<(), String> {
            let esp = boot::esp_in(&self.read_file(&format!("{root}/etc/fstab")));
            self.write(&format!("{root}{esp}/loader/loader.conf"), boot::loader_conf("labyrinth").as_bytes())
        }

        fn program(&mut self, root: &str) -> Result<Vec<String>, String> {
            assert_eq!(root, ROOT);
            self.log.push(PROGRAM.into());
            self.program.map_or_else(|| Ok(vec!["signed systemd-boot".into()]), |why| Err(why.into()))
        }

        fn hibernated(&mut self, dev: &str) -> Looked {
            self.log.push(format!("read: hibernated {dev}"));
            self.hibernated.pop_front().unwrap_or_default()
        }

        fn discard(&mut self, dev: &str) -> Result<String, String> {
            self.log.push(format!("discard {dev}"));
            if self.discard_fails {
                return Err("no room".into());
            }
            Ok("the swap file /swap/swapfile".into())
        }
    }

    fn go(f: &mut Fake, args: &[&str]) -> i32 {
        let mut a = vec!["labyrinth-rescue".to_string()];
        a.extend(args.iter().map(|s| s.to_string()));
        let code = session(f, &a);
        // the look for a copy that counts, which only reads, as one line
        if let Some(n) = f.log.windows(6).position(|w| w[2].contains(" ro,subvolid=5,") && w[3].starts_with("run: umount")) {
            f.log.splice(n..n + 6, ["read: a copy of a boot partition".to_string()]);
        }
        code
    }

    #[test]
    fn a_rollback_is_promised_only_where_it_can_be_done() {
        assert!(cut_short(Ok(None)).ends_with("The rollback step can take the system back to a restore point from before it."));
        let apart = cut_short(Ok(Some("/var".to_string())));
        assert!(
            apart.contains("in the shell step") && apart.contains("only helps if you have a restore point from before /var was moved"),
            "{apart}"
        );
        let unknown = cut_short(Err("/etc/fstab can't be read".to_string()));
        assert!(unknown.contains("in the shell step") && !unknown.contains("rollback"), "{unknown}");
    }

    const MNT: &str = "run: mount -o subvol=@ /dev/mapper/labyrinth-root /run/labyrinth-rescue/root";
    const CHECK: &str = "alone: fsck.fat -a /dev/vda1";
    const ESP_MNT: &str = "run: mount -t vfat -o umask=0077 /dev/vda1 /run/labyrinth-rescue/root/boot/efi";
    const INSTALL: &str =
        "run: arch-chroot /run/labyrinth-rescue/root grub-install --target=x86_64-efi --efi-directory=/boot/efi --bootloader-id=Labyrinth --recheck";
    const FALLBACK: &str =
        "run: arch-chroot /run/labyrinth-rescue/root grub-install --target=x86_64-efi --efi-directory=/boot/efi --removable";
    const SIGN: &str = "run: arch-chroot /run/labyrinth-rescue/root sbctl sign-all";
    const MENU: &str = "run: arch-chroot /run/labyrinth-rescue/root grub-mkconfig -o /boot/grub/grub.cfg";
    const UMNT_ESP: &str = "run: umount -R /run/labyrinth-rescue/root/boot/efi";
    const UMNT: &str = "run: umount -R /run/labyrinth-rescue/root";
    const DIRS: [&str; 2] = ["mkdir /run/labyrinth-rescue", "mkdir /run/labyrinth-rescue/root"];
    const RMDIRS: [&str; 2] = ["rmdir /run/labyrinth-rescue/root", "rmdir /run/labyrinth-rescue"];
    const OPEN: &str = "run: cryptsetup open /dev/vda2 labyrinth-root";
    const CLOSE: &str = "run: cryptsetup close labyrinth-root";
    const LOOK: &str = "read: hibernated /dev/mapper/labyrinth-root";
    const COPY: &str = "read: a copy of a boot partition";
    const LIST: &str = "rollback: labyrinth-rollback --device /dev/mapper/labyrinth-root list";

    fn seq(parts: &[&[&str]]) -> Vec<String> {
        parts.iter().flat_map(|p| p.iter().map(|s| s.to_string())).collect()
    }

    #[test]
    fn the_installed_system_from_lsblk() {
        let devs = devices(&luks(false));
        assert_eq!(
            devs.iter().find(|d| d.name == "/dev/vda1").map(|d| (d.disk.as_str(), d.parttype.as_str())),
            Some(("/dev/vda", ESP_TYPE))
        );
        let c = candidates(&devs);
        assert_eq!(c, [Target { part: "/dev/vda2".into(), luks: true, open: None, disk: "/dev/vda".into(), size: "39G".into() }]);
        assert_eq!(c[0].dev(), "/dev/mapper/labyrinth-root");

        let open = candidates(&devices(&luks(true)));
        assert_eq!(open[0].open.as_deref(), Some("/dev/mapper/labyrinth-root"), "opened already: used as it is");
        let devs = devices(&luks(true));
        let m = devs.iter().find(|d| d.kind == "crypt").unwrap();
        assert_eq!((m.parent.as_str(), m.disk.as_str()), ("/dev/vda2", "/dev/vda"));

        let p = candidates(&devices(&plain()));
        assert_eq!((p[0].part.as_str(), p[0].luks, p[0].dev()), ("/dev/vda2", false, "/dev/vda2".to_string()));

        // a USB stick with the medium on it, and a btrfs on that stick: never the installed system
        let stick = r#"{"blockdevices":[{"name":"/dev/sdb","type":"disk","fstype":null,"size":"32G","children":[
            {"name":"/dev/sdb1","type":"part","fstype":"iso9660","size":"4G"},
            {"name":"/dev/sdb2","type":"part","fstype":"vfat","parttype":"c12a7328-f81f-11d2-ba4b-00a0c93ec93b","size":"300M"},
            {"name":"/dev/sdb3","type":"part","fstype":"btrfs","size":"27G"}]}]}"#;
        assert!(candidates(&devices(stick)).is_empty());
        assert_eq!(given(&devices(stick), "/dev/sdb3").unwrap_err(), "/dev/sdb3 is on the USB stick or DVD that this runs from");
        assert!(devices("not json").is_empty());
    }

    #[test]
    fn a_device_given_by_hand() {
        let devs = devices(&luks(true));
        let t = given(&devs, "/dev/mapper/labyrinth-root").unwrap();
        assert_eq!((t.part.as_str(), t.luks, t.dev()), ("/dev/vda2", true, "/dev/mapper/labyrinth-root".to_string()));
        assert_eq!(given(&devs, "/dev/vda2").unwrap().open.as_deref(), Some("/dev/mapper/labyrinth-root"));
        assert!(given(&devs, "/dev/vda1").unwrap_err().contains("neither btrfs nor an encrypted"));
        assert!(given(&devs, "/dev/nope").unwrap_err().contains("isn't a device"));
        assert!(!given(&devices(&plain()), "/dev/vda2").unwrap().luks);
    }

    #[test]
    fn the_systems_fstab() {
        let t = fstab(&format!("{FSTAB}UUID=x /mnt/data ext4 noauto 0 2\nLABEL=\"Data\" /data ext4\n"));
        let dirs: Vec<&str> = t.iter().map(|e| e.dir.as_str()).collect();
        assert_eq!(dirs, ["/", "/home", "/var/cache", "/var/log", "/boot/efi", "/data"], "no swap, no noauto");
        assert_eq!(
            t[4],
            Entry { spec: "UUID=ABCD-1234".into(), dir: "/boot/efi".into(), fstype: "vfat".into(), opts: "umask=0077".into() }
        );
        assert_eq!(t[5].opts, "defaults");
        // one that is mounted when somebody uses it is there for whoever does
        assert_eq!(fstab("UUID=x /var ext4 noauto,x-systemd.automount 0 2\n").len(), 1);
        let devs = devices(&luks(true));
        assert_eq!(resolve(&devs, "UUID=b7f3-btrfs").map(|d| d.name.as_str()), Some("/dev/mapper/labyrinth-root"));
        assert_eq!(resolve(&devs, "UUID=abcd-1234").map(|d| d.name.as_str()), Some("/dev/vda1"), "UUIDs without case");
        assert_eq!(resolve(&devs, "PARTUUID=0A0B0C0D-02").map(|d| d.name.as_str()), Some("/dev/vda2"));
        assert_eq!(resolve(&devs, "LABEL=\"LABYRINTH_202612\"").map(|d| d.name.as_str()), Some("/dev/sr0"));
        assert_eq!(resolve(&devs, "/dev/vda1").map(|d| d.name.as_str()), Some("/dev/vda1"));
        assert_eq!(resolve(&devs, "UUID=gone"), None);
        assert_eq!(resolve(&devs, "LABEL="), None);
        // a label as udev writes it in its link, with its own large and small letters
        let part = r#"{"name":"/dev/sda1","type":"part","label":"My data","partlabel":"Var one","uuid":"5B-c","partuuid":"AA-01"}"#;
        let devs = devices(&format!(r#"{{"blockdevices":[{part}]}}"#));
        for spec in [
            "PARTLABEL=\"Var one\"",
            "/dev/disk/by-label/My\\x20data",
            "/dev/disk/by-partlabel/Var\\x20one",
            "/dev/disk/by-uuid/5b-C",
            "UUID='5b-c'",
            "/dev/disk/by-partuuid/aa-01",
        ] {
            assert_eq!(resolve(&devs, spec).map(|d| d.name.as_str()), Some("/dev/sda1"), "{spec}");
        }
        for spec in ["LABEL=my data", "PARTLABEL=My data", "/dev/sda", "/dev/disk/by-id/x"] {
            assert_eq!(resolve(&devs, spec), None, "{spec}");
        }
    }

    #[test]
    fn grubs_command_lines() {
        let lines = |f| grub_commands(f).iter().map(|c| format!("run: {}", shown(c))).collect::<Vec<_>>();
        assert_eq!(lines(true), [INSTALL, FALLBACK, MENU]);
        assert_eq!(lines(false), [INSTALL, MENU]);
        assert_eq!(shown(&v(&["a b", "it's", ""])), r#"'a b' 'it'\''s' ''"#);
    }

    /// An encrypted system on GRUB, UEFI, nothing else on the EFI partition: open, list, repair GRUB, close. sbctl's keys (Secure
    /// Boot set up by hand) change nothing: GRUB is written as for a start with Secure Boot off, nothing is signed, and the
    /// session says so, so that Secure Boot is not switched on over unsigned files.
    #[test]
    fn grub_repaired_on_an_encrypted_disk() {
        let mut f = Fake::new(&[luks(false), luks(true)], &["yes", "yes", "yes", "no", "no", "no"]);
        f.dirs.extend([format!("{ROOT}/var/lib/sbctl/keys")]);
        f.files.push((format!("{ROOT}/usr/bin/sbctl"), String::new()));
        f.names.push((format!("{ROOT}/boot/efi/EFI"), v(&["Labyrinth", "BOOT"])));
        assert_eq!(go(&mut f, &[]), 0);
        assert_eq!(
            f.log,
            seq(&[
                &["read: lsblk -J -p -o NAME,TYPE,FSTYPE,PARTTYPE,UUID,PARTUUID,LABEL,PARTLABEL,SIZE", OPEN, "read: udevadm settle"],
                &["read: lsblk -J -p -o NAME,TYPE,FSTYPE,PARTTYPE,UUID,PARTUUID,LABEL,PARTLABEL,SIZE", LOOK, COPY, LIST],
                &DIRS,
                &[MNT, CHECK, ESP_MNT, INSTALL, FALLBACK, MENU, UMNT_ESP, UMNT],
                &RMDIRS,
                &[CLOSE],
            ])
        );
        assert!(f.said("The system starts through GRUB.") && f.said("GRUB is repaired"));
        assert!(!f.log.iter().any(|l| l.contains("sbctl")), "nothing signed");
        assert!(f.said("The system has sbctl's Secure Boot keys, but this repair signs nothing: GRUB is written for a start with Secure Boot off. Leave Secure Boot off"));
        assert!(f.said("    arch-chroot /run/labyrinth-rescue/root grub-mkconfig -o /boot/grub/grub.cfg"), "shown before the question");
        // sbctl's older folder for its keys, as on a system set up by hand with an older sbctl
        let mut f = Fake::new(&[luks(false), luks(true)], &["yes", "yes", "yes", "no", "no", "no"]);
        f.dirs.extend([format!("{ROOT}/usr/share/secureboot/keys")]);
        f.names.push((format!("{ROOT}/boot/efi/EFI"), v(&["Labyrinth", "BOOT"])));
        assert_eq!(go(&mut f, &[]), 0);
        assert!(f.said("The system has sbctl's Secure Boot keys, but this repair signs nothing"));
    }

    /// btrfs without encryption, the EFI partition shared with Windows: no fallback copy, nothing opened.
    #[test]
    fn grub_repaired_beside_windows() {
        let mut f = Fake::new(&[plain()], &["yes", "yes", "no", "no", "no"]);
        f.names.push((format!("{ROOT}/boot/efi/EFI"), v(&["Microsoft", "Labyrinth", "Boot"])));
        assert_eq!(go(&mut f, &[]), 0);
        let mnt = MNT.replace("/dev/mapper/labyrinth-root", "/dev/vda2");
        let list = LIST.replace("/dev/mapper/labyrinth-root", "/dev/vda2");
        assert_eq!(f.acts(), seq(&[&[&list], &DIRS, &[&mnt, CHECK, ESP_MNT, INSTALL, MENU, UMNT_ESP, UMNT], &RMDIRS]));
        assert!(f.said("the EFI partition also contains Microsoft"));
        assert!(!f.said("Secure Boot keys"), "no keys, nothing to say");
    }

    #[test]
    fn no_grub_repair_without_uefi_or_an_efi_partition() {
        // started without UEFI (a BIOS start): Labyrinth installs GRUB for UEFI only
        let mut f = Fake::new(&[plain()], &["yes", "no", "no", "no"]);
        f.bios = true;
        assert_eq!(go(&mut f, &[]), 0);
        assert_eq!(f.acts(), ["rollback: labyrinth-rollback --device /dev/vda2 list"]);
        assert!(f.said("only starts through UEFI"));

        // no EFI partition in the fstab or on the disk (a BIOS install's disk)
        let bios_disk = plain()
            .replace("c12a7328-f81f-11d2-ba4b-00a0c93ec93b", "21686148-6449-6e6f-744e-656564454649")
            .replace("C12A7328-F81F-11D2-BA4B-00A0C93EC93B", "21686148-6449-6e6f-744e-656564454649");
        let mut f = Fake::new(&[bios_disk], &["yes", "no", "no", "no"]);
        f.files[0].1 = FSTAB.lines().filter(|l| !l.contains("/boot/efi")).collect::<Vec<_>>().join("\n");
        assert_eq!(go(&mut f, &[]), 0);
        let mnt = MNT.replace("/dev/mapper/labyrinth-root", "/dev/vda2");
        assert_eq!(f.acts(), seq(&[&["rollback: labyrinth-rollback --device /dev/vda2 list"], &DIRS, &[&mnt, UMNT], &RMDIRS]));
        assert!(f.said("GRUB wasn't repaired"));
        assert!(!f.log.iter().any(|l| l.contains("grub-install")));
    }

    #[test]
    fn never_another_disks_efi_partition() {
        let other = r#"{"name":"/dev/vdb","type":"disk","fstype":null,"size":"8G","children":[
            {"name":"/dev/vdb1","type":"part","fstype":"vfat","parttype":"c12a7328-f81f-11d2-ba4b-00a0c93ec93b","uuid":"EEEE-0000","size":"1G"}]}"#;
        let lsblk = plain().replacen(r#"{"blockdevices":["#, &format!(r#"{{"blockdevices":[{other},"#), 1);
        let mut f = Fake::new(&[lsblk], &["yes", "no", "no", "no"]);
        f.files[0].1 = FSTAB.replace("UUID=ABCD-1234", "UUID=EEEE-0000");
        assert_eq!(go(&mut f, &[]), 0);
        assert!(f.said("is on another disk, /dev/vdb: the rescue leaves it alone") && f.said("GRUB wasn't repaired"));
        assert!(!f.log.iter().any(|l| l.contains("vdb") || l.contains("grub-install")), "{:?}", f.log);
    }

    #[test]
    fn a_failing_step_stops_its_commands_and_unmounts() {
        let mut f = Fake::new(&[plain()], &["yes", "yes", "no", "no", "no"]);
        f.fail.push((
            "arch-chroot /run/labyrinth-rescue/root grub-install --target=x86_64-efi --efi-directory=/boot/efi --bootloader-id".into(),
            1,
        ));
        assert_eq!(go(&mut f, &[]), 0, "the session goes on to the next question");
        let a = f.acts();
        assert!(a.contains(&INSTALL) && !a.contains(&MENU) && a.ends_with(&[UMNT_ESP, UMNT, RMDIRS[0], RMDIRS[1]]), "{a:?}");

        // the fallback copy may fail: never a reason to stop
        let mut f = Fake::new(&[plain()], &["yes", "yes", "no", "no", "no"]);
        f.fail.push((FALLBACK[5..].to_string(), 1));
        assert_eq!(go(&mut f, &[]), 0);
        assert!(f.acts().contains(&MENU) && f.said("GRUB is repaired"));

        // something keeps a mount busy: detached lazily
        let mut f = Fake::new(&[plain()], &["yes", "yes", "no", "no", "no"]);
        f.fail.push((UMNT_ESP[5..].to_string(), 32));
        assert_eq!(go(&mut f, &[]), 0);
        assert!(f.acts().windows(2).any(|w| w == [UMNT_ESP, "run: umount -R -l /run/labyrinth-rescue/root/boot/efi"]));
    }

    #[test]
    fn rollback_through_labyrinth_rollback() {
        let mut f = Fake::new(&[luks(false), luks(true)], &["yes", "no", "yes", "x", "9", "3", "yes", "no", "no"]);
        f.fail.push(("labyrinth-rollback --device /dev/mapper/labyrinth-root --dry-run 9".into(), 1));
        assert_eq!(go(&mut f, &[]), 0);
        assert_eq!(
            f.acts(),
            [
                OPEN,
                LIST,
                LIST,
                "rollback: labyrinth-rollback --device /dev/mapper/labyrinth-root --dry-run 9",
                "rollback: labyrinth-rollback --device /dev/mapper/labyrinth-root --dry-run 3",
                "rollback: labyrinth-rollback --device /dev/mapper/labyrinth-root --yes 3",
                CLOSE,
            ]
        );
        assert!(f.said("Type a number from the list's first column."));

        // a no after its plan: nothing is rolled back
        let mut f = Fake::new(&[luks(false), luks(true)], &["yes", "no", "yes", "3", "no", "no", "no"]);
        assert_eq!(go(&mut f, &[]), 0);
        assert!(!f.log.iter().any(|l| l.contains("--yes")));

        // no snapshots could be read: no rollback is offered
        let mut f = Fake::new(&[plain()], &["no", "no", "no"]);
        f.fail.push(("labyrinth-rollback --device /dev/vda2 list".into(), 1));
        assert_eq!(go(&mut f, &[]), 0);
        assert!(!f.out.iter().any(|l| l.contains("Roll the system back")));
    }

    #[test]
    fn the_last_rollback_is_undone_after_its_plan() {
        const PLAN: &str = "rollback: labyrinth-rollback --device /dev/vda2 --dry-run undo";
        const UNDO: &str = "rollback: labyrinth-rollback --device /dev/vda2 --yes undo";
        let list = LIST.replace("/dev/mapper/labyrinth-root", "/dev/vda2");
        let asks = |answers: &[&str]| {
            let kept = Some("@broken-2026-12-30-120000".to_string());
            Fake { kept, ..Fake::new(&[plain()], answers) }
        };
        let offers = |f: &Fake| f.said("Roll the system back to one of the restore points?");
        // done (the system that is back may miss something, so a snapshot is offered all the same); a no at the first question, a no to
        // the plan, an undo that is refused, and one that does not finish
        for (answers, fails, acts) in [
            (&["no", "yes", "yes", "no", "no", "no"][..], None, &[PLAN, UNDO][..]),
            (&["no", "no", "no", "no", "no"], None, &[]),
            (&["no", "yes", "no", "no", "no", "no"], None, &[PLAN]),
            (&["no", "yes", "no", "no", "no"], Some(PLAN), &[PLAN]),
            (&["no", "yes", "yes", "no", "no", "no"], Some(UNDO), &[PLAN, UNDO]),
        ] {
            let mut f = asks(answers);
            f.fail.extend(fails.map(|l: &str| (l["rollback: ".len()..].to_string(), 1)));
            assert_eq!(go(&mut f, &[]), 0);
            assert_eq!(f.acts(), [&[list.as_str()], acts].concat());
            assert!(offers(&f) && f.answers.is_empty(), "{:#?}", f.out);
            assert!(f.said("@broken-2026-12-30-120000, the system from before it"));
            assert_eq!(f.said("The undo didn't finish"), fails == Some(UNDO));
        }
        // the snapshots could not be read: this one needs none
        let mut f = asks(&["no", "yes", "yes", "no", "no"]);
        f.fail.push((list["rollback: ".len()..].to_string(), 1));
        assert_eq!(go(&mut f, &[]), 0);
        assert!(f.acts().ends_with(&[UNDO]) && !offers(&f));
        // nothing to undo: no word about it
        let mut f = Fake::new(&[plain()], &["no", "no", "no", "no"]);
        assert_eq!(go(&mut f, &[]), 0);
        assert!(!f.said("Undo") && !f.said("To undo it"));
        // a rollback made in this session is offered by the next one
        let mut f = asks(&["no", "no", "yes", "3", "yes", "no", "no"]);
        assert_eq!(go(&mut f, &[]), 0);
        assert!(f.said("start the rescue again. It then offers to undo it.") && f.answers.is_empty(), "{:#?}", f.out);
    }

    #[test]
    fn a_shell_inside_with_the_systems_file_systems() {
        let asked = || {
            let mut f = Fake::new(&[luks(false), luks(true)], &["yes", "no", "no", "yes", "no"]);
            f.ctrl_c_at = Some("arch-chroot /run/labyrinth-rescue/root".into()); // the shell's own Ctrl+C
            f
        };
        let mut f = asked();
        assert_eq!(go(&mut f, &[]), 0, "a Ctrl+C in the shell does not stop the rescue");
        // (an encrypted install since LAB-186 names the opened disk)
        let mut named = asked();
        named.files[0].1 = FSTAB.replace("UUID=b7f3-btrfs", "/dev/mapper/labyrinth-root");
        assert_eq!((go(&mut named, &[]), named.acts()), (0, f.acts()));
        let m = |dir: &str, sub: &str| {
            format!(
                "run: mount -t btrfs -o compress=zstd:1,noatime,subvol=/{sub} /dev/mapper/labyrinth-root /run/labyrinth-rescue/root{dir}"
            )
        };
        let (home, log, cache) = (m("/home", "@home"), m("/var/log", "@log"), m("/var/cache", "@cache"));
        assert_eq!(
            f.acts(),
            seq(&[
                &[OPEN, LIST],
                &DIRS,
                &[MNT, &home, &cache, &log, CHECK, ESP_MNT, "run: arch-chroot /run/labyrinth-rescue/root"],
                &[UMNT_ESP, "run: umount -R /run/labyrinth-rescue/root/var/log", "run: umount -R /run/labyrinth-rescue/root/var/cache"],
                &["run: umount -R /run/labyrinth-rescue/root/home", UMNT],
                &RMDIRS,
                &[CLOSE],
            ])
        );
    }

    /// A computer whose system has partitions of its own beside / on /dev/vda2, each encrypted: /var (vda3), /srv (vda4) and, on a
    /// second disk, /home (vdb1). OPEN: those that are open.
    fn apart(open: &[&str]) -> String {
        let one = |part: &str, role: &str, uuid: &str| {
            let (name, label) = match role {
                "" => ("root".to_string(), "Labyrinth-crypt".to_string()),
                role => (role.to_string(), format!("Labyrinth-{role}-crypt")),
            };
            let kids = if open.contains(&name.as_str()) {
                format!(
                    r#","children":[{{"name":"/dev/mapper/labyrinth-{name}","type":"crypt","fstype":"btrfs","uuid":"{uuid}","label":"x","size":"9G"}}]"#
                )
            } else {
                String::new()
            };
            format!(
                r#"{{"name":"/dev/{part}","type":"part","fstype":"crypto_LUKS","uuid":"{uuid}-luks","label":"{label}","size":"9G"{kids}}}"#
            )
        };
        let system = [one("vda2", "", "b7f3-btrfs"), one("vda3", "var", "v"), one("vda4", "srv", "s")].join(",");
        let second = format!(r#"{{"name":"/dev/vdb","type":"disk","size":"40G","children":[{}]}}]}}"#, one("vdb1", "home", "h"));
        format!("{},{second}", tree(&system).strip_suffix("]}").unwrap())
    }

    const APART: &str = "/dev/mapper/labyrinth-root / btrfs compress=zstd:1,noatime,subvol=/@ 0 0\n\
        /dev/mapper/labyrinth-home /home btrfs noatime 0 0\n\
        /dev/mapper/labyrinth-srv /srv btrfs noatime 0 0\n\
        /dev/mapper/labyrinth-var /var btrfs noatime 0 0\n\
        UUID=ABCD-1234 /boot vfat umask=0077 0 2\n\
        /dev/mapper/labyrinth-swap none swap defaults 0 0\n";
    const CRYPTTAB: &str = "labyrinth-root UUID=b7f3-btrfs-luks none x-initrd.attach\n\
        labyrinth-home UUID=h-luks /etc/cryptsetup-keys.d/labyrinth-home.key\n\
        labyrinth-srv UUID=s-luks /etc/cryptsetup-keys.d/labyrinth-srv.key\n\
        labyrinth-var UUID=v-luks /etc/cryptsetup-keys.d/labyrinth-var.key\n\
        labyrinth-swap UUID=w-luks /etc/cryptsetup-keys.d/labyrinth-swap.key\n";

    fn with_apart(lsblk: &[String], answers: &[&str]) -> Fake {
        let mut f = sd(lsblk, answers, APART);
        f.files.extend(["home", "srv", "var"].map(|n| (format!("{ROOT}/etc/cryptsetup-keys.d/labyrinth-{n}.key"), String::new())));
        f.files.push((format!("{ROOT}/etc/crypttab"), CRYPTTAB.into()));
        f.efibootmgr = listed("0a0b0c0d-01");
        f
    }

    fn by_key(part: &str, role: &str) -> String {
        format!("run: cryptsetup open --key-file {ROOT}/etc/cryptsetup-keys.d/labyrinth-{role}.key /dev/{part} labyrinth-{role}")
    }

    fn mounted(device: &str, role: &str) -> String {
        format!("run: mount -t btrfs -o noatime {device} {ROOT}/{role}")
    }

    /// LAB-272: the system is found by its label, its /var is opened with the system's own key and mounted before the boot loader is
    /// repaired, and all goes back in the right order. The shell has /srv too; /home is on another disk.
    #[test]
    fn encrypted_partitions_beside_the_system_are_opened_with_its_keys() {
        let states = [&[][..], &["root"], &["root", "var"], &["root", "srv"], &["root", "srv", "var"]].map(apart);
        let mut f = with_apart(&states, &["yes", "yes", "yes", "no", "yes", "no"]);
        assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
        assert!(f.said("Found the installed system: /dev/vda2 (9G, encrypted, on the disk /dev/vda)"), "{:#?}", f.out);
        let (var, srv) = (mounted("/dev/mapper/labyrinth-var", "var"), mounted("/dev/mapper/labyrinth-srv", "srv"));
        let (off_var, off_srv) = (format!("run: umount -R {ROOT}/var"), format!("run: umount -R {ROOT}/srv"));
        let shell = format!("run: arch-chroot {ROOT}");
        assert_eq!(
            f.acts(),
            seq(&[
                &[OPEN, LIST],
                &DIRS,
                &[MNT, &by_key("vda3", "var"), &var, CHECK, BOOT_MNT, PROGRAM, BOOTCTL],
                &[PRESET, MKINITCPIO, KEEPER, UMNT_BOOT, &off_var, "run: cryptsetup close labyrinth-var", UMNT],
                &RMDIRS,
                &DIRS,
                &[MNT, &by_key("vda4", "srv"), &srv, &by_key("vda3", "var"), &var, CHECK, BOOT_MNT, &shell, UMNT_BOOT],
                &[&off_var, "run: cryptsetup close labyrinth-var", &off_srv, "run: cryptsetup close labyrinth-srv", UMNT],
                &RMDIRS,
                &[CLOSE],
            ])
        );
        assert!(f.said("/home (/dev/vdb1) is on another disk, /dev/vdb: the rescue leaves it alone") && !f.said("Be careful"));
    }

    /// With an fstab that cannot be read nobody knows which partitions are the system's: the boot loader is not written onto one that is only
    /// guessed, and the shell opens, in which the file can be repaired.
    #[test]
    fn without_a_readable_fstab_no_partition_is_guessed() {
        let mut f = sd(&[plain()], &["yes", "no", "yes", "no"], FSTAB_SD);
        f.no_fstab = true;
        assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
        assert!(f.said("The boot loader wasn't repaired: the system's /etc/fstab can't be read ("), "{:#?}", f.out);
        assert!(
            f.said("Be careful: the system's /etc/fstab can't be read (") && f.said("Don't run pacman, mkinitcpio, or sbctl"),
            "{:#?}",
            f.out
        );
        let acts = f.acts();
        assert!(acts.contains(&format!("run: arch-chroot {ROOT}").as_str()), "{acts:#?}");
        assert!(!acts.iter().any(|a| a.contains("/boot") || a.contains("/efi") || a.contains("mkinitcpio")), "{acts:#?}");
    }

    /// Without /var nothing is repaired: the start-up images would be made without the system's keys, in the wrong place.
    #[test]
    fn without_its_var_the_system_is_not_repaired() {
        let refused = "The boot loader wasn't repaired, because part of the system isn't mounted (/var).";
        let states = || [&[][..], &["root"]].map(apart);
        // (the key is wrong, and nobody knows the password)
        let mut f = with_apart(&states(), &["yes", "yes", "no", "no", "yes", "no", "no", "no"]);
        f.fail.push(("cryptsetup open --key-file".into(), 2));
        assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
        assert!(f.said(refused) && !f.acts().contains(&MKINITCPIO) && !f.acts().contains(&PROGRAM), "{:#?}", f.out);
        assert!(f.said("Be careful: pacman's database") && f.said("Don't run pacman, mkinitcpio, or sbctl in this shell"));
        assert!(f.acts().contains(&format!("run: arch-chroot {ROOT}").as_str()), "the shell opens all the same");
        // the password opens it instead
        let states = [&[][..], &["root"], &["root", "var"]].map(apart);
        let mut f = with_apart(&states, &["yes", "yes", "yes", "yes", "no", "no", "no"]);
        f.fail.push(("cryptsetup open --key-file".into(), 2));
        assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
        let open = "run: cryptsetup open /dev/vda3 labyrinth-var";
        assert!(f.acts().contains(&open) && f.said("systemd-boot is repaired") && !f.said(refused), "{:#?}", f.out);
        // it is on no disk, or on two
        let there = apart(&["root"]);
        let copy = there.replace(r#""name":"/dev/vda4""#, r#""name":"/dev/vdc1""#).replace("s-luks", "v-luks");
        for (now, why) in [
            (
                there.replace("v-luks", "gone"),
                "/var (UUID=v-luks) isn't on your computer, or it's in an encrypted partition that isn't open: not mounted",
            ),
            (copy, "/var might be on any of /dev/vda3 and /dev/vdc1, which have the same name: the rescue leaves it alone"),
        ] {
            let mut f = with_apart(&[now], &["yes", "no", "no", "no"]);
            assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
            assert!(f.said(why) && f.said(refused) && !f.acts().iter().any(|a| a.contains("--key-file")), "{:#?}", f.out);
        }
    }

    /// The computer of `apart` with /var on the second disk.
    fn elsewhere(open: &[&str]) -> String {
        let s = apart(open).replace("/dev/vda3", "/dev/vdb3");
        let (disk, var) = (s.find(r#"{"name":"/dev/vdb3""#).unwrap(), s.find(r#",{"name":"/dev/vda4""#).unwrap());
        let part = s[disk..var].to_string();
        s.replacen(&format!("{part},"), "", 1).replacen(r#"{"name":"/dev/vdb1""#, &format!(r#"{part},{{"name":"/dev/vdb1""#), 1)
    }

    /// /var on another disk is the system's all the same, encrypted or not; one that is open already stays open.
    #[test]
    fn a_var_on_another_disk_is_mounted() {
        let var = mounted("/dev/mapper/labyrinth-var", "var");
        let mut f = with_apart(&[elsewhere(&["root"]), elsewhere(&["root", "var"])], &["yes", "yes", "no", "no", "no"]);
        assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
        assert!(f.acts().contains(&by_key("vdb3", "var").as_str()) && f.acts().contains(&var.as_str()), "{:#?}", f.log);
        assert!(f.said("systemd-boot is repaired"));
        // open already
        let mut f = with_apart(&[elsewhere(&["root", "var"])], &["yes", "yes", "no", "no", "no"]);
        assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
        assert!(f.acts().contains(&var.as_str()) && !f.acts().iter().any(|a| a.contains("cryptsetup")), "{:#?}", f.log);
        // not encrypted (a btrfs may be the system itself, so it is asked for)
        let plain = elsewhere(&["root"]).replace(r#""fstype":"crypto_LUKS","uuid":"v-luks""#, r#""fstype":"btrfs","uuid":"v""#);
        let mut f = with_apart(&[plain], &["1", "yes", "yes", "no", "no", "no"]);
        f.files[0].1 = APART.replace("/dev/mapper/labyrinth-var", "UUID=v");
        assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
        assert!(f.acts().contains(&mounted("/dev/vdb3", "var").as_str()) && f.said("systemd-boot is repaired"), "{:#?}", f.out);
    }

    /// The system's disk was copied, and /var is on another one: it may belong to the system that was not chosen, which may be hibernated.
    #[test]
    fn a_var_on_another_disk_is_left_alone_when_the_system_has_a_copy() {
        let with = |uuid: &str, inside: &str| {
            let copy = format!(
                r#"{{"name":"/dev/vdc","type":"disk","size":"40G","children":[{{"name":"/dev/vdc2","type":"part","fstype":"crypto_LUKS","uuid":"{uuid}","label":"Labyrinth-crypt","size":"9G"{inside}}}]}}"#
            );
            [&["root"][..], &["root", "var"]].map(|open| format!("{},{copy}]}}", elsewhere(open).strip_suffix("]}").unwrap()))
        };
        let open = |uuid: &str| {
            format!(
                r#","children":[{{"name":"/dev/mapper/other","type":"crypt","fstype":"btrfs","uuid":"{uuid}","label":"x","size":"9G"}}]"#
            )
        };
        for (states, copy) in [
            (with("b7f3-btrfs-luks", ""), Some("/dev/vdc2")),
            // encrypted anew, and the same btrfs in it
            (with("another-luks", &open("b7f3-btrfs")), Some("/dev/mapper/other")),
            (with("another-luks", &open("another")), None),
        ] {
            // (what is refused asks nothing more)
            let answers = ["yes", "yes", "no", "no", "no"];
            let mut f = with_apart(&states, &answers[usize::from(copy.is_some())..]);
            assert_eq!(go(&mut f, &["--device", "/dev/vda2"]), 0, "{:#?}", f.out);
            let opened = f.acts().iter().any(|a| a.contains("--key-file"));
            assert_eq!((opened, f.said("The boot loader wasn't repaired")), (copy.is_none(), copy.is_some()), "{:#?}", f.out);
            if let Some(copy) = copy {
                let why = "which is a copy of this system or the one it was copied from: the rescue leaves it alone";
                assert!(
                    f.said(&format!("/var (/dev/vdb3) is on another disk, /dev/vdb, and might belong to {copy} instead, {why}")),
                    "{:#?}",
                    f.out
                );
            }
        }
    }

    /// The system's own disk counts, though a copy of it is listed first.
    #[test]
    fn a_copy_that_is_listed_first_does_not_hide_the_system_s_own() {
        let copy = r#"{"name":"/dev/sda","type":"disk","size":"40G","children":[{"name":"/dev/sda4","type":"part","fstype":"crypto_LUKS","uuid":"s-luks","label":"Labyrinth-srv-crypt","size":"9G"}]},"#;
        let states = [&["root", "var"][..], &["root", "var", "srv"]].map(|open| apart(open).replacen('[', &format!("[{copy}"), 1));
        let mut f = with_apart(&states, &["yes", "no", "no", "yes", "no"]);
        assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
        assert!(f.acts().contains(&by_key("vda4", "srv").as_str()), "{:#?}", f.out);
        assert!(f.acts().contains(&mounted("/dev/mapper/labyrinth-srv", "srv").as_str()), "{:#?}", f.log);
    }

    /// The firmware's boot entry is for the partition that was mounted and written, not for the copy's that has the same name in the fstab, and
    /// also when only a link of udev's has that name.
    #[test]
    fn the_boot_entry_is_for_the_system_s_own_disk() {
        let boot = r#"{"name":"/dev/sda1","type":"part","fstype":"vfat","uuid":"ABCD-1234","partuuid":"c09e-01","size":"1G"}"#;
        let copy = format!(r#"[{{"name":"/dev/sda","type":"disk","size":"40G","children":[{boot}]}},"#);
        let copied = [&["root"][..], &["root", "var"]].map(|open| apart(open).replacen('[', &copy, 1));
        let alone = [&["root"][..], &["root", "var"]].map(apart);
        for (states, spec) in [(copied, "UUID=ABCD-1234"), (alone, "/dev/disk/by-id/virtio-x-part1")] {
            let mut f = with_apart(&states, &["yes", "yes", "no", "no", "no"]);
            f.files[0].1 = APART.replace("UUID=ABCD-1234", spec);
            f.files.push((spec.into(), String::new()));
            f.links.push((spec.into(), "/dev/vda1".into()));
            f.efibootmgr = listed("c09e-01");
            assert_eq!(go(&mut f, &["--device", "/dev/vda2"]), 0, "{:#?}", f.out);
            assert!(f.acts().iter().any(|a| a.contains("efibootmgr -q -c -d /dev/vda -p 1 ")), "{spec}: {:#?}", f.out);
            assert!(f.said("systemd-boot is repaired") && !f.acts().iter().any(|a| a.contains("/dev/sda")), "{spec}: {:#?}", f.log);
        }
    }

    /// The other names that a partition can have: by its GPT name, and by a link of udev's that lsblk does not list.
    #[test]
    fn a_var_by_another_of_its_names() {
        let named = |spec: &str, to: &str, there: bool| {
            let s = apart(&["root"])
                .replace(r#""fstype":"crypto_LUKS","uuid":"v-luks""#, r#""fstype":"ext4","uuid":"v","partlabel":"var one""#);
            let answers = ["yes", "yes", "no", "no", "no"];
            let mut f = with_apart(&[s], &answers[usize::from(!there)..]);
            f.files[0].1 = APART.replace("/dev/mapper/labyrinth-var /var btrfs", &format!("{spec} /var ext4"));
            f.files.push((spec.into(), String::new()));
            f.links.push((spec.into(), to.into()));
            assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
            let mounted = f.acts().contains(&format!("run: mount -t ext4 -o noatime /dev/vda3 {ROOT}/var").as_str());
            assert_eq!(mounted, there, "{spec}: {:#?}", f.out);
        };
        named("PARTLABEL=var\\040one", "", true);
        named("/dev/disk/by-partlabel/var\\x20one", "", true);
        for (to, there) in [("/dev/vda3", true), ("/dev/gone", false)] {
            named("/dev/disk/by-id/virtio-x-part3", to, there);
        }
        named("/dev/vg/var", "/dev/vda3", true);
    }

    /// The key: where systemd looks for one that the crypttab does not name, a part of a file, and no way out of the system by a link.
    #[test]
    fn the_key_of_a_partition_is_the_system_s_own_file() {
        let own = "/etc/cryptsetup-keys.d/labyrinth-var.key";
        let run = |line: &str, link: Option<(&str, &str)>| {
            let mut f = with_apart(&[&["root"][..], &["root", "var"]].map(apart), &["yes", "yes", "no", "no", "no", "no"]);
            f.files.last_mut().unwrap().1 = CRYPTTAB.replace(own, line);
            f.files.push((format!("{ROOT}/root/var.key"), String::new()));
            f.links.extend(link.map(|(from, to)| (from.to_string(), to.to_string())));
            assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
            let open = f.acts().iter().find(|a| a.contains("--key-file")).map(|a| a.replace(ROOT, "ROOT"));
            open.map(|a| a.strip_prefix("run: cryptsetup open --key-file ").unwrap().to_string())
        };
        let plain = Some(format!("ROOT{own} /dev/vda3 labyrinth-var"));
        for line in [own, "none", "-", "", "none luks,discard"] {
            assert_eq!(run(line, None), plain, "{line}");
        }
        let part = run(&format!("{own} luks,keyfile-size=512,keyfile-offset=8"), None);
        assert_eq!(part, Some(format!("ROOT{own} --keyfile-size 512 --keyfile-offset 8 /dev/vda3 labyrinth-var")));
        assert_eq!(run(own, Some((own, "/root/var.key"))), Some("ROOT/root/var.key /dev/vda3 labyrinth-var".into()), "a link inside it");
        for nothing in ["/dev/watchdog", "", "/root/gone.key"] {
            assert_eq!(run(own, Some((own, nothing))), None, "{nothing}");
        }
        // the folder that it is mounted on is found in the same way
        let mut f = with_apart(&[apart(&["root", "var", "srv"])], &["yes", "no", "yes", "no"]);
        f.links.extend([("/srv", "/data/srv"), ("/var", "")].map(|(from, to)| (from.to_string(), to.to_string())));
        assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
        assert!(f.acts().contains(&mounted("/dev/mapper/labyrinth-srv", "data/srv").as_str()), "{:#?}", f.log);
        assert!(f.said("The system has no folder /var: not mounted") && f.said("Be careful: pacman's database"), "{:#?}", f.out);
    }

    /// A line marked noauto is none that the repair may pass over in silence: the folder on / is not what the system has there.
    #[test]
    fn a_var_that_is_not_mounted_at_the_start_counts() {
        for (opts, device, repaired) in
            [("noauto,x-systemd.automount", "v-luks", true), ("noauto", "v-luks", true), ("noauto", "gone", false)]
        {
            let answers = ["yes", "yes", "no", "no", "no"];
            let mut f = with_apart(&[&["root"][..], &["root", "var"]].map(apart), &answers[usize::from(!repaired)..]);
            f.files[0].1 = APART.replace("/var btrfs noatime", &format!("/var btrfs {opts}"));
            f.files.last_mut().unwrap().1 = CRYPTTAB.replace("UUID=v-luks", &format!("UUID={device}"));
            assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
            assert_eq!(
                (f.said("systemd-boot is repaired"), f.said("The boot loader wasn't repaired")),
                (repaired, !repaired),
                "{:#?}",
                f.out
            );
            // the shell has it, too, or says that it has not
            f = with_apart(&[&["root"][..], &["root", "srv"], &["root", "srv", "var"]].map(apart), &["no", "no", "yes", "no"]);
            f.files[0].1 = APART.replace("/var btrfs noatime", &format!("/var btrfs {opts}"));
            f.files.last_mut().unwrap().1 = CRYPTTAB.replace("UUID=v-luks", &format!("UUID={device}"));
            assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
            let there = f.acts().iter().any(|a| a.starts_with("run: mount") && a.ends_with(&format!("{ROOT}/var")));
            assert_eq!((there, f.said("Be careful")), (repaired, !repaired), "{opts} {device}: {:#?}", f.out);
        }
    }

    /// Only what the repair needs of /var stops it: a line for something else below /var/lib is none of its business, there or not.
    #[test]
    fn what_else_is_mounted_below_var_lib_does_not_stop_the_repair() {
        let lines = "/data/docker /var/lib/docker none bind 0 0\ntmpfs /var/lib/x tmpfs defaults 0 0\n\
            UUID=gone /var/lib/libvirt/images ext4 nofail 0 2\nUUID=h-luks /var/lib/labyrinth-data btrfs nofail 0 0\n";
        let mut f = with_apart(&[apart(&["root", "var"])], &["yes", "yes", "no", "yes", "no"]);
        f.files[0].1 += lines;
        assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
        assert!(f.said("systemd-boot is repaired") && !f.said("Be careful"), "{:#?}", f.out);
        assert!(!f.acts().iter().any(|a| a.contains("/dev/vdb1")), "{:#?}", f.log);
        for own in ["/var", "/var/lib", "/var/lib/pacman", "/var/lib/pacman/local", "/var/lib/sbctl", "/var/lib/labyrinth/boot"] {
            assert!(its_own(own), "{own}");
        }
        assert!(!["/var/lib/docker", "/var/lib/pacman2", "/var/log", "/", "/home", "/var/library"].into_iter().any(its_own));
    }

    /// A name that another disk may have today is no reason to write to that disk.
    #[test]
    fn a_var_whose_name_is_not_certain_is_left_alone_on_another_disk() {
        let refused = "The boot loader wasn't repaired";
        let second = |fstab: &str, crypttab: &str, open: &[&str]| {
            let mut f = with_apart(&[apart(open)], &["yes", "no", "no", "no"]);
            f.files[0].1 = APART.replace("/dev/mapper/labyrinth-var", fstab);
            f.files.last_mut().unwrap().1 = CRYPTTAB.replace("UUID=v-luks", crypttab);
            assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
            assert!(f.said(refused) && !f.acts().iter().any(|a| a.contains("mount -t btrfs") || a.contains("--key-file")), "{:#?}", f.out);
            f
        };
        let alone = "/var (/dev/vdb1) is on another disk, /dev/vdb: the rescue leaves it alone";
        assert!(second("LABEL=Labyrinth-home-crypt", "UUID=v-luks", &["root"]).said(alone));
        // a counted name, which is not even certain on the system's own disk
        for counted in ["/dev/vdb1", "/dev/vda4"] {
            let said = format!(
                "For /var the system uses {counted}, a name that another partition might have now: the rescue leaves it \
                                alone"
            );
            assert!(second(counted, "UUID=v-luks", &["root"]).said(&said));
            assert!(second("/dev/mapper/labyrinth-var", counted, &["root"]).said(&said));
        }
        // udev's link for the name of an opened disk is no more certain than that name
        for (link, left_alone) in [("dm-name-vg-var", true), ("md-name-any:var", true), ("virtio-second-part1", false)] {
            let spec = format!("/dev/disk/by-id/{link}");
            let mut f = with_apart(&[apart(&["root"])], &["yes", "no", "no", "no", "no"]);
            f.files[0].1 = APART.replace("/dev/mapper/labyrinth-var", &spec);
            f.files.push((spec.clone(), String::new()));
            f.links.push((spec, "/dev/vdb1".into()));
            assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
            assert_eq!((f.said(alone), f.said(refused)), (left_alone, left_alone), "{link}: {:#?}", f.out);
        }
        // what is open under a name is not what this system's crypttab opens as that
        let mut f = with_apart(&[apart(&["root", "home"])], &["yes", "no", "no", "no"]);
        f.files[0].1 = APART.replace("/dev/mapper/labyrinth-var", "/dev/mapper/labyrinth-home");
        f.files.last_mut().unwrap().1 = CRYPTTAB.replace("UUID=h-luks /etc/cryptsetup-keys.d/labyrinth-home.key", "UUID=gone none");
        assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
        assert!(f.said(refused) && f.said("/var (UUID=gone) isn't on your computer"), "{:#?}", f.out);
        assert!(!f.acts().iter().any(|a| a.contains("mount -t btrfs")), "{:#?}", f.log);
    }

    /// One over two disks (a RAID, a btrfs) has one name on both, as a disk and its copy have. The system's own btrfs is always known.
    #[test]
    fn a_var_over_two_disks_is_one() {
        let md = r#"{"name":"/dev/md0","type":"raid1","fstype":"ext4","uuid":"m","size":"9G"}"#;
        let on = |part: &str, kids: &str| {
            format!(r#"{{"name":"{part}","type":"part","fstype":"linux_raid_member","uuid":"raid","size":"9G","children":[{kids}]}}"#)
        };
        let three = format!("{},{}", on("/dev/vda5", md), r#"{"name":"/dev/vda3""#);
        let raid = apart(&["root"]).replacen(r#"{"name":"/dev/vda3""#, &three, 1);
        let raid = raid.replacen(r#"{"name":"/dev/vdb1""#, &format!("{},{}", on("/dev/vdb5", md), r#"{"name":"/dev/vdb1""#), 1);
        let mut f = with_apart(&[raid], &["yes", "yes", "no", "no", "no"]);
        f.files[0].1 = APART.replace("/dev/mapper/labyrinth-var /var btrfs", "UUID=m /var ext4");
        assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
        assert!(f.acts().contains(&format!("run: mount -t ext4 -o noatime /dev/md0 {ROOT}/var").as_str()), "{:#?}", f.out);

        let two = |total: &str, answers: &[&str]| {
            let s = apart(&["root"]).replace(r#""fstype":"crypto_LUKS","uuid":"v-luks""#, r#""fstype":"btrfs","uuid":"two""#);
            let s = s.replace(r#""fstype":"crypto_LUKS","uuid":"h-luks""#, r#""fstype":"btrfs","uuid":"two""#);
            let mut f = with_apart(&[s], answers);
            f.files[0].1 = APART.replace("/dev/mapper/labyrinth-var", "UUID=two");
            f.btrfs = total.into();
            assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
            f
        };
        assert!(two("\tTotal devices 2 FS bytes used 1.00GiB\n", &["1", "yes", "yes", "no", "no", "no"])
            .acts()
            .contains(&mounted("/dev/vda3", "var").as_str()));
        assert!(two("\tTotal devices 1 FS bytes used 1.00GiB\n", &["1", "yes", "no", "no", "no"])
            .said("/var might be on any of /dev/vda3 and /dev/vdb1, which have the same name"));

        // a subvolume of the system's own btrfs, and a copy of the whole disk beside it
        let copy = apart(&["root", "var"]).replace(r#""name":"/dev/vdb1""#, r#""name":"/dev/vdb2""#).replace("h-luks", "b7f3-btrfs-luks");
        for spec in ["UUID=b7f3-btrfs", "/dev/disk/by-uuid/b7f3-btrfs", "/dev/mapper/labyrinth-root"] {
            let mut f = with_apart(std::slice::from_ref(&copy), &["yes", "yes", "no", "no", "no"]);
            f.files[0].1 = APART.replace("/dev/mapper/labyrinth-var", spec);
            assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
            assert!(f.acts().contains(&mounted("/dev/mapper/labyrinth-root", "var").as_str()), "{spec}: {:#?}", f.out);
        }
    }

    /// The system's own / has whatever name its crypttab gives it, and GRUB can be repaired without /var.
    #[test]
    fn a_subvolume_of_the_open_system_needs_no_name() {
        for by in ["PARTLABEL=Labyrinth", "/dev/disk/by-id/x-part2", "/dev/vdb1"] {
            let mut f = with_apart(&[apart(&["root"])], &["yes", "yes", "no", "no", "no"]);
            f.files[0].1 = APART.replace("/dev/mapper/labyrinth-var", "/dev/mapper/labyrinth-root");
            f.files.last_mut().unwrap().1 = CRYPTTAB.replace("UUID=b7f3-btrfs-luks", by);
            assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
            assert!(f.acts().contains(&mounted("/dev/mapper/labyrinth-root", "var").as_str()), "{by}: {:#?}", f.out);
        }
        let mut f = with_apart(&[apart(&["root"])], &["yes", "yes", "no", "no", "no"]);
        f.files.retain(|(name, _)| !name.ends_with(boot::CMDLINE));
        f.files.last_mut().unwrap().1 = CRYPTTAB.replace("UUID=v-luks", "UUID=gone");
        f.misses = v(&["what the empty folder on / makes of it"]);
        assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
        assert!(f.acts().iter().any(|a| a.contains("grub-install")) && !f.said("wasn't repaired"), "{:#?}", f.out);
        assert!(f.said("Can't tell whether the system has Secure Boot keys, because part of it isn't mounted (/var)."), "{:#?}", f.out);
        assert!(f.said("GRUB is repaired") && !f.said("still missing something"), "{:#?}", f.out);
        // (sbctl's older folder is on /, where it can be seen)
        let mut f = with_apart(&[apart(&["root"])], &["yes", "yes", "no", "no", "no"]);
        f.files.retain(|(name, _)| !name.ends_with(boot::CMDLINE));
        f.files.last_mut().unwrap().1 = CRYPTTAB.replace("UUID=v-luks", "UUID=gone");
        f.dirs.push(format!("{ROOT}/usr/share/secureboot/keys"));
        assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
        assert!(
            f.said("The system has sbctl's Secure Boot keys") && !f.said("Can't tell whether the system has Secure Boot keys"),
            "{:#?}",
            f.out
        );
        assert!(
            f.said("Can't check whether each kernel has everything it needs to start, because part of the system isn't mounted (/var)."),
            "{:#?}",
            f.out
        );
    }

    /// Ctrl+C while cryptsetup runs, which opens the disk all the same.
    #[test]
    fn what_ctrl_c_came_too_late_for_is_closed() {
        for (at, closed) in [
            ("cryptsetup open --key-file", vec!["run: cryptsetup close labyrinth-var", UMNT, CLOSE]),
            ("cryptsetup open /dev/vda2", vec![CLOSE]),
            ("mount -t btrfs", vec!["run: umount -R /run/labyrinth-rescue/root/var", "run: cryptsetup close labyrinth-var", UMNT, CLOSE]),
        ] {
            let mut f = with_apart(&[&[][..], &["root"], &["root", "var"]].map(apart), &["yes", "yes"]);
            f.ctrl_c_at = Some(at.into());
            assert_eq!(go(&mut f, &[]), 130, "{:#?}", f.out);
            let acts = f.acts();
            let from = acts.iter().position(|a| a.starts_with(&format!("run: {at}"))).unwrap();
            let after: Vec<&str> = acts[from + 1..].iter().copied().filter(|a| a.starts_with("run: ")).collect();
            assert_eq!(after, closed, "{at}");
        }
    }

    /// One without a key file of the system's (a password at each start) is asked for.
    #[test]
    fn a_var_with_a_password_of_its_own_is_asked_for() {
        let mut f = with_apart(&[&[][..], &["root"], &["root", "var"]].map(apart), &["yes", "yes", "yes", "yes", "no", "no", "no"]);
        f.files.last_mut().unwrap().1 = CRYPTTAB.replace("/etc/cryptsetup-keys.d/labyrinth-var.key", "none");
        f.files.retain(|(name, _)| !name.ends_with("labyrinth-var.key"));
        assert_eq!(go(&mut f, &[]), 0, "{:#?}", f.out);
        assert!(f.said("/var (/dev/vda3) is encrypted, and the system has no key file for it."), "{:#?}", f.out);
        assert!(f.acts().contains(&"run: cryptsetup open /dev/vda3 labyrinth-var") && f.said("systemd-boot is repaired"), "{:#?}", f.out);
    }

    #[test]
    fn what_a_label_says_is_beside_the_system() {
        for beside_it in ["Labyrinth-home-crypt", "Labyrinth_OS-var-crypt", "x-srv-crypt", "x-opt-crypt", "x-swap-crypt", "x-swap12-crypt"]
        {
            assert!(beside(beside_it), "{beside_it}");
        }
        for system in ["Labyrinth-crypt", "home-crypt", "Labyrinth-home", "Labyrinth-homes-crypt", "my-disk-crypt", "", "-crypt"] {
            assert!(!beside(system), "{system}");
        }
        assert_eq!(candidates(&devices(&apart(&[]))).len(), 1);
        assert!(given(&devices(&apart(&[])), "/dev/vda3").is_ok(), "who names one knows it");
    }

    #[test]
    fn a_dry_run_changes_nothing() {
        let mut f = Fake::new(&[luks(false)], &[]);
        f.not_root = true;
        assert_eq!(go(&mut f, &["--dry-run"]), 0);
        assert_eq!(f.log, ["read: lsblk -J -p -o NAME,TYPE,FSTYPE,PARTTYPE,UUID,PARTUUID,LABEL,PARTLABEL,SIZE"], "only lsblk ran");
        for l in [
            "    cryptsetup open /dev/vda2 labyrinth-root",
            "    labyrinth-rollback --device /dev/mapper/labyrinth-root list",
            "    mount -o subvol=@ /dev/mapper/labyrinth-root /run/labyrinth-rescue/root",
            "    fsck.fat -a /dev/vda1",
            "    labyrinth-rollback --device /dev/mapper/labyrinth-root --dry-run undo",
            "    labyrinth-rollback --device /dev/mapper/labyrinth-root --yes undo",
            "    labyrinth-rollback --device /dev/mapper/labyrinth-root --dry-run N",
            "    labyrinth-rollback --device /dev/mapper/labyrinth-root --yes N",
            "    arch-chroot /run/labyrinth-rescue/root",
            "    cryptsetup close labyrinth-root",
            "    systemctl reboot",
        ] {
            assert!(f.out.iter().any(|o| o == l), "{l} in {:#?}", f.out);
        }
        assert!(!f.out.iter().any(|l| l.contains("Type yes or no")), "asks nothing");
        // the repair for each boot loader, exactly: each note once
        let at = |l: &str| f.out.iter().position(|o| o == l).unwrap();
        assert!(f.out[at("    fsck.fat -a /dev/vda1") + 1].starts_with("    (both up to three times, as long as they find something; "));
        let inside = |c: &str| format!("    arch-chroot /run/labyrinth-rescue/root {c}");
        assert_eq!(
            f.out[at("  On systemd-boot:")..at("  On GRUB:")],
            [
                "  On systemd-boot:".to_string(),
                "    mount /dev/vda1 /run/labyrinth-rescue/root/boot".into(),
                "    (the partitions and options the system's /etc/fstab names: the EFI partition at /boot, or a boot partition at /boot and the EFI partition at /efi; on this disk only)".into(),
                "    check that systemd-boot's program is complete, and signed if there are Secure Boot keys (if it isn't signed, sign it)".into(),
                inside("bootctl install --esp-path=/boot --variables=no --random-seed=no --make-entry-directory=no"),
                "    (only if the EFI partition has no other system on it; otherwise systemd-boot's program is copied there the way \
                 bootctl does it, with loader/entries.srel if it's missing)".into(),
                "    check that /boot/EFI/systemd/systemd-bootx64.efi is a copy of /usr/lib/systemd/boot/efi/systemd-bootx64.efi".into(),
                "    (or of its signed copy, systemd-bootx64.efi.signed, if the system has one)".into(),
                inside(r"efibootmgr -q -c -d /dev/vda -p 1 -w -L Labyrinth -l '\EFI\systemd\systemd-bootx64.efi'"),
                "    (only if the firmware has no boot entry that starts systemd-boot from this EFI partition)".into(),
                "    write /boot/loader/loader.conf the way the installer does: the menu hidden, editor no, and the linux-cachyos \
                 kernel's image as the default".into(),
                "    (only if it's missing or empty)".into(),
                inside("labyrinth-boot-keeper preset"),
                inside("depmod VERSION"),
                "    (only for a kernel whose modules aren't listed, because an update was interrupted before that)".into(),
                "    copy each kernel to the place that its preset names, if that copy is missing or belongs to another kernel".into(),
                inside("mkinitcpio -P"),
                inside("sbctl sign-all"),
                "    (only if the system has sbctl's Secure Boot keys)".into(),
                inside("labyrinth-boot-keeper sync"),
                "    umount -R /run/labyrinth-rescue/root/boot".into(),
            ]
        );
        assert_eq!(
            f.out[at("  On GRUB:")..=at("    umount -R /run/labyrinth-rescue/root")],
            [
                "  On GRUB:".to_string(),
                "    mount /dev/vda1 /run/labyrinth-rescue/root/boot/efi".into(),
                "    (the EFI partition and options the system's /etc/fstab names; it must be on this disk)".into(),
                format!("    {}", &INSTALL[5..]),
                format!("    {}", &FALLBACK[5..]),
                "    (only if the EFI partition has no other system on it)".into(),
                format!("    {}", &MENU[5..]),
                "    umount -R /run/labyrinth-rescue/root/boot/efi".into(),
                "    umount -R /run/labyrinth-rescue/root".into(),
            ]
        );
        assert!(!f.out.iter().any(|l| l.contains("--modules=tpm") || l.contains("shim")), "no Secure Boot options for GRUB");

        // already open, given by hand: no open or close in the plan
        let mut f = Fake::new(&[luks(true)], &[]);
        assert_eq!(go(&mut f, &["--dry-run", "--device", "/dev/mapper/labyrinth-root"]), 0);
        assert!(!f.out.iter().any(|l| l.contains("cryptsetup")));
        assert_eq!(f.log.len(), 1);
    }

    /// the installer's /etc/fstab on systemd-boot with the EFI partition at /boot (Erase's layout)
    const FSTAB_SD: &str = "# written by the installer\n\
        UUID=b7f3-btrfs / btrfs compress=zstd:1,noatime,subvol=/@ 0 0\n\
        UUID=b7f3-btrfs /home btrfs compress=zstd:1,noatime,subvol=/@home 0 0\n\
        UUID=ABCD-1234 /boot vfat umask=0077 0 2\n\
        /swap/swapfile none swap defaults 0 0\n";
    /// beside Windows: a boot partition (XBOOTLDR) at /boot, Windows' EFI partition at /efi
    const FSTAB_BESIDE: &str = "UUID=b7f3-btrfs / btrfs compress=zstd:1,noatime,subvol=/@ 0 0\n\
        UUID=B007-0003 /boot vfat umask=0077 0 2\n\
        UUID=ABCD-1234 /efi vfat umask=0077 0 2\n";
    const XBOOTLDR: &str = r#"{"name":"/dev/vda3","type":"part","fstype":"vfat","parttype":"bc13c2ff-59e6-4262-a352-b275fd6f7172","uuid":"B007-0003","partuuid":"0a0b0c0d-03","label":"BOOT","size":"1G"}"#;

    const BOOT_MNT: &str = "run: mount -t vfat -o umask=0077 /dev/vda1 /run/labyrinth-rescue/root/boot";
    const UMNT_BOOT: &str = "run: umount -R /run/labyrinth-rescue/root/boot";
    const PROGRAM: &str = "look at systemd-boot's program";
    /// The system has Secure Boot keys.
    const KEY: &str = "/var/lib/sbctl/keys/db/db.key";
    const BOOTCTL: &str = "run: arch-chroot /run/labyrinth-rescue/root bootctl install --esp-path=/boot --variables=no --random-seed=no --make-entry-directory=no";
    const MKINITCPIO: &str = "run: arch-chroot /run/labyrinth-rescue/root mkinitcpio -P";
    const KEEPER: &str = "run: arch-chroot /run/labyrinth-rescue/root labyrinth-boot-keeper sync";
    const PRESET: &str = "run: arch-chroot /run/labyrinth-rescue/root labyrinth-boot-keeper preset";
    const DEPMOD: &str = "run: arch-chroot /run/labyrinth-rescue/root depmod 6.18.1-2-cachyos";
    const ENTRY: &str = r"run: arch-chroot /run/labyrinth-rescue/root efibootmgr -q -c -d /dev/vda -p 1 -w -L Labyrinth -l '\EFI\systemd\systemd-bootx64.efi'";
    const EFIBOOTMGR: &str = "read: efibootmgr";

    /// A system on systemd-boot (it has /etc/kernel/cmdline) with FSTAB and two kernels, each with its copy in /boot.
    fn sd(lsblk: &[String], answers: &[&str], fstab: &str) -> Fake {
        let mut f = Fake::new(lsblk, answers);
        f.files[0].1 = fstab.to_string();
        f.files.push((format!("{ROOT}{}", boot::CMDLINE), "quiet root=UUID=b7f3-btrfs rootflags=subvol=@ rw\n".into()));
        for (base, version) in [("linux-cachyos", "6.18.1-2-cachyos"), ("linux-cachyos-lts", "6.12.9-1-cachyos-lts")] {
            let (copy, uki) = (boot::copy_on_boot(base), boot::main_uki("labyrinth", base));
            f.files.extend([&copy, &uki].map(|file| (format!("{ROOT}{file}"), String::new())));
            let (base, version) = (base.into(), version.into());
            f.kernels.push(Kernel { base, version, copy: Some(copy), uki: Some(uki), listed: true, unsigned: false, cut: false });
        }
        let esp = boot::esp_in(fstab);
        f.files.push((format!("{ROOT}{esp}/loader/loader.conf"), boot::loader_conf("labyrinth")));
        f.files.push((format!("{ROOT}{esp}/loader/entries.srel"), "type1\n".into()));
        f
    }

    /// efibootmgr's list (efibootmgr 18): Windows' boot manager, and an entry that starts systemd-boot from the EFI partition
    /// with PARTUUID
    fn listed(partuuid: &str) -> String {
        format!(
            "BootCurrent: 0001\nTimeout: 1 seconds\nBootOrder: 0001,0000\n\
             Boot0000* Windows Boot Manager\tHD(1,GPT,0a0b0c0d-01,0x800,0x32000)/\\EFI\\Microsoft\\Boot\\bootmgfw.efi\n\
             Boot0001* Labyrinth\tHD(1,GPT,{partuuid},0x800,0x32000)/\\EFI\\systemd\\systemd-bootx64.efi\n"
        )
    }

    /// An encrypted system on systemd-boot with its EFI partition at /boot and Secure Boot set up, after loader.conf, a kernel's
    /// copy and the firmware's entry were lost (the entry the firmware lists starts systemd-boot from another disk's EFI
    /// partition): everything inside the system, in the installer's order.
    #[test]
    fn systemd_boot_repaired_on_its_own_efi_partition() {
        let mut f = sd(&[luks(false), luks(true)], &["yes", "yes", "yes", "no", "no", "no"], FSTAB_SD);
        f.files.retain(|(p, _)| !p.ends_with("/loader/loader.conf") && !p.ends_with("/vmlinuz-linux-cachyos-lts"));
        f.files.push((format!("{ROOT}{KEY}"), "a key".into()));
        f.names.push((format!("{ROOT}/boot/EFI"), v(&["BOOT", "systemd", "Linux"])));
        f.efibootmgr = listed("6a7b8c9d-01");
        assert_eq!(go(&mut f, &[]), 0);
        assert_eq!(
            f.log,
            seq(&[
                &["read: lsblk -J -p -o NAME,TYPE,FSTYPE,PARTTYPE,UUID,PARTUUID,LABEL,PARTLABEL,SIZE", OPEN, "read: udevadm settle"],
                &["read: lsblk -J -p -o NAME,TYPE,FSTYPE,PARTTYPE,UUID,PARTUUID,LABEL,PARTLABEL,SIZE", LOOK, COPY, LIST],
                &DIRS,
                &[MNT, CHECK, BOOT_MNT, EFIBOOTMGR, PROGRAM, BOOTCTL, ENTRY],
                &["write /run/labyrinth-rescue/root/boot/loader/loader.conf", PRESET],
                &["copy /run/labyrinth-rescue/root/usr/lib/modules/6.12.9-1-cachyos-lts/vmlinuz /run/labyrinth-rescue/root/boot/vmlinuz-linux-cachyos-lts"],
                &[MKINITCPIO, SIGN, KEEPER, UMNT_BOOT, UMNT],
                &RMDIRS,
                &[CLOSE],
            ])
        );
        for l in [
            "The system starts through systemd-boot.",
            "    check that /boot/EFI/systemd/systemd-bootx64.efi is a copy of /usr/lib/systemd/boot/efi/systemd-bootx64.efi.signed",
            "  doing: write /boot/loader/loader.conf the way the installer does",
            "  doing: copy /usr/lib/modules/6.12.9-1-cachyos-lts/vmlinuz to /boot/vmlinuz-linux-cachyos-lts",
            "The system has Secure Boot keys (/var/lib/sbctl/keys), so what your computer starts is signed with them, inside the system.",
            "    check that systemd-boot's program is complete, and signed",
            "  doing: check that systemd-boot's program is complete, and signed",
            "    signed systemd-boot",
            "systemd-boot is repaired: its program is on the EFI partition, and the startup images of linux-cachyos and linux-cachyos-lts \
             are built again and in its menu.",
        ] {
            assert!(f.said(l), "{l} in {:#?}", f.out);
        }
        assert!(f.said(&format!("    {}", &KEEPER[5..])), "shown before the question");
        assert!(!f.said("GRUB") && !f.log.iter().any(|l| l.contains("grub")));
    }

    const AGAIN: &str = "Secure Boot on again";

    /// LAB-141: a system that is signed, on a computer with its keys and Secure Boot off.
    fn off(lsblk: &str, answers: &[&str], fstab: &str) -> Fake {
        let mut f = sd(&[lsblk.to_string()], answers, fstab);
        f.files.push((format!("{ROOT}{KEY}"), "a key".into()));
        f.efibootmgr = listed("0a0b0c0d-01");
        (f.off, f.signed) = (true, true);
        f
    }

    fn ends(f: &Fake, with: &[String]) -> bool {
        f.acts().join("\n").ends_with(&with.join("\n"))
    }

    #[test]
    fn secure_boot_can_be_on_again_after_a_look_at_what_was_done() {
        let mount = MNT.replace("/dev/mapper/labyrinth-root", "/dev/vda2");
        let [root, boot] = [&mount, BOOT_MNT].map(|m| m.replace("subvol=@", "subvol=@,ro").replace("umask=0077", "umask=0077,ro"));
        let look = seq(&[&DIRS, &[&root, &boot, UMNT_BOOT, UMNT], &RMDIRS]);
        // a repair, a rollback and a shell
        for answers in [&["yes", "yes", "no", "no", "no"][..], &["no", "yes", "3", "yes", "no", "no"], &["no", "no", "yes", "no"]] {
            let mut f = off(&plain(), answers, FSTAB_SD);
            assert_eq!(go(&mut f, &[]), 0);
            assert!(f.answers.is_empty() && ends(&f, &look), "{:#?}", f.log);
            let at = |what: &str| f.out.iter().position(|l| l.contains(what)).unwrap();
            let looks = at("Checking whether everything the system starts with is signed");
            // (two lines, and the question: not a word about the mounts)
            assert!(at(AGAIN) == looks + 1 && at("Restart your computer now?") == looks + 3, "{:#?}", f.out);
            assert!(!f.said("Closing what the rescue opened"), "before the question: {:#?}", f.out);
            // the same when that is not so: nothing comes after the look
            let mut f = Fake { signed: false, ..off(&plain(), answers, FSTAB_SD) };
            assert_eq!(go(&mut f, &[]), 0);
            assert!(!f.said(AGAIN) && f.said("Checking whether") && ends(&f, &look), "{:#?}", f.out);
        }
        // the undo of a rollback
        let kept = Some("@broken-2026-12-30-120000".to_string());
        let mut f = Fake { kept, ..off(&plain(), &["no", "yes", "yes", "no", "no", "no"], FSTAB_SD) };
        assert_eq!(go(&mut f, &[]), 0);
        assert!(f.said(AGAIN) && ends(&f, &look), "{:#?}", f.out);
        // nothing was done, also after a no to what was shown: nothing is mounted for it
        for answers in [&["no", "no", "no", "no"][..], &["no", "yes", "3", "no", "no", "no"], &["yes", "no", "no", "no", "no"]] {
            let mut f = off(&plain(), answers, FSTAB_SD);
            assert_eq!(go(&mut f, &[]), 0);
            assert!(!f.said(AGAIN) && !f.said("Checking whether") && f.answers.is_empty(), "{:#?}", f.out);
            assert!(f.log.iter().filter(|l| **l == mount).count() == usize::from(answers[0] == "yes"), "{:#?}", f.log);
        }
    }

    #[test]
    fn what_is_not_known_of_secure_boot_is_not_said() {
        let shell = ["no", "no", "yes", "no"];
        let quiet = |mut f: Fake, mounts: usize| {
            assert_eq!(go(&mut f, &[]), 0);
            assert!(!f.said(AGAIN) && f.answers.is_empty(), "{:#?}", f.out);
            let all = |what: &str| f.log.iter().filter(|l| l.starts_with(what)).count();
            assert_eq!((all("run: mount"), all("run: umount")), (mounts, mounts), "{:#?}", f.log);
        };
        // (the shell mounts /, /home and /boot, and the look / and /boot)
        quiet(Fake { off: false, ..off(&plain(), &shell, FSTAB_SD) }, 3);
        quiet(Fake { misses: vec!["something".into()], ..off(&plain(), &shell, FSTAB_SD) }, 5);
        let without = |file: &str| {
            let mut f = off(&plain(), &shell, FSTAB_SD);
            f.files.retain(|(p, _)| *p != format!("{ROOT}{file}"));
            f
        };
        quiet(without(KEY), 4);
        quiet(without(boot::CMDLINE), 4);
        quiet(Fake { no_fstab: true, ..off(&plain(), &shell, FSTAB_SD) }, 2);
        // no boot partition of its own, and one that is not there
        quiet(off(&plain(), &shell, &FSTAB_SD.replace(" /boot ", " /mnt ")), 4);
        quiet(off(&plain(), &shell, FSTAB_BESIDE), 3);
        // a fault on it, which the look leaves as it is
        let mut f = Fake { fault: Some("EFI"), ..off(&plain(), &shell, FSTAB_SD) };
        f.world.fault.set(true);
        assert_eq!(go(&mut f, &[]), 0);
        assert!(!f.said(AGAIN) && f.said("Checking whether"), "{:#?}", f.out);
        assert!(f.log.iter().rposition(|l| l.contains("fsck")) < f.log.iter().rposition(|l| l.contains("arch-chroot")), "{:#?}", f.log);
        // it has a /var that only a password opens: nobody is asked for it once more
        let var = apart(&["root"]);
        let mut f = off(
            &var,
            &["no", "no", "yes", "no", "no"],
            &APART
                .replace("/dev/mapper/labyrinth-home /home btrfs noatime 0 0\n", "")
                .replace("/dev/mapper/labyrinth-srv /srv btrfs noatime 0 0\n", ""),
        );
        f.files.push((format!("{ROOT}/etc/crypttab"), CRYPTTAB.into()));
        assert_eq!(go(&mut f, &[]), 0);
        assert!(!f.said(AGAIN) && f.answers.is_empty(), "{:#?}", f.out);
        assert_eq!(f.out.iter().filter(|l| l.contains("Open it with its password?")).count(), 1);
        // Ctrl+C in the look: unmounted, and no question any more
        let mut f = off(&plain(), &["no", "yes", "3", "yes", "no", "no"], FSTAB_SD);
        f.ctrl_c_at = Some(BOOT_MNT["run: ".len()..].replace("umask=0077", "umask=0077,ro"));
        assert_eq!(go(&mut f, &[]), 130);
        assert!(ends(&f, &seq(&[&[UMNT_BOOT, UMNT], &RMDIRS])) && !f.said("Restart your computer now?"), "{:#?}", f.log);
    }

    /// The menu's settings as the install leaves them, where the system that is repaired has its EFI partition.
    #[test]
    fn the_menu_s_settings_go_to_the_efi_partition() {
        let t = crate::testutil::TempDir::new();
        let root = t.p("root");
        assert!(loader_conf(&root).unwrap_err().starts_with("loader.conf: the system's ID can't be read: "));
        boot::test_system(&root, "labyrinth", &[]);
        for (fstab, dir) in [(FSTAB_SD, "/boot"), (FSTAB_BESIDE, "/efi")] {
            std::fs::write(format!("{root}/etc/fstab"), fstab).unwrap();
            assert_eq!(loader_conf(&root), Ok((format!("{root}{dir}/loader/loader.conf"), boot::loader_conf("labyrinth"))));
        }
    }

    /// The file check of a start repairs what it can, so it is not made while the file system is mounted. What it could not repair is for
    /// tests/anew.rs.
    #[test]
    fn a_boot_partition_gets_the_file_check_of_a_start_unless_it_is_mounted() {
        for (mounted, code, checks) in [(true, 0, 0), (false, 0, 1), (false, 1, 3)] {
            let mut f = sd(&[luks(false), luks(true)], &["yes", "yes", "yes", "no", "no", "no"], FSTAB_SD);
            f.efibootmgr = listed("0a0b0c0d-01");
            f.fail.push(("fsck.fat".into(), code));
            f.mounted.extend(mounted.then(|| "/dev/vda1".to_string()));
            assert_eq!(go(&mut f, &[]), 0);
            let acts = f.acts();
            let mount = acts.iter().position(|a| *a == BOOT_MNT).unwrap();
            assert_eq!((acts.iter().filter(|a| **a == CHECK).count(), acts[mount - checks..mount] == vec![CHECK; checks]), (checks, true));
            assert_eq!(f.out.iter().filter(|l| *l == "  running: fsck.fat -a /dev/vda1").count(), checks);
            // (a check that ends with 1 each time may leave it sound all the same)
            assert!(!f.said("damage"));
            assert!(f.said("systemd-boot is repaired"), "{:#?}", f.out);
        }
    }

    /// Beside Windows: the boot partition at /boot and Windows' EFI partition at /efi, which also holds Microsoft's folder, so
    /// systemd-boot's program is copied there (never bootctl, which would replace Windows' fallback copy); the firmware's entry
    /// for it on this EFI partition is there already; no keys, nothing signed.
    #[test]
    fn systemd_boot_beside_windows_is_copied_and_its_entry_kept() {
        let mut f = sd(&[tree(&format!("{XBOOTLDR},{PLAIN}"))], &["yes", "yes", "no", "no", "no"], FSTAB_BESIDE);
        f.files.retain(|(p, _)| !p.ends_with("/loader/entries.srel"));
        f.names.push((format!("{ROOT}/efi/EFI"), v(&["Microsoft", "Boot", "systemd"])));
        f.efibootmgr = listed("0A0B0C0D-01");
        assert_eq!(go(&mut f, &[]), 0);
        let r = "/run/labyrinth-rescue/root";
        assert_eq!(
            f.acts(),
            seq(&[
                &["rollback: labyrinth-rollback --device /dev/vda2 list"],
                &DIRS,
                &[&format!("run: mount -o subvol=@ /dev/vda2 {r}")],
                &[
                    "alone: fsck.fat -a /dev/vda3",
                    &format!("run: mount -t vfat -o umask=0077 /dev/vda3 {r}/boot"),
                    CHECK,
                    &format!("run: mount -t vfat -o umask=0077 /dev/vda1 {r}/efi")
                ],
                &[PROGRAM, &format!("copy {r}/usr/lib/systemd/boot/efi/systemd-bootx64.efi {r}/efi/EFI/systemd/systemd-bootx64.efi")],
                &[&format!("write {r}/efi/loader/entries.srel"), PRESET, MKINITCPIO, KEEPER],
                &[&format!("run: umount -R {r}/efi"), UMNT_BOOT, UMNT],
                &RMDIRS,
            ])
        );
        assert!(f.said("the EFI partition also contains Microsoft. bootctl would also replace the firmware's fallback copy"));
        assert!(f.said("The firmware already has a boot entry that starts systemd-boot from /dev/vda1, so it stays as it is."));
        assert!(f.said("systemd-boot is repaired") && !f.said("The system has Secure Boot keys"));
        assert_eq!(f.read_file(&format!("{r}/efi/loader/entries.srel")), "type1\n");
    }

    /// A rollback cut short (or whose putting back failed) leaves the newer kernel's copy in /boot over the system's older
    /// modules: it is written again from the system's own kernel before mkinitcpio reads its version from it.
    /// bootctl takes the signed copy wherever there is one, so what comes onto the EFI partition is compared with that.
    #[test]
    fn a_signed_copy_counts_without_the_keys_to_it() {
        for signed in [false, true] {
            let mut f = sd(&[luks(false), luks(true)], &["yes", "yes", "yes", "no", "no", "no"], FSTAB_SD);
            f.efibootmgr = listed("0a0b0c0d-01");
            if signed {
                f.files.push((format!("{ROOT}{}", boot::PROGRAM_SIGNED), String::new()));
            }
            assert_eq!(go(&mut f, &[]), 0);
            assert_eq!(f.said(&format!("is a copy of {}", boot::PROGRAM_SIGNED)), signed, "{:#?}", f.out);
        }
    }

    #[test]
    fn a_kernel_copy_of_another_kernel_is_written_again() {
        let mut f = sd(&[luks(false), luks(true)], &["yes", "yes", "yes", "no", "no", "no"], FSTAB_SD);
        f.differ.push(format!("{ROOT}/boot/vmlinuz-linux-cachyos"));
        f.efibootmgr = listed("0a0b0c0d-01");
        assert_eq!(go(&mut f, &[]), 0);
        let copy = "copy /run/labyrinth-rescue/root/usr/lib/modules/6.18.1-2-cachyos/vmlinuz /run/labyrinth-rescue/root/boot/vmlinuz-linux-cachyos";
        let (at_copy, at_build) = (f.log.iter().position(|l| l == copy), f.log.iter().position(|l| l == MKINITCPIO));
        assert!(at_copy.is_some() && at_copy < at_build, "{:#?}", f.log);
        assert!(!f.log.iter().any(|l| l.contains("/boot/vmlinuz-linux-cachyos-lts")), "its own kernel's copy stays");
        assert_eq!(f.touched, [format!("{ROOT}/boot/vmlinuz-linux-cachyos-lts")], "and is no newer than its image");
        // one on the root, where the preset has it there; nothing goes to /boot then
        let mut f = sd(&[luks(false), luks(true)], &["yes", "yes", "yes", "no", "no", "no"], FSTAB_SD);
        f.kernels.truncate(1);
        f.kernels[0].version = "7.4".into();
        f.kernels[0].copy = Some("/var/lib/labyrinth/boot/vmlinuz-linux-cachyos".into());
        f.efibootmgr = listed("0a0b0c0d-01");
        assert_eq!(go(&mut f, &[]), 0);
        let copies: Vec<&String> = f.log.iter().filter(|l| l.starts_with("copy ")).collect();
        assert_eq!(copies, [&format!("copy {ROOT}/usr/lib/modules/7.4/vmlinuz {ROOT}/var/lib/labyrinth/boot/vmlinuz-linux-cachyos")]);
    }

    /// A system repaired before the restart that finishes a kernel update, with Arch's kernel-modules-hook: the old version's
    /// folder, which by name comes last, is not the kernel its copy in /boot is written from.
    #[test]
    fn the_kernel_copy_is_the_installed_kernel_s() {
        let t = crate::testutil::TempDir::new();
        let root = t.p("root");
        boot::test_system(&root, "labyrinth", &[("linux-cachyos", "6.18.9-1-cachyos"), ("linux-cachyos", "6.18.10-1-cachyos")]);
        boot::test_installed(&root, "linux-cachyos", "6.18.10-1-cachyos");
        Real.write(&format!("{root}{}", boot::CMDLINE), b"quiet\n").unwrap();
        let kernel = |copy: Option<&str>, uki: Option<&str>, listed| Kernel {
            base: "linux-cachyos".into(),
            version: "6.18.10-1-cachyos".into(),
            copy: copy.map(String::from),
            uki: uki.map(String::from),
            listed,
            unsigned: false,
            cut: false,
        };
        let image = "/boot/EFI/Linux/labyrinth-linux-cachyos.efi";
        let main = Some(image);
        assert_eq!(Real.kernels(&root), [kernel(Some("/var/lib/labyrinth/boot/vmlinuz-linux-cachyos"), main, false)]);
        // (the keeper makes that one and says itself what it could not sign)
        let made = format!("{root}{image}");
        Real.write(&made, &boot::pe::tests::stub()).unwrap();
        assert_eq!(Real.kernels(&root), [kernel(Some("/var/lib/labyrinth/boot/vmlinuz-linux-cachyos"), main, false)]);
        // (one that a cut left half written starts nothing, whoever makes it)
        let half = boot::pe::tests::stub();
        Real.write(&made, &half[..half.len() / 2]).unwrap();
        assert_eq!(Real.kernels(&root).iter().map(|k| (k.cut, k.unsigned)).collect::<Vec<_>>(), [(true, false)]);
        fs::remove_file(&made).unwrap();
        // where the preset names it, and none where it names a version
        let preset = |text: &str| boot::write_synced(&at_presets(&root), text.as_bytes(), 0o644).unwrap();
        fs::create_dir_all(format!("{root}{}", boot::PRESETS)).unwrap();
        preset(&boot::test_earlier_preset("labyrinth", "linux-cachyos"));
        assert_eq!(Real.kernels(&root), [kernel(Some("/boot/vmlinuz-linux-cachyos"), main, false)]);
        preset("ALL_kver=6.18.10-1-cachyos\n");
        assert_eq!(Real.kernels(&root), [kernel(None, None, false)]);
        // an image of somebody's own preset, before and after a person has signed it
        let (mine, mut image) = ("/boot/EFI/Linux/mine.efi", boot::pe::tests::stub());
        preset(&format!("ALL_kver=6.18.10-1-cachyos\ndefault_uki={mine}\n"));
        Real.write(&format!("{root}{mine}"), &image).unwrap();
        assert_eq!(Real.kernels(&root), [Kernel { unsigned: true, ..kernel(None, Some(mine), false) }]);
        boot::pe::tests::sign(&mut image);
        Real.write(&format!("{root}{mine}"), &image).unwrap();
        assert_eq!(Real.kernels(&root), [kernel(None, Some(mine), false)]);
        // one that mkinitcpio left half written, and what sbctl would sign
        let list = r#"{"/boot/EFI/Linux/mine.efi":{"file":"/boot/EFI/Linux/mine.efi"},"/gone.efi":{"file":"/gone.efi"}}"#;
        Real.write(&format!("{root}{}", sbctl::FILES_JSON), list.as_bytes()).unwrap();
        assert_eq!(Real.signs(&root), [(mine.into(), false), ("/gone.efi".into(), false)]);
        Real.write(&format!("{root}{mine}"), &image[..image.len() / 2]).unwrap();
        assert!(Real.kernels(&root)[0].cut);
        assert_eq!(Real.signs(&root), [(mine.into(), true), ("/gone.efi".into(), false)]);
        // A signed copy stays where its program is cut short, and one that is not there is not made. The one of a whole program is made
        // anew, which only goes in /run: here it is said why not, and nothing is left behind.
        let why = format!("{mine}.signed, the signed copy of {mine}, couldn't be made again: {root}.signed/unsigned.efi isn't in /run");
        for (program, there, said) in
            [(&image[..image.len() / 2], true, vec![]), (&image[..], true, vec![why]), (&image[..], false, vec![])]
        {
            let (list, copy) = (format!(r#"{{"m":{{"file":"{mine}","output_file":"{mine}.signed"}}}}"#), format!("{root}{mine}.signed"));
            Real.write(&format!("{root}{}", sbctl::FILES_JSON), list.as_bytes()).unwrap();
            Real.write(&format!("{root}{mine}"), program).unwrap();
            if there {
                fs::write(&copy, "as it was").unwrap();
            } else {
                fs::remove_file(&copy).unwrap();
            }
            assert_eq!(Real.copies_anew(&root), said);
            assert!(!sh::exists(&format!("{root}.signed")));
            assert_eq!(fs::read(&copy).ok(), there.then(|| b"as it was".to_vec()));
        }
        fs::remove_file(format!("{root}{mine}")).unwrap();
        assert_eq!(Real.kernels(&root), [kernel(None, Some(mine), false)], "one that is not there is neither unsigned nor cut short");
        preset("ALL_kver=6.18.10-1-cachyos\n");
        // its modules are listed when depmod came to its end, and a file that a power cut left empty is none
        let list = |file: &str, text: &str| fs::write(format!("{root}/usr/lib/modules/6.18.10-1-cachyos/modules.{file}"), text).unwrap();
        for (file, text, done) in [("dep", "a.ko:\n", false), ("devname", "", false), ("devname", "# nodes\n", true), ("dep", "", false)] {
            list(file, text);
            assert_eq!(Real.kernels(&root)[0].listed, done, "{file} {text}");
        }
        // nor one that a full disk cut short, beside the last file of the time before
        let folder = "usr/lib/modules/6.18.10-1-cachyos";
        let files = ["pkgbase", "vmlinuz", "kernel/a.ko.zst", "kernel/b.ko.zst"].map(|f| format!("{folder}/{f}\n")).concat();
        fs::write(format!("{root}/var/lib/pacman/local/linux-cachyos-6.18.10-1-cachyos/files"), format!("%FILES%\n{files}\n")).unwrap();
        fs::create_dir_all(format!("{root}/{folder}/kernel")).unwrap();
        for module in ["a", "b"] {
            fs::write(format!("{root}/{folder}/kernel/{module}.ko.zst"), "").unwrap();
        }
        for (text, done) in [("kernel/a.ko.zst:\nkernel/b.ko.z", false), ("kernel/a.ko.zst:\nkernel/b.ko.zst:\n", true)] {
            list("dep", text);
            assert_eq!(Real.kernels(&root)[0].listed, done, "{text}");
        }
        fs::remove_file(format!("{root}/etc/os-release")).unwrap();
        assert_eq!(Real.kernels(&root).len(), 1, "whatever the system's ID is");
    }

    /// Without the lists no image is built: the one that is there may still start.
    #[test]
    fn modules_that_cannot_be_listed_stop_the_repair() {
        for (kernel, code, why) in [
            (0, 1, "that failed (exit code 1), so the steps after it weren't run"),
            (0, 0, "that failed (the modules of linux-cachyos still aren't listed in /usr/lib/modules/6.18.1-2-cachyos: "),
            (1, 0, "that failed (the modules of linux-cachyos-lts still aren't listed in /usr/lib/modules/6.12.9-1-cachyos-lts: "),
        ] {
            let mut f = sd(&[plain()], &["yes", "yes", "no", "no", "no"], FSTAB_SD);
            f.kernels[kernel].listed = false;
            f.differ = vec![format!("{ROOT}/boot/vmlinuz-linux-cachyos-lts")];
            (f.fail, f.read_only) = (vec![(DEPMOD[5..].into(), code)], code == 0);
            assert_eq!(go(&mut f, &[]), 0);
            assert!(f.said(why) && !f.said("repaired"), "{:#?}", f.out);
            assert_eq!(f.log.iter().filter(|l| l.contains(" depmod ")).count(), 1);
            let after = [MKINITCPIO, KEEPER, "copy "];
            assert!(!f.log.iter().any(|l| after.iter().any(|a| l.starts_with(a))), "{:#?}", f.log);
        }
    }

    /// An update cut short after a kernel was unpacked: mkinitcpio would leave an image without modules where the menu starts it.
    #[test]
    fn modules_that_are_not_listed_are_listed_first() {
        let cut = || {
            let mut f = sd(&[plain()], &["yes", "yes", "no", "no", "no"], FSTAB_SD);
            f.efibootmgr = listed("0a0b0c0d-01");
            f.kernels[0].listed = false;
            f.files.retain(|(p, _)| !p.contains("/boot/vmlinuz-"));
            f
        };
        let copy = |v: &str, base: &str| format!("copy {ROOT}/usr/lib/modules/{v}/vmlinuz {ROOT}/boot/vmlinuz-{base}");
        let copies = [copy("6.18.1-2-cachyos", "linux-cachyos"), copy("6.12.9-1-cachyos-lts", "linux-cachyos-lts")];
        let mut f = cut();
        assert_eq!(go(&mut f, &[]), 0);
        let from = f.log.iter().position(|l| l == PRESET).unwrap();
        assert_eq!(f.log[from..from + 5], seq(&[&[PRESET, DEPMOD, &copies[0], &copies[1], MKINITCPIO]]));
        assert!(f.said("systemd-boot is repaired"));
        // all of it is shown before the question
        let mut f = cut();
        f.answers = ["yes", "no", "no", "no", "no"].map(String::from).into();
        assert_eq!(go(&mut f, &[]), 0);
        let from = f.out.iter().position(|l| l.ends_with(&PRESET[5..])).unwrap();
        let shown = [&PRESET[5..], &DEPMOD[5..], &Step::Kernels.shown(), &MKINITCPIO[5..]].map(|l| format!("    {l}"));
        assert_eq!(f.out[from..from + 4], shown);
        assert!(!f.acts().contains(&DEPMOD));
        // no image is made without the lists, nor after Ctrl+C in a copy
        let mut f = cut();
        f.fail.push((DEPMOD[5..].into(), 1));
        assert_eq!(go(&mut f, &[]), 0);
        assert!(!f.acts().contains(&MKINITCPIO) && f.said("that failed (exit code 1), so the steps after it weren't run"));
        let mut f = cut();
        f.ctrl_c_at = Some("copy ".into());
        assert_eq!((go(&mut f, &[]), f.acts().contains(&MKINITCPIO)), (130, false));
    }

    /// The steps can all end well and leave a system that does not start: it says so, with either loader.
    #[test]
    fn a_repaired_system_that_misses_something_is_not_called_repaired() {
        let miss = "linux-cachyos: /usr/lib/modules/6.18.1-2-cachyos/vmlinuz is missing";
        for (grub, name) in [(true, "GRUB is repaired"), (false, "systemd-boot is repaired")] {
            for misses in [vec![], vec![miss.to_string()]] {
                let mut f = sd(&[plain()], &["yes", "yes", "no", "no", "no"], FSTAB_SD);
                if grub {
                    f = Fake::new(&[plain()], &["yes", "yes", "no", "no", "no"]);
                }
                f.misses = misses;
                assert_eq!(go(&mut f, &[]), 0);
                let (whole, says_what) = (f.misses.is_empty(), f.said(&format!("    {miss}")) && f.said("The rollback step can take"));
                assert_eq!((f.said(name), says_what), (whole, !whole), "{name}");
            }
        }
        // only the kernels that are in the menu are named, and one there must be
        let mut f = sd(&[plain()], &["yes", "yes", "no", "no", "no"], FSTAB_SD);
        f.files.retain(|(p, _)| !p.ends_with("/labyrinth-linux-cachyos.efi"));
        f.kernels.push(Kernel { base: "linux-zen".into(), uki: None, ..f.kernels[0].clone() });
        assert_eq!(go(&mut f, &[]), 0);
        assert!(f.said("and the startup images of linux-cachyos-lts are built again and in its menu."), "{:#?}", f.out);
        let mut f = sd(&[plain()], &["yes", "yes", "no", "no", "no"], FSTAB_SD);
        f.files.retain(|(p, _)| !p.contains("/EFI/Linux/"));
        assert_eq!(go(&mut f, &[]), 0);
        assert!(!f.said("systemd-boot is repaired") && f.said("    the boot menu has no startup image of an installed kernel"));
    }

    #[test]
    fn real_files_are_compared_and_copied_whole() {
        let t = crate::testutil::TempDir::new();
        let (a, b, to) = (t.p("a"), t.p("b"), t.p("no/such/folder/c"));
        fs::write(&a, vec![1u8; 5000]).unwrap();
        fs::write(&b, vec![2u8; 5000]).unwrap();
        assert!(!Real.same(&a, &b), "of one length");
        assert!(Real.copy(&a, &to).is_ok() && Real.same(&a, &to));
        let date = || fs::metadata(&to).unwrap().modified().unwrap();
        fs::File::options().write(true).open(&to).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
        Real.touch(&to);
        assert!(date().elapsed().is_ok_and(|e| e.as_secs() < 600) && Real.same(&a, &to));
        // a system that has no kernel misses it
        boot::test_system(&t.p("root"), "labyrinth", &[]);
        fs::create_dir_all(t.p("root/usr/share/libalpm/hooks")).unwrap();
        fs::write(t.p("root/usr/share/libalpm/hooks/90-mkinitcpio-install.hook"), "").unwrap();
        assert_eq!(Real.misses(&t.p("root")), ["linux-cachyos: /usr/lib/modules has no kernel"]);
    }

    fn at_presets(root: &str) -> String {
        format!("{root}{}/linux-cachyos.preset", boot::PRESETS)
    }

    /// A loader.conf that holds nothing (a damaged FAT file system can leave it so) would leave systemd-boot on its own defaults,
    /// the command-line editor among them: it is written again, as a missing one is.
    #[test]
    fn an_empty_loader_conf_is_written_again() {
        for text in ["", "\n \n", "\0\0\0\0"] {
            let mut f = sd(&[luks(false), luks(true)], &["yes", "yes", "yes", "no", "no", "no"], FSTAB_SD);
            f.files.retain(|(p, _)| !p.ends_with("/loader/loader.conf"));
            f.files.push((format!("{ROOT}/boot/loader/loader.conf"), text.into()));
            f.efibootmgr = listed("0a0b0c0d-01");
            assert_eq!(go(&mut f, &[]), 0);
            assert!(f.log.contains(&"write /run/labyrinth-rescue/root/boot/loader/loader.conf".to_string()), "{text:?}: {:#?}", f.log);
        }
        let mut f = sd(&[luks(false), luks(true)], &["yes", "yes", "yes", "no", "no", "no"], FSTAB_SD);
        f.efibootmgr = listed("0a0b0c0d-01");
        assert_eq!(go(&mut f, &[]), 0);
        assert!(!f.log.iter().any(|l| l.ends_with("/loader/loader.conf")), "one with its lines stays");
    }

    #[test]
    fn systemd_boot_s_steps() {
        let steps = |r: &SdBoot| r.steps().iter().map(Step::shown).collect::<Vec<_>>();
        // an EFI partition at /efi with no other system, beside a boot partition: bootctl names both
        let r = SdBoot { esp: "/efi".into(), ..SdBoot::default() };
        assert_eq!(
            steps(&r),
            [
                "check that systemd-boot's program is complete, and signed if there are Secure Boot keys (if it isn't signed, sign it)",
                "arch-chroot /run/labyrinth-rescue/root bootctl install --esp-path=/efi --boot-path=/boot --variables=no --random-seed=no --make-entry-directory=no",
                "check that /efi/EFI/systemd/systemd-bootx64.efi is a copy of /usr/lib/systemd/boot/efi/systemd-bootx64.efi",
                "arch-chroot /run/labyrinth-rescue/root labyrinth-boot-keeper preset",
                "copy each kernel to the place that its preset names, if that copy is missing or belongs to another kernel",
                "arch-chroot /run/labyrinth-rescue/root mkinitcpio -P",
                "arch-chroot /run/labyrinth-rescue/root labyrinth-boot-keeper sync",
            ]
        );
        // another system there, the signed copy, every file missing, Secure Boot's keys, no entry in the firmware
        let r = SdBoot {
            esp: "/boot".into(),
            others: v(&["Microsoft"]),
            signed: true,
            srel: true,
            conf: true,
            keys: true,
            entry: Some(("/dev/nvme0n1".into(), "1".into())),
            unlisted: v(&["7.4", "6.18"]),
        };
        assert_eq!(
            r.steps(),
            [
                Step::Program,
                Step::Copy(boot::PROGRAM_SIGNED.into(), "/boot/EFI/systemd/systemd-bootx64.efi".into()),
                Step::Write("/boot/loader/entries.srel".into(), "type1\n".into()),
                Step::Same("/boot/EFI/systemd/systemd-bootx64.efi".into(), boot::PROGRAM_SIGNED.into()),
                // as soon as the program it names is in place, so no later failure keeps it from being written
                Step::Run(inside(&["efibootmgr", "-q", "-c", "-d", "/dev/nvme0n1", "-p", "1", "-w", "-L", "Labyrinth", "-l", ENTRY_FILE])),
                Step::LoaderConf("/boot/loader/loader.conf".into()),
                Step::Run(inside(&["labyrinth-boot-keeper", "preset"])),
                Step::Run(inside(&["depmod", "7.4"])),
                Step::Run(inside(&["depmod", "6.18"])),
                Step::Kernels,
                Step::Run(inside(&["mkinitcpio", "-P"])),
                Step::Run(inside(&["sbctl", "sign-all"])),
                Step::Run(inside(&["labyrinth-boot-keeper", "sync"])),
            ]
        );
        assert!(!r.steps().iter().any(|s| s.program() == Some("bootctl")));
    }

    #[test]
    fn the_firmware_s_entry_names_this_efi_partition() {
        assert!(entry_listed(&listed("0a0b0c0d-01"), "0a0b0c0d-01"));
        assert!(
            entry_listed(&listed("0A0B0C0D-01").replace(r"systemd\systemd-bootx64.efi", r"SYSTEMD\SYSTEMD-BOOTX64.EFI"), "0a0b0c0d-01"),
            "without case"
        );
        assert!(!entry_listed(&listed("6a7b8c9d-01"), "0a0b0c0d-01"), "systemd-boot from another EFI partition");
        assert!(!entry_listed(&listed("0a0b0c0d-01"), ""), "an unknown partition");
        assert!(!entry_listed("BootOrder: 0001 0a0b0c0d-01 \\EFI\\systemd\\systemd-bootx64.efi\n", "0a0b0c0d-01"), "only Boot#### lines");
        assert!(!entry_listed("Boot0003* Labyrinth\tHD(1,GPT,0a0b0c0d-01)/\\EFI\\Labyrinth\\grubx64.efi\n", "0a0b0c0d-01"), "GRUB's");
        assert_eq!(part_number("/dev/vda1").as_deref(), Some("1"));
        assert_eq!(part_number("/dev/nvme0n1p12").as_deref(), Some("12"));
        assert_eq!(part_number("/dev/sda"), None);
    }

    /// sign-all exits 1 (a file in sbctl's list is gone): the keeper still follows, and the session does not end with a plain
    /// "repaired". The keeper's failure and the firmware entry's are notes too. After a failed mkinitcpio the rest runs, and it is not a
    /// plain "repaired" either. A bootctl that did nothing or a failed copy stops what follows, but the firmware's entry was written
    /// before it.
    #[test]
    fn systemd_boot_s_failures() {
        let go_sd = |fail: Option<(&str, i32)>, edit: &dyn Fn(&mut Fake)| {
            let mut f = sd(&[plain()], &["yes", "yes", "no", "no", "no"], FSTAB_SD);
            f.files.push((format!("{ROOT}{KEY}"), "a key".into()));
            if let Some((c, code)) = fail {
                f.fail.push((c.to_string(), code));
            }
            edit(&mut f);
            assert_eq!(go(&mut f, &[]), 0, "the session goes on to the next question");
            f
        };
        let after = |f: &Fake, l: &str| f.acts().into_iter().skip_while(|a| *a != l).skip(1).map(str::to_string).collect::<Vec<_>>();
        let f = go_sd(Some((&SIGN[5..], 1)), &|_| {});
        assert_eq!(after(&f, SIGN), [KEEPER, UMNT_BOOT, UMNT, RMDIRS[0], RMDIRS[1]]);
        assert!(f.said(&format!("sbctl couldn't sign every file in its list (exit code 1{GONE}); continuing")));
        assert!(f.said("didn't sign every file") && !f.said("systemd-boot is repaired"), "{:#?}", f.out);

        let f = go_sd(Some((&KEEPER[5..], 1)), &|_| {});
        assert_eq!(after(&f, KEEPER), [UMNT_BOOT, UMNT, RMDIRS[0], RMDIRS[1]]);
        assert!(f.said("couldn't make all of the boot menu's entries for restore points") && f.said("systemd-boot is repaired"));

        // the firmware's entry that cannot be written is said; the images are built and the summary comes all the same
        let f = go_sd(Some((&ENTRY[5..], 1)), &|_| {});
        assert_eq!(after(&f, ENTRY), [PRESET, MKINITCPIO, SIGN, KEEPER, UMNT_BOOT, UMNT, RMDIRS[0], RMDIRS[1]]);
        assert!(f.said("  couldn't write the firmware's boot entry (exit code 1); continuing"));
        assert!(f.said("systemd-boot is repaired") && f.said("The firmware has no boot entry for systemd-boot on this EFI partition"));

        // in a chroot bootctl may exit 0 having done nothing
        let f = go_sd(None, &|f| f.differ.push(format!("{ROOT}/boot/EFI/systemd/systemd-bootx64.efi")));
        assert_eq!(after(&f, BOOTCTL), [UMNT_BOOT, UMNT, RMDIRS[0], RMDIRS[1]]);
        assert!(f.said(
            "that failed (/boot/EFI/systemd/systemd-bootx64.efi is missing, or isn't a copy of /usr/lib/systemd/boot/efi/systemd-bootx64.efi.signed)"
        ));
        assert!(!f.said("systemd-boot is repaired"));

        // what the system has of it would start nothing: the one on the EFI partition stays, and the rest is done
        for others in [&["BOOT", "systemd", "Linux"][..], &["Microsoft", "systemd"]] {
            let f = go_sd(None, &|f| {
                f.program = Some("systemd-boot is damaged");
                f.differ.push(format!("{ROOT}/boot/EFI/systemd/systemd-bootx64.efi"));
                f.names.push((format!("{ROOT}/boot/EFI"), v(others)));
            });
            assert_eq!(after(&f, PROGRAM), [ENTRY, PRESET, MKINITCPIO, SIGN, KEEPER, UMNT_BOOT, UMNT, RMDIRS[0], RMDIRS[1]]);
            assert!(f.said("  systemd-boot on the EFI partition stays as it is (systemd-boot is damaged); continuing"));
            let end = "systemd-boot on the EFI partition wasn't changed, and the startup images of linux-cachyos and linux-cachyos-lts \
                       are built again and in its menu. If your computer doesn't start with this systemd-boot, install it again";
            assert!(f.said(end) && f.said("(`pacman -S systemd`)") && !f.said("systemd-boot is repaired"), "{:#?}", f.out);
        }
        // the package helps only where the program is damaged; and mkinitcpio can fail as well
        let f = go_sd(Some((&MKINITCPIO[5..], 1)), &|f| f.program = Some("systemd-boot isn't signed with the Secure Boot keys"));
        assert_eq!(after(&f, MKINITCPIO)[..2], [SIGN, KEEPER]);
        let end = "systemd-boot on the EFI partition wasn't changed, and the startup images of linux-cachyos and linux-cachyos-lts are in \
                   its menu. But mkinitcpio ended with an error (exit code 1): see its messages above";
        assert!(f.said(end) && !f.said("pacman -S systemd") && !f.said("systemd-boot is repaired"), "{:#?}", f.out);
        let f = go_sd(None, &|f| (f.program, f.misses) = (Some("systemd-boot is damaged"), v(&["no modules"])));
        assert!(f.said("systemd-boot on the EFI partition wasn't changed, but the system is still missing something"));
        assert!(!f.said("The boot loader is written again"), "{:#?}", f.out);

        // systemd-boot's program is new: it is signed all the same
        let (mine, by_hand) = ("/boot/EFI/Linux/labyrinth-linux-cachyos-lts.efi", "isn't signed, and nothing here signs it");
        for (code, theirs) in [(1, false), (1, true), (0, true)] {
            let f = go_sd(Some((&MKINITCPIO[5..], code)), &|f| f.kernels[1].unsigned = theirs);
            assert_eq!(after(&f, MKINITCPIO), [SIGN, KEEPER, UMNT_BOOT, UMNT, RMDIRS[0], RMDIRS[1]]);
            assert_eq!(f.said("  mkinitcpio ended with an error (exit code 1); continuing"), code == 1);
            assert_eq!(f.said("in its menu. But mkinitcpio ended with an error (exit code 1): see its messages above"), code == 1);
            assert_eq!(f.said("systemd-boot is repaired"), code == 0, "{:#?}", f.out);
            // (with Secure Boot off an image of somebody's own preset starts as it is)
            assert_eq!(f.said(&format!("{mine} {by_hand}")) && f.said(&format!("`sbctl sign {mine}`")), theirs);
            assert!(!f.said(&format!("/boot/EFI/Linux/labyrinth-linux-cachyos.efi {by_hand}")));
        }

        // mkinitcpio left half an image of somebody's own preset, which sbctl's list names: the others are signed, and that one is named
        let one = |file: &str| format!("run: arch-chroot /run/labyrinth-rescue/root sbctl sign {file}");
        let (loader, cut) = ("/boot/EFI/systemd/systemd-bootx64.efi", " is incomplete: it doesn't start, and it must not be signed");
        for code in [0, 1] {
            let f = go_sd(Some((&MKINITCPIO[5..], code)), &|f| {
                f.half = true;
                f.signs = [(mine, false), (loader, false), ("/boot/EFI/BOOT/BOOTX64.EFI", false)].map(|(f, cut)| (f.into(), cut)).into();
            });
            assert_eq!(f.done_before, MKINITCPIO, "a damaged signed copy would stop these as well");
            let signed = [one(loader), one("/boot/EFI/BOOT/BOOTX64.EFI")];
            assert_eq!(after(&f, MKINITCPIO)[..3], [&signed[..], &[KEEPER.into()]].concat());
            assert!(!f.acts().iter().any(|a| *a == SIGN || *a == one(mine)), "{:#?}", f.log);
            assert!(
                f.said(&format!("couldn't sign every file in its list ({mine} is incomplete and stays as it is); continuing")),
                "{:#?}",
                f.out
            );
            assert!(!f.said("sbctl remove-file"), "none of them is gone: {:#?}", f.out);
            // (what mkinitcpio said weighs more than what is not signed)
            assert_eq!(f.said("in its menu. But mkinitcpio ended with an error (exit code 1)"), code == 1, "{:#?}", f.out);
            assert!(f.said(&format!("{mine}{cut}")) && !f.said(by_hand) && !f.said("systemd-boot is repaired"), "{:#?}", f.out);
        }
        // (and when it is in nobody's list)
        let f = go_sd(None, &|f| f.kernels[1].cut = true);
        assert!(f.said("but not all of them start:") && f.said(&format!("{mine}{cut}")) && !f.said("systemd-boot is repaired"));
        // One of the list is gone: that is not to be cut short, and the ones after it are signed all the same.
        let f = go_sd(Some((&one("/boot/gone.efi")[5..], 1)), &|f| {
            f.signs = [(mine, true), ("/boot/gone.efi", false), (loader, false)].map(|(f, cut)| (f.into(), cut)).into();
        });
        assert_eq!(after(&f, MKINITCPIO)[..3], [one("/boot/gone.efi"), one(loader), KEEPER.into()]);
        assert!(f.said(&format!("({mine} is incomplete and stays as it is, exit code 1{GONE})")), "{:#?}", f.out);
        assert!(!f.said("/boot/gone.efi is incomplete"), "{:#?}", f.out);
        // A signed copy that could not be made anew: sbctl may crash on it, and takes nothing with it.
        let program = "/usr/lib/fwupd/efi/fwupdx64.efi";
        let f = go_sd(Some((&one(program)[5..], 2)), &|f| {
            f.old_copies = vec![format!("{program}.signed: no room")];
            f.signs = vec![(program.into(), false), (loader.into(), false)];
        });
        assert_eq!(after(&f, MKINITCPIO)[..3], [one(program), one(loader), KEEPER.into()]);
        assert_eq!(f.done_before, MKINITCPIO, "before anything is signed");
        assert!(f.said(&format!("  {program}.signed: no room")) && f.said(&format!("exit code 2{OLD_COPY}")), "{:#?}", f.out);
        assert!(!f.said("sbctl remove-file"), "none of them is gone: {:#?}", f.out);
        // one of the others is not signed either; and one that is in nobody's list is named too
        let f = go_sd(Some((&one(loader)[5..], 1)), &|f| f.signs = vec![(mine.into(), true), (loader.into(), false)]);
        assert!(f.said(&format!("({mine} is incomplete and stays as it is, exit code 1{GONE})")), "{:#?}", f.out);
        let f = go_sd(Some((&MKINITCPIO[5..], 1)), &|f| (f.kernels[1].unsigned, f.kernels[1].cut) = (true, true));
        assert_eq!(after(&f, MKINITCPIO)[..2], [SIGN, KEEPER]);
        assert!(f.said(&format!("{mine}{cut}")) && !f.said(by_hand), "{:#?}", f.out);

        // a keeper that is not there (127) keeps nobody from the presets that are; what a kernel misses without one is said at the end
        let f = go_sd(Some((&PRESET[5..], 127)), &|_| {});
        assert_eq!(after(&f, PRESET), [MKINITCPIO, SIGN, KEEPER, UMNT_BOOT, UMNT, RMDIRS[0], RMDIRS[1]]);
        assert!(f.said("  couldn't make sure that every kernel has its preset (exit code 127); continuing"));
        assert!(f.said("systemd-boot is repaired"));

        let f = go_sd(Some(("copy /run/labyrinth-rescue/root/usr/lib/modules/", 1)), &|f| {
            f.files.retain(|(p, _)| !p.ends_with("vmlinuz-linux-cachyos"))
        });
        assert!(!f.acts().contains(&MKINITCPIO) && f.said("that failed (/run/labyrinth-rescue/root/boot/vmlinuz-linux-cachyos: no room)"));

        // the older layout (keys in /usr/share/secureboot/keys) was not set up by the installer: nothing signed
        let f = go_sd(None, &|f| {
            f.files.retain(|(p, _)| !p.ends_with(KEY));
            f.dirs.push(format!("{ROOT}/usr/share/secureboot/keys"));
        });
        assert!(f.acts().contains(&MKINITCPIO) && !f.acts().contains(&SIGN));
        // a key without content is none
        let f = go_sd(None, &|f| f.files.iter_mut().filter(|(p, _)| p.ends_with(KEY)).for_each(|(_, key)| key.clear()));
        assert!(f.acts().contains(&MKINITCPIO) && !f.acts().contains(&SIGN));

        // without the keys nothing is said of a missing signature
        let f = go_sd(Some((&MKINITCPIO[5..], 1)), &|f| {
            f.files.retain(|(p, _)| !p.ends_with(KEY));
            f.kernels[1].unsigned = true;
        });
        assert!(f.said("  mkinitcpio ended with an error (exit code 1); continuing"), "{:#?}", f.out);
        assert!(!f.said(by_hand) && !f.said("didn't sign"), "{:#?}", f.out);
    }

    /// The look at what the system has of systemd-boot is made with its keys, and what it says can be typed inside the system.
    #[test]
    fn the_look_at_systemd_boot_has_the_system_s_keys() {
        let t = crate::testutil::TempDir::new();
        let root = t.p("root");
        fs::create_dir_all(&root).unwrap();
        assert!(Real.program(&root).unwrap_err().contains(" is damaged: `pacman -S systemd` restores it"));
        // with Secure Boot on, and keys that the firmware does not have, nothing is signed again
        for (path, data) in [(boot::SECURE_BOOT, &[6, 0, 0, 0, 1][..]), (sbctl::FIRMWARE_DB, b"another one")] {
            Real.write(&boot::at(&root, path), data).unwrap();
        }
        sbctl::tests::keys(&root, b"this one");
        for (key, asks) in [("", false), ("a key", true)] {
            Real.write(&boot::at(&root, KEY), key.as_bytes()).unwrap();
            assert_eq!(Real.program(&root).unwrap_err() == sbctl::NOT_ENROLLED, asks, "{key:?}");
        }
    }

    /// The boot partitions as the system's /etc/fstab names them: a boot partition must be there beside an EFI partition at
    /// /efi; without a line for /boot on Erase's layout this disk's EFI partition goes there; a "/" at a mount point's end
    /// does not count.
    #[test]
    fn systemd_boot_s_partitions() {
        let mut f =
            sd(&[plain()], &["yes", "no", "no", "no"], "UUID=b7f3-btrfs / btrfs subvol=/@ 0 0\nUUID=ABCD-1234 /efi vfat umask=0077 0 2\n");
        assert_eq!(go(&mut f, &[]), 0);
        assert!(f.said("names its EFI partition at /efi but no boot partition at /boot"));
        assert!(!f.log.iter().any(|l| l.contains("vfat") || l.contains("bootctl")), "{:?}", f.log);

        let mut f = sd(&[plain()], &["yes", "no", "no", "no", "no"], "UUID=b7f3-btrfs / btrfs subvol=/@ 0 0\n");
        assert_eq!(go(&mut f, &[]), 0);
        assert!(f.said("The system's /etc/fstab doesn't name an EFI partition; this disk's is /dev/vda1."));
        assert!(f.acts().contains(&"run: mount -t vfat -o umask=0077 /dev/vda1 /run/labyrinth-rescue/root/boot"));
        assert!(f.said("    arch-chroot /run/labyrinth-rescue/root bootctl install --esp-path=/boot --variables=no"));

        let fstab = FSTAB_BESIDE.replace(" /efi ", " /efi/ ").replace(" /boot ", " /boot/ ");
        let mut f = sd(&[tree(&format!("{XBOOTLDR},{PLAIN}"))], &["yes", "no", "no", "no", "no"], &fstab);
        assert_eq!(go(&mut f, &[]), 0);
        let mounts: Vec<&str> = f.acts().into_iter().filter(|a| a.contains("mount -t vfat")).collect();
        assert_eq!(
            mounts,
            [
                "run: mount -t vfat -o umask=0077 /dev/vda3 /run/labyrinth-rescue/root/boot",
                "run: mount -t vfat -o umask=0077 /dev/vda1 /run/labyrinth-rescue/root/efi"
            ]
        );
        assert!(f.said("on its EFI partition (/efi)") && f.said("--esp-path=/efi --boot-path=/boot"));
    }

    #[test]
    fn cleaned_up_on_every_way_out() {
        // Ctrl+C while grub-install runs: unmounted, closed, 130
        let mut f = Fake::new(&[luks(false), luks(true)], &["yes", "yes", "yes"]);
        f.ctrl_c_at = Some(INSTALL[5..].to_string());
        assert_eq!(go(&mut f, &[]), 130);
        assert_eq!(f.acts(), seq(&[&[OPEN, LIST], &DIRS, &[MNT, CHECK, ESP_MNT, INSTALL, UMNT_ESP, UMNT], &RMDIRS, &[CLOSE]]));

        // Ctrl+C at a question: closed, 130
        let mut f = Fake::new(&[luks(false), luks(true)], &["yes", "^C"]);
        assert_eq!(go(&mut f, &[]), 130);
        assert_eq!(f.acts(), [OPEN, LIST, CLOSE]);
        assert!(!f.said("Press Enter"));
        // on the rescue console: then it waits for Enter (the service starts it again)
        let mut f = Fake::new(&[luks(false), luks(true)], &["yes", "^C", ""]);
        assert_eq!(go(&mut f, &["--console"]), 130);
        assert_eq!((f.acts(), f.answers.len()), (vec![OPEN, LIST, CLOSE], 0));
        assert!(f.out.last().is_some_and(|l| l.starts_with("Press Enter to start the rescue again")));

        // Ctrl+C at the password prompt: nothing was opened, nothing to close
        let mut f = Fake::new(&[luks(false)], &["yes"]);
        f.ctrl_c_at = Some(OPEN[5..].to_string());
        f.fail.push((OPEN[5..].to_string(), 1));
        assert_eq!(go(&mut f, &[]), 130);
        assert_eq!(f.acts(), [OPEN]);

        // the end of input in the middle of the GRUB step's question: unmounted, closed, 1
        let mut f = Fake::new(&[luks(false), luks(true)], &["yes", "yes"]);
        assert_eq!(go(&mut f, &[]), 1);
        assert_eq!(f.acts(), seq(&[&[OPEN, LIST], &DIRS, &[MNT, CHECK, ESP_MNT, UMNT_ESP, UMNT], &RMDIRS, &[CLOSE]]));

        // a wrong password, tried again, then given up: nothing open
        let mut f = Fake::new(&[luks(false)], &["yes", "yes", "no"]);
        f.fail.push((OPEN[5..].to_string(), 2));
        assert_eq!(go(&mut f, &[]), 1);
        assert_eq!(f.acts(), [OPEN, OPEN]);

        // restart at the end: after everything is closed
        let mut f = Fake::new(&[luks(false), luks(true)], &["yes", "no", "no", "no", "yes"]);
        assert_eq!(go(&mut f, &[]), 0);
        assert_eq!(f.acts(), [OPEN, LIST, CLOSE, "run: systemctl reboot"]);

        // Ctrl+C while the file check of the boot partition runs, which it does not reach: that ends, and nothing comes after it
        let mut f = sd(&[luks(false), luks(true)], &["yes", "yes"], FSTAB_SD);
        f.ctrl_c_at = Some(CHECK["alone: ".len()..].to_string());
        assert_eq!(go(&mut f, &[]), 130);
        assert_eq!(f.acts(), seq(&[&[OPEN, LIST], &DIRS, &[MNT, CHECK, UMNT], &RMDIRS, &[CLOSE]]));

        // Ctrl+C while mkinitcpio runs on systemd-boot: nothing after it, unmounted, closed, 130
        let mut f = sd(&[luks(false), luks(true)], &["yes", "yes", "yes"], FSTAB_SD);
        f.ctrl_c_at = Some(MKINITCPIO[5..].to_string());
        assert_eq!(go(&mut f, &[]), 130);
        assert_eq!(
            f.acts(),
            seq(&[
                &[OPEN, LIST],
                &DIRS,
                &[MNT, CHECK, BOOT_MNT, PROGRAM, BOOTCTL, ENTRY, PRESET, MKINITCPIO, UMNT_BOOT, UMNT],
                &RMDIRS,
                &[CLOSE]
            ])
        );
    }

    /// LAB-278: one that an install kept has its owner's label or none, and is in the list beside the system itself.
    #[test]
    fn the_list_says_what_an_encrypted_partition_may_be() {
        let line = "An encrypted one might also be a /home, /var, /srv, or /opt that was kept when the system was installed.";
        let other = |fstype: &str, label: &str| {
            PLAIN
                .replace("vda2", "vda3")
                .replace("b7f3", "77aa")
                .replace("\"btrfs\"", &format!("\"{fstype}\""))
                .replace("\"label\":null", label)
        };
        for (part, listed, said) in [
            (other("crypto_LUKS", r#""label":"my own""#), true, true),
            (other("crypto_LUKS", r#""label":null"#), true, true),
            (other("btrfs", r#""label":null"#), true, false),
            (other("crypto_LUKS", r#""label":"Labyrinth-home-crypt""#), false, false),
        ] {
            let mut f = Fake::new(&[tree(&format!("{PLAIN},{part}"))], &["", "", "", "", "", ""]);
            go(&mut f, &[]);
            assert_eq!((f.said("Found more than one partition"), f.said(line)), (listed, said), "{part}: {:#?}", f.out);
        }
    }

    #[test]
    fn choosing_and_refusing() {
        // two disks with a system each: asked which
        let second = r#"{"name":"/dev/nvme0n1","type":"disk","fstype":null,"size":"1T","children":[
            {"name":"/dev/nvme0n1p2","type":"part","fstype":"btrfs","uuid":"n","size":"900G"}]}"#;
        let two = plain().replacen(r#"{"blockdevices":["#, &format!(r#"{{"blockdevices":[{second},"#), 1);
        let mut f = Fake::new(std::slice::from_ref(&two), &["7", "2", "no", "no", "no", "no"]);
        assert_eq!(go(&mut f, &[]), 0);
        assert_eq!(f.acts(), ["rollback: labyrinth-rollback --device /dev/vda2 list"]);
        assert!(f.said("  1. /dev/nvme0n1p2 (900G, btrfs, on the disk /dev/nvme0n1)") && f.said("Type a number from 1 to 2."));
        // a dry run does not ask: it says to name one
        let mut f = Fake::new(&[two], &[]);
        assert_eq!(go(&mut f, &["--dry-run"]), 1);
        assert!(f.said("name the right one with --device"));

        // not root: nothing runs
        let mut f = Fake::new(&[plain()], &[]);
        f.not_root = true;
        assert_eq!(go(&mut f, &[]), 1);
        assert!(f.log.is_empty() && f.said("needs root"));

        // no to opening the encrypted partition: nothing runs
        let mut f = Fake::new(&[luks(false)], &["no"]);
        assert_eq!(go(&mut f, &[]), 1);
        assert!(f.acts().is_empty());

        // nothing that could be the system
        let mut f = Fake::new(&[r#"{"blockdevices":[]}"#.to_string()], &[]);
        assert_eq!(go(&mut f, &[]), 1);
        assert!(f.said("found 0 partitions"));

        let mut f = Fake::new(&[plain()], &[]);
        assert_eq!(go(&mut f, &["--bogus"]), 2);
        assert_eq!(go(&mut f, &["--device"]), 2);
        assert_eq!(go(&mut f, &["--help"]), 0);
        assert!(f.log.is_empty());
    }

    // ---- a hibernated system (LAB-146)

    fn image() -> Looked {
        let place = hibernation::Place::File("/x".into());
        Looked { found: Found::Image("the swap file /swap/swapfile".into(), place), in_use: false }
    }

    #[test]
    fn a_hibernated_system_is_left_alone_until_its_image_is_discarded_on_purpose() {
        // no: nothing runs but the opening and the closing
        let mut f = Fake::new(&[luks(false), luks(true)], &["yes", ""]);
        f.hibernated = [image()].into();
        assert_eq!(go(&mut f, &[]), 1);
        assert_eq!(f.acts(), [OPEN, CLOSE]);
        assert!(f.said("Start your computer normally once and shut it down") && f.said("nothing was changed"), "{:#?}", f.out);
        // yes: discarded, looked at again, and then the session goes on
        let mut f = Fake::new(&[luks(false), luks(true)], &["yes", "yes", "no", "no", "no", "no"]);
        f.hibernated = [image()].into();
        assert_eq!(go(&mut f, &[]), 0);
        assert_eq!(f.acts(), [OPEN, "discard /dev/mapper/labyrinth-root", LIST, CLOSE]);
        assert_eq!(f.log.iter().filter(|l| *l == LOOK).count(), 2);
        // it could not be: nothing else runs
        let mut f = Fake::new(&[luks(false), luks(true)], &["yes", "yes"]);
        f.hibernated = [image()].into();
        f.discard_fails = true;
        assert_eq!(go(&mut f, &[]), 1);
        assert_eq!(f.acts(), [OPEN, "discard /dev/mapper/labyrinth-root", CLOSE]);
    }

    fn unknown() -> Looked {
        Looked { found: Found::Unknown("the swap partition UUID=5a is encrypted".into()), in_use: false }
    }

    #[test]
    fn a_no_after_a_discard_never_says_that_nothing_was_changed() {
        // the second look finds a swap that cannot be checked, or an image in another one
        for second in [unknown(), image()] {
            let mut f = Fake::new(&[luks(false), luks(true)], &["yes", "yes", "no"]);
            f.hibernated = [image(), second].into();
            assert_eq!(go(&mut f, &[]), 1);
            assert_eq!(f.acts(), [OPEN, "discard /dev/mapper/labyrinth-root", CLOSE]);
            assert!(f.said("the image was discarded, and nothing else was changed") && !f.said("nothing was changed"), "{:#?}", f.out);
        }
    }

    #[test]
    fn a_swap_that_cannot_be_checked_is_said_and_asked_about() {
        let mut f = Fake::new(&[luks(false), luks(true)], &["yes", "no"]);
        f.hibernated = [unknown()].into();
        assert_eq!(go(&mut f, &[]), 1);
        assert_eq!(f.acts(), [OPEN, CLOSE]);
        assert!(
            f.said("can't check whether the system on /dev/mapper/labyrinth-root is hibernated: the swap partition UUID=5a is encrypted"),
            "{:#?}",
            f.out
        );
        // it was shut down: the session goes on, and the rollback is told
        let mut f = Fake::new(&[luks(false), luks(true)], &["yes", "yes", "no", "yes", "7", "yes", "no", "no"]);
        f.hibernated = [unknown()].into();
        assert_eq!(go(&mut f, &[]), 0);
        assert!(
            f.acts().contains(&"rollback: labyrinth-rollback --device /dev/mapper/labyrinth-root --yes 7 --swap-unchecked"),
            "{:#?}",
            f.log
        );
        // and so is an undo
        let mut f = Fake::new(&[luks(false), luks(true)], &["yes", "yes", "no", "yes", "yes", "no", "no", "no"]);
        (f.hibernated, f.kept) = ([unknown()].into(), Some("@broken-1".into()));
        assert_eq!(go(&mut f, &[]), 0);
        let undo = "rollback: labyrinth-rollback --device /dev/mapper/labyrinth-root --yes undo --swap-unchecked";
        assert!(f.acts().contains(&undo), "{:#?}", f.log);
    }
}
