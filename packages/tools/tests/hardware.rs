//! labyrinth-hardware-setup on made-up computers: a made-up /sys and kernel list, and stand-ins for pacman and systemctl that
//! write down what they were asked.
mod common;
use common::*;

const HW: &str = env!("CARGO_BIN_EXE_labyrinth-hardware-setup");

struct World {
    d: TempDir,
    env: Vec<(String, String)>,
}

/// `chips`: (vendor, device) of each display controller; `installed`: what pacman -Q finds; `install_works`: pacman -S. The
/// repositories have every package.
fn world(chips: &[(&str, &str)], installed: &[&str], install_works: bool) -> World {
    let d = TempDir::new();
    for (i, (v, p)) in chips.iter().enumerate() {
        let dev = d.p(&format!("sys/bus/pci/devices/0000:0{i}:00.0"));
        write(&format!("{dev}/class"), "0x030000\n");
        write(&format!("{dev}/vendor"), &format!("{v}\n"));
        write(&format!("{dev}/device"), &format!("{p}\n"));
    }
    write(&d.p("modules/7.3.5-2-cachyos/pkgbase"), "linux-cachyos\n");
    let bin = d.p("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let calls = d.p("calls");
    let queries = d.p("queries");
    let have = installed.iter().map(|p| format!("'{p}'")).collect::<Vec<_>>().join(" ");
    let s_code = if install_works { 0 } else { 1 };
    stub(
        &bin,
        "pacman",
        &format!(
            "case \"$1\" in\n  -Q) shift; echo \"pacman -Q $*\" >> {queries}; rc=0\n    for n in \"$@\"; do f=; for p in {have}; do [ \"$p\" = \"$n\" ] && f=1; done\n      if [ -n \"$f\" ]; then echo \"$n 1.0-1\"; else echo \"error: package '$n' was not found\" >&2; rc=1; fi; done\n    exit $rc;;\n  -T) shift; echo \"pacman -T $*\" >> {queries}; rc=0\n    for n in \"$@\"; do f=; for p in {have}; do [ \"$p\" = \"$n\" ] && f=1; done\n      if [ -z \"$f\" ]; then echo \"$n\"; rc=127; fi; done\n    exit $rc;;\n  -Si) ;;\n  -Qq) for p in {have}; do echo \"$p\"; done;;\n  -S) echo \"pacman $*\" >> {calls}; exit {s_code};;\n  *) echo \"pacman $*\" >> {calls};;\nesac"
        ),
    );
    stub(&bin, "systemctl", &format!("echo \"systemctl $*\" >> {calls}"));
    stub(&bin, "mkinitcpio", &format!("echo \"mkinitcpio $*\" >> {calls}"));
    let env = vec![
        ("PATH".into(), bin),
        ("LABYRINTH_HW_SYS".into(), d.p("sys")),
        ("LABYRINTH_HW_MODULES".into(), d.p("modules")),
        ("LABYRINTH_HW_RECORD".into(), d.p("record")),
        // not during an install (no such folder)
        ("LABYRINTH_HW_HOOKS".into(), d.p("no-hooks")),
        ("LABYRINTH_HW_LOCK".into(), d.p("db.lck")),
        ("LABYRINTH_HW_PROBLEM".into(), d.p("problem.json")),
    ];
    World { d, env }
}

impl World {
    fn run(&self, args: &[&str]) -> String {
        let o = run(HW, args, &self.env);
        assert_eq!(code(&o), 0, "{}", err(&o));
        out(&o)
    }

    fn calls(&self) -> Vec<String> {
        read(&self.d.p("calls")).lines().map(String::from).collect()
    }

    fn queries(&self) -> Vec<String> {
        read(&self.d.p("queries")).lines().map(String::from).collect()
    }
}

const NVIDIA: (&str, &str) = ("0x10de", "0x1e07");
const INTEL: (&str, &str) = ("0x8086", "0xa7a0");
/// In the record while the start-up images are those for other chips.
const OLD_IMAGES: &str = "start-up images not built yet\n";

/// The laptop: Intel graphics only, with NVIDIA's libraries a gaming set-up put there and Steam installed.
#[test]
fn intel_only_gets_its_32_bit_driver_first_and_loses_nvidias() {
    let w = world(
        &[INTEL],
        &["steam", "nvidia-utils", "lib32-nvidia-utils", "linux-cachyos-nvidia-open", "vulkan-intel", "intel-media-driver"],
        true,
    );
    w.run(&[]);
    let calls = w.calls();
    let install =
        calls.iter().position(|c| c == "pacman -S --needed --noconfirm lib32-vulkan-intel").unwrap_or_else(|| panic!("{calls:?}"));
    let off = calls.iter().position(|c| c.starts_with("systemctl disable nvidia-suspend.service")).expect("the sleep services off");
    let remove = calls
        .iter()
        .position(|c| c == "pacman -Rns --noconfirm lib32-nvidia-utils linux-cachyos-nvidia-open nvidia-utils")
        .unwrap_or_else(|| panic!("{calls:?}"));
    assert!(install < off && off < remove, "install, then the services, then the removal: {calls:?}");
    assert_eq!(read(&w.d.p("record")), "0x8086:0xa7a0\n");
}

/// One `pacman -Q` for every package it asks about (LAB-66), with the same answers as one call each gave.
#[test]
fn one_package_query_for_every_name() {
    let w = world(&[INTEL], &["steam", "nvidia-utils", "asusctl", "vulkan-intel", "intel-media-driver"], true);
    let said = w.run(&[]);
    let q = w.queries();
    assert_eq!(q[1..], ["pacman -T lib32-vulkan-intel", "pacman -Q vulkan-intel"], "and what of the plan something else provides: {q:?}");
    let names: Vec<&str> = q[0].split(' ').skip(2).collect();
    for n in ["steam", "asusctl", "rog-control-center", "nvidia-utils", "linux-cachyos-nvidia-open", "lib32-vulkan-intel", "vulkan-radeon"]
    {
        assert!(names.contains(&n), "{n} not asked: {q:?}");
    }
    assert!(w.calls().contains(&"pacman -S --needed --noconfirm lib32-vulkan-intel".to_string()), "steam is installed: {:?}", w.calls());
    assert!(said.contains("not an ASUS computer: removing asusctl"), "{said}");
    assert!(w.calls().contains(&"pacman -Rns --noconfirm asusctl".to_string()), "{:?}", w.calls());
}

/// The next start does what this one leaves; the installer's own run is about a system that no update has touched.
#[test]
fn a_start_after_an_update_that_was_cut_short_changes_nothing() {
    let w = world(&[NVIDIA], &["vulkan-intel"], true);
    let record = "0x8086:0xa7a0\n";
    write(&w.d.p("record"), record);
    write(&w.d.p("problem.json"), "{\"title\": \"An update didn't finish\"}\n");
    let said = w.run(&["--if-changed"]);
    assert!(said.contains("repaired first: run0 labyrinth-package-hold repair"), "{said}");
    assert_eq!((w.calls(), read(&w.d.p("record")).as_str()), (vec![], record));
    // only a fallback image is missing
    write(&w.d.p("problem.json"), "{\"may_restart\": true}\n");
    w.run(&["--if-changed"]);
    assert!(w.calls().iter().any(|c| c.starts_with("pacman -S ")), "{:?}", w.calls());
    let w = world(&[NVIDIA], &["vulkan-intel"], true);
    write(&w.d.p("problem.json"), "{}\n");
    w.run(&[]);
    assert!(w.calls().iter().any(|c| c.starts_with("pacman -S ")), "{:?}", w.calls());
}

/// During Yggdrasil's install (its folder of masked hooks is there): every pacman transaction gets the system's hook folder
/// and the install's, so the start-up images are not rebuilt for each removal (LAB-66 step 6).
#[test]
fn during_the_install_pacman_skips_the_image_hook() {
    let mut w = world(
        &[INTEL],
        &["steam", "nvidia-utils", "lib32-nvidia-utils", "linux-cachyos-nvidia-open", "vulkan-intel", "intel-media-driver", "asusctl"],
        true,
    );
    let hooks = w.d.p("install-hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    w.env.retain(|(k, _)| k != "LABYRINTH_HW_HOOKS");
    w.env.push(("LABYRINTH_HW_HOOKS".into(), hooks.clone()));
    w.run(&[]);
    let flags = format!("--hookdir /etc/pacman.d/hooks --hookdir {hooks}");
    let calls = w.calls();
    for call in [
        format!("pacman -S --needed --noconfirm {flags} lib32-vulkan-intel"),
        format!("pacman -Rns --noconfirm {flags} lib32-nvidia-utils linux-cachyos-nvidia-open nvidia-utils"),
        format!("pacman -Rns --noconfirm {flags} asusctl"),
    ] {
        assert!(calls.contains(&call), "{call} not in {calls:?}");
    }
    assert!(!calls.iter().any(|c| c.starts_with("mkinitcpio")), "{calls:?}");
}

#[test]
fn the_start_does_nothing_while_the_chips_match_the_record() {
    let w = world(&[NVIDIA], &["nvidia-utils", "nvidia-settings", "linux-cachyos-nvidia-open"], true);
    write(&w.d.p("record"), "0x10de:0x1e07\n");
    assert_eq!(w.run(&["--if-changed"]), "");
    assert!(w.calls().is_empty());
    assert!(w.queries().is_empty(), "nothing asked while the chips match");
    // the card swapped for Intel's: the next start acts
    let w2 = world(&[INTEL], &["nvidia-utils"], true);
    write(&w2.d.p("record"), "0x10de:0x1e07\n");
    assert!(w2.run(&["--if-changed"]).contains("removing the drivers no chip here needs: nvidia-utils"));
    assert_eq!(w2.calls().last().map(String::as_str), Some("mkinitcpio -P"), "the start-up images follow the new chips");
}

#[test]
fn without_the_internet_nothing_is_removed_and_the_next_start_tries_again() {
    let w = world(&[INTEL], &["nvidia-utils"], false);
    // a new computer; the set-up of Steam on one whose chips are known; and a card that was swapped, also after such an end
    let (same, tried, other) = ("0x8086:0xa7a0\n", "0x8086:0xa7a0\nnot finished\n", "0x10de:0x1e07\n");
    let swapped = format!("{tried}{OLD_IMAGES}");
    for (before, args, after) in [
        ("", &["--if-changed"][..], tried),
        (same, &[], tried),
        (tried, &["--if-changed"], tried),
        (other, &["--if-changed"], &swapped),
        (&swapped, &["--if-changed"], &swapped),
        (&swapped, &[], &swapped),
    ] {
        if !before.is_empty() {
            write(&w.d.p("record"), before);
        }
        let _ = std::fs::remove_file(w.d.p("calls"));
        let o = run(HW, args, &w.env);
        assert_eq!(code(&o), 1, "whoever runs it as a set-up has to know");
        assert!(
            out(&o).contains("could not install them (no internet?)") && out(&o).contains("hardware setup not finished"),
            "{}",
            out(&o)
        );
        assert!(w.calls().iter().any(|c| c.starts_with("pacman -S ")) && !w.calls().iter().any(|c| c.starts_with("pacman -Rns")));
        assert_eq!(read(&w.d.p("record")), after);
    }
    // the next start, with the internet: the images are built again for a swapped card only
    for (before, images) in [(tried, false), (&swapped, true)] {
        let w = world(&[INTEL], &["steam"], true);
        write(&w.d.p("record"), before);
        w.run(&["--if-changed"]);
        assert_eq!((read(&w.d.p("record")).as_str(), w.calls().contains(&"mkinitcpio -P".to_string())), (same, images), "{before}");
    }
}

/// The stand-in for pacman, which is PACMAN, with other answers first: CASES by its first two arguments.
fn says_first(w: &World, pacman: &str, cases: &str) {
    stub(&w.d.p("bin"), "pacman", &format!("case \"$1 $2\" in {cases} esac\n{}", pacman.split_once('\n').unwrap().1));
}

/// Somebody has chosen another driver for NVIDIA's chip; pacman would put none of the planned ones beside it.
#[test]
fn another_nvidia_driver_stays_and_the_rest_comes_in() {
    let dkms = ["steam", "nvidia-utils", "nvidia-settings", "nvidia-open-dkms"];
    let old = ["steam", "nvidia-580xx-utils", "nvidia-580xx-settings", "linux-cachyos-nvidia-580xx"];
    let old_dkms = ["steam", "nvidia-580xx-utils", "nvidia-580xx-dkms", "lib32-nvidia-580xx-utils"];
    let one_kernels = ["steam", "nvidia-utils", "nvidia-settings", "lib32-nvidia-utils", "linux-cachyos-nvidia-580xx"];
    let series = "'-Q nvidia-utils') echo 'nvidia-580xx-utils 580.1-1'; exit 0;;";
    let with32 = format!("{series} '-Q lib32-nvidia-utils') echo 'lib32-nvidia-580xx-utils 580.1-1'; exit 0;;");
    let aur = format!("{series} '-Si lib32-nvidia-580xx-utils') exit 1;;");
    for (have, cases, comes) in [
        (&dkms[..], "", Some("lib32-nvidia-utils")),
        (&old, series, Some("lib32-nvidia-580xx-utils")),
        (&old, &aur, None),
        (&old_dkms, &with32, None),
        (&one_kernels, "", None),
    ] {
        let w = world(&[NVIDIA], have, true);
        says_first(&w, &read(&w.d.p("bin/pacman")), cases);
        let said = w.run(&[]);
        let came: Vec<String> = w.calls().into_iter().filter(|c| c.starts_with("pacman -S ")).collect();
        let want: Vec<String> = comes.iter().map(|p| format!("pacman -S --needed --noconfirm {p}")).collect();
        assert_eq!(came, want, "{have:?}: {said}");
        assert_eq!(read(&w.d.p("record")), "0x10de:0x1e07\n", "finished: no later try would change it");
        assert_eq!(said.contains("no package lib32-nvidia-580xx-utils"), cases == aur, "{said}");
    }
}

/// mesa-git provides the drivers of its own version and is in conflict with them: pacman could never install the planned ones.
#[test]
fn what_another_package_provides_is_not_installed() {
    let w = world(&[("0x1002", "0x744c")], &["steam", "mesa-git", "lib32-mesa-git"], true);
    let pacman = read(&w.d.p("bin/pacman"));
    says_first(&w, &pacman, "'-T vulkan-radeon' | '-T lib32-vulkan-radeon') exit 0;;");
    w.run(&[]);
    assert!(!w.calls().iter().any(|c| c.starts_with("pacman -S ")), "{:?}", w.calls());
    assert_eq!(read(&w.d.p("record")), "0x1002:0x744c\n");
    // it gives no answer: everything planned is asked for
    says_first(&w, &pacman, "'-T vulkan-radeon' | '-T lib32-vulkan-radeon') exit 1;;");
    w.run(&[]);
    assert!(w.calls().contains(&"pacman -S --needed --noconfirm lib32-vulkan-radeon vulkan-radeon".to_string()), "{:?}", w.calls());
}

/// Only the 64-bit half of it: the 32-bit driver that belongs to it is its own, and one that cannot come in is named.
#[test]
fn beside_mesa_git_the_32_bit_driver_is_mesa_gits() {
    let part = "pacman -S --needed --noconfirm lib32-mesa-git";
    for (more, cases, comes, says) in [
        (&[][..], "", true, "need: lib32-mesa-git"),
        (&[], "'-Si lib32-mesa-git') exit 1;;", false, "there's no package lib32-mesa-git"),
        (&["lib32-mesa"], "", false, "Run this in a terminal: run0 pacman -S lib32-mesa-git"),
    ] {
        let w = world(&[("0x1002", "0x744c"), INTEL], &[&["steam", "mesa-git", "intel-media-driver"], more].concat(), true);
        // (the stand-in answers a -T for one name at a time)
        let provides = "'-Q vulkan-radeon' | '-Q vulkan-intel') echo 'mesa-git 27.0.0-1'; exit 0;;\n\
                        '-T lib32-vulkan-intel') echo lib32-vulkan-intel; echo lib32-vulkan-radeon; exit 127;;";
        says_first(&w, &read(&w.d.p("bin/pacman")), &format!("{provides}\n{cases}"));
        let said = w.run(&[]);
        let came: Vec<String> = w.calls().into_iter().filter(|c| c.starts_with("pacman -S ")).collect();
        assert_eq!(came, if comes { vec![part.to_string()] } else { vec![] }, "{said}");
        assert!(said.contains(says) && !said.contains("no internet?"), "{said}");
        assert_eq!(read(&w.d.p("record")), "0x1002:0x744c\n0x8086:0xa7a0\n", "no later try would change it");
    }
}

#[test]
fn a_computer_without_a_graphics_chip_has_not_changed_its_chips() {
    let w = world(&[], &[], true);
    for _ in 0..2 {
        w.run(&[]);
    }
    assert!(!w.calls().contains(&"mkinitcpio -P".to_string()), "{:?}", w.calls());
}

/// Neither linux-zen nor a kernel of the user's own has a package with NVIDIA's module.
#[test]
fn a_module_no_repository_has_does_not_stand_in_the_way_of_the_rest() {
    let w = world(&[NVIDIA], &["steam", "nvidia-utils", "nvidia-settings", "linux-cachyos-nvidia-open"], true);
    write(&w.d.p("modules/7.3.4-zen1/pkgbase"), "linux-zen\n");
    let pacman = read(&w.d.p("bin/pacman"));
    let knows = |names: &str| says_first(&w, &pacman, &format!("{names}) exit 0;; -Si*) exit 1;;"));
    knows("'-Si nvidia-utils' | '-Si lib32-nvidia-utils'");
    let said = w.run(&[]);
    assert!(said.contains("no package linux-zen-nvidia-open"), "{said}");
    assert!(w.calls().contains(&"pacman -S --needed --noconfirm lib32-nvidia-utils".to_string()), "{:?}", w.calls());
    assert_eq!(read(&w.d.p("record")), "0x10de:0x1e07\n", "nothing to wait for: linux-cachyos has its module");
    // the list with linux-zen itself did not come: its module may be in it, and the rest is finished all the same
    let conf = |lists: &[&str]| {
        stub(&w.d.p("bin"), "pacman-conf", "[ \"$*\" = --repo-list ] && printf 'core\\nzens\\n'");
        let _ = std::fs::remove_dir_all(w.d.p("sync"));
        lists.iter().for_each(|l| write(&w.d.p(&format!("sync/{l}.db")), ""));
    };
    let mut env = w.env.clone();
    env.push(("LABYRINTH_PACMAN_SYNC".into(), w.d.p("sync")));
    for (lists, zen, after) in [
        (&["core"][..], "", "0x10de:0x1e07\nnot finished\n"),
        (&["core", "zens"], "", "0x10de:0x1e07\n"),
        (&["core"], " | '-Si linux-zen'", "0x10de:0x1e07\n"),
    ] {
        conf(lists);
        knows(&format!("'-Si nvidia-utils' | '-Si lib32-nvidia-utils'{zen}"));
        write(&w.d.p("record"), "0x1002:0x744c\n");
        let _ = std::fs::remove_file(w.d.p("calls"));
        for images in [true, false] {
            let o = run(HW, &["--if-changed"], &env);
            assert_eq!((code(&o), read(&w.d.p("record")).as_str()), (0, after), "{lists:?} {}", out(&o));
            assert_eq!(w.calls().contains(&"mkinitcpio -P".to_string()), images, "built once: {:?}", w.calls());
            let _ = std::fs::remove_file(w.d.p("calls"));
        }
    }
    // no list of packages at all says nothing about this one
    knows("none");
    w.run(&[]);
    assert!(w.calls().contains(&"pacman -S --needed --noconfirm lib32-nvidia-utils linux-zen-nvidia-open".to_string()), "{:?}", w.calls());
}

/// nvidia-utils keeps nouveau from being loaded: without NVIDIA's module a kernel would have no driver for the chip at all.
#[test]
fn nouveau_stays_when_a_kernel_would_have_no_module() {
    for (kernels, have) in
        [(&["linux-zen"][..], &["steam"][..]), (&["linux-cachyos", "linux-zen"], &["steam", "linux-cachyos-nvidia-open"])]
    {
        let w = world(&[NVIDIA, INTEL], have, true);
        std::fs::remove_dir_all(w.d.p("modules")).unwrap();
        for k in kernels {
            write(&w.d.p(&format!("modules/7.3.4-{k}/pkgbase")), &format!("{k}\n"));
        }
        let pacman = read(&w.d.p("bin/pacman"));
        says_first(&w, &pacman, "'-Si linux-zen-nvidia-open') exit 1;;");
        let said = w.run(&[]);
        assert!(said.contains("no package linux-zen-nvidia-open") && said.contains("nouveau stays"), "{said}");
        let came: Vec<String> = w.calls().into_iter().filter(|c| c.starts_with("pacman -S ")).collect();
        assert_eq!(came, ["pacman -S --needed --noconfirm intel-media-driver lib32-vulkan-intel vulkan-intel"], "the other chip's");
        assert_eq!(read(&w.d.p("record")), "0x10de:0x1e07\n0x8086:0xa7a0\nnot finished\n");
    }
}

/// The lists of the repository with the modules did not come (its mirrors failed), or a kernel without one is there beside ours: the
/// next start looks again and only asks, takes nothing away meanwhile, and builds the images once, when the driver is in.
#[test]
fn a_driver_that_cannot_be_had_yet_is_looked_for_at_the_next_start() {
    let w = world(&[NVIDIA], &["vulkan-radeon"], true);
    write(&w.d.p("record"), "0x1002:0x744c\n");
    let pacman = read(&w.d.p("bin/pacman"));
    says_first(&w, &pacman, "'-Si linux-cachyos-nvidia-open') exit 1;;");
    for _ in 0..2 {
        assert!(w.run(&["--if-changed"]).contains("nouveau stays"));
        let calls = w.calls();
        assert!(!calls.iter().any(|c| c.starts_with("pacman") || c.starts_with("mkinitcpio")), "{calls:?}");
        assert_eq!(read(&w.d.p("record")), format!("0x10de:0x1e07\nnot finished\n{OLD_IMAGES}"));
    }
    write(&w.d.p("bin/pacman"), &pacman);
    w.run(&["--if-changed"]);
    let calls = w.calls();
    let done: Vec<&String> = calls.iter().filter(|c| c.starts_with("pacman") || c.starts_with("mkinitcpio")).collect();
    let install = "pacman -S --needed --noconfirm linux-cachyos-nvidia-open nvidia-settings nvidia-utils";
    assert_eq!(done, [install, "pacman -Rns --noconfirm vulkan-radeon", "mkinitcpio -P"]);
    assert_eq!(read(&w.d.p("record")), "0x10de:0x1e07\n");
    assert_eq!(w.run(&["--if-changed"]), "");
}

/// One NVIDIA card for another, with a kernel beside ours whose module has another name or comes from elsewhere: the images carry the
/// firmware of the old card, and nothing else would build them again.
#[test]
fn a_kernel_without_our_module_does_not_keep_the_old_images() {
    for (kernel, module) in
        [("linux-lts", Some("nvidia-open-lts")), ("linux", Some("nvidia-open")), ("linux-zen", None), ("linux-lts", None)]
    {
        let mut have = vec!["nvidia-utils", "nvidia-settings", "linux-cachyos-nvidia-open"];
        have.extend(module);
        let w = world(&[NVIDIA], &have, true);
        write(&w.d.p("modules/7.3.4-other/pkgbase"), &format!("{kernel}\n"));
        write(&w.d.p("record"), "0x10de:0x2f04\n");
        let pacman = read(&w.d.p("bin/pacman"));
        says_first(&w, &pacman, &format!("'-Si {kernel}-nvidia-open') exit 1;;"));
        let said = w.run(&["--if-changed"]);
        assert_eq!(said.contains("no package"), module.is_none(), "{said}");
        let calls = w.calls();
        assert!(calls.contains(&"mkinitcpio -P".to_string()) && !calls.iter().any(|c| c.starts_with("pacman")), "{kernel}: {calls:?}");
        assert_eq!(read(&w.d.p("record")), "0x10de:0x1e07\n");
        assert_eq!(w.run(&["--if-changed"]), "");
    }
    // no kernel has one, though nvidia-utils is there: that has to come yet
    let w = world(&[NVIDIA], &["nvidia-utils", "nvidia-settings"], true);
    write(&w.d.p("record"), "0x10de:0x2f04\n");
    let pacman = read(&w.d.p("bin/pacman"));
    says_first(&w, &pacman, "'-Si linux-cachyos-nvidia-open') exit 1;;");
    w.run(&["--if-changed"]);
    assert_eq!(read(&w.d.p("record")), format!("0x10de:0x1e07\nnot finished\n{OLD_IMAGES}"));
}

/// A dock with a card whose driver cannot be had: the images were never built for it, and need no building when it is gone again.
#[test]
fn a_dock_that_changed_no_image_costs_none_when_it_goes() {
    let have = ["vulkan-intel", "intel-media-driver"];
    let docked = world(&[NVIDIA, INTEL], &have, true);
    write(&docked.d.p("record"), "0x8086:0xa7a0\n");
    let pacman = read(&docked.d.p("bin/pacman"));
    says_first(&docked, &pacman, "'-Si linux-cachyos-nvidia-open') exit 1;;");
    docked.run(&["--if-changed"]);
    let record = read(&docked.d.p("record"));
    assert_eq!(record, "0x10de:0x1e07\n0x8086:0xa7a0\nnot finished\nstart-up images are for: 0x8086:0xa7a0\n");
    let alone = world(&[INTEL], &have, true);
    write(&alone.d.p("record"), &record);
    alone.run(&["--if-changed"]);
    assert!(!alone.calls().iter().any(|c| c.starts_with("mkinitcpio")), "{:?}", alone.calls());
    assert_eq!(read(&alone.d.p("record")), "0x8086:0xa7a0\n");
    // with its driver in, they are the dock's
    write(&docked.d.p("bin/pacman"), &pacman);
    docked.run(&["--if-changed"]);
    assert_eq!(docked.calls().last().map(String::as_str), Some("mkinitcpio -P"));
    write(&alone.d.p("record"), &read(&docked.d.p("record")));
    alone.run(&["--if-changed"]);
    assert!(alone.calls().contains(&"mkinitcpio -P".to_string()));
}

#[test]
fn images_that_could_not_be_built_are_tried_once_more() {
    let w = world(&[INTEL], &["vulkan-intel", "intel-media-driver"], true);
    let mkinitcpio = read(&w.d.p("bin/mkinitcpio"));
    let build = |works: bool| {
        let body = mkinitcpio.split_once('\n').unwrap().1;
        stub(&w.d.p("bin"), "mkinitcpio", &if works { body.to_string() } else { format!("{body}\nexit 1") });
    };
    let start = |args: &[&str]| {
        let _ = std::fs::remove_file(w.d.p("calls"));
        let o = run(HW, args, &w.env);
        (code(&o), w.calls().contains(&"mkinitcpio -P".to_string()), out(&o), read(&w.d.p("record")))
    };
    let once = "0x8086:0xa7a0\nnot finished\nstart-up images not built yet\nstart-up images could not be built\n";
    let twice = "0x8086:0xa7a0\nstart-up images not built yet\nstart-up images could not be built, twice: run0 mkinitcpio -P\n";
    let done = "0x8086:0xa7a0\n";
    write(&w.d.p("record"), "0x1002:0x744c\n");
    build(false);
    let (rc, built, said, record) = start(&["--if-changed"]);
    assert_eq!((rc, built, record.as_str()), (1, true, once));
    assert!(said.contains("trying again at the next start") && said.contains("hardware setup not finished"), "{said}");
    let (rc, built, said, record) = start(&["--if-changed"]);
    assert_eq!((rc, built, record.as_str()), (1, true, twice));
    assert!(said.contains("this won't be tried again automatically. To do it yourself: run0 mkinitcpio -P"), "{said}");
    // from then on none does: not a start, nor one that has to look for a driver, nor the set-up of Steam, with the internet or without
    assert_eq!(start(&["--if-changed"]), (0, false, String::new(), twice.into()));
    let looks = twice.replace(OLD_IMAGES, &format!("not finished\n{OLD_IMAGES}"));
    for (internet, before, args, ends, after) in
        [(true, looks.as_str(), &["--if-changed"][..], 0, twice), (false, twice, &[], 1, &looks), (true, twice, &[], 0, twice)]
    {
        let w = world(&[INTEL], &["vulkan-intel"], internet);
        write(&w.d.p("record"), before);
        let o = run(HW, args, &w.env);
        assert_eq!((code(&o), read(&w.d.p("record")).as_str()), (ends, after), "{}", out(&o));
        assert!(!w.calls().contains(&"mkinitcpio -P".to_string()), "{:?}", w.calls());
    }
    // the set-up of Steam has its drivers, whatever the images do
    write(&w.d.p("record"), once);
    assert_eq!((start(&[]).0, read(&w.d.p("record")).as_str()), (0, twice));
    // another card is a new reason, and nobody knows what is in the images
    write(&w.d.p("record"), &twice.replace("0x8086:0xa7a0", "0x1002:0x744c"));
    assert_eq!(start(&["--if-changed"]).3, once);
    build(true);
    let (rc, built, _, record) = start(&["--if-changed"]);
    assert_eq!((rc, built, record.as_str()), (0, true, done));
    assert_eq!(start(&["--if-changed"]), (0, false, String::new(), done.into()));
}

/// While a driver cannot be had, each start looks for it, and leaves alone what the user has set otherwise since the first one.
#[test]
fn a_start_that_looks_again_sees_only_to_the_drivers() {
    let settings = ["systemctl disable switcheroo-control.service", "pacman -Rns --noconfirm asusctl"];
    let services = "systemctl enable nvidia-suspend.service nvidia-hibernate.service nvidia-resume.service";
    for swapped in [false, true] {
        let w = world(&[NVIDIA], &["asusctl"], true);
        if swapped {
            write(&w.d.p("record"), "0x1002:0x744c\n");
        }
        let pacman = read(&w.d.p("bin/pacman"));
        says_first(&w, &pacman, "'-Si linux-cachyos-nvidia-open') exit 1;;");
        w.run(&["--if-changed"]);
        assert_eq!(w.calls(), [services, settings[0], settings[1]]);
        let again = || {
            let _ = std::fs::remove_file(w.d.p("calls"));
            let o = run(HW, &["--if-changed"], &w.env);
            assert_eq!((code(&o), err(&o).as_str()), (0, ""), "no setting of NVIDIA's written either");
        };
        again();
        assert!(!exists(&w.d.p("calls")), "{:?}", w.calls());
        // somebody runs it: everything is seen to
        w.run(&[]);
        assert_eq!(w.calls(), [services, settings[0], settings[1]]);
        // the driver is there at last, and brings the services with it
        write(&w.d.p("bin/pacman"), &pacman);
        again();
        let mut calls = vec!["pacman -S --needed --noconfirm linux-cachyos-nvidia-open nvidia-settings nvidia-utils", services];
        calls.extend(swapped.then_some("mkinitcpio -P"));
        assert_eq!(w.calls(), calls);
        assert_eq!(read(&w.d.p("record")), "0x10de:0x1e07\n");
    }
}

/// Somebody installs the driver by hand meanwhile, or the power goes when pacman has just put it in: its sleep services came with it.
#[test]
fn a_driver_that_came_another_way_gets_its_sleep_services() {
    let w = world(&[NVIDIA], &["nvidia-open-dkms", "nvidia-settings", "nvidia-utils"], true);
    write(&w.d.p("record"), "0x10de:0x1e07\nnot finished\n");
    w.run(&["--if-changed"]);
    assert_eq!(w.calls(), ["systemctl enable nvidia-suspend.service nvidia-hibernate.service nvidia-resume.service"]);
    assert_eq!(read(&w.d.p("record")), "0x10de:0x1e07\n");
    // once: from then on they are the user's
    std::fs::remove_file(w.d.p("calls")).unwrap();
    assert_eq!(w.run(&["--if-changed"]), "");
    assert!(!exists(&w.d.p("calls")));
}

/// A restart or a power cut during the download: with pacman's lock left behind nothing could be installed or updated any more.
#[test]
fn no_lock_of_pacmans_stays_behind() {
    let unit = read(concat!(env!("CARGO_MANIFEST_DIR"), "/units/system/labyrinth-hardware-setup.service"));
    assert!(unit.lines().any(|l| l == "KillSignal=SIGINT"), "pacman lets go of it on SIGINT, not on SIGTERM: {unit}");
    let w = world(&[NVIDIA], &[], true);
    let pacman = read(&w.d.p("bin/pacman"));
    let lock = w.d.p("db.lck");
    says_first(&w, &pacman, &format!("'-S --needed'*) [ ! -e {lock} ] || exit 1;;"));
    write(&lock, "");
    w.run(&["--if-changed"]);
    assert_eq!(read(&w.d.p("record")), "0x10de:0x1e07\n");
    // nor is the old driver kept because of one
    let old = world(&[INTEL], &["vulkan-intel", "intel-media-driver", "vulkan-radeon"], true);
    write(&old.d.p("record"), "0x1002:0x744c\n");
    write(&old.d.p("db.lck"), "");
    old.run(&["--if-changed"]);
    assert!(old.calls().contains(&"pacman -Rns --noconfirm vulkan-radeon".to_string()) && !exists(&old.d.p("db.lck")));
    // one that is held is waited for by nobody and stays
    let held = std::fs::File::create(&lock).unwrap();
    std::fs::remove_file(w.d.p("record")).unwrap();
    assert_eq!(code(&run(HW, &["--if-changed"], &w.env)), 1);
    assert!(exists(&lock));
    drop(held);
}

#[test]
fn a_dry_run_changes_nothing() {
    let w = world(&[NVIDIA, INTEL], &["vulkan-radeon"], true);
    let said = w.run(&["--dry-run"]);
    assert!(said.contains("two graphics chips: GPU switching is on"), "{said}");
    assert!(said.contains("would run: pacman -Rns --noconfirm vulkan-radeon"), "{said}");
    assert!(w.calls().is_empty());
    assert!(!exists(&w.d.p("record")));
}

/// `--named`, for the installer's Summary (YGG-276): a line for each vendor's chips with their driver, and nothing else is done: no
/// package asked for, no service, no record. A card that no driver is there for is named as that, with a note.
#[test]
fn the_chips_are_named_with_their_drivers_and_nothing_is_done() {
    const AMD: (&str, &str) = ("0x1002", "0x73bf");
    const GTX_1080: (&str, &str) = ("0x10de", "0x1b80");
    let old = "NOTE: This NVIDIA card is older than NVIDIA's driver supports (GeForce GTX 16 and RTX 20 are the first), and there is no \
               other driver for it here yet: the picture on it may be slow or stay dark.\n";
    for (chips, said) in [
        (&[NVIDIA][..], "NVIDIA, driver nvidia-open\n".to_string()),
        (&[NVIDIA, INTEL], "Intel, driver Mesa (vulkan-intel)\nNVIDIA, driver nvidia-open\n".into()),
        (&[AMD, AMD], "AMD, driver Mesa (vulkan-radeon)\n".into()),
        (&[INTEL, GTX_1080], format!("Intel, driver Mesa (vulkan-intel)\nNVIDIA (an older card), no driver\n{old}")),
        (&[GTX_1080, NVIDIA], format!("NVIDIA, driver nvidia-open\nNVIDIA (an older card), no driver\n{old}")),
        // a virtual machine's
        (&[("0x1af4", "0x1050")], String::new()),
        (&[], String::new()),
    ] {
        let w = world(chips, &[], true);
        assert_eq!(w.run(&["--named"]), said, "{chips:?}");
        assert!(!exists(&w.d.p("calls")) && !exists(&w.d.p("queries")) && !exists(&w.d.p("record")), "{chips:?}: it only looks");
    }
}

/// The set-up itself warns of such a card, in words the install shows on its last page; no other card gets that.
#[test]
fn a_card_without_a_driver_is_warned_of() {
    let said = world(&[("0x10de", "0x1c82")], &[], true).run(&[]);
    assert!(said.contains("==> WARNING: This NVIDIA card is older than NVIDIA's driver supports"), "{said}");
    for chips in [&[NVIDIA][..], &[INTEL], &[("0x10de", "0x1e02")], &[("0x10de", "0x2f04")]] {
        assert!(!world(chips, &[], true).run(&[]).contains("WARNING"), "{chips:?}");
    }
}
