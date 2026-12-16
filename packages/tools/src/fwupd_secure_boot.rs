//! labyrinth-fwupd-secure-boot: fwupd's firmware updates on a computer that Secure Boot is set up on.
//!
//! fwupd installs a firmware update by starting its own EFI program (`fwupdx64.efi`, from the fwupd-efi package) once, at the
//! next start. With Secure Boot on, the firmware starts only what is signed with an enrolled key. fwupd looks for the signed
//! copy beside the program, named `<program>.signed` (fwupd `plugins/uefi-capsule/fu-uefi-common.c`, `basename_signed`), and
//! unless told otherwise it starts it through shim (`/etc/fwupd/fwupd.conf` and its changeable copy `/var/etc/fwupd/fwupd.conf`,
//! which `fwupdtool modify-config` writes; section `[uefi_capsule]`, `DisableShimForSecureBoot`, `false` by default;
//! docs/fwupd.conf.md of fwupd). Labyrinth has no shim (the installer sets Secure Boot up with sbctl's own
//! keys, Microsoft's kept), so when the keys are there this program
//!
//!   1. signs the program with them: `sbctl sign -s -o /usr/lib/fwupd/efi/fwupdx64.efi.signed /usr/lib/fwupd/efi/fwupdx64.efi`
//!      (`-s` saves it to sbctl's list, so sbctl's pacman hook signs it again when fwupd-efi is updated), and
//!   2. tells fwupd it starts without shim: `fwupdtool modify-config uefi_capsule DisableShimForSecureBoot true`, the same
//!      command form the firmware-updates part already uses for `P2pPolicy`.
//!
//! The configuration is changed only after the signing succeeded: it says to start the signed copy without shim, which holds
//! only once the copy is there (with Secure Boot on and no `.signed` file, fwupd 2.x refuses the capsule update with
//! "...fwupdx64.efi.signed cannot be found", `fu_uefi_get_built_app_path`; it never starts the unsigned program). Run as root by
//! the package's pacman hook after fwupd-efi's program or fwupdtool is installed (hooks/labyrinth-fwupd-secure-boot.hook,
//! Operation = Install, PostTransaction; fwupd-efi may come without fwupd, and the second target runs it again when fwupd
//! follows), which covers the firmware-updates part and a plain `pacman -S fwupd` alike; by hand it does the same after
//! fwupd was installed before the keys existed. An update of fwupd-efi needs no run: sbctl's own hook (zz-sbctl.hook, whose
//! Target list has `usr/lib/**/efi/*.efi*`) signs a listed file again. Without sbctl's keys (Secure Boot not set up here) or
//! without fwupd's EFI program it does nothing and exits 0: fwupd works as it did. Exit 1 when a step failed, with its reason.
//! It never enrolls keys and never turns Secure Boot on or off.
//!
//! `labyrinth-fwupd-secure-boot --remove` is run by hooks/labyrinth-fwupd-secure-boot-remove.hook (Operation = Remove,
//! PreTransaction) before fwupd-efi's program is removed: sbctl's list would otherwise keep naming it, and every later
//! `sbctl sign-all` (the zz-sbctl hook runs it at each kernel update) would exit 1 for the missing file. It takes the entry out of the list
//! (`sbctl remove-file`, only when the list has it: sbctl 0.18 exits 1 for one that is absent) and deletes the signed copy.
//! Any other argument is refused with the usage (exit 2), so that `--help` never runs the signing as root.

use crate::sbctl;
use crate::sh;

/// fwupd-efi's program (Arch: `usr/lib/fwupd/efi/fwupdx64.efi`, package fwupd-efi, which the fwupd package depends on)
pub const EFI: &str = "/usr/lib/fwupd/efi/fwupdx64.efi";
/// The signed copy fwupd looks for beside it
pub const SIGNED: &str = "/usr/lib/fwupd/efi/fwupdx64.efi.signed";

/// What there is on this computer.
pub struct State {
    pub efi_program: bool,
    pub sbctl: bool,
    pub keys: bool,
    /// fwupd itself (`fwupdtool`): fwupd-efi can be installed without it, and the setting is fwupd's
    pub fwupdtool: bool,
}

/// What to do: nothing (and why), or these commands in this order, each only when the one before succeeded.
#[derive(Debug, PartialEq)]
pub enum Plan {
    Nothing(&'static str),
    Run(Vec<Vec<String>>),
}

fn v(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

/// The commands that take fwupd's program out of sbctl's list: only with sbctl and when its list names the program (`listed`).
pub fn plan_remove(sbctl: bool, listed: bool) -> Vec<Vec<String>> {
    if sbctl && listed {
        vec![v(&["sbctl", "remove-file", EFI])]
    } else {
        vec![]
    }
}

/// The commands for the computer as STATE says (see the top of this file).
pub fn plan(state: &State) -> Plan {
    if !state.efi_program {
        return Plan::Nothing("fwupd's EFI program is not installed (fwupd-efi), so there is nothing to sign");
    }
    if !state.sbctl || !state.keys {
        return Plan::Nothing("Secure Boot is not set up here with sbctl's keys, so fwupd is left as it is");
    }
    let mut cmds = vec![v(&["sbctl", "sign", "-s", "-o", SIGNED, EFI])];
    // without fwupd only the signing: the setting waits for fwupd (the hook runs this again when fwupdtool is installed)
    if state.fwupdtool {
        cmds.push(v(&["fwupdtool", "modify-config", "uefi_capsule", "DisableShimForSecureBoot", "true"]));
    }
    Plan::Run(cmds)
}

/// Runs PLAN's commands with RUN (an argv to its exit code), stopping at the first that fails; the exit code and the lines to
/// print.
pub fn apply(plan: &Plan, run: &mut dyn FnMut(&[String]) -> i32) -> (i32, Vec<String>) {
    match plan {
        Plan::Nothing(why) => (0, vec![format!("labyrinth-fwupd-secure-boot: {why}")]),
        Plan::Run(cmds) => {
            for c in cmds {
                let code = run(c);
                if code != 0 {
                    let what = c.join(" ");
                    return (
                        1,
                        vec![format!("labyrinth-fwupd-secure-boot: {what} failed (exit code {code}); what follows it was not run")],
                    );
                }
            }
            let done = if cmds.len() > 1 {
                format!("{SIGNED} is signed with the Secure Boot keys and fwupd starts it without shim")
            } else {
                format!("{SIGNED} is signed with the Secure Boot keys; fwupd is not installed, so its setting to start it without shim waits for it")
            };
            (0, vec![format!("labyrinth-fwupd-secure-boot: {done}")])
        }
    }
}

const USAGE: &str = "usage: labyrinth-fwupd-secure-boot [--remove]";

/// Prints the lines of a result: to standard output when it went well, else to standard error.
fn show(code: i32, lines: Vec<String>) {
    for l in lines {
        if code == 0 {
            println!("{l}");
        } else {
            eprintln!("{l}");
        }
    }
}

pub fn main(args: &[String]) -> i32 {
    sh::set_prog("labyrinth-fwupd-secure-boot");
    let mode = match args.get(1..).unwrap_or_default() {
        [] => false,
        [a] if a == "--remove" => true,
        _ => {
            eprintln!("{USAGE}");
            return 2;
        }
    };
    if mode {
        return remove();
    }
    let state = State {
        efi_program: sh::is_file(EFI),
        sbctl: sh::have("sbctl"),
        keys: sh::is_file(&format!("{}/db/db.key", sbctl::KEYS)),
        fwupdtool: sh::have("fwupdtool"),
    };
    let (code, lines) = apply(&plan(&state), &mut |argv| sh::status(argv));
    show(code, lines);
    code
}

/// `--remove`: the program out of sbctl's list, its signed copy deleted.
fn remove() -> i32 {
    let listed = sbctl::files_json_names(&sh::cat(sbctl::FILES_JSON).unwrap_or_default(), EFI);
    let mut code = 0;
    for c in plan_remove(sh::have("sbctl"), listed) {
        let c_code = sh::status(&c);
        if c_code != 0 {
            show(1, vec![format!("labyrinth-fwupd-secure-boot: {} failed (exit code {c_code})", c.join(" "))]);
            code = 1;
        }
    }
    match std::fs::remove_file(SIGNED) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            show(1, vec![format!("labyrinth-fwupd-secure-boot: {SIGNED}: {e}")]);
            code = 1;
        }
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIGN: [&str; 6] = ["sbctl", "sign", "-s", "-o", SIGNED, EFI];
    const CONFIG: [&str; 5] = ["fwupdtool", "modify-config", "uefi_capsule", "DisableShimForSecureBoot", "true"];

    fn state(efi_program: bool, sbctl: bool, keys: bool) -> State {
        State { efi_program, sbctl, keys, fwupdtool: true }
    }

    #[test]
    fn with_the_keys_it_signs_then_configures() {
        assert_eq!(plan(&state(true, true, true)), Plan::Run(vec![v(&SIGN), v(&CONFIG)]));
        assert_eq!(SIGNED, format!("{EFI}.signed"), "fwupd looks for <program>.signed");
    }

    /// fwupd-efi installed without fwupd: only the signing runs (fwupdtool is not there), the exit code is 0, and the output says
    /// the setting waits for fwupd.
    #[test]
    fn without_fwupd_it_only_signs() {
        let p = plan(&State { fwupdtool: false, ..state(true, true, true) });
        assert_eq!(p, Plan::Run(vec![v(&SIGN)]));
        let mut ran: Vec<String> = vec![];
        let (code, out) = apply(&p, &mut |a| {
            ran.push(a.join(" "));
            0
        });
        assert_eq!((code, ran.len()), (0, 1));
        assert!(out[0].contains("fwupd is not installed") && out[0].contains("waits for it"), "{out:?}");
        // the keys and the program still decide first
        assert!(matches!(plan(&State { fwupdtool: false, ..state(true, true, false) }), Plan::Nothing(_)));
    }

    #[test]
    fn without_the_keys_sbctl_or_the_program_it_does_nothing() {
        for (s, why) in [
            (state(true, true, false), "not set up here"),
            (state(true, false, true), "not set up here"),
            (state(true, false, false), "not set up here"),
            (state(false, true, true), "not installed"),
            (state(false, false, false), "not installed"),
        ] {
            match plan(&s) {
                Plan::Nothing(w) => assert!(w.contains(why), "{w}"),
                p => panic!("{p:?}"),
            }
        }
        let (code, out) = apply(&plan(&state(true, true, false)), &mut |_| panic!("nothing runs"));
        assert_eq!(code, 0);
        assert!(out[0].contains("left as it is"));
    }

    #[test]
    fn removal_takes_the_entry_out_of_sbctls_list_only_when_it_is_there() {
        assert_eq!(plan_remove(true, true), vec![v(&["sbctl", "remove-file", EFI])]);
        // sbctl 0.18 exits 1 for an entry that is absent: not run then
        assert!(plan_remove(true, false).is_empty() && plan_remove(false, true).is_empty());
        let list = format!(r#"{{"{EFI}":{{"file":"{EFI}","output_file":"{SIGNED}"}}}}"#);
        assert!(sbctl::files_json_names(&list, EFI));
        assert!(!sbctl::files_json_names(r#"{"/boot/vmlinuz-linux":{"file":"/boot/vmlinuz-linux"}}"#, EFI));
    }

    #[test]
    fn anything_but_remove_is_refused_before_it_does_anything() {
        for a in [&["p", "--help"][..], &["p", "-h"], &["p", "--remove", "x"], &["p", "remove"], &["p", ""]] {
            let args: Vec<String> = a.iter().map(|s| s.to_string()).collect();
            assert_eq!(main(&args), 2, "{a:?}");
        }
    }

    #[test]
    fn the_configuration_waits_for_the_signature() {
        let mut ran: Vec<String> = vec![];
        let (code, out) = apply(&plan(&state(true, true, true)), &mut |a| {
            ran.push(a.join(" "));
            0
        });
        assert_eq!(code, 0);
        assert_eq!(ran.len(), 2);
        assert!(ran[0].starts_with("sbctl sign -s -o ") && ran[1].starts_with("fwupdtool modify-config uefi_capsule "));
        assert!(out[0].contains("without shim"));

        // sbctl failed: fwupdtool is not run, and the exit code says so
        let mut ran: Vec<String> = vec![];
        let (code, out) = apply(&plan(&state(true, true, true)), &mut |a| {
            ran.push(a.join(" "));
            2
        });
        assert_eq!((code, ran.len()), (1, 1));
        assert!(out[0].contains("sbctl sign") && out[0].contains("exit code 2") && out[0].contains("was not run"));
    }
}
