//! labyrinth-selfcheck's AppArmor line (LAB-11, LAB-94): AppArmor on or off; on, how many profiles are loaded in each mode,
//! and a warning for a profile in enforce mode that is not on Labyrinth's list of enforcing profiles ([`ENFORCE_ALLOWED`]).
//! Labyrinth loads every profile of the apparmor package that would enforce in complain mode instead (a link for each in
//! /etc/apparmor.d/force-complain, from labyrinth-system-files; tests/test_apparmor_profiles.py lists them from the package);
//! one moved back to enforce goes on that list.

use super::Status;

/// The kernel word that switches AppArmor on (linux-cachyos builds it in but leaves it out of its list); it is on the medium's
/// boot entries and in the installer's kernel options (labyrinth-installer.conf).
pub const APPARMOR_WORD: &str = "lsm=landlock,lockdown,yama,integrity,apparmor,bpf";

/// Labyrinth's list of profiles allowed to enforce: a profile's full name, which also covers its child profiles and hats
/// (`name//child`). Empty: every profile still starts in complain mode.
pub const ENFORCE_ALLOWED: &[&str] = &[];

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
/// modules, then how many profiles are loaded in each mode. Off is a warning that says what to do; so is a profile in enforce
/// mode that is not on [`ENFORCE_ALLOWED`].
pub fn apparmor(sys: &str) -> (Status, String) {
    let (built_in, on) = state(sys);
    if !built_in {
        return (Status::Warn, "this kernel has no AppArmor".into());
    }
    if !on {
        let what = format!(
            "off: add {APPARMOR_WORD} to GRUB_CMDLINE_LINUX_DEFAULT in /etc/default/grub, then sudo grub-mkconfig -o \
             /boot/grub/grub.cfg and restart"
        );
        return (Status::Warn, what);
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
    fn apparmor_off_is_a_warning_that_says_how_to_switch_it_on() {
        // built into the kernel but not in its list (linux-cachyos without the word): the module says N
        let d = sys(Some("N\n"), OFF, &[]);
        let (s, detail) = apparmor(&d.p(""));
        assert_eq!(s, Status::Warn);
        assert!(detail.starts_with("off: add lsm=landlock,lockdown,yama,integrity,apparmor,bpf to GRUB_CMDLINE_LINUX_DEFAULT"), "{detail}");
        assert!(detail.contains("grub-mkconfig -o /boot/grub/grub.cfg"));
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
}
