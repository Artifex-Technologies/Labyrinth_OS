//! labyrinth-gaming check|setup: are Steam and Proton installed and working (check: PASS/WARN/FAIL per item, exit code 1 on
//! any FAIL), and install what is missing, Steam Play for all titles, then check (setup). The bash script of the same name with
//! the same output, calls and exit codes.
//!
//! pacman, sudo, nvidia-smi, vulkaninfo and steam_playall are still those programs. Read here: the package list's answer, /etc/
//! pacman.conf, /sys and /proc, the open-file limit (getrlimit, the script's `ulimit -Hn`), the Proton folders (ls | xargs
//! basename), Steam's config.vdf (the script ran Python for it), whether Steam runs (/proc/PID/comm, the script's pgrep -x).
//!
//! Fixed in both (script and port): `setup` looked for Proton-CachyOS with one `ls` over both places, which fails when either
//! has none, so the system-wide Proton-CachyOS (the proton-cachyos package) was never chosen; each place is looked at on its own
//! now (check had been fixed so already).
//!
//! Not 1:1: a Proton folder name with two spaces in a row or a quote is shown as it is (xargs split names at blanks and
//! stopped at quotes); nvidia-smi -L runs once for the check and its line (twice in the script); a limit that is not a number
//! is said without bash's line number. The "GPU / Vulkan" part is no longer the script's NVIDIA-only one (LAB-110): it checks
//! every graphics chip found (gpu::chips) with its own kernel driver and Vulkan device, so AMD and Intel computers and
//! laptops with two chips pass when their graphics work, and a computer with no graphics chip fails.

use crate::gpu;
use crate::sh::{self, Io};

// the vendor's 32-bit Vulkan driver is added for this computer's chips (gpu::vulkan32): NVIDIA's only where NVIDIA is
const REQUIRED: [&str; 5] = ["steam", "lib32-vulkan-icd-loader", "vulkan-icd-loader", "gamemode", "mangohud"];
// ProtonUp-Qt and Protontricks are Agora apps since 2026-11-26 (off the ISO), not part of the set-up
const OPTIONAL: [&str; 2] = ["proton-cachyos", "umu-launcher"];
const HELPER: &str = "/usr/bin/steam_playall";
const SYSTEM_TOOLS: &str = "/usr/share/steam/compatibilitytools.d";

fn pkg(p: &str) -> bool {
    sh::quiet(&["pacman", "-Q", p])
}

/// What Steam's games need here: the fixed set and this computer's 32-bit Vulkan drivers.
fn required() -> Vec<String> {
    let chips = gpu::chips(&gpu::controllers("/sys"));
    REQUIRED.iter().map(|s| s.to_string()).chain(gpu::vulkan32(chips)).collect()
}

/// A graphics vendor as the check names it: its PCI id, the kernel drivers that run its chips (NVIDIA's is asked through
/// nvidia-smi instead), the words its Vulkan devices' names have, and the package with its Vulkan driver.
struct Vendor {
    id: &'static str,
    name: &'static str,
    drivers: &'static [&'static str],
    words: &'static [&'static str],
    vulkan: &'static str,
}

const VENDORS: [Vendor; 3] = [
    Vendor { id: gpu::NVIDIA, name: "NVIDIA", drivers: &[], words: &["nvidia"], vulkan: "nvidia-utils" },
    // Mesa's RADV names its devices "AMD Radeon ... (RADV ...)"
    Vendor { id: gpu::AMD, name: "AMD", drivers: &["amdgpu"], words: &["amd", "radv"], vulkan: "vulkan-radeon" },
    // i915, or xe (the kernel's default from Lunar Lake and Battlemage on)
    Vendor { id: gpu::INTEL, name: "Intel", drivers: &["i915", "xe"], words: &["intel"], vulkan: "vulkan-intel" },
];

/// One GPU in `vulkaninfo --summary`'s list: its vendorID (lower case) and deviceName.
#[derive(Debug, Default)]
struct VkDevice {
    vendor: String,
    name: String,
}

impl VkDevice {
    fn is(&self, v: &Vendor) -> bool {
        let name = self.name.to_lowercase();
        self.vendor == v.id || v.words.iter().any(|w| name.contains(w))
    }
}

/// The devices `vulkaninfo --summary` lists: a "GPU0:" line starts each, and its "vendorID = ..." and "deviceName = ..."
/// lines say what it is (a name or vendor seen twice also starts a new one, for output without the GPU lines).
fn vulkan_devices(summary: &str) -> Vec<VkDevice> {
    let mut out: Vec<VkDevice> = vec![];
    for line in summary.lines() {
        let t = line.trim();
        if t.strip_prefix("GPU").and_then(|r| r.strip_suffix(':')).is_some_and(|n| !n.is_empty() && sh::digits(n)) {
            out.push(VkDevice::default());
            continue;
        }
        let Some((k, v)) = t.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        let vendor = k.eq_ignore_ascii_case("vendorID");
        if !vendor && !k.eq_ignore_ascii_case("deviceName") {
            continue;
        }
        if out.last().is_none_or(|d| if vendor { !d.vendor.is_empty() } else { !d.name.is_empty() }) {
            out.push(VkDevice::default());
        }
        let d = out.last_mut().expect("pushed above");
        if vendor {
            d.vendor = v.to_lowercase();
        } else {
            d.name = v.to_string();
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    Pass,
    Warn,
    Fail,
}

/// The "GPU / Vulkan" part of the check for the graphics chips under `sys` (/sys, or a made-up tree in tests): for each
/// vendor's chips their kernel driver and their Vulkan device, and for NVIDIA's nvidia_drm.modeset. `nvidia_smi` is
/// `nvidia-smi -L`'s exit code and output (None: not installed), asked only with an NVIDIA chip; `vulkan` is
/// `vulkaninfo --summary`'s output (None: not installed), asked only when there is a chip to look for.
fn gpu_lines(sys: &str, nvidia_smi: &dyn Fn() -> Option<(i32, Vec<u8>)>, vulkan: &dyn Fn() -> Option<Vec<u8>>) -> Vec<(Level, String)> {
    let controllers = gpu::controllers(sys);
    let chips = gpu::chips(&controllers);
    let present: Vec<&Vendor> = VENDORS.iter().filter(|v| chips.has(v.id)).collect();
    if present.is_empty() {
        let found = if controllers.is_empty() {
            "no display controller on the PCI bus".to_string()
        } else {
            format!("only display controllers of other makers: {}", controllers.join(" "))
        };
        return vec![(Level::Fail, format!("no NVIDIA, AMD or Intel graphics chip found ({found}); games need one"))];
    }
    let mut out = vec![];
    let devices = vulkan().map(|o| vulkan_devices(&String::from_utf8_lossy(&o)));
    let mut warned = false;
    for v in present {
        if v.id == gpu::NVIDIA {
            match nvidia_smi() {
                Some((0, o)) => {
                    out.push((Level::Pass, format!("NVIDIA driver loaded: {}", sh::subst(o.split(|&b| b == b'\n').next().unwrap_or(&[])))))
                }
                Some(_) => out.push((Level::Fail, "nvidia-smi cannot talk to the driver".into())),
                None => out.push((Level::Fail, "nvidia-smi not found (package nvidia-utils): no NVIDIA driver".into())),
            }
        } else {
            let bound = gpu::drivers(sys, v.id);
            let wants = v.drivers.join(" or ");
            match bound.iter().find(|d| v.drivers.contains(&d.as_str())) {
                Some(d) => out.push((Level::Pass, format!("{} driver loaded: {d}", v.name))),
                None => {
                    let other: Vec<&str> = bound.iter().map(String::as_str).filter(|d| !d.is_empty()).collect();
                    let m = if other.is_empty() {
                        format!("the {} GPU has no driver loaded (it needs {wants})", v.name)
                    } else {
                        format!("the {} GPU runs on {}, not {wants} (no Vulkan for games)", v.name, other.join(" "))
                    };
                    out.push((Level::Fail, m));
                }
            }
        }
        match &devices {
            Some(devs) => match devs.iter().find(|d| d.is(v)) {
                Some(d) => out.push((Level::Pass, format!("Vulkan sees the {} GPU: {}", v.name, d.name))),
                None => out.push((Level::Fail, format!("Vulkan does not list an {} device (package {})", v.name, v.vulkan))),
            },
            None if !warned => {
                out.push((Level::Warn, "vulkaninfo not installed (package vulkan-tools); cannot check Vulkan".into()));
                warned = true;
            }
            None => {}
        }
        if v.id == gpu::NVIDIA {
            let modeset = format!("{sys}/module/nvidia_drm/parameters/modeset");
            if sh::is_file(&modeset) {
                if sh::cat(&modeset).as_deref() == Some("Y") {
                    out.push((Level::Pass, "nvidia_drm.modeset=1".into()));
                } else {
                    out.push((Level::Warn, "nvidia_drm.modeset is off (Wayland needs it)".into()));
                }
            }
        }
    }
    out
}

fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

/// Steam's data folder: the first of ~/.local/share/Steam and ~/.steam/steam that has steamapps.
fn steam_root() -> Option<String> {
    let h = home();
    [format!("{h}/.local/share/Steam"), format!("{h}/.steam/steam")].into_iter().find(|d| sh::is_dir(&format!("{d}/steamapps")))
}

/// Is a process named exactly `name` running (pgrep -x: the kernel's name of the process)?
pub fn running(name: &str) -> bool {
    sh::processes().iter().any(|pid| {
        std::fs::read(format!("/proc/{pid}/comm")).map(|c| c.strip_suffix(b"\n").unwrap_or(&c) == name.as_bytes()).unwrap_or(false)
    })
}

/// Python's re.search(r'"CompatToolMapping"\s*\{', t) and then r'^\s*"0"\s*$' (multi-line) in what follows: Steam Play is on
/// for all titles. `t` as Python read it (universal newlines).
pub fn play_all_on(t: &str) -> bool {
    let ws = crate::pycompat::isspace;
    let mut from = 0;
    let rest = loop {
        let Some(i) = t[from..].find("\"CompatToolMapping\"") else { return false };
        let after = from + i + "\"CompatToolMapping\"".len();
        let j = after + t[after..].len() - t[after..].trim_start_matches(ws).len();
        if t[j..].starts_with('{') {
            break &t[j + 1..];
        }
        from = after;
    };
    let mut start = 0;
    while let Some(i) = rest[start..].find("\"0\"") {
        let q = start + i;
        let before = &rest[..q];
        let run = &before[before.trim_end_matches(ws).len()..];
        let line_start = run.len() == before.len() || run.contains('\n');
        let after = &rest[q + 3..];
        let trail = &after[..after.len() - after.trim_start_matches(ws).len()];
        let line_end = trail.len() == after.len() || trail.contains('\n');
        if line_start && line_end {
            return true;
        }
        start = q + 1;
    }
    false
}

/// The names in these folders matching a test, each folder on its own, in ls's order (the script's ls -d ... | xargs basename).
fn names_in(dirs: &[&str], test: impl Fn(&str) -> bool) -> Vec<String> {
    let mut out = vec![];
    for d in dirs {
        out.extend(sh::glob(d, &test).iter().map(|p| sh::base(p).to_string()));
    }
    out
}

struct Check {
    fails: usize,
}

impl Check {
    fn pass(&self, m: &str) {
        println!("  [PASS] {m}");
    }
    fn warn(&self, m: &str) {
        println!("  [WARN] {m}");
    }
    fn fail(&mut self, m: &str) {
        println!("  [FAIL] {m}");
        self.fails += 1;
    }
}

fn check() -> i32 {
    let mut c = Check { fails: 0 };
    println!("Packages");
    for p in &required() {
        if pkg(p) {
            c.pass(&format!("{p} installed"));
        } else {
            c.fail(&format!("{p} missing"));
        }
    }
    for p in OPTIONAL {
        if pkg(p) {
            c.pass(&format!("{p} installed"));
        } else {
            c.warn(&format!("{p} not installed (optional)"));
        }
    }

    println!("32-bit support (Proton needs it)");
    if sh::grep("/etc/pacman.conf", |l| l.starts_with(b"[multilib]")) {
        c.pass("multilib repo enabled");
    } else {
        c.fail("multilib repo not enabled in /etc/pacman.conf");
    }

    println!("GPU / Vulkan");
    let smi = || sh::have("nvidia-smi").then(|| sh::capture(&["nvidia-smi", "-L"], Io::Null));
    let vk = || sh::have("vulkaninfo").then(|| sh::capture(&["vulkaninfo", "--summary"], Io::Null).1);
    for (level, m) in gpu_lines("/sys", &smi, &vk) {
        match level {
            Level::Pass => c.pass(&m),
            Level::Warn => c.warn(&m),
            Level::Fail => c.fail(&m),
        }
    }

    println!("Kernel limits some games need");
    let mm = sh::cat("/proc/sys/vm/max_map_count").unwrap_or_else(|| "0".into());
    match test_ge(&mm, 1048576) {
        Some(true) => c.pass(&format!("vm.max_map_count={mm}")),
        _ => c.warn(&format!("vm.max_map_count={mm} (some games crash below 1048576)")),
    }
    let mut rl = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    let nf = if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut rl) } != 0 {
        "0".to_string()
    } else if rl.rlim_max == libc::RLIM_INFINITY {
        "unlimited".to_string()
    } else {
        rl.rlim_max.to_string()
    };
    if nf == "unlimited" || test_ge(&nf, 524288) == Some(true) {
        c.pass(&format!("open-file hard limit {nf} (esync ok)"));
    } else {
        c.warn(&format!("open-file hard limit {nf} (esync wants 524288)"));
    }

    println!("Steam and Proton");
    match steam_root() {
        None => c.warn("Steam has not been run yet (no steamapps folder). Start Steam once, sign in, then re-run."),
        Some(root) => {
            c.pass(&format!("Steam data at {root}"));
            let proton = names_in(&[&format!("{root}/steamapps/common")], |n| n.starts_with("Proton"));
            if proton.is_empty() {
                c.warn("no Valve Proton downloaded yet (Steam fetches it the first time a game needs it)");
            } else {
                c.pass(&format!("Valve Proton present: {}", spaced(&proton)));
            }
            let extra = names_in(&[&format!("{root}/compatibilitytools.d"), SYSTEM_TOOLS], |_| true);
            if extra.is_empty() {
                c.warn("no extra tools (Proton-CachyOS/GE); optional");
            } else {
                c.pass(&format!("extra compatibility tools installed: {}", spaced(&extra)));
            }
            let cfg = format!("{root}/config/config.vdf");
            let on = sh::is_file(&cfg)
                && std::fs::read(&cfg)
                    .ok()
                    .and_then(|b| String::from_utf8(b).ok())
                    .map(|t| play_all_on(&crate::py::universal(&t)))
                    .unwrap_or(false);
            if on {
                c.pass("Steam Play enabled for all titles");
            } else {
                c.warn("Steam Play for all titles not enabled yet (run: labyrinth-gaming setup)");
            }
        }
    }
    if running("steam") {
        println!("  (Steam is running)");
    }
    println!();
    if c.fails == 0 {
        println!("Result: OK");
        0
    } else {
        println!("Result: {} FAIL", c.fails);
        1
    }
}

/// `[ "$x" -ge N ]`: None when x is not an integer (test says so on standard error).
fn test_ge(x: &str, n: i64) -> Option<bool> {
    let t = x.trim_matches([' ', '\t', '\n']);
    let digits = t.strip_prefix(['-', '+']).unwrap_or(t);
    match (sh::digits(digits), t.parse::<i64>()) {
        (true, Ok(v)) => Some(v >= n),
        _ => {
            eprintln!("labyrinth-gaming: [: {x}: integer expression expected");
            None
        }
    }
}

/// The names joined by spaces, with the trailing one the script's `tr '\n' ' '` left.
fn spaced(names: &[String]) -> String {
    names.iter().map(|n| format!("{n} ")).collect()
}

fn setup() -> i32 {
    let wanted = required();
    let missing: Vec<&str> = wanted.iter().map(String::as_str).chain(OPTIONAL.iter().copied()).filter(|p| !pkg(p)).collect();
    if !missing.is_empty() {
        println!("Installing: {}", missing.join(" "));
        let mut argv = vec!["sudo", "pacman", "-S", "--needed"];
        argv.extend(&missing);
        if sh::status(&argv) != 0 {
            println!("pacman failed for some packages; see output above");
        }
    }
    match steam_root() {
        None => println!("Steam has not been run yet: start it once and sign in, then run this again to enable Steam Play."),
        Some(_) if running("steam") => {
            println!("Steam is running: close it fully, then run setup again so its config can be edited safely.")
        }
        Some(root) => {
            let cfg = format!("{root}/config/config.vdf");
            if sh::is_file(&cfg) && sh::executable(HELPER) {
                // Proton-CachyOS when there is one (yours first, then the system's), else Valve's Proton Experimental
                let user = format!("{root}/compatibilitytools.d");
                let mut found = sh::glob(&user, |n| n.starts_with("proton-cachyos"));
                found.extend(sh::glob(SYSTEM_TOOLS, |n| n.starts_with("proton-cachyos")));
                let tool = found.first().map(|p| sh::base(p).to_string()).unwrap_or_else(|| "proton_experimental".into());
                sh::status(&[HELPER, &cfg, &tool]);
            }
        }
    }
    println!();
    check()
}

pub fn main(args: &[String]) -> i32 {
    sh::set_prog("labyrinth-gaming");
    match args.get(1).map(|s| s.as_str()).filter(|s| !s.is_empty()).unwrap_or("check") {
        "check" => check(),
        "setup" => setup(),
        _ => {
            println!("usage: labyrinth-gaming check|setup");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    // `vulkaninfo --summary` as it prints a computer's devices (the instance's extensions and layers come first); Mesa's
    // software renderer is listed on every computer
    const HEAD: &str = "==========\nVULKANINFO\n==========\n\nVulkan Instance Version: 1.4.321\n\n\nInstance Extensions: count = 24\n\
        -------------------------------\nVK_KHR_surface                         : extension revision 25\n\nDevices:\n========\n";
    const LLVMPIPE: &str = "\tapiVersion         = 1.4.318\n\tvendorID           = 0x10005\n\tdeviceID           = 0x0000\n\
        \tdeviceType         = PHYSICAL_DEVICE_TYPE_CPU\n\tdeviceName         = llvmpipe (LLVM 20.1.8, 256 bits)\n\
        \tdriverID           = DRIVER_ID_MESA_LLVMPIPE\n\tdriverName         = llvmpipe\n";
    const NV_VK: &str = "\tapiVersion         = 1.4.312\n\tvendorID           = 0x10de\n\tdeviceID           = 0x2786\n\
        \tdeviceType         = PHYSICAL_DEVICE_TYPE_DISCRETE_GPU\n\tdeviceName         = NVIDIA GeForce RTX 4070\n\
        \tdriverID           = DRIVER_ID_NVIDIA_PROPRIETARY\n\tdriverName         = NVIDIA\n";
    const NV_LAPTOP_VK: &str = "\tapiVersion         = 1.4.312\n\tvendorID           = 0x10de\n\tdeviceID           = 0x28e0\n\
        \tdeviceType         = PHYSICAL_DEVICE_TYPE_DISCRETE_GPU\n\tdeviceName         = NVIDIA GeForce RTX 4060 Laptop GPU\n\
        \tdriverID           = DRIVER_ID_NVIDIA_PROPRIETARY\n\tdriverName         = NVIDIA\n";
    const AMD_VK: &str = "\tapiVersion         = 1.4.318\n\tvendorID           = 0x1002\n\tdeviceID           = 0x747e\n\
        \tdeviceType         = PHYSICAL_DEVICE_TYPE_DISCRETE_GPU\n\tdeviceName         = AMD Radeon RX 7800 XT (RADV NAVI32)\n\
        \tdriverID           = DRIVER_ID_MESA_RADV\n\tdriverName         = radv\n";
    const ARC_VK: &str = "\tapiVersion         = 1.4.318\n\tvendorID           = 0x8086\n\tdeviceID           = 0x56a0\n\
        \tdeviceType         = PHYSICAL_DEVICE_TYPE_DISCRETE_GPU\n\tdeviceName         = Intel(R) Arc(tm) A770 Graphics (DG2)\n\
        \tdriverID           = DRIVER_ID_INTEL_OPEN_SOURCE_MESA\n\tdriverName         = Intel open-source Mesa driver\n";
    const IRIS_VK: &str = "\tapiVersion         = 1.4.318\n\tvendorID           = 0x8086\n\tdeviceID           = 0xa7a0\n\
        \tdeviceType         = PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU\n\tdeviceName         = Intel(R) Iris(R) Xe Graphics (RPL-P)\n\
        \tdriverID           = DRIVER_ID_INTEL_OPEN_SOURCE_MESA\n\tdriverName         = Intel open-source Mesa driver\n";

    /// The summary for these devices, GPU0 first.
    fn summary(devs: &[&str]) -> Vec<u8> {
        let mut s = HEAD.to_string();
        for (i, d) in devs.iter().enumerate() {
            s += &format!("GPU{i}:\n{d}");
        }
        s.into_bytes()
    }

    /// A made-up /sys: each display controller (vendor, device, kernel driver or "" for none) and, when given,
    /// nvidia_drm's modeset parameter.
    fn sys(devs: &[(&str, &str, &str)], modeset: Option<&str>) -> TempDir {
        let d = TempDir::new();
        for (i, (vendor, device, driver)) in devs.iter().enumerate() {
            let p = d.p(&format!("bus/pci/devices/0000:0{i}:00.0"));
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(format!("{p}/class"), "0x030000\n").unwrap();
            std::fs::write(format!("{p}/vendor"), format!("{vendor}\n")).unwrap();
            std::fs::write(format!("{p}/device"), format!("{device}\n")).unwrap();
            if !driver.is_empty() {
                std::os::unix::fs::symlink(format!("../../../bus/pci/drivers/{driver}"), format!("{p}/driver")).unwrap();
            }
        }
        if let Some(m) = modeset {
            std::fs::create_dir_all(d.p("module/nvidia_drm/parameters")).unwrap();
            std::fs::write(d.p("module/nvidia_drm/parameters/modeset"), format!("{m}\n")).unwrap();
        }
        d
    }

    const NV: (&str, &str, &str) = ("0x10de", "0x2786", "nvidia");
    const SMI: &str = "GPU 0: NVIDIA GeForce RTX 4070 (UUID: GPU-00000000-0000-0000-0000-000000000000)\n";

    fn smi_ok() -> Option<(i32, Vec<u8>)> {
        Some((0, SMI.as_bytes().to_vec()))
    }

    fn no_nvidia_smi() -> Option<(i32, Vec<u8>)> {
        panic!("nvidia-smi asked without an NVIDIA chip")
    }

    fn lines(d: &TempDir, smi: &dyn Fn() -> Option<(i32, Vec<u8>)>, vk: Option<Vec<u8>>) -> Vec<(Level, String)> {
        gpu_lines(&d.0.to_string_lossy(), smi, &|| vk.clone())
    }

    fn pass(m: &str) -> (Level, String) {
        (Level::Pass, m.to_string())
    }

    fn fail(m: &str) -> (Level, String) {
        (Level::Fail, m.to_string())
    }

    #[test]
    fn nvidia_only() {
        let d = sys(&[NV], Some("Y"));
        let vk = summary(&[NV_VK, LLVMPIPE]);
        assert_eq!(
            lines(&d, &smi_ok, Some(vk.clone())),
            [
                pass("NVIDIA driver loaded: GPU 0: NVIDIA GeForce RTX 4070 (UUID: GPU-00000000-0000-0000-0000-000000000000)"),
                pass("Vulkan sees the NVIDIA GPU: NVIDIA GeForce RTX 4070"),
                pass("nvidia_drm.modeset=1"),
            ]
        );
        // the driver not answering, Vulkan with Mesa's software renderer only, and modeset off
        let d = sys(&[NV], Some("N"));
        assert_eq!(
            lines(&d, &|| Some((9, b"NVIDIA-SMI has failed\n".to_vec())), Some(summary(&[LLVMPIPE]))),
            [
                fail("nvidia-smi cannot talk to the driver"),
                fail("Vulkan does not list an NVIDIA device (package nvidia-utils)"),
                (Level::Warn, "nvidia_drm.modeset is off (Wayland needs it)".into()),
            ]
        );
        assert_eq!(lines(&d, &|| None, Some(vk))[0], fail("nvidia-smi not found (package nvidia-utils): no NVIDIA driver"));
    }

    #[test]
    fn amd_only() {
        // nvidia_drm's parameter left from a card taken out is not looked at: there is no NVIDIA chip
        let d = sys(&[("0x1002", "0x747e", "amdgpu")], Some("N"));
        let vk = summary(&[AMD_VK, LLVMPIPE]);
        assert_eq!(
            lines(&d, &no_nvidia_smi, Some(vk.clone())),
            [pass("AMD driver loaded: amdgpu"), pass("Vulkan sees the AMD GPU: AMD Radeon RX 7800 XT (RADV NAVI32)")]
        );
        assert_eq!(
            lines(&d, &no_nvidia_smi, Some(summary(&[LLVMPIPE])))[1],
            fail("Vulkan does not list an AMD device (package vulkan-radeon)")
        );
        // an older card on the old radeon driver, and one with no driver
        let d = sys(&[("0x1002", "0x6798", "radeon")], None);
        assert_eq!(lines(&d, &no_nvidia_smi, Some(vk.clone()))[0], fail("the AMD GPU runs on radeon, not amdgpu (no Vulkan for games)"));
        let d = sys(&[("0x1002", "0x747e", "")], None);
        assert_eq!(lines(&d, &no_nvidia_smi, Some(vk))[0], fail("the AMD GPU has no driver loaded (it needs amdgpu)"));
    }

    #[test]
    fn intel_only() {
        let vk = summary(&[ARC_VK, LLVMPIPE]);
        for driver in ["i915", "xe"] {
            let d = sys(&[("0x8086", "0x56a0", driver)], None);
            assert_eq!(
                lines(&d, &no_nvidia_smi, Some(vk.clone())),
                [pass(&format!("Intel driver loaded: {driver}")), pass("Vulkan sees the Intel GPU: Intel(R) Arc(tm) A770 Graphics (DG2)")]
            );
        }
        let d = sys(&[("0x8086", "0x56a0", "")], None);
        assert_eq!(
            lines(&d, &no_nvidia_smi, Some(summary(&[LLVMPIPE]))),
            [
                fail("the Intel GPU has no driver loaded (it needs i915 or xe)"),
                fail("Vulkan does not list an Intel device (package vulkan-intel)")
            ]
        );
    }

    #[test]
    fn intel_beside_nvidia_checks_both() {
        let d = sys(&[("0x8086", "0xa7a0", "i915"), ("0x10de", "0x28e0", "nvidia")], Some("Y"));
        let smi = || Some((0, b"GPU 0: NVIDIA GeForce RTX 4060 Laptop GPU (UUID: GPU-00000000-0000-0000-0000-000000000000)\n".to_vec()));
        assert_eq!(
            lines(&d, &smi, Some(summary(&[NV_LAPTOP_VK, IRIS_VK, LLVMPIPE]))),
            [
                pass("NVIDIA driver loaded: GPU 0: NVIDIA GeForce RTX 4060 Laptop GPU (UUID: GPU-00000000-0000-0000-0000-000000000000)"),
                pass("Vulkan sees the NVIDIA GPU: NVIDIA GeForce RTX 4060 Laptop GPU"),
                pass("nvidia_drm.modeset=1"),
                pass("Intel driver loaded: i915"),
                pass("Vulkan sees the Intel GPU: Intel(R) Iris(R) Xe Graphics (RPL-P)"),
            ]
        );
        // only the Intel chip in Vulkan's list: the NVIDIA one fails, the Intel one passes
        let l = lines(&d, &smi, Some(summary(&[IRIS_VK, LLVMPIPE])));
        assert_eq!(l[1], fail("Vulkan does not list an NVIDIA device (package nvidia-utils)"));
        assert_eq!(l[4], pass("Vulkan sees the Intel GPU: Intel(R) Iris(R) Xe Graphics (RPL-P)"));
        // without vulkaninfo: one warning, and the drivers are still checked
        assert_eq!(lines(&d, &smi, None).iter().map(|(l, _)| *l).collect::<Vec<_>>(), [Level::Pass, Level::Warn, Level::Pass, Level::Pass]);
    }

    #[test]
    fn no_graphics_chip_fails_without_asking_the_programs() {
        let none = || -> Option<Vec<u8>> { panic!("vulkaninfo asked without a graphics chip") };
        let d = sys(&[], None);
        assert_eq!(
            gpu_lines(&d.0.to_string_lossy(), &no_nvidia_smi, &none),
            [fail("no NVIDIA, AMD or Intel graphics chip found (no display controller on the PCI bus); games need one")]
        );
        // a virtual machine's display
        let d = sys(&[("0x1af4", "0x1050", "virtio-pci")], None);
        assert_eq!(
            gpu_lines(&d.0.to_string_lossy(), &no_nvidia_smi, &none),
            [fail("no NVIDIA, AMD or Intel graphics chip found (only display controllers of other makers: 0x1af4:0x1050); games need one")]
        );
    }

    #[test]
    fn vulkan_devices_by_vendor_and_name() {
        let devs = vulkan_devices(&String::from_utf8_lossy(&summary(&[NV_LAPTOP_VK, IRIS_VK, LLVMPIPE])));
        assert_eq!(
            devs.iter().map(|d| (d.vendor.as_str(), d.name.as_str())).collect::<Vec<_>>(),
            [
                ("0x10de", "NVIDIA GeForce RTX 4060 Laptop GPU"),
                ("0x8086", "Intel(R) Iris(R) Xe Graphics (RPL-P)"),
                ("0x10005", "llvmpipe (LLVM 20.1.8, 256 bits)")
            ]
        );
        // without the GPU lines, and a device known by its name alone (AMD's own driver, AMDVLK)
        let devs = vulkan_devices("deviceName = AMD Radeon RX 7800 XT\ndeviceName = llvmpipe (LLVM 20.1.8, 256 bits)\n");
        assert_eq!(devs.len(), 2);
        assert!(devs[0].is(&VENDORS[1]) && !devs[1].is(&VENDORS[1]) && !devs[0].is(&VENDORS[0]));
        // Mesa's software renderer is no vendor's
        assert!(!VENDORS.iter().any(|v| devs[1].is(v)));
    }

    #[test]
    fn each_vendors_vulkan_package_is_one_the_gpu_module_installs() {
        let every = gpu::every(&[]);
        for v in &VENDORS {
            assert!(every.contains(v.vulkan), "{}", v.vulkan);
            assert!(gpu::Chips { nvidia: true, amd: true, intel: true }.has(v.id), "{}", v.id);
        }
    }

    #[test]
    fn steam_play() {
        assert!(play_all_on("\"CompatToolMapping\"\n{\n\t\"0\"\n\t{\n}\n}"));
        assert!(play_all_on("\"CompatToolMapping\"{\"0\"\n"));
        assert!(play_all_on("\"CompatToolMapping\" \n {\n\"0\""));
        assert!(!play_all_on("\"CompatToolMapping\"\n{\n\"620\"\n{\n\"name\" \"0\"\n}\n}"));
        assert!(!play_all_on("\"0\"\n\"CompatToolMapping\"\n{\n}"));
        assert!(!play_all_on("\"CompatToolMapping\" x {\n\"0\"\n"));
        assert!(play_all_on("\"CompatToolMapping\" x\n\"CompatToolMapping\"{\n  \"0\"  \n"));
        assert!(!play_all_on("\"CompatToolMapping\"{\n x\"0\"\n"));
        assert!(!play_all_on("\"CompatToolMapping\"{\n\"0\" x\n"));
    }
}
