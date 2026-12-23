//! `labyrinth-apps joined`: the packages that became part of every install after this system was installed, which an update does
//! not bring. The list is profile/joined.txt, whose head says how a line reads. This program's own package brings it: a system as
//! old as the tag v1.0.0 has labyrinth-tools, not labyrinth-system-files.
//!
//! What was removed here stays away, and a system set up without a part of the base gets none of it: a package is left out when
//! its install would bring one that was removed here, or one that every install has had since 1.0.0 (profile/packages-1.0.0.txt)
//! and this system lacks. What an install would bring is pacman's own answer. Which removals are their owner's word is in pacman's
//! log (`Log::removed`), which is on a subvolume of its own and outlives a rollback: a package that came with an update and went
//! with its rollback was removed by nobody and is listed again. What pacman.conf tells pacman to ignore, and what the repositories
//! do not have, is left out too.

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

/// The list's packages, each with whether an update brings it by itself: its line has no reason.
fn entries(list: &str) -> impl Iterator<Item = (Names, bool)> + '_ {
    let lines = list.lines().filter(|l| !l.starts_with('#')).map(|l| l.split_once(':').map_or((l, true), |(line, _)| (line, false)));
    lines
        .map(|(l, by_itself)| (l.split_whitespace().skip(1).map(String::from).collect(), by_itself))
        .filter(|(names, _): &(Names, _)| !names.is_empty())
}

/// The list's packages that an update brings.
pub fn packages(list: &str) -> Vec<Names> {
    entries(list).filter(|(_, by_itself)| *by_itself).map(|(names, _)| names).collect()
}

/// What pacman's log says was done to each package, and by which command.
struct Log<'a> {
    /// the words after `pacman` of each command, and none for a program that has no such line (one that uses pacman's library)
    commands: Vec<Option<Vec<&'a str>>>,
    /// the commands that did something to a package, in order, and what: pacman's own word for it, or the option that marks it
    did: HashMap<&'a str, Vec<(usize, &'a str)>>,
}

const AS_NEEDED: &str = "--asdeps";
const AS_WANTED: &str = "--asexplicit";

/// The package a command's word names: "extra/krita", "krita>=5" and "/a/folder/krita-5.2-1-x86_64.pkg.tar.zst" are krita.
fn target(word: &str) -> &str {
    let last = word.rsplit('/').next().unwrap_or("");
    if last.contains(".pkg.tar") {
        last.rsplitn(4, '-').last().unwrap_or("")
    } else {
        bare(last)
    }
}

/// pacman's options whose value is the next word.
const WITH_VALUE: &[&str] = &[
    "--arch",
    "--ask",
    "--assume-installed",
    "--cachedir",
    "--color",
    "--config",
    "--dbpath",
    "--gpgdir",
    "--hookdir",
    "--ignore",
    "--ignoregroup",
    "--logfile",
    "--overwrite",
    "--print-format",
    "--root",
    "--sysroot",
    "-b",
    "-r",
];

/// The packages a command names: `--ignore krita` names none.
fn targets<'a>(words: &[&'a str]) -> Vec<&'a str> {
    let (mut value, mut last) = (false, false);
    let names = words.iter().filter(|w| {
        let is_value = std::mem::replace(&mut value, !last && WITH_VALUE.contains(w));
        let option = !last && w.starts_with('-');
        last |= **w == "--";
        !is_value && !option
    });
    names.map(|w| target(w)).collect()
}

/// Whether a command is this one of pacman's.
fn is(words: &[&str], short: char, long: &str) -> bool {
    words.iter().any(|w| *w == long || w.starts_with('-') && !w.starts_with("--") && w.contains(short))
}

impl<'a> Log<'a> {
    fn read(log: &'a str) -> Log<'a> {
        let (mut commands, mut did) = (vec![], HashMap::<_, Vec<_>>::new());
        let mut said = None;
        for line in log.lines() {
            // [2026-12-05T10:11:12+0100] [PACMAN] Running 'pacman -Rs saga-git'
            let Some((_, line)) = line.split_once("] ") else {
                continue;
            };
            if let Some(command) = line.strip_prefix("[PACMAN] Running '") {
                let words: Vec<&str> = command.trim_end_matches('\'').split_whitespace().skip(1).collect();
                // this one changes only the mark, and has no other line
                let mark = [AS_NEEDED, AS_WANTED].into_iter().find(|m| words.contains(m) && is(&words, 'D', "--database"));
                if let Some(mark) = mark {
                    targets(&words).iter().for_each(|w| did.entry(*w).or_default().push((commands.len(), mark)));
                    commands.push(Some(words));
                } else {
                    said = Some(words);
                }
            } else if line == "[ALPM] transaction started" {
                commands.push(said.take());
            } else if let Some(line) = line.strip_prefix("[ALPM] ") {
                // removed saga-git (1.0.0-3)
                let mut words = line.split(' ');
                let (what, name) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
                if ["installed", "reinstalled", "upgraded", "downgraded", "removed"].contains(&what) {
                    if commands.is_empty() {
                        commands.push(None);
                    }
                    did.entry(name).or_default().push((commands.len() - 1, what));
                }
            }
        }
        Log { commands, did }
    }

    /// Whether what command number `came` brought without naming it came for an app that was removed by its name until command number
    /// `now`: one that the first command named and that is no part of the system, also in an update of all (`pacman -Syu app`), or
    /// what yay got by its name for an app from the AUR and marked as needed afterwards.
    fn came_for_an_app(&self, came: usize, now: usize, listed: &HashSet<&str>) -> bool {
        let mut names = targets(self.commands[came].as_deref().unwrap_or_default());
        names.retain(|n| self.did.get(n).is_some_and(|did| did.iter().any(|(at, _)| *at == came)));
        let named = |at: usize, n: &str| self.commands[at].as_deref().is_some_and(|words| targets(words).contains(&n));
        let then = |n: &str, what: &str| self.did[n].iter().any(|(at, w)| came < *at && *at <= now && *w == what && named(*at, n));
        names.iter().any(|n| !listed.contains(n) && then(n, "removed")) || !names.is_empty() && names.iter().all(|n| then(n, AS_NEEDED))
    }

    /// The names of a package under which its removal is its owner's last word on it. His word is what he named:
    /// - A package of `listed` is a part of the system, and any removal of it counts. Only when an app that is none had brought it,
    ///   and it went with a removal that names no part either, it was never his.
    /// - Any other counts when he had asked for it by its name and named it again in the removal. What only came because something
    ///   needed it, or with the image, goes by the dozen in a clean-up (`pacman -Rns $(pacman -Qdtq)`) and is refused by nobody.
    ///
    /// It counts until he names the package in an install, under any of its names. What pacman brings by itself, in the place of
    /// another of its names or because something needs it, changes nothing about the others.
    fn removed(&self, names: &[String], listed: &HashSet<&str>) -> Vec<&'a str> {
        let part = names.iter().any(|n| listed.contains(n.as_str()));
        let names_part = |words: &[&str]| targets(words).iter().any(|w| listed.contains(w));
        let did = names.iter().filter_map(|n| self.did.get_key_value(n.as_str()));
        let mut did: Vec<_> = did.flat_map(|(name, did)| did.iter().map(|(at, what)| (*at, *what, *name))).collect();
        did.sort_by_key(|d| d.0);
        // `came`: the command that last brought it, None for what the image brought; `before`: what `gone` was then; `wanted`: whether it came for itself, None where
        // that command does not tell or where it came as a part of the system
        let (mut gone, mut came, mut before, mut wanted) = (vec![], None, vec![], None);
        for step in did.chunk_by(|a, b| a.0 == b.0) {
            let now = step[0].0;
            let command = self.commands[now].as_deref();
            let named = command.is_some_and(|words| targets(words).iter().any(|w| names.iter().any(|n| n == w)));
            if [AS_NEEDED, AS_WANTED].contains(&step[0].1) {
                wanted = Some(step[0].1 == AS_WANTED);
            } else if step.iter().all(|d| d.1 == "removed") {
                let for_an_app = || wanted == Some(false) || wanted.is_none() && came.is_some_and(|c| self.came_for_an_app(c, now, listed));
                let with_an_app = command.is_some_and(|c| is(c, 'R', "--remove") && !names_part(c)) && for_an_app();
                let his = if part { !with_an_app } else { wanted == Some(true) && named };
                if his {
                    gone.extend(step.iter().map(|d| d.2));
                } else if wanted != Some(true) {
                    gone.clone_from(&before);
                }
            } else {
                let as_needed = command.is_some_and(|c| c.contains(&AS_NEEDED));
                let asked_for = named && !as_needed;
                // a successor came as what it replaces had come
                if step.iter().all(|d| d.1 == "installed") {
                    before.clone_from(&gone);
                    came = Some(now);
                    wanted = match command {
                        Some(c) if !as_needed && !named && (is(c, 'u', "--sysupgrade") || names_part(c)) => None,
                        Some(_) => Some(asked_for),
                        None => None,
                    };
                }
                // under the same name it is there again, also after a rollback, which has no line
                gone.retain(|n| !asked_for && !step.iter().any(|d| d.2 == *n));
                before.retain(|_| !asked_for);
            }
        }
        gone
    }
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
    log: Log<'a>,
    /// the names in the two lists
    listed: HashSet<&'a str>,
    installed: HashSet<&'a str>,
    /// what every install has had since 1.0.0
    first: &'a [String],
    /// the list's packages that are here in the place of what was removed under another of their names
    back: Vec<Names>,
    /// pacman's IgnorePkg and IgnoreGroup
    ignored: Vec<CString>,
    ignored_groups: Vec<CString>,
}

impl Here<'_> {
    /// The name under which its owner removed it. One that is installed was brought back by a rollback.
    fn removed(&self, names: &[String]) -> Option<&str> {
        self.log.removed(names, &self.listed).into_iter().find(|n| !self.installed.contains(n))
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
        let mut all = match brings(names) {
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
        let suspects = all.iter().filter(|p| !asked(p) && (self.removed(&p.names).is_some() || self.is_first(&p.names)));
        let suspects = lacking(suspects.map(|p| p.names.clone()).collect())?;
        // what is here in the place of something removed is on the way too, for whoever needs it
        let brought = all.len();
        let needed = |names: &&Names| all.iter().flat_map(|p| &p.needs).any(|need| names.iter().any(|n| n == bare(need)));
        let back: Vec<Names> = self.back.iter().filter(needed).cloned().collect();
        all.extend(back.into_iter().map(|names| Package { provides: names.clone(), names, groups: vec![], needs: vec![] }));
        // of `all`, the one that is out and the one it is out for: first themselves, then whoever has a need that only they meet
        let mut out: Vec<(usize, usize)> = (0..all.len())
            .filter(|&i| i >= brought || suspects.contains(&all[i].names) || asked(&all[i]) && self.is_ignored(&all[i]))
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
                if q.needs.iter().any(|n| (p >= brought || open.contains(n)) && meets(&all[p], n)) && !out.iter().any(|(o, _)| *o == i) {
                    out.push((i, cause));
                }
            }
            next += 1;
        }
        let why = |i: usize, cause: usize| {
            let c = &all[cause];
            let is = match (asked(c), self.removed(&c.names)) {
                (true, _) => "is in IgnorePkg or IgnoreGroup in /etc/pacman.conf".to_string(),
                (_, Some(name)) if name == c.names[0] => "was removed here".to_string(),
                (_, Some(name)) => format!("was removed here as {name}"),
                _ => "this system does without".to_string(),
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
    let list = read(&list_file())?;
    let lacks = lacking(packages(&list))?;
    if lacks.is_empty() {
        return Ok(vec![]);
    }
    let log = read(&pacman_log()).map_err(|e| format!("{e} (it says what was removed here)"))?;
    let setting = |name: &str| match ask(&["pacman-conf", name], &[0]) {
        Ok(lines) => Ok(lines.lines().filter_map(|l| CString::new(l).ok()).collect()),
        Err(e) => Err(format!("cannot ask pacman-conf: {e}")),
    };
    let first = super::names_in(&read(&first_file())?);
    let all: Vec<Names> = entries(&list).map(|(names, _)| names).collect();
    let installed = ask(&["pacman", "-Qq"], &[0]).map_err(|e| format!("cannot ask pacman: {e}"))?;
    let mut here = Here {
        log: Log::read(&log),
        listed: first.iter().chain(all.iter().flatten()).map(String::as_str).collect(),
        installed: installed.lines().collect(),
        first: &first,
        back: vec![],
        ignored: setting("IgnorePkg")?,
        ignored_groups: setting("IgnoreGroup")?,
    };
    let back = |p: &&Names| p.iter().any(|n| here.installed.contains(n.as_str())) && here.removed(p).is_some();
    here.back = all.iter().filter(back).cloned().collect();
    let new = lacks.into_iter().filter(|p| {
        if here.removed(p).is_some() {
            return false;
        }
        // one that every install has had under an earlier name is not new here either
        let before = p[1..].iter().find(|n| first.contains(n));
        before.inspect(|n| eprintln!("{} is left out: it was {n} before, which this system does without", p[0])).is_none()
    });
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
