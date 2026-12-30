//! tests/test_labyrinth_apps.py, carried over: the Manifest tests and the Commands tests that call the planning directly (the
//! ones that read the program's output are in tests/apps.rs; the Generator tests are of scripts/gen-packages.py, which stays
//! Python).
use super::*;
use crate::testutil::{env_lock, TempDir};

fn manifest_path() -> String {
    format!("{}/../../profile/airootfs/usr/share/labyrinth/components.json", env!("CARGO_MANIFEST_DIR"))
}

fn load_ok(p: &str) -> Manifest {
    match load(p) {
        Ok(m) => m,
        _ => panic!("components.json does not load"),
    }
}

#[test]
fn presets_reference_real_components() {
    let m = load_ok(&manifest_path());
    assert!(m.presets.iter().any(|(n, _)| n == "everything"));
    assert_eq!(m.presets.iter().find(|(n, _)| n == "minimal").unwrap().1, Vec::<String>::new());
}

#[test]
fn every_component_installs_something() {
    let m = load_ok(&manifest_path());
    for (i, c) in &m.comps {
        assert!(!all_packages(c).unwrap().is_empty(), "{i}");
    }
}

#[test]
fn unknown_preset_member_is_rejected() {
    let d = TempDir::new();
    let mut v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(manifest_path()).unwrap()).unwrap();
    v["presets"]["bad"] = serde_json::json!(["nope"]);
    let p = d.p("c.json");
    std::fs::write(&p, v.to_string()).unwrap();
    assert!(matches!(load(&p), Err(LoadError::Said(m)) if m == "preset 'bad' names unknown component 'nope'"));
}

#[test]
fn pkgbuild_component_uses_makepkg_when_no_repository_has_it() {
    let _g = env_lock();
    let m = load_ok(&manifest_path());
    let steps = plan_install(&["kairos".to_string()], &m, &[], &|_| false, &Vec::new, false).unwrap();
    let built: Vec<&Vec<String>> = steps.iter().filter(|s| s.2.is_some()).map(|s| &s.1).collect();
    assert_eq!(built, vec![&vec!["makepkg".to_string(), "-si".to_string()]]);
    assert_eq!(steps[1].2.as_deref(), Some("kairos-git"));
    assert!(steps[0].1.contains(&"base-devel".to_string()), "the build tools first: {:?}", steps[0].1);
}

#[test]
fn pkgbuild_component_comes_from_the_repository_and_updates_there() {
    let _g = env_lock();
    let m = load_ok(&manifest_path());
    let steps = plan_install(&["kairos".to_string()], &m, &["kairos-git".to_string()], &|n| n == "kairos-git", &Vec::new, false).unwrap();
    assert!(!steps.iter().any(|s| s.2.is_some()), "nothing is built on this machine");
    let pacman: Vec<&Vec<String>> = steps.iter().map(|s| &s.1).filter(|a| a.contains(&"pacman".to_string())).collect();
    assert_eq!(pacman.len(), 1);
    assert!(pacman[0].contains(&"--needed".to_string()));
    assert!(pacman[0].contains(&"kairos-git".to_string()));
}

#[test]
fn a_fresh_install_fetches_the_package_lists_and_takes_builds_from_the_repository() {
    let _g = env_lock();
    let m = load_ok(&manifest_path());
    let steps = plan_install(&["kairos".to_string(), "obsidian".to_string()], &m, &[], &|_| false, &Vec::new, true).unwrap();
    assert!(!steps.iter().any(|s| s.2.is_some()));
    let pacman: Vec<&Vec<String>> = steps.iter().map(|s| &s.1).filter(|a| a.contains(&"pacman".to_string())).collect();
    assert_eq!(pacman.len(), 1);
    assert!(pacman[0].contains(&"-Syu".to_string()));
    assert!(pacman[0].contains(&"kairos-git".to_string()));
    let d = TempDir::new();
    assert!(never_synced(Some(&d.p(""))));
    assert!(never_synced(Some(&d.p("missing"))));
    std::fs::write(d.p("core.db"), "").unwrap();
    assert!(!never_synced(Some(&d.p(""))));
}

/// With the build tools there already nothing was left for pacman, and yay ran on a system that had no lists.
#[test]
fn a_part_from_the_aur_alone_fetches_the_lists_and_updates_first_too() {
    let _g = plain_env();
    let part = serde_json::from_str(r#"{"id": "x", "name": "X", "aur": ["x-bin"]}"#).unwrap();
    let m = Manifest { comps: vec![("x".into(), part)], presets: vec![] };
    let plan = |have: &[&str], fresh| -> Vec<Vec<String>> {
        plan_install(&ids(&["x"]), &m, &ids(have), &|_| true, &Vec::new, fresh).unwrap().into_iter().map(|s| s.1).collect()
    };
    let (update, yay) = (["pacman", "-Syu", "--needed"], ids(&["yay", "-S", "--needed", "x-bin"]));
    assert_eq!(plan(&["base-devel"], true), [root_step("sudo", &update), yay.clone()]);
    assert_eq!(plan(&[], true), [root_step("sudo", &[&update[..], &["base-devel"]].concat()), yay.clone()]);
    assert_eq!(plan(&["base-devel"], false), [yay]);
    assert!(plan(&["base-devel", "x-bin"], true).is_empty());
}

#[test]
fn makepkg_from_agora_asks_through_its_password_box() {
    let _g = env_lock();
    let d = TempDir::new();
    std::env::remove_var("AGORA_SUDO");
    std::env::remove_var("LABYRINTH_SUDO");
    assert_eq!(makepkg_gui_args(&d.p("")).unwrap(), Vec::<String>::new());
    std::env::set_var("AGORA_SUDO", "/usr/lib/agora/sudo");
    let args = makepkg_gui_args(d.p("").trim_end_matches('/')).unwrap();
    std::env::remove_var("AGORA_SUDO");
    assert_eq!(args[..2], ["--noconfirm".to_string(), "--config".to_string()]);
    let conf = std::fs::read_to_string(&args[2]).unwrap();
    assert!(conf.contains("source /etc/makepkg.conf"));
    assert!(conf.contains("PACMAN_AUTH=(/usr/lib/agora/sudo)"));
}

#[test]
fn weather_is_optional() {
    let m = load_ok(&manifest_path());
    assert!(m.get("weather").is_some());
    for p in ["minimal", "gaming", "creative"] {
        assert!(!m.presets.iter().find(|(n, _)| n == p).unwrap().1.contains(&"weather".to_string()), "{p}");
    }
}

fn plain_env() -> std::sync::MutexGuard<'static, ()> {
    let g = env_lock();
    for k in ["AGORA_SUDO", "LABYRINTH_SUDO", "LABYRINTH_APPS"] {
        std::env::remove_var(k);
    }
    g
}

fn ids(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// A root step as planned: behind `password_box` for a user, as it is for root (CI's container runs the tests as root).
fn root_step(password_box: &str, v: &[&str]) -> Vec<String> {
    let mut out = if py::geteuid() == 0 { vec![] } else { ids(&[password_box]) };
    out.extend(ids(v));
    out
}

#[test]
fn a_components_root_steps_are_one_setup_step_so_the_password_is_asked_once() {
    let _g = plain_env();
    let m = load_ok(&manifest_path());
    let steps = plan_install(&ids(&["waydroid"]), &m, &[], &|_| true, &Vec::new, false).unwrap();
    assert_eq!(steps.len(), 2, "the packages, then one setup step: {steps:?}");
    assert_eq!(steps[1].1, root_step("sudo", &["/usr/bin/labyrinth-apps", "setup", "waydroid"]));
    let what = &steps[1].0;
    assert!(what.contains("waydroid init") && what.contains("systemctl enable --now waydroid-container.service"), "{what}");
    // a component with nothing to set up has no setup step
    let steps = plan_install(&ids(&["obsidian"]), &m, &[], &|_| true, &Vec::new, false).unwrap();
    assert!(!steps.iter().any(|s| s.1.contains(&"setup".to_string())), "{steps:?}");
}

#[test]
fn the_setup_is_the_components_commands_groups_and_services_run_as_root() {
    let _g = plain_env();
    let m = load_ok(&manifest_path());
    let steps = plan_setup(&ids(&["razer", "waydroid"]), &m, "tester").unwrap();
    let argvs: Vec<String> = steps.iter().map(|s| s.1.join(" ")).collect();
    assert_eq!(
        argvs,
        [
            "usermod -aG openrazer tester",
            "systemctl enable --now input-remapper.service",
            "waydroid init",
            "systemctl enable --now waydroid-container.service",
        ],
        "one component after the other, each with its commands, groups and services; without sudo"
    );
    // without the user who asked (root's own shell) no one is added to a group
    let steps = plan_setup(&ids(&["razer"]), &m, "").unwrap();
    assert!(!steps.iter().any(|s| s.1[0] == "usermod"), "{steps:?}");
}

#[test]
fn removing_undoes_the_setup_first_in_one_step() {
    let _g = plain_env();
    let m = load_ok(&manifest_path());
    let (steps, _) = plan_remove(&ids(&["weather"]), &m, &ids(&["yggdrasil-weather"]), &[]).unwrap();
    assert_eq!(steps.len(), 2, "{steps:?}");
    assert_eq!(steps[0].1, root_step("sudo", &["/usr/bin/labyrinth-apps", "teardown", "weather"]));
    assert!(steps[1].1.contains(&"pacman".to_string()) && steps[1].1.contains(&"-Rs".to_string()), "{steps:?}");
    let down = plan_teardown(&ids(&["weather"]), &m, &ids(&["yggdrasil-weather"])).unwrap();
    assert_eq!(
        down.iter().map(|s| s.1.join(" ")).collect::<Vec<_>>(),
        ["systemctl --global disable yggdrasil-weather-record.timer yggdrasil-weather-nowcast.timer"]
    );
    assert!(plan_teardown(&ids(&["weather"]), &m, &[]).unwrap().is_empty(), "nothing installed, nothing to switch off");
}

/// LAB-80: eSpeak NG is the screen reader's voice and gives Sarina's spoken replies their phonemes. Removing the screen reader
/// leaves it while Sarina is installed, and takes it when both go or Sarina is not there.
#[test]
fn a_package_another_installed_component_lists_stays() {
    let _g = plain_env();
    let m = load_ok(&manifest_path());
    let pk = |c: &str| all_packages(m.get(c).unwrap()).unwrap();
    let removed = |chosen: &[&str], have: &[String]| -> Vec<String> {
        let (steps, _) = plan_remove(&ids(chosen), &m, have, &[]).unwrap();
        let rs = steps.iter().find(|s| s.1.contains(&"-Rs".to_string()));
        rs.map(|s| s.1.iter().skip_while(|a| *a != "-Rs").skip(1).cloned().collect()).unwrap_or_default()
    };
    let espeak = "espeak-ng".to_string();
    assert!(pk("accessibility").contains(&espeak) && pk("sarina").contains(&espeak));
    let both: Vec<String> = pk("accessibility").into_iter().chain(pk("sarina")).collect();
    let r = removed(&["accessibility"], &both);
    assert!(!r.contains(&espeak) && r.contains(&"orca".to_string()), "{r:?}");
    assert!(!r.iter().any(|p| pk("sarina").contains(p)), "nothing of Sarina's: {r:?}");
    assert!(removed(&["accessibility", "sarina"], &both).contains(&espeak), "both go");
    let without_sarina = pk("accessibility");
    assert!(removed(&["accessibility"], &without_sarina).contains(&espeak), "nothing else lists it");
    let sarina_partly: Vec<String> = both.iter().filter(|p| **p != "sarina-git").cloned().collect();
    assert!(removed(&["accessibility"], &sarina_partly).contains(&espeak), "a component half there keeps nothing");
}

#[test]
fn the_setup_step_names_this_program_where_a_test_puts_it() {
    let _g = plain_env();
    let m = load_ok(&manifest_path());
    std::env::set_var("LABYRINTH_APPS", "/x/labyrinth-apps");
    std::env::set_var("AGORA_SUDO", "/usr/lib/agora/sudo");
    let steps = plan_install(&ids(&["waydroid"]), &m, &ids(&["waydroid"]), &|_| true, &Vec::new, false).unwrap();
    std::env::remove_var("LABYRINTH_APPS");
    std::env::remove_var("AGORA_SUDO");
    assert_eq!(steps.len(), 1, "the package is there; only the setup is left: {steps:?}");
    assert_eq!(steps[0].1, root_step("/usr/lib/agora/sudo", &["/x/labyrinth-apps", "setup", "waydroid"]));
}

#[test]
fn the_user_who_asked_is_sudos_or_pkexecs() {
    let _g = plain_env();
    std::env::set_var("SUDO_USER", "tester");
    std::env::set_var("PKEXEC_UID", "0");
    assert_eq!(asking_user(), "tester");
    std::env::remove_var("SUDO_USER");
    assert_eq!(asking_user(), "root", "run through plain pkexec (an older sudo stand-in): its PKEXEC_UID");
    std::env::set_var("PKEXEC_UID", "x");
    assert_eq!(asking_user(), "");
    std::env::remove_var("PKEXEC_UID");
    assert_eq!(asking_user(), "", "root's own shell: no one");
}

/// A component's package counts as there when the same program is installed under another name (`installed_as`): Proton
/// Pass from the CachyOS repository (proton-pass) for the AUR's proton-pass-bin, which conflicts with it, so installing it
/// failed. Nothing is installed then, and removing takes away the one that is there.
#[test]
fn an_installed_twin_counts_as_the_package() {
    let m = load_ok(&manifest_path());
    let c = m.get("proton-pass").unwrap();
    let have = vec!["proton-pass".to_string(), "base-devel".to_string()];
    assert_eq!(state(c, &have).unwrap(), "installed");
    assert_eq!(effective_packages(c, &have).unwrap(), ["proton-pass"]);
    let none: Vec<String> = vec![];
    assert_eq!(state(c, &none).unwrap(), "not installed");
    assert_eq!(effective_packages(c, &none).unwrap(), ["proton-pass-bin"], "nothing there: the component's own name");
    assert!(plan_install(&["proton-pass".into()], &m, &have, &|_| false, &Vec::new, false).unwrap().is_empty(), "nothing to install");
    let (rm, _) = plan_remove(&["proton-pass".into()], &m, &have, &[]).unwrap();
    assert_eq!(rm.last().unwrap().1.last().unwrap(), "proton-pass", "{rm:?}");
    // the component's own package wins when both somehow are
    let both = vec!["proton-pass".to_string(), "proton-pass-bin".to_string()];
    assert_eq!(effective_packages(c, &both).unwrap(), ["proton-pass-bin"]);
}

/// LAB-91: a removal never takes a package of the base system, even when a component names one (asusctl and vulkan-tools were
/// in the asus and frame-generation components and in packages.base). The base list is read as packages.base is written: one
/// name a line, comments after '#'; a list that cannot be read holds nothing back.
#[test]
fn a_base_package_stays_when_a_component_naming_it_goes() {
    let _g = plain_env();
    let d = TempDir::new();
    let list = d.p("packages.base");
    std::fs::write(&list, "# the base system\nvulkan-tools\n\n  asusctl  \nbash # not a comment line, still read\n").unwrap();
    assert_eq!(base_packages(&list), ids(&["vulkan-tools", "asusctl", "bash"]));
    assert!(base_packages(&d.p("missing")).is_empty());
    let man = d.p("components.json");
    let comp = r#"{"components": [{"id": "x", "name": "X", "description": "d", "packages": ["asusctl", "vulkan-tools", "lsfg"]}]}"#;
    std::fs::write(&man, comp).unwrap();
    let m = load_ok(&man);
    let have = ids(&["asusctl", "vulkan-tools", "lsfg"]);
    let (steps, kept) = plan_remove(&ids(&["x"]), &m, &have, &base_packages(&list)).unwrap();
    assert_eq!(steps.len(), 1, "{steps:?}");
    assert_eq!(steps[0].1.iter().skip_while(|a| *a != "-Rs").skip(1).cloned().collect::<Vec<_>>(), ["lsfg"]);
    assert_eq!(kept, ["asusctl", "vulkan-tools"], "the held-back ones, in the component's order (LAB-93)");
    let only_base = ids(&["asusctl", "vulkan-tools"]);
    let (steps, kept) = plan_remove(&ids(&["x"]), &m, &only_base, &base_packages(&list)).unwrap();
    assert!(steps.is_empty(), "nothing of its own: nothing to do");
    assert_eq!(kept, only_base);
    assert_eq!(plan_remove(&ids(&["x"]), &m, &ids(&["asusctl", "lsfg"]), &base_packages(&list)).unwrap().1, ["asusctl"], "installed only");
    let (without, kept) = plan_remove(&ids(&["x"]), &m, &have, &[]).unwrap();
    assert!(without[0].1.ends_with(&ids(&["asusctl", "vulkan-tools", "lsfg"])), "no list, nothing held back: {without:?}");
    assert!(kept.is_empty());
}

/// LAB-188: profile/joined.txt's lines give the packages an update brings, each with its earlier names; a line with a reason
/// gives none. The program's runs, with the log and the real pacman, are in tests/joined.rs.
#[test]
fn the_list_of_what_joined_gives_what_an_update_brings() {
    let list = "# a comment: with a colon\n\n2026-12-01 notes old-notes reader\n2026-12-02 tool\n2026-12-03 engine: it needs a service\n";
    assert_eq!(joined::packages(list), [ids(&["notes", "old-notes", "reader"]), ids(&["tool"])]);
    let own = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../profile/joined.txt")).unwrap();
    let own = joined::packages(&own);
    assert!(own.contains(&ids(&["saga-git", "yggdrasil-notes", "saga-md", "yggdrasil-reader"])), "{own:?}");
    assert!(own.contains(&ids(&["gparted"])) && !own.iter().any(|n| n[0] == "apparmor"), "{own:?}");
}
