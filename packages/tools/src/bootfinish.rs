//! labyrinth-install-bootfinish: the installer's last step, run inside the installed system as Yggdrasil's installer's
//! `finish` program, once the start-up images, systemd-boot and Secure Boot's signatures are in place. Its exit code 1 stops
//! the install; a `WARNING:` line in its output becomes a note on the Done page. The system starts through systemd-boot and
//! unified kernel images (UKIs; src/boot.rs, and Yggdrasil's docs/CONTRACTS.md, "systemd-boot installs"), so it knows no other
//! boot loader. It runs at install only, but for `labyrinth-install-bootfinish hibernation` (`later`), steps 4 and 5 alone, with
//! which hibernation is set up on a system in use. Its help is src/doc/labyrinth-install-bootfinish.txt. The steps:
//!
//! 1. the boot files must be usable (`check`, the first fatal check): systemd-boot's program and loader.conf on the EFI
//!    partition, and the UKI of every preset;
//! 2. services (labyrinth-boot-menu.service among them), the firewall's defaults, zram;
//! 3. the boot menu (`menu`): loader.conf written anew, the menu hidden and its default narrowed to the main kernel's UKI
//!    (boot::write_loader_conf; the installer's `<id>-*.efi` would leave the choice to the files' names), USB power saving off
//!    in /etc/cmdline.d/labyrinth-usb.conf, and memtest86+'s entry when the installer copied it from the medium; then
//!    systemd-boot's one-shot timeout set to 2 s (`menu_at_first_start`), so the first start shows the menu for 2 s although
//!    loader.conf hides it;
//! 4. hibernation (`hibernation`): a swap file on its own subvolume, nested in the root's (/swap), and its resume words in
//!    /etc/cmdline.d/labyrinth-resume.conf. Without a swap file they name the swap partition picked in the installer, on an
//!    unencrypted system, or else the file says `noresume`. Resume words of somebody else's on the line stay as they are;
//! 5. one `mkinitcpio -P` (`last_steps`), whatever hibernation did, so that every UKI carries the words of the drop-ins above
//!    (labyrinth-boot-keeper makes each UKI of its start-up image, and signs it when the Secure Boot keys are there); a failed
//!    build, a UKI whose command line is not the system's (`rebuilt`), or a loader.conf default that names no UKI is fatal.
//!    Then `labyrinth-boot-keeper programs`: with Secure Boot keys it signs the memory tester and keeps it on the root;
//! 6. snapshots: snapper's configuration for /, the fresh-install snapshot and the timers, then `labyrinth-boot-keeper sync`,
//!    which gives the fresh-install snapshot its entry in the boot menu (in the installer's chroot neither the keeper's path
//!    unit nor snapper's plugin starts it: systemctl ignores a start there).
//!
//! Steps 2, 4 and 6, the drop-in, memtest's entry and the one-shot timeout of step 3 and the programs of step 5 may fail with a
//! warning only. The programs (systemctl, pacman, findmnt, btrfs, snapper, mkinitcpio, labyrinth-boot-keeper, bootctl) are started with
//! their arguments;
//! the edits of ufw's files and /etc/fstab, the swap size (/proc/meminfo, statvfs) and the file writes are done here.
//! LABYRINTH_SWAP_GIB (tests) gives the swap file's size in GiB, read as a decimal number also with leading zeros. A setting
//! added to /etc/fstab starts a line of its own also when the file does not end with a newline, and a line of ufw's settings
//! with bytes that are not UTF-8 is replaced whole.

use crate::boot::{self, at, Loader};
use crate::hibernation::{self, Header};
use crate::{rollback, sh};
use std::fs;
use std::io;
use std::path::Path;

const DOC: &str = include_str!("doc/labyrinth-install-bootfinish.txt");

/// The system services enabled at install; ratbagd only with libratbag (gaming mice, on the full image only; D-Bus starts it
/// when Piper asks).
pub const SERVICES: [&str; 8] = [
    "NetworkManager.service",
    // the clock over the network: systemd's own preset has it on, but an install is a copy of the image and applies no presets
    "systemd-timesyncd.service",
    "fstrim.timer",
    "ratbagd.service",
    "labyrinth-appnet.service",
    "labyrinth-appnet-ask.service",
    "yggdrasil-powerlimit.service",
    // once a start reaches the login screen, the one-shot timeout the start-up image set early in it removed, so the next
    // start hides the menu as loader.conf says; the start-up image's half, which sets it in every start (so the menu shows for
    // 2 s after a start that did not get there), is labyrinth-boot-menu-initrd.service, put there by the mkinitcpio hook
    // labyrinth-boot-menu, never enabled here
    "labyrinth-boot-menu.service",
];
/// USB power saving off, for wireless keyboards and mice (they dropped or repeated keys): a drop-in in /etc/cmdline.d.
pub const USB: &str = "labyrinth-usb.conf";
const USB_TEXT: &str = "# labyrinth-install-bootfinish: USB power saving off, for wireless keyboards and mice\n\
                        usbcore.autosuspend=-1\n";
/// What the start-up image takes a hibernated system's memory from, or that it takes none: a drop-in in /etc/cmdline.d.
pub const RESUME: &str = "labyrinth-resume.conf";
/// The drop-in where hibernation is not set up. Without a word on the line the start-up image would take a memory image from
/// wherever the firmware variable HibernateLocation says, and that can be any drive.
pub const NO_RESUME_TEXT: &str = "# labyrinth-install-bootfinish: hibernation is not set up, so no memory image is ever taken up\n\
                              noresume\n";
/// The swap file that a hibernated system's memory is written into, on a subvolume of its own (no snapshot holds it).
const SWAP_FILE: &str = "/swap/swapfile";
/// memtest86+'s program, where the installer copies it from the medium (`boot_files_from_medium`), signed with the Secure
/// Boot keys when they are there; and its entry in the boot menu, on the same partition.
pub const MEMTEST: &str = "/boot/memtest86+/memtest86x64.efi";
pub const MEMTEST_ENTRY: &str = "/boot/loader/entries/memtest86+.conf";
/// That entry; it names the program from the top of /boot.
pub const MEMTEST_TEXT: &str = "title Memory test (memtest86+)\nefi /memtest86+/memtest86x64.efi\n";
/// systemd-boot's one-shot timeout set to 2 s, the command the start-up image runs early in every start
/// (labyrinth-boot-menu-initrd.service): the next systemd-boot that starts shows its menu for 2 s and removes the variable.
/// Never the persistent LoaderConfigTimeout (`bootctl set-timeout`), which every systemd-boot on the computer would read.
pub const MENU_ONCE: [&str; 3] = ["bootctl", "set-timeout-oneshot", "2"];

fn say(m: &str) {
    println!("labyrinth-install-bootfinish: {m}");
}

fn warn(m: &str) {
    println!("labyrinth-install-bootfinish: WARNING: {m}");
}

/// `sed -i` that replaces whole lines starting with one of `prefixes` by `new`; a failure is a warning.
fn set_lines(path: &str, rules: &[(&[&str], &str)]) {
    let r = sh::sed_i(path, |l| rules.iter().find(|(ps, _)| ps.iter().any(|p| sh::starts(l, p))).map(|(_, new)| new.as_bytes().to_vec()));
    if let Err(e) = r {
        warn(&format!("couldn't edit {path} ({e})"));
    }
}

fn enable_global(unit_file: &str, units: &[&str], ok: &str, bad: &str) {
    if sh::exists(unit_file) {
        let mut argv = vec!["systemctl", "--global", "enable"];
        argv.extend_from_slice(units);
        if sh::quiet(&argv) {
            say(ok);
        } else {
            warn(bad);
        }
    }
}

/// The number of whole GiB of memory, rounded up (the script's awk on /proc/meminfo; each MemTotal line printed in turn).
pub fn meminfo_gib(text: &str) -> String {
    let mut out = String::new();
    for line in text.split('\n') {
        if !line.starts_with("MemTotal:") {
            continue;
        }
        let kb = awk_number(line.split([' ', '\t']).filter(|f| !f.is_empty()).nth(1).unwrap_or(""));
        let v = ((kb + 1048575.0) / 1048576.0).trunc();
        out.push_str(&format!("{}", v as i64));
    }
    out
}

/// What awk makes of a field used as a number: its leading decimal number, else 0.
fn awk_number(s: &str) -> f64 {
    let b = s.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    }
    s[..i].parse().unwrap_or(0.0)
}

/// `df -BG --output=avail /`: the free space for ordinary use, in GiB rounded up; None when it cannot be read.
fn free_gib(path: &str) -> Option<u128> {
    let c = std::ffi::CString::new(path).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    let bytes = s.f_bavail as u128 * s.f_frsize as u128;
    Some(bytes.div_ceil(1 << 30))
}

/// A file system UUID as findmnt prints it.
pub fn uuid_ok(u: &str) -> bool {
    !u.is_empty() && u.len() <= 64 && u.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-')
}

fn root_fstype() -> String {
    sh::output(&["findmnt", "-no", "FSTYPE", "/"])
}

/// Where the start-up image finds the swap file's file system, which is the root's: LINE's last `root=`. On an encrypted
/// install that is /dev/mapper/NAME, which a drive that only carries the file system's UUID does not get.
/// None for a word of another form.
fn resume_device(line: &str) -> Option<&str> {
    let device = line.split_whitespace().filter_map(|w| w.strip_prefix("root=")).next_back()?;
    let name_ok = |n: &str| !n.is_empty() && n.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c));
    let known = device.strip_prefix("UUID=").is_some_and(uuid_ok) || device.strip_prefix("/dev/mapper/").is_some_and(name_ok);
    known.then_some(device)
}

/// The resume drop-in's text for the swap file of the system that LINE starts: its device (`resume_device`) and the file's
/// OFFSET there, as `btrfs inspect-internal map-swapfile` says it. None when one of the two is not known.
fn swap_file_text(line: &str, offset: &str) -> Option<String> {
    let device = resume_device(line).filter(|_| sh::digits(offset))?;
    Some(format!(
        "# labyrinth-install-bootfinish: the swap file that holds a hibernated system's memory ({SWAP_FILE})\n\
         resume={device} resume_offset={offset}\n"
    ))
}

/// The resume drop-in's text for a swap partition in FSTAB (one picked in the installer) of the system that LINE starts. None
/// without one, and on an encrypted system, whose memory would lie there unencrypted. A swap partition may be on a disk that
/// is taken out one day: the start-up image waits 2 minutes for it, as systemd does for a place it noted itself, where it
/// would wait forever for a device that only `resume=` names.
fn swap_partition_text(line: &str, fstab: &str) -> Option<String> {
    resume_device(line).filter(|d| d.starts_with("UUID="))?;
    let swap = |f: &Vec<String>| f.get(2).is_some_and(|t| t == "swap") && f[0].strip_prefix("UUID=").is_some_and(uuid_ok);
    let partition = boot::fstab_fields(fstab).find(swap)?.swap_remove(0);
    Some(format!(
        "# labyrinth-install-bootfinish: the swap partition that holds a hibernated system's memory\n\
         resume={partition} resumeflags=x-systemd.device-timeout=2min\n"
    ))
}

/// Whether a word of a command line says where a memory image is taken from, or that none is.
fn resume_word(w: &str) -> bool {
    w == "noresume" || w.starts_with("resume=")
}

/// Whether a system that LINE starts takes its memory image back, so that systemd offers to hibernate.
fn resumes(line: &str) -> bool {
    let has = |test: fn(&str) -> bool| line.split_whitespace().any(test);
    has(|w| w.starts_with("resume=")) && !has(|w| w == "noresume")
}

/// Whether a word of a command line forbids hibernation (the kernel's nohibernate= in hibernate.c, which reads the beginnings).
fn forbids_hibernation(w: &str) -> bool {
    let value = w.strip_prefix("hibernate=").unwrap_or_default();
    w == "nohibernate" || value.starts_with("no") && !value.starts_with("noresume") && !value.starts_with("nocompress")
}

/// The swap file's line in the fstab of the system at ROOT, unless it is there: a lower priority than zram, so ordinary swapping
/// stays in memory.
fn swap_in_fstab(root: &str) -> Result<(), String> {
    if boot::fstab_fields(&boot::fstab(root)?).any(|f| f[0] == SWAP_FILE) {
        return Ok(());
    }
    sh::append_line(&at(root, "/etc/fstab"), &format!("{SWAP_FILE} none swap defaults,pri=1 0 0"))
        .map_err(|e| format!("it couldn't be added to /etc/fstab ({e})"))
}

/// Puts a swap file with this offset into fstab and on the command line; Err: why not.
type Words<'a> = &'a mut dyn FnMut(&str) -> Result<(), String>;
/// Has that done for the swap file that is there, or makes it first; Err: why there is none, with nothing left of one it made.
type SwapFile<'a> = &'a mut dyn FnMut(Words) -> Result<(), String>;

/// Whether the swap file is there and has a swap area in it.
fn swap_area() -> bool {
    hibernation::head(SWAP_FILE, 0).is_ok_and(|b| hibernation::header(&b) == Header::Swap)
}

/// The swap file (`SwapFile`) of the running system: on btrfs, the size of the memory. The power menu offers Hibernate once a
/// start has it and the words.
fn swap_file(words: Words) -> Result<(), String> {
    if root_fstype() != "btrfs" {
        return Err("no swap file for hibernation: / isn't btrfs".into());
    }
    let offset = || sh::output(&["btrfs", "inspect-internal", "map-swapfile", "-r", SWAP_FILE]);
    if swap_area() {
        // it may have been made anew since the words were written, so where it is now counts
        return words(&offset()).map_err(|why| format!("the swap file for hibernation is there ({SWAP_FILE}), but {why}"));
    }
    // an empty folder is what a snapshot has in the place of the subvolume
    let _ = fs::remove_dir("/swap");
    if sh::exists("/swap") {
        return Err("no swap file for hibernation: there's already a /swap, but it has no usable swap file. Delete it first: swapoff \
                    /swap/swapfile, then btrfs subvolume delete /swap"
            .into());
    }
    let gib = match std::env::var("LABYRINTH_SWAP_GIB") {
        Ok(g) if !g.is_empty() => g,
        _ => meminfo_gib(&String::from_utf8_lossy(&std::fs::read("/proc/meminfo").unwrap_or_default())),
    };
    let n: u128 = match (sh::digits(&gib), gib.parse::<u128>()) {
        (true, Ok(n)) if n >= 1 => n,
        _ => return Err("no swap file for hibernation: couldn't work out its size".into()),
    };
    // leave room: no swap file bigger than a third of the free space
    if let Some(free) = free_gib("/") {
        if n.saturating_mul(3) > free {
            return Err(format!(
                "no swap file for hibernation: it takes {gib} GiB and needs three times that much free space, but only \
                                {free} GiB is free"
            ));
        }
    }
    if !sh::quiet(&["btrfs", "subvolume", "create", "/swap"]) {
        return Err("no swap file for hibernation: couldn't create the /swap subvolume".into());
    }
    // its exit code is 0 after some errors too, so what is in the file counts
    let made = if sh::quiet(&["btrfs", "filesystem", "mkswapfile", "--size", &format!("{gib}g"), SWAP_FILE]) && swap_area() {
        words(&offset())
    } else {
        Err("it couldn't be created".into())
    };
    if let Err(why) = made {
        let _ = sh::rm_f(SWAP_FILE);
        sh::quiet(&["btrfs", "subvolume", "delete", "/swap"]);
        return Err(format!("no swap file for hibernation: {why}"));
    }
    say(&format!("made the swap file for hibernation ({gib} GiB, {SWAP_FILE})"));
    Ok(())
}

/// Step 4 on the system at ROOT, whose swap file MAKE makes or finds: its line in fstab and the resume words in `RESUME`, from
/// which hibernation works, or `noresume`. They get into the images with step 5.
///
/// Words of another file on the command line stay as they are, and the drop-in goes when its own would take their place: always
/// beside their `resume=` (the last one counts, and an offset of the other's with it), and beside their `noresume`, which counts
/// in any place, when they name nothing. False: a swap file that is there and named could not be looked at, or fstab not be
/// read, so words that are there are left as they were.
fn hibernation(root: &str, make: SwapFile) -> bool {
    let drop_in = format!("{}/{RESUME}", boot::CMDLINE_D);
    let ours = fs::read_to_string(at(root, &drop_in)).unwrap_or_default();
    let names = |line: &str| line.split_whitespace().any(|w| w.starts_with("resume="));
    let set_up = ours.lines().any(|l| !l.starts_with('#') && names(l)) && Path::new(&at(root, SWAP_FILE)).exists();
    let line = boot::cmdline_without(root, RESUME).unwrap_or_default();
    if let Some(word) = line.split_whitespace().rfind(|w| resume_word(w)) {
        say(&format!("the command line has {word} from another file, which stays as it is"));
        if !set_up || names(&line) {
            if let Err(e) = sh::rm_f(&at(root, &drop_in)) {
                warn(&format!("couldn't remove {drop_in} ({e}), so its words still count too"));
            }
        }
        return true;
    }
    let write = |text: &str| boot::cmdline_drop_in(root, RESUME, text).map_err(|e| format!("{drop_in} couldn't be written ({e})"));
    let mut words = |offset: &str| {
        let text = swap_file_text(&line, offset);
        let text = text.ok_or("its location isn't known (the command line's root= and its resume offset)")?;
        // the file's line first: with the words alone the system would look for a memory image that it can never write
        swap_in_fstab(root)?;
        if text == ours {
            say(&format!("hibernation is already set up ({SWAP_FILE}, {drop_in})"));
            return Ok(());
        }
        write(&text)
    };
    let Err(why) = make(&mut words) else { return true };
    if set_up {
        warn(&format!("{why}; {drop_in} stays as it is"));
        return false;
    }
    let fstab = boot::fstab(root);
    if let Err(e) = &fstab {
        warn(&format!("{e}, so it isn't known whether there's a swap partition"));
        if ours.lines().any(|l| !l.starts_with('#') && l.split_whitespace().any(resume_word)) {
            warn(&format!("{why}; {drop_in} stays as it is"));
            return false;
        }
    }
    let text = match swap_partition_text(&line, fstab.as_deref().unwrap_or_default()) {
        Some(text) => {
            say(&why);
            say("hibernation uses the swap partition named in /etc/fstab");
            text
        }
        None => {
            warn(&why);
            warn("hibernation isn't set up");
            NO_RESUME_TEXT.into()
        }
    };
    if let Err(e) = write(&text) {
        warn(&e);
    }
    fstab.is_ok()
}

/// A file that is there and not empty (no folder).
fn non_empty_file(p: &str) -> bool {
    fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() > 0)
}

/// Step 1 on the system at ROOT, the check that stops the install when it fails: the system starts through systemd-boot (the
/// installer's /etc/kernel/cmdline is there), systemd-boot's program and loader.conf are on the EFI partition, and every
/// preset has its UKI there (`boot::main_images`). The number of UKIs.
pub fn check(root: &str) -> Result<usize, String> {
    if Loader::of(root) != Loader::SystemdBoot {
        return Err(format!("{} is missing, so the system wasn't installed with systemd-boot", boot::CMDLINE));
    }
    let esp = boot::esp(root);
    for f in [format!("{esp}{}", boot::LOADER), format!("{esp}/loader/loader.conf")] {
        if !non_empty_file(&at(root, &f)) {
            return Err(format!("{f} is missing or empty"));
        }
    }
    let images = boot::main_images(root)?;
    if images.is_empty() {
        return Err(format!("{} has no startup preset", boot::PRESETS));
    }
    match images.iter().find(|(_, uki)| !non_empty_file(&at(root, uki))) {
        Some((base, uki)) => Err(format!("{base}.preset didn't make a unified kernel image at {uki}")),
        None => Ok(images.len()),
    }
}

/// The boot menu's entry for memtest86+ on the system at ROOT, when the installer copied its program to /boot: Ok(false)
/// when it is not there. (Later on the keeper looks after both, boot_keeper/programs.rs.)
pub fn memtest_entry(root: &str) -> io::Result<bool> {
    if !non_empty_file(&at(root, MEMTEST)) {
        return Ok(false);
    }
    let entry = at(root, MEMTEST_ENTRY);
    sh::mkdir_p(&at(root, "/boot/loader/entries"))?;
    boot::write_synced(&entry, MEMTEST_TEXT.as_bytes(), 0o644)?;
    Ok(true)
}

/// Step 3 on the system at ROOT: loader.conf (Err when it cannot be written, which stops the install), the USB drop-in and
/// memtest's entry (a warning each when they cannot be written).
pub fn menu(root: &str) -> Result<(), String> {
    let conf = boot::write_loader_conf(root).map_err(|e| format!("couldn't write the boot menu's loader.conf ({e})"))?;
    say(&format!("the boot menu starts {} by default ({conf})", boot::MAIN_KERNEL));
    match boot::cmdline_drop_in(root, USB, USB_TEXT) {
        Ok(()) => say("turned off USB power saving on the kernel command line"),
        Err(e) => warn(&format!("couldn't write {}/{USB} ({e})", boot::CMDLINE_D)),
    }
    match memtest_entry(root) {
        Ok(true) => say("the boot menu lists the memory tester (memtest86+)"),
        Ok(false) => {}
        Err(e) => warn(&format!("couldn't write {MEMTEST_ENTRY} ({e})")),
    }
    Ok(())
}

/// The end of step 3: systemd-boot's one-shot timeout set to 2 s (`MENU_ONCE`, which RUN starts; one firmware variable write),
/// so the first start shows the menu for 2 s although loader.conf hides it. The firmware keeps it until a systemd-boot starts
/// and removes it: the installed system's, or the USB stick's when the stick starts first (its menu then counts down from 2 s,
/// and the installed system's first start hides the menu). True when it was set; a warning when bootctl could not set it (the
/// stick was not started through systemd-boot), never a stop.
pub fn menu_at_first_start(run: Run) -> bool {
    let (code, said) = run(&MENU_ONCE);
    if code == 0 {
        say("the boot menu shows for 2 seconds at the first start");
        return true;
    }
    let said = String::from_utf8_lossy(&said);
    warn(&format!(
        "couldn't set the boot menu to show at the first start, so it stays hidden there: to see it, hold the space bar while your \
         computer starts (bootctl: {})",
        said.trim()
    ));
    false
}

/// After the rebuild, on the system at ROOT: every preset's UKI carries the command line mkinitcpio merges now
/// (boot::ukis_carry_cmdline: /etc/kernel/cmdline and the drop-ins), and loader.conf's default names a UKI in /boot/EFI/Linux.
/// The number of UKIs.
pub fn rebuilt(root: &str) -> Result<usize, String> {
    let n = boot::ukis_carry_cmdline(root)?;
    let conf = format!("{}/loader/loader.conf", boot::esp(root));
    let default = fs::read_to_string(at(root, &conf)).ok().as_deref().and_then(|conf| boot::loader_value(conf, "default"));
    match default {
        Some(d) if !d.contains(['/', '*', '?', '[']) && non_empty_file(&at(root, &format!("/boot/EFI/Linux/{d}"))) => Ok(n),
        d => {
            Err(format!("{conf}'s default ({}) doesn't name a unified kernel image in /boot/EFI/Linux", d.unwrap_or_else(|| "none".into())))
        }
    }
}

/// A program the last steps run (its arguments): its exit code and what it said, output and errors together.
pub type Run<'a> = &'a mut dyn FnMut(&[&str]) -> (i32, Vec<u8>);

/// Snapshots: snapper on the root subvolume, the system as installed kept for good (important=yes is never cleaned up), the
/// timers.
fn snapshots(run: Run) {
    if sh::subst(&run(&["findmnt", "-no", "FSTYPE", "/"]).1) != "btrfs" {
        return warn("root isn't btrfs; skipping restore points");
    }
    if run(&["snapper", "--no-dbus", "-c", "root", "create-config", "/"]).0 != 0 {
        return warn("snapper create-config failed; no automatic restore points (the system is otherwise fine)");
    }
    say("created snapper config for /");
    let argv = ["snapper", "--no-dbus", "-c", "root", "create", "--description", boot::FRESH_INSTALL, "--userdata", "important=yes"];
    if run(&argv).0 == 0 {
        say("made the restore point for the fresh install");
    } else {
        warn("couldn't make the restore point for the fresh install");
    }
    if run(&["systemctl", "enable", "snapper-timeline.timer", "snapper-cleanup.timer"]).0 != 0 {
        warn("couldn't turn on the snapper timers");
    }
}

/// Of what a failed `mkinitcpio -P` SAID: its last lines, and before them every error. (The one of the first kernel's image stands
/// before all that is said of the second one.)
fn told(said: &str) -> Vec<&str> {
    let lines: Vec<&str> = said.lines().filter(|l| !l.trim().is_empty()).collect();
    let last = lines.len().saturating_sub(5);
    lines.into_iter().enumerate().filter(|(n, l)| *n >= last || l.contains("ERROR: ")).map(|(_, l)| l).collect()
}

/// Step 5: every UKI built again (mkinitcpio -P, which RUN starts), then CHECK of what it built, which counts them. False when
/// they could not be built or are not what the system's files say (said).
fn images(run: Run, check: &dyn Fn() -> Result<usize, String>) -> bool {
    let (code, said) = run(&["mkinitcpio", "-P"]);
    if code != 0 {
        for l in told(&String::from_utf8_lossy(&said)) {
            println!("  {l}");
        }
        say(&format!("error: couldn't rebuild the startup images (mkinitcpio -P, exit code {code})"));
        return false;
    }
    let built = check();
    match &built {
        Ok(n) => say(&format!("rebuilt {n} unified kernel images with the system's command line")),
        Err(e) => say(&format!("error: {e}")),
    }
    built.is_ok()
}

/// Steps 4 to 6 on the system at ROOT, whose swap file MAKE makes and whose programs RUN starts: `hibernation`, then one
/// `mkinitcpio -P` whatever it did (without this the machines where hibernation was not set up would start without step 3's USB
/// words), the check of what it built (`rebuilt`), the other programs that a start needs, the snapshots, and the keeper's entries for
/// them. The exit code: 1 when the images could not be built or are not what the system's files say.
fn last_steps(root: &str, make: SwapFile, run: Run) -> i32 {
    hibernation(root, make);
    if !images(run, &|| rebuilt(root)) {
        return 1;
    }
    // (before the snapshot, so that a system which goes back to it has the kept memory tester too)
    keeper(run, "programs", "something is wrong with systemd-boot or the memory tester");
    // 6. snapshots, then the boot menu's older versions: the fresh-install snapshot's entry (in the installer's chroot the path
    // unit on /.snapshots does not run, and systemctl ignores the start snapper's plugin asks for)
    snapshots(run);
    keeper(run, "sync", "couldn't add the restore points to the boot menu");
    0
}

/// The keeper's COMMAND, with what it says; FAILED is the warning when it could not do it.
fn keeper(run: Run, command: &str, failed: &str) {
    let (code, said) = run(&["labyrinth-boot-keeper", command]);
    for l in String::from_utf8_lossy(&said).lines() {
        println!("{l}");
    }
    if code != 0 {
        warn(&format!("{failed} (labyrinth-boot-keeper {command}, exit code {code})"));
    }
}

/// `labyrinth-install-bootfinish hibernation` on the system at ROOT, in use, with the mark of a rollback at PENDING: steps 4 and
/// 5, and nothing else, as a person may have changed what the install set. The images are built again only when they do not
/// carry the line as it is then, and what loader.conf starts is not asked: it may be the person's own choice by now. The exit
/// code: 0 when the system hibernates from the next start on.
fn later(root: &str, pending: &str, make: SwapFile, run: Run) -> i32 {
    let stop = |why: String| {
        say(&format!("error: {why}; nothing was changed"));
        1
    };
    if let Err(e) = check(root) {
        return stop(format!("hibernation can only be set up on a system that starts through systemd-boot: {e}"));
    }
    if boot::volatile_session(&fs::read_to_string(at(root, "/proc/cmdline")).unwrap_or_default()) {
        return stop("you're using a restore point. Start your computer normally first".into());
    }
    if let Some(word) = boot::cmdline(root).unwrap_or_default().split_whitespace().find(|w| forbids_hibernation(w)) {
        return stop(format!("{word} on the kernel's command line turns off hibernation, so remove it first"));
    }
    if let Some(why) = rollback::restart_first(pending) {
        return stop(why);
    }
    let can = hibernation(root, make) && boot::cmdline(root).is_ok_and(|l| resumes(&l));
    let built = || boot::ukis_carry_cmdline(root);
    if built().is_err() {
        if !images(run, &built) {
            return 1;
        }
        if can {
            say("the system can hibernate from the next start on");
        }
    }
    i32::from(!can)
}

/// What the program is asked for.
#[derive(Debug, PartialEq)]
enum Asked {
    Finish,
    Hibernation,
    Help,
    Unknown,
}

/// What ARGS (the program's name first) ask for: the installer's whole step only without any, since on a system in use it would
/// set again what a person changed.
fn asked(args: &[String]) -> Asked {
    match args.get(1..).unwrap_or_default() {
        [] => Asked::Finish,
        [c] if c == "hibernation" => Asked::Hibernation,
        [h] if h == "-h" || h == "--help" => Asked::Help,
        _ => Asked::Unknown,
    }
}

pub fn main(args: &[String]) -> i32 {
    sh::set_prog("labyrinth-install-bootfinish");
    match asked(args) {
        Asked::Finish => finish(),
        Asked::Hibernation => {
            if sh::euid() != 0 {
                eprintln!("labyrinth-install-bootfinish: {}", sh::needs_root());
                return 1;
            }
            later("", rollback::PENDING, &mut swap_file, &mut |argv| sh::combined(argv))
        }
        Asked::Help => {
            print!("{DOC}");
            0
        }
        Asked::Unknown => {
            eprint!("{DOC}");
            2
        }
    }
}

/// The installer's last step whole.
fn finish() -> i32 {
    // 1. the system must start: systemd-boot and its settings on the EFI partition, a UKI for every preset
    match check("/") {
        Ok(n) => say(&format!("systemd-boot and {n} unified kernel images are in place")),
        Err(e) => {
            say(&format!("error: {e}; the system wouldn't start"));
            return 1;
        }
    }

    // the packages asked about below, in one pacman -Q
    let have = sh::installed(&["libratbag"]);

    // 2a. services (`systemctl enable` works in a chroot: it only makes links)
    for unit in SERVICES {
        if unit == "ratbagd.service" && !have.contains("libratbag") {
            continue;
        }
        if sh::quiet(&["systemctl", "enable", unit]) {
            say(&format!("enabled {unit}"));
        } else {
            warn(&format!("couldn't enable {unit}"));
        }
    }

    // the firewall: incoming blocked, outgoing allowed, through ufw's files (`ufw enable` would change the live system's)
    if sh::have("ufw") {
        set_lines(
            "/etc/default/ufw",
            &[
                (&["DEFAULT_INPUT_POLICY="], "DEFAULT_INPUT_POLICY=\"DROP\""),
                (&["DEFAULT_OUTPUT_POLICY="], "DEFAULT_OUTPUT_POLICY=\"ACCEPT\""),
            ],
        );
        set_lines("/etc/ufw/ufw.conf", &[(&["ENABLED="], "ENABLED=yes")]);
        if sh::quiet(&["systemctl", "enable", "ufw.service"]) {
            say("turned on the firewall (incoming blocked, outgoing allowed)");
        } else {
            warn("couldn't turn on the firewall");
        }
    }

    enable_global(
        "/usr/lib/systemd/user/openrazer-daemon.service",
        &["openrazer-daemon.service"],
        "turned on the OpenRazer daemon",
        "couldn't turn on the OpenRazer daemon",
    );
    enable_global(
        "/usr/lib/systemd/user/yggdrasil-weather-record.timer",
        &["yggdrasil-weather-record.timer"],
        "turned on weather recording",
        "couldn't turn on weather recording",
    );
    enable_global(
        "/usr/lib/systemd/user/labyrinth-appnet-prepare.service",
        &["labyrinth-appnet-prepare.service"],
        "turned on per-app network rules",
        "couldn't turn on per-app network rules",
    );
    enable_global(
        "/usr/lib/systemd/user/labyrinth-appnet-ask-agent.service",
        &["labyrinth-appnet-ask-agent.service"],
        "turned on the Ask-before-connecting notifications",
        "couldn't turn on the Ask-before-connecting notifications",
    );
    enable_global(
        "/usr/lib/systemd/user/labyrinth-appusage.service",
        &["labyrinth-appusage.service"],
        "turned on app usage counting",
        "couldn't turn on app usage counting",
    );

    // Heimdall's own defaults (its package knows its units)
    if sh::have("heimdall-enable-defaults") {
        if sh::status(&["heimdall-enable-defaults"]) == 0 {
            say("turned on Heimdall's defaults (DNS block list, threat lists, Wi-Fi checks)");
        } else {
            warn("couldn't turn on Heimdall's defaults");
        }
    }

    // the malware scan of new downloads, and ClamAV's signatures
    enable_global(
        "/usr/lib/systemd/user/labyrinth-scan.timer",
        &["labyrinth-scan.timer", "labyrinth-scan-watch.service", "labyrinth-scan-full.timer"],
        "turned on the malware scan (watcher, timer, and the weekly full scan)",
        "couldn't turn on the malware scan for downloads",
    );
    if sh::exists("/usr/bin/yggdrasil-gametime") && sh::exists("/usr/lib/systemd/system/clamav-freshclam-once.timer") {
        sh::quiet(&["systemctl", "disable", "clamav-freshclam.service"]);
        if sh::quiet(&["systemctl", "enable", "clamav-freshclam-once.timer"]) {
            say("turned on ClamAV signature updates (every 2 hours, after games)");
        } else {
            warn("couldn't turn on ClamAV signature updates");
        }
    } else if sh::exists("/usr/lib/systemd/system/clamav-freshclam.service") {
        if sh::quiet(&["systemctl", "enable", "clamav-freshclam.service"]) {
            say("turned on ClamAV signature updates");
        } else {
            warn("couldn't turn on ClamAV signature updates");
        }
    }

    // 2b. zram swap for everyday memory pressure (hibernation uses the swap file below)
    if let Err(e) = sh::install_dir("/etc/systemd", 0o755, None) {
        eprintln!("labyrinth-install-bootfinish: couldn't make /etc/systemd: {e}");
    }
    match sh::write("/etc/systemd/zram-generator.conf", b"[zram0]\nzram-size = min(ram / 2, 16384)\ncompression-algorithm = zstd\n") {
        Ok(()) => say("set up zram swap"),
        Err(_) => warn("couldn't set up zram swap"),
    }

    // 3. the boot menu
    if let Err(e) = menu("/") {
        say(&format!("error: {e}"));
        return 1;
    }
    menu_at_first_start(&mut |argv| sh::combined(argv));

    // 4.-6. hibernation, the one rebuild, snapshots
    last_steps("/", &mut swap_file, &mut |argv| sh::combined(argv))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use std::cell::RefCell;

    const KERNELS: [(&str, &str); 2] = [("linux-cachyos", "6.18.1-2-cachyos"), ("linux-cachyos-lts", "6.12.9-1-cachyos-lts")];
    const LINE: &str = "quiet splash root=UUID=1 rootflags=subvol=@ rw\n";

    fn put(root: &str, rel: &str, text: &[u8]) {
        let p = at(root, rel);
        fs::create_dir_all(Path::new(&p).parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    /// A system as the installer leaves it before this step: the command line, two kernels with their UKI presets and UKIs,
    /// systemd-boot's program and the installer's loader.conf on the EFI partition (at /boot, or at /efi beside a boot
    /// partition), memtest86+ copied from the medium.
    fn installed(t: &TempDir, esp: &str) -> String {
        let root = t.p("root");
        boot::test_system(&root, "labyrinth", &KERNELS);
        put(&root, boot::CMDLINE, LINE.as_bytes());
        put(&root, "/etc/fstab", format!("UUID=1 / btrfs subvol=@ 0 0\nUUID=2 {esp} vfat umask=0077 0 2\n").as_bytes());
        if esp == "/efi" {
            fs::write(
                at(&root, "/etc/fstab"),
                "UUID=1 / btrfs subvol=@ 0 0\nUUID=3 /boot vfat umask=0077 0 2\nUUID=2 /efi vfat umask=0077 0 2\n",
            )
            .unwrap();
        }
        for (base, version) in KERNELS {
            boot::uki_preset(&root, base, version).unwrap();
        }
        put(&root, &format!("{esp}{}", boot::LOADER), b"systemd-boot");
        put(&root, &format!("{esp}/loader/loader.conf"), b"timeout 2\neditor no\ndefault labyrinth-*.efi\n");
        put(&root, MEMTEST, b"memtest");
        boot::test_build(&root);
        root
    }

    #[test]
    fn the_first_check_wants_systemd_boot_and_a_uki_for_every_preset() {
        for esp in ["/boot", "/efi"] {
            let t = TempDir::new();
            let root = installed(&t, esp);
            assert_eq!(check(&root), Ok(2), "{esp}");
            let cut = |rel: &str| fs::rename(at(&root, rel), at(&root, &format!("{rel}.away"))).unwrap();
            let back = |rel: &str| fs::rename(at(&root, &format!("{rel}.away")), at(&root, rel)).unwrap();
            for (rel, said) in [
                (boot::CMDLINE.to_string(), "/etc/kernel/cmdline is missing".to_string()),
                (format!("{esp}{}", boot::LOADER), format!("{esp}/EFI/systemd/systemd-bootx64.efi is missing")),
                (format!("{esp}/loader/loader.conf"), format!("{esp}/loader/loader.conf is missing")),
                (
                    "/boot/EFI/Linux/labyrinth-linux-cachyos-lts.efi".to_string(),
                    "linux-cachyos-lts.preset didn't make a unified kernel image at /boot/EFI/Linux/labyrinth-linux-cachyos-lts.efi"
                        .to_string(),
                ),
            ] {
                cut(&rel);
                let e = check(&root).unwrap_err();
                assert!(e.starts_with(&said), "{esp}: {e}");
                // empty is as good as missing (all but the line, which `Loader::of` asks for by its name)
                if rel != boot::CMDLINE {
                    put(&root, &rel, b"");
                    assert_eq!(check(&root), Err(e), "{esp}");
                }
                back(&rel);
            }
            assert_eq!(check(&root), Ok(2));
            put(&root, "/etc/mkinitcpio.d/linux-zen.preset", b"PRESETS=('default')\ndefault_image=\"/boot/initramfs-linux-zen.img\"\n");
            assert_eq!(check(&root).unwrap_err(), "linux-zen.preset doesn't make a unified kernel image");
            for (base, _) in KERNELS.iter().chain([("linux-zen", "")].iter()) {
                fs::remove_file(at(&root, &format!("/etc/mkinitcpio.d/{base}.preset"))).unwrap();
            }
            assert_eq!(check(&root).unwrap_err(), "/etc/mkinitcpio.d has no startup preset");
        }
        // systemd-boot's program on the boot partition is not where the firmware starts it
        let t = TempDir::new();
        let root = installed(&t, "/efi");
        put(&root, &format!("/boot{}", boot::LOADER), b"systemd-boot");
        fs::remove_file(at(&root, &format!("/efi{}", boot::LOADER))).unwrap();
        assert!(check(&root).unwrap_err().starts_with("/efi/EFI/systemd/systemd-bootx64.efi"));
    }

    #[test]
    fn the_menu_starts_the_main_kernel_and_lists_memtest() {
        for esp in ["/boot", "/efi"] {
            let t = TempDir::new();
            let root = installed(&t, esp);
            menu(&root).unwrap();
            let conf = fs::read_to_string(at(&root, &format!("{esp}/loader/loader.conf"))).unwrap();
            assert_eq!(conf, "timeout menu-hidden\neditor no\ndefault labyrinth-linux-cachyos.efi\n", "{esp}");
            assert_eq!(
                fs::read_to_string(at(&root, "/etc/cmdline.d/labyrinth-usb.conf"))
                    .unwrap()
                    .lines()
                    .filter(|l| !l.starts_with('#'))
                    .collect::<Vec<_>>(),
                ["usbcore.autosuspend=-1"]
            );
            assert_eq!(boot::cmdline(&root).unwrap(), "quiet splash root=UUID=1 rootflags=subvol=@ rw usbcore.autosuspend=-1 ");
            // the entry sits on /boot with memtest, whose path it names from there
            assert_eq!(fs::read_to_string(at(&root, MEMTEST_ENTRY)).unwrap(), MEMTEST_TEXT);
            assert_eq!(MEMTEST_TEXT.lines().last().and_then(|l| l.strip_prefix("efi ")), MEMTEST.strip_prefix(boot::BOOT));
        }
        let t = TempDir::new();
        let root = installed(&t, "/boot");
        fs::remove_file(at(&root, MEMTEST)).unwrap();
        assert!(!memtest_entry(&root).unwrap());
        menu(&root).unwrap();
        assert!(!Path::new(&at(&root, MEMTEST_ENTRY)).exists(), "no entry without memtest");
        fs::remove_file(at(&root, "/etc/os-release")).unwrap();
        assert!(menu(&root).unwrap_err().contains("loader.conf"), "loader.conf that cannot be written stops the install");
    }

    /// A command line's words that say where a memory image is taken from.
    fn resume_words(line: &str) -> Vec<&str> {
        line.split_whitespace().filter(|w| w.starts_with("resume") || *w == "noresume").collect()
    }

    #[test]
    fn the_resume_words_of_a_swap_file() {
        // the device is the one the line finds / by: on an encrypted disk its mapper, never a UUID another drive can have
        let words = |line: &str, offset: &str| swap_file_text(line, offset).map(|t| t.lines().last().unwrap().to_string());
        let encrypted = "quiet root=/dev/mapper/labyrinth-root rootflags=subvol=@ rw usbcore.autosuspend=-1";
        assert_eq!(words(encrypted, "533760").unwrap(), "resume=/dev/mapper/labyrinth-root resume_offset=533760");
        assert!(swap_file_text(encrypted, "533760").unwrap().starts_with("# labyrinth-install-bootfinish: "));
        let uuid = "UUID=0b5e8f9c-1d2e-4f3a-9b8c-7d6e5f4a3b2c";
        let plain = format!("quiet root={uuid} rootflags=subvol=@ rw ");
        assert_eq!(words(&plain, "1").unwrap(), format!("resume={uuid} resume_offset=1"));
        let last = format!("root=/dev/sda2 root={uuid}");
        assert_eq!(words(&last, "1").unwrap(), format!("resume={uuid} resume_offset=1"), "the last one counts, as for the kernel");
        for odd in ["quiet rw", "root=", "root=UUID=", "root=UUID=x,y", "root=/dev/mapper/", "root=/dev/mapper/a/b", "root=/dev/sda2"] {
            assert_eq!(words(odd, "533760"), None, "{odd}");
        }
        for odd in ["", "-1", "0x10", "533760 rw", "ERROR: not a btrfs filesystem"] {
            assert_eq!(words(&plain, odd), None, "offset {odd}");
        }
    }

    #[test]
    fn a_picked_swap_partition_holds_the_memory_of_an_unencrypted_system_only() {
        let fstab = "UUID=1 / ext4 noatime 0 1\n#UUID=9 none swap defaults 0 0\n/swap/swapfile none swap defaults,pri=1 0 0\n\
                     UUID=5a5a none swap defaults 0 0\nUUID=6b6b none swap defaults 0 0\n";
        let text = swap_partition_text("quiet root=UUID=1 rw", fstab).unwrap();
        // the start-up image waits for the partition for a time, not forever
        assert_eq!(text.lines().last().unwrap(), "resume=UUID=5a5a resumeflags=x-systemd.device-timeout=2min");
        assert_eq!(swap_partition_text("quiet root=/dev/mapper/labyrinth-root rw", fstab), None, "never in the clear");
        assert_eq!(swap_partition_text("quiet rw", fstab), None);
        for none in ["", "UUID=1 / ext4 noatime 0 1\n", "UUID=1 /swap btrfs subvol=@swap 0 0\n", "UUID=x,y none swap defaults 0 0\n"] {
            assert_eq!(swap_partition_text("quiet root=UUID=1 rw", none), None, "{none}");
        }
    }

    #[test]
    fn the_first_start_shows_the_menu_through_the_one_shot_timeout() {
        let ran = RefCell::new(Vec::<Vec<String>>::new());
        let mut run = |argv: &[&str]| {
            ran.borrow_mut().push(argv.iter().map(|a| a.to_string()).collect());
            (0, vec![])
        };
        assert!(menu_at_first_start(&mut run));
        assert_eq!(ran.into_inner(), [["bootctl", "set-timeout-oneshot", "2"]], "one write: the one-shot variable, 2 s");
        // bootctl refused (the stick was not started through systemd-boot): a warning, never a stop
        let mut refused = |_: &[&str]| (1, b"Not booted with a supported boot loader.\n".to_vec());
        assert!(!menu_at_first_start(&mut refused));
    }

    #[test]
    fn the_services_include_the_boot_menu_s() {
        assert!(SERVICES.contains(&"labyrinth-boot-menu.service"));
        assert!(!SERVICES.contains(&"labyrinth-boot-menu-initrd.service"), "it runs in the start-up image, not in the system");
        assert!(SERVICES.contains(&"NetworkManager.service"));
        assert!(SERVICES.contains(&"systemd-timesyncd.service"), "a wrong clock breaks HTTPS and pacman's signatures (LAB-258)");
        assert!(!SERVICES.iter().any(|s| s.contains("grub")), "no grub-btrfsd");
    }

    /// What is asked of the system: the swap file, whose resume offset is OFFSET (none: it cannot be made or read), and
    /// programs, with FSTYPE as the root's file system and MKINITCPIO as the build's exit code (it builds for 0). STEPS gets
    /// both; its result, and all that was done, in order.
    fn on(root: &str, offset: Option<&str>, fstype: &str, mkinitcpio: i32, steps: fn(&str, SwapFile, Run) -> i32) -> (i32, Vec<String>) {
        let log = RefCell::new(vec![]);
        let mut make = |words: Words| {
            log.borrow_mut().push("swap file".to_string());
            words(offset.ok_or("only 3 GiB is free")?)?;
            put(root, SWAP_FILE, b"swap");
            Ok(())
        };
        let mut run = |argv: &[&str]| {
            log.borrow_mut().push(argv.join(" "));
            match argv[0] {
                "mkinitcpio" if mkinitcpio == 0 => {
                    boot::test_build(root);
                    (0, b"==> Building a UKI\n".to_vec())
                }
                "mkinitcpio" => (mkinitcpio, b"==> Building a UKI\n==> ERROR: no room on /boot\n".to_vec()),
                "findmnt" => (0, format!("{fstype}\n").into_bytes()),
                "labyrinth-boot-keeper" => (0, b"labyrinth-boot-keeper: snapshot 1 (linux-cachyos): entry written\n".to_vec()),
                _ => (0, vec![]),
            }
        };
        let code = steps(root, &mut make, &mut run);
        (code, log.into_inner())
    }

    /// The install's last steps (`last_steps`) on ROOT.
    fn steps(root: &str, offset: Option<&str>, fstype: &str, mkinitcpio: i32) -> (i32, Vec<String>) {
        on(root, offset, fstype, mkinitcpio, last_steps)
    }

    /// `labyrinth-install-bootfinish hibernation` on ROOT.
    fn hibernation_later(root: &str, offset: Option<&str>, mkinitcpio: i32) -> (i32, Vec<String>) {
        on(root, offset, "btrfs", mkinitcpio, |root, make, run| later(root, &at(root, "/run/pending"), make, run))
    }

    const SNAPSHOTS: [&str; 6] = [
        "labyrinth-boot-keeper programs",
        "findmnt -no FSTYPE /",
        "snapper --no-dbus -c root create-config /",
        "snapper --no-dbus -c root create --description Fresh Labyrinth OS install --userdata important=yes",
        "systemctl enable snapper-timeline.timer snapper-cleanup.timer",
        "labyrinth-boot-keeper sync",
    ];

    #[test]
    fn the_images_are_built_once_after_hibernation_whatever_it_did() {
        // every UKI carries the drop-ins: the USB words always, and the resume words or, without hibernation, noresume
        for (device, offset, resume) in [
            ("UUID=1", Some("533760"), "resume=UUID=1 resume_offset=533760"),
            ("/dev/mapper/labyrinth-root", Some("533760"), "resume=/dev/mapper/labyrinth-root resume_offset=533760"),
            ("UUID=1", None, "noresume"),
            ("/dev/mapper/labyrinth-root", Some("no number"), "noresume"),
            ("/dev/sda2", Some("533760"), "noresume"),
        ] {
            let t = TempDir::new();
            let root = installed(&t, "/boot");
            put(&root, boot::CMDLINE, format!("quiet splash root={device} rootflags=subvol=@ rw\n").as_bytes());
            menu(&root).unwrap();
            let (code, ran) = steps(&root, offset, "btrfs", 0);
            assert_eq!(code, 0);
            let mut want = vec!["swap file", "mkinitcpio -P"];
            want.extend(SNAPSHOTS);
            assert_eq!(ran, want, "{device} {offset:?}");
            for (base, _) in KERNELS {
                assert_eq!(
                    boot::uki_cmdline(&at(&root, &format!("/boot/EFI/Linux/labyrinth-{base}.efi"))).unwrap(),
                    format!("quiet splash root={device} rootflags=subvol=@ rw {resume} usbcore.autosuspend=-1 ")
                );
            }
        }
    }

    #[test]
    fn without_a_swap_file_a_picked_swap_partition_is_used() {
        for (device, want) in [
            ("UUID=1", vec!["resume=UUID=5a5a", "resumeflags=x-systemd.device-timeout=2min"]),
            ("/dev/mapper/labyrinth-root", vec!["noresume"]),
        ] {
            let t = TempDir::new();
            let root = installed(&t, "/boot");
            put(&root, boot::CMDLINE, format!("quiet root={device} rw\n").as_bytes());
            put(
                &root,
                "/etc/fstab",
                b"# f\xfcr /\nUUID=1 / ext4 noatime 0 1\nUUID=2 /boot vfat umask=0077 0 2\nUUID=5a5a none swap defaults 0 0\n",
            );
            menu(&root).unwrap();
            // the same again when it runs a second time
            for _ in 0..2 {
                assert_eq!(steps(&root, None, "ext4", 0).0, 0);
                assert_eq!(resume_words(&boot::cmdline(&root).unwrap()), want, "{device}");
            }
        }
    }

    /// An fstab that cannot be read is no empty one: nothing is added to it, and words that name a place for the memory stay. Without any
    /// the start-up image would take a memory from wherever the firmware says.
    #[test]
    fn without_a_readable_fstab_the_resume_words_stay_and_are_never_missing() {
        let t = TempDir::new();
        let root = installed(&t, "/boot");
        let _ = fs::remove_file(at(&root, "/etc/fstab"));
        fs::create_dir_all(at(&root, "/etc/fstab")).unwrap();
        assert!(swap_in_fstab(&root).unwrap_err().contains("/etc/fstab can't be read ("));
        let drop_in = at(&root, &format!("{}/{RESUME}", boot::CMDLINE_D));
        let partition = "# labyrinth-install-bootfinish\nresume=UUID=5a5a resumeflags=x-systemd.device-timeout=2min\n";
        for (was, want) in [
            (None, NO_RESUME_TEXT),
            (Some("# off\n"), NO_RESUME_TEXT),
            (Some(NO_RESUME_TEXT), NO_RESUME_TEXT),
            (Some(partition), partition),
        ] {
            for not_btrfs in [false, true] {
                let _ = fs::remove_file(&drop_in);
                was.iter().for_each(|was| put(&root, &format!("{}/{RESUME}", boot::CMDLINE_D), was.as_bytes()));
                assert!(!hibernation(&root, &mut |words| if not_btrfs { Err("no swap file: / is not btrfs".into()) } else { words("7") }));
                assert_eq!(fs::read_to_string(&drop_in).unwrap(), want, "{was:?}");
            }
        }
    }

    /// The drop-in as an earlier run left it, with the swap file of the system in it.
    const OURS: &str = "# labyrinth-install-bootfinish\nresume=/dev/mapper/labyrinth-root resume_offset=1\n";

    #[test]
    fn resume_words_that_are_there_stay_while_they_hold() {
        let kept = ["resume=/dev/mapper/labyrinth-root", "resume_offset=1"];
        // the drop-in, a file of somebody else's and its text, whether /swap/swapfile is there; the words after a run in which
        // no swap file could be made, and whether one was asked for
        type Case<'a> = (Option<&'a str>, Option<(&'a str, &'a str)>, bool, &'a [&'a str], bool);
        let cases: [Case; 14] = [
            (None, None, false, &["noresume"], true),
            (Some(""), None, false, &["noresume"], true),
            (Some("# off\n"), None, false, &["noresume"], true),
            (Some("noresume\n"), None, true, &["noresume"], true),
            // a swap file that is there and named, and now cannot be looked at
            (Some(OURS), None, true, &kept, true),
            (Some(OURS), None, false, &["noresume"], true),
            (Some("# resume=UUID=1\n"), None, true, &["noresume"], true),
            // another file's words: nothing of ours takes their place
            (None, Some(("/etc/cmdline.d/my-own.conf", "resume=UUID=5a\n")), false, &["resume=UUID=5a"], false),
            (Some("noresume\n"), Some(("/etc/cmdline.d/my-own.conf", "resume=UUID=5a\n")), false, &["resume=UUID=5a"], false),
            (Some(OURS), Some((boot::CMDLINE, "quiet root=UUID=1 resume=UUID=5a\n")), false, &["resume=UUID=5a"], false),
            // also when ours still hold: two places for one image, and the last offset counts for both
            (Some(OURS), Some(("/etc/cmdline.d/my-own.conf", "resume=UUID=5a\n")), true, &["resume=UUID=5a"], false),
            (Some(OURS), Some(("/etc/cmdline.d/a.conf", "resume=UUID=5a noresume\n")), true, &["resume=UUID=5a", "noresume"], false),
            (None, Some((boot::CMDLINE, "quiet root=UUID=1 noresume\n")), false, &["noresume"], false),
            (Some(OURS), Some((boot::CMDLINE, "quiet root=UUID=1 noresume\n")), true, &["noresume", kept[0], kept[1]], false),
        ];
        for (n, (ours, other, swap, want, asked)) in cases.into_iter().enumerate() {
            let t = TempDir::new();
            let root = installed(&t, "/boot");
            menu(&root).unwrap();
            for (rel, text) in ours.map(|o| ("/etc/cmdline.d/labyrinth-resume.conf", o)).into_iter().chain(other) {
                put(&root, rel, text.as_bytes());
            }
            if swap {
                put(&root, SWAP_FILE, b"swap");
            }
            let (code, ran) = steps(&root, None, "btrfs", 0);
            assert_eq!(code, 0, "{n}");
            assert_eq!(resume_words(&boot::cmdline(&root).unwrap()), want, "{n}");
            assert_eq!(ran[0] == "swap file", asked, "{n}: {ran:?}");
        }
        // a link that leads nowhere is no drop-in
        let t = TempDir::new();
        let root = installed(&t, "/boot");
        menu(&root).unwrap();
        std::os::unix::fs::symlink("/nowhere", at(&root, "/etc/cmdline.d/labyrinth-resume.conf")).unwrap();
        assert_eq!(steps(&root, None, "btrfs", 0).0, 0);
        assert_eq!(resume_words(&boot::cmdline(&root).unwrap()), ["noresume"]);
    }

    #[test]
    fn hibernation_later_sets_that_up_alone() {
        let t = TempDir::new();
        let root = installed(&t, "/boot");
        menu(&root).unwrap();
        assert_eq!(steps(&root, None, "btrfs", 0).0, 0);
        // the person's own choice of what starts since then
        put(&root, "/boot/loader/loader.conf", b"timeout 5\ndefault @saved\n");
        // still no room: nothing to build, and the exit code says so
        assert_eq!(hibernation_later(&root, None, 0), (1, vec!["swap file".to_string()]));
        assert_eq!(resume_words(&boot::cmdline(&root).unwrap()), ["noresume"]);
        // room now, but the images cannot be built
        let built = vec!["swap file".to_string(), "mkinitcpio -P".to_string()];
        assert_eq!(hibernation_later(&root, Some("533760"), 1), (1, built));
        // the next run finds the words and the swap file, and the images without them
        let uki = at(&root, "/boot/EFI/Linux/labyrinth-linux-cachyos.efi");
        let (looked, both) = (vec!["swap file".to_string()], vec!["swap file".to_string(), "mkinitcpio -P".to_string()]);
        assert_eq!(resume_words(&boot::uki_cmdline(&uki).unwrap()), ["noresume"]);
        assert_eq!(hibernation_later(&root, Some("533760"), 0), (0, both.clone()));
        assert_eq!(resume_words(&boot::uki_cmdline(&uki).unwrap()), ["resume=UUID=1", "resume_offset=533760"]);
        // and with that done nothing is left to do
        assert_eq!(hibernation_later(&root, Some("533760"), 0), (0, looked.clone()));
        assert_eq!(fs::read(at(&root, "/boot/loader/loader.conf")).unwrap(), b"timeout 5\ndefault @saved\n");
        // the swap file made anew by hand lies elsewhere
        assert_eq!(hibernation_later(&root, Some("777"), 0), (0, both));
        assert_eq!(resume_words(&boot::uki_cmdline(&uki).unwrap()), ["resume=UUID=1", "resume_offset=777"]);
        // where it lies cannot be read: nothing is changed, and it is no success
        assert_eq!(hibernation_later(&root, None, 0), (1, looked.clone()));
        assert_eq!(hibernation_later(&root, Some("ERROR: not a btrfs filesystem"), 0), (1, looked));
        assert_eq!(resume_words(&boot::cmdline(&root).unwrap()), ["resume=UUID=1", "resume_offset=777"]);
        // somebody else's noresume: the system will not hibernate, whatever this program does
        put(&root, "/etc/cmdline.d/my-own.conf", b"noresume\n");
        assert_eq!(hibernation_later(&root, Some("1"), 0), (1, vec!["mkinitcpio -P".to_string()]));
    }

    #[test]
    fn the_swap_file_is_in_fstab_once() {
        let line = "/swap/swapfile none swap defaults,pri=1 0 0";
        let t = TempDir::new();
        let root = installed(&t, "/boot");
        menu(&root).unwrap();
        let count = || fs::read_to_string(at(&root, "/etc/fstab")).unwrap().lines().filter(|l| *l == line).count();
        // not for a swap file that could not be made; a line that is a comment, and one of another file, are none
        put(&root, "/etc/fstab", format!("UUID=1 / btrfs subvol=/@ 0 0\n#{line}\n/swap/swapfile2 none swap defaults 0 0").as_bytes());
        assert_eq!(hibernation_later(&root, None, 0).0, 1);
        assert_eq!(count(), 0);
        for _ in 0..2 {
            assert_eq!(hibernation_later(&root, Some("533760"), 0).0, 0);
            assert_eq!(count(), 1);
        }
        // the words and the file are there, the line is gone
        put(&root, "/etc/fstab", b"UUID=1 / btrfs subvol=/@ 0 0\n");
        assert_eq!(hibernation_later(&root, Some("533760"), 0), (0, vec!["swap file".to_string()]));
        assert_eq!(count(), 1);
        // a line of the person's own for it stays the only one
        put(&root, "/etc/fstab", b"/swap/swapfile none swap defaults,pri=5 0 0\n");
        assert_eq!(hibernation_later(&root, Some("533760"), 0).0, 0);
        assert_eq!(fs::read(at(&root, "/etc/fstab")).unwrap(), b"/swap/swapfile none swap defaults,pri=5 0 0\n");
        // without the line there are no words: an fstab that cannot be written (a folder, and a link into a folder that is not there)
        for folder in [true, false] {
            let t = TempDir::new();
            let root = installed(&t, "/boot");
            menu(&root).unwrap();
            let fstab = at(&root, "/etc/fstab");
            let _ = fs::remove_file(&fstab);
            if folder { fs::create_dir(&fstab) } else { std::os::unix::fs::symlink(t.p("none/fstab"), &fstab) }.unwrap();
            assert_eq!(hibernation_later(&root, Some("533760"), 0).0, 1);
            assert_eq!(resume_words(&boot::cmdline(&root).unwrap()), ["noresume"]);
        }
    }

    #[test]
    fn the_words_that_forbid_hibernation() {
        for w in ["nohibernate", "hibernate=no", "hibernate=nonsense"] {
            assert!(forbids_hibernation(w), "{w}");
        }
        for w in ["noresume", "hibernate=noresume", "hibernate=nocompress", "hibernate=protect_image", "hibernate=", "quiet", "resume=no"] {
            assert!(!forbids_hibernation(w), "{w}");
        }
    }

    #[test]
    fn only_a_call_without_words_is_the_installer_s_step() {
        let ask = |words: &[&str]| asked(&["labyrinth-install-bootfinish"].iter().chain(words).map(|w| w.to_string()).collect::<Vec<_>>());
        assert_eq!(ask(&[]), Asked::Finish);
        assert_eq!(ask(&["hibernation"]), Asked::Hibernation);
        assert_eq!((ask(&["-h"]), ask(&["--help"])), (Asked::Help, Asked::Help));
        for odd in [&["x"][..], &["hibernation", "x"], &["--help", "x"], &[""], &["Hibernation"]] {
            assert_eq!(ask(odd), Asked::Unknown, "{odd:?}");
        }
    }

    #[test]
    fn hibernation_later_refuses_where_the_boot_files_are_not_this_system_s() {
        let refused = |change: fn(&str)| {
            let t = TempDir::new();
            let root = installed(&t, "/boot");
            menu(&root).unwrap();
            put(&root, "/proc/cmdline", LINE.as_bytes());
            change(&root);
            let before = boot::cmdline(&root).ok();
            let r = hibernation_later(&root, Some("533760"), 0);
            assert_eq!(boot::cmdline(&root).ok(), before);
            r
        };
        let nothing = (1, vec![]);
        // GRUB (no /etc/kernel/cmdline), /boot not mounted
        assert_eq!(refused(|root| fs::remove_file(at(root, boot::CMDLINE)).unwrap()), nothing);
        assert_eq!(refused(|root| fs::remove_dir_all(at(root, "/boot/EFI")).unwrap()), nothing);
        // the kernel would not hibernate, whatever else is set up
        assert_eq!(refused(|root| put(root, "/etc/cmdline.d/my-own.conf", b"nohibernate\n")), nothing);
        // an older version from the menu, a rollback that waits for the restart
        assert_eq!(refused(|root| put(root, "/proc/cmdline", b"root=UUID=1 ro systemd.volatile=overlay noresume")), nothing);
        assert_eq!(refused(|root| put(root, "/run/pending", b"the rollback to snapshot 5\n")), nothing);
    }

    #[test]
    fn a_failed_build_says_which_image_and_why() {
        let one =
            ["==> Building image from preset: /etc/mkinitcpio.d/one.preset: 'default'", "==> ERROR: one.efi stays as it was: why", ""];
        let two: Vec<String> = (0..9).map(|n| format!("  -> Running build hook: [{n}]")).collect();
        let said = [one.join("\n"), two.join("\n")].join("\n");
        assert_eq!(told(&said), [&[one[1]][..], &two[4..].iter().map(String::as_str).collect::<Vec<_>>()].concat());
        assert_eq!(told("a\n\nb\n"), ["a", "b"]);
    }

    #[test]
    fn a_failed_or_stale_build_stops_the_install() {
        let t = TempDir::new();
        let root = installed(&t, "/boot");
        menu(&root).unwrap();
        // mkinitcpio failed: nothing after it runs
        assert_eq!(steps(&root, Some("533760"), "btrfs", 1), (1, vec!["swap file".to_string(), "mkinitcpio -P".to_string()]));
        // it exited 0 but left the UKIs as the installer built them, without the drop-ins' words
        let t = TempDir::new();
        let root = installed(&t, "/boot");
        menu(&root).unwrap();
        let mut stale = |argv: &[&str]| -> (i32, Vec<u8>) {
            assert_eq!(argv, ["mkinitcpio", "-P"], "nothing runs after a stale build");
            (0, vec![])
        };
        assert_eq!(last_steps(&root, &mut |words| words("533760"), &mut stale), 1);
        assert_eq!(
            rebuilt(&root).unwrap_err(),
            "/boot/EFI/Linux/labyrinth-linux-cachyos.efi wasn't built with the system's command line: it has 'quiet splash root=UUID=1 \
             rootflags=subvol=@ rw'"
        );
        // loader.conf's default must name a UKI that is there: not the installer's pattern, not a kernel without its UKI
        let t = TempDir::new();
        let root = installed(&t, "/boot");
        assert!(rebuilt(&root).unwrap_err().contains("default (labyrinth-*.efi) doesn't name a unified kernel image"));
        menu(&root).unwrap();
        boot::test_build(&root);
        assert_eq!(rebuilt(&root), Ok(2));
        fs::remove_file(at(&root, "/etc/mkinitcpio.d/linux-cachyos.preset")).unwrap();
        fs::remove_file(at(&root, "/boot/EFI/Linux/labyrinth-linux-cachyos.efi")).unwrap();
        assert!(rebuilt(&root).unwrap_err().contains("default (labyrinth-linux-cachyos.efi) doesn't name a unified kernel image"));
        assert_eq!(steps(&root, None, "btrfs", 0).0, 1, "a build that leaves the default's UKI out stops the install");
    }

    #[test]
    fn snapshots_need_btrfs_and_snapper_and_the_keeper_runs_after_them() {
        let t = TempDir::new();
        let root = installed(&t, "/boot");
        menu(&root).unwrap();
        let (code, ran) = steps(&root, None, "ext4", 0);
        assert_eq!(code, 0);
        let programs = "labyrinth-boot-keeper programs";
        assert_eq!(ran, ["swap file", "mkinitcpio -P", programs, "findmnt -no FSTYPE /", "labyrinth-boot-keeper sync"]);
        let log = RefCell::new(vec![]);
        let mut run = |argv: &[&str]| {
            log.borrow_mut().push(argv.join(" "));
            match argv[0] {
                "mkinitcpio" => {
                    boot::test_build(&root);
                    (0, vec![])
                }
                "findmnt" => (0, b"btrfs\n".to_vec()),
                "snapper" => (1, b"Creating config failed\n".to_vec()),
                _ => (1, b"nothing was done\n".to_vec()),
            }
        };
        assert_eq!(last_steps(&root, &mut |_| Err("no room".into()), &mut run), 0, "these may fail with a warning only");
        assert_eq!(
            log.into_inner(),
            ["mkinitcpio -P", programs, "findmnt -no FSTYPE /", "snapper --no-dbus -c root create-config /", "labyrinth-boot-keeper sync"]
        );
    }

    #[test]
    fn memory_and_uuid() {
        assert_eq!(meminfo_gib("MemTotal:       65536000 kB\nMemFree: 1 kB\n"), "63");
        assert_eq!(meminfo_gib("MemTotal: 1048576 kB\n"), "1");
        assert_eq!(meminfo_gib("MemTotal: 1048577 kB\n"), "2");
        assert_eq!(meminfo_gib("nothing\n"), "");
        assert!(uuid_ok("0b5e8f9c-1d2e-4f3a-9b8c-7d6e5f4a3b2c"));
        assert!(!uuid_ok("") && !uuid_ok("a|b") && !uuid_ok("a\nb"));
    }
}
