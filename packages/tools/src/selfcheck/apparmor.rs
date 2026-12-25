//! labyrinth-selfcheck's AppArmor line, and `labyrinth-selfcheck --fix-apparmor`, the one step of the program that changes
//! something.
//!
//! The line (LAB-11, LAB-94): AppArmor on or off; on, how many profiles are loaded in each mode, and a warning for a profile
//! in enforce mode that is not on Labyrinth's list of enforcing profiles ([`ENFORCE_ALLOWED`]). Labyrinth loads every profile
//! of the apparmor package that would enforce in complain mode instead (a link for each in /etc/apparmor.d/force-complain),
//! or not at all when it does not bring the profile's program (a link in /etc/apparmor.d/disable); the links are
//! labyrinth-system-files', tests/test_apparmor_profiles.py lists them from the package. One moved back to enforce goes on
//! that list.
//!
//! The fix (LAB-96): an install made before the kernel word was in the installer's kernel options never gets it, since
//! updates do not touch the kernel's command line. As root, `--fix-apparmor` puts [`APPARMOR_WORD`] on it and says to
//! restart. On systemd-boot (a system with the installer's /etc/kernel/cmdline, `boot::Loader`) the word goes into a
//! drop-in of its own, [`DROP_IN`] in /etc/cmdline.d (/etc/kernel/cmdline is the installer's alone), and `mkinitcpio -P`
//! has the unified kernel images made again with it (labyrinth-boot-keeper makes them, and signs them when the Secure Boot
//! keys are there); each must then carry the system's whole line. On GRUB it goes at the end of GRUB_CMDLINE_LINUX_DEFAULT in
//! /etc/default/grub (every other word and line as it was), and grub-mkconfig writes GRUB's menu. It refuses, and changes
//! nothing, when the line is not one it can read for certain or already names another list of security modules.

use super::Status;
use crate::boot::{self, at, Loader};
use crate::{rollback, sh};

/// A line of grub.cfg that starts a menu entry (`^[[:space:]]*menuentry `).
fn menuentry(line: &[u8]) -> bool {
    sh::lstrip(line).starts_with(b"menuentry ")
}

/// The kernel word that switches AppArmor on (linux-cachyos builds it in but leaves it out of its list); it is on the medium's
/// boot entries and in the installer's kernel options (labyrinth-installer.conf).
pub const APPARMOR_WORD: &str = "lsm=landlock,lockdown,yama,integrity,apparmor,bpf";

/// The command that puts it on an installed system's kernel command line.
pub const FIX: &str = "run0 labyrinth-selfcheck --fix-apparmor";

/// The fix's drop-in on systemd-boot, in /etc/cmdline.d.
pub const DROP_IN: &str = "labyrinth-apparmor.conf";

/// Labyrinth's list of profiles allowed to enforce: a profile's full name, which also covers its child profiles and hats
/// (`name//child`). Empty: every profile still starts in complain mode.
pub const ENFORCE_ALLOWED: &[&str] = &[];

/// Security modules a kernel runs whatever its lsm= list says (capability first, IMA and EVM last): the word leaves none out.
const ALWAYS_ON: [&str; 3] = ["capability", "ima", "evm"];

/// How many names of enforcing profiles the line names before "and N more".
const NAMED: usize = 5;

/// AppArmor's own switch and the kernel's list of active security modules, read from `sys` (/sys): (built in, on).
fn state(sys: &str) -> (bool, bool) {
    let read = |p: &str| std::fs::read_to_string(format!("{sys}/{p}")).unwrap_or_default();
    let module = read("module/apparmor/parameters/enabled");
    let listed = read("kernel/security/lsm").trim().split(',').any(|m| m == "apparmor");
    (!module.is_empty(), module.trim() == "Y" && listed)
}

/// The AppArmor line, read from `sys` (/sys): on when its module says Y and it is in the kernel's list of active security
/// modules, then how many profiles are loaded in each mode. Off is a warning that names the fix; so is a profile in enforce mode
/// that is not on [`ENFORCE_ALLOWED`].
pub fn apparmor(sys: &str) -> (Status, String) {
    let (built_in, on) = state(sys);
    if !built_in {
        return (Status::Warn, "this kernel has no AppArmor".into());
    }
    if !on {
        return (Status::Warn, format!("off: {FIX} puts {APPARMOR_WORD} on the kernel's command line; then restart"));
    }
    let Some(loaded) = profiles(&format!("{sys}/kernel/security/apparmor/policy/profiles")) else {
        return (Status::Ok, "on (its profiles could not be read)".into());
    };
    if loaded.is_empty() {
        return (Status::Warn, "on, but no profiles are loaded: sudo systemctl enable --now apparmor.service".into());
    }
    let count = |m: &str| loaded.iter().filter(|(_, mode)| mode == m).count();
    let (enforce, complain) = (count("enforce"), count("complain"));
    let other = loaded.len() - enforce - complain;
    let other = if other > 0 { format!(", {other} in other modes") } else { String::new() };
    let counts = format!("on: {enforce} profiles in enforce mode, {complain} in complain mode{other}");
    let mut stray: Vec<&str> = loaded.iter().filter(|(n, m)| m == "enforce" && !allowed(n)).map(|(n, _)| n.as_str()).collect();
    if stray.is_empty() {
        return (Status::Ok, counts);
    }
    stray.sort_unstable();
    let more = if stray.len() > NAMED { format!(" and {} more", stray.len() - NAMED) } else { String::new() };
    let names = stray[..stray.len().min(NAMED)].join(", ");
    (
        Status::Warn,
        format!(
            "{counts}; enforcing but not on Labyrinth's list: {names}{more} (a link in /etc/apparmor.d/force-complain \
             loads a profile in complain mode from the next start)"
        ),
    )
}

/// On [`ENFORCE_ALLOWED`], itself or as a child of a profile there.
fn allowed(name: &str) -> bool {
    ENFORCE_ALLOWED.iter().any(|a| name == *a || name.strip_prefix(a).is_some_and(|rest| rest.starts_with("//")))
}

/// The loaded profiles under `dir` (AppArmor's policy/profiles: a folder per profile with its `name` and `mode` files, its
/// child profiles in its own `profiles` folder) as (name, mode); None when `dir` cannot be read. Read there because
/// apparmor/profiles, the one list of them all, is root's only. A profile without a name file goes by its folder's name.
fn profiles(dir: &str) -> Option<Vec<(String, String)>> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        let Ok(mode) = std::fs::read_to_string(p.join("mode")) else { continue };
        let name = std::fs::read_to_string(p.join("name"))
            .map(|n| n.trim_end_matches('\n').to_string())
            .unwrap_or_else(|_| e.file_name().to_string_lossy().into_owned());
        out.push((name, mode.trim().to_string()));
        if let Some(children) = profiles(&p.join("profiles").to_string_lossy()) {
            out.extend(children);
        }
    }
    Some(out)
}

/// What the fix does to /etc/default/grub's text.
#[derive(Debug, PartialEq, Eq)]
pub enum GrubEdit {
    /// the text with the word added
    Added(Vec<u8>),
    /// the word is there already
    Present,
    /// not done, and why
    Refused(String),
}

/// [`APPARMOR_WORD`] at the end of GRUB_CMDLINE_LINUX_DEFAULT's value in /etc/default/grub's `text`; every other byte stays.
/// Only a line it can read for certain: one assignment (not commented out), its value in quotes on that line, no shell
/// expansion in it, nothing after it but a comment. A word lsm= with another list, or apparmor=0, is refused.
pub fn add_word(text: &[u8]) -> GrubEdit {
    const KEY: &[u8] = b"GRUB_CMDLINE_LINUX_DEFAULT=";
    let lines: Vec<&[u8]> = text.split_inclusive(|&c| c == b'\n').collect();
    let at: Vec<usize> = (0..lines.len()).filter(|&i| sh::lstrip(lines[i]).starts_with(KEY)).collect();
    let i = match at[..] {
        [] => return GrubEdit::Refused("it has no GRUB_CMDLINE_LINUX_DEFAULT line".into()),
        [i] => i,
        _ => return GrubEdit::Refused("GRUB_CMDLINE_LINUX_DEFAULT is set on more than one line".into()),
    };
    let line = lines[i];
    let start = line.len() - sh::lstrip(line).len() + KEY.len();
    let Some(&q) = line.get(start).filter(|&&c| c == b'"' || c == b'\'') else {
        return GrubEdit::Refused("GRUB_CMDLINE_LINUX_DEFAULT's value is not in quotes".into());
    };
    let Some(len) = line[start + 1..].iter().position(|&c| c == q) else {
        return GrubEdit::Refused("GRUB_CMDLINE_LINUX_DEFAULT's value does not end on its own line".into());
    };
    let (value, rest) = (&line[start + 1..start + 1 + len], &line[start + 2 + len..]);
    if q == b'"' && value.iter().any(|c| matches!(c, b'$' | b'`' | b'\\')) {
        return GrubEdit::Refused("GRUB_CMDLINE_LINUX_DEFAULT's value uses the shell's $, ` or \\".into());
    }
    let after = sh::lstrip(rest);
    if !after.is_empty() && !after.starts_with(b"#") {
        return GrubEdit::Refused("GRUB_CMDLINE_LINUX_DEFAULT's line goes on after its value".into());
    }
    let Ok(value_text) = std::str::from_utf8(value) else {
        return GrubEdit::Refused("GRUB_CMDLINE_LINUX_DEFAULT's value is not text".into());
    };
    let words: Vec<&str> = value_text.split_whitespace().collect();
    if words.contains(&"apparmor=0") {
        return GrubEdit::Refused("its kernel line has apparmor=0, which switches AppArmor off: take that out by hand".into());
    }
    if words.contains(&APPARMOR_WORD) {
        return GrubEdit::Present;
    }
    if let Some(other) = words.iter().find(|w| w.starts_with("lsm=")) {
        return GrubEdit::Refused(format!(
            "its kernel line already has {other}: put apparmor in that list by hand (as in {APPARMOR_WORD})"
        ));
    }
    let gap = if value.is_empty() || value.last().is_some_and(|&c| sh::space(c)) { "" } else { " " };
    let mut out = Vec::with_capacity(text.len() + APPARMOR_WORD.len() + 1);
    lines[..i].iter().for_each(|l| out.extend_from_slice(l));
    out.extend_from_slice(&line[..start + 1 + len]);
    out.extend_from_slice(gap.as_bytes());
    out.extend_from_slice(APPARMOR_WORD.as_bytes());
    out.extend_from_slice(&line[start + 1 + len..]);
    lines[i + 1..].iter().for_each(|l| out.extend_from_slice(l));
    GrubEdit::Added(out)
}

/// The security modules the running kernel has (`lsm`, /sys/kernel/security/lsm) that the word would leave out.
pub fn left_out(lsm: &str) -> Vec<String> {
    let kept: Vec<&str> = APPARMOR_WORD["lsm=".len()..].split(',').collect();
    lsm.trim().split(',').filter(|m| !m.is_empty() && !kept.contains(m) && !ALWAYS_ON.contains(m)).map(String::from).collect()
}

/// `> P` by a new file beside it renamed over it, with P's mode: never half written.
fn replace(p: &str, data: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(p)?.permissions().mode() & 0o7777;
    let tmp = format!("{p}.labyrinth-new");
    let r = (|| {
        sh::write(&tmp, data)?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))?;
        std::fs::rename(&tmp, p)
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// The programs the fix runs (grub-mkconfig, mkinitcpio), with their arguments: the exit code.
pub type Run<'a> = &'a mut dyn FnMut(&[&str]) -> i32;

/// The fix on the system under `root` ("" for this one: its /sys, /proc/cmdline, the apparmor package and its service's link;
/// on systemd-boot its /etc/kernel/cmdline, /etc/cmdline.d and presets, on GRUB its /etc/default/grub and
/// /boot/grub/grub.cfg), with `run` starting grub-mkconfig or mkinitcpio. Ok: what was done (or that nothing was needed);
/// Err: why nothing was changed, or what is left to do.
pub fn fix(root: &str, run: Run) -> Result<String, String> {
    let sys = format!("{root}/sys");
    match state(&sys) {
        (false, _) => return Err("this kernel has no AppArmor built in; nothing changed".into()),
        (true, true) => return Ok("AppArmor is on already; nothing changed".into()),
        (true, false) => {}
    }
    if !sh::exists(&format!("{root}/usr/bin/apparmor_parser")) {
        return Err("the apparmor package is not installed: sudo pacman -S --needed apparmor, then run this again; nothing changed".into());
    }
    let dropped = left_out(&std::fs::read_to_string(format!("{sys}/kernel/security/lsm")).unwrap_or_default());
    if !dropped.is_empty() {
        return Err(format!(
            "the kernel runs {} too, which {APPARMOR_WORD} would leave out: add apparmor to its list by hand; nothing changed",
            dropped.join(", ")
        ));
    }
    let mut done = match Loader::of(root) {
        Loader::SystemdBoot => fix_drop_in(root, run)?,
        Loader::Grub => fix_grub(root, run)?,
    };
    done.push_str(". Restart to switch AppArmor on.");
    if std::fs::symlink_metadata(format!("{root}/etc/systemd/system/multi-user.target.wants/apparmor.service")).is_err() {
        done.push_str("\napparmor.service is not enabled, so no profile would load: sudo systemctl enable apparmor.service");
    }
    Ok(done)
}

/// The word already on this start's kernel line while AppArmor is off: writing it again would not help.
fn still_off(root: &str) -> Result<(), String> {
    let cmdline = std::fs::read_to_string(format!("{root}/proc/cmdline")).unwrap_or_default();
    if cmdline.split_whitespace().any(|w| w == APPARMOR_WORD) {
        return Err(format!(
            "this start's kernel line has {APPARMOR_WORD} and AppArmor is still off: see journalctl -k -g apparmor; nothing changed"
        ));
    }
    Ok(())
}

/// The fix on systemd-boot: [`APPARMOR_WORD`] in /etc/cmdline.d/[`DROP_IN`] unless the line mkinitcpio merges
/// (`boot::cmdline`) has it already, then `mkinitcpio -P`, after which every preset's UKI must carry the whole line. The same
/// refusals as GRUB's for apparmor=0 and another lsm= list. Once the drop-in is written it stays, also when the build fails:
/// the word is what the system is to have, and the next build that succeeds puts it into the images. While a rollback waits for the
/// restart, /boot is the next system's, and nothing is built.
fn fix_drop_in(root: &str, run: Run) -> Result<String, String> {
    if let Some(why) = rollback::restart_first(&at(root, rollback::PENDING)) {
        return Err(format!("{why}; nothing changed"));
    }
    let line = boot::cmdline(root).map_err(|e| format!("the kernel's command line cannot be read ({e}); nothing changed"))?;
    let words: Vec<&str> = line.split_whitespace().collect();
    if words.contains(&"apparmor=0") {
        return Err(format!(
            "the kernel's command line has apparmor=0, which switches AppArmor off: take that out of {} or {} by hand; nothing changed",
            boot::CMDLINE,
            boot::CMDLINE_D
        ));
    }
    let added = if words.contains(&APPARMOR_WORD) {
        still_off(root)?;
        false
    } else if let Some(other) = words.iter().find(|w| w.starts_with("lsm=")) {
        return Err(format!(
            "the kernel's command line already has {other}: put apparmor in that list by hand (as in {APPARMOR_WORD}); nothing changed"
        ));
    } else {
        let text = format!("# labyrinth-selfcheck --fix-apparmor: the kernel's security modules, AppArmor among them\n{APPARMOR_WORD}\n");
        boot::cmdline_drop_in(root, DROP_IN, &text)
            .map_err(|e| format!("cannot write {}/{DROP_IN} ({e}); nothing changed", boot::CMDLINE_D))?;
        true
    };
    let file = format!("{}/{DROP_IN}", boot::CMDLINE_D);
    let kept = if added { format!("; {file} has {APPARMOR_WORD} now") } else { String::new() };
    let code = run(&["mkinitcpio", "-P"]);
    let carried = boot::ukis_carry_cmdline(root);
    if code != 0 {
        return Err(match carried {
            // (An image of somebody's own preset that nothing signs is an error, and one that is made again is unsigned again. After any
            // other error an image can have the word and lack something else.)
            Ok(n) if n > 0 => format!(
                "mkinitcpio -P ended with an error (exit code {code}), though each start-up image carries the word{kept}: put right what \
                 it said and run sudo mkinitcpio -P again; an image that it only calls not signed is to be signed as it says instead. \
                 Then restart"
            ),
            _ => format!(
                "mkinitcpio -P failed (exit code {code}), so the start-up images may not carry the word{kept}: put right what it said, \
                 then run sudo mkinitcpio -P and restart"
            ),
        });
    }
    carried.map_err(|e| format!("after mkinitcpio -P, {e}{kept}"))?;
    Ok(if added {
        format!("added {APPARMOR_WORD} to the kernel's command line in {file} and built the start-up images again (mkinitcpio -P)")
    } else {
        format!("the kernel's command line has {APPARMOR_WORD} already; built the start-up images again (mkinitcpio -P)")
    })
}

/// The fix on GRUB: the word on GRUB_CMDLINE_LINUX_DEFAULT (`add_word`), then GRUB's menu written to grub.cfg.new and put in
/// place only when it has menu entries; when grub-mkconfig fails, /etc/default/grub goes back to what it was.
fn fix_grub(root: &str, run: Run) -> Result<String, String> {
    let (grub, cfg) = (format!("{root}/etc/default/grub"), format!("{root}/boot/grub/grub.cfg"));
    if !sh::is_file(&cfg) {
        return Err(format!("there is no {cfg}: this system's boot menu is not GRUB's at the usual place; nothing changed"));
    }
    let old = std::fs::read(&grub).map_err(|e| format!("cannot read {grub} ({e}); nothing changed"))?;
    let added = match add_word(&old) {
        GrubEdit::Added(new) => {
            replace(&grub, &new).map_err(|e| format!("cannot write {grub} ({e}); nothing changed"))?;
            true
        }
        GrubEdit::Present => {
            still_off(root)?;
            false
        }
        GrubEdit::Refused(why) => return Err(format!("{grub}: {why}; nothing changed")),
    };
    let new = format!("{cfg}.new");
    let placed = if run(&["grub-mkconfig", "-o", new.as_str()]) != 0 {
        Err("grub-mkconfig failed".to_string())
    } else if !sh::grep(&new, menuentry) {
        Err("grub-mkconfig wrote no menu entries".to_string())
    } else {
        std::fs::rename(&new, &cfg).map_err(|e| e.to_string())
    };
    if let Err(e) = placed {
        let _ = sh::rm_f(&new);
        let back = if added && replace(&grub, &old).is_err() {
            format!("; {grub} has the word now, and could not be put back")
        } else {
            format!("; {grub} is as it was")
        };
        return Err(format!("{cfg} was not written ({e}){back}"));
    }
    Ok(if added {
        format!("added {APPARMOR_WORD} to GRUB_CMDLINE_LINUX_DEFAULT in {grub} and wrote {cfg}")
    } else {
        format!("{grub} has {APPARMOR_WORD} already; wrote {cfg} again")
    })
}

/// `labyrinth-selfcheck --fix-apparmor`: the fix on this system, as root only.
pub fn fix_main() -> i32 {
    if crate::py::geteuid() != 0 {
        eprintln!("labyrinth-selfcheck: --fix-apparmor changes the kernel's command line and the boot files: {FIX}");
        return 1;
    }
    match fix("", &mut |argv: &[&str]| sh::status(argv)) {
        Ok(done) => {
            println!("{done}");
            0
        }
        Err(why) => {
            eprintln!("labyrinth-selfcheck: {why}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    /// A made-up /sys: AppArmor's module switch, the kernel's active list and its loaded profiles (`name` and the `mode` file).
    fn sys(enabled: Option<&str>, lsm: &str, profiles: &[(&str, &str)]) -> TempDir {
        let d = TempDir::new();
        if let Some(e) = enabled {
            std::fs::create_dir_all(d.p("module/apparmor/parameters")).unwrap();
            std::fs::write(d.p("module/apparmor/parameters/enabled"), e).unwrap();
        }
        std::fs::create_dir_all(d.p("kernel/security/apparmor/policy/profiles")).unwrap();
        std::fs::write(d.p("kernel/security/lsm"), lsm).unwrap();
        for (path, mode) in profiles {
            let at = d.p(&format!("kernel/security/apparmor/policy/profiles/{path}"));
            std::fs::create_dir_all(&at).unwrap();
            std::fs::write(format!("{at}/mode"), format!("{mode}\n")).unwrap();
            // the kernel's name file: the full name, a child's with its parent's in front
            let name: Vec<&str> = path.split("/profiles/").map(|p| p.rsplit_once('.').map_or(p, |(n, _)| n)).collect();
            std::fs::write(format!("{at}/name"), format!("{}\n", name.join("//"))).unwrap();
        }
        d
    }

    const ON: &str = "capability,landlock,lockdown,yama,apparmor,bpf";
    const OFF: &str = "capability,landlock,lockdown,yama,bpf";

    #[test]
    fn a_menu_entry_line() {
        assert!(menuentry(b"menuentry 'Labyrinth OS' {") && menuentry(b" \tmenuentry 'x'"));
        assert!(!menuentry(b"submenu 'x'") && !menuentry(b"#menuentry 'x'") && !menuentry(b"menuentry_id_option=x"));
    }

    #[test]
    fn apparmor_on_counts_its_profiles_by_mode() {
        let profiles = [
            ("ping.1", "complain"),
            ("avahi-daemon.2", "complain"),
            ("vivaldi-bin.3", "unconfined"),
            ("heimdalld.4", "complain"),
            // a child profile sits in its parent's own profiles folder
            ("nvidia_modprobe.5", "complain"),
            ("nvidia_modprobe.5/profiles/kmod.6", "complain"),
        ];
        let d = sys(Some("Y\n"), ON, &profiles);
        assert_eq!(apparmor(&d.p("")), (Status::Ok, "on: 0 profiles in enforce mode, 5 in complain mode, 1 in other modes".into()));
        let d = sys(Some("Y\n"), ON, &[("ping.1", "complain"), ("heimdalld.2", "complain")]);
        assert_eq!(apparmor(&d.p("")).1, "on: 0 profiles in enforce mode, 2 in complain mode");
    }

    /// LAB-94: a profile in enforce mode that is not on Labyrinth's list is a warning, by name (the first five, then a count).
    #[test]
    fn apparmor_names_the_profiles_that_enforce_without_being_on_the_list() {
        let profiles = [
            ("ping.1", "enforce"),
            ("avahi-daemon.2", "enforce"),
            ("vivaldi-bin.3", "unconfined"),
            ("unix-chkpwd.4", "complain"),
            ("nvidia_modprobe.5", "enforce"),
            ("nvidia_modprobe.5/profiles/kmod.6", "enforce"),
            ("zgrep.7", "enforce"),
            ("traceroute.8", "enforce"),
        ];
        let d = sys(Some("Y\n"), ON, &profiles);
        let (s, detail) = apparmor(&d.p(""));
        assert_eq!(s, Status::Warn);
        assert_eq!(
            detail,
            "on: 6 profiles in enforce mode, 1 in complain mode, 1 in other modes; enforcing but not on Labyrinth's list: \
             avahi-daemon, nvidia_modprobe, nvidia_modprobe//kmod, ping, traceroute and 1 more (a link in \
             /etc/apparmor.d/force-complain loads a profile in complain mode from the next start)"
        );
        let d = sys(Some("Y\n"), ON, &[("ping.1", "enforce")]);
        assert!(apparmor(&d.p("")).1.ends_with(
            "on Labyrinth's list: ping (a link in /etc/apparmor.d/force-complain loads a profile in complain mode from the next start)"
        ));
    }

    #[test]
    fn the_list_covers_a_profile_and_its_children_only() {
        assert!(ENFORCE_ALLOWED.is_empty(), "every profile starts in complain mode until the owner moves one back (LAB-94)");
        assert!(!allowed("ping"));
    }

    #[test]
    fn apparmor_off_is_a_warning_that_names_the_fix() {
        // built into the kernel but not in its list (linux-cachyos without the word): the module says N
        let d = sys(Some("N\n"), OFF, &[]);
        assert_eq!(
            apparmor(&d.p("")),
            (
                Status::Warn,
                "off: run0 labyrinth-selfcheck --fix-apparmor puts lsm=landlock,lockdown,yama,integrity,apparmor,bpf on the \
                 kernel's command line; then restart"
                    .into()
            )
        );
        // the switch says Y but another module took its place in the list: still off
        let d = sys(Some("Y"), OFF, &[]);
        assert_eq!(apparmor(&d.p("")).0, Status::Warn);
        // a kernel without it
        let d = sys(None, OFF, &[]);
        assert_eq!(apparmor(&d.p("")), (Status::Warn, "this kernel has no AppArmor".into()));
    }

    #[test]
    fn apparmor_on_without_profiles_or_their_folder() {
        // on, but apparmor.service loaded nothing
        let d = sys(Some("Y\n"), ON, &[]);
        let (s, detail) = apparmor(&d.p(""));
        assert_eq!(s, Status::Warn);
        assert!(detail.contains("apparmor.service"), "{detail}");
        // on, and the folder cannot be read: no count, no warning
        std::fs::remove_dir_all(d.p("kernel/security/apparmor")).unwrap();
        assert_eq!(apparmor(&d.p("")), (Status::Ok, "on (its profiles could not be read)".into()));
    }

    fn added(text: &str) -> String {
        match add_word(text.as_bytes()) {
            GrubEdit::Added(t) => String::from_utf8(t).unwrap(),
            other => panic!("{other:?} for {text:?}"),
        }
    }

    fn refused(text: &str) -> String {
        match add_word(text.as_bytes()) {
            GrubEdit::Refused(why) => why,
            other => panic!("{other:?} for {text:?}"),
        }
    }

    /// LAB-96: the word goes at the end of the value; every other byte of the file stays as it was.
    #[test]
    fn the_word_goes_on_the_line_and_nothing_else_changes() {
        let grub = "# GRUB boot loader configuration\nGRUB_DEFAULT=0\n#GRUB_CMDLINE_LINUX_DEFAULT=\"old\"\n\
                    GRUB_CMDLINE_LINUX_DEFAULT=\"quiet splash nvidia_drm.modeset=1 resume=UUID=x resume_offset=1\"\n\
                    GRUB_CMDLINE_LINUX=\"\"\nGRUB_THEME=\"/usr/share/grub/themes/evodevo/theme.txt\"";
        let want = grub.replace("resume_offset=1\"", &format!("resume_offset=1 {APPARMOR_WORD}\""));
        assert_eq!(added(grub), want, "the last line keeps having no newline");
        assert_eq!(added("GRUB_CMDLINE_LINUX_DEFAULT=''\n"), format!("GRUB_CMDLINE_LINUX_DEFAULT='{APPARMOR_WORD}'\n"));
        assert_eq!(added("GRUB_CMDLINE_LINUX_DEFAULT='a \"b\" '\n"), format!("GRUB_CMDLINE_LINUX_DEFAULT='a \"b\" {APPARMOR_WORD}'\n"));
        assert_eq!(
            added("  GRUB_CMDLINE_LINUX_DEFAULT=\"q\" # mine\n"),
            format!("  GRUB_CMDLINE_LINUX_DEFAULT=\"q {APPARMOR_WORD}\" # mine\n")
        );
        // idempotent: a second run finds it there
        assert_eq!(add_word(added("GRUB_CMDLINE_LINUX_DEFAULT=\"quiet\"\n").as_bytes()), GrubEdit::Present);
    }

    #[test]
    fn a_line_it_cannot_read_for_certain_is_refused() {
        assert!(refused("GRUB_DEFAULT=0\n").contains("no GRUB_CMDLINE_LINUX_DEFAULT"));
        assert!(refused("GRUB_CMDLINE_LINUX_DEFAULT=\"a\"\nGRUB_CMDLINE_LINUX_DEFAULT=\"$GRUB_CMDLINE_LINUX_DEFAULT b\"\n")
            .contains("more than one"));
        assert!(refused("GRUB_CMDLINE_LINUX_DEFAULT=quiet\n").contains("not in quotes"));
        assert!(refused("GRUB_CMDLINE_LINUX_DEFAULT=\"quiet\nsplash\"\n").contains("does not end"));
        assert!(refused("GRUB_CMDLINE_LINUX_DEFAULT=\"quiet $EXTRA\"\n").contains("shell"));
        assert!(refused("GRUB_CMDLINE_LINUX_DEFAULT=\"quiet\" EXTRA=1\n").contains("goes on"));
        assert!(refused("GRUB_CMDLINE_LINUX_DEFAULT=\"quiet apparmor=0\"\n").contains("apparmor=0"));
        let other = refused("GRUB_CMDLINE_LINUX_DEFAULT=\"quiet lsm=landlock,yama,bpf\"\n");
        assert!(other.contains("already has lsm=landlock,yama,bpf"), "{other}");
        // single quotes take $ as it is
        assert!(matches!(add_word(b"GRUB_CMDLINE_LINUX_DEFAULT='a$b'\n"), GrubEdit::Added(_)));
    }

    #[test]
    fn the_word_leaves_out_no_module_the_kernel_runs() {
        assert!(left_out(OFF).is_empty());
        assert!(left_out("capability,landlock,lockdown,yama,bpf,ima,evm\n").is_empty());
        assert_eq!(left_out("capability,lockdown,yama,selinux,bpf"), ["selinux"]);
    }

    /// A system for the fix: /sys with AppArmor built in but off, the apparmor package and its service's link, /etc/default/grub
    /// (`grub`), /proc/cmdline, and a stand-in grub-mkconfig (`mkconfig`'s body) that records its arguments.
    fn system(grub: &str, mkconfig: &str) -> (TempDir, String) {
        let d = TempDir::new();
        for dir in ["sys/module/apparmor/parameters", "sys/kernel/security", "usr/bin", "etc/default", "boot/grub", "proc", "bin"] {
            std::fs::create_dir_all(d.p(dir)).unwrap();
        }
        std::fs::write(d.p("sys/module/apparmor/parameters/enabled"), "N\n").unwrap();
        std::fs::write(d.p("sys/kernel/security/lsm"), OFF).unwrap();
        std::fs::write(d.p("usr/bin/apparmor_parser"), "").unwrap();
        std::fs::create_dir_all(d.p("etc/systemd/system/multi-user.target.wants")).unwrap();
        std::os::unix::fs::symlink(
            "/usr/lib/systemd/system/apparmor.service",
            d.p("etc/systemd/system/multi-user.target.wants/apparmor.service"),
        )
        .unwrap();
        std::fs::write(d.p("etc/default/grub"), grub).unwrap();
        std::fs::write(d.p("proc/cmdline"), "BOOT_IMAGE=/vmlinuz-linux-cachyos quiet\n").unwrap();
        std::fs::write(d.p("boot/grub/grub.cfg"), "the installer's menu\n").unwrap();
        let mk = d.p("bin/grub-mkconfig");
        crate::testutil::script(&mk, &format!("echo \"$@\" >> '{}'\n{mkconfig}", d.p("mkconfig-ran")));
        (d, mk)
    }

    /// The made-up system's folder, as the fix takes it (no / at the end).
    fn root(d: &TempDir) -> String {
        d.0.to_string_lossy().into_owned()
    }

    const MENU: &str = "printf 'menuentry \"Labyrinth OS\" {\\n}\\n' > \"$2\"";

    /// The stand-in grub-mkconfig at MK as the fix's programs: on GRUB nothing else runs.
    fn grub_mkconfig(mk: &str) -> impl FnMut(&[&str]) -> i32 + '_ {
        move |argv: &[&str]| {
            assert_eq!(argv[0], "grub-mkconfig", "{argv:?}");
            sh::status(&[&[mk], &argv[1..]].concat())
        }
    }
    const GRUB: &str = "GRUB_DEFAULT=0\nGRUB_CMDLINE_LINUX_DEFAULT=\"quiet splash\"\nGRUB_CMDLINE_LINUX=\"\"\n";

    #[test]
    fn the_fix_adds_the_word_writes_the_menu_and_says_to_restart() {
        let (d, mk) = system(GRUB, MENU);
        let done = fix(&root(&d), &mut grub_mkconfig(&mk)).unwrap();
        assert!(done.starts_with(&format!("added {APPARMOR_WORD} to GRUB_CMDLINE_LINUX_DEFAULT in {}", d.p("etc/default/grub"))), "{done}");
        assert!(done.ends_with("Restart to switch AppArmor on."), "{done}");
        assert_eq!(
            std::fs::read_to_string(d.p("etc/default/grub")).unwrap(),
            GRUB.replace("splash\"", &format!("splash {APPARMOR_WORD}\""))
        );
        assert_eq!(std::fs::read_to_string(d.p("boot/grub/grub.cfg")).unwrap(), "menuentry \"Labyrinth OS\" {\n}\n");
        assert_eq!(std::fs::read_to_string(d.p("mkconfig-ran")).unwrap(), format!("-o {}\n", d.p("boot/grub/grub.cfg.new")));
        assert!(!sh::exists(&d.p("boot/grub/grub.cfg.new")) && !sh::exists(&d.p("etc/default/grub.labyrinth-new")));
        // run again before the restart: the word is there, the menu is written again, the file stays as it is
        let again = fix(&root(&d), &mut grub_mkconfig(&mk)).unwrap();
        assert!(again.contains("has lsm=landlock,lockdown,yama,integrity,apparmor,bpf already; wrote"), "{again}");
        assert_eq!(std::fs::read_to_string(d.p("etc/default/grub")).unwrap().matches(APPARMOR_WORD).count(), 1);
    }

    #[test]
    fn the_fix_keeps_the_grub_file_when_grub_mkconfig_fails() {
        // grub-mkconfig fails; then one that writes a menu without entries
        for body in ["exit 1", "printf '' > \"$2\""] {
            let (d, mk) = system(GRUB, body);
            let why = fix(&root(&d), &mut grub_mkconfig(&mk)).unwrap_err();
            assert!(why.ends_with(&format!("{} is as it was", d.p("etc/default/grub"))), "{why}");
            assert_eq!(std::fs::read_to_string(d.p("etc/default/grub")).unwrap(), GRUB);
            assert_eq!(std::fs::read_to_string(d.p("boot/grub/grub.cfg")).unwrap(), "the installer's menu\n");
            assert!(!sh::exists(&d.p("boot/grub/grub.cfg.new")));
        }
    }

    #[test]
    fn the_fix_refuses_and_changes_nothing() {
        let unchanged = |d: &TempDir, grub: &str| {
            assert_eq!(std::fs::read_to_string(d.p("etc/default/grub")).unwrap(), grub);
            assert!(!sh::exists(&d.p("mkconfig-ran")), "grub-mkconfig did not run");
        };
        // another list of security modules on the line
        let other = "GRUB_CMDLINE_LINUX_DEFAULT=\"quiet lsm=landlock,yama\"\n";
        let (d, mk) = system(other, MENU);
        let why = fix(&root(&d), &mut grub_mkconfig(&mk)).unwrap_err();
        assert!(why.contains("already has lsm=landlock,yama") && why.ends_with("nothing changed"), "{why}");
        unchanged(&d, other);
        // the kernel runs a module the word would leave out
        let (d, mk) = system(GRUB, MENU);
        std::fs::write(d.p("sys/kernel/security/lsm"), "capability,landlock,lockdown,yama,selinux,bpf").unwrap();
        assert!(fix(&root(&d), &mut grub_mkconfig(&mk)).unwrap_err().starts_with("the kernel runs selinux too"));
        unchanged(&d, GRUB);
        // no apparmor package
        let (d, mk) = system(GRUB, MENU);
        std::fs::remove_file(d.p("usr/bin/apparmor_parser")).unwrap();
        assert!(fix(&root(&d), &mut grub_mkconfig(&mk)).unwrap_err().contains("sudo pacman -S --needed apparmor"));
        unchanged(&d, GRUB);
        // the word on this start's kernel line already, and AppArmor still off: writing the menu again would not help
        let (d, mk) = system(&GRUB.replace("splash\"", &format!("splash {APPARMOR_WORD}\"")), MENU);
        std::fs::write(d.p("proc/cmdline"), format!("BOOT_IMAGE=/vmlinuz quiet {APPARMOR_WORD}\n")).unwrap();
        assert!(fix(&root(&d), &mut grub_mkconfig(&mk)).unwrap_err().contains("journalctl -k -g apparmor"));
        // on already, or not in this kernel at all
        let (d, mk) = system(GRUB, MENU);
        std::fs::write(d.p("sys/module/apparmor/parameters/enabled"), "Y\n").unwrap();
        std::fs::write(d.p("sys/kernel/security/lsm"), ON).unwrap();
        assert_eq!(fix(&root(&d), &mut grub_mkconfig(&mk)).unwrap(), "AppArmor is on already; nothing changed");
        unchanged(&d, GRUB);
        std::fs::remove_dir_all(d.p("sys/module/apparmor")).unwrap();
        assert!(fix(&root(&d), &mut grub_mkconfig(&mk)).unwrap_err().starts_with("this kernel has no AppArmor"));
        unchanged(&d, GRUB);
        // GRUB's menu is not at the usual place; no /etc/default/grub
        let (d, mk) = system(GRUB, MENU);
        std::fs::remove_file(d.p("boot/grub/grub.cfg")).unwrap();
        assert!(fix(&root(&d), &mut grub_mkconfig(&mk)).unwrap_err().contains("not GRUB's at the usual place"));
        unchanged(&d, GRUB);
        let (d, mk) = system(GRUB, MENU);
        std::fs::remove_file(d.p("etc/default/grub")).unwrap();
        assert!(fix(&root(&d), &mut grub_mkconfig(&mk)).unwrap_err().starts_with(&format!("cannot read {}", d.p("etc/default/grub"))));
        assert!(!sh::exists(&d.p("mkconfig-ran")));
    }

    #[test]
    fn the_fix_says_when_the_service_is_not_enabled() {
        let (d, mk) = system(GRUB, MENU);
        std::fs::remove_file(d.p("etc/systemd/system/multi-user.target.wants/apparmor.service")).unwrap();
        assert!(fix(&root(&d), &mut grub_mkconfig(&mk))
            .unwrap()
            .ends_with("\napparmor.service is not enabled, so no profile would load: sudo systemctl enable apparmor.service"));
    }

    const KERNELS: [(&str, &str); 2] = [("linux-cachyos", "6.18.1-2-cachyos"), ("linux-cachyos-lts", "6.12.9-1-cachyos-lts")];

    /// A system on systemd-boot for the fix: /sys with AppArmor built in but off, the apparmor package and its service's link
    /// (`system`'s, without GRUB's files), the installer's /etc/kernel/cmdline (LINE), and two kernels with their UKI presets
    /// and UKIs built from it.
    fn sd_system(line: &str) -> TempDir {
        let (d, _) = system(GRUB, MENU);
        std::fs::remove_dir_all(d.p("boot/grub")).unwrap();
        std::fs::remove_file(d.p("etc/default/grub")).unwrap();
        let r = root(&d);
        boot::test_system(&r, "labyrinth", &KERNELS);
        std::fs::create_dir_all(d.p("etc/kernel")).unwrap();
        std::fs::write(d.p("etc/kernel/cmdline"), line).unwrap();
        for (base, version) in KERNELS {
            boot::uki_preset(&r, base, version).unwrap();
        }
        boot::test_build(&r);
        d
    }

    /// mkinitcpio as the fix's programs: each call recorded in RAN; with exit code 0 it builds the UKIs at ROOT, unless STALE.
    fn mkinitcpio<'a>(root: &'a str, code: i32, stale: bool, ran: &'a mut Vec<String>) -> impl FnMut(&[&str]) -> i32 + 'a {
        move |argv: &[&str]| {
            ran.push(argv.join(" "));
            assert_eq!(argv, ["mkinitcpio", "-P"], "only mkinitcpio runs on systemd-boot");
            if code == 0 && !stale {
                boot::test_build(root);
            }
            code
        }
    }

    const SD_LINE: &str = "quiet splash root=UUID=1 rootflags=subvol=@ rw\n";

    /// On systemd-boot the word goes into its own drop-in, never into the installer's /etc/kernel/cmdline, and every UKI is
    /// built again with it; a second run before the restart builds them again and adds nothing.
    #[test]
    fn the_fix_on_systemd_boot_writes_a_drop_in_and_builds_the_images() {
        let d = sd_system(SD_LINE);
        let r = root(&d);
        let mut ran = vec![];
        let done = fix(&r, &mut mkinitcpio(&r, 0, false, &mut ran)).unwrap();
        assert_eq!(
            done,
            format!(
                "added {APPARMOR_WORD} to the kernel's command line in /etc/cmdline.d/labyrinth-apparmor.conf and built the start-up \
                 images again (mkinitcpio -P). Restart to switch AppArmor on."
            )
        );
        assert_eq!(ran, ["mkinitcpio -P"]);
        assert_eq!(
            std::fs::read_to_string(d.p("etc/cmdline.d/labyrinth-apparmor.conf")).unwrap(),
            format!("# labyrinth-selfcheck --fix-apparmor: the kernel's security modules, AppArmor among them\n{APPARMOR_WORD}\n")
        );
        assert_eq!(std::fs::read_to_string(d.p("etc/kernel/cmdline")).unwrap(), SD_LINE, "the installer's file is never written");
        for (base, _) in KERNELS {
            assert_eq!(
                boot::uki_cmdline(&d.p(&format!("boot/EFI/Linux/labyrinth-{base}.efi"))).unwrap(),
                format!("quiet splash root=UUID=1 rootflags=subvol=@ rw {APPARMOR_WORD} ")
            );
        }
        assert!(!sh::exists(&d.p("etc/default/grub")) && !sh::exists(&d.p("boot/grub")), "nothing of GRUB's");
        let again = fix(&r, &mut mkinitcpio(&r, 0, false, &mut ran)).unwrap();
        assert!(again.starts_with(&format!("the kernel's command line has {APPARMOR_WORD} already; built the start-up images again")));
        assert_eq!(ran.len(), 2);
        assert_eq!(std::fs::read_to_string(d.p("etc/cmdline.d/labyrinth-apparmor.conf")).unwrap().matches(APPARMOR_WORD).count(), 1);
        // the service's link missing: said, as on GRUB
        std::fs::remove_file(d.p("etc/systemd/system/multi-user.target.wants/apparmor.service")).unwrap();
        assert!(fix(&r, &mut mkinitcpio(&r, 0, false, &mut ran)).unwrap().ends_with("sudo systemctl enable apparmor.service"));
    }

    #[test]
    fn the_fix_on_systemd_boot_refuses_and_changes_nothing() {
        for (line, why) in [
            (
                "quiet apparmor=0 rw\n",
                "has apparmor=0, which switches AppArmor off: take that out of /etc/kernel/cmdline or /etc/cmdline.d",
            ),
            ("quiet lsm=landlock,yama rw\n", "already has lsm=landlock,yama: put apparmor in that list by hand"),
        ] {
            let d = sd_system(line);
            let r = root(&d);
            let mut ran = vec![];
            let err = fix(&r, &mut mkinitcpio(&r, 0, false, &mut ran)).unwrap_err();
            assert!(err.contains(why) && err.ends_with("nothing changed"), "{err}");
            assert!(ran.is_empty() && !sh::exists(&d.p("etc/cmdline.d")), "{line}");
        }
        // the word on this start's line already (the installer's own options), and AppArmor still off
        let d = sd_system(&format!("quiet {APPARMOR_WORD} rw\n"));
        let r = root(&d);
        std::fs::write(d.p("proc/cmdline"), format!("quiet {APPARMOR_WORD} rw\n")).unwrap();
        let mut ran = vec![];
        assert!(fix(&r, &mut mkinitcpio(&r, 0, false, &mut ran)).unwrap_err().contains("journalctl -k -g apparmor"));
        assert!(ran.is_empty());
        // a rollback waits for the restart: what is on /boot is the next system's
        let d = sd_system(SD_LINE);
        let r = root(&d);
        std::fs::create_dir_all(d.p("run")).unwrap();
        std::fs::write(d.p("run/labyrinth-rollback-pending"), "the rollback to snapshot 7\n").unwrap();
        let why = "restart first: the rollback to snapshot 7 waits for the restart, and start-up images built now would take the place \
                   of the next system's; nothing changed";
        assert_eq!(fix(&r, &mut mkinitcpio(&r, 0, false, &mut ran)).unwrap_err(), why);
        assert!(ran.is_empty() && !sh::exists(&d.p("etc/cmdline.d")));
    }

    /// A build that fails, or exits 0 and leaves the UKIs as they were: an error that says what is left to do; the drop-in
    /// stays, so the next build that succeeds puts the word in.
    #[test]
    fn the_fix_on_systemd_boot_when_the_build_fails() {
        let d = sd_system(SD_LINE);
        let r = root(&d);
        let mut ran = vec![];
        let err = fix(&r, &mut mkinitcpio(&r, 1, false, &mut ran)).unwrap_err();
        assert_eq!(
            err,
            format!(
                "mkinitcpio -P failed (exit code 1), so the start-up images may not carry the word; \
                 /etc/cmdline.d/labyrinth-apparmor.conf has {APPARMOR_WORD} now: put right what it said, then run sudo \
                 mkinitcpio -P and restart"
            )
        );
        assert!(sh::exists(&d.p("etc/cmdline.d/labyrinth-apparmor.conf")));
        // the images are made, and one of somebody's own preset is not signed: it would not be after another run either
        let made_all_the_same = |argv: &[&str]| {
            boot::test_build(&r);
            i32::from(argv == ["mkinitcpio", "-P"])
        };
        let err = fix(&r, &mut { made_all_the_same }).unwrap_err();
        assert_eq!(
            err,
            "mkinitcpio -P ended with an error (exit code 1), though each start-up image carries the word: put right what it said \
             and run sudo mkinitcpio -P again; an image that it only calls not signed is to be signed as it says instead. Then restart"
        );
        // there is no image that could carry it
        for file in std::fs::read_dir(d.p("boot/EFI/Linux")).unwrap() {
            std::fs::remove_file(file.unwrap().path()).unwrap();
        }
        let err = fix(&r, &mut |_: &[&str]| 1).unwrap_err();
        assert!(err.starts_with("mkinitcpio -P failed (exit code 1), so the start-up images may not carry the word: "), "{err}");
        // nor a preset that one would be made by
        std::fs::remove_dir_all(d.p("etc/mkinitcpio.d")).unwrap();
        assert_eq!(boot::ukis_carry_cmdline(&r), Ok(0));
        assert_eq!(fix(&r, &mut |_: &[&str]| 1).unwrap_err(), err);
        let d = sd_system(SD_LINE);
        let r = root(&d);
        std::fs::create_dir_all(d.p("etc/cmdline.d")).unwrap();
        std::fs::write(d.p("etc/cmdline.d/labyrinth-apparmor.conf"), format!("{APPARMOR_WORD}\n")).unwrap();
        let err = fix(&r, &mut mkinitcpio(&r, 0, true, &mut ran)).unwrap_err();
        assert_eq!(
            err,
            "after mkinitcpio -P, /boot/EFI/Linux/labyrinth-linux-cachyos.efi was not built with the system's command line: it \
             carries 'quiet splash root=UUID=1 rootflags=subvol=@ rw'"
        );
        assert_eq!(ran, ["mkinitcpio -P", "mkinitcpio -P"]);
        assert!(fix(&r, &mut mkinitcpio(&r, 0, false, &mut ran)).unwrap().contains("already; built the start-up images again"));
    }
}
