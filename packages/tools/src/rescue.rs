//! labyrinth-rescue: an installed Labyrinth OS put right from the Labyrinth USB stick when it no longer starts (LAB-12). The
//! boot menu's Rescue entries start it on the first console (labyrinth-rescue.service, live medium only); `sudo labyrinth-rescue`
//! starts it in a terminal. A guided session in plain lines, which a screen reader reads as they come (nothing is drawn on the
//! screen): it finds the installed system's partition and opens it when it is encrypted, shows the snapshots, repairs GRUB as
//! the installer installed it, rolls back to a snapshot and opens a shell inside the system. Every step is shown before it runs
//! and asked with yes or no; what it mounted and opened is unmounted and closed on every way out, Ctrl+C included.
//! `--dry-run` prints the commands and runs none (only lsblk, which reads). Its help is src/doc/labyrinth-rescue.txt, the guide
//! docs/RESCUE.md.
//!
//! The snapshots and the rollback are labyrinth-rollback's own code (rollback.rs, called in this process with `--device`): its
//! `list`, then `--dry-run N` for the plan and `--yes N` after the rescue's own yes. GRUB is installed as Yggdrasil's installer
//! (yggdrasil-install-system) installs it, which is UEFI only: `grub-install --target=x86_64-efi --efi-directory=/boot/efi
//! --bootloader-id=Labyrinth --recheck`, the firmware's fallback copy (`--removable`) when the EFI partition holds no other
//! system, then `grub-mkconfig`; all of it inside the system (arch-chroot), so its own GRUB, settings and modules are used. A
//! system with sbctl (/usr/bin/sbctl) and its keys (/var/lib/sbctl/keys), which the installer makes when it sets Secure Boot
//! up, gets the same grub-install lines with `--disable-shim-lock --modules=tpm` added
//! as the installer wrote them (under Secure Boot GRUB refuses its modules and the kernel unless its `tpm` module takes them,
//! so it needs the TPM switched on), and `sbctl sign-all` after them; its fallback copy is written only when sbctl's list
//! (files.json) names it. sign-all exits 1 when a file in sbctl's list is gone (a removed kernel): the menu is then still
//! written, and the session says the signing was not complete. The stick itself starts only with Secure Boot off.
//! Everything that touches a disk goes through `Sys`, so the tests run the whole session against a fake.

use crate::sbctl;
use crate::sh::{self, Io};
use serde_json::Value;
use std::fs;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

pub const DOC: &str = include_str!("doc/labyrinth-rescue.txt");
/// GRUB's folder on the EFI partition and its firmware boot entry's label: the installer's (the OS's name in
/// labyrinth-installer.conf, `name = Labyrinth`)
pub const LOADER_ID: &str = "Labyrinth";
/// The name the installer gives the opened encrypted root (Yggdrasil's installer: the OS's ID and "-root"), so that the system
/// seen from inside is as it sees itself when it starts
pub const MAPPER: &str = "labyrinth-root";
const BASE: &str = "/run/labyrinth-rescue";
/// Where the installed system is mounted for the GRUB repair and the shell
pub const ROOT: &str = "/run/labyrinth-rescue/root";
/// GPT's type of an EFI system partition, as lsblk writes it
const ESP_TYPE: &str = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";
/// The fallback copy the installer records in sbctl's list (sbctl.rs) when it writes and signs one
const FALLBACK_FILE: &str = "/boot/efi/EFI/BOOT/BOOTX64.EFI";
pub const LSBLK: [&str; 5] = ["lsblk", "-J", "-p", "-o", "NAME,TYPE,FSTYPE,PARTTYPE,UUID,PARTUUID,LABEL,SIZE"];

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
    devs.iter().filter(|d| d.kind == "part" && !medium.contains(&d.disk.as_str())).filter_map(|d| target_of(devs, d)).collect()
}

/// The partition given with --device: a btrfs or encrypted partition, or an opened encrypted one with btrfs inside.
pub fn given(devs: &[Dev], name: &str) -> Result<Target, String> {
    let d = devs.iter().find(|d| d.name == name).ok_or(format!("{name} is not a device lsblk -p lists"))?;
    if medium(devs).contains(&d.disk.as_str()) {
        return Err(format!("{name} is on the medium this runs from"));
    }
    if d.kind == "crypt" {
        if d.fstype != "btrfs" {
            return Err(format!("{name} does not hold btrfs"));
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

/// The file systems in an fstab, without swap and those marked noauto.
pub fn fstab(text: &str) -> Vec<Entry> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 3 || f[0].starts_with('#') || !f[1].starts_with('/') || f[2] == "swap" {
                return None;
            }
            let opts = f.get(3).copied().unwrap_or("defaults");
            if opts.split(',').any(|o| o == "noauto") {
                return None;
            }
            Some(Entry { spec: f[0].to_string(), dir: f[1].to_string(), fstype: f[2].to_string(), opts: opts.to_string() })
        })
        .collect()
}

/// The device an fstab line names (UUID=, PARTUUID=, LABEL= or a path).
pub fn resolve<'a>(devs: &'a [Dev], spec: &str) -> Option<&'a Dev> {
    let unq = |s: &str| s.trim_matches('"').to_string();
    let (key, val) = match spec.split_once('=') {
        Some((k, v)) if ["UUID", "PARTUUID", "LABEL"].contains(&k) => (k, unq(v)),
        _ => ("", unq(spec)),
    };
    devs.iter().find(|d| match key {
        "UUID" => d.uuid.eq_ignore_ascii_case(&val),
        "PARTUUID" => d.partuuid.eq_ignore_ascii_case(&val),
        "LABEL" => d.label == val,
        _ => d.name == val,
    })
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

fn rollback_args(dev: &str, rest: &[&str]) -> Vec<String> {
    let mut a = v(&["labyrinth-rollback", "--device", dev]);
    a.extend(v(rest));
    a
}

/// GRUB written again inside the system mounted at ROOT, as the installer wrote it: its own copy, the firmware's fallback copy
/// (`fallback`), sbctl's signatures (`sbctl`: only for what its own list names), then the menu. With `sbctl` both copies are
/// built for Secure Boot (`--disable-shim-lock --modules=tpm`, as yggdrasil-install-system does), so that GRUB starts with
/// Secure Boot on; the signatures come after them, since grub-install writes new files.
pub fn grub_commands(fallback: bool, sbctl: bool) -> Vec<Vec<String>> {
    let inside = |a: &[&str]| -> Vec<String> {
        let mut c = v(&["arch-chroot", ROOT]);
        c.extend(v(a));
        c
    };
    let id = format!("--bootloader-id={LOADER_ID}");
    let secure: &[&str] = if sbctl { &["--disable-shim-lock", "--modules=tpm"] } else { &[] };
    let install = |rest: &[&str]| {
        let mut a = vec!["grub-install", "--target=x86_64-efi", "--efi-directory=/boot/efi"];
        a.extend(rest);
        a.extend(secure);
        inside(&a)
    };
    let mut c = vec![install(&[&id, "--recheck"])];
    if fallback {
        c.push(install(&["--removable"]));
    }
    if sbctl {
        c.push(inside(&["sbctl", "sign-all"]));
    }
    c.push(inside(&["grub-mkconfig", "-o", "/boot/grub/grub.cfg"]));
    c
}

// ---- what the session needs of the computer

pub trait Sys {
    /// a program that only reads (lsblk, udevadm settle): its exit code and output; also run in a dry run
    fn read(&mut self, argv: &[String]) -> (i32, String);
    /// a program that may change something, on the console (cryptsetup asks for the password there; the shell): its exit code
    fn run(&mut self, argv: &[String]) -> i32;
    /// labyrinth-rollback with these arguments (argv[0] its name), in this process: its exit code
    fn rollback(&mut self, argv: &[String]) -> i32;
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
    /// a file's text, empty when it cannot be read
    fn read_file(&self, p: &str) -> String;
    /// the names in a folder
    fn names(&self, dir: &str) -> Vec<String>;
    fn mkdir(&mut self, p: &str) -> bool;
    fn rmdir(&mut self, p: &str);
    /// Ctrl+C (or SIGTERM, SIGHUP, SIGQUIT) came since the start or the last forget
    fn interrupted(&self) -> bool;
    fn forget_interrupt(&mut self);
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
    reboot: bool,
}

impl Session<'_> {
    fn say(&mut self, l: &str) {
        self.sys.say(l);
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
        loop {
            match self.answer(&format!("{q} Type yes or no: "))?.to_ascii_lowercase().as_str() {
                "yes" => return Ok(true),
                "no" | "n" | "" => return Ok(false),
                _ => self.say("Please type yes or no."),
            }
        }
    }

    fn show(&mut self, argv: &[String]) {
        self.say(&format!("    {}", shown(argv)));
    }

    /// A command shown as it starts, then run; Ctrl+C during it stops the session.
    fn exec(&mut self, argv: &[String]) -> Res<i32> {
        self.say(&format!("  running: {}", shown(argv)));
        let code = self.sys.run(argv);
        self.check()?;
        Ok(code)
    }

    fn rollback(&mut self, dev: &str, rest: &[&str]) -> Res<i32> {
        let a = rollback_args(dev, rest);
        self.say(&format!("  running: {}", shown(&a)));
        let code = self.sys.rollback(&a);
        self.check()?;
        Ok(code)
    }

    fn dir(&mut self, p: &str) -> Res<()> {
        if !self.sys.is_dir(p) {
            if !self.sys.mkdir(p) {
                return self.die(&format!("could not make the folder {p}"));
            }
            self.undo.push(Undo::Rmdir(p.to_string()));
        }
        Ok(())
    }

    /// A mount (its folder last); unmounted again when the step or the session ends.
    fn mount(&mut self, argv: Vec<String>) -> Res<bool> {
        let code = self.exec(&argv)?;
        if code == 0 {
            self.undo.push(Undo::Umount(argv.last().cloned().unwrap_or_default()));
        } else {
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
            return self.die("needs root: run it with sudo (--dry-run shows what it would do)");
        }
        self.say("Labyrinth rescue: puts an installed Labyrinth OS right when it no longer starts.");
        if !self.dry {
            self.say("Each step is shown before it runs and asked with yes or no; nothing is changed without a yes.");
            self.say("Ctrl+C stops at any time; what the rescue mounted and opened is then unmounted and closed.");
        }
        self.devs = self.lsblk();
        let t = self.choose()?;
        if self.dry {
            self.plan(&t);
            return Ok(());
        }
        let dev = self.unlock(&t)?;
        self.say(&format!("Looking at {dev} (read-only): Labyrinth's layout and its snapshots."));
        let snapshots = self.rollback(&dev, &["list"])? == 0;
        if !snapshots {
            self.say("labyrinth-rollback could not read the snapshots there (see above), so this session offers no rollback.");
        }
        if self.yes("Repair GRUB, the boot menu? It is installed again as the installer installed it, on this disk only.")? {
            let mark = self.undo.len();
            let r = self.grub(&t, &dev);
            self.unwind(mark);
            r?;
        }
        if snapshots && self.yes("Roll the system back to one of the snapshots?")? {
            self.roll_back(&dev)?;
        }
        if self.yes("Open a shell inside the installed system?")? {
            let mark = self.undo.len();
            let r = self.shell(&t, &dev);
            self.unwind(mark);
            r?;
        }
        self.reboot = self.yes("Restart the computer now? Take the USB stick out when the screen goes dark.")?;
        Ok(())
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
                "found {} partitions that may hold the installed system, btrfs or encrypted ({list}); say which with --device",
                c.len()
            ));
        }
        self.say("Found more than one partition that may hold the installed system:");
        for (k, t) in c.iter().enumerate() {
            self.sys.say(&format!("  {}. {}", k + 1, t.shown()));
        }
        loop {
            let a = self.answer("Which one? Type its number (Enter alone stops): ")?;
            if a.is_empty() {
                return self.die("stopped; nothing was changed");
            }
            match a.parse::<usize>() {
                Ok(n) if (1..=c.len()).contains(&n) => return Ok(c.remove(n - 1)),
                _ => self.say(&format!("A number from 1 to {}.", c.len())),
            }
        }
    }

    /// The btrfs device: the encrypted partition opened first (cryptsetup asks for the password on the console).
    fn unlock(&mut self, t: &Target) -> Res<String> {
        if !t.luks {
            return Ok(t.part.clone());
        }
        if let Some(o) = &t.open {
            self.say(&format!("{} is open already as {o}: the rescue uses it and leaves it open.", t.part));
            return Ok(o.clone());
        }
        let cmd = open_cmd(&t.part);
        self.say(&format!("{} is encrypted. Opening it asks for the disk password, the one GRUB asks for at each start:", t.part));
        self.show(&cmd);
        if !self.yes("Open it?")? {
            return self.die("the rescue needs it open; stopped, nothing was changed");
        }
        while self.exec(&cmd)? != 0 {
            if !self.yes("It did not open. Try again?")? {
                return self.die("stopped; nothing was changed");
            }
        }
        self.undo.push(Undo::Close(MAPPER.to_string()));
        // the opened partition's file system as the kernel sees it (the system's /etc/fstab names it by its UUID)
        self.sys.read(&v(&["udevadm", "settle"]));
        self.devs = self.lsblk();
        Ok(format!("/dev/mapper/{MAPPER}"))
    }

    /// The installed system (@) mounted at ROOT.
    fn mount_root(&mut self, dev: &str) -> Res<bool> {
        self.dir(BASE)?;
        self.dir(ROOT)?;
        let ok = self.mount(root_mount(dev))?;
        if !ok {
            self.say("The system (the @ subvolume) could not be mounted: not Labyrinth's layout, or a damaged file system.");
        }
        Ok(ok)
    }

    /// One of the system's file systems from its /etc/fstab, mounted inside it when it is on the same disk.
    fn place(&mut self, t: &Target, e: &Entry) -> Res<bool> {
        let d = match resolve(&self.devs, &e.spec) {
            Some(d) => d.clone(),
            None => {
                self.say(&format!("{} ({}) is not on this computer: not mounted", e.dir, e.spec));
                return Ok(false);
            }
        };
        if d.disk != t.disk {
            self.say(&format!("{} ({}) is on another disk, {}: the rescue leaves it alone", e.dir, d.name, d.disk));
            return Ok(false);
        }
        let mut a = v(&["mount"]);
        if e.fstype != "auto" {
            a.extend(v(&["-t", &e.fstype]));
        }
        a.extend(v(&["-o", &e.opts, &d.name, &format!("{ROOT}{}", e.dir)]));
        self.mount(a)
    }

    fn grub(&mut self, t: &Target, dev: &str) -> Res<()> {
        if !self.sys.efi() {
            self.say("This computer did not start the USB stick through UEFI. Labyrinth installs GRUB for UEFI only, so the rescue");
            self.say("cannot repair it from here: start the stick through UEFI (the firmware's boot menu names it with UEFI).");
            return Ok(());
        }
        if !self.mount_root(dev)? {
            return Ok(());
        }
        let mut boot: Vec<Entry> = fstab(&self.sys.read_file(&format!("{ROOT}/etc/fstab")))
            .into_iter()
            .filter(|e| e.dir == "/boot" || e.dir == "/boot/efi")
            .collect();
        if !boot.iter().any(|e| e.dir == "/boot/efi") {
            match esp_on(&self.devs, &t.disk) {
                Some(p) => {
                    self.say(&format!("The system's /etc/fstab names no EFI partition; this disk's is {p}."));
                    boot.push(Entry { spec: p, dir: "/boot/efi".into(), fstype: "vfat".into(), opts: "umask=0077".into() });
                }
                None => {
                    self.say("Neither the system's /etc/fstab nor this disk has an EFI partition, so GRUB is not repaired:");
                    self.say("Labyrinth installs it for UEFI only.");
                    return Ok(());
                }
            }
        }
        boot.sort_by_key(|e| depth(&e.dir));
        for e in &boot {
            if !self.place(t, e)? {
                self.say("GRUB is not repaired.");
                return Ok(());
            }
        }
        let others: Vec<String> = self
            .sys
            .names(&format!("{ROOT}/boot/efi/EFI"))
            .into_iter()
            .filter(|n| !n.eq_ignore_ascii_case("BOOT") && !n.eq_ignore_ascii_case(LOADER_ID))
            .collect();
        let sbctl = self.sys.exists(&format!("{ROOT}/usr/bin/sbctl")) && self.sys.is_dir(&format!("{ROOT}{}", sbctl::KEYS));
        // without sbctl's keys the folder decides (no other system's folder: the installer wrote the fallback copy); with them
        // the installer's own record does: sbctl's list names the copy only when the installer wrote and signed it
        let recorded = sbctl && sbctl::files_json_names(&self.sys.read_file(&format!("{ROOT}{}", sbctl::FILES_JSON)), FALLBACK_FILE);
        let fallback = if sbctl { recorded && others.is_empty() } else { others.is_empty() };
        let cmds = grub_commands(fallback, sbctl);
        self.say("These write GRUB onto the EFI partition and its menu into the system's /boot/grub/grub.cfg:");
        for c in &cmds {
            self.show(c);
        }
        if !others.is_empty() {
            self.say(&format!(
                "The firmware's fallback copy (EFI/BOOT) is left alone: the EFI partition also holds {}.",
                others.join(", ")
            ));
        }
        if sbctl && !recorded && others.is_empty() {
            self.say(&format!(
                "The firmware's fallback copy (EFI/BOOT) is left alone: sbctl's list ({}) does not name it, and only a copy sbctl signed is written again.",
                sbctl::FILES_JSON
            ));
        }
        if sbctl {
            self.say(
                "The system has sbctl (/usr/bin/sbctl) and its keys, which the installer makes when it sets Secure Boot up: GRUB is built so that its tpm module takes its modules and the kernel under Secure Boot (it needs the TPM switched on), and sbctl signs it again.",
            );
        }
        if !self.yes("Run them?")? {
            return Ok(());
        }
        let mut unsigned = false;
        for c in &cmds {
            let code = self.exec(c)?;
            if code == 0 {
                continue;
            }
            if c.iter().any(|a| a == "sbctl") {
                // sbctl exits 1 when a file in its list is gone (a removed kernel or memtest) after signing the others
                self.say(&format!(
                    "  sbctl could not sign every file in its list (exit code {code}): a file it names may be gone (`sbctl remove-file FILE` in the shell step takes it out of the list); going on with the menu"
                ));
                unsigned = true;
                continue;
            }
            if c.iter().any(|a| a == "--removable") {
                self.say(&format!("  the fallback copy failed (exit code {code}); GRUB's own is in place, going on"));
                continue;
            }
            self.say(&format!("  that failed (exit code {code}), so what follows it was not run; the shell step can look into it"));
            return Ok(());
        }
        if unsigned {
            self.say("GRUB's boot loader is on the EFI partition and its menu is written again, but sbctl did not sign every file in its list: with Secure Boot on, what is not signed does not start. The shell step can run `sbctl verify`.");
        } else {
            self.say("GRUB is repaired: its boot loader is on the EFI partition and its menu is written again.");
        }
        Ok(())
    }

    fn roll_back(&mut self, dev: &str) -> Res<()> {
        self.rollback(dev, &["list"])?;
        loop {
            let n = self.answer("Which snapshot? Type its number from the list (Enter alone: none): ")?;
            if n.is_empty() {
                return Ok(());
            }
            if !sh::digits(&n) {
                self.say("A number from the list's first column.");
                continue;
            }
            // labyrinth-rollback's own plan for it (read-only); a snapshot that is not there is asked again
            if self.rollback(dev, &["--dry-run", &n])? != 0 {
                continue;
            }
            if self.yes(&format!("Roll back to snapshot {n} as shown?"))? && self.rollback(dev, &["--yes", &n])? != 0 {
                self.say("The rollback did not finish (see above).");
            }
            return Ok(());
        }
    }

    fn shell(&mut self, t: &Target, dev: &str) -> Res<()> {
        if !self.mount_root(dev)? {
            return Ok(());
        }
        let mut rest: Vec<Entry> = fstab(&self.sys.read_file(&format!("{ROOT}/etc/fstab"))).into_iter().filter(|e| e.dir != "/").collect();
        rest.sort_by_key(|e| depth(&e.dir));
        for e in &rest {
            // one that cannot be mounted is said; the shell opens anyway
            self.place(t, e)?;
        }
        self.say("A shell inside the installed system, as its root. Type exit to come back to the rescue.");
        let a = v(&["arch-chroot", ROOT]);
        self.say(&format!("  running: {}", shown(&a)));
        self.sys.run(&a);
        // Ctrl+C in the shell was the shell's
        self.sys.forget_interrupt();
        Ok(())
    }

    /// --dry-run: the commands of every step, none of them run.
    fn plan(&mut self, t: &Target) {
        let dev = t.dev();
        let opened = t.luks && t.open.is_none();
        self.say("Dry run: the commands the rescue would run, each step after a yes. None of them runs now; nothing is changed.");
        if opened {
            self.say("Open the encrypted partition (cryptsetup asks for the disk password):");
            self.show(&open_cmd(&t.part));
        }
        self.say("Look at it (read-only): Labyrinth's layout and its snapshots:");
        self.show(&rollback_args(&dev, &["list"]));
        self.say("Repair GRUB:");
        if !self.sys.efi() {
            self.say("    (not from here: this computer did not start the stick through UEFI, and Labyrinth installs GRUB for UEFI only)");
        } else {
            self.show(&root_mount(&dev));
            match esp_on(&self.devs, &t.disk) {
                Some(e) => {
                    self.show(&v(&["mount", &e, &format!("{ROOT}/boot/efi")]));
                    self.say("    (the EFI partition and options the system's /etc/fstab names; it must be on this disk)");
                }
                None => self.say("    (no EFI partition on this disk: GRUB would not be repaired)"),
            }
            let mut noted = false;
            for c in grub_commands(true, true) {
                self.show(&c);
                if c.iter().any(|a| a == "--removable") {
                    self.say("    (only when the EFI partition holds no other system, and, with sbctl's keys, sbctl's list names it)");
                }
                if c.iter().any(|a| a == "--modules=tpm") && !noted {
                    noted = true;
                    self.say("    (--disable-shim-lock --modules=tpm on both grub-install lines only when the system has sbctl's Secure Boot keys)");
                }
                if c.iter().any(|a| a == "sbctl") {
                    self.say("    (only when the system has sbctl's Secure Boot keys)");
                }
            }
            self.show(&v(&["umount", "-R", &format!("{ROOT}/boot/efi")]));
            self.show(&v(&["umount", "-R", ROOT]));
        }
        self.say("Roll back to a snapshot (N: the number typed):");
        self.show(&rollback_args(&dev, &["--dry-run", "N"]));
        self.show(&rollback_args(&dev, &["--yes", "N"]));
        self.say("A shell inside the installed system:");
        self.show(&root_mount(&dev));
        self.say("    (and the system's other file systems on this disk, as its /etc/fstab names them)");
        self.show(&v(&["arch-chroot", ROOT]));
        self.show(&v(&["umount", "-R", ROOT]));
        self.say("At the end:");
        if opened {
            self.show(&v(&["cryptsetup", "close", MAPPER]));
        }
        self.show(&v(&["systemctl", "reboot"]));
        self.say("    (only after a yes)");
    }
}

/// The session against `sys`: its exit code (0, 1, 2 for a usage error, 130 after Ctrl+C), after the clean-up.
pub fn session(sys: &mut dyn Sys, args: &[String]) -> i32 {
    let mut s = Session { sys, dry: false, console: false, device: String::new(), devs: vec![], undo: vec![], reboot: false };
    let code = match s.run(args) {
        Ok(()) => 0,
        Err(c) => c,
    };
    if !s.undo.is_empty() {
        s.say("Putting back what the rescue opened:");
    }
    s.unwind(0);
    if code == 0 && s.reboot {
        let a = v(&["systemctl", "reboot"]);
        s.say(&format!("  running: {}", shown(&a)));
        s.sys.run(&a);
        return code;
    }
    if code == 0 && !s.dry {
        s.say("Done; what the rescue opened is closed again.");
    }
    if s.console {
        // a Ctrl+C that stopped the session is not an answer to this
        s.sys.forget_interrupt();
        s.sys.line("Press Enter to start the rescue again (Ctrl+Alt+Delete restarts the computer): ");
    }
    code
}

// ---- the real computer

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

/// Ctrl+C and the other ends only set STOP: the session cleans up and stops. No SA_RESTART, so a read waiting for an answer
/// ends with EINTR. A program started meanwhile gets the default handling back (exec resets caught signals).
fn catch_signals() {
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as usize;
        libc::sigemptyset(&mut sa.sa_mask);
        for s in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGQUIT] {
            libc::sigaction(s, &sa, std::ptr::null_mut());
        }
    }
}

struct Real;

impl Sys for Real {
    fn read(&mut self, argv: &[String]) -> (i32, String) {
        let (code, out) = sh::capture(argv, Io::Inherit);
        (code, String::from_utf8_lossy(&out).into_owned())
    }

    fn run(&mut self, argv: &[String]) -> i32 {
        sh::run(argv, Io::Inherit, Io::Inherit)
    }

    fn rollback(&mut self, argv: &[String]) -> i32 {
        crate::rollback::main(argv)
    }

    fn line(&mut self, prompt: &str) -> Option<String> {
        print!("{prompt}");
        let _ = std::io::stdout().flush();
        let mut got = vec![];
        loop {
            if STOP.load(Ordering::SeqCst) {
                println!();
                return None;
            }
            let mut c = 0u8;
            let n = unsafe { libc::read(0, (&mut c as *mut u8).cast(), 1) };
            match n {
                1 if c == b'\n' => break,
                1 => got.push(c),
                0 if got.is_empty() => {
                    println!();
                    return None;
                }
                0 => break,
                _ if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => continue,
                _ => {
                    println!();
                    return None;
                }
            }
        }
        Some(String::from_utf8_lossy(&got).trim().to_string())
    }

    fn say(&mut self, line: &str) {
        println!("{line}");
    }

    fn warn(&mut self, line: &str) {
        let _ = std::io::stdout().flush();
        eprintln!("{line}");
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

    fn read_file(&self, p: &str) -> String {
        fs::read_to_string(p).unwrap_or_default()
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
        STOP.load(Ordering::SeqCst)
    }

    fn forget_interrupt(&mut self) {
        STOP.store(false, Ordering::SeqCst);
    }
}

pub fn main(args: &[String]) -> i32 {
    sh::set_prog("labyrinth-rescue");
    catch_signals();
    session(&mut Real, args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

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

    fn plain() -> String {
        tree(
            r#"{"name":"/dev/vda2","type":"part","fstype":"btrfs","parttype":"0fc63daf-8483-4772-8e79-3d69d8477de4","uuid":"b7f3-btrfs","partuuid":"0a0b0c0d-02","label":null,"size":"39G"}"#,
        )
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
        names: Vec<(String, Vec<String>)>,
        not_root: bool,
        bios: bool,
        stop: bool,
        /// what ran, in order: "read: ...", "run: ...", "rollback: ...", "mkdir ...", "rmdir ..."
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
            if argv[0] != "lsblk" {
                return (0, String::new());
            }
            let out = if self.lsblk.len() > 1 { self.lsblk.remove(0) } else { self.lsblk.first().cloned().unwrap_or_default() };
            (0, out)
        }

        fn run(&mut self, argv: &[String]) -> i32 {
            let l = shown(argv);
            self.log.push(format!("run: {l}"));
            self.code(&l)
        }

        fn rollback(&mut self, argv: &[String]) -> i32 {
            let l = shown(argv);
            self.log.push(format!("rollback: {l}"));
            self.code(&l)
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

        fn read_file(&self, p: &str) -> String {
            self.files.iter().find(|(f, _)| f == p).map(|(_, t)| t.clone()).unwrap_or_default()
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
    }

    fn go(f: &mut Fake, args: &[&str]) -> i32 {
        let mut a = vec!["labyrinth-rescue".to_string()];
        a.extend(args.iter().map(|s| s.to_string()));
        session(f, &a)
    }

    const MNT: &str = "run: mount -o subvol=@ /dev/mapper/labyrinth-root /run/labyrinth-rescue/root";
    const ESP_MNT: &str = "run: mount -t vfat -o umask=0077 /dev/vda1 /run/labyrinth-rescue/root/boot/efi";
    const INSTALL: &str =
        "run: arch-chroot /run/labyrinth-rescue/root grub-install --target=x86_64-efi --efi-directory=/boot/efi --bootloader-id=Labyrinth --recheck";
    const FALLBACK: &str =
        "run: arch-chroot /run/labyrinth-rescue/root grub-install --target=x86_64-efi --efi-directory=/boot/efi --removable";
    const SB: &str = " --disable-shim-lock --modules=tpm";
    const SIGN: &str = "run: arch-chroot /run/labyrinth-rescue/root sbctl sign-all";
    const MENU: &str = "run: arch-chroot /run/labyrinth-rescue/root grub-mkconfig -o /boot/grub/grub.cfg";
    const UMNT_ESP: &str = "run: umount -R /run/labyrinth-rescue/root/boot/efi";
    const UMNT: &str = "run: umount -R /run/labyrinth-rescue/root";
    const DIRS: [&str; 2] = ["mkdir /run/labyrinth-rescue", "mkdir /run/labyrinth-rescue/root"];
    const RMDIRS: [&str; 2] = ["rmdir /run/labyrinth-rescue/root", "rmdir /run/labyrinth-rescue"];
    const OPEN: &str = "run: cryptsetup open /dev/vda2 labyrinth-root";
    const CLOSE: &str = "run: cryptsetup close labyrinth-root";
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
        assert_eq!(given(&devices(stick), "/dev/sdb3").unwrap_err(), "/dev/sdb3 is on the medium this runs from");
        assert!(devices("not json").is_empty());
    }

    #[test]
    fn a_device_given_by_hand() {
        let devs = devices(&luks(true));
        let t = given(&devs, "/dev/mapper/labyrinth-root").unwrap();
        assert_eq!((t.part.as_str(), t.luks, t.dev()), ("/dev/vda2", true, "/dev/mapper/labyrinth-root".to_string()));
        assert_eq!(given(&devs, "/dev/vda2").unwrap().open.as_deref(), Some("/dev/mapper/labyrinth-root"));
        assert!(given(&devs, "/dev/vda1").unwrap_err().contains("neither btrfs nor an encrypted"));
        assert!(given(&devs, "/dev/nope").unwrap_err().contains("not a device"));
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
        let devs = devices(&luks(true));
        assert_eq!(resolve(&devs, "UUID=b7f3-btrfs").map(|d| d.name.as_str()), Some("/dev/mapper/labyrinth-root"));
        assert_eq!(resolve(&devs, "UUID=abcd-1234").map(|d| d.name.as_str()), Some("/dev/vda1"), "UUIDs without case");
        assert_eq!(resolve(&devs, "PARTUUID=0A0B0C0D-02").map(|d| d.name.as_str()), Some("/dev/vda2"));
        assert_eq!(resolve(&devs, "LABEL=\"LABYRINTH_202612\"").map(|d| d.name.as_str()), Some("/dev/sr0"));
        assert_eq!(resolve(&devs, "/dev/vda1").map(|d| d.name.as_str()), Some("/dev/vda1"));
        assert_eq!(resolve(&devs, "UUID=gone"), None);
    }

    #[test]
    fn grubs_command_lines() {
        let lines = |f, s| grub_commands(f, s).iter().map(|c| format!("run: {}", shown(c))).collect::<Vec<_>>();
        assert_eq!(lines(true, false), [INSTALL, FALLBACK, MENU]);
        assert_eq!(lines(false, false), [INSTALL, MENU]);
        // set up for Secure Boot: both grub-install lines carry the options, the signatures come after them
        let (install_sb, fallback_sb) = (format!("{INSTALL}{SB}"), format!("{FALLBACK}{SB}"));
        assert_eq!(lines(true, true), [install_sb.as_str(), fallback_sb.as_str(), SIGN, MENU]);
        assert_eq!(lines(false, true), [install_sb.as_str(), SIGN, MENU]);
        assert_eq!(shown(&v(&["a b", "it's", ""])), r#"'a b' 'it'\''s' ''"#);
    }

    /// An encrypted system, UEFI, sbctl's keys, nothing else on the EFI partition: open, list, repair GRUB, close.
    #[test]
    fn grub_repaired_on_an_encrypted_disk_with_sbctl() {
        let mut f = Fake::new(&[luks(false), luks(true)], &["yes", "yes", "yes", "no", "no", "no"]);
        f.dirs.extend([format!("{ROOT}/var/lib/sbctl/keys")]);
        f.files.push((format!("{ROOT}/usr/bin/sbctl"), String::new()));
        f.files.push((format!("{ROOT}{}", sbctl::FILES_JSON), RECORDED.into()));
        f.names.push((format!("{ROOT}/boot/efi/EFI"), v(&["Labyrinth", "BOOT"])));
        assert_eq!(go(&mut f, &[]), 0);
        assert_eq!(
            f.log,
            seq(&[
                &["read: lsblk -J -p -o NAME,TYPE,FSTYPE,PARTTYPE,UUID,PARTUUID,LABEL,SIZE", OPEN, "read: udevadm settle"],
                &["read: lsblk -J -p -o NAME,TYPE,FSTYPE,PARTTYPE,UUID,PARTUUID,LABEL,SIZE", LIST],
                &DIRS,
                &[MNT, ESP_MNT, &format!("{INSTALL}{SB}"), &format!("{FALLBACK}{SB}"), SIGN, MENU, UMNT_ESP, UMNT],
                &RMDIRS,
                &[CLOSE],
            ])
        );
        assert!(f.said("its tpm module takes its modules and the kernel") && f.said("sbctl signs it again") && f.said("GRUB is repaired"));
        assert!(f.said("    arch-chroot /run/labyrinth-rescue/root grub-mkconfig -o /boot/grub/grub.cfg"), "shown before the question");
    }

    /// What sbctl's list holds after an install that wrote the fallback copy (the shape sbctl 0.18 writes).
    const RECORDED: &str = r#"{"/boot/efi/EFI/Labyrinth/grubx64.efi":{"file":"/boot/efi/EFI/Labyrinth/grubx64.efi","output_file":"/boot/efi/EFI/Labyrinth/grubx64.efi"},"/boot/efi/EFI/BOOT/BOOTX64.EFI":{"file":"/boot/efi/EFI/BOOT/BOOTX64.EFI","output_file":"/boot/efi/EFI/BOOT/BOOTX64.EFI"}}"#;

    /// sbctl's list names a file that is gone (a removed kernel): sign-all exits 1, the menu is still written, and the session
    /// does not end with a plain "GRUB is repaired".
    #[test]
    fn a_failed_sign_all_does_not_stop_the_menu() {
        let mut f = Fake::new(&[plain()], &["yes", "yes", "no", "no", "no"]);
        f.dirs.push(format!("{ROOT}/var/lib/sbctl/keys"));
        f.files.push((format!("{ROOT}/usr/bin/sbctl"), String::new()));
        f.files.push((format!("{ROOT}{}", sbctl::FILES_JSON), RECORDED.into()));
        f.names.push((format!("{ROOT}/boot/efi/EFI"), v(&["Labyrinth", "BOOT"])));
        f.fail.push((SIGN[5..].to_string(), 1));
        assert_eq!(go(&mut f, &[]), 0);
        let a = f.acts();
        assert!(a.contains(&SIGN) && a.contains(&MENU), "{a:?}");
        assert!(a.iter().position(|l| *l == SIGN) < a.iter().position(|l| *l == MENU));
        assert!(f.said("sbctl could not sign every file in its list") && f.said("sbctl remove-file FILE"));
        assert!(f.said("did not sign every file") && !f.said("GRUB is repaired"), "{:#?}", f.out);
    }

    /// With sbctl's keys the installer's record decides the fallback copy: the EFI partition holds only Labyrinth and BOOT, but
    /// sbctl's list does not name BOOTX64.EFI, so none is written.
    #[test]
    fn no_fallback_copy_when_sbctls_list_does_not_name_it() {
        let mut f = Fake::new(&[plain()], &["yes", "yes", "no", "no", "no"]);
        f.dirs.push(format!("{ROOT}/var/lib/sbctl/keys"));
        f.files.push((format!("{ROOT}/usr/bin/sbctl"), String::new()));
        f.files.push((format!("{ROOT}{}", sbctl::FILES_JSON), r#"{"/boot/efi/EFI/Labyrinth/grubx64.efi":{"file":"/boot/efi/EFI/Labyrinth/grubx64.efi","output_file":"/boot/efi/EFI/Labyrinth/grubx64.efi"}}"#.into()));
        f.names.push((format!("{ROOT}/boot/efi/EFI"), v(&["Labyrinth", "BOOT"])));
        assert_eq!(go(&mut f, &[]), 0);
        let mnt = MNT.replace("/dev/mapper/labyrinth-root", "/dev/vda2");
        let list = LIST.replace("/dev/mapper/labyrinth-root", "/dev/vda2");
        assert_eq!(f.acts(), seq(&[&[&list], &DIRS, &[&mnt, ESP_MNT, &format!("{INSTALL}{SB}"), SIGN, MENU, UMNT_ESP, UMNT], &RMDIRS]));
        assert!(f.said("/var/lib/sbctl/files.json) does not name it, and only a copy sbctl signed is written again"));
        assert!(sbctl::files_json_names(RECORDED, FALLBACK_FILE));
    }

    /// The older layout (keys in /usr/share/secureboot/keys, its list elsewhere) was not set up by the installer: not rebuilt.
    #[test]
    fn the_older_sbctl_layout_is_not_taken_for_a_set_up_system() {
        let mut f = Fake::new(&[plain()], &["yes", "yes", "no", "no", "no"]);
        f.dirs.push(format!("{ROOT}/usr/share/secureboot/keys"));
        f.files.push((format!("{ROOT}/usr/bin/sbctl"), String::new()));
        assert_eq!(go(&mut f, &[]), 0);
        let a = f.acts();
        assert!(a.contains(&INSTALL) && !a.contains(&SIGN), "{a:?}");
    }

    /// btrfs without encryption, the EFI partition shared with Windows, no sbctl: no fallback copy, nothing signed, nothing opened.
    #[test]
    fn grub_repaired_beside_windows_without_sbctl() {
        let mut f = Fake::new(&[plain()], &["yes", "yes", "no", "no", "no"]);
        f.files.push((format!("{ROOT}/usr/bin/sbctl"), String::new())); // installed, but no keys: not used
        f.names.push((format!("{ROOT}/boot/efi/EFI"), v(&["Microsoft", "Labyrinth", "Boot"])));
        assert_eq!(go(&mut f, &[]), 0);
        let mnt = MNT.replace("/dev/mapper/labyrinth-root", "/dev/vda2");
        let list = LIST.replace("/dev/mapper/labyrinth-root", "/dev/vda2");
        assert_eq!(f.acts(), seq(&[&[&list], &DIRS, &[&mnt, ESP_MNT, INSTALL, MENU, UMNT_ESP, UMNT], &RMDIRS]));
        assert!(f.said("the EFI partition also holds Microsoft"));
    }

    #[test]
    fn no_grub_repair_without_uefi_or_an_efi_partition() {
        // started without UEFI (a BIOS start): Labyrinth installs GRUB for UEFI only
        let mut f = Fake::new(&[plain()], &["yes", "no", "no", "no"]);
        f.bios = true;
        assert_eq!(go(&mut f, &[]), 0);
        assert_eq!(f.acts(), ["rollback: labyrinth-rollback --device /dev/vda2 list"]);
        assert!(f.said("UEFI only"));

        // no EFI partition in the fstab or on the disk (a BIOS install's disk)
        let bios_disk = plain()
            .replace("c12a7328-f81f-11d2-ba4b-00a0c93ec93b", "21686148-6449-6e6f-744e-656564454649")
            .replace("C12A7328-F81F-11D2-BA4B-00A0C93EC93B", "21686148-6449-6e6f-744e-656564454649");
        let mut f = Fake::new(&[bios_disk], &["yes", "no", "no", "no"]);
        f.files[0].1 = FSTAB.lines().filter(|l| !l.contains("/boot/efi")).collect::<Vec<_>>().join("\n");
        assert_eq!(go(&mut f, &[]), 0);
        let mnt = MNT.replace("/dev/mapper/labyrinth-root", "/dev/vda2");
        assert_eq!(f.acts(), seq(&[&["rollback: labyrinth-rollback --device /dev/vda2 list"], &DIRS, &[&mnt, UMNT], &RMDIRS]));
        assert!(f.said("GRUB is not repaired"));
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
        assert!(f.said("is on another disk, /dev/vdb: the rescue leaves it alone") && f.said("GRUB is not repaired"));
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
        assert!(f.said("A number from the list's first column."));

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
    fn a_shell_inside_with_the_systems_file_systems() {
        let mut f = Fake::new(&[luks(false), luks(true)], &["yes", "no", "no", "yes", "no"]);
        f.ctrl_c_at = Some("arch-chroot /run/labyrinth-rescue/root".into()); // the shell's own Ctrl+C
        assert_eq!(go(&mut f, &[]), 0, "a Ctrl+C in the shell does not stop the rescue");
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
                &[MNT, &home, &cache, &log, ESP_MNT, "run: arch-chroot /run/labyrinth-rescue/root"],
                &[UMNT_ESP, "run: umount -R /run/labyrinth-rescue/root/var/log", "run: umount -R /run/labyrinth-rescue/root/var/cache"],
                &["run: umount -R /run/labyrinth-rescue/root/home", UMNT],
                &RMDIRS,
                &[CLOSE],
            ])
        );
    }

    #[test]
    fn a_dry_run_changes_nothing() {
        let mut f = Fake::new(&[luks(false)], &[]);
        f.not_root = true;
        assert_eq!(go(&mut f, &["--dry-run"]), 0);
        assert_eq!(f.log, ["read: lsblk -J -p -o NAME,TYPE,FSTYPE,PARTTYPE,UUID,PARTUUID,LABEL,SIZE"], "only lsblk ran");
        for l in [
            "    cryptsetup open /dev/vda2 labyrinth-root",
            "    labyrinth-rollback --device /dev/mapper/labyrinth-root list",
            "    mount -o subvol=@ /dev/mapper/labyrinth-root /run/labyrinth-rescue/root",
            "    mount /dev/vda1 /run/labyrinth-rescue/root/boot/efi",
            &format!("    {}{SB}", &INSTALL[5..]),
            &format!("    {}{SB}", &FALLBACK[5..]),
            &format!("    {}", &SIGN[5..]),
            &format!("    {}", &MENU[5..]),
            "    labyrinth-rollback --device /dev/mapper/labyrinth-root --dry-run N",
            "    labyrinth-rollback --device /dev/mapper/labyrinth-root --yes N",
            "    arch-chroot /run/labyrinth-rescue/root",
            "    cryptsetup close labyrinth-root",
            "    systemctl reboot",
        ] {
            assert!(f.out.iter().any(|o| o == l), "{l} in {:#?}", f.out);
        }
        assert!(!f.out.iter().any(|l| l.contains("Type yes or no")), "asks nothing");
        // the repair's lines from the first grub-install to grub-mkconfig, exactly: each note once
        let from = f.out.iter().position(|l| l.contains("grub-install")).unwrap();
        let to = f.out.iter().position(|l| l.contains("grub-mkconfig")).unwrap();
        assert_eq!(
            f.out[from..=to],
            [
                format!("    {}{SB}", &INSTALL[5..]),
                "    (--disable-shim-lock --modules=tpm on both grub-install lines only when the system has sbctl's Secure Boot keys)"
                    .to_string(),
                format!("    {}{SB}", &FALLBACK[5..]),
                "    (only when the EFI partition holds no other system, and, with sbctl's keys, sbctl's list names it)".to_string(),
                format!("    {}", &SIGN[5..]),
                "    (only when the system has sbctl's Secure Boot keys)".to_string(),
                format!("    {}", &MENU[5..]),
            ]
        );

        // already open, given by hand: no open or close in the plan
        let mut f = Fake::new(&[luks(true)], &[]);
        assert_eq!(go(&mut f, &["--dry-run", "--device", "/dev/mapper/labyrinth-root"]), 0);
        assert!(!f.out.iter().any(|l| l.contains("cryptsetup")));
        assert_eq!(f.log.len(), 1);
    }

    #[test]
    fn cleaned_up_on_every_way_out() {
        // Ctrl+C while grub-install runs: unmounted, closed, 130
        let mut f = Fake::new(&[luks(false), luks(true)], &["yes", "yes", "yes"]);
        f.ctrl_c_at = Some(INSTALL[5..].to_string());
        assert_eq!(go(&mut f, &[]), 130);
        assert_eq!(f.acts(), seq(&[&[OPEN, LIST], &DIRS, &[MNT, ESP_MNT, INSTALL, UMNT_ESP, UMNT], &RMDIRS, &[CLOSE]]));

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
        assert_eq!(f.acts(), seq(&[&[OPEN, LIST], &DIRS, &[MNT, ESP_MNT, UMNT_ESP, UMNT], &RMDIRS, &[CLOSE]]));

        // a wrong password, tried again, then given up: nothing open
        let mut f = Fake::new(&[luks(false)], &["yes", "yes", "no"]);
        f.fail.push((OPEN[5..].to_string(), 2));
        assert_eq!(go(&mut f, &[]), 1);
        assert_eq!(f.acts(), [OPEN, OPEN]);

        // restart at the end: after everything is closed
        let mut f = Fake::new(&[luks(false), luks(true)], &["yes", "no", "no", "no", "yes"]);
        assert_eq!(go(&mut f, &[]), 0);
        assert_eq!(f.acts(), [OPEN, LIST, CLOSE, "run: systemctl reboot"]);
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
        assert!(f.said("  1. /dev/nvme0n1p2 (900G, btrfs, on the disk /dev/nvme0n1)") && f.said("A number from 1 to 2."));
        // a dry run does not ask: it says to name one
        let mut f = Fake::new(&[two], &[]);
        assert_eq!(go(&mut f, &["--dry-run"]), 1);
        assert!(f.said("say which with --device"));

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
}
