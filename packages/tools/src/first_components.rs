//! labyrinth-first-components: installs the optional parts chosen in the installer that the medium did not carry (Sarina,
//! Heimdall ...), once the computer is online. The installer leaves their ids in
//! /var/lib/labyrinth/first-login-components.json (LABYRINTH_FIRST_COMPONENTS), owned by the new user. Its help is
//! src/doc/labyrinth-first-components.txt.
//!
//! Three parts, since LAB-197. Without an argument, in the user's session (labyrinth-first-components.service, at sign-in and
//! when the computer comes online): it waits (15 s, then up to 120 s for the internet, asking every 10 s), says in a
//! notification what is coming, has the password asked (`start` through pkexec, org.labyrinth.first-components.policy) and says
//! when it is done. `start`, as root, starts labyrinth-first-install.service. `install`, as root in that service, does the work.
//!
//! Nothing is installed before the whole system is updated: a new system is as old as its medium, and package lists of an earlier
//! day name files the servers no longer have. In the session that was an update nobody saw, which a sign-out ended half-way. A
//! service of the system goes on without the session, the session's part takes up the wait again at the next sign-in, and the
//! top bar shows both the download and how far pacman is (package_hold.rs, which also holds back a restart once packages
//! change). A restart during the download ends pacman by SIGINT, so that it lets go of its lock. What has to be built (a part
//! from the AUR) cannot be built by root: that is left on the list for the session's part, which installs it afterwards with
//! labyrinth-apps through Agora's password box.
//!
//! The list goes when everything is in: the service removes it. The user cannot, since the folder is root's, and empties it instead
//! (`clear`); neither unit starts for an empty list. The program of before LAB-197 could not remove it either, and ran again at
//! every sign-in: its lists are left on systems where everything is in, and on some where a part's packages are and its set-up is
//! not (Steam's is the graphics driver for 32-bit games). The log it wrote tells one from the other (`was_set_up`); a list the
//! service has begun with is marked `BEGUN`, and there no set-up counts as done. So a list goes without a question when nothing on
//! it can be missing (`unfinished`), and else the password is asked for.
//!
//! It is not asked for without end, as at every sign-in for a part that was removed in Agora since: after `TRIES` sign-ins that
//! did not end well the list is let go, and the notification says what is missing and how to get it. Nothing of the list is done
//! without the password: it is the user's file, any program of theirs can write it, and a set-up is more than its packages
//! (Razer's lets the user into a group).

use crate::apps::{self, Manifest};
use crate::kernel_modules;
use crate::package_hold::{self, Going};
use crate::py::{self, Crash, Value, R};
use crate::sh;
use crate::update_end;
use std::fs;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

pub const DOC: &str = include_str!("doc/labyrinth-first-components.txt");
const PROG: &str = "labyrinth-first-components";
const ME: &str = "/usr/bin/labyrinth-first-components";
pub(crate) const UNIT: &str = "labyrinth-first-install.service";
const AGORA_SUDO: &str = "/usr/lib/agora/sudo";
/// The user's folder for the logs and the number of tries.
pub(crate) const STATE: &str = "~/.local/state/labyrinth";
/// What pkexec says when no program of the session can ask for a password and it may not ask in a terminal itself, which a unit does not
/// have (its exit code is the one of a refused password).
const NO_AGENT: &str = "No authentication agent found";
/// How many sign-ins may end without the parts before the list is let go.
const TRIES: u32 = 3;
/// labyrinth-apps' output: what is built in the session, and before LAB-197 everything.
const LOG: &str = "first-components.log";
/// In the list from when the service began with it.
const BEGUN: &str = "begun";
/// In the list the service leaves when it has done its part: those on it that are to be built, on the updated system.
const BUILDS: &str = "builds";
/// In the list: how many times the service has failed with it.
const FAILED: &str = "failed";

pub fn list_path() -> String {
    py::env_get("LABYRINTH_FIRST_COMPONENTS", "/var/lib/labyrinth/first-login-components.json")
}

/// Where a failed install is noted for this session (the runtime folder goes at sign-out), or None without one.
fn failed_marker() -> Option<String> {
    py::env("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()).map(|d| py::join(&d, "labyrinth-first-components.failed"))
}

/// Yggdrasil shows one line of BODY, about 65 characters: what somebody has to know or do comes first. All of it is in the journal.
/// Whether the desktop took it.
pub(crate) fn notify(title: &str, body: &str) -> R<bool> {
    println!("{title}: {body}");
    // no -A: notify-send would wait for an answer
    Ok(py::call(&["notify-send", "-a", "Labyrinth", "-i", "system-software-install", title, body])? == 0)
}

/// True once NetworkManager says the internet is reachable (it may still be connecting just after login).
pub(crate) fn online(wait: f64) -> R<bool> {
    let end = py::now() + wait;
    loop {
        let r = py::run(&["nmcli", "-t", "networking", "connectivity", "check"])?;
        if py::strip(&r.stdout) == "full" {
            return Ok(true);
        }
        if py::now() >= end {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_secs(10));
    }
}

/// str.isalnum(): at least one character, each a letter or a digit of any script.
fn isalnum(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c != '_' && crate::pycompat::isword(c))
}

/// The component ids left for this user, or none (no file, or it is someone else's). `user` None: $USER.
pub fn todo(path: &str, user: Option<&str>) -> R<Vec<String>> {
    let want = match user {
        Some(u) if !u.is_empty() => Some(u.to_string()),
        _ => py::env("USER"),
    };
    py::load_json(path).map_or(Ok(vec![]), |data| ids_for(&data, want.as_deref()))
}

/// The ids in a list when it is this user's.
fn ids_for(data: &Value, want: Option<&str>) -> R<Vec<String>> {
    let data = match data {
        Value::Object(m) => m,
        other => return Err(Crash(format!("AttributeError: '{}' object has no attribute 'get'", type_name(other)))),
    };
    let same = match (data.get("user").filter(|v| !v.is_null()), want) {
        (None, None) => true,
        (Some(Value::String(s)), Some(w)) => s == w,
        _ => false,
    };
    if !same {
        return Ok(vec![]);
    }
    let items: Vec<Value> = match data.get("components") {
        None => vec![],
        Some(Value::Array(a)) => a.clone(),
        Some(Value::String(s)) => s.chars().map(|c| Value::String(c.to_string())).collect(),
        Some(Value::Object(m)) => m.keys().map(|k| Value::String(k.clone())).collect(),
        Some(other) => return Err(Crash(format!("TypeError: '{}' object is not iterable", type_name(other)))),
    };
    Ok(items
        .into_iter()
        .filter_map(|c| match c {
            Value::String(s) if isalnum(&s.replace('-', "")) => Some(s),
            _ => None,
        })
        .collect())
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// Whether the list at PATH has MARK.
fn begun(path: &str) -> bool {
    py::load_json(path).is_ok_and(|v| v[BEGUN] == true)
}

/// The parts that a list calls to be built.
fn builds(list: &Value) -> Vec<String> {
    list[BUILDS].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect()
}

/// How many times the service has failed with the list at PATH.
fn failures(path: &str) -> u32 {
    py::load_json(path).map_or(0, |v| failed_before(&v))
}

fn failed_before(list: &Value) -> u32 {
    list[FAILED].as_u64().map_or(0, |n| n.try_into().unwrap_or(u32::MAX))
}

fn manifest() -> R<Manifest> {
    let path = apps::manifest();
    apps::load(&path).map_err(|e| match e {
        apps::LoadError::Said(e) => Crash(format!("couldn't read {path}: {e}")),
        apps::LoadError::Crash(c) => c,
    })
}

/// IDS sorted by who can install them: the service, and the session (what has to be built, which root cannot). An id that is no
/// component is in neither.
fn sorted(ids: &[String], m: &Manifest, installed: &[String], in_repos: &dyn Fn(&str) -> bool) -> R<(Vec<String>, Vec<String>)> {
    let (mut service, mut session) = (vec![], vec![]);
    for id in ids.iter().filter(|i| m.get(i).is_some()) {
        let steps = apps::plan_install(std::slice::from_ref(id), m, installed, in_repos, &Vec::new, false)?;
        let built = steps.iter().any(|(_, argv, pkgbuild)| pkgbuild.is_some() || argv[0] == "yay");
        if built { &mut session } else { &mut service }.push(id.clone());
    }
    Ok((service, session))
}

/// The number of sign-ins that asked for the list in vain is kept here, with the installation (its machine-id) whose list it is: a home can
/// outlive one, and the service, which may end after its user has signed out, leaves the count behind. What fails in the service is
/// counted on the list instead (`FAILED`), since nobody may be signed in then.
fn tries_path() -> String {
    py::join(&py::expanduser(STATE), "first-components.tries")
}

fn installation() -> String {
    sh::cat("/etc/machine-id").unwrap_or_default()
}

/// How many sign-ins have ended without the parts of the list at PATH.
fn tries(path: &str) -> u32 {
    counted().saturating_add(failures(path))
}

fn counted() -> u32 {
    let said = sh::cat(&tries_path()).unwrap_or_default();
    let (n, of) = said.split_once(' ').unwrap_or((&said, ""));
    if of == installation() {
        n.parse().unwrap_or(0)
    } else {
        0
    }
}

/// Now N sign-ins have asked in vain, without those the service has counted: whether it could be written down.
fn count(n: u32) -> bool {
    let text = format!("{n} {}\n", installation());
    py::makedirs(&py::expanduser(STATE)).is_ok() && sh::replace_file(&tries_path(), text.as_bytes(), 0o644, None).is_ok()
}

/// The list at PATH done with: removed, or emptied by the user, who owns it but not its folder. The tries go with it, not before: if
/// it is root's own it stays, and must not be asked for anew.
fn clear(path: &str) {
    if sh::exists(path) && fs::remove_file(path).is_err() {
        if let Err(e) = fs::write(path, "") {
            eprintln!("{PROG}: {path}: {e}");
            return;
        }
    }
    let _ = fs::remove_file(tries_path());
}

/// The list as root takes it.
struct List {
    user: String,
    owner: (u32, u32),
    ids: Vec<String>,
    begun: bool,
    builds: Vec<String>,
    failed: u32,
}

/// What root reads at PATH, a file and not a link, and whose it is.
fn contents(path: &str) -> Result<(Value, u32), String> {
    let open = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path);
    let mut f = open.map_err(|e| e.to_string())?;
    let about = f.metadata().map_err(|e| e.to_string())?;
    let mut text = String::new();
    f.by_ref().take(64 << 10).read_to_string(&mut text).map_err(|e| e.to_string())?;
    Ok((serde_json::from_str(&text).map_err(|e| e.to_string())?, about.uid()))
}

/// The list at PATH when it is what the installer left: a file of the user it names, or root's. The user can write it; what root
/// does with it is to install components by their ids, which the password was given for.
fn trusted(path: &str) -> Result<List, String> {
    let (v, whose) = contents(path)?;
    let user = v["user"].as_str().unwrap_or_default().to_string();
    let owner = sh::user_id(&user).ok_or(format!("no such user: {}", py::repr(&user)))?;
    if whose != 0 && whose != owner.0 {
        return Err(format!("it names {user} and belongs to someone else"));
    }
    let ids = ids_for(&v, Some(&user)).map_err(|c| c.0)?;
    Ok(List { user, owner, ids, begun: v[BEGUN] == true, builds: builds(&v), failed: failed_before(&v) })
}

/// The list at PATH written again; still its user's.
fn write(path: &str, l: &List) -> R<()> {
    let mut v = serde_json::json!({ "user": l.user, "components": l.ids, BEGUN: l.begun, BUILDS: l.builds });
    if l.failed > 0 {
        v[FAILED] = l.failed.into();
    }
    sh::replace_file(path, format!("{v}\n").as_bytes(), 0o644, Some(l.owner)).map_err(|e| Crash(format!("{path}: {e}")))
}

/// IDS are set up for USER (`labyrinth-apps setup`, as root, whoever started it): they go off the list at PATH if it is this user's,
/// so nobody is asked again for what Agora has installed meanwhile.
pub fn set_up(path: &str, ids: &[String], user: &str) {
    let Ok(mut l) = trusted(path) else { return };
    if l.user != user || !l.ids.iter().any(|i| ids.contains(i)) {
        return;
    }
    l.ids.retain(|i| !ids.contains(i));
    l.builds.retain(|i| !ids.contains(i));
    let done = if l.ids.is_empty() { fs::remove_file(path).map_err(|e| py::os_err(e, path)) } else { write(path, &l) };
    if let Err(e) = done {
        eprintln!("{PROG}: {}", e.0);
    }
}

/// pacman's LOCK removed when a power cut or a kill left it behind: no process has it open, as libalpm does for as long as it holds
/// it, and pacman-db-upgrade, which only makes the file, is not running. Nothing could be installed or updated with it there.
pub fn let_go_of(lock: &str) {
    let Ok(file) = fs::metadata(lock) else { return };
    let mut processes = fs::read_dir("/proc").into_iter().flatten().flatten();
    let held = processes.any(|p| holds(&p.path(), &file, 0));
    // (another pacman can have taken the lock since, when the one before it has ended)
    let same = fs::metadata(lock).is_ok_and(|now| (now.dev(), now.ino()) == (file.dev(), file.ino()));
    if !held && same && fs::remove_file(lock).is_ok() {
        // (a rollback goes on when its terminal is gone)
        use std::io::Write;
        let _ = writeln!(std::io::stdout(), "removed {lock}, left behind by a pacman that was stopped");
    }
}

/// Whether the process with the folder PROCESS in /proc has the file LOCK open, by whatever path (a chroot has another one for it, and
/// a container has another file at the same one), or is the pacman-db-upgrade of UPGRADER, root: anybody can call a program that.
fn holds(process: &Path, lock: &fs::Metadata, upgrader: u32) -> bool {
    let is_it = |fd: &Path| {
        // (only one that is called so is asked for more: that waits for ever on a network folder that does not answer)
        let named = fs::read_link(fd).is_ok_and(|to| to.to_string_lossy().contains("db.lck"));
        named && fs::metadata(fd).is_ok_and(|m| (m.dev(), m.ino()) == (lock.dev(), lock.ino()))
    };
    // (the kernel keeps 15 characters of a name)
    let upgrades =
        fs::read(process.join("comm")).is_ok_and(|n| n == b"pacman-db-upgra\n") && fs::metadata(process).is_ok_and(|m| m.uid() == upgrader);
    upgrades || fs::read_dir(process.join("fd")).into_iter().flatten().flatten().any(|f| is_it(&f.path()))
}

/// The system as `install` finds it: each is asked after the update, which may bring another list of components.
struct Finds<'a> {
    manifest: &'a dyn Fn() -> R<Manifest>,
    installed: &'a dyn Fn() -> R<Vec<String>>,
    in_repos: &'a dyn Fn(&str) -> bool,
    /// whether no update was left unfinished (`whole`)
    whole: &'a dyn Fn() -> bool,
}

/// Whether nothing speaks against another update: it would not repair one that was cut short (update_end.rs), and the snapshot from
/// before it would be one of the damaged system.
pub(crate) fn whole() -> bool {
    update_end::may_restart(update_end::PROBLEM)
}

/// The service's part, as root: the system updated, and everything on the list at PATH installed that needs no build. What is to be
/// built is left to the session, also when another part failed. RUN runs a program for a user and gives its exit code. A failure is
/// written down on the list; a restart, which ends this program too, is none, and neither is an update that has to be repaired first.
fn install(path: &str, now: &Finds, run: &mut dyn FnMut(&[String], &str) -> R<i32>) -> R<i32> {
    if !(now.whole)() {
        eprintln!("{PROG}: an earlier update didn't finish, and has to be repaired first: {}", update_end::command());
        return Ok(1);
    }
    let done = install_all(path, now, run);
    if !matches!(done, Ok(0)) {
        if let Ok(mut l) = trusted(path) {
            l.failed = l.failed.saturating_add(1);
            if let Err(e) = write(path, &l) {
                eprintln!("{PROG}: {}", e.0);
            }
        }
    }
    done
}

fn install_all(path: &str, now: &Finds, run: &mut dyn FnMut(&[String], &str) -> R<i32>) -> R<i32> {
    let said = |e: String| Crash(format!("{path}: {e}"));
    let mut l = trusted(path).map_err(said)?;
    (l.begun, l.builds) = (true, vec![]);
    write(path, &l)?;
    let rc = run(&["pacman", "-Syu", "--noconfirm"].map(String::from), &l.user)?;
    // (pacman ends with 0 also when it could not make a kernel's start-up image)
    if rc != 0 || !(now.whole)() {
        return Ok(rc.max(1));
    }
    let (parts, built) = sorted(&l.ids, &(now.manifest)()?, &(now.installed)()?, now.in_repos)?;
    let mut rc = 0;
    if !parts.is_empty() {
        let mut argv = vec!["labyrinth-apps".to_string(), "install".into()];
        argv.extend(parts);
        rc = run(&argv, &l.user)?;
    }
    // its parts have gone off it with their set-up, maybe the last one too
    if !sh::exists(path) {
        return Ok(rc);
    }
    l.ids = ids_for(&contents(path).map_err(said)?.0, Some(&l.user))?;
    if rc == 0 {
        l.ids.retain(|i| built.contains(i));
    }
    l.builds = built.into_iter().filter(|i| l.ids.contains(i)).collect();
    if l.ids.is_empty() {
        fs::remove_file(path).map_err(|e| py::os_err(e, path))?;
    } else {
        write(path, &l)?;
    }
    Ok(rc)
}

/// Whether this sudo stand-in can be the install's broker (`--can` answers `broker`; an older one answers nothing).
fn can_broker(sudo: &str) -> bool {
    Command::new(sudo)
        .arg("--can")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "broker")
}

/// How the install is started: the program, its arguments, and whether AGORA_SUDO names the password box for it. With a sudo
/// stand-in that can be a broker, labyrinth-apps runs under it: the broker asks for everything in the install (labyrinth-apps'
/// own steps and its yay's), and polkit, which remembers a password for the one program that asked, asks once.
fn install_command(ids: &[String], sudo: Option<&str>, broker: bool) -> (String, Vec<String>, bool) {
    let mut install = vec!["install".to_string()];
    install.extend(ids.iter().cloned());
    match sudo {
        Some(s) if broker => {
            let mut args = vec!["--broker".to_string(), "--".to_string(), "labyrinth-apps".to_string()];
            args.extend(install);
            (s.to_string(), args, true)
        }
        _ => ("labyrinth-apps".to_string(), install, sudo.is_some()),
    }
}

/// Whether the service UNIT is at work, or its start waits for another one (a job). No answer is no end: systemctl is missing for
/// a moment while the update replaces it.
pub(crate) fn at_work(unit: &str) -> bool {
    let said = py::run(&["systemctl", "show", "-p", "ActiveState", "-p", "Job", unit]).map(|r| r.stdout).unwrap_or_default();
    let says = |line: &str| said.lines().any(|l| l == line);
    !(says("ActiveState=inactive") || says("ActiveState=failed")) || said.lines().any(|l| l.starts_with("Job=") && l != "Job=")
}

/// Said at the end: what the update left unfinished (update_end.rs), and that it replaced the running kernel (kernel_modules.rs).
pub(crate) fn restart_wanted() -> R<()> {
    // (a test has a sign of its own: this computer may be waiting for its restart)
    let sign = py::env_get("LABYRINTH_FIRST_COMPONENTS_REPLACED", kernel_modules::REPLACED);
    for (title, body) in about_a_restart(update_end::PROBLEM, sh::exists(&sign)) {
        notify(&title, &body)?;
    }
    Ok(())
}

/// What to say, title and text each, after an update that left the note at PATH, or none, and that REPLACED the running kernel or
/// not. Nobody is asked to restart when the note is a reason against it.
fn about_a_restart(path: &str, replaced: bool) -> Vec<(String, String)> {
    let restart = ("Restart your computer when it suits you".into(), "The update installed a new kernel.".into());
    update_end::words(path).into_iter().chain((replaced && update_end::may_restart(path)).then_some(restart)).collect()
}

/// Whether LOG, labyrinth-apps' output under the program of before LAB-197, shows the component NAME set up with all of COMMANDS:
/// a run that showed each and came to its end, where it prints the component's notes. An older manifest may have had fewer. A run
/// that failed later (a box closed at the next sign-in) undoes nothing. labyrinth-hardware-setup called it a success then when it
/// could not install a driver.
fn was_set_up(log: &str, name: &str, commands: &[String]) -> bool {
    let mut left: Vec<&String> = commands.iter().collect();
    log.lines().any(|line| {
        if line.starts_with("error: step failed") || line.starts_with("==> could not install them (no internet?)") {
            left = commands.iter().collect();
        }
        left.retain(|c| !line.contains(*c));
        left.is_empty() && line.strip_prefix(name).is_some_and(|l| l.starts_with(": "))
    })
}

/// Those of IDS that are not known to be done, for the list at PATH: the ones that are not installed, and the ones whose set-up
/// may be missing.
fn unfinished(path: &str, ids: &[String], m: &Manifest) -> R<(Vec<String>, Vec<String>)> {
    unfinished_when(begun(path), ids, m)
}

fn unfinished_when(begun: bool, ids: &[String], m: &Manifest) -> R<(Vec<String>, Vec<String>)> {
    let installed = apps::pacman_installed()?.unwrap_or_default();
    let log = fs::read(py::join(&py::expanduser(STATE), LOG)).unwrap_or_default();
    let log = String::from_utf8_lossy(&log);
    let (mut missing, mut open) = (vec![], vec![]);
    for id in ids {
        let one = std::slice::from_ref(id);
        if apps::state(m.get(id).unwrap(), &installed)? != "installed" {
            missing.push(id.clone());
            continue;
        }
        let setup: Vec<String> = apps::plan_setup(one, m, &py::env_or("USER", ""))?.iter().map(|s| s.1.join(" ")).collect();
        if !setup.is_empty() && (begun || !was_set_up(&log, &apps::names(one, m)?, &setup)) {
            open.push(id.clone());
        }
    }
    Ok((missing, open))
}

/// What is on the list at PATH is not all in: said with what comes next, and with where the details are, or that no password was
/// given (no DETAILS). Not tried again before the next sign-in, and after `TRIES` of them not at all.
fn failed(path: &str, m: &Manifest, details: Option<&str>) -> R<i32> {
    if let Some(marker) = failed_marker() {
        let _ = fs::write(marker, "");
    }
    let ids = known(todo(path, None)?, m);
    let (missing, open) = unfinished(path, &ids, m)?;
    if missing.is_empty() && open.is_empty() {
        clear(path); // Agora has installed them meanwhile
        return Ok(0);
    }
    let log = details.map(|d| format!(" Details: {d}.")).unwrap_or_default();
    if tries(path) >= TRIES {
        return let_go(path, &missing, &open, m, &log, "");
    }
    let why = if details.is_none() { "No password was entered. " } else { "" };
    let next = if tries(path) + 1 < TRIES { "again the next two times you sign in" } else { "once more the next time you sign in" };
    let agora = match missing.len() + open.len() {
        _ if missing.is_empty() => "",
        1 => " You can also install it in Agora.",
        _ => " You can also install them in Agora.",
    };
    let title = if missing.is_empty() {
        format!("Couldn't finish setting up {}", apps::names(&open, m)?)
    } else {
        let left: Vec<String> = ids.iter().filter(|i| missing.contains(i) || open.contains(i)).cloned().collect();
        format!("Couldn't install {}", apps::names(&left, m)?)
    };
    notify(&title, &format!("{why}Trying {next}.{log}{agora}"))?;
    restart_wanted()?;
    Ok(0)
}

/// The last word on the list at PATH: how to get what is MISSING, and what is OPEN in its set-up, each with its own command. The
/// list goes when that has been on the screen: a session that ends before, or that shows no notifications, leaves the word to the
/// next one. WHY is said with each when it is not that everything was tried.
fn let_go(path: &str, missing: &[String], open: &[String], m: &Manifest, log: &str, why: &str) -> R<i32> {
    let mut shown = true;
    if !missing.is_empty() {
        let them = if missing.len() == 1 { "it" } else { "them" };
        let how = format!("Not trying again. You can install {them} in Agora at any time.{log}{why}");
        shown &= notify(&format!("Couldn't install {}", apps::names(missing, m)?), &how)?;
    }
    for id in open {
        let title = format!("Couldn't finish setting up {}", apps::names(std::slice::from_ref(id), m)?);
        shown &= notify(
            &title,
            &format!(
                "Run this in a terminal: {} labyrinth-apps setup {id} (this won't be tried again when you sign \
                                          in){why}",
                sh::AS_ROOT
            ),
        )?;
    }
    restart_wanted()?;
    settle();
    if shown {
        clear(path);
    }
    Ok(0)
}

/// Has the password asked and the service started, by `PROGRAM start` as root: the exit code, or None when no program of the
/// session can ask for one. It may only come up later than this one, so that is waited for a little.
pub(crate) fn ask(program: &str) -> R<Option<i32>> {
    for again in [true, true, true, false] {
        let r = py::run(&["pkexec", "--disable-internal-agent", program, "start"])?;
        eprint!("{}", r.stderr);
        if r.code == 0 || !r.stderr.contains(NO_AGENT) {
            return Ok(Some(r.code));
        }
        if again {
            settle();
        }
    }
    Ok(None)
}

/// Nobody could be asked: said with the way that needs no password box, for what is MISSING and what is OPEN in its set-up. This
/// session is over with it; it is none of the tries.
fn nobody_can_ask(missing: &[String], open: &[String], m: &Manifest) -> R<i32> {
    if let Some(marker) = failed_marker() {
        let _ = fs::write(marker, "");
    }
    let (title, how) = if missing.is_empty() {
        let how = format!("{} labyrinth-apps setup {}", sh::AS_ROOT, open.join(" "));
        (format!("Couldn't finish setting up {}", apps::names(open, m)?), how)
    } else {
        // (its last step is the set-up)
        let them = [missing, open].concat();
        (format!("Couldn't install {}", apps::names(&them, m)?), format!("labyrinth-apps install {}", them.join(" ")))
    };
    notify(
        &title,
        &format!("Run this in a terminal: {how} (the password box didn't open; you'll be asked again the next time you sign in)"),
    )?;
    Ok(0)
}

/// The time a new desktop takes until everything is there, and more than it shows a notification.
pub(crate) fn settle() {
    std::thread::sleep(Duration::from_secs(py::env_get("LABYRINTH_FIRST_COMPONENTS_SETTLE", "15").parse().unwrap_or(15)));
}

/// What has to be built, installed with labyrinth-apps through Agora's password box: whether it went.
fn build(ids: &[String]) -> R<bool> {
    let log_dir = py::expanduser(STATE);
    py::makedirs(&log_dir)?;
    let log_path = py::join(&log_dir, LOG);
    let log = fs::OpenOptions::new().append(true).create(true).open(&log_path).map_err(|e| py::os_err(e, &log_path))?;
    let err = log.try_clone().map_err(Crash::from)?;
    let agora = py::env_get("AGORA_SUDO", AGORA_SUDO);
    let sudo = py::exists(&agora).then_some(agora.as_str());
    let (program, args, password_box) = install_command(ids, sudo, sudo.is_some_and(can_broker));
    let mut c = Command::new(program);
    c.args(args).stdin(Stdio::null()).stdout(log).stderr(err);
    if password_box {
        c.env("AGORA_SUDO", &agora);
    }
    Ok(c.status().map_err(|e| py::os_err(e, "labyrinth-apps"))?.success())
}

/// Those of IDS that are components.
fn known(ids: Vec<String>, m: &Manifest) -> Vec<String> {
    ids.into_iter().filter(|i| m.get(i).is_some()).collect()
}

/// The session's part.
fn session() -> R<i32> {
    let list = list_path();
    let left = todo(&list, None)?;
    if left.is_empty() {
        return Ok(0);
    }
    let m = manifest()?;
    let ids = known(left, &m);
    let journal = format!("journalctl -u {}", UNIT.trim_end_matches(".service"));
    // the service writes down there what fails from here on, and this program only what it does not
    let failed_until_now = failures(&list);
    let count_failure = || {
        if failures(&list) == failed_until_now {
            count(counted() + 1);
        }
    };
    // the service may be at work since before a sign-out: then only the wait for it is left
    if !at_work(UNIT) {
        let (missing, open) = unfinished(&list, &ids, &m)?;
        if missing.is_empty() && open.is_empty() {
            clear(&list);
            return Ok(0);
        }
        if failed_marker().as_deref().is_some_and(py::exists) {
            return Ok(0); // failed earlier in this session: not again until the next login (no password box at every reconnect)
        }
        settle();
        if !whole() {
            restart_wanted()?;
            return Ok(0);
        }
        if tries(&list) >= TRIES {
            return let_go(&list, &missing, &open, &m, "", "");
        }
        if !online(120.0)? {
            notify(
                "Optional apps aren't installed yet",
                "No internet connection. They'll be installed when you're online, or you can get them in Agora.",
            )?;
            return Ok(0);
        }
        // counted before: a session that ends with the box still open is one of them too. Asked uncounted, it would be without end
        let before = counted();
        if !count(before + 1) {
            let why = format!(" Couldn't save the number of tries in {STATE}.");
            return let_go(&list, &missing, &open, &m, "", &why);
        }
        let what = if missing.is_empty() { format!("finishing the setup of {}", apps::names(&open, &m)?) } else { apps::names(&ids, &m)? };
        notify(
            "Installing what you chose",
            &format!(
                "Enter your password now, and leave your computer on. Installing updates and {what}. This can take a while; the top bar \
                 shows the progress."
            ),
        )?;
        match ask(ME)? {
            // what comes now is counted when it fails, not when the session or the computer ends meanwhile
            Some(0) => {
                count(before);
            }
            None => {
                count(before);
                return nobody_can_ask(&missing, &open, &m);
            }
            // pkexec's own: the box was closed, or no right password came
            Some(126 | 127) => return failed(&list, &m, None),
            // the password was right, and systemd starts nothing any more
            _ if package_hold::going() == Going::Down => {
                count(before);
                return Ok(0);
            }
            _ => return failed(&list, &m, Some(&journal)),
        }
    }
    while at_work(UNIT) {
        std::thread::sleep(Duration::from_secs(2));
    }
    // a restart ends the service before the last programs of the session, and that is no failure
    if package_hold::going() == Going::Down {
        return Ok(0);
    }
    // the update may have brought another list of components
    let m = manifest()?;
    let ids = known(ids, &m);
    // the list says how it ended (systemd forgets a unit that is over, and calls it a success when somebody stops it)
    let left = known(todo(&list, None)?, &m);
    let mut built = py::load_json(&list).map(|v| builds(&v)).unwrap_or_default();
    let whole = whole();
    built.retain(|i| whole && left.contains(i));
    if !built.is_empty() {
        // counted before this box too, which is the likelier one to be left open: it comes after the long update
        let before = counted();
        count_failure();
        notify("One more step", &format!("Enter your password once more. {} will be built on your computer.", apps::names(&built, &m)?))?;
        let went = build(&built).unwrap_or_else(|e| {
            eprintln!("{PROG}: {}", e.0);
            false
        });
        if !went {
            return failed(&list, &m, Some(&format!("{STATE}/{LOG}")));
        }
        count(before);
    }
    if left.iter().any(|i| !built.contains(i)) {
        if whole {
            count_failure();
        }
        return failed(&list, &m, Some(&journal));
    }
    // The service removes the list when all is in. One that is there and empty was emptied by the user or a program of theirs, and says
    // nothing about that.
    if sh::exists(&list) && !sh::non_empty(&list) {
        let (missing, open) = unfinished_when(true, &ids, &m)?;
        if !(missing.is_empty() && open.is_empty()) {
            let details = format!(" Details: {journal}.");
            return let_go(&list, &missing, &open, &m, &details, "");
        }
    }
    clear(&list);
    if !ids.is_empty() {
        let are = if ids.len() == 1 { "is" } else { "are" };
        notify("Installed", &format!("{} {are} ready.", apps::names(&ids, &m)?))?;
    }
    restart_wanted()?;
    Ok(0)
}

/// A program run for USER by the service. It has no terminal: AGORA_SUDO, which nothing is run through as root, keeps
/// labyrinth-apps from having pacman ask questions, and SUDO_USER is who a component's groups are for.
pub(crate) fn run_for(argv: &[String], user: &str) -> R<i32> {
    // the hold of the pacman before this one takes its file away as it ends
    std::thread::sleep(Duration::from_secs(2));
    package_hold::show(package_hold::STATE, &package_hold::downloading());
    let st = Command::new(&argv[0]).args(&argv[1..]).stdin(Stdio::null()).env("AGORA_SUDO", AGORA_SUDO).env("SUDO_USER", user).status();
    Ok(st.map_err(|e| py::os_err(e, &argv[0]))?.code().unwrap_or(1))
}

pub fn main(argv: &[String]) -> i32 {
    let args: Vec<&str> = argv.iter().skip(1).map(String::as_str).collect();
    let done = match args[..] {
        [] => session(),
        ["start" | "install"] if py::geteuid() != 0 => {
            eprintln!("{PROG}: {}", sh::needs_root());
            return 2;
        }
        // not waited for: it may have to wait itself, for a driver's download, and the password was right all the same
        ["start"] => py::call(&["systemctl", "start", "--no-block", UNIT]),
        ["install"] => {
            let_go_of(crate::rollback::PACMAN_LOCK);
            let installed = || Ok(apps::pacman_installed()?.unwrap_or_default());
            let now = Finds { manifest: &manifest, installed: &installed, in_repos: &apps::in_repos, whole: &whole };
            install(&list_path(), &now, &mut run_for)
        }
        ["-h" | "--help"] => {
            print!("{DOC}");
            return 0;
        }
        _ => {
            eprint!("{DOC}");
            return 2;
        }
    };
    done.unwrap_or_else(|c| py::crashed(PROG, &c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn an_update_left_unfinished_is_no_time_for_a_restart() {
        let d = TempDir::new();
        let path = d.p("problem.json");
        let titles = |replaced| about_a_restart(&path, replaced).into_iter().map(|s| s.0).collect::<Vec<_>>();
        let restart = "Restart your computer when it suits you";
        assert_eq!((titles(false), titles(true)), (vec![], vec![restart.to_string()]));
        let (serious, mild) = (
            r#"{"title": "Not now", "text": "t", "command": "c"}"#,
            r#"{"title": "Spare", "text": "t", "command": "c", "may_restart": true}"#,
        );
        std::fs::write(&path, serious).unwrap();
        assert_eq!((titles(false), titles(true)), (vec!["Not now".to_string()], vec!["Not now".to_string()]));
        std::fs::write(&path, mild).unwrap();
        assert_eq!((titles(false), titles(true)), (vec!["Spare".to_string()], vec!["Spare".to_string(), restart.to_string()]));
        // one that cannot be read may be a serious one
        std::fs::write(&path, "{").unwrap();
        assert!(titles(true).is_empty());
    }

    /// tests/test_install_system.py's test_the_first_login_list_is_only_the_new_users, carried over.
    #[test]
    fn the_first_login_list_is_only_the_new_users() {
        let d = TempDir::new();
        let f = d.p("list.json");
        std::fs::write(&f, r#"{"user": "ada", "components": ["sarina", "heimdall", "bad; rm -rf /"]}"#).unwrap();
        assert_eq!(todo(&f, Some("ada")).unwrap(), vec!["sarina", "heimdall"], "ids only");
        assert!(todo(&f, Some("bob")).unwrap().is_empty());
        assert!(todo(&d.p("none.json"), Some("ada")).unwrap().is_empty());
    }

    #[test]
    fn the_install_runs_under_the_password_boxs_broker_when_it_has_one() {
        let ids = vec!["sarina".to_string(), "razer".to_string()];
        // Agora's sudo stand-in as a broker: it asks for everything in the install, so the password box comes up once
        assert_eq!(
            install_command(&ids, Some("/usr/lib/agora/sudo"), true),
            (
                "/usr/lib/agora/sudo".to_string(),
                vec!["--broker", "--", "labyrinth-apps", "install", "sarina", "razer"].into_iter().map(String::from).collect(),
                true
            )
        );
        // an older stand-in (it would take --broker for an option of sudo's and run the whole install as root): as before
        let plain: Vec<String> = vec!["install".into(), "sarina".into(), "razer".into()];
        assert_eq!(install_command(&ids, Some("/usr/lib/agora/sudo"), false), ("labyrinth-apps".to_string(), plain.clone(), true));
        assert_eq!(install_command(&ids, None, false), ("labyrinth-apps".to_string(), plain, false), "no password box: a terminal's sudo");

        let d = crate::testutil::TempDir::new();
        let script = |name: &str, body: &str| {
            let p = d.p(name);
            crate::testutil::script(&p, body);
            p
        };
        assert!(can_broker(&script("new", "[ \"$1\" = --can ] && echo broker")));
        assert!(!can_broker(&script("old", "exit 0")), "the older stand-in answers nothing");
        assert!(!can_broker(&d.p("missing")));
    }

    fn words(v: &[&str]) -> Vec<String> {
        v.iter().map(|w| w.to_string()).collect()
    }

    /// Labyrinth's own components.
    fn components() -> Manifest {
        let p = concat!(env!("CARGO_MANIFEST_DIR"), "/../../profile/airootfs/usr/share/labyrinth/components.json");
        apps::load(p).unwrap_or_else(|_| panic!("{p}"))
    }

    fn me() -> String {
        String::from_utf8(crate::agent::account_name(py::geteuid()).unwrap()).unwrap()
    }

    #[test]
    fn what_has_to_be_built_is_left_to_the_session() {
        let m = components();
        let ids = words(&["steam", "razer", "no-such-part", "heimdall", "on-screen-keyboard"]);
        let (service, session) = sorted(&ids, &m, &[], &|_| true).unwrap();
        assert_eq!((service, session), (words(&["steam", "heimdall"]), words(&["razer", "on-screen-keyboard"])));
        // no repository has heimdall's package: built here
        assert_eq!(sorted(&words(&["heimdall"]), &m, &[], &|_| false).unwrap().1, ["heimdall"]);
        // the package from the AUR is there already
        let there = words(&["input-remapper-bin", "base-devel"]);
        assert_eq!(sorted(&words(&["razer"]), &m, &there, &|_| true).unwrap().0, ["razer"]);
    }

    /// `install` with the list TEXT ("ME" in it is this account); END is the exit code of the program whose line begins with it, and
    /// 0 for the others. What it gave, what ran, and the list afterwards.
    fn service_with(text: &str, end: (&str, i32)) -> (R<i32>, Vec<String>, Option<Value>) {
        service_until(text, end, usize::MAX)
    }

    /// The same where that many programs have run when an update has been left unfinished.
    fn service_until(text: &str, end: (&str, i32), programs: usize) -> (R<i32>, Vec<String>, Option<Value>) {
        let d = TempDir::new();
        let list = d.p("list.json");
        fs::write(&list, text.replace("ME", &me())).unwrap();
        let ran = std::cell::RefCell::new(vec![]);
        // the update brings the components of now
        let manifest = || {
            assert_eq!(ran.borrow().as_slice(), [UPDATE]);
            Ok(components())
        };
        let whole = || ran.borrow().len() < programs;
        let now = Finds { manifest: &manifest, installed: &|| Ok(vec![]), in_repos: &|_| true, whole: &whole };
        let rc = install(&list, &now, &mut |argv, user| {
            assert_eq!(user, me());
            assert!(begun(&list) && builds(&py::load_json(&list).unwrap()).is_empty(), "said before anything runs");
            let line = argv.join(" ");
            let rc = if line.starts_with(end.0) { end.1 } else { 0 };
            if rc == 0 && argv[0] == "labyrinth-apps" {
                set_up(&list, &argv[2..], user);
            }
            ran.borrow_mut().push(line);
            Ok(rc)
        });
        let left = sh::exists(&list).then(|| py::load_json(&list).unwrap());
        if left.is_some() {
            let about = fs::metadata(&list).unwrap();
            assert_eq!((about.uid(), about.mode() & 0o777), (py::geteuid(), 0o644), "still the user's");
        }
        (rc, ran.into_inner(), left)
    }

    const FINE: (&str, i32) = ("", 0);
    const UPDATE: &str = "pacman -Syu --noconfirm";

    #[test]
    fn the_service_updates_and_installs_and_the_list_goes() {
        // each part goes off the list with its set-up, but what is no component any more stays until the end
        for ids in [r#""steam", "heimdall""#, r#""steam", "heimdall", "gone-since""#] {
            let (rc, ran, left) = service_with(&format!(r#"{{"user": "ME", "components": [{ids}]}}"#), FINE);
            assert_eq!((rc.unwrap(), left), (0, None), "{ids}");
            assert_eq!(ran, [UPDATE, "labyrinth-apps install steam heimdall"]);
        }
    }

    #[test]
    fn nothing_is_installed_on_top_of_an_update_that_was_cut_short() {
        let list = r#"{"user": "ME", "components": ["steam", "razer"]}"#;
        // from before: not begun with, and no failed try
        let (rc, ran, left) = service_until(list, FINE, 0);
        assert_eq!((rc.unwrap(), ran.len()), (1, 0));
        assert_eq!(left.unwrap(), serde_json::json!({"user": me(), "components": ["steam", "razer"]}));
        // its own
        let (rc, ran, left) = service_until(list, FINE, 1);
        assert_eq!((rc.unwrap(), ran), (1, words(&[UPDATE])));
        let left = left.unwrap();
        assert_eq!(
            (&left["components"], &left[BUILDS], &left["failed"]),
            (&serde_json::json!(["steam", "razer"]), &serde_json::json!([]), &serde_json::json!(1))
        );
    }

    #[test]
    fn a_failed_update_or_install_keeps_the_whole_list() {
        // what failed in one part is no reason not to build another, but on an updated system only
        for (end, runs, builds) in [(("pacman", 1), 1, vec![]), (("labyrinth-apps", 7), 2, vec!["razer"])] {
            let (rc, ran, left) = service_with(r#"{"user": "ME", "components": ["steam", "razer"]}"#, end);
            let left = left.unwrap();
            assert_eq!((rc.unwrap(), ran.len()), (end.1, runs), "nothing is installed on a system that is not updated");
            assert_eq!((&left["components"], &left[BUILDS]), (&serde_json::json!(["steam", "razer"]), &serde_json::json!(builds)));
            // written down with the times before, for the session that may be over
            assert_eq!(left["failed"], 1);
            let again = service_with(&left.to_string(), end).2.unwrap();
            assert_eq!(again["failed"], 2);
            // no failure: no try more
            assert_eq!(service_with(&again.to_string(), FINE).2.unwrap()["failed"], 2);
        }
    }

    #[test]
    fn only_what_is_built_stays_and_the_system_is_updated_before_it() {
        // the list of an earlier try too, also of the program that wrote only true or false there
        for (ids, runs, builds) in [(r#""razer""#, 1, r#"["razer"]"#), (r#""steam", "razer""#, 2, "[]"), (r#""razer""#, 1, "true")] {
            let text = format!(r#"{{"user": "ME", "components": [{ids}], "begun": true, "builds": {builds}}}"#);
            let (rc, ran, left) = service_with(&text, FINE);
            let left = left.unwrap();
            assert_eq!((rc.unwrap(), ran.len()), (0, runs));
            assert_eq!((&left["components"], &left[BUILDS]), (&serde_json::json!(["razer"]), &serde_json::json!(["razer"])));
        }
    }

    #[test]
    fn what_is_set_up_goes_off_its_users_list() {
        let d = TempDir::new();
        let (list, link) = (d.p("list.json"), d.p("link.json"));
        let mine = r#"{"user": "ME", "components": ["steam", "razer"], "begun": true, "builds": ["razer"]}"#.replace("ME", &me());
        let after = |text: &str, ids: &[&str], user: &str| {
            fs::write(&list, text).unwrap();
            set_up(&list, &words(ids), user);
            sh::exists(&list).then(|| fs::read_to_string(&list).unwrap())
        };
        let left: Value = serde_json::from_str(&after(&mine, &["steam", "heimdall"], &me()).unwrap()).unwrap();
        assert_eq!(left, serde_json::json!({"user": me(), "components": ["razer"], "begun": true, "builds": ["razer"]}));
        let not_begun = after(&mine.replace("true", "false"), &["razer"], &me()).unwrap();
        assert!(not_begun.contains(r#"["steam"]"#) && not_begun.contains(r#""builds":[]"#) && !begun(&list), "{not_begun}");
        assert_eq!(after(&mine, &["steam", "razer"], &me()), None, "the last ones");
        // somebody else's groups, and parts that are not on it
        assert_eq!(after(&mine, &["steam", "razer"], "ada"), Some(mine.clone()));
        assert_eq!(after(&mine, &["heimdall"], &me()), Some(mine.clone()));
        // no list, as on nearly every system, and a link that leads somewhere else
        fs::remove_file(&list).unwrap();
        set_up(&list, &words(&["steam"]), &me());
        assert!(!sh::exists(&list));
        fs::write(d.p("other"), &mine).unwrap();
        std::os::unix::fs::symlink(d.p("other"), &link).unwrap();
        set_up(&link, &words(&["steam", "razer"]), &me());
        assert_eq!(fs::read_to_string(&link).unwrap(), mine);
    }

    #[test]
    fn only_a_lock_nobody_holds_is_removed() {
        let d = TempDir::new();
        let lock = d.p("db.lck");
        let held = fs::File::create(&lock).unwrap();
        let_go_of(&lock);
        assert!(sh::exists(&lock));
        // a linked /var/lib/pacman: the kernel knows the file by its real place
        fs::create_dir(d.p("var")).unwrap();
        std::os::unix::fs::symlink(d.p(""), d.p("var/pacman")).unwrap();
        let_go_of(&d.p("var/pacman/db.lck"));
        assert!(sh::exists(&lock));
        // the same file by another path is the same lock, and another file of that name is another system's
        let (here, me) = (Path::new("/proc/self"), py::geteuid());
        fs::create_dir(d.p("chroot")).unwrap();
        fs::hard_link(&lock, d.p("chroot/db.lck")).unwrap();
        fs::write(d.p("var/db.lck"), "").unwrap();
        for (path, its) in [("chroot/db.lck", true), ("var/db.lck", false)] {
            assert_eq!(holds(here, &fs::metadata(d.p(path)).unwrap(), 0), its, "{path}");
        }
        drop(held);
        let file = fs::metadata(&lock).unwrap();
        assert!(!holds(here, &file, 0));
        // pacman-db-upgrade makes the file and does not keep it open (none is started here: every other test's locks would be its);
        // a program that somebody else calls so is none
        for (name, upgrader, its) in [("pacman-db-upgra\n", me, true), ("pacman-db-upgra\n", me + 1, false), ("pacman\n", me, false)] {
            fs::write(d.p("comm"), name).unwrap();
            assert_eq!(holds(Path::new(&d.p("")), &file, upgrader), its, "{name} {upgrader}");
        }
        let_go_of(&lock);
        assert!(!sh::exists(&lock));
        let_go_of(&lock);
    }

    #[test]
    fn root_takes_only_the_users_own_list() {
        let d = TempDir::new();
        let (list, link) = (d.p("list.json"), d.p("link.json"));
        let put = |t: &str| fs::write(&list, t.replace("ME", &me())).unwrap();
        put(r#"{"user": "ME", "components": ["steam", "x; reboot"]}"#);
        assert_eq!(trusted(&list).unwrap_or_else(|e| panic!("{e}")).ids, ["steam"]);
        std::os::unix::fs::symlink(&list, &link).unwrap();
        assert!(trusted(&link).is_err(), "a link");
        assert!(trusted(&d.p("")).is_err(), "a folder");
        assert!(trusted(&d.p("none")).is_err());
        for bad in ["", "[1]", r#"{"components": ["steam"]}"#, r#"{"user": "no such user", "components": ["steam"]}"#] {
            put(bad);
            assert!(trusted(&list).is_err(), "{bad}");
        }
        // someone else's name in it (root's own file may name anyone)
        let other = if py::geteuid() == 0 { None } else { Some("root") };
        if let Some(other) = other {
            put(&format!(r#"{{"user": "{other}", "components": ["steam"]}}"#));
            assert!(trusted(&list).is_err_and(|e| e.contains("someone else")));
        }
        let (rc, ran, _) = service_with("[1]", FINE);
        assert!(rc.is_err() && ran.is_empty());
    }

    #[test]
    fn a_list_in_roots_folder_is_emptied() {
        use std::os::unix::fs::PermissionsExt;
        let d = TempDir::new();
        fs::create_dir(d.p("roots")).unwrap();
        let list = d.p("roots/list.json");
        fs::write(&list, "{}").unwrap();
        fs::set_permissions(d.p("roots"), fs::Permissions::from_mode(0o555)).unwrap();
        clear(&list);
        // root, as in CI's container, removes it
        assert!(!sh::non_empty(&list));
        assert_eq!(sh::exists(&list), py::geteuid() != 0);
        fs::set_permissions(d.p("roots"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(&list, "{}").unwrap();
        clear(&list);
        assert!(!sh::exists(&list));
        assert!(todo(&list, Some("ada")).unwrap().is_empty());
    }

    #[test]
    fn steam_is_in_place_with_the_proton_that_pacman_installs() {
        // pacman installs a package that provides the name, and lists it by its own
        let m = components();
        let mut there = words(&["steam", "lib32-vulkan-icd-loader", "gamemode", "mangohud", "umu-launcher"]);
        assert_eq!(apps::state(m.get("steam").unwrap(), &there).unwrap(), "partial");
        there.push("proton-cachyos-native".into());
        assert_eq!(apps::state(m.get("steam").unwrap(), &there).unwrap(), "installed");
    }

    #[test]
    fn ids_are_letters_digits_and_dashes() {
        let d = TempDir::new();
        let f = d.p("list.json");
        std::fs::write(&f, r#"{"user": "ada", "components": ["a-b", "-", "", "x_y", "é1", 5, null, "a b"]}"#).unwrap();
        assert_eq!(todo(&f, Some("ada")).unwrap(), vec!["a-b", "é1"]);
        std::fs::write(&f, r#"[1]"#).unwrap();
        assert!(todo(&f, Some("ada")).is_err(), "the script stopped on a list");
    }

    /// tests/test_install_system.py's test_the_first_login_list_is_where_labyrinth_first_components_reads_it.
    #[test]
    fn the_first_login_list_is_where_the_installer_writes_it() {
        let conf = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../profile/airootfs/usr/share/yggdrasil/integrations/labyrinth-installer.conf"
        ))
        .unwrap();
        let line = conf.lines().find(|l| l.trim_start().starts_with("first_login")).expect("first_login in labyrinth-installer.conf");
        let value = line.split_once('=').unwrap().1.split('#').next().unwrap().trim();
        let _env = crate::testutil::env_lock();
        std::env::remove_var("LABYRINTH_FIRST_COMPONENTS");
        assert_eq!(list_path(), value);
    }

    /// The installed system keeps the list's place in the packages integration too (the installer's is removed after installing),
    /// where Yggdrasil's device offers read it to leave these components to this program; and the unit starts only while it is there.
    #[test]
    fn the_device_offers_and_the_unit_know_the_list() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../profile/airootfs/usr/share/yggdrasil/integrations/");
        let value = |file: &str| {
            let conf = std::fs::read_to_string(format!("{dir}{file}")).unwrap();
            let line = conf.lines().find(|l| l.trim_start().starts_with("first_login")).expect("first_login");
            line.split_once('=').unwrap().1.split('#').next().unwrap().trim().to_string()
        };
        assert_eq!(value("labyrinth-packages.conf"), value("labyrinth-installer.conf"));
        let units = [("user/labyrinth-first-components.service", ME.to_string()), (&format!("system/{UNIT}"), format!("{ME} install"))];
        for (unit, run) in units {
            let unit = std::fs::read_to_string(format!("{}/units/{unit}", env!("CARGO_MANIFEST_DIR"))).unwrap();
            assert!(unit.contains(&format!("\nConditionFileNotEmpty={}\n", value("labyrinth-installer.conf"))), "{unit}");
            assert!(unit.contains(&format!("\nExecStart={run}\n")), "{unit}");
            // pacman lets go of its lock on SIGINT, not on SIGTERM; and a hook's program killed for its memory ends no update
            for line in ["KillSignal=SIGINT", "OOMPolicy=continue"] {
                assert_eq!(unit.lines().any(|l| l == line), run != ME, "{unit}");
            }
            // not beside the driver's own try at the start
            assert_eq!(unit.lines().any(|l| l == "After=labyrinth-hardware-setup.service"), run != ME, "{unit}");
            // the session's part asks in a desktop session only, and as long as there is one
            for line in ["PartOf=graphical-session.target", "Requisite=graphical-session.target", "After=graphical-session.target"] {
                assert_eq!(unit.lines().any(|l| l == line), run == ME, "{unit}");
            }
        }
    }
}
