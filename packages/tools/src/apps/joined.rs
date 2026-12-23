//! `labyrinth-apps joined`: the packages that became part of every install after this system was installed, which an update does
//! not bring. The list is profile/joined.txt, whose head says how a line reads. This program's own package brings it: a system as
//! old as the tag v1.0.0 has labyrinth-tools, not labyrinth-system-files.
//!
//! What was removed here stays away, and a system set up without a part of the base gets none of it: a package is left out when
//! its install would bring one that was removed here, or one that every install has had since 1.0.0 (profile/packages-1.0.0.txt)
//! and this system lacks. What an install would bring is pacman's own answer. What was removed is in pacman's log, where the last
//! line about a package counts: the log is on a subvolume of its own and outlives a rollback, so a package that came with an
//! update and went with its rollback was removed by nobody and is listed again. What pacman.conf tells pacman to ignore, and what
//! the repositories do not have, is left out too.

use std::collections::{HashMap, HashSet};
use std::ffi::CString;

use crate::py;

/// A package's name, then its earlier names.
type Names = Vec<String>;

fn list_file() -> String {
    py::env_get("LABYRINTH_JOINED", "/usr/share/labyrinth/joined")
}

fn first_file() -> String {
    py::env_get("LABYRINTH_FIRST_PACKAGES", "/usr/share/labyrinth/packages-1.0.0")
}

fn pacman_log() -> String {
    py::env_get("LABYRINTH_PACMAN_LOG", "/var/log/pacman.log")
}

/// The list's packages that an update brings: the lines without a reason.
pub fn packages(list: &str) -> Vec<Names> {
    let lines = list.lines().filter(|l| !l.starts_with('#') && !l.contains(':'));
    lines.map(|l| l.split_whitespace().skip(1).map(String::from).collect()).filter(|names: &Names| !names.is_empty()).collect()
}

/// pacman's last word on each package in its log: the line's place, and whether it is a removal.
fn last_words(log: &str) -> HashMap<&str, (usize, bool)> {
    let mut last = HashMap::new();
    for (at, line) in log.lines().enumerate() {
        // [2026-12-05T10:11:12+0100] [ALPM] removed saga-git (1.0.0-3)
        let Some(said) = line.split_once("] ").and_then(|(_, rest)| rest.strip_prefix("[ALPM] ")) else {
            continue;
        };
        let mut words = said.split(' ');
        let (did, name) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
        if ["installed", "reinstalled", "upgraded", "downgraded", "removed"].contains(&did) {
            last.insert(name, (at, did == "removed"));
        }
    }
    last
}

/// A question to pacman, which needs no root: its answer, or what it said instead.
fn ask(argv: &[&str], fine: &[i32]) -> Result<String, String> {
    let o = py::run_opts(argv, py::Run::default()).map_err(|e| e.message().to_string())?;
    if fine.contains(&o.code) {
        return Ok(o.stdout);
    }
    Err(o.stderr.trim().to_string())
}

/// Those of which no installed package has or provides one of the names (pacman -T prints what is missing and ends with 127 when
/// something is).
fn lacking(mut all: Vec<Names>) -> Result<Vec<Names>, String> {
    let argv: Vec<&str> = ["pacman", "-T"].into_iter().chain(all.iter().flatten().map(String::as_str)).collect();
    let answer = ask(&argv, &[0, 127]).map_err(|e| format!("cannot ask pacman: {e}"))?;
    let missing: HashSet<&str> = answer.lines().collect();
    all.retain(|names| names.iter().all(|n| missing.contains(n.as_str())));
    Ok(all)
}

/// A package that an install would bring.
struct Package {
    /// its name, then those it takes over
    names: Names,
    groups: Vec<String>,
    needs: Vec<String>,
    provides: Vec<String>,
}

/// "libalpm.so>=16" is about libalpm.so.
fn bare(need: &str) -> &str {
    need.split(['<', '=', '>']).next().unwrap_or("")
}

/// What installing these brings, as pacman itself reckons it. Err: what it said instead.
fn brings(names: &[String]) -> Result<Vec<Package>, String> {
    let mut argv = vec!["pacman", "-S", "--needed", "--print", "--print-format", "%n|%R|%G|%D|%P", "--"];
    argv.extend(names.iter().map(String::as_str));
    let answer = ask(&argv, &[0])?;
    let one = |line: &str| {
        let mut parts = line.split('|').map(|part| part.split_whitespace().map(String::from).collect::<Vec<_>>());
        let mut next = || parts.next().unwrap_or_default();
        let (mut names, replaces) = (next(), next());
        names.extend(replaces.iter().map(|r| bare(r).to_string()));
        Package { names, groups: next(), needs: next(), provides: next() }
    };
    Ok(answer.lines().map(one).filter(|p| !p.names.is_empty()).collect())
}

/// What decides on this system whether a package is wanted.
struct Here<'a> {
    last: HashMap<&'a str, (usize, bool)>,
    /// what every install has had since 1.0.0
    first: Vec<String>,
    /// pacman's IgnorePkg and IgnoreGroup
    ignored: Vec<CString>,
    ignored_groups: Vec<CString>,
}

impl Here<'_> {
    /// The last line about it, under any of its names, is a removal.
    fn removed(&self, names: &[String]) -> bool {
        names.iter().filter_map(|n| self.last.get(n.as_str())).max().is_some_and(|(_, gone)| *gone)
    }

    fn is_first(&self, names: &[String]) -> bool {
        names.iter().any(|n| self.first.contains(n))
    }

    fn is_ignored(&self, p: &Package) -> bool {
        // SAFETY: both are C strings that live through the call
        let fits = |pattern: &CString, name: &CString| unsafe { libc::fnmatch(pattern.as_ptr(), name.as_ptr(), 0) } == 0;
        let any = |patterns: &[CString], name: &str| CString::new(name).is_ok_and(|name| patterns.iter().any(|p| fits(p, &name)));
        any(&self.ignored, &p.names[0]) || p.groups.iter().any(|g| any(&self.ignored_groups, g))
    }

    /// Those of `names` that are not to be installed here, each with the reason; none: all that installing them together brings
    /// is wanted.
    fn unwanted(&self, names: &[String]) -> Result<Vec<(String, String)>, String> {
        let all = match brings(names) {
            Ok(all) => all,
            Err(said) => {
                // what it cannot find stands at the end of a line; about anything else it is asked for each alone
                let line = |n: &String| said.lines().find(|l| l.split_whitespace().last() == Some(n)).map(String::from);
                let mut out: Vec<_> = names.iter().filter_map(|n| line(n).map(|l| (n.clone(), l))).collect();
                if out.is_empty() {
                    let alone = |n: &String| brings(std::slice::from_ref(n)).err().map(|e| e.lines().last().unwrap_or("").to_string());
                    out = names.iter().filter_map(|n| alone(n).map(|l| (n.clone(), l))).collect();
                }
                return if out.is_empty() { Err(format!("cannot ask pacman: {said}")) } else { Ok(out) };
            }
        };
        let asked = |p: &Package| names.contains(&p.names[0]);
        let suspects = all.iter().filter(|p| !asked(p) && (self.removed(&p.names) || self.is_first(&p.names)));
        let suspects = lacking(suspects.map(|p| p.names.clone()).collect())?;
        // of `all`, the one that is out and the one it is out for: first themselves, then whoever has a need that only they meet
        let mut out: Vec<(usize, usize)> = (0..all.len())
            .filter(|&i| suspects.contains(&all[i].names) || asked(&all[i]) && self.is_ignored(&all[i]))
            .map(|i| (i, i))
            .collect();
        let Some(&(first, _)) = out.first() else {
            return Ok(vec![]);
        };
        let open: HashSet<String> =
            lacking(all.iter().flat_map(|p| &p.needs).map(|n| vec![n.clone()]).collect())?.into_iter().flatten().collect();
        let meets = |p: &Package, need: &str| p.names[0] == bare(need) || p.provides.iter().any(|x| bare(x) == bare(need));
        let mut next = 0;
        while let Some(&(p, cause)) = out.get(next) {
            for (i, q) in all.iter().enumerate() {
                if q.needs.iter().any(|n| open.contains(n) && meets(&all[p], n)) && !out.iter().any(|(o, _)| *o == i) {
                    out.push((i, cause));
                }
            }
            next += 1;
        }
        let why = |i: usize, cause: usize| {
            let c = &all[cause];
            let is = match (asked(c), self.removed(&c.names)) {
                (true, _) => "is in IgnorePkg or IgnoreGroup in /etc/pacman.conf",
                (_, true) => "was removed here",
                _ => "this system does without",
            };
            if i == cause {
                format!("it {is}")
            } else {
                format!("it needs {}, which {is}", c.names[0])
            }
        };
        let out: Vec<_> = out.into_iter().filter(|(i, _)| asked(&all[*i])).map(|(i, c)| (all[i].names[0].clone(), why(i, c))).collect();
        if out.is_empty() {
            return Err(format!("cannot tell which of these brings {}: {}", all[first].names[0], names.join(" ")));
        }
        Ok(out)
    }
}

fn joined() -> Result<Vec<String>, String> {
    let read = |file: &str| match std::fs::read(file) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(e) => Err(format!("cannot read {file}: {e}")),
    };
    let lacks = lacking(packages(&read(&list_file())?))?;
    if lacks.is_empty() {
        return Ok(vec![]);
    }
    let log = read(&pacman_log()).map_err(|e| format!("{e} (it says what was removed here)"))?;
    let setting = |name: &str| match ask(&["pacman-conf", name], &[0]) {
        Ok(lines) => Ok(lines.lines().filter_map(|l| CString::new(l).ok()).collect()),
        Err(e) => Err(format!("cannot ask pacman-conf: {e}")),
    };
    let here = Here {
        last: last_words(&log),
        first: super::names_in(&read(&first_file())?),
        ignored: setting("IgnorePkg")?,
        ignored_groups: setting("IgnoreGroup")?,
    };
    // one that every install has had under an earlier name is not new here either
    let new = lacks.into_iter().filter(|p| !here.removed(p) && !here.is_first(&p[1..]));
    let mut names: Vec<String> = new.map(|mut p| p.swap_remove(0)).collect();
    while !names.is_empty() {
        let unwanted = here.unwanted(&names)?;
        if unwanted.is_empty() {
            break;
        }
        names.retain(|n| {
            let why = unwanted.iter().find(|(out, _)| out == n);
            why.inspect(|(_, why)| eprintln!("{n} is left out: {why}")).is_none()
        });
    }
    Ok(names)
}

/// Prints them, one name a line. When it cannot tell (no list, no answer from pacman, no log) it prints none and says why.
pub fn run() -> i32 {
    match joined() {
        Ok(names) => {
            for name in names {
                println!("{name}");
            }
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            2
        }
    }
}
