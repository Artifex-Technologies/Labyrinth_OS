//! `labyrinth-apps joined`: the packages that became part of every install after this system was installed, which an update does
//! not bring. The list is profile/joined.txt, whose head says how a line reads. This program's own package brings it: a system as
//! old as 1.0.0 has labyrinth-tools, not labyrinth-system-files.
//!
//! What was removed here stays away. pacman's log says it, and the last line about a package counts: the log is on a subvolume
//! of its own and outlives a rollback, so a package that came with an update and went with its rollback was removed by nobody
//! and is listed again.

use crate::py;

fn list_file() -> String {
    py::env_get("LABYRINTH_JOINED", "/usr/share/labyrinth/joined")
}

fn pacman_log() -> String {
    py::env_get("LABYRINTH_PACMAN_LOG", "/var/log/pacman.log")
}

/// The list's packages that an update brings (the lines without a reason): each one's name, then its earlier names.
pub fn packages(list: &str) -> Vec<Vec<String>> {
    let lines = list.lines().filter(|l| !l.starts_with('#') && !l.contains(':'));
    lines.map(|l| l.split_whitespace().skip(1).map(String::from).collect()).filter(|names: &Vec<String>| !names.is_empty()).collect()
}

/// The packages whose last line in pacman's log, under any of their names, is not a removal.
pub fn not_removed(packages: Vec<Vec<String>>, log: &str) -> Vec<Vec<String>> {
    let mut removed = vec![false; packages.len()];
    for line in log.lines() {
        // [2026-12-05T10:11:12+0100] [ALPM] removed saga-git (1.0.0-3)
        let Some(said) = line.split_once("] ").and_then(|(_, rest)| rest.strip_prefix("[ALPM] ")) else {
            continue;
        };
        let mut words = said.split(' ');
        let gone = match words.next() {
            Some("installed") => false,
            Some("removed") => true,
            _ => continue,
        };
        let name = words.next().unwrap_or("");
        for (names, removed) in packages.iter().zip(&mut removed) {
            if names.iter().any(|n| n == name) {
                *removed = gone;
            }
        }
    }
    packages.into_iter().zip(removed).filter(|(_, gone)| !gone).map(|(names, _)| names).collect()
}

/// The packages this system lacks: no installed package has or provides one of their names (pacman -T prints the names that
/// are missing and ends with 127 when there are some).
fn lacking(mut packages: Vec<Vec<String>>) -> Result<Vec<Vec<String>>, String> {
    let argv: Vec<&str> = ["pacman", "-T"].into_iter().chain(packages.iter().flatten().map(String::as_str)).collect();
    let o = py::run_opts(&argv, py::Run::default()).map_err(|e| format!("cannot ask pacman: {}", e.message()))?;
    if ![0, 127].contains(&o.code) {
        return Err(format!("cannot ask pacman: {}", o.stderr.trim()));
    }
    let missing: Vec<&str> = o.stdout.lines().collect();
    packages.retain(|names| names.iter().all(|n| missing.contains(&n.as_str())));
    Ok(packages)
}

fn joined() -> Result<Vec<Vec<String>>, String> {
    let list = list_file();
    let text = std::fs::read_to_string(&list).map_err(|e| format!("cannot read {list}: {e}"))?;
    let lacks = lacking(packages(&text))?;
    if lacks.is_empty() {
        return Ok(lacks);
    }
    let log = pacman_log();
    let bytes = std::fs::read(&log).map_err(|e| format!("cannot read {log}, which says what was removed here: {e}"))?;
    Ok(not_removed(lacks, &String::from_utf8_lossy(&bytes)))
}

/// Prints them, one name a line. When it cannot tell (no list, no answer from pacman, no log) it prints none and says why.
pub fn run() -> i32 {
    match joined() {
        Ok(found) => {
            for names in found {
                println!("{}", names[0]);
            }
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            2
        }
    }
}
