//! labyrinth-selfcheck: is the desktop in a sane state (the session against its packages' upgrades, the kernel, AppArmor, the screens
//! and the panel, the login screen, who serves notifications, Labyrinth's services, Heimdall and its file-integrity list)? Read-only.
//! The Python script of the same name with the same option (--quiet), checks, order, output and exit codes (1 on a FAIL, 2 on a
//! warning); its help text is src/doc/labyrinth-selfcheck.txt, printed by -h and --help.
//!
//! The desktop it checks is Yggdrasil on its own compositor: the session's age is the compositor's, its packages are
//! yggdrasil-compositor and yggdrasil-session-base, and the screens are the compositor's own list
//! (`yggdrasil-compositor ctl outputs`).
//!
//! Not 1:1 otherwise: a tool's output that is not UTF-8 has its bad bytes replaced (the script stopped); kernel module folders whose names
//! are not UTF-8 have their bad bytes replaced; JSON with NaN, Infinity or a lone surrogate counts as not JSON.

use crate::boot::{self, at, Loader};
use crate::boot_keeper::new_keys;
use crate::kernel_modules;
use crate::own_disk;
use crate::py::{self, Crash, Value, R};
use crate::pycompat::decimal;
use crate::rollback;
use crate::sbctl::{self, keys};
use crate::sh;
use std::os::unix::fs::MetadataExt;
use std::time::Duration;

pub const DOC: &str = include_str!("doc/labyrinth-selfcheck.txt");

mod apparmor;
mod kernel_line;
use apparmor::apparmor;
use kernel_line::kernel_line;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ok,
    Warn,
    Fail,
}

impl Status {
    fn word(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Warn => "warn",
            Status::Fail => "FAIL",
        }
    }
}

/// subprocess.run(cmd, capture_output=True, text=True, timeout=10): (exit code, standard output); (127, "") when it cannot start
/// or runs past 10 s.
fn run(cmd: &[&str]) -> (i32, String) {
    let o = py::Run { inherit_stdin: true, timeout: Some(Duration::from_secs(10)), ..Default::default() };
    match py::run_opts(cmd, o) {
        Ok(out) => (out.code, out.stdout),
        Err(_) => (127, String::new()),
    }
}

/// One field of time.strptime's "%m", "%d", "%H", "%M" or "%S" (two characters here): its value if strptime's own pattern takes
/// both characters (`first` the characters allowed first, `second` the ones allowed after each first; None: any digit), else None.
fn two(field: &str, allowed: &[(char, Option<&str>)]) -> Option<u32> {
    let mut cs = field.chars();
    let (a, b) = (cs.next()?, cs.next()?);
    for (first, second) in allowed {
        if a != *first {
            continue;
        }
        let ok = match second {
            Some(set) => set.contains(b),
            None => decimal(b).is_some(),
        };
        if ok {
            return Some(decimal(a)? * 10 + decimal(b)?);
        }
    }
    None
}

fn days_in(year: i64, month: u32) -> u32 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// time.mktime(time.strptime(stamp, "%Y-%m-%dT%H:%M:%S")) for the stamp pacman's log has (the pattern already took 4-2-2T2:2:2
/// digits): a date strptime refuses stops the program, as it stopped the script (a ValueError).
fn stamp_epoch(stamp: &str) -> R<f64> {
    let bad = || Crash(format!("ValueError: time data {} does not match format '%Y-%m-%dT%H:%M:%S'", py::repr(stamp)));
    let parts: Vec<&str> = stamp.split(['-', 'T', ':']).collect();
    let year = parts[0].chars().try_fold(0i64, |v, c| decimal(c).map(|d| v * 10 + d as i64)).ok_or_else(bad)?;
    let month = two(parts[1], &[('1', Some("012")), ('0', Some("123456789"))]).ok_or_else(bad)?;
    let day = two(parts[2], &[('3', Some("01")), ('1', None), ('2', None), ('0', Some("123456789"))]).ok_or_else(bad)?;
    let hour = two(parts[3], &[('2', Some("0123")), ('0', None), ('1', None)]).ok_or_else(bad)?;
    let min = two(parts[4], &[('0', None), ('1', None), ('2', None), ('3', None), ('4', None), ('5', None)]).ok_or_else(bad)?;
    let sec = two(parts[5], &[('6', Some("01")), ('0', None), ('1', None), ('2', None), ('3', None), ('4', None), ('5', None)])
        .ok_or_else(bad)?;
    if year == 0 {
        return Err(Crash("ValueError: year 0 is out of range".into()));
    }
    if day > days_in(year, month) {
        return Err(Crash("ValueError: day is out of range for month".into()));
    }
    Ok(py::mktime(year as i32, month as i32, day as i32, hour as i32, min as i32, sec as i32))
}

/// The stamp of a pacman log line that the script's pattern
/// `^\[(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)([+-]\d{4})\] \[ALPM\] (upgraded|installed|reinstalled) PACKAGE ` takes (\d: a decimal digit of any
/// script, as in Python), written out so the program carries no regular-expression engine.
fn log_stamp<'a>(line: &'a str, package: &str) -> Option<&'a str> {
    // one character at `at` that `want` takes, and the position after it
    fn take(line: &str, at: &mut usize, want: impl Fn(char) -> bool) -> Option<()> {
        let c = line[*at..].chars().next().filter(|&c| want(c))?;
        *at += c.len_utf8();
        Some(())
    }
    let digit = |c: char| decimal(c).is_some();
    let mut at = 0;
    take(line, &mut at, |c| c == '[')?;
    for part in ["dddd-", "dd-", "ddT", "dd:", "dd:", "dd"] {
        for p in part.chars() {
            if p == 'd' {
                take(line, &mut at, digit)?;
            } else {
                take(line, &mut at, |c| c == p)?;
            }
        }
    }
    let stamp_end = at;
    take(line, &mut at, |c| c == '+' || c == '-')?;
    for _ in 0..4 {
        take(line, &mut at, digit)?;
    }
    take(line, &mut at, |c| c == ']')?;
    let rest = line[at..].strip_prefix(" [ALPM] ")?;
    let rest = ["upgraded ", "installed ", "reinstalled "].iter().find_map(|w| rest.strip_prefix(w))?;
    rest.strip_prefix(package)?.strip_prefix(' ')?;
    Some(&line[1..stamp_end])
}

/// The script's `^\s*command\s*=\s*"(.*)"\s*$` (multi-line, \s as str.isspace()) found in a text: at a line's start, after
/// blanks (also over lines), `command`, `=` and `"`, then on that line a closing `"` with only blanks after it.
fn has_greeter_command(conf: &str) -> bool {
    let ws = |s: &str| s.len() - s.trim_start_matches(crate::pycompat::isspace).len();
    let mut start = 0;
    loop {
        let mut i = start + ws(&conf[start..]);
        let found = conf[i..].strip_prefix("command").and_then(|r| {
            i = conf.len() - r.len();
            i += ws(&conf[i..]);
            conf[i..].strip_prefix('=')
        });
        if let Some(r) = found {
            let mut j = conf.len() - r.len();
            j += ws(&conf[j..]);
            if let Some(r) = conf[j..].strip_prefix('"') {
                let line = r.split('\n').next().unwrap_or("");
                if crate::pycompat::rstrip(line).ends_with('"') {
                    return true;
                }
            }
        }
        match conf[start..].find('\n') {
            Some(k) => start += k + 1,
            None => return false,
        }
    }
}

/// When pacman last installed or upgraded `package` (epoch seconds), or None.
pub fn last_upgrade_epoch(package: &str, log: &str) -> R<Option<f64>> {
    let text = match py::read_text_lossy(log) {
        Ok(t) => t,
        Err(_) => return Ok(None),
    };
    let mut best = None;
    for line in py::lines(&text) {
        if let Some(stamp) = log_stamp(line, package) {
            best = Some(stamp_epoch(stamp)?);
        }
    }
    Ok(best)
}

/// When the first process named `name` started (its /proc folder's time), or None.
fn process_start_epoch(name: &str) -> Option<f64> {
    let m = std::fs::metadata(format!("/proc/{}", sh::named(name).first()?)).ok()?;
    Some(m.mtime() as f64 + m.mtime_nsec() as f64 * 1e-9)
}

/// The program started before its package was upgraded (more than `slack` seconds before).
pub fn stale_session(started: Option<f64>, upgraded: Option<f64>, slack: f64) -> bool {
    matches!((started, upgraded), (Some(s), Some(u)) if s + slack < u)
}

/// A version's parts for sorting: its runs of digits as numbers, the rest as text (so 7.10 comes after 7.9).
fn version_key(v: &str) -> Vec<(String, u128)> {
    let mut out = vec![];
    let mut text = String::new();
    let mut chars = v.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() {
            let mut n: u128 = c.to_digit(10).unwrap() as u128;
            while let Some(d) = chars.peek().and_then(|d| d.to_digit(10).filter(|_| d.is_ascii_digit())) {
                n = n.saturating_mul(10).saturating_add(d as u128);
                chars.next();
            }
            out.push((std::mem::take(&mut text), n));
        } else {
            text.push(c);
        }
    }
    out.push((text, 0));
    out
}

/// Kernel module folders sorted by version (numbers compared as numbers).
pub fn version_sorted(mut names: Vec<String>) -> Vec<String> {
    names.sort_by(|a, b| version_key(a).cmp(&version_key(b)).then_with(|| a.cmp(b)));
    names
}

/// The kernels installed at ROOT, by their folders in /usr/lib/modules, sorted by version: not what stays there of one that an
/// update replaced, until the restart (`kernel_modules::replaced`).
pub fn installed_kernels(root: &str) -> R<Vec<String>> {
    let base = at(root, "/usr/lib/modules");
    if !py::isdir(&base) {
        return Ok(vec![]);
    }
    let rd = std::fs::read_dir(&base).map_err(|e| py::os_err(e, &base))?;
    let mut names = vec![];
    for e in rd {
        let name = e.map_err(|e| py::os_err(e, &base))?.file_name();
        if !kernel_modules::replaced(root, &name) {
            names.push(name.to_string_lossy().into_owned());
        }
    }
    Ok(version_sorted(names))
}

/// The check of the running kernel REL (`uname -r`) against those installed at ROOT, the ones of its flavour (its name's last
/// part) when there are any.
fn kernel(root: &str, rel: &str) -> R<(Status, &'static str, String)> {
    let installed = installed_kernels(root)?;
    let flavour = rel.rsplit('-').next().unwrap_or("");
    let same: Vec<String> = installed.iter().filter(|m| m.ends_with(flavour)).cloned().collect();
    let shown = if same.is_empty() { &installed } else { &same };
    Ok(match shown.last() {
        Some(_) if !installed.iter().any(|m| m == rel) => (
            Status::Warn,
            "running kernel isn't installed anymore",
            format!("running {rel}; installed: {}. Restart your computer.", shown.join(", ")),
        ),
        Some(newest) if newest != rel => (
            Status::Warn,
            "a newer kernel is installed",
            format!(
                "running {rel}, installed {newest}. Restart your computer when it suits \
                                                                   you."
            ),
        ),
        _ => (Status::Ok, "kernel", rel.to_string()),
    })
}

/// The check of the Secure Boot keys of the system at ROOT; None: it never had any, or it is an older version from the boot menu, which has
/// none of them (they are in no snapshot). (GRUB's own files are on /boot, and the installer has
/// sbctl sign them there.)
fn secure_boot_keys(root: &str, own: own_disk::Find) -> Option<(Status, String)> {
    if kernel_line::older(root, &std::fs::read_to_string(at(root, "/proc/cmdline")).unwrap_or_default()) {
        return None;
    }
    if let Some(why) = keys::trouble(root) {
        return Some((Status::Warn, why + &new_keys::open(root)));
    }
    if !keys::there(&at(root, keys::DIR)) {
        return None;
    }
    if Loader::of(root) != Loader::SystemdBoot {
        return Some((Status::Ok, keys::DIR.to_string()));
    }
    let mut said = vec![];
    // (the next start gives the firmware the keys; where none does, the one command does all that there is to do)
    let waits = new_keys::waits(root);
    let change = format!("{} labyrinth-boot-keeper new-keys", sh::AS_ROOT);
    if boot::setup_mode(root) && !waits {
        let what = "the firmware has no Secure Boot keys (it's in setup mode), so your computer starts anything, even if someone else has \
             changed it";
        // (`new-keys` changes only keys that are files)
        let how = match keys::elsewhere(&at(root, keys::DIR)) {
            true => format!("To give it this system's keys: {}", new_keys::enroll_these()),
            false => format!("To make new keys and give them to it: {change}"),
        };
        return Some((Status::Warn, format!("{what}. {how}")));
    }
    if keys::not_taken(root) && !waits {
        let what = "the firmware has different keys from the new ones that were made for Secure Boot, so this system can't start while \
                    Secure Boot is on";
        return Some((
            Status::Warn,
            format!("{what}. Clear the keys in the firmware's settings, start this system, and then run: {change}"),
        ));
    }
    // (`bootctl` leaves one of the same version there, whoever has signed it)
    let first = format!("{}/EFI/systemd/systemd-bootx64.efi", boot::esp(root));
    // (without root nobody knows whose signature it is)
    if sbctl::certificate(root).is_some() && boot::pe::whole(&at(root, &first)) && !sbctl::signed(root, &at(root, &first)) {
        let again = format!("{} bootctl install --variables=no", sh::AS_ROOT);
        said.push(format!(
            "{first} isn't signed with the current keys, so nothing starts once the firmware has only those. To install it again: {again}"
        ));
    }
    let outside = keys::outside(&std::fs::read_to_string(at(root, sbctl::FILES_JSON)).unwrap_or_default());
    if !outside.is_empty() {
        let what = "sbctl signs whatever it finds on /boot or /efi, where any other system on your computer can put its own programs";
        let out = format!("To remove a file from its list: {} sbctl remove-file FILE", sh::AS_ROOT);
        said.push(format!("{what}: {}. {out}", outside.join(", ")));
    }
    if boot::starts_unsigned(root) && keys::in_firmware(root) == Some(true) {
        said.push(switched_off(root, own));
    }
    Some(if said.is_empty() { (Status::Ok, keys::DIR.to_string()) } else { (Status::Warn, said.join(". ")) })
}

/// The same as the one thing that is looked at.
fn secure_boot_alone(root: &str, own: own_disk::Find) -> (Status, String, String) {
    let none = || (Status::Ok, "nothing to check: Secure Boot wasn't set up, or you're using a restore point".into());
    let (status, said) = secure_boot_keys(root, own).unwrap_or_else(none);
    (status, "Secure Boot keys".into(), said)
}

/// What is said of the system at ROOT, whose keys the firmware has, when Secure Boot was off at the start. That may be on purpose, and the
/// USB stick needs it so. Or the firmware got the keys only in this start: its variable is from before that. Nobody is to switch it on for
/// a system that does not start then, and only root can see that.
fn switched_off(root: &str, own: own_disk::Find) -> String {
    let what = "Secure Boot is set up but was off when this system started, so your computer starts anything, even if someone else has \
                changed it. That's fine if you want it off, or if the firmware only just got its keys (then restart your computer)";
    let on = "turn it on in the firmware's settings";
    let how = match sbctl::certificate(root).map(|_| new_keys::starts_with_secure_boot(root, root, own)) {
        None => format!(
            "Otherwise, before you {on}, check that everything this system starts with is signed: {} labyrinth-selfcheck --secure-boot",
            sh::AS_ROOT
        ),
        Some(Ok(others)) if others.is_empty() => format!("Otherwise {on}: everything this system starts with is signed"),
        Some(Ok(others)) => format!(
            "Otherwise {on}: everything this system starts with is signed. Anything else on the EFI partition ({}) then starts only if \
             the firmware has the key that signed it",
            others.join(", ")
        ),
        Some(Err(why)) => format!("Don't {on} yet: {why}"),
    };
    format!("{what}. {how}")
}

/// What the system at ROOT goes by and does not have (`rollback::lacks`), and the command that moves it back. Only of the system that
/// starts (@): an older version from the boot menu has neither, nor has one that a rollback has set aside until the restart.
fn left_behind(root: &str) -> Option<(Status, String)> {
    let mounts = std::fs::read_to_string(at(root, "/proc/self/mountinfo")).unwrap_or_default();
    // (ID, parent, device, the folder of the file system, where it is; the last one is on top of the others)
    let of_root = mounts.lines().rfind(|l| l.split(' ').nth(4) == Some("/"));
    if of_root.and_then(|l| l.split(' ').nth(3)) != Some("/@") {
        return None;
    }
    // (the top folder of a subvolume has the same number in each of them)
    let is_subvol = |p: &str| std::fs::metadata(p).is_ok_and(|m| m.is_dir() && m.ino() == 256);
    let lacks: Vec<&str> = rollback::lacks(root, &is_subvol).into_iter().map(|(_, what)| what).collect();
    let what = lacks.join(" and no ");
    (!lacks.is_empty()).then(|| {
        (
            Status::Warn,
            format!("this system has no {what}. If a rollback left that in another system, this moves it back: {}", rollback::FINISH),
        )
    })
}

/// What is wrong with the login screen, or None. `display_manager` is where display-manager.service points (empty when it
/// points nowhere), `greetd_config` the text of /etc/greetd/config.toml.
pub fn login_screen_problem(display_manager: &str, greetd_config: &str) -> Option<String> {
    if display_manager.is_empty() {
        return Some("no login screen is turned on. To turn it on: sudo systemctl enable greetd".into());
    }
    let base = py::basename(display_manager);
    if base != "greetd.service" {
        return Some(format!("the login screen is {base}, not greetd. To change it: sudo systemctl enable -f greetd"));
    }
    if !has_greeter_command(greetd_config) {
        return Some("/etc/greetd/config.toml has no greeter command".into());
    }
    None
}

/// What greetd's config runs to start the greeter in cage with the system's keyboard layout (package yggdrasil-lock;
/// profile/airootfs/etc/greetd/config.toml since YGG-493).
const GREETER_CAGE: &str = "/usr/lib/yggdrasil/greeter-cage";

/// The command of greetd's config's `[default_session]` table (what greetd runs for the login screen), its escapes left as
/// written, or None: the table's `command = "..."` (or `'...'`) line, as greetd's configs write it.
fn default_session_command(conf: &str) -> Option<&str> {
    let mut table = "";
    for line in conf.lines() {
        let line = line.trim();
        if let Some(header) = line.strip_prefix('[') {
            table = header.split(']').next().unwrap_or("").trim();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        if table != "default_session" || key.trim() != "command" {
            continue;
        }
        let value = value.trim_start();
        if let Some(literal) = value.strip_prefix('\'') {
            return literal.split_once('\'').map(|(s, _)| s);
        }
        let basic = value.strip_prefix('"')?;
        let mut escaped = false;
        for (i, c) in basic.char_indices() {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => return Some(&basic[..i]),
                _ => {}
            }
        }
        return None;
    }
    None
}

/// The login screen's program that is not installed (`exists` asks), as the check's detail; None when none is missing. The
/// greeter always; greeter-cage only when `greetd_config` (the text of /etc/greetd/config.toml) starts the login screen with
/// it. That file is not packaged (profile/not-packaged.txt): a system installed before YGG-493 keeps its
/// `cage -s -- /usr/bin/yggdrasil-greeter`, which needs only the greeter, whether or not its yggdrasil-lock has greeter-cage yet.
pub fn missing_greeter_program(greetd_config: &str, exists: impl Fn(&str) -> bool) -> Option<String> {
    let missing = if !exists("/usr/bin/yggdrasil-greeter") {
        "yggdrasil-greeter"
    } else if default_session_command(greetd_config).is_some_and(|c| c.contains(GREETER_CAGE)) && !exists(GREETER_CAGE) {
        GREETER_CAGE
    } else {
        return None;
    };
    Some(format!("{missing} isn't installed (package yggdrasil-lock)"))
}

/// The checks in order: (status, name, detail).
pub fn checks() -> R<Vec<(Status, String, String)>> {
    let (ok, warn, fail) = (Status::Ok, Status::Warn, Status::Fail);
    let mut out: Vec<(Status, String, String)> = vec![];
    let mut add = |s: Status, name: &str, detail: &str| out.push((s, name.to_string(), detail.to_string()));
    let log = "/var/log/pacman.log";

    // the session predates an upgrade of the compositor or of Yggdrasil's own pieces
    // (a process name is at most 15 letters: the compositor and the session's start both read "yggdrasil-compo")
    let started = process_start_epoch("yggdrasil-compo");
    let mut stale = vec![];
    for pkg in ["yggdrasil-compositor", "yggdrasil-session-base", "yggdrasil-lock", "yggdrasil-panel"] {
        if stale_session(started, last_upgrade_epoch(pkg, log)?, 60.0) {
            stale.push(pkg);
        }
    }
    if !stale.is_empty() {
        add(
            warn,
            "your session is older than its packages",
            &format!("{} updated after the session started. Log out and sign in again soon, or restart.", stale.join(", ")),
        );
    } else if started.is_none() {
        add(warn, "the compositor", "Yggdrasil's compositor isn't running (run this in the desktop)");
    } else {
        add(ok, "session matches the installed packages", "");
    }

    // kernel
    let (status, name, detail) = kernel("", &kernel_modules::release().to_string_lossy())?;
    add(status, name, &detail);
    let (status, detail) = apparmor("/sys");
    add(status, "AppArmor", &detail);
    if let Some((status, detail)) = kernel_line("") {
        add(status, "the kernel's command line", &detail);
    }
    if let Some((status, detail)) = secure_boot_keys("", own_disk::look) {
        add(status, "Secure Boot keys", &detail);
    }
    if let Some((status, detail)) = left_behind("") {
        add(status, "what a rollback moves", &detail);
    }

    if let Some((status, detail)) = clock(&run(&["timedatectl", "show", "-p", "NTP"]).1) {
        add(status, "the clock", detail);
    }

    // screens and the panel
    let (_, listed) = run(&["yggdrasil-compositor", "ctl", "outputs"]);
    let outs = screens(&listed);
    if outs.is_empty() {
        let started_true = started.map(|s| s != 0.0).unwrap_or(false);
        add(if started_true { fail } else { warn }, "no screen reported by the compositor", "yggdrasil-compositor ctl outputs listed none");
    } else {
        add(ok, "screens", &outs.join(", "));
    }
    let panel = !sh::named("yggdrasil-panel").is_empty();
    add(if panel { ok } else { fail }, "yggdrasil-panel running", if panel { "" } else { "log out and sign in again to start it" });

    // the login screen (a broken one blocks every login)
    let dmf = "/etc/systemd/system/display-manager.service";
    let dm = if py::lexists(dmf) { py::realpath(dmf) } else { String::new() };
    let conf = match py::read_text("/etc/greetd/config.toml") {
        Result::Ok(t) => t,
        Err(py::ReadError::Os(_)) => String::new(),
        Err(e) => return Err(Crash(e.message("/etc/greetd/config.toml"))),
    };
    let bad = login_screen_problem(&dm, &conf).or_else(|| missing_greeter_program(&conf, |p| py::exists(p)));
    match &bad {
        Some(b) => add(fail, "login screen", b),
        None => add(ok, "login screen", "greetd"),
    }

    // notification service owner
    let (_, o) = run(&["busctl", "--user", "list", "--no-legend"]);
    let mut owner = vec![];
    for l in py::splitlines(&o) {
        if l.starts_with("org.freedesktop.Notifications ") {
            match py::split(l).get(2) {
                Some(w) => owner.push(w.to_string()),
                None => return Err(Crash("IndexError: list index out of range".into())),
            }
        }
    }
    match owner.first() {
        Some(w) if w == "yggdrasil-panel" => add(ok, "the Labyrinth panel shows notifications", ""),
        Some(w) => add(
            warn,
            &format!("{w} shows notifications, not the Labyrinth panel"),
            "stop it (systemctl --user stop mako) and the panel takes over within 10 seconds",
        ),
        None => add(warn, "nothing shows notifications", "restart the panel"),
    }

    // services
    for unit in ["ollama", "limbo", "heimdall", "sarina-service", "yggdrasil-powerlimit"] {
        let svc = format!("{unit}.service");
        let (_, st) = run(&["systemctl", "is-active", &svc]);
        let st = py::strip(&st);
        if st == "active" {
            add(ok, unit, "");
        } else if run(&["systemctl", "cat", &svc]).0 != 0 {
            add(ok, unit, "not installed here");
        } else {
            add(warn, unit, &format!("is {}", if st.is_empty() { "unknown" } else { st }));
        }
    }
    let (_, failed) = run(&["systemctl", "--failed", "--no-legend", "--plain"]);
    let names: Vec<&str> = py::splitlines(&failed).into_iter().filter(|l| !py::strip(l).is_empty()).map(|l| py::split(l)[0]).collect();
    if names.is_empty() {
        add(ok, "no failed system units", "");
    } else {
        add(warn, "failed units", &names.join(", "));
    }

    // heimdall
    let (_, body) = run(&["curl", "-s", "-m", "3", "http://127.0.0.1:8930/healthz"]);
    let answers = body.contains("ok");
    add(if answers { ok } else { warn }, "connection to Heimdall", if answers { "" } else { "no answer on 127.0.0.1:8930" });
    if let Some(fim) = fim_paths("/etc/heimdall/config.json")? {
        let (_, foreign) = run(&["pacman", "-Qmq"]);
        let mut missing = vec![];
        for pkg in py::split(&foreign) {
            if let Some(stem) = pkg.strip_suffix("craft-bin") {
                let exe = format!("/usr/bin/{stem}craft");
                if py::exists(&exe) && !fim.contains(&exe) {
                    missing.push(exe);
                }
            }
        }
        if missing.is_empty() {
            add(ok, "the AUR apps' programs are in Heimdall's file-integrity list", "");
        } else {
            add(warn, "not in Heimdall's file-integrity list", &missing.join(", "));
        }
    }
    Ok(out)
}

/// Whether a time service runs that sets the clock over the network, from what timedatectl shows; None when it does not say. (Not its
/// NTPSynchronized: that stays "yes" for hours after the service was switched off.) Off is a warning and never changed: it may be a choice.
fn clock(shown: &str) -> Option<(Status, &'static str)> {
    match shown.trim() {
        "NTP=yes" => Some((Status::Ok, "set over the network")),
        "NTP=no" => Some((
            Status::Warn,
            "isn't set over the network. If it goes wrong, updates and web pages fail. To turn this on: Settings > General > Date & Time \
             > \"Set time automatically\", or: timedatectl set-ntp true",
        )),
        _ => None,
    }
}

/// The screens the compositor listed (`ctl outputs`: `NAME WxH scale=S at=X,Y logical=WxH`, then ` power=off` for one asleep
/// and ` disabled` for one switched off), as "NAME WxH"; one switched off is left out, and anything that is no such line.
fn screens(listed: &str) -> Vec<String> {
    listed
        .lines()
        .filter(|l| !l.split(' ').any(|w| w == "disabled"))
        .filter_map(|l| {
            let mut w = l.split(' ');
            let (name, size) = (w.next()?, w.next()?);
            let (x, y) = size.split_once('x')?;
            let numbers = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
            (w.next().is_some_and(|s| s.starts_with("scale=")) && numbers(x) && numbers(y)).then(|| format!("{name} {size}"))
        })
        .collect()
}

/// The paths in Heimdall's file-integrity list ("fim_paths"), as a set of text (what else a set could hold never equals a path);
/// None when the file is missing or not JSON.
fn fim_paths(path: &str) -> R<Option<Vec<String>>> {
    let v = match py::load_json(path) {
        Result::Ok(v) => v,
        Err(_) => return Ok(None),
    };
    let m = match v {
        Value::Object(m) => m,
        _ => return Err(Crash("AttributeError: object has no attribute 'get'".into())),
    };
    let items: Vec<Value> = match m.get("fim_paths") {
        None => vec![],
        Some(Value::Array(a)) => a.clone(),
        Some(Value::String(s)) => s.chars().map(|c| Value::String(c.to_string())).collect(),
        Some(Value::Object(o)) => o.keys().map(|k| Value::String(k.clone())).collect(),
        Some(_) => return Err(Crash("TypeError: object is not iterable".into())),
    };
    let mut out = vec![];
    for x in items {
        match x {
            Value::String(s) => out.push(s),
            Value::Array(_) | Value::Object(_) => return Err(Crash("TypeError: unhashable type".into())),
            _ => {}
        }
    }
    Ok(Some(out))
}

/// The exit status: 1 when anything failed, else 2 when anything warned, else 0.
pub fn worst(results: &[(Status, String, String)]) -> i32 {
    if results.iter().any(|r| r.0 == Status::Fail) {
        1
    } else if results.iter().any(|r| r.0 == Status::Warn) {
        2
    } else {
        0
    }
}

/// What a fix did, or why it did not; the exit code.
fn told(done: Result<String, String>) -> i32 {
    match done {
        Result::Ok(done) => {
            println!("{done}");
            0
        }
        Err(why) => {
            eprintln!("labyrinth-selfcheck: {why}");
            1
        }
    }
}

pub fn main(argv: &[String]) -> i32 {
    if argv.iter().skip(1).any(|a| a == "-h" || a == "--help") {
        print!("{DOC}");
        return 0;
    }
    if argv.iter().skip(1).any(|a| a == "--fix-apparmor") {
        return apparmor::fix_main();
    }
    if argv.iter().skip(1).any(|a| a == "--fix-kernel-line") {
        return kernel_line::fix_main();
    }
    let quiet = argv.iter().skip(1).any(|a| a == "--quiet");
    // (as root the other checks would look for root's own desktop)
    let all = !argv.iter().skip(1).any(|a| a == "--secure-boot");
    let results = match if all { checks() } else { Result::Ok(vec![secure_boot_alone("", own_disk::look)]) } {
        Result::Ok(r) => r,
        Err(c) => return py::crashed("labyrinth-selfcheck", &c),
    };
    let mut text = String::new();
    for (status, name, detail) in &results {
        if quiet && *status == Status::Ok {
            continue;
        }
        let detail = if detail.is_empty() { String::new() } else { format!(": {detail}") };
        text.push_str(&format!("{:<5} {name}{detail}\n", status.word()));
    }
    let w = worst(&results);
    if all && !quiet && w == 0 {
        text.push_str("everything looks fine\n");
    }
    use std::io::Write;
    let _ = std::io::stdout().write_all(text.as_bytes());
    w
}

#[cfg(test)]
mod tests {
    //! tests/test_labyrinth_selfcheck.py, carried over, and the two fixes of 2026-11-11.
    use super::*;
    use crate::testutil::{env_lock, TempDir};
    use std::os::unix::fs::PermissionsExt;

    const LOG: &str = "[2026-10-14T10:00:00-0600] [ALPM] installed mesa (0.56.1-1)
[2026-10-16T06:32:12-0600] [ALPM] upgraded mesa (0.56.1-1 -> 0.56.2-1)
[2026-10-16T06:32:12-0600] [ALPM] upgraded yggdrasil-lock (0.1.0-1 -> 0.1.0-2)
[2026-10-16T07:00:00-0600] [ALPM] upgraded mesa-extra (1 -> 2)
";

    #[test]
    fn last_upgrade_picks_the_latest_and_only_that_package() {
        let _e = env_lock();
        let d = TempDir::new();
        let f = d.p("pacman.log");
        std::fs::write(&f, LOG).unwrap();
        let want = py::mktime(2026, 10, 16, 6, 32, 12);
        assert_eq!(last_upgrade_epoch("mesa", &f).unwrap(), Some(want)); // not mesa-extra, not the older install
        assert_eq!(last_upgrade_epoch("nothing", &f).unwrap(), None);
        assert_eq!(last_upgrade_epoch("mesa", "/nonexistent").unwrap(), None);
    }

    #[test]
    fn a_date_strptime_refuses_stops_as_the_script_did() {
        let d = TempDir::new();
        let f = d.p("pacman.log");
        std::fs::write(&f, "[2026-02-30T10:00:00-0600] [ALPM] installed x (1)\n").unwrap();
        assert!(last_upgrade_epoch("x", &f).is_err());
        std::fs::write(&f, "[2026-13-01T10:00:00-0600] [ALPM] installed x (1)\n").unwrap();
        assert!(last_upgrade_epoch("x", &f).is_err());
        std::fs::write(&f, "[2028-02-29T23:59:61-0600] [ALPM] installed x (1)\n").unwrap();
        assert!(last_upgrade_epoch("x", &f).unwrap().is_some());
    }

    #[test]
    fn stale_session_() {
        assert!(stale_session(Some(1000.0), Some(5000.0), 60.0));
        assert!(!stale_session(Some(5000.0), Some(1000.0), 60.0)); // started after the upgrade
        assert!(!stale_session(Some(4990.0), Some(5000.0), 60.0)); // within the slack
        assert!(!stale_session(None, Some(5000.0), 60.0));
        assert!(!stale_session(Some(1000.0), None, 60.0));
    }

    #[test]
    fn a_clock_nobody_sets() {
        let (status, detail) = clock("NTP=no\n").unwrap();
        assert_eq!(status, Status::Warn);
        assert!(detail.contains("Settings > General > Date & Time") && detail.ends_with("or: timedatectl set-ntp true"), "{detail}");
        assert_eq!(clock("NTP=yes\n").unwrap().0, Status::Ok);
        assert_eq!(clock(""), None, "no timedatectl, no answer");
    }

    #[test]
    fn the_screens_the_compositor_lists() {
        let out = "DP-1 3440x1440 scale=1 at=0,0 logical=3440x1440\nHDMI-A-1 1920x1080 scale=1.5 at=3440,0 logical=1280x720 power=off\n\
                   eDP-1 1920x1200 scale=1.5 at=0,0 logical=1280x800 disabled\n\nnot a line of it\n";
        assert_eq!(screens(out), ["DP-1 3440x1440", "HDMI-A-1 1920x1080"], "one switched off is no screen; one asleep is");
        assert!(screens("").is_empty());
        assert!(screens("yggdrasil-compositor ctl: no compositor found").is_empty());
    }

    #[test]
    fn login_screen() {
        let conf = "vt = 7\n[default_session]\ncommand = \"/usr/lib/yggdrasil/greeter-cage\"\nuser = \"greeter\"\n";
        assert_eq!(login_screen_problem("/usr/lib/systemd/system/greetd.service", conf), None);
        assert!(login_screen_problem("", conf).unwrap().contains("enable"));
        assert!(login_screen_problem("/usr/lib/systemd/system/lightdm.service", conf).unwrap().contains("lightdm.service"));
        assert!(login_screen_problem("/usr/lib/systemd/system/greetd.service", "vt = 7\n").unwrap().contains("no greeter"));
    }

    /// greetd's config as the ISO writes it since YGG-493 (profile/airootfs/etc/greetd/config.toml), shortened.
    const THROUGH_GREETER_CAGE: &str = "[terminal]\nvt = 7\n\n[default_session]\n# what greeter-cage does\ncommand = \"sh -c 'printf \
        \\\"\\\\033[2J\\\"; /usr/lib/yggdrasil/greeter-cage >/dev/null 2>&1; s=$?; exit $s'\"\nuser = \"greeter\"\n";
    /// The same from before YGG-493, as installs keep it (the file is not packaged).
    const CAGE_ITSELF: &str = "[terminal]\nvt = 7\n\n[default_session]\ncommand = \"sh -c 'printf \\\"\\\\033[2J\\\"; cage -s -- \
        /usr/bin/yggdrasil-greeter >/dev/null 2>&1; s=$?; exit $s'\"\nuser = \"greeter\"\n";

    #[test]
    fn the_login_screens_programs() {
        let no_greeter_cage = |p: &str| p != "/usr/lib/yggdrasil/greeter-cage";
        // the config starts the greeter through greeter-cage: a yggdrasil-lock from before it has the greeter and no way to start it
        assert_eq!(
            missing_greeter_program(THROUGH_GREETER_CAGE, no_greeter_cage).unwrap(),
            "/usr/lib/yggdrasil/greeter-cage isn't installed (package yggdrasil-lock)"
        );
        // an install's own config from before YGG-493 starts cage itself and needs only the greeter
        assert_eq!(missing_greeter_program(CAGE_ITSELF, no_greeter_cage), None);
        assert_eq!(missing_greeter_program(THROUGH_GREETER_CAGE, |_| true), None);
        assert_eq!(missing_greeter_program(CAGE_ITSELF, |_| true), None);
        // the greeter is always needed
        for conf in [THROUGH_GREETER_CAGE, CAGE_ITSELF, ""] {
            assert_eq!(
                missing_greeter_program(conf, |p| p != "/usr/bin/yggdrasil-greeter").unwrap(),
                "yggdrasil-greeter isn't installed (package yggdrasil-lock)"
            );
        }
    }

    #[test]
    fn the_default_sessions_command() {
        // to its closing quote, not an escaped one inside it
        let command = "sh -c 'printf \\\"\\\\033[2J\\\"; /usr/lib/yggdrasil/greeter-cage >/dev/null 2>&1; s=$?; exit $s'";
        assert_eq!(default_session_command(THROUGH_GREETER_CAGE), Some(command));
        assert!(default_session_command(CAGE_ITSELF).unwrap().contains("; cage -s -- /usr/bin/yggdrasil-greeter >"));
        assert_eq!(default_session_command("[default_session]\ncommand='a \"b\"' # c\n"), Some("a \"b\""));
        // only that table's command: not a comment that names greeter-cage, not the live medium's [initial_session]
        let conf = "[default_session]\n# command = \"/usr/lib/yggdrasil/greeter-cage\"\ncommand = \"cage -s -- x\"\n\
                    [initial_session]\ncommand = \"/usr/lib/yggdrasil/greeter-cage\"\n";
        assert_eq!(default_session_command(conf), Some("cage -s -- x"));
        assert_eq!(default_session_command("[initial_session]\ncommand = \"x\"\n"), None);
        assert_eq!(default_session_command("command = \"x\"\n[default_session]\nuser = \"greeter\"\n"), None);
        assert_eq!(default_session_command("[default_session]\ncommand = \"x\n"), None, "no closing quote");
    }

    #[test]
    fn the_patterns_written_out() {
        assert!(has_greeter_command("command\n=\n\"x\"\n"));
        assert!(has_greeter_command("command = \"a\"b\"  \r\n"));
        assert!(!has_greeter_command("command = \"x\" # c\n"));
        assert!(!has_greeter_command("  xcommand = \"x\"\n"));
        assert_eq!(log_stamp("[2026-10-16T06:32:12-0600] [ALPM] upgraded mesa (1)\n", "mesa"), Some("2026-10-16T06:32:12"));
        assert_eq!(log_stamp("[2026-10-16T06:32:12-0600] [ALPM] upgraded mesa-extra (1)\n", "mesa"), None);
        assert_eq!(log_stamp("[2026-10-16T06:32:12-0600] [ALPM] removed mesa (1)\n", "mesa"), None);
    }

    /// Fixed 2026-11-11: kernel versions were sorted as text, so a leftover 7.9 module folder counted as newer than a running 7.10.
    #[test]
    fn kernels_sort_by_version() {
        let v = version_sorted(vec!["7.9.2-1-cachyos".into(), "7.10.0-1-cachyos".into(), "7.10.0-2-cachyos".into()]);
        assert_eq!(v, vec!["7.9.2-1-cachyos", "7.10.0-1-cachyos", "7.10.0-2-cachyos"]);
    }

    #[test]
    fn the_running_kernel_against_the_installed_ones() {
        use std::os::unix::ffi::OsStrExt;
        let d = TempDir::new();
        let root = d.p("root");
        let modules = |v: &str| format!("{root}/usr/lib/modules/{v}");
        let check = |running: &str| -> (&'static str, String) {
            let (status, name, detail) = kernel(&root, running).unwrap();
            assert_eq!(status == Status::Ok, name == "kernel", "{detail}");
            (name, detail)
        };
        let install = |base: &str, v: &str| {
            crate::boot::test_system(&root, "labyrinth", &[(base, v)]);
            crate::boot::test_installed(&root, base, v);
            std::fs::write(modules(v) + "/modules.order", "").unwrap();
        };
        let (old, new, lts) = ("7.3.9-1-cachyos", "7.3.10-1-cachyos", "6.18.68-1-cachyos-lts");
        assert_eq!(check(old), ("kernel", old.into()), "nothing to compare it with");
        install("linux-cachyos", old);
        install("linux-cachyos-lts", lts);
        assert_eq!(check(old), ("kernel", old.into()), "another kernel is not a newer one");
        assert_eq!(check(lts), ("kernel", lts.into()));
        // a second package with a newer one, both installed
        install("linux-cachyos-next", new);
        assert_eq!(
            check(old),
            (
                "a newer kernel is installed",
                format!(
                    "running {old}, installed {new}. Restart your computer when it \
                                                                        suits you."
                )
            )
        );
        // an update: Arch's kernel-modules-hook put the old folder back whole
        std::fs::remove_dir_all(format!("{root}/var/lib/pacman/local/linux-cachyos-{old}")).unwrap();
        install("linux-cachyos", new);
        let gone = ("running kernel isn't installed anymore", format!("running {old}; installed: {new}. Restart your computer."));
        assert_eq!(check(old), gone);
        assert_eq!(check(new), ("kernel", new.into()), "the old folder is no kernel for the new one either");
        // or labyrinth-kernel-modules kept its modules
        std::fs::remove_dir_all(modules(old)).unwrap();
        std::fs::create_dir_all(modules(old) + "/labyrinth-kept/kernel").unwrap();
        std::fs::write(modules(old) + "/modules.dep", "").unwrap();
        assert_eq!(check(old), gone);
        // removed on purpose, with no other kernel of its kind
        std::fs::remove_dir_all(modules(new)).unwrap();
        let detail = format!("running {old}; installed: {lts}. Restart your computer.");
        assert_eq!(check(old), ("running kernel isn't installed anymore", detail));
        // a folder whose name is not UTF-8 is looked at under its own name
        let odd = std::path::Path::new(&modules("")).join(std::ffi::OsStr::from_bytes(b"7.4-\xff"));
        std::fs::create_dir_all(&odd).unwrap();
        std::fs::write(odd.join("modules.order"), "").unwrap();
        assert_eq!(installed_kernels(&root).unwrap(), [lts, "7.4-\u{fffd}"]);
    }

    #[test]
    fn what_a_rollback_left_behind_is_said_with_the_command() {
        let t = TempDir::new();
        let root = t.p("");
        let runs = |lines: &[&str]| {
            let line = |l: &&str| format!("29 1 0:29 {l} rw,relatime shared:1 - btrfs /dev/vda2 rw\n");
            std::fs::create_dir_all(t.p("proc/self")).unwrap();
            std::fs::write(t.p("proc/self/mountinfo"), lines.iter().map(line).collect::<String>()).unwrap();
        };
        runs(&["/@home /home", "/@ /", "/@log /var/log"]);
        assert_eq!(left_behind(&root), None, "it goes by neither");
        std::fs::create_dir_all(t.p("etc/snapper/configs")).unwrap();
        std::fs::write(t.p("etc/fstab"), "UUID=1 / btrfs subvol=/@ 0 0\n/swap/swapfile none swap defaults 0 0\n").unwrap();
        let (status, said) = left_behind(&root).unwrap();
        assert!(status == Status::Warn && said.starts_with("this system has no swap file. "), "{said}");
        assert!(said.ends_with(": run0 labyrinth-rollback finish"), "{said}");
        std::fs::write(t.p("etc/snapper/configs/root"), "").unwrap();
        // (a copy of a snapshot has a plain folder in the place of the subvolume)
        std::fs::create_dir(t.p(".snapshots")).unwrap();
        assert!(left_behind(&root).unwrap().1.starts_with("this system has no collection of restore points and no swap file. "));
        std::fs::create_dir(t.p("swap")).unwrap();
        std::fs::write(t.p("swap/swapfile"), "").unwrap();
        assert!(left_behind(&root).unwrap().1.starts_with("this system has no collection of restore points. "));
        // an older version from the boot menu, its overlay, and the system that a rollback has set aside until the restart
        for other in [&["/@/.snapshots/3/snapshot /"][..], &["/@ /", "/ /"], &["/@broken-2026-12-17-101500 /"], &["/@ /home"], &[]] {
            runs(other);
            assert_eq!(left_behind(&root), None, "{other:?}");
        }
    }

    /// (not the disk of the computer that the tests run on)
    fn keys_of(root: &str) -> Option<(Status, String)> {
        secure_boot_keys(root, |_, _| Ok(None))
    }

    #[test]
    fn the_secure_boot_keys() {
        let d = TempDir::new();
        let root = d.p("root");
        let put = |path: &str, text: &str| {
            let path = at(&root, path);
            std::fs::create_dir_all(path.rsplit_once('/').unwrap().0).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let entry = |key: &str, out: &str| format!(r#""{key}":{{"file":"{key}","output_file":"{out}"}}"#);
        let own = entry("/usr/lib/a.efi", "/usr/lib/a.efi.signed");
        let list = |others: &[String]| put(sbctl::FILES_JSON, &format!("{{{}}}", [std::slice::from_ref(&own), others].concat().join(",")));
        put("/etc/kernel/cmdline", "quiet");
        // (every system with sbctl has its folder and its list)
        list(&[]);
        assert_eq!(keys_of(&root), None);
        put("/var/lib/yggdrasil-install/secure-boot.pem", "the certificate");
        assert_eq!(keys_of(&root), Some((Status::Warn, keys::trouble(&root).unwrap())));
        keys::tests::keys_in(&at(&root, keys::DIR), 1);
        let key = at(&root, &format!("{}/keys/db/db.pem", keys::DIR));
        let certificate = std::fs::read(&key).unwrap();
        std::fs::write(&key, "half").unwrap();
        assert_eq!(keys_of(&root), Some((Status::Warn, keys::trouble(&root).unwrap())), "damaged");
        std::fs::write(&key, certificate).unwrap();
        let fine = Some((Status::Ok, "/var/lib/sbctl".to_string()));
        assert_eq!(keys_of(&root), fine);
        // (an account that is not root's cannot read them, and root reads this one all the same)
        let db = at(&root, &format!("{}/keys/db", keys::DIR));
        let mut loader = boot::pe::tests::stub();
        boot::pe::tests::sign_with(&mut loader, &sbctl::certificate(&root).unwrap());
        let program = at(&root, "/boot/EFI/systemd/systemd-bootx64.efi");
        std::fs::create_dir_all(program.rsplit_once('/').unwrap().0).unwrap();
        std::fs::write(&program, loader).unwrap();
        for file in ["db.key", "db.pem"] {
            std::fs::set_permissions(format!("{db}/{file}"), std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        assert_eq!(keys_of(&root), fine, "no word of damage, nor of a wrong signature");
        std::fs::remove_file(&program).unwrap();
        for file in ["db.key", "db.pem"] {
            std::fs::set_permissions(format!("{db}/{file}"), std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        list(&[entry("/boot/a.efi", "/boot/a.efi"), entry("/usr/lib/b.efi", "/efi/b.efi")]);
        let before = std::fs::read(at(&root, sbctl::FILES_JSON)).unwrap();
        let (status, said) = keys_of(&root).unwrap();
        assert!(status == Status::Warn && said.contains(": /boot/a.efi, /usr/lib/b.efi. "), "{said}");
        assert!(said.ends_with("run0 sbctl remove-file FILE") && before == std::fs::read(at(&root, sbctl::FILES_JSON)).unwrap());
        // the systemd-boot that the computer starts, signed with the present keys, with others, not at all, and one that nobody can read
        list(&[]);
        for (esp, fstab) in [("/boot", ""), ("/efi", "UUID=1 /efi vfat rw 0 2\n")] {
            put("/etc/fstab", fstab);
            let program = at(&root, &format!("{esp}/EFI/systemd/systemd-bootx64.efi"));
            let own = sbctl::certificate(&root).unwrap();
            for (signed, right) in [(Some(&own[..]), true), (Some(b"another"), false), (None, false)] {
                let mut b = boot::pe::tests::stub();
                signed.iter().for_each(|certificate| boot::pe::tests::sign_with(&mut b, certificate));
                std::fs::create_dir_all(program.rsplit_once('/').unwrap().0).unwrap();
                std::fs::write(&program, b).unwrap();
                let (status, said) = keys_of(&root).unwrap();
                assert_eq!(status, if right { Status::Ok } else { Status::Warn }, "{said}");
                assert_eq!(said.starts_with(&format!("{esp}/EFI/systemd/systemd-bootx64.efi isn't signed with the current keys")), !right);
            }
            list(&[entry("/boot/a.efi", "/boot/a.efi")]);
            let said = keys_of(&root).unwrap().1;
            assert!(said.contains(" bootctl install --variables=no. sbctl signs whatever it finds on /boot or /efi"), "both: {said}");
            list(&[]);
            std::fs::remove_file(&program).unwrap();
        }
        // the firmware is in its setup mode: nobody comes back to it when the keys were to be changed and were not
        let set_up = |mode: u8| {
            std::fs::create_dir_all(at(&root, "/sys/firmware/efi/efivars")).unwrap();
            std::fs::write(at(&root, boot::SETUP_MODE), [6, 0, 0, 0, mode]).unwrap();
            std::fs::write(at(&root, boot::SECURE_BOOT), [6, 0, 0, 0, 1]).unwrap();
        };
        set_up(0);
        assert_eq!(keys_of(&root), fine);
        set_up(1);
        let (status, said) = keys_of(&root).unwrap();
        assert!(status == Status::Warn && said.starts_with("the firmware has no Secure Boot keys"), "{said}");
        assert!(said.ends_with(": run0 labyrinth-boot-keeper new-keys"), "{said}");
        put(new_keys::MARKER, "loader=systemd-boot\nesp=/boot\n");
        assert_eq!(keys_of(&root), fine, "the next start gives it the keys");
        put("/proc/stat", "btime 99999999999\n");
        assert_eq!(keys_of(&root).unwrap().1, said, "it has come, and did not");
        std::fs::remove_file(at(&root, "/proc/stat")).unwrap();
        std::fs::remove_file(at(&root, new_keys::MARKER)).unwrap();
        // a key in the TPM
        let key = format!("{db}/db.key");
        let file = std::fs::read(&key).unwrap();
        std::fs::write(&key, "-----BEGIN TSS2 PRIVATE KEY-----\n").unwrap();
        assert!(keys_of(&root).unwrap().1.ends_with(": run0 sbctl enroll-keys --microsoft --ignore-immutable"));
        std::fs::write(&key, file).unwrap();
        // the keys are gone besides
        std::fs::rename(&db, format!("{db}.away")).unwrap();
        let why = keys_of(&root).unwrap().1;
        assert!(
            why.starts_with("the keys for Secure Boot are gone")
                && why.contains("labyrinth-boot-keeper new-keys. The firmware has no keys now, so your"),
            "{why}"
        );
        // (an older version from the menu has the certificate and no keys, and the system itself has them)
        put("/proc/cmdline", "ro systemd.volatile=overlay\n");
        assert_eq!(keys_of(&root), None);
        put("/proc/cmdline", "ro\n");
        put("/proc/self/mountinfo", "29 1 0:29 / / rw - overlay overlay rw\n");
        assert_eq!(keys_of(&root), None);
        std::fs::remove_file(at(&root, "/proc/self/mountinfo")).unwrap();
        std::fs::rename(format!("{db}.away"), &db).unwrap();
        // it was to get new ones, and has its maker's
        set_up(0);
        std::fs::write(at(&root, sbctl::FIRMWARE_DB), b"\x07\0\0\0the maker's").unwrap();
        assert_eq!(keys_of(&root), fine, "nobody has changed them");
        std::fs::create_dir(at(&root, keys::OLD)).unwrap();
        keys::set_up_with(&root).unwrap();
        for mode in [0o000, 0o600] {
            for file in ["db.key", "db.pem"] {
                std::fs::set_permissions(format!("{db}/{file}"), std::fs::Permissions::from_mode(mode)).unwrap();
            }
            let (status, said) = keys_of(&root).unwrap();
            assert!(status == Status::Warn && said.starts_with("the firmware has different keys from the new ones"), "{said}");
            assert!(said.ends_with(", and then run: run0 labyrinth-boot-keeper new-keys"), "{said}");
        }
        // (root reads the certificate all the same: without the file there is only the installer's copy)
        std::fs::rename(format!("{db}/db.pem"), format!("{db}/away")).unwrap();
        assert!(keys::not_taken(&root));
        std::fs::rename(format!("{db}/away"), format!("{db}/db.pem")).unwrap();
        put(new_keys::MARKER, "loader=systemd-boot\nesp=/boot\n");
        assert_eq!(keys_of(&root), fine, "the next start tries it");
        std::fs::remove_file(at(&root, new_keys::MARKER)).unwrap();
        let own = [&[7, 0, 0, 0][..], &sbctl::certificate(&root).unwrap()].concat();
        std::fs::write(at(&root, sbctl::FIRMWARE_DB), own).unwrap();
        assert_eq!(keys_of(&root), fine, "it has them");
        list(&[entry("/boot/a.efi", "/boot/a.efi")]);
        std::fs::remove_file(at(&root, "/etc/kernel/cmdline")).unwrap();
        assert_eq!(keys_of(&root), fine, "GRUB");
    }

    /// LAB-141: somebody needed the USB stick, and Secure Boot stayed off.
    #[test]
    fn secure_boot_that_is_set_up_and_switched_off() {
        let d = TempDir::new();
        let root = d.p("root");
        let put = |path: &str, data: &[u8]| {
            let path = at(&root, path);
            std::fs::create_dir_all(path.rsplit_once('/').unwrap().0).unwrap();
            std::fs::write(path, data).unwrap();
        };
        let firmware = |on: u8, setup: u8, has: &[u8]| {
            put(boot::SECURE_BOOT, &[6, 0, 0, 0, on]);
            put(boot::SETUP_MODE, &[6, 0, 0, 0, setup]);
            put(sbctl::FIRMWARE_DB, &[&[7, 0, 0, 0], has].concat());
        };
        put("/etc/kernel/cmdline", b"quiet");
        put("/etc/os-release", b"ID=labyrinth\n");
        keys::tests::keys_in(&at(&root, keys::DIR), 1);
        keys::set_up_with(&root).unwrap();
        let own = sbctl::certificate(&root).unwrap();
        let fine = Some((Status::Ok, keys::DIR.to_string()));
        let is_off = || {
            let (status, said) = keys_of(&root).unwrap();
            assert!(status == Status::Warn && said.starts_with("Secure Boot is set up but was off when this system started"), "{said}");
            assert!(!said.contains("damaged") && said.contains("That's fine if you want it off"), "{said}");
            said
        };
        // on; off, and the firmware has other keys, or none that can be read: nothing is known then
        firmware(1, 0, &own);
        assert_eq!(keys_of(&root), fine);
        for has in [&b"the maker's"[..], b""] {
            firmware(0, 0, has);
            assert_eq!(keys_of(&root), fine);
        }
        // root sees what the computer starts
        firmware(0, 0, &own);
        assert!(is_off().ends_with(". Don't turn it on in the firmware's settings yet: there's no startup image"));
        let signed = |sections: &[(&str, boot::pe::Source)]| {
            let mut b = vec![];
            boot::pe::write(&boot::pe::tests::stub(), sections, &mut b).unwrap();
            boot::pe::tests::sign_with(&mut b, &own);
            b
        };
        let image = [(".cmdline", b"quiet".to_vec()), (".initrd", b"image".to_vec())].map(|(n, b)| (n, boot::pe::Source::Bytes(b)));
        put("/boot/EFI/Linux/labyrinth-linux.efi", &signed(&image));
        put(boot::PROGRAM_SIGNED, &signed(&[]));
        put("/boot/EFI/systemd/systemd-bootx64.efi", &signed(&[]));
        let all = ". Otherwise turn it on in the firmware's settings: everything this system starts with is signed";
        assert!(is_off().ends_with(all), "{}", is_off());
        put("/boot/EFI/arch/grubx64.efi", b"");
        assert!(is_off().contains(" is signed. Anything else on the EFI partition (arch) then starts only if"), "{}", is_off());
        std::fs::remove_dir_all(at(&root, "/boot/EFI/arch")).unwrap();
        // (the other warnings stay beside it)
        put(sbctl::FILES_JSON, br#"{"/boot/a.efi":{"file":"/boot/a.efi","output_file":"/boot/a.efi"}}"#);
        let said = keys_of(&root).unwrap().1;
        assert!(said.starts_with("sbctl signs whatever it finds") && said.ends_with(all), "{said}");
        put(sbctl::FILES_JSON, b"{}");
        // every other account can read the installer's copy of the certificate alone
        let hide = |mode: u32| {
            for file in ["db.key", "db.pem"] {
                let file = at(&root, &format!("{}/db/{file}", sbctl::KEYS));
                std::fs::set_permissions(file, std::fs::Permissions::from_mode(mode)).unwrap();
            }
        };
        hide(0o000);
        let root_looks =
            ". Otherwise, before you turn it on in the firmware's settings, check that everything this system starts with is signed";
        assert!(is_off().contains(if sh::euid() == 0 { all } else { root_looks }), "{}", is_off());
        hide(0o600);
        // the firmware's setup mode has its own words, and GRUB's files are signed otherwise
        firmware(0, 1, &own);
        assert!(keys_of(&root).unwrap().1.starts_with("the firmware has no Secure Boot keys"));
        firmware(0, 0, &own);
        let alone = |root: &str| secure_boot_alone(root, |_, _| Ok(None));
        assert_eq!(alone(&root), (Status::Warn, "Secure Boot keys".into(), keys_of(&root).unwrap().1));
        std::fs::remove_file(at(&root, "/etc/kernel/cmdline")).unwrap();
        assert_eq!(keys_of(&root), fine);
        let (status, _, said) = alone(&d.p("another"));
        assert!(status == Status::Ok && said.starts_with("nothing to check"), "{said}");
    }

    /// Fixed 2026-11-11: a warning before a failure left the exit status at 2 (a warning); a failure is 1 wherever it comes.
    #[test]
    fn a_failure_after_a_warning_is_still_a_failure() {
        let r = |s| (s, String::new(), String::new());
        assert_eq!(worst(&[r(Status::Warn), r(Status::Fail)]), 1);
        assert_eq!(worst(&[r(Status::Fail), r(Status::Warn)]), 1);
        assert_eq!(worst(&[r(Status::Ok), r(Status::Warn)]), 2);
        assert_eq!(worst(&[r(Status::Ok)]), 0);
    }
}
