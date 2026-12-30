//! labyrinth-apps: installs or removes Labyrinth's optional software (list, info, install ID... / --preset NAME, remove ID...,
//! --dry-run), from /usr/share/labyrinth/components.json: pacman packages, AUR packages through yay, and builds of the PKGBUILDs
//! in /usr/share/labyrinth/pkgbuilds. Removing never takes a package of the base system (/usr/share/labyrinth/packages.base,
//! LAB-91); `joined` lists the packages that joined that list and that this system still lacks (apps/joined.rs, LAB-188). Agora
//! (the app store) calls it, with AGORA_SUDO for its password box. A component's root steps beside its packages (setup commands,
//! groups, services) are one step, `labyrinth-apps setup ID...` (and `teardown ID...` before a removal), which Agora's sudo
//! stand-in runs through its root helper; and Agora, the device offers and the first login run the whole install under that
//! stand-in as a broker, so the yay it starts asks through the same program and an install asks for the password once.
//!
//! It replaced the Python script of the same name: the same commands, plan, output, environment (LABYRINTH_COMPONENTS,
//! LABYRINTH_PKGBUILDS, LABYRINTH_PACMAN_SYNC, AGORA_SUDO, LABYRINTH_SUDO) and exit codes, until setup and teardown were added
//! (2026-11-27; LABYRINTH_APPS names this program for the tests) and the base list held back from a removal (2026-12-04;
//! LABYRINTH_BASE_PACKAGES names another list). Its help text is src/doc/labyrinth-apps.txt.
//!
//! Not 1:1: each "==>" line is written as its step starts (the script's output was block-buffered when it was not a terminal, so
//! in Agora or a log the lines came after the steps' own output); for a components.json that is not JSON the parser's own words
//! after "cannot read FILE: " differ (Python's json and serde_json say it differently); component ids that are not text are refused
//! (exit code 1).

use crate::first_components;
use crate::gpu;
use crate::hardware;
use crate::py::{self, Crash, Map, Value, R};

pub const DOC: &str = include_str!("doc/labyrinth-apps.txt");

mod joined;

pub(crate) fn manifest() -> String {
    py::env_get("LABYRINTH_COMPONENTS", "/usr/share/labyrinth/components.json")
}

fn pkgbuilds() -> String {
    py::env_get("LABYRINTH_PKGBUILDS", "/usr/share/labyrinth/pkgbuilds")
}

/// The base system's list (profile/packages.base, which labyrinth-system-files puts on every system).
fn base_list() -> String {
    py::env_get("LABYRINTH_BASE_PACKAGES", "/usr/share/labyrinth/packages.base")
}

/// The base system's packages: one name a line, '#' starting a comment. None when the list cannot be read (a system whose
/// labyrinth-system-files is older than the list): then a removal holds back only what other components keep, as before.
pub fn base_packages(path: &str) -> Vec<String> {
    std::fs::read_to_string(path).map(|text| names_in(&text)).unwrap_or_default()
}

/// A list's names: one a line, '#' starting a comment.
fn names_in(text: &str) -> Vec<String> {
    text.lines().map(|l| l.split('#').next().unwrap_or("").trim()).filter(|l| !l.is_empty()).map(String::from).collect()
}

pub type Comp = Map<String, Value>;

/// The components in the file's order, and the presets.
pub struct Manifest {
    pub comps: Vec<(String, Comp)>,
    pub presets: Vec<(String, Vec<String>)>,
}

impl Manifest {
    pub fn get(&self, id: &str) -> Option<&Comp> {
        self.comps.iter().find(|(i, _)| i == id).map(|(_, c)| c)
    }
}

/// Why components.json could not be read: what the script printed after "cannot read FILE: " (exit code 2), or a Crash.
pub enum LoadError {
    Said(String),
    Crash(Crash),
}

/// The items a value gives when iterated (a list's items, a text's characters, an object's keys).
fn iter_of(v: Option<&Value>) -> R<Vec<Value>> {
    Ok(match v {
        None => vec![],
        Some(Value::Array(a)) => a.clone(),
        Some(Value::String(s)) => s.chars().map(|c| Value::String(c.to_string())).collect(),
        Some(Value::Object(m)) => m.keys().map(|k| Value::String(k.clone())).collect(),
        Some(other) => return Err(Crash(format!("TypeError: '{}' object is not iterable", py::pyjson::py_repr(other)))),
    })
}

fn texts(v: Option<&Value>) -> R<Vec<String>> {
    iter_of(v)?
        .into_iter()
        .map(|x| match x {
            Value::String(s) => Ok(s),
            other => Err(Crash(format!("TypeError: expected str instance, {} found", py::pyjson::py_repr(&other)))),
        })
        .collect()
}

pub fn load(path: &str) -> Result<Manifest, LoadError> {
    let data = match py::read_text(path) {
        Ok(t) => py::pyjson::loads(&t).map_err(LoadError::Said)?,
        Err(e) => return Err(LoadError::Said(e.message(path))),
    };
    let data = match data {
        Value::Object(m) => m,
        _ => return Err(LoadError::Crash(Crash("TypeError: components.json is not an object".into()))),
    };
    let list = match data.get("components") {
        Some(Value::Array(a)) => a.clone(),
        Some(_) => return Err(LoadError::Crash(Crash("TypeError: \"components\" is not a list".into()))),
        None => return Err(LoadError::Said("'components'".into())),
    };
    let mut comps: Vec<(String, Comp)> = vec![];
    for c in list {
        let c = match c {
            Value::Object(m) => m,
            _ => return Err(LoadError::Crash(Crash("TypeError: a component is not an object".into()))),
        };
        let id = match c.get("id") {
            Some(Value::String(s)) => s.clone(),
            Some(_) => return Err(LoadError::Crash(Crash("TypeError: a component's id is not text".into()))),
            None => return Err(LoadError::Said("'id'".into())),
        };
        match comps.iter_mut().find(|(i, _)| *i == id) {
            Some(e) => e.1 = c,
            None => comps.push((id, c)),
        }
    }
    let mut presets = vec![];
    match data.get("presets") {
        None => {}
        Some(Value::Object(p)) => {
            for (name, ids) in p {
                let ids = iter_of(Some(ids)).map_err(LoadError::Crash)?;
                let mut out = vec![];
                for i in ids {
                    match &i {
                        Value::String(s) if comps.iter().any(|(x, _)| x == s) => out.push(s.clone()),
                        _ => {
                            return Err(LoadError::Said(format!(
                                "preset {} names unknown component {}",
                                py::repr(name),
                                py::pyjson::py_repr(&i)
                            )))
                        }
                    }
                }
                presets.push((name.clone(), out));
            }
        }
        Some(_) => return Err(LoadError::Crash(Crash("AttributeError: \"presets\" is not an object".into()))),
    }
    Ok(Manifest { comps, presets })
}

/// The names pacman knows a component by (a component with its own build installs that name).
pub fn all_packages(c: &Comp) -> R<Vec<String>> {
    let mut out = texts(c.get("packages"))?;
    out.extend(texts(c.get("aur"))?);
    if let Some(pb) = c.get("pkgbuild").filter(|v| crate::appnet::truthy(v)) {
        out.push(py::pyjson::py_str(pb));
    }
    Ok(out)
}

/// The installed names that stand in for `p` (`installed_as`: the same program under another name, such as a repository's
/// build of an AUR package that conflicts with it).
fn twins(c: &Comp, p: &str) -> R<Vec<String>> {
    match c.get("installed_as") {
        None => Ok(vec![]),
        Some(Value::Object(m)) => texts(m.get(p)),
        Some(_) => Err(Crash("TypeError: \"installed_as\" is not an object".into())),
    }
}

/// The component's packages as they are on this computer: each one's own name, or, when it is missing and a twin of it
/// (`installed_as`) is installed, that twin's name.
pub fn effective_packages(c: &Comp, installed: &[String]) -> R<Vec<String>> {
    let mut out = vec![];
    for p in all_packages(c)? {
        let twin = if installed.contains(&p) { None } else { twins(c, &p)?.into_iter().find(|t| installed.contains(t)) };
        out.push(twin.unwrap_or(p));
    }
    Ok(out)
}

pub fn state(c: &Comp, installed: &[String]) -> R<&'static str> {
    let pk = effective_packages(c, installed)?;
    let have = pk.iter().filter(|p| installed.contains(p)).count();
    Ok(if have == pk.len() {
        "installed"
    } else if have > 0 {
        "partial"
    } else {
        "not installed"
    })
}

/// The names pacman reports installed, or None when pacman itself is missing.
pub fn pacman_installed() -> R<Option<Vec<String>>> {
    match py::run_opts(&["pacman", "-Qq"], py::Run { inherit_stdin: true, ..Default::default() }) {
        Ok(o) => Ok(Some(if o.code == 0 { py::split(&o.stdout).into_iter().map(String::from).collect() } else { vec![] })),
        Err(py::RunError::Os(m)) if m.starts_with("[Errno 2]") => Ok(None),
        Err(e) => Err(Crash(e.message().to_string())),
    }
}

/// AGORA_SUDO (or the older LABYRINTH_SUDO): a program that gains administrator rights through a password box, no terminal.
pub fn gui_sudo() -> Option<String> {
    match py::env("AGORA_SUDO") {
        Some(s) if !s.is_empty() => Some(s),
        _ => py::env("LABYRINTH_SUDO").filter(|s| !s.is_empty()),
    }
}

/// What pacman is told besides when it runs without a terminal: from Agora nobody can answer it, and it takes that for a no.
fn no_questions() -> Vec<String> {
    if gui_sudo().is_some() {
        s(&["--noconfirm"])
    } else {
        vec![]
    }
}

/// makepkg from Agora: no questions, and Agora's password box instead of sudo (a makepkg.conf in the build's folder).
pub fn makepkg_gui_args(tmp: &str) -> R<Vec<String>> {
    let s = match gui_sudo() {
        Some(s) => s,
        None => return Ok(vec![]),
    };
    let conf = py::join(tmp, "makepkg.conf");
    py::write_file(&conf, &format!("source /etc/makepkg.conf\nPACMAN_AUTH=({})\n", py::shlex_quote(&s)))?;
    Ok(vec!["--noconfirm".into(), "--config".into(), conf])
}

fn sudo(cmd: Vec<String>) -> Vec<String> {
    if py::geteuid() == 0 {
        cmd
    } else {
        let mut v = vec![gui_sudo().unwrap_or_else(|| "sudo".into())];
        v.extend(cmd);
        v
    }
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

/// Whether a repository pacman knows has this package.
pub fn in_repos(name: &str) -> bool {
    py::run_opts(&["pacman", "-Si", name], py::Run { inherit_stdin: true, ..Default::default() }).map(|o| o.code == 0).unwrap_or(false)
}

/// A system that never fetched its package lists (a fresh install: the image carries none).
pub fn never_synced(sync_dir: Option<&str>) -> bool {
    let d = match sync_dir {
        Some(d) if !d.is_empty() => d.to_string(),
        _ => py::env_get("LABYRINTH_PACMAN_SYNC", "/var/lib/pacman/sync"),
    };
    match std::fs::read_dir(&d) {
        Ok(rd) => !rd.flatten().any(|e| e.file_name().to_string_lossy().ends_with(".db")),
        Err(_) => true,
    }
}

/// One step: what it does, the command, and the PKGBUILD folder it is built in (if a build).
pub type Step = (String, Vec<String>, Option<String>);

fn name_of(c: &Comp) -> R<String> {
    c.get("name").map(py::pyjson::py_str).ok_or_else(|| Crash("KeyError: 'name'".into()))
}

/// A twin of `p` (`installed_as`) is installed: `p` itself is not installed over it.
fn twin_installed(c: &Comp, p: &str, installed: &[String]) -> R<bool> {
    Ok(twins(c, p)?.iter().any(|t| installed.contains(t)))
}

/// `drivers`: the Vulkan drivers for a package that asks pacman for any (`vulkan_driver_for`: Steam's). Named beside it, the right
/// ones come and not the first that pacman finds.
pub fn plan_install(
    chosen: &[String],
    m: &Manifest,
    installed: &[String],
    in_repos: &dyn Fn(&str) -> bool,
    drivers: &dyn Fn() -> Vec<String>,
    fresh: bool,
) -> R<Vec<Step>> {
    let comp = |i: &str| m.get(i).ok_or_else(|| Crash(format!("KeyError: {}", py::repr(i))));
    let mut steps: Vec<Step> = vec![];
    let mut repo: Vec<String> = vec![];
    for i in chosen {
        for p in texts(comp(i)?.get("packages"))? {
            if !installed.contains(&p) && !repo.contains(&p) && !twin_installed(comp(i)?, &p, installed)? {
                repo.push(p);
            }
        }
    }
    for i in chosen {
        if comp(i)?.get("vulkan_driver_for").and_then(Value::as_str).is_some_and(|p| repo.iter().any(|r| r == p)) {
            for p in drivers() {
                if !repo.contains(&p) {
                    repo.push(p);
                }
            }
        }
    }
    let mut built_here: Vec<String> = vec![];
    for i in chosen {
        if let Some(pb) = comp(i)?.get("pkgbuild").filter(|v| crate::appnet::truthy(v)) {
            let pb = py::pyjson::py_str(pb);
            if !repo.contains(&pb) {
                if fresh || in_repos(&pb) {
                    repo.push(pb);
                } else if !installed.contains(&pb) {
                    built_here.push(pb);
                }
            }
        }
    }
    let mut aur: Vec<String> = vec![];
    for i in chosen {
        for p in texts(comp(i)?.get("aur"))? {
            if !installed.contains(&p) && !aur.contains(&p) && !twin_installed(comp(i)?, &p, installed)? {
                aur.push(p);
            }
        }
    }
    // a build (the AUR, or a recipe here) needs the build tools, which the ISO no longer carries (LAB-62)
    let build_tools = "base-devel".to_string();
    if (!aur.is_empty() || !built_here.is_empty()) && !installed.contains(&build_tools) && !repo.contains(&build_tools) {
        repo.push(build_tools);
    }
    // what is built from the AUR is built against the system as it is now, and yay knows no package without the lists
    if !repo.is_empty() || (fresh && !aur.is_empty()) {
        let (desc, verb) = if repo.is_empty() {
            ("fetch the package lists and update the system with pacman".into(), "-Syu")
        } else if fresh {
            (format!("fetch the package lists, update the system and install {} package(s) with pacman", repo.len()), "-Syu")
        } else {
            (format!("install {} package(s) with pacman", repo.len()), "-S")
        };
        let mut cmd = s(&["pacman", verb, "--needed"]);
        cmd.extend(no_questions());
        cmd.extend(repo.iter().cloned());
        steps.push((desc, sudo(cmd), None));
    }
    if !aur.is_empty() {
        let mut cmd = s(&["yay", "-S", "--needed"]);
        if let Some(g) = gui_sudo() {
            cmd.extend(s(&["--noconfirm", "--sudo", &g]));
        }
        cmd.extend(aur.iter().cloned());
        steps.push((format!("build and install {} package(s) from the AUR ({})", aur.len(), aur.join(", ")), cmd, None));
    }
    for pb in built_here {
        steps.push((format!("build and install {pb} from its PKGBUILD"), s(&["makepkg", "-si"]), Some(pb)));
    }
    let user = match py::env("SUDO_USER") {
        Some(u) if !u.is_empty() => u,
        _ => py::env_or("USER", ""),
    };
    let mut set: Vec<String> = vec![];
    for i in chosen {
        if !plan_setup(std::slice::from_ref(i), m, &user)?.is_empty() {
            set.push(i.clone());
        }
    }
    if !set.is_empty() {
        let what: Vec<String> = plan_setup(&set, m, &user)?.iter().map(|s| s.1.join(" ")).collect();
        let mut cmd = vec![this_program(), "setup".into()];
        cmd.extend(set.iter().cloned());
        steps.push((format!("set up {} as administrator: {}", names(&set, m)?, what.join("; ")), sudo(cmd), None));
    }
    Ok(steps)
}

/// The user who asked for a setup run as root: sudo's (SUDO_USER, which Agora's root helper sets too), else pkexec's
/// (PKEXEC_UID: an older sudo stand-in ran it through plain pkexec); none in root's own shell.
pub fn asking_user() -> String {
    if let Some(u) = py::env("SUDO_USER").filter(|u| !u.is_empty()) {
        return u;
    }
    py::env("PKEXEC_UID")
        .and_then(|u| u.parse::<u32>().ok())
        .and_then(crate::agent::account_name)
        .and_then(|n| String::from_utf8(n).ok())
        .unwrap_or_default()
}

/// This program, as the setup and teardown steps name it (LABYRINTH_APPS: a test's copy).
fn this_program() -> String {
    py::env_get("LABYRINTH_APPS", "/usr/bin/labyrinth-apps")
}

/// The components' names, for a step's line.
pub(crate) fn names(ids: &[String], m: &Manifest) -> R<String> {
    let mut v: Vec<String> = vec![];
    for i in ids {
        v.push(name_of(m.get(i).ok_or_else(|| Crash(format!("KeyError: {}", py::repr(i))))?)?);
    }
    Ok(v.join(", "))
}

/// What `setup ID...` runs as root once the packages are in: a component's setup commands, the user who asked added to its groups
/// (none without one), its services enabled, in that order, and then the next one's. One step of install runs it, so Agora's root
/// helper asks for the password once for all of them.
pub fn plan_setup(chosen: &[String], m: &Manifest, user: &str) -> R<Vec<Step>> {
    let mut steps: Vec<Step> = vec![];
    for i in chosen {
        let c = m.get(i).ok_or_else(|| Crash(format!("KeyError: {}", py::repr(i))))?;
        for cmd in iter_of(c.get("after_install"))? {
            if let Value::Array(a) = &cmd {
                if !a.is_empty() && a.iter().all(|x| x.is_string()) {
                    let argv: Vec<String> = a.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect();
                    steps.push((format!("set up {}: {}", name_of(c)?, argv.join(" ")), argv, None));
                }
            }
        }
        let groups = texts(c.get("add_groups"))?;
        if !groups.is_empty() && !user.is_empty() {
            let desc = format!("let {user} use the device ({} group; log out and in again)", groups.join(", "));
            steps.push((desc, s(&["usermod", "-aG", &groups.join(","), user]), None));
        }
        let units = texts(c.get("enable_global"))?;
        if !units.is_empty() {
            let mut cmd = s(&["systemctl", "--global", "enable"]);
            cmd.extend(units.iter().cloned());
            steps.push((format!("enable {} for every user", units.join(", ")), cmd, None));
        }
        let units = texts(c.get("enable_system"))?;
        if !units.is_empty() {
            let mut cmd = s(&["systemctl", "enable", "--now"]);
            cmd.extend(units.iter().cloned());
            steps.push((format!("start {}", units.join(", ")), cmd, None));
        }
    }
    Ok(steps)
}

/// What `teardown ID...` runs as root before the packages go: the services of the components with a package installed,
/// disabled (the system's also stopped).
pub fn plan_teardown(chosen: &[String], m: &Manifest, installed: &[String]) -> R<Vec<Step>> {
    let comp = |i: &str| m.get(i).ok_or_else(|| Crash(format!("KeyError: {}", py::repr(i))));
    let mut steps: Vec<Step> = vec![];
    for i in chosen {
        let c = comp(i)?;
        if !effective_packages(c, installed)?.iter().any(|p| installed.contains(p)) {
            continue;
        }
        let units = texts(c.get("enable_global"))?;
        if !units.is_empty() {
            let mut cmd = s(&["systemctl", "--global", "disable"]);
            cmd.extend(units.iter().cloned());
            steps.push((format!("disable {}", units.join(", ")), cmd, None));
        }
        let units = texts(c.get("enable_system"))?;
        if !units.is_empty() {
            let mut cmd = s(&["systemctl", "disable", "--now"]);
            cmd.extend(units.iter().cloned());
            steps.push((format!("stop {}", units.join(", ")), cmd, None));
        }
    }
    Ok(steps)
}

/// What pacman answers about a removal, before anything is removed.
pub trait Pacman {
    /// The packages that would go with TARGETS (with UNNEEDED their unneeded dependencies too), without those that something staying
    /// needs. None when pacman does not say.
    fn goes(&self, targets: &[String], unneeded: bool) -> Option<Vec<String>>;
    /// The installed packages that can use one of NAMES without needing it (pacman's optional dependencies).
    fn optional_for(&self, names: &[String]) -> Vec<String>;
}

/// The computer's own.
struct Installed;

impl Pacman for Installed {
    fn goes(&self, targets: &[String], unneeded: bool) -> Option<Vec<String>> {
        if targets.is_empty() {
            return Some(vec![]);
        }
        let mut argv = s(&["pacman", if unneeded { "-Rsup" } else { "-Rup" }, "--print-format", "%n"]);
        argv.extend(targets.iter().cloned());
        let o = py::run_opts(&argv, py::Run::default()).ok().filter(|o| o.code == 0)?;
        Some(o.stdout.lines().map(|l| l.trim().to_string()).collect())
    }

    fn optional_for(&self, names: &[String]) -> Vec<String> {
        if names.is_empty() {
            return vec![];
        }
        let mut argv = s(&["pacman", "-Qi"]);
        argv.extend(names.iter().cloned());
        let english = py::Run { env: vec![("LC_ALL".into(), "C".into())], ..Default::default() };
        let said = py::run_opts(&argv, english).map(|o| o.stdout).unwrap_or_default();
        let lines = said.lines().filter_map(|l| l.strip_prefix("Optional For")?.trim_start().strip_prefix(':'));
        lines.flat_map(str::split_whitespace).filter(|p| *p != "None").map(String::from).collect()
    }
}

const LOADER32: &str = "lib32-vulkan-icd-loader";
const OPENGL32: &str = "lib32-libglvnd";

fn has(names: &[String], p: &str) -> bool {
    names.iter().any(|n| n == p)
}

/// The packages to name to pacman, and whether it takes their unneeded dependencies along by itself.
struct Taken {
    names: Vec<String>,
    unneeded: bool,
}

/// Steam's removal as pacman can do it. PK: what is to go. MAIN: the package its component is about (`vulkan_driver_for`). The 32-bit
/// graphics (the loader, the OpenGL library and the drivers of `gpu::drivers_in`) came for Steam. The drivers were installed by their
/// names, and most of them need the loader: pacman removes nothing at all unless they are named too (LAB-264). What other software
/// can use keeps all of them; what it needs for OpenGL alone, all but the parts for Vulkan alone. None: pacman is asked for PK as it is.
fn steams_removal(pk: &[String], main: &str, installed: &[String], base: &[String], pacman: &dyn Pacman) -> Option<Taken> {
    if !has(pk, main) && !has(pk, LOADER32) {
        return None;
    }
    let (opengl, drivers) = gpu::drivers_in(installed, "lib32-");
    // (one of these may have come with Steam or with its 32-bit part, and is the desktop's all the same)
    let bits64 = gpu::drivers_in(installed, "");
    let desktops = [bits64.0, bits64.1].concat();
    let here = |p: &str| has(installed, p).then(|| p.to_string());
    let vulkan: Vec<String> = here(LOADER32).into_iter().chain(drivers).collect();
    let all: Vec<String> = here(OPENGL32).into_iter().chain(opengl).chain(vulkan.iter().cloned()).collect();
    // (whether for OpenGL or for Vulkan they do not say)
    let users = pacman.optional_for(&all);
    for part in [&all, &vulkan, &vec![]] {
        let mut names: Vec<String> = pk.iter().filter(|p| !has(&all, p) || has(part, p)).cloned().collect();
        names.extend(part.iter().filter(|p| !has(pk, p)).cloned());
        let goes = pacman.goes(&names, true)?;
        if has(pk, main) && !has(&goes, main) {
            // something needs Steam itself: pacman refuses, and says what it is
            return None;
        }
        let in_use = part.iter().any(|p| !has(&goes, p)) || users.iter().any(|u| !has(&goes, u));
        if in_use && !part.is_empty() {
            continue;
        }
        let stays = |p: &String| (has(&all, p) && !has(part, p)) || has(&desktops, p) || has(base, p);
        if !goes.iter().any(stays) {
            names.retain(|p| has(&goes, p));
            return Some(Taken { names, unneeded: true });
        }
        // pacman would take some of it as a dependency nobody needs any more: it is told each package that goes instead
        let goes: Vec<String> = goes.into_iter().filter(|p| !stays(p)).collect();
        return Some(Taken { names: pacman.goes(&goes, false)?, unneeded: false });
    }
    None
}

/// A removal: its steps, and the installed packages that are held back, which `remove` names: the base system's (LAB-93), and those
/// other software uses.
pub struct Removal {
    pub steps: Vec<Step>,
    pub base: Vec<String>,
    pub needed: Vec<String>,
}

/// Removing components takes their packages, except those another component that stays installed lists (eSpeak NG is the
/// screen reader's voice and Sarina's phonemes), as the installer keeps what a chosen part needs, and those of the base system
/// (`base`): a component that also names one (asusctl, vulkan-tools until LAB-91) leaves it where every install has it. Steam's takes
/// the 32-bit graphics drivers along (`steams_removal`).
pub fn plan_remove(chosen: &[String], m: &Manifest, installed: &[String], base: &[String], pacman: &dyn Pacman) -> R<Removal> {
    let comp = |i: &str| m.get(i).ok_or_else(|| Crash(format!("KeyError: {}", py::repr(i))));
    let mut staying: Vec<String> = vec![];
    for (i, c) in &m.comps {
        if !chosen.contains(i) && state(c, installed)? == "installed" {
            staying.extend(effective_packages(c, installed)?);
        }
    }
    let (mut pk, mut kept): (Vec<String>, Vec<String>) = (vec![], vec![]);
    for i in chosen {
        for p in effective_packages(comp(i)?, installed)? {
            if !installed.contains(&p) || staying.contains(&p) {
                continue;
            }
            let into = if base.contains(&p) { &mut kept } else { &mut pk };
            if !into.contains(&p) {
                into.push(p);
            }
        }
    }
    let (mut needed, mut unneeded): (Vec<String>, bool) = (vec![], true);
    for i in chosen {
        let main = comp(i)?.get("vulkan_driver_for").and_then(Value::as_str);
        if let Some(taken) = main.and_then(|main| steams_removal(&pk, main, installed, base, pacman)) {
            needed.extend(pk.iter().filter(|p| !has(&taken.names, p)).cloned());
            (pk, unneeded) = (taken.names, taken.unneeded);
        }
    }
    let mut steps: Vec<Step> = vec![];
    let mut down: Vec<String> = vec![];
    for i in chosen {
        if !plan_teardown(std::slice::from_ref(i), m, installed)?.is_empty() {
            down.push(i.clone());
        }
    }
    if !down.is_empty() {
        let what: Vec<String> = plan_teardown(&down, m, installed)?.iter().map(|s| s.1.join(" ")).collect();
        let mut cmd = vec![this_program(), "teardown".into()];
        cmd.extend(down.iter().cloned());
        steps.push((format!("switch off {} as administrator: {}", names(&down, m)?, what.join("; ")), sudo(cmd), None));
    }
    if !pk.is_empty() {
        let mut cmd = s(&["pacman", if unneeded { "-Rs" } else { "-R" }]);
        cmd.extend(no_questions());
        cmd.extend(pk.iter().cloned());
        let too = if unneeded { " and their unneeded dependencies" } else { "" };
        steps.push((format!("remove {} package(s){too}", pk.len()), sudo(cmd), None));
    }
    Ok(Removal { steps, base: kept, needed })
}

/// shutil.copytree(src, dst) (links followed, as copytree does by default): the folders with their modes, the files with copy2.
fn copytree(src: &str, dst: &str) -> R<()> {
    py::makedirs(dst)?;
    let mut names: Vec<String> =
        std::fs::read_dir(src).map_err(|e| py::os_err(e, src))?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    for n in names {
        let (s, d) = (py::join(src, &n), py::join(dst, &n));
        if py::isdir(&s) {
            copytree(&s, &d)?;
        } else {
            py::copy2(&s, &d)?;
        }
    }
    let mode = std::fs::metadata(src).map_err(|e| py::os_err(e, src))?.permissions();
    use std::os::unix::fs::PermissionsExt;
    py::chmod(dst, mode.mode() & 0o7777)
}

/// tempfile.TemporaryDirectory(prefix=...): a private folder under TMPDIR (or /tmp), removed afterwards.
fn temp_dir(prefix: &str) -> R<String> {
    let base = py::env("TMPDIR").filter(|d| !d.is_empty() && py::isdir(d)).unwrap_or_else(|| "/tmp".into());
    for _ in 0..100 {
        let p = py::join(&base, &format!("{prefix}{}", &py::random_hex12()[..8]));
        use std::os::unix::fs::DirBuilderExt;
        match std::fs::DirBuilder::new().mode(0o700).create(&p) {
            Ok(()) => return Ok(py::abspath(&p)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(py::os_err(e, &p)),
        }
    }
    Err(Crash("FileExistsError: no usable temporary folder name".into()))
}

/// The exit code of a step whose program could not be started: it has failed like any other, and what does not depend on it goes on.
/// (Not a shell's 127: from a password box that is a refused password, and Agora would call it one.)
fn not_started(why: &str) -> i32 {
    eprintln!("error: {why}");
    1
}

pub fn run_steps(steps: &[Step], dry_run: bool) -> R<i32> {
    for (desc, argv, pkgbuild) in steps {
        let shown: Vec<String> = argv.iter().map(|a| py::shlex_quote(a)).collect();
        let tail = pkgbuild.as_ref().map(|p| format!("   (in a copy of {p})")).unwrap_or_default();
        println!("==> {desc}\n    {}{tail}", shown.join(" "));
        if dry_run {
            continue;
        }
        let rc = if let Some(pb) = pkgbuild {
            let src = py::join(&pkgbuilds(), pb);
            if !py::isfile(py::join(&src, "PKGBUILD")) {
                eprintln!("error: no PKGBUILD at {src}");
                return Ok(1);
            }
            let tmp = temp_dir("labyrinth-build-")?;
            let result = (|| -> R<i32> {
                let work = py::join(&tmp, pb);
                copytree(&src, &work)?;
                let mut full = argv.clone();
                full.extend(makepkg_gui_args(&tmp)?);
                let started = std::process::Command::new(&full[0]).args(&full[1..]).current_dir(&work).status();
                let st = match started {
                    Ok(st) => st,
                    Err(e) => return Ok(not_started(&py::oserror(&e, Some(&full[0])))),
                };
                Ok(st.code().unwrap_or_else(|| {
                    use std::os::unix::process::ExitStatusExt;
                    -st.signal().unwrap_or(1)
                }))
            })();
            py::rmtree_quiet(&tmp);
            result?
        } else {
            py::call(argv).unwrap_or_else(|e| not_started(&e.0))
        };
        if rc != 0 {
            eprintln!("error: step failed (exit {rc}); stopping");
            return Ok(rc);
        }
    }
    Ok(0)
}

fn run(argv: &[String], installed: Option<Vec<String>>) -> R<i32> {
    let dry = argv.iter().any(|a| a == "--dry-run");
    let args: Vec<String> = argv.iter().filter(|a| *a != "--dry-run").cloned().collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        println!("{DOC}");
        return Ok(0);
    }
    let (cmd, rest) = (args[0].as_str(), &args[1..]);
    if cmd == "joined" && rest.is_empty() {
        return Ok(joined::run());
    }
    let path = manifest();
    let m = match load(&path) {
        Ok(m) => m,
        Err(LoadError::Said(e)) => {
            eprintln!("error: cannot read {path}: {e}");
            return Ok(2);
        }
        Err(LoadError::Crash(c)) => return Err(c),
    };
    let installed = match installed {
        Some(i) => i,
        None => {
            match pacman_installed()? {
                Some(i) => i,
                None => {
                    if ["install", "remove", "setup", "teardown"].contains(&cmd) && !dry {
                        eprintln!("error: pacman not found; labyrinth-apps works on Arch-based systems only (use --dry-run to see what it would do)");
                        return Ok(2);
                    }
                    eprintln!("note: pacman not found; showing everything as not installed");
                    vec![]
                }
            }
        }
    };
    if cmd == "list" {
        let w = m
            .comps
            .iter()
            .map(|(i, _)| i.chars().count())
            .max()
            .ok_or_else(|| Crash("ValueError: max() iterable argument is empty".into()))?;
        for (i, c) in &m.comps {
            let flag = if c.get("proprietary").map(crate::appnet::truthy).unwrap_or(false) { " [proprietary]" } else { "" };
            println!("{i:<w$}  {:<13} {}{flag}", state(c, &installed)?, name_of(c)?);
        }
        let ps: Vec<String> = m
            .presets
            .iter()
            .map(|(n, v)| format!("{n} ({})", if v.is_empty() { "nothing extra".to_string() } else { v.join(", ") }))
            .collect();
        println!("\npresets: {}", ps.join(", "));
        return Ok(0);
    }
    if cmd == "info" && rest.len() == 1 {
        let c = match m.get(&rest[0]) {
            Some(c) => c,
            None => {
                eprintln!("error: unknown component {}", py::repr(&rest[0]));
                return Ok(2);
            }
        };
        let desc = c.get("description").map(py::pyjson::py_str).ok_or_else(|| Crash("KeyError: 'description'".into()))?;
        println!("{}  ({})\n{desc}", name_of(c)?, state(c, &installed)?);
        let pk = all_packages(c)?;
        let built = match c.get("pkgbuild").filter(|v| crate::appnet::truthy(v)) {
            Some(pb) => format!("  [built from PKGBUILD {}]", py::pyjson::py_str(pb)),
            None => String::new(),
        };
        println!("packages: {}{built}", if pk.is_empty() { "-".to_string() } else { pk.join(", ") });
        if c.get("unverified_packages").map(crate::appnet::truthy).unwrap_or(false) {
            println!("not found in Arch's repos (need CachyOS repo or AUR): {}", texts(c.get("unverified_packages"))?.join(", "));
        }
        if let Some(n) = c.get("notes").filter(|v| crate::appnet::truthy(v)) {
            let n = n.as_str().ok_or_else(|| Crash("TypeError: can only concatenate str (not another type) to str".into()))?;
            println!("after install: {n}");
        }
        return Ok(0);
    }
    if cmd == "setup" || cmd == "teardown" {
        if rest.is_empty() {
            eprintln!("error: nothing selected");
            return Ok(2);
        }
        let mut chosen: Vec<String> = vec![];
        for i in rest {
            if m.get(i).is_none() {
                eprintln!("error: unknown component {}", py::repr(i));
                return Ok(2);
            }
            if !chosen.contains(i) {
                chosen.push(i.clone());
            }
        }
        if py::geteuid() != 0 && !dry {
            eprintln!(
                "error: {cmd} is the administrator's part of install and remove: run it with {} (or see it with --dry-run)",
                crate::sh::AS_ROOT
            );
            return Ok(2);
        }
        if cmd == "teardown" {
            let steps = plan_teardown(&chosen, &m, &installed)?;
            if steps.is_empty() {
                println!("nothing to do");
            }
            return run_steps(&steps, dry);
        }
        for i in &chosen {
            if state(m.get(i).unwrap(), &installed)? == "not installed" {
                eprintln!("error: {} is not installed; nothing set up", py::repr(i));
                return Ok(2);
            }
        }
        // one after the other: what fails in one is no reason to leave out the next
        let (user, mut first) = (asking_user(), 0);
        for i in &chosen {
            let one = std::slice::from_ref(i);
            let steps = plan_setup(one, &m, &user)?;
            if steps.is_empty() {
                println!("nothing to do for {i}");
            }
            let rc = run_steps(&steps, dry)?;
            // done, unless a package is still missing, which the setup alone does not bring
            if rc == 0 && !dry && state(m.get(i).unwrap(), &installed)? == "installed" {
                first_components::set_up(&first_components::list_path(), one, &user);
            }
            if first == 0 {
                first = rc;
            }
        }
        return Ok(first);
    }
    if cmd == "install" || cmd == "remove" {
        let mut ids: Vec<String> = rest.to_vec();
        if let Some(k) = ids.iter().position(|a| a == "--preset") {
            let p = ids.get(k + 1).and_then(|n| m.presets.iter().find(|(x, _)| x == n));
            let p = match p {
                Some((_, v)) => v.clone(),
                None => {
                    let names: Vec<&str> = m.presets.iter().map(|(n, _)| n.as_str()).collect();
                    eprintln!("error: --preset needs one of: {}", names.join(", "));
                    return Ok(2);
                }
            };
            let mut n = ids[..k].to_vec();
            n.extend(p);
            n.extend(ids[k + 2..].iter().cloned());
            ids = n;
        }
        if ids.is_empty() {
            eprintln!("error: nothing selected");
            return Ok(2);
        }
        let mut chosen: Vec<String> = vec![];
        for i in ids {
            if m.get(&i).is_none() {
                eprintln!("error: unknown component {}", py::repr(&i));
                return Ok(2);
            }
            if !chosen.contains(&i) {
                chosen.push(i);
            }
        }
        let steps = if cmd == "install" {
            let fresh = never_synced(None);
            let drivers = || hardware::for_steam(&|p| fresh || in_repos(p));
            plan_install(&chosen, &m, &installed, &in_repos, &drivers, fresh)?
        } else {
            let r = plan_remove(&chosen, &m, &installed, &base_packages(&base_list()), &Installed)?;
            for (kept, why) in [(&r.base, "on every install"), (&r.needed, "other software here uses it")] {
                if !kept.is_empty() {
                    println!("kept: {} ({why})", kept.join(", "));
                }
            }
            r.steps
        };
        if steps.is_empty() {
            println!("nothing to do");
            return Ok(0);
        }
        let rc = run_steps(&steps, dry)?;
        if rc == 0 && cmd == "install" && !dry {
            for i in &chosen {
                let c = m.get(i).unwrap();
                if let Some(n) = c.get("notes").filter(|v| crate::appnet::truthy(v)) {
                    println!("\n{}: {}", name_of(c)?, py::pyjson::py_str(n));
                }
            }
        }
        return Ok(rc);
    }
    println!("{DOC}");
    Ok(2)
}

/// The program: argv without its own name; `installed` for the tests (else pacman is asked).
pub fn main_with(argv: &[String], installed: Option<Vec<String>>) -> i32 {
    match run(argv, installed) {
        Ok(rc) => rc,
        Err(e) => py::crashed("labyrinth-apps", &e),
    }
}

/// The program: argv[0] is its name.
pub fn main(argv: &[String]) -> i32 {
    main_with(&argv[1..], None)
}

#[cfg(test)]
mod tests;
