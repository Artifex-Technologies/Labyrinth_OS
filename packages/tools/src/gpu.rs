//! The graphics drivers a computer needs, from the chips in it: every display controller (PCI class 0x03) by its vendor.
//! One place decides, for labyrinth-hardware-setup (at install, and at a start where the chips changed), labyrinth-gaming
//! (what it installs, and which chips' drivers its check looks at) and the Steam component. Mesa is always kept (it also
//! draws with the processor alone); each vendor adds its own Vulkan and video drivers, NVIDIA its kernel module for every
//! installed kernel; the 32-bit ones only where Steam is installed; GPU switching only with two chips. Everything another
//! vendor would need is unwanted.

use std::collections::BTreeSet;

/// The graphics vendors' PCI ids, as /sys and `vulkaninfo` write them.
pub const NVIDIA: &str = "0x10de";
pub const AMD: &str = "0x1002";
pub const INTEL: &str = "0x8086";

/// The graphics chips found, by vendor.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chips {
    pub nvidia: bool,
    pub amd: bool,
    pub intel: bool,
}

impl Chips {
    /// Two vendors' chips: a laptop's own graphics beside a separate card.
    pub fn two(&self) -> bool {
        [self.nvidia, self.amd, self.intel].iter().filter(|x| **x).count() > 1
    }

    /// Is a chip of this vendor (NVIDIA, AMD or INTEL) here?
    pub fn has(&self, vendor: &str) -> bool {
        match vendor {
            NVIDIA => self.nvidia,
            AMD => self.amd,
            INTEL => self.intel,
            _ => false,
        }
    }
}

/// Every display controller's folder under `sys`/bus/pci/devices (PCI class 0x03).
fn displays(sys: &str) -> Vec<String> {
    crate::sh::glob(&format!("{sys}/bus/pci/devices"), |_| true)
        .into_iter()
        .filter(|d| crate::sh::cat(&format!("{d}/class")).unwrap_or_default().starts_with("0x03"))
        .collect()
}

fn vendor_of(device: &str) -> String {
    crate::sh::cat(&format!("{device}/vendor")).unwrap_or_default().trim().to_string()
}

/// Every display controller under `sys` (/sys, or a made-up one in tests) as "vendor:device", sorted: what the boot-time
/// check compares with its record.
pub fn controllers(sys: &str) -> Vec<String> {
    let mut out: Vec<String> = displays(sys)
        .into_iter()
        .map(|d| {
            let p = crate::sh::cat(&format!("{d}/device")).unwrap_or_default();
            format!("{}:{}", vendor_of(&d), p.trim())
        })
        .collect();
    out.sort();
    out
}

/// The kernel driver each of this vendor's display controllers under `sys` is bound to (the name its `driver` link points
/// at; "" for one with none), sorted.
pub fn drivers(sys: &str, vendor: &str) -> Vec<String> {
    let mut out: Vec<String> = displays(sys)
        .into_iter()
        .filter(|d| vendor_of(d) == vendor)
        .map(|d| {
            std::fs::read_link(format!("{d}/driver"))
                .ok()
                .and_then(|l| l.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_default()
        })
        .collect();
    out.sort();
    out
}

/// The vendors among the controllers.
pub fn chips(controllers: &[String]) -> Chips {
    let has = |v: &str| controllers.iter().any(|c| c.split(':').next() == Some(v));
    Chips { nvidia: has(NVIDIA), amd: has(AMD), intel: has(INTEL) }
}

/// The first NVIDIA chip that the open kernel modules run (Turing: GeForce GTX 16 and RTX 20), by PCI device id. NVIDIA has numbered
/// its chips upwards, so what is below is an older one.
const FIRST_OPEN: u32 = 0x1e00;

/// Whether this controller ("vendor:device") is an NVIDIA chip too old for the driver there is here.
fn too_old(controller: &str) -> bool {
    let id = controller.strip_prefix(NVIDIA).and_then(|d| d.strip_prefix(":0x")).and_then(|d| u32::from_str_radix(d, 16).ok());
    id.is_some_and(|d| d < FIRST_OPEN)
}

/// What to know about a card that no driver is there for (LAB-69).
pub const TOO_OLD: &str =
    "this NVIDIA card is older than NVIDIA's driver supports (GeForce GTX 16 and RTX 20 are the first), and there is \
                           no other driver for it here yet: the picture on it may be slow or stay dark";

/// Each vendor's chips with the driver they get, for the installer's Summary: a line each.
pub fn named(controllers: &[String]) -> Vec<String> {
    let of = |v: &str| controllers.iter().any(|c| c.split(':').next() == Some(v) && !too_old(c));
    let mut out = vec![];
    for (on, line) in [
        (of(INTEL), "Intel, driver Mesa (vulkan-intel)"),
        (of(AMD), "AMD, driver Mesa (vulkan-radeon)"),
        (of(NVIDIA), "NVIDIA, driver nvidia-open"),
        (none_for(controllers), "NVIDIA (an older card), no driver"),
    ] {
        out.extend(on.then(|| line.to_string()));
    }
    out
}

/// Whether one of them is a chip that no driver is there for (`TOO_OLD`).
pub fn none_for(controllers: &[String]) -> bool {
    controllers.iter().any(|c| too_old(c))
}

/// The kernels installed, by package base (each /usr/lib/modules/*/pkgbase, as labyrinth-install-cleanup reads them).
pub fn kernels(modules: &str) -> Vec<String> {
    let mut out: Vec<String> = crate::sh::glob(modules, |_| true)
        .into_iter()
        .filter_map(|d| crate::sh::cat(&format!("{d}/pkgbase")))
        .map(|b| b.trim().to_string())
        .filter(|b| crate::install_cleanup::pkgbase_ok(b))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The package with NVIDIA's module for a kernel of the repositories (its package base).
pub fn nvidia_module(kernel: &str) -> String {
    format!("{kernel}-nvidia-open")
}

/// One vendor's packages; `bits32`: with the 32-bit ones (Steam is installed).
pub fn vendor(which: &str, kernels: &[String], bits32: bool) -> Vec<String> {
    let mut v: Vec<String> = match which {
        NVIDIA => {
            let mut v: Vec<String> = kernels.iter().map(|k| nvidia_module(k)).collect();
            v.extend(["nvidia-utils", "nvidia-settings"].map(String::from));
            v
        }
        AMD => vec!["vulkan-radeon".into()],
        _ => vec!["vulkan-intel".into(), "intel-media-driver".into()],
    };
    if bits32 {
        v.push(
            match which {
                NVIDIA => "lib32-nvidia-utils",
                AMD => "lib32-vulkan-radeon",
                _ => "lib32-vulkan-intel",
            }
            .into(),
        );
    }
    v
}

/// The 32-bit Vulkan drivers this computer's chips need (Steam's games): what labyrinth-gaming checks and installs.
pub fn vulkan32(c: Chips, provider: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    let mut out = vec![];
    for (on, name) in [(c.nvidia, "nvidia-utils"), (c.amd, "vulkan-radeon"), (c.intel, "vulkan-intel")] {
        let part = part32(name, provider);
        if on && !out.contains(&part) {
            out.push(part);
        }
    }
    out
}

/// The 32-bit part of the driver NAME, whose place PROVIDER may have taken: the two come from one source (mesa-git's cannot be mixed
/// with the drivers by themselves, nor one NVIDIA series with another).
pub fn part32(name: &str, provider: &dyn Fn(&str) -> Option<String>) -> String {
    format!("lib32-{}", provider(name).as_deref().unwrap_or(name))
}

/// The Vulkan drivers Steam needs on this computer, the 64-bit ones and their 32-bit parts. Steam asks for any, and pacman takes the
/// first in its lists then: the development version (lib32-mesa-git), which cannot even be installed where no 64-bit driver is.
/// `provider` names the installed package that is or stands for one, if any.
pub fn for_steam(c: Chips, provider: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    let mut names = vec![];
    // (without NVIDIA's own driver its chip has nouveau: nvidia-utils would keep that from being loaded)
    for (on, name) in [
        (c.nvidia && provider("nvidia-utils").is_some(), "nvidia-utils"),
        (c.nvidia && provider("nvidia-utils").is_none(), "vulkan-nouveau"),
        (c.amd, "vulkan-radeon"),
        (c.intel, "vulkan-intel"),
        // the processor draws, as in most virtual machines
        (c == Chips::default(), "vulkan-swrast"),
    ] {
        if on {
            names.extend([name.to_string(), part32(name, provider)].into_iter().filter(|n| !names.contains(n)).collect::<Vec<_>>());
        }
    }
    names
}

/// The graphics drivers among NAMES (what pacman has installed), whichever chips they are for, the 32-bit ones with BITS "lib32-" and
/// the 64-bit ones with "": those that draw with OpenGL too (Mesa's own, NVIDIA's of any series), and those that are only for Vulkan.
pub fn drivers_in(names: &[String], bits: &str) -> (Vec<String>, Vec<String>) {
    let of = |is: &dyn Fn(&str) -> bool| names.iter().filter(|p| p.strip_prefix(bits).is_some_and(is)).cloned().collect();
    let mesa = |n: &str| n == "mesa" || (n.starts_with("mesa-") && n.ends_with("-git"));
    let nvidia = |n: &str| n.starts_with("nvidia-") && n.ends_with("-utils");
    let vulkan = |n: &str| ["radeon", "intel", "nouveau", "swrast", "virtio"].iter().any(|v| n.strip_prefix("vulkan-") == Some(*v));
    (of(&|n| mesa(n) || nvidia(n)), of(&vulkan))
}

/// What to install and what to remove: install first, then remove, so a program that needs a driver always has one.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub install: Vec<String>,
    pub remove: Vec<String>,
}

/// Every package a plan may name: each vendor's (with the 32-bit ones) and GPU switching's.
pub fn every(kernels: &[String]) -> BTreeSet<String> {
    let mut every: BTreeSet<String> = BTreeSet::new();
    for v in [NVIDIA, AMD, INTEL] {
        every.extend(vendor(v, kernels, true));
    }
    every.insert("nvidia-prime".into());
    every
}

/// The plan for these chips; `installed` says whether a package is installed (asked only about packages in `every`).
pub fn plan(c: Chips, kernels: &[String], bits32: bool, installed: &dyn Fn(&str) -> bool) -> Plan {
    let mut wanted: BTreeSet<String> = BTreeSet::new();
    for (on, v) in [(c.nvidia, NVIDIA), (c.amd, AMD), (c.intel, INTEL)] {
        if on {
            wanted.extend(vendor(v, kernels, bits32));
        }
    }
    if c.nvidia && c.two() {
        wanted.insert("nvidia-prime".into());
    }
    let every = every(kernels);
    Plan {
        install: wanted.iter().filter(|p| !installed(p)).cloned().collect(),
        remove: every.difference(&wanted).filter(|p| installed(p)).cloned().collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sys(devs: &[(&str, &str, &str)]) -> crate::testutil::TempDir {
        let d = crate::testutil::TempDir::new();
        for (i, (class, vendor, device)) in devs.iter().enumerate() {
            let p = d.p(&format!("bus/pci/devices/0000:0{i}:00.0"));
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(format!("{p}/class"), format!("{class}\n")).unwrap();
            std::fs::write(format!("{p}/vendor"), format!("{vendor}\n")).unwrap();
            std::fs::write(format!("{p}/device"), format!("{device}\n")).unwrap();
        }
        d
    }

    /// The device `i` of a made-up tree bound to `driver`, as the kernel links it.
    fn bind(d: &crate::testutil::TempDir, i: usize, driver: &str) {
        std::os::unix::fs::symlink(format!("../../../bus/pci/drivers/{driver}"), d.p(&format!("bus/pci/devices/0000:0{i}:00.0/driver")))
            .unwrap();
    }

    fn chips_of(devs: &[(&str, &str, &str)]) -> Chips {
        let d = sys(devs);
        chips(&controllers(&d.0.to_string_lossy()))
    }

    const K: [&str; 2] = ["linux-cachyos", "linux-cachyos-lts"];

    fn kernels() -> Vec<String> {
        K.map(String::from).to_vec()
    }

    #[test]
    fn chips_from_the_display_controllers_only() {
        let nv = ("0x030000", "0x10de", "0x1e07");
        let intel = ("0x030000", "0x8086", "0xa7a0");
        let amd = ("0x030000", "0x1002", "0x744c");
        let arc = ("0x030000", "0x8086", "0x56a0");
        let nic = ("0x020000", "0x8086", "0x15f3");
        assert_eq!(chips_of(&[nv]), Chips { nvidia: true, ..Chips::default() });
        assert_eq!(chips_of(&[amd]), Chips { amd: true, ..Chips::default() });
        assert_eq!(chips_of(&[intel, nic]), Chips { intel: true, ..Chips::default() }, "a network card is no graphics chip");
        assert_eq!(chips_of(&[arc]), Chips { intel: true, ..Chips::default() }, "Intel Arc is Intel's");
        assert!(chips_of(&[intel, nv]).two());
        assert_eq!(chips_of(&[nic]), Chips::default(), "no graphics chip");
        let d = sys(&[nv, intel]);
        assert_eq!(controllers(&d.0.to_string_lossy()), ["0x10de:0x1e07", "0x8086:0xa7a0"]);
    }

    #[test]
    fn drivers_of_one_vendors_display_controllers() {
        let d = sys(&[
            ("0x030000", "0x8086", "0xa7a0"),
            ("0x030200", "0x10de", "0x28e0"),
            ("0x020000", "0x8086", "0x15f3"),
            ("0x038000", "0x1002", "0x15bf"),
            ("0x030000", "0x1002", "0x747e"),
        ]);
        bind(&d, 0, "i915");
        bind(&d, 1, "nvidia");
        bind(&d, 2, "e1000e");
        bind(&d, 4, "amdgpu");
        let s = d.0.to_string_lossy();
        assert_eq!(drivers(&s, INTEL), ["i915"], "the network card is not a display controller");
        assert_eq!(drivers(&s, NVIDIA), ["nvidia"]);
        assert_eq!(drivers(&s, AMD), ["", "amdgpu"], "one without a driver");
        assert!(drivers(&s, "0x1af4").is_empty());
        let c = chips(&controllers(&s));
        assert!(c.has(INTEL) && c.has(NVIDIA) && c.has(AMD) && !c.has("0x1af4"));
    }

    #[test]
    fn a_plan_asks_only_about_every_packages() {
        let every = every(&kernels());
        for c in [Chips { nvidia: true, intel: true, ..Chips::default() }, Chips { amd: true, ..Chips::default() }, Chips::default()] {
            for bits32 in [false, true] {
                plan(c, &kernels(), bits32, &|p| {
                    assert!(every.contains(p), "{p} is not in every()");
                    true
                });
            }
        }
    }

    #[test]
    fn nvidia_only_keeps_its_driver_for_each_kernel_and_removes_the_others() {
        let c = Chips { nvidia: true, ..Chips::default() };
        let all = |_: &str| true;
        let p = plan(c, &kernels(), true, &all);
        assert!(p.install.is_empty());
        assert_eq!(
            p.remove,
            ["intel-media-driver", "lib32-vulkan-intel", "lib32-vulkan-radeon", "nvidia-prime", "vulkan-intel", "vulkan-radeon"]
        );
    }

    #[test]
    fn intel_only_wants_no_nvidia_package() {
        let c = Chips { intel: true, ..Chips::default() };
        let have = ["nvidia-utils", "lib32-nvidia-utils", "linux-cachyos-nvidia-open", "vulkan-intel", "steam"];
        let p = plan(c, &kernels(), true, &|x| have.contains(&x));
        assert_eq!(p.install, ["intel-media-driver", "lib32-vulkan-intel"]);
        assert_eq!(p.remove, ["lib32-nvidia-utils", "linux-cachyos-nvidia-open", "nvidia-utils"]);
        assert_eq!(vulkan32(c, &|_| None), ["lib32-vulkan-intel"]);
    }

    #[test]
    fn amd_only_and_a_swap_from_nvidia() {
        let c = Chips { amd: true, ..Chips::default() };
        // the card swapped: NVIDIA's packages are still there, AMD's 32-bit driver not yet
        let have = [
            "nvidia-utils",
            "nvidia-settings",
            "lib32-nvidia-utils",
            "linux-cachyos-nvidia-open",
            "linux-cachyos-lts-nvidia-open",
            "vulkan-radeon",
        ];
        let p = plan(c, &kernels(), true, &|x| have.contains(&x));
        assert_eq!(p.install, ["lib32-vulkan-radeon"]);
        assert_eq!(
            p.remove,
            ["lib32-nvidia-utils", "linux-cachyos-lts-nvidia-open", "linux-cachyos-nvidia-open", "nvidia-settings", "nvidia-utils"]
        );
    }

    #[test]
    fn intel_beside_nvidia_keeps_both_and_gpu_switching() {
        let c = Chips { nvidia: true, intel: true, ..Chips::default() };
        let p = plan(c, &kernels(), false, &|_| false);
        assert_eq!(
            p.install,
            [
                "intel-media-driver",
                "linux-cachyos-lts-nvidia-open",
                "linux-cachyos-nvidia-open",
                "nvidia-prime",
                "nvidia-settings",
                "nvidia-utils",
                "vulkan-intel"
            ]
        );
        assert!(p.remove.is_empty());
        assert_eq!(vulkan32(c, &|_| None), ["lib32-nvidia-utils", "lib32-vulkan-intel"]);
    }

    #[test]
    fn steam_gets_the_32_bit_part_of_the_driver_that_is_there() {
        let nvidia = Chips { nvidia: true, ..Chips::default() };
        let both = Chips { nvidia: true, intel: true, ..Chips::default() };
        let amd = Chips { amd: true, ..Chips::default() };
        let as_named = |p: &str| Some(p.to_string());
        let git = |p: &str| p.starts_with("vulkan-").then(|| "mesa-git".to_string());
        let old = |p: &str| (p == "nvidia-utils").then(|| "nvidia-580xx-utils".to_string());
        assert_eq!(for_steam(amd, &as_named), ["vulkan-radeon", "lib32-vulkan-radeon"]);
        assert_eq!(for_steam(amd, &git), ["vulkan-radeon", "lib32-mesa-git"]);
        assert_eq!(for_steam(both, &as_named), ["nvidia-utils", "lib32-nvidia-utils", "vulkan-intel", "lib32-vulkan-intel"]);
        assert_eq!(for_steam(Chips { amd: true, intel: true, nvidia: false }, &git), ["vulkan-radeon", "lib32-mesa-git", "vulkan-intel"]);
        assert_eq!(vulkan32(Chips { amd: true, intel: true, nvidia: false }, &git), ["lib32-mesa-git"]);
        assert_eq!(for_steam(nvidia, &old), ["nvidia-utils", "lib32-nvidia-580xx-utils"]);
        assert_eq!(for_steam(nvidia, &|_| None), ["vulkan-nouveau", "lib32-vulkan-nouveau"], "nouveau is not taken away");
        assert_eq!(for_steam(Chips::default(), &|_| None), ["vulkan-swrast", "lib32-vulkan-swrast"]);
    }

    #[test]
    fn without_steam_no_32_bit_driver_is_wanted_and_any_is_removed() {
        let c = Chips { intel: true, ..Chips::default() };
        let have = ["vulkan-intel", "intel-media-driver", "lib32-vulkan-intel"];
        let p = plan(c, &kernels(), false, &|x| have.contains(&x));
        assert!(p.install.is_empty());
        assert_eq!(p.remove, ["lib32-vulkan-intel"]);
    }

    #[test]
    fn no_graphics_chip_keeps_mesa_alone() {
        let have = ["vulkan-intel", "vulkan-radeon", "nvidia-utils", "mesa"];
        let p = plan(Chips::default(), &kernels(), false, &|x| have.contains(&x));
        assert!(p.install.is_empty());
        assert_eq!(p.remove, ["nvidia-utils", "vulkan-intel", "vulkan-radeon"], "never mesa");
    }

    #[test]
    fn the_drivers_among_what_is_installed() {
        let names = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let gl = ["lib32-mesa", "lib32-mesa-git", "lib32-nvidia-utils", "lib32-nvidia-580xx-utils"];
        let vulkan = ["lib32-vulkan-radeon", "lib32-vulkan-intel", "lib32-vulkan-nouveau", "lib32-vulkan-swrast", "lib32-vulkan-virtio"];
        let others = ["mesa", "vulkan-radeon", "nvidia-utils", "lib32-mesa-utils", "lib32-vulkan-icd-loader", "lib32-opencl-nvidia"];
        let more = ["lib32-vulkan-validation-layers", "lib32-vulkan-mesa-implicit-layers", "lib32-nvidia-cg-toolkit", "steam"];
        let all = names(&[&gl[..], &others, &vulkan, &more].concat());
        assert_eq!(drivers_in(&all, "lib32-"), (names(&gl), names(&vulkan)));
        assert_eq!(drivers_in(&all, ""), (names(&["mesa", "nvidia-utils"]), names(&["vulkan-radeon"])));
    }

    #[test]
    fn kernels_by_their_package_base() {
        let d = crate::testutil::TempDir::new();
        for (v, b) in [("7.3.5-2-cachyos", "linux-cachyos"), ("6.18.9-1-cachyos-lts", "linux-cachyos-lts"), ("odd", "bad name!")] {
            std::fs::create_dir_all(d.p(v)).unwrap();
            std::fs::write(d.p(&format!("{v}/pkgbase")), format!("{b}\n")).unwrap();
        }
        assert_eq!(super::kernels(&d.0.to_string_lossy()), K);
    }
}
