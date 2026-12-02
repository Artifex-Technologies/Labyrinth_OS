//! labyrinth-hardware-setup [--dry-run] [--if-changed]: the drivers and device tools this computer needs, and no others: the
//! graphics drivers its chips need (the gpu module decides: installed first, then the other vendors' removed), NVIDIA's
//! sleep services and power setting only with NVIDIA, GPU switching for two graphics chips, ASUS's tools. The install runs
//! it on the installed system from labyrinth-install-cleanup, before the start-up images are built (the image carries every
//! driver and installs offline): Yggdrasil's install then has its folder of masked pacman hooks in /run, and every pacman
//! here is given it (`--hookdir`), so the images are built once, afterwards; labyrinth-hardware-setup.service runs
//! it at each start with --if-changed, which does nothing while the chips match the record of the last run
//! (/var/lib/labyrinth/hardware-chips), so a swapped card gets its driver and loses the old one, and the start-up images are
//! rebuilt for the new chips (their drivers and firmware were chosen for the old ones). Output and calls go to
//! /var/log/labyrinth-hardware.log. LABYRINTH_HW_SYS, LABYRINTH_HW_MODULES, LABYRINTH_HW_RECORD and LABYRINTH_HW_HOOKS
//! (tests only) are another /sys, /usr/lib/modules, record and hook folder.

use crate::gpu;
use crate::sh::{self, Io};

const LOG: &str = "/var/log/labyrinth-hardware.log";
/// The display controllers at the last run that finished.
const RECORD: &str = "/var/lib/labyrinth/hardware-chips";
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

fn env_or(name: &str, default: &str) -> String {
    match std::env::var(name) {
        Ok(s) if !s.is_empty() => s,
        _ => default.into(),
    }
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
    let signature = controllers.join("\n") + "\n";
    // (cat drops the last line break, as $(cat) did)
    if flags.contains(&"--if-changed") && sh::cat(&record).as_deref() == Some(signature.trim_end()) {
        return 0;
    }
    // a record from an earlier run that differs: a card was swapped, added or taken out
    let swapped = sh::cat(&record).is_some_and(|old| old != signature.trim_end());
    let chips = gpu::chips(&controllers);
    let vendor = sh::cat(&format!("{sys}/class/dmi/id/sys_vendor")).unwrap_or_default();

    if chips.nvidia {
        c.say("NVIDIA graphics found: keeping its driver");
        // NVIDIA keeps video memory across suspend and hibernate only if asked to
        if c.dry {
            println!("    would write {NVIDIA_POWER}");
        } else {
            if let Err(e) = sh::install_dir("/etc/modprobe.d", 0o755, None) {
                eprintln!("labyrinth-hardware-setup: cannot make /etc/modprobe.d: {e}");
            }
            if let Err(e) = sh::write(NVIDIA_POWER, b"options nvidia NVreg_PreserveVideoMemoryAllocations=1\n") {
                eprintln!("labyrinth-hardware-setup: cannot write {NVIDIA_POWER}: {e}");
            }
        }
    }

    // what these chips need, installed first, then what another vendor would need removed: a program that needs a driver
    // (Steam's games) always has one. Without the internet nothing is removed and the next start tries again.
    let kernels = gpu::kernels(&modules);
    let names = asked(&kernels);
    let have = sh::installed(&names.iter().map(String::as_str).collect::<Vec<_>>());
    let bits32 = have.contains("steam");
    let plan = gpu::plan(chips, &kernels, bits32, &|p| have.contains(p));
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
    if chips.nvidia {
        c.run(&["systemctl", "enable", "nvidia-suspend.service", "nvidia-hibernate.service", "nvidia-resume.service"]);
    } else if done && plan.remove.iter().any(|p| p == "nvidia-utils") {
        // its sleep services and power setting go with it (the units are nvidia-utils')
        c.run(&["systemctl", "disable", "nvidia-suspend.service", "nvidia-hibernate.service", "nvidia-resume.service"]);
        if c.dry {
            println!("    would remove {NVIDIA_POWER}");
        } else {
            let _ = std::fs::remove_file(NVIDIA_POWER);
        }
    }
    if done && !plan.remove.is_empty() {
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

    if chips.nvidia && chips.two() {
        c.say("two graphics chips: GPU switching on (apps can be started on the NVIDIA chip)");
        c.run(&["systemctl", "enable", "switcheroo-control.service"]);
    } else {
        c.run(&["systemctl", "disable", "switcheroo-control.service"]);
    }

    if vendor.starts_with("ASUSTeK") {
        c.say(&format!("ASUS computer ({vendor}): keeping ASUS tools"));
    } else {
        let pk: Vec<&str> = ASUS.into_iter().filter(|p| have.contains(*p)).collect();
        if !pk.is_empty() {
            c.say(&format!("not an ASUS computer: removing {}", pk.join(" ")));
            let mut argv = pacman(&["pacman", "-Rns", "--noconfirm"]);
            argv.extend(&pk);
            c.run(&argv);
        }
    }
    if done && swapped {
        // the start-up images hold the drivers and firmware autodetect and labyrinth-gpu-firmware chose for the old chips
        c.say("the graphics chips changed: rebuilding the start-up images");
        c.run(&["mkinitcpio", "-P"]);
    }
    if done && !c.dry {
        let _ = sh::install_dir(&record[..record.rfind('/').unwrap_or(0)], 0o755, None);
        if let Err(e) = sh::write(&record, signature.as_bytes()) {
            eprintln!("labyrinth-hardware-setup: cannot write {record}: {e}");
        }
    }
    let maker = if vendor.is_empty() { "unknown" } else { &vendor };
    let other = chips.amd || chips.intel;
    c.say(&format!("hardware setup done (nvidia={}, other graphics={}, maker={maker})", chips.nvidia as u8, other as u8));
    0
}
