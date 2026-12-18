//! labyrinth-install-bootfinish: the installer's last step, run inside the installed system as Yggdrasil's installer's
//! `finish` program, once the start-up images, systemd-boot and Secure Boot's signatures are in place. Its exit code 1 stops
//! the install; a `WARNING:` line in its output becomes a note on the Done page. It runs at install only, and the system
//! starts through systemd-boot and unified kernel images (UKIs; src/boot.rs, and Yggdrasil's docs/CONTRACTS.md, "systemd-boot
//! installs"), so it knows no other boot loader. The steps:
//!
//! 1. the boot files must be usable (`check`, the first fatal check): systemd-boot's program and loader.conf on the EFI
//!    partition, and the UKI of every preset;
//! 2. services (labyrinth-boot-menu.service among them), the firewall's defaults, zram;
//! 3. the boot menu (`menu`): loader.conf's default narrowed to the main kernel's UKI (boot::write_loader_conf; the installer's
//!    `<id>-*.efi` would leave the choice to the files' names), USB power saving off in /etc/cmdline.d/labyrinth-usb.conf, and
//!    memtest86+'s entry when the installer copied it from the medium; then systemd-boot's LoaderConfigTimeout removed when an
//!    earlier install on this computer left it (`clear_menu_timeout`), so the first start shows the menu for 2 s;
//! 4. hibernation: a swap file on its own subvolume, nested in the root's (/swap), and its resume words in
//!    /etc/cmdline.d/labyrinth-resume.conf;
//! 5. one `mkinitcpio -P` (`last_steps`), whatever hibernation did, so that every UKI carries the words of the drop-ins above
//!    (mkinitcpio's sbctl hook signs each UKI when the Secure Boot keys are there); a failed build, a UKI whose command line is
//!    not the system's (`rebuilt`), or a loader.conf default that names no UKI is fatal;
//! 6. snapshots: snapper's configuration for /, the fresh-install snapshot and the timers, then `labyrinth-boot-keeper sync`,
//!    which gives the fresh-install snapshot its entry in the boot menu (nothing in the install starts the keeper's path unit).
//!
//! Steps 2, 4 and 6 and the drop-in, memtest's entry and the variable of step 3 may fail with a warning only. The programs
//! (systemctl, pacman, findmnt, btrfs, snapper, mkinitcpio, labyrinth-boot-keeper, bootctl) are started with their arguments;
//! the edits of ufw's files and /etc/fstab, the swap size (/proc/meminfo, statvfs) and the file writes are done here.
//! LABYRINTH_SWAP_GIB (tests) gives the swap file's size in GiB, read as a decimal number also with leading zeros. A setting
//! added to /etc/fstab starts a line of its own also when the file does not end with a newline, and a line of ufw's settings
//! with bytes that are not UTF-8 is replaced whole.

use crate::boot::{self, at, Loader};
use crate::sh;
use std::fs;
use std::io;

/// The system services enabled at install; ratbagd only with libratbag (gaming mice, on the full image only; D-Bus starts it
/// when Piper asks).
pub const SERVICES: [&str; 7] = [
    "NetworkManager.service",
    "fstrim.timer",
    "ratbagd.service",
    "labyrinth-appnet.service",
    "labyrinth-appnet-ask.service",
    "yggdrasil-powerlimit.service",
    // the boot menu hidden for the next start by each start that reaches the login screen; its other half, which shows it
    // again early in every start (so it shows for 2 s after a start that did not get there), is in the start-up image
    // (labyrinth-boot-menu-initrd.service, put there by the mkinitcpio hook labyrinth-boot-menu), never enabled here
    "labyrinth-boot-menu.service",
];
/// USB power saving off, for wireless keyboards and mice (they dropped or repeated keys): a drop-in in /etc/cmdline.d.
pub const USB: &str = "labyrinth-usb.conf";
const USB_TEXT: &str = "# labyrinth-install-bootfinish: USB power saving off, for wireless keyboards and mice\n\
                        usbcore.autosuspend=-1\n";
/// The resume words of the swap file that holds a hibernated system's memory: a drop-in in /etc/cmdline.d.
pub const RESUME: &str = "labyrinth-resume.conf";
/// memtest86+'s program, where the installer copies it from the medium (`boot_files_from_medium`), signed with the Secure
/// Boot keys when they are there; and its entry in the boot menu, on the same partition.
pub const MEMTEST: &str = "/boot/memtest86+/memtest86x64.efi";
pub const MEMTEST_ENTRY: &str = "/boot/loader/entries/memtest86+.conf";
/// systemd-boot's LoaderConfigTimeout (under the boot loader's vendor GUID) as efivarfs shows it, which the installer mounts in
/// the new system: labyrinth-boot-menu.service sets it to menu-hidden once a start reaches the login screen, and the start-up
/// image removes it early in every start.
pub const MENU_TIMEOUT: &str = "/sys/firmware/efi/efivars/LoaderConfigTimeout-4a67b082-0a4c-41cf-b6c7-440b29bb8c4f";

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
        warn(&format!("could not edit {path} ({e})"));
    }
}

fn add_line(path: &str, line: &str) {
    if let Err(e) = sh::append_line(path, line) {
        warn(&format!("could not add {line} to {path} ({e})"));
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

/// The resume drop-in's text: the file system's UUID and the swap file's offset in it.
pub fn resume_text(uuid: &str, offset: &str) -> String {
    format!(
        "# labyrinth-install-bootfinish: the swap file that holds a hibernated system's memory (/swap/swapfile)\n\
         resume=UUID={uuid} resume_offset={offset}\n"
    )
}

/// Hibernate: a swap file on btrfs the size of RAM, plus the resume words (`RESUME`, in the UKIs from the rebuild that
/// follows). Any step failing removes what was made, and the power menu simply does not offer Hibernate. Err: not set up
/// (said why).
fn hibernate() -> Result<(), ()> {
    if root_fstype() != "btrfs" {
        warn("root is not btrfs; no hibernate");
        return Err(());
    }
    let gib = match std::env::var("LABYRINTH_SWAP_GIB") {
        Ok(g) if !g.is_empty() => g,
        _ => meminfo_gib(&String::from_utf8_lossy(&std::fs::read("/proc/meminfo").unwrap_or_default())),
    };
    let n: u128 = match (sh::digits(&gib), gib.parse::<u128>()) {
        (true, Ok(n)) if n >= 1 => n,
        _ => {
            warn("could not work out the swap size");
            return Err(());
        }
    };
    // leave room: no swap file bigger than a third of the free space
    if let Some(free) = free_gib("/") {
        if n.saturating_mul(3) > free {
            warn(&format!("only {free} GiB free; a {gib} GiB swap file would not fit comfortably, skipping hibernate"));
            return Err(());
        }
    }
    if !sh::quiet(&["btrfs", "subvolume", "create", "/swap"]) {
        warn("could not create the /swap subvolume");
        return Err(());
    }
    let undo = || {
        let _ = sh::rm_f("/swap/swapfile");
        sh::quiet(&["btrfs", "subvolume", "delete", "/swap"]);
    };
    if !sh::quiet(&["btrfs", "filesystem", "mkswapfile", "--size", &format!("{gib}g"), "/swap/swapfile"]) {
        warn("could not create the swap file");
        undo();
        return Err(());
    }
    // the UUID goes into the command line: only a UUID's characters
    let uuid = sh::output(&["findmnt", "-no", "UUID", "/"]);
    let offset = sh::output(&["btrfs", "inspect-internal", "map-swapfile", "-r", "/swap/swapfile"]);
    if !uuid_ok(&uuid) || !sh::digits(&offset) {
        warn("could not read the swap file's resume offset");
        undo();
        return Err(());
    }
    if let Err(e) = boot::cmdline_drop_in("/", RESUME, &resume_text(&uuid, &offset)) {
        warn(&format!("could not write {}/{RESUME} ({e})", boot::CMDLINE_D));
        undo();
        return Err(());
    }
    // fstab: a lower priority than zram, so ordinary swapping stays in memory
    if !sh::grep("/etc/fstab", |l| sh::starts(l, "/swap/swapfile")) {
        add_line("/etc/fstab", "/swap/swapfile none swap defaults,pri=1 0 0");
    }
    say(&format!("hibernate ready: {gib} GiB swap file, resume offset {offset}"));
    Ok(())
}

/// A file that is there and not empty (no folder).
fn non_empty_file(p: &str) -> bool {
    fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() > 0)
}

/// Step 1 on the system at ROOT, the check that stops the install when it fails: the system starts through systemd-boot (the
/// installer's /etc/kernel/cmdline is there), systemd-boot's program and loader.conf are on the EFI partition, and every
/// preset names its UKI and made it. The number of UKIs.
pub fn check(root: &str) -> Result<usize, String> {
    if Loader::of(root) != Loader::SystemdBoot {
        return Err(format!("{} is missing, so the system was not installed with systemd-boot", boot::CMDLINE));
    }
    let esp = boot::esp(root);
    for f in [format!("{esp}{}", boot::LOADER), format!("{esp}/loader/loader.conf")] {
        if !non_empty_file(&at(root, &f)) {
            return Err(format!("{f} is missing or empty"));
        }
    }
    let presets = boot::preset_ukis(root);
    if presets.is_empty() {
        return Err(format!("{} has no start-up preset", boot::PRESETS));
    }
    for (name, uki) in &presets {
        match uki {
            None => return Err(format!("{name} makes no unified kernel image")),
            Some(uki) if !non_empty_file(&at(root, uki)) => return Err(format!("{name} made no unified kernel image at {uki}")),
            Some(_) => {}
        }
    }
    Ok(presets.len())
}

/// The boot menu's entry for memtest86+ on the system at ROOT, when the installer copied its program to /boot: Ok(false)
/// when it is not there.
pub fn memtest_entry(root: &str) -> io::Result<bool> {
    if !non_empty_file(&at(root, MEMTEST)) {
        return Ok(false);
    }
    let entry = at(root, MEMTEST_ENTRY);
    sh::mkdir_p(&at(root, "/boot/loader/entries"))?;
    let efi = MEMTEST.strip_prefix(boot::BOOT).unwrap_or(MEMTEST);
    boot::write_synced(&entry, format!("title Memory test (memtest86+)\nefi {efi}\n").as_bytes(), 0o644)?;
    Ok(true)
}

/// Step 3 on the system at ROOT: loader.conf (Err when it cannot be written, which stops the install), the USB drop-in and
/// memtest's entry (a warning each when they cannot be written).
pub fn menu(root: &str) -> Result<(), String> {
    let conf = boot::write_loader_conf(root).map_err(|e| format!("could not write the boot menu's loader.conf ({e})"))?;
    say(&format!("the boot menu starts {} by default ({conf})", boot::MAIN_KERNEL));
    match boot::cmdline_drop_in(root, USB, USB_TEXT) {
        Ok(()) => say("USB power saving off on the kernel command line"),
        Err(e) => warn(&format!("could not write {}/{USB} ({e})", boot::CMDLINE_D)),
    }
    match memtest_entry(root) {
        Ok(true) => say("the boot menu lists the memory tester (memtest86+)"),
        Ok(false) => {}
        Err(e) => warn(&format!("could not write {MEMTEST_ENTRY} ({e})")),
    }
    Ok(())
}

/// The end of step 3 on the system at ROOT: the LoaderConfigTimeout an earlier install on this computer left (menu-hidden,
/// from its last start that reached the login screen) removed with `bootctl set-timeout ""`, which RUN starts, so the first
/// start shows the menu for 2 s, as loader.conf says, and the USB stick's systemd-boot, which reads the same variable, shows
/// its menu again. Nothing is written when it is not there. True when it was removed; a warning when bootctl could not remove
/// it (the stick was not started through systemd-boot), never a stop.
pub fn clear_menu_timeout(root: &str, run: Run) -> bool {
    if !sh::exists(&at(root, MENU_TIMEOUT)) {
        return false;
    }
    let (code, said) = run(&["bootctl", "set-timeout", ""]);
    if code == 0 {
        say("removed the boot menu's timeout an earlier install left: the first start shows the menu");
        return true;
    }
    let said = String::from_utf8_lossy(&said);
    warn(&format!(
        "could not remove the boot menu's timeout an earlier install left, so the first start hides the menu (bootctl: {})",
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
    let default = fs::read_to_string(at(root, &conf)).ok().as_deref().and_then(boot::loader_default);
    match default {
        Some(d) if !d.contains(['/', '*', '?', '[']) && non_empty_file(&at(root, &format!("/boot/EFI/Linux/{d}"))) => Ok(n),
        d => Err(format!("{conf}'s default ({}) names no unified kernel image in /boot/EFI/Linux", d.unwrap_or_else(|| "none".into()))),
    }
}

/// A program the last steps run (its arguments): its exit code and what it said, output and errors together.
pub type Run<'a> = &'a mut dyn FnMut(&[&str]) -> (i32, Vec<u8>);

/// Snapshots: snapper on the root subvolume, the system as installed kept for good (important=yes is never cleaned up), the
/// timers.
fn snapshots(run: Run) {
    if sh::subst(&run(&["findmnt", "-no", "FSTYPE", "/"]).1) != "btrfs" {
        return warn("root is not btrfs; skipping snapshots");
    }
    if run(&["snapper", "--no-dbus", "-c", "root", "create-config", "/"]).0 != 0 {
        return warn("snapper create-config failed; no automatic snapshots (system is otherwise fine)");
    }
    say("created snapper config for /");
    let argv = ["snapper", "--no-dbus", "-c", "root", "create", "--description", boot::FRESH_INSTALL, "--userdata", "important=yes"];
    if run(&argv).0 == 0 {
        say("took the fresh-install snapshot");
    } else {
        warn("could not take the fresh-install snapshot");
    }
    if run(&["systemctl", "enable", "snapper-timeline.timer", "snapper-cleanup.timer"]).0 != 0 {
        warn("could not enable snapper timers");
    }
}

/// Steps 4 to 6 on the system at ROOT, whose programs RUN starts: HIBERNATE, then one `mkinitcpio -P` whatever it did, the
/// check of what it built (`rebuilt`), the snapshots, and the keeper's entries for them. The exit code: 1 when the images
/// could not be built or are not what the system's files say.
pub fn last_steps(root: &str, hibernate: &mut dyn FnMut() -> Result<(), ()>, run: Run) -> i32 {
    if hibernate().is_err() {
        warn("hibernate not set up");
    }
    // 5. the UKIs built again with the drop-ins of steps 3 and 4: without this the machines where hibernation was not set up
    // would start without the USB words
    let (code, said) = run(&["mkinitcpio", "-P"]);
    if code != 0 {
        let said = String::from_utf8_lossy(&said);
        let lines: Vec<&str> = said.lines().filter(|l| !l.trim().is_empty()).collect();
        for l in &lines[lines.len().saturating_sub(5)..] {
            println!("  {l}");
        }
        say(&format!("error: the start-up images could not be built again (mkinitcpio -P, exit code {code})"));
        return 1;
    }
    match rebuilt(root) {
        Ok(n) => say(&format!("rebuilt {n} unified kernel images with the system's command line")),
        Err(e) => {
            say(&format!("error: {e}"));
            return 1;
        }
    }
    // 6. snapshots, then the boot menu's older versions: the fresh-install snapshot's entry (the path unit on /.snapshots does
    // not run in the installer's chroot)
    snapshots(run);
    let (code, said) = run(&["labyrinth-boot-keeper", "sync"]);
    for l in String::from_utf8_lossy(&said).lines() {
        println!("{l}");
    }
    if code != 0 {
        warn(&format!("the boot menu's older versions were not made (labyrinth-boot-keeper sync, exit code {code})"));
    }
    0
}

pub fn main() -> i32 {
    sh::set_prog("labyrinth-install-bootfinish");
    // 1. the system must start: systemd-boot and its settings on the EFI partition, a UKI for every preset
    match check("/") {
        Ok(n) => say(&format!("systemd-boot and {n} unified kernel images are in place")),
        Err(e) => {
            say(&format!("error: {e}; the system would not start"));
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
            warn(&format!("could not enable {unit}"));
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
            say("firewall on (incoming blocked, outgoing allowed)");
        } else {
            warn("could not enable the firewall");
        }
    }

    enable_global(
        "/usr/lib/systemd/user/openrazer-daemon.service",
        &["openrazer-daemon.service"],
        "enabled the OpenRazer daemon",
        "could not enable the OpenRazer daemon",
    );
    enable_global(
        "/usr/lib/systemd/user/yggdrasil-weather-record.timer",
        &["yggdrasil-weather-record.timer"],
        "enabled weather recording timer",
        "could not enable the weather recording timer",
    );
    enable_global(
        "/usr/lib/systemd/user/labyrinth-appnet-prepare.service",
        &["labyrinth-appnet-prepare.service"],
        "enabled per-app network rules",
        "could not enable the per-app network rules",
    );
    enable_global(
        "/usr/lib/systemd/user/labyrinth-appnet-ask-agent.service",
        &["labyrinth-appnet-ask-agent.service"],
        "enabled the Ask-before-connecting notifications",
        "could not enable the Ask notifications",
    );
    enable_global(
        "/usr/lib/systemd/user/labyrinth-appusage.service",
        &["labyrinth-appusage.service"],
        "enabled app usage counting",
        "could not enable app usage counting",
    );

    // Heimdall's own defaults (its package knows its units)
    if sh::have("heimdall-enable-defaults") {
        if sh::status(&["heimdall-enable-defaults"]) == 0 {
            say("switched on Heimdall's defaults (DNS block list, threat lists, Wi-Fi checks)");
        } else {
            warn("could not switch on Heimdall's defaults");
        }
    }

    // the malware scan of new downloads, and ClamAV's signatures
    enable_global(
        "/usr/lib/systemd/user/labyrinth-scan.timer",
        &["labyrinth-scan.timer", "labyrinth-scan-watch.service", "labyrinth-scan-full.timer"],
        "enabled the malware scan (watcher, timer and the weekly full scan)",
        "could not enable the downloads malware scan",
    );
    if sh::exists("/usr/bin/yggdrasil-gametime") && sh::exists("/usr/lib/systemd/system/clamav-freshclam-once.timer") {
        sh::quiet(&["systemctl", "disable", "clamav-freshclam.service"]);
        if sh::quiet(&["systemctl", "enable", "clamav-freshclam-once.timer"]) {
            say("enabled ClamAV signature updates (every 2 hours, after games)");
        } else {
            warn("could not enable ClamAV signature updates");
        }
    } else if sh::exists("/usr/lib/systemd/system/clamav-freshclam.service") {
        if sh::quiet(&["systemctl", "enable", "clamav-freshclam.service"]) {
            say("enabled ClamAV signature updates");
        } else {
            warn("could not enable ClamAV signature updates");
        }
    }

    // 2b. zram swap for everyday memory pressure (hibernation uses the swap file below)
    if let Err(e) = sh::install_dir("/etc/systemd", 0o755, None) {
        eprintln!("labyrinth-install-bootfinish: could not make /etc/systemd: {e}");
    }
    match sh::write("/etc/systemd/zram-generator.conf", b"[zram0]\nzram-size = min(ram / 2, 16384)\ncompression-algorithm = zstd\n") {
        Ok(()) => say("configured zram swap"),
        Err(_) => warn("could not configure zram swap"),
    }

    // 3. the boot menu
    if let Err(e) = menu("/") {
        say(&format!("error: {e}"));
        return 1;
    }
    clear_menu_timeout("/", &mut |argv| sh::combined(argv));

    // 4.-6. hibernation, the one rebuild, snapshots
    last_steps("/", &mut hibernate, &mut |argv| sh::combined(argv))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use std::cell::RefCell;
    use std::path::Path;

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
        for (base, _) in KERNELS {
            boot::uki_preset(&root, base).unwrap();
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
                    "linux-cachyos-lts.preset made no unified kernel image at /boot/EFI/Linux/labyrinth-linux-cachyos-lts.efi".to_string(),
                ),
            ] {
                cut(&rel);
                let e = check(&root).unwrap_err();
                assert!(e.starts_with(&said), "{esp}: {e}");
                back(&rel);
            }
            assert_eq!(check(&root), Ok(2));
            put(&root, &format!("{esp}/loader/loader.conf"), b"");
            assert!(check(&root).unwrap_err().contains("loader.conf is missing or empty"));
            put(&root, &format!("{esp}/loader/loader.conf"), b"timeout 2\n");
            put(&root, "/etc/mkinitcpio.d/linux-zen.preset", b"PRESETS=('default')\ndefault_image=\"/boot/initramfs-linux-zen.img\"\n");
            assert_eq!(check(&root).unwrap_err(), "linux-zen.preset makes no unified kernel image");
            for (base, _) in KERNELS.iter().chain([("linux-zen", "")].iter()) {
                fs::remove_file(at(&root, &format!("/etc/mkinitcpio.d/{base}.preset"))).unwrap();
            }
            assert_eq!(check(&root).unwrap_err(), "/etc/mkinitcpio.d has no start-up preset");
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
            assert_eq!(conf, "timeout 2\neditor no\ndefault labyrinth-linux-cachyos.efi\n", "{esp}");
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
            assert_eq!(
                fs::read_to_string(at(&root, MEMTEST_ENTRY)).unwrap(),
                "title Memory test (memtest86+)\nefi /memtest86+/memtest86x64.efi\n"
            );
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

    #[test]
    fn the_resume_words() {
        let text = resume_text("0b5e8f9c-1d2e-4f3a-9b8c-7d6e5f4a3b2c", "533760");
        let words: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
        assert_eq!(words, ["resume=UUID=0b5e8f9c-1d2e-4f3a-9b8c-7d6e5f4a3b2c resume_offset=533760"]);
    }

    #[test]
    fn a_menu_timeout_an_earlier_install_left_is_removed_so_the_first_start_shows_the_menu() {
        let t = TempDir::new();
        let root = installed(&t, "/boot");
        let ran = RefCell::new(Vec::<Vec<String>>::new());
        let mut run = |argv: &[&str]| {
            ran.borrow_mut().push(argv.iter().map(|a| a.to_string()).collect());
            (0, vec![])
        };
        assert!(!clear_menu_timeout(&root, &mut run), "nothing to remove");
        assert!(ran.borrow().is_empty(), "nothing is written when the variable is not there");
        // as efivarfs shows it: the attributes (non-volatile, boot and run time), then "menu-hidden" in UTF-16
        let mut value = vec![7, 0, 0, 0];
        value.extend("menu-hidden\0".encode_utf16().flat_map(u16::to_le_bytes));
        put(&root, MENU_TIMEOUT, &value);
        assert!(clear_menu_timeout(&root, &mut run));
        assert_eq!(ran.into_inner(), [["bootctl", "set-timeout", ""]], "removed with bootctl, once");
        // bootctl refused (the stick was not started through systemd-boot): a warning, never a stop
        let mut refused = |_: &[&str]| (1, b"Not booted with a supported boot loader.\n".to_vec());
        assert!(!clear_menu_timeout(&root, &mut refused));
    }

    #[test]
    fn the_services_include_the_boot_menu_s() {
        assert!(SERVICES.contains(&"labyrinth-boot-menu.service"));
        assert!(!SERVICES.contains(&"labyrinth-boot-menu-initrd.service"), "it runs in the start-up image, not in the system");
        assert!(SERVICES.contains(&"NetworkManager.service"));
        assert!(!SERVICES.iter().any(|s| s.contains("grub")), "no grub-btrfsd");
    }

    /// The last steps on ROOT with HIBERNATED as hibernation's result (it writes the resume drop-in when Ok), FSTYPE as the
    /// root's file system and MKINITCPIO as the build's exit code (it builds for 0); the exit code and the programs run, in
    /// order.
    fn steps(root: &str, hibernated: bool, fstype: &str, mkinitcpio: i32) -> (i32, Vec<String>) {
        let log = RefCell::new(vec![]);
        let mut hibernate = || {
            log.borrow_mut().push("hibernate".to_string());
            if !hibernated {
                return Err(());
            }
            boot::cmdline_drop_in(root, RESUME, &resume_text("1-2", "533760")).unwrap();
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
        let code = last_steps(root, &mut hibernate, &mut run);
        (code, log.into_inner())
    }

    const SNAPSHOTS: [&str; 5] = [
        "findmnt -no FSTYPE /",
        "snapper --no-dbus -c root create-config /",
        "snapper --no-dbus -c root create --description Fresh Labyrinth OS install --userdata important=yes",
        "systemctl enable snapper-timeline.timer snapper-cleanup.timer",
        "labyrinth-boot-keeper sync",
    ];

    #[test]
    fn the_images_are_built_once_after_hibernation_whatever_it_did() {
        for hibernated in [true, false] {
            let t = TempDir::new();
            let root = installed(&t, "/boot");
            menu(&root).unwrap();
            let (code, ran) = steps(&root, hibernated, "btrfs", 0);
            assert_eq!(code, 0);
            let mut want = vec!["hibernate", "mkinitcpio -P"];
            want.extend(SNAPSHOTS);
            assert_eq!(ran, want, "hibernated: {hibernated}");
            // every UKI carries the drop-ins: the USB words always, the resume words when hibernation was set up
            let resume = if hibernated { "resume=UUID=1-2 resume_offset=533760 " } else { "" };
            for (base, _) in KERNELS {
                assert_eq!(
                    boot::uki_cmdline(&at(&root, &format!("/boot/EFI/Linux/labyrinth-{base}.efi"))).unwrap(),
                    format!("quiet splash root=UUID=1 rootflags=subvol=@ rw {resume}usbcore.autosuspend=-1 ")
                );
            }
        }
    }

    #[test]
    fn a_failed_or_stale_build_stops_the_install() {
        let t = TempDir::new();
        let root = installed(&t, "/boot");
        menu(&root).unwrap();
        // mkinitcpio failed: nothing after it runs
        assert_eq!(steps(&root, true, "btrfs", 1), (1, vec!["hibernate".to_string(), "mkinitcpio -P".to_string()]));
        // it exited 0 but left the UKIs as the installer built them, without the drop-ins' words
        let t = TempDir::new();
        let root = installed(&t, "/boot");
        menu(&root).unwrap();
        let mut stale = |argv: &[&str]| -> (i32, Vec<u8>) {
            assert_eq!(argv, ["mkinitcpio", "-P"], "nothing runs after a stale build");
            (0, vec![])
        };
        assert_eq!(last_steps(&root, &mut || Ok(()), &mut stale), 1);
        assert_eq!(
            rebuilt(&root).unwrap_err(),
            "/boot/EFI/Linux/labyrinth-linux-cachyos-lts.efi was not built with the system's command line: it carries \
             'quiet splash root=UUID=1 rootflags=subvol=@ rw'"
        );
        // loader.conf's default must name a UKI that is there: not the installer's pattern, not a kernel without its UKI
        let t = TempDir::new();
        let root = installed(&t, "/boot");
        assert!(rebuilt(&root).unwrap_err().contains("default (labyrinth-*.efi) names no unified kernel image"));
        menu(&root).unwrap();
        boot::test_build(&root);
        assert_eq!(rebuilt(&root), Ok(2));
        fs::remove_file(at(&root, "/etc/mkinitcpio.d/linux-cachyos.preset")).unwrap();
        fs::remove_file(at(&root, "/boot/EFI/Linux/labyrinth-linux-cachyos.efi")).unwrap();
        assert!(rebuilt(&root).unwrap_err().contains("default (labyrinth-linux-cachyos.efi) names no unified kernel image"));
        assert_eq!(steps(&root, true, "btrfs", 0).0, 1, "a build that leaves the default's UKI out stops the install");
    }

    #[test]
    fn snapshots_need_btrfs_and_snapper_and_the_keeper_runs_after_them() {
        let t = TempDir::new();
        let root = installed(&t, "/boot");
        menu(&root).unwrap();
        let (code, ran) = steps(&root, false, "ext4", 0);
        assert_eq!(code, 0);
        assert_eq!(ran, ["hibernate", "mkinitcpio -P", "findmnt -no FSTYPE /", "labyrinth-boot-keeper sync"]);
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
                _ => (0, vec![]),
            }
        };
        assert_eq!(last_steps(&root, &mut || Err(()), &mut run), 0, "snapshots may fail with a warning only");
        assert_eq!(
            log.into_inner(),
            ["mkinitcpio -P", "findmnt -no FSTYPE /", "snapper --no-dbus -c root create-config /", "labyrinth-boot-keeper sync"]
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
