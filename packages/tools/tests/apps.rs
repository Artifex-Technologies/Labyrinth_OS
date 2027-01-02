//! tests/test_labyrinth_apps.py's Commands tests that read the output, carried over: the program runs with a stand-in pacman
//! that reports what is installed (the Python tests passed that set to main()).
mod common;
use common::*;

const APPS: &str = env!("CARGO_BIN_EXE_labyrinth-apps");

struct World {
    _d: TempDir,
    env: Vec<(String, String)>,
}

fn world(installed: &[&str], with_pacman: bool) -> World {
    let d = TempDir::new();
    let bin = d.p("bin");
    std::fs::create_dir_all(&bin).unwrap();
    if with_pacman {
        stub(
            &bin,
            "pacman",
            &format!(
                "case \"$1\" in -Qq) printf '%s\\n' {};; -Si) exit 1;; esac",
                installed.iter().map(|p| format!("'{p}'")).collect::<Vec<_>>().join(" ")
            ),
        );
    }
    std::fs::create_dir_all(d.p("sync")).unwrap();
    std::fs::write(d.p("sync/core.db"), "").unwrap();
    let manifest = format!("{}/../../profile/airootfs/usr/share/labyrinth/components.json", env!("CARGO_MANIFEST_DIR"));
    let env = vec![
        ("PATH".into(), bin.clone()),
        ("LABYRINTH_COMPONENTS".into(), manifest),
        ("LABYRINTH_BASE_PACKAGES".into(), base_list()),
        ("LABYRINTH_PACMAN_SYNC".into(), d.p("sync")),
        ("USER".into(), "tester".into()),
    ];
    World { _d: d, env }
}

/// The repository's base list (profile/packages.base, /usr/share/labyrinth/packages.base on a system).
fn base_list() -> String {
    format!("{}/../../profile/packages.base", env!("CARGO_MANIFEST_DIR"))
}

fn run_apps(w: &World, args: &[&str]) -> (i32, String, String) {
    let o = run(APPS, args, &w.env);
    (code(&o), out(&o), err(&o))
}

fn has_row(out: &str, id: &str, state: &str) -> bool {
    out.lines().any(|l| l.starts_with(id) && l[id.len()..].trim_start().starts_with(state))
}

#[test]
fn list_shows_state() {
    let w = world(&["obsidian", "darktable"], true);
    let (rc, out, _) = run_apps(&w, &["list"]);
    assert_eq!(rc, 0);
    assert!(has_row(&out, "obsidian", "installed"));
    assert!(has_row(&out, "creative", "partial"));
    assert!(has_row(&out, "steam", "not installed"));
}

#[test]
fn dry_run_install_skips_installed_and_runs_nothing() {
    let w = world(&["obsidian"], true);
    let (rc, out, _) = run_apps(&w, &["install", "obsidian", "spotify", "--dry-run"]);
    assert_eq!(rc, 0);
    assert!(out.contains("spotify-launcher"));
    assert!(!out.split("==>").nth(1).unwrap().contains("obsidian"));
    assert!(out.contains("pacman -S --needed"));
}

#[test]
fn proton_and_vscode_come_from_proton_and_microsoft_through_the_aur() {
    let w = world(&[], true);
    for (comp, pkg) in [
        ("proton-pass", "proton-pass-bin"),
        ("proton-mail", "proton-mail-bin"),
        ("vscode", "visual-studio-code-bin"),
        ("proton-lumo", "lumo-bin"),
        ("proton-meet", "proton-meet-bin"),
        ("proton-pass-cli", "proton-pass-cli-bin"),
        ("standard-notes", "standardnotes-bin"),
    ] {
        let (rc, out, _) = run_apps(&w, &["install", comp, "--dry-run"]);
        assert_eq!(rc, 0);
        assert!(out.contains(&format!("yay -S --needed {pkg}")), "{out}");
        assert!(!out.contains("makepkg"));
    }
    // Proton Mail Bridge is in Arch's own repository
    let (rc, out, _) = run_apps(&w, &["install", "proton-mail-bridge", "--dry-run"]);
    assert_eq!(rc, 0);
    assert!(out.contains("pacman -S --needed protonmail-bridge") && !out.contains("yay"), "{out}");
}

/// The ISO carries no build tools (LAB-62): a build from the AUR or from a recipe here installs base-devel first, once.
#[test]
fn a_build_brings_the_build_tools_and_a_plain_install_does_not() {
    let w = world(&[], true);
    for comp in ["vscode", "weather"] {
        let (rc, out, _) = run_apps(&w, &["install", comp, "--dry-run"]);
        assert_eq!(rc, 0);
        let pacman = out.lines().find(|l| l.contains("pacman -S")).unwrap_or_else(|| panic!("{out}"));
        assert!(pacman.contains("base-devel"), "{out}");
        assert!(out.find("pacman -S").unwrap() < out.find(if comp == "vscode" { "yay -S" } else { "makepkg -si" }).unwrap());
    }
    let (_, out, _) = run_apps(&w, &["install", "obsidian", "--dry-run"]);
    assert!(!out.contains("base-devel"), "{out}");
    let w = world(&["base-devel"], true);
    let (_, out, _) = run_apps(&w, &["install", "vscode", "--dry-run"]);
    assert!(!out.contains("base-devel"), "already there: {out}");
}

#[test]
fn preset_expands() {
    let w = world(&[], true);
    let (_, out, _) = run_apps(&w, &["install", "--preset", "gaming", "--dry-run"]);
    assert!(out.contains("steam"));
    assert!(!out.contains("spotify"));
}

#[test]
fn nothing_to_do_when_all_installed() {
    let w = world(&["obsidian"], true);
    let (rc, out, _) = run_apps(&w, &["install", "obsidian", "--dry-run"]);
    assert_eq!((rc, out.trim()), (0, "nothing to do"));
}

#[test]
fn unknown_component_and_preset() {
    let w = world(&[], true);
    assert_eq!(run_apps(&w, &["install", "nope", "--dry-run"]).0, 2);
    assert_eq!(run_apps(&w, &["install", "--preset", "nope", "--dry-run"]).0, 2);
    assert_eq!(run_apps(&w, &["install", "--dry-run"]).0, 2);
}

#[test]
fn remove_only_touches_installed_packages() {
    let w = world(&["darktable"], true);
    let (_, out, _) = run_apps(&w, &["remove", "creative", "--dry-run"]);
    assert!(out.contains("pacman -Rs darktable"));
    assert!(!out.contains("obs-studio"));
}

/// No removal takes a package of the base system (LAB-91; rclone and fuse3 for Settings > Cloud storage and Minos's cloud drives
/// since LAB-87, asusctl, vulkan-tools ...). With every base package installed, removing every component leaves them all, and
/// the components that only carried base packages are gone (proton-drive, asus), so removing one removes nothing. labyrinth-apps
/// holds the base list back itself: a component that names base packages takes only its own, and without the list it took all.
#[test]
fn removing_components_never_takes_a_base_package() {
    let base: Vec<String> = std::fs::read_to_string(base_list())
        .unwrap()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    for p in ["rclone", "fuse3", "asusctl", "rog-control-center", "vulkan-tools"] {
        assert!(base.iter().any(|b| b == p), "{p} is in packages.base");
    }
    let mut have: Vec<&str> = base.iter().map(String::as_str).collect();
    have.push("darktable");
    let w = world(&have, true);
    for gone in ["proton-drive", "asus"] {
        let (rc, said, e) = run_apps(&w, &["remove", gone, "--dry-run"]);
        assert_eq!(rc, 2, "{said}{e}");
        assert!(e.contains("unknown component") && !said.contains("pacman"), "{said}{e}");
    }
    let (_, list, _) = run_apps(&w, &["list"]);
    let ids: Vec<&str> = list.lines().take_while(|l| !l.is_empty()).filter_map(|l| l.split_whitespace().next()).collect();
    assert!(ids.len() > 40 && ids.contains(&"creative") && ids.contains(&"frame-generation"), "{list}");
    let mut args = vec!["remove"];
    args.extend(&ids);
    args.push("--dry-run");
    let (rc, said, e) = run_apps(&w, &args);
    assert_eq!(rc, 0, "{said}{e}");
    assert!(said.contains("pacman -Rs darktable"), "{said}");
    let taken: Vec<&str> = said.split_whitespace().filter(|x| base.iter().any(|b| b == x)).collect();
    assert!(taken.is_empty(), "base packages removed: {taken:?}\n{said}");

    let made = w._d.p("components.json");
    let comp = r#"{"components": [{"id": "x", "name": "X", "description": "d", "packages": ["asusctl", "vulkan-tools", "darktable"]}]}"#;
    std::fs::write(&made, comp).unwrap();
    let mut env = w.env.clone();
    env.retain(|(k, _)| k != "LABYRINTH_COMPONENTS");
    env.push(("LABYRINTH_COMPONENTS".into(), made));
    let o = run(APPS, &["remove", "x", "--dry-run"], &env);
    let said = out(&o);
    assert_eq!(code(&o), 0, "{said}");
    // the held-back ones are named, with why (LAB-93), and the removal takes the component's own package only
    assert_eq!(said.lines().next(), Some("kept: asusctl, vulkan-tools (on every install)"), "{said}");
    assert!(said.lines().any(|l| l.trim_start().ends_with("pacman -Rs darktable")), "{said}");
    // a component made only of base packages says what it kept, then that nothing is left to do
    let only = r#"{"components": [{"id": "x", "name": "X", "description": "d", "packages": ["asusctl", "vulkan-tools"]}]}"#;
    std::fs::write(env.iter().find(|(k, _)| k == "LABYRINTH_COMPONENTS").map(|(_, v)| v).unwrap(), only).unwrap();
    for dry in [true, false] {
        let args: &[&str] = if dry { &["remove", "x", "--dry-run"] } else { &["remove", "x"] };
        let o = run(APPS, args, &env);
        assert_eq!((code(&o), out(&o).as_str()), (0, "kept: asusctl, vulkan-tools (on every install)\nnothing to do\n"), "{args:?}");
    }
    std::fs::write(env.iter().find(|(k, _)| k == "LABYRINTH_COMPONENTS").map(|(_, v)| v).unwrap(), comp).unwrap();
    env.retain(|(k, _)| k != "LABYRINTH_BASE_PACKAGES");
    env.push(("LABYRINTH_BASE_PACKAGES".into(), w._d.p("no-such-list")));
    let o = run(APPS, &["remove", "x", "--dry-run"], &env);
    assert!(out(&o).contains("pacman -Rs asusctl vulkan-tools darktable") && !out(&o).contains("kept:"), "{}", out(&o));
}

/// LAB-264: pacman is asked what would go before anything does, and the 32-bit driver that was installed by its name is named with
/// Steam, or everything stays that another program can use. (What pacman makes of it was looked at with the real one.)
#[test]
fn removing_steam_names_the_32_bit_driver_too() {
    let have = ["steam", "lib32-vulkan-icd-loader", "gamemode", "lib32-mesa", "lib32-vulkan-radeon", "vulkan-radeon", "lutris"];
    let w = world(&have, true);
    // (as if Steam had brought the driver as a dependency)
    let removal = |optional: &str| {
        let said = format!(
            "case \"$1\" in -Qq) printf '%s\\n' {};; -Rsup) shift 3; printf '%s\\n' \"$@\" lib32-vulkan-radeon;; \
             -Rup) shift 3; printf '%s\\n' \"$@\";; \
             -Qi) shift; [ \"$LC_ALL\" = C ] || exit 1; for p; do printf 'Name            : %s\\nOptional For    : {optional}\\nX : y\\n' \"$p\"; done;; \
             *) exit 1;; esac",
            have.join(" ")
        );
        stub(&w._d.p("bin"), "pacman", &said);
        let (rc, said, e) = run_apps(&w, &["remove", "steam", "--dry-run"]);
        assert_eq!(rc, 0, "{said}{e}");
        said
    };
    let said = removal("None");
    let line = "pacman -Rs steam lib32-vulkan-icd-loader gamemode lib32-mesa lib32-vulkan-radeon";
    assert!(said.lines().any(|l| l.trim_start().ends_with(line)) && !said.contains("kept"), "{said}");
    let said = removal("steam  lutris");
    assert!(said.starts_with("kept: lib32-vulkan-icd-loader (other software here uses it)\n==> remove 2 package(s)\n"), "{said}");
    assert!(said.lines().any(|l| l.trim_start().ends_with("pacman -R steam gamemode")), "{said}");
}

#[test]
fn weather_enables_its_timer_and_removing_it_disables_the_timer_first() {
    let w = world(&[], true);
    let (_, out, _) = run_apps(&w, &["install", "weather", "--dry-run"]);
    assert!(out.contains("makepkg -si"));
    assert!(out.contains("systemctl --global enable yggdrasil-weather-record.timer"));
    let w = world(&["yggdrasil-weather"], true);
    let (_, out, _) = run_apps(&w, &["remove", "weather", "--dry-run"]);
    assert!(out.find("--global disable").unwrap() < out.find("pacman -Rs yggdrasil-weather").unwrap());
}

#[test]
fn setup_and_teardown_are_the_administrators_part_of_install_and_remove() {
    let w = world(&["yggdrasil-weather"], true);
    // SAFETY: geteuid has no preconditions
    if unsafe { libc::geteuid() } != 0 {
        let (rc, _, e) = run_apps(&w, &["setup", "weather"]);
        assert_eq!(rc, 2, "not run half-way as a user");
        assert!(e.contains("administrator"), "{e}");
    }
    let (rc, out, _) = run_apps(&w, &["setup", "weather", "--dry-run"]);
    assert_eq!(rc, 0);
    assert!(out.contains("systemctl --global enable yggdrasil-weather-record.timer yggdrasil-weather-nowcast.timer"), "{out}");
    let (rc, out, _) = run_apps(&w, &["teardown", "weather", "--dry-run"]);
    assert_eq!(rc, 0);
    assert!(out.contains("systemctl --global disable yggdrasil-weather-record.timer"), "{out}");
    // nothing of it installed: nothing is set up; unknown or no component: refused
    let w = world(&[], true);
    let (rc, _, e) = run_apps(&w, &["setup", "weather", "--dry-run"]);
    assert_eq!(rc, 2);
    assert!(e.contains("not installed"), "{e}");
    assert_eq!(run_apps(&w, &["setup", "nope", "--dry-run"]).0, 2);
    assert_eq!(run_apps(&w, &["setup", "--dry-run"]).0, 2);
}

/// As Agora runs it: the part that is set up goes off the list of the first sign-in, so nobody is asked for it again.
#[test]
fn a_finished_setup_goes_off_the_first_sign_in_list() {
    // root in a user namespace of its own, where the system allows one
    let root = |argv: &[&str]| {
        let mut c = std::process::Command::new("/usr/bin/unshare");
        c.arg("-r").args(argv);
        c
    };
    if !root(&["/usr/bin/true"]).output().is_ok_and(|o| o.status.success()) {
        eprintln!("skipped: no user namespaces here");
        return;
    }
    let mut w = world(&["installed"], true);
    let d = TempDir::new();
    let (manifest, list) = (d.p("components.json"), d.p("list.json"));
    let part = |id: &str, packages: &str| {
        format!(r#"{{"id": "{id}", "name": "{id}", "description": "", "packages": [{packages}], "after_install": [["set-up", "{id}"]]}}"#)
    };
    let parts = [part("fails", r#""installed""#), part("goes", r#""installed""#), part("partly", r#""installed", "not-there""#)];
    std::fs::write(&manifest, format!(r#"{{"components": [{}], "presets": {{}}}}"#, parts.join(", "))).unwrap();
    let set_up = "[ \"$1\" != fails ] || exit 3";
    stub(&w.env[0].1, "set-up", set_up);
    w.env.retain(|(k, _)| k != "LABYRINTH_COMPONENTS");
    w.env.extend([
        ("LABYRINTH_COMPONENTS".into(), manifest),
        ("LABYRINTH_FIRST_COMPONENTS".into(), list.clone()),
        ("SUDO_USER".into(), "root".into()),
    ]);
    let all = ["fails", "goes", "partly"];
    for (args, ends, left) in [
        (&["setup", "goes", "--dry-run"][..], 0, &all[..]),
        (&["setup", "partly"], 0, &all), // its set-up does not bring the package
        (&["setup", "goes"], 0, &["fails", "partly"]),
        // the one that fails is no reason to leave out the next
        (&["setup", "fails", "goes"], 3, &["fails", "partly"]),
    ] {
        std::fs::write(&list, format!(r#"{{"user": "root", "components": {all:?}}}"#)).unwrap();
        let o = root(&[APPS]).args(args).env_clear().envs(w.env.iter().cloned()).output().unwrap();
        assert_eq!(code(&o), ends, "{args:?}: {}{}", out(&o), err(&o));
        assert!(read(&list).replace(", ", ",").contains(&format!("{left:?}").replace(", ", ",")), "{args:?}: {}", read(&list));
    }
    // nor is one whose program is not there
    let other = std::fs::read_to_string(&w.env.iter().find(|(k, _)| k == "LABYRINTH_COMPONENTS").unwrap().1).unwrap();
    std::fs::write(d.p("components.json"), other.replace(r#"["set-up", "fails"]"#, r#"["no-such-program"]"#)).unwrap();
    std::fs::write(&list, format!(r#"{{"user": "root", "components": {all:?}}}"#)).unwrap();
    let o = root(&[APPS]).args(["setup", "fails", "goes"]).env_clear().envs(w.env.iter().cloned()).output().unwrap();
    assert_eq!(code(&o), 1, "not a password box's 127: {}{}", out(&o), err(&o));
    assert!(err(&o).contains("no-such-program") && err(&o).contains("step failed (exit 1)"), "{}", err(&o));
    assert!(read(&list).contains("fails") && !read(&list).contains("goes"), "{}", read(&list));
}

/// Steam asks for any 32-bit Vulkan driver, and pacman takes the first in its lists: the right one is named with it.
#[test]
fn steam_comes_with_this_computers_driver() {
    let sys = |w: &mut World, chips: &[(&str, &str)]| {
        let dir = format!("{}/../sys", w.env[0].1);
        for (vendor, device) in chips {
            let dev = format!("{dir}/bus/pci/devices/0000:{}:00.0", &device[4..]);
            for (file, text) in [("class", "0x030000"), ("vendor", vendor), ("device", device)] {
                write(&format!("{dev}/{file}"), text);
            }
        }
        w.env.push(("LABYRINTH_HW_SYS".into(), dir));
    };
    // (-T: nothing is there; -Q: PROVIDER is, by the name it stands for)
    let pacman = |have: &str, provider: &str| {
        format!(
            "case \"$1 $2\" in {provider} -Qq*) printf '%s\\n' {have};; -Q*) exit 1;; -T*) shift; printf '%s\\n' \"$@\"; exit 127;;\n\
             '-Si lib32-tkg') exit 1;; esac"
        )
    };
    let (amd, nvidia) = (("0x1002", "0x744c"), ("0x10de", "0x1e07"));
    let git = "'-Q vulkan-radeon') echo 'mesa-git 27-1'; exit 0;;";
    for (chips, have, provider, want) in [
        (&[amd][..], "base", "", "vulkan-radeon lib32-vulkan-radeon"),
        (&[amd], "mesa-git", git, "vulkan-radeon lib32-mesa-git"),
        // no repository has it: pacman takes what it finds
        (&[amd], "tkg", &git.replace("mesa-git", "tkg"), "vulkan-radeon"),
        (&[nvidia], "nvidia-utils", "'-Q nvidia-utils') echo 'nvidia-utils 620-1'; exit 0;;", "nvidia-utils lib32-nvidia-utils"),
        (&[nvidia], "base", "", "vulkan-nouveau lib32-vulkan-nouveau"),
        (&[], "base", "", "vulkan-swrast lib32-vulkan-swrast"),
        // Steam is there already: its set-up sees to the driver
        (&[amd], "steam", "", ""),
    ] {
        let mut w = world(&[], true);
        stub(&w.env[0].1, "pacman", &pacman(have, provider));
        sys(&mut w, chips);
        let (rc, said, e) = run_apps(&w, &["install", "steam", "--dry-run"]);
        let line = said.lines().find(|l| l.contains("pacman -S ")).unwrap_or_else(|| panic!("{said}{e}"));
        assert_eq!((rc, line.split_once("umu-launcher").unwrap().1.trim()), (0, want), "{have}: {line}");
        // nobody else's business
        assert!(!run_apps(&w, &["install", "waydroid", "--dry-run"]).1.contains("vulkan"));
    }
    // a system without any list yet cannot say what there is
    let mut w = world(&[], true);
    stub(&w.env[0].1, "pacman", &pacman("base", git).replace("'-Si lib32-tkg'", "-Si*"));
    std::fs::remove_file(format!("{}/../sync/core.db", w.env[0].1)).unwrap();
    sys(&mut w, &[amd]);
    let said = run_apps(&w, &["install", "steam", "--dry-run"]).1;
    assert!(said.contains("-Syu --needed ") && said.contains(" lib32-mesa-git"), "{said}");
}

#[test]
fn an_install_asks_the_password_box_for_pacman_and_one_setup_only() {
    // SAFETY: geteuid has no preconditions
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: as root nothing goes through a password box (CI's container)");
        return;
    }
    let mut w = world(&[], true);
    let bin = w.env.iter().find(|(k, _)| k == "PATH").unwrap().1.clone();
    let calls = format!("{bin}/../calls");
    let sudo = stub(&bin, "agora-sudo", &format!("printf '%s\n' \"$*\" >> {calls}"));
    w.env.push(("AGORA_SUDO".into(), sudo));
    w.env.push(("LABYRINTH_APPS".into(), APPS.into()));
    let (rc, out, e) = run_apps(&w, &["install", "waydroid"]);
    assert_eq!(rc, 0, "{out}{e}");
    let asked = std::fs::read_to_string(&calls).unwrap();
    assert_eq!(asked, format!("pacman -S --needed --noconfirm waydroid\n{APPS} setup waydroid\n"), "each line is one password box");
}

#[test]
fn a_removal_from_agora_leaves_pacman_nothing_to_ask() {
    // SAFETY: geteuid has no preconditions
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: as root nothing goes through a password box (CI's container)");
        return;
    }
    let mut w = world(&["obsidian"], true);
    let bin = w.env.iter().find(|(k, _)| k == "PATH").unwrap().1.clone();
    let calls = format!("{bin}/../calls");
    // pacman's own rule: without --noconfirm it asks, and an input that is closed says no
    let does = format!(
        "printf '%s\n' \"$*\" >> {calls}\ncase \" $* \" in *' --noconfirm '*) exit 0 ;; esac\n\
         printf ':: Do you want to remove these packages? [Y/n] '; read -r a || exit 1"
    );
    let agora = stub(&bin, "agora-sudo", &does);
    stub(&bin, "sudo", &does);
    // from a terminal pacman asks, as it always does
    assert_ne!(run_apps(&w, &["remove", "obsidian"]).0, 0);
    w.env.push(("AGORA_SUDO".into(), agora));
    let (rc, out, e) = run_apps(&w, &["remove", "obsidian"]);
    assert_eq!(rc, 0, "{out}{e}");
    assert_eq!(std::fs::read_to_string(&calls).unwrap(), "pacman -Rs obsidian\npacman -Rs --noconfirm obsidian\n");
}

#[test]
fn without_pacman_it_explains_instead_of_crashing() {
    let w = world(&[], false);
    let (rc, _, e1) = run_apps(&w, &["install", "obsidian"]);
    assert_eq!(rc, 2);
    assert_eq!(run_apps(&w, &["install", "obsidian", "--dry-run"]).0, 0);
    assert_eq!(run_apps(&w, &["list"]).0, 0);
    assert!(e1.contains("pacman not found"));
}

#[test]
fn info_mentions_unverified_packages() {
    let w = world(&[], true);
    let (_, out, _) = run_apps(&w, &["info", "steam"]);
    assert!(out.contains("proton-cachyos"));
}
