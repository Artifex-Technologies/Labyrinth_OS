//! labyrinth-hardware-setup [--dry-run] [--if-changed] | --named: the drivers and device tools this computer needs, and no others: the
//! graphics drivers its chips need (the gpu module decides: installed first, then the other vendors' removed), NVIDIA's
//! sleep services and power setting only with NVIDIA, GPU switching for two graphics chips, ASUS's tools. The install runs
//! it on the installed system from labyrinth-install-cleanup, before the start-up images are built (the image carries every
//! driver and installs offline): Yggdrasil's install then has its folder of masked pacman hooks in /run, and every pacman
//! here is given it (`--hookdir`), so the images are built once, afterwards; labyrinth-hardware-setup.service runs
//! it at each start with --if-changed, which does nothing while the chips match the record of the last run
//! (/var/lib/labyrinth/hardware-chips), so a swapped card gets its driver and loses the old one, and the start-up images are
//! rebuilt for the new chips (their drivers and firmware were chosen for the old ones). When a driver could not be installed it
//! ends with 1 and says so in the record, so the next start tries again; when no repository has a kernel's module for NVIDIA the
//! next start looks for it again. Such a start only sees to the drivers: what else was set here may have been changed by the user
//! since. Start-up images that could not be built are tried once more, at the next start, and then only by hand. A start after an
//! update that was cut short changes nothing (update_end.rs): that is repaired first, and the one after it sees to the drivers. Output and calls go to /var/log/labyrinth-hardware.log. LABYRINTH_HW_SYS, LABYRINTH_HW_MODULES,
//! LABYRINTH_HW_RECORD, LABYRINTH_HW_HOOKS, LABYRINTH_HW_LOCK, LABYRINTH_HW_PROBLEM and LABYRINTH_PACMAN_SYNC (tests only) are
//! another /sys, /usr/lib/modules, record, hook folder, lock of pacman's, note about an update and folder of pacman's lists.

use crate::first_components::let_go_of;
use crate::gpu;
use crate::rollback::PACMAN_LOCK;
use crate::sh::{self, Io};
use crate::update_end;

const LOG: &str = "/var/log/labyrinth-hardware.log";
/// The display controllers at the last run, with `UNFINISHED` beside them when it did not come to its end.
const RECORD: &str = "/var/lib/labyrinth/hardware-chips";
/// A line in the record beside the chips, when their driver could not be installed or is not to be had.
const UNFINISHED: &str = "not finished";
/// One more, when they are not the chips that the start-up images were built for: with those chips behind it while they are all still
/// there (a dock with a card came to them), or without when nobody knows what is in the images: a card was swapped or a build failed.
const IMAGES_FOR: &str = "start-up images are for: ";
const OLD_IMAGES: &str = "start-up images not built yet";
/// And one when that build failed, the first time and the second.
const FAILED: &str = "start-up images could not be built";
const GIVEN_UP: &str = "start-up images could not be built, twice: run0 mkinitcpio -P";
const NVIDIA_POWER: &str = "/etc/modprobe.d/labyrinth-nvidia-power.conf";
/// Yggdrasil's install's folder of masked pacman hooks (the start-up images' own), there only while the install's clean-up
/// runs.
pub const INSTALL_HOOKS: &str = "/run/yggdrasil-install/hooks";

struct Ctx {
    dry: bool,
}

impl Ctx {
    fn say(&self, m: &str) {
        println!("==> {m}");
        if !self.dry {
            let _ = sh::append(LOG, format!("{} {m}\n", sh::date_iso()).as_bytes());
        }
    }

    /// The command, its output and errors into the log (`"$@" >>LOG 2>&1`); with --dry-run only said. Whether it worked.
    fn run(&self, argv: &[&str]) -> bool {
        if self.dry {
            println!("    would run: {}", argv.join(" "));
            return true;
        }
        let _ = std::io::Write::flush(&mut std::io::stdout());
        let log = std::fs::OpenOptions::new().append(true).create(true).open(LOG);
        let r = match log.and_then(|f| Ok((f.try_clone()?, f))) {
            Ok((o, e)) => std::process::Command::new(argv[0]).args(&argv[1..]).stdout(o).stderr(e).status().map(|s| s.success()),
            Err(_) => Ok(sh::run(argv, Io::Null, Io::Null) == 0),
        };
        r.unwrap_or_else(|e| {
            let _ = sh::append(LOG, format!("{}: {e}\n", argv[0]).as_bytes());
            false
        })
    }
}

/// ASUS's tools, kept on ASUS computers only.
const ASUS: [&str; 2] = ["rog-control-center", "asusctl"];

/// Every package this program asks about, in one `pacman -Q` (not one call each): every graphics driver a plan may name,
/// Steam (which wants the 32-bit ones) and ASUS's tools.
pub fn asked(kernels: &[String]) -> Vec<String> {
    let mut v: Vec<String> = gpu::every(kernels).into_iter().collect();
    v.push("steam".into());
    v.extend(ASUS.map(String::from));
    v
}

/// What the record of the last run says.
#[derive(Default)]
struct Record {
    chips: Vec<String>,
    /// the chips the start-up images were built for, when that is known: pacman's hook builds them too, for the chips of that moment,
    /// so it is only known as long as these have been among the chips ever since
    images_for: Option<Vec<String>>,
    /// that build failed, once or twice
    failed: bool,
    given_up: bool,
    /// nothing is left for the next start
    done: bool,
}

impl Record {
    fn read(text: &str) -> Record {
        let mut r = Record { done: true, ..Default::default() };
        let (mut images_for, mut unknown) = (None, false);
        for l in text.lines().filter(|l| !l.is_empty()) {
            match l {
                UNFINISHED => r.done = false,
                OLD_IMAGES => unknown = true,
                FAILED => r.failed = true,
                GIVEN_UP => r.given_up = true,
                _ => match l.strip_prefix(IMAGES_FOR) {
                    Some(chips) => images_for = Some(chips.split_whitespace().map(String::from).collect()),
                    None => r.chips.push(l.into()),
                },
            }
        }
        r.images_for = if unknown { None } else { images_for.or_else(|| Some(r.chips.clone())) };
        r
    }

    fn text(&self) -> String {
        let mut lines = self.chips.clone();
        lines.extend((!self.done).then(|| UNFINISHED.into()));
        match &self.images_for {
            Some(chips) if *chips == self.chips => {}
            Some(chips) => lines.push(format!("{IMAGES_FOR}{}", chips.join(" "))),
            None => lines.push(OLD_IMAGES.into()),
        }
        lines.extend(self.failed.then(|| FAILED.into()));
        lines.extend(self.given_up.then(|| GIVEN_UP.into()));
        lines.join("\n") + "\n"
    }
}

/// The installed package that is NAME or provides it.
pub fn provider(name: &str) -> Option<String> {
    let (rc, out) = sh::capture(&["pacman", "-Q", name], Io::Null);
    let said = String::from_utf8_lossy(&out);
    said.split_whitespace().next().filter(|_| rc == 0).map(String::from)
}

/// Whether a repository pacman knows has the package NAME.
pub(crate) fn listed(name: &str) -> bool {
    sh::quiet(&["pacman", "-Si", name])
}

/// The drivers Steam needs with this computer's chips (`gpu::for_steam`), whether they are here or not.
pub(crate) fn all_for_steam() -> Vec<String> {
    let chips = gpu::chips(&gpu::controllers(&env_or("LABYRINTH_HW_SYS", "/sys")));
    gpu::for_steam(chips, &provider)
}

/// Those of them to name in the pacman that installs Steam: what nothing installed provides. LISTED says whether pacman can have one.
pub fn for_steam(listed: &dyn Fn(&str) -> bool) -> Vec<String> {
    let names = all_for_steam();
    wanting(&names.iter().map(String::as_str).collect::<Vec<_>>()).into_iter().filter(|p| listed(p)).collect()
}

/// Mesa's 32-bit drivers among those to INSTALL as they can be had beside what is here: with mesa-git in the place of the 64-bit ones
/// its own 32-bit part, which has them all.
fn mesa_here(c: &Ctx, install: &mut Vec<String>) {
    for p in std::mem::take(install) {
        let name = p.strip_prefix("lib32-").filter(|n| !n.contains("nvidia"));
        let there = name.and_then(|n| provider(n).filter(|q| q != n));
        let (Some(name), Some(there)) = (name, there) else {
            install.push(p);
            continue;
        };
        let part = gpu::part32(name, &provider);
        if install.contains(&part) {
            continue;
        }
        let stable = provider("lib32-mesa").filter(|q| q == "lib32-mesa");
        if let Some(stable) = stable {
            // pacman asks before it takes one package away for another, and is answered no here
            c.say(&format!(
                "{p} can't be installed alongside {there}, and {part} can't be installed while {stable} is there. Run this in a terminal: \
                 run0 pacman -S {part}"
            ));
        } else if !listed(&part) && listed("mesa") {
            c.say(&format!(
                "{p} can't be installed alongside {there}, and there's no package {part}: Steam's games have to get it another way"
            ));
        } else {
            install.push(part);
        }
    }
}

/// How NVIDIA's driver stands after `nvidia_here`.
#[derive(PartialEq)]
enum Nvidia {
    /// all that can be had is there or in the plan
    Here,
    /// the same, but for a kernel whose module may only be missing because the list of its repository did not come
    LookAgain,
    /// it has to wait for a kernel's module, or for a kernel that is removed later
    Waits,
}

/// Whether a repository of pacman's has no list here: what is in it is unknown then.
fn a_list_is_missing() -> bool {
    let lists = env_or("LABYRINTH_PACMAN_SYNC", "/var/lib/pacman/sync");
    sh::output(&["pacman-conf", "--repo-list"]).lines().any(|r| !sh::exists(&format!("{lists}/{}.db", r.trim())))
}

/// Those of NAMES that nothing installed is or provides (mesa-git has the drivers of its own version, and is in conflict with the
/// ones by themselves). All of them when pacman does not say.
fn wanting(names: &[&str]) -> Vec<String> {
    match sh::capture(&[&["pacman", "-T"], names].concat(), Io::Null) {
        (0, _) => vec![],
        (127, some) if !some.is_empty() => String::from_utf8_lossy(&some).lines().map(String::from).collect(),
        _ => names.iter().map(|n| n.to_string()).collect(),
    }
}

/// NVIDIA's packages among those to INSTALL as they can be had here. pacman installs nothing at all when one of them is unknown or in
/// conflict with what is there.
fn nvidia_here(c: &Ctx, install: &mut Vec<String>, kernels: &[String]) -> Nvidia {
    let words = |argv: &[&str]| -> Vec<String> {
        let out = sh::capture(argv, Io::Null).1;
        String::from_utf8_lossy(&out).split_whitespace().map(String::from).collect()
    };
    // Another series, for older cards, stands in for nvidia-utils (nvidia-580xx-utils), which pacman names then. Whoever chose it has
    // chosen its module too; the 32-bit part, for Steam, is its own.
    if let Some(utils) = provider("nvidia-utils").filter(|p| p != "nvidia-utils") {
        c.say(&format!("NVIDIA's driver is {utils} here: leaving it as it is"));
        let bits32 = format!("lib32-{utils}");
        let wants32 = install.iter().any(|p| p == "lib32-nvidia-utils") && !sh::quiet(&["pacman", "-Q", "lib32-nvidia-utils"]);
        let ours = gpu::vendor(gpu::NVIDIA, kernels, true);
        install.retain(|p| !ours.contains(p));
        install.extend(wants32.then_some(bits32));
    }
    // a module that DKMS builds is for every kernel; and one kernel may have another one of its own (Arch names its two differently)
    let there = words(&["pacman", "-Qq"]);
    let dkms = there.iter().any(|p| p.starts_with("nvidia-") && p.ends_with("-dkms"));
    let arch = |k: &str| match k {
        "linux" => ["nvidia-open", "nvidia"],
        "linux-lts" => ["nvidia-open-lts", "nvidia-lts"],
        _ => [""; 2],
    };
    let another = |k: &String| dkms || there.iter().any(|p| p.starts_with(&format!("{k}-nvidia")) || arch(k).contains(&p.as_str()));
    let there_already: Vec<String> = kernels.iter().filter(|k| another(k)).map(|k| gpu::nvidia_module(k)).collect();
    install.retain(|p| !there_already.contains(p));
    // A kernel from elsewhere (linux-zen, one of the user's own) has no package with the module under its name, and an old series'
    // 32-bit part may come from the AUR only. (Without any list of packages pacman could not say.)
    let theirs = |p: &String| p.contains("nvidia") && p != "nvidia-utils";
    if install.iter().any(theirs) && listed("nvidia-utils") {
        let (known, unknown): (Vec<_>, Vec<_>) = install.drain(..).partition(|p| !theirs(p) || listed(p));
        *install = known;
        for p in &unknown {
            c.say(&format!("no package {p}: what it has for NVIDIA's chip has to come another way"));
        }
        // nvidia-utils keeps nouveau from being loaded, and such a kernel would have nothing for the chip then
        let without = kernels.iter().find(|k| unknown.contains(&gpu::nvidia_module(k)));
        if let Some(k) = without.filter(|_| install.iter().any(|p| p == "nvidia-utils")) {
            c.say(&format!("nouveau stays: with NVIDIA's driver, {k} would have no driver for this chip"));
            install.retain(|p| !p.contains("nvidia"));
            return Nvidia::Waits;
        }
        // It is there, and nouveau away with it. A kernel from elsewhere beside one that has its module is no reason to wait.
        if without.is_some() && kernels.iter().all(|k| unknown.contains(&gpu::nvidia_module(k))) {
            return Nvidia::Waits;
        }
        // (a repository that has the kernel has its module too, if there is one)
        let unseen = |k: &&String| unknown.contains(&gpu::nvidia_module(k)) && !listed(k);
        if let Some(k) = kernels.iter().find(unseen).filter(|_| a_list_is_missing()) {
            c.say(&format!("a repository's package list is missing: looking for {k}'s module again at the next start"));
            return Nvidia::LookAgain;
        }
    }
    Nvidia::Here
}

pub(crate) fn env_or(name: &str, default: &str) -> String {
    match std::env::var(name) {
        Ok(s) if !s.is_empty() => s,
        _ => default.into(),
    }
}

/// From a capital to a full stop.
fn sentence(words: &str) -> String {
    let mut c = words.chars();
    c.next().map(|first| format!("{}{}.", first.to_uppercase(), c.as_str())).unwrap_or_default()
}

pub fn main(args: &[String]) -> i32 {
    sh::set_prog("labyrinth-hardware-setup");
    let sys = env_or("LABYRINTH_HW_SYS", "/sys");
    let modules = env_or("LABYRINTH_HW_MODULES", "/usr/lib/modules");
    let record = env_or("LABYRINTH_HW_RECORD", RECORD);
    // during the install: the system's own hook folder and the install's, whose same-named hook wins (masked); without
    // --hookdir pacman reads /etc/pacman.d/hooks, so it is named first
    let hooks = env_or("LABYRINTH_HW_HOOKS", INSTALL_HOOKS);
    let hookdirs: Vec<&str> = if sh::is_dir(&hooks) { vec!["--hookdir", "/etc/pacman.d/hooks", "--hookdir", &hooks] } else { vec![] };
    let pacman = |op: &[&'static str]| -> Vec<&str> {
        let mut v: Vec<&str> = op.to_vec();
        v.extend(&hookdirs);
        v
    };
    let flags: Vec<&str> = args.iter().skip(1).map(String::as_str).collect();
    let c = Ctx { dry: flags.contains(&"--dry-run") };

    // graphics chips, by the PCI vendor of every display controller (class 0x03xxxx)
    let controllers = gpu::controllers(&sys);
    if flags.contains(&"--named") {
        for line in gpu::named(&controllers) {
            println!("{line}");
        }
        if gpu::none_for(&controllers) {
            println!("NOTE: {}", sentence(gpu::TOO_OLD));
        }
        return 0;
    }
    let at_start = flags.contains(&"--if-changed");
    let old = sh::cat(&record).map(|t| Record::read(&t));
    let same = old.as_ref().is_some_and(|o| o.chips == controllers);
    let nothing_left = old.as_ref().is_some_and(|o| o.done && (o.given_up || o.images_for.as_ref() == Some(&controllers)));
    if at_start && same && nothing_left {
        return 0;
    }
    if at_start && !update_end::may_restart(&env_or("LABYRINTH_HW_PROBLEM", update_end::PROBLEM)) {
        println!("==> the last update didn't finish, and has to be repaired first: {}", update_end::command());
        return 0;
    }
    // a card was swapped, added or taken out since the images were built, and not put back
    let swapped = old.as_ref().is_some_and(|o| o.images_for.as_ref() != Some(&controllers));
    // else an earlier start has seen to everything but the driver
    let all = !(at_start && same);
    let chips = gpu::chips(&controllers);
    let vendor = sh::cat(&format!("{sys}/class/dmi/id/sys_vendor")).unwrap_or_default();

    if gpu::none_for(&controllers) {
        // (the install shows a WARNING on its last page)
        c.say(&format!("WARNING: {}", sentence(gpu::TOO_OLD)));
    }
    if chips.nvidia {
        c.say("NVIDIA graphics found: keeping its driver");
        // NVIDIA keeps video memory across suspend and hibernate only if asked to
        if c.dry {
            println!("    would write {NVIDIA_POWER}");
        } else if all {
            if let Err(e) = sh::install_dir("/etc/modprobe.d", 0o755, None) {
                eprintln!("labyrinth-hardware-setup: couldn't make /etc/modprobe.d: {e}");
            }
            if let Err(e) = sh::write(NVIDIA_POWER, b"options nvidia NVreg_PreserveVideoMemoryAllocations=1\n") {
                eprintln!("labyrinth-hardware-setup: couldn't write {NVIDIA_POWER}: {e}");
            }
        }
    }

    // what these chips need, installed first, then what another vendor would need removed: a program that needs a driver
    // (Steam's games) always has one. Without the internet nothing is removed and the next start tries again.
    let kernels = gpu::kernels(&modules);
    let names = asked(&kernels);
    let have = sh::installed(&names.iter().map(String::as_str).collect::<Vec<_>>());
    let bits32 = have.contains("steam");
    let mut plan = gpu::plan(chips, &kernels, bits32, &|p| have.contains(p));
    if !plan.install.is_empty() {
        let wanting = wanting(&plan.install.iter().map(String::as_str).collect::<Vec<_>>());
        // (NVIDIA's have a rule of their own)
        plan.install.retain(|p| p.contains("nvidia") || wanting.contains(p));
        mesa_here(&c, &mut plan.install);
    }
    // (without a module nothing is removed and no image built: the next start looks again, and only asks pacman)
    let asks = chips.nvidia && !plan.install.is_empty();
    let nvidia = if asks { nvidia_here(&c, &mut plan.install, &kernels) } else { Nvidia::Here };
    if !c.dry {
        let_go_of(&env_or("LABYRINTH_HW_LOCK", PACMAN_LOCK));
    }
    let mut done = true;
    if !plan.install.is_empty() {
        c.say(&format!("installing the drivers these chips need: {}", plan.install.join(" ")));
        let mut argv = pacman(&["pacman", "-S", "--needed", "--noconfirm"]);
        argv.extend(plan.install.iter().map(String::as_str));
        if !c.run(&argv) {
            c.say("could not install them (no internet?): nothing is removed, and the next start tries again");
            done = false;
        }
    }
    let finished = done && nvidia != Nvidia::Waits;
    if chips.nvidia {
        // (the units are nvidia-utils', which may have come since the first look, by hand too)
        if all || finished {
            c.run(&["systemctl", "enable", "nvidia-suspend.service", "nvidia-hibernate.service", "nvidia-resume.service"]);
        }
    } else if finished && plan.remove.iter().any(|p| p == "nvidia-utils") {
        // its sleep services and power setting go with it
        c.run(&["systemctl", "disable", "nvidia-suspend.service", "nvidia-hibernate.service", "nvidia-resume.service"]);
        if c.dry {
            println!("    would remove {NVIDIA_POWER}");
        } else {
            let _ = std::fs::remove_file(NVIDIA_POWER);
        }
    }
    if finished && !plan.remove.is_empty() {
        c.say(&format!("removing the drivers no chip here needs: {}", plan.remove.join(" ")));
        let mut argv = pacman(&["pacman", "-Rns", "--noconfirm"]);
        argv.extend(plan.remove.iter().map(String::as_str));
        if !c.run(&argv) {
            // something else needs one of them: each on its own, so the rest still goes
            for p in &plan.remove {
                let mut one = pacman(&["pacman", "-Rns", "--noconfirm"]);
                one.push(p);
                if !c.run(&one) {
                    c.say(&format!("kept {p}: another package needs it"));
                }
            }
        }
    }

    if all {
        if chips.nvidia && chips.two() {
            c.say("two graphics chips: GPU switching is on (you can start apps on the NVIDIA chip)");
            c.run(&["systemctl", "enable", "switcheroo-control.service"]);
        } else {
            c.run(&["systemctl", "disable", "switcheroo-control.service"]);
        }
        let pk: Vec<&str> = ASUS.into_iter().filter(|p| have.contains(*p)).collect();
        if vendor.starts_with("ASUSTeK") {
            c.say(&format!("ASUS computer ({vendor}): keeping ASUS tools"));
        } else if !pk.is_empty() {
            c.say(&format!("not an ASUS computer: removing {}", pk.join(" ")));
            let mut argv = pacman(&["pacman", "-Rns", "--noconfirm"]);
            argv.extend(&pk);
            c.run(&argv);
        }
    }
    let mut now = Record { images_for: Some(controllers.clone()), ..Default::default() };
    // (somebody was told to do it by hand)
    let given_up = same && old.as_ref().is_some_and(|o| o.given_up);
    let mut images_failed = false;
    if finished && swapped && !given_up {
        // the start-up images hold the drivers and firmware autodetect and labyrinth-gpu-firmware chose for the old chips
        c.say("the graphics chips changed: rebuilding the startup images");
        if !c.run(&["mkinitcpio", "-P"]) {
            images_failed = true;
            now.given_up = same && old.as_ref().is_some_and(|o| o.failed);
            now.failed = !now.given_up;
            now.images_for = None;
            let next = if now.given_up {
                "this won't be tried again automatically. To do it yourself: run0 mkinitcpio -P"
            } else {
                "trying again at the next start"
            };
            c.say(&format!("couldn't build all of them ({LOG} says why); {next}"));
        }
    } else if swapped {
        let still_there = |chips: &Vec<String>| chips.iter().all(|c| controllers.contains(c));
        now.images_for = old.as_ref().and_then(|o| o.images_for.clone()).filter(still_there);
        now.failed = same && old.is_some_and(|o| o.failed);
        now.given_up = given_up;
    }
    let built = !(now.failed || now.given_up);
    now.done = finished && nvidia == Nvidia::Here && !now.failed;
    if !c.dry {
        let _ = sh::install_dir(&record[..record.rfind('/').unwrap_or(0)], 0o755, None);
        now.chips = controllers;
        if let Err(e) = sh::write(&record, now.text().as_bytes()) {
            eprintln!("labyrinth-hardware-setup: couldn't write {record}: {e}");
        }
    }
    let maker = if vendor.is_empty() { "unknown" } else { &vendor };
    let other = chips.amd || chips.intel;
    let end = if now.done && built { "done" } else { UNFINISHED };
    c.say(&format!("hardware setup {end} (nvidia={}, other graphics={}, maker={maker})", chips.nvidia as u8, other as u8));
    // whoever runs it as a set-up asks for the drivers
    (!done || (images_failed && at_start)) as i32
}
