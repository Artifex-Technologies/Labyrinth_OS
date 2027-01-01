//! The swap file that is on in the running system while a rollback or an undo moves it into another one (LAB-157).
//!
//! The kernel moves it, but the file then has no path in the running system any more: /proc/swaps names it "/". At the shutdown systemd
//! therefore cannot switch it off, and the btrfs cannot be made read-only before the power goes. So once everything has moved and is on
//! the disk, the file is switched off where it is now (`Swap::off`). When an undo makes the running system the one that starts next
//! again, what was switched off is switched on again (`Swap::on`): without it, that system could not hibernate. The swap in memory stays on all the time.
//!
//! The kernel reads what is in the file back into memory for that. It does not ask first whether that fits, and when it does not, the
//! program that asked is the first to be killed. So we look before (`ROOM`), another program asks, and it has `LIMIT` seconds. A file
//! that stays on does no harm: the shutdown is then as described above.

use super::{left, runs_beside, same, say};
use crate::boot::at;
use crate::boot_keeper::escaped;
use crate::sh::{self, Io};
use std::fs;

/// What has to be free in memory besides what the swap file holds, in KiB.
const ROOM: u64 = 1024 * 1024;

/// How long the kernel may read, in seconds. When a signal ends the program that asked, the file stays on, whole.
const LIMIT: &str = "60";

/// From how many MB on it is said that they are read back: the command seems to hang otherwise.
const SHOWN: u64 = 100;

/// What is looked at; the tests have their own.
pub struct Swap<'a> {
    /// the root of the system that runs
    pub running: &'a str,
    /// /proc/swaps
    pub swaps: &'a str,
    /// /proc/meminfo
    pub meminfo: &'a str,
    /// what `off` switched off, one path of the running system in a line (in /run: the restart removes it)
    pub was_on: &'a str,
}

impl Swap<'_> {
    /// The swap files of the running system that moved into SYSTEM while they were on, by their paths before that. Err: why they stay on.
    pub fn moved(&self, system: &str) -> Result<Vec<String>, String> {
        if same(self.running, system) || !runs_beside(self.running, system) {
            return Ok(vec![]);
        }
        let on = self.on_now();
        // (the moved file is on under a path that is no file here: without one it was off before, whatever else is on)
        if on.iter().all(|(path, _)| sh::is_file(&at(self.running, path))) {
            return Ok(vec![]);
        }
        let gone = |file: &String| !on.iter().any(|(path, _)| path == file) && sh::is_file(&at(system, file));
        let files: Vec<String> = left::swap_files(self.running)?.into_iter().filter(gone).collect();
        if files.is_empty() {
            return Ok(vec![]);
        }
        // (which of the lines is theirs cannot be seen: all of them count)
        let used: u64 = on.iter().map(|(_, used)| used).sum();
        let free = self.available();
        if used > 0 && used + ROOM > free {
            return Err(format!("the swap files hold {} MB, and {} MB of memory are free", used / 1024, free / 1024));
        }
        Ok(files)
    }

    /// The units of the swap files that `off` switched off and that are not on, when SYSTEM is the system that runs. (One that was off
    /// before the rollback stays off.)
    pub fn missing(&self, system: &str) -> Vec<String> {
        if !same(self.running, system) {
            return vec![];
        }
        let on = self.on_now();
        let off = |file: &String| !on.iter().any(|(path, _)| path == file) && sh::is_file(&at(system, file));
        let was_on = fs::read_to_string(self.was_on).unwrap_or_default();
        was_on.lines().map(str::to_string).filter(off).map(|f| format!("{}.swap", escaped(&f))).collect()
    }

    /// The swap files that are on: the path that the kernel gives, and how much is in it, in KiB.
    fn on_now(&self) -> Vec<(String, u64)> {
        let text = fs::read_to_string(self.swaps).unwrap_or_default();
        let one = |line: &str| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            (fields.get(1) == Some(&"file")).then(|| (fields[0].to_string(), fields.get(3).and_then(|n| n.parse().ok()).unwrap_or(0)))
        };
        text.lines().filter_map(one).collect()
    }

    /// The memory that programs can still have, in KiB.
    fn available(&self) -> u64 {
        let text = fs::read_to_string(self.meminfo).unwrap_or_default();
        let line = text.lines().find_map(|l| l.strip_prefix("MemAvailable:"));
        line.and_then(|l| l.split_whitespace().next()?.parse().ok()).unwrap_or(0)
    }

    /// The swap files that moved into SYSTEM switched off there. Err: why one stays on until the restart.
    pub fn off(&self, system: &str) -> Result<(), String> {
        let files = self.moved(system)?;
        let used = self.on_now().iter().map(|(_, used)| used).sum::<u64>() / 1024;
        if !files.is_empty() && used >= SHOWN {
            say(&format!("Switching the swap file off: {used} MB are read back from it (this takes up to a minute) ..."));
        }
        for file in files {
            sh::append_line(self.was_on, &file).map_err(|e| format!("could not write {}: {e}", self.was_on))?;
            let code = sh::run_alone(&["timeout", "-k", "5", LIMIT, "swapoff", &at(system, &file)], Io::Null, Io::Null);
            if code != 0 {
                return Err(why(code));
            }
        }
        Ok(())
    }

    /// What `off` switched off switched on again, when SYSTEM is the system that runs. Err: which one is not on.
    pub fn on(&self, system: &str) -> Result<(), String> {
        for unit in self.missing(system) {
            if sh::run_alone(&["systemctl", "start", &unit], Io::Null, Io::Null) != 0 {
                return Err(format!("{unit} did not start"));
            }
        }
        if same(self.running, system) {
            let _ = sh::rm_f(self.was_on);
        }
        Ok(())
    }
}

/// Why the file is still on when `timeout` ended with CODE.
pub fn why(code: i32) -> String {
    match code {
        124 => format!("what it holds was not read back within {LIMIT} seconds"),
        // (the kernel ends swapoff first when the memory runs out)
        137 => "swapoff was killed, most likely because the memory ran out".into(),
        code => format!("swapoff ended with {code}"),
    }
}
