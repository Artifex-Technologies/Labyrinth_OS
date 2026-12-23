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
//! The list goes when everything is in: the service removes it. The user cannot, since the folder is root's, and empties it
//! instead (`clear`); neither unit starts for an empty list. A list whose parts are all installed already, as every system
//! installed before LAB-197 has, is emptied without asking for anything, unless the service has marked it `BEGUN`: then a part's
//! setup may be missing.

use crate::apps::{self, Manifest};
use crate::kernel_modules;
use crate::package_hold;
use crate::py::{self, Crash, Value, R};
use crate::sh;
use std::fs;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::process::{Command, Stdio};
use std::time::Duration;

pub const DOC: &str = include_str!("doc/labyrinth-first-components.txt");
const PROG: &str = "labyrinth-first-components";
const ME: &str = "/usr/bin/labyrinth-first-components";
const UNIT: &str = "labyrinth-first-install.service";
const AGORA_SUDO: &str = "/usr/lib/agora/sudo";
/// In the list from when the service began with it.
const BEGUN: &str = "begun";
/// In the list the service leaves when it has done its part: what is on it still is to be built, on an updated system.
const BUILDS: &str = "builds";

pub fn list_path() -> String {
    py::env_get("LABYRINTH_FIRST_COMPONENTS", "/var/lib/labyrinth/first-login-components.json")
}

/// Where a failed install is noted for this session (the runtime folder goes at sign-out), or None without one.
fn failed_marker() -> Option<String> {
    py::env("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()).map(|d| py::join(&d, "labyrinth-first-components.failed"))
}

fn notify(title: &str, body: &str) -> R<()> {
    // no -A: notify-send would wait for an answer
    py::call(&["notify-send", "-a", "Labyrinth", "-i", "system-software-install", title, body])?;
    Ok(())
}

/// True once NetworkManager says the internet is reachable (it may still be connecting just after login).
fn online(wait: f64) -> R<bool> {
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
fn marked(path: &str, mark: &str) -> bool {
    py::load_json(path).is_ok_and(|v| v[mark] == true)
}

fn manifest() -> R<Manifest> {
    let path = apps::manifest();
    apps::load(&path).map_err(|e| match e {
        apps::LoadError::Said(e) => Crash(format!("cannot read {path}: {e}")),
        apps::LoadError::Crash(c) => c,
    })
}

/// IDS sorted by who can install them: the service, and the session (what has to be built, which root cannot). An id that is no
/// component is in neither.
fn sorted(ids: &[String], m: &Manifest, installed: &[String], in_repos: &dyn Fn(&str) -> bool) -> R<(Vec<String>, Vec<String>)> {
    let (mut service, mut session) = (vec![], vec![]);
    for id in ids.iter().filter(|i| m.get(i).is_some()) {
        let steps = apps::plan_install(std::slice::from_ref(id), m, installed, in_repos, false)?;
        let built = steps.iter().any(|(_, argv, pkgbuild)| pkgbuild.is_some() || argv[0] == "yay");
        if built { &mut session } else { &mut service }.push(id.clone());
    }
    Ok((service, session))
}

/// The list at PATH done with: removed, or emptied by the user, who owns it but not its folder.
fn clear(path: &str) {
    if fs::remove_file(path).is_err() {
        if let Err(e) = fs::write(path, "") {
            eprintln!("{PROG}: {path}: {e}");
        }
    }
}

/// The list as root takes it.
struct List {
    user: String,
    owner: (u32, u32),
    ids: Vec<String>,
}

/// The list at PATH when it is what the installer left: a file (not a link) of the user it names, or root's. The user can write
/// it; what root does with it is to install components by their ids, which the password was given for.
fn trusted(path: &str) -> Result<List, String> {
    let open = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path);
    let mut f = open.map_err(|e| e.to_string())?;
    let about = f.metadata().map_err(|e| e.to_string())?;
    let mut text = String::new();
    f.by_ref().take(64 << 10).read_to_string(&mut text).map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let user = v["user"].as_str().unwrap_or_default().to_string();
    let owner = sh::user_id(&user).ok_or(format!("no such user: {}", py::repr(&user)))?;
    if about.uid() != 0 && about.uid() != owner.0 {
        return Err(format!("it names {user} and belongs to someone else"));
    }
    let ids = ids_for(&v, Some(&user)).map_err(|c| c.0)?;
    Ok(List { user, owner, ids })
}

/// The list at PATH written again, with IDS and `BEGUN`, and BUILDS as `BUILDS`; still its user's.
fn write(path: &str, l: &List, ids: &[String], builds: bool) -> R<()> {
    let text = format!("{}\n", serde_json::json!({ "user": l.user, "components": ids, BEGUN: true, BUILDS: builds }));
    sh::replace_file(path, text.as_bytes(), 0o644, Some(l.owner)).map_err(|e| Crash(format!("{path}: {e}")))
}

/// pacman's LOCK removed when a power cut or a kill left it behind: no process has it open, as libalpm does for as long as it holds
/// it. Nothing could be installed or updated with it there.
fn let_go_of(lock: &str) {
    let processes = fs::read_dir("/proc").into_iter().flatten().flatten();
    let open = |p: fs::DirEntry| {
        let files = fs::read_dir(p.path().join("fd")).into_iter().flatten().flatten();
        files.into_iter().any(|f| fs::read_link(f.path()).is_ok_and(|to| to.as_os_str() == lock))
    };
    if sh::exists(lock) && !processes.into_iter().any(open) && fs::remove_file(lock).is_ok() {
        println!("removed {lock}, which a pacman that was ended left behind");
    }
}

/// The system as `install` finds it: each is asked after the update, which may bring another list of components.
struct Finds<'a> {
    manifest: &'a dyn Fn() -> R<Manifest>,
    installed: &'a dyn Fn() -> R<Vec<String>>,
    in_repos: &'a dyn Fn(&str) -> bool,
}

/// The service's part, as root: the system updated, and everything on the list at PATH installed that needs no build. RUN runs a
/// program for a user and gives its exit code.
fn install(path: &str, now: &Finds, run: &mut dyn FnMut(&[String], &str) -> R<i32>) -> R<i32> {
    let l = trusted(path).map_err(|e| Crash(format!("{path}: {e}")))?;
    write(path, &l, &l.ids, false)?;
    let rc = run(&["pacman", "-Syu", "--noconfirm"].map(String::from), &l.user)?;
    if rc != 0 {
        return Ok(rc);
    }
    let (parts, built) = sorted(&l.ids, &(now.manifest)()?, &(now.installed)()?, now.in_repos)?;
    if !parts.is_empty() {
        let mut argv = vec!["labyrinth-apps".to_string(), "install".into()];
        argv.extend(parts);
        let rc = run(&argv, &l.user)?;
        if rc != 0 {
            return Ok(rc);
        }
    }
    if built.is_empty() {
        fs::remove_file(path).map_err(|e| py::os_err(e, path))?;
    } else {
        write(path, &l, &built, true)?;
    }
    Ok(0)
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

/// Whether the service is at work. No answer is no end: systemctl is missing for a moment while the update replaces it.
fn at_work() -> bool {
    let said = py::run(&["systemctl", "show", "-p", "ActiveState", UNIT]).map(|r| r.stdout).unwrap_or_default();
    !["ActiveState=inactive", "ActiveState=failed"].contains(&py::strip(&said))
}

/// Said at the end when the update replaced the running kernel (kernel_modules.rs), or nothing.
fn restart_wanted() -> &'static str {
    if sh::exists(kernel_modules::REPLACED) {
        " The update brought a new kernel: please restart the computer when it suits you."
    } else {
        ""
    }
}

/// IDS could not be installed: said with WHY, and not tried again before the next sign-in.
fn failed(ids: &[String], m: &Manifest, why: &str) -> R<i32> {
    if let Some(marker) = failed_marker() {
        let _ = fs::write(marker, "");
    }
    notify(
        &format!("Could not install {}", apps::names(ids, m)?),
        &format!("{why} It will be tried again at the next sign-in; Agora can install it too.{}", restart_wanted()),
    )?;
    Ok(0)
}

/// What has to be built, installed with labyrinth-apps through Agora's password box: whether it went.
fn build(ids: &[String]) -> R<bool> {
    let log_dir = py::expanduser("~/.local/state/labyrinth");
    py::makedirs(&log_dir)?;
    let log_path = py::join(&log_dir, "first-components.log");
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

/// The session's part.
fn session() -> R<i32> {
    let list = list_path();
    let left = todo(&list, None)?;
    if left.is_empty() {
        return Ok(0);
    }
    let m = manifest()?;
    let known = |ids: Vec<String>| ids.into_iter().filter(|i| m.get(i).is_some()).collect::<Vec<String>>();
    let ids = known(left);
    let names = apps::names(&ids, &m)?;
    let journal = format!("Details: journalctl -u {UNIT}.");
    // the service may be at work since before a sign-out: then only the wait for it is left
    if !at_work() {
        let installed = apps::pacman_installed()?.unwrap_or_default();
        let mut in_place = true;
        for id in &ids {
            in_place &= apps::state(m.get(id).unwrap(), &installed)? == "installed";
        }
        if ids.is_empty() || (in_place && !marked(&list, BEGUN)) {
            clear(&list);
            return Ok(0);
        }
        if failed_marker().as_deref().is_some_and(py::exists) {
            return Ok(0); // failed earlier in this session: not again until the next login (no password box at every reconnect)
        }
        // let the desktop settle first
        std::thread::sleep(Duration::from_secs(py::env_get("LABYRINTH_FIRST_COMPONENTS_SETTLE", "15").parse().unwrap_or(15)));
        if !online(120.0)? {
            notify(
                "Optional parts not installed yet",
                "No internet connection. They will be installed when this computer is online, or get them in Agora.",
            )?;
            return Ok(0);
        }
        let what = if in_place { format!("finishing the set-up of {names}") } else { names.clone() };
        notify(
            "Installing what you chose",
            &format!(
                "Getting the system's updates and {what}. Your password is asked now. It can take a while; the top bar shows how far it \
                 is. Please leave the computer on."
            ),
        )?;
        match py::call(&["pkexec", ME, "start"])? {
            0 => {}
            // pkexec's own: the box was closed, or the password refused. Installed in Agora meanwhile: that is an answer
            126 | 127 if in_place => {
                clear(&list);
                return Ok(0);
            }
            126 | 127 => return failed(&ids, &m, "No password was given."),
            _ => return failed(&ids, &m, &journal),
        }
    }
    while at_work() {
        std::thread::sleep(Duration::from_secs(2));
    }
    // the list says how it ended (systemd forgets a unit that is over, and calls it a success when somebody stops it)
    let built = known(todo(&list, None)?);
    if !built.is_empty() {
        if !marked(&list, BUILDS) {
            return failed(&ids, &m, &journal);
        }
        notify("One more step", &format!("{} is built on this computer. Your password is asked once more.", apps::names(&built, &m)?))?;
        if !build(&built)? {
            return failed(&built, &m, "Details: ~/.local/state/labyrinth/first-components.log.");
        }
        clear(&list);
    }
    notify("Installed", &format!("{names} {} ready.{}", if ids.len() == 1 { "is" } else { "are" }, restart_wanted()))?;
    Ok(0)
}

/// A program run for USER by the service. It has no terminal: AGORA_SUDO, which nothing is run through as root, keeps
/// labyrinth-apps from having pacman ask questions, and SUDO_USER is who a component's groups are for.
fn run_for(argv: &[String], user: &str) -> R<i32> {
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
        ["start"] => py::call(&["systemctl", "start", UNIT]),
        ["install"] => {
            let_go_of(crate::rollback::PACMAN_LOCK);
            let installed = || Ok(apps::pacman_installed()?.unwrap_or_default());
            install(&list_path(), &Finds { manifest: &manifest, installed: &installed, in_repos: &apps::in_repos }, &mut run_for)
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
        let d = TempDir::new();
        let list = d.p("list.json");
        fs::write(&list, text.replace("ME", &me())).unwrap();
        let ran = std::cell::RefCell::new(vec![]);
        // the update brings the components of now
        let manifest = || {
            assert_eq!(ran.borrow().as_slice(), [UPDATE]);
            Ok(components())
        };
        let now = Finds { manifest: &manifest, installed: &|| Ok(vec![]), in_repos: &|_| true };
        let rc = install(&list, &now, &mut |argv, user| {
            assert_eq!(user, me());
            assert!(marked(&list, BEGUN) && !marked(&list, BUILDS), "said before anything runs");
            let line = argv.join(" ");
            let rc = if line.starts_with(end.0) { end.1 } else { 0 };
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
        let (rc, ran, left) = service_with(r#"{"user": "ME", "components": ["steam", "heimdall", "gone-since"]}"#, FINE);
        assert_eq!((rc.unwrap(), left), (0, None));
        assert_eq!(ran, [UPDATE, "labyrinth-apps install steam heimdall"]);
    }

    #[test]
    fn a_failed_update_or_install_keeps_the_whole_list() {
        for (end, runs) in [(("pacman", 1), 1), (("labyrinth-apps", 7), 2)] {
            let (rc, ran, left) = service_with(r#"{"user": "ME", "components": ["steam", "razer"]}"#, end);
            let left = left.unwrap();
            assert_eq!((rc.unwrap(), ran.len()), (end.1, runs), "nothing is installed on a system that is not updated");
            assert_eq!((&left["components"], &left[BUILDS]), (&serde_json::json!(["steam", "razer"]), &false.into()));
        }
    }

    #[test]
    fn only_what_is_built_stays_and_the_system_is_updated_before_it() {
        for (ids, runs) in [(r#""razer""#, 1), (r#""steam", "razer""#, 2)] {
            // the list of an earlier try too
            let (rc, ran, left) = service_with(&format!(r#"{{"user": "ME", "components": [{ids}], "builds": true}}"#), FINE);
            let left = left.unwrap();
            assert_eq!((rc.unwrap(), ran.len()), (0, runs));
            assert_eq!((&left["components"], &left[BUILDS]), (&serde_json::json!(["razer"]), &true.into()));
        }
    }

    #[test]
    fn only_a_lock_nobody_holds_is_removed() {
        let d = TempDir::new();
        let lock = d.p("db.lck");
        let held = fs::File::create(&lock).unwrap();
        let_go_of(&lock);
        assert!(sh::exists(&lock));
        drop(held);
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
        }
    }
}
